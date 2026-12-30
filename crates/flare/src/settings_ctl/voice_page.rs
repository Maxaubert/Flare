//! The Voice models page and its setup drawer inside Settings > Dictation. `flare_dictation::voice` decides what they
//! say, `dictation_ctl` carries out the presses, and this keeps what is open (the page, the chosen chip, the drawer)
//! and hands the view its data through `VoiceBridge`. The page is not one of the rail's: Dictation stays chosen there,
//! and choosing any page, a search result or closing Settings leaves it.

use std::cell::RefCell;
use std::rc::Rc;

use flare_dictation::voice::{self, ALL, Act, Card, CardState, Drawer, Now};
use slint::{ComponentHandle, Model, ModelRc, SharedString, StyledText, VecModel};

use super::SettingsCtl;
use crate::dictation_ctl as dict;
use crate::settings_models::sync;
use crate::{AppWindow, SettingsBridge, VoiceBridge, VoiceCard, VoiceChip, VoiceLang};

/// The page's title.
pub const TITLE: &str = "Voice models";

/// What of the page is open.
#[derive(Default)]
pub(super) struct VoicePage {
    open: bool,
    /// The chosen chip ("" reads as All).
    chip: String,
    drawer: Drawer,
    /// The control that opened the drawer ("setup", "plus" or "add"), and whether by the keyboard.
    from: String,
    ring: bool,
    /// Where the Dictation page was scrolled to.
    scroll: f32,
}

macro_rules! on_voice {
    ($app:expr, $rc:expr, $reg:ident, |$c:ident $(, $a:ident : $t:ty)*| $body:expr) => {{
        let weak = Rc::downgrade($rc);
        $app.global::<VoiceBridge>().$reg(move |$($a: $t),*| {
            if let Some(rc) = weak.upgrade()
                && let Ok(mut $c) = rc.try_borrow_mut()
            {
                crate::diag_ctl::timed(stringify!($reg), || {
                    $body;
                });
            } else {
                crate::diag_ctl::lost(stringify!($reg));
            }
        });
    }};
}

fn styled(md: &str) -> StyledText {
    StyledText::from_markdown(md).unwrap_or_else(|_| StyledText::from_plain_text(md))
}

fn card_look(c: &Card, hi: bool) -> VoiceCard {
    VoiceCard {
        id: c.id.into(),
        name: c.name.into(),
        vendor: c.vendor.into(),
        letters: c.letters.as_str().into(),
        size: c.size.as_str().into(),
        languages: c.languages.as_str().into(),
        speed: c.speed.into(),
        slow: c.slow,
        state: match c.state {
            CardState::Absent => 0,
            CardState::Downloading => 1,
            CardState::Ready => 2,
            CardState::InUse => 3,
            CardState::Removing => 4,
        },
        ribbon: c.ribbon,
        can_use: c.can_use,
        can_remove: c.can_remove,
        can_retry: c.can_retry,
        progress: c.progress,
        amount: c.amount.as_str().into(),
        line: c.line.as_str().into(),
        warn: c.warn,
        heading: c.heading.as_str().into(),
        best: c.best,
        note: c.note.into(),
        hi,
    }
}

/// Shows `new` in the list Slint already has, so a button under the pointer or the keys stays the same one.
fn put<T: Clone + PartialEq + 'static>(
    now: ModelRc<T>,
    new: Vec<T>,
    key: impl Fn(&T) -> SharedString,
    set: impl FnOnce(ModelRc<T>),
) {
    match now.as_any().downcast_ref::<VecModel<T>>() {
        Some(m) => sync(m, new, key, |_, _| {}),
        None => set(ModelRc::new(VecModel::from(new))),
    }
}

/// The dashes of a dashed edge around a `w` by `h` px card with the panel's 5 px corners: 4 px on and 3 px off, a
/// whole number of them on each side, and each corner one dash.
pub fn dashes(w: f32, h: f32) -> String {
    use std::fmt::Write;
    const IN: f32 = 0.5;
    const R: f32 = 5.0;
    let mut out = String::new();
    let (r, b) = (w - IN, h - IN);
    if r <= IN + 2.0 * R || b <= IN + 2.0 * R {
        return out;
    }
    // Each side from its first corner to its second, then the corner after it.
    let sides = [
        ((IN + R, IN), (r - R, IN), (r, IN + R)),
        ((r, IN + R), (r, b - R), (r - R, b)),
        ((r - R, b), (IN + R, b), (IN, b - R)),
        ((IN, b - R), (IN, IN + R), (IN + R, IN)),
    ];
    for ((x0, y0), (x1, y1), (cx, cy)) in sides {
        let len = (x1 - x0).abs() + (y1 - y0).abs();
        // The side starts and ends with a gap, beside the corners.
        let n = ((len - 3.0) / 7.0).round().max(1.0);
        let unit = (len - 3.0) / n;
        let (ux, uy) = ((x1 - x0) / len, (y1 - y0) / len);
        for i in 0..n as usize {
            let a = 3.0 + unit * i as f32;
            let z = a + unit - 3.0;
            let _ = write!(
                out,
                "M{:.2} {:.2}L{:.2} {:.2}",
                x0 + ux * a,
                y0 + uy * a,
                x0 + ux * z,
                y0 + uy * z
            );
        }
        let _ = write!(out, "M{x1:.2} {y1:.2}A{R} {R} 0 0 1 {cx:.2} {cy:.2}");
    }
    out
}

