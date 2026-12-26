//! The Voice models page (Settings > Dictation), without a window: which languages have a chip, which models a
//! language has and which one is best for this PC, what each card says, and the setup drawer with its keys. The app
//! hands in what is true now ([`Now`]) and draws what comes back.
//!
//! One model is in use, and it is in use for one language or for Auto-detect. That pair is what the preferences have
//! always held (`flare.dictation.model` and `flare.dictation.language`), so somebody who picked both before this page
//! keeps both and nothing is written for them. [`Voices`] is the one new preference: the languages a person added and
//! the language each model was got for.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

use crate::catalog::{
    self, language_for, language_name, model, size_text, valid_language, visible_models,
    ModelEntry, Runner, LANGUAGES,
};

/// The preference that holds the added languages and each model's language.
pub const VOICES_KEY: &str = "flare.dictation.voices";

/// The first chip: every model on this PC.
pub const ALL: &str = "all";
/// Auto-detect's code.
pub const AUTO: &str = "auto";

/// Each language's own name, for the drawer's list and its search. English has none: its name is its own.
pub const OWN_NAMES: &[(&str, &str)] = &[
    ("no", "Norsk"),
    ("sv", "Svenska"),
    ("da", "Dansk"),
    ("fi", "Suomi"),
    ("ar", "العربية"),
    ("zh", "中文"),
    ("cs", "Čeština"),
    ("nl", "Nederlands"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("he", "עברית"),
    ("hi", "हिन्दी"),
    ("hu", "Magyar"),
    ("id", "Bahasa Indonesia"),
    ("it", "Italiano"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("es", "Español"),
    ("tr", "Türkçe"),
    ("uk", "Українська"),
    ("vi", "Tiếng Việt"),
];

/// A language's own name, "" for English and Auto-detect.
pub fn own_name(code: &str) -> &'static str {
    OWN_NAMES
        .iter()
        .find(|(c, _)| *c == code)
        .map_or("", |(_, n)| *n)
}

/// The languages a person added and the language each model was got for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Voices {
    pub added: Vec<String>,
    pub from: BTreeMap<String, String>,
}

impl Voices {
    /// Reads the stored text. Damaged text, an unknown language and an unknown model are left out, never an error.
    pub fn read(raw: Option<&str>) -> Self {
        let v: Value = raw
            .and_then(|r| serde_json::from_str(r).ok())
            .unwrap_or_default();
        let known = |c: &str| valid_language(c) == c;
        let mut out = Self::default();
        for c in v["added"].as_array().into_iter().flatten() {
            if let Some(c) = c.as_str().filter(|c| known(c)) {
                out.add(c);
            }
        }
        for (id, c) in v["from"].as_object().into_iter().flatten() {
            if let Some(c) = c.as_str().filter(|c| known(c) && model(id).is_some()) {
                out.from.insert(id.clone(), c.to_string());
            }
        }
        out
    }

    /// The text to store.
    pub fn text(&self) -> String {
        json!({ "added": self.added, "from": self.from }).to_string()
    }

    /// Adds a language's chip, at the end.
    pub fn add(&mut self, code: &str) {
        if !self.added.iter().any(|c| c == code) {
            self.added.push(code.to_string());
        }
    }
}

/// How a model runs on this PC, from what the catalogue knows: a large or medium model needs a GPU to keep up, Small
/// is about three times slower than Base without one, and with a GPU even the large ones answer in under a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Speed {
    Fast,
    Slower,
    Slow,
}

impl Speed {
    pub fn text(self) -> &'static str {
        match self {
            Speed::Fast => "Fast on this PC",
            Speed::Slower => "Slower on this PC",
            Speed::Slow => "Slow without GPU acceleration",
        }
    }
}

/// The byte size up to which a Whisper model is of the Base class (Small is more than three times that).
const BASE_CLASS_BYTES: u64 = 200_000_000;

