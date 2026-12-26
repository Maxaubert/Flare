//! What the Voice models page reads and does (Settings > Dictation): what is true now for `flare_dictation::voice`, and
//! Use, Download, Cancel, Uninstall, Dismiss and a language's Remove. Only Use puts a model in use, and only while its
//! file is here. The language and the model are written in one turn of the UI thread, and the controller reads its
//! preferences in a later one, so it never sees one without the other. A dictation under way keeps going: what it
//! heard so far is written, and the next pass is the new model's.

use flare_dictation::catalog;
use flare_dictation::store::Failure;
use flare_dictation::voice::{ALL, AUTO, Drawer, Now, VOICES_KEY, Voices};

use super::{
    PAGE, REMOVE_FAILED, active_model, download_item, installed_for_page, page_get, page_put,
    page_store, remove_item, runs, scene_installed, store, view,
};

/// Where the language and the model are in `prefs::KEYS`.
const LANGUAGE_KEY: usize = 4;
const MODEL_KEY: usize = 7;

fn voices_raw() -> Option<String> {
    PAGE.with(|p| p.borrow().prefs.clone())
        .and_then(|p| p.get(VOICES_KEY))
}

fn put_voices(v: &Voices) {
    if let Some(p) = PAGE.with(|p| p.borrow().prefs.clone()) {
        let text = v.text();
        if p.get(VOICES_KEY).as_deref() != Some(text.as_str()) {
            p.set(VOICES_KEY, &text);
        }
    }
}

/// What is true now, from the page's own preferences.
pub fn voice_now() -> Now {
    voice_now_from(&|k| {
        PAGE.with(|p| p.borrow().prefs.clone())
            .and_then(|p| p.get(k))
    })
}

/// What is true now: the preferences `kv` gives, the store's files and the downloads under way.
pub fn voice_now_from(kv: &dyn Fn(&str) -> Option<String>) -> Now {
    let store = store();
    let model = kv(super::prefs::KEYS[MODEL_KEY]).unwrap_or_default();
    let here = |id: &str| {
        // sync-ok: a file check per model, answered from the store's 30 s memo while the page is open
        scene_installed(id)
            || installed_for_page(id, || {
                store.as_ref().is_some_and(|s| s.model_path(id).is_some())
            })
    };
    let mut now = Now {
        language: kv(super::prefs::KEYS[LANGUAGE_KEY]).unwrap_or_default(),
        voices: Voices::read(kv(VOICES_KEY).as_deref()),
        // sync-ok: the pack's marker file
        gpu: flare_dictation::gpu::gpu_ready(
            scene_installed(catalog::GPU_PACK.id)
                || installed_for_page(catalog::GPU_PACK.id, || {
                    store.as_ref().is_some_and(|s| s.gpu_engine_dir().is_some())
                }),
        ),
        ..Now::default()
    };
    for m in catalog::visible_models() {
        if here(m.id) {
            now.installed.insert(m.id.to_string());
        }
    }
    // A test's model is not on the list, and it can be the one in use.
    if catalog::model(&model).is_some() && !now.installed.contains(&model) && here(&model) {
        now.installed.insert(model.clone());
    }
    now.model = model;
    for (id, r) in runs().iter() {
        if catalog::model(id).is_none() {
            continue;
        }
        if r.active {
            now.running.insert(id.clone(), r.done);
        }
        if r.removing {
            now.removing.insert(id.clone());
        }
        match r.failure {
            None | Some(Failure::Cancelled) => {}
            Some(_) if r.remove_failed => {
                now.failed.insert(id.clone(), REMOVE_FAILED);
            }
            Some(f) => {
                now.failed.insert(id.clone(), f.text());
            }
        }
    }
    now
}

/// A verb of a model's card while `chip` is chosen. `true` when the page must be drawn again.
pub fn voice_press(id: &str, verb: &str, chip: &str) -> bool {
    let now = voice_now();
    let Some(lang) = now.language_of_use(id, chip) else {
        return false;
    };
    match verb {
        "use" => voice_use(id, lang),
        "download" => voice_download(id, lang),
        "cancel" => {
            if let Some(s) = page_store() {
                s.cancel(id);
            }
        }
        "uninstall" => {
            // The model in use stays: another one is used first.
            if now.in_use().is_none_or(|(m, _)| m.id != id) {
                remove_item(id);
            }
        }
        "dismiss" => {
            let failed = runs()
                .get(id)
                .is_some_and(|r| !r.active && !r.removing && r.failure.is_some());
            if failed {
                runs().remove(id);
                if !now.installed.contains(id) {
                    forget_voice(id);
                }
            }
        }
        _ => return false,
    }
    true
}

/// Puts a model in use for a language. Nothing for one that is not here, or is being removed.
pub fn voice_use(id: &str, lang: &str) {
    let now = voice_now();
    if !now.installed.contains(id) || now.removing.contains(id) {
        return;
    }
    let lang = catalog::language_for(id, lang);
    // An Uninstall that failed is over once the model is wanted again: its card in use has no button to clear the line.
    {
        let mut runs = runs();
        if runs.get(id).is_some_and(|r| r.remove_failed && !r.active) {
            runs.remove(id);
        }
    }
    put_voices(&now.voices_with(id, lang));
    // A model that detects the language itself leaves the picked one as it is, for the next model.
    if !catalog::limited_languages(id) {
        page_put(LANGUAGE_KEY, lang);
    }
    page_put(MODEL_KEY, id);
}

/// Downloads a model for a language. One that does not support every language says so once first (#121); a Retry after
/// a failure has already been asked.
pub fn voice_download(id: &str, lang: &str) {
    let failed = runs()
        .get(id)
        .is_some_and(|r| matches!(r.failure, Some(f) if f != Failure::Cancelled));
    if catalog::limited_languages(id) && !failed {
        PAGE.with(|p| p.borrow_mut().ask = Some(id.to_string()));
    } else {
        start(id, lang);
    }
}

/// The person said yes to the one-line question.
pub(super) fn start_asked(id: &str) {
    start(id, AUTO);
}

fn start(id: &str, lang: &str) {
    if page_store().is_none() || catalog::model(id).is_none() {
        return;
    }
    let now = voice_now();
    let lang = catalog::language_for(id, lang);
    // The model that was picked once and is gone, now got for another language: it waits for its own Use, or it would
    // come back into use for the old one by itself.
    if active_model() == id
        && !now.installed.contains(id)
        && catalog::language_for(id, &page_get(LANGUAGE_KEY).unwrap_or_default()) != lang
    {
        page_put(MODEL_KEY, "");
    }
    put_voices(&now.voices_with(id, lang));
    download_item(id);
}

/// A model's download was cancelled, or its file went: its language keeps a chip only while another model has it.
pub(super) fn forget_voice(id: &str) {
    if voices_raw().is_some() {
        put_voices(&voice_now().voices_without(id));
    }
}

/// Takes a language's chip away. The one in use stays.
pub fn voice_remove_language(lang: &str) -> bool {
    put_voices(&voice_now().voices_without_language(lang));
    true
}

/// Whether a dictation is under way, so its engine must not be stopped for a file that is not its own.
pub(super) fn dictating() -> bool {
    view().active
}

/// What the row's own button does without the page in front (a link, the end to end tests): the card's verb on All.
pub(super) fn button(id: &str, verb: &str) -> bool {
    voice_press(id, verb, ALL)
}

/// The drawer as it opens from a chip.
pub fn voice_drawer(chip: Option<&str>) -> Drawer {
    Drawer::open_for(&voice_now(), chip)
}

#[cfg(test)]
#[path = "voice_page_tests.rs"]
mod tests;
