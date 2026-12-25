//! Settings > Dictation > Your words, headless: the dialog that adds a word or changes one (its drawing, its keys, its
//! red line), the list worked with the keys alone, where the keys go after each action, and what closes the dialog.

use slint::Model;
use slint::platform::Key;

use super::settings_flows::{Fx, fx_at};
use super::settings_tab::{origin, stop, tab, to_rail_end, walk_forward};
use crate::ui_harness::{Harness, SCALES};
use crate::{WordDialogPreview, WordEditLook};

const ON: &str = "flare.dictation.enabled";
const WORDS: &str = "flare.dictation.words";
const ADD: &str = "dictation-words";
const TWO: &str = r#"[{"word":"GitHub","sounds":["git hub"]},{"word":"Kari","sounds":[]}]"#;

fn text_of(k: Key) -> String {
    char::from(k).to_string()
}

// ---- the dialog alone ----

fn look(editing: bool, word: &str, sounds: &str, error: &str) -> WordEditLook {
    WordEditLook {
        editing,
        word: word.into(),
        sounds: sounds.into(),
        error: error.into(),
    }
}

fn dialog(scale: f32) -> Harness<WordDialogPreview> {
    let h = Harness::new(scale, 900, 600, || WordDialogPreview::new().unwrap());
    h.activate();
    h.comp.set_look(look(false, "", "", ""));
    h.comp.set_open(true);
    h.advance(16);
    h
}

/// A 380 px box in the middle with the keys in Word; the red line makes it one line higher; a text wider than its field
/// stays inside it.
#[test]
fn the_dialog_draws_its_box_its_line_and_a_long_word_inside_its_field() {
    for s in SCALES {
        let h = dialog(s);
        let k = |v: f32| (v * s).round() as u32;
        let boxed = || {
            let c = &h.comp;
            (c.get_box_x(), c.get_box_y(), c.get_box_w(), c.get_box_h())
        };
        let (bx, by, bw, bh) = boxed();
        assert!((bw - 380.0).abs() < 0.5, "{s}: 380 px wide ({bw})");
        assert!((bx + bw / 2.0 - 450.0).abs() < 1.0, "{s}: centred ({bx})");
        assert!((by + bh / 2.0 - 300.0).abs() < 1.0, "{s}: centred ({by})");
        assert_eq!(h.comp.get_keys_at(), 1, "{s}: Word has the keys");
        let red = |f: &crate::ui_harness::Frame, (x, y, w, h): (f32, f32, f32, f32)| {
            f.count_where(k(x), k(y), k(x + w), k(y + h), |p| {
                p[0] > 140 && p[1] < 90 && p[2] < 100
            })
        };
        let plain = red(&h.render(), boxed());
        let line = "This word is already in the list.";
        h.comp.set_look(look(false, "", "", line));
        h.advance(16);
        let with_line = red(&h.render(), boxed());
        let grown = h.comp.get_box_h() - bh;
        assert!(grown > 12.0 && grown < 40.0, "{s}: one line ({grown})");
        assert!(with_line > plain + 4, "{s}: the red dot draws");

        let long = "W".repeat(60);
        h.comp.set_look(look(true, &long, &long, ""));
        h.advance(16);
        h.render();
        let f = h.render();
        let (bx, _, bw, _) = boxed();
        let (wx, ww) = (h.comp.get_word_x(), h.comp.get_word_w());
        for (y, what) in [
            (h.comp.get_word_y(), "Word"),
            (h.comp.get_sounds_y(), "Sounds like"),
        ] {
            let inked = |from: f32, to: f32| {
                let ground = f.px(k(from), k(y + 6.0));
                f.count_where(k(from), k(y + 6.0), k(to), k(y + 26.0), |p| {
                    (0..3).any(|c| p[c].abs_diff(ground[c]) > 24)
                })
            };
            assert_eq!(inked(bx + 3.0, wx - 2.0), 0, "{s}: {what}, left of it");
            assert_eq!(
                inked(wx + ww + 2.0, bx + bw - 3.0),
                0,
                "{s}: {what}, right of it"
            );
            assert!(inked(wx + 12.0, wx + ww - 12.0) > 20, "{s}: {what} draws");
        }
    }
}

