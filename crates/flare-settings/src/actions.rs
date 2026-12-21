//! Every Settings control event becomes store writes and effects (M7 Task 25).
//! Source: PT `AppearancePage.tsx`, `TerminalPage.tsx`, `AgentsPage.tsx` (every `onChange`), the core
//! sections, `ThemeWall.tsx` (`land`, `pick`, the switch question, the editor's save) and `useTermSetup`.
//!
//! One writer per key: every write goes through the setter of the module that owns the key. This file
//! defines none.

use std::path::PathBuf;

use flare_theme::ansi::ANSI_KEYS;
use flare_theme::colour::{canonical_stored, opaque, parse_colour, to_stored};

use crate::agent_prefs;
use crate::custom_theme::{palette_of, with_ground_alpha};
use crate::help_prefs;
use crate::kv::PrefStore;
use crate::look::{AgentColourState, AgentIndicator, LookStore};
use crate::new_tab;
use crate::page::appearance;
use crate::quick_view;
use crate::tab_layout;
use crate::tab_switch;
use crate::term_prefs;
use crate::verb::DiagControlApi;
use crate::window_colours::{
    ColourPref, read_window_colours, set_custom_window_colours, set_window_edges_word,
};

/// What the user did to a control.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Switch {
        row: String,
        on: bool,
    },
    Choose {
        row: String,
        option: String,
    },
    Slide {
        row: String,
        value: u32,
    },
    Button {
        row: String,
        button: String,
    },
    Reset {
        row: String,
    },
    ColourCommit {
        row: String,
        stored: String,
    },
    ColourRevert {
        row: String,
        to: Option<String>,
    },
    /// A Colours card's Reset all (rule 1807): every colour of the card (`window-colours` or `term-colours`) goes back
    /// to Flare's.
    ResetAll {
        card: String,
    },
    WallPick {
        id: String,
    },
    WallEdit {
        id: String,
    },
    EditorSet {
        key: String,
        value: Option<String>,
    },
    EditorSave,
    EditorCancel,
    Ask {
        answer: AskAnswer,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskAnswer {
    SaveAsCustom,
    Discard,
    Cancel,
}

/// What the host must do beyond the store writes.
#[derive(Debug, PartialEq)]
pub enum Effect {
    AskThemeSwitch {
        to: String,
    },
    PickFolder,
    OpenDiagFolder,
    SetVerb(bool),
    Marked,
    Rebuild,
    /// Custom in a colour menu (rule 1807): the full picker opens on that row.
    OpenColourPicker {
        row: String,
    },
}

pub struct Ctx<'a> {
    pub prefs: &'a PrefStore,
    pub look: &'a LookStore,
    pub diag: &'a dyn DiagControlApi,
    pub pending_pick: &'a std::cell::RefCell<Option<String>>,
}

/// The pref a Colours row writes (rule 1807), from the page's one table.
fn colour_pref(row: &str) -> Option<&'static ColourPref> {
    appearance::colour_row_def(row).map(|d| d.pref)
}

fn agent_state(row: &str) -> Option<AgentColourState> {
    match row {
        "agent-color" => Some(AgentColourState::Working),
        "agent-done-color" => Some(AgentColourState::Finished),
        "agent-question-color" => Some(AgentColourState::Question),
        _ => None,
    }
}

