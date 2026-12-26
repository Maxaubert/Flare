//! settingsLive (Flare's own, audit 2026-10-21): a setting takes effect on the main window while
//! Settings stays open, as every row does in Prism Terminal. The owner's bug: a pick did not change
//! the window before a click out of Settings.
//!
//! Settings is opened from the cog and stays in front for the whole check (`settings.state` front
//! is read after every change). Panel edges is picked by the pointer on its pill (the driver's
//! `pick_seg`) and the main window's edge tokens are read from `theme.tokens` (the colours the window
//! paints its lines with). The run starts at 100 percent, then the window moves to a 225 percent
//! monitor and does it all again. (Tab position was the other row here; it went with issue #355.)

use std::path::Path;

use flare_e2e_proto::Request;
use serde_json::{json, Value};

use super::driver::{
    goto_row, open_settings, pick_seg, row, select_menu, settings_front, wait_quiet,
};
use crate::ctx::{App, Ctx, Launch};
use crate::world::{prompt_timeout, rows_text, wait_for_prompt, Shell};

/// 225 percent (96 is 100 percent).
const DPI_225: u32 = 216;

fn probe(app: &mut App, name: &str, arg: Value) -> Value {
    app.session.probe(name, arg).unwrap_or(Value::Null)
}

/// Whether the tabs are down the side: the sidebar is open and has its box.
fn sidebar_up(app: &mut App) -> bool {
    probe(app, "sidebar.state", Value::Null)["open"] == json!(true) && has_rect(app, "sidebar")
}

/// Whether the window has a box named `name` (`ui.rect` answers one only where it is drawn).
fn has_rect(app: &mut App, name: &str) -> bool {
    probe(app, "ui.rect", json!({ "name": name }))["w"]
        .as_f64()
        .is_some_and(|w| w > 0.0)
}

