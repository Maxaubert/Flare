//! A web page at a size and with colours of its own (2026-12-25): `webPageSize`.
//!
//! The browser itself is asked, in the built release exe at 100 and 225 percent: what the page sees (its size, its
//! device scale, touch, the unchanged user agent), where the browser window sits in the panel, that the agent's
//! picture is the whole page, that a click by ref and a click by place each land once on a page that is scaled down,
//! and that the size outlives an address of another site and a closed panel. The size is set by `browser.navigate`,
//! as an agent does, and last in the web bar's More menu, as the person does: from then on the agent is refused.
//!
//! The pages are local (`web.rs`), the other site is one thread on `127.0.0.1` (`web_logins.rs`), and the window is
//! parked off the screen and never takes the foreground, like every scenario. The browser draws with the real
//! monitor's scale, which is not the one this run forces on Flare's window, so what the browser window paints is not
//! read: the agent's picture and the page's own numbers are.

use std::fs;

use base64::Engine as _;
use flare_ctl::{Client, Method, PipeEnd};
use flare_e2e_proto::Request;
use serde_json::{json, Value};

use super::agent_web::{ref_center, script_quiet};
use super::input_b::{probe, prompt};
use super::web::{channel_of, code_of, hello, launch_with, same_rect, state, web_root, HOST, LOAD};
use super::web_logins::Site;
use crate::ctx::{App, Ctx};
use crate::pixels::Rgb;

/// A square of its own colour in each corner of what is seen, a button that counts the browser's own (trusted)
/// clicks, and room to scroll (with no scroll bar, whose width would be left out of the agent's picture). The button
/// stands far enough from the page's corner that a click placed without the page's scale misses it, and stays there
/// when the page scrolls.
const SIZED: &str = r##"<!doctype html><html><head><meta charset="utf-8"><title>Sized page</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>html{scrollbar-width:none}body{margin:0;height:3000px;background:#808080}i{position:fixed;width:40px;height:40px}
button{position:fixed;left:190px;top:240px;width:160px;height:48px}</style></head>
<body><i style="left:0;top:0;background:#f00"></i><i style="right:0;top:0;background:#0f0"></i>
<i style="left:0;bottom:0;background:#00f"></i><i style="right:0;bottom:0;background:#ff0"></i>
<button onclick="if(event.isTrusted)hits++">Press me</button><script>var hits=0;</script></body></html>"##;

/// The colours of `SIZED`'s corners: top left, top right, bottom left, bottom right.
const CORNERS: [Rgb; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];

/// What the page itself sees.
const FACTS: &str = "({w:innerWidth,h:innerHeight,dpr:devicePixelRatio,touch:navigator.maxTouchPoints,\
zoom:visualViewport.scale,dark:matchMedia('(prefers-color-scheme: dark)').matches,ua:navigator.userAgent})";

/// The sizes as an agent names them, with what the page must then see. A device scale of 0 and touch None are the
/// window's own.
struct Size {
    name: &'static str,
    rotated: bool,
    w: f64,
    h: f64,
    dpr: f64,
    touch: Option<i64>,
}

const PHONE: Size = Size {
    name: "phone",
    rotated: false,
    w: 390.0,
    h: 844.0,
    dpr: 3.0,
    touch: Some(5),
};
const PHONE_TURNED: Size = Size {
    name: "phone",
    rotated: true,
    w: 844.0,
    h: 390.0,
    dpr: 3.0,
    touch: Some(5),
};
const DESKTOP: Size = Size {
    name: "desktop",
    rotated: false,
    w: 1280.0,
    h: 800.0,
    dpr: 0.0,
    touch: None,
};

impl Size {
    fn words(&self) -> String {
        format!("{} {} x {}", self.name, self.w, self.h)
    }

    /// `f` is what a page of this size sees. `own` are the page's numbers from before any size: the user agent never
    /// changes.
    fn seen_in(&self, f: &Value, own: &Value) -> bool {
        let dpr = if self.dpr > 0.0 {
            self.dpr
        } else {
            num(&own["dpr"])
        };
        let touch = self.touch.map_or_else(|| own["touch"].clone(), Value::from);
        (num(&f["w"]) - self.w).abs() < 0.5
            && (num(&f["h"]) - self.h).abs() < 0.5
            && (num(&f["dpr"]) - dpr).abs() < 0.01
            && (num(&f["zoom"]) - 1.0).abs() < 0.01
            && f["touch"] == touch
            && f["ua"] == own["ua"]
    }
}

