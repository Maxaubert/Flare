use super::*;
use crate::tape::{self, chip_look, paint as tape_paint};

/// Every look but the blob.
const FORMS: [ChipLook; 8] = [
    ChipLook::Lava,
    ChipLook::Pill,
    ChipLook::Triad,
    ChipLook::Duotone,
    ChipLook::Obsidian,
    ChipLook::Halo,
    ChipLook::Beads,
    ChipLook::Ring,
];
const SCALES: [f32; 8] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0];

fn listening(kind: ChipLook, level: f32, now_ms: f64) -> BlobLook {
    chip_look(
        kind,
        ChipFace::Listening,
        false,
        &BlobLevel::steady(level),
        now_ms,
        0.0,
        false,
    )
}

fn face(kind: ChipFace, look: ChipLook, face_ms: f64) -> BlobLook {
    chip_look(
        look,
        kind,
        false,
        &BlobLevel::new(),
        10_000.0 + face_ms,
        face_ms,
        false,
    )
}

/// Alpha's bounding box (alpha over `min`), in css px about the centre: (left, top, right, bottom).
fn bbox(p: &Painted, scale: f32, min: u8) -> (f32, f32, f32, f32) {
    let h = p.side as f32 / 2.0;
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..p.side {
        for x in 0..p.side {
            if p.rgba[((y * p.side + x) * 4 + 3) as usize] > min {
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
            }
        }
    }
    (
        (x0 as f32 - h) / scale,
        (y0 as f32 - h) / scale,
        (x1 as f32 - h) / scale,
        (y1 as f32 - h) / scale,
    )
}

/// The opaque body's centre of mass (alpha over 200), css px from the centre.
fn centroid(p: &Painted, scale: f32) -> (f32, f32) {
    let h = p.side as f32 / 2.0;
    let (mut sx, mut sy, mut n) = (0.0f64, 0.0f64, 0.0f64);
    for y in 0..p.side {
        for x in 0..p.side {
            if p.rgba[((y * p.side + x) * 4 + 3) as usize] > 200 {
                sx += f64::from(x as f32 + 0.5 - h);
                sy += f64::from(y as f32 + 0.5 - h);
                n += 1.0;
            }
        }
    }
    ((sx / n) as f32 / scale, (sy / n) as f32 / scale)
}

/// The body's width across (alpha over 200).
fn width(p: &Painted, scale: f32) -> f32 {
    let b = bbox(p, scale, 200);
    (b.2 - b.0).max(b.3 - b.1)
}

/// The mockup's near-white: alpha over 230 and every channel over 225.
fn near_white(p: &Painted) -> usize {
    p.rgba
        .chunks(4)
        .filter(|c| {
            c[3] > 230 && {
                // Un-premultiply.
                let a = f32::from(c[3]) / 255.0;
                (0..3).all(|j| f32::from(c[j]) / a > 225.0)
            }
        })
        .count()
}

#[test]
fn the_look_ids_read_back_and_anything_else_is_the_blob() {
    for l in ChipLook::ALL {
        assert_eq!(ChipLook::of_id(l.id()), l);
    }
    assert_eq!(ChipLook::of_id(""), ChipLook::Blob);
    assert_eq!(ChipLook::of_id("LAVA"), ChipLook::Blob);
    assert_eq!(ChipLook::of_id("sun"), ChipLook::Blob);
    assert_eq!(ChipLook::default(), ChipLook::Blob);
    assert_eq!(
        ChipLook::ALL.map(ChipLook::name),
        [
            "Swelling blob",
            "Lava",
            "Living pill",
            "Triad",
            "Duotone",
            "Obsidian",
            "Halo",
            "Beads",
            "Breathing ring"
        ]
    );
    // A form's slot sits high enough in a tab that its square ends on the foot.
    for l in FORMS {
        assert_eq!(l.tab_lift() + tape::SLOT / 2.0, l.cap());
        assert!(
            l.reach() > 60.0 && l.reach() < l.cap() + tape::SLOT / 2.0,
            "{l:?}"
        );
        assert!(l.flat_cap() < l.cap(), "{l:?}");
    }
    assert_eq!(ChipLook::Lava.cap(), tape::FORM_CAP);
    assert_eq!(ChipLook::Pill.cap(), tape::FORM_CAP);
    assert_eq!(ChipLook::Blob.tab_lift(), 16.0);
    assert_eq!(ChipLook::Blob.reach(), tape::REACH);
}

