//! Settings A scenarios (Task 33): options, settingsLook, settingsSearch, settingsKeys. Each follows
//! its Prism Terminal line (PT: run.mjs, 5088, 5375, 5510, 5607); a body says where Flare differs.
//! Flare answers through the `settings.rows` and `settings.search` probes (the `SettingsBridge`
//! global), `settings.rail` (the rail's rectangle) and `ui.rect` (the title buttons).

use std::collections::BTreeSet;

use flare_e2e_proto::Request;
use serde_json::{json, Value};

use super::driver;
use super::strip::snap;
use crate::ctx::{App, Ctx, Launch};
use crate::pixels::{contrast, mix, Rgb};
use crate::world::World;

/// A row's icon tile is 32 css px square, 14 px in from the row's left edge, and the label column
/// starts 14 px after it (`SetRowFrame`: padding-left 14, the tile, spacing 14).
const TILE: f64 = 32.0;
const TILE_X: f64 = 14.0;
const LABEL_X: f64 = TILE_X + TILE + 14.0;

/// What the pixels say about one drawn row of the open page.
struct RowLook {
    /// The best contrast of the label's ink against the panel, and of the subtext's (`None`
    /// when the row has no subtext).
    label: f64,
    sub: Option<f64>,
    /// The icon's best contrast against its tile.
    icon: f64,
    /// The tile's width and height in css px, read from the paint.
    tile: (f64, f64),
    /// Where the row's top hairline starts, in css px from the row's left edge (`None` for a
    /// first row, which has none).
    rule_from: Option<f64>,
}

/// Reads a plain row of the open page from a snapshot: one with a top hairline (`with_rule`) or the
/// first of a panel (none). The row must be
/// in view; `None` when it is not or the page has no such row.
fn read_row_look(ctx: &mut Ctx, app: &mut App, with_rule: bool, name: &str) -> Option<RowLook> {
    let page = rows_now(app);
    let rows = page["rows"].as_array()?.clone();
    // A row has a top hairline unless it is the first of its panel.
    let firsts: Vec<String> = page["sections"]
        .as_array()?
        .iter()
        .filter_map(|s| s["ids"][0].as_str().map(str::to_string))
        .collect();
    let r = rows.iter().find(|r| {
        str_of(r, "block") == "row" && firsts.iter().any(|f| f == str_of(r, "id")) != with_rule
    })?;
    let has_sub = !str_of(r, "sub").is_empty();
    let id = str_of(r, "id").to_string();
    let rr = probe(app, "settings.row", json!({ "id": id }));
    if rr["visible"] != json!(true) {
        return None;
    }
    let (x, y, w, h) = boxed(&rr["rect"])?;
    let s = snap(ctx, app, name)?;
    let k = scale_of(app);
    let dev = |v: f64| (v * k).round().max(0.0) as u32;
    let ground: Rgb = s.at(dev(x + 4.0), dev(y + h / 2.0));
    // The best contrast over the pixels of a css box against `bg`.
    let best = |x0: f64, x1: f64, y0: f64, y1: f64, bg: Rgb| -> f64 {
        let mut top: f64 = 1.0;
        for py in dev(y0)..=dev(y1) {
            for px in dev(x0)..=dev(x1) {
                top = top.max(contrast(s.at(px, py), bg));
            }
        }
        top
    };
    let mid = y + h / 2.0;
    let label = best(
        x + LABEL_X,
        x + LABEL_X + 120.0,
        mid - 17.0,
        mid - 3.0,
        ground,
    );
    let sub = has_sub.then(|| {
        best(
            x + LABEL_X,
            x + LABEL_X + 120.0,
            mid + 4.0,
            mid + 17.0,
            ground,
        )
    });
    // The tile: its fill against the panel, in a box a little larger than the tile.
    let (ty0, ty1) = (mid - TILE / 2.0, mid + TILE / 2.0);
    let near = |c: Rgb| (0..3).any(|i| i32::from(c[i]) - i32::from(ground[i]) != 0);
    let mut bb: Option<(u32, u32, u32, u32)> = None;
    for py in dev(ty0 - 6.0)..=dev(ty1 + 6.0) {
        for px in dev(x + 6.0)..=dev(x + LABEL_X - 6.0) {
            if near(s.at(px, py)) {
                bb = Some(match bb {
                    None => (px, py, px, py),
                    Some((a, b, c, d)) => (a.min(px), b.min(py), c.max(px), d.max(py)),
                });
            }
        }
    }
    let tile = bb.map_or((0.0, 0.0), |(a, b, c, d)| {
        (f64::from(c - a + 1) / k, f64::from(d - b + 1) / k)
    });
    let tile_bg = s.at(dev(x + TILE_X + 1.5), dev(mid));
    let icon = best(
        x + TILE_X + 6.0,
        x + TILE_X + TILE - 6.0,
        ty0 + 6.0,
        ty1 - 6.0,
        tile_bg,
    );
    // The hairline: the first pixel along the row's top edge that is not the panel's.
    let rule_from = if !with_rule {
        None
    } else {
        let line_ground = s.at(dev(x + 2.0), dev(y));
        (dev(x + 2.0)..dev(x + w)).find_map(|px| {
            let c = s.at(px, dev(y));
            ((0..3).any(|i| i32::from(c[i]) - i32::from(line_ground[i]) != 0))
                .then(|| f64::from(px) / k - x)
        })
    };
    Some(RowLook {
        label,
        sub,
        icon,
        tile,
        rule_from,
    })
}

