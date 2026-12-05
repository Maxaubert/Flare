//! The AMD Zen temperature registers, read over SMN. Sources (read 2026-12-05): Linux `drivers/hwmon/k10temp.c` and
//! LibreHardwareMonitor's `Amd17Cpu.cs` (research `flare-cpu-temp/2026-12-05-pawnio-cpu-temp.md`, section 2).
//!
//! All values are in eighths of a degree Celsius (the registers' own unit), so no float crosses the pipe.
//!
//! - `THM_TCON_CUR_TMP` (SMN `0x59800`): Tctl in bits 31:21. When RANGE_SEL (bit 19) is set, or both TJ_SEL bits
//!   (17:16) are, the value is offset by 49 °C.
//! - Per-CCD registers: bits 10:0 are the temperature with a 49 °C offset; bit 11 says the CCD is present and valid.
//!   LHM's formula `((raw & 0xFFF) * 125 - 305000) / 1000` gives the same number as k10temp's
//!   `(raw & 0x7FF) * 125 - 49000` whenever bit 11 is set; Flare uses k10temp's, which needs the bit.

/// Eighths of a degree in 49 °C.
const OFFSET_49: i32 = 49 * 8;

/// Tctl from `THM_TCON_CUR_TMP`, in eighths of a degree.
pub fn tctl_eighths(raw: u32) -> i32 {
    let t = ((raw >> 21) & 0x7FF) as i32;
    let range_sel = raw & 0x0008_0000 != 0;
    let tj_sel = raw & 0x0003_0000 == 0x0003_0000;
    if range_sel || tj_sel {
        t - OFFSET_49
    } else {
        t
    }
}

/// A CCD's temperature in eighths of a degree, or none when the slot is not valid (no CCD there) or reads 125 °C or
/// more (LHM's cut).
pub fn ccd_eighths(raw: u32) -> Option<i32> {
    if raw & 0x800 == 0 {
        return None;
    }
    let t = (raw & 0x7FF) as i32 - OFFSET_49;
    (t < 125 * 8).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hand-made registers: 0x59800 = Tctl in bits 31:21 (units of 0.125 °C).
    #[test]
    fn tctl_reads_bits_31_to_21_in_eighths() {
        // 52.5 °C = 420 eighths, no range bit: 420 << 21.
        assert_eq!(tctl_eighths(420 << 21), 420);
        // The same register with RANGE_SEL (bit 19): 49 °C less, 3.5 °C.
        assert_eq!(tctl_eighths((420 << 21) | (1 << 19)), 420 - 392);
        // Both TJ_SEL bits (17 and 16) also mean the offset; one alone does not.
        assert_eq!(tctl_eighths((800 << 21) | (3 << 16)), 800 - 392);
        assert_eq!(tctl_eighths((800 << 21) | (1 << 16)), 800);
        // The low bits never leak into the value.
        assert_eq!(tctl_eighths((600 << 21) | 0x1F_FFF0 & !(0xB << 16)), 600);
    }

    /// 0x59B08 + 4n: bit 11 valid, bits 10:0 the value plus 49 °C.
    #[test]
    fn a_ccd_needs_its_valid_bit_and_takes_49_off() {
        // 45 °C: (45 + 49) * 8 = 752, with bit 11.
        assert_eq!(ccd_eighths(0x800 | 752), Some(45 * 8));
        // Without bit 11: no CCD in this slot.
        assert_eq!(ccd_eighths(752), None);
        assert_eq!(ccd_eighths(0), None);
        // 125 °C or more is cut, as LHM does.
        assert_eq!(ccd_eighths(0x800 | ((125 + 49) * 8)), None);
        assert_eq!(ccd_eighths(0x800 | ((124 + 49) * 8)), Some(124 * 8));
    }

    /// LHM's `((raw & 0xFFF) * 125 - 305000) / 1000` and k10temp's `(raw & 0x7FF) * 125 - 49000` (milli-degrees) agree
    /// on every valid register.
    #[test]
    fn lhm_and_k10temp_give_the_same_number() {
        for low in 0..0x800u32 {
            let raw = 0x800 | low;
            let lhm_milli = (raw & 0xFFF) as i64 * 125 - 305_000;
            let k10_milli = (raw & 0x7FF) as i64 * 125 - 49_000;
            assert_eq!(lhm_milli, k10_milli, "raw {raw:#x}");
            if let Some(e) = ccd_eighths(raw) {
                assert_eq!(e as i64 * 125, k10_milli, "raw {raw:#x}");
            }
        }
    }
}