/// Applies one event. Returns what the host must still do.
pub fn apply(ctx: &Ctx, ev: Event) -> Vec<Effect> {
    match ev {
        Event::Switch { row, on } => switch(ctx, &row, on),
        Event::Choose { row, option } => choose(ctx, &row, &option),
        Event::Slide { row, value } => {
            slide(ctx, &row, value);
            Vec::new()
        }
        Event::Button { row, button } => button_pressed(ctx, &row, &button),
        Event::Reset { row } => {
            colour_write(ctx, &row, None);
            Vec::new()
        }
        Event::ColourCommit { row, stored } => {
            colour_write(ctx, &row, Some(&stored));
            Vec::new()
        }
        Event::ColourRevert { row, to } => {
            colour_write(ctx, &row, to.as_deref());
            Vec::new()
        }
        Event::ResetAll { card } => {
            for d in appearance::card_rows(&card) {
                colour_write(ctx, d.id, None);
            }
            Vec::new()
        }
        Event::WallPick { id } => wall_pick(ctx, id),
        Event::WallEdit { id } => {
            open_editor(ctx, &id);
            Vec::new()
        }
        Event::EditorSet { key, value } => {
            editor_set(ctx, &key, value.as_deref());
            Vec::new()
        }
        Event::EditorSave => {
            if let Some(draft) = ctx.look.draft() {
                ctx.look.save_as_custom(&draft);
                ctx.look.set_draft(None);
                ctx.look.land_theme("custom", true);
            }
            Vec::new()
        }
        Event::EditorCancel => {
            ctx.look.set_draft(None);
            Vec::new()
        }
        Event::Ask { answer } => {
            let pending = ctx.pending_pick.borrow_mut().take();
            match (answer, pending) {
                (AskAnswer::SaveAsCustom, Some(id)) => {
                    // Switching TO the saved Custom: saving the theme in force would write ITS palette over
                    // the Custom and the switch would do nothing. Keep the Custom's own palette and save
                    // the setup in force beside it (review #72).
                    match (id == "custom").then(|| ctx.look.custom()).flatten() {
                        Some(c) => {
                            ctx.look.save_as_custom(&c.palette);
                            set_custom_window_colours(
                                ctx.prefs,
                                Some(&read_window_colours(ctx.prefs)),
                            );
                        }
                        None => save_theme(ctx),
                    }
                    switch_theme(ctx, &id);
                }
                (AskAnswer::Discard, Some(id)) => switch_theme(ctx, &id),
                _ => {}
            }
            Vec::new()
        }
    }
}

/// A folder the picker returned: the new-tab folder. Nothing chosen writes nothing.
pub fn folder_picked(prefs: &PrefStore, dir: Option<PathBuf>) {
    if let Some(dir) = dir {
        new_tab::set_new_tab_folder(prefs, &dir.to_string_lossy());
    }
}

fn switch(ctx: &Ctx, row: &str, on: bool) -> Vec<Effect> {
    let p = ctx.prefs;
    match row {
        "explorer-verb" => return vec![Effect::SetVerb(on)],
        "diag-verbose" => {
            ctx.diag.set_verbose(on);
            return vec![Effect::Rebuild];
        }
        // Greyed with horizontal tabs (rule 1404): the stored choice stays as it was.
        "quickview-on" if quick_view::quickview_switch_open(p) => {
            quick_view::set_quickview_on(p, on)
        }
        "quickview-on" => {}
        // The AIs in the quick view (provider tabs, rule 1469): the last tab shown cannot be hidden.
        "quickview-ai-claude" | "quickview-ai-codex" | "quickview-ai-agy" => {
            quick_view::set_ai_shown(p, &row["quickview-ai-".len()..], on);
        }
        "taskbar-badge" => agent_prefs::set_taskbar_badge_on(p, on),
        "agent-guard" => agent_prefs::set_agent_guard(p, on),
        "accounts-auto-switch" => agent_prefs::set_auto_switch_on(p, on),
        "agent-keys" => term_prefs::set_agent_keys(p, on),
        "open-previews" => term_prefs::set_open_previews(p, on),
        "wrap-previews" => term_prefs::set_wrap_previews(p, on),
        "hover-thumbs" => term_prefs::set_hover_thumbs(p, on),
        "agent-eval" => term_prefs::set_agent_eval(p, on),
        "app-network" => term_prefs::set_app_network(p, on),
        "dev-preview" => term_prefs::set_dev_preview(p, on),
        "notify-ask" => agent_prefs::set_notify_ask_on(p, on),
        "device-shutdown" => agent_prefs::set_device_shutdown_on_quit(p, on),
        "git-info" => crate::sidebar::set_git_on(p, on),
        // A tick of its list (rule 1532): greyed while the switch is off, so a press is ignored then.
        id if id.starts_with("git-") => {
            if crate::sidebar::git_on(p) {
                crate::sidebar::set_git_tick(p, id, on);
            }
        }
        "help-enabled" => help_prefs::set_help_enabled(p, on),
        "recent-hide-open" => new_tab::set_hide_open_folders(p, on),
        "term-caret-blink" => ctx.look.set_caret_blink(on),
        _ => {}
    }
    Vec::new()
}

/// The full editor on theme `id`: a draft of its palette.
fn open_editor(ctx: &Ctx, id: &str) {
    let custom = ctx.look.custom();
    let palette = palette_of(id, custom.as_ref(), &ctx.look.theme_id());
    ctx.look.set_draft(Some(with_ground_alpha(&palette)));
}