/// A probe's number. One that is not there fails every comparison.
fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}

/// `page` is where a page of `w` by `h` css pixels belongs in the panel's `slot` on a window at `scale`: inside it,
/// centred, never enlarged, and as large as fits with its own shape, within one pixel.
fn fits(page: &Value, slot: &Value, w: f64, h: f64, scale: f64) -> bool {
    let (px, py, pw, ph) = (
        num(&page["x"]),
        num(&page["y"]),
        num(&page["w"]),
        num(&page["h"]),
    );
    let (sx, sy, sw, sh) = (
        num(&slot["x"]),
        num(&slot["y"]),
        num(&slot["w"]),
        num(&slot["h"]),
    );
    let k = (sw / (w * scale)).min(sh / (h * scale)).min(1.0);
    (pw - w * scale * k).abs() <= 1.0
        && (ph - h * scale * k).abs() <= 1.0
        && px >= sx
        && py >= sy
        && px + pw <= sx + sw
        && py + ph <= sy + sh
        && (2.0 * (px - sx) + pw - sw).abs() <= 1.0
        && (2.0 * (py - sy) + ph - sh).abs() <= 1.0
}

/// A picture of `pw` by `ph` pixels has the shape of `w` by `h`, within two pixels.
fn same_shape(pw: f64, ph: f64, w: f64, h: f64) -> bool {
    pw > 0.0 && ph > 0.0 && (pw - ph * w / h).abs() <= 2.0
}

/// A decoded picture.
struct Picture {
    w: u32,
    h: u32,
    samples: usize,
    data: Vec<u8>,
}

impl Picture {
    fn read(b64: &str) -> Option<Picture> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .ok()?;
        let mut data = vec![0; reader.output_buffer_size()?];
        let info = reader.next_frame(&mut data).ok()?;
        let samples = info.color_type.samples();
        (samples >= 3 && info.bit_depth == png::BitDepth::Eight).then_some(Picture {
            w: info.width,
            h: info.height,
            samples,
            data,
        })
    }

    fn at(&self, x: u32, y: u32) -> Option<Rgb> {
        let i = (y as usize * self.w as usize + x as usize) * self.samples;
        let p = self.data.get(i..i + 3)?;
        (x < self.w && y < self.h).then(|| [p[0], p[1], p[2]])
    }

    /// The colours 20 css pixels in from each corner of a page `css_w` wide, in the order of `CORNERS`.
    fn corners(&self, css_w: f64) -> Vec<Option<Rgb>> {
        let inset = (20.0 * f64::from(self.w) / css_w).round() as u32;
        let (right, bottom) = (self.w.checked_sub(inset), self.h.checked_sub(inset));
        [
            (Some(inset), Some(inset)),
            (right, Some(inset)),
            (Some(inset), bottom),
            (right, bottom),
        ]
        .into_iter()
        .map(|(x, y)| self.at(x?, y?))
        .collect()
    }
}

/// The four corner colours are where the page has them, so the picture is the whole page and nothing more.
fn whole_page(corners: &[Option<Rgb>]) -> bool {
    corners.len() == CORNERS.len()
        && corners.iter().zip(CORNERS).all(|(got, want)| {
            got.is_some_and(|got| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 40))
        })
}

fn facts(app: &mut App) -> Value {
    script_quiet(app, FACTS)
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null)
}

fn hits(app: &mut App) -> i64 {
    script_quiet(app, "hits")
        .and_then(|s| s.parse().ok())
        .unwrap_or(-1)
}

pub fn web_page_size(ctx: &mut Ctx) -> Result<(), String> {
    let root = web_root(ctx)?;
    fs::write(root.join("sized.html"), SIZED).map_err(|e| format!("write sized.html: {e}"))?;
    let site = Site::start()?;
    for (dpi, label) in [(96u32, "100%"), (216, "225%")] {
        if std::env::var("WEB_DPI_ONLY").is_ok_and(|o| o != label) {
            continue;
        }
        let mut app = launch_with(ctx, &root, dpi, &[])?;
        let r = sized_on(ctx, &mut app, &site, dpi, label);
        let left = app.close();
        ctx.ok(left, format!("{label}: the app quits by itself"));
        r?;
    }
    Ok(())
}

