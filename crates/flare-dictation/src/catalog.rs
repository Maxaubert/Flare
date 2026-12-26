//! The model catalogue: ids, sizes, pinned hashes (Task 3). Ported from Prism Terminal's
//! `core/shared/dictationCatalog.ts` at e5848cb. Nothing is run or loaded unless its bytes match a
//! SHA-256 written here, so every url names bytes that cannot change under its checksum: a GitHub
//! release asset by tag, and a Hugging Face file by commit, never `resolve/main`.

/// What runs a model: `whisper-server` for Whisper, the resident host or `parakeet-cli` for Parakeet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    Whisper,
    Parakeet,
}

/// One downloadable model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub runner: Runner,
    pub needs_gpu: bool,
    pub limited_languages: bool,
    /// The one language the model was made for (`no`, `sv`), or `None` for a model that knows many.
    pub made_for: Option<&'static str>,
    pub note: &'static str,
    pub test_only: bool,
}

/// The NVIDIA GPU pack, unzipped beside the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub note: &'static str,
}

/// The CPU engine Flare bundles, fetched at build time from one pinned release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnginePin {
    pub tag: &'static str,
    pub asset: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    pub files: &'static [&'static str],
}

/// The engine every copy bundles: whisper.cpp b5130, with Parakeet's runner from the same zip.
pub const ENGINE: EnginePin = EnginePin {
    tag: "b5130",
    asset: "whisper-bin-x64.zip",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5130/whisper-bin-x64.zip",
    bytes: 8_573_270,
    sha256: "f9ec6c52a2e949b62ab51fa21d0d497958f9e41c3010c157c4e42932d5316f3c",
    files: &[
        "whisper-server.exe",
        "whisper.dll",
        "ggml.dll",
        "ggml-base.dll",
        "ggml-cpu-alderlake.dll",
        "ggml-cpu-cannonlake.dll",
        "ggml-cpu-cascadelake.dll",
        "ggml-cpu-haswell.dll",
        "ggml-cpu-icelake.dll",
        "ggml-cpu-sandybridge.dll",
        "ggml-cpu-skylakex.dll",
        "ggml-cpu-sse42.dll",
        "ggml-cpu-x64.dll",
        "parakeet-cli.exe",
        "parakeet.dll",
    ],
};

/// The engine a Mac bundles (port phase 7, rule 1084): built from whisper.cpp's source at one commit, because the
/// release Windows takes its zip from carries no macOS program. Pinned by the commit and its tree hash
/// (`tools/build-whisper-macos.sh` refuses any other source); Metal is built in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourcePin {
    pub repo: &'static str,
    /// The release tag the Windows engine is from: the same sources on both systems.
    pub tag: &'static str,
    pub commit: &'static str,
    pub tree: &'static str,
    /// The programs the engine folder holds (the libraries they link to come beside them).
    pub programs: &'static [&'static str],
}

/// The macOS engine: the commit tag b5130 names, the tag the Windows zip is from.
pub const ENGINE_MACOS: SourcePin = SourcePin {
    repo: "https://github.com/ggml-org/whisper.cpp.git",
    tag: "b5130",
    commit: "927cfce34f31707e17f2bff35c349632fb9e2c3a",
    tree: "db312954f67ca741569ac3a889a9ff329e51d952",
    programs: &["whisper-server", "parakeet-cli"],
};

/// Whether the GPU pack is offered at all: on Windows only. A Mac's bundled engine is built with Metal (rule 1082).
pub const PACK_OFFERED: bool = cfg!(windows);

/// The GPU pack for every NVIDIA card (one pack, from the same release as the engine).
pub const GPU_PACK: PackEntry = PackEntry {
    id: "gpu-pack",
    name: "NVIDIA GPU acceleration",
    url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5130/whisper-cublas-12.4.0-bin-x64.zip",
    bytes: 674_539_285,
    sha256: "af520ddd034d985b55dfeea3e465ed93653ba2aee1a55e865033edc548c272a7",
    note: "Large models answer in under a second.",
};

