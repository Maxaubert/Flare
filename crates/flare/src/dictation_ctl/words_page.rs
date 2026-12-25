//! The "Your words" card of the Dictation page: the dialog that adds or changes a word, and what the card's buttons do.
//! The list is stored once, when a word is added, saved or removed: every write of a dictation key makes the
//! controller read its preferences again, so a keystroke stays in the form. The words are the person's: nothing here
//! tells them to the diagnostics.

use flare_dictation::words::{self, Word};
use flare_settings::page::dictation::{
    WORD_EDIT, WORD_PREFIX, WORD_REMOVE, WORDS_ROW, word_row_id,
};

use super::{PAGE, page_get, page_put};

/// Where the list is in `prefs::KEYS`.
const WORDS_KEY: usize = 10;

/// The word dialog while it is open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordForm {
    /// The row id of the word being changed; `None` adds one.
    pub id: Option<String>,
    pub word: String,
    /// The spellings, with commas between them.
    pub sounds: String,
    /// What is wrong with what was typed, said when Add or Save was pressed.
    pub error: Option<&'static str>,
}

/// The stored list as far as it is good: a damaged one is mended by the next write.
fn stored() -> Vec<Word> {
    words::read_words(page_get(WORDS_KEY).as_deref())
}

fn store(list: &[Word]) {
    page_put(WORDS_KEY, &words::write_words(list));
}

fn place(list: &[Word], id: &str) -> Option<usize> {
    list.iter().position(|w| word_row_id(&w.word) == id)
}

fn show(form: Option<WordForm>) {
    PAGE.with(|p| p.borrow_mut().word_form = form);
}

fn change(f: impl FnOnce(&mut WordForm)) -> bool {
    PAGE.with(|p| p.borrow_mut().word_form.as_mut().map(f).is_some())
}

/// Where the keys go once the page is drawn again.
fn keys_to(row: String) {
    PAGE.with(|p| p.borrow_mut().word_keys = Some(row));
}

/// A button of the card or of its dialog. `true` when the page must be built again.
pub(super) fn button(row: &str, button: &str) -> bool {
    match (row, button) {
        (WORDS_ROW, "tap") => open_add(),
        (WORDS_ROW, "cancel") => {
            // Back to the word that was being changed, or to the add row.
            if let Some(form) = PAGE.with(|p| p.borrow().word_form.clone()) {
                let list = stored();
                let id = form.id.filter(|id| place(&list, id).is_some());
                keys_to(id.unwrap_or_else(|| WORDS_ROW.to_string()));
            }
            cancel();
        }
        (WORDS_ROW, "save") => return save(),
        (id, WORD_EDIT) if id.starts_with(WORD_PREFIX) => return open_edit(id),
        (id, WORD_REMOVE) if id.starts_with(WORD_PREFIX) => return remove(id),
        _ => return false,
    }
    true
}

/// What is typed in the dialog's fields (`dictation-words:word` and `dictation-words:sounds`). `false` for another
/// row, or while no dialog is open. Typing takes the error line away.
pub(super) fn text(row: &str, text: &str) -> bool {
    match row.strip_prefix(WORDS_ROW) {
        Some(":word") => change(|f| {
            f.word = text.to_string();
            f.error = None;
        }),
        Some(":sounds") => change(|f| {
            f.sounds = text.to_string();
            f.error = None;
        }),
        _ => false,
    }
}

fn open_add() {
    show(Some(WordForm::default()));
}

fn open_edit(id: &str) -> bool {
    let list = stored();
    let Some(w) = place(&list, id).map(|i| &list[i]) else {
        return false;
    };
    show(Some(WordForm {
        id: Some(id.to_string()),
        word: w.word.clone(),
        sounds: w.sounds.join(", "),
        error: None,
    }));
    true
}

/// Closes the dialog and changes nothing.
pub(super) fn cancel() {
    show(None);
}