/// The loudest body's width by its opaque alpha: round 4's 125 to 160 px, round 5's (the page's `24 + 50 * level`, so a
/// little wider) 125 to 170.
fn loud_range(kind: ChipLook) -> std::ops::RangeInclusive<f32> {
    if matches!(kind, ChipLook::Lava | ChipLook::Pill) {
        125.0..=160.0
    } else {
        125.0..=170.0
    }
}

#[test]
fn each_form_grows_with_the_level_from_a_48px_drop_to_about_140px() {
    for kind in FORMS {
        let mut last = 0.0;
        let mut widths = Vec::new();
        for k in 0..=10 {
            let lv = k as f32 / 10.0;
            let w = (0..6)
                .map(|j| {
                    let b = listening(kind, lv, 1000.0 + 517.0 * f64::from(j));
                    width(&tape_paint(&b, false, 1.0, kind.cap()), 1.0)
                })
                .sum::<f32>()
                / 6.0;
            assert!(w >= last - 2.0, "{kind:?} level {lv}: {w} after {last}");
            last = w;
            widths.push(w);
        }
        assert!(
            (40.0..=58.0).contains(&widths[0]),
            "{kind:?} silent: {}",
            widths[0]
        );
        assert!(
            loud_range(kind).contains(&widths[10]),
            "{kind:?} loud: {}",
            widths[10]
        );
    }
}

#[test]
fn each_form_keeps_its_centre_on_the_anchor_within_2px() {
    for kind in FORMS {
        for k in 0..=5 {
            let lv = k as f32 / 5.0;
            for j in 0..12 {
                let b = listening(kind, lv, 333.0 * f64::from(j) + 41.0);
                let p = tape_paint(&b, false, 1.0, kind.cap());
                let (cx, cy) = centroid(&p, 1.0);
                assert!(
                    cx.abs() <= 2.0 && cy.abs() <= 2.0,
                    "{kind:?} level {lv} frame {j}: centre ({cx}, {cy})"
                );
            }
        }
    }
}

#[test]
fn no_form_has_a_white_centre() {
    for kind in FORMS {
        for light in [false, true] {
            let mut looks: Vec<BlobLook> = (0..=4)
                .map(|k| listening(kind, k as f32 / 4.0, 1234.0))
                .collect();
            for f in [ChipFace::Working, ChipFace::Kept] {
                looks.push(face(f, kind, 600.0));
            }
            for ms in [0.0, 150.0, 300.0, 500.0, 800.0] {
                looks.push(face(ChipFace::Done, kind, ms));
                looks.push(face(ChipFace::Error, kind, ms));
            }
            for b in looks {
                let p = tape_paint(&b, light, 2.0, kind.cap());
                assert_eq!(near_white(&p), 0, "{kind:?} {:?} lv {}", b.face, b.lv);
            }
        }
    }
}

#[test]
fn each_form_has_a_soft_edge_and_is_clear_outside() {
    for kind in FORMS {
        for scale in SCALES {
            let b = listening(kind, 0.6, 900.0);
            let p = tape_paint(&b, false, scale, kind.cap());
            assert_eq!(p.side % 2, 0);
            // The square's rim is clear all round.
            for i in 0..p.side {
                for (x, y) in [(i, 0), (i, p.side - 1), (0, i), (p.side - 1, i)] {
                    assert_eq!(
                        p.rgba[((y * p.side + x) * 4 + 3) as usize],
                        0,
                        "{kind:?} scale {scale}: ink at the rim ({x}, {y})"
                    );
                }
            }
            // Along the middle row, coming in from the right, the alpha rises through the edge in several steps (no
            // hard border): at least 2 css px from 40 up to 220. (From the rim, so a halo's open middle is no edge.)
            let row = p.side / 2;
            let a = |x: u32| p.rgba[((row * p.side + x) * 4 + 3) as usize];
            let outer = (0..p.side).rev().find(|&x| a(x) >= 40).unwrap();
            let inner = (0..p.side).rev().find(|&x| a(x) >= 220).unwrap();
            let soft = (outer - inner) as f32 / scale;
            assert!(soft >= 2.0, "{kind:?} scale {scale}: edge {soft} px");
        }
    }
}

