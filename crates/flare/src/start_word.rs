//! The word on the start screen: FLARE built from blocks that fall in once and pile up (issue #59, 2026-12-26).
//!
//! The window asks for one picture a step ([`crate::StartWord`]'s `frame`, a pure function of the step, the scale, the
//! icon and the theme), so a change of theme, icon or scale paints the word again at once, and nothing is painted while
//! none of them changes. `start.slint` counts the steps and stops at [`LAST_STEP`]. One picture and not 124 elements:
//! the blocks sit on whole device pixels at every scale, and the window draws one item.
//!
//! The colours are `flare_theme::word`'s.

use std::cell::RefCell;

use flare_theme::ansi::hex_to_rgb;
use flare_theme::word::{Ground, WordInk, ease, icon_parts, word_ink};
use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::StartWord;

/// The five letters, a row of blocks a line.
const LETTERS: [[&str; ROWS]; 5] = [
    [
        "111111", "110000", "110000", "111110", "110000", "110000", "110000",
    ],
    [
        "110000", "110000", "110000", "110000", "110000", "110000", "111111",
    ],
    [
        "011110", "110011", "110011", "111111", "110011", "110011", "110011",
    ],
    [
        "111110", "110011", "110011", "111110", "110110", "110011", "110011",
    ],
    [
        "111111", "110000", "110000", "111110", "110000", "110000", "111111",
    ],
];
/// How high the flame stands in each column, in blocks: its top one wears the low tone, the ones under it the high one.
const FEET: &[u8; COLS] = b"2300000321121032002302100320231121";
const COLS: usize = 34;
const ROWS: usize = 7;
/// A block is 9 by 11 css px on a grid of 10 by 12, so the word is 339 wide, as wide as the list under it.
const CELL_W: f32 = 10.0;
const CELL_H: f32 = 12.0;
/// The rows above the word a falling block is seen in.
const ABOVE: i32 = 3;

/// One step of the fall, in seconds (`start.slint`: the timer's 33 ms), and the step it ends at (`StartWord.last`).
const STEP_S: f64 = 0.033;
pub const LAST_STEP: i32 = 67;

/// One block of the word: its column and row, its row from the foot, the heat it rests at and its own small delay.
struct Block {
    x: usize,
    y: usize,
    up: usize,
    rest: f64,
    late: f64,
}

fn blocks() -> impl Iterator<Item = Block> {
    LETTERS.iter().enumerate().flat_map(|(i, letter)| {
        letter.iter().enumerate().flat_map(move |(y, row)| {
            row.bytes()
                .enumerate()
                .filter(|(_, on)| *on == b'1')
                .map(move |(j, _)| {
                    let (x, up) = (i * 7 + j, ROWS - 1 - y);
                    let flame = usize::from(FEET[x] - b'0');
                    let rest = match (up + 1).cmp(&flame) {
                        std::cmp::Ordering::Less => 1.0,
                        std::cmp::Ordering::Equal => 0.57,
                        std::cmp::Ordering::Greater => 0.0,
                    };
                    let late = ((x * 37 + y * 61 + x * y * 13) % 97) as f64 / 97.0;
                    Block {
                        x,
                        y,
                        up,
                        rest,
                        late,
                    }
                })
        })
    })
}

/// Where a block is at `step` and how hot: its row (it falls in whole rows), or none while it is not in yet.
fn placed(b: &Block, step: i32) -> Option<(i32, f64)> {
    let row = b.y as i32;
    if step >= LAST_STEP {
        return Some((row, b.rest));
    }
    let t = f64::from(step.max(0)) * STEP_S;
    let lands = 0.42 + b.up as f64 * 0.17 + b.x as f64 * 0.009 + b.late * 0.06;
    let fallen = (t - lands + 0.4) / 0.4;
    if fallen <= 0.08 {
        return None;
    }
    let after = t - lands;
    if after < 0.0 {
        let from = (10 - b.up) as f64;
        let above = ((1.0 - fallen.powf(1.5)) * from).ceil() as i32;
        let row = row - above;
        return (row >= -ABOVE).then_some((row, 0.0));
    }
    // It lands white hot and cools to the heat it rests at.
    let glow = 1.05 * (-after / 0.3).exp() - 0.06;
    Some((row, glow.max(b.rest * ease(0.0, 0.2, after))))
}

