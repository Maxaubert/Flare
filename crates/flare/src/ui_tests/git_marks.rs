//! The git marks after a session's name in the sidebar (rule 1532), headless: they draw on line 1 right after the name,
//! the pull request red when its checks failed and purple when merged; a narrow row drops whole marks, least urgent
//! first, and keeps the name; a collapsed sidebar draws none.

use slint::{ModelRc, VecModel};

use crate::git_marks::{RANK_FAILED, RANK_MERGED, RANK_PR};
use crate::ui_harness::{Frame, Harness};
use crate::{TabRow, TabSidebarPreview};

const SCALES: [f32; 3] = [1.0, 1.5, 2.0];

/// GitInk.failed on a dark theme (#e5484d) and GitInk.merged (#b48cff), loosely.
fn red(p: [u8; 4]) -> bool {
    p[0] > 170 && p[1] < 120 && p[2] < 120
}

fn purple(p: [u8; 4]) -> bool {
    p[0] > 130 && p[1] > 100 && p[1] < 175 && p[2] > 200
}

fn row(label: &str, push: &str, pr: &str, tone: i32, rank: i32) -> TabRow {
    TabRow {
        id: "t0".into(),
        label: label.into(),
        tip: "C:\\work\\flare".into(),
        folder: "~\\work\\flare".into(),
        kept: true,
        prog: -1.0,
        git_push: push.into(),
        git_pr: pr.into(),
        git_pr_tone: tone,
        git_pr_rank: rank,
        ..TabRow::default()
    }
}

fn sidebar(s: f32, width: f32, r: TabRow, collapsed: bool) -> Harness<TabSidebarPreview> {
    let h = Harness::new(s, 700, 300, || {
        TabSidebarPreview::new().expect("the preview builds")
    });
    h.comp.set_side_width(width);
    h.comp.set_collapsed(collapsed);
    h.comp.set_revealed(collapsed);
    h.comp.set_rows(ModelRc::new(VecModel::from(vec![r])));
    h.advance(0);
    h.advance(400);
    h
}

/// The box of the pixels that pass `f`, over the whole frame.
fn ink(f: &Frame, test: impl Fn([u8; 4]) -> bool) -> Option<(u32, u32, u32, u32)> {
    f.bbox_where(0, 0, f.w, f.h, test)
}

#[test]
fn a_failed_pr_draws_red_on_line_one_after_the_name() {
    for s in SCALES {
        let f = sidebar(
            s,
            260.0,
            row("flare", "\u{2191}2", "#77", 1, RANK_FAILED),
            false,
        )
        .render();
        let (x0, ..) = ink(&f, red).unwrap_or_else(|| panic!("scale {s}: no red mark"));
        // Past the icon band and the name ("flare" is about 30 css px from x 64), and close after it (take A).
        assert!(
            x0 as f32 > (64.0 + 30.0) * s,
            "scale {s}: red starts at {x0}"
        );
        assert!(
            (x0 as f32) < (64.0 + 100.0) * s,
            "scale {s}: red starts at {x0}"
        );
    }
}

#[test]
fn a_merged_pr_draws_purple() {
    for s in SCALES {
        let f = sidebar(s, 260.0, row("flare", "", "#19", 2, RANK_MERGED), false).render();
        assert!(ink(&f, purple).is_some(), "scale {s}: no purple mark");
        assert!(ink(&f, red).is_none(), "scale {s}");
    }
}

#[test]
fn an_open_pr_is_neither_red_nor_purple() {
    let f = sidebar(1.0, 260.0, row("flare", "", "#386", 0, RANK_PR), false).render();
    assert!(ink(&f, red).is_none());
    assert!(ink(&f, purple).is_none());
}

#[test]
fn a_narrow_row_keeps_the_failed_pr_over_the_push_and_drops_all_before_the_name() {
    // At 175 the name column is about 67 px: "flare" leaves room for one mark, so the most urgent one stays.
    let label = "flare";
    for s in SCALES {
        let roomy = sidebar(
            s,
            260.0,
            row(label, "\u{2191}12", "#77", 1, RANK_FAILED),
            false,
        )
        .render();
        let narrow = sidebar(
            s,
            175.0,
            row(label, "\u{2191}12", "#77", 1, RANK_FAILED),
            false,
        )
        .render();
        let (rx0, ..) = ink(&roomy, red).unwrap_or_else(|| panic!("scale {s}: no red when roomy"));
        let (nx0, ..) =
            ink(&narrow, red).unwrap_or_else(|| panic!("scale {s}: the failed PR dropped"));
        // With the push gone, the red number moves left into the push's place.
        assert!(nx0 < rx0, "scale {s}: {nx0} vs {rx0}");
        // A name that fills the row leaves no room: no mark at all, never a cut one.
        let long = "a-very-long-session-name-that-fills-the-row";
        let full = sidebar(
            s,
            175.0,
            row(long, "\u{2191}12", "#77", 1, RANK_FAILED),
            false,
        )
        .render();
        assert!(
            ink(&full, red).is_none(),
            "scale {s}: a mark beside a full name"
        );
    }
}

#[test]
fn a_collapsed_sidebar_draws_no_marks() {
    let f = sidebar(
        1.0,
        260.0,
        row("flare", "\u{2191}2", "#77", 1, RANK_FAILED),
        true,
    )
    .render();
    assert!(ink(&f, red).is_none());
}
