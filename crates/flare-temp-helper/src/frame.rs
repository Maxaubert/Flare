//! The one frame the pipe ever carries (rule 1481): 32 bytes, fixed layout, little-endian. A client connects, the
//! service writes one frame and closes; nothing the client sends is read.
//!
//! | Bytes | What |
//! |---|---|
//! | 0..4 | magic `FTH1` |
//! | 4 | protocol version (1) |
//! | 5..7 | helper version (u16, major * 100 + minor) |
//! | 7 | status ([`Status`]) |
//! | 8..10 | the die temperature, i16 in eighths of a degree (`i16::MIN`: none) |
//! | 10 | how many CCD values follow (0 to 8) |
//! | 11 | zero |
//! | 12..28 | 8 CCD values, i16 eighths each (unused slots zero) |
//! | 28..32 | zero |

/// The frame's size.
pub const LEN: usize = 32;
/// Its first four bytes.
pub const MAGIC: [u8; 4] = *b"FTH1";
/// The protocol this build speaks. A newer helper keeps answering v1 (spec, "Updates").
pub const PROTOCOL: u8 = 1;
/// No temperature in the frame.
const NONE: i16 = i16::MIN;

/// What the service could read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    /// The numbers are fresh (at most 5 s old).
    Ok = 0,
    /// PawnIO is not installed, or not started yet (a restart may be pending).
    NoDriver = 1,
    /// The driver is there but refused (blocked by Memory Integrity or a policy, or the module did not load).
    DriverRefused = 2,
    /// Not an AMD CPU of family 17h to 1Ah: nothing is read.
    Unsupported = 3,
    /// Another monitor held the PCI bus and no value is recent enough.
    Busy = 4,
}

impl Status {
    fn from_byte(b: u8) -> Option<Status> {
        Some(match b {
            0 => Status::Ok,
            1 => Status::NoDriver,
            2 => Status::DriverRefused,
            3 => Status::Unsupported,
            4 => Status::Busy,
            _ => return None,
        })
    }
}

/// A decoded frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub helper_version: u16,
    pub status: Status,
    /// The die temperature in eighths of a degree.
    pub tdie: Option<i16>,
    /// Each valid CCD, in eighths of a degree (8 at most).
    pub ccds: Vec<i16>,
}

impl Frame {
    /// A frame with only a status (no numbers).
    pub fn status(status: Status) -> Frame {
        Frame {
            helper_version: crate::HELPER_VERSION,
            status,
            tdie: None,
            ccds: Vec::new(),
        }
    }

    /// The die temperature in °C, when the status is Ok.
    pub fn celsius(&self) -> Option<f64> {
        (self.status == Status::Ok)
            .then_some(self.tdie)
            .flatten()
            .map(|e| f64::from(e) / 8.0)
    }

    pub fn encode(&self) -> [u8; LEN] {
        let mut b = [0u8; LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4] = PROTOCOL;
        b[5..7].copy_from_slice(&self.helper_version.to_le_bytes());
        b[7] = self.status as u8;
        b[8..10].copy_from_slice(&self.tdie.unwrap_or(NONE).to_le_bytes());
        let n = self.ccds.len().min(8);
        b[10] = n as u8;
        for (i, c) in self.ccds.iter().take(8).enumerate() {
            b[12 + 2 * i..14 + 2 * i].copy_from_slice(&c.to_le_bytes());
        }
        b
    }

    /// A frame read strictly: the exact length, the magic, protocol 1, a known status, a CCD count of 8 at most and
    /// zero padding. Anything else reads none.
    pub fn decode(b: &[u8]) -> Option<Frame> {
        if b.len() != LEN || b[..4] != MAGIC || b[4] != PROTOCOL {
            return None;
        }
        let status = Status::from_byte(b[7])?;
        let n = b[10] as usize;
        if n > 8 || b[11] != 0 || b[28..].iter().any(|x| *x != 0) {
            return None;
        }
        let at = |i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
        let tdie = Some(at(8)).filter(|t| *t != NONE);
        Some(Frame {
            helper_version: u16::from_le_bytes([b[5], b[6]]),
            status,
            tdie,
            ccds: (0..n).map(|i| at(12 + 2 * i)).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The layout against literal bytes, written by hand.
    #[test]
    fn a_frame_encodes_to_the_fixed_bytes() {
        let f = Frame {
            helper_version: 100,
            status: Status::Ok,
            tdie: Some(420),
            ccds: vec![360, 368],
        };
        let want: [u8; 32] = [
            b'F', b'T', b'H', b'1', // magic
            1,    // protocol
            100, 0, // helper 1.0
            0, // ok
            0xA4, 0x01, // 420
            2, 0, // two CCDs
            0x68, 0x01, 0x70, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, // 360, 368, six empty slots
            0, 0, 0, 0, // padding
        ];
        assert_eq!(f.encode(), want);
        assert_eq!(Frame::decode(&want), Some(f.clone()));
        assert_eq!(f.celsius(), Some(52.5));
    }

    #[test]
    fn a_status_frame_carries_no_number() {
        let f = Frame::status(Status::NoDriver);
        let b = f.encode();
        assert_eq!(&b[8..10], &[0x00, 0x80], "i16::MIN");
        let back = Frame::decode(&b).unwrap();
        assert_eq!(back.status, Status::NoDriver);
        assert_eq!(back.tdie, None);
        assert_eq!(back.celsius(), None);
        // A number with a non-Ok status is not shown either.
        let busy = Frame {
            status: Status::Busy,
            tdie: Some(400),
            ..Frame::status(Status::Busy)
        };
        assert_eq!(busy.celsius(), None);
    }

    #[test]
    fn a_bad_frame_reads_none() {
        let good = Frame {
            tdie: Some(400),
            ..Frame::status(Status::Ok)
        }
        .encode();
        assert!(Frame::decode(&good).is_some());
        assert_eq!(Frame::decode(&good[..31]), None, "short");
        let mut long = good.to_vec();
        long.push(0);
        assert_eq!(Frame::decode(&long), None, "long");
        let mut b = good;
        b[0] = b'X';
        assert_eq!(Frame::decode(&b), None, "magic");
        let mut b = good;
        b[4] = 2;
        assert_eq!(Frame::decode(&b), None, "unknown protocol");
        let mut b = good;
        b[7] = 9;
        assert_eq!(Frame::decode(&b), None, "unknown status");
        let mut b = good;
        b[10] = 9;
        assert_eq!(Frame::decode(&b), None, "more than 8 CCDs");
        let mut b = good;
        b[31] = 1;
        assert_eq!(Frame::decode(&b), None, "padding not zero");
        assert_eq!(Frame::decode(&[]), None);
    }
}
