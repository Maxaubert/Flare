//! Settings > Dictation > Voice models, headless: the row and the way back, the chips, the cards, the empty page and the
//! setup drawer, with the mouse and with the keys alone, while downloads run and end.

use flare_dictation::catalog::LANGUAGES;
use slint::platform::{Key, PointerEventButton};
use slint::{ComponentHandle, Model};

use super::settings_flows::{Fx, fx_at, fx_sized};
use super::settings_tab::{focus_box, origin, tab};
use crate::dictation_ctl::fixture::{fake_store, install_store, pump_until};
use crate::dictation_ctl::{page_ask_answer, voice_download, voice_now, voice_use};
use crate::ui_harness::SCALES;
use crate::{Theme, VoiceBridge};

const ROW: &str = "dictation-model";
const MODEL: &str = "flare.dictation.model";
const LANGUAGE: &str = "flare.dictation.language";
/// The page's places under its content top (voice.slint): the chips, the cards, and a card's buttons.
const CHIPS: f32 = 21.0;
const CARDS: f32 = 74.0;
const BUTTONS: f32 = 224.0 - 33.0;

struct Vx {
    f: Fx,
    /// Where the page's content starts in the window.
    at: (f32, f32),
    _dir: tempfile::TempDir,
}

/// The Voice models page over a store whose first three downloads (Base, Small, Parakeet) come from `urls`. `have` is
/// here already, each for its language; `used` is in use.
fn voice(scale: f32, urls: [&str; 3], have: &[(&str, &str)], used: Option<(&str, &str)>) -> Vx {
    let (store, dir, _) = fake_store(urls);
    install_store(store);
    let f = fx_at(scale);
    for (id, lang) in have {
        voice_download(id, lang);
        page_ask_answer(true);
        pump_until("a model", || voice_now().installed.contains(*id));
    }
    pump_until("the ends", || voice_now().running.is_empty());
    if let Some((id, lang)) = used {
        voice_use(id, lang);
    }
    f.page("dictation");
    f.quiet();
    let o = origin(&f);
    f.b().invoke_row_button(ROW.into(), "open".into());
    let vx = Vx {
        at: (
            o.0 + 1000.0 - f.b().get_pane_w() + 44.0,
            o.1 + (26.0 + 28.0 + 27.6 + 18.0),
        ),
        f,
        _dir: dir,
    };
    vx.settle();
    vx.f.h.render();
    vx.settle();
    vx
}

impl Vx {
    fn v(&self) -> VoiceBridge<'_> {
        self.f.h.comp.global::<VoiceBridge>()
    }

    fn settle(&self) {
        self.f.pump();
        // A drawn frame makes the page's new parts, as in the app.
        self.f.h.advance(0);
        self.f.h.render();
        for _ in 0..3 {
            self.f.h.advance(0);
        }
        // The drawer's slide.
        self.f.h.advance(300);
    }

    fn key(&self, k: Key) {
        self.f.h.key_text(&char::from(k).to_string());
        self.settle();
    }

    fn text(&self, t: &str) {
        self.f.h.key_text(t);
        self.settle();
    }

    /// A press on the page, from its content's corner.
    fn click(&self, x: f32, y: f32) {
        self.f.h.click(self.at.0 + x, self.at.1 + y);
        self.settle();
    }

    fn card_w(&self) -> f32 {
        let w = self.f.b().get_pane_w() - 88.0;
        let cols = ((w + 12.0) / 252.0).floor().clamp(1.0, 3.0);
        (w - 12.0 * (cols - 1.0)) / cols
    }

    fn chips(&self) -> Vec<(String, bool)> {
        self.v()
            .get_chips()
            .iter()
            .map(|c| (c.id.to_string(), c.on))
            .collect()
    }

    fn cards(&self) -> Vec<(String, i32)> {
        self.v()
            .get_cards()
            .iter()
            .map(|c| (c.id.to_string(), c.state))
            .collect()
    }

    fn marked(&self) -> String {
        let v = self.v();
        if v.get_drawer_models() {
            v.get_drawer_cards()
                .iter()
                .find(|c| c.hi)
                .map_or_else(String::new, |c| c.id.to_string())
        } else {
            v.get_drawer_langs()
                .iter()
                .find(|l| l.hi)
                .map_or_else(String::new, |l| l.id.to_string())
        }
    }

    fn pair(&self) -> (String, String) {
        let g = |k: &str| self.f.prefs.get(k).unwrap_or_default();
        (g(LANGUAGE), g(MODEL))
    }

    /// What the workers posted, and a fresh page.
    fn until(&self, what: &str, done: impl Fn() -> bool) {
        pump_until(what, done);
        self.f.ctl.borrow_mut().rebuild();
        self.settle();
    }
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.to_string(), b.to_string())
}

