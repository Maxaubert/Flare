//! Settings B scenarios (Task 34): reviewSettings. It follows its Prism Terminal line (PT: run.mjs 5894); the
//! body says where Flare differs. windowColoursSave, accentAsk, themeEditorLive and themeSwitch were retired
//! with the themes (colours without themes, 2026-12-21). Flare answers through the
//! `settings.colours` and `settings.row` probes (e2e_probes/settings_b.rs), the committed
//! `settings.rows`, `settings.state`, `settings.rail` and `ui.rect` probes, pixels from a snapshot,
//! and the stored settings in `<profile>\settings.json` (PT reads localStorage).

use flare_e2e_proto::{PointerAction, Request};
use serde_json::{json, Value};

use crate::ctx::{App, Ctx, Launch};

/// A probe's answer, `Null` when it fails (a check on it then reads false).
fn probe(app: &mut App, name: &str, arg: Value) -> Value {
    app.session.probe(name, arg).unwrap_or(Value::Null)
}

/// A css rectangle (`x`, `y`, `w`, `h`) as a tuple.
fn rect(v: &Value) -> Option<(f64, f64, f64, f64)> {
    Some((
        v["x"].as_f64()?,
        v["y"].as_f64()?,
        v["w"].as_f64()?,
        v["h"].as_f64()?,
    ))
}

/// The centre of a css rectangle, as the pointer wants it.
fn centre(r: (f64, f64, f64, f64)) -> (f32, f32) {
    ((r.0 + r.2 / 2.0) as f32, (r.1 + r.3 / 2.0) as f32)
}

/// Clicks the centre of a rectangle; false when there is none.
fn click_rect(app: &mut App, v: &Value) -> bool {
    match rect(v) {
        Some(r) => {
            let (x, y) = centre(r);
            app.session.click(x, y).is_ok()
        }
        None => false,
    }
}

/// Clicks a window-client css point.
fn click_at(app: &mut App, x: f64, y: f64) -> bool {
    app.session.click(x as f32, y as f32).is_ok()
}

/// The `ui.rect` of a named surface (`cog`, `grid`, ...), as a JSON value.
fn ui_rect(app: &mut App, name: &str) -> Value {
    probe(app, "ui.rect", json!({ "name": name }))
}

/// The number of tabs the app shows now.
fn tabs(app: &mut App) -> usize {
    app.session.state().map(|s| s.tabs.len()).unwrap_or(0)
}

/// True while the Settings tab is in front.
fn settings_front(app: &mut App) -> bool {
    probe(app, "settings.state", Value::Null)["front"] == json!(true)
}

/// Whether the colour picker is open.
fn picker_open(app: &mut App) -> bool {
    probe(app, "picker.state", Value::Null)["open"] == json!(true)
}

/// One row of the open page (`settings.row`), `Null` when the page has no such row.
fn row(app: &mut App, id: &str) -> Value {
    probe(app, "settings.row", json!({ "id": id }))
}

/// The page of a row, from the catalogue (`settings.rows` with `catalogue`).
fn page_of(app: &mut App, id: &str) -> Option<String> {
    let cat = probe(app, "settings.rows", json!({ "catalogue": true }));
    cat["rows"]
        .as_array()?
        .iter()
        .find(|r| r["id"].as_str() == Some(id))
        .and_then(|r| r["page"].as_str().map(str::to_string))
}

/// The page the Settings rows answer for (`null` when no page is drawn).
fn page_now(app: &mut App) -> Option<String> {
    probe(app, "settings.rows", json!({}))["page"]
        .as_str()
        .map(str::to_string)
}

/// The stored settings (`<profile>\settings.json`, a JSON object), or an empty object.
fn store(app: &App) -> Value {
    let text = std::fs::read_to_string(app.profile.join("settings.json")).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_else(|_| json!({}))
}

/// One stored key as a string (`""` when absent or not a string).
fn stored_str(app: &App, key: &str) -> String {
    store(app)[key].as_str().unwrap_or("").to_string()
}

/// The pointer's position over the pane: its middle, in css px, a little in from the left.
fn pane_point(app: &mut App) -> (f32, f32) {
    let g = ui_rect(app, "grid");
    let (x, y, w, h) = rect(&g).unwrap_or((0.0, 36.0, 1000.0, 600.0));
    ((x + w / 2.0) as f32, (y + h / 2.0) as f32)
}