fn sized_on(ctx: &mut Ctx, app: &mut App, site: &Site, dpi: u32, at: &str) -> Result<(), String> {
    let scale = f64::from(dpi) / 96.0;
    app.session.call(&Request::Resize {
        w: 1000.0,
        h: 640.0,
    })?;
    prompt(app)?;
    let (pipe, _, token) = channel_of(app)?;
    let mut c = hello(&pipe, &token).map_err(|e| format!("hello: {e}"))?;
    let page = format!("{HOST}/sized.html");

    // ---- as every page was before: the panel's own size ----
    let r = c.call(Method::BrowserOpen, json!({ "url": page }), LOAD);
    ctx.ok(
        r.as_ref().is_ok_and(|v| {
            v["loaded"] == json!(true)
                && v["page_size"]["name"] == json!("fit")
                && v["page_size"]["chosen_by"] == json!("default")
        }),
        format!("{at}: a new page has the panel's own size ({r:?})"),
    );
    let own = fills(ctx, app, at, "before any size");

    // ---- the agent's phone ----
    set(ctx, app, &mut c, at, &PHONE, &own, scale);
    let r = c.call(Method::BrowserNavigate, json!({ "size": "watch" }), LOAD);
    ctx.ok(
        code_of(&r) == "bad_params",
        format!("{at}: an unknown size is bad_params ({})", code_of(&r)),
    );
    looks(ctx, app, &mut c, at, &PHONE, &own);
    clicks(ctx, app, &mut c, at, &PHONE);
    let r = c.call(Method::BrowserScroll, json!({ "dy": 300 }), LOAD);
    let mut top = String::new();
    let moved = ctx.until("the phone page to have scrolled", 8_000, &mut || {
        top = script_quiet(app, "scrollY").unwrap_or_default();
        top.parse::<f64>().is_ok_and(|t| t > 20.0)
    });
    ctx.ok(
        r.is_ok() && moved,
        format!("{at}: browser.scroll moves the phone page (scrollY {top}, {r:?})"),
    );
    still(ctx, app, at, scale)?;

    // ---- on its side, and a desktop larger than the panel ----
    set(ctx, app, &mut c, at, &PHONE_TURNED, &own, scale);
    set(ctx, app, &mut c, at, &DESKTOP, &own, scale);
    looks(ctx, app, &mut c, at, &DESKTOP, &own);
    clicks(ctx, app, &mut c, at, &DESKTOP);

    // ---- the size stays with the panel ----
    set(ctx, app, &mut c, at, &PHONE, &own, scale);
    let r = c.call(
        Method::BrowserNavigate,
        json!({ "url": site.url("/") }),
        LOAD,
    );
    ctx.ok(
        r.as_ref()
            .is_ok_and(|v| v["title"] == json!("Home") && v["page_size"]["name"] == json!("phone")),
        format!("{at}: to a page of another site ({r:?})"),
    );
    holds(ctx, app, at, "on another site", &PHONE, &own, scale);
    let r = c.call(Method::PanelClose, json!({}), LOAD);
    let freed = ctx.until("the controller to be freed", 8_000, &mut || {
        state(app)["controllers"] == json!(0)
    });
    ctx.ok(
        r.is_ok() && freed,
        format!("{at}: closing the panel frees the page ({r:?})"),
    );
    app.session.key("Ctrl+Shift+P")?;
    let again = ctx.until("the page to come back", 40_000, &mut || {
        let s = state(app);
        s["controllers"] == json!(1) && s["controller"]["visible"] == json!(true)
    });
    ctx.ok(again, format!("{at}: Ctrl+Shift+P brings the page back"));
    holds(ctx, app, at, "in a panel opened again", &PHONE, &own, scale);

    // ---- the person's pick in the More menu, which the agent then leaves alone ----
    let r = c.call(Method::BrowserNavigate, json!({ "url": page }), LOAD);
    ctx.ok(r.is_ok(), format!("{at}: back to the first page ({r:?})"));
    pick(ctx, app, at, "Page size", 0)?;
    let back = fills(ctx, app, at, "after Fits the panel");
    ctx.ok(
        !own.is_null() && back == own,
        format!("{at}: Fits the panel gives the first numbers back ({back} / {own})"),
    );
    let s = c.call(Method::PanelState, json!({}), LOAD);
    ctx.ok(
        s.as_ref().is_ok_and(|v| {
            v["page_size"]["name"] == json!("fit") && v["page_size"]["chosen_by"] == json!("person")
        }),
        format!("{at}: panel.state says that the person chose it ({s:?})"),
    );
    let r = c.call(Method::BrowserNavigate, json!({ "size": "phone" }), LOAD);
    ctx.ok(
        code_of(&r) == "unavailable"
            && format!("{r:?}").contains("the person chose the page size")
            && facts(app) == own,
        format!("{at}: the agent's size is refused after that and changes nothing ({r:?})"),
    );
    // The colours: the other ones than the page has now, then as before.
    let dark = own["dark"] == json!(true);
    for (row, want, words) in [
        (if dark { 1 } else { 2 }, !dark, "the picked colours"),
        (0, dark, "As the app"),
    ] {
        pick(ctx, app, at, "Colours", row)?;
        let told = ctx.until("the page to hear of its colours", 8_000, &mut || {
            facts(app)["dark"] == json!(want)
        });
        ctx.ok(
            told,
            format!("{at}: {words} reach the page (dark {want}, {})", facts(app)),
        );
    }
    Ok(())
}