// ---- the page ----

/// The row opens the page, its back row returns to the row with the keys on it, and the rail, a hidden Settings and a
/// closed tab each do what they do on any page.
#[test]
fn the_row_opens_the_page_and_every_way_out_leaves_it() {
    for s in SCALES {
        let vx = voice(s, ["a", "b", "c"], &[], None);
        let title = || vx.f.b().get_page_title().to_string();
        assert!(vx.v().get_shown(), "{s}");
        assert_eq!(title(), "Voice models");
        assert!(
            vx.f.sections().is_empty(),
            "{s}: Dictation's cards are away"
        );
        // By mouse: the back row over the title.
        vx.f.h.click(vx.at.0 + 30.0, vx.at.1 - 65.0);
        vx.settle();
        assert!(!vx.v().get_shown(), "{s}: back");
        assert_eq!(title(), "Dictation");
        assert!(vx.f.row(ROW).is_some());
        // By the keys: the back row has them when the page opens, and the row has them after.
        vx.f.b().set_button_keys(true);
        vx.f.b().invoke_row_button(ROW.into(), "open".into());
        vx.settle();
        let (_, y, _, h) = focus_box(&vx.f).expect("the back row has the keys");
        assert!((y + h / 2.0 - (vx.at.1 - 65.0)).abs() < 3.0, "{s}: {y}");
        vx.key(Key::Return);
        assert!(!vx.v().get_shown());
        assert_eq!(vx.f.b().get_keys_back(), "", "{s}: the row took the keys");
        // The rail's Dictation, a tab switch and a closed Settings.
        let open = || {
            vx.f.b().invoke_row_button(ROW.into(), "open".into());
            vx.v().invoke_open_drawer("setup".into());
            vx.settle();
            assert!(vx.v().get_shown() && vx.v().get_drawer_open());
        };
        open();
        vx.f.page("dictation");
        assert!(
            !vx.v().get_shown() && !vx.v().get_drawer_open(),
            "{s}: rail"
        );
        open();
        vx.f.ctl.borrow_mut().hide();
        assert!(!vx.v().get_drawer_open(), "{s}: another tab");
        vx.f.ctl.borrow_mut().show();
        assert!(vx.v().get_shown() && !vx.v().get_drawer_open());
        vx.f.ctl.borrow_mut().on_settings_tab(false);
        vx.f.page("dictation");
        assert!(!vx.v().get_shown(), "{s}: closed");
    }
}

/// A search result leaves the page for the row it names.
#[test]
fn a_search_result_leaves_the_page() {
    let vx = voice(1.0, ["a", "b", "c"], &[], None);
    vx.f.b().set_find_text("microphone".into());
    vx.f.b().invoke_find_edited("microphone".into());
    vx.f.b().invoke_find_key("Enter".into(), false);
    vx.settle();
    assert!(!vx.v().get_shown());
    assert!(vx.f.row("dictation-mic").is_some());
}