/// The pages of the rail, in the rail's order.
const PAGES: [&str; 8] = [
    "appearance",
    "terminal",
    "agents",
    "accounts",
    "dictation",
    "machines",
    "diagnostics",
    "about",
];

/// A probe's answer, `Null` when it fails (a check on it then reads false).
fn probe(app: &mut App, name: &str, arg: Value) -> Value {
    app.session.probe(name, arg).unwrap_or(Value::Null)
}

/// A rectangle value (`x`, `y`, `w`, `h`) as a tuple, in css pixels.
fn boxed(v: &Value) -> Option<(f64, f64, f64, f64)> {
    Some((
        v["x"].as_f64()?,
        v["y"].as_f64()?,
        v["w"].as_f64()?,
        v["h"].as_f64()?,
    ))
}

/// A `ui.rect` answer for a named surface (`cog`, `grid`, ...), `None` when there is none.
fn rect(app: &mut App, name: &str) -> Option<(f64, f64, f64, f64)> {
    boxed(&probe(app, "ui.rect", json!({ "name": name })))
}

/// The centre of a css rectangle, as the pointer wants it.
fn centre(r: (f64, f64, f64, f64)) -> (f32, f32) {
    ((r.0 + r.2 / 2.0) as f32, (r.1 + r.3 / 2.0) as f32)
}

/// Clicks the centre of the named `ui.rect`; false when the app has no such rectangle.
fn click_rect(app: &mut App, name: &str) -> bool {
    match rect(app, name) {
        Some(r) => {
            let (x, y) = centre(r);
            app.session.click(x, y).is_ok()
        }
        None => false,
    }
}

/// The rectangle of a rail item, `None` for an unknown page. About is pinned to the rail's bottom,
/// so its box comes from `settings.rail_end`; the other pages come from `settings.rail`.
fn rail_rect(app: &mut App, id: &str) -> Option<(f64, f64, f64, f64)> {
    if id == "about" {
        return boxed(&probe(app, "settings.rail_end", Value::Null));
    }
    boxed(&probe(app, "settings.rail", json!({ "id": id })))
}

/// The number of tabs the app shows now.
fn tabs(app: &mut App) -> usize {
    app.session.state().map(|s| s.tabs.len()).unwrap_or(0)
}

/// The scale of the app (device pixels per css pixel).
fn scale_of(app: &mut App) -> f64 {
    app.session
        .state()
        .map(|s| f64::from(s.scale))
        .unwrap_or(1.0)
}

/// True while the Settings tab is in front.
fn settings_front(app: &mut App) -> bool {
    probe(app, "settings.state", Value::Null)["front"] == json!(true)
}

/// The rows the open Settings page draws (`settings.rows`).
fn rows_now(app: &mut App) -> Value {
    probe(app, "settings.rows", json!({}))
}

/// The page id the Settings rows answer for (`null` when no page is drawn).
fn page_now(app: &mut App) -> Option<String> {
    rows_now(app)["page"].as_str().map(str::to_string)
}

/// The find field's answer (`settings.search`).
fn search_now(app: &mut App) -> Value {
    probe(app, "settings.search", Value::Null)
}

/// Opens Settings from the title bar's cog, and waits until it is in front. A click that lands
/// while the window is still laying out after its first resize (seen on the Mac runner with a fresh
/// GPU window and the sidebar sliding in) is not taken as an answer: the cog is read and clicked once
/// more before the wait that records.
fn open_settings(ctx: &mut Ctx, app: &mut App) -> bool {
    if !click_rect(app, "cog") {
        return false;
    }
    let first = crate::until::wait_on(&mut crate::until::SystemClock::new(), 3_000, &mut || {
        settings_front(app)
    });
    if !first && !settings_front(app) {
        let _ = click_rect(app, "cog");
    }
    ctx.until("Settings is in front", 8_000, &mut || settings_front(app))
}

/// Chooses a rail page by its rectangle and waits until the rows answer for it.
fn goto_page(ctx: &mut Ctx, app: &mut App, id: &str) -> bool {
    if let Some(r) = rail_rect(app, id) {
        let (x, y) = centre(r);
        let _ = app.session.click(x, y);
    }
    // The About page draws its cards as blocks, not rows, so it has no row count to wait for.
    ctx.until(&format!("the {id} page is drawn"), 6_000, &mut || {
        page_now(app).as_deref() == Some(id)
            && (id == "about" || rows_now(app)["count"].as_u64().unwrap_or(0) > 0)
    })
}

/// The string at `key` of a JSON object, empty when there is none.
fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// True when `list` holds `id`.
fn has(list: &[String], id: &str) -> bool {
    list.iter().any(|x| x == id)
}

/// Sets the window's client size in css pixels (the e2e's `Resize`).
fn resize(app: &mut App, w: f32, h: f32) -> bool {
    app.session.call(&Request::Resize { w, h }).is_ok()
}

/// Sets the window's client size and waits until the window is laid out at the new width. The resize
/// is asked of the OS and lands a little later (a fresh GPU window on the Mac runner took a while): a
/// click read off the old size, such as the cog's at the old right edge, misses (CI run 43280904565,
/// the key capture's Settings never opened). True when the width arrived.
fn resize_settled(ctx: &mut Ctx, app: &mut App, w: f32, h: f32) -> bool {
    if !resize(app, w, h) {
        return false;
    }
    ctx.until(
        &format!("the window to be {w} css px wide"),
        5_000,
        &mut || {
            let d = probe(app, "dpi.state", Value::Null);
            let k = d["scale"].as_f64().unwrap_or(1.0);
            d["client_w_px"].as_f64() == Some((f64::from(w) * k).round())
        },
    )
}