#[test]
fn done_is_mint_with_a_check_whole_400ms_before_the_leave() {
    for kind in FORMS {
        let whole_ms = 1000.0 * (0.6 / DONE_SPEED);
        assert!(whole_ms + tape::GLYPH_WHOLE_MS <= tape::LEAVE_MS as f64);
        let b = face(ChipFace::Done, kind, whole_ms);
        assert_eq!(b.gp, 1.0);
        assert_eq!(b.palette, MINT);
        assert!(face(ChipFace::Done, kind, 0.0).gp == 0.0);
        // A mark in the glyph's ink (dark glass, or Obsidian's pale tint) in the middle of a mint body.
        let p = tape_paint(&b, false, 2.0, kind.cap());
        assert!(ink_in_middle(&p, &b, 2.0, 12.0) > 20, "{kind:?}: no check");
        assert!(minty(&p) > 1000, "{kind:?}: not mint");
        // Before the check draws there is no mark.
        let b0 = face(ChipFace::Done, kind, 0.0);
        let p0 = tape_paint(&b0, false, 2.0, kind.cap());
        assert_eq!(ink_in_middle(&p0, &b0, 2.0, 12.0), 0, "{kind:?}");
        // The check is what changes: the same frame without it differs in the middle.
        let bare = BlobLook { gp: 0.0, ..b };
        assert!(
            changed_in_middle(&p, &tape_paint(&bare, false, 2.0, kind.cap()), 2.0, 12.0) > 20,
            "{kind:?}"
        );
    }
}

#[test]
fn an_error_is_ember_red_with_a_mark_and_a_short_shake() {
    for kind in FORMS {
        let b = face(ChipFace::Error, kind, 900.0);
        assert_eq!(b.palette, EMBER);
        let p = tape_paint(&b, false, 2.0, kind.cap());
        assert!(ink_in_middle(&p, &b, 2.0, 12.0) > 20, "{kind:?}");
        assert!(reddish(&p) > 1000, "{kind:?}");
        // It shakes at first, then settles.
        let early = (0..20)
            .map(|k| face(ChipFace::Error, kind, f64::from(k) * 16.0).dx.abs())
            .fold(0.0f32, f32::max);
        assert!(early > 1.5 && early <= 6.0, "{early}");
        assert!(face(ChipFace::Error, kind, 1500.0).dx.abs() < 0.05);
    }
}

#[test]
fn working_turns_with_dots_and_kept_fades_its_clipboard_in() {
    for kind in FORMS {
        let a = face(ChipFace::Working, kind, 0.0);
        let b = chip_look(
            kind,
            ChipFace::Working,
            false,
            &BlobLevel::new(),
            10_400.0,
            0.0,
            false,
        );
        let cap = kind.cap();
        assert_ne!(
            tape_paint(&a, false, 1.0, cap),
            tape_paint(&b, false, 1.0, cap)
        );
        assert!(
            ink_in_middle(&tape_paint(&a, false, 2.0, cap), &a, 2.0, 14.0) > 10,
            "{kind:?}: no dots"
        );
        assert_eq!(face(ChipFace::Kept, kind, 0.0).gp, 0.0);
        let kept = face(ChipFace::Kept, kind, 900.0);
        assert_eq!(kept.gp, 1.0);
        let p = tape_paint(&kept, false, 2.0, cap);
        assert!(
            ink_in_middle(&p, &kept, 2.0, 14.0) > 20,
            "{kind:?}: no clipboard"
        );
        let bare = BlobLook { gp: 0.0, ..kept };
        assert!(changed_in_middle(&p, &tape_paint(&bare, false, 2.0, cap), 2.0, 14.0) > 20);
    }
}