/// Wheels the pane until the row's box is inside the pane (`settings.row` visible); true when it is.
fn reveal(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    let at = pane_point(app);
    ctx.until(&format!("row {id} to be in view"), 12_000, &mut || {
        let r = row(app, id);
        if r.is_null() {
            return false;
        }
        if r["visible"] == json!(true) {
            return true;
        }
        let y = r["rect"]["y"].as_f64().unwrap_or(0.0);
        let mid = {
            let g = ui_rect(app, "grid");
            rect(&g)
                .map(|(_, gy, _, gh)| gy + gh / 2.0)
                .unwrap_or(300.0)
        };
        let dy = if y > mid { -160.0 } else { 160.0 };
        let _ = app.session.call(&Request::Pointer {
            x: at.0,
            y: at.1,
            action: PointerAction::Wheel { dx: 0.0, dy },
        });
        false
    })
}

/// Opens Settings from the title bar's cog, and waits until it is in front.
fn open_settings(ctx: &mut Ctx, app: &mut App) -> bool {
    let cog = ui_rect(app, "cog");
    if !click_rect(app, &cog) {
        return false;
    }
    ctx.until("Settings is in front", 8_000, &mut || settings_front(app))
}

/// Chooses a rail page by its rectangle and waits until its rows answer for it.
fn goto_page(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    let r = if id == "about" {
        probe(app, "settings.rail_end", Value::Null)
    } else {
        probe(app, "settings.rail", json!({ "id": id }))
    };
    if let Some(r) = rect(&r) {
        let (x, y) = centre(r);
        let _ = app.session.click(x, y);
    }
    ctx.until(&format!("the {id} page is drawn"), 6_000, &mut || {
        page_now(app).as_deref() == Some(id)
    })
}

/// Shows the page a row lives on and scrolls the row into view. False when either fails.
fn goto_row(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    let Some(page) = page_of(app, id) else {
        return false;
    };
    if page_now(app).as_deref() != Some(page.as_str()) && !goto_page(ctx, app, &page) {
        return false;
    }
    reveal(ctx, app, id)
}

/// Waits for the one tab (PT's first check, before Settings opens), then opens Settings on the
/// Appearance page. The check is recorded here; false when Settings did not open.
fn start_appearance(ctx: &mut Ctx, app: &mut App) -> bool {
    let one = ctx.until("one tab open", 15_000, &mut || tabs(app) == 1);
    ctx.ok(one, "one tab");
    if !open_settings(ctx, app) {
        return false;
    }
    goto_page(ctx, app, "appearance")
}

