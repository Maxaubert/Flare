//! The size and the colours a web page shows with (2026-12-25): what the web bar's More menu offers, what is kept
//! with a tab's panel, where the page then stands in the panel and which DevTools calls ask the browser for it.
//!
//! [`place`] is the only fit there is: the page is laid out at its size, scaled down when that is larger than the
//! panel, centred, and never cut off or enlarged. [`emulation_calls`] is the only list of calls. A page that never
//! used this gets none of them, so it looks to a site exactly as it did before (`docs/web-bot-checks.md`).
//!
//! Never sent: `Emulation.setEmitTouchEventsForMouse` (a DevTools mouse press then never answers, so an agent's
//! click would hang), `Runtime.enable`, and anything that changes the user agent.

use crate::web::PhysRect;
use serde_json::{Value, json};

/// How many fingers a phone or tablet page is told the screen feels.
const TOUCH_POINTS: u32 = 5;

/// The size a page is laid out at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PageSize {
    /// The panel's own size (the default).
    #[default]
    Fit,
    Phone,
    PhoneLarge,
    Tablet,
    TabletLarge,
    Desktop,
    DesktopLarge,
}

impl PageSize {
    /// Every size in the menu's order.
    pub const ALL: [PageSize; 7] = [
        PageSize::Fit,
        PageSize::Phone,
        PageSize::PhoneLarge,
        PageSize::Tablet,
        PageSize::TabletLarge,
        PageSize::Desktop,
        PageSize::DesktopLarge,
    ];

    /// The word an agent uses, and the one in `panels.json`.
    pub fn name(self) -> &'static str {
        match self {
            PageSize::Fit => "fit",
            PageSize::Phone => "phone",
            PageSize::PhoneLarge => "phone-large",
            PageSize::Tablet => "tablet",
            PageSize::TabletLarge => "tablet-large",
            PageSize::Desktop => "desktop",
            PageSize::DesktopLarge => "desktop-large",
        }
    }

    /// A stored or sent name; anything else is None (a stored one reads as the default, rule 40).
    pub fn parse(s: &str) -> Option<PageSize> {
        PageSize::ALL.into_iter().find(|v| v.name() == s)
    }

    /// The menu's words.
    pub fn label(self) -> &'static str {
        match self {
            PageSize::Fit => "Fits the panel",
            PageSize::Phone => "Phone 390 × 844",
            PageSize::PhoneLarge => "Phone 430 × 932",
            PageSize::Tablet => "Tablet 820 × 1180",
            PageSize::TabletLarge => "Tablet 1024 × 1366",
            PageSize::Desktop => "Desktop 1280 × 800",
            PageSize::DesktopLarge => "Desktop 1920 × 1080",
        }
    }

    /// The page's width and height in CSS pixels. None for the panel's own size.
    pub fn css(self, rotated: bool) -> Option<(i32, i32)> {
        let (w, h) = match self {
            PageSize::Fit => return None,
            PageSize::Phone => (390, 844),
            PageSize::PhoneLarge => (430, 932),
            PageSize::Tablet => (820, 1180),
            PageSize::TabletLarge => (1024, 1366),
            PageSize::Desktop => (1280, 800),
            PageSize::DesktopLarge => (1920, 1080),
        };
        Some(if rotated { (h, w) } else { (w, h) })
    }

    /// The device scale the page sees. 0 is the window's own, as DevTools writes it.
    pub fn dpr(self) -> f64 {
        match self {
            PageSize::Phone | PageSize::PhoneLarge => 3.0,
            PageSize::Tablet | PageSize::TabletLarge => 2.0,
            PageSize::Fit | PageSize::Desktop | PageSize::DesktopLarge => 0.0,
        }
    }

    /// A phone or a tablet: the page's own viewport rules count, and it sees a touch screen.
    pub fn mobile(self) -> bool {
        match self {
            PageSize::Phone | PageSize::PhoneLarge | PageSize::Tablet | PageSize::TabletLarge => {
                true
            }
            PageSize::Fit | PageSize::Desktop | PageSize::DesktopLarge => false,
        }
    }

    /// Both are phones, both tablets or both desktops.
    fn same_device(self, other: PageSize) -> bool {
        use PageSize as P;
        matches!(
            (self, other),
            (P::Phone | P::PhoneLarge, P::Phone | P::PhoneLarge)
                | (P::Tablet | P::TabletLarge, P::Tablet | P::TabletLarge)
                | (P::Desktop | P::DesktopLarge, P::Desktop | P::DesktopLarge)
        )
    }
}