/// A chip shows its models and changes nothing; only Use does, for the chip's language. The ribbon follows.
#[test]
fn a_chip_only_shows_and_use_changes_model_and_language() {
    for s in SCALES {
        let vx = voice(
            s,
            ["a", "b", "c"],
            &[
                ("base", "no"),
                ("nb-whisper-small", "no"),
                ("parakeet-v3", "auto"),
            ],
            Some(("base", "no")),
        );
        assert_eq!(
            vx.chips(),
            [("all", true), ("no", false), ("auto", false)].map(|(a, b)| (a.to_string(), b)),
            "{s}"
        );
        assert_eq!(vx.cards().len(), 3);
        // Norwegian, the second chip.
        vx.click(70.0, CHIPS + 15.0);
        assert!(vx.chips()[1].1, "{s}: {:?}", vx.chips());
        assert_eq!(
            vx.cards(),
            [("nb-whisper-small".to_string(), 2), ("base".to_string(), 3)],
            "{s}: Parakeet is not under a language"
        );
        assert_eq!(vx.pair(), pair("no", "base"), "{s}: a chip only shows");
        // Use on the first card.
        vx.click(30.0, CARDS + BUTTONS);
        assert_eq!(vx.pair(), pair("no", "nb-whisper-small"), "{s}");
        let ribbons: Vec<_> = vx.v().get_cards().iter().map(|c| c.ribbon).collect();
        assert_eq!(ribbons, [true, false], "{s}");
        assert!(!vx.v().get_cards().row_data(0).unwrap().can_remove);
        // The language has no Remove while its model is in use.
        assert_eq!(vx.v().get_removable(), "");
    }
}

/// The ribbon is the accent band from the top edge to the right edge, in the card's own box: the corner stays the
/// card's, and nothing is drawn outside it.
#[test]
fn the_ribbon_ends_on_the_cards_edges_at_every_scale() {
    for s in SCALES {
        let vx = voice(s, ["a", "b", "c"], &[("base", "no")], Some(("base", "no")));
        let t = vx.f.h.comp.global::<Theme>();
        let a = t.get_accent();
        let f = vx.f.h.render();
        let right = vx.at.0 + vx.card_w();
        let top = vx.at.1 + CARDS;
        let accent = |x: f32, y: f32| {
            let p = f.px((x * s) as u32, (y * s) as u32);
            p[0].abs_diff(a.red()) < 12
                && p[1].abs_diff(a.green()) < 12
                && p[2].abs_diff(a.blue()) < 12
        };
        // The band beside the words, near both of its ends.
        assert!(accent(right - 64.0 + 22.0, top + 5.0), "{s}: the top end");
        assert!(accent(right - 5.0, top + 42.0), "{s}: the right end");
        // The corner over it, and the card under it.
        assert!(!accent(right - 6.0, top + 6.0), "{s}: the corner is free");
        assert!(!accent(right - 40.0, top + 40.0), "{s}: under the band");
        for y in 0..64 {
            assert!(!accent(right + 3.0, top + y as f32), "{s}: outside at {y}");
        }
        for x in 0..64 {
            assert!(!accent(right - x as f32, top - 3.0), "{s}: over it at {x}");
        }
    }
}

/// A download's progress redraws the page up to ten times a second: a press on Cancel that began before a redraw still
/// counts when it ends after it, on the page and in the drawer.
#[test]
fn a_press_on_cancel_lasts_through_a_redraw() {
    for s in SCALES {
        let vx = voice(s, ["stall", "stall", "c"], &[], None);
        voice_download("base", "no");
        vx.f.ctl.borrow_mut().rebuild();
        vx.settle();
        assert_eq!(vx.cards(), [("base".to_string(), 1)]);
        let press = |x: f32, y: f32| {
            vx.f.h.move_to(x, y);
            vx.f.h.press(x, y, PointerEventButton::Left);
            for _ in 0..3 {
                vx.f.ctl.borrow_mut().rebuild();
                vx.f.h.advance(16);
            }
            vx.f.h.release(x, y, PointerEventButton::Left);
        };
        press(vx.at.0 + vx.card_w() - 40.0, vx.at.1 + CARDS + BUTTONS);
        vx.until("the cancelled end", || voice_now().running.is_empty());
        assert!(vx.v().get_empty(), "{s}: the calm page again");
        // The drawer, on English, whose first model is Base without a GPU and Turbo with one: the marked one is Base.
        vx.v().invoke_open_drawer("setup".into());
        vx.v().invoke_drawer_pressed("en".into());
        vx.v().invoke_drawer_pressed("base".into());
        vx.settle();
        assert_eq!(voice_now().running.len(), 1, "{s}");
        vx.v().invoke_drawer_cancel("base".into());
        vx.until("the second end", || voice_now().running.is_empty());
        assert!(vx.v().get_drawer_open(), "{s}: the drawer stays");
    }
}

