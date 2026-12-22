//! The sidebar's second line (rule 1819), headless: the context bar's length and whole-pixel edges, a text drawn where the
//! folder was, and the hidden line, which leaves the name alone in the row's middle but keeps a remote tab's logo.

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::ui_harness::{Frame, Harness, SCALES};
use crate::{TabRow, TabSidebarPreview};

const SIDE_W: f32 = 260.0;

fn row(label: &str, kind: i32, pct: i32) -> TabRow {
    TabRow {
        id: label.into(),
        label: label.into(),
        folder: "~\\work\\flare".into(),
        kept: true,
        prog: -1.0,
        agent: 1,
        line_kind: kind,
        line: "feat/second-line".into(),
        line_pct: pct,
        ..TabRow::default()
    }
}

fn sidebar(s: f32, rows: Vec<TabRow>) -> Harness<TabSidebarPreview> {
    let h = Harness::new(s, 700, 400, || {
        TabSidebarPreview::new().expect("the preview builds")
    });
    h.comp.set_side_width(SIDE_W);
    h.comp.set_rows(ModelRc::new(VecModel::from(rows)));
    h.advance(0);
    h.advance(400);
    h
}

fn draw(s: f32, r: TabRow) -> Frame {
    sidebar(s, vec![r]).render()
}

/// The box (x0, y0, x1, y1, both ends in it) of the pixels where the two frames differ.
fn diff(a: &Frame, b: &Frame) -> Option<(u32, u32, u32, u32)> {
    let mut out: Option<(u32, u32, u32, u32)> = None;
    for y in 0..a.h {
        for x in 0..a.w {
            if a.px(x, y) != b.px(x, y) {
                let o = out.get_or_insert((x, y, x, y));
                *o = (o.0.min(x), o.1.min(y), o.2.max(x), o.3.max(y));
            }
        }
    }
    out
}

/// With no name to move, what differs from a row with no second line is that line alone.
fn line_box(s: f32, kind: i32, pct: i32, machine: i32) -> (Frame, Option<(u32, u32, u32, u32)>) {
    let with = |kind| TabRow {
        machine,
        ..row("", kind, pct)
    };
    let bare = TabRow {
        folder: "".into(),
        ..row("", 0, 0)
    };
    let f = draw(s, with(kind));
    let d = diff(&f, &draw(s, bare));
    (f, d)
}

#[test]
fn the_context_bar_fills_by_its_percent_with_whole_pixel_edges() {
    for s in SCALES {
        let c = sidebar(s, vec![row("", 2, 50)]);
        let dim = c.comp.global::<crate::Theme>().get_side_dim();
        let dim = [dim.red(), dim.green(), dim.blue(), 255];
        let mut ends = Vec::new();
        for pct in [0, 25, 50, 100] {
            let (f, d) = line_box(s, 2, pct, 0);
            let (x0, y0, x1, y1) = d.unwrap_or_else(|| panic!("scale {s}: no bar"));
            // The bar starts where the name does; its middle row crosses the fill, then the track.
            assert_eq!(x0, (64.0 * s).round() as u32, "scale {s}, {pct}%");
            let mid = (y0 + y1) / 2;
            let ground = f.px(x0 - 2, mid);
            let is_bar = |x: u32| f.px(x, mid) != ground;
            let len = (x0..=x1).take_while(|&x| is_bar(x)).count() as u32;
            ends.push(x0 + len);
            // Away from the round ends every pixel is the fill or the track, never a mix.
            let r = (2.0 * s).ceil() as u32 + 1;
            let track = f.px(x0 + len - r, mid);
            let fill = (len as f32 * pct as f32 / 100.0).round() as u32;
            for x in r..len - r {
                let want = if x + r <= fill {
                    dim
                } else if x > fill {
                    track
                } else {
                    continue;
                };
                assert!(
                    Frame::near(f.px(x0 + x, mid), want, 2),
                    "scale {s}, {pct}%: {x} of {len}"
                );
            }
            assert_eq!(Frame::near(track, dim, 2), pct == 100, "scale {s}, {pct}%");
            // Whole device rows: as tall as a 4 px bar, each row of its middle in one colour.
            let x = x0 + len / 2 + r;
            let tall = (0..f.h)
                .filter(|&y| Frame::near(f.px(x, y), f.px(x, mid), 2) && y.abs_diff(mid) < 12);
            assert_eq!(tall.count() as u32, (4.0 * s).round() as u32, "scale {s}");
        }
        assert!(
            ends.windows(2).all(|w| w[0] == w[1]),
            "scale {s}: the bars end at one place, whatever the percent: {ends:?}"
        );
    }
}