/// The colours a page is asked to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scheme {
    /// Nothing is asked, so the page follows the system as it always did (the default).
    #[default]
    App,
    Light,
    Dark,
}

impl Scheme {
    /// Every choice in the menu's order.
    pub const ALL: [Scheme; 3] = [Scheme::App, Scheme::Light, Scheme::Dark];

    /// The name in `panels.json`.
    pub fn name(self) -> &'static str {
        match self {
            Scheme::App => "app",
            Scheme::Light => "light",
            Scheme::Dark => "dark",
        }
    }

    /// A stored name; anything else is None (read as the default and never written back, rule 40).
    pub fn parse(s: &str) -> Option<Scheme> {
        Scheme::ALL.into_iter().find(|v| v.name() == s)
    }

    /// The menu's words.
    pub fn label(self) -> &'static str {
        match self {
            Scheme::App => "As the app",
            Scheme::Light => "Light",
            Scheme::Dark => "Dark",
        }
    }

    /// The value of `prefers-color-scheme`. Empty takes the setting away.
    fn media(self) -> &'static str {
        match self {
            Scheme::App => "",
            Scheme::Light => "light",
            Scheme::Dark => "dark",
        }
    }
}

/// What was chosen for one tab's panel. It is kept with the panel (`panels.json`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageLook {
    pub size: PageSize,
    /// The size lies on its side. Never true for [`PageSize::Fit`] (see [`PageLook::tidy`]).
    pub rotated: bool,
    pub scheme: Scheme,
    /// The person picked the size or turned it, so an agent leaves it alone. Also true when they picked
    /// [`PageSize::Fit`] again.
    pub person: bool,
}

impl PageLook {
    /// Nothing was ever chosen: nothing is stored and the browser is told nothing.
    pub fn is_default(&self) -> bool {
        *self == PageLook::default()
    }

    /// The same choice with no turn on the panel's own size, which has no side to lie on.
    pub fn tidy(self) -> PageLook {
        PageLook {
            rotated: self.rotated && self.size != PageSize::Fit,
            ..self
        }
    }

    /// The size in the words an agent is told: `Phone 390 x 844`, the sides swapped when it is turned.
    pub fn words(self) -> String {
        let device = match self.size {
            PageSize::Fit => "",
            PageSize::Phone | PageSize::PhoneLarge => "Phone",
            PageSize::Tablet | PageSize::TabletLarge => "Tablet",
            PageSize::Desktop | PageSize::DesktopLarge => "Desktop",
        };
        match self.size.css(self.rotated) {
            Some((w, h)) => format!("{device} {w} x {h}"),
            None => PageSize::Fit.label().to_string(),
        }
    }

    /// The person picked `size`. The turn stays only while the kind of device does. The size it has already changes
    /// nothing, so it stays the agent's when the agent chose it.
    pub fn picked(self, size: PageSize) -> PageLook {
        if size == self.size {
            return self;
        }
        PageLook {
            size,
            rotated: self.rotated && self.size.same_device(size),
            person: true,
            ..self
        }
    }

    /// The person turned the page. The panel's own size has no side to lie on, so it stays as it is.
    pub fn turned(self) -> PageLook {
        if self.size == PageSize::Fit {
            return self;
        }
        PageLook {
            rotated: !self.rotated,
            person: true,
            ..self
        }
    }
}

/// A page laid out at a size of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Laid {
    /// CSS pixels, already turned when `rotated`.
    pub w: i32,
    pub h: i32,
    /// The device scale the page sees. 0 is the window's own.
    pub dpr: f64,
    pub mobile: bool,
    pub touch: bool,
    pub rotated: bool,
    /// How far the page is scaled down to fit: above 0 and at most 1.
    pub k: f64,
}

/// What the browser is told about one page. The default asks for nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PageAsk {
    /// None: the page has the size of its rectangle, as every page had before.
    pub size: Option<Laid>,
    pub scheme: Scheme,
}