fn line_token(app: &mut App) -> String {
    probe(app, "theme.tokens", Value::Null)["line"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn alpha_of(s: &str) -> Option<u8> {
    let h = s.trim_start_matches('#');
    if h.len() >= 8 {
        u8::from_str_radix(&h[6..8], 16).ok()
    } else if h.len() == 6 {
        Some(255)
    } else {
        None
    }
}

fn scale(app: &mut App) -> f64 {
    probe(app, "app.state", Value::Null)["scale"]
        .as_f64()
        .unwrap_or(1.0)
}

/// The checks at one scale: the edges change with Settings in front, the tabs down the side beside it.
fn round(ctx: &mut Ctx, app: &mut App, at: &str) {
    let opened = open_settings(ctx, app);
    ctx.ok(opened, format!("{at}: Settings is in front"));
    ctx.ok(
        sidebar_up(app),
        format!("{at}: the tabs are down the side beside Settings"),
    );

    // PANEL EDGES: the window's line token follows the pill at once.
    let before = line_token(app);
    let picked = pick_seg(ctx, app, "window-edges", &["none"]);
    ctx.ok(
        picked,
        format!("{at}: None is picked on the Panel edges pill"),
    );
    let none = ctx.until(&format!("{at}: no edges"), 4_000, &mut || {
        alpha_of(&line_token(app)) == Some(0)
    });
    let front = settings_front(app);
    ctx.ok(
        none && front && line_token(app) != before,
        format!(
            "{at}: the window's lines went ({before} to {}) while Settings is still open (front {front})",
            line_token(app)
        ),
    );
    let picked = pick_seg(ctx, app, "window-edges", &["solid"]);
    ctx.ok(picked, format!("{at}: Solid is picked"));
    let solid = ctx.until(&format!("{at}: solid edges"), 4_000, &mut || {
        alpha_of(&line_token(app)).is_some_and(|a| a > 0x17)
    });
    let front = settings_front(app);
    ctx.ok(
        solid && front,
        format!(
            "{at}: the window's lines are solid ({}) while Settings is still open (front {front})",
            line_token(app)
        ),
    );
    // Back to the default, so the next round starts from the same window.
    pick_seg(ctx, app, "window-edges", &["hairline"]);
}

pub fn settings_live(ctx: &mut Ctx) -> Result<(), String> {
    let alpha = ctx.ensure_world().alpha.clone();
    let mut app = ctx.launch(Launch {
        folders: vec![alpha],
        renderer: Some("software"),
        ..Launch::default()
    })?;
    let ready = ctx.until("the first tab", 15_000, &mut || {
        probe(&mut app, "app.state", Value::Null)["tabs"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    });
    ctx.ok(ready, "a tab is open");
    round(ctx, &mut app, "100%");

    // A move to a 225 percent monitor, Settings still open, and the same again.
    let moved = app
        .session
        .call(&Request::DpiChange {
            dpi: DPI_225,
            x: None,
            y: None,
        })
        .is_ok()
        && ctx.until("225 percent", 6_000, &mut || scale(&mut app) > 2.2);
    ctx.ok(moved, "the window moved to a 225 percent monitor");
    round(ctx, &mut app, "225%");
    dropdown_keys(ctx, &mut app);
    app.close();
    Ok(())
}

/// Flare's own (rule 1825): an open dropdown has the keys. A click opens it with its pick highlighted, Down and End
/// move the highlight, and Escape closes it.
fn dropdown_keys(ctx: &mut Ctx, app: &mut App) {
    let id = "window-background";
    let there = goto_row(ctx, app, id);
    let trigger = row(app, id)["trigger"].clone();
    let n = |k: &str| trigger[k].as_f64().unwrap_or(0.0);
    let _ = app.session.click(
        (n("x") + n("w") / 2.0) as f32,
        (n("y") + n("h") / 2.0) as f32,
    );
    let open = ctx.until("the Background menu opens", 4_000, &mut || {
        select_menu(app)["open"] == json!(true)
    });
    ctx.ok(there && open, "a click opens the Background menu");
    let menu = select_menu(app);
    let options = menu["options"].as_array().cloned().unwrap_or_default();
    let pick = options.iter().position(|o| o["id"] == menu["value"]);
    let last = options.len().saturating_sub(1);
    let on = |app: &mut App, i: usize| {
        wait_quiet(1_000, &mut || select_menu(app)["highlight"] == json!(i))
    };
    let opens = pick.is_some_and(|i| on(app, i));
    ctx.ok(
        opens,
        format!("it opens with its pick highlighted ({pick:?})"),
    );
    for (key, at) in [("End", last), ("Home", 0), ("ArrowDown", 1)] {
        let _ = app.session.key(key);
        let moved = on(app, at);
        let now = select_menu(app)["highlight"].clone();
        ctx.ok(moved, format!("{key} moves the highlight to {at} ({now})"));
    }
    let _ = app.session.key("Escape");
    let shut = wait_quiet(2_000, &mut || select_menu(app)["open"] != json!(true));
    ctx.ok(shut, "Escape closes the menu");
}

/// verticalStart (Flare's own, 2026-10-22, a start-up bug: the tabs were drawn along the top until
/// Settings was touched): a saved profile opens with the tabs down the side, at 100 and at 225 percent, on
/// the first tab. So does a profile that still stores the old Horizontal (issue #355), and a fresh one.
pub fn vertical_start(ctx: &mut Ctx) -> Result<(), String> {
    let (alpha, profile) = {
        let w = ctx.ensure_world();
        (w.alpha.clone(), w.profile.clone())
    };
    let _ = std::fs::create_dir_all(&profile);
    std::fs::write(
        profile.join("settings.json"),
        r#"{"flare.window.sidebar":"open","flare.window.sidebarWidth":"265","flare.window.edges":"faint","flare.term.fontPct":"130"}"#,
    )
    .map_err(|e| e.to_string())?;
    let saved = alpha.to_string_lossy().replace('\\', "\\\\");
    std::fs::write(
        profile.join("tabs.json"),
        format!(r#"{{"tabs":[{{"cwd":"{saved}"}}],"active":0}}"#),
    )
    .map_err(|e| e.to_string())?;
    let mut app = ctx.launch(Launch {
        folders: vec![],
        renderer: Some("gpu"),
        scale_dpi: Some(DPI_225),
        ..Launch::default()
    })?;
    let ready = ctx.until("the first tab", 15_000, &mut || {
        probe(&mut app, "app.state", Value::Null)["tabs"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    });
    ctx.ok(ready, "a tab is open");
    for at in ["100%", "225%"] {
        if at == "225%" {
            let moved = app
                .session
                .call(&Request::DpiChange {
                    dpi: DPI_225,
                    x: None,
                    y: None,
                })
                .is_ok()
                && ctx.until("225 percent", 6_000, &mut || scale(&mut app) > 2.2);
            ctx.ok(moved, "the window moved to a 225 percent monitor");
        }
        ctx.ok(
            sidebar_up(&mut app),
            format!("{at}: the tabs are drawn down the side without touching Settings"),
        );
        let width = side_width(&mut app);
        ctx.ok(
            (width - 265.0).abs() < 1.0,
            format!("{at}: the sidebar has its stored width, 265 px ({width})"),
        );
    }
    app.close();
    a_stored_horizontal_is_ignored(ctx)?;
    fresh_profile_starts_vertical(ctx)
}

/// The sidebar's width in css px, 0 without one.
fn side_width(app: &mut App) -> f64 {
    probe(app, "ui.rect", json!({ "name": "sidebar" }))["w"]
        .as_f64()
        .unwrap_or(0.0)
}

/// The tab position a closed profile stores, `None` when it stores none.
fn stored_layout(profile: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(profile.join("settings.json")).unwrap_or_default();
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("flare.window.tabLayout").cloned())
}

/// A profile from the time of the tab bar (issue #355): its stored Horizontal does nothing, the sidebar is
/// open, and the word stays in the file as it was.
fn a_stored_horizontal_is_ignored(ctx: &mut Ctx) -> Result<(), String> {
    let w = crate::world::World::new();
    std::fs::create_dir_all(&w.profile).map_err(|e| e.to_string())?;
    std::fs::write(
        w.profile.join("settings.json"),
        r#"{"flare.window.tabLayout":"horizontal"}"#,
    )
    .map_err(|e| e.to_string())?;
    let mut app = ctx.launch_in(
        &w,
        Launch {
            folders: vec![w.alpha.clone()],
            renderer: Some("software"),
            ..Launch::default()
        },
    )?;
    let ready = ctx.until("old: the first tab", 15_000, &mut || {
        probe(&mut app, "app.state", Value::Null)["tabs"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    });
    ctx.ok(ready, "old: a tab is open");
    let side = probe(&mut app, "sidebar.state", Value::Null);
    ctx.ok(
        sidebar_up(&mut app),
        format!("old: a stored Horizontal still starts with the sidebar open ({side})"),
    );
    // A real pick, so the settings file is written again with the old word in it.
    let picked = pick_seg(ctx, &mut app, "window-edges", &["none"]);
    ctx.ok(picked, "old: a pick is stored beside it");
    app.close();
    let text = std::fs::read_to_string(w.profile.join("settings.json")).unwrap_or_default();
    let layout = stored_layout(&w.profile);
    ctx.ok(
        text.contains("flare.window.edges") && layout == Some(json!("horizontal")),
        format!("old: the stored word is left alone ({layout:?})"),
    );
    Ok(())
}

/// The quick view's popover has the keys over a real shell (rule 1825): what is typed at the prompt stays there while
/// the popover takes a letter and the Escape that closes it, and the next letter is the shell's.
fn popover_keys(ctx: &mut Ctx, app: &mut App) {
    let tab = probe(app, "app.state", Value::Null)["tabs"][0]["id"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let shell = Shell::PowerShell;
    let prompt = wait_for_prompt(app, &tab, shell, prompt_timeout(shell));
    ctx.ok(prompt, "keys: the shell shows its prompt");
    let ends = |app: &mut App, want: &str| {
        wait_quiet(5_000, &mut || {
            rows_text(app, &tab).trim_end().ends_with(want)
        })
    };
    let _ = app.session.type_text("abc");
    ctx.ok(ends(app, "> abc"), "keys: a word is typed at the prompt");
    // The card is the space just above New tab.
    let foot = probe(app, "sidebar.state", Value::Null)["new_tab"].clone();
    let n = |k: &str| foot[k].as_f64().unwrap_or(0.0);
    let _ = app
        .session
        .click((n("x") + n("w") / 2.0) as f32, (n("y") - 24.0) as f32);
    let hold = |ctx: &mut Ctx| {
        for _ in 0..10 {
            ctx.settle(50);
        }
    };
    hold(ctx);
    let _ = app.session.type_text("x");
    hold(ctx);
    ctx.ok(
        ends(app, "> abc"),
        "keys: with the popover open a letter is not the shell's",
    );
    let _ = app.session.key("Escape");
    hold(ctx);
    ctx.ok(
        ends(app, "> abc"),
        "keys: Escape leaves the typed word alone",
    );
    let _ = app.session.type_text("y");
    let back = ends(app, "> abcy");
    let last = rows_text(app, &tab);
    let last = last.trim_end().lines().last().unwrap_or("").to_string();
    ctx.ok(
        back,
        format!("keys: Escape closed the popover, so the next letter is the shell's ({last:?})"),
    );
}

/// The last part of verticalStart (2026-11-11): a profile with no settings at all opens with the tabs
/// down the side, the sidebar open at 220 px, and stores nothing for the layout.
fn fresh_profile_starts_vertical(ctx: &mut Ctx) -> Result<(), String> {
    let w = crate::world::World::new();
    let mut app = ctx.launch_in(
        &w,
        Launch {
            folders: vec![w.alpha.clone()],
            renderer: Some("software"),
            ..Launch::default()
        },
    )?;
    let ready = ctx.until("fresh: the first tab", 15_000, &mut || {
        probe(&mut app, "app.state", Value::Null)["tabs"]
            .as_array()
            .is_some_and(|t| !t.is_empty())
    });
    ctx.ok(ready, "fresh: a tab is open");
    let side = probe(&mut app, "sidebar.state", Value::Null);
    ctx.ok(
        sidebar_up(&mut app),
        format!("fresh: the tabs are down the side and the sidebar is open ({side})"),
    );
    let width = side_width(&mut app);
    ctx.ok(
        (width - 220.0).abs() < 1.0,
        format!("fresh: the sidebar is 220 px wide ({width})"),
    );
    popover_keys(ctx, &mut app);
    app.close();
    let layout = stored_layout(&w.profile);
    ctx.ok(
        layout.is_none(),
        format!("fresh: nothing is stored for the layout ({layout:?})"),
    );
    Ok(())
}