/// The Living pill and Beads show a small dark mic in silence that fades as the voice rises; the others show no mark
/// while listening (Obsidian's middle is its dark glass with lights in it, so there is no mark to look for).
#[test]
fn the_pill_and_beads_show_a_dark_mic_in_silence_that_fades_with_the_voice() {
    for kind in FORMS {
        let cap = kind.cap();
        let quiet = tape_paint(&listening(kind, 0.0, 500.0), false, 2.0, cap);
        let loud = tape_paint(&listening(kind, 0.8, 500.0), false, 2.0, cap);
        if matches!(kind, ChipLook::Pill | ChipLook::Beads) {
            assert!(dark_in_middle(&quiet, 2.0, 10.0) > 20, "{kind:?}");
            assert_eq!(dark_in_middle(&loud, 2.0, 10.0), 0, "{kind:?}");
        } else if kind != ChipLook::Obsidian {
            assert_eq!(dark_in_middle(&quiet, 2.0, 10.0), 0, "{kind:?}");
        }
    }
}

#[test]
fn reduced_motion_holds_each_form_still_and_shows_the_level_by_opacity() {
    for kind in FORMS {
        let at = |level: f32, ms: f64| {
            chip_look(
                kind,
                ChipFace::Listening,
                false,
                &BlobLevel::steady(level),
                ms,
                0.0,
                true,
            )
        };
        let a = at(0.7, 0.0);
        let b = at(0.7, 5555.0);
        assert_eq!(a, b, "still");
        assert_eq!(
            tape_paint(&a, false, 1.5, kind.cap()),
            tape_paint(&b, false, 1.5, kind.cap())
        );
        assert_eq!(at(0.0, 0.0).lv, at(1.0, 0.0).lv, "no swell");
        assert!(at(1.0, 0.0).fade > at(0.0, 0.0).fade);
        let err = chip_look(
            kind,
            ChipFace::Error,
            false,
            &BlobLevel::new(),
            3.0,
            3.0,
            true,
        );
        assert_eq!(err.dx, 0.0, "no shake");
        let done = chip_look(
            kind,
            ChipFace::Done,
            false,
            &BlobLevel::new(),
            0.0,
            0.0,
            true,
        );
        assert_eq!(done.gp, 1.0, "the check whole at once");
    }
}

#[test]
fn the_blob_look_is_unchanged_by_the_forms() {
    let l = BlobLevel::steady(0.5);
    let a = chip_look(
        ChipLook::Blob,
        ChipFace::Listening,
        false,
        &l,
        700.0,
        0.0,
        false,
    );
    let b = tape::blob_look(ChipFace::Listening, false, &l, 700.0, 0.0, false);
    assert_eq!(a, b);
    assert_eq!(a.kind, ChipLook::Blob);
}

/// Dark pixels (every channel under 90, alpha over 200) within `r` css px of the centre.
fn dark_in_middle(p: &Painted, scale: f32, r: f32) -> usize {
    let h = p.side as f32 / 2.0;
    let mut n = 0;
    for y in 0..p.side {
        for x in 0..p.side {
            let (dx, dy) = ((x as f32 + 0.5 - h) / scale, (y as f32 + 0.5 - h) / scale);
            if dx * dx + dy * dy > r * r {
                continue;
            }
            let o = ((y * p.side + x) * 4) as usize;
            let c = &p.rgba[o..o + 4];
            if c[3] > 200 && c[0] < 90 && c[1] < 90 && c[2] < 90 {
                n += 1;
            }
        }
    }
    n
}

/// Pale pixels (every channel over 85, alpha over 200) within `r` css px of the centre: Obsidian's and an open Halo's
/// glyph ink.
fn pale_in_middle(p: &Painted, scale: f32, r: f32) -> usize {
    in_middle(p, scale, r, |c| {
        c[3] > 200 && c[0] > 85 && c[1] > 85 && c[2] > 85
    })
}

/// The glyph's ink within `r` css px: dark glass, or the pale tint where the look draws one.
fn ink_in_middle(p: &Painted, b: &BlobLook, scale: f32, r: f32) -> usize {
    if glyph_is_dark(b) {
        dark_in_middle(p, scale, r)
    } else {
        pale_in_middle(p, scale, r)
    }
}