/// Every model: Prism Terminal's five that know many languages (smallest first), the ones made for one language, then
/// the two test-only ones. The models made for one language share their file names and, within a size class, their byte
/// size: only the SHA-256 tells them apart, so the store names a file by the model's id and seals it (`store.rs`).
pub const MODELS: &[ModelEntry] = &[
    ModelEntry {
        id: "base",
        name: "Whisper Base",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.bin",
        bytes: 147_951_465,
        sha256: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
        runner: Runner::Whisper,
        needs_gpu: false,
        limited_languages: false,
        made_for: None,
        note: if cfg!(target_os = "macos") {
            "Fast live text on any Mac."
        } else {
            "Fast live text on any PC."
        },
        test_only: false,
    },
    ModelEntry {
        id: "small",
        name: "Whisper Small",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small.bin",
        bytes: 487_601_967,
        sha256: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
        runner: Runner::Whisper,
        needs_gpu: false,
        limited_languages: false,
        made_for: None,
        note: "More accurate but about three times slower.",
        test_only: false,
    },
    ModelEntry {
        id: "parakeet-v3",
        name: "Parakeet v3",
        url: "https://huggingface.co/ggml-org/parakeet-GGUF/resolve/35156454d1a39de06863303dd209fd2bed6ee079/ggml-parakeet-tdt-0.6b-v3-q8_0.bin",
        bytes: 668_757_119,
        sha256: "4d64e9e96c2792186d072fde0034df0ad670cf680a2f53069052ead827fd600e",
        runner: Runner::Parakeet,
        needs_gpu: false,
        limited_languages: true,
        made_for: None,
        note: "Fast and accurate in fewer languages.",
        test_only: false,
    },
    ModelEntry {
        id: "large-v3-turbo",
        name: "Whisper Large v3 Turbo",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
        bytes: 1_624_555_275,
        sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
        runner: Runner::Whisper,
        needs_gpu: true,
        limited_languages: false,
        made_for: None,
        note: "Close to Large v3 at half the download.",
        test_only: false,
    },
    ModelEntry {
        id: "large-v3",
        name: "Whisper Large v3",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3.bin",
        bytes: 3_095_033_483,
        sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2",
        runner: Runner::Whisper,
        needs_gpu: true,
        limited_languages: false,
        made_for: None,
        note: "The most accurate.",
        test_only: false,
    },
    // The National Library of Norway's models (Apache 2.0). They hear Norwegian and English.
    ModelEntry {
        id: "nb-whisper-base",
        name: "NB-Whisper Base",
        url: "https://huggingface.co/NbAiLab/nb-whisper-base/resolve/2ab372b6baa181a22f54f18030cae3703402c59e/ggml-model.bin",
        bytes: 147_951_482,
        sha256: "05fc04a7f16b634b99e0cbbe5e4e78a00469b834219e83df39ab4f8bca5c4b97",
        runner: Runner::Whisper,
        needs_gpu: false,
        limited_languages: false,
        made_for: Some("no"),
        note: "The fastest model made for Norwegian.",
        test_only: false,
    },
    ModelEntry {
        id: "nb-whisper-small",
        name: "NB-Whisper Small",
        url: "https://huggingface.co/NbAiLab/nb-whisper-small/resolve/e9bb5cb83cb74c96239fd506163aa97cff2fce4c/ggml-model.bin",
        bytes: 487_601_984,
        sha256: "a0fc1555f5bd51044b0ea88bb9b7891e1ee331a8087eddb0afc3a05839db48ab",
        runner: Runner::Whisper,
        needs_gpu: false,
        limited_languages: false,
        made_for: Some("no"),
        note: "A small model made for Norwegian.",
        test_only: false,
    },
    ModelEntry {
        id: "nb-whisper-medium",
        name: "NB-Whisper Medium",
        url: "https://huggingface.co/NbAiLab/nb-whisper-medium/resolve/0ed074d5985bd56ca4140159a9dbffbc3fb5117e/ggml-model-q5_0.bin",
        bytes: 539_212_484,
        sha256: "18733de634af639a43b0f8c5f5a2ea0920de4c5b32a5570ec130981581c0e5e7",
        runner: Runner::Whisper,
        needs_gpu: true,
        limited_languages: false,
        made_for: Some("no"),
        note: "Half the download of NB-Whisper Large.",
        test_only: false,
    },
    ModelEntry {
        id: "nb-whisper-large",
        name: "NB-Whisper Large",
        url: "https://huggingface.co/NbAiLab/nb-whisper-large/resolve/8c6249fdeeb4dcd05e5735a4c39640607eb6e4ac/ggml-model-q5_0.bin",
        bytes: 1_081_140_203,
        sha256: "feb5951ae694a62cfeb81fb501f6cfa8cc50d96bcddb1e4e8215f7006bac23a2",
        runner: Runner::Whisper,
        needs_gpu: true,
        limited_languages: false,
        made_for: Some("no"),
        note: "The most accurate for Norwegian.",
        test_only: false,
    },
    // The National Library of Sweden's models (Apache 2.0).
    ModelEntry {
        id: "kb-whisper-small",
        name: "KB-Whisper Small",
        url: "https://huggingface.co/KBLab/kb-whisper-small/resolve/3564d61a42fc210ceaa55a22a96dd64478959c78/ggml-model.bin",
        bytes: 487_601_984,
        sha256: "de6911330cbdc131362f7a955682b65c8a5a2394caba73e7ea821a9822efb8c6",
        runner: Runner::Whisper,
        needs_gpu: false,
        limited_languages: false,
        made_for: Some("sv"),
        note: "The fastest model made for Swedish.",
        test_only: false,
    },
    ModelEntry {
        id: "kb-whisper-medium",
        name: "KB-Whisper Medium",
        url: "https://huggingface.co/KBLab/kb-whisper-medium/resolve/0abe10b9d7f75d0902656e5c06c5c4d549604dc5/ggml-model-q5_0.bin",
        bytes: 539_212_484,
        sha256: "7f8762e0ade9e0073674c0d5acae942a0b1ea98add9baa008ee89c94eaba43d0",
        runner: Runner::Whisper,
        needs_gpu: true,
        limited_languages: false,
        made_for: Some("sv"),
        note: "Half the download of KB-Whisper Large.",
        test_only: false,
    },
    ModelEntry {
        id: "kb-whisper-large",
        name: "KB-Whisper Large",
        url: "https://huggingface.co/KBLab/kb-whisper-large/resolve/d5d5984b4d8f7c4847a8ea203f1976285fb28300/ggml-model-q5_0.bin",
        bytes: 1_081_140_203,
        sha256: "6d2863812d7410322bb7d8647a5c7260761300fa946714c9ed66d22bb30bcb19",
        runner: Runner::Whisper,
        needs_gpu: true,
        limited_languages: false,
        made_for: Some("sv"),
        note: "The most accurate for Swedish.",
        test_only: false,
    },
    ModelEntry {
        id: "tiny",
        name: "Whisper Tiny",
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.bin",
        bytes: 77_691_713,
        sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
        runner: Runner::Whisper,
        needs_gpu: false,
        limited_languages: false,
        made_for: None,
        note: "For the automated tests only.",
        test_only: true,
    },
    ModelEntry {
        id: "parakeet-v3-q4",
        name: "Parakeet v3 (4 bit)",
        url: "https://huggingface.co/ggml-org/parakeet-GGUF/resolve/35156454d1a39de06863303dd209fd2bed6ee079/ggml-parakeet-tdt-0.6b-v3-q4_0.bin",
        bytes: 355_615_679,
        sha256: "aa7fe2f5fb47d863ca23e8b1d490632d63a2599f515268b6d6bd656158dad45e",
        runner: Runner::Parakeet,
        needs_gpu: false,
        limited_languages: true,
        made_for: None,
        note: "For the automated tests only.",
        test_only: true,
    },
];