/// Tab goes round the fields and the buttons and stays in the dialog. Enter in a field saves; Enter or Space presses the
/// button with the keys; Escape cancels from anywhere. After a refused press of the button the keys go to Word.
#[test]
fn the_dialogs_keys_stay_in_it_and_save_or_cancel() {
    let h = dialog(1.0);
    let c = &h.comp;
    let press = |text: &str| {
        h.key_text(text);
        h.advance(16);
    };
    let (tab, enter, escape) = (
        text_of(Key::Tab),
        text_of(Key::Return),
        text_of(Key::Escape),
    );
    press("Git");
    assert_eq!(c.get_word_typed().as_str(), "Git");
    press(&enter);
    assert_eq!((c.get_saves(), c.get_cancels()), (1, 0), "Enter in Word");
    let mut seen = Vec::new();
    for _ in 0..4 {
        press(&tab);
        seen.push(c.get_keys_at());
    }
    assert_eq!(seen, [2, 3, 4, 1], "Tab");
    seen.clear();
    for _ in 0..4 {
        h.key_with(true, false, &tab);
        h.advance(16);
        seen.push(c.get_keys_at());
    }
    assert_eq!(seen, [4, 3, 2, 1], "Shift+Tab");
    press(&tab);
    press("git");
    assert_eq!(c.get_sounds_typed().as_str(), "git");
    press(&enter);
    assert_eq!((c.get_saves(), c.get_cancels()), (2, 0), "in Sounds like");
    press(&escape);
    assert_eq!(c.get_cancels(), 1, "Escape in a field");
    press(&tab);
    press(&enter);
    assert_eq!((c.get_saves(), c.get_cancels()), (2, 2), "Enter on Cancel");
    press(&tab);
    press(" ");
    assert_eq!((c.get_saves(), c.get_cancels()), (3, 2), "Space on Add");
    press(&escape);
    assert_eq!(c.get_cancels(), 3, "Escape on a button");
    assert_eq!(c.get_keys_at(), 4);
    c.set_look(look(false, "", "", "Type a word."));
    h.advance(16);
    assert_eq!(c.get_keys_at(), 1, "the field says the line");
}

#[test]
fn the_dialogs_buttons_and_a_press_outside_answer_the_mouse() {
    for s in SCALES {
        let h = dialog(s);
        let c = &h.comp;
        let y = c.get_save_y() + 15.0;
        h.click(c.get_box_x() + 6.0, c.get_box_y() + 6.0);
        assert_eq!((c.get_saves(), c.get_cancels()), (0, 0), "{s}: the box");
        h.click(c.get_save_x() + c.get_save_w() / 2.0, y);
        assert_eq!((c.get_saves(), c.get_cancels()), (1, 0), "{s}: Add");
        h.click(c.get_cancel_x() + c.get_cancel_w() / 2.0, y);
        assert_eq!((c.get_saves(), c.get_cancels()), (1, 1), "{s}: Cancel");
        h.click(20.0, 20.0);
        assert_eq!((c.get_saves(), c.get_cancels()), (1, 2), "{s}: outside");
        assert_eq!(c.get_behind_clicks(), 0, "{s}: the scrim takes the press");
    }
}

// ---- the card and the dialog over the page ----

/// The Dictation page with dictation on and `words` in the list.
fn page(scale: f32, words: &str) -> Fx {
    let f = fx_at(scale);
    f.prefs.set(ON, "1");
    f.prefs.set(WORDS, words);
    f.page("dictation");
    f.quiet();
    // Drawn once, so its rows are made and hear what changes.
    f.h.render();
    f
}