/// A failed download says why on its card, with Retry and Dismiss.
#[test]
fn a_failed_download_has_retry_and_dismiss() {
    let vx = voice(1.0, ["fail", "b", "c"], &[], None);
    voice_download("base", "no");
    vx.until("the failure", || !voice_now().failed.is_empty());
    let c = vx.v().get_cards().row_data(0).unwrap();
    assert!(c.warn && c.can_retry && !c.can_use);
    assert_eq!(c.line, "The download failed.");
    vx.v().invoke_card_pressed("base".into(), "dismiss".into());
    vx.settle();
    assert!(vx.v().get_empty());
}

/// A language with no model in use has a Remove at the end of the chips.
#[test]
fn a_language_can_be_removed_and_all_is_chosen_then() {
    let vx = voice(
        1.0,
        ["a", "b", "c"],
        &[("base", "auto"), ("kb-whisper-small", "sv")],
        Some(("base", "auto")),
    );
    vx.v().invoke_chip_pressed("sv".into());
    vx.settle();
    assert_eq!(vx.v().get_removable(), "Swedish");
    let w = vx.f.b().get_pane_w() - 88.0;
    vx.click(w - 40.0, CHIPS + 15.0);
    assert_eq!(
        vx.chips(),
        [("all", true), ("auto", false)].map(|(a, b)| (a.to_string(), b))
    );
    assert_eq!(vx.cards().len(), 2, "its models stay on this PC");
}

// ---- the drawer ----

/// From nothing to a model in use with the keys alone.
#[test]
fn a_model_is_set_up_with_the_keys_alone() {
    for s in SCALES {
        let vx = voice(s, ["a", "b", "c"], &[], None);
        assert!(vx.v().get_empty());
        // Set up is the stop after the back row, All and the plus.
        vx.v().set_keys_ring(true);
        vx.v().set_keys_to("back".into());
        vx.settle();
        for _ in 0..3 {
            tab(&vx.f, false);
        }
        vx.key(Key::Return);
        assert!(vx.v().get_drawer_open(), "{s}: Set up opens the drawer");
        assert_eq!(vx.v().get_drawer_langs().row_count(), LANGUAGES.len());
        // The field has the keys at once.
        vx.text("norsk");
        assert_eq!(vx.v().get_drawer_query(), "norsk");
        assert_eq!(vx.marked(), "no", "{s}");
        vx.key(Key::Return);
        assert!(vx.v().get_drawer_models());
        assert_eq!(vx.v().get_drawer_language(), "Norwegian");
        // Down to NB-Whisper Small, which the test's store has.
        for _ in 0..20 {
            if vx.marked() == "nb-whisper-small" {
                break;
            }
            vx.key(Key::DownArrow);
        }
        assert_eq!(vx.marked(), "nb-whisper-small", "{s}");
        assert_eq!(vx.v().get_drawer_enter(), "Download");
        vx.key(Key::Return);
        vx.until("the download", || {
            voice_now().running.is_empty() && !voice_now().installed.is_empty()
        });
        assert_eq!(vx.pair(), pair("", ""), "{s}: it is not in use yet");
        assert_eq!(vx.v().get_drawer_enter(), "Use");
        assert!(vx.v().get_drawer_has_message());
        vx.key(Key::Return);
        assert_eq!(vx.pair(), pair("no", "nb-whisper-small"), "{s}");
        assert!(!vx.v().get_drawer_open(), "{s}: Use closes it");
        assert_eq!(vx.v().get_keys_to(), "", "{s}: the page has the keys");
        assert!(focus_box(&vx.f).is_some());
        assert!(vx.chips().contains(&("no".to_string(), true)));
    }
}