/// The page has the panel's whole box and sees no size of its own. Its numbers.
fn fills(ctx: &mut Ctx, app: &mut App, at: &str, when: &str) -> Value {
    let mut last = Value::Null;
    let mut seen = Value::Null;
    let steady = ctx.until("the page to fill the panel and rest", 15_000, &mut || {
        let s = state(app);
        let now = s["controller"]["bounds"].clone();
        let rests = now == last && s["controller"]["visible"] == json!(true);
        last = now;
        seen = facts(app);
        rests
            && same_rect(&last, &s["drawn"], 1)
            && (num(&seen["w"]) * num(&seen["dpr"]) - num(&last["w"])).abs()
                <= num(&seen["dpr"]) + 1.0
    });
    ctx.ok(
        steady && (num(&seen["zoom"]) - 1.0).abs() < 0.01,
        format!("{at}: {when} the page fills the panel ({last}, it sees {seen})"),
    );
    seen
}

/// The page sees `size` and its window is where such a page belongs.
fn holds(ctx: &mut Ctx, app: &mut App, at: &str, when: &str, size: &Size, own: &Value, scale: f64) {
    let mut seen = Value::Null;
    let there = ctx.until("the page to see its size", 15_000, &mut || {
        seen = facts(app);
        size.seen_in(&seen, own)
    });
    ctx.ok(
        there,
        format!(
            "{at}: {when} the page is a {} with the same user agent ({seen})",
            size.words()
        ),
    );
    let s = state(app);
    let b = &s["controller"]["bounds"];
    ctx.ok(
        fits(b, &s["drawn"], size.w, size.h, scale),
        format!(
            "{at}: and its window is whole and centred in the panel ({b} in {}, scaled {})",
            s["drawn"], s["page"]["k"]
        ),
    );
}

/// The agent sets `size`.
fn set(
    ctx: &mut Ctx,
    app: &mut App,
    c: &mut Client<PipeEnd>,
    at: &str,
    size: &Size,
    own: &Value,
    scale: f64,
) {
    let r = c.call(
        Method::BrowserNavigate,
        json!({ "size": size.name, "rotated": size.rotated }),
        LOAD,
    );
    let want = json!({
        "name": size.name,
        "width": size.w as i64,
        "height": size.h as i64,
        "rotated": size.rotated,
        "chosen_by": "agent",
    });
    ctx.ok(
        r.as_ref().is_ok_and(|v| v["page_size"] == want),
        format!("{at}: browser.navigate sets a {} ({r:?})", size.words()),
    );
    holds(ctx, app, at, "then", size, own, scale);
}

/// The agent's picture is the whole page, and taking it leaves the page and its window as they were.
fn looks(
    ctx: &mut Ctx,
    app: &mut App,
    c: &mut Client<PipeEnd>,
    at: &str,
    size: &Size,
    own: &Value,
) {
    let before = state(app)["controller"]["bounds"].clone();
    let v = c
        .call(Method::BrowserLook, json!({}), LOAD)
        .unwrap_or(Value::Null);
    let pic = Picture::read(v["image"]["data"].as_str().unwrap_or(""));
    let (w, h) = pic.as_ref().map_or((0, 0), |p| (p.w, p.h));
    let corners = pic.as_ref().map(|p| p.corners(size.w)).unwrap_or_default();
    ctx.ok(
        same_shape(f64::from(w), f64::from(h), size.w, size.h) && whole_page(&corners),
        format!(
            "{at}: the look's picture of a {} is the whole page ({w} x {h}, corners {corners:?}, {})",
            size.words(),
            v["image_error"]
        ),
    );
    let after = state(app)["controller"]["bounds"].clone();
    let seen = facts(app);
    ctx.ok(
        before == after && size.seen_in(&seen, own),
        format!("{at}: and the look moved nothing ({before} / {after}, the page sees {seen})"),
    );
}

