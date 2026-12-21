//! Settings B probes (Task 34): the Theme menu and the open Select menu, the theme editor and its wells, the
//! Save changes buttons, the switch question, the colour picker's state, a row's rectangle and the
//! window's accent. Read-only: every answer comes from the `SettingsBridge` and `Theme` globals,
//! and nothing here sets a property. Rectangles are css pixels in window-client coordinates, as
//! `ui.rect` gives them. Nothing runs without --e2e, because `e2e_glue::install` is the only caller.
//!
//! The geometry is the same arithmetic the `.slint` files use (`view.slint`, `wall.slint`,
//! `colour.slint`, `controls.slint`), written out here so a probe can say where a control is.

use flare_settings::layout::{Metrics, is_narrow, rail_width};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use super::{ProbeCtx, ProbeRegistry};
use crate::{SettingsBridge, Theme};

/// The Theme menu's row (rule 1751).
const THEME_ROW: &str = "term-theme";
/// A select's trigger: 168 wide, 200 with colour dots, 32 high (`SettingsShape`), 10 px from the control before it
/// (`RowControls`). An option of the open menu is 28 high, the first 2 px under the menu's top (`SelectMenu`).
const SELECT_W: f64 = 168.0;
const COLOUR_MENU_W: f64 = 200.0;
const CONTROL_H: f64 = 32.0;
const CONTROL_GAP: f64 = 10.0;
const OPTION_H: f64 = 28.0;
/// A colour row's swatch and its right padding (`SetRowFrame`).
const SWATCH_W: f64 = 36.0;
const SWATCH_H: f64 = 24.0;
const ROW_PAD_RIGHT: f64 = 16.0;
/// The editor's label column and the gap after it, and the editor's title and button heights.
const LABEL_W: f64 = 86.0;
const LABEL_GAP: f64 = 8.0;
const TITLE_H: f64 = 20.0;

/// The buttons of the switch question, in the order `AskThree` numbers them (0, 1, 2).
const ASK_BUTTONS: [&str; 3] = ["Cancel", "Discard", "Save as Custom"];

/// Adds this file's probes to `r`.
pub fn register(r: &mut ProbeRegistry) {
    r.add("settings.theme", settings_theme);
    r.add("settings.colours", settings_colours);
    r.add("settings.row", settings_row);
    r.add("settings.select", settings_select);
}

/// A css rectangle.
#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Rect {
    fn right(self) -> f64 {
        self.x + self.w
    }

    fn bottom(self) -> f64 {
        self.y + self.h
    }

    fn json(self) -> Value {
        json!({ "x": self.x, "y": self.y, "w": self.w, "h": self.h })
    }
}

/// Snaps a css length to whole device pixels at scale `k`.
fn snap(l: f64, k: f64) -> f64 {
    (l * k).round() / k
}

/// `Px.hair()`: `max(1, floor(k))` device pixels, in css px.
fn hair(k: f64) -> f64 {
    k.floor().max(1.0) / k
}

/// Where the Settings frame is in the window, how far its pane is scrolled, and its scale.
#[derive(Clone, Copy)]
struct Frame {
    left: f64,
    top: f64,
    w: f64,
    h: f64,
    k: f64,
    scroll: f64,
}

impl Frame {
    fn pane_x(&self) -> f64 {
        rail_width(self.w)
    }

    fn pad(&self) -> f64 {
        let m = Metrics::reference();
        snap(
            if is_narrow(self.w) {
                m.pad_x_narrow
            } else {
                m.pad_x
            },
            self.k,
        )
    }

    fn content_w(&self) -> f64 {
        let m = Metrics::reference();
        (m.column_max.min(self.w - self.pane_x()) - 2.0 * self.pad()).max(0.0)
    }

    /// A panel at content-y `panel_y`, in window coordinates (the scroll applied).
    fn panel(&self, panel_y: f64, panel_h: f64) -> Rect {
        Rect {
            x: self.left + self.pane_x() + self.pad(),
            y: self.top + panel_y - self.scroll,
            w: self.content_w(),
            h: panel_h,
        }
    }

