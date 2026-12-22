//! LookStore: the look preferences (Task 16): the font, the caret, the agent marks, and the colour picks Flare's own
//! look wears (colours without themes, 2026-12-21).
//! Source: PT `core/renderer/lib/termLook.ts` (the store half).
//!
//! Over M3's `PrefStore`. Keys are `flare.term.*` (decision D9).

use std::sync::atomic::{AtomicBool, Ordering};

use flare_theme::colour::canonical_stored;
use flare_theme::edges::WindowEdges;
use flare_theme::fonts::{font_id_or_default, font_pct_from};
use flare_theme::look::{AppliedLook, ColourOverrides, LookInput, apply_look};

use crate::kv::{EnumPref, PrefStore, Subscription, bool_pref_get, bool_pref_set, on_any_change};
use crate::window_colours::{
    ACCENT, BACKGROUND, DIM, EDGES_KEY, LINE, SECONDARY, SURFACE, TERM_BG, TERM_BLUE, TERM_CURSOR,
    TERM_CYAN, TERM_FG, TERM_GREEN, TERM_GREY, TERM_MAGENTA, TERM_RED, TERM_YELLOW, TEXT,
    read_term_colours, read_window_colours, window_edges,
};

const FONT_KEY: &str = "flare.term.font";
const FONT_PCT_KEY: &str = "flare.term.fontPct";
/// The see-through level of the removed see-through window (2026-11-28). Read by nothing: an old profile that
/// still carries it loads as if it never had it, and nothing writes it again.
#[cfg(test)]
const OLD_SEE_THROUGH_KEY: &str = "flare.term.seeThrough";
const INDICATOR_KEY: &str = "flare.term.agentIndicator";
const WORKING_KEY: &str = "flare.term.agentColor";
const FINISHED_KEY: &str = "flare.term.agentDoneColor";
const QUESTION_KEY: &str = "flare.term.agentQuestionColor";

/// The caret's shape (rule 1233): one of the [`CARET_SHAPES`] words, `block` until somebody chooses.
const CARET_SHAPE: EnumPref = EnumPref {
    key: "flare.term.caretShape",
    allowed: &["block", "hollow", "bar", "underline", "pill"],
    fallback: "block",
};
/// Whether the caret ticks (rule 1233). On until switched off; only a stored "0" is off.
const CARET_BLINK_KEY: &str = "flare.term.caretBlink";

/// The caret shapes the Settings list offers, in order: the stored word and the name shown.
pub const CARET_SHAPES: [(&str, &str); 5] = [
    ("block", "Block"),
    ("hollow", "Hollow block"),
    ("bar", "Bar"),
    ("underline", "Underline"),
    ("pill", "Pill"),
];

/// The theme prefs of before colours without themes (2026-12-21): the theme id, the Custom theme and the window
/// colours Custom kept. Nothing reads them, and the first LookStore over a store removes them once
/// (`LookStore::new`).
pub const OLD_THEME_KEYS: [&str; 3] = [
    "flare.term.theme",
    "flare.term.custom",
    "flare.window.customColours",
];

/// Every key on_look_change hears: the font and its size, the caret, the indicator and the agent colours, the window
/// colours, the edges and the terminal colours.
pub const LOOK_KEYS: [&str; 26] = [
    FONT_KEY,
    FONT_PCT_KEY,
    CARET_SHAPE.key,
    CARET_BLINK_KEY,
    INDICATOR_KEY,
    WORKING_KEY,
    FINISHED_KEY,
    QUESTION_KEY,
    ACCENT.key,
    BACKGROUND.key,
    SECONDARY.key,
    SURFACE.key,
    EDGES_KEY,
    TEXT.key,
    DIM.key,
    LINE.key,
    TERM_BG.key,
    TERM_FG.key,
    TERM_CURSOR.key,
    TERM_RED.key,
    TERM_GREEN.key,
    TERM_YELLOW.key,
    TERM_BLUE.key,
    TERM_MAGENTA.key,
    TERM_CYAN.key,
    TERM_GREY.key,
];

/// How an agent shows on its tab. Flare draws Ring and Minimal; the others read as the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentIndicator {
    Off,
    Minimal,
    Ring,
    Full,
}

impl AgentIndicator {
    fn word(self) -> &'static str {
        match self {
            AgentIndicator::Off => "off",
            AgentIndicator::Minimal => "minimal",
            AgentIndicator::Ring => "ring",
            AgentIndicator::Full => "full",
        }
    }
}

/// The three agent marks that wear a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentColourState {
    Working,
    Finished,
    Question,
}

