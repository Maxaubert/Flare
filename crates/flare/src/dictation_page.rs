//! The Dictation page provider (M8 Task 24). It turns the catalogue, the store and the stored
//! preferences into the `DictationData` the page model draws. Nothing here starts a download or
//! opens a microphone; the page only reads.

use flare_dictation::catalog;
use flare_dictation::hotkey::DictMode;
use flare_dictation::hotkey::format_hotkey_here;
use flare_dictation::voice;
use flare_dictation::words::MAX_WORDS;
use flare_settings::page::dictation::{
    self as page, Ask, DictationData, GPU_PACK_ID, ItemInfo, ItemState, Prefs, VoiceLine, WordInfo,
};
use flare_settings::page::{DictationPage, PageEnv, SectionModel};

/// The DictationPage that M7 left a seam for (M8 Task 24 fills it).
pub struct DictationPageProvider;

impl DictationPage for DictationPageProvider {
    fn sections(&self, env: &PageEnv<'_>) -> Vec<SectionModel> {
        let data = page_data(env);
        page::sections(env, &data)
    }
}

/// The page's data for this environment. Reads the stored preferences, the page's own state (a key being
/// captured, the Test, the question), the microphones a worker found and the store (the model in use and the pack). It opens no microphone and starts no download.
pub fn page_data(env: &PageEnv<'_>) -> DictationData {
    let kv = |k: &str| env.prefs.get(k);
    let dp = crate::dictation_ctl::stored_prefs(&kv);
    let store = crate::dictation_ctl::store();
    let snap = crate::dictation_ctl::page_snap();
    // sync-ok: the pack's marker file, checked once per page build
    let installed = crate::dictation_ctl::scene_installed(GPU_PACK_ID)
        || crate::dictation_ctl::installed_for_page(GPU_PACK_ID, || {
            store.as_ref().is_some_and(|s| s.gpu_engine_dir().is_some())
        });
    let (pct, failure) = crate::dictation_ctl::run_view(GPU_PACK_ID, catalog::GPU_PACK.bytes);
    let pack = ItemInfo {
        state: match pct {
            Some(pct) => ItemState::Downloading { pct },
            None if installed => ItemState::Installed,
            None => ItemState::Absent,
        },
        failure: failure.map(str::to_string),
    };
    let (text, warn) = voice::row_line(&crate::dictation_ctl::voice_now_from(&kv));
    DictationData {
        voice: VoiceLine { text, ready: !warn },
        pack,
        mics: crate::dictation_ctl::page_mics(),
        prefs: Prefs {
            enabled: dp.enabled,
            toggle: dp.mode == DictMode::Toggle,
            key_text: format_hotkey_here(&dp.hotkey),
            mic: dp.mic,
            pause_media: dp.pause_media,
            sounds: dp.sounds,
            anywhere: dp.anywhere,
            look: dp.look.id().to_string(),
        },
        words_full: dp.words.len() >= MAX_WORDS,
        words: dp
            .words
            .into_iter()
            .map(|w| WordInfo {
                word: w.word,
                sounds: w.sounds,
            })
            .collect(),
        capturing: snap.capturing,
        mic_testing: snap.mic_testing,
        mic_level: snap.mic_level,
        mic_problem: snap.mic_problem,
        gpu_fell_back: crate::dictation_ctl::gpu_fell_back(),
        ask: snap.ask.map(|model_id| Ask {
            model_id,
            text: catalog::LIMITED_LANGUAGES_TEXT,
        }),
        pause_media_unavailable: flare_dictation::media::unavailable().map(str::to_string),
        // Read without asking (macOS: CGPreflightListenEventAccess), so a grant shows at the next page build.
        // Windows: the hook is in and does not hear the key (issue 492).
        anywhere_problem: flare_dictation::keyhook::anywhere_problem(&dp.hotkey)
            .or_else(crate::dictation_ctl::hook_problem)
            .map(str::to_string),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pack_id_is_the_catalogue_pack_id() {
        assert_eq!(flare_dictation::catalog::GPU_PACK.id, GPU_PACK_ID);
    }
}
