//! Core probes: app state, the grid, geometry, the clipboard, the openers, the start-up trace and
//! the DPI numbers (Task 11). Every probe only looks: nothing here borrows the controller mutably
//! or sets a property (a scan test holds that).
//!
//! Geometry is read from what the window exports (`grid-left`, `tip-x`, the tab rows), from the title
//! bar's own constants and, for the sidebar's cards and buttons, from the arithmetic in `vertical.rs`; a
//! rectangle that is not on the screen is an error that says why, never a guess.

use flare_render::color::{Palette, resolve_bg, resolve_fg};
use flare_render::grid::CellFlags;
use serde_json::{Value, json};
use slint::{ComponentHandle, Model};

use super::{ProbeCtx, ProbeRegistry, vertical};

/// The title bar's height in css pixels (`Theme.bar-height`).
const BAR_H: f32 = 36.0;
/// A title-bar button: 32 wide, 28 high, 4 apart, 6 from the window's right edge.
const BTN_W: f32 = 32.0;
const BTN_H: f32 = 28.0;
const BTN_GAP: f32 = 4.0;
const BTN_RIGHT: f32 = 6.0;
/// The folder arrow at the right end of the sidebar's New tab button (`sidebar.slint`).
const ARROW_W: f32 = 40.0;

/// Adds this file's probes to `r`.
pub fn register(r: &mut ProbeRegistry) {
    r.add("app.state", app_state);
    r.add("grid.text", grid_text);
    r.add("grid.cell", grid_cell);
    r.add("ui.rect", ui_rect);
    r.add("clip.last", clip_last);
    r.add("open.log", open_log);
    r.add("flash.count", flash_count);
    r.add("startup.trace", startup_trace);
    r.add("dpi.state", dpi_state);
    r.add("probe.names", probe_names);
    r.add("memory.breakdown", memory_breakdown);
    r.add("frames.series", frames_series);
    r.add("sidebar.anim", sidebar_anim);
    r.add("pty.written", pty_written);
    r.add("gpu.state", gpu_state);
    r.add("tip.state", tip_state);
    r.add("drawer.state", drawer_state);
}

/// `drawer.state`: the second shell's drawer as it is drawn: whether it has the keyboard, its place (the top edge
/// included), its grid's place, columns and rows, and the text in it. Closed, only `open` and `keys` say something.
fn drawer_state(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let a = ctx.app;
    let shell = ctx
        .ctl
        .try_borrow()
        .map_err(|_| "the controller is busy")?
        .drawer_on_screen()
        .filter(|_| a.get_drawer_shown());
    let Some(shell) = shell else {
        return Ok(json!({ "open": false, "keys": false }));
    };
    let k = scale_of(ctx);
    let (x, w) = (a.get_drawer_left(), a.get_drawer_phys_width() as f32 / k);
    let (cols, rows, text) = shell.with_emu_quiet(|e| {
        let text: Vec<String> = (0..e.rows() as i32).map(|l| e.row_text(l)).collect();
        (e.cols(), e.rows(), text)
    });
    Ok(json!({
        "open": true,
        "keys": a.get_drawer_keys(),
        "rect": rect_json(x, a.get_drawer_edge_y(), w, a.get_drawer_visible_h(), k),
        "grid": rect_json(x, a.get_drawer_top(), w, a.get_drawer_phys_height() as f32 / k, k),
        "cols": cols,
        "rows_n": rows,
        "rows": text,
    }))
}

/// `gpu.state`: the GPU device's generation and whether a new one is on its way (issue #380; Windows only).
fn gpu_state(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    #[cfg(windows)]
    return Ok(crate::gpu_recovery::e2e_state());
    #[cfg(not(windows))]
    Ok(Value::Null)
}

/// `pty.written`: the last bytes Flare wrote to each shell (rule 1120).
fn pty_written(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    Ok(crate::e2e_glue::written_json())
}

/// `frames.series`: every presented frame since the last `Frames` reset, with the sidebar's slide
/// at that frame (the visual tour's per-frame numbers).
fn frames_series(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    Ok(crate::e2e_glue::frame_series())
}

/// `sidebar.anim`: the slide as it is drawn right now (css px), and whether a pin or unpin slide runs.
fn sidebar_anim(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let a = ctx.app;
    Ok(json!({
        "slot": a.get_sidebar_slot_visual(),
        "panel_left": a.get_sidebar_panel_left(),
        "sliding": a.get_sidebar_sliding(),
    }))
}

/// Where the private working set goes (Task 66): the parts the app can count, and the rest.
fn memory_breakdown(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    crate::memory::breakdown()
        .map(|b| b.to_json())
        .ok_or_else(|| "memory.breakdown: the window has not set a source yet".to_string())
}

fn hex(r: u8, g: u8, b: u8) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn scale_of(ctx: &ProbeCtx) -> f32 {
    ctx.app.window().scale_factor()
}

fn css_size(ctx: &ProbeCtx) -> (f32, f32) {
    let s = ctx.app.window().size();
    let k = scale_of(ctx);
    (s.width as f32 / k, s.height as f32 / k)
}

/// One rectangle in css pixels and in device pixels (css times the scale, rounded).
fn rect_json(x: f32, y: f32, w: f32, h: f32, scale: f32) -> Value {
    let d = |v: f32| (v * scale).round() as i64;
    json!({
        "x": x, "y": y, "w": w, "h": h,
        "dx": d(x), "dy": d(y), "dw": d(w), "dh": d(h),
    })
}

fn mark_state_name(n: i32) -> &'static str {
    match n {
        1 => "working",
        2 => "question",
        3 => "finished",
        4 => "failed",
        _ => "none",
    }
}

fn mark_motion_name(n: i32) -> &'static str {
    match n {
        1 => "ring",
        2 => "line",
        3 => "run",
        _ => "none",
    }
}

fn kind_name(row: &crate::TabRow) -> &'static str {
    if row.settings {
        "settings"
    } else {
        match row.agent {
            1 => "claude",
            2 => "codex",
            3 => "agy",
            _ => "shell",
        }
    }
}

fn rows_of(ctx: &ProbeCtx) -> Vec<crate::TabRow> {
    ctx.app.get_tab_rows().iter().collect()
}

/// The hairline in css pixels: max(1, floor(scale)) device pixels (`Px.hair()`).
fn hair(k: f32) -> f32 {
    k.floor().max(1.0) / k
}

/// `Px.snap(l)`: a length rounded to whole device pixels, in css pixels.
fn snap(l: f32, k: f32) -> f32 {
    (l * k).round() / k
}

/// The title mark's room at the left of the title row (`Px.snap(42px) + Px.hair()` wide), the same with the
/// sidebar and on the start page; the row's free part starts after it.
/// macOS (`native-caption`): the traffic lights' corner, `Px.snap(caption-gap) + Px.hair()` (rule 1108).
fn mark_w_of(native: bool, gap: f32, k: f32) -> f32 {
    if native {
        snap(gap, k) + hair(k)
    } else {
        snap(42.0, k) + hair(k)
    }
}