impl SettingsCtl {
    pub(super) fn bind_voice(app: &AppWindow, rc: &Rc<RefCell<SettingsCtl>>) {
        app.global::<VoiceBridge>()
            // untimed: a pure path of a card's edge, no state
            .on_dashes(|w, h| dashes(w, h).into());
        on_voice!(app, rc, on_back, |c| c.voice_back());
        on_voice!(app, rc, on_chip_pressed, |c, id: SharedString| c
            .voice_chip(&id));
        on_voice!(
            app,
            rc,
            on_card_pressed,
            |c, id: SharedString, verb: SharedString| c.voice_card(&id, &verb)
        );
        on_voice!(app, rc, on_remove_language, |c| c.voice_remove_language());
        on_voice!(app, rc, on_open_drawer, |c, from: SharedString| c
            .voice_drawer_open(&from));
        on_voice!(app, rc, on_drawer_search, |c, t: SharedString| {
            c.voice.drawer.search(&t);
            c.push_voice_drawer();
        });
        on_voice!(app, rc, on_drawer_key, |c, k: SharedString| {
            let act = c.voice.drawer.key(&dict::voice_now(), &k);
            c.voice_act(act);
        });
        on_voice!(app, rc, on_drawer_pressed, |c, id: SharedString| {
            let act = c.voice.drawer.press(&dict::voice_now(), &id);
            c.voice_act(act);
        });
        on_voice!(app, rc, on_drawer_cancel, |c, id: SharedString| c
            .voice_act(Act::Cancel { id: id.to_string() }));
        on_voice!(app, rc, on_drawer_change, |c| {
            c.voice.drawer.back();
            c.push_voice_drawer();
        });
        on_voice!(app, rc, on_drawer_close, |c| c.voice_drawer_close());
    }

    /// The page is in front, in place of Dictation's cards.
    pub(super) fn voice_shown(&self) -> bool {
        self.voice.open && self.page == "dictation"
    }

    pub(super) fn voice_drawer_shown(&self) -> bool {
        self.voice.drawer.open && self.voice_shown()
    }

    /// The Dictation page's row was pressed.
    pub(super) fn voice_open(&mut self) {
        // The key field, the Test and the word dialog end, as on any page change.
        dict::page_left();
        self.finish_watch();
        let (scroll, ring) = self.weak.upgrade().map_or((0.0, false), |a| {
            let b = a.global::<SettingsBridge>();
            (b.get_scroll_y(), b.get_button_keys())
        });
        self.voice = VoicePage {
            open: true,
            scroll,
            ..VoicePage::default()
        };
        self.voice_scroll(0.0);
        self.rebuild();
        self.voice_keys_to("back", ring);
    }

    /// The back row: Dictation again, where it was, with the keys on the row that opened the page.
    fn voice_back(&mut self) {
        let scroll = self.voice.scroll;
        self.voice_leave();
        dict::page_shown();
        self.rebuild();
        self.voice_scroll(scroll);
        if let Some(app) = self.weak.upgrade()
            && app.global::<VoiceBridge>().get_keys_ring()
        {
            app.global::<SettingsBridge>()
                .set_keys_back(flare_settings::page::dictation::VOICE_ROW.into());
        }
    }

    /// Another page, a search result, or Settings closed.
    pub(super) fn voice_leave(&mut self) {
        self.voice = VoicePage::default();
    }

    fn voice_scroll(&self, y: f32) {
        if let Some(app) = self.weak.upgrade() {
            app.global::<SettingsBridge>().set_scroll_y(y);
        }
    }

    fn voice_keys_to(&self, to: &str, ring: bool) {
        if let Some(app) = self.weak.upgrade() {
            let b = app.global::<VoiceBridge>();
            b.set_keys_ring(ring);
            b.set_keys_to(to.into());
        }
    }

    /// A chip shows its models. It changes nothing else.
    fn voice_chip(&mut self, id: &str) {
        self.voice.chip = id.to_string();
        self.rebuild();
    }

    fn voice_chip_id(&self) -> &str {
        if self.voice.chip.is_empty() {
            ALL
        } else {
            &self.voice.chip
        }
    }

    fn voice_card(&mut self, id: &str, verb: &str) {
        let chip = self.voice_chip_id().to_string();
        if !dict::voice_press(id, verb, &chip) {
            return;
        }
        self.rebuild();
        self.voice_keys_on();
    }

    fn voice_remove_language(&mut self) {
        let chip = self.voice_chip_id().to_string();
        dict::voice_remove_language(&chip);
        self.voice.chip.clear();
        self.rebuild();
        self.voice_keys_on();
    }

