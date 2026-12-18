//! The theme-pick driver the scenarios share (M10 D11): Settings from the cog, the Appearance
//! page, the Theme menu wheeled into view, opened and its option clicked, by pointer on the real
//! menu (a pick is a write, so there is no write probe for it). The wall of cards it clicked before
//! went with the theme menus (rules 1751 and 1763).

use flare_e2e_proto::{PointerAction, Request};
use serde_json::{json, Value};

use crate::ctx::{App, Ctx};

/// A rectangle in css px: x, y, w, h.
type Rect4 = (f64, f64, f64, f64);

fn probe(app: &mut App, name: &str, arg: Value) -> Value {
    app.session.probe(name, arg).unwrap_or(Value::Null)
}

fn rect_of(v: &Value) -> Option<Rect4> {
    Some((
        v["x"].as_f64()?,
        v["y"].as_f64()?,
        v["w"].as_f64()?,
        v["h"].as_f64()?,
    ))
}

fn centre(r: Rect4) -> (f32, f32) {
    ((r.0 + r.2 / 2.0) as f32, (r.1 + r.3 / 2.0) as f32)
}

fn ui_rect(app: &mut App, name: &str) -> Option<Rect4> {
    rect_of(&probe(app, "ui.rect", json!({ "name": name })))
}

/// Whether Settings is the tab in front.
pub fn settings_front(app: &mut App) -> bool {
    probe(app, "settings.state", Value::Null)["front"] == json!(true)
}

/// Waits up to `ms` for `cond` without logging a failure when it does not come: a question that
/// may or may not appear. True when it did.
pub fn wait_quiet(ms: u64, cond: &mut dyn FnMut() -> bool) -> bool {
    crate::until::wait_on(&mut crate::until::SystemClock::new(), ms, cond)
}

/// Whether the switch question (a theme pick over unsaved mark colours, rule 1775) is open.
fn ask_open(app: &mut App) -> bool {
    probe(app, "settings.theme", Value::Null)["ask"]["open"] == json!(true)
}

/// One option of the open Select menu (`settings.select`): its id, its rectangle, and whether the menu
/// shows it whole.
#[derive(Debug, Clone)]
pub struct MenuOption {
    pub id: String,
    pub rect: Rect4,
    pub visible: bool,
}