/// The mark's width as this window lays it out.
fn mark_w_in(a: &crate::AppWindow, k: f32) -> f32 {
    mark_w_of(a.get_native_caption(), a.get_caption_gap(), k)
}

/// Pure: which title button `name` is, counted from the right edge (close 0 ... help 4), or why
/// there is none. With the native caption (macOS) the window buttons are AppKit's traffic lights, so
/// the row ends with Settings and then Command help (rule 1108).
fn title_button(name: &str, native: bool, help: bool) -> Result<usize, String> {
    let base = if native { 0 } else { 3 };
    match name {
        "close" | "max" | "min" if native => Err(format!(
            "ui.rect {name}: the window buttons are the native traffic lights here"
        )),
        "close" => Ok(0),
        "max" => Ok(1),
        "min" => Ok(2),
        "cog" => Ok(base),
        "help" if help => Ok(base + 1),
        "help" => Err("ui.rect help: the command help button is not showing".into()),
        _ => Err(format!("ui.rect {name}: not a title button")),
    }
}

/// The sidebar is on the screen: pinned open, or collapsed and slid out.
fn sidebar_shown(a: &crate::AppWindow) -> bool {
    !a.get_sidebar_collapsed() || a.get_sidebar_revealed()
}

/// Where each tab's card is in the sidebar (css px), as `sidebar.state` counts it. Null for a card that is not
/// on the screen: the sidebar is collapsed and not slid out, or the find box hides the row.
fn tab_rects(ctx: &ProbeCtx, rows: &[crate::TabRow]) -> Vec<Value> {
    let shown = sidebar_shown(ctx.app);
    let k = scale_of(ctx);
    let side_w = ctx.app.get_sidebar_width();
    rows.iter()
        .zip(vertical::card_tops(rows, k))
        .map(|(row, top)| {
            if !shown || !row.kept || row.folded {
                return Value::Null;
            }
            let (x, y, w, h) = vertical::card_rect(top, side_w);
            rect_json(x, y + row.offset, w, h, k)
        })
        .collect()
}

/// Pure: the New tab button's two parts, the main part and the folder arrow at its right end.
fn new_tab_parts(side_w: f32, window_h: f32) -> [(f32, f32, f32, f32); 2] {
    let (x, y, w, h) = vertical::new_tab_rect(side_w, window_h);
    let main = w - ARROW_W;
    [(x, y, main, h), (x + main, y, ARROW_W, h)]
}

fn app_state(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let app = ctx.app;
    let k = scale_of(ctx);
    // The window glue's word when it gave one ("gpu" or "software (fallback: <why>)"), else the
    // renderer the run asked for.
    let (told, _) = crate::e2e_hook::hello_info();
    let told = told.to_lowercase();
    let (renderer, fallback) = if told.is_empty() {
        let asked = match ctx.args.renderer {
            crate::config::RendererChoice::Gpu => "gpu",
            crate::config::RendererChoice::Software => "software",
        };
        (asked, None)
    } else {
        let why = told
            .split_once("fallback:")
            .map(|(_, r)| r.trim().trim_end_matches(')').to_string());
        (
            if told.starts_with("gpu") {
                "gpu"
            } else {
                "software"
            },
            why,
        )
    };
    let win = app.window();
    let pos = win.position();
    let size = win.size();

    let (front, tabs_cwd, settings_open, settings_front, hidden) = {
        let c = ctx.ctl.try_borrow().map_err(|_| "the controller is busy")?;
        let st = &c.model().state;
        // Rule 1302: the sessions this machine runs for another machine, never in the strip.
        let hidden: Vec<Value> = c
            .model()
            .hidden()
            .iter()
            .map(|h| json!({"id": h.tab.id, "cwd": h.tab.cwd, "opener": h.opener}))
            .collect();
        (
            st.active_id.clone(),
            st.tabs
                .iter()
                .map(|t| (t.id.clone(), t.cwd.clone()))
                .collect::<Vec<_>>(),
            st.tabs
                .iter()
                .any(|t| t.kind == flare_tabs::tabs::TabKind::Settings),
            st.active_id.as_deref() == Some(flare_tabs::tabs::SETTINGS_ID),
            hidden,
        )
    };
    let rows = rows_of(ctx);
    let tabs: Vec<Value> = rows
        .iter()
        .zip(tab_rects(ctx, &rows))
        .map(|(row, rect)| {
            let id = row.id.to_string();
            let cwd = tabs_cwd
                .iter()
                .find(|(i, _)| *i == id)
                .map(|(_, c)| c.clone())
                .unwrap_or_default();
            json!({
                "id": id,
                "title": row.label.to_string(),
                "tooltip": row.tip.to_string(),
                "cwd": cwd,
                "front": row.active,
                "kind": kind_name(row),
                // Remote sessions PR 7: the logo the tab wears (`mac`, `pc`, `remote` of a system not known, or none).
                "machine": match row.machine {
                    1 => "mac",
                    2 => "pc",
                    3 => "remote",
                    _ => "",
                },
                "mark": {
                    "state": mark_state_name(row.mark_state),
                    "motion": mark_motion_name(row.mark_kind),
                    "colour": hex(row.mark_color.red(), row.mark_color.green(), row.mark_color.blue()),
                },
                "rect": rect,
            })
        })
        .collect();

    let menu_rows: Vec<Value> = app
        .get_menu_rows()
        .iter()
        .map(|r| {
            json!({
                "label": r.label.to_string(),
                "hint": r.hint.to_string(),
                "icon": r.icon.to_string(),
                "logo": !r.logo.is_empty(),
                "logo_icon": r.logo_icon,
                "disabled": r.disabled,
                // The row this one's flyout belongs to, -1 for a row of the menu itself.
                "parent": r.parent,
            })
        })
        .collect();

    let dialog_open = app.get_dialog_open();
    let dialog = json!({
        "open": dialog_open,
        "title": if dialog_open { Value::from(app.get_dialog_title().to_string()) } else { Value::Null },
        "body": if dialog_open { Value::from(format!("{:?}", app.get_dialog_body())) } else { Value::Null },
        "buttons": if dialog_open {
            json!(["Cancel", app.get_dialog_primary().to_string()])
        } else {
            json!([])
        },
        "focus": Value::Null,
    });

    Ok(json!({
        "version": crate::app_facts::version(),
        "renderer": renderer,
        "fallback_reason": fallback,
        "scale": k,
        "window": {
            "x": pos.x, "y": pos.y, "w": size.width, "h": size.height,
            "client_w": size.width, "client_h": size.height,
        },
        "front": front,
        "tabs": tabs,
        "hidden": hidden,
        "sidebar": {
            "open": !app.get_sidebar_collapsed(),
            "collapsed": app.get_sidebar_collapsed(),
            "w": app.get_sidebar_width(),
        },
        "dialog": dialog,
        // `sub`: the row whose flyout is open, -1 for none.
        "menu": { "open": app.get_menu_open(), "sub": app.get_menu_open_sub(), "rows": menu_rows },
        // The folder window (rule 1282).
        "remote_folder": {
            "open": app.get_rfolder_open(),
            "title": app.get_rfolder_title().to_string(),
            "path": app.get_rfolder_path().to_string(),
            "loading": app.get_rfolder_loading(),
            "error": app.get_rfolder_error().to_string(),
            "sessions": app.get_rfolder_sessions().row_count(),
            "names": app
                .get_rfolder_rows()
                .iter()
                .map(|r| r.to_string())
                .collect::<Vec<_>>(),
        },
        "find": {
            "open": app.get_find_open(),
            "query": app.get_find_query().to_string(),
            "readout": app.get_find_readout().to_string(),
        },
        "badge": {
            "text": "Copied",
            "visible": app.get_copied_phase() != 0,
        },
        "tip": {
            "text": app.get_tip_text().to_string(),
            "visible": app.get_tip_visible(),
            "rect": if app.get_tip_visible() { tip_rect(ctx) } else { Value::Null },
        },
        "settings": {
            "open": settings_open,
            "page": Value::Null,
            "front": settings_front,
        },
        "quitting": !win.is_visible(),
    }))
}