    /// The pressed control may be gone now: keys that were on it go to the chosen chip.
    fn voice_keys_on(&self) {
        if let Some(app) = self.weak.upgrade()
            && app.global::<VoiceBridge>().get_keys_ring()
        {
            self.voice_keys_to("chip", true);
        }
    }

    fn voice_drawer_open(&mut self, from: &str) {
        let ring = self
            .weak
            .upgrade()
            .is_some_and(|a| a.global::<VoiceBridge>().get_keys_ring());
        // The dashed card adds to the chosen language; the plus and Set up ask for one first.
        let chip = (from == "add").then(|| self.voice_chip_id().to_string());
        self.voice.drawer = dict::voice_drawer(chip.as_deref());
        self.voice.from = from.to_string();
        self.voice.ring = ring;
        self.push_voice_drawer();
    }

    pub(super) fn voice_drawer_close(&mut self) {
        if !self.voice.drawer.open {
            return;
        }
        self.voice.drawer = Drawer::default();
        self.rebuild();
        let page = voice::page(&dict::voice_now(), self.voice_chip_id());
        let to = if page.empty {
            "setup"
        } else if self.voice.from == "add" && !page.add.is_empty() {
            "add"
        } else {
            "plus"
        };
        self.voice_keys_to(to, self.voice.ring);
    }

    /// Settings went behind another tab: only the drawer closes.
    pub(super) fn voice_hidden(&mut self) {
        self.voice.drawer = Drawer::default();
        self.push_voice_drawer();
    }

    fn voice_act(&mut self, act: Act) {
        match act {
            Act::None => self.push_voice_drawer(),
            Act::Close => self.voice_drawer_close(),
            Act::Cancel { id } => {
                dict::voice_press(&id, "cancel", ALL);
                self.rebuild();
            }
            Act::Download { id, lang } => {
                dict::voice_download(&id, &lang);
                self.voice.chip = lang;
                self.rebuild();
            }
            Act::Use { id, lang } => {
                dict::voice_use(&id, &lang);
                self.voice.chip = lang;
                self.voice_drawer_close();
            }
        }
    }

    /// The page and the drawer into the bridge. Part of every rebuild, so a download moves both.
    pub(super) fn push_voice(&mut self, app: &AppWindow) {
        let b = app.global::<VoiceBridge>();
        let shown = self.voice_shown();
        if shown {
            let now = dict::voice_now();
            let p = voice::page(&now, self.voice_chip_id());
            if p.chips.iter().any(|c| c.on && c.id == ALL) {
                // The language was taken away: All from now on, also when it comes back.
                self.voice.chip.clear();
            }
            b.set_has_status(!p.status.is_empty());
            b.set_status(styled(&p.status));
            put(
                b.get_chips(),
                p.chips
                    .iter()
                    .map(|c| VoiceChip {
                        id: c.id.as_str().into(),
                        label: c.label.into(),
                        on: c.on,
                        holds_use: c.holds_use,
                    })
                    .collect(),
                |c| c.id.clone(),
                |m| b.set_chips(m),
            );
            b.set_removable(p.removable.into());
            b.set_empty(p.empty);
            put(
                b.get_cards(),
                p.cards.iter().map(|c| card_look(c, false)).collect(),
                |c| c.id.clone(),
                |m| b.set_cards(m),
            );
            b.set_add(p.add.as_str().into());
            b.set_foot(p.foot.as_str().into());
            self.push_drawer_view(&b, &now);
        } else {
            b.set_drawer_open(false);
        }
        b.set_shown(shown);
    }

    /// Only the drawer: a letter typed in its search draws nothing else again.
    fn push_voice_drawer(&self) {
        if let Some(app) = self.weak.upgrade() {
            self.push_drawer_view(&app.global::<VoiceBridge>(), &dict::voice_now());
        }
    }

    fn push_drawer_view(&self, b: &VoiceBridge<'_>, now: &Now) {
        let d = &self.voice.drawer;
        if !(self.visible && self.voice_drawer_shown()) {
            b.set_drawer_open(false);
            return;
        }
        let v = d.view(now);
        b.set_drawer_models(v.model_step);
        b.set_drawer_language(v.language.into());
        if b.get_drawer_query() != d.query.as_str() {
            b.set_drawer_query(d.query.as_str().into());
        }
        b.set_drawer_none(v.none.as_str().into());
        put(
            b.get_drawer_langs(),
            v.languages
                .iter()
                .map(|l| VoiceLang {
                    id: l.id.into(),
                    name: l.name.into(),
                    own: l.own.into(),
                    sub: l.sub.into(),
                    added: l.added,
                    hi: l.hi,
                })
                .collect(),
            |l| l.id.clone(),
            |m| b.set_drawer_langs(m),
        );
        put(
            b.get_drawer_cards(),
            v.cards.iter().map(|c| card_look(c, c.id == d.hi)).collect(),
            |c| c.id.clone(),
            |m| b.set_drawer_cards(m),
        );
        b.set_drawer_has_message(!v.message.is_empty());
        b.set_drawer_message(styled(&v.message));
        b.set_drawer_enter(v.enter.into());
        b.set_drawer_escape(v.escape.into());
        b.set_drawer_open(true);
    }
}
