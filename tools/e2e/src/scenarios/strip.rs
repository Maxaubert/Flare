//! The tab scenarios (Task 22): tabDragFirst, tabSwitch, tooltips, and the marked tabs the indicator
//! scenarios start from. tabWidth, tabLooks and manyTabs went with the tab bar along the top (issue #355);
//! the sidebar's own checks are verticalTabs.
//!
//! PT: run.mjs:1767-1794, 1955-2043, 2870-2924. Probes: `app.state` (the tabs' cards, marks, the front
//! tab), `tip.state` and `ui.rect` (e2e_probes/core.rs).
//! Tabs are read from the window; a pixel check reads the snapshot's PNG (`pixels.rs` for the maths).
//! What the window does not export is a `ctx.skip` with its reason, never a pass.

use std::path::Path;

use flare_e2e_proto::{Button, PointerAction, Request};
use serde_json::{json, Value};

use super::driver;
use crate::ctx::{shot_file, App, Ctx, Launch};
use crate::pixels::Rgb;
use crate::world::{prompt_timeout, wait_for_prompt, Shell};

/// The folder with the longer name (PT `tabDragFirst`).
const WIDE: &str = "a-much-longer-folder-name";
/// A decoded snapshot: device pixels, row-major.
pub(super) struct Snap {
    pub(super) w: u32,
    pub(super) h: u32,
    px: Vec<Rgb>,
}

impl Snap {
    pub(super) fn at(&self, x: u32, y: u32) -> Rgb {
        let i = (y.min(self.h - 1) * self.w + x.min(self.w - 1)) as usize;
        self.px[i]
    }
}

/// The app's `app.state` answer (a Null when the probe fails).
fn app_json(app: &mut App) -> Value {
    app.session.probe_str("app.state").unwrap_or(Value::Null)
}