fn tip_rect(ctx: &ProbeCtx) -> Value {
    let a = ctx.app;
    rect_json(
        a.get_tip_x(),
        a.get_tip_y(),
        a.get_tip_w(),
        a.get_tip_h(),
        scale_of(ctx),
    )
}

/// The shell tab a grid probe reads: the argument's `tab`, else the one in front.
fn shell_of(
    ctx: &ProbeCtx,
    arg: &Value,
) -> Result<(String, std::sync::Arc<flare_term::handle::TermHandle>), String> {
    let front = ctx
        .ctl
        .try_borrow()
        .map_err(|_| "the controller is busy")?
        .model()
        .state
        .active_id
        .clone()
        .ok_or("no tab is in front")?;
    if let Some(t) = arg.get("tab").and_then(Value::as_str)
        && t != front
    {
        return Err(format!(
            "tab {t} is not in front: only the front tab's grid can be read for now"
        ));
    }
    let h = ctx
        .front
        .clone()
        .ok_or_else(|| format!("tab {front} has no shell"))?;
    Ok((front, h))
}
fn grid_text(ctx: &ProbeCtx, arg: &Value) -> Result<Value, String> {
    let (id, h) = shell_of(ctx, arg)?;
    let title = rows_of(ctx)
        .iter()
        .find(|r| r.id == id.as_str())
        .map(|r| r.label.to_string())
        .unwrap_or_default();
    Ok(h.with_emu_quiet(|e| {
        let rows: Vec<String> = (0..e.rows() as i32).map(|l| e.row_text(l)).collect();
        let (row, col) = e.cursor();
        let visible = e.mode().cursor_visible;
        json!({
            "rows": rows,
            "cols": e.cols(),
            "rows_n": e.rows(),
            "cursor": { "row": row, "col": col, "visible": visible },
            "alt_screen": e.mode().alt_screen,
            "history": e.history_size(),
            "title": title,
        })
    }))
}

fn grid_cell(ctx: &ProbeCtx, arg: &Value) -> Result<Value, String> {
    let row = arg
        .get("row")
        .and_then(Value::as_u64)
        .ok_or("grid.cell needs a row")? as usize;
    let col = arg
        .get("col")
        .and_then(Value::as_u64)
        .ok_or("grid.cell needs a col")? as usize;
    let (_, h) = shell_of(ctx, arg)?;
    let grid = h.with_emu_quiet(|e| e.snapshot());
    if row >= grid.rows() || col >= grid.cols() {
        return Err(format!(
            "cell ({row},{col}) is outside the {} by {} grid",
            grid.rows(),
            grid.cols()
        ));
    }
    let cell = grid.cell(col, row);
    // The colours of the default palette: a theme change moves the defaults, not an explicit RGB.
    let pal = Palette::pt_default();
    let f = cell.flags;
    let fg = resolve_fg(&pal, cell.fg, f.contains(CellFlags::BOLD));
    let bg = resolve_bg(&pal, cell.bg);
    Ok(json!({
        "ch": cell.cluster(),
        "fg": hex(fg.r, fg.g, fg.b),
        "bg": hex(bg.r, bg.g, bg.b),
        "bold": f.contains(CellFlags::BOLD),
        "italic": f.contains(CellFlags::ITALIC),
        "underline": f.contains(CellFlags::UNDERLINE),
        "inverse": f.contains(CellFlags::INVERSE),
        "wide": f.contains(CellFlags::WIDE),
    }))
}

/// `tip.state`: the tooltip the window shows.
fn tip_state(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let a = ctx.app;
    Ok(tip_answer(
        a.get_tip_visible(),
        a.get_tip_text().as_ref(),
        (a.get_tip_x(), a.get_tip_y(), a.get_tip_w(), a.get_tip_h()),
    ))
}

/// The tip.state answer: the text, whether it shows, and where (css px). A hidden tip has no
/// rectangle.
fn tip_answer(visible: bool, text: &str, rect: (f32, f32, f32, f32)) -> Value {
    let (x, y, w, h) = rect;
    json!({
        "text": text,
        "visible": visible,
        "rect": if visible {
            json!({ "x": x, "y": y, "w": w, "h": h })
        } else {
            Value::Null
        },
    })
}

