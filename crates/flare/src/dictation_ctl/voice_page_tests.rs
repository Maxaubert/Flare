//! What the Voice models page writes: the voices, the language and the model, for people who come from the older page
//! and for every way a download can end.

use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use flare_dictation::voice::{ALL, row_line};
use flare_settings::kv::PrefStore;

use super::super::fixture::{fake_store, install_store, pump_until};
use super::super::{page_ask_answer, page_snap, prefs, register_page, run_view};
use super::*;

const MODEL: &str = "flare.dictation.model";
const LANGUAGE: &str = "flare.dictation.language";

struct Page {
    prefs: PrefStore,
    calls: Arc<AtomicUsize>,
    _dir: tempfile::TempDir,
}

/// The page over a store whose first three downloads come from `urls`, with these preferences.
fn page(urls: [&str; 3], stored: &[(&str, &str)]) -> Page {
    crate::ui_harness::ensure_platform();
    let (store, dir, calls) = fake_store(urls);
    install_store(store);
    let prefs = PrefStore::memory();
    for (k, v) in stored {
        prefs.set(k, v);
    }
    register_page(prefs.clone(), Rc::new(|| {}), Rc::new(|_| {}));
    Page {
        prefs,
        calls,
        _dir: dir,
    }
}

impl Page {
    fn get(&self, k: &str) -> String {
        self.prefs.get(k).unwrap_or_default()
    }

    /// The language and the model as stored.
    fn pair(&self) -> (String, String) {
        (self.get(LANGUAGE), self.get(MODEL))
    }

    /// Downloads a model for `lang` and waits for its end; nothing of the engine's pair may move.
    fn have(&self, id: &str, lang: &str) {
        let before = self.pair();
        start(id, lang);
        pump_until("the download", || run_view(id, 5).0.is_none());
        assert!(voice_now().installed.contains(id), "{id} is here");
        assert_eq!(self.pair(), before, "a download changes no setting");
    }
}

fn in_use() -> Option<(&'static str, &'static str)> {
    voice_now().in_use().map(|(m, l)| (m.id, l))
}

// ---- people who come from the older page ----

#[test]
fn a_language_and_a_whisper_model_are_kept_and_nothing_is_written() {
    let p = page(["a", "b", "c"], &[(LANGUAGE, "no")]);
    p.have("base", "no");
    p.prefs.set(VOICES_KEY, "");
    p.prefs.set(MODEL, "base");
    assert_eq!(in_use(), Some(("base", "no")));
    assert_eq!(voice_now().chips(), ["no"]);
    assert_eq!(p.get(VOICES_KEY), "", "reading writes nothing");
}

#[test]
fn auto_detect_and_a_whisper_model_are_kept() {
    let p = page(["a", "b", "c"], &[]);
    p.have("small", AUTO);
    p.prefs.set(MODEL, "small");
    assert_eq!(in_use(), Some(("small", AUTO)));
    assert_eq!(voice_now().chips(), [AUTO]);
}

#[test]
fn parakeet_is_kept_under_auto_detect_with_the_picked_language_untouched() {
    let p = page(["a", "b", "c"], &[(LANGUAGE, "no")]);
    p.have("parakeet-v3", AUTO);
    p.have("base", "no");
    p.prefs.set(MODEL, "parakeet-v3");
    assert_eq!(in_use(), Some(("parakeet-v3", AUTO)));
    // Used again, for whatever language: it is Auto-detect's, and the language is still the picked one.
    voice_use("parakeet-v3", "no");
    assert_eq!(p.pair(), ("no".into(), "parakeet-v3".into()));
}

#[test]
fn a_language_and_no_model_needs_a_model_and_the_drawer_starts_on_it() {
    let _p = page(["a", "b", "c"], &[(LANGUAGE, "sv")]);
    assert_eq!(in_use(), None);
    assert_eq!(
        row_line(&voice_now()),
        ("Dictation needs a voice model.".to_string(), true)
    );
    assert_eq!(voice_drawer(None).hi, "sv");
}

#[test]
fn a_model_is_in_use_and_can_be_changed_while_dictation_is_off() {
    let p = page(["a", "b", "c"], &[(prefs::KEYS[0], "0"), (MODEL, "base")]);
    p.have("base", AUTO);
    assert_eq!(in_use(), Some(("base", AUTO)));
    p.have("nb-whisper-small", "no");
    assert!(voice_press("nb-whisper-small", "use", ALL));
    assert_eq!(p.pair(), ("no".into(), "nb-whisper-small".into()));
    assert_eq!(p.get(prefs::KEYS[0]), "0", "dictation stays off");
}

// ---- use ----

#[test]
fn use_sets_the_language_of_the_chip_and_all_keeps_the_one_it_was_got_for() {
    let p = page(["a", "b", "c"], &[]);
    p.have("base", "no");
    p.have("kb-whisper-small", "sv");
    assert!(voice_press("base", "use", ALL));
    assert_eq!(p.pair(), ("no".into(), "base".into()));
    assert!(voice_press("base", "use", AUTO));
    assert_eq!(p.pair(), (AUTO.into(), "base".into()));
    assert!(voice_press("base", "use", "sv"));
    assert_eq!(p.pair(), ("sv".into(), "base".into()));
    // Made for one language: always that one.
    assert!(voice_press("kb-whisper-small", "use", ALL));
    assert_eq!(p.pair(), ("sv".into(), "kb-whisper-small".into()));
    assert_eq!(voice_now().chips(), ["no", "sv", AUTO]);
}