/// Escape clears the search, then closes; from the models it goes back to the languages, or closes when the drawer
/// opened on them.
#[test]
fn escape_goes_back_one_step_at_a_time() {
    let vx = voice(
        1.0,
        ["a", "b", "c"],
        &[("base", "no")],
        Some(("base", "no")),
    );
    vx.v().invoke_open_drawer("plus".into());
    vx.settle();
    vx.text("sv");
    assert_eq!(vx.marked(), "sv");
    vx.key(Key::Escape);
    assert_eq!(vx.v().get_drawer_query(), "", "the field is empty again");
    assert!(vx.v().get_drawer_open());
    vx.text("dansk");
    assert_eq!(vx.marked(), "da", "and still hears the keys");
    vx.key(Key::Return);
    assert!(vx.v().get_drawer_models());
    vx.key(Key::Escape);
    assert!(vx.v().get_drawer_open() && !vx.v().get_drawer_models());
    assert_eq!(vx.marked(), "da");
    vx.key(Key::Escape);
    assert!(!vx.v().get_drawer_open());
    // The dashed card under a language opens on that language's models.
    vx.v().invoke_chip_pressed("no".into());
    vx.v().invoke_open_drawer("add".into());
    vx.settle();
    assert!(vx.v().get_drawer_models());
    vx.key(Key::Escape);
    assert!(!vx.v().get_drawer_open());
    // An Escape no control took closes it as well.
    vx.v().invoke_open_drawer("add".into());
    assert!(vx.f.ctl.borrow_mut().escape());
    assert!(!vx.v().get_drawer_open());
}

/// The mouse: a language, Change, the X and a press beside the drawer.
#[test]
fn the_drawer_answers_the_mouse_and_a_press_beside_it_closes_it() {
    for s in SCALES {
        let vx = voice(s, ["a", "b", "c"], &[], None);
        let open = || {
            vx.v().invoke_open_drawer("setup".into());
            vx.settle();
            assert!(vx.v().get_drawer_open(), "{s}");
        };
        let click = |x: f32, y: f32| {
            vx.f.h.click(x, y);
            vx.settle();
        };
        open();
        // Inside, on nothing: it stays.
        click(530.0, 60.0);
        assert!(vx.v().get_drawer_open(), "{s}");
        // The second language, under Auto-detect and its line.
        click(700.0, 36.0 + 110.0 + 60.0 + 13.0 + 20.0);
        assert!(vx.v().get_drawer_models(), "{s}");
        assert_eq!(
            vx.v().get_drawer_language(),
            LANGUAGES[1].1,
            "{s}: the first language under Auto-detect"
        );
        // Change.
        click(1000.0 - 20.0 - 40.0, 36.0 + 64.0 + 23.0);
        assert!(!vx.v().get_drawer_models(), "{s}: Change");
        // The X.
        click(1000.0 - 20.0 - 8.0, 36.0 + 34.0);
        assert!(!vx.v().get_drawer_open(), "{s}: the X");
        open();
        click(300.0, 400.0);
        assert!(!vx.v().get_drawer_open(), "{s}: beside it");
        assert!(vx.v().get_shown(), "{s}: the page is still there");
    }
}

/// Tab stays in the drawer: the list, the Cancel of the marked model while it is on its way, Change and the X.
#[test]
fn tab_stays_in_the_drawer_and_reaches_cancel() {
    let vx = voice(1.0, ["stall", "b", "c"], &[], None);
    vx.v().invoke_open_drawer("setup".into());
    vx.v().invoke_drawer_pressed("en".into());
    vx.v().invoke_drawer_pressed("base".into());
    vx.settle();
    assert_eq!(voice_now().running.len(), 1);
    assert_eq!(vx.marked(), "base");
    vx.key(Key::Tab);
    vx.text(" ");
    vx.until("the cancelled end", || voice_now().running.is_empty());
    assert!(vx.v().get_drawer_open());
    // Now the list, Change, the X, and the list again.
    vx.key(Key::Tab);
    vx.key(Key::Return);
    assert!(!vx.v().get_drawer_models(), "Change");
    vx.key(Key::Tab);
    vx.key(Key::Return);
    assert!(!vx.v().get_drawer_open(), "the X");
}