/// Gives the find field the keyboard, as PT's `find.focus()` does: a click in the field's box
/// (`settings.find_rect`). Where the field is folded (the narrow frame) there is no box to click,
/// and Ctrl+F is the terminal's find bar, not Settings', so the result is false.
fn focus_find(app: &mut App) -> bool {
    match boxed(&probe(app, "settings.find_rect", Value::Null)) {
        Some(r) => {
            // The window is never focused in the e2e (it may not take the foreground): the
            // window's own focus event is sent first, as a person returning to it would.
            let _ = app.session.call(&Request::Focus { on: true });
            let (x, y) = centre(r);
            app.session.click(x, y).is_ok()
        }
        None => false,
    }
}

/// The Settings test starts with one tab open on the alpha folder (PT: `args: [w.alpha]`). The marks
/// are Bar, so every row of the catalogue is drawn and found, the Mark colours' three included
/// (Ring, the default, leaves that section out: rule 1140).
fn launch_with_tab(ctx: &mut Ctx) -> Result<App, String> {
    let alpha = ctx.ensure_world().alpha.clone();
    ctx.launch(Launch {
        folders: vec![alpha],
        renderer: Some("software"),
        tabs_along_the_top: true,
        marks_as_bar: true,
        ..Launch::default()
    })
}

/// The rgb of a `#rrggbb` string (black when it is not one).
fn rgb_of_hex(hex: &str) -> [u8; 3] {
    let h = hex.trim_start_matches('#');
    let ch = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    [ch(0), ch(2), ch(4)]
}

/// The rgb and alpha (0 to 1) of a `#rrggbbaa` string.
fn hex8_of(hex: &str) -> Option<(Rgb, f64)> {
    let h = hex.trim_start_matches('#');
    let ch = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    Some(([ch(0)?, ch(2)?, ch(4)?], f64::from(ch(6)?) / 255.0))
}

/// The colour of the device pixel (x, y) of the last snapshot, `None` when there is none there.
fn pixel(app: &mut App, x: f64, y: f64) -> Option<[u8; 3]> {
    let (x, y) = (x.round().max(0.0) as u32, y.round().max(0.0) as u32);
    match app.session.call(&Request::Pixel { x, y }) {
        Ok(flare_e2e_proto::Reply::Pixel { rgba }) => Some([rgba[0], rgba[1], rgba[2]]),
        _ => None,
    }
}

