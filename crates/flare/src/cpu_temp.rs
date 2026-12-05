//! The quick view's CPU temperature (rule 1460): Windows has no built-in reader for it (the ACPI thermal zone is the
//! board's, and many boards report none), so it is read from Flare's own helper or a hardware monitor the user already
//! runs, in this order:
//!
//! 0. Flare's CPU temperature helper (rule 1485, `temp_helper.rs`): its pipe `\\.\pipe\flare-temp-helper-v1`, served by
//!    a LocalSystem service the user installed on purpose, which reads the AMD CPU's own sensor through PawnIO. One
//!    32-byte frame, trusted only from a SYSTEM-owned pipe served from session 0.
//! 1. LibreHardwareMonitor's WMI namespace `root\LibreHardwareMonitor` (class `Sensor`), present while LHM runs. The
//!    CPU's hardware is `/amdcpu/N` or `/intelcpu/N` (LHM `GenericCpu.CreateIdentifier`); its package sensor is
//!    "CPU Package" on Intel (`IntelCpu.cs`) and "Core (Tctl/Tdie)", "Core (Tctl)" or "Core (Tdie)" on AMD Zen
//!    (`Amd17Cpu.cs`). Source: the LibreHardwareMonitor sources on GitHub, read 2026-12-05. LHM 0.9.5 dropped its WMI
//!    publisher (.NET 10 has no System.Management; LHM issue #2143, 2026), so this reads LHM 0.9.4 and older only; newer
//!    LHM offers its data on its opt-in web server (`http://localhost:8085/data.json`), which Flare does not read.
//! 2. HWiNFO's shared memory `Global\HWiNFO_SENS_SM2`, present while HWiNFO runs with "Shared Memory Support" on. The
//!    layout (packed): a 44-byte header (magic "HWiS", version, revision, poll time, then the offset, element size and
//!    count of the sensor section and of the reading section), each reading: type (1 is a temperature), sensor index,
//!    id, original label (128 bytes), user label (128), unit (16), then value, min, max and average as doubles. Source:
//!    namazso's HWiNFOSharedMem header (gist 0c37be5a53863954c8c8279f66cfb1cc), read 2026-12-05; the element sizes are
//!    read from the header, so newer HWiNFO builds with longer elements still parse.
//! 3. The ACPI thermal zone (PDH "Thermal Zone Information", Kelvin): the board's zone near the CPU, not the die, and
//!    only when it reports a plausible value, and only while no monitor answered in this run (`Order`, rule 1461).
//!
//! Only parsing and the order live here, pure, so they are tested on every system; the readers are in `pc_read.rs`.

#![cfg_attr(not(windows), allow(dead_code, reason = "the readers are Windows'"))]

use std::time::{Duration, Instant};

/// A CPU temperature below or above this is a bad reading (an idle sensor's 0, a Kelvin value read as Celsius).
pub const MIN_C: f64 = 5.0;
pub const MAX_C: f64 = 125.0;

/// A reading in °C when it is plausible.
pub fn plausible(c: f64) -> Option<f32> {
    (c.is_finite() && (MIN_C..=MAX_C).contains(&c)).then_some(c as f32)
}

/// One row of LibreHardwareMonitor's `Sensor` class.
#[derive(Clone, Debug, PartialEq)]
pub struct LhmRow {
    pub name: String,
    pub identifier: String,
    pub parent: String,
    pub sensor_type: String,
    pub value: f64,
}

/// LHM's CPU package sensors, best first.
pub const LHM_NAMES: [&str; 5] = [
    "CPU Package",
    "Core (Tctl/Tdie)",
    "Core (Tdie)",
    "Core (Tctl)",
    "Core Max",
];

/// The WQL that lists LHM's temperatures.
pub const LHM_LIST: &str =
    "SELECT Name, Identifier, Parent, SensorType, Value FROM Sensor WHERE SensorType='Temperature'";

/// The WQL that reads one sensor by its identifier (quotes in it are refused, never escaped).
pub fn lhm_one(identifier: &str) -> Option<String> {
    (!identifier.contains(['\'', '\\'])).then(|| {
        format!("SELECT Name, Identifier, Parent, SensorType, Value FROM Sensor WHERE Identifier='{identifier}'")
    })
}

fn is_cpu(parent: &str) -> bool {
    parent.starts_with("/amdcpu/") || parent.starts_with("/intelcpu/")
}