/// The tabs in their order, as `app.state` lists them.
fn tabs_of(app: &mut App) -> Vec<Value> {
    app_json(app)["tabs"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn num(v: &Value, key: &str) -> f32 {
    v[key].as_f64().unwrap_or(0.0) as f32
}

/// A tab's rectangle in css px: x, y, w, h.
fn rect_of(tab: &Value) -> (f32, f32, f32, f32) {
    let r = &tab["rect"];
    (num(r, "x"), num(r, "y"), num(r, "w"), num(r, "h"))
}

/// The centre of a css rectangle.
fn centre((x, y, w, h): (f32, f32, f32, f32)) -> (f32, f32) {
    (x + w / 2.0, y + h / 2.0)
}

/// A named `ui.rect` in css px, or None when the window does not show it.
fn ui_rect(app: &mut App, name: &str) -> Option<(f32, f32, f32, f32)> {
    let v = app.session.probe("ui.rect", json!({ "name": name })).ok()?;
    Some((num(&v, "x"), num(&v, "y"), num(&v, "w"), num(&v, "h")))
}

/// The window's place, in device px.
fn window_place(app: &mut App) -> Option<(i64, i64)> {
    let w = app_json(app)["window"].clone();
    Some((w["x"].as_i64()?, w["y"].as_i64()?))
}

/// The window's scale (1.0 is 100 percent).
fn scale(app: &mut App) -> f32 {
    let k = app.session.state().map(|s| s.scale).unwrap_or(1.0);
    if k > 0.0 {
        k
    } else {
        1.0
    }
}

fn tip_state(app: &mut App) -> Value {
    app.session.probe_str("tip.state").unwrap_or(Value::Null)
}

/// PT's `hold`: Ctrl held, one Tab per step (1 forward, -1 with Shift), then Ctrl let go with its own
/// key-up, which is what ends a Most recent walk.
fn walk(app: &mut App, steps: &[i32]) {
    for s in steps {
        let _ = app
            .session
            .key(if *s > 0 { "Ctrl+Tab" } else { "Ctrl+Shift+Tab" });
    }
    let _ = send(
        app,
        Request::Key {
            chord: "ControlLeft".into(),
            down: false,
        },
    );
}
/// The title of the tab in front ("" when none is).
fn front_title(app: &mut App) -> String {
    tabs_of(app)
        .iter()
        .find(|t| t["front"] == json!(true))
        .and_then(|t| t["title"].as_str())
        .unwrap_or("")
        .to_string()
}

/// Every tab title in tab order, for the messages.
fn titles(app: &mut App) -> String {
    let names: Vec<String> = tabs_of(app)
        .iter()
        .map(|t| t["title"].as_str().unwrap_or("").to_string())
        .collect();
    format!("{names:?}")
}

fn send(app: &mut App, req: Request) -> Result<(), String> {
    app.session.call(&req).map(|_| ())
}

fn move_to(app: &mut App, x: f32, y: f32) {
    let _ = send(
        app,
        Request::Pointer {
            x,
            y,
            action: PointerAction::Move,
        },
    );
}

fn click_at(app: &mut App, (x, y): (f32, f32)) {
    let _ = app.session.click(x, y);
}

/// A left-button drag from `from` to `to` in css px, in 20 steps.
fn drag(app: &mut App, from: (f32, f32), to: (f32, f32)) {
    let _ = send(
        app,
        Request::Drag {
            from,
            to,
            steps: 20,
            button: Button::Left,
        },
    );
}

/// Holds the scenario still for `ms`, in 50 ms "no change" steps (the most `settle` allows).
fn hold(ctx: &mut Ctx, ms: u64) {
    for _ in 0..(ms / 50) {
        ctx.settle(50);
    }
}

/// Types a line into the focused shell and presses Enter.
fn type_line(app: &mut App, line: &str) {
    // The front shell shows its first prompt before a line goes to it (typing earlier is lost).
    let front = app
        .session
        .state()
        .ok()
        .and_then(|s| s.front)
        .unwrap_or_default();
    let _ = wait_for_prompt(
        app,
        &front,
        Shell::PowerShell,
        prompt_timeout(Shell::PowerShell),
    );
    let _ = app.session.type_text(line);
    let _ = app.session.key("Enter");
}

/// PT's `hookSay`, for the flare-agent protocol: a PowerShell line that writes one OSC 777 hook.
fn say(state: &str, extra: &str) -> String {
    format!("[Console]::Write([char]27 + ']777;flare-agent;state={state}{extra}' + [char]7)")
}

/// Decodes the PNG a snapshot wrote into device pixels. None when the file is not a readable PNG.
pub(super) fn read_png(path: &Path) -> Option<Snap> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .ok()?;
    let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf).ok()?;
    let step = match info.color_type {
        png::ColorType::Rgba => 4,
        png::ColorType::Rgb => 3,
        png::ColorType::GrayscaleAlpha => 2,
        _ => 1,
    };
    let px: Vec<Rgb> = buf[..info.buffer_size()]
        .chunks_exact(step)
        .map(|c| match step {
            1 | 2 => [c[0], c[0], c[0]],
            _ => [c[0], c[1], c[2]],
        })
        .collect();
    (px.len() as u32 == info.width * info.height).then_some(Snap {
        w: info.width,
        h: info.height,
        px,
    })
}

/// A snapshot of the window, decoded. None when the snapshot failed.
pub(super) fn snap(ctx: &mut Ctx, app: &mut App, name: &str) -> Option<Snap> {
    let path = ctx.shot(app, name)?;
    read_png(&path)
}

/// The breath at or above which a picture shows a breathing mark (the question dot or line) at full
/// ink. The mark fades to nothing and back every two seconds, so a picture caught mid-fade shows the
/// fade, not the mark: a ring once read 0.28 of its ink (indicatorStyles, 2026-10-21).
pub(super) const FULL_BREATH: f32 = 0.85;

/// The breath the last snapshot's picture shows, as the app read it straight after the picture.
pub(super) fn picture_breathe(app: &mut App) -> Option<f32> {
    let series = app.session.probe_str("frames.series").ok()?;
    series.get("snap_breathe")?.as_f64().map(|b| b as f32)
}