/// PT: run.mjs:5088-5230. Every terminal option is on the page, each core section is drawn once in
/// one panel in the list's order, this app's own rows are listed and drawn, and nothing else claims
/// to be a setting. The layout checks run on the rows' heights and the Theme menu's options; the Flare bridge
/// does not carry the icon tile, the panel's corner, the rule or the padding (skipped, with why).
pub fn options(ctx: &mut Ctx) -> Result<(), String> {
    let mut app = launch_with_tab(ctx)?;
    ctx.until("one tab open", 15_000, &mut || tabs(&mut app) == 1);
    if !open_settings(ctx, &mut app) {
        ctx.ok(false, "the cog opens Settings");
        app.close();
        return Ok(());
    }
    // The catalogue of rows, read as data (PT reads the option tables as text).
    let cat = probe(&mut app, "settings.rows", json!({ "catalogue": true }));
    let all: Vec<Value> = cat["rows"].as_array().cloned().unwrap_or_default();
    // PT's `onlyWhere` rows (the GPU row) are not wanted on a PC without an NVIDIA card, which this run is.
    let core: Vec<Value> = all
        .iter()
        .filter(|r| str_of(r, "source") != "app")
        .filter(|r| !r["only_nvidia"].as_bool().unwrap_or(false))
        .cloned()
        .collect();
    let wanted: Vec<String> = core.iter().map(|r| str_of(r, "id").to_string()).collect();
    ctx.ok(
        wanted.len() >= 21 && has(&wanted, "help-enabled") && has(&wanted, "diag-verbose"),
        format!(
            "the core lists the terminal, dictation, help and diagnostics options ({})",
            wanted.len()
        ),
    );
    ctx.ok(
        core.iter().all(|r| !str_of(r, "section").is_empty()),
        "and every entry names its section",
    );

    // Every page, in turn: every id drawn (rows and blocks), the rows drawn as settings, the
    // sections, and the page answers for the layout checks.
    let mut shown: BTreeSet<String> = BTreeSet::new();
    let mut shown_rows: BTreeSet<String> = BTreeSet::new();
    let mut sections: Vec<Value> = Vec::new();
    let mut per_page: Vec<(&str, Value)> = Vec::new();
    for tab in PAGES {
        goto_page(ctx, &mut app, tab);
        if tab == "terminal" {
            // The Shell section is drawn when the worker's shell list arrives, a moment after the
            // page itself: read the rows once it is there (it never arriving still fails below).
            ctx.until("the Shell section is drawn", 6_000, &mut || {
                rows_now(&mut app)["rows"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|r| str_of(r, "id") == "term-shell"))
            });
        }
        if tab == "machines" {
            // The page reads machines.json and ~/.ssh/config on a worker: its add row comes a moment later.
            ctx.until("the Machines page is drawn", 6_000, &mut || {
                rows_now(&mut app)["rows"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|r| str_of(r, "id") == "machines-add"))
            });
        }
        let v = rows_now(&mut app);
        for r in v["rows"].as_array().cloned().unwrap_or_default() {
            let id = str_of(&r, "id").to_string();
            if str_of(&r, "block") == "row" {
                shown_rows.insert(id.clone());
            }
            shown.insert(id);
        }
        sections.extend(v["sections"].as_array().cloned().unwrap_or_default());
        per_page.push((tab, v));
    }

    // The Dictation rows are on their page (M8 Task 24), so every core row is wanted, dictation's too.
    // REPLACED: PT's `dictation-model` is one wrapper round the model rows; Flare draws each model as
    // its own block, so the wrapper counts as shown when a model block is drawn.
    let models_drawn = per_page.iter().any(|(_, v)| {
        v["rows"]
            .as_array()
            .is_some_and(|rs| rs.iter().any(|r| str_of(r, "block") == "model"))
    });
    if models_drawn {
        shown.insert("dictation-model".to_string());
    }
    let terminal: Vec<&Value> = core.iter().collect();
    let wanted: Vec<String> = terminal
        .iter()
        .map(|r| str_of(r, "id").to_string())
        .collect();
    let missing: Vec<&String> = wanted.iter().filter(|id| !shown.contains(*id)).collect();
    ctx.ok(
        missing.is_empty(),
        format!("every terminal option is on the page (missing: {missing:?})"),
    );
    // ONE ORDER IN BOTH APPS, per section: each core section is drawn once, is one panel, and its
    // rows come in the list's own order, the Dictation section's included.
    let mut core_sections: Vec<String> = Vec::new();
    for r in &terminal {
        let s = str_of(r, "section").to_string();
        if !core_sections.contains(&s) {
            core_sections.push(s);
        }
    }
    for s in &core_sections {
        let list: Vec<String> = terminal
            .iter()
            .filter(|r| str_of(r, "section") == s)
            .map(|r| str_of(r, "id").to_string())
            .filter(|id| id != "dictation-model") // the models' wrapper: its blocks are the rows
            .collect();
        let drawn: Vec<&Value> = sections.iter().filter(|x| str_of(x, "id") == s).collect();
        ctx.ok(
            drawn.len() == 1,
            format!("the core section {s} is drawn once ({})", drawn.len()),
        );
        if drawn.len() != 1 {
            continue;
        }
        let panels = drawn[0]["panels"].as_u64().unwrap_or(0);
        ctx.ok(panels == 1, format!("and is one panel ({panels})"));
        let order: Vec<String> = drawn[0]["ids"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .filter(|id| list.contains(id))
            .collect();
        ctx.ok(
            order == list,
            format!(
                "{s}: its rows come in the shared order ({})",
                order.join(" > ")
            ),
        );
    }

    // What is left must be THIS APP's rows, a closed list: nothing else claims to be a setting.
    let own: Vec<String> = all
        .iter()
        .filter(|r| str_of(r, "source") == "app")
        .map(|r| str_of(r, "id").to_string())
        .collect();
    ctx.ok(
        own.len() >= 9 && has(&own, "window-edges") && has(&own, "taskbar-badge"),
        format!("this app's own rows are listed ({})", own.len()),
    );
    let extra: Vec<&String> = shown_rows
        .iter()
        .filter(|id| !wanted.contains(id) && !own.contains(id))
        .collect();
    ctx.ok(
        extra.is_empty(),
        format!("and nothing else claims to be a setting (extra: {extra:?})"),
    );
    // The catalogue lists every row of the tables; one of them is drawn on a Mac only (rule 1319).
    let (here, elsewhere): (Vec<&String>, Vec<&String>) = own
        .iter()
        .partition(|id| flare_settings::page::agents::row_drawn_on_this_os(id));
    let own_missing: Vec<&String> = here.into_iter().filter(|id| !shown.contains(*id)).collect();
    let own_extra: Vec<&String> = elsewhere
        .into_iter()
        .filter(|id| shown.contains(*id))
        .collect();
    ctx.ok(
        own_missing.is_empty() && own_extra.is_empty(),
        format!(
            "and every one of them for this OS is drawn ({own_missing:?}), no other's ({own_extra:?})"
        ),
    );
    ctx.ok(
        !shown.contains("confirm-close"),
        "the close question is not a setting any more",
    );
    ctx.ok(
        !shown.contains("dictation-gpu"),
        "the GPU row is not offered without an NVIDIA card",
    );

    // The model manager is laid out (PT's base row: padded, wider than 400px). REPLACED: the bridge
    // carries a row's size only, not its padding, so the base row's height (at least 58px) stands in.
    goto_page(ctx, &mut app, "dictation");
    let base = probe(&mut app, "settings.row", json!({ "id": "base" }));
    let base_w = base["rect"]["w"].as_f64().unwrap_or(0.0);
    let base_h = base["rect"]["h"].as_f64().unwrap_or(0.0);
    ctx.ok(
        base_w > 400.0 && base_h >= 58.0,
        format!("the model manager is laid out ({base_w:.0}x{base_h:.0}px)"),
    );
    // Every row is at least 58px tall. The Flare bridge carries a row's height only: its padding
    // (PT's 8px) is not probed, so only the height is checked here.
    let heights: Vec<f64> = per_page
        .iter()
        .flat_map(|(_, v)| v["rows"].as_array().cloned().unwrap_or_default())
        .filter(|r| str_of(r, "block") == "row")
        .filter_map(|r| r["h"].as_f64())
        .collect();
    let min_h = heights.iter().copied().fold(f64::INFINITY, f64::min);
    ctx.ok(
        !heights.is_empty() && min_h >= 58.0,
        format!("every row is at least 58px tall ({min_h:.1}px)"),
    );
    // The themes are the Theme menu's since rule 1751 (the wall of cards went with rule 1763): PT's check that
    // the wall wraps into rows reads, in Flare, that the menu lists every listed theme and Custom.
    let _ = goto_page(ctx, &mut app, "appearance");
    let menu = app
        .session
        .probe("settings.theme", Value::Null)
        .unwrap_or(Value::Null)["menu"]["options"]
        .as_array()
        .map_or(0, Vec::len);
    ctx.ok(
        menu >= 8,
        format!("and the Theme menu lists the themes ({menu} options)"),
    );
    ctx.skip(
        "a theme card's width: the wall of cards is gone (rule 1763), the Theme menu has no cards",
    );
    // The tile and the hairline are read from the paint: the row's box is a window rectangle now.
    goto_page(ctx, &mut app, "terminal");
    let look = read_row_look(ctx, &mut app, true, "options-row-look");
    ctx.ok(
        look.as_ref()
            .is_some_and(|l| (l.tile.0 - TILE).abs() <= 1.0 && (l.tile.1 - TILE).abs() <= 1.0),
        format!(
            "the icon tile is 32px ({:?})",
            look.as_ref().map(|l| l.tile)
        ),
    );
    ctx.skip("a panel's corner is the radius plus 3px: the panel's radius is not probed");
    ctx.ok(
        look.as_ref()
            .and_then(|l| l.rule_from)
            .is_some_and(|x| (x - LABEL_X).abs() <= 1.5),
        format!(
            "the hairline starts after the icon column ({:?} px in, the label column is {LABEL_X})",
            look.as_ref().and_then(|l| l.rule_from)
        ),
    );
    ctx.skip("no two controls in a row overlap: control boxes are not probed");

    app.close();
    Ok(())
}