/// The language picker: `auto` first, then Prism Terminal's order. Codes are whisper.cpp's `-l` values.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("auto", "Auto-detect"),
    ("en", "English"),
    ("no", "Norwegian"),
    ("sv", "Swedish"),
    ("da", "Danish"),
    ("fi", "Finnish"),
    ("ar", "Arabic"),
    ("zh", "Chinese"),
    ("cs", "Czech"),
    ("nl", "Dutch"),
    ("fr", "French"),
    ("de", "German"),
    ("el", "Greek"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
];

/// Said where a model that does not support every language is picked or in use.
pub const LIMITED_LANGUAGES_TEXT: &str = "This model doesn't support all languages.";

/// The entry with that exact id (ids are lowercase), or `None`.
pub fn model(id: &str) -> Option<&'static ModelEntry> {
    MODELS.iter().find(|m| m.id == id)
}

/// What a person can pick from, in catalogue order (no test-only models).
pub fn visible_models() -> Vec<&'static ModelEntry> {
    MODELS.iter().filter(|m| !m.test_only).collect()
}

/// The model id to offer and to mark Recommended: `base` on a CPU, `large-v3-turbo` once a GPU engine is
/// there: the pack INSTALLED on Windows (not merely an NVIDIA card present), Metal on a Mac
/// (`gpu::gpu_ready`, rule 1082).
pub fn recommended_model(gpu_ready: bool) -> &'static str {
    if gpu_ready {
        "large-v3-turbo"
    } else {
        "base"
    }
}