/// Add or Save: the word goes into the list and the dialog closes, or the dialog says what is wrong.
fn save() -> bool {
    let Some(form) = PAGE.with(|p| p.borrow().word_form.clone()) else {
        return false;
    };
    let mut list = stored();
    // A word that went away meanwhile is added again.
    let at = form.id.as_deref().and_then(|id| place(&list, id));
    match words::check(&list, at, &form.word, &form.sounds) {
        Ok(word) => {
            let id = word_row_id(&word.word);
            match at {
                Some(i) => list[i] = word,
                None => list.push(word),
            }
            store(&list);
            cancel();
            keys_to(id);
            true
        }
        Err(why) => change(|f| f.error = Some(why)),
    }
}

fn remove(id: &str) -> bool {
    let mut list = stored();
    let Some(i) = place(&list, id) else {
        return false;
    };
    list.remove(i);
    store(&list);
    // The word that took its place, else the last one, else the add row.
    let near = list.get(i).or(list.last());
    keys_to(near.map_or_else(|| WORDS_ROW.to_string(), |w| word_row_id(&w.word)));
    true
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flare_dictation::prefs::KEYS;
    use flare_settings::kv::{PrefStore, Subscription};

    use super::super::{
        PageUi, page_button, page_left, page_snap, page_take_keys, page_text, register_page,
    };
    use super::*;

    struct Page {
        prefs: PrefStore,
        writes: Arc<AtomicUsize>,
        _subs: Vec<Subscription>,
    }

    /// The page over a memory store that holds `raw` as the list; every later write of a dictation key is counted.
    fn page(raw: Option<&str>) -> Page {
        crate::ui_harness::ensure_platform();
        PAGE.with(|p| *p.borrow_mut() = PageUi::default());
        let prefs = PrefStore::memory();
        if let Some(raw) = raw {
            prefs.set(KEYS[WORDS_KEY], raw);
        }
        register_page(prefs.clone(), Rc::new(|| {}), Rc::new(|_| {}));
        let writes = Arc::new(AtomicUsize::new(0));
        let subs = KEYS
            .iter()
            .map(|k| {
                let n = Arc::clone(&writes);
                prefs.on_change(k, move || {
                    n.fetch_add(1, Ordering::SeqCst);
                })
            })
            .collect();
        Page {
            prefs,
            writes,
            _subs: subs,
        }
    }

    impl Page {
        fn raw(&self) -> Option<String> {
            self.prefs.get(KEYS[WORDS_KEY])
        }

        /// The stored list as `word=spelling|spelling`.
        fn list(&self) -> Vec<String> {
            words::read_words(self.raw().as_deref())
                .iter()
                .map(|w| format!("{}={}", w.word, w.sounds.join("|")))
                .collect()
        }

        fn writes(&self) -> usize {
            self.writes.load(Ordering::SeqCst)
        }
    }

    fn press(button: &str) -> bool {
        page_button("dictation-words", button)
    }

    fn type_in(word: &str, sounds: &str) {
        assert!(page_text("dictation-words:word", word));
        assert!(page_text("dictation-words:sounds", sounds));
    }

    fn form() -> Option<WordForm> {
        page_snap().word_form
    }

    fn error() -> Option<&'static str> {
        form().expect("the dialog is open").error
    }

    const TWO: &str =
        r#"[{"word":"GitHub","sounds":["git hub","git hob"]},{"word":"Kari","sounds":[]}]"#;

    #[test]
    fn the_key_is_the_word_lists() {
        assert_eq!(KEYS[WORDS_KEY], "flare.dictation.words");
    }

    #[test]
    fn a_word_is_added_at_the_end_with_one_write_and_none_while_typing() {
        let p = page(Some(TWO));
        assert!(press("tap"));
        assert_eq!(form(), Some(WordForm::default()));
        for n in 1..=5 {
            type_in(&"Slint"[..n], "s");
        }
        type_in("  Slint ", "splint, slint, , Splint");
        assert_eq!(p.writes(), 0, "a keystroke stores nothing");
        assert!(press("save"));
        assert_eq!(form(), None, "the dialog closed");
        assert_eq!(
            p.list(),
            ["GitHub=git hub|git hob", "Kari=", "Slint=splint|slint"]
        );
        assert_eq!(p.writes(), 1, "one write a save");
    }

    #[test]
    fn a_word_is_changed_in_its_place() {
        let p = page(Some(TWO));
        assert!(page_button("dictation-word:github", "edit"));
        assert_eq!(
            form(),
            Some(WordForm {
                id: Some("dictation-word:github".into()),
                word: "GitHub".into(),
                sounds: "git hub, git hob".into(),
                error: None,
            })
        );
        // Its own word and spellings are no clash.
        type_in("GitHub", "git hub");
        assert!(press("save"));
        assert_eq!(p.list(), ["GitHub=git hub", "Kari="]);
        // Another name, and another way to write the same one.
        assert!(page_button("dictation-word:github", "edit"));
        type_in("GITHUB", "");
        assert!(press("save"));
        assert_eq!(p.list(), ["GITHUB=", "Kari="]);
        assert!(page_button("dictation-word:github", "edit"));
        type_in("GitLab", "");
        assert!(press("save"));
        assert_eq!(p.list(), ["GitLab=", "Kari="]);
        assert_eq!(p.writes(), 3);
        assert!(!page_button("dictation-word:github", "edit"), "it is gone");
        assert_eq!(form(), None);
    }

    #[test]
    fn what_cannot_be_saved_says_why_and_stays_open() {
        let p = page(Some(TWO));
        let long = "a".repeat(words::MAX_WORD_CHARS + 1);
        for (word, sounds, why) in [
            ("", "", "Type a word."),
            (" . ", "", "Type a word."),
            ("KARI", "", "This word is already in the list."),
            ("Slint", "Git Hub", "Another word has this spelling."),
            ("Slint", "kari", "Another word has this spelling."),
            ("Git hob", "", "Another word has this spelling."),
            (long.as_str(), "", "This is too long."),
            ("Slint", long.as_str(), "This is too long."),
            ("Slint", "a,b,c,d,e,f,g,h,i", "Use at most 8 spellings."),
        ] {
            assert!(press("tap"));
            type_in(word, sounds);
            assert!(press("save"), "the page draws the line");
            assert_eq!(error(), Some(why), "{word} / {sounds}");
            let kept = form().unwrap();
            assert_eq!((kept.word.as_str(), kept.sounds.as_str()), (word, sounds));
            assert!(page_text("dictation-words:word", "S"));
            assert_eq!(error(), None, "typing takes the line away");
        }
        // Renamed to a word that is in the list.
        assert!(page_button("dictation-word:github", "edit"));
        type_in("kari", "");
        assert!(press("save"));
        assert_eq!(error(), Some("This word is already in the list."));
        assert_eq!(p.writes(), 0);
        assert_eq!(p.raw().as_deref(), Some(TWO));
    }

    #[test]
    fn a_word_is_removed_at_once() {
        let p = page(Some(TWO));
        assert!(page_button("dictation-word:github", "remove"));
        assert_eq!(p.list(), ["Kari="]);
        assert!(!page_button("dictation-word:github", "remove"));
        assert_eq!(p.writes(), 1, "a word that is not there stores nothing");
        assert!(page_button("dictation-word:kari", "remove"));
        assert_eq!(p.raw().as_deref(), Some("[]"));
    }

    /// After Add or Save the keys go to that word, after Cancel to the row the dialog came from, and after Remove to the
    /// next word, else the one before, else the add row. Leaving the page moves no keys.
    #[test]
    fn the_keys_go_to_the_row_that_is_left() {
        let _p = page(Some(TWO));
        let go = |row: &str, button: &str| {
            assert!(page_button(row, button), "{row} {button}");
            page_take_keys()
        };
        let row = |id: &str| Some(id.to_string());
        assert_eq!(go("dictation-words", "tap"), None);
        assert_eq!(go("dictation-words", "cancel"), row("dictation-words"));
        assert_eq!(page_take_keys(), None, "taken once");
        go("dictation-word:kari", "edit");
        assert_eq!(go("dictation-words", "cancel"), row("dictation-word:kari"));
        go("dictation-words", "tap");
        assert_eq!(go("dictation-words", "save"), None, "not saved: no move");
        type_in("  \u{c5}se ", "");
        let ase = row("dictation-word:\u{e5}se");
        assert_eq!(go("dictation-words", "save"), ase, "the word as stored");
        go("dictation-word:kari", "edit");
        type_in("Karin", "");
        assert_eq!(go("dictation-words", "save"), row("dictation-word:karin"));
        go("dictation-word:karin", "edit");
        page_left();
        assert_eq!(page_take_keys(), None);
        // GitHub, Karin, \u{c5}se.
        assert_eq!(go("dictation-word:karin", "remove"), ase, "the next");
        assert_eq!(
            go("dictation-word:\u{e5}se", "remove"),
            row("dictation-word:github"),
            "the one before"
        );
        assert_eq!(
            go("dictation-word:github", "remove"),
            row("dictation-words")
        );
    }

    #[test]
    fn a_full_list_takes_a_change_but_no_new_word() {
        let full: Vec<Word> = (0..words::MAX_WORDS)
            .map(|n| Word {
                word: format!("Name{n}"),
                sounds: Vec::new(),
            })
            .collect();
        let p = page(Some(&words::write_words(&full)));
        assert!(press("tap"));
        type_in("Slint", "");
        assert!(press("save"));
        assert_eq!(error(), Some("The list is full."));
        assert_eq!(p.writes(), 0);
        assert!(page_button("dictation-word:name7", "edit"));
        type_in("Slint", "");
        assert!(press("save"));
        let list = p.list();
        assert_eq!((list.len(), list[7].as_str()), (words::MAX_WORDS, "Slint="));
    }

    #[test]
    fn cancel_and_leaving_the_page_change_nothing() {
        let p = page(Some(TWO));
        let ends: [fn(); 2] = [|| assert!(press("cancel")), page_left];
        for end in ends {
            assert!(press("tap"));
            type_in("Slint", "splint");
            end();
            assert_eq!(form(), None);
            assert!(page_button("dictation-word:kari", "edit"));
            type_in("Slint", "splint");
            end();
            assert_eq!(form(), None);
        }
        assert_eq!(p.writes(), 0);
        assert_eq!(p.raw().as_deref(), Some(TWO));
        // With no dialog open there is nothing to save and nothing to type in.
        assert!(!press("save"));
        assert!(!page_text("dictation-words:word", "x"));
        assert!(!page_text("dictation-mic", "x"));
        assert!(!page_button("dictation-word:kari", "sideways"));
    }

    #[test]
    fn a_damaged_list_shows_what_is_good_and_the_next_save_mends_it() {
        let p = page(Some(
            r#"[5,{"word":"GitHub","sounds":["git hub",7]},{"word":9},{"sounds":["x"]}]"#,
        ));
        assert!(page_button("dictation-word:github", "edit"));
        assert!(press("cancel"));
        assert!(press("tap"));
        type_in("Kari", "");
        assert!(press("save"));
        assert_eq!(
            p.raw().as_deref(),
            Some(r#"[{"word":"GitHub","sounds":["git hub"]},{"word":"Kari","sounds":[]}]"#)
        );
        let p = page(Some("not a list"));
        assert!(press("tap"));
        type_in("Kari", "");
        assert!(press("save"));
        assert_eq!(p.raw().as_deref(), Some(r#"[{"word":"Kari","sounds":[]}]"#));
    }

    /// The words are the person's: the code that handles them has no way to a crumb or a log.
    #[test]
    fn no_word_reaches_the_diagnostics() {
        let code = include_str!("words_page.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        for banned in ["crumb", "diag_ctl", "log::", "println!", "dbg!"] {
            assert!(!code.contains(banned), "words_page.rs uses {banned}");
        }
    }
}
