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
    ACCENT, BACKGROUND, ColourPref, SECONDARY, SURFACE, read_window_colours,
    set_custom_window_colours, set_window_edges_word,
};

/// What the user did to a control.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Switch { row: String, on: bool },
    Choose { row: String, option: String },
    Slide { row: String, value: u32 },
    Button { row: String, button: String },
    Reset { row: String },
    ColourCommit { row: String, stored: String },
    ColourRevert { row: String, to: Option<String> },
    SaveChanges { from: SaveFrom },
    WallPick { id: String },
    WallEdit { id: String },
    EditorSet { key: String, value: Option<String> },
    EditorSave,
    EditorCancel,
    Ask { answer: AskAnswer },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveFrom {
    Theme,
    MarkColours,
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
    /// Custom in a window colour menu (theme menus, rule 1750): the full picker opens on that row.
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

fn window_pref(row: &str) -> Option<&'static ColourPref> {
    match row {
        "window-background" => Some(&BACKGROUND),
        "window-secondary" => Some(&SECONDARY),
        "window-accent" => Some(&ACCENT),
        "window-surface" => Some(&SURFACE),
        _ => None,
    }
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
        Event::SaveChanges { from } => {
            match from {
                SaveFrom::Theme => save_theme(ctx),
                SaveFrom::MarkColours => ctx.look.save_term_setup(),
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

/// A pick in a window colour menu (rule 1750): Theme clears the row's pick, a named colour stores the colour it
/// paints now, Custom asks the host for the full picker.
fn colour_menu_pick(ctx: &Ctx, row: &str, option: &str) -> Vec<Effect> {
    match option {
        "theme" => colour_write(ctx, row, None),
        "custom" => {
            return vec![Effect::OpenColourPicker {
                row: row.to_string(),
            }];
        }
        id => {
            let own = appearance::theme_colours(ctx.look, ctx.prefs);
            let ground = appearance::named_ground(ctx.look, ctx.prefs, &own);
            if let Some(v) = appearance::named_value(row, id, &ground) {
                // A name that paints the theme's own colour is no pick: the row then follows the theme.
                let same = appearance::own_of(row, &own)
                    .is_some_and(|o| crate::window_colours::same_colour(&v, o));
                colour_write(ctx, row, (!same).then_some(v.as_str()));
            }
        }
    }
    Vec::new()
}

fn choose(ctx: &Ctx, row: &str, option: &str) -> Vec<Effect> {
    let p = ctx.prefs;
    if window_pref(row).is_some() {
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
        ("theme-edit", appearance::EDIT_BUTTON) => {
            open_editor(ctx, &ctx.look.theme_id());
            Vec::new()
        }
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
    if let Some(pref) = window_pref(row) {
        let wanted = if row == "window-background" {
            wanted.map(|c| opaque(&c, &c))
        } else {
            wanted
        };
        if wanted == pref.get(ctx.prefs) {
            return;
        }
        let named = named_dependents(ctx, row);
        pref.set(ctx.prefs, wanted.as_deref());
        restore_named(ctx, named);
    } else if let Some(state) = agent_state(row) {
        if wanted.clone().unwrap_or_default() == ctx.look.agent_colour_choice(state) {
            return;
        }
        ctx.look
            .set_agent_colour(state, wanted.as_deref().unwrap_or(""));
    }
}

/// The named Secondary and Surface picks measured on the ground a write to `row` changes (rule 1757): a Background or
/// Accent write moves the ground, so each named pick is noted first and stored again on the new ground after. A pick
/// that reads as Theme is noted too, so it is cleared and follows the theme. Custom picks stay as they are.
fn named_dependents(ctx: &Ctx, row: &str) -> Vec<(&'static str, String)> {
    if row != "window-background" && row != "window-accent" {
        return Vec::new();
    }
    let own = appearance::theme_colours(ctx.look, ctx.prefs);
    let ground = appearance::named_ground(ctx.look, ctx.prefs, &own);
    [
        ("window-secondary", &SECONDARY, own.secondary.as_str()),
        ("window-surface", &SURFACE, own.surface.as_str()),
    ]
    .into_iter()
    .filter_map(|(dep, pref, own)| {
        let picked = pref.get(ctx.prefs).filter(|p| !p.is_empty())?;
        let id = appearance::colour_pick(dep, Some(&picked), own, &ground);
        (id != "custom").then_some((dep, id))
    })
    .collect()
}

/// Stores the noted named picks again on the ground in force now (rule 1757).
fn restore_named(ctx: &Ctx, named: Vec<(&'static str, String)>) {
    for (dep, id) in named {
        if id == "theme" {
            colour_write(ctx, dep, None);
        } else {
            colour_menu_pick(ctx, dep, &id);
        }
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

/// The window colour rows in the order their named colours depend on each other: an Accent tint, a Secondary and a
/// Surface are measured on the Background and Accent in force.
const COLOUR_ROWS: [&str; 4] = [
    "window-background",
    "window-accent",
    "window-secondary",
    "window-surface",
];

/// A theme switch that keeps the window colour picks (rule 1775). Each pick is read on the old theme first: one that
/// reads as Theme is cleared (it follows the theme), a named pick is stored again as that name on the new theme's
/// ground, and a Custom colour stays as set. A name that paints the new theme's own colour stores nothing.
fn switch_theme(ctx: &Ctx, id: &str) {
    let own = appearance::theme_colours(ctx.look, ctx.prefs);
    let ground = appearance::named_ground(ctx.look, ctx.prefs, &own);
    let noted: Vec<(&str, String)> = COLOUR_ROWS
        .into_iter()
        .filter_map(|row| {
            let picked = window_pref(row)?.get(ctx.prefs).filter(|p| !p.is_empty())?;
            let own = appearance::own_of(row, &own)?;
            Some((
                row,
                appearance::colour_pick(row, Some(&picked), own, &ground),
            ))
        })
        .collect();
    for (row, pick) in &noted {
        if pick == "theme"
            && let Some(pref) = window_pref(row)
        {
            pref.set(ctx.prefs, None);
        }
    }
    ctx.look.land_theme(id, false);
    for (row, pick) in noted {
        if pick != "theme" && pick != "custom" {
            store_named(ctx, row, &pick);
        }
    }
}

/// Stores a named pick on the ground in force, measured afresh (the rows before it may have just moved it). Unlike
/// `colour_menu_pick` it leaves the other rows alone: `switch_theme` stores each of them itself.
fn store_named(ctx: &Ctx, row: &str, id: &str) {
    let Some(pref) = window_pref(row) else { return };
    let own = appearance::theme_colours(ctx.look, ctx.prefs);
    let ground = appearance::named_ground(ctx.look, ctx.prefs, &own);
    let Some(v) = appearance::named_value(row, id, &ground) else {
        return;
    };
    let same =
        appearance::own_of(row, &own).is_some_and(|o| crate::window_colours::same_colour(&v, o));
    let stored = canonical_stored(Some(&v)).map(|c| {
        if row == "window-background" {
            opaque(&c, &c)
        } else {
            c
        }
    });
    pref.set(ctx.prefs, if same { None } else { stored.as_deref() });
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
    use crate::window_colours::{NO_COLOURS, custom_window_colours};
    use flare_theme::colour_contrast::AlphaRange;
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

        fn pick(&self, id: &str) -> Vec<Effect> {
            self.go(Event::WallPick { id: id.into() })
        }

        fn save(&self) {
            self.go(Event::SaveChanges {
                from: SaveFrom::Theme,
            });
        }

        fn dirty(&self) -> bool {
            appearance::save_dirty(&self.prefs, &self.look)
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

    #[test]
    fn a_picked_agent_colour_is_a_change_to_save_and_back_is_clean() {
        let r = Rig::new();
        assert!(!r.dirty());
        r.commit("agent-color", "#123456");
        assert!(r.dirty());
        r.go(Event::Reset {
            row: "agent-color".into(),
        });
        assert!(!r.dirty());
    }

    #[test]
    fn a_picked_background_never_lights_save() {
        let r = Rig::new();
        assert!(!r.look.setup_state().dirty);
        r.commit("window-background", "#223344");
        assert_eq!(BACKGROUND.get(&r.prefs).as_deref(), Some("#223344"));
        assert!(!r.look.setup_state().dirty);
    }

    #[test]
    fn a_save_keeps_the_extras_with_custom_on_an_opaque_ground_and_is_clean_after() {
        let r = Rig::new();
        r.commit("agent-color", "#123456");
        r.save();
        let c = r.look.custom().expect("saved");
        assert_eq!(c.indicator_color.as_deref(), Some("#123456"));
        assert_eq!(c.palette.bg.len(), 7);
        assert!(!r.dirty());
        r.commit("agent-color", "#654321");
        assert!(r.dirty());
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
    fn a_pick_lands_at_once_and_keeps_the_picked_window_colours() {
        let r = Rig::new();
        r.commit("window-accent", "#ff0000");
        r.save();
        assert!(!r.dirty());
        assert!(r.pick("dracula").is_empty());
        assert_eq!(r.look.theme_id(), "dracula");
        assert_eq!(ACCENT.get(&r.prefs).as_deref(), Some("#ff0000"));
    }

    fn menu(r: &Rig, row: &str, option: &str) {
        r.go(Event::Choose {
            row: row.into(),
            option: option.into(),
        });
    }

    /// The id the row's menu shows now.
    fn reads(r: &Rig, row: &str) -> String {
        let own = appearance::theme_colours(&r.look, &r.prefs);
        let ground = appearance::named_ground(&r.look, &r.prefs, &own);
        let picked = window_pref(row).and_then(|p| p.get(&r.prefs));
        let own = appearance::own_of(row, &own).expect("a colour row");
        appearance::colour_pick(row, picked.as_deref(), own, &ground)
    }

    /// Rule 1775: unsaved window picks ask nothing, and a switch keeps them.
    #[test]
    fn window_picks_over_a_switch_ask_nothing_and_stay() {
        let r = Rig::new();
        menu(&r, "window-accent", "teal");
        r.commit("window-secondary", "#123456");
        assert!(r.dirty());
        assert!(r.pick("tokyonight").is_empty(), "no question");
        assert_eq!(r.look.theme_id(), "tokyonight");
        assert_eq!(reads(&r, "window-accent"), "teal");
        assert_eq!(SECONDARY.get(&r.prefs).as_deref(), Some("#123456"));
        assert!(r.dirty(), "the kept picks still light Save changes");
    }

    /// Rule 1775: a named pick keeps its name on the new theme, with the new theme's colour.
    #[test]
    fn named_picks_are_stored_again_on_the_new_theme() {
        let r = Rig::new();
        menu(&r, "window-background", "navy");
        menu(&r, "window-accent", "plum");
        menu(&r, "window-secondary", "accent-tint");
        menu(&r, "window-surface", "raised");
        let before = read_window_colours(&r.prefs);
        r.pick("paper");
        assert_eq!(r.look.theme_id(), "paper");
        for (row, id) in [
            ("window-background", "navy"),
            ("window-accent", "plum"),
            ("window-secondary", "accent-tint"),
            ("window-surface", "raised"),
        ] {
            assert_eq!(reads(&r, row), id, "{row} keeps its name");
        }
        let after = read_window_colours(&r.prefs);
        assert_ne!(
            after.background, before.background,
            "Navy on Paper is light"
        );
        assert_ne!(
            after.surface, before.surface,
            "Raised is measured on the new Background"
        );
        assert_eq!(after.accent, before.accent, "an Accent name is one colour");
    }

    /// Rule 1775: a Custom colour stays as set, byte for byte, even under a named Background that moves.
    #[test]
    fn custom_picks_stay_as_set_across_a_switch() {
        let r = Rig::new();
        menu(&r, "window-background", "navy");
        r.commit("window-surface", "#2b3a4c");
        r.commit("window-accent", "#e0e0e0");
        r.pick("paper");
        assert_eq!(SURFACE.get(&r.prefs).as_deref(), Some("#2b3a4c"));
        assert_eq!(ACCENT.get(&r.prefs).as_deref(), Some("#e0e0e0"));
        assert_eq!(reads(&r, "window-background"), "navy");
    }

    /// Rule 1775: a named pick that is the new theme's own colour stores nothing and reads Theme; a pick that read as
    /// Theme follows the new theme.
    #[test]
    fn a_name_equal_to_the_new_themes_own_colour_reads_theme() {
        let r = Rig::new();
        r.pick("tokyonight");
        menu(&r, "window-accent", "ember");
        assert_eq!(reads(&r, "window-accent"), "ember");
        r.pick("pt-default");
        assert_eq!(ACCENT.get(&r.prefs), None, "Ember is Flare's own accent");
        assert_eq!(reads(&r, "window-accent"), "theme");
        menu(&r, "window-surface", "raised");
        r.pick("tokyonight");
        assert_eq!(reads(&r, "window-surface"), "raised");
        assert_eq!(reads(&r, "window-accent"), "theme");
    }

    #[test]
    fn a_dirty_pick_asks_and_cancel_changes_nothing() {
        let r = Rig::new();
        r.commit("agent-color", "#123456");
        let before = r.look.theme_id();
        assert_eq!(
            r.pick("dracula"),
            vec![Effect::AskThemeSwitch {
                to: "dracula".into()
            }]
        );
        r.go(Event::Ask {
            answer: AskAnswer::Cancel,
        });
        assert_eq!(r.look.theme_id(), before);
        assert!(r.pending.borrow().is_none());
        assert_eq!(
            r.look.agent_colour_choice(AgentColourState::Working),
            "#123456"
        );
    }

    #[test]
    fn ask_save_as_custom_saves_then_lands() {
        let r = Rig::new();
        r.commit("agent-color", "#123456");
        r.pick("dracula");
        r.go(Event::Ask {
            answer: AskAnswer::SaveAsCustom,
        });
        assert_eq!(
            r.look.custom().expect("saved").indicator_color.as_deref(),
            Some("#123456")
        );
        assert_eq!(r.look.theme_id(), "dracula");
    }

    /// Review #72: "save as Custom" on the way TO Custom keeps the Custom's palette.
    #[test]
    fn ask_save_as_custom_on_the_way_to_custom_keeps_the_saved_palette() {
        let r = Rig::new();
        r.pick("dracula");
        r.save();
        let saved = r.look.custom().expect("saved").palette.bg;
        r.pick("nord");
        r.commit("agent-color", "#123456");
        r.pick("custom");
        r.go(Event::Ask {
            answer: AskAnswer::SaveAsCustom,
        });
        let c = r.look.custom().expect("still saved");
        assert_eq!(
            c.palette.bg, saved,
            "the Custom's palette is not overwritten by nord's"
        );
        assert_eq!(
            c.indicator_color.as_deref(),
            Some("#123456"),
            "the setup in force is saved with it"
        );
        assert_eq!(r.look.theme_id(), "custom");
    }

    #[test]
    fn ask_discard_drops_the_unsaved_changes_and_lands() {
        let r = Rig::new();
        r.commit("agent-color", "#123456");
        r.pick("dracula");
        r.go(Event::Ask {
            answer: AskAnswer::Discard,
        });
        assert_eq!(r.look.theme_id(), "dracula");
        assert_eq!(r.look.agent_colour_choice(AgentColourState::Working), "");
        assert!(r.look.custom().is_none());
    }

    #[test]
    fn picking_custom_fills_the_rows_with_no_pick_from_its_kept_colours() {
        let r = Rig::new();
        r.commit("window-accent", "#ff0000");
        r.commit("window-secondary", "#222222");
        r.save();
        r.pick("dracula");
        assert_eq!(ACCENT.get(&r.prefs).as_deref(), Some("#ff0000"));
        menu(&r, "window-accent", "theme");
        r.commit("window-secondary", "#333333");
        r.pick("custom");
        assert_eq!(r.look.theme_id(), "custom");
        assert_eq!(
            ACCENT.get(&r.prefs).as_deref(),
            Some("#ff0000"),
            "no pick: Custom's"
        );
        assert_eq!(
            SECONDARY.get(&r.prefs).as_deref(),
            Some("#333333"),
            "a pick stays"
        );
    }

    #[test]
    fn the_editor_save_is_a_theme_pick_that_forgets_the_kept_colours() {
        let r = Rig::new();
        r.commit("window-accent", "#ff0000");
        r.save();
        r.go(Event::WallEdit {
            id: "custom".into(),
        });
        r.go(Event::EditorSet {
            key: "bg".into(),
            value: Some("#101010".into()),
        });
        r.go(Event::EditorSave);
        assert_eq!(r.look.theme_id(), "custom");
        assert_eq!(r.look.custom().expect("saved").palette.bg, "#101010");
        assert!(r.look.draft().is_none());
        assert_eq!(read_window_colours(&r.prefs), NO_COLOURS);
        assert_eq!(custom_window_colours(&r.prefs), NO_COLOURS);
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