fn ui_rect(ctx: &ProbeCtx, arg: &Value) -> Result<Value, String> {
    let name = arg
        .get("name")
        .and_then(Value::as_str)
        .ok_or("ui.rect needs a name")?;
    let a = ctx.app;
    let k = scale_of(ctx);
    let (w, h) = css_size(ctx);
    // The title buttons, from the right edge: close, maximise, minimise, settings, command help.
    let button = |from_right: usize| {
        let x = w - BTN_RIGHT - BTN_W - from_right as f32 * (BTN_W + BTN_GAP);
        rect_json(x, (BAR_H - BTN_H) / 2.0, BTN_W, BTN_H, k)
    };
    if let Some(n) = name.strip_prefix("tab:") {
        let n: usize = n
            .parse()
            .map_err(|_| format!("ui.rect {name}: not a tab number"))?;
        let rows = rows_of(ctx);
        return match tab_rects(ctx, &rows).into_iter().nth(n) {
            None => Err(format!("ui.rect {name}: no such tab")),
            Some(Value::Null) => Err(format!(
                "ui.rect {name}: its card is not on the screen (the sidebar is collapsed, or the find box hides it)"
            )),
            Some(v) => Ok(v),
        };
    }
    match name {
        "close" | "max" | "min" | "cog" | "help" => {
            title_button(name, a.get_native_caption(), a.get_help_visible()).map(button)
        }
        "mark" => Ok(rect_json(0.0, 0.0, mark_w_in(a, k), BAR_H, k)),
        // The title row's free part, which moves the window: from the mark to the plugins' corner (0 wide with
        // no plugin button, and then it stands at the chips or the buttons).
        "title" => {
            let left = mark_w_in(a, k);
            Ok(rect_json(
                left,
                0.0,
                (a.get_plugin_bar_x() - left).max(0.0),
                BAR_H,
                k,
            ))
        }
        // The New tab button at the sidebar's foot: `new-tab` is its main part, `plus` the arrow that opens the
        // folder menu.
        "new-tab" | "plus" if a.get_has_tabs() && sidebar_shown(a) => {
            let [main, arrow] = new_tab_parts(a.get_sidebar_width(), h);
            let (x, y, w, h) = if name == "plus" { arrow } else { main };
            Ok(rect_json(x, y, w, h, k))
        }
        "new-tab" | "plus" => Err(format!(
            "ui.rect {name}: the sidebar with the New tab button is not on the screen"
        )),
        "grid" => Ok(rect_json(
            a.get_grid_left(),
            a.get_grid_top(),
            a.get_grid_phys_width() as f32 / k,
            a.get_grid_phys_height() as f32 / k,
            k,
        )),
        "sidebar" if !a.get_sidebar_collapsed() => {
            Ok(rect_json(0.0, BAR_H, a.get_sidebar_width(), h - BAR_H, k))
        }
        "sidebar" => Err("ui.rect sidebar: the sidebar is not open".into()),
        "tip" if a.get_tip_visible() => Ok(tip_rect(ctx)),
        "tip" => Err("ui.rect tip: no tooltip is showing".into()),
        "menu" if a.get_menu_open() => Ok(rect_json(
            a.get_menu_panel_x(),
            a.get_menu_panel_y(),
            a.get_menu_w(),
            a.get_menu_h(),
            k,
        )),
        "menu" => Err("ui.rect menu: no menu is open".into()),
        "find" if a.get_find_open() => Ok(rect_json(
            a.get_find_bar_x(),
            a.get_find_bar_y(),
            a.get_find_bar_w(),
            a.get_find_bar_h(),
            k,
        )),
        "find" => Err("ui.rect find: the find bar is not open".into()),
        "badge" if a.get_copied_phase() != 0 => Ok(rect_json(
            a.get_badge_x(),
            a.get_badge_y(),
            a.get_badge_w(),
            a.get_badge_h(),
            k,
        )),
        "badge" => Err("ui.rect badge: the Copied badge is not showing".into()),
        "dialog" if a.get_dialog_open() => Ok(rect_json(
            a.get_dialog_box_x(),
            a.get_dialog_box_y(),
            a.get_dialog_box_w(),
            a.get_dialog_box_h(),
            k,
        )),
        "dialog" => Err("ui.rect dialog: no dialog is open".into()),
        // The folder window's box and its "New tab here" button (rule 1282).
        "remote-folder" if a.get_rfolder_open() => Ok(rect_json(
            a.get_rfolder_box_x(),
            a.get_rfolder_box_y(),
            a.get_rfolder_box_w(),
            a.get_rfolder_box_h(),
            k,
        )),
        "remote-folder-open" if a.get_rfolder_open() => Ok(rect_json(
            a.get_rfolder_open_x(),
            a.get_rfolder_open_y(),
            a.get_rfolder_open_w(),
            a.get_rfolder_open_h(),
            k,
        )),
        "remote-folder" | "remote-folder-open" => {
            Err(format!("ui.rect {name}: the folder window is not open"))
        }
        "start" if a.get_front_kind() == 2 => Ok(rect_json(
            a.get_start_x(),
            a.get_start_y(),
            a.get_start_w(),
            a.get_start_h(),
            k,
        )),
        "start" => Err("ui.rect start: the start page is not showing".into()),
        // The strip the terminal's scrollbar sits in: 6 css px wide on the grid's right edge.
        "scrollbar" if a.get_scroll_on() => Ok(rect_json(
            a.get_scroll_strip_x(),
            a.get_grid_top(),
            a.get_scroll_strip_w(),
            a.get_grid_phys_height() as f32 / k,
            k,
        )),
        "scrollbar" => Err("ui.rect scrollbar: the shell has no history to scroll".into()),
        "panel" | "splitter" | "panel-body" | "panel-image" | "panel-close" | "panel-wrap" => {
            super::panel::rects(ctx, name)
        }
        // A row of the Changes file list (Surfaces stage 6).
        n if n.starts_with("convo-file-") => super::panel::rects(ctx, n),
        // The Files view: a row, its filter, and the way back to it over a file.
        n if n.starts_with("panel-files-") => super::panel::rects(ctx, n),
        // The Preview chip (stage 7).
        "preview-chip" => super::surf7::rects(ctx, name),
        // The "Build ready" chip: a click installs the staged build (2026-11-10).
        "staged-chip" if a.get_staged_chip_shown() => Ok(rect_json(
            a.get_staged_chip_x(),
            a.get_staged_chip_y(),
            a.get_staged_chip_w(),
            a.get_staged_chip_h(),
            k,
        )),
        "staged-chip" => Err("ui.rect staged-chip: no staged build is on offer".into()),
        _ => Err(format!("ui.rect: no such rectangle: {name}")),
    }
}

fn clip_last(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let c = ctx.clip.ok_or("no clipboard stand-in in this run")?;
    Ok(json!({ "text": c.read_text(), "seq": c.sequence() }))
}

fn open_log(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    use crate::openers::OpenedRecord as R;
    let rows: Vec<Value> = crate::openers::recorded()
        .into_iter()
        .map(|r| match r {
            R::Open(p) => json!({ "kind": "open", "path": p }),
            R::Reveal(p) => json!({ "kind": "reveal", "path": p }),
            R::Folder(p) => json!({ "kind": "folder", "path": p }),
        })
        .collect();
    Ok(json!({ "calls": rows }))
}