/// PT: run.mjs:5375-5509. The Settings look at 1600 px and at 900 and 700 px wide. Flare measures
/// what the probes carry: the accent is not the chosen rail page's fill, the rail has its names at
/// 900 px and is icons under 760 px, and the page names are hidden there. The contrast of the label
/// and subtext, the accent-filled buttons, the sideways scroll, the Save lights, the acrylic check
/// and the magnifier are not measured (see the skips); the light theme is not picked here.
pub fn settings_look(ctx: &mut Ctx) -> Result<(), String> {
    let mut app = launch_with_tab(ctx)?;
    ctx.until("one tab open", 15_000, &mut || tabs(&mut app) == 1);
    resize_settled(ctx, &mut app, 1600.0, 1000.0);
    if !open_settings(ctx, &mut app) {
        ctx.ok(false, "the cog opens Settings");
        app.close();
        return Ok(());
    }

    // The accent, from the start screen's state (the same accent the window draws in).
    let accent = rgb_of_hex(str_of(
        &probe(&mut app, "start.state", Value::Null),
        "accent",
    ));
    let k = scale_of(&mut app);
    for tab in PAGES {
        goto_page(ctx, &mut app, tab);
        let _ = ctx.shot(&mut app, &format!("settings-look-{tab}"));
        // The chosen rail item's fill, read in its right-hand part (no label or icon there).
        let fill = rail_rect(&mut app, tab)
            .and_then(|r| pixel(&mut app, (r.0 + r.2 - 6.0) * k, (r.1 + r.3 / 2.0) * k));
        ctx.ok(
            fill.is_some_and(|c| c != accent),
            format!("{tab}: and not the accent ({fill:?})"),
        );
        // PT: the chosen rail page is the grey fill: the hover-hi token laid over the rail, which
        // is read on a page that is not chosen.
        let other = if tab == "terminal" {
            "agents"
        } else {
            "terminal"
        };
        let rail_ground = rail_rect(&mut app, other)
            .and_then(|r| pixel(&mut app, (r.0 + r.2 - 6.0) * k, (r.1 + r.3 / 2.0) * k));
        let hover = hex8_of(str_of(
            &probe(&mut app, "settings.colours", Value::Null),
            "hover_hi",
        ));
        let want = rail_ground.zip(hover).map(|(g, (rgb, a))| mix(g, rgb, a));
        ctx.ok(
            fill.zip(want).is_some_and(|(f, w)| {
                (0..3).all(|i| (i32::from(f[i]) - i32::from(w[i])).abs() <= 3)
            }),
            format!(
                "{tab}: the chosen rail page is the hover fill (painted {fill:?}, wanted {want:?})"
            ),
        );
        // PT: label and subtext read on the panel (4.5:1) and the icon on its tile (3:1), on every
        // page that draws a row; read from the snapshot at the row's own window rectangle.
        if let Some(l) = read_row_look(ctx, &mut app, false, &format!("settings-look-row-{tab}")) {
            ctx.ok(
                l.label >= 4.5 && l.sub.is_none_or(|s| s >= 4.5),
                format!(
                    "{tab}: label and subtext read on the panel ({:.1}:1, {})",
                    l.label,
                    l.sub
                        .map_or("no subtext".to_string(), |s| format!("{s:.1}:1"))
                ),
            );
            ctx.ok(
                l.icon >= 3.0,
                format!("{tab}: the icon reads 3:1 on its tile ({:.1}:1)", l.icon),
            );
        }
        // PT: nothing scrolls sideways (the pane never scrolls that way: every row is inside it).
        if let Some(inside) = driver::nothing_sideways(&mut app) {
            ctx.ok(inside, format!("{tab}: nothing scrolls sideways at 1600px"));
        }
    }
    ctx.skip("only Save changes and on switches wear the accent: held by ui_tests (settings_ink::a_rendered_appearance_page_paints_the_accent_only_in_save_and_on_switches, settings_controls::no_control_but_save_and_the_on_switch_paints_the_accent)");

    // Lit Save changes: an agent colour of one's own lights the Mark colours' Save changes, and the
    // theme's with it. The acrylic check needs the GPU renderer (software stays solid, DIFF-5).
    let typed = driver::fill_row_colour(ctx, &mut app, "agent-color", "#3da9fc");
    let lit = ctx.until("Mark colours' Save changes to light", 4_000, &mut || {
        driver::save_lit(&mut app)
    });
    ctx.ok(
        typed && lit,
        "an agent colour of your own lights Mark colours' Save changes",
    );
    let there = driver::goto_row(ctx, &mut app, "term-theme");
    ctx.ok(
        there && driver::save_lit(&mut app),
        "and the theme's Save changes with it",
    );
    ctx.skip("with acrylic on, label and subtext still read: the window is solid (the see-through window was removed on 2026-11-28)");

    // 900 px: still the full rail, with its names, and nothing sideways.
    resize(&mut app, 900.0, 800.0);
    ctx.until("the rail is drawn at 900px", 3_000, &mut || {
        rail_rect(&mut app, "appearance").is_some_and(|r| r.2 > 0.0)
    });
    for _ in 0..6 {
        ctx.settle(50);
    }
    ctx.ok(
        driver::nothing_sideways(&mut app).unwrap_or(false),
        "nothing scrolls sideways at 900px",
    );
    let rail_900 = rail_rect(&mut app, "appearance").map_or(0.0, |r| r.2);
    ctx.ok(
        rail_900 >= 200.0,
        format!("at 900px the rail has its names ({rail_900}px)"),
    );

    // Under 760px of the frame: the rail is icons, and the page names are hidden.
    resize(&mut app, 700.0, 800.0);
    let narrow_rail = ctx.until("under 760px the rail is icons", 3_000, &mut || {
        rail_rect(&mut app, "appearance").is_some_and(|r| r.2 <= 60.0)
    });
    let rail_700 = rail_rect(&mut app, "appearance").map_or(0.0, |r| r.2);
    ctx.ok(
        narrow_rail,
        format!("under 760px the rail is icons ({rail_700}px)"),
    );
    ctx.ok(
        rows_now(&mut app)["narrow"] == json!(true),
        "with the page names hidden",
    );
    ctx.ok(
        driver::nothing_sideways(&mut app).unwrap_or(false),
        "and nothing scrolls sideways",
    );
    ctx.skip("the magnifier opens the field over the pane: settings.find_rect answers an error in the narrow frame, so the folded field has no box to read");

    resize(&mut app, 1600.0, 1000.0);
    app.close();
    // PT: a warning subtext reads 4.5:1 (dictation on with no model). Its own app, after this one.
    let sub = warning_subtext(ctx);
    ctx.ok(
        sub.is_some_and(|s| s >= 4.5),
        format!("a warning subtext reads 4.5:1 ({sub:?})"),
    );
    Ok(())
}

