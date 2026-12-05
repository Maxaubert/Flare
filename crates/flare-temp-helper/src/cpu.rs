//! Which CPUs the helper reads, and where (rule 1482). Only AMD ("AuthenticAMD") families 17h to 1Ah, the range the
//! PawnIO module `AMDFamily17` accepts. Anything else reads nothing, and Flare never offers the helper there.
//!
//! The offsets are a constant list per CPU: Tctl at `0x59800` always; the per-CCD range only for the models whose range
//! is known from LHM's `Amd17Cpu.cs` and k10temp (Raphael, family 19h model 61h, and Granite Ridge, family 1Ah model
//! 44h: base `0x59B08`, 8 slots, 4 bytes apart). An unknown model reads Tctl only. Nothing outside this file names an
//! offset.

use crate::sensor;

/// `THM_TCON_CUR_TMP`.
pub const TCTL: u32 = 0x0005_9800;
/// The Zen 4 / Zen 5 desktop CCD registers.
pub const CCD_BASE_ZEN4: u32 = 0x0005_9B08;
/// How many CCD slots, at most (the frame holds 8).
pub const CCD_SLOTS: usize = 8;

/// The vendor string of CPUID leaf 0 (EBX, EDX, ECX).
pub const AMD: &[u8; 12] = b"AuthenticAMD";

/// Family and model from CPUID leaf 1's EAX (the extended fields count when the base family is 0xF).
pub fn family_model(eax: u32) -> (u32, u32) {
    let base_family = (eax >> 8) & 0xF;
    let base_model = (eax >> 4) & 0xF;
    let family = if base_family == 0xF {
        base_family + ((eax >> 20) & 0xFF)
    } else {
        base_family
    };
    let model = if base_family == 0xF || base_family == 0x6 {
        base_model | (((eax >> 16) & 0xF) << 4)
    } else {
        base_model
    };
    (family, model)
}

/// What to read on one CPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The CCD range's first register and its slot count; none reads Tctl only.
    pub ccds: Option<(u32, usize)>,
    /// k10temp's Tctl offset for the first Zen parts that report Tctl above the die (eighths of a degree).
    pub tctl_offset: i32,
}

impl Plan {
    /// Every SMN offset this plan reads, Tctl first. The service reads these and nothing else.
    pub fn offsets(&self) -> Vec<u32> {
        let mut v = vec![TCTL];
        if let Some((base, n)) = self.ccds {
            v.extend((0..n.min(CCD_SLOTS) as u32).map(|i| base + 4 * i));
        }
        v
    }

    /// The die temperature (Tctl less the offset) and each valid CCD, from the registers read at [`Plan::offsets`],
    /// in the same order. Eighths of a degree.
    pub fn temps(&self, raws: &[u32]) -> Option<(i32, Vec<i32>)> {
        let (&t, ccds) = raws.split_first()?;
        let tdie = sensor::tctl_eighths(t) - self.tctl_offset;
        let ccds = ccds
            .iter()
            .filter_map(|r| sensor::ccd_eighths(*r))
            .collect();
        Some((tdie, ccds))
    }
}

/// k10temp's `tctl_offset_table` (read 2026-12-05): these first Zen parts report Tctl this far above the die.
const TCTL_OFFSETS: [(&str, i32); 6] = [
    ("AMD Ryzen 5 1600X", 20),
    ("AMD Ryzen 7 1700X", 20),
    ("AMD Ryzen 7 1800X", 20),
    ("AMD Ryzen 7 2700X", 10),
    ("AMD Ryzen Threadripper 19", 27),
    ("AMD Ryzen Threadripper 29", 27),
];

/// The plan for this CPU, or none when the helper must read nothing.
pub fn plan(vendor: &[u8; 12], eax1: u32, brand: &str) -> Option<Plan> {
    if vendor != AMD {
        return None;
    }
    let (family, model) = family_model(eax1);
    if !(0x17..=0x1A).contains(&family) {
        return None;
    }
    let ccds = match (family, model) {
        (0x19, 0x61) | (0x1A, 0x44) => Some((CCD_BASE_ZEN4, CCD_SLOTS)),
        _ => None,
    };
    let tctl_offset = if family == 0x17 {
        TCTL_OFFSETS
            .iter()
            .find(|(name, _)| brand.contains(name))
            .map_or(0, |(_, o)| o * 8)
    } else {
        0
    };
    Some(Plan { ccds, tctl_offset })
}