/// reviewSettings (PT run.mjs:5894): tabbing through a colour that follows Flare stores nothing and offers no
/// Reset, and Tab reaches a swatch. PT's theme editor and its Save are gone (colours without themes,
/// 2026-12-21): their checks are DROPPED notes.
pub fn review_settings(ctx: &mut Ctx) -> Result<(), String> {
    // The marks are Bar: the agent colours walked below live in Mark colours, which Ring (the
    // default) leaves out (rule 1140).
    let alpha = ctx.ensure_world().alpha.clone();
    let mut app = ctx.launch(Launch {
        folders: vec![alpha],
        renderer: Some("software"),
        marks_as_bar: true,
        ..Launch::default()
    })?;
    if !start_appearance(ctx, &mut app) {
        ctx.ok(false, "the cog opens Settings on the Appearance page");
        app.close();
        return Ok(());
    }

    // PT #26: tabbing through a colour that follows the theme leaves it following.
    for id in ["agent-color", "window-accent"] {
        if goto_row(ctx, &mut app, id) {
            let r = row(&mut app, id);
            if let Some((x, y, w, h)) = rect(&r["code_rect"]) {
                let _ = click_at(&mut app, x + w / 2.0, y + h / 2.0);
            }
            let _ = app.session.key("Tab");
            ctx.settle(50);
        }
    }
    ctx.ok(
        stored_str(&app, "flare.term.agentColor").is_empty()
            && stored_str(&app, "flare.window.accent").is_empty(),
        "tabbing through a colour that follows the theme leaves it following",
    );
    let _ = goto_row(ctx, &mut app, "agent-color");
    ctx.ok(
        row(&mut app, "agent-color")["reset"] != json!(true),
        "and offers no Reset",
    );

    // PT #112: Tab walks from each colour's code field to its swatch; Enter there opens the picker
    // of that row, which is the keyboard reaching the swatch. REPLACED: PT's third row is Background; Flare's
    // window colours are menus that draw a code field only on Custom (rule 1756), so the third is the agent
    // question colour, a colour row with a code field that follows the theme.
    for id in ["agent-color", "agent-done-color", "agent-question-color"] {
        if goto_row(ctx, &mut app, id) {
            let r = row(&mut app, id);
            if let Some((x, y, w, h)) = rect(&r["code_rect"]) {
                let _ = click_at(&mut app, x + w / 2.0, y + h / 2.0);
            }
            let _ = app.session.key("Tab");
            let _ = app.session.key("Enter");
            let opened = ctx.until(&format!("Tab reaches {id}'s swatch"), 2_000, &mut || {
                picker_open(&mut app)
            });
            ctx.ok(
                opened,
                format!("Tab goes from {id}'s code field to its swatch"),
            );
            let _ = app.session.key("Escape");
            ctx.until("the picker shuts", 2_000, &mut || !picker_open(&mut app));
        } else {
            ctx.ok(
                false,
                format!("Tab goes from {id}'s code field to its swatch"),
            );
        }
    }
    ctx.settle(50);
    ctx.ok(
        stored_str(&app, "flare.term.agentColor").is_empty()
            && stored_str(&app, "flare.term.agentDoneColor").is_empty()
            && stored_str(&app, "flare.term.agentQuestionColor").is_empty(),
        "tabbing through a shut picker stores nothing",
    );
    ctx.ok(!picker_open(&mut app), "and opens none");

    // PT #28, #112, #8 and #29: the theme editor, a picker inside it and its Save. Flare has no themes and no
    // editor (colours without themes, 2026-12-21); a pick is stored at once.
    // DROPPED: the editor opened from its pencil takes the keyboard
    // DROPPED: Escape closes the editor
    // DROPPED: and the focus is back on the pencil
    // DROPPED: a well in the editor opens the picker
    // DROPPED: Escape closes the picker inside the editor
    // DROPPED: and only the picker: the editor stays open
    // DROPPED: with the focus back on the well's swatch
    // DROPPED: a background is picked before the Custom edit
    // DROPPED: the editor's save keeps the saved agent colour
    // DROPPED: and forgets the picked background

    // PT #27: the dictation key capture, in its own app (dictation on, no model), after this one.
    app.close();
    dictation_capture(ctx);
    Ok(())
}

/// PT #27 (run.mjs 6310-6324): the dictation key capture refuses a letter, and a press elsewhere ends it.
fn dictation_capture(ctx: &mut Ctx) {
    let Some((_world, mut app)) = super::settings_a::seeded_dictation_app(ctx) else {
        ctx.ok(false, "the dictation app starts for the key capture");
        return;
    };
    if !(open_settings(ctx, &mut app) && goto_page(ctx, &mut app, "dictation")) {
        ctx.ok(false, "the Dictation page opens for the key capture");
        app.close();
        return;
    }
    let before = row(&mut app, "dictation-hotkey")["value"].clone();
    let key_at = rect(&row(&mut app, "dictation-hotkey")["rect"]);
    if let Some((x, y, w, h)) = key_at {
        // The key field is the row's right-hand 112px box, 16px in from the row's edge.
        let _ = app
            .session
            .click((x + w - 16.0 - 56.0) as f32, (y + h / 2.0) as f32);
    }
    ctx.until("the key field is capturing", 3_000, &mut || {
        row(&mut app, "dictation-hotkey")["capturing"] == json!(true)
    });
    let _ = app.session.key("KeyA");
    for _ in 0..4 {
        ctx.settle(50);
    }
    let typed = row(&mut app, "dictation-hotkey");
    ctx.ok(
        typed["capturing"] == json!(true) && typed["value"] == before,
        "a letter is not taken as the dictation key",
    );
    // A press elsewhere ends the capture on the window's mouse input (appctl's on_pointer_down). The
    // e2e's pointer does not reach that input, so the press is held by dictation_ctl's unit test
    // (a_press_outside_and_a_blur_cancel_capture), not here.
    ctx.skip("a press elsewhere ends the capture: the e2e pointer does not reach the window's mouse input (dictation_ctl::a_press_outside_and_a_blur_cancel_capture holds it)");
    app.close();
}