/// Where the page stands in the panel's box `slot` (physical pixels) on a window at `scale`, and how it is laid out
/// there. The panel's own size is the box itself and None. The rectangle is centred and never larger than the box.
/// A box with no room (a panel that is not laid out yet) gives the box back with the page at full scale, so the
/// page keeps its layout and `k` is never 0.
pub fn place(look: PageLook, slot: PhysRect, scale: f32) -> (PhysRect, Option<Laid>) {
    let Some((w, h)) = look.size.css(look.rotated) else {
        return (slot, None);
    };
    let laid = |k: f64| {
        Some(Laid {
            w,
            h,
            dpr: look.size.dpr(),
            mobile: look.size.mobile(),
            touch: look.size.mobile(),
            rotated: look.rotated,
            k,
        })
    };
    if slot.is_empty() {
        return (slot, laid(1.0));
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    let (full_w, full_h) = (f64::from(w) * scale, f64::from(h) * scale);
    let k = (f64::from(slot.w) / full_w)
        .min(f64::from(slot.h) / full_h)
        .min(1.0);
    let side = |full: f64, room: i32| ((full * k).round() as i32).clamp(1, room);
    let (rw, rh) = (side(full_w, slot.w), side(full_h, slot.h));
    let rect = PhysRect {
        x: slot.x + (slot.w - rw) / 2,
        y: slot.y + (slot.h - rh) / 2,
        w: rw,
        h: rh,
    };
    (rect, laid(k))
}

/// What to tell the browser for this choice at this layout ([`place`]'s, or None while the page covers the window).
pub fn ask(look: PageLook, laid: Option<Laid>) -> PageAsk {
    PageAsk {
        size: laid,
        scheme: look.scheme,
    }
}

/// The DevTools calls that take a page from `old` to `new`, in order. Nothing changed gives no call.
///
/// `off_screen` is a host that draws the page off screen and makes the view itself `w` by `h` at the device's scale
/// (macOS): DevTools then only says that it is a phone or tablet, and which way it is held.
pub fn emulation_calls(old: PageAsk, new: PageAsk, off_screen: bool) -> Vec<(&'static str, Value)> {
    let mut calls = Vec::new();
    let metrics = |ask: PageAsk| ask.size.and_then(|l| metrics_params(l, off_screen));
    let (was, now) = (metrics(old), metrics(new));
    if was != now {
        calls.push(match now {
            Some(params) => ("Emulation.setDeviceMetricsOverride", params),
            None => ("Emulation.clearDeviceMetricsOverride", json!({})),
        });
    }
    // The page's own zoom can stay behind when its layout changes. A new fit alone changes no layout.
    let layout = |ask: PageAsk| ask.size.map(|l| (l.w, l.h, l.mobile));
    if layout(old) != layout(new) {
        calls.push(("Emulation.resetPageScaleFactor", json!({})));
    }
    let touch = |ask: PageAsk| ask.size.is_some_and(|l| l.touch);
    if touch(old) != touch(new) {
        calls.push((
            "Emulation.setTouchEmulationEnabled",
            if touch(new) {
                json!({ "enabled": true, "maxTouchPoints": TOUCH_POINTS })
            } else {
                json!({ "enabled": false })
            },
        ));
    }
    if old.scheme != new.scheme {
        calls.push((
            "Emulation.setEmulatedMedia",
            json!({ "features": [
                { "name": "prefers-color-scheme", "value": new.scheme.media() }
            ] }),
        ));
    }
    calls
}

/// The parameters of the size override. None: this layout needs none.
fn metrics_params(l: Laid, off_screen: bool) -> Option<Value> {
    let orientation = json!({
        "type": if l.w < l.h { "portraitPrimary" } else { "landscapePrimary" },
        "angle": if l.rotated { 90 } else { 0 },
    });
    if off_screen {
        // Zeros leave the size and the scale of the view alone.
        return l.mobile.then(|| {
            json!({
                "width": 0,
                "height": 0,
                "deviceScaleFactor": 0,
                "mobile": true,
                "screenOrientation": orientation,
            })
        });
    }
    Some(json!({
        "width": l.w,
        "height": l.h,
        "deviceScaleFactor": l.dpr,
        "mobile": l.mobile,
        "scale": l.k,
        "screenOrientation": orientation,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(size: PageSize, rotated: bool) -> PageLook {
        PageLook {
            size,
            rotated,
            ..Default::default()
        }
    }

    /// The ask for a size at a fit of `k`.
    fn at(size: PageSize, rotated: bool, k: f64) -> PageAsk {
        let l = look(size, rotated);
        let room = PhysRect {
            x: 0,
            y: 0,
            w: 5000,
            h: 5000,
        };
        let laid = place(l, room, 1.0).1.map(|laid| Laid { k, ..laid });
        ask(l, laid)
    }

    fn names(calls: &[(&'static str, Value)]) -> Vec<&'static str> {
        calls.iter().map(|c| c.0).collect()
    }

    const SET: &str = "Emulation.setDeviceMetricsOverride";
    const CLEAR: &str = "Emulation.clearDeviceMetricsOverride";
    const RESET: &str = "Emulation.resetPageScaleFactor";
    const TOUCH: &str = "Emulation.setTouchEmulationEnabled";
    const MEDIA: &str = "Emulation.setEmulatedMedia";

    #[test]
    fn names_read_back_and_labels_say_the_size() {
        for s in PageSize::ALL {
            assert_eq!(PageSize::parse(s.name()), Some(s));
            if let Some((w, h)) = s.css(false) {
                assert!(s.label().ends_with(&format!(" {w} × {h}")), "{s:?}");
                assert_eq!(s.css(true), Some((h, w)));
            }
        }
        for s in Scheme::ALL {
            assert_eq!(Scheme::parse(s.name()), Some(s));
        }
        for bad in ["", "Phone", "watch"] {
            assert_eq!(PageSize::parse(bad), None);
            assert_eq!(Scheme::parse(bad), None);
        }
        assert_eq!(PageSize::Fit.css(false), None);
        assert_eq!(PageSize::Fit.css(true), None);
    }

    #[test]
    fn only_an_untouched_choice_is_the_default() {
        assert!(PageLook::default().is_default());
        // The person went back to the panel's size: an agent must still leave it alone, so it is kept.
        let back = PageLook {
            person: true,
            ..Default::default()
        };
        assert!(!back.is_default());
        assert!(look(PageSize::Fit, true).tidy().is_default());
        assert_eq!(
            look(PageSize::Phone, true).tidy(),
            look(PageSize::Phone, true)
        );
    }

    #[test]
    fn an_agent_is_told_the_size_in_plain_words() {
        let words = |size, rotated| {
            PageLook {
                size,
                rotated,
                ..PageLook::default()
            }
            .words()
        };
        assert_eq!(words(PageSize::Phone, false), "Phone 390 x 844");
        assert_eq!(words(PageSize::TabletLarge, true), "Tablet 1366 x 1024");
        assert_eq!(words(PageSize::Desktop, false), "Desktop 1280 x 800");
        assert_eq!(words(PageSize::Fit, false), "Fits the panel");
    }

    #[test]
    fn a_pick_is_the_persons_and_keeps_the_turn_only_on_the_same_kind_of_device() {
        use PageSize as P;
        let turned = look(P::Phone, false).turned();
        assert!(turned.rotated && turned.person);
        assert!(!turned.turned().rotated, "and back");
        let large = turned.picked(P::PhoneLarge);
        assert_eq!((large.size, large.rotated), (P::PhoneLarge, true));
        for other in [P::Tablet, P::Desktop, P::Fit] {
            let l = turned.picked(other);
            assert_eq!((l.size, l.rotated, l.person), (other, false, true));
        }
        assert!(look(P::Tablet, true).picked(P::TabletLarge).rotated);
        assert!(look(P::Desktop, true).picked(P::DesktopLarge).rotated);
        assert!(!look(P::Desktop, true).picked(P::TabletLarge).rotated);
        // What it is already is no new choice: the agent's size stays the agent's.
        let agents = look(P::Tablet, true);
        assert_eq!(agents.picked(P::Tablet), agents);
        assert!(PageLook::default().picked(P::Fit).is_default());
        assert!(PageLook::default().turned().is_default());
        // The colours are not touched.
        let dark = PageLook {
            scheme: Scheme::Dark,
            ..Default::default()
        };
        assert_eq!(dark.picked(P::Phone).turned().scheme, Scheme::Dark);
    }

    #[test]
    fn a_page_that_never_used_this_gets_no_call() {
        for off_screen in [false, true] {
            let none = PageAsk::default();
            assert!(emulation_calls(none, none, off_screen).is_empty());
            let slot = PhysRect {
                x: 3,
                y: 4,
                w: 700,
                h: 500,
            };
            let (rect, laid) = place(PageLook::default(), slot, 1.5);
            assert_eq!((rect, laid), (slot, None));
            assert_eq!(ask(PageLook::default(), laid), none);
        }
    }

    #[test]
    fn each_size_asks_for_its_own_layout() {
        use PageSize as P;
        let touch = (TOUCH, json!({ "enabled": true, "maxTouchPoints": 5 }));
        for (size, rotated, w, h, dpr, kind, angle) in [
            (P::Phone, false, 390, 844, 3.0, "portrait", 0),
            (P::Phone, true, 844, 390, 3.0, "landscape", 90),
            (P::PhoneLarge, false, 430, 932, 3.0, "portrait", 0),
            (P::Tablet, false, 820, 1180, 2.0, "portrait", 0),
            (P::TabletLarge, false, 1024, 1366, 2.0, "portrait", 0),
            (P::Desktop, false, 1280, 800, 0.0, "landscape", 0),
            (P::Desktop, true, 800, 1280, 0.0, "portrait", 90),
            (P::DesktopLarge, false, 1920, 1080, 0.0, "landscape", 0),
        ] {
            // Only a phone or tablet has a device scale of its own.
            let mobile = dpr > 0.0;
            let orientation = json!({ "type": format!("{kind}Primary"), "angle": angle });
            let mut want = vec![
                (
                    SET,
                    json!({
                        "width": w,
                        "height": h,
                        "deviceScaleFactor": dpr,
                        "mobile": mobile,
                        "scale": 0.5,
                        "screenOrientation": orientation.clone(),
                    }),
                ),
                (RESET, json!({})),
            ];
            if mobile {
                want.push(touch.clone());
            }
            let ask = at(size, rotated, 0.5);
            assert_eq!(
                emulation_calls(PageAsk::default(), ask, false),
                want,
                "{size:?}"
            );
            // Drawn off screen, the view has the size itself.
            let mut want = Vec::new();
            if mobile {
                want.push((
                    SET,
                    json!({
                        "width": 0,
                        "height": 0,
                        "deviceScaleFactor": 0,
                        "mobile": true,
                        "screenOrientation": orientation,
                    }),
                ));
            }
            want.push((RESET, json!({})));
            if mobile {
                want.push(touch.clone());
            }
            assert_eq!(
                emulation_calls(PageAsk::default(), ask, true),
                want,
                "{size:?} off screen"
            );
        }
    }

    #[test]
    fn going_back_takes_away_only_what_was_set() {
        let none = PageAsk::default();
        let phone = at(PageSize::Phone, false, 1.0);
        let desktop = at(PageSize::Desktop, false, 1.0);
        for off_screen in [false, true] {
            assert_eq!(
                emulation_calls(phone, none, off_screen),
                vec![
                    (CLEAR, json!({})),
                    (RESET, json!({})),
                    (TOUCH, json!({ "enabled": false })),
                ]
            );
        }
        assert_eq!(
            names(&emulation_calls(phone, desktop, false)),
            vec![SET, RESET, TOUCH]
        );
        assert_eq!(
            names(&emulation_calls(phone, desktop, true)),
            vec![CLEAR, RESET, TOUCH]
        );
        assert_eq!(
            names(&emulation_calls(desktop, none, false)),
            vec![CLEAR, RESET]
        );
        // Off screen a desktop size never set an override, so there is none to clear.
        assert_eq!(names(&emulation_calls(desktop, none, true)), vec![RESET]);
    }

    #[test]
    fn a_new_fit_alone_does_not_touch_the_pages_zoom() {
        let a = at(PageSize::Phone, false, 0.6);
        let b = at(PageSize::Phone, false, 0.55);
        assert_eq!(names(&emulation_calls(a, b, false)), vec![SET]);
        assert!(
            emulation_calls(a, b, true).is_empty(),
            "a view drawn off screen is not laid out again by a new fit"
        );
    }

    #[test]
    fn turning_a_phone_keeps_its_touch() {
        let up = at(PageSize::Phone, false, 1.0);
        let side = at(PageSize::Phone, true, 1.0);
        for off_screen in [false, true] {
            assert_eq!(
                names(&emulation_calls(up, side, off_screen)),
                vec![SET, RESET]
            );
        }
    }

    #[test]
    fn the_colours_are_one_call_of_their_own() {
        let with = |scheme| PageAsk { size: None, scheme };
        for (from, to, value) in [
            (Scheme::App, Scheme::Dark, "dark"),
            (Scheme::Dark, Scheme::Light, "light"),
            (Scheme::Light, Scheme::App, ""),
        ] {
            let want = json!({ "features": [{ "name": "prefers-color-scheme", "value": value }] });
            for off_screen in [false, true] {
                assert_eq!(
                    emulation_calls(with(from), with(to), off_screen),
                    vec![(MEDIA, want.clone())]
                );
            }
        }
    }

    #[test]
    fn no_change_ever_sends_a_call_that_hangs_a_click_or_gives_flare_away() {
        let mut all = Vec::new();
        for size in PageSize::ALL {
            for rotated in [false, true] {
                for scheme in Scheme::ALL {
                    all.push(PageAsk {
                        scheme,
                        ..at(size, rotated, 0.7)
                    });
                }
            }
        }
        let allowed = [SET, CLEAR, RESET, TOUCH, MEDIA];
        for old in &all {
            for new in &all {
                for off_screen in [false, true] {
                    for (method, params) in emulation_calls(*old, *new, off_screen) {
                        assert!(allowed.contains(&method), "{method}");
                        let text = params.to_string().to_ascii_lowercase();
                        assert!(!text.contains("agent"), "{method} {text}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_page_is_centred_whole_and_never_enlarged() {
        let slot = |w, h| PhysRect { x: 41, y: 67, w, h };
        for size in PageSize::ALL {
            for rotated in [false, true] {
                let Some((w, h)) = size.css(rotated) else {
                    continue;
                };
                for scale in [1.0_f32, 1.5, 2.25] {
                    for slot in [
                        slot(301, 1400),
                        slot(1600, 203),
                        slot(777, 901),
                        slot(9000, 7001),
                        slot(1, 1),
                    ] {
                        let what = format!("{size:?} rotated {rotated} at {scale} in {slot:?}");
                        let (r, laid) = place(look(size, rotated), slot, scale);
                        let laid = laid.expect("a size of its own");
                        assert_eq!((laid.w, laid.h), (w, h), "{what}");
                        assert!(laid.k > 0.0 && laid.k <= 1.0, "{what}: {}", laid.k);
                        assert!(!r.is_empty(), "{what}: {r:?}");
                        assert!(
                            r.x >= slot.x
                                && r.y >= slot.y
                                && r.right() <= slot.right()
                                && r.bottom() <= slot.bottom(),
                            "{what}: {r:?}"
                        );
                        let sides = (r.x - slot.x) - (slot.right() - r.right());
                        let ends = (r.y - slot.y) - (slot.bottom() - r.bottom());
                        assert!(sides.abs() <= 1 && ends.abs() <= 1, "{what}: {r:?}");
                        // The page's shape within a pixel, so nothing is cut or stretched.
                        let full = f64::from(scale) * laid.k;
                        assert!(
                            (f64::from(r.w) - f64::from(w) * full).abs() <= 1.0
                                && (f64::from(r.h) - f64::from(h) * full).abs() <= 1.0,
                            "{what}: {r:?}"
                        );
                        // As large as it can be: full size, or one side of the box is used up.
                        assert!(
                            laid.k == 1.0 || r.w == slot.w || r.h == slot.h,
                            "{what}: {r:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_phone_in_a_low_panel_is_scaled_to_its_height() {
        let slot = PhysRect {
            x: 100,
            y: 50,
            w: 800,
            h: 422,
        };
        let (r, laid) = place(look(PageSize::Phone, false), slot, 1.0);
        let want = PhysRect {
            x: 402,
            y: 50,
            w: 195,
            h: 422,
        };
        assert_eq!(r, want);
        assert_eq!(laid.map(|l| l.k), Some(0.5));
    }

    #[test]
    fn a_box_with_no_room_or_a_bad_scale_gives_a_usable_answer() {
        for slot in [
            PhysRect::default(),
            PhysRect {
                x: 5,
                y: 6,
                w: 0,
                h: 300,
            },
            PhysRect {
                x: 5,
                y: 6,
                w: 300,
                h: -4,
            },
        ] {
            let (r, laid) = place(look(PageSize::Phone, false), slot, 1.5);
            assert_eq!(r, slot);
            assert_eq!(laid.map(|l| l.k), Some(1.0));
        }
        let slot = PhysRect {
            x: 0,
            y: 0,
            w: 500,
            h: 500,
        };
        let phone = look(PageSize::Phone, false);
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(place(phone, slot, bad), place(phone, slot, 1.0), "{bad}");
        }
    }
}