/// How `m` runs here. `gpu` is `gpu::gpu_ready`: the pack installed on Windows, always on a Mac.
pub fn speed(m: &ModelEntry, gpu: bool) -> Speed {
    if gpu || m.runner == Runner::Parakeet {
        Speed::Fast
    } else if m.needs_gpu {
        Speed::Slow
    } else if m.bytes > BASE_CLASS_BYTES {
        Speed::Slower
    } else {
        Speed::Fast
    }
}

/// Whether `m` can be used for `lang` (a language code or `auto`): a model made for one language only for that one, a
/// model that detects the language itself only for Auto-detect, the rest for all.
pub fn knows(m: &ModelEntry, lang: &str) -> bool {
    match m.made_for {
        Some(own) => own == lang,
        None => !m.limited_languages || lang == AUTO,
    }
}

/// The models of a chip or a language: those made for the language, then those that know it too. `all` is every one.
pub fn models_for(lang: &str) -> Vec<&'static ModelEntry> {
    let mut v: Vec<_> = visible_models()
        .into_iter()
        .filter(|m| lang == ALL || knows(m, lang))
        .collect();
    if lang != ALL {
        v.sort_by_key(|m| m.made_for.is_none());
    }
    v
}

/// The best model for a language on this PC. A language with models of its own: the largest when a GPU can run it, the
/// smallest when not. Otherwise the app's own pick (`catalog::recommended_model`).
pub fn best_for(lang: &str, gpu: bool) -> &'static str {
    let own = visible_models()
        .into_iter()
        .filter(|m| m.made_for == Some(lang));
    let pick = if gpu {
        own.max_by_key(|m| m.bytes)
    } else {
        own.min_by_key(|m| m.bytes)
    };
    pick.map_or_else(|| catalog::recommended_model(gpu), |m| m.id)
}

/// `models_for`, the best for this PC first in each group: then by speed, and the larger one first at the same speed.
pub fn ranked(lang: &str, gpu: bool) -> Vec<&'static ModelEntry> {
    let best = best_for(lang, gpu);
    let mut v = models_for(lang);
    v.sort_by_key(|m| {
        (
            m.made_for.is_none(),
            m.id != best,
            speed(m, gpu),
            std::cmp::Reverse(m.bytes),
        )
    });
    v
}

/// The languages the search text finds, `auto` first when it is one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub codes: Vec<&'static str>,
    /// No language has that name: only Auto-detect is offered.
    pub none: bool,
}

fn fold(s: &str) -> String {
    s.trim()
        .nfd()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .collect::<String>()
        .to_lowercase()
}