    /// A row inside a panel: the view adds one hairline to `row_y` and takes one off each side.
    fn row(&self, panel: Rect, row_y: f64, row_h: f64) -> Rect {
        let hr = hair(self.k);
        Rect {
            x: panel.x + hr,
            y: panel.y + hr + row_y,
            w: panel.w - 2.0 * hr,
            h: row_h,
        }
    }

    /// True when `r` lies inside the pane on screen.
    fn in_pane(&self, r: Rect) -> bool {
        r.y >= self.top && r.bottom() <= self.top + self.h
    }
}

fn frame(ctx: &ProbeCtx) -> Frame {
    let k = f64::from(ctx.app.window().scale_factor());
    Frame {
        left: f64::from(ctx.app.get_grid_left()),
        top: f64::from(ctx.app.get_grid_top()),
        w: f64::from(ctx.app.get_grid_phys_width()) / k,
        h: f64::from(ctx.app.get_grid_phys_height()) / k,
        k,
        scroll: f64::from(ctx.app.global::<SettingsBridge>().get_scroll_y()),
    }
}

fn css_window(ctx: &ProbeCtx) -> (f64, f64) {
    let s = ctx.app.window().size();
    let k = f64::from(ctx.app.window().scale_factor());
    (f64::from(s.width) / k, f64::from(s.height) / k)
}

/// A colour row's swatch: right-aligned in its row, 16 px in, centred vertically.
fn colour_swatch(row: Rect) -> Rect {
    Rect {
        x: row.right() - ROW_PAD_RIGHT - SWATCH_W,
        y: row.y + (row.h - SWATCH_H) / 2.0,
        w: SWATCH_W,
        h: SWATCH_H,
    }
}

/// A colour row's code box, left of the swatch (172 px when wide, 76 px otherwise).
fn colour_code(row: Rect, wide: bool) -> Rect {
    let sw = colour_swatch(row);
    let w = if wide { 172.0 } else { 76.0 };
    Rect {
        x: sw.x - 6.0 - w,
        y: sw.y + 1.0,
        w,
        h: 22.0,
    }
}

/// A select's trigger, right-aligned in its row and centred (`SetSelect`, 32 high).
fn menu_trigger(row: Rect, w: f64) -> Rect {
    Rect {
        x: row.right() - ROW_PAD_RIGHT - w,
        y: row.y + (row.h - CONTROL_H) / 2.0,
        w,
        h: CONTROL_H,
    }
}

/// A select's width: 200 for a menu with colour dots (the Theme menu and the colour menus), else 168.
fn select_w(options: &slint::ModelRc<crate::SetOption>) -> f64 {
    if options.row_data(0).is_some_and(|o| o.dot != 0) {
        COLOUR_MENU_W
    } else {
        SELECT_W
    }
}

/// A row shortened on its right by a colour menu and the gap before it: a Custom colour menu draws its code field
/// and swatch there (rule 1756), so the colour row's arithmetic holds on the shortened row.
fn left_of_menu(row: Rect) -> Rect {
    Rect {
        w: row.w - COLOUR_MENU_W - CONTROL_GAP,
        ..row
    }
}

/// The theme editor's layout (`ThemeEditor` in `wall.slint`): its box, whether the preview sits
/// beside the wells, each well's cell, swatch and the Save and Cancel buttons.
struct Editor {
    box_: Rect,
    beside: bool,
    cells: Vec<Rect>,
    swatches: Vec<Rect>,
    save: Rect,
    cancel: Rect,
    card: Rect,
}