/// The language a model was made for, or `None`.
pub fn made_for(model_id: &str) -> Option<&'static str> {
    model(model_id).and_then(|m| m.made_for)
}

/// Whether the model picks its own language and does not support every one.
pub fn limited_languages(model_id: &str) -> bool {
    model(model_id).is_some_and(|m| m.limited_languages)
}

/// The language a pass is asked for: `auto` for a limited model, its own language for a model made for one, else the
/// stored choice (validated). The stored choice is never touched, so going back to a Whisper model brings it back.
pub fn language_for(model_id: &str, stored: &str) -> &'static str {
    if limited_languages(model_id) {
        "auto"
    } else if let Some(own) = made_for(model_id) {
        own
    } else {
        valid_language(stored)
    }
}

/// The English name of a language code (`Auto-detect` for `auto` and for one nobody knows).
pub fn language_name(code: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or("Auto-detect", |(_, name)| *name)
}

/// A stored language code if it is `auto` or one of `LANGUAGES`, else `auto`.
pub fn valid_language(v: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(code, _)| *code == v)
        .map_or("auto", |(code, _)| *code)
}

/// "1.6 GB" from 1e9 bytes (one decimal), else "148 MB".
pub fn size_text(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", (bytes as f64 / 1e6).round() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = "https://github.com/ggml-org/whisper.cpp/releases/download/";

    fn all_entries() -> Vec<(
        &'static str,
        &'static str,
        &'static str,
        u64,
        &'static str,
        &'static str,
    )> {
        let mut v: Vec<_> = MODELS
            .iter()
            .map(|m| (m.id, m.url, m.sha256, m.bytes, m.name, m.note))
            .collect();
        v.push((
            GPU_PACK.id,
            GPU_PACK.url,
            GPU_PACK.sha256,
            GPU_PACK.bytes,
            GPU_PACK.name,
            GPU_PACK.note,
        ));
        v
    }

    fn is_hex(s: &str, n: usize) -> bool {
        s.len() == n
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    /// Rule 1741: a model's note is a Settings subtext, so it has no comma and no dash and fits one short line.
    #[test]
    fn every_model_note_is_short_with_no_comma_or_dash() {
        for m in MODELS {
            assert!(!m.note.contains(','), "{}: {}", m.id, m.note);
            assert!(
                !m.note.contains(['\u{2013}', '\u{2014}']),
                "{}: {}",
                m.id,
                m.note
            );
            assert!(m.note.chars().count() <= 70, "{}: {}", m.id, m.note);
        }
        let mac = crate::media::UNAVAILABLE_ON_MAC;
        assert!(!mac.contains(',') && mac.chars().count() <= 70, "{mac}");
    }

    #[test]
    fn gives_every_entry_an_https_url_an_exact_size_and_a_lowercase_checksum() {
        for (id, url, sha, bytes, name, note) in all_entries() {
            assert!(url.starts_with("https://"), "{id}");
            assert!(bytes > 0, "{id}");
            assert!(is_hex(sha, 64), "{id}");
            assert!(!name.is_empty(), "{id}");
            // One short line: the model manager has a row, not a paragraph.
            assert!(
                !note.is_empty() && note.len() <= 80 && !note.contains('\n'),
                "{id}"
            );
            assert!(
                note.split_whitespace().count() <= 8,
                "{id}: at most eight words"
            );
            for badge in ["Recommended", "Active", "Enabled", "Needs"] {
                assert!(
                    !note.contains(badge),
                    "{id}: a note never says a badge word"
                );
            }
        }
    }

    #[test]
    fn has_unique_ids_and_no_two_entries_share_a_url_or_a_checksum() {
        let all = all_entries();
        let ids: Vec<&str> = all.iter().map(|e| e.0).collect();
        let urls: Vec<&str> = all.iter().map(|e| e.1).collect();
        let shas: Vec<&str> = all.iter().map(|e| e.2).collect();
        for list in [ids, urls, shas] {
            let mut sorted = list.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), list.len());
        }
    }

    #[test]
    fn holds_the_models_and_the_one_gpu_pack_the_design_names() {
        let mut ids: Vec<&str> = MODELS.iter().map(|m| m.id).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            vec![
                "base",
                "kb-whisper-large",
                "kb-whisper-medium",
                "kb-whisper-small",
                "large-v3",
                "large-v3-turbo",
                "nb-whisper-base",
                "nb-whisper-large",
                "nb-whisper-medium",
                "nb-whisper-small",
                "parakeet-v3",
                "parakeet-v3-q4",
                "small",
                "tiny"
            ]
        );
        assert_eq!(GPU_PACK.id, "gpu-pack");
        let label = |id: &str| model(id).map(|m| m.name);
        assert_eq!(label("tiny"), Some("Whisper Tiny"));
        assert_eq!(label("base"), Some("Whisper Base"));
        assert_eq!(label("small"), Some("Whisper Small"));
        assert_eq!(label("large-v3-turbo"), Some("Whisper Large v3 Turbo"));
        assert_eq!(label("large-v3"), Some("Whisper Large v3"));
        assert_eq!(label("parakeet-v3"), Some("Parakeet v3"));
    }

    #[test]
    fn pins_every_whisper_model_to_a_commit_of_the_hugging_face_repo_never_main() {
        let whisper: Vec<&ModelEntry> = MODELS
            .iter()
            .filter(|m| m.runner == Runner::Whisper && m.made_for.is_none())
            .collect();
        assert_eq!(whisper.len(), 5);
        for m in whisper {
            let rest = m
                .url
                .strip_prefix("https://huggingface.co/ggerganov/whisper.cpp/resolve/")
                .unwrap_or_else(|| panic!("{}: wrong repo", m.id));
            let (commit, file) = rest
                .split_once('/')
                .unwrap_or_else(|| panic!("{}: no file", m.id));
            assert!(is_hex(commit, 40), "{}: commit, not a branch", m.id);
            assert_eq!(file, format!("ggml-{}.bin", m.id));
        }
    }

    #[test]
    fn pins_parakeet_v3_to_a_commit_of_ggml_org_parakeet_gguf_with_the_files_read_from_its_api() {
        let commit = "https://huggingface.co/ggml-org/parakeet-GGUF/resolve/35156454d1a39de06863303dd209fd2bed6ee079/";
        let app = model("parakeet-v3").expect("parakeet-v3");
        assert_eq!(
            app.url,
            format!("{commit}ggml-parakeet-tdt-0.6b-v3-q8_0.bin")
        );
        assert_eq!(app.bytes, 668_757_119);
        assert_eq!(
            app.sha256,
            "4d64e9e96c2792186d072fde0034df0ad670cf680a2f53069052ead827fd600e"
        );
        // The e2e's copy is the smallest official file of the same commit.
        let e2e = model("parakeet-v3-q4").expect("parakeet-v3-q4");
        assert_eq!(
            e2e.url,
            format!("{commit}ggml-parakeet-tdt-0.6b-v3-q4_0.bin")
        );
        assert_eq!(e2e.bytes, 355_615_679);
        assert_eq!(
            e2e.sha256,
            "aa7fe2f5fb47d863ca23e8b1d490632d63a2599f515268b6d6bd656158dad45e"
        );
        for m in [app, e2e] {
            assert_eq!(m.runner, Runner::Parakeet);
            assert!(m.limited_languages);
            // Fast on a CPU (measured under a second a pass): never marked as needing the pack.
            assert!(!m.needs_gpu);
        }
        assert!(e2e.test_only);
        assert!(!app.test_only);
    }

    #[test]
    fn flags_limited_languages_on_the_parakeet_files_only_and_runs_them_with_parakeet() {
        let limited: Vec<&str> = MODELS
            .iter()
            .filter(|m| m.limited_languages)
            .map(|m| m.id)
            .collect();
        assert_eq!(limited, vec!["parakeet-v3", "parakeet-v3-q4"]);
        let parakeet: Vec<&str> = MODELS
            .iter()
            .filter(|m| m.runner == Runner::Parakeet)
            .map(|m| m.id)
            .collect();
        assert_eq!(parakeet, vec!["parakeet-v3", "parakeet-v3-q4"]);
        // An id nobody knows has no entry: the controller treats it as Whisper's, the engine that was there first.
        assert!(model("nope").is_none());
    }

    #[test]
    fn takes_the_gpu_pack_from_the_same_pinned_release_as_the_engine() {
        assert_eq!(
            GPU_PACK.url,
            format!("{RELEASE}{}/whisper-cublas-12.4.0-bin-x64.zip", ENGINE.tag)
        );
        assert_eq!(
            GPU_PACK.sha256,
            "af520ddd034d985b55dfeea3e465ed93653ba2aee1a55e865033edc548c272a7"
        );
        assert_eq!(GPU_PACK.bytes, 674_539_285);
        // The pack is not a model: it is never listed as one.
        assert!(visible_models().iter().all(|m| m.id != GPU_PACK.id));
    }

    #[test]
    fn flags_the_models_a_cpu_cannot_keep_up_with_and_only_those() {
        let mut needs: Vec<&str> = MODELS
            .iter()
            .filter(|m| m.needs_gpu)
            .map(|m| m.id)
            .collect();
        needs.sort_unstable();
        assert_eq!(
            needs,
            vec![
                "kb-whisper-large",
                "kb-whisper-medium",
                "large-v3",
                "large-v3-turbo",
                "nb-whisper-large",
                "nb-whisper-medium"
            ]
        );
    }

    #[test]
    fn visible_models_leaves_the_test_ones_out_and_keeps_each_family_smallest_first() {
        let visible = visible_models();
        for family in [None, Some("no"), Some("sv")] {
            let of: Vec<&&ModelEntry> = visible.iter().filter(|m| m.made_for == family).collect();
            assert!(of.len() >= 3, "{family:?}");
            for pair in of.windows(2) {
                assert!(
                    pair[1].bytes > pair[0].bytes,
                    "{} then {}",
                    pair[0].id,
                    pair[1].id
                );
            }
        }
        let ids: Vec<&str> = visible.iter().map(|m| m.id).collect();
        assert_eq!(ids.len(), 12);
        assert_eq!(
            ids[..5],
            ["base", "small", "parakeet-v3", "large-v3-turbo", "large-v3"]
        );
        assert!(model("tiny").is_some_and(|m| m.test_only));
        assert!(!ids.contains(&"tiny"));
        assert!(!ids.contains(&"parakeet-v3-q4"));
    }

    #[test]
    fn pins_the_models_made_for_one_language_to_a_commit_of_their_makers_repo() {
        let own: Vec<&ModelEntry> = MODELS.iter().filter(|m| m.made_for.is_some()).collect();
        assert_eq!(own.len(), 7);
        for m in own {
            let (maker, code) = if m.id.starts_with("nb-") {
                ("NbAiLab", "no")
            } else {
                ("KBLab", "sv")
            };
            assert_eq!(m.made_for, Some(code), "{}", m.id);
            assert_eq!(m.runner, Runner::Whisper, "{}", m.id);
            assert!(!m.limited_languages, "{}", m.id);
            // The model's id is its repo's name, so an entry can never point at another model's file.
            let rest = m
                .url
                .strip_prefix(&format!("https://huggingface.co/{maker}/{}/resolve/", m.id))
                .unwrap_or_else(|| panic!("{}: wrong repo", m.id));
            let (commit, file) = rest.split_once('/').expect("a file");
            assert!(is_hex(commit, 40), "{}: a commit, not a branch", m.id);
            // The large and medium ones are the 5 bit files.
            let want = if m.needs_gpu {
                "ggml-model-q5_0.bin"
            } else {
                "ggml-model.bin"
            };
            assert_eq!(file, want, "{}", m.id);
        }
    }

    #[test]
    fn marks_exactly_one_pick_for_a_cpu_and_one_for_the_gpu_pack() {
        // The CPU pick is Base; the GPU pick is Turbo, and only once the pack is installed.
        assert_eq!(recommended_model(false), "base");
        assert_eq!(recommended_model(true), "large-v3-turbo");
        let visible = visible_models();
        assert!(visible.iter().any(|m| m.id == "base" && !m.needs_gpu));
        assert!(visible
            .iter()
            .any(|m| m.id == "large-v3-turbo" && m.needs_gpu));
    }

    #[test]
    fn finds_an_entry_by_id_and_answers_none_for_anything_else() {
        assert_eq!(model("base").map(|m| m.bytes), Some(147_951_465));
        assert!(model("").is_none());
        assert!(model("BASE").is_none());
        assert!(model("parakeet").is_none());
    }

    #[test]
    fn recommends_by_what_the_machine_can_run() {
        assert_eq!(recommended_model(false), "base");
        assert_eq!(recommended_model(true), "large-v3-turbo");
    }

    #[test]
    fn asks_a_model_that_picks_its_own_language_for_auto_and_leaves_the_stored_choice_to_the_rest()
    {
        assert!(limited_languages("parakeet-v3"));
        assert!(!limited_languages("base"));
        assert!(!limited_languages(""));
        assert!(!limited_languages("nope"));
        assert_eq!(language_for("parakeet-v3", "no"), "auto");
        assert_eq!(language_for("parakeet-v3", "auto"), "auto");
        // Back on a Whisper model, the user's language is what it always was.
        assert_eq!(language_for("base", "no"), "no");
        assert_eq!(language_for("large-v3-turbo", "de"), "de");
        assert_eq!(language_for("", "sv"), "sv");
        // A model made for one language is only ever asked for that one.
        assert_eq!(language_for("nb-whisper-large", "auto"), "no");
        assert_eq!(language_for("nb-whisper-base", "en"), "no");
        assert_eq!(language_for("kb-whisper-small", "no"), "sv");
    }

    #[test]
    fn says_the_one_line_the_owner_wrote_and_nothing_about_why() {
        assert_eq!(
            LIMITED_LANGUAGES_TEXT,
            "This model doesn't support all languages."
        );
        let lower = LIMITED_LANGUAGES_TEXT.to_ascii_lowercase();
        for word in ["nvidia", "parakeet", "whisper", "europe"] {
            assert!(!lower.contains(word), "{word}");
        }
    }

    #[test]
    fn starts_with_auto_detect_and_lists_each_whisper_code_once() {
        assert_eq!(LANGUAGES[0], ("auto", "Auto-detect"));
        let codes: Vec<&str> = LANGUAGES.iter().map(|l| l.0).collect();
        let mut unique = codes.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), codes.len());
        for &(code, name) in &LANGUAGES[1..] {
            assert!(
                code.len() == 2 && code.bytes().all(|b| b.is_ascii_lowercase()),
                "{code}"
            );
            assert!(!name.is_empty(), "{code}");
        }
        for must in "en no sv da de fr es it pt nl pl fi uk ru tr ar hi ja ko zh".split(' ') {
            assert!(codes.contains(&must), "{must}");
        }
        assert!((21..=35).contains(&LANGUAGES.len()));
    }

    #[test]
    fn language_names_are_unique_too_so_the_picker_never_shows_one_language_twice() {
        let mut names: Vec<&str> = LANGUAGES.iter().map(|l| l.1).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before);
    }

    #[test]
    fn names_a_language_by_its_code() {
        assert_eq!(language_name("no"), "Norwegian");
        assert_eq!(language_name("auto"), "Auto-detect");
        assert_eq!(language_name("zz"), "Auto-detect");
        for m in MODELS {
            assert!(
                m.made_for.is_none_or(|c| valid_language(c) == c),
                "{}",
                m.id
            );
        }
    }

    #[test]
    fn validates_a_stored_language_to_auto_or_a_listed_code() {
        assert_eq!(valid_language("auto"), "auto");
        assert_eq!(valid_language("no"), "no");
        assert_eq!(valid_language("zz"), "auto");
        assert_eq!(valid_language("NO"), "auto");
        assert_eq!(valid_language("english"), "auto");
        assert_eq!(valid_language(""), "auto");
    }

    #[test]
    fn engine_is_the_pinned_official_cpu_build() {
        assert_eq!(ENGINE.tag, "b5130");
        assert_eq!(ENGINE.asset, "whisper-bin-x64.zip");
        assert_eq!(ENGINE.url, format!("{RELEASE}b5130/whisper-bin-x64.zip"));
        assert_eq!(
            ENGINE.sha256,
            "f9ec6c52a2e949b62ab51fa21d0d497958f9e41c3010c157c4e42932d5316f3c"
        );
        assert_eq!(ENGINE.bytes, 8_573_270);
    }

    #[test]
    fn engine_files_are_flat_unique_and_include_parakeets_runner() {
        assert!(ENGINE.files.contains(&"whisper-server.exe"));
        // Parakeet's runner comes out of the same zip.
        assert!(ENGINE.files.contains(&"parakeet-cli.exe"));
        assert!(ENGINE.files.contains(&"parakeet.dll"));
        assert_eq!(ENGINE.files.len(), 15);
        let mut sorted = ENGINE.files.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ENGINE.files.len());
        // Flattened names: what the engine folder holds, not where the zip kept them.
        for f in ENGINE.files {
            assert!(!f.contains('\\') && !f.contains('/'), "{f}");
        }
    }

    #[test]
    fn the_mac_engine_is_the_same_tag_built_from_a_pinned_commit_and_tree() {
        assert_eq!(ENGINE_MACOS.tag, ENGINE.tag);
        assert!(is_hex(ENGINE_MACOS.commit, 40));
        assert!(is_hex(ENGINE_MACOS.tree, 40));
        assert_ne!(ENGINE_MACOS.commit, ENGINE_MACOS.tree);
        assert!(ENGINE_MACOS
            .repo
            .starts_with("https://github.com/ggml-org/whisper.cpp"));
        // The programs the engine runs by name (engine::WHISPER_SERVER and PARAKEET_CLI on a Mac).
        assert_eq!(ENGINE_MACOS.programs, &["whisper-server", "parakeet-cli"]);
        assert_eq!(PACK_OFFERED, cfg!(windows));
    }

    #[test]
    fn size_text_is_gb_with_one_decimal_from_1e9() {
        assert_eq!(size_text(1_624_555_275), "1.6 GB");
        assert_eq!(size_text(1_000_000_000), "1.0 GB");
        assert_eq!(size_text(147_951_465), "148 MB");
        assert_eq!(size_text(487_601_967), "488 MB");
    }
}