impl AgentColourState {
    fn key(self) -> &'static str {
        match self {
            AgentColourState::Working => WORKING_KEY,
            AgentColourState::Finished => FINISHED_KEY,
            AgentColourState::Question => QUESTION_KEY,
        }
    }
}

#[cfg(test)]
const COLOUR_STATES: [AgentColourState; 3] = [
    AgentColourState::Working,
    AgentColourState::Finished,
    AgentColourState::Question,
];

/// Everything `apply_look` reads from the store: the colour picks and the edges.
#[derive(Clone, Debug, PartialEq)]
pub struct LookSnapshot {
    pub overrides: ColourOverrides,
    pub edges: WindowEdges,
}

impl LookSnapshot {
    /// The form `apply_look` takes.
    pub fn as_input(&self) -> LookInput {
        LookInput {
            overrides: self.overrides.clone(),
            edges: self.edges,
        }
    }
}

/// Set once the old theme prefs were removed from a store (one per store and all its clones).
#[derive(Default)]
struct OldPrefsGone(AtomicBool);

/// Removes the old theme prefs (`OLD_THEME_KEYS`) the first time it runs on a store; later calls do nothing. A key
/// that is not there is not touched, so a store without them tells no listener.
fn forget_old_theme_prefs(store: &PrefStore) {
    if store
        .shared::<OldPrefsGone>()
        .0
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    for k in OLD_THEME_KEYS {
        if store.get(k).is_some() {
            store.remove(k);
        }
    }
}

/// The look preferences. Cheap to clone; clones share the store.
#[derive(Clone)]
pub struct LookStore {
    store: PrefStore,
}

impl LookStore {
    /// The first LookStore over a store removes the old theme prefs once (2026-12-21).
    pub fn new(store: PrefStore) -> Self {
        forget_old_theme_prefs(&store);
        Self { store }
    }

    pub fn font_id(&self) -> &'static str {
        font_id_or_default(self.store.get(FONT_KEY).as_deref())
    }

    pub fn set_font_id(&self, id: &str) {
        self.store.set(FONT_KEY, id);
    }

    pub fn font_pct(&self) -> u32 {
        font_pct_from(self.store.get(FONT_PCT_KEY).as_deref())
    }

    pub fn set_font_pct(&self, pct: u32) {
        self.store.set(FONT_PCT_KEY, &pct.to_string());
    }

    /// The caret shape's word: `block`, `hollow`, `bar`, `underline` or `pill`; anything else reads as `block`.
    pub fn caret_shape(&self) -> &'static str {
        CARET_SHAPE.get(&self.store)
    }

    /// Stores a shape word as given, or `block` when it is not one of the five.
    pub fn set_caret_shape(&self, word: &str) {
        CARET_SHAPE.set(&self.store, word);
    }

    /// Whether the caret ticks: on until switched off.
    pub fn caret_blink(&self) -> bool {
        bool_pref_get(&self.store, CARET_BLINK_KEY, true)
    }

    pub fn set_caret_blink(&self, on: bool) {
        bool_pref_set(&self.store, CARET_BLINK_KEY, on);
    }

    /// Ring and Minimal read as themselves; anything else reads as Ring.
    pub fn agent_indicator(&self) -> AgentIndicator {
        match self.store.get(INDICATOR_KEY).as_deref() {
            Some("minimal") => AgentIndicator::Minimal,
            _ => AgentIndicator::Ring,
        }
    }

    pub fn set_agent_indicator(&self, v: AgentIndicator) {
        self.store.set(INDICATOR_KEY, v.word());
    }

    /// The colour chosen for a mark in its canonical form, or `""` to follow Flare's.
    pub fn agent_colour_choice(&self, s: AgentColourState) -> String {
        canonical_stored(self.store.get(s.key()).as_deref()).unwrap_or_default()
    }

    /// A six or eight digit hex picks a colour; anything else (`""` included) gives the mark back to Flare's.
    pub fn set_agent_colour(&self, s: AgentColourState, hex: &str) {
        self.write_choice(s, Some(hex));
    }

    fn write_choice(&self, s: AgentColourState, hex: Option<&str>) {
        match canonical_stored(hex) {
            Some(v) => self.store.set(s.key(), &v),
            None => self.store.remove(s.key()),
        }
    }

    /// Hears any look key: the font, the caret, the marks, the window and terminal colours and the edges.
    pub fn on_look_change(&self, cb: impl Fn() + Send + Sync + 'static) -> Subscription {
        on_any_change(&self.store, &LOOK_KEYS, cb)
    }

    /// Owned copies of everything `apply_look` reads: the seven window and ten terminal picks and the edges.
    pub fn input_snapshot(&self) -> LookSnapshot {
        snapshot_of(&self.store)
    }

    /// What the window wears, from the settings in force.
    pub fn look(&self) -> AppliedLook {
        apply_look(&self.input_snapshot().as_input())
    }
}