/// An app with dictation switched on in its profile (no sounds, no media pause) and no model, on a
/// world of its own, with a models folder of the scenario's own: nothing is looked for on this PC.
/// The world is returned beside the app, and must live as long as the app runs.
pub fn seeded_dictation_app(ctx: &mut Ctx) -> Option<(World, App)> {
    let w = ctx.new_world();
    std::fs::create_dir_all(&w.profile).ok()?;
    let seeded = json!({
        "flare.dictation.enabled": "1",
        "flare.dictation.sounds": "0",
        "flare.dictation.pauseMedia": "0"
    });
    std::fs::write(w.profile.join("settings.json"), seeded.to_string()).ok()?;
    let root = w.root.join("dictation");
    let mut app = ctx
        .launch_in(
            &w,
            Launch {
                folders: vec![w.alpha.clone()],
                env: vec![
                    (
                        concat!("FLARE_DICTATION", "_ROOT").to_string(),
                        root.to_string_lossy().into_owned(),
                    ),
                    (concat!("FLARE_E2E", "_NVIDIA").to_string(), "0".to_string()),
                ],
                ..Launch::default()
            },
        )
        .ok()?;
    ctx.until("one tab open", 15_000, &mut || tabs(&mut app) == 1);
    resize_settled(ctx, &mut app, 1600.0, 1000.0);
    Some((w, app))
}

/// PT settingsLook's warning (run.mjs 5774-5782): with dictation on and no model, the warning subtext
/// reads 4.5:1. Flare reads the Dictation card's first row, where the warning sits. None when the
/// card draws no subtext.
fn warning_subtext(ctx: &mut Ctx) -> Option<f64> {
    let (_world, mut app) = seeded_dictation_app(ctx)?;
    let sub = if open_settings(ctx, &mut app) && goto_page(ctx, &mut app, "dictation") {
        read_row_look(ctx, &mut app, false, "settings-warning").and_then(|l| l.sub)
    } else {
        None
    };
    app.close();
    sub
}