/// This machine's CPUID: the vendor, leaf 1's EAX and the brand string.
#[cfg(target_arch = "x86_64")]
pub fn this_cpu() -> ([u8; 12], u32, String) {
    use std::arch::x86_64::__cpuid;
    // CPUID is always present on x86_64 and has no side effects.
    #[allow(unused_unsafe, reason = "__cpuid is safe on newer toolchains")]
    // SAFETY: CPUID exists on every x86_64 CPU; it only reads identification registers.
    let leaf = |n: u32| unsafe { __cpuid(n) };
    let l0 = leaf(0);
    let mut vendor = [0u8; 12];
    vendor[..4].copy_from_slice(&l0.ebx.to_le_bytes());
    vendor[4..8].copy_from_slice(&l0.edx.to_le_bytes());
    vendor[8..].copy_from_slice(&l0.ecx.to_le_bytes());
    let eax1 = leaf(1).eax;
    let mut brand = Vec::with_capacity(48);
    if leaf(0x8000_0000).eax >= 0x8000_0004 {
        for n in 0x8000_0002..=0x8000_0004u32 {
            let r = leaf(n);
            for v in [r.eax, r.ebx, r.ecx, r.edx] {
                brand.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
    let brand = String::from_utf8_lossy(&brand)
        .trim_matches(char::from(0))
        .trim()
        .to_string();
    (vendor, eax1, brand)
}

/// Not x86_64: no AMD CPU to read.
#[cfg(not(target_arch = "x86_64"))]
pub fn this_cpu() -> ([u8; 12], u32, String) {
    ([0; 12], 0, String::new())
}

/// The plan for the CPU this runs on.
pub fn this_plan() -> Option<Plan> {
    let (v, eax, brand) = this_cpu();
    plan(&v, eax, &brand)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CPUID leaf 1 EAX values written by hand: stepping 3:0, model 7:4, family 11:8, ext model 19:16, ext family 27:20.
    fn eax(base_family: u32, ext_family: u32, base_model: u32, ext_model: u32) -> u32 {
        (ext_family << 20) | (ext_model << 16) | (base_family << 8) | (base_model << 4) | 2
    }

    #[test]
    fn family_and_model_add_the_extended_fields() {
        // Ryzen 9 9950X3D: "AMD64 Family 26 Model 68" (this PC's registry, 2026-12-05).
        assert_eq!(family_model(eax(0xF, 0xB, 0x4, 0x4)), (26, 68));
        // Ryzen 7 7800X3D: family 25 (19h), model 97 (61h).
        assert_eq!(family_model(eax(0xF, 0xA, 0x1, 0x6)), (0x19, 0x61));
        // An Intel part (family 6) uses the extended model but not the extended family.
        assert_eq!(family_model(eax(0x6, 0, 0x7, 0xB)), (6, 0xB7));
    }

    #[test]
    fn only_amd_families_17h_to_1ah_get_a_plan() {
        let zen5 = eax(0xF, 0xB, 0x4, 0x4);
        assert!(plan(AMD, zen5, "AMD Ryzen 9 9950X3D 16-Core Processor").is_some());
        assert_eq!(plan(b"GenuineIntel", zen5, ""), None, "not AMD");
        // Family 16h (0xF + 7) and 1Bh (0xF + 0xC): outside the module's range.
        assert_eq!(plan(AMD, eax(0xF, 0x7, 0, 0), ""), None);
        assert_eq!(plan(AMD, eax(0xF, 0xC, 0, 0), ""), None);
        assert!(plan(AMD, eax(0xF, 0x8, 0x1, 0x7), "").is_some(), "17h");
    }

    /// Rule 1482: the offsets are the fixed list: Tctl, then 8 CCD slots for models 61h and 44h only.
    #[test]
    fn the_offsets_are_the_fixed_list() {
        let p = plan(AMD, eax(0xF, 0xB, 0x4, 0x4), "").unwrap();
        assert_eq!(
            p.offsets(),
            vec![
                0x59800, 0x59B08, 0x59B0C, 0x59B10, 0x59B14, 0x59B18, 0x59B1C, 0x59B20, 0x59B24
            ]
        );
        let raphael = plan(AMD, eax(0xF, 0xA, 0x1, 0x6), "").unwrap();
        assert_eq!(raphael.offsets().len(), 9);
        // Zen 3 Vermeer (19h model 21h) and Zen 5 Turin (1Ah model 02h): Tctl only.
        assert_eq!(
            plan(AMD, eax(0xF, 0xA, 0x1, 0x2), "").unwrap().offsets(),
            vec![0x59800]
        );
        assert_eq!(
            plan(AMD, eax(0xF, 0xB, 0x2, 0x0), "").unwrap().offsets(),
            vec![0x59800]
        );
    }

    #[test]
    fn the_first_zen_x_parts_take_their_tctl_offset() {
        let zen1 = eax(0xF, 0x8, 0x1, 0x0);
        let p = plan(AMD, zen1, "AMD Ryzen 7 1800X Eight-Core Processor").unwrap();
        assert_eq!(p.tctl_offset, 20 * 8);
        // 70 °C Tctl reads as 50 °C on the die.
        assert_eq!(p.temps(&[560 << 21]), Some((400, vec![])));
        let tr = plan(AMD, zen1, "AMD Ryzen Threadripper 1950X 16-Core Processor").unwrap();
        assert_eq!(tr.tctl_offset, 27 * 8);
        assert_eq!(
            plan(AMD, zen1, "AMD Ryzen 7 1700 Eight-Core")
                .unwrap()
                .tctl_offset,
            0
        );
        // The table is k10temp's family 17h list: a later family with a matching name takes none.
        assert_eq!(
            plan(AMD, eax(0xF, 0xB, 0x4, 0x4), "AMD Ryzen 7 1800X")
                .unwrap()
                .tctl_offset,
            0
        );
    }

    #[test]
    fn temps_skip_an_invalid_ccd_slot() {
        let p = plan(AMD, eax(0xF, 0xB, 0x4, 0x4), "").unwrap();
        let mut raws = vec![420 << 21, 0x800 | 752, 0x800 | 760];
        raws.extend([0u32; 6]);
        assert_eq!(p.temps(&raws), Some((420, vec![360, 368])));
        assert_eq!(p.temps(&[]), None);
    }
}