/// Owned copies of everything `apply_look` reads from a store, read only (no `LookStore` is made, so nothing is
/// removed or told).
pub fn snapshot_of(store: &PrefStore) -> LookSnapshot {
    {
        let w = read_window_colours(store);
        let t = read_term_colours(store);
        LookSnapshot {
            overrides: ColourOverrides {
                background: w.background,
                secondary: w.secondary,
                surface: w.surface,
                accent: w.accent,
                text: w.text,
                dim: w.dim,
                line: w.line,
                term_bg: t.bg,
                term_fg: t.fg,
                cursor: t.cursor,
                red: t.red,
                green: t.green,
                yellow: t.yellow,
                blue: t.blue,
                magenta: t.magenta,
                cyan: t.cyan,
                grey: t.grey,
            },
            edges: window_edges(store),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_theme::look::apply_look;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn store() -> (PrefStore, LookStore) {
        let p = PrefStore::memory();
        (p.clone(), LookStore::new(p))
    }

    fn counter() -> (Arc<AtomicUsize>, impl Fn() + Send + Sync + 'static) {
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = Arc::clone(&n);
        (n, move || {
            n2.fetch_add(1, Ordering::SeqCst);
        })
    }

    const CUSTOM_JSON: &str = r##"{"bg":"#111111","fg":"#eeeeee","cursor":"#ffffff","ansi":{}}"##;

    #[test]
    fn a_fresh_store_wears_flare_at_100_percent() {
        let (_, l) = store();
        assert_eq!(l.look(), apply_look(&LookInput::default()));
        assert_eq!(l.font_pct(), 100);
        assert_eq!(l.font_id(), "cascadia");
    }

    #[test]
    fn a_size_round_trips() {
        let (_, l) = store();
        l.set_font_pct(120);
        assert_eq!(l.font_pct(), 120);
        assert_eq!(flare_theme::fonts::base_font_px(l.font_pct()), 16);
    }

    #[test]
    fn an_off_menu_percentage_falls_back_to_100() {
        let (p, l) = store();
        p.set(FONT_PCT_KEY, "733");
        assert_eq!(l.font_pct(), 100);
        p.set(FONT_PCT_KEY, "20");
        assert_eq!(l.font_pct(), 100);
        p.set(FONT_PCT_KEY, "125");
        assert_eq!(l.font_pct(), 130);
    }

    #[test]
    fn the_indicator_defaults_to_ring_and_round_trips_minimal() {
        let (_, l) = store();
        assert_eq!(l.agent_indicator(), AgentIndicator::Ring);
        l.set_agent_indicator(AgentIndicator::Minimal);
        assert_eq!(l.agent_indicator(), AgentIndicator::Minimal);
    }

    #[test]
    fn garbage_reads_as_the_default_indicator() {
        let (p, l) = store();
        for junk in ["soup", "full", "off", "loud"] {
            p.set(INDICATOR_KEY, junk);
            assert_eq!(l.agent_indicator(), AgentIndicator::Ring, "{junk}");
        }
    }

    #[test]
    fn reads_a_stored_value_flare_draws_as_itself() {
        let (p, l) = store();
        p.set(INDICATOR_KEY, "ring");
        assert_eq!(l.agent_indicator(), AgentIndicator::Ring);
        p.set(INDICATOR_KEY, "minimal");
        assert_eq!(l.agent_indicator(), AgentIndicator::Minimal);
    }

    #[test]
    fn never_answers_full_or_off_even_when_stored() {
        let (_, l) = store();
        l.set_agent_indicator(AgentIndicator::Full);
        assert_eq!(l.agent_indicator(), AgentIndicator::Ring);
        l.set_agent_indicator(AgentIndicator::Off);
        assert_eq!(l.agent_indicator(), AgentIndicator::Ring);
    }

    #[test]
    fn the_working_colour_follows_flare_until_picked_and_can_be_given_back() {
        let (p, l) = store();
        assert_eq!(l.agent_colour_choice(AgentColourState::Working), "");
        l.set_agent_colour(AgentColourState::Working, "#22c55e");
        assert_eq!(l.agent_colour_choice(AgentColourState::Working), "#22c55e");
        l.set_agent_colour(AgentColourState::Working, "");
        assert_eq!(p.get(WORKING_KEY), None);
        assert_eq!(l.agent_colour_choice(AgentColourState::Working), "");
    }

    #[test]
    fn garbage_reads_as_following_flare() {
        let (p, l) = store();
        p.set(WORKING_KEY, "soup");
        assert_eq!(l.agent_colour_choice(AgentColourState::Working), "");
    }

    #[test]
    fn the_three_agent_colours_accept_hex8_and_refuse_7_or_9_digits() {
        let (_, l) = store();
        for s in COLOUR_STATES {
            l.set_agent_colour(s, "#22C55E80");
            assert_eq!(l.agent_colour_choice(s), "#22c55e80");
            l.set_agent_colour(s, "#22c55e8");
            assert_eq!(l.agent_colour_choice(s), "");
            l.set_agent_colour(s, "#22c55e80");
            l.set_agent_colour(s, "#22c55e800");
            assert_eq!(l.agent_colour_choice(s), "");
        }
    }

    #[test]
    fn a_picked_opaque_colour_is_stored_exactly_as_it_always_was() {
        let (p, l) = store();
        l.set_agent_colour(AgentColourState::Finished, "#22C55E");
        assert_eq!(p.get(FINISHED_KEY).as_deref(), Some("#22c55e"));
        l.set_agent_colour(AgentColourState::Question, "#22c55eff");
        assert_eq!(p.get(QUESTION_KEY).as_deref(), Some("#22c55e"));
    }

    #[test]
    fn a_saved_custom_is_no_longer_worn() {
        // Colours without themes (2026-12-21): an old theme or Custom written after the start is never worn.
        let (p, l) = store();
        let fresh = l.look();
        p.set(OLD_THEME_KEYS[1], CUSTOM_JSON);
        p.set(OLD_THEME_KEYS[0], "custom");
        assert_eq!(l.look(), fresh);
        p.set(OLD_THEME_KEYS[0], "dracula");
        assert_eq!(l.look(), fresh);
    }

    #[test]
    fn an_old_see_through_level_is_ignored_and_the_window_stays_solid() {
        // The see-through window was removed on 2026-11-28: a profile that turned it on loads as a fresh one.
        let (_, fresh) = store();
        for level in ["40", "70", "soup", ""] {
            let (p, l) = store();
            p.set(OLD_SEE_THROUGH_KEY, level);
            assert_eq!(l.look(), fresh.look(), "{level}");
            assert_eq!(l.look().chrome.vars["--p-bg"].len(), 7, "{level}");
        }
    }

    #[test]
    fn nothing_writes_the_old_see_through_level() {
        let (p, l) = store();
        l.set_font_pct(110);
        l.set_agent_colour(AgentColourState::Working, "#123456");
        BACKGROUND.set(&p, Some("#202020"));
        assert_eq!(p.get(OLD_SEE_THROUGH_KEY), None);
    }

    #[test]
    fn a_picked_alpha_never_makes_the_window_see_through() {
        let (_, l) = store();
        BACKGROUND.set(&l.store, Some("#33333399"));
        assert_eq!(l.look().chrome.vars["--p-bg"].len(), 7);
    }

    #[test]
    fn unset_settings_read_as_flare_says() {
        let (_, l) = store();
        assert_eq!(l.agent_indicator(), AgentIndicator::Ring);
        assert_eq!(l.agent_colour_choice(AgentColourState::Working), "");
        l.set_agent_indicator(AgentIndicator::Minimal);
        l.set_agent_colour(AgentColourState::Working, "#123456");
        assert_eq!(l.agent_indicator(), AgentIndicator::Minimal);
        assert_eq!(l.agent_colour_choice(AgentColourState::Working), "#123456");
    }

    #[test]
    fn look_reads_everything_through_apply_look() {
        use crate::window_colours::{TERM_PREFS, WINDOW_PREFS, set_window_edges};
        let (p, l) = store();
        // Seventeen different colours, one per pref, so a swapped pair would show.
        let hex = |n: usize| {
            format!(
                "#{:02x}{:02x}{:02x}",
                0x10 + n * 9,
                0x80 - n * 3,
                0x20 + n * 7
            )
        };
        for (n, pref) in WINDOW_PREFS.iter().chain(TERM_PREFS.iter()).enumerate() {
            pref.set(&p, Some(&hex(n)));
        }
        set_window_edges(&p, WindowEdges::Solid);
        let want = LookInput {
            overrides: ColourOverrides {
                background: Some(hex(0)),
                accent: Some(hex(1)),
                secondary: Some(hex(2)),
                surface: Some(hex(3)),
                text: Some(hex(4)),
                dim: Some(hex(5)),
                line: Some(hex(6)),
                term_bg: Some(hex(7)),
                term_fg: Some(hex(8)),
                cursor: Some(hex(9)),
                red: Some(hex(10)),
                green: Some(hex(11)),
                yellow: Some(hex(12)),
                blue: Some(hex(13)),
                magenta: Some(hex(14)),
                cyan: Some(hex(15)),
                grey: Some(hex(16)),
            },
            edges: WindowEdges::Solid,
        };
        assert_eq!(l.input_snapshot().as_input(), want);
        assert_eq!(l.look(), apply_look(&want));
    }

    #[test]
    fn the_first_look_store_removes_the_old_theme_prefs_once() {
        let p = PrefStore::memory();
        p.set(OLD_THEME_KEYS[0], "dracula");
        p.set(OLD_THEME_KEYS[1], CUSTOM_JSON);
        p.set(OLD_THEME_KEYS[2], r##"{"accent":"#ff8800"}"##);
        p.set(FONT_KEY, "consolas");
        let _l = LookStore::new(p.clone());
        for k in OLD_THEME_KEYS {
            assert_eq!(p.get(k), None, "{k} is gone");
        }
        assert_eq!(
            p.get(FONT_KEY).as_deref(),
            Some("consolas"),
            "the rest stays"
        );
        // Once per store: a key written after the start survives another LookStore over it.
        p.set(OLD_THEME_KEYS[0], "nord");
        let _again = LookStore::new(p.clone());
        assert_eq!(p.get(OLD_THEME_KEYS[0]).as_deref(), Some("nord"));
    }

    #[test]
    fn a_store_without_old_theme_prefs_tells_no_listener() {
        let p = PrefStore::memory();
        let (n, cb) = counter();
        let _subs = on_any_change(&p, &OLD_THEME_KEYS, cb);
        let _l = LookStore::new(p.clone());
        assert_eq!(n.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn on_look_change_hears_every_look_key() {
        let (p, l) = store();
        let (n, cb) = counter();
        let sub = l.on_look_change(cb);
        let mut expect = 0;
        let mut step = |f: &dyn Fn()| {
            f();
            expect += 1;
            assert_eq!(n.load(Ordering::SeqCst), expect);
        };
        step(&|| l.set_font_id("consolas"));
        step(&|| l.set_font_pct(110));
        step(&|| ACCENT.set(&p, Some("#112233")));
        step(&|| BACKGROUND.set(&p, Some("#112233")));
        step(&|| SECONDARY.set(&p, Some("#112233")));
        step(&|| SURFACE.set(&p, Some("#112233")));
        step(&|| crate::window_colours::set_window_edges(&p, WindowEdges::Solid));
        for pref in crate::window_colours::TERM_PREFS {
            step(&|| pref.set(&p, Some("#445566")));
        }
        step(&|| TEXT.set(&p, Some("#445566")));
        step(&|| DIM.set(&p, Some("#445566")));
        step(&|| LINE.set(&p, Some("#445566")));
        drop(sub);
        l.set_font_pct(120);
        assert_eq!(n.load(Ordering::SeqCst), expect);
    }

    #[test]
    fn the_old_theme_keys_are_heard_by_no_look_listener() {
        for k in OLD_THEME_KEYS {
            assert!(!LOOK_KEYS.contains(&k), "{k}");
        }
    }

    #[test]
    fn the_caret_is_a_block_that_blinks_until_chosen_and_a_change_is_heard() {
        let p = PrefStore::memory();
        let l = LookStore::new(p.clone());
        assert_eq!(l.caret_shape(), "block");
        assert!(l.caret_blink());
        let (n, cb) = counter();
        let _sub = l.on_look_change(cb);
        for (word, _) in CARET_SHAPES {
            l.set_caret_shape(word);
            assert_eq!(l.caret_shape(), word);
            assert_eq!(p.get("flare.term.caretShape").as_deref(), Some(word));
        }
        l.set_caret_shape("beam");
        assert_eq!(
            p.get("flare.term.caretShape").as_deref(),
            Some("block"),
            "junk is never stored"
        );
        p.set("flare.term.caretShape", "nope");
        assert_eq!(l.caret_shape(), "block");
        l.set_caret_blink(false);
        assert!(!l.caret_blink());
        assert_eq!(p.get("flare.term.caretBlink").as_deref(), Some("0"));
        l.set_caret_blink(true);
        assert!(l.caret_blink());
        assert!(
            n.load(Ordering::SeqCst) >= 7,
            "the look hears every caret write"
        );
    }
}