/// How many colours a block goes through between cold and hottest.
const HEATS: usize = 24;

/// The colours of the word on one theme, worked out once: each heat's, and whether it has the thin edge.
struct Ramp {
    heats: Vec<(Rgba8Pixel, bool)>,
    edge: Rgba8Pixel,
}

fn pixel(hex: &str) -> Rgba8Pixel {
    let [r, g, b] = hex_to_rgb(hex);
    Rgba8Pixel::new(r as u8, g as u8, b as u8, 255)
}

impl Ramp {
    fn new(ink: &WordInk) -> Self {
        Self {
            heats: (0..=HEATS)
                .map(|i| {
                    let c = ink.heated(i as f64 / HEATS as f64);
                    (pixel(&c), ink.edged(&c))
                })
                .collect(),
            edge: pixel(&ink.edge),
        }
    }

    fn at(&self, heat: f64) -> (Rgba8Pixel, bool) {
        self.heats[((heat.max(0.0) * HEATS as f64).round() as usize).min(HEATS)]
    }
}

/// The word at `step` on a clear ground, in device pixels. Every block starts on the grid's line and the gaps are all
/// alike, so at 1.25 the blocks differ by one pixel in width and never blur.
fn paint(ramp: &Ramp, step: i32, scale: f32) -> SharedPixelBuffer<Rgba8Pixel> {
    let gap = (scale.round() as i32).max(1);
    let line = (scale.floor() as i32).max(1);
    let col = |x: i32| (x as f32 * CELL_W * scale).round() as i32;
    let row = |y: i32| (y as f32 * CELL_H * scale).round() as i32;
    let top = row(-ABOVE);
    let (w, h) = (col(COLS as i32) - gap, row(ROWS as i32) - gap - top);
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w.max(1) as u32, h.max(1) as u32);
    let stride = buf.width() as usize;
    let px = buf.make_mut_slice();
    px.fill(Rgba8Pixel::new(0, 0, 0, 0));
    let mut fill = |x0: i32, y0: i32, x1: i32, y1: i32, c: Rgba8Pixel| {
        for y in y0..y1 {
            let at = y as usize * stride;
            px[at + x0 as usize..at + x1 as usize].fill(c);
        }
    };
    for b in blocks() {
        let Some((y, heat)) = placed(&b, step) else {
            continue;
        };
        let x = b.x as i32;
        let (x0, x1) = (col(x), col(x + 1) - gap);
        let (y0, y1) = (row(y) - top, row(y + 1) - gap - top);
        let (c, edged) = ramp.at(heat);
        if edged {
            fill(x0, y0, x1, y1, ramp.edge);
            fill(x0 + line, y0 + line, x1 - line, y1 - line, c);
        } else {
            fill(x0, y0, x1, y1, c);
        }
    }
    buf
}

fn hex(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c.red(), c.green(), c.blue())
}

/// The word's colours for an icon's stored word on the window's own ground and text colour.
pub fn ink_of(icon: &str, ground: Color, text: Color, light: bool) -> WordInk {
    let (ground, text) = (hex(ground), hex(text));
    word_ink(
        icon_parts(icon),
        Ground {
            ground: &ground,
            text: &text,
            light,
        },
    )
}

/// What a ramp was made for: the icon, the ground, the text and the mode.
type RampKey = (String, Color, Color, bool);

thread_local! {
    /// The colours last worn, so a step of the fall only paints.
    static RAMP: RefCell<Option<(RampKey, Ramp)>> = const { RefCell::new(None) };
}