/// Finds languages by their English name or their own, accents and case aside. Names that start with the text first.
pub fn find_languages(query: &str) -> Found {
    let q = fold(query);
    if q.is_empty() {
        return Found {
            codes: LANGUAGES.iter().map(|l| l.0).collect(),
            none: false,
        };
    }
    let mut hits: Vec<(bool, &'static str)> = LANGUAGES
        .iter()
        .filter(|l| l.0 != AUTO)
        .filter_map(|&(code, name)| {
            let (a, b) = (fold(name), fold(own_name(code)));
            (a.contains(&q) || b.contains(&q))
                .then(|| (!(a.starts_with(&q) || b.starts_with(&q)), code))
        })
        .collect();
    hits.sort_by_key(|h| h.0);
    let auto = q.chars().count() > 1
        && [
            "auto-detect",
            "auto detect",
            "autodetect",
            "automatic",
            "detect",
        ]
        .iter()
        .any(|w| w.starts_with(&q));
    let none = hits.is_empty() && !auto;
    let mut codes: Vec<&'static str> = hits.into_iter().map(|h| h.1).collect();
    if auto || none {
        codes.insert(0, AUTO);
    }
    Found { codes, none }
}

/// What is true now, read by the app when the page is built.
#[derive(Debug, Clone, Default)]
pub struct Now {
    /// The models on this PC (verified).
    pub installed: BTreeSet<String>,
    /// The downloads under way: the bytes so far.
    pub running: BTreeMap<String, u64>,
    /// The models being removed.
    pub removing: BTreeSet<String>,
    /// The last failure of a model, in words.
    pub failed: BTreeMap<String, &'static str>,
    /// The stored model and language.
    pub model: String,
    pub language: String,
    pub voices: Voices,
    pub gpu: bool,
}

impl Now {
    /// The model in use and the language it listens for (`auto` for any). A stored model that is not on this PC is not
    /// in use.
    pub fn in_use(&self) -> Option<(&'static ModelEntry, &'static str)> {
        let m = model(&self.model)?;
        (self.has(m.id) && !self.removing.contains(m.id))
            .then(|| (m, language_for(m.id, &self.language)))
    }

    fn has(&self, id: &str) -> bool {
        self.installed.contains(id)
    }

    fn busy(&self, id: &str) -> bool {
        self.running.contains_key(id)
    }

    fn uses(&self, id: &str) -> bool {
        self.in_use().is_some_and(|(m, _)| m.id == id)
    }

    /// The languages with a chip: the added ones, and the one the model in use listens for. Somebody who picked a
    /// model and a language before this page has the second without the first.
    pub fn chips(&self) -> Vec<String> {
        let mut v = self.voices.clone();
        if let Some((_, lang)) = self.in_use() {
            v.add(lang);
        }
        v.added
    }

    /// The voices to change and store: the chip of the model in use is kept in them, so it stays when another model
    /// is used.
    pub fn voices_to_edit(&self) -> Voices {
        Voices {
            added: self.chips(),
            from: self.voices.from.clone(),
        }
    }

    /// The voices once `id` is got or used for `lang`.
    pub fn voices_with(&self, id: &str, lang: &str) -> Voices {
        let mut v = self.voices_to_edit();
        v.add(lang);
        v.from.insert(id.to_string(), lang.to_string());
        v
    }

    /// The voices once `id` is gone (removed, or its download cancelled): its language keeps its chip only while a
    /// model is here for it.
    pub fn voices_without(&self, id: &str) -> Voices {
        let mut v = self.voices_to_edit();
        if let Some(lang) = v.from.remove(id) {
            let still = self.in_use().is_some_and(|(_, l)| l == lang)
                || models_for(&lang)
                    .iter()
                    .any(|m| m.id != id && (self.has(m.id) || self.busy(m.id)));
            if !still {
                v.added.retain(|c| *c != lang);
            }
        }
        v
    }

    /// The voices without a language's chip. The one of the model in use stays.
    pub fn voices_without_language(&self, lang: &str) -> Voices {
        let mut v = self.voices_to_edit();
        if self.in_use().is_none_or(|(_, l)| l != lang) {
            v.added.retain(|c| c != lang);
        }
        v
    }

    /// The language "Use" on a card sets while `chip` is chosen: the chip's own, and on All the one the model was got
    /// for, else the language picked before. `None` for a model that is not known.
    pub fn language_of_use(&self, id: &str, chip: &str) -> Option<&'static str> {
        let m = model(id)?;
        let pick = if chip != ALL {
            valid_language(chip)
        } else if let Some(c) = self.voices.from.get(id) {
            valid_language(c)
        } else {
            valid_language(&self.language)
        };
        Some(language_for(m.id, pick))
    }

    /// The models of a chip that have a card: on this PC, on their way, or failed.
    fn cards_of(&self, chip: &str) -> Vec<&'static ModelEntry> {
        models_for(chip)
            .into_iter()
            .filter(|m| self.has(m.id) || self.busy(m.id) || self.failed.contains_key(m.id))
            .collect()
    }

    fn nothing_yet(&self) -> bool {
        self.cards_of(ALL).is_empty()
    }
}

/// One chip over the cards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    pub id: String,
    pub label: &'static str,
    pub on: bool,
    /// The model in use is in use for this one.
    pub holds_use: bool,
}