/// Pixels within `r` css px whose colour differs by more than 60 (summed) between two paints of one size.
fn changed_in_middle(p: &Painted, q: &Painted, scale: f32, r: f32) -> usize {
    assert_eq!(p.side, q.side);
    in_middle_at(p, scale, r, |o| {
        let d: i32 = (0..3)
            .map(|j| (i32::from(p.rgba[o + j]) - i32::from(q.rgba[o + j])).abs())
            .sum();
        d > 60
    })
}

fn in_middle(p: &Painted, scale: f32, r: f32, f: impl Fn(&[u8]) -> bool) -> usize {
    in_middle_at(p, scale, r, |o| f(&p.rgba[o..o + 4]))
}

/// Counts the pixels within `r` css px of the centre whose byte offset passes `f`.
fn in_middle_at(p: &Painted, scale: f32, r: f32, f: impl Fn(usize) -> bool) -> usize {
    let h = p.side as f32 / 2.0;
    let mut n = 0;
    for y in 0..p.side {
        for x in 0..p.side {
            let (dx, dy) = ((x as f32 + 0.5 - h) / scale, (y as f32 + 0.5 - h) / scale);
            if dx * dx + dy * dy <= r * r && f(((y * p.side + x) * 4) as usize) {
                n += 1;
            }
        }
    }
    n
}

fn minty(p: &Painted) -> usize {
    p.rgba
        .chunks(4)
        .filter(|c| c[3] > 200 && c[1] > c[0].saturating_add(40))
        .count()
}

fn reddish(p: &Painted) -> usize {
    p.rgba
        .chunks(4)
        .filter(|c| c[3] > 200 && c[0] > c[1].saturating_add(60))
        .count()
}

/// Paint cost at the largest size and scale 2.0, in ms per frame. Run in release:
/// `cargo test -p flare-dictation --release --lib form::tests::paint_cost -- --ignored --nocapture`.
#[test]
#[ignore = "a timing, run by hand in release"]
fn paint_cost() {
    for kind in ChipLook::ALL {
        let cap = kind.cap();
        let mut worst = 0.0f64;
        for lv in [0.0f32, 0.5, 1.0] {
            let n = 200;
            let start = std::time::Instant::now();
            for k in 0..n {
                let b = listening(kind, lv, 16.0 * f64::from(k));
                std::hint::black_box(tape_paint(&b, true, 2.0, cap));
            }
            let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            println!("{kind:?} level {lv}: {ms:.3} ms per frame at scale 2.0");
            worst = worst.max(ms);
        }
        println!("{kind:?} worst: {worst:.3} ms");
    }
}

