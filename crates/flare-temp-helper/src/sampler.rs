//! What the service answers each client, and when it touches the driver (pure; the clock is passed in).
//!
//! - **Rate limit:** the sensor is read at most once a second; clients in between get the cached frame.
//! - **Busy bus:** when another monitor holds `Global\Access_PCI` past the 10 ms wait, a value up to 5 s old is served,
//!   else "busy".
//! - **No driver or refused:** the answer is kept 30 s before the driver is tried again (PawnIO may be waiting for a
//!   restart).
//! - **Idle:** with no client for 60 s the driver handle is closed, which unloads the module. The PawnIO driver itself
//!   stays loaded: it is a root-enumerated device Windows starts at boot, not something this handle keeps alive.

use std::time::{Duration, Instant};

use crate::cpu::Plan;
use crate::frame::{Frame, Status};

/// A fresh read at most this often.
pub const RATE: Duration = Duration::from_secs(1);
/// A busy bus may serve a value this old.
pub const STALE_OK: Duration = Duration::from_secs(5);
/// No driver, or refused: try again after this.
pub const DRIVER_RETRY: Duration = Duration::from_secs(30);
/// No client for this long closes the driver handle.
pub const IDLE: Duration = Duration::from_secs(60);

/// Why the registers could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmnError {
    /// The device is not there (PawnIO not installed or not started).
    NoDriver,
    /// The device or the module refused.
    Refused,
    /// Another monitor held the PCI bus mutex.
    Busy,
}

/// The driver, as the sampler sees it. The real one is `win::driver::PawnIo`; the tests use a fake.
pub trait Smn {
    /// Reads every offset, in order, under the PCI bus mutex. Opens the device and loads the module when needed.
    fn read_all(&mut self, offsets: &[u32]) -> Result<Vec<u32>, SmnError>;
    /// Closes the device handle (the module unloads). The next read opens it again.
    fn close(&mut self);
}

pub struct Sampler<S: Smn> {
    smn: S,
    plan: Option<Plan>,
    /// The frame served and until when it stands.
    cached: Option<(Frame, Instant)>,
    /// The last good frame and when it was read.
    last_ok: Option<(Frame, Instant)>,
    last_client: Option<Instant>,
}

impl<S: Smn> Sampler<S> {
    /// `plan` none (not a supported CPU): every frame says Unsupported and the driver is never touched.
    pub fn new(smn: S, plan: Option<Plan>) -> Self {
        Sampler {
            smn,
            plan,
            cached: None,
            last_ok: None,
            last_client: None,
        }
    }

    pub fn smn(&self) -> &S {
        &self.smn
    }

    /// The frame for a client that connected at `now`.
    pub fn frame(&mut self, now: Instant) -> Frame {
        self.last_client = Some(now);
        let Some(plan) = self.plan else {
            return Frame::status(Status::Unsupported);
        };
        if let Some((f, until)) = &self.cached
            && now < *until
        {
            return f.clone();
        }
        let (frame, keep) = match self.smn.read_all(&plan.offsets()) {
            Ok(raws) => match plan.temps(&raws) {
                Some((tdie, ccds)) => {
                    let f = Frame {
                        tdie: i16::try_from(tdie).ok(),
                        ccds: ccds
                            .into_iter()
                            .filter_map(|c| i16::try_from(c).ok())
                            .collect(),
                        ..Frame::status(Status::Ok)
                    };
                    self.last_ok = Some((f.clone(), now));
                    (f, RATE)
                }
                None => (Frame::status(Status::DriverRefused), DRIVER_RETRY),
            },
            Err(SmnError::Busy) => match &self.last_ok {
                Some((f, at)) if now.saturating_duration_since(*at) <= STALE_OK => {
                    (f.clone(), RATE)
                }
                _ => (Frame::status(Status::Busy), RATE),
            },
            Err(SmnError::NoDriver) => (Frame::status(Status::NoDriver), DRIVER_RETRY),
            Err(SmnError::Refused) => (Frame::status(Status::DriverRefused), DRIVER_RETRY),
        };
        self.cached = Some((frame.clone(), now + keep));
        frame
    }