/// The CPU package sensor among LHM's rows, by its name and its CPU parent only. Its value is judged on each read, so
/// a sensor that reads 0 on LHM's first update is still found.
pub fn pick_lhm(rows: &[LhmRow]) -> Option<String> {
    LHM_NAMES.iter().find_map(|want| {
        rows.iter()
            .find(|r| r.sensor_type == "Temperature" && is_cpu(&r.parent) && r.name == *want)
            .map(|r| r.identifier.clone())
    })
}

/// HWiNFO's CPU package labels, best first (Intel's package; AMD's Tctl/Tdie; AMD's die average).
pub const HWINFO_LABELS: [&str; 5] = [
    "CPU Package",
    "CPU (Tctl/Tdie)",
    "CPU Tctl/Tdie",
    "CPU (Tctl)",
    "CPU Die (average)",
];

/// "HWiS" as it lies in memory; any other magic (HWiNFO is reported to write "DEAD" when it stops sharing) reads none.
pub const HWINFO_MAGIC: [u8; 4] = *b"HWiS";
/// The header's size and the fields of a reading this parser reads (the element may be longer).
pub const HWINFO_HEADER: usize = 44;
const R_TYPE: usize = 0;
const R_LABEL: usize = 0x0C;
const R_UNIT: usize = 0x10C;
const R_VALUE: usize = 0x11C;
/// A reading element up to its value.
pub const HWINFO_READING_MIN: usize = R_VALUE + 8;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn f64_at(b: &[u8], at: usize) -> Option<f64> {
    Some(f64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// A NUL-ended ANSI field (Latin-1 is enough for the labels and the degree sign).
fn text_at(b: &[u8], at: usize, len: usize) -> Option<String> {
    let f = b.get(at..at + len)?;
    let end = f.iter().position(|c| *c == 0).unwrap_or(f.len());
    Some(f[..end].iter().map(|c| char::from(*c)).collect())
}

/// The bytes the header says the shared memory holds (its reading section's end), for the reader's copy.
pub fn hwinfo_len(header: &[u8]) -> Option<usize> {
    if header.get(..4)? != HWINFO_MAGIC {
        return None;
    }
    let off = u32_at(header, 0x20)? as usize;
    let size = u32_at(header, 0x24)? as usize;
    let count = u32_at(header, 0x28)? as usize;
    off.checked_add(size.checked_mul(count)?)
}

/// HWiNFO's poll time may stand still this long before its numbers count as stale (HWiNFO hung, or closed while
/// Flare's own handle keeps the mapping alive).
pub const HWINFO_STALE: Duration = Duration::from_secs(60);

/// HWiNFO's last poll time (at 0x0C). Only compared with itself: whether it is UTC or local time does not matter.
pub fn hwinfo_poll(buf: &[u8]) -> Option<i64> {
    Some(i64::from_le_bytes(buf.get(0x0C..0x14)?.try_into().ok()?))
}

/// Judges HWiNFO's data stale when its poll time has not changed for `HWINFO_STALE`, by Flare's own monotonic clock
/// (never the wall clock).
#[derive(Debug, Default)]
pub struct PollWatch {
    /// The poll time last seen and when it was first seen.
    seen: Option<(i64, Instant)>,
}

impl PollWatch {
    /// Whether the data with this poll time is fresh at `now`.
    pub fn fresh(&mut self, poll: i64, now: Instant) -> bool {
        match self.seen {
            Some((p, since)) if p == poll => now.saturating_duration_since(since) <= HWINFO_STALE,
            _ => {
                self.seen = Some((poll, now));
                true
            }
        }
    }
}

/// The CPU package temperature in HWiNFO's shared memory (a copy of it), in °C.
pub fn pick_hwinfo(buf: &[u8]) -> Option<f32> {
    let end = hwinfo_len(buf)?;
    if end > buf.len() {
        return None;
    }
    let off = u32_at(buf, 0x20)? as usize;
    let size = u32_at(buf, 0x24)? as usize;
    let count = u32_at(buf, 0x28)? as usize;
    if size < HWINFO_READING_MIN || off < HWINFO_HEADER {
        return None;
    }
    let temps: Vec<(String, f64)> = (0..count)
        .filter_map(|i| {
            let at = off + i * size;
            let r = buf.get(at..at + size)?;
            if u32_at(r, R_TYPE)? != 1 {
                return None;
            }
            let label = text_at(r, R_LABEL, 128)?;
            let unit = text_at(r, R_UNIT, 16)?;
            let v = f64_at(r, R_VALUE)?;
            let c = if unit.contains('F') {
                (v - 32.0) * 5.0 / 9.0
            } else {
                v
            };
            Some((label, c))
        })
        .collect();
    HWINFO_LABELS.iter().find_map(|want| {
        temps
            .iter()
            .filter(|(l, _)| l == want)
            .find_map(|(_, c)| plausible(*c))
    })
}

/// The hottest plausible ACPI thermal zone, from its Kelvin readings.
pub fn pick_acpi(kelvin: impl Iterator<Item = f64>) -> Option<f32> {
    kelvin
        .filter_map(|k| plausible(k - 273.15))
        .fold(None, |best: Option<f32>, c| {
            Some(best.map_or(c, |b| b.max(c)))
        })
}

/// The four sources, asked by `Order`. The Windows reader implements them; the tests use a fake.
pub trait Sources {
    /// Flare's own helper (rule 1485).
    fn helper(&mut self) -> Option<f32>;
    fn lhm(&mut self) -> Option<f32>;
    fn hwinfo(&mut self) -> Option<f32>;
    fn acpi(&mut self) -> Option<f32>;
}

/// After a reading, this many empty ticks in a row still show the last value (a single failed WMI query does not
/// blink the item). The next empty tick reads none.
pub const HOLD: u32 = 1;

/// The order the sources are asked in, with what it remembers between ticks (rule 1461).
#[derive(Debug, Default)]
pub struct Order {
    /// The helper or a hardware monitor (LHM or HWiNFO) answered in this run: the ACPI zone is never asked again, so a
    /// source that stops is not swapped for the board's zone under the same name.
    monitor: bool,
    last: Option<f32>,
    misses: u32,
}

impl Order {
    /// The helper, else LHM, else HWiNFO, else (only while none of them answered in this run) the ACPI zone. The
    /// sources after the one that answers are not asked.
    pub fn read(&mut self, s: &mut impl Sources) -> Option<f32> {
        let from_monitor = s.helper().or_else(|| s.lhm()).or_else(|| s.hwinfo());
        if from_monitor.is_some() {
            self.monitor = true;
        }
        let got = from_monitor.or_else(|| if self.monitor { None } else { s.acpi() });
        match got {
            Some(v) => {
                self.last = Some(v);
                self.misses = 0;
                Some(v)
            }
            None => {
                self.misses = self.misses.saturating_add(1);
                if self.misses > HOLD {
                    self.last = None;
                }
                self.last
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, parent: &str, ty: &str, value: f64) -> LhmRow {
        LhmRow {
            name: name.into(),
            identifier: format!("{parent}/temperature/{}", name.len()),
            parent: parent.into(),
            sensor_type: ty.into(),
            value,
        }
    }

    #[test]
    fn lhm_picks_the_cpu_package_sensor_best_name_first() {
        let rows = vec![
            row("GPU Core", "/gpu-nvidia/0", "Temperature", 60.0),
            row("Core Max", "/intelcpu/0", "Temperature", 70.0),
            row("CPU Package", "/intelcpu/0", "Temperature", 64.0),
            row("CPU Package", "/intelcpu/0", "Load", 12.0),
        ];
        assert_eq!(
            pick_lhm(&rows).as_deref(),
            Some("/intelcpu/0/temperature/11")
        );
        // AMD Zen: Tctl/Tdie before Tctl; a board sensor called "CPU Package" is not the CPU's.
        let rows = vec![
            row("CPU Package", "/lpc/nct6798d/0", "Temperature", 40.0),
            row("Core (Tctl)", "/amdcpu/0", "Temperature", 55.0),
            row("Core (Tctl/Tdie)", "/amdcpu/0", "Temperature", 52.5),
        ];
        assert_eq!(pick_lhm(&rows).as_deref(), Some("/amdcpu/0/temperature/16"));
        // A sensor that reads 0 on LHM's first update is still picked (its value is judged on each read).
        assert_eq!(
            pick_lhm(&[row("CPU Package", "/intelcpu/0", "Temperature", 0.0)]).as_deref(),
            Some("/intelcpu/0/temperature/11")
        );
        // No CPU sensor: none.
        assert_eq!(
            pick_lhm(&[row("GPU Core", "/gpu-nvidia/0", "Temperature", 60.0)]),
            None
        );
        assert_eq!(pick_lhm(&[]), None);
    }

    #[test]
    fn the_lhm_query_refuses_a_quote() {
        assert_eq!(
            lhm_one("/amdcpu/0/temperature/2").as_deref(),
            Some(
                "SELECT Name, Identifier, Parent, SensorType, Value FROM Sensor WHERE Identifier='/amdcpu/0/temperature/2'"
            )
        );
        assert_eq!(lhm_one("x' OR '1'='1"), None);
    }

    /// A fake shared memory written from the published layout with literal offsets (namazso's HWiNFOSharedMem
    /// header, checked against the gist 2026-12-05), never the parser's own constants: a 44-byte header, two
    /// 264-byte sensors, then the readings with `size`-byte elements (type at 0x00, label at 0x0C, unit at 0x10C,
    /// value at 0x11C).
    fn hwinfo(readings: &[(u32, &str, &[u8], f64)], size: usize) -> Vec<u8> {
        let off = 44 + 2 * 264;
        let mut b = vec![0u8; off + readings.len() * size];
        let put =
            |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        b[..4].copy_from_slice(b"HWiS");
        put(&mut b, 0x04, 2);
        b[0x0C..0x14].copy_from_slice(&1_796_000_000i64.to_le_bytes());
        put(&mut b, 0x14, 44);
        put(&mut b, 0x18, 264);
        put(&mut b, 0x1C, 2);
        put(&mut b, 0x20, off as u32);
        put(&mut b, 0x24, size as u32);
        put(&mut b, 0x28, readings.len() as u32);
        for (i, (ty, label, unit, v)) in readings.iter().enumerate() {
            let at = off + i * size;
            put(&mut b, at, *ty);
            b[at + 0x0C..at + 0x0C + label.len()].copy_from_slice(label.as_bytes());
            b[at + 0x10C..at + 0x10C + unit.len()].copy_from_slice(unit);
            b[at + 0x11C..at + 0x11C + 8].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    #[test]
    fn hwinfo_picks_the_cpu_package_reading() {
        assert_eq!(HWINFO_HEADER, 44, "the published header size");
        assert_eq!(HWINFO_READING_MIN, 0x11C + 8, "a reading up to its value");
        let c = b"\xb0C";
        for size in [316, 460] {
            let b = hwinfo(
                &[
                    (7, "CPU Package", b"%", 30.0),
                    (1, "GPU Temperature", c, 61.0),
                    (1, "CPU Die (average)", c, 49.0),
                    (1, "CPU (Tctl/Tdie)", c, 51.25),
                ],
                size,
            );
            assert_eq!(pick_hwinfo(&b), Some(51.25), "element size {size}");
            assert_eq!(hwinfo_poll(&b), Some(1_796_000_000));
        }
        // Fahrenheit is turned back to Celsius.
        let b = hwinfo(&[(1, "CPU Package", b"\xb0F", 158.0)], 316);
        assert_eq!(pick_hwinfo(&b), Some(70.0));
        // No CPU reading, a stopped HWiNFO ("DEAD"), a cut copy, junk: none.
        let b = hwinfo(&[(1, "GPU Temperature", c, 61.0)], 316);
        assert_eq!(pick_hwinfo(&b), None);
        let mut dead = hwinfo(&[(1, "CPU Package", c, 60.0)], 316);
        dead[..4].copy_from_slice(b"DEAD");
        assert_eq!(pick_hwinfo(&dead), None);
        let whole = hwinfo(&[(1, "CPU Package", c, 60.0)], 316);
        assert_eq!(hwinfo_len(&whole), Some(whole.len()));
        assert_eq!(pick_hwinfo(&whole[..whole.len() - 1]), None);
        assert_eq!(pick_hwinfo(&[0u8; 10]), None);
        let mut short = whole.clone();
        short[0x24..0x28].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(
            pick_hwinfo(&short),
            None,
            "an element too small to hold a value"
        );
    }

    /// Rule 1461: HWiNFO's data is stale once its poll time stands still for a minute of Flare's own clock, whatever
    /// time zone the poll time is in.
    #[test]
    fn hwinfo_is_stale_when_its_poll_time_stands_still() {
        let t0 = Instant::now();
        let s = |n: u64| t0 + Duration::from_secs(n);
        let mut w = PollWatch::default();
        assert!(w.fresh(100, s(0)), "first sight");
        assert!(w.fresh(100, s(60)), "a minute still counts");
        assert!(!w.fresh(100, s(61)), "past a minute: stale");
        assert!(w.fresh(102, s(62)), "a new poll is fresh again");
        // A poll time hours off the wall clock (local time west of UTC) is fresh while it moves.
        let mut w = PollWatch::default();
        for i in 0..100 {
            assert!(w.fresh(-36_000 + i, s(i as u64 * 2)));
        }
    }

    #[test]
    fn acpi_takes_the_hottest_plausible_zone() {
        let c = pick_acpi([301.15, 0.0, 330.15].into_iter()).unwrap();
        assert!((c - 57.0).abs() < 1e-3, "{c}");
        assert_eq!(pick_acpi([0.0, 273.15].into_iter()), None, "0 K and 0 °C");
        assert_eq!(pick_acpi(std::iter::empty()), None);
    }

    /// What each fake source answers next, and who was asked.
    #[derive(Default)]
    struct Fake {
        helper: Option<f32>,
        lhm: Option<f32>,
        hw: Option<f32>,
        acpi: Option<f32>,
        asked: Vec<&'static str>,
    }

    impl Sources for Fake {
        fn helper(&mut self) -> Option<f32> {
            self.asked.push("helper");
            self.helper
        }
        fn lhm(&mut self) -> Option<f32> {
            self.asked.push("lhm");
            self.lhm
        }
        fn hwinfo(&mut self) -> Option<f32> {
            self.asked.push("hwinfo");
            self.hw
        }
        fn acpi(&mut self) -> Option<f32> {
            self.asked.push("acpi");
            self.acpi
        }
    }

    /// Rule 1460: LHM, else HWiNFO, else the ACPI zone; the sources after the one that answers are not asked.
    #[test]
    fn the_sources_are_asked_in_order_and_none_reads_none() {
        let mut f = Fake {
            hw: Some(48.0),
            acpi: Some(30.0),
            ..Fake::default()
        };
        assert_eq!(Order::default().read(&mut f), Some(48.0));
        assert_eq!(
            f.asked,
            vec!["helper", "lhm", "hwinfo"],
            "ACPI is not asked"
        );
        let mut f = Fake {
            lhm: Some(55.0),
            hw: Some(48.0),
            acpi: Some(30.0),
            ..Fake::default()
        };
        assert_eq!(Order::default().read(&mut f), Some(55.0), "LHM first");
        assert_eq!(f.asked, vec!["helper", "lhm"]);
        let mut f = Fake {
            acpi: Some(30.0),
            ..Fake::default()
        };
        assert_eq!(
            Order::default().read(&mut f),
            Some(30.0),
            "no monitor: the zone"
        );
        assert_eq!(f.asked, vec!["helper", "lhm", "hwinfo", "acpi"]);
        // No source reads: none (the item is then left out, rule 1417).
        let mut f = Fake::default();
        assert_eq!(Order::default().read(&mut f), None);
    }

    /// Rule 1461: a monitor that stops is never swapped for the board's zone under the same name; one empty tick shows
    /// the last value, the next reads none.
    #[test]
    fn a_monitor_that_stops_is_not_swapped_for_the_zone() {
        let mut o = Order::default();
        let mut f = Fake {
            hw: Some(65.0),
            acpi: Some(28.0),
            ..Fake::default()
        };
        assert_eq!(o.read(&mut f), Some(65.0));
        f.hw = None;
        f.asked.clear();
        assert_eq!(o.read(&mut f), Some(65.0), "one miss holds the last value");
        assert_eq!(
            o.read(&mut f),
            None,
            "the next reads none, not the zone's 28"
        );
        assert!(!f.asked.contains(&"acpi"), "the zone is never asked");
        // HWiNFO back: read again, and a later miss holds again.
        f.hw = Some(61.0);
        assert_eq!(o.read(&mut f), Some(61.0));
        f.hw = None;
        assert_eq!(o.read(&mut f), Some(61.0));
        // A monitor found after the zone read takes over, and the zone is dropped from then on.
        let mut o = Order::default();
        let mut f = Fake {
            acpi: Some(28.0),
            ..Fake::default()
        };
        assert_eq!(o.read(&mut f), Some(28.0));
        f.lhm = Some(52.0);
        assert_eq!(o.read(&mut f), Some(52.0));
        f.lhm = None;
        let _ = o.read(&mut f);
        assert_eq!(o.read(&mut f), None);
    }

    /// Rule 1485: the helper is asked first; with it reading, no monitor and no zone is asked. A helper that stops is
    /// a monitor like the others: never swapped for the board's zone.
    #[test]
    fn the_helper_is_asked_first_and_counts_as_a_monitor() {
        let mut f = Fake {
            helper: Some(54.25),
            lhm: Some(55.0),
            acpi: Some(30.0),
            ..Fake::default()
        };
        let mut o = Order::default();
        assert_eq!(o.read(&mut f), Some(54.25));
        assert_eq!(f.asked, vec!["helper"]);
        f.helper = None;
        f.lhm = None;
        assert_eq!(o.read(&mut f), Some(54.25), "one miss holds");
        assert_eq!(o.read(&mut f), None, "then none, not the zone's 30");
        assert!(!f.asked.contains(&"acpi"));
    }
}