/// What a card or a drawer card shows below its facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardState {
    #[default]
    Absent,
    Downloading,
    Ready,
    InUse,
    Removing,
}

/// One model, on the page and in the drawer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Card {
    pub id: &'static str,
    pub name: &'static str,
    /// `openai` or `nvidia` for the maker's mark, "" for a model with letters.
    pub vendor: &'static str,
    /// The three letters of the language a model was made for.
    pub letters: String,
    pub size: String,
    pub languages: String,
    pub speed: &'static str,
    pub slow: bool,
    pub state: CardState,
    /// The accent border and the ribbon: the model in use, under All and under its own chip.
    pub ribbon: bool,
    pub can_use: bool,
    /// "Use" is the main thing to do: no model is in use.
    pub use_first: bool,
    pub can_remove: bool,
    pub can_retry: bool,
    pub progress: f32,
    pub amount: String,
    /// The line at the foot of the card.
    pub line: String,
    /// The line is a failure.
    pub warn: bool,
    // The drawer's own.
    pub heading: String,
    pub best: bool,
    pub note: &'static str,
}

/// The page.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Page {
    /// One line under the title, in Markdown ("" for none).
    pub status: String,
    pub chips: Vec<Chip>,
    /// The language "Remove" takes away, "" when it cannot.
    pub removable: &'static str,
    /// Nothing is on this PC: the calm page.
    pub empty: bool,
    pub cards: Vec<Card>,
    /// The dashed card's second line, "" when there is nothing left to add.
    pub add: String,
    pub foot: String,
}

/// "1.3 of 3.1 GB", or "120 of 488 MB".
pub fn amount(done: u64, total: u64) -> String {
    let done = done.min(total);
    if total >= 1_000_000_000 {
        format!("{:.1} of {}", done as f64 / 1e9, size_text(total))
    } else {
        format!("{} of {}", done / 1_000_000, size_text(total))
    }
}

fn languages_text(m: &ModelEntry) -> String {
    match m.made_for {
        Some(c) => format!("Made for {}", language_name(c)),
        None if m.limited_languages => "Fewer languages".to_string(),
        None => format!("{} languages", LANGUAGES.len() - 1),
    }
}

fn card(now: &Now, m: &'static ModelEntry) -> Card {
    let s = speed(m, now.gpu);
    let state = if now.removing.contains(m.id) {
        CardState::Removing
    } else if now.busy(m.id) {
        CardState::Downloading
    } else if now.uses(m.id) {
        CardState::InUse
    } else if now.has(m.id) {
        CardState::Ready
    } else {
        CardState::Absent
    };
    let done = now.running.get(m.id).copied().unwrap_or(0);
    let failed = now.failed.get(m.id).copied().unwrap_or("");
    let failed = if state == CardState::Downloading {
        ""
    } else {
        failed
    };
    Card {
        id: m.id,
        name: m.name,
        vendor: match (m.made_for, m.runner) {
            (Some(_), _) => "",
            (None, Runner::Parakeet) => "nvidia",
            (None, Runner::Whisper) => "openai",
        },
        letters: m
            .made_for
            .map_or_else(String::new, |c| language_name(c)[..3].to_uppercase()),
        size: size_text(m.bytes),
        languages: languages_text(m),
        speed: s.text(),
        slow: s == Speed::Slow,
        state,
        can_use: state == CardState::Ready,
        use_first: now.in_use().is_none(),
        can_remove: state == CardState::Ready,
        can_retry: state == CardState::Absent && !failed.is_empty(),
        progress: if m.bytes == 0 {
            0.0
        } else {
            (done as f64 / m.bytes as f64).clamp(0.0, 1.0) as f32
        },
        amount: amount(done, m.bytes),
        line: failed.to_string(),
        warn: !failed.is_empty(),
        note: m.note,
        ..Card::default()
    }
}