/// A pick in a colour menu (rule 1807): the first item (Flare, or Same as background) clears the row's pick, a named
/// colour stores its fixed colour, Custom asks the host for the full picker.
fn colour_menu_pick(ctx: &Ctx, row: &str, option: &str) -> Vec<Effect> {
    match option {
        appearance::FLARE_ITEM | appearance::SAME_ITEM => colour_write(ctx, row, None),
        appearance::CUSTOM_ID => {
            return vec![Effect::OpenColourPicker {
                row: row.to_string(),
            }];
        }
        id => {
            if let Some(v) = appearance::colour_row_def(row)
                .and_then(|d| flare_theme::named_colours::named_colour(d.row, id))
            {
                colour_write(ctx, row, Some(&v));
            }
        }
    }
    Vec::new()
}

fn choose(ctx: &Ctx, row: &str, option: &str) -> Vec<Effect> {
    let p = ctx.prefs;
    if colour_pref(row).is_some() {
        return colour_menu_pick(ctx, row, option);
    }
    match row {
        // The Theme menu (rule 1751): over unsaved mark colours it asks first; the window picks stay (rule 1775).
        "term-theme" => return wall_pick(ctx, option.to_string()),
        "tab-layout" => tab_layout::set_tab_layout_word(p, option),
        "tab-switch" => tab_switch::set_tab_switch_word(p, option),
        "window-edges" => set_window_edges_word(p, option),
        "app-icon" => crate::app_icon::set_app_icon_word(p, option),
        "term-shell" => term_prefs::save_shell_id(p, option),
        "term-font-family" => ctx.look.set_font_id(option),
        "term-caret" => ctx.look.set_caret_shape(option),
        "term-font" => {
            if let Ok(pct) = option.trim().parse::<u32>() {
                ctx.look.set_font_pct(pct);
            }
        }
        "agent-indicator" => {
            let v = match option {
                "off" => AgentIndicator::Off,
                "minimal" => AgentIndicator::Minimal,
                "full" => AgentIndicator::Full,
                _ => AgentIndicator::Ring,
            };
            ctx.look.set_agent_indicator(v);
        }
        _ => {}
    }
    Vec::new()
}

fn slide(ctx: &Ctx, row: &str, value: u32) {
    match row {
        "term-font" => ctx.look.set_font_pct(value),
        // The stepper's new number (rule 1470), clamped to 1..=30 by the setter.
        "recent-shown" => new_tab::set_recent_shown(ctx.prefs, value),
        _ => {}
    }
}

fn button_pressed(ctx: &Ctx, row: &str, button: &str) -> Vec<Effect> {
    match (row, button) {
        ("newtab-mode", "use-home") => {
            new_tab::set_new_tab_folder(ctx.prefs, "");
            Vec::new()
        }
        ("newtab-mode", "choose-folder") => vec![Effect::PickFolder],
        ("diag-folder", "open") => vec![Effect::OpenDiagFolder],
        ("diag-mark", "mark") => {
            ctx.diag.mark();
            vec![Effect::Marked]
        }
        _ => Vec::new(),
    }
}

/// A colour row's write: `Some(colour)` stores it, `None` clears it (Reset, or a revert to nothing).
/// Junk and a write that changes nothing are skipped, so nobody hears about them.
fn colour_write(ctx: &Ctx, row: &str, stored: Option<&str>) {
    let wanted = stored.and_then(|s| canonical_stored(Some(s)));
    if stored.is_some() && wanted.is_none() {
        return;
    }
    if let Some(d) = appearance::colour_row_def(row) {
        // Only the accent keeps an alpha; a pick equal to what the row paints unpicked is no pick (Flare's own
        // colour, or what it follows: the Cursor follows a picked Accent). The terminal's ground follows the
        // Background, so any colour picked for it is kept.
        let opaque_only = !appearance::colour_range(d.row).alpha;
        let wanted = wanted
            .map(|c| if opaque_only { opaque(&c, &c) } else { c })
            .filter(|c| {
                d.row == flare_theme::named_colours::ColourRow::TermBg
                    || !crate::window_colours::same_colour(
                        c,
                        &appearance::unpicked_colour(d, ctx.prefs),
                    )
            });
        if wanted == d.pref.get(ctx.prefs) {
            return;
        }
        d.pref.set(ctx.prefs, wanted.as_deref());
    } else if let Some(state) = agent_state(row) {
        if wanted.clone().unwrap_or_default() == ctx.look.agent_colour_choice(state) {
            return;
        }
        ctx.look
            .set_agent_colour(state, wanted.as_deref().unwrap_or(""));
    }
}

