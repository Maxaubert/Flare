//! The quick view's CPU temperature (rule 1460): Windows has no built-in reader for it (the ACPI thermal zone is the
//! board's, and many boards report none), so it is read from a hardware monitor the user already runs, in this order:
//!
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
//!    only when it reports a plausible value.
//!
//! Only parsing lives here, pure, so it is tested on every system; the readers are in `pc_read.rs`.

#![cfg_attr(not(windows), allow(dead_code, reason = "the readers are Windows'"))]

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

/// The CPU package sensor among LHM's rows: its identifier and its value.
pub fn pick_lhm(rows: &[LhmRow]) -> Option<(String, f32)> {
    LHM_NAMES.iter().find_map(|want| {
        rows.iter()
            .filter(|r| r.sensor_type == "Temperature" && is_cpu(&r.parent) && r.name == *want)
            .find_map(|r| plausible(r.value).map(|v| (r.identifier.clone(), v)))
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

/// HWiNFO's last poll may be this old (seconds) before its numbers count as stale (HWiNFO closed without saying so).
pub const HWINFO_STALE_S: i64 = 60;

/// The CPU package temperature in HWiNFO's shared memory (a copy of it), in °C; none when its last poll (a Unix time
/// at 0x0C) is older than `HWINFO_STALE_S` before `now_unix`.
pub fn pick_hwinfo(buf: &[u8], now_unix: i64) -> Option<f32> {
    let end = hwinfo_len(buf)?;
    if end > buf.len() {
        return None;
    }
    let polled = i64::from_le_bytes(buf.get(0x0C..0x14)?.try_into().ok()?);
    if polled > 0 && now_unix - polled > HWINFO_STALE_S {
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

/// The first source that reads, in their order (LHM, HWiNFO, ACPI). The sources after the one that answers are not
/// asked.
pub fn first_of<S>(state: &mut S, sources: &[fn(&mut S) -> Option<f32>]) -> Option<f32> {
    sources.iter().find_map(|s| s(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_796_000_000;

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
        let (id, v) = pick_lhm(&rows).unwrap();
        assert_eq!(v, 64.0);
        assert_eq!(id, "/intelcpu/0/temperature/11");
        // AMD Zen: Tctl/Tdie before Tctl; a board sensor called "CPU Package" is not the CPU's.
        let rows = vec![
            row("CPU Package", "/lpc/nct6798d/0", "Temperature", 40.0),
            row("Core (Tctl)", "/amdcpu/0", "Temperature", 55.0),
            row("Core (Tctl/Tdie)", "/amdcpu/0", "Temperature", 52.5),
        ];
        assert_eq!(pick_lhm(&rows).unwrap().1, 52.5);
        // Only implausible values, or no CPU sensor: none.
        assert_eq!(
            pick_lhm(&[row("CPU Package", "/intelcpu/0", "Temperature", 0.0)]),
            None
        );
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

    /// A fake shared memory: the header, two sensors, the readings with `size`-byte elements.
    fn hwinfo(readings: &[(u32, &str, &[u8], f64)], size: usize) -> Vec<u8> {
        let sensors_off = HWINFO_HEADER;
        let sensor_size = 264;
        let off = sensors_off + 2 * sensor_size;
        let mut b = vec![0u8; off + readings.len() * size];
        b[..4].copy_from_slice(&HWINFO_MAGIC);
        b[4..8].copy_from_slice(&2u32.to_le_bytes());
        b[0x0C..0x14].copy_from_slice(&(NOW - 2).to_le_bytes());
        let put =
            |b: &mut Vec<u8>, at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        put(&mut b, 0x14, sensors_off as u32);
        put(&mut b, 0x18, sensor_size as u32);
        put(&mut b, 0x1C, 2);
        put(&mut b, 0x20, off as u32);
        put(&mut b, 0x24, size as u32);
        put(&mut b, 0x28, readings.len() as u32);
        for (i, (ty, label, unit, v)) in readings.iter().enumerate() {
            let at = off + i * size;
            put(&mut b, at, *ty);
            b[at + R_LABEL..at + R_LABEL + label.len()].copy_from_slice(label.as_bytes());
            b[at + R_UNIT..at + R_UNIT + unit.len()].copy_from_slice(unit);
            b[at + R_VALUE..at + R_VALUE + 8].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    #[test]
    fn hwinfo_picks_the_cpu_package_reading() {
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
            assert_eq!(pick_hwinfo(&b, NOW), Some(51.25), "element size {size}");
        }
        // Fahrenheit is turned back to Celsius.
        let b = hwinfo(&[(1, "CPU Package", b"\xb0F", 158.0)], 316);
        assert_eq!(pick_hwinfo(&b, NOW), Some(70.0));
        // No CPU reading, a stopped HWiNFO ("DEAD"), a cut copy, junk: none.
        let b = hwinfo(&[(1, "GPU Temperature", c, 61.0)], 316);
        assert_eq!(pick_hwinfo(&b, NOW), None);
        let mut dead = hwinfo(&[(1, "CPU Package", c, 60.0)], 316);
        dead[..4].copy_from_slice(b"DEAD");
        assert_eq!(pick_hwinfo(&dead, NOW), None);
        let whole = hwinfo(&[(1, "CPU Package", c, 60.0)], 316);
        assert_eq!(hwinfo_len(&whole), Some(whole.len()));
        assert_eq!(pick_hwinfo(&whole[..whole.len() - 1], NOW), None);
        assert_eq!(pick_hwinfo(&[0u8; 10], NOW), None);
        let mut short = whole.clone();
        short[0x24..0x28].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(
            pick_hwinfo(&short, NOW),
            None,
            "an element too small to hold a value"
        );
        // A poll older than a minute is stale; a zero poll time is not judged.
        assert_eq!(pick_hwinfo(&whole, NOW + 61), None);
        let mut unknown = whole.clone();
        unknown[0x0C..0x14].copy_from_slice(&0i64.to_le_bytes());
        assert_eq!(pick_hwinfo(&unknown, NOW + 999), Some(60.0));
    }

    #[test]
    fn acpi_takes_the_hottest_plausible_zone() {
        let c = pick_acpi([301.15, 0.0, 330.15].into_iter()).unwrap();
        assert!((c - 57.0).abs() < 1e-3, "{c}");
        assert_eq!(pick_acpi([0.0, 273.15].into_iter()), None, "0 K and 0 °C");
        assert_eq!(pick_acpi(std::iter::empty()), None);
    }

    #[test]
    fn the_sources_are_asked_in_order_and_none_reads_none() {
        /// What each fake source answers, and who was asked.
        struct Fake {
            answers: [Option<f32>; 3],
            asked: Vec<&'static str>,
        }
        fn lhm(f: &mut Fake) -> Option<f32> {
            f.asked.push("lhm");
            f.answers[0]
        }
        fn hw(f: &mut Fake) -> Option<f32> {
            f.asked.push("hwinfo");
            f.answers[1]
        }
        fn acpi(f: &mut Fake) -> Option<f32> {
            f.asked.push("acpi");
            f.answers[2]
        }
        let order: [fn(&mut Fake) -> Option<f32>; 3] = [lhm, hw, acpi];
        let mut f = Fake {
            answers: [None, Some(48.0), Some(30.0)],
            asked: vec![],
        };
        assert_eq!(first_of(&mut f, &order), Some(48.0));
        assert_eq!(f.asked, vec!["lhm", "hwinfo"], "ACPI is not asked");
        let mut f = Fake {
            answers: [Some(55.0), Some(48.0), Some(30.0)],
            asked: vec![],
        };
        assert_eq!(first_of(&mut f, &order), Some(55.0), "LHM first");
        assert_eq!(f.asked, vec!["lhm"]);
        // No source reads: none (the item is then left out, rule 1417).
        let mut f = Fake {
            answers: [None; 3],
            asked: vec![],
        };
        assert_eq!(first_of(&mut f, &order), None);
        assert_eq!(f.asked, vec!["lhm", "hwinfo", "acpi"]);
    }
}