/// Parakeet asks its one line over the drawer; the keys come back to the drawer after the answer.
#[test]
fn the_question_over_the_drawer_gives_the_keys_back() {
    let vx = voice(1.0, ["a", "b", "c"], &[], None);
    vx.v().invoke_open_drawer("setup".into());
    vx.v().invoke_drawer_pressed("auto".into());
    vx.v().invoke_drawer_pressed("parakeet-v3".into());
    vx.settle();
    assert!(vx.f.b().get_dict_ask_open());
    vx.key(Key::Escape);
    assert!(!vx.f.b().get_dict_ask_open());
    assert!(
        vx.v().get_drawer_open(),
        "Escape answered the question only"
    );
    assert!(voice_now().running.is_empty());
    assert_eq!(vx.marked(), "parakeet-v3");
    vx.key(Key::Return);
    assert!(
        vx.f.b().get_dict_ask_open(),
        "the drawer has the keys again"
    );
    vx.key(Key::Return);
    vx.until("the download", || {
        voice_now().installed.contains("parakeet-v3") && voice_now().running.is_empty()
    });
    assert_eq!(vx.v().get_drawer_enter(), "Use");
}

/// Typing draws only the drawer: the page is not built again for a letter.
#[test]
fn a_letter_in_the_search_builds_no_page() {
    let vx = voice(1.0, ["a", "b", "c"], &[], None);
    vx.v().invoke_open_drawer("setup".into());
    vx.settle();
    let before = vx.f.ctl.borrow().rebuilds;
    vx.text("zzz");
    assert_eq!(vx.f.ctl.borrow().rebuilds, before);
    assert_eq!(
        vx.v().get_drawer_langs().row_count(),
        1,
        "Auto-detect stays"
    );
    assert!(vx.v().get_drawer_none().contains("zzz"));
}

/// In a narrow pane the line under the title takes two lines and the chips go down with it.
/// 760 px is the tight case: the rail is still wide there, and folds in a smaller window.
#[test]
fn the_chips_make_room_for_a_second_line() {
    let grid = |w: u32| {
        let f = fx_sized(1.0, w, 640);
        f.page("dictation");
        f.b().invoke_row_button(ROW.into(), "open".into());
        f.pump();
        f.h.advance(0);
        f.h.render();
        f.h.advance(0);
        let v = f.h.comp.global::<VoiceBridge>();
        v.set_empty(true);
        v.set_has_status(true);
        let long = "In use: NB-Whisper Large for Norwegian. This also sets your spoken language.";
        v.set_status(slint::StyledText::from_plain_text(long));
        f.h.advance(0);
        f.h.render();
        f.h.advance(0);
        v.get_page_h()
    };
    let (wide, narrow) = (grid(1000), grid(760));
    assert!(narrow > wide + 10.0, "{narrow} against {wide}");
}

/// A window over the drawer (the history search, the folder window) gives the keys back to it as it closes.
#[test]
fn a_window_that_closes_over_the_drawer_gives_it_the_keys() {
    let vx = voice(1.0, ["a", "b", "c"], &[], None);
    vx.v().invoke_open_drawer("setup".into());
    vx.settle();
    vx.f.h.comp.set_rfolder_open(true);
    vx.settle();
    vx.f.h.comp.invoke_focus_terminal();
    vx.f.h.comp.set_rfolder_open(false);
    vx.settle();
    vx.f.h.comp.invoke_focus_terminal();
    vx.text("zzz");
    assert!(vx.v().get_drawer_none().contains("zzz"));
    vx.key(Key::Escape);
}