/// Save changes from the theme section: the setup as Custom, with the window colours Custom keeps.
fn save_theme(ctx: &Ctx) {
    ctx.look.save_term_setup();
    set_custom_window_colours(ctx.prefs, Some(&read_window_colours(ctx.prefs)));
}

fn wall_pick(ctx: &Ctx, id: String) -> Vec<Effect> {
    // The window colour picks stay across a switch (rule 1775), so only unsaved mark colours, which a preset
    // still puts back to their defaults, ask first.
    if ctx.look.pick_needs_ask() {
        *ctx.pending_pick.borrow_mut() = Some(id.clone());
        return vec![Effect::AskThemeSwitch { to: id }];
    }
    switch_theme(ctx, &id);
    Vec::new()
}

/// A theme switch (the old Theme menu's, still sent by the headless script): the look no longer reads the theme, so
/// only the stored id moves. Removed with the theme machinery.
fn switch_theme(ctx: &Ctx, id: &str) {
    ctx.look.land_theme(id, false);
}

fn editor_set(ctx: &Ctx, key: &str, value: Option<&str>) {
    // Read at call time: two picks in one frame must not drop the first.
    let Some(mut draft) = ctx.look.draft() else {
        return;
    };
    let colour = match value {
        Some(v) => match parse_colour(v) {
            Some(c) => Some(to_stored(&c)),
            None => return,
        },
        None => None,
    };
    match key {
        "bg" => draft.bg = colour.unwrap_or(draft.bg),
        "fg" => draft.fg = colour.unwrap_or(draft.fg),
        "cursor" => draft.cursor = colour.unwrap_or(draft.cursor),
        "selection" => draft.selection = colour,
        k => {
            let Some(i) = ANSI_KEYS.iter().position(|a| *a == k) else {
                return;
            };
            // None is Escape putting back a slot the draft never set: it stays unset (rule 1743).
            draft.ansi[i] = colour;
        }
    }
    ctx.look.set_draft(Some(draft));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picker::CodeField;
    use crate::rows::{
        APP_OPTIONS, DIAGNOSTICS_OPTIONS, DICTATION_OPTIONS, HELP_OPTIONS, RowKind,
        TERMINAL_OPTIONS,
    };
    use crate::verb::FakeDiag;
    use crate::window_colours::{ACCENT, BACKGROUND, SECONDARY};
    use flare_theme::colour_contrast::AlphaRange;
    use flare_theme::named_colours::{flare_colour, named_list};
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Rig {
        prefs: PrefStore,
        look: LookStore,
        diag: FakeDiag,
        pending: RefCell<Option<String>>,
    }

    impl Rig {
        fn new() -> Self {
            let prefs = PrefStore::memory();
            Rig {
                look: LookStore::new(prefs.clone()),
                prefs,
                diag: FakeDiag::new("C:/diag", false),
                pending: RefCell::new(None),
            }
        }

        fn go(&self, ev: Event) -> Vec<Effect> {
            apply(
                &Ctx {
                    prefs: &self.prefs,
                    look: &self.look,
                    diag: &self.diag,
                    pending_pick: &self.pending,
                },
                ev,
            )
        }

        fn commit(&self, row: &str, stored: &str) {
            self.go(Event::ColourCommit {
                row: row.into(),
                stored: stored.into(),
            });
        }

        fn choose(&self, row: &str, option: &str) -> Vec<Effect> {
            self.go(Event::Choose {
                row: row.into(),
                option: option.into(),
            })
        }
    }

    const CUSTOM_JSON: &str = r##"{"bg":"#11111180","fg":"#eeeeee","cursor":"#ffffff","ansi":{}}"##;

    /// Rule 1404: the quick view's switch is refused with horizontal tabs, so a press that slips past the greyed row
    /// never changes the stored choice.
    #[test]
    fn the_quick_view_switch_changes_only_with_vertical_tabs() {
        use crate::tab_layout::{TabLayout, set_tab_layout};
        let r = Rig::new();
        let flip = |on: bool| {
            r.go(Event::Switch {
                row: "quickview-on".into(),
                on,
            });
        };
        flip(false);
        assert!(!quick_view::quickview_on(&r.prefs));
        set_tab_layout(&r.prefs, TabLayout::Horizontal);
        flip(true);
        assert!(
            !quick_view::quickview_on(&r.prefs),
            "refused while horizontal"
        );
        set_tab_layout(&r.prefs, TabLayout::Vertical);
        flip(true);
        assert!(quick_view::quickview_on(&r.prefs));
    }

    /// Rule 1807: every named colour of every Colours row is stored at once as its fixed colour, and the first item
    /// (Flare, or Same as background) clears the row.
    #[test]
    fn a_named_pick_stores_its_fixed_colour_and_the_first_item_clears_it() {
        let r = Rig::new();
        for d in appearance::COLOUR_ROWS.iter() {
            for n in named_list(d.row) {
                assert!(r.choose(d.id, n.id).is_empty());
                assert_eq!(
                    d.pref.get(&r.prefs),
                    Some(n.hex.clone()),
                    "{} {}",
                    d.id,
                    n.id
                );
            }
            r.choose(d.id, appearance::first_item(d).0);
            assert_eq!(d.pref.get(&r.prefs), None, "{} cleared", d.id);
        }
    }

    /// Rule 1807: Custom opens the full picker on that row and writes nothing; an unknown id writes nothing.
    #[test]
    fn custom_opens_the_picker_and_writes_nothing() {
        let r = Rig::new();
        for d in appearance::COLOUR_ROWS.iter() {
            assert_eq!(
                r.choose(d.id, appearance::CUSTOM_ID),
                vec![Effect::OpenColourPicker {
                    row: d.id.to_string()
                }]
            );
            r.choose(d.id, "no-such-colour");
            assert_eq!(d.pref.get(&r.prefs), None, "{}", d.id);
        }
    }

    /// Rule 1807: Reset all clears every colour of its own card and leaves the other card alone.
    #[test]
    fn reset_all_clears_only_its_card() {
        let r = Rig::new();
        for d in appearance::COLOUR_ROWS.iter() {
            let first = named_list(d.row).remove(0);
            r.choose(d.id, first.id);
            assert!(d.pref.get(&r.prefs).is_some(), "{}", d.id);
        }
        r.go(Event::ResetAll {
            card: appearance::TERM_CARD.into(),
        });
        for d in appearance::COLOUR_ROWS.iter() {
            assert_eq!(
                d.pref.get(&r.prefs).is_some(),
                d.card == appearance::WINDOW_CARD,
                "{}",
                d.id
            );
        }
        r.go(Event::ResetAll {
            card: appearance::WINDOW_CARD.into(),
        });
        assert!(
            appearance::COLOUR_ROWS
                .iter()
                .all(|d| d.pref.get(&r.prefs).is_none())
        );
    }

    /// Rule 1807: a pick equal to Flare's own colour is no pick, only the accent keeps an alpha, and the terminal's
    /// ground keeps any colour (unpicked it follows the Background, so Flare's grey there is a real pick).
    #[test]
    fn a_pick_of_flares_own_colour_is_no_pick_and_only_the_accent_keeps_alpha() {
        let r = Rig::new();
        r.commit(
            "window-secondary",
            &flare_colour(flare_theme::named_colours::ColourRow::Secondary),
        );
        assert_eq!(SECONDARY.get(&r.prefs), None);
        r.commit("window-background", "#22334480");
        assert_eq!(BACKGROUND.get(&r.prefs).as_deref(), Some("#223344"));
        r.commit("term-red", "#aa000080");
        assert_eq!(
            crate::window_colours::TERM_RED.get(&r.prefs).as_deref(),
            Some("#aa0000")
        );
        r.commit("window-accent", "#11223380");
        assert_eq!(ACCENT.get(&r.prefs).as_deref(), Some("#11223380"));
        r.commit(
            "term-bg",
            &flare_colour(flare_theme::named_colours::ColourRow::Background),
        );
        assert!(crate::window_colours::TERM_BG.get(&r.prefs).is_some());
    }

    /// Rule 1807: a pick is dropped only when it equals what the row paints unpicked. With an accent picked the
    /// caret wears it, so Flare's own orange picked for the Cursor is a real pick and is kept; the accent's blue
    /// picked for it is no pick.
    #[test]
    fn a_cursor_pick_of_flares_orange_is_kept_while_the_caret_follows_a_picked_accent() {
        use flare_theme::named_colours::ColourRow;
        let r = Rig::new();
        r.commit("window-accent", "#4a9ff5");
        let orange = flare_colour(ColourRow::Cursor);
        r.commit("term-cursor", &orange);
        assert_eq!(
            crate::window_colours::TERM_CURSOR.get(&r.prefs).as_deref(),
            Some(orange.as_str())
        );
        r.commit("term-cursor", "#4a9ff5");
        assert_eq!(crate::window_colours::TERM_CURSOR.get(&r.prefs), None);
    }

    #[test]
    fn the_editor_opens_on_an_opaque_ground() {
        let r = Rig::new();
        r.prefs.set(crate::custom_theme::CUSTOM_KEY, CUSTOM_JSON);
        r.look.set_theme_id("custom");
        r.go(Event::WallEdit {
            id: "custom".into(),
        });
        assert_eq!(r.look.draft().expect("draft").bg, "#111111");
    }

    #[test]
    fn colour_commit_rules_through_the_action() {
        let r = Rig::new();
        let range = AlphaRange::default();
        let counter = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&counter);
        let _sub = ACCENT.on_change(&r.prefs, move || {
            c2.fetch_add(1, Ordering::SeqCst);
        });
        let typed = |text: Option<&str>| {
            let mut f = CodeField::default();
            if let Some(t) = text {
                f.edit(t);
            }
            f.commit("#336699", &range)
        };
        // Nothing typed, the same colour, junk: the field commits nothing, so nothing is written.
        for draft in [None, Some("#336699"), Some("zzz")] {
            if let Some(s) = typed(draft) {
                r.commit("window-accent", &s);
            }
        }
        r.commit("window-accent", "zzz");
        assert_eq!(ACCENT.get(&r.prefs), None);
        assert_eq!(counter.load(Ordering::SeqCst), 0);
        let s = typed(Some("123")).expect("a new colour");
        r.commit("window-accent", &s);
        assert_eq!(s, "#112233");
        assert_eq!(ACCENT.get(&r.prefs).as_deref(), Some("#112233"));
    }

    #[test]
    fn committing_what_is_already_stored_writes_and_notifies_nothing() {
        let r = Rig::new();
        r.commit("window-secondary", "#445566");
        let n = Arc::new(AtomicUsize::new(0));
        let n2 = Arc::clone(&n);
        let _s = SECONDARY.on_change(&r.prefs, move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        let n3 = Arc::clone(&n);
        let _a = ACCENT.on_change(&r.prefs, move || {
            n3.fetch_add(1, Ordering::SeqCst);
        });
        r.commit("window-secondary", "#445566");
        r.go(Event::ColourRevert {
            row: "window-accent".into(),
            to: None,
        });
        r.go(Event::Reset {
            row: "window-accent".into(),
        });
        assert_eq!(n.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn two_editor_picks_in_one_frame_keep_both() {
        let r = Rig::new();
        r.go(Event::WallEdit {
            id: "dracula".into(),
        });
        r.go(Event::EditorSet {
            key: "bg".into(),
            value: Some("#010203".into()),
        });
        r.go(Event::EditorSet {
            key: "fg".into(),
            value: Some("#fafafa".into()),
        });
        r.go(Event::EditorSet {
            key: ANSI_KEYS[1].into(),
            value: None,
        });
        let d = r.look.draft().expect("draft");
        assert_eq!(d.bg, "#010203");
        assert_eq!(d.fg, "#fafafa");
        assert_eq!(d.ansi[1], None, "an unset slot stays unset (rule 1743)");
        r.go(Event::EditorCancel);
        assert!(r.look.draft().is_none());
    }

    #[test]
    fn help_off_stores_zero() {
        let r = Rig::new();
        r.go(Event::Switch {
            row: "help-enabled".into(),
            on: false,
        });
        assert_eq!(r.prefs.get(help_prefs::ENABLED_KEY).as_deref(), Some("0"));
        assert!(!help_prefs::help_enabled(&r.prefs));
    }

    #[test]
    fn the_caret_list_and_switch_write_their_keys() {
        let r = Rig::new();
        r.go(Event::Choose {
            row: "term-caret".into(),
            option: "bar".into(),
        });
        assert_eq!(r.prefs.get("flare.term.caretShape").as_deref(), Some("bar"));
        r.go(Event::Choose {
            row: "term-caret".into(),
            option: "beam".into(),
        });
        assert_eq!(
            r.prefs.get("flare.term.caretShape").as_deref(),
            Some("block")
        );
        r.go(Event::Switch {
            row: "term-caret-blink".into(),
            on: false,
        });
        assert_eq!(r.prefs.get("flare.term.caretBlink").as_deref(), Some("0"));
    }

    #[test]
    fn every_switch_row_id_has_a_writer() {
        let r = Rig::new();
        let tables = [
            &TERMINAL_OPTIONS[..],
            &DICTATION_OPTIONS[..],
            &HELP_OPTIONS[..],
            &DIAGNOSTICS_OPTIONS[..],
            &APP_OPTIONS[..],
        ];
        let mut seen = 0;
        for def in tables
            .into_iter()
            .flatten()
            .filter(|d| d.kind == RowKind::Switch)
        {
            // The Computer sharing switch is the app's (rule 1252): it is saved once the OS setup finished.
            if def.id.starts_with("dictation-")
                || def.id == "explorer-verb"
                || def.id == "diag-verbose"
                || def.id == "machines-sharing"
                // The AIs in the quick view write one list (`set_ai_shown`), tested in `quick_view`.
                || def.id.starts_with("quickview-ai-")
            {
                continue;
            }
            seen += 1;
            r.go(Event::Switch {
                row: def.id.into(),
                on: false,
            });
            assert_eq!(r.prefs.get(def.keys[0]).as_deref(), Some("0"), "{}", def.id);
        }
        assert!(seen >= 8);
        assert_eq!(
            r.go(Event::Switch {
                row: "explorer-verb".into(),
                on: false
            }),
            vec![Effect::SetVerb(false)]
        );
    }

    #[test]
    fn use_home_clears_the_folder_and_choose_asks_for_a_picker() {
        let r = Rig::new();
        folder_picked(&r.prefs, Some(PathBuf::from("C:/work")));
        assert_eq!(new_tab::new_tab_folder(&r.prefs), "C:/work");
        folder_picked(&r.prefs, None);
        assert_eq!(new_tab::new_tab_folder(&r.prefs), "C:/work");
        r.go(Event::Button {
            row: "newtab-mode".into(),
            button: "use-home".into(),
        });
        assert_eq!(new_tab::new_tab_folder(&r.prefs), "");
        assert_eq!(
            r.go(Event::Button {
                row: "newtab-mode".into(),
                button: "choose-folder".into()
            }),
            vec![Effect::PickFolder]
        );
    }

    /// Rule 1470: the stepper's number is stored clamped to 1..=30.
    #[test]
    fn the_recent_folder_count_is_stored_clamped() {
        let r = Rig::new();
        assert_eq!(new_tab::recent_shown(&r.prefs), 5);
        for (sent, kept) in [(12, 12), (0, 1), (31, 30), (30, 30), (1, 1)] {
            r.go(Event::Slide {
                row: "recent-shown".into(),
                value: sent,
            });
            assert_eq!(new_tab::recent_shown(&r.prefs), kept, "sent {sent}");
        }
        r.go(Event::Switch {
            row: "recent-hide-open".into(),
            on: true,
        });
        assert!(new_tab::hide_open_folders(&r.prefs));
    }

    #[test]
    fn verbose_shows_the_value_the_backend_returns() {
        let r = Rig::new();
        let fx = r.go(Event::Switch {
            row: "diag-verbose".into(),
            on: true,
        });
        assert_eq!(fx, vec![Effect::Rebuild]);
        assert!(r.diag.verbose());
        assert_eq!(
            r.go(Event::Button {
                row: "diag-folder".into(),
                button: "open".into()
            }),
            vec![Effect::OpenDiagFolder]
        );
    }

    #[test]
    fn mark_asks_the_log_once() {
        let r = Rig::new();
        let fx = r.go(Event::Button {
            row: "diag-mark".into(),
            button: "mark".into(),
        });
        assert_eq!(fx, vec![Effect::Marked]);
        assert_eq!(r.diag.marks(), 1);
    }

    #[test]
    fn this_file_defines_no_setter_of_its_own() {
        let src = include_str!("actions.rs");
        let code = src.split("#[cfg(test)]").next().expect("code part");
        for bad in [
            "prefs.set(",
            "prefs.remove(",
            "s.set(",
            ".set(\"flare.",
            ".remove(\"flare.",
            "\"flare.",
        ] {
            assert!(!code.contains(bad), "found {bad}");
        }
    }
}