fn editor_geometry(win_w: f64, win_h: f64, k: f64, n: usize, any_wide: bool) -> Editor {
    let field_w = if any_wide { 214.0 } else { 118.0 };
    let col_w = LABEL_W + LABEL_GAP + field_w;
    let grid_w = 2.0 * col_w + 24.0;
    let rows = n.div_ceil(2) as f64;
    let grid_h = if rows > 0.0 {
        rows * 24.0 + (rows - 1.0) * 6.0
    } else {
        0.0
    };
    let card_w = 196.0;
    let card_h = 124.0 + 2.0 * hair(k);
    let avail = win_w - 48.0;
    let beside = avail - 40.0 >= grid_w + 24.0 + card_w;
    let inner_h = grid_h + if beside { 0.0 } else { 24.0 + card_h };
    let content_w = if beside {
        grid_w + 24.0 + card_w
    } else {
        grid_w.max(card_w)
    };
    let content_h = 20.0 + TITLE_H + 12.0 + inner_h + 16.0 + 32.0 + 20.0;
    let box_w = snap(avail.min(content_w + 40.0), k);
    let box_h = snap(content_h.min(win_h * 0.85), k);
    let box_x = snap((win_w - box_w) / 2.0, k);
    let box_y = snap((win_h - box_h) / 2.0, k);
    let grid_x = box_x + 20.0;
    let grid_y = box_y + 20.0 + TITLE_H + 12.0;
    let cell = |j: usize| {
        let col = (j % 2) as f64;
        let row = (j / 2) as f64;
        let cx = snap(20.0 + col * (col_w + 24.0), k);
        let cy = snap(20.0 + TITLE_H + 12.0 + row * 30.0, k);
        (box_x + cx, box_y + cy, col_w)
    };
    let cells = (0..n)
        .map(|j| {
            let (x, y, w) = cell(j);
            Rect { x, y, w, h: 24.0 }
        })
        .collect();
    let swatches = (0..n)
        .map(|j| {
            let (x, y, w) = cell(j);
            Rect {
                x: x + w - SWATCH_W,
                y,
                w: SWATCH_W,
                h: SWATCH_H,
            }
        })
        .collect();
    let button_y = grid_y + inner_h + 16.0;
    Editor {
        box_: Rect {
            x: box_x,
            y: box_y,
            w: box_w,
            h: box_h,
        },
        beside,
        cells,
        swatches,
        save: Rect {
            x: grid_x,
            y: button_y,
            w: 100.0,
            h: 32.0,
        },
        cancel: Rect {
            x: grid_x + 108.0 + 8.0,
            y: button_y,
            w: 50.0,
            h: 32.0,
        },
        card: Rect {
            x: grid_x + if beside { grid_w + 24.0 } else { 0.0 },
            y: grid_y + if beside { 0.0 } else { grid_h + 24.0 },
            w: card_w,
            h: card_h,
        },
    }
}

fn hex8(c: slint::Color) -> String {
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        c.red(),
        c.green(),
        c.blue(),
        c.alpha()
    )
}

/// Every Save changes row of the page in front (a row of kind `save`, drawn right-aligned in its
/// row): whether it is lit, where to click it (inside the button, 10 px in from its right edge,
/// clear of the label), and whether the row is on screen.
fn saves(ctx: &ProbeCtx, f: &Frame) -> Vec<Value> {
    let b = ctx.app.global::<SettingsBridge>();
    let mut out = Vec::new();
    for s in b.get_sections().iter() {
        let panel = f.panel(f64::from(s.panel_y), f64::from(s.panel_h));
        // Save changes sits in the theme section's heading since the theme row became a menu (rule 1751): the
        // heading's button, right-aligned 2 px in, with a point 6 px inside its right edge: in the button's 12 px
        // padding, clear of the label's ink, so a pixel read there is the fill.
        if !s.action_label.is_empty() && s.rows.iter().any(|r| r.id == THEME_ROW) {
            let y = f.top + f64::from(s.title_y) - f.scroll;
            let area = Rect {
                x: panel.x,
                y,
                w: panel.w,
                h: 20.0,
            };
            out.push(json!({
                "section": s.id.to_string(),
                "id": THEME_ROW,
                "dirty": s.action_on,
                "title": s.action_label.to_string(),
                "point": { "x": panel.right() - 2.0 - 6.0, "y": y + 10.0 },
                "visible": f.in_pane(area),
            }));
        }
        for r in s.rows.iter() {
            if format!("{:?}", r.kind).to_lowercase() != "save" {
                continue;
            }
            let row = f.row(panel, f64::from(r.y), f64::from(r.h));
            let point = json!({
                "x": row.right() - ROW_PAD_RIGHT - 10.0,
                "y": row.y + row.h / 2.0,
            });
            out.push(json!({
                "section": s.id.to_string(),
                "id": r.id.to_string(),
                "dirty": r.save_dirty,
                "title": r.save_title.to_string(),
                "point": point,
                "visible": f.in_pane(row),
            }));
        }
    }
    out
}