/// The page while `chip` is chosen (a chip that is gone reads as All).
pub fn page(now: &Now, chip: &str) -> Page {
    let langs = now.chips();
    let chip = if langs.iter().any(|c| c == chip) {
        chip
    } else {
        ALL
    };
    let in_use = now.in_use();
    let empty = now.nothing_yet() && in_use.is_none();
    let status = match in_use {
        Some((m, lang)) => format!(
            "In use: **{}** {} **{}**. This also sets your spoken language.",
            m.name,
            if lang == AUTO { "with" } else { "for" },
            language_name(lang)
        ),
        None if empty => String::new(),
        None if now.installed.iter().any(|i| model(i).is_some()) => {
            "No model is in use yet. Press Use on a model.".to_string()
        }
        None => "No model is in use yet.".to_string(),
    };
    let mut chips = vec![Chip {
        id: ALL.to_string(),
        label: "All",
        on: chip == ALL,
        holds_use: false,
    }];
    chips.extend(langs.iter().map(|c| Chip {
        id: c.clone(),
        label: language_name(c),
        on: c == chip,
        holds_use: in_use.is_some_and(|(_, l)| l == c),
    }));
    let shown = now.cards_of(chip);
    let left = models_for(chip).len() > shown.len();
    let cards: Vec<Card> = shown.iter().map(|m| page_card(now, m, chip)).collect();
    let busy_here = cards.iter().any(|c| c.state == CardState::Downloading);
    let on_disk: u64 = now
        .installed
        .iter()
        .filter_map(|i| model(i))
        .map(|m| m.bytes)
        .sum();
    Page {
        status,
        chips,
        removable: if chip == ALL || busy_here || in_use.is_some_and(|(_, l)| l == chip) {
            ""
        } else {
            language_name(chip)
        },
        empty,
        cards,
        add: match (left, chip) {
            (false, _) => String::new(),
            (true, ALL | AUTO) => "For any language".to_string(),
            (true, c) => format!("For {}", language_name(c)),
        },
        foot: if on_disk == 0 {
            String::new()
        } else {
            format!("{} on disk.", size_text(on_disk))
        },
    }
}

fn page_card(now: &Now, m: &'static ModelEntry, chip: &str) -> Card {
    let mut c = card(now, m);
    if let Some((_, lang)) = now.in_use().filter(|(u, _)| u.id == m.id) {
        let here = chip == ALL || chip == lang;
        c.ribbon = here;
        // Under another language's chip the same model can be used for that one.
        c.can_use = !here;
        if !c.warn {
            c.line = match (chip == lang, lang) {
                (true, AUTO) => "Hears which language you speak".to_string(),
                (true, l) => format!("Listens for {} only", language_name(l)),
                (false, AUTO) => "In use with Auto-detect".to_string(),
                (false, l) => format!("In use for {}", language_name(l)),
            };
        }
    }
    c
}

/// The line of the Dictation page's row that opens this one: its words, and whether they are a warning.
pub fn row_line(now: &Now) -> (String, bool) {
    match now.in_use() {
        Some((m, AUTO)) => (format!("{} listens for any language.", m.name), false),
        Some((m, lang)) => (
            format!("{} listens for {}.", m.name, language_name(lang)),
            false,
        ),
        None if now.installed.iter().any(|i| model(i).is_some()) => {
            ("Choose the model to use.".to_string(), true)
        }
        None => ("Dictation needs a voice model.".to_string(), true),
    }
}

// ---- the drawer ----

/// The drawer's two steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Step {
    #[default]
    Language,
    Model,
}

/// The setup drawer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Drawer {
    pub open: bool,
    pub step: Step,
    pub lang: String,
    pub query: String,
    /// The highlighted option: a language code or a model id, "" for none.
    pub hi: String,
    /// It opened on the models of a chip, so Escape closes it.
    pub direct: bool,
    /// The model got here last.
    pub got: String,
}

/// What a press or a key in the drawer asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    None,
    Close,
    Download { id: String, lang: String },
    Cancel { id: String },
    Use { id: String, lang: String },
}