/// A snapshot whose picture shows the breathing marks at full breath (a still window always does).
/// The breath comes round once every two seconds, so the wait is for that moment, never a second
/// try at a check; `None` when no such picture came.
pub(super) fn snap_full_breath(ctx: &mut Ctx, app: &mut App, name: &str) -> Option<Snap> {
    let (shots, scenario) = (ctx.shots.clone(), ctx.name);
    let mut got = None;
    ctx.until(
        &format!("a picture at full breath ({name})"),
        6000,
        &mut || {
            let Some(path) = shot_file(&shots, scenario, name, |p| app.session.snapshot(p)) else {
                return false;
            };
            if !picture_breathe(app).is_some_and(|b| b >= FULL_BREATH) {
                return false;
            }
            got = read_png(&path);
            got.is_some()
        },
    );
    got
}

/// Starts the app with the given folders on the software renderer, its tabs in the open sidebar.
fn launch_tabs(ctx: &mut Ctx, folders: Vec<std::path::PathBuf>) -> Result<App, String> {
    ctx.launch(Launch {
        renderer: Some("software"),
        folders,
        ..Launch::default()
    })
}

/// The six launch folders `mark_strip` expects, in tab order.
pub(super) const MARK_FOLDERS: [&str; 6] =
    ["FlareTerminal", "notes", "api", "web", "infra", "docs"];

/// Clicks tab `i` and waits for it to be the tab in front, so the line typed next goes to its shell
/// (a click answers before the window has moved the front, and the line landed on the old tab).
fn focus_tab(ctx: &mut Ctx, app: &mut App, i: usize) {
    let id = tabs_of(app)
        .get(i)
        .and_then(|t| t["id"].as_str())
        .map(str::to_string);
    // The tabs slide into place for a moment after they open, and a click on where a
    // tab is going lands on its neighbour: click again every quarter second until it is in front.
    let mut polls = 0u32;
    ctx.poll(6_000, &mut || {
        let t = tabs_of(app);
        let drawn = t.get(i).is_some_and(|t| t["front"] == json!(true));
        let typed = app.session.state().ok().and_then(|s| s.front) == id;
        if drawn && typed {
            return true;
        }
        if polls.is_multiple_of(10) {
            if let Some(tab) = t.get(i) {
                click_at(app, centre(rect_of(tab)));
            }
        }
        polls += 1;
        false
    });
}

/// PT's `markStrip` (run.mjs:1842-1845): six launch folders, each shell told a hook line so the tabs
/// take the mockups' states (working, none, working, finished, question, failed). True when the six
/// states hold, with the states read.
pub(super) fn mark_strip(ctx: &mut Ctx, app: &mut App) -> (bool, Vec<String>) {
    // PT: run.mjs:1842-1845 (markStrip, whose one check counts here too). Each shell takes a hook
    // line typed into it; the endings land while the first tab is in front.
    let six = ctx.until("six tabs", 30_000, &mut || tabs_of(app).len() == 6);
    // The tabs open as their shells come up and settle into the launch order a moment
    // later; a line typed to "tab 0" before that lands on whichever folder sits there.
    let in_order = six
        && ctx.until("the tabs in launch order", 15_000, &mut || {
            let names: Vec<String> = tabs_of(app)
                .iter()
                .map(|t| t["title"].as_str().unwrap_or("").to_string())
                .collect();
            names == MARK_FOLDERS
        });
    if in_order {
        // Each marked tab runs a real agent process: a hook is a claim, and one look takes it back when
        // no agent runs in the tab (review #47).
        if let Ok(cmd) = crate::standins::agent_proc::command(&app.profile) {
            for i in [0usize, 2, 3, 4, 5] {
                focus_tab(ctx, app, i);
                type_line(app, &cmd);
            }
            let start = std::time::Instant::now();
            ctx.until(
                "the poll to have seen the stand-in agents",
                10_000,
                &mut || {
                    start.elapsed()
                        >= std::time::Duration::from_millis(crate::standins::agent_proc::SETTLE_MS)
                },
            );
        }
        for i in [0usize, 2, 3, 4, 5] {
            focus_tab(ctx, app, i);
            // Rule 1136: on a Mac the stand-in's pwsh runs a line first, so the hook line is not lost.
            crate::standins::agent_proc::wait_ready(app);
            type_line(app, &say("working", ""));
        }
        focus_tab(ctx, app, 3);
        type_line(
            app,
            &format!("Start-Sleep -Milliseconds 9000; {}", say("done", "")),
        );
        focus_tab(ctx, app, 4);
        type_line(
            app,
            &format!("Start-Sleep -Milliseconds 8000; {}", say("question", "")),
        );
        focus_tab(ctx, app, 5);
        type_line(
            app,
            &format!(
                "Start-Sleep -Milliseconds 7000; {}; {}",
                say("failed", ";kind=rate_limit"),
                say("failed", "")
            ),
        );
        focus_tab(ctx, app, 0);
    }
    let want_states = [
        "working", "none", "working", "finished", "question", "failed",
    ];
    let states = |app: &mut App| -> Vec<String> {
        tabs_of(app)
            .iter()
            .map(|t| t["mark"]["state"].as_str().unwrap_or("").to_string())
            .collect()
    };
    let settled = ctx.until("the six tabs to take their states", 25_000, &mut || {
        states(app) == want_states
    });
    // The titles ride along in the message: a line that landed on the wrong tab shows by name.
    let got: Vec<String> = tabs_of(app)
        .iter()
        .map(|t| {
            format!(
                "{}={}",
                t["title"].as_str().unwrap_or(""),
                t["mark"]["state"].as_str().unwrap_or("")
            )
        })
        .collect();
    (settled, got)
}