/// `settings.select`: the open Select menu (a select row's, or a colour menu's): whether it is open, its row, the
/// pick, the highlight, its box and each option's id, name and rectangle in window css px. The menu is drawn at
/// the bridge's `select-x/y/w/h` over the whole window; an option is 28 high from 2 px under its top. A menu taller
/// than `select-h` scrolls: an option past the box says `visible: false` (the Theme and colour menus fit whole).
fn settings_select(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let b = ctx.app.global::<SettingsBridge>();
    let (x, y, w, h) = (
        f64::from(b.get_select_x()),
        f64::from(b.get_select_y()),
        f64::from(b.get_select_w()),
        f64::from(b.get_select_h()),
    );
    let options: Vec<Value> = b
        .get_select_options()
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let r = Rect {
                x,
                y: y + 2.0 + i as f64 * OPTION_H,
                w,
                h: OPTION_H,
            };
            json!({
                "id": o.id.to_string(),
                "name": o.name.to_string(),
                "rect": r.json(),
                "visible": r.bottom() <= y + h - 2.0 + 0.5,
            })
        })
        .collect();
    Ok(json!({
        "open": b.get_select_open(),
        "row": b.get_select_row().to_string(),
        "value": b.get_select_value().to_string(),
        "highlight": b.get_select_highlight(),
        "rect": Rect { x, y, w, h }.json(),
        "options": options,
    }))
}

/// `settings.theme`: the Theme menu (its row, pick, trigger and options), the theme editor (open,
/// its wells, its Save and Cancel), the colour picker (open, its colour), the switch question
/// (open, its buttons in order) and every section's Save changes (dirty, lit, where to click).
pub(super) fn settings_theme(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let b = ctx.app.global::<SettingsBridge>();
    let f = frame(ctx);
    let (ww, wh) = css_window(ctx);

    // The Theme menu (rule 1751): its row, the pick, its trigger and its options.
    let mut menu_json = Value::Null;
    for s in b.get_sections().iter() {
        for r in s.rows.iter() {
            if r.id.as_str() == THEME_ROW {
                let panel = f.panel(f64::from(s.panel_y), f64::from(s.panel_h));
                let row = f.row(panel, f64::from(r.y), f64::from(r.h));
                menu_json = json!({
                    "row": row.json(),
                    "value": r.value.to_string(),
                    "trigger": menu_trigger(row, select_w(&r.options)).json(),
                    "visible": f.in_pane(row),
                    "options": r.options.iter().map(|o| o.id.to_string()).collect::<Vec<_>>(),
                });
            }
        }
    }

    // The editor, as the view lays it out for the wells it holds.
    let wells: Vec<_> = b.get_editor_wells().iter().collect();
    let any_wide = wells.iter().any(|w| w.wide);
    let geo = editor_geometry(ww, wh, f.k, wells.len(), any_wide);
    let wells_json: Vec<Value> = wells
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let cell = geo.cells.get(i).copied().unwrap_or(geo.box_);
            let sw = geo.swatches.get(i).copied().unwrap_or(geo.box_);
            // The text field runs from the label's column to the swatch; a click at its left part
            // lands in it.
            let field = Rect {
                x: cell.x + LABEL_W + LABEL_GAP,
                y: cell.y,
                w: cell.w - LABEL_W - LABEL_GAP,
                h: 24.0,
            };
            json!({
                "key": w.key.to_string(),
                "label": w.label.to_string(),
                "text": w.text.to_string(),
                "colour": hex8(w.colour),
                "wide": w.wide,
                "open": w.open,
                "swatch": sw.json(),
                "field": field.json(),
            })
        })
        .collect();
    let preview = b.get_editor_preview();
    let editor = json!({
        "open": b.get_editor_open(),
        "box": geo.box_.json(),
        "beside": geo.beside,
        "wells": wells_json,
        "save": geo.save.json(),
        "cancel": geo.cancel.json(),
        "card": geo.card.json(),
        "preview": { "id": preview.id.to_string(), "bg": hex8(preview.bg), "fg": hex8(preview.fg) },
    });

    Ok(json!({
        "menu": menu_json,
        "editor": editor,
        "picker": {
            "open": b.get_picker_open(),
            "label": b.get_picker_label().to_string(),
            "now": hex8(b.get_picker_now()),
            "start": hex8(b.get_picker_start()),
            "solid": hex8(b.get_picker_solid()),
        },
        "ask": {
            "open": b.get_ask_open(),
            "buttons": ASK_BUTTONS,
            "rects": ask_rects(ctx),
        },
        "saves": saves(ctx, &f),
    }))
}