/// A click by ref and a click by place each land on the button once.
fn clicks(ctx: &mut Ctx, app: &mut App, c: &mut Client<PipeEnd>, at: &str, size: &Size) {
    let v = c
        .call(Method::BrowserLook, json!({}), LOAD)
        .unwrap_or(Value::Null);
    let Some((r, x, y)) = ref_center(&v, "button", "Press me") else {
        ctx.ok(false, format!("{at}: the look lists the button ({v})"));
        return;
    };
    let mut want = hits(app);
    for (how, to) in [
        ("ref", json!({ "ref": r })),
        ("place", json!({ "x": x, "y": y })),
    ] {
        want += 1;
        let r = c.call(Method::BrowserClick, to.clone(), LOAD);
        let landed = ctx.until("the click to land", 8_000, &mut || hits(app) >= want);
        ctx.settle(50);
        let got = hits(app);
        ctx.ok(
            r.is_ok() && landed && got == want,
            format!(
                "{at}: on a {} a click by {how} lands once ({to}, {got} clicks, want {want}, {r:?})",
                size.words()
            ),
        );
    }
}

/// A menu over the terminal puts a still in the page's place, with the page's shape; the page comes back after.
fn still(ctx: &mut Ctx, app: &mut App, at: &str, scale: f64) -> Result<(), String> {
    let before = state(app)["controller"]["bounds"].clone();
    let g = probe(app, "ui.rect", json!({"name": "grid"}));
    let (gx, gy) = (num(&g["dx"]), num(&g["dy"]));
    if !(gx.is_finite() && gy.is_finite()) {
        ctx.ok(false, format!("{at}: the terminal has a rectangle ({g})"));
        return Ok(());
    }
    app.session
        .right_click(((gx + 60.0) / scale) as f32, ((gy + 60.0) / scale) as f32)?;
    let shown = ctx.until("the still behind the menu", 8_000, &mut || {
        let s = state(app);
        s["phase"] == json!("still") && s["still"]["shown"] == json!(true)
    });
    let st = state(app)["still"].clone();
    ctx.ok(
        shown && same_shape(num(&st["w"]), num(&st["h"]), PHONE.w, PHONE.h),
        format!("{at}: the still under a menu has the phone's shape ({st})"),
    );
    app.session.key("Escape")?;
    let back = ctx.until("the page to come back live", 8_000, &mut || {
        let s = state(app);
        s["phase"] == json!("live") && s["controller"]["visible"] == json!(true)
    });
    let after = state(app)["controller"]["bounds"].clone();
    ctx.ok(
        back && before == after,
        format!("{at}: and the page is live again in its place ({before} / {after})"),
    );
    Ok(())
}