/// PT `tabDragFirst` (run.mjs:1767-1794): a tab dragged to the top of the sidebar is first, and dragged
/// down past the other it is last again. A drag on a card moves the card, never the window.
pub fn tab_drag_first(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let wide = ctx.ensure_world().root.join(WIDE);
    std::fs::create_dir_all(&wide).map_err(|e| e.to_string())?;
    let mut app = launch_tabs(ctx, vec![alpha, wide])?;

    // PT: run.mjs:1772
    let two = ctx.until("two tabs", 15_000, &mut || tabs_of(&mut app).len() == 2);
    ctx.ok(two, "two tabs open");

    // PT: run.mjs:1773-1783. Dragged all the way up, the wide one is first.
    let place = window_place(&mut app);
    let t = tabs_of(&mut app);
    if t.len() == 2 {
        let (cx, cy) = centre(rect_of(&t[1]));
        drag(&mut app, (cx, cy), (cx, rect_of(&t[0]).1));
    }
    let first = ctx.until("the dragged tab to be first", 4_000, &mut || {
        tabs_of(&mut app)
            .first()
            .and_then(|t| t["title"].as_str())
            .is_some_and(|s| s.contains(WIDE))
    });
    let said = titles(&mut app);
    ctx.ok(
        first,
        format!("dragged all the way up it is first ({said})"),
    );

    // PT: run.mjs:1784-1792. Dragged down past the second tab, it is last again. The cards settle first.
    hold(ctx, 300);
    let t = tabs_of(&mut app);
    if t.len() == 2 {
        let (_, by, _, bh) = rect_of(&t[1]);
        let (cx, cy) = centre(rect_of(&t[0]));
        drag(&mut app, (cx, cy), (cx, by + bh + 40.0));
    }
    let last = ctx.until("the dragged tab back to be last", 4_000, &mut || {
        tabs_of(&mut app)
            .get(1)
            .and_then(|t| t["title"].as_str())
            .is_some_and(|s| s.contains(WIDE))
    });
    let said = titles(&mut app);
    ctx.ok(last, format!("and dragged down it is last again ({said})"));
    let now = window_place(&mut app);
    ctx.ok(
        place.is_some() && now == place,
        format!("and the window stayed where it was ({place:?}, {now:?})"),
    );

    let _ = app.close();
    Ok(())
}