/// The switch question's three buttons in window css px, in `ASK_BUTTONS` order (`Null` when the
/// window does not report them): `[{ x, y, w, h }, ...]`.
fn ask_rects(ctx: &ProbeCtx) -> Value {
    let r: Vec<f32> = ctx.app.get_ask_rects().iter().collect();
    if r.len() != 12 {
        return Value::Null;
    }
    Value::Array(
        r.chunks(4)
            .map(|c| json!({ "x": c[0], "y": c[1], "w": c[2], "h": c[3] }))
            .collect(),
    )
}
/// `settings.colours`: the accent the window paints and the ink its primary buttons wear, with the ground
/// and the chosen-row fill (`hover_hi`), as `Theme` holds them (`#rrggbbaa`).
fn settings_colours(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let t = ctx.app.global::<Theme>();
    Ok(json!({
        "accent": hex8(t.get_accent()),
        "accent_solid": hex8(t.get_accent_solid()),
        "on_accent": hex8(t.get_on_accent()),
        "ground": hex8(t.get_ground()),
        "hover_hi": hex8(t.get_hover_hi()),
    }))
}

/// `settings.row { id }`: one row of the open page: its rectangle, whether it is inside the pane,
/// its kind, its value, a Reset link, and for a colour row its code box and swatch; for a select
/// its option names. `null` when the page has no such row.
fn settings_row(ctx: &ProbeCtx, arg: &Value) -> Result<Value, String> {
    let id = arg
        .get("id")
        .and_then(Value::as_str)
        .ok_or("settings.row needs an id")?;
    let b = ctx.app.global::<SettingsBridge>();
    let f = frame(ctx);
    for s in b.get_sections().iter() {
        for r in s.rows.iter() {
            if r.id.as_str() != id {
                continue;
            }
            let panel = f.panel(f64::from(s.panel_y), f64::from(s.panel_h));
            let row = f.row(panel, f64::from(r.y), f64::from(r.h));
            let kind = format!("{:?}", r.kind).to_lowercase();
            let mut out = json!({
                "id": id,
                "rect": row.json(),
                "visible": f.in_pane(row),
                "kind": kind,
                "label": r.label.to_string(),
                "sub": r.sub.to_string(),
                "warn": r.warn,
                "buttons": r.buttons.iter().map(|b| json!({"id": b.id.to_string(), "off": b.off})).collect::<Vec<_>>(),
                "value": r.value.to_string(),
                "on": r.on,
                "capturing": r.capturing,
                "reset": r.reset,
                "save_dirty": r.save_dirty,
                "colour": hex8(r.colour),
                "code": r.code.to_string(),
                "options": r.options.iter().map(|o| o.name.to_string()).collect::<Vec<_>>(),
            });
            if kind == "colour" {
                out["code_rect"] = colour_code(row, r.code_wide).json();
                out["swatch"] = colour_swatch(row).json();
            }
            // A select or a colour menu: where its trigger is (rules 1751 and 1754); a colour menu on Custom also
            // draws its code field and swatch left of the trigger (rule 1756).
            if kind == "select" || kind == "colourmenu" {
                out["trigger"] = menu_trigger(row, select_w(&r.options)).json();
                out["option_ids"] = json!(
                    r.options
                        .iter()
                        .map(|o| o.id.to_string())
                        .collect::<Vec<_>>()
                );
            }
            if kind == "colourmenu" && r.value.as_str() == "custom" {
                out["code_rect"] = colour_code(left_of_menu(row), r.code_wide).json();
                out["swatch"] = colour_swatch(left_of_menu(row)).json();
            }
            return Ok(out);
        }
    }
    Ok(Value::Null)
}