    /// Called while no client connects: closes the driver after [`IDLE`].
    pub fn idle(&mut self, now: Instant) {
        if self
            .last_client
            .is_some_and(|t| now.saturating_duration_since(t) >= IDLE)
        {
            self.smn.close();
            self.last_client = None;
            self.cached = None;
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cpu::{CCD_BASE_ZEN4, CCD_SLOTS, Plan};

    /// A fake driver: what it answers, and every offset and close it saw.
    #[derive(Default)]
    pub struct FakeSmn {
        pub answer: Option<Result<Vec<u32>, SmnError>>,
        pub asked: Vec<Vec<u32>>,
        pub closes: u32,
    }

    impl Smn for FakeSmn {
        fn read_all(&mut self, offsets: &[u32]) -> Result<Vec<u32>, SmnError> {
            self.asked.push(offsets.to_vec());
            self.answer.clone().unwrap_or(Err(SmnError::NoDriver))
        }
        fn close(&mut self) {
            self.closes += 1;
        }
    }

    pub fn zen5() -> Plan {
        Plan {
            ccds: Some((CCD_BASE_ZEN4, CCD_SLOTS)),
            tctl_offset: 0,
        }
    }

    /// Tctl 52.5 °C, CCDs 45 and 46 °C, six empty slots.
    pub fn raws() -> Vec<u32> {
        let mut v = vec![420 << 21, 0x800 | 752, 0x800 | 760];
        v.extend([0u32; 6]);
        v
    }

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn a_read_gives_the_numbers_and_asks_only_the_plans_offsets() {
        let mut s = Sampler::new(
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
            Some(zen5()),
        );
        let f = s.frame(Instant::now());
        assert_eq!(f.status, Status::Ok);
        assert_eq!(f.tdie, Some(420));
        assert_eq!(f.ccds, vec![360, 368]);
        assert_eq!(
            s.smn().asked,
            vec![vec![
                0x59800, 0x59B08, 0x59B0C, 0x59B10, 0x59B14, 0x59B18, 0x59B1C, 0x59B20, 0x59B24
            ]]
        );
    }

    #[test]
    fn clients_within_a_second_share_one_read() {
        let t0 = Instant::now();
        let mut s = Sampler::new(
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
            Some(zen5()),
        );
        for i in 0..10 {
            assert_eq!(s.frame(at(t0, i * 50)).status, Status::Ok);
        }
        assert_eq!(s.smn().asked.len(), 1, "ten quick clients, one read");
        s.frame(at(t0, 1000));
        assert_eq!(s.smn().asked.len(), 2, "a second later, a fresh read");
    }

    #[test]
    fn a_busy_bus_serves_a_recent_value_then_busy() {
        let t0 = Instant::now();
        let mut s = Sampler::new(
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
            Some(zen5()),
        );
        assert_eq!(s.frame(t0).tdie, Some(420));
        s.smn.answer = Some(Err(SmnError::Busy));
        let f = s.frame(at(t0, 4000));
        assert_eq!(
            (f.status, f.tdie),
            (Status::Ok, Some(420)),
            "4 s old: served"
        );
        let f = s.frame(at(t0, 6000));
        assert_eq!(f.status, Status::Busy, "6 s old: busy");
    }

    #[test]
    fn no_driver_is_kept_30_seconds_before_trying_again() {
        let t0 = Instant::now();
        let mut s = Sampler::new(FakeSmn::default(), Some(zen5()));
        assert_eq!(s.frame(t0).status, Status::NoDriver);
        assert_eq!(s.frame(at(t0, 29_000)).status, Status::NoDriver);
        assert_eq!(s.smn().asked.len(), 1);
        s.smn.answer = Some(Ok(raws()));
        assert_eq!(s.frame(at(t0, 30_000)).status, Status::Ok);
        s.smn.answer = Some(Err(SmnError::Refused));
        assert_eq!(
            s.frame(at(t0, 31_000)).status,
            Status::DriverRefused,
            "the fake's error says so"
        );
    }

    #[test]
    fn an_unsupported_cpu_never_touches_the_driver() {
        let mut s = Sampler::new(FakeSmn::default(), None);
        assert_eq!(s.frame(Instant::now()).status, Status::Unsupported);
        assert!(s.smn().asked.is_empty());
    }

    #[test]
    fn a_minute_with_no_client_closes_the_driver() {
        let t0 = Instant::now();
        let mut s = Sampler::new(
            FakeSmn {
                answer: Some(Ok(raws())),
                ..FakeSmn::default()
            },
            Some(zen5()),
        );
        s.idle(t0);
        assert_eq!(s.smn().closes, 0, "never asked: nothing to close");
        s.frame(t0);
        s.idle(at(t0, 59_000));
        assert_eq!(s.smn().closes, 0);
        s.idle(at(t0, 60_000));
        assert_eq!(s.smn().closes, 1);
        s.idle(at(t0, 120_000));
        assert_eq!(s.smn().closes, 1, "closed once");
        // The next client reads fresh (the cache went with the handle).
        s.frame(at(t0, 120_500));
        assert_eq!(s.smn().asked.len(), 2);
    }
}