/// How many times a bell asked the taskbar button to flash under `--e2e` (the real flash is never
/// made there: the window is parked and has no button).
static FLASHES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A bell flashed the taskbar button of a window nobody is looking at.
pub fn record_flash() {
    FLASHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// `flash.count`: how many flashes the bells asked for.
fn flash_count(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    Ok(json!({ "count": FLASHES.load(std::sync::atomic::Ordering::SeqCst) }))
}

fn startup_trace(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let phases: Vec<Value> = crate::startup_trace::snapshot()
        .iter()
        .map(|(p, d)| json!({ "name": p.name(), "ms": d.as_secs_f64() * 1000.0 }))
        .collect();
    let (prompt, usable) = crate::e2e_glue::prompt_marks();
    Ok(json!({
        "line": crate::startup_trace::line(),
        "phases": phases,
        "prompt_ms": prompt,
        "usable_ms": usable,
    }))
}

/// The terminal's padding in device pixels at `scale` (`TERM_PADDING_LOGICAL`, rounded).
fn padding_px(scale: f32) -> u32 {
    (flare_render::metrics::TERM_PADDING_LOGICAL * scale).round() as u32
}

fn dpi_state(ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let k = scale_of(ctx);
    let size = ctx.app.window().size();
    let (cols, rows) = shell_of(ctx, &Value::Null)
        .map(|(_, h)| h.size())
        .unwrap_or((0, 0));
    let pad = padding_px(k);
    let gw = ctx.app.get_grid_phys_width().max(0) as u32;
    let gh = ctx.app.get_grid_phys_height().max(0) as u32;
    // The cell is what the grid's pixels leave after the padding, shared by the cells: exact to
    // the pixels left over (less than one per cell).
    let noted = crate::e2e_hook::cell();
    let cell = |px: u32, n: usize| {
        if n == 0 {
            Value::Null
        } else {
            Value::from(px.saturating_sub(2 * pad) / n as u32)
        }
    };
    Ok(json!({
        "scale": k,
        "grid_cols": cols,
        "grid_rows": rows,
        "cell_w": noted.map_or_else(|| cell(gw, cols), |(w, _)| Value::from(w)),
        "cell_h": noted.map_or_else(|| cell(gh, rows), |(_, h)| Value::from(h)),
        "padding": pad,
        "client_w_px": size.width,
        "client_h_px": size.height,
        "hair_px": (k.floor() as u32).max(1),
    }))
}

fn probe_names(_ctx: &ProbeCtx, _arg: &Value) -> Result<Value, String> {
    let mut r = ProbeRegistry::new();
    super::register_all(&mut r);
    Ok(json!(r.names()))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Rule 1108: on a Mac the row ends with Settings (no window buttons) and its free part starts after
    // the traffic lights' corner; Windows keeps its five buttons and its 42 px mark.
    #[test]
    fn the_title_rects_follow_the_mac_caption() {
        assert_eq!(title_button("cog", false, false), Ok(3));
        assert_eq!(title_button("help", false, true), Ok(4));
        assert_eq!(title_button("close", false, false), Ok(0));
        assert_eq!(title_button("cog", true, false), Ok(0));
        assert_eq!(title_button("help", true, true), Ok(1));
        assert!(title_button("close", true, true).is_err());
        assert!(title_button("help", true, false).is_err());
        assert_eq!(mark_w_of(false, 78.0, 1.0), 43.0);
        assert_eq!(mark_w_of(true, 78.0, 1.0), 79.0);
        assert_eq!(mark_w_of(true, 78.0, 2.0), 79.0);
    }
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use flare_settings::kv::PrefStore;
    use flare_tabs::restore::{NoSessions, SavedTab, SavedTabs, tabs_json};
    use flare_tabs::tabs_store::TabsStore;
    use flare_term::fake::{FakeShells, FakeSpawner};
    use flare_win::window_state::WindowStateStore;
    use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

    use crate::appctl::{AppCtl, Deps, Post, UiMsg};
    use crate::config::Args;
    use crate::tab_host::TabHost;
    use crate::ui_harness::{Harness, SCALES};
    use crate::{AppWindow, e2e_probes};

    type Queue = Arc<Mutex<VecDeque<UiMsg>>>;

    struct Fx {
        h: Harness<AppWindow>,
        ctl: Rc<RefCell<AppCtl>>,
        q: Queue,
        _dir: tempfile::TempDir,
        args: Args,
        reg: ProbeRegistry,
    }

    fn grid_image() -> Image {
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(8, 8);
        for p in buf.make_mut_slice() {
            *p = Rgba8Pixel {
                r: 20,
                g: 20,
                b: 20,
                a: 255,
            };
        }
        Image::from_rgba8(buf)
    }

    fn args() -> Args {
        crate::config::parse_args(&["--e2e".to_string()], None).unwrap()
    }

    impl Fx {
        fn new(scale: f32, tabs: usize) -> Fx {
            let dir = tempfile::tempdir().unwrap();
            let saved = SavedTabs {
                tabs: (1..=tabs)
                    .map(|i| SavedTab {
                        chat: false,
                        name: None,
                        accounts: Vec::new(),
                        cwd: format!("C:\\w\\proj{i:02}"),
                        agent: None,
                        remote: None,
                        session: None,
                    })
                    .collect(),
                active: 0,
                hidden: Vec::new(),
            };
            std::fs::write(dir.path().join("tabs.json"), tabs_json(&saved)).unwrap(); // sync-ok: test code only, never the app
            let prefs = PrefStore::memory();
            let q: Queue = Arc::default();
            let post: Post = {
                let q = q.clone();
                Arc::new(move |m| q.lock().unwrap().push_back(m))
            };
            let waker: Arc<dyn Fn() + Send + Sync> = {
                let post = post.clone();
                Arc::new(move || post(UiMsg::HostWake))
            };
            let host = TabHost::new(
                FakeSpawner::new(),
                FakeShells::new(),
                prefs.clone(),
                waker,
                None,
            );
            let clock = Rc::new(Cell::new(0u64));
            let deps = Deps {
                prefs: prefs.clone(),
                tabs_store: Arc::new(TabsStore::new(
                    dir.path().join("tabs.json"),
                    Duration::from_millis(30),
                )),
                window_store: Arc::new(WindowStateStore::new(
                    dir.path().join("window.json"),
                    Duration::from_millis(30),
                )),
                host,
                lookup: Arc::new(NoSessions),
                is_dir: Arc::new(|_| true),
                home: "C:\\home".to_string(),
                clock: Rc::new(move || clock.get()),
                post,
                clipboard: Rc::new(|_| {}),
                open_url: Rc::new(|_| {}),
                set_grid_source: Rc::new(|_| {}),
                raise: Rc::new(|| {}),
                quit: Rc::new(|| {}),
                hide: Rc::new(|| {}),
                starter_folders: Rc::new(|_| {}),
                launch_folders: Vec::new(),
                e2e: true,
                term: crate::appctl::TermPorts::inert(),
            };
            let h = Harness::new(scale, 1000, 640, || AppWindow::new().unwrap());
            h.comp.set_grid_image(grid_image());
            let ctl = AppCtl::new(&h.comp, deps);
            {
                let weak = Rc::downgrade(&ctl);
                h.comp.on_grid_resized(move |w, hgt, _s| {
                    if let Some(rc) = weak.upgrade()
                        && let Ok(mut c) = rc.try_borrow_mut()
                    {
                        c.on_grid_dims((w / 8).max(2) as usize, (hgt / 16).max(1) as usize);
                    }
                });
            }
            h.advance(0);
            ctl.borrow_mut().refresh();
            let mut reg = ProbeRegistry::new();
            e2e_probes::register_all(&mut reg);
            let fx = Fx {
                h,
                ctl,
                q,
                _dir: dir,
                args: args(),
                reg,
            };
            AppCtl::start_restore(&fx.ctl);
            let t = std::time::Instant::now();
            while !fx.ctl.borrow().model().restore_done() {
                assert!(
                    t.elapsed() < Duration::from_secs(5),
                    "the restore timed out"
                );
                fx.pump();
                std::thread::sleep(Duration::from_millis(5));
            }
            fx.pump();
            fx.ctl.borrow_mut().refresh();
            fx.h.advance(0);
            fx
        }

        fn pump(&self) {
            loop {
                let m = self.q.lock().unwrap().pop_front();
                let Some(m) = m else { break };
                self.ctl.borrow_mut().on_msg(m);
            }
            self.h.advance(0);
        }

        fn probe(&self, name: &str, arg: Value) -> Result<Value, String> {
            let ctx = ProbeCtx {
                app: &self.h.comp,
                ctl: &self.ctl,
                args: &self.args,
                clip: None,
                front: {
                    let c = self.ctl.borrow();
                    c.model()
                        .state
                        .active_id
                        .as_ref()
                        .and_then(|id| c.handle_of(id))
                },
            };
            self.reg.call(name, &ctx, &arg)
        }
    }

    #[test]
    fn every_registered_probe_name_is_unique_and_dotted() {
        let mut r = ProbeRegistry::new();
        e2e_probes::register_all(&mut r);
        let names = r.names();
        assert!(!names.is_empty());
        let set: BTreeSet<_> = names.iter().collect();
        assert_eq!(set.len(), names.len(), "a name is registered twice");
        for n in &names {
            assert!(n.contains('.'), "{n} is not dotted");
            assert!(
                n.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_'),
                "{n} has odd characters"
            );
        }
        for want in [
            "app.state",
            "grid.text",
            "grid.cell",
            "ui.rect",
            "clip.last",
            "open.log",
            "flash.count",
            "startup.trace",
            "dpi.state",
            "dpi.hairlines",
            "render.size",
            "probe.names",
            "frames.series",
            "sidebar.anim",
            "tip.state",
            "drawer.state",
        ] {
            assert!(names.contains(&want), "{want} is missing");
        }
        // The tab bar along the top is gone, and what only it could answer (issue #355).
        for gone in ["strip.state", "drag.state"] {
            assert!(!names.contains(&gone), "{gone} is still here");
        }
    }

    #[test]
    fn a_hidden_tip_has_no_rectangle_and_a_shown_one_has_its_box() {
        let hidden = tip_answer(false, "C:\\a", (1.0, 2.0, 3.0, 4.0));
        assert_eq!(hidden["visible"], json!(false));
        assert!(hidden["rect"].is_null());
        let shown = tip_answer(true, "C:\\a", (1.0, 2.0, 3.0, 4.0));
        assert_eq!(shown["rect"]["w"], json!(3.0));
        assert_eq!(shown["text"], json!("C:\\a"));
    }

    #[test]
    fn the_new_tab_button_ends_with_a_forty_px_arrow() {
        assert_eq!(
            new_tab_parts(220.0, 640.0),
            [(8.0, 598.0, 164.0, 34.0), (172.0, 598.0, 40.0, 34.0)]
        );
    }

    /// (x, y, w, h) of a rectangle in css px.
    fn css(r: &Value) -> [f64; 4] {
        ["x", "y", "w", "h"].map(|k| r[k].as_f64().unwrap_or(-1.0))
    }

    #[test]
    fn a_tabs_rectangle_is_its_card_in_the_sidebar() {
        let f = Fx::new(1.0, 3);
        let rect = |name: &str| f.probe("ui.rect", json!({ "name": name }));
        // A fresh profile: the sidebar is open at 220 px, the first card under the bar (36) and the find box (50).
        assert_eq!(css(&rect("tab:0").unwrap()), [8.0, 86.0, 204.0, 46.0]);
        assert_eq!(css(&rect("tab:1").unwrap()), [8.0, 136.0, 204.0, 46.0]);
        assert_eq!(css(&rect("new-tab").unwrap()), [8.0, 598.0, 164.0, 34.0]);
        assert_eq!(css(&rect("plus").unwrap()), [172.0, 598.0, 40.0, 34.0]);
        // Both probes that name a card say the same.
        let side = f.probe("sidebar.state", Value::Null).unwrap();
        let app = f.probe("app.state", Value::Null).unwrap();
        for i in 0..3 {
            assert_eq!(css(&side["rows"][i]["rect"]), css(&app["tabs"][i]["rect"]));
        }
        assert!(rect("tab:3").is_err(), "there are three tabs");

        // A row the find box hides has no card, and the next one moves up under its 4 px gap.
        let mut rows = rows_of_app(&f);
        rows[1].kept = false;
        f.h.comp
            .set_tab_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
        assert!(rect("tab:1").is_err());
        assert_eq!(css(&rect("tab:2").unwrap()), [8.0, 140.0, 204.0, 46.0]);

        // Collapsed there is no card and no New tab button, until the sidebar slides out.
        f.h.comp.set_sidebar_collapsed(true);
        for name in ["tab:0", "new-tab", "plus", "sidebar"] {
            assert!(rect(name).is_err(), "{name} with the sidebar collapsed");
        }
        let app = f.probe("app.state", Value::Null).unwrap();
        assert!(app["tabs"][0]["rect"].is_null());
        f.h.comp.set_sidebar_revealed(true);
        assert_eq!(css(&rect("tab:0").unwrap()), [8.0, 86.0, 204.0, 46.0]);
        assert!(rect("plus").is_ok());
    }

    #[test]
    fn the_title_rows_free_part_lies_between_the_mark_and_the_buttons() {
        for tabs in [0, 2] {
            let f = Fx::new(1.0, tabs);
            let rect = |name: &str| css(&f.probe("ui.rect", json!({ "name": name })).unwrap());
            let (mark, title) = (rect("mark"), rect("title"));
            assert_eq!(mark[1], 0.0);
            assert_eq!(title[0], mark[0] + mark[2], "{tabs} tabs");
            assert_eq!((title[1], title[3]), (0.0, 36.0));
            // The leftmost title button that shows; Command help does not always.
            let cog = rect("cog");
            assert!(
                title[2] > 0.0 && title[0] + title[2] <= cog[0],
                "{tabs} tabs"
            );
            assert!(f.probe("ui.rect", json!({ "name": "strip" })).is_err());
        }
    }

    fn rows_of_app(f: &Fx) -> Vec<crate::TabRow> {
        f.h.comp.get_tab_rows().iter().collect()
    }

    #[test]
    fn the_slide_and_the_frame_series_answer_for_the_visual_tour() {
        let f = Fx::new(1.0, 1);
        let a = f.probe("sidebar.anim", Value::Null).unwrap();
        assert!(a["slot"].is_number(), "{a}");
        assert!(a["panel_left"].is_number(), "{a}");
        assert_eq!(a["sliding"], false);
        let s = f.probe("frames.series", Value::Null).unwrap();
        assert!(s["frames"].is_array(), "{s}");
        assert!(s["now_age_ms"].is_number(), "{s}");
    }

    #[test]
    fn a_tabs_kind_is_named_by_its_icon() {
        let row = |agent, settings| crate::TabRow {
            agent,
            settings,
            ..Default::default()
        };
        assert_eq!(kind_name(&row(0, false)), "shell");
        assert_eq!(kind_name(&row(1, false)), "claude");
        assert_eq!(kind_name(&row(2, false)), "codex");
        assert_eq!(kind_name(&row(3, false)), "agy");
        assert_eq!(kind_name(&row(0, true)), "settings");
    }

    #[test]
    fn drawer_state_tells_where_the_second_shell_is_and_whether_it_has_the_keys() {
        use crate::shell_drawer::{DrawerParts, drawer_options};
        use flare_term::session::SessionManager;
        let closed = json!({ "open": false, "keys": false });
        for scale in [1.0, 1.5] {
            let f = Fx::new(scale, 1);
            assert_eq!(f.probe("drawer.state", Value::Null).unwrap(), closed);
            f.ctl.borrow_mut().set_drawer(DrawerParts {
                make_mgr: Box::new(|| {
                    SessionManager::new(
                        FakeSpawner::new(),
                        FakeShells::new(),
                        drawer_options(Vec::new()),
                    )
                }),
                view: Rc::default(),
                waker: Arc::new(|| {}),
            });
            let alive = |f: &Fx| {
                let c = f.ctl.borrow();
                let id = c.model().state.active_id.clone();
                id.and_then(|id| c.handle_of(&id))
                    .is_some_and(|h| h.shell_id().is_some())
            };
            let t = std::time::Instant::now();
            while !alive(&f) {
                assert!(t.elapsed() < Duration::from_secs(5), "no shell in the tab");
                f.pump();
                std::thread::sleep(Duration::from_millis(5));
            }
            f.ctl.borrow_mut().toggle_drawer();
            f.h.advance(0);
            let shell = f.ctl.borrow().drawer_on_screen().expect("a second shell");
            shell.with_emu(|e| {
                e.feed(b"second");
            });
            let s = f.probe("drawer.state", Value::Null).unwrap();
            assert_eq!((&s["open"], &s["keys"]), (&json!(true), &json!(true)));
            assert_eq!(s["rows"][0].as_str().map(str::trim_end), Some("second"));
            assert_eq!(s["cols"], shell.size().0);
            assert_eq!(s["rows_n"], shell.size().1);
            // Under the tab's own grid, as wide, with nothing between.
            let main = f.probe("ui.rect", json!({ "name": "grid" })).unwrap();
            assert_eq!(s["rect"]["dx"], main["dx"]);
            assert_eq!(s["rect"]["dw"], main["dw"]);
            let n = |v: &Value| v.as_i64().unwrap();
            assert_eq!(n(&s["rect"]["dy"]), n(&main["dy"]) + n(&main["dh"]));
            assert_eq!(
                n(&s["grid"]["dy"]) + n(&s["grid"]["dh"]),
                n(&s["rect"]["dy"]) + n(&s["rect"]["dh"]),
                "the grid ends where the drawer does"
            );
            f.ctl.borrow_mut().toggle_drawer();
            f.h.advance(0);
            assert_eq!(f.probe("drawer.state", Value::Null).unwrap(), closed);
        }
    }

    #[test]
    fn an_unknown_probe_is_an_error() {
        let f = Fx::new(1.0, 1);
        assert_eq!(
            f.probe("no.such", Value::Null).unwrap_err(),
            "no such probe: no.such"
        );
    }

    #[test]
    fn app_state_lists_tabs_in_their_order_with_the_front_one_marked() {
        let f = Fx::new(1.0, 3);
        let second = f.ctl.borrow().model().state.tabs[1].id.clone();
        f.ctl.borrow_mut().model_mut().pick(&second);
        f.ctl.borrow_mut().refresh();
        f.h.advance(0);
        let s = f.probe("app.state", Value::Null).unwrap();
        let tabs = s["tabs"].as_array().unwrap();
        assert_eq!(tabs.len(), 3);
        let fronts: Vec<bool> = tabs.iter().map(|t| t["front"].as_bool().unwrap()).collect();
        assert_eq!(fronts, [false, true, false]);
        assert_eq!(s["front"], tabs[1]["id"]);
        let cwds: Vec<&str> = tabs.iter().map(|t| t["cwd"].as_str().unwrap()).collect();
        assert_eq!(cwds, ["C:\\w\\proj01", "C:\\w\\proj02", "C:\\w\\proj03"]);
        assert_eq!(tabs[0]["kind"], "shell");
        assert_eq!(tabs[0]["mark"]["state"], "none");
        assert_eq!(tabs[0]["rect"]["w"].as_f64(), Some(204.0));
        assert!(s["window"]["w"].as_u64().unwrap() > 0);
    }

    #[test]
    fn app_state_reports_the_dialog_the_menu_and_the_find_bar() {
        let f = Fx::new(1.0, 2);
        let s = f.probe("app.state", Value::Null).unwrap();
        assert_eq!(s["dialog"]["open"], false);
        assert_eq!(s["menu"]["open"], false);
        assert_eq!(s["find"]["open"], false);

        // No web page is up, so its More button is not there to click.
        let w = f.probe("web.state", Value::Null).unwrap();
        assert_eq!(w["more"]["shown"], false);

        // The dialog: the close question for a tab the app has to ask about is not needed here,
        // the window's own properties are what the probe reads.
        f.h.comp.set_dialog_title("Close?".into());
        f.h.comp.set_dialog_primary("Close tab".into());
        f.h.comp.set_dialog_open(true);
        let s = f.probe("app.state", Value::Null).unwrap();
        assert_eq!(s["dialog"]["open"], true);
        assert_eq!(s["dialog"]["title"], "Close?");
        assert_eq!(s["dialog"]["buttons"], json!(["Cancel", "Close tab"]));

        // The menu: a right click on the first tab opens the tab menu.
        f.h.comp.set_dialog_open(false);
        let r = f.probe("ui.rect", json!({ "name": "tab:0" })).unwrap();
        f.h.right_click(
            r["x"].as_f64().unwrap() as f32 + 5.0,
            r["y"].as_f64().unwrap() as f32 + 5.0,
        );
        f.h.advance(0);
        let s = f.probe("app.state", Value::Null).unwrap();
        assert_eq!(s["menu"]["open"], true);
        assert!(!s["menu"]["rows"].as_array().unwrap().is_empty());
        assert_eq!(s["menu"]["rows"][0]["parent"], -1);
        assert_eq!(s["menu"]["sub"], -1);
        let m = f.probe("ui.rect", json!({ "name": "menu" })).unwrap();
        assert!(m["w"].as_f64().unwrap() > 0.0 && m["h"].as_f64().unwrap() > 0.0);

        // A click on the New tab button's arrow opens the folder menu, "Choose a folder…" first.
        f.h.comp.invoke_menu_dismissed();
        f.h.advance(0);
        let p = f.probe("ui.rect", json!({ "name": "plus" })).unwrap();
        f.h.click(
            (p["x"].as_f64().unwrap() + p["w"].as_f64().unwrap() / 2.0) as f32,
            (p["y"].as_f64().unwrap() + p["h"].as_f64().unwrap() / 2.0) as f32,
        );
        f.h.advance(0);
        let s = f.probe("app.state", Value::Null).unwrap();
        assert_eq!(s["menu"]["open"], true);
        assert_eq!(
            s["menu"]["rows"][0]["label"],
            json!(crate::menus_ui::CHOOSE_FOLDER),
            "{s}"
        );

        // The find bar.
        f.h.comp.set_find_query("needle".into());
        f.h.comp.set_find_readout("1/3".into());
        f.h.comp.set_find_open(true);
        let s = f.probe("app.state", Value::Null).unwrap();
        assert_eq!(s["find"]["open"], true);
        assert_eq!(s["find"]["query"], "needle");
        assert_eq!(s["find"]["readout"], "1/3");
        let b = f.probe("ui.rect", json!({ "name": "find" })).unwrap();
        assert!(b["w"].as_f64().unwrap() > 0.0 && b["h"].as_f64().unwrap() > 0.0);

        // The dialog box and the badge answer once they show, and are errors while they do not.
        assert!(f.probe("ui.rect", json!({ "name": "dialog" })).is_err());
        f.h.comp.set_dialog_open(true);
        let d = f.probe("ui.rect", json!({ "name": "dialog" })).unwrap();
        assert!(d["w"].as_f64().unwrap() > 0.0);
        f.h.comp.set_dialog_open(false);
        assert!(f.probe("ui.rect", json!({ "name": "badge" })).is_err());
        f.h.comp.set_copied_phase(1);
        let g = f.probe("ui.rect", json!({ "name": "badge" })).unwrap();
        assert!(g["w"].as_f64().unwrap() > 0.0 && g["h"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn grid_text_returns_the_visible_rows_and_the_cursor() {
        let f = Fx::new(1.0, 1);
        let h = {
            let c = f.ctl.borrow();
            let id = c.model().state.active_id.clone().unwrap();
            c.handle_of(&id).expect("the front tab has a shell")
        };
        h.with_emu(|e| {
            e.feed(b"hi\r\n$ ");
        });
        let g = f.probe("grid.text", Value::Null).unwrap();
        let rows = g["rows"].as_array().unwrap();
        assert_eq!(rows[0], "hi");
        assert_eq!(rows[1], "$");
        assert_eq!(g["cursor"]["row"], 1);
        assert_eq!(g["cursor"]["col"], 2);
        assert_eq!(g["rows_n"].as_u64().unwrap() as usize, rows.len());
        let c = f.probe("grid.cell", json!({ "row": 0, "col": 1 })).unwrap();
        assert_eq!(c["ch"], "i");
        assert_eq!(c["bold"], false);
        assert!(
            f.probe("grid.cell", json!({ "row": 9999, "col": 0 }))
                .is_err()
        );
    }

    #[test]
    fn ui_rect_gives_device_pixels_that_are_css_times_scale_rounded() {
        for scale in SCALES {
            let f = Fx::new(scale, 2);
            for name in [
                "close", "max", "min", "cog", "tab:0", "tab:1", "grid", "title", "mark", "sidebar",
                "new-tab", "plus",
            ] {
                let r = f.probe("ui.rect", json!({ "name": name })).unwrap();
                for (css, dev) in [("x", "dx"), ("y", "dy"), ("w", "dw"), ("h", "dh")] {
                    let want = (r[css].as_f64().unwrap() as f32 * scale).round() as i64;
                    assert_eq!(r[dev].as_i64().unwrap(), want, "{name}.{dev} at {scale}");
                }
                assert!(
                    r["w"].as_f64().unwrap() > 0.0,
                    "{name} has a width at {scale}"
                );
            }
            // The buttons sit in the title bar, close at the right edge, in a row.
            let close = f.probe("ui.rect", json!({ "name": "close" })).unwrap();
            let max = f.probe("ui.rect", json!({ "name": "max" })).unwrap();
            assert!(max["x"].as_f64().unwrap() < close["x"].as_f64().unwrap());
            assert!(f.probe("ui.rect", json!({ "name": "nonsense" })).is_err());
        }
    }

    #[test]
    fn dpi_state_follows_the_scale() {
        for scale in SCALES {
            let f = Fx::new(scale, 1);
            let d = f.probe("dpi.state", Value::Null).unwrap();
            assert_eq!(d["scale"].as_f64().unwrap() as f32, scale);
            assert_eq!(
                d["hair_px"].as_u64().unwrap(),
                (scale.floor() as u64).max(1)
            );
            assert_eq!(
                d["padding"].as_u64().unwrap(),
                (4.0 * scale).round() as u64,
                "padding at {scale}"
            );
            assert_eq!(
                d["client_w_px"].as_u64().unwrap(),
                (1000.0 * scale).round() as u64
            );
            assert_eq!(
                d["client_h_px"].as_u64().unwrap(),
                (640.0 * scale).round() as u64
            );
            assert!(d["grid_cols"].as_u64().unwrap() > 0);
        }
    }

    #[test]
    fn render_size_reports_the_surface_and_the_grid_texture_at_every_scale() {
        for scale in SCALES {
            let f = Fx::new(scale, 1);
            let r = f.probe("render.size", Value::Null).unwrap();
            assert_eq!(
                r["surface_w"].as_u64().unwrap(),
                (1000.0 * scale).round() as u64,
                "surface_w at {scale}"
            );
            assert_eq!(
                r["surface_h"].as_u64().unwrap(),
                (640.0 * scale).round() as u64,
                "surface_h at {scale}"
            );
            // The fixture's grid image is 8 by 8; the probe reads the image the window holds.
            assert_eq!(r["grid_tex_w"], 8, "grid_tex_w at {scale}");
            assert_eq!(r["grid_tex_h"], 8, "grid_tex_h at {scale}");
            assert!(r["painter"].is_string(), "painter at {scale}");
            assert_eq!(
                r["grid_w"].as_u64().unwrap(),
                f.h.comp.get_grid_phys_width() as u64
            );
        }
    }

    #[test]
    fn dpi_hairlines_are_what_the_window_draws_at_every_scale() {
        for scale in SCALES {
            let f = Fx::new(scale, 1);
            let h = f.probe("dpi.hairlines", Value::Null).unwrap();
            let want = (scale.floor() as u64).max(1);
            for key in ["title_bottom_px", "sidebar_edge_px"] {
                assert_eq!(h[key].as_u64().unwrap(), want, "{key} at {scale}");
            }
        }
    }

    #[test]
    fn startup_and_clip_and_open_probes_answer_without_a_window_side_effect() {
        let f = Fx::new(1.0, 1);
        let t = f.probe("startup.trace", Value::Null).unwrap();
        assert!(t["line"].is_string());
        assert!(
            f.probe("clip.last", Value::Null).is_err(),
            "no clipboard stand-in here"
        );
        assert_eq!(f.probe("flash.count", Value::Null).unwrap()["count"], 0);
        assert!(f.probe("open.log", Value::Null).unwrap()["calls"].is_array());
        let names = f.probe("probe.names", Value::Null).unwrap();
        assert!(names.as_array().unwrap().iter().any(|n| n == "app.state"));
    }

    #[test]
    fn probe_files_never_mutate_the_controller() {
        let banned = [
            ["borrow", "_mut"].concat(),
            [".set", "_"].concat(),
            ["invoke", "_"].concat(),
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/e2e_probes");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            // sync-ok: test code only, never the app
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap(); // sync-ok: test code only, never the app
            // Only the code before the test module counts.
            let code = text.split("#[cfg(test)]").next().unwrap_or("");
            for b in &banned {
                assert!(
                    !code.contains(b.as_str()),
                    "{} uses {b:?}: a probe only looks",
                    path.display()
                );
            }
            seen += 1;
        }
        assert!(seen >= 20, "the scan saw only {seen} files");
    }
}