/// Writes the previews beside the mockup: each look silent, talking, loud and in every state, over the mockup's
/// dark and light grounds, at scale 2.0. Run by hand:
/// `cargo test -p flare-dictation --lib form::tests::write_previews -- --ignored`.
#[test]
#[ignore = "writes PNGs into docs/, run by hand"]
fn write_previews() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/mockups/2026-12-17-chip-round4/rust-previews");
    std::fs::create_dir_all(&dir).unwrap();
    let scale = 2.0f32;
    type Shot = Box<dyn Fn(ChipLook) -> BlobLook>;
    let shots: Vec<(&str, Shot)> = vec![
        ("silent", Box::new(|k| listening(k, 0.03, 2000.0))),
        ("talking", Box::new(|k| listening(k, 0.45, 2000.0))),
        ("loud", Box::new(|k| listening(k, 0.95, 2000.0))),
        ("working", Box::new(|k| face(ChipFace::Working, k, 0.0))),
        ("done", Box::new(|k| face(ChipFace::Done, k, 600.0))),
        ("error", Box::new(|k| face(ChipFace::Error, k, 900.0))),
        ("kept", Box::new(|k| face(ChipFace::Kept, k, 900.0))),
    ];
    for kind in ChipLook::ALL {
        let cap = kind.cap();
        let tile = (2.0 * cap.max(tape::FORM_CAP) * scale) as u32;
        let (w, h) = (tile * shots.len() as u32, tile * 2);
        let mut sheet = vec![0u8; (w * h * 4) as usize];
        for (i, (name, make)) in shots.iter().enumerate() {
            for (row, (light, ground)) in
                [(false, [0x0cu8, 0x0c, 0x0e]), (true, [0xf6, 0xf5, 0xf1])]
                    .iter()
                    .enumerate()
            {
                let b = if kind == ChipLook::Blob {
                    // The blob's own scenes.
                    let f = make(ChipLook::Lava);
                    chip_look(
                        ChipLook::Blob,
                        f.face,
                        false,
                        &BlobLevel::steady(f.voice),
                        10_000.0,
                        600.0,
                        false,
                    )
                } else {
                    make(kind)
                };
                let p = tape_paint(&b, *light, scale, cap);
                let mut img = vec![0u8; (tile * tile * 4) as usize];
                let off = (tile - p.side) / 2;
                for y in 0..tile {
                    for x in 0..tile {
                        let o = ((y * tile + x) * 4) as usize;
                        let (mut c, mut a) = ([0.0f32; 3], 0.0f32);
                        if x >= off && y >= off && x - off < p.side && y - off < p.side {
                            let q = (((y - off) * p.side + (x - off)) * 4) as usize;
                            a = f32::from(p.rgba[q + 3]) / 255.0;
                            c = [
                                f32::from(p.rgba[q]),
                                f32::from(p.rgba[q + 1]),
                                f32::from(p.rgba[q + 2]),
                            ];
                        }
                        for j in 0..3 {
                            img[o + j] = (c[j] + f32::from(ground[j]) * (1.0 - a)).round() as u8;
                        }
                        img[o + 3] = 255;
                        let so = (((row as u32 * tile + y) * w + i as u32 * tile + x) * 4) as usize;
                        sheet[so..so + 4].copy_from_slice(&img[o..o + 4]);
                    }
                }
                let ground_name = if *light { "light" } else { "dark" };
                save(
                    &dir.join(format!("{}-{name}-{ground_name}.png", kind.id())),
                    &img,
                    tile,
                    tile,
                );
            }
        }
        save(&dir.join(format!("{}-sheet.png", kind.id())), &sheet, w, h);
    }
}

fn save(path: &std::path::Path, rgba: &[u8], w: u32, h: u32) {
    let file = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

/// Measures each form's extents at its loudest over many frames (css px): the opaque body's width and its reach up
/// and down, and the ink's reach (alpha over 2). Run by hand:
/// `cargo test -p flare-dictation --release --lib form::tests::measure -- --ignored --nocapture`.
#[test]
#[ignore = "a measure, run by hand"]
fn measure() {
    for kind in FORMS {
        let (mut w_sum, mut w_max, mut up, mut ink, mut side, mut flat) =
            (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let n = 60;
        for j in 0..n {
            for lv in [0.9f32, 1.0] {
                let b = listening(kind, lv, 97.0 * f64::from(j) + 13.0);
                let p = tape_paint(&b, false, 1.0, 160.0);
                let bb = bbox(&p, 1.0, 200);
                let w = bb.2 - bb.0;
                w_sum += w;
                w_max = w_max.max(w);
                up = up.max(-bb.1);
                let f = bbox(&p, 1.0, 40);
                flat = flat.max((-f.0).max(f.2).max(-f.1).max(f.3));
                let i = bbox(&p, 1.0, 2);
                ink = ink.max(-i.1).max(i.3);
                side = side.max(-i.0).max(i.2);
            }
        }
        let silent: f32 = (0..6)
            .map(|j| {
                width(
                    &tape_paint(
                        &listening(kind, 0.0, 300.0 * f64::from(j)),
                        false,
                        1.0,
                        160.0,
                    ),
                    1.0,
                )
            })
            .sum::<f32>()
            / 6.0;
        println!(
            "{kind:?}: silent {silent:.1}, loud width avg {:.1} max {w_max:.1}, body up {up:.1}, alpha>40 half {flat:.1}, ink up/down {ink:.1}, ink side {side:.1}",
            w_sum / (2.0 * n as f32)
        );
    }
}