/// The drawer, ready to draw.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DrawerView {
    pub model_step: bool,
    /// The chosen language's name.
    pub language: &'static str,
    pub languages: Vec<LanguageRow>,
    /// Said over the list when no language has that name.
    pub none: String,
    pub cards: Vec<Card>,
    /// The words at the left of the foot, in Markdown.
    pub message: String,
    /// What Enter and Escape do, for the key hints ("" for nothing).
    pub enter: &'static str,
    pub escape: &'static str,
}

/// One language in the drawer's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageRow {
    pub id: &'static str,
    pub name: &'static str,
    pub own: &'static str,
    /// Auto-detect's line.
    pub sub: &'static str,
    pub added: bool,
    pub hi: bool,
}

/// Said under Auto-detect in the drawer.
pub const AUTO_SUB: &str = "Flare hears which language you speak. Good if you use more than one.";

impl Drawer {
    /// Opens for `chip`: on the languages from All and the plus, on the models from a language's own chip.
    pub fn open_for(now: &Now, chip: Option<&str>) -> Self {
        let mut d = Self {
            open: true,
            ..Self::default()
        };
        if let Some(c) = chip.filter(|c| *c != ALL && valid_language(c) == *c) {
            d.direct = true;
            d.choose_language(now, c);
        } else if now.in_use().is_none() && valid_language(&now.language) != AUTO {
            // The language picked before this page is where the list starts.
            d.hi = valid_language(&now.language).to_string();
        }
        d
    }

    fn choose_language(&mut self, now: &Now, code: &str) {
        self.step = Step::Model;
        self.lang = valid_language(code).to_string();
        self.query.clear();
        self.got.clear();
        let models = ranked(&self.lang, now.gpu);
        self.hi = models
            .iter()
            .find(|m| !self.in_use_here(now, m.id))
            .or(models.first())
            .map_or_else(String::new, |m| m.id.to_string());
    }

    fn in_use_here(&self, now: &Now, id: &str) -> bool {
        now.in_use()
            .is_some_and(|(m, l)| m.id == id && l == self.lang)
    }

    /// Back to the languages, on the one that was chosen.
    pub fn back(&mut self) {
        self.step = Step::Language;
        self.hi = std::mem::take(&mut self.lang);
        self.direct = false;
        self.query.clear();
    }

    /// The search text changed: the first hit is highlighted.
    pub fn search(&mut self, text: &str) {
        self.query = text.to_string();
        self.hi = if text.trim().is_empty() {
            String::new()
        } else {
            let f = find_languages(text);
            f.codes.first().map_or_else(String::new, |c| c.to_string())
        };
    }