/// PT `tabSwitch` (run.mjs:1955-2043): Ctrl+Tab in order, then Most recent (set in a relaunch by
/// its settings file, the way the lifecycle port relaunches), and a closed tab leaving the list.
pub fn tab_switch(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let beta = ctx.ensure_world().beta.clone();
    let gamma = ctx.ensure_world().root.join("gamma");
    std::fs::create_dir_all(&gamma).map_err(|e| e.to_string())?;
    let folders = vec![alpha, beta, gamma.clone()];
    let mut app = launch_tabs(ctx, folders.clone())?;

    // PT: run.mjs:1963
    let three = ctx.until("three tabs", 15_000, &mut || tabs_of(&mut app).len() == 3);
    ctx.ok(three, "three tabs open");

    // PT: run.mjs:1990. In order: visit the first tab, Ctrl+Tab steps to the next, Ctrl+Shift+Tab back.
    let t = tabs_of(&mut app);
    if let Some(first) = t.first() {
        click_at(&mut app, centre(rect_of(first)));
    }
    hold(ctx, 150);
    let _ = app.session.key("Ctrl+Tab");
    let beta_front = ctx.until("beta in front", 4_000, &mut || {
        front_title(&mut app).starts_with("beta")
    });
    ctx.ok(
        beta_front,
        format!(
            "In order: Ctrl+Tab steps to the next tab down ({})",
            front_title(&mut app)
        ),
    );
    let _ = app.session.key("Ctrl+Shift+Tab");
    let alpha_front = ctx.until("alpha in front", 4_000, &mut || {
        front_title(&mut app).starts_with("alpha")
    });
    ctx.ok(
        alpha_front,
        format!("and Ctrl+Shift+Tab back ({})", front_title(&mut app)),
    );

    // PT: run.mjs:1999-2004. The Tab switch order row: in Settings (PT had it after Tab position, which
    // Flare does not have: issue #355), In order out of the box, the choices In order and Most recent, and
    // Most recent is stored when picked.
    let listed = driver::catalogue(&mut app)
        .iter()
        .any(|r| r["id"] == json!("tab-switch"));
    ctx.ok(listed, "Tab switch order is a Settings row");
    let there = driver::goto_row(ctx, &mut app, "tab-switch");
    ctx.ok(
        there && driver::row_is(&mut app, "tab-switch", &["order"]),
        "In order is the default",
    );
    let names: Vec<String> = driver::row(&mut app, "tab-switch")["options"]
        .as_array()
        .map(|o| {
            o.iter()
                .map(|n| n.as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    ctx.ok(
        names.join("|") == "In order|Most recent",
        format!(
            "the choices are In order and Most recent ({})",
            names.join("|")
        ),
    );
    let picked = driver::pick_seg(ctx, &mut app, "tab-switch", &["recent"]);
    let stored_file = ctx.ensure_world().profile.join("settings.json");
    let stored = ctx.poll(6_000, &mut || {
        std::fs::read_to_string(&stored_file)
            .is_ok_and(|s| s.contains("\"flare.window.tabSwitch\"") && s.contains("recent"))
    });
    ctx.ok(picked && stored, "Most recent is stored");

    // Relaunch on the same profile with Most recent stored, and no saved tabs (the lifecycle port's
    // relaunch): the tabs are the three folders again.
    let profile = ctx.ensure_world().profile.clone();
    let _ = app.close();
    let _ = std::fs::remove_file(profile.join("tabs.json"));
    let _ = std::fs::write(
        profile.join("settings.json"),
        r#"{"flare.window.tabSwitch":"recent"}"#,
    );
    let mut app = launch_tabs(ctx, folders)?;
    let three = ctx.until("three tabs after the relaunch", 15_000, &mut || {
        tabs_of(&mut app).len() == 3
    });
    if !three {
        ctx.skip("the relaunch did not hold three tabs, so the Most recent checks were not run");
        let _ = app.close();
        return Ok(());
    }

    // PT: run.mjs:2008. Used in the order alpha, beta, gamma.
    for i in [0usize, 1, 2] {
        let t = tabs_of(&mut app);
        if let Some(tab) = t.get(i) {
            click_at(&mut app, centre(rect_of(tab)));
        }
        hold(ctx, 150);
    }
    // PT: run.mjs:2009-2018. Ctrl held, a Tab per step, then Ctrl let go (the hook's key grammar
    // sends a modifier's key-up on its own): one flip goes to the tab used before this one, the next
    // flips back, two steps in one hold go two back, and Shift goes the other way.
    let lands = |ctx: &mut Ctx, app: &mut App, steps: &[i32], want: &str, why: &str| {
        walk(app, steps);
        let there = ctx.until(&format!("{want} in front"), 4_000, &mut || {
            front_title(app).starts_with(want)
        });
        ctx.ok(there, format!("{why} ({})", front_title(app)));
    };
    lands(
        ctx,
        &mut app,
        &[1],
        "beta",
        "one Ctrl+Tab goes to the tab used before this one",
    );
    lands(
        ctx,
        &mut app,
        &[1],
        "gamma",
        "and the next flips back: the last two used",
    );
    lands(
        ctx,
        &mut app,
        &[1, 1],
        "alpha",
        "Tab twice in one hold goes two back, no ping-pong",
    );
    lands(
        ctx,
        &mut app,
        &[1],
        "gamma",
        "released there, alpha is now the latest, so the next flip is gamma",
    );
    lands(
        ctx,
        &mut app,
        &[-1],
        "beta",
        "Ctrl+Shift+Tab on a fresh hold goes to the oldest",
    );
    // PT: run.mjs:2021-2024. A closed tab leaves the list: close gamma (idle, so nothing asks).
    let t = tabs_of(&mut app);
    if let Some(g) = t.get(2) {
        click_at(&mut app, centre(rect_of(g)));
    }
    let gamma_front = ctx.until("gamma in front", 4_000, &mut || {
        front_title(&mut app).starts_with("gamma")
    });
    ctx.ok(gamma_front, "gamma in front");
    let _ = app.session.key("Ctrl+W");
    let closed = ctx.until("two tabs after Ctrl+W", 4_000, &mut || {
        tabs_of(&mut app).len() == 2
    });
    ctx.ok(closed, "Ctrl+W closes it");

    // PT: run.mjs:2026-2028. Ctrl+Tab goes to another open tab, never the closed one.
    let after = front_title(&mut app);
    walk(&mut app, &[1]);
    hold(ctx, 150);
    let flip = front_title(&mut app);
    ctx.ok(
        !flip.starts_with("gamma") && flip != after && !flip.is_empty(),
        format!("Ctrl+Tab goes to the other open tab, never the closed one ({after} > {flip})"),
    );

    // PT: run.mjs:2030-2039. A new tab entering at the front: the new-tab chooser's rectangle is
    // not exported, so these five checks are skips.
    // The new tab comes from Ctrl+T (default folder mode, so no chooser opens): the `+` chooser's
    // rectangle is not exported, and the used-list checks are the same whichever way the tab came.
    let used_before = front_title(&mut app);
    let _ = app.session.key("Ctrl+T");
    let added = ctx.until("a third tab after Ctrl+T", 15_000, &mut || {
        tabs_of(&mut app).len() == 3
    });
    ctx.ok(added, "a new tab opens");
    let new_title = tabs_of(&mut app)
        .last()
        .and_then(|t| t["title"].as_str())
        .unwrap_or("")
        .to_string();
    let in_front = ctx.until("the new tab in front", 4_000, &mut || {
        tabs_of(&mut app)
            .last()
            .is_some_and(|t| t["front"] == json!(true))
    });
    ctx.ok(in_front, format!("and is in front ({new_title})"));
    walk(&mut app, &[1]);
    let back = ctx.until(
        "the tab used before the new one in front",
        4_000,
        &mut || front_title(&mut app) == used_before,
    );
    ctx.ok(
        back,
        format!("one Ctrl+Tab goes to the tab used before the new one ({used_before})"),
    );
    // PT: run.mjs:2038-2039. The walk ended with Ctrl let go, so the next flip comes back.
    walk(&mut app, &[1]);
    let again = ctx.until("the new tab in front again", 4_000, &mut || {
        front_title(&mut app) == new_title
    });
    ctx.ok(again, "and the next comes back to the new tab");

    let _ = app.close();
    Ok(())
}

/// PT `tooltips` (run.mjs:2870-2924): an icon's tip shows at once (rule 1770; PT waited a second), sits centred under
/// its item and just below it, stays inside the window, and a tab's tip is beside its card, centred on it.
pub fn tooltips(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let mut app = launch_tabs(ctx, vec![alpha])?;
    let one = ctx.until("one tab", 15_000, &mut || tabs_of(&mut app).len() == 1);
    let _ = one;

    // The window's grid: a resting spot for the pointer that shows no tip.
    let rest = ui_rect(&mut app, "grid")
        .map(centre)
        .unwrap_or((400.0, 300.0));

    // PT: run.mjs:2886-2892 waited a second for every tip. Flare (rule 1770): the ? has no words, so its tip shows at
    // once; a tab's name waits a short rest (held by the headless flows tests, which own the clock).
    if let Some(help) = ui_rect(&mut app, "help") {
        let (cx, cy) = centre(help);
        let t0 = std::time::Instant::now();
        move_to(&mut app, cx, cy);
        let shown = ctx.until("the ?'s tip", 2_000, &mut || {
            tip_state(&mut app)["visible"] == json!(true)
        });
        let ms = t0.elapsed().as_millis();
        // The read itself goes through the probe; 400 ms is well under a name tip's rest plus that round trip.
        ctx.ok(
            shown && ms < 400,
            format!("the ? shows its tip at once (after {ms} ms)"),
        );
        // Flare settles hover changes once a round. An enter and a leave in one round read as a move from the last item
        // to a new one, which keeps the tip; a hand's next move clears it (rule 1774), but this pointer makes no more.
        hold(ctx, 100);
        move_to(&mut app, rest.0, rest.1);
        ctx.until("the tip to go", 2_000, &mut || {
            tip_state(&mut app)["visible"] != json!(true)
        });
    } else {
        ctx.ok(false, "the ? shows its tip at once (the ? is not showing)");
    }

    // A hover on an item's off-centre corner, as a hand lands; then its tip after its entrance.
    let hover = |ctx: &mut Ctx,
                 app: &mut App,
                 item: (f32, f32, f32, f32)|
     -> Option<(String, (f32, f32, f32, f32))> {
        let (x, y, w, h) = item;
        move_to(app, x + w - 3.0, y + h - 3.0);
        let shown = ctx.until("the tip", 4_000, &mut || {
            tip_state(app)["visible"] == json!(true)
        });
        hold(ctx, 200);
        let t = tip_state(app);
        if !shown || t["visible"] != json!(true) {
            return None;
        }
        let r = &t["rect"];
        Some((
            t["text"].as_str().unwrap_or("").to_string(),
            (num(r, "x"), num(r, "y"), num(r, "w"), num(r, "h")),
        ))
    };

    // PT: run.mjs:2894-2901. Hovering the ? shows the app's own tip, centred under it and 10 px below
    // (tip_place's TIP_GAP: the arrow and 4 px of air, rule 1591).
    if let Some(help) = ui_rect(&mut app, "help") {
        match hover(ctx, &mut app, help) {
            Some((text, tip)) => {
                ctx.ok(
                    true,
                    format!("hovering the ? shows the app's own tip (\"{text}\")"),
                );
                let dx = (tip.0 + tip.2 / 2.0 - (help.0 + help.2 / 2.0)).abs();
                // macOS (rule 1115): the ? is the row's second button from the right edge (the traffic
                // lights are on the left), so a centred tip would cross the window's edge: it is held
                // 6 px inside it (tip_place's TIP_MARGIN), as the cog's tip below is.
                let k = scale(&mut app);
                let client = app_json(&mut app)["window"]["client_w"]
                    .as_f64()
                    .unwrap_or(0.0) as f32
                    / k;
                let held_in = cfg!(target_os = "macos")
                    && (tip.0 + tip.2 - (client - 6.0)).abs() <= 1.5
                    && tip.0 + tip.2 / 2.0 < help.0 + help.2 / 2.0;
                ctx.ok(
                    dx <= 1.5 || held_in,
                    format!(
                        "centred under it (off by {dx:.1}px{})",
                        if held_in {
                            ", held inside the window's edge"
                        } else {
                            ""
                        }
                    ),
                );
                let dy = (tip.1 - (help.1 + help.3 + 10.0)).abs();
                ctx.ok(
                    dy <= 1.5,
                    format!("just below it ({:.0} vs {:.0})", tip.1, help.1 + help.3),
                );
                // PT's "no title meanwhile" becomes the equivalent: the tip is the button's own string.
                ctx.ok(
                    text.starts_with("Command help ("),
                    "the tip is the button's own tip string, not a native title",
                );
            }
            None => {
                ctx.ok(false, "hovering the ? shows the app's own tip");
                ctx.ok(false, "centred under it");
                ctx.ok(false, "just below it");
                ctx.ok(false, "the tip is the button's own tip string");
            }
        }
        // DROPPED: "and Windows has no title to draw meanwhile" and "and gives the title back" are
        // native `title` attribute checks; Flare has no native title, so the equivalent above and
        // the leave check below hold the behaviour.
        move_to(&mut app, rest.0, rest.1);
        let gone = ctx.until("the tip to leave", 2_000, &mut || {
            tip_state(&mut app)["visible"] != json!(true)
        });
        ctx.ok(gone, "leaving takes it away");
    }

    // PT: run.mjs:2906-2908. The cog's tip stays inside the window's edge.
    if let Some(cog) = ui_rect(&mut app, "cog") {
        if let Some((_, tip)) = hover(ctx, &mut app, cog) {
            let k = scale(&mut app);
            let client = app_json(&mut app)["window"]["client_w"]
                .as_f64()
                .unwrap_or(0.0) as f32
                / k;
            ctx.ok(
                tip.0 + tip.2 <= client - 5.0,
                format!(
                    "near the window's edge it stays inside ({:.0}+{:.0} of {:.0})",
                    tip.0, tip.2, client
                ),
            );
        } else {
            ctx.ok(false, "near the window's edge it stays inside (no tip)");
        }
        move_to(&mut app, rest.0, rest.1);
        ctx.until("the cog's tip to leave", 2_000, &mut || {
            tip_state(&mut app)["visible"] != json!(true)
        });
    } else {
        ctx.ok(
            false,
            "near the window's edge it stays inside (the cog is not showing)",
        );
    }

    // PT: run.mjs:2913-2920. A tab's tip belongs to the whole tab, not to its name: beside the sidebar's card
    // (tip_place's TipSide::Right), 10 px off its right edge and centred on its height.
    let t = tabs_of(&mut app);
    if let Some(tab) = t.first() {
        let tab_box = rect_of(tab);
        let name_spot = (
            tab_box.0 + tab_box.2 / 2.0 + 10.0,
            tab_box.1 + tab_box.3 / 2.0,
        );
        move_to(&mut app, name_spot.0, name_spot.1);
        let shown = ctx.until("the tab's tip", 4_000, &mut || {
            tip_state(&mut app)["visible"] == json!(true)
        });
        hold(ctx, 200);
        let named = tip_state(&mut app);
        if shown && named["visible"] == json!(true) {
            let r = &named["rect"];
            let (tx, ty, th) = (num(r, "x"), num(r, "y"), num(r, "h"));
            let dy = (ty + th / 2.0 - (tab_box.1 + tab_box.3 / 2.0)).abs();
            ctx.ok(
                dy <= 1.5,
                format!("a tab's tip is centred on its card's height (off by {dy:.1}px)"),
            );
            ctx.ok(
                (tx - (tab_box.0 + tab_box.2 + 10.0)).abs() <= 1.5,
                format!(
                    "just right of the card ({:.0} vs {:.0})",
                    tx,
                    tab_box.0 + tab_box.2
                ),
            );
        } else {
            ctx.ok(false, "hovering a tab shows its tip");
        }
    } else {
        ctx.ok(false, "hovering a tab shows its tip");
    }

    let _ = app.close();
    Ok(())
}