/// The person's pick with the keys: the web bar's More menu, the flyout of `head`, its row number `row`.
fn pick(ctx: &mut Ctx, app: &mut App, at: &str, head: &str, row: usize) -> Result<(), String> {
    let m = state(app)["more"].clone();
    let (x, y, w) = (num(&m["x"]), num(&m["y"]), num(&m["w"]));
    if m["shown"] != json!(true) || !(x + y + w).is_finite() {
        return Err(format!("{at}: the More button does not show ({m})"));
    }
    app.session
        .click((x + w / 2.0) as f32, (y + w / 2.0) as f32)?;
    // The row's own number, and how many of the menu's own rows the keys pass to be on it.
    let mut found = None;
    ctx.until("the More menu to open", 6_000, &mut || {
        let menu = probe(app, "app.state", Value::Null)["menu"].clone();
        let rows = menu["rows"].as_array().cloned().unwrap_or_default();
        found = rows
            .iter()
            .position(|r| r["label"] == json!(head))
            .filter(|_| menu["open"] == json!(true))
            .map(|i| {
                let own = |r: &&Value| r["parent"].as_i64().is_some_and(|p| p < 0);
                (i, rows[..=i].iter().filter(own).count())
            });
        found.is_some()
    });
    let Some((index, downs)) = found else {
        return Err(format!("{at}: the More menu has no {head} row"));
    };
    for _ in 0..downs {
        app.session.key("ArrowDown")?;
    }
    app.session.key("ArrowRight")?;
    let open = ctx.until("the flyout to open", 4_000, &mut || {
        probe(app, "app.state", Value::Null)["menu"]["sub"] == json!(index)
    });
    ctx.ok(open, format!("{at}: the keys open {head}"));
    for _ in 0..row {
        app.session.key("ArrowDown")?;
    }
    app.session.key("Enter")?;
    let live = ctx.until("the page to be live after the pick", 8_000, &mut || {
        probe(app, "app.state", Value::Null)["menu"]["open"] == json!(false)
            && state(app)["phase"] == json!("live")
    });
    ctx.ok(
        live,
        format!("{at}: a pick in {head} closes the menu and the page is live again"),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i64, y: i64, w: i64, h: i64) -> Value {
        json!({ "x": x, "y": y, "w": w, "h": h })
    }

    #[test]
    fn a_page_fits_only_whole_centred_and_with_its_own_shape() {
        // A phone in a box of 500 by 422 at 100 percent: half its size, 195 by 422.
        let slot = rect(100, 50, 500, 422);
        let ok = |p: &Value| fits(p, &slot, 390.0, 844.0, 1.0);
        assert!(ok(&rect(252, 50, 195, 422)));
        assert!(!ok(&rect(100, 50, 195, 422)), "not centred");
        assert!(!ok(&rect(252, 50, 195, 400)), "not its shape");
        assert!(!ok(&rect(100, 50, 500, 422)), "the whole box");
        assert!(!ok(&rect(155, 50, 390, 844)), "cut off");
        assert!(!ok(&Value::Null), "no rectangle at all");
        // Room enough: its own size, never larger. At 200 percent twice the pixels.
        let slot = rect(0, 0, 1000, 2000);
        assert!(fits(&rect(305, 578, 390, 844), &slot, 390.0, 844.0, 1.0));
        assert!(fits(&rect(110, 156, 780, 1688), &slot, 390.0, 844.0, 2.0));
        assert!(!fits(&rect(38, 0, 924, 2000), &slot, 390.0, 844.0, 1.0));
    }

    #[test]
    fn a_picture_has_the_pages_shape_or_not() {
        assert!(same_shape(1170.0, 2532.0, 390.0, 844.0));
        assert!(same_shape(260.0, 562.0, 390.0, 844.0));
        assert!(!same_shape(1170.0, 1600.0, 390.0, 844.0));
        assert!(!same_shape(0.0, 0.0, 390.0, 844.0));
        assert!(!same_shape(f64::NAN, 844.0, 390.0, 844.0));
    }

    /// A page 100 css pixels wide at two picture pixels each, `cut` pixels taken off its foot.
    fn picture(cut: usize) -> Picture {
        let (w, h) = (200usize, 300usize);
        let mut data = Vec::new();
        for y in 0..h - cut {
            for x in 0..w {
                let c = match (x < 80, x >= 120, y < 80, y >= 220) {
                    (true, _, true, _) => CORNERS[0],
                    (_, true, true, _) => CORNERS[1],
                    (true, _, _, true) => CORNERS[2],
                    (_, true, _, true) => CORNERS[3],
                    _ => [128, 128, 128],
                };
                data.extend_from_slice(&c);
            }
        }
        Picture {
            w: 200,
            h: (h - cut) as u32,
            samples: 3,
            data,
        }
    }

    #[test]
    fn a_cut_picture_does_not_have_the_four_corners() {
        assert!(whole_page(&picture(0).corners(100.0)));
        assert!(!whole_page(&picture(120).corners(100.0)));
        assert!(!whole_page(&[]));
    }

    #[test]
    fn a_page_is_seen_at_its_size_only_with_its_numbers_and_the_same_user_agent() {
        let own = json!({"w": 480, "h": 560, "dpr": 1.5, "touch": 0, "zoom": 1, "ua": "A"});
        let phone = json!({"w": 390, "h": 844, "dpr": 3, "touch": 5, "zoom": 1, "ua": "A"});
        assert!(PHONE.seen_in(&phone, &own));
        assert!(!PHONE_TURNED.seen_in(&phone, &own));
        for (key, bad) in [
            ("w", json!(980)),
            ("dpr", json!(1.5)),
            ("touch", json!(0)),
            ("zoom", json!(1.369)),
            ("ua", json!("B")),
        ] {
            let mut other = phone.clone();
            other[key] = bad;
            assert!(!PHONE.seen_in(&other, &own), "{key}");
        }
        // A desktop has the window's own scale and touch.
        let desktop = json!({"w": 1280, "h": 800, "dpr": 1.5, "touch": 0, "zoom": 1, "ua": "A"});
        assert!(DESKTOP.seen_in(&desktop, &own));
        assert!(!DESKTOP.seen_in(&Value::Null, &own));
    }
}