    /// The options in drawn order.
    fn options(&self, now: &Now) -> Vec<&'static str> {
        match self.step {
            Step::Language => find_languages(&self.query).codes,
            Step::Model => ranked(&self.lang, now.gpu).iter().map(|m| m.id).collect(),
        }
    }

    /// A key: `Up`, `Down`, `Enter` or `Escape`.
    pub fn key(&mut self, now: &Now, key: &str) -> Act {
        match key {
            "Up" | "Down" => {
                let o = self.options(now);
                let at = o.iter().position(|x| *x == self.hi);
                let last = o.len().saturating_sub(1);
                let next = match (at, key) {
                    (None, "Down") => 0,
                    (None, _) => last,
                    (Some(i), "Down") => (i + 1).min(last),
                    (Some(i), _) => i.saturating_sub(1),
                };
                if let Some(id) = o.get(next) {
                    self.hi = id.to_string();
                }
                Act::None
            }
            "Enter" => {
                let id = self.hi.clone();
                self.press(now, &id)
            }
            "Escape" => {
                if self.step == Step::Language && !self.query.is_empty() {
                    self.search("");
                    Act::None
                } else if self.step == Step::Model && !self.direct {
                    self.back();
                    Act::None
                } else {
                    Act::Close
                }
            }
            _ => Act::None,
        }
    }

    /// The main thing an option does: a language opens its models, a model downloads or is used. Nothing for a model
    /// that is on its way, being removed or in use here already.
    pub fn press(&mut self, now: &Now, id: &str) -> Act {
        if self.step == Step::Language {
            if LANGUAGES.iter().any(|l| l.0 == id) {
                self.choose_language(now, id);
            }
            return Act::None;
        }
        let Some(m) = model(id).filter(|m| knows(m, &self.lang)) else {
            return Act::None;
        };
        self.hi = m.id.to_string();
        if now.busy(m.id) || now.removing.contains(m.id) || self.in_use_here(now, m.id) {
            return Act::None;
        }
        let (id, lang) = (m.id.to_string(), self.lang.clone());
        if now.has(m.id) {
            Act::Use { id, lang }
        } else {
            self.got.clone_from(&id);
            Act::Download { id, lang }
        }
    }

    pub fn view(&self, now: &Now) -> DrawerView {
        match self.step {
            Step::Language => self.language_view(now),
            Step::Model => self.model_view(now),
        }
    }

    fn language_view(&self, now: &Now) -> DrawerView {
        let f = find_languages(&self.query);
        let added = now.chips();
        DrawerView {
            languages: f
                .codes
                .iter()
                .map(|&c| LanguageRow {
                    id: c,
                    name: language_name(c),
                    own: own_name(c),
                    sub: if c == AUTO { AUTO_SUB } else { "" },
                    added: added.iter().any(|a| a == c),
                    hi: self.hi == c,
                })
                .collect(),
            none: if f.none {
                format!(
                    "No language called \"{}\". Auto-detect may still hear it.",
                    self.query.trim()
                )
            } else {
                String::new()
            },
            enter: if self.hi.is_empty() { "" } else { "Choose" },
            escape: if self.query.is_empty() {
                "Close"
            } else {
                "Clear"
            },
            ..DrawerView::default()
        }
    }

    fn model_view(&self, now: &Now) -> DrawerView {
        let best = best_for(&self.lang, now.gpu);
        let models = ranked(&self.lang, now.gpu);
        let any_own = models.iter().any(|m| m.made_for.is_some());
        let nothing = now.nothing_yet();
        let mut headed = false;
        let cards: Vec<Card> = models
            .iter()
            .map(|m| {
                let mut c = card(now, m);
                c.best = m.id == best;
                if any_own && m.made_for.is_none() && !headed {
                    headed = true;
                    c.heading = format!("Also know {}", language_name(&self.lang));
                }
                if self.lang != AUTO {
                    c.languages.clear();
                }
                if c.state == CardState::InUse && !self.in_use_here(now, m.id) {
                    // In use for another language: it can be used for this one.
                    c.state = CardState::Ready;
                    c.can_use = true;
                }
                // The one main button while nothing is here at all is the best model's Download.
                c.use_first = c.state == CardState::Ready || (c.best && nothing);
                c
            })
            .collect();
        let by = |s: CardState| cards.iter().find(move |c| c.state == s);
        let ready = cards
            .iter()
            .find(|c| c.id == self.got && c.state == CardState::Ready)
            .or_else(|| {
                now.in_use()
                    .is_none()
                    .then(|| by(CardState::Ready))
                    .flatten()
            });
        let message = if by(CardState::Downloading).is_some() {
            "You can close this. The download goes on.".to_string()
        } else if let Some(c) = ready {
            format!("**{} is ready.** Press Use.", c.name)
        } else {
            String::new()
        };
        let enter = match cards.iter().find(|c| c.id == self.hi).map(|c| c.state) {
            Some(CardState::Absent) => "Download",
            Some(CardState::Ready) => "Use",
            _ => "",
        };
        DrawerView {
            model_step: true,
            language: language_name(&self.lang),
            cards,
            message,
            enter,
            escape: if self.direct { "Close" } else { "Back" },
            ..DrawerView::default()
        }
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