/// Hands the window the word's painter. Each window (and each test's preview) is wired once.
pub fn wire(word: &StartWord<'_>) {
    word.on_frame(|step, scale, icon, ground, text, light| {
        crate::diag_ctl::timed("start_word", || {
            let key = (icon.to_string(), ground, text, light);
            RAMP.with(|slot| {
                let mut slot = slot.borrow_mut();
                if slot.as_ref().is_none_or(|(have, _)| *have != key) {
                    let ramp = Ramp::new(&ink_of(&key.0, ground, text, light));
                    *slot = Some((key, ramp));
                }
                let ramp = &slot.as_ref().expect("just filled").1;
                Image::from_rgba8(paint(ramp, step, scale))
            })
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const GROUND: Color = Color::from_rgb_u8(0x17, 0x17, 0x17);
    const TEXT: Color = Color::from_rgb_u8(0xde, 0xda, 0xcf);
    const PAPER: Color = Color::from_rgb_u8(0xf6, 0xf4, 0xee);
    const INK: Color = Color::from_rgb_u8(0x11, 0x11, 0x11);

    fn ramp(icon: &str) -> Ramp {
        Ramp::new(&ink_of(icon, GROUND, TEXT, false))
    }

    fn at(b: &SharedPixelBuffer<Rgba8Pixel>, x: i32, y: i32) -> Rgba8Pixel {
        b.as_slice()[(y as u32 * b.width() + x as u32) as usize]
    }

    #[test]
    fn every_icon_of_the_picker_has_its_own_colours_from_its_artwork() {
        for icon in flare_settings::app_icon::APP_ICONS {
            let (_, parts) = flare_theme::word::ICON_PARTS
                .iter()
                .find(|(id, _)| *id == icon.id)
                .unwrap_or_else(|| panic!("{} has no colours for the word", icon.id));
            // Each colour is really in the picture (the gradients' stops, or a place between two).
            let rgba = crate::app_icon::render_rgba(icon.id, 256).expect("the icon draws");
            let svg = String::from_utf8_lossy(crate::app_icon::svg(icon.id)).to_lowercase();
            for c in [parts.plate, parts.low, parts.high] {
                let want = hex_to_rgb(c);
                let drawn = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[3] == 255)
                    .any(|p| (0..3).all(|i| (f64::from(p[i]) - want[i]).abs() <= 6.0));
                assert!(
                    drawn || svg.contains(c),
                    "{}: {c} is not in the artwork",
                    icon.id
                );
            }
        }
        assert_eq!(
            flare_theme::word::ICON_PARTS.len(),
            flare_settings::app_icon::APP_ICONS.len()
        );
    }

    #[test]
    fn the_word_is_as_wide_as_the_list() {
        let b = paint(&ramp("original"), LAST_STEP, 1.0);
        // Three rows of room above the 83 px of the word.
        assert_eq!((b.width(), b.height()), (339, 83 + 36));
        assert_eq!(blocks().count(), 124);
    }

    /// At every scale a block is one flat colour on whole pixels, and the gaps between blocks are all as wide.
    #[test]
    fn the_blocks_are_crisp_and_the_gaps_alike_at_every_scale() {
        let r = ramp("original");
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0] {
            let b = paint(&r, LAST_STEP, scale);
            let known: Vec<Rgba8Pixel> = r.heats.iter().map(|(c, _)| *c).collect();
            assert!(
                b.as_slice().iter().all(|p| p.a == 0 || known.contains(p)),
                "scale {scale}: a blended pixel"
            );
            // The top bar of the F and the left side of the L: runs of blocks and gaps.
            let gap = (scale.round() as i32).max(1);
            let runs = |line: Vec<bool>| {
                let mut out: Vec<(bool, i32)> = Vec::new();
                for on in line {
                    match out.last_mut() {
                        Some((was, n)) if *was == on => *n += 1,
                        _ => out.push((on, 1)),
                    }
                }
                out
            };
            let y = (36.0 * scale).round() as i32 + 2;
            let bar = runs(
                (0..(59.0 * scale) as i32)
                    .map(|x| at(&b, x, y).a == 255)
                    .collect(),
            );
            let x = (70.0 * scale).round() as i32 + 2;
            let side = runs(
                ((36.0 * scale).round() as i32..b.height() as i32)
                    .map(|y| at(&b, x, y).a == 255)
                    .collect(),
            );
            assert_eq!(bar.iter().filter(|(on, _)| *on).count(), 6, "scale {scale}");
            assert_eq!(
                side.iter().filter(|(on, _)| *on).count(),
                7,
                "scale {scale}"
            );
            for (runs, cell) in [(&bar[..bar.len() - 1], CELL_W), (&side[..], CELL_H)] {
                for (on, n) in runs {
                    if *on {
                        let want = cell * scale - gap as f32;
                        assert!(
                            (*n as f32 - want).abs() < 1.0,
                            "scale {scale}: a block of {n}"
                        );
                    } else {
                        assert_eq!(*n, gap, "scale {scale}: a gap");
                    }
                }
            }
        }
    }

    #[test]
    fn the_fall_starts_empty_piles_up_from_the_foot_and_ends_in_the_word() {
        let landed = |step: i32| {
            blocks()
                .filter(|b| placed(b, step).is_some_and(|(row, _)| row == b.y as i32))
                .count()
        };
        assert!(
            blocks().all(|b| placed(&b, 0).is_none()),
            "nothing at first"
        );
        let mut before = 0;
        for step in 0..=LAST_STEP {
            let now = landed(step);
            assert!(now >= before, "a block left the word at step {step}");
            before = now;
        }
        assert_eq!(before, 124);
        // The foot lands before the top.
        let mid = 30;
        assert!(
            blocks()
                .filter(|b| b.up == 0)
                .all(|b| placed(&b, mid).is_some_and(|p| p.0 == 6))
        );
        assert!(
            blocks()
                .filter(|b| b.up == 6)
                .all(|b| placed(&b, mid).is_none_or(|p| p.0 < 0))
        );
    }

    /// The last step changes nothing the eye can see: the word has cooled before the steps end.
    #[test]
    fn the_word_is_at_rest_when_the_steps_end() {
        for icon in ["original", "hazard-reverse", "daybreak"] {
            let r = ramp(icon);
            let (a, b) = (paint(&r, LAST_STEP - 1, 1.0), paint(&r, LAST_STEP, 1.0));
            assert!(a.as_slice() == b.as_slice(), "{icon}: the last step jumps");
        }
    }

    #[test]
    fn a_yellow_block_on_a_light_theme_has_its_edge() {
        let r = Ramp::new(&ink_of("high-voltage", PAPER, INK, true));
        for scale in [1.0_f32, 1.5, 2.0] {
            let b = paint(&r, LAST_STEP, scale);
            // The foot of the F: its first block is the high tone.
            let y = (108.0 * scale).round() as i32;
            assert_eq!(at(&b, 0, y), r.edge, "scale {scale}: the edge");
            let inside = (4.0 * scale) as i32;
            assert_eq!(
                at(&b, inside, y + inside),
                pixel("#ffff00"),
                "scale {scale}"
            );
        }
    }

    /// One step is painted well inside its 33 ms, even in a debug build at 200 percent (it prints the time).
    #[test]
    fn a_step_paints_fast() {
        let r = ramp("original");
        let from = std::time::Instant::now();
        for step in 0..=LAST_STEP {
            let _ = paint(&r, step, 2.0);
        }
        let each = from.elapsed() / (LAST_STEP as u32 + 1);
        println!("one step at 200 percent: {each:?}");
        assert!(each < std::time::Duration::from_millis(33), "{each:?}");
    }
}