#[test]
fn a_branch_is_drawn_as_the_folder_was() {
    for s in SCALES {
        let branch = draw(s, row("flare", 1, 0));
        let folder = TabRow {
            folder: "feat/second-line".into(),
            ..row("flare", 0, 0)
        };
        assert_eq!(diff(&branch, &draw(s, folder)), None, "scale {s}");
    }
}

#[test]
fn a_hidden_line_draws_nothing_and_centres_the_name_but_keeps_a_remote_tabs_logo() {
    for s in SCALES {
        let (_, none) = line_box(s, 3, 0, 0);
        assert_eq!(none, None, "scale {s}: nothing under the name");
        let (_, logo) = line_box(s, 3, 0, 1);
        let (x0, _, x1, _) = logo.unwrap_or_else(|| panic!("scale {s}: no logo"));
        assert!(
            x0 as f32 >= 63.0 * s && x1 as f32 <= 76.0 * s,
            "scale {s}: the logo alone, {x0} to {x1}"
        );
        // The name's middle is the card's middle: the row is 46 px as before, and the icon is centred in it.
        let bare = draw(s, row("", 3, 0));
        let named = draw(s, row("flare", 3, 0));
        let (_, y0, _, y1) = diff(&bare, &named).expect("the name");
        let (_, p0, _, _) = diff(&draw(s, row("", 0, 0)), &draw(s, row("flare", 0, 0))).unwrap();
        assert!(y0 > p0, "scale {s}: the name moved down, {p0} to {y0}");
        let no_icon = draw(
            s,
            TabRow {
                agent: -1,
                ..row("", 3, 0)
            },
        );
        let (_, i0, _, i1) = diff(&bare, &no_icon).expect("the icon");
        let (name_mid, icon_mid) = ((y0 + y1) as f32 / 2.0, (i0 + i1) as f32 / 2.0);
        assert!(
            (name_mid - icon_mid).abs() <= 3.0 * s,
            "scale {s}: the name's middle {name_mid}, the icon's {icon_mid}"
        );
    }
}

/// Every choice in one picture, off screen: `FLARE_SAVE_SECOND_LINE_PNG=<dir>` saves it at 100, 150 and 200 percent.
#[test]
fn every_second_line_is_drawn_in_one_sidebar() {
    for s in [1.0_f32, 1.5, 2.0] {
        let f = sidebar(
            s,
            vec![
                TabRow {
                    active: true,
                    ..row("Path", 0, 0)
                },
                row("Context 62", 2, 62),
                row("Context 7", 2, 7),
                TabRow {
                    machine: 1,
                    ..row("Remote 100", 2, 100)
                },
                TabRow {
                    line: "Opus 5.6".into(),
                    ..row("Model", 1, 0)
                },
                TabRow {
                    line: "High effort".into(),
                    ..row("Effort", 1, 0)
                },
                row("Branch", 1, 0),
                row("Hidden", 3, 0),
                TabRow {
                    machine: 1,
                    ..row("Hidden remote", 3, 0)
                },
            ],
        )
        .render();
        assert!(f.w > 0);
        if let Ok(dir) = std::env::var("FLARE_SAVE_SECOND_LINE_PNG") {
            let name = format!("second-line-{}.png", (s * 100.0) as u32);
            f.save_png(&std::path::Path::new(&dir).join(name)).unwrap();
        }
    }
}