fn settle(f: &Fx) {
    f.pump();
    for _ in 0..3 {
        f.h.advance(0);
    }
}

fn key(f: &Fx, k: Key) {
    f.h.key_text(&text_of(k));
    settle(f);
}

fn button(f: &Fx, row: &str, id: &str) {
    f.b().invoke_row_button(row.into(), id.into());
}

fn stored(f: &Fx) -> String {
    f.prefs.get(WORDS).unwrap_or_default()
}

fn word_rows(f: &Fx) -> Vec<String> {
    f.sections()
        .iter()
        .filter(|s| s.id == "words")
        .flat_map(|s| s.rows.iter().collect::<Vec<_>>())
        .map(|r| r.label.to_string())
        .collect()
}

/// Add, change and remove with the keys alone, at every scale. The keys go to the added word, back to the word whose
/// dialog was cancelled, and after Remove to the next word, else the one before, else the add row.
#[test]
fn a_word_is_added_changed_and_removed_with_the_keys_alone() {
    for s in SCALES {
        let f = page(s, TWO);
        let o = origin(&f);
        let at = || stop(&f, o).map(|p| p.row);
        to_rail_end(&f, o);
        for n in 0.. {
            assert!(n < 100, "{s}: Tab never reached the add row");
            tab(&f, false);
            if at().as_deref() == Some(ADD) {
                break;
            }
        }
        f.h.key_text(" ");
        settle(&f);
        assert!(f.b().get_word_edit_open(), "{s}: Space opens the dialog");
        assert!(!f.b().get_word_edit().editing);
        let before = f.ctl.borrow().rebuilds;
        f.h.key_text("Slint");
        key(&f, Key::Tab);
        f.h.key_text("splint, slimt");
        settle(&f);
        assert_eq!(f.b().get_word_edit().word.as_str(), "Slint");
        assert_eq!(f.ctl.borrow().rebuilds, before, "typing builds no page");
        assert_eq!(stored(&f), TWO, "{s}: and stores nothing");
        key(&f, Key::Return);
        assert!(!f.b().get_word_edit_open(), "{s}: saved and closed");
        assert_eq!(word_rows(&f), ["GitHub", "Kari", "Slint", "Add a word"]);
        assert!(stored(&f).contains(r#"{"word":"Slint","sounds":["splint","slimt"]}"#));
        let edit = stop(&f, o).expect("the keys are on the page");
        assert_eq!(edit.row, "dictation-word:slint", "{s}: the new word");

        // Its Edit has the keys: Enter opens the dialog with the caret after the word.
        let kept = stored(&f);
        key(&f, Key::Return);
        let look = f.b().get_word_edit();
        assert!(f.b().get_word_edit_open() && look.editing, "{s}");
        assert_eq!(
            (look.word.as_str(), look.sounds.as_str()),
            ("Slint", "splint, slimt")
        );
        f.h.key_text("s");
        settle(&f);
        assert_eq!(f.b().get_word_edit().word.as_str(), "Slints", "{s}");
        key(&f, Key::Escape);
        assert!(!f.b().get_word_edit_open(), "{s}: Escape closes it");
        assert_eq!(stored(&f), kept, "{s}: and changes nothing");
        assert_eq!(stop(&f, o), Some(edit), "{s}: back on its Edit");

        for (row, next) in [
            ("dictation-word:slint", "dictation-word:kari"),
            ("dictation-word:kari", "dictation-word:github"),
            ("dictation-word:github", ADD),
        ] {
            assert_eq!(at().as_deref(), Some(row), "{s}");
            tab(&f, false);
            f.h.key_text(" ");
            settle(&f);
            assert_eq!(at().as_deref(), Some(next), "{s}: after {row}");
        }
        assert_eq!(word_rows(&f), ["Add a word"]);
        assert_eq!(stored(&f), "[]");
    }
}

/// A word that cannot be saved keeps the dialog open with the reason; typing takes the reason away; a renamed word's new
/// row has the keys.
#[test]
fn a_refused_word_says_why_and_a_renamed_one_keeps_the_keys() {
    let f = page(1.0, TWO);
    let o = origin(&f);
    button(&f, "dictation-word:github", "edit");
    let type_word = |t: &str| {
        f.b()
            .invoke_row_text("dictation-words:word".into(), t.into());
    };
    type_word("kari");
    button(&f, ADD, "save");
    assert!(f.b().get_word_edit_open(), "it stays open");
    let look = f.b().get_word_edit();
    assert_eq!(look.error.as_str(), "This word is already in the list.");
    assert_eq!(look.word.as_str(), "kari", "what was typed is kept");
    type_word("GitLab");
    assert_eq!(f.b().get_word_edit().error.as_str(), "");
    button(&f, ADD, "save");
    assert!(!f.b().get_word_edit_open());
    f.h.render();
    settle(&f);
    assert_eq!(word_rows(&f), ["GitLab", "Kari", "Add a word"]);
    assert_eq!(
        stop(&f, o).map(|p| p.row).as_deref(),
        Some("dictation-word:gitlab")
    );
}

/// A Remove whose button did not have the keys (a press by mouse) moves them nowhere.
#[test]
fn a_remove_by_mouse_moves_no_keys() {
    let f = page(1.0, TWO);
    f.b().set_button_keys(false);
    button(&f, "dictation-word:github", "remove");
    assert_eq!(f.b().get_keys_back().as_str(), "");
    f.b().set_button_keys(true);
    button(&f, "dictation-word:kari", "remove");
    assert_eq!(f.b().get_keys_back().as_str(), ADD);
    settle(&f);
    assert_eq!(f.b().get_keys_back().as_str(), "", "the row took them");
}

/// Another page, a hidden Settings, a closed tab and an Escape no control took each close the dialog and change nothing.
#[test]
fn whatever_leaves_the_page_closes_the_dialog() {
    let f = page(1.0, TWO);
    type End = fn(&Fx);
    let ends: [(&str, End); 4] = [
        ("another page", |f| f.page("terminal")),
        ("hidden", |f| f.ctl.borrow_mut().hide()),
        ("tab closed", |f| f.ctl.borrow_mut().on_settings_tab(false)),
        ("Escape", |f| assert!(f.ctl.borrow_mut().escape())),
    ];
    for (what, end) in ends {
        f.ctl.borrow_mut().show();
        f.page("dictation");
        assert!(!f.b().get_word_edit_open(), "before {what}");
        button(&f, ADD, "tap");
        assert!(f.b().get_word_edit_open(), "before {what}");
        f.b()
            .invoke_row_text("dictation-words:word".into(), "Slint".into());
        end(&f);
        assert!(!f.b().get_word_edit_open(), "{what}");
        f.ctl.borrow_mut().show();
        f.page("dictation");
        assert!(!f.b().get_word_edit_open(), "{what}: it stays closed");
    }
    assert_eq!(stored(&f), TWO);
}

/// A word of 60 letters with long spellings leaves its two buttons where every other word has them.
#[test]
fn a_long_word_leaves_its_buttons_in_place() {
    for s in SCALES {
        let [long, one, two] = ["W", "V", "U"].map(|c| c.repeat(60));
        let words = format!(
            r#"[{{"word":"Kari","sounds":[]}},{{"word":"{long}","sounds":["{one}","{two}"]}}]"#
        );
        let f = page(s, &words);
        let o = origin(&f);
        let stops = walk_forward(&f, o);
        let xs = |row: String| -> Vec<i32> {
            stops.iter().filter(|p| p.row == row).map(|p| p.x).collect()
        };
        let short = xs("dictation-word:kari".to_string());
        assert_eq!(short.len(), 2, "{s}: Edit and Remove");
        assert_eq!(
            xs(format!("dictation-word:{}", long.to_lowercase())),
            short,
            "{s}"
        );
    }
}