/// The controller reads its preferences when the model or the language changes. Every pair it could read is a pair
/// somebody chose: the language is there before the model that needs it.
#[test]
fn the_model_is_written_last() {
    let p = page(["a", "b", "c"], &[(LANGUAGE, "sv")]);
    p.have("base", "sv");
    p.have("nb-whisper-small", "no");
    voice_use("base", "sv");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let _sub = {
        let (seen, prefs) = (Arc::clone(&seen), p.prefs.clone());
        p.prefs.on_change(MODEL, move || {
            seen.lock()
                .unwrap()
                .push(prefs.get(LANGUAGE).unwrap_or_default());
        })
    };
    voice_use("nb-whisper-small", "no");
    assert_eq!(*seen.lock().unwrap(), ["no"]);
    assert_eq!(p.pair(), ("no".into(), "nb-whisper-small".into()));
}

#[test]
fn a_model_that_is_not_here_is_never_put_in_use() {
    let p = page(["stall", "b", "c"], &[]);
    voice_use("base", "no");
    voice_download("base", "no");
    voice_use("base", "no");
    assert_eq!(p.pair(), (String::new(), String::new()));
    page_store().unwrap().cancel("base");
    pump_until("the end", || run_view("base", 5).0.is_none());
}

/// The model that was picked once, is gone and is got again for another language waits for its own Use.
#[test]
fn a_gone_model_got_for_another_language_does_not_come_back_by_itself() {
    let p = page(["a", "b", "c"], &[(LANGUAGE, "sv"), (MODEL, "base")]);
    voice_download("base", "no");
    pump_until("the download", || run_view("base", 5).0.is_none());
    assert_eq!(in_use(), None);
    voice_use("base", "no");
    assert_eq!(p.pair(), ("no".into(), "base".into()));
    // For the same language it is the one that was picked, so it is in use again.
    let p = page(["a", "b", "c"], &[(LANGUAGE, "sv"), (MODEL, "base")]);
    p.have("base", "sv");
    assert_eq!(in_use(), Some(("base", "sv")));
}

// ---- how a download ends ----

#[test]
fn a_cancelled_download_takes_its_language_away_again() {
    let p = page(["stall", "b", "c"], &[]);
    voice_download("base", "no");
    assert_eq!(voice_now().chips(), ["no"], "its chip is there at once");
    assert!(voice_press("base", "cancel", "no"));
    pump_until("the end", || run_view("base", 5).0.is_none());
    assert!(voice_now().chips().is_empty());
    assert!(voice_now().failed.is_empty(), "a cancel is no failure");
    assert_eq!(p.pair(), (String::new(), String::new()));
}

#[test]
fn a_failed_download_keeps_its_card_until_retry_or_dismiss() {
    let p = page(["fail", "b", "c"], &[]);
    voice_download("base", "no");
    pump_until("the failure", || run_view("base", 5).1.is_some());
    assert_eq!(voice_now().failed["base"], "The download failed.");
    assert_eq!(voice_now().chips(), ["no"]);
    let calls = p.calls.load(Ordering::SeqCst);
    assert!(voice_press("base", "download", "no"), "Retry");
    assert!(voice_now().failed.is_empty(), "the old failure is gone");
    // Dismiss does nothing to a download under way.
    assert!(voice_press("base", "dismiss", "no"));
    pump_until("the second failure", || run_view("base", 5).1.is_some());
    assert_eq!(p.calls.load(Ordering::SeqCst), calls + 1);
    assert!(voice_press("base", "dismiss", "no"));
    assert!(voice_now().failed.is_empty());
    assert!(voice_now().chips().is_empty());
}

#[test]
fn parakeet_asks_once_and_yes_gets_it_for_auto_detect() {
    let _p = page(["a", "b", "c"], &[]);
    voice_download("parakeet-v3", AUTO);
    assert_eq!(page_snap().ask.as_deref(), Some("parakeet-v3"));
    assert!(voice_now().chips().is_empty(), "nothing is added yet");
    assert!(page_ask_answer(true));
    pump_until("the download", || run_view("parakeet-v3", 5).0.is_none());
    assert_eq!(voice_now().chips(), [AUTO]);
    assert!(voice_now().installed.contains("parakeet-v3"));
}

// ---- uninstall and a language's Remove ----

#[test]
fn an_uninstalled_model_takes_its_language_when_no_other_model_has_it() {
    let p = page(["a", "b", "c"], &[]);
    p.have("base", AUTO);
    voice_use("base", AUTO);
    p.have("kb-whisper-small", "sv");
    assert!(voice_press("kb-whisper-small", "uninstall", ALL));
    pump_until("the removal", || {
        voice_now().removing.is_empty() && !voice_now().installed.contains("kb-whisper-small")
    });
    // Base knows Swedish too, so the chip stays until its own Remove.
    assert_eq!(voice_now().chips(), [AUTO, "sv"]);
    assert!(voice_remove_language("sv"));
    assert_eq!(voice_now().chips(), [AUTO]);
    // The one in use stays.
    assert!(voice_remove_language(AUTO));
    assert_eq!(voice_now().chips(), [AUTO]);
}

/// An Uninstall that failed says so on its card. Using that model ends the line: a card in use has no button for it.
#[test]
fn use_clears_the_line_of_an_uninstall_that_failed() {
    let p = page(["a", "b", "c"], &[]);
    p.have("base", "no");
    super::super::finish_remove("base", Err(Failure::Disk));
    assert_eq!(voice_now().failed["base"], REMOVE_FAILED);
    assert!(voice_press("base", "use", ALL));
    assert!(voice_now().failed.is_empty());
    assert_eq!(in_use(), Some(("base", "no")));
}

#[test]
fn an_unknown_model_or_verb_is_nobodys() {
    let _p = page(["a", "b", "c"], &[]);
    assert!(!voice_press("../x", "use", ALL));
    assert!(!voice_press("base", "sideways", ALL));
}