/// The options of `settings.select` in order (empty when no menu is open or a rectangle is missing).
pub fn menu_options(menu: &Value) -> Vec<MenuOption> {
    if menu["open"] != json!(true) {
        return Vec::new();
    }
    menu["options"]
        .as_array()
        .map(|opts| {
            opts.iter()
                .filter_map(|o| {
                    Some(MenuOption {
                        id: o["id"].as_str()?.to_string(),
                        rect: rect_of(&o["rect"])?,
                        visible: o["visible"] == json!(true),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The open Select menu (`settings.select`).
pub fn select_menu(app: &mut App) -> Value {
    probe(app, "settings.select", Value::Null)
}

/// Opens the menu of row `id` (a select, the Theme menu or a colour menu) by a click on its trigger, and
/// clicks the option `option` in it, by pointer (a pick is a write, so there is no write probe for it).
/// True when the option was clicked and the menu closed; the caller checks what the pick did.
pub fn choose_option(ctx: &mut Ctx, app: &mut App, id: &str, option: &str) -> bool {
    if !goto_row(ctx, app, id) {
        return false;
    }
    make_menu_room(ctx, app, id);
    let Some(t) = rect_of(&row(app, id)["trigger"]) else {
        return false;
    };
    let (x, y) = centre(t);
    let _ = app.session.click(x, y);
    let open = ctx.until(&format!("the {id} menu opens"), 4_000, &mut || {
        let m = select_menu(app);
        m["open"] == json!(true) && m["row"].as_str() == Some(id)
    });
    if !open {
        return false;
    }
    let options = menu_options(&select_menu(app));
    let Some(at) = options.iter().position(|o| o.id == option) else {
        // Not listed: the menu is closed again so the page is left as it was.
        let _ = app.session.key("Escape");
        wait_quiet(1_000, &mut || select_menu(app)["open"] != json!(true));
        return false;
    };
    let mut o = options[at].clone();
    if !o.visible {
        // Scrolled out of the menu's box (a low row on a short window): the wheel over the menu scrolls it to its
        // end, as a person would, and the option sits that far up (the probe reads the unscrolled places).
        let Some((mx, my, mw, mh)) = rect_of(&select_menu(app)["rect"]) else {
            return false;
        };
        for _ in 0..4 {
            let _ = app.session.call(&Request::Pointer {
                x: (mx + mw / 2.0) as f32,
                y: (my + mh / 2.0) as f32,
                action: PointerAction::Wheel {
                    dx: 0.0,
                    dy: -400.0,
                },
            });
        }
        for _ in 0..8 {
            ctx.settle(50);
        }
        let end = (options.len() as f64 * 28.0 - (mh - 4.0)).max(0.0);
        o.rect.1 -= end;
        if o.rect.1 < my + 2.0 - 0.5 {
            let _ = app.session.key("Escape");
            return false;
        }
    }
    let (x, y) = centre(o.rect);
    let _ = app.session.click(x, y);
    ctx.until(&format!("the {id} menu closes"), 3_000, &mut || {
        select_menu(app)["open"] != json!(true)
    })
}

/// Wheels the pane so the whole menu of row `id` fits under its trigger, as a person scrolls a low row up
/// before opening it: a menu with too little room below scrolls inside itself (`place_menu`), and an option
/// it scrolls out of view cannot be clicked. Stops when the row nears the pane's top or the page ends.
fn make_menu_room(ctx: &mut Ctx, app: &mut App, id: &str) {
    let Some((gx, gy, gw, gh)) = ui_rect(app, "grid") else {
        return;
    };
    let at = ((gx + gw / 2.0) as f32, (gy + gh / 2.0) as f32);
    let mut last = f64::NAN;
    for _ in 0..12 {
        let r = row(app, id);
        let (Some(t), Some(n)) = (
            rect_of(&r["trigger"]),
            r["option_ids"].as_array().map(Vec::len),
        ) else {
            return;
        };
        // The menu's foot: 4 px under the trigger, 28 px an option and 4 px of padding, 8 px from the edge.
        let foot = t.1 + t.3 + 4.0 + n as f64 * 28.0 + 4.0 + 8.0;
        if foot <= gy + gh || t.1 < gy + 48.0 || (t.1 - last).abs() < 0.5 {
            break;
        }
        last = t.1;
        let _ = app.session.call(&Request::Pointer {
            x: at.0,
            y: at.1,
            action: PointerAction::Wheel {
                dx: 0.0,
                dy: -160.0,
            },
        });
        for _ in 0..3 {
            ctx.settle(50);
        }
    }
    // The pane glides after the wheel: the trigger is clicked once it holds still.
    let mut prev = Value::Null;
    ctx.until(&format!("row {id} to hold still"), 4_000, &mut || {
        let now = row(app, id)["trigger"].clone();
        let still = now == prev && !now.is_null();
        prev = now;
        still
    });
}

/// The theme the Theme menu shows as picked (`term-theme`'s value), "" when the row is not drawn.
pub fn theme_now(app: &mut App) -> String {
    row(app, "term-theme")["value"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// Picks the theme `id` in the Settings Theme menu (rule 1751; the wall of cards before it). The window colour
/// picks stay (rule 1775); a pick over unsaved mark colours asks first, and Discard is taken (Tab, Tab, Enter), as
/// the other scenarios do. True when `id` is in force after.
pub fn pick_theme(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    if !goto_row(ctx, app, "term-theme") {
        return false;
    }
    if theme_now(app) == id {
        return true;
    }
    if !choose_option(ctx, app, "term-theme", id) {
        return false;
    }
    // A switch keeps the window colour picks and lands at once (rule 1775); only unsaved mark colours ask first,
    // and then the question is answered with Discard.
    wait_quiet(2_000, &mut || ask_open(app) || theme_now(app) == id);
    if ask_open(app) {
        let _ = app.session.key("Tab");
        let _ = app.session.key("Tab");
        let _ = app.session.key("Enter");
        wait_quiet(3_000, &mut || !ask_open(app));
    }
    ctx.until(&format!("the {id} theme on"), 4_000, &mut || {
        theme_now(app) == id
    })
}

/// Presses Edit all colours (rule 1752), the one button right in its row, and waits for the editor.
pub fn open_edit_all(ctx: &mut Ctx, app: &mut App) -> bool {
    if !goto_row(ctx, app, "theme-edit") {
        return false;
    }
    let Some((x, y, w, h)) = rect_of(&row(app, "theme-edit")["rect"]) else {
        return false;
    };
    // The button ends 16 px in from the row's right (`SetRowButton`, at least 40 wide): 14 px inside it.
    let _ = app
        .session
        .click((x + w - 16.0 - 14.0) as f32, (y + h / 2.0) as f32);
    ctx.until("the theme editor opens", 4_000, &mut || {
        probe(app, "settings.theme", Value::Null)["editor"]["open"] == json!(true)
    })
}

/// Makes a window colour menu show Custom with its code field (rule 1756): Custom in the menu opens the
/// picker under it, a press in its square writes a colour of its own, and a press outside closes it with
/// that colour kept. True when the row reads Custom with its code field.
pub fn colour_menu_custom(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    if row(app, id)["value"] == json!("custom") {
        return true;
    }
    if !choose_option(ctx, app, id, "custom") {
        return false;
    }
    let open = ctx.until(&format!("the {id} picker opens"), 4_000, &mut || {
        probe(app, "picker.state", Value::Null)["open"] == json!(true)
    });
    if !open {
        return false;
    }
    if let Some(sv) = rect_of(&probe(app, "picker.state", Value::Null)["parts"]["sv"]) {
        let _ = app
            .session
            .click((sv.0 + sv.2 * 0.62) as f32, (sv.1 + sv.3 * 0.37) as f32);
    }
    let custom = ctx.until(&format!("{id} reads Custom"), 4_000, &mut || {
        row(app, id)["value"] == json!("custom")
    });
    // A press outside the popover closes it and keeps the colour: the row's label, clear of every control.
    if let Some((x, y, _, h)) = rect_of(&row(app, id)["rect"]) {
        let _ = app.session.click((x + 24.0) as f32, (y + h / 2.0) as f32);
    }
    let closed = ctx.until(&format!("the {id} picker closes"), 4_000, &mut || {
        probe(app, "picker.state", Value::Null)["open"] != json!(true)
    });
    custom && closed && rect_of(&row(app, id)["code_rect"]).is_some()
}

// ---------------------------------------------------------------- the Settings rows driver
//
// PT's `gotoPref` and `setPref`: Settings open, the page that holds a row shown, the row wheeled
// into view, a pill row picked by the pointer. Shared by the strip, chrome and lifecycle ports.

/// `settings.row` for `id` (`Null` when the open page draws no such row).
pub fn row(app: &mut App, id: &str) -> Value {
    probe(app, "settings.row", json!({ "id": id }))
}

/// The catalogue of every row (`settings.rows` with `catalogue`), in draw order.
pub fn catalogue(app: &mut App) -> Vec<Value> {
    probe(app, "settings.rows", json!({ "catalogue": true }))["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The page that holds row `id`, from the catalogue.
pub fn page_of(app: &mut App, id: &str) -> Option<String> {
    catalogue(app)
        .iter()
        .find(|r| r["id"].as_str() == Some(id))
        .and_then(|r| r["page"].as_str().map(str::to_string))
}

fn page_now(app: &mut App) -> Option<String> {
    probe(app, "settings.rows", json!({}))["page"]
        .as_str()
        .map(str::to_string)
}

/// Opens Settings from the cog and waits until it is in front.
pub fn open_settings(ctx: &mut Ctx, app: &mut App) -> bool {
    if settings_front(app) {
        return true;
    }
    match ui_rect(app, "cog") {
        Some(r) => {
            let (x, y) = centre(r);
            let _ = app.session.click(x, y);
        }
        None => return false,
    }
    ctx.until("Settings is in front", 8_000, &mut || settings_front(app))
}

/// Chooses a rail page by its rectangle and waits until its rows answer for it.
pub fn goto_page(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    if let Some(r) = rect_of(&probe(app, "settings.rail", json!({ "id": id }))) {
        let (x, y) = centre(r);
        let _ = app.session.click(x, y);
    }
    ctx.until(&format!("the {id} page is drawn"), 6_000, &mut || {
        page_now(app).as_deref() == Some(id)
    })
}

/// Wheels the pane until the row's box is inside the pane.
fn reveal(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    let (gx, gy, gw, gh) = ui_rect(app, "grid").unwrap_or((0.0, 36.0, 800.0, 600.0));
    let at = ((gx + gw / 2.0) as f32, (gy + gh / 2.0) as f32);
    ctx.until(&format!("row {id} to be in view"), 12_000, &mut || {
        let r = row(app, id);
        if r.is_null() {
            return false;
        }
        if r["visible"] == json!(true) {
            return true;
        }
        let y = r["rect"]["y"].as_f64().unwrap_or(0.0);
        let dy = if y > gy + gh / 2.0 { -160.0 } else { 160.0 };
        let _ = app.session.call(&Request::Pointer {
            x: at.0,
            y: at.1,
            action: PointerAction::Wheel { dx: 0.0, dy },
        });
        false
    })
}

/// PT's `gotoPref`: Settings open, the page that holds the row shown, the row in view and still.
pub fn goto_row(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    let Some(page) = page_of(app, id) else {
        return false;
    };
    if !open_settings(ctx, app) {
        return false;
    }
    if page_now(app).as_deref() != Some(page.as_str()) && !goto_page(ctx, app, &page) {
        return false;
    }
    if !reveal(ctx, app, id) {
        return false;
    }
    // The pane may still be gliding after the wheel: the row is clicked once it holds still.
    let mut last = Value::Null;
    ctx.until(&format!("row {id} to hold still"), 4_000, &mut || {
        let now = row(app, id)["rect"].clone();
        let still = now == last && !now.is_null();
        last = now;
        still
    })
}

/// True when the row's value is one of `want` (compared in lower case).
pub fn row_is(app: &mut App, id: &str, want: &[&str]) -> bool {
    let v = row(app, id)["value"].as_str().unwrap_or("").to_lowercase();
    want.iter().any(|w| v == *w)
}

/// PT's `setPref`: picks a segment of a pill row by clicking along the row from its right end until
/// the row says the wanted value. A pill is right-aligned, 16 px in from the row's edge.
pub fn pick_seg(ctx: &mut Ctx, app: &mut App, id: &str, want: &[&str]) -> bool {
    if !goto_row(ctx, app, id) {
        return false;
    }
    if row_is(app, id, want) {
        return true;
    }
    for step in 0..30 {
        let r = row(app, id);
        let Some((x, y, w, h)) = rect_of(&r["rect"]) else {
            return false;
        };
        let cx = x + w - 28.0 - f64::from(step) * 10.0;
        if cx < x + w / 2.0 {
            break;
        }
        let _ = app.session.click(cx as f32, (y + h / 2.0) as f32);
        for _ in 0..4 {
            if row_is(app, id, want) {
                return true;
            }
            ctx.settle(25);
        }
    }
    row_is(app, id, want)
}

/// Types a colour into a colour row's code field: the field is clicked, its text cleared, the new
/// text typed and Enter pressed (the row is brought into view first). A window colour menu is set to
/// Custom first, which draws its code field (rule 1756).
pub fn fill_row_colour(ctx: &mut Ctx, app: &mut App, id: &str, text: &str) -> bool {
    if !goto_row(ctx, app, id) {
        return false;
    }
    // A window colour is a menu of named colours (rule 1754): its code field shows on Custom.
    if row(app, id)["kind"] == json!("colourmenu") && !colour_menu_custom(ctx, app, id) {
        return false;
    }
    let Some(r) = rect_of(&row(app, id)["code_rect"]) else {
        return false;
    };
    let (x, y) = centre(r);
    let _ = app.session.click(x, y);
    let _ = app.session.key(crate::chord::FIELD_END);
    for _ in 0..12 {
        let _ = app.session.key("Backspace");
    }
    let _ = app.session.type_text(text);
    let _ = app.session.key("Enter");
    true
}

/// Whether the Save changes of the page in front is lit: a section heading's (Mark colours) or the
/// Appearance page's own row (`picker.save` answers for either).
pub fn save_lit(app: &mut App) -> bool {
    probe(app, "picker.save", Value::Null)["dirty"] == json!(true)
}

/// Whether nothing on the open page runs past the pane's sides: every row's box lies inside the
/// frame (`ui.rect` grid), which is what "nothing scrolls sideways" means for a pane that never
/// scrolls that way. `None` when the page or the frame cannot be read.
pub fn nothing_sideways(app: &mut App) -> Option<bool> {
    let (gx, _, gw, _) = ui_rect(app, "grid")?;
    let rows = probe(app, "settings.rows", json!({}))["rows"]
        .as_array()?
        .clone();
    if rows.is_empty() {
        return None;
    }
    Some(rows.iter().all(|r| {
        let id = r["id"].as_str().unwrap_or("");
        rect_of(&row(app, id)["rect"])
            .is_none_or(|(x, _, w, _)| x >= gx - 0.5 && x + w <= gx + gw + 0.5)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_options_read_their_id_rect_and_flags() {
        let menu = json!({ "open": true, "options": [
            { "id": "paper", "rect": {"x": 1.0, "y": 2.0, "w": 3.0, "h": 4.0}, "visible": true },
            { "id": "pt-default", "visible": true }
        ]});
        let opts = menu_options(&menu);
        assert_eq!(
            opts.len(),
            1,
            "an option with no rectangle is not an option"
        );
        assert_eq!(opts[0].id, "paper");
        assert_eq!(opts[0].rect, (1.0, 2.0, 3.0, 4.0));
        assert!(opts[0].visible);
        assert!(menu_options(&Value::Null).is_empty());
        let closed = json!({ "open": false, "options": menu["options"].clone() });
        assert!(
            menu_options(&closed).is_empty(),
            "a closed menu has no options"
        );
    }
}