/// PT: run.mjs:5510-5606. Find a setting: the index holds every row, the field owns Escape only
/// while it holds text, the result list is walked with the keyboard, a chosen result opens its page
/// and flashes its row, Escape clears, and a word that matches nothing says so.
pub fn settings_search(ctx: &mut Ctx) -> Result<(), String> {
    let mut app = launch_with_tab(ctx)?;
    ctx.until("one tab open", 15_000, &mut || tabs(&mut app) == 1);
    resize_settled(ctx, &mut app, 1600.0, 1000.0);
    // The index: every row of the catalogue that is findable on this PC (the NVIDIA-only row is not
    // indexed here; the Dictation page is wired, M8 Task 24, so its rows are).
    let cat = probe(&mut app, "settings.rows", json!({ "catalogue": true }));
    let indexed: Vec<(String, String)> = cat["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|r| !r["only_nvidia"].as_bool().unwrap_or(false))
        .map(|r| (str_of(r, "id").to_string(), str_of(r, "label").to_string()))
        .collect();
    ctx.ok(
        indexed.len() >= 30,
        format!(
            "the index covers every row drawn on this PC ({})",
            indexed.len()
        ),
    );
    if !open_settings(ctx, &mut app) {
        ctx.ok(false, "the cog opens Settings");
        app.close();
        return Ok(());
    }
    let s0 = search_now(&mut app);
    ctx.ok(
        str_of(&s0, "status").is_empty() && s0["searching"] == json!(false),
        "with nothing typed there is no status line",
    );
    ctx.ok(
        s0["owns_escape"] == json!(false),
        "an empty field does not claim Escape",
    );
    focus_find(&mut app);
    let _ = app.session.type_text("font");
    let typed = ctx.until("the field holds the text", 3_000, &mut || {
        search_now(&mut app)["owns_escape"] == json!(true)
    });
    // The field is focused by its click (settings.find_rect) and takes the typed letters: a key over
    // the Settings page reaches Slint (appctl `on_key`, the NotAChord arm; fixed in 75c510e, M10 D17).
    ctx.ok(typed, "a field holding text does");
    let _ = app.session.key("Escape");
    ctx.until("the field is clear", 3_000, &mut || {
        search_now(&mut app)["owns_escape"] == json!(false)
    });
    // DROPPED: "a control names itself by its row's label" (an accessible group name) because
    // Slint's accessible names are not probed; Task 45 asserts them.

    // EVERY ROW, BY ITS OWN LABEL: type the label, the first result is the row, choose it, and the
    // row is on screen and flashed on the page it lives on.
    let mut misses: Vec<String> = Vec::new();
    for (id, label) in &indexed {
        focus_find(&mut app);
        let _ = app.session.type_text(label);
        let found = ctx.until(&format!("{id} is found"), 3_000, &mut || {
            search_now(&mut app)["hits"]
                .as_array()
                .is_some_and(|h| !h.is_empty())
        });
        if !found {
            misses.push(format!("{id}: nothing found"));
            let _ = app.session.key("Escape");
            continue;
        }
        let first = search_now(&mut app)["hits"][0]["id"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if first != *id {
            misses.push(format!("{id}: first result is {first}"));
            let _ = app.session.key("Escape");
            continue;
        }
        let _ = app.session.key("ArrowDown");
        let _ = app.session.key("Enter");
        // REPLACED: the models' wrapper is no row (its model blocks are drawn), so the Dictation page
        // it lives on is what must be on screen.
        let landed = if id == "dictation-model" {
            ctx.until(&format!("{id} is on its page"), 4_000, &mut || {
                rows_now(&mut app)["page"] == json!("dictation")
            })
        } else {
            ctx.until(&format!("{id} is flashed on screen"), 4_000, &mut || {
                row_landed(&mut app, id)
            })
        };
        if !landed {
            misses.push(format!("{id}: not on screen and flashed"));
        }
        ctx.ok(
            str_of(&search_now(&mut app), "query").is_empty(),
            format!("{id}: choosing a result clears the field"),
        );
    }
    ctx.ok(
        misses.is_empty(),
        format!("every row is found by its label and opened ({misses:?})"),
    );

    // KEYBOARD ONLY: the field, Down, Enter. The focus itself is not probed (Slint exposes no focus
    // query), so the row being on screen and flashed on the page it lives on stands for it.
    focus_find(&mut app);
    let _ = app.session.type_text("explorer");
    let counted = ctx.until("a status line says how many", 3_000, &mut || {
        str_of(&search_now(&mut app), "status").contains("result")
    });
    let status = str_of(&search_now(&mut app), "status").to_string();
    ctx.ok(counted, format!("a status line says how many ({status})"));
    let _ = app.session.key("ArrowDown");
    let at_first = ctx.until("Down moves to the first result", 2_000, &mut || {
        search_now(&mut app)["hit_cursor"] == json!(0)
    });
    ctx.ok(at_first, "Down moves to the first result");
    let _ = app.session.key("Enter");
    let opened = ctx.until("Enter opens the row", 4_000, &mut || {
        row_landed(&mut app, "explorer-verb")
    });
    ctx.ok(
        opened,
        "Enter opens it with the keyboard on the row's control",
    );
    let chosen = search_now(&mut app)["rail_chosen"].clone();
    let on_page = page_now(&mut app).as_deref() == Some("terminal");
    ctx.ok(
        on_page && chosen == json!(["terminal"]),
        format!("on the page that holds it ({chosen})"),
    );

    // While results are up no rail page is chosen. Escape clears the field and the status line.
    focus_find(&mut app);
    let _ = app.session.type_text("colour");
    ctx.until("results for colour", 3_000, &mut || {
        !str_of(&search_now(&mut app), "status").is_empty()
    });
    let during = search_now(&mut app);
    ctx.ok(
        during["searching"] == json!(true) && during["rail_chosen"] == json!([]),
        "while results are up no page is chosen in the rail",
    );
    let _ = app.session.key("Escape");
    let cleared = ctx.until("Escape clears the field and the status", 3_000, &mut || {
        let s = search_now(&mut app);
        str_of(&s, "query").is_empty() && str_of(&s, "status").is_empty()
    });
    ctx.ok(cleared, "Escape clears the field and the status line goes");

    // Nothing found.
    focus_find(&mut app);
    let _ = app.session.type_text("zebra");
    let none = ctx.until(
        "a word that matches nothing says No results",
        3_000,
        &mut || str_of(&search_now(&mut app), "status") == "No results",
    );
    ctx.ok(none, "a word that matches nothing says No results");
    let nothing = str_of(&search_now(&mut app), "nothing").to_string();
    ctx.ok(
        nothing.contains("Nothing matches zebra"),
        format!("and the pane says what was not found ({nothing})"),
    );
    let _ = app.session.key("Escape");

    resize(&mut app, 1600.0, 1000.0);
    app.close();
    Ok(())
}

/// True when row `id` is drawn on the page in front, is inside the visible pane and is flashing.
fn row_landed(app: &mut App, id: &str) -> bool {
    let v = rows_now(app);
    let pane_h = v["pane_h"].as_f64().unwrap_or(0.0);
    let scroll = v["scroll_y"].as_f64().unwrap_or(0.0);
    let sections = v["sections"].as_array().cloned().unwrap_or_default();
    v["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|r| {
            if str_of(r, "id") != id {
                return false;
            }
            let panel_y = sections
                .iter()
                .find(|s| str_of(s, "id") == str_of(r, "section"))
                .and_then(|s| s["panel_y"].as_f64())
                .unwrap_or(0.0);
            let top = panel_y + r["y"].as_f64().unwrap_or(0.0) - scroll;
            let h = r["h"].as_f64().unwrap_or(0.0);
            top + h > 0.0 && top < pane_h && r["flash"].as_f64().unwrap_or(0.0) > 0.0
        })
}

/// PT: run.mjs:5607-5640. The rail by keyboard: Enter opens the page the arrows reach, and the rail
/// says which page is chosen, one at a time. The focus moves (Tab, Up, Down, Home, End) are not
/// probed (Slint exposes no focus query), and the landmark is a DOM role (see the DROPPED line).
pub fn settings_keys(ctx: &mut Ctx) -> Result<(), String> {
    let mut app = launch_with_tab(ctx)?;
    ctx.until("one tab open", 15_000, &mut || tabs(&mut app) == 1);
    if !open_settings(ctx, &mut app) {
        ctx.ok(false, "the cog opens Settings");
        app.close();
        return Ok(());
    }
    // Slint exposes no focus query, so where the focus is shows in what Enter opens: the arrows
    // only move the focus, and Enter opens the page it is on. Each walk starts from the find field
    // and ends on a page other than the one before it, so it proves the keys moved.
    let mut reach = |ctx: &mut Ctx, keys: &[&str], want: &str, why: &str| {
        focus_find(&mut app);
        for k in keys {
            let _ = app.session.key(k);
        }
        let _ = app.session.key("Enter");
        let there = ctx.until(&format!("the {want} page"), 5_000, &mut || {
            page_now(&mut app).as_deref() == Some(want)
        });
        ctx.ok(there, format!("{why} (page {:?})", page_now(&mut app)));
    };
    // Tab lands on the first page and Down goes one on: Enter opens Terminal, the second.
    // DROPPED: PT checks the Tab landing and the Down step as two assertions. Here they are one walk:
    // Tab then Down reaches Terminal only from the first page, so the Tab landing is proved with it.
    reach(
        ctx,
        &["Tab", "ArrowDown"],
        "terminal",
        "Tab from the field lands on the rail's first page, and Down walks the rail",
    );
    reach(ctx, &["Tab", "End"], "about", "End jumps to the last page");
    reach(
        ctx,
        &["Tab", "End", "Home"],
        "appearance",
        "Home jumps to the first page",
    );
    focus_find(&mut app);
    let _ = app.session.key("Tab");
    let _ = app.session.key("ArrowDown");
    let _ = app.session.key("ArrowDown");
    let _ = app.session.key("Enter");
    let agents = ctx.until("Enter opens the agents page", 5_000, &mut || {
        page_now(&mut app).as_deref() == Some("agents")
    });
    let chosen = search_now(&mut app)["rail_chosen"].clone();
    ctx.ok(
        agents && chosen == json!(["agents"]),
        format!("Enter opens it, and the rail says it is the page ({chosen})"),
    );
    let one = search_now(&mut app)["rail_chosen"]
        .as_array()
        .map_or(0, Vec::len);
    ctx.ok(one == 1, "one page at a time");
    // DROPPED: the rail is a navigation landmark named "Settings pages" (a DOM role); Slint has no
    // landmark, and Task 45 asserts the accessible names.
    ctx.skip("Tab goes on from the rail into the page: focus is not probed");

    app.close();
    Ok(())
}
