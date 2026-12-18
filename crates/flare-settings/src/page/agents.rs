//! The Agents page model (M7 Task 22).
//!
//! Sections in order: the tab marks (the indicator, then the taskbar badge; the finished, rainbow,
//! question and failed marks are always on, their switches removed 2026-12-04), Quick view (Usage
//! in the sidebar, the CPU temperature helper and one switch per AI; Claude Code had only Exact
//! status, always on since 2026-12-04, so it is no longer drawn), the mark colours
//! (three colour rows under one Save changes heading action) and Notifications. The mark colours
//! are drawn only while the indicator is Bar: the Ring marks are mono, in the tab name's ink, so
//! the three colours change nothing on them (Max, 2026-11-11: "these should be hidden if you use
//! the ring style"). The one Ring surface that still wears them is the dots on the +N button of an
//! overflowing strip; a pick made under Bar stays in force there (regression rule 1140).

use super::{
    BlockModel, Button, Control, HeadingAction, PageEnv, PageModel, RowModel, SectionModel, opts,
    plain_row, section, switch_row,
};
use crate::agent_prefs::{device_shutdown_on_quit, notify_ask_on, taskbar_badge_on};
use crate::look::{AgentColourState, AgentIndicator};
use crate::quick_view::{
    AIS, found_ais, hidden_ais, quickview_on, quickview_switch_open, shown_ais,
};
use crate::rows::{RowDef, row};
use flare_theme::colour_contrast::AlphaRange;

/// The heading's Save words, as the Appearance page's Save (`saveSetupTitle` in PT).
const SAVE_TITLE: &str = "Saves the theme and agent colours as Custom";
const SAVE_CLEAN: &str = "Nothing to save yet";

/// The subtext of each indicator choice (PT's `INDICATOR_SUB`, Ring and Bar).
const RING_SUB: &str = "One small mark at the end of the tab, in its ink.";
const BAR_SUB: &str = "A line under the tab while it works.";

/// A mark colour that is picked (PT's `OWN`).
const OWN_COLOUR: &str = "Your own colour.";

/// The Agents page id.
const PAGE_ID: &str = "agents";

/// The Agents page: marks, Claude Code, the mark colours (Bar only) and Notifications.
pub fn build(env: &PageEnv<'_>) -> PageModel {
    // Claude Code has no rows left (Exact status is always on since 2026-12-04, and Usage in the sidebar moved to
    // its own Quick view section with the provider tabs), so it is not drawn.
    let mut sections = vec![marks_section(env), quickview_section(env)];
    if mark_colours_drawn(env.look.agent_indicator()) {
        sections.push(colours_section(env));
    }
    sections.push(notify_section(env));
    if device_section_drawn() {
        sections.push(device_section(env));
    }
    PageModel {
        id: PAGE_ID,
        label: "Agents",
        sections,
    }
}

/// Whether the Mark colours section is drawn: only for the Bar indicator (`Minimal`), the same
/// reading as the indicator row. Ring marks wear the tab name's ink, never these colours. Find
/// asks the same question (`IndexEnv::mark_colours`), so it never leads to a hidden section.
pub fn mark_colours_drawn(indicator: AgentIndicator) -> bool {
    matches!(indicator, AgentIndicator::Minimal)
}

/// The table entry of a row this page draws. Every id passed here is in the tables.
fn def(id: &str) -> &'static RowDef {
    row(id).expect("the Agents page draws only rows of the tables")
}

fn marks_section(env: &PageEnv<'_>) -> SectionModel {
    let (value, sub) = match env.look.agent_indicator() {
        AgentIndicator::Minimal => ("minimal", BAR_SUB),
        _ => ("ring", RING_SUB),
    };
    let indicator = RowModel {
        sub: sub.to_string(),
        ..plain_row(
            def("agent-indicator"),
            Control::Segmented {
                value: value.to_string(),
                options: opts(&[("ring", "Ring"), ("minimal", "Bar")]),
            },
        )
    };
    let blocks = vec![
        BlockModel::Row(indicator),
        BlockModel::Row(switch_row(
            def("taskbar-badge"),
            taskbar_badge_on(env.prefs),
        )),
    ];
    section("marks", blocks)
}

/// The CPU temperature helper's row id (rule 1485). Not in the row tables: it is drawn only on a PC the helper reads
/// (an AMD CPU of family 17h to 1Ah on Windows), so Find and the row order leave it out.
pub const TEMP_HELPER_ROW: &str = "temp-helper";

/// What the app says about the helper: the row's line, its one button (id, label; none while a run is in progress)
/// and whether the line is a warning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TempHelperRow {
    pub sub: String,
    pub button: Option<(&'static str, &'static str)>,
    pub warn: bool,
}

/// "CPU temperature helper" under Usage in the sidebar: its state and Install, Update helper or Remove.
fn temp_helper_row(t: &TempHelperRow) -> RowModel {
    RowModel {
        id: TEMP_HELPER_ROW,
        icon: "chip",
        label: "CPU temperature helper".into(),
        sub: t.sub.clone(),
        warn: t.warn,
        off: false,
        tap: false,
        row_tip: String::new(),
        control: Control::None,
        reset: false,
        buttons: t
            .button
            .iter()
            .map(|(id, label)| Button {
                id,
                label: (*label).into(),
                alt: None,
                off: false,
                icon: "",
                tip: String::new(),
                warn: false,
                lead: false,
            })
            .collect(),
        logo: None,
    }
}

/// The Quick view section (provider tabs, issue #354): the switch, then one switch per AI. An AI not found on this
/// computer is greyed and says so; the last tab shown cannot be hidden (rule 1469).
fn quickview_section(env: &PageEnv<'_>) -> SectionModel {
    let found = found_ais(env.prefs);
    let hidden = hidden_ais(env.prefs);
    let found_list: Vec<String> = found
        .clone()
        .unwrap_or_else(|| AIS.iter().map(|a| a.to_string()).collect());
    let shown = shown_ais(&found_list, &hidden);
    let mut blocks = vec![BlockModel::Row(quickview_row(env.prefs))];
    // Rule 1485: the CPU temperature helper's row sits under Usage in the sidebar, on a PC the helper reads.
    if let Some(t) = &env.temp_helper {
        blocks.push(BlockModel::Row(temp_helper_row(t)));
    }
    for ai in AIS {
        let here = found_list.iter().any(|f| f == ai);
        let mut row = switch_row(def(ai_row_id(ai)), here && shown.contains(&ai));
        row.sub = if here { ai_note(ai) } else { AI_NOT_FOUND }.to_string();
        let last = shown == [ai];
        row.off = !here || last;
        row.tap &= here && !last;
        blocks.push(BlockModel::Row(row));
    }
    section("quickview", blocks)
}

/// The row of an AI's switch.
fn ai_row_id(ai: &str) -> &'static str {
    match ai {
        "codex" => "quickview-ai-codex",
        "agy" => "quickview-ai-agy",
        _ => "quickview-ai-claude",
    }
}

/// Where an AI's numbers come from, in a few words.
fn ai_note(ai: &str) -> &'static str {
    match ai {
        "codex" => "ChatGPT login found. Limits from your Codex login.",
        "agy" => "Installed. Limits via agy; hiding it restores your agy status line.",
        _ => "Signed in. Limits from your Claude login.",
    }
}

/// An AI not found on this computer.
pub const AI_NOT_FOUND: &str = "Not found on this computer.";

/// The quick view's words with vertical tabs (the sidebar holds the card).
pub const QUICKVIEW_SUB: &str =
    "Limits, CPU, RAM and more at the foot of the sidebar. Click it to choose what it shows.";
/// ...and with horizontal tabs, where there is no sidebar to hold it.
pub const QUICKVIEW_SUB_HORIZONTAL: &str =
    "Only with vertical tabs. Set Tab position to Vertical under Appearance.";

/// "Usage in the sidebar" (rule 1404): greyed and drawn off with horizontal tabs, the stored choice kept.
fn quickview_row(prefs: &crate::kv::PrefStore) -> RowModel {
    let open = quickview_switch_open(prefs);
    let mut row = switch_row(def("quickview-on"), open && quickview_on(prefs));
    row.sub = (if open {
        QUICKVIEW_SUB
    } else {
        QUICKVIEW_SUB_HORIZONTAL
    })
    .to_string();
    row.off = !open;
    row.tap &= open;
    row
}

/// The Notifications section (Surfaces stage 7): the switch for the Windows notification of a question.
fn notify_section(env: &PageEnv<'_>) -> SectionModel {
    section(
        "notify",
        vec![BlockModel::Row(switch_row(
            def("notify-ask"),
            notify_ask_on(env.prefs),
        ))],
    )
}

/// The Device panel section (device panel PR 4b, rule 1319): drawn only on macOS, where the simulator runs (open
/// check 13: a row can be macOS only; Find leaves it out elsewhere too).
pub const fn device_section_drawn() -> bool {
    cfg!(target_os = "macos")
}

/// Whether a row of the tables is drawn on this OS: every row but the Device panel's off macOS.
pub fn row_drawn_on_this_os(id: &str) -> bool {
    id != "device-shutdown" || device_section_drawn()
}

/// The Device panel section: the switch for shutting down at quit the simulators Flare booted.
fn device_section(env: &PageEnv<'_>) -> SectionModel {
    section(
        "device",
        vec![BlockModel::Row(switch_row(
            def("device-shutdown"),
            device_shutdown_on_quit(env.prefs),
        ))],
    )
}

fn colours_section(env: &PageEnv<'_>) -> SectionModel {
    let dirty = env.look.setup_state().dirty;
    let blocks = vec![
        BlockModel::Row(colour_row(env, "agent-color", AgentColourState::Working, 0)),
        BlockModel::Row(colour_row(
            env,
            "agent-done-color",
            AgentColourState::Finished,
            1,
        )),
        BlockModel::Row(colour_row(
            env,
            "agent-question-color",
            AgentColourState::Question,
            2,
        )),
    ];
    SectionModel {
        action: Some(HeadingAction {
            dirty,
            title: (if dirty { SAVE_TITLE } else { SAVE_CLEAN }).to_string(),
        }),
        ..section("colours", blocks)
    }
}

/// One mark's colour: the colour in force, and Reset while one is picked. The colour follows
/// the theme until it is picked; `index` is the position in `env.agent_colours`.
fn colour_row(env: &PageEnv<'_>, id: &str, state: AgentColourState, index: usize) -> RowModel {
    let def = def(id);
    let picked = !env.look.agent_colour_choice(state).is_empty();
    let sub = if picked { OWN_COLOUR } else { def.sub };
    RowModel {
        sub: sub.to_string(),
        reset: picked,
        ..plain_row(
            def,
            Control::Colour {
                value: env.agent_colours[index].clone(),
                range: AlphaRange::default(),
                alpha_disabled: false,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kv::PrefStore;
    use crate::look::LookStore;
    use crate::page::{DiagInfo, ThemeColours, all_row_ids, row_of};
    use crate::verb::VerbState;

    fn face(_: &str) -> String {
        String::new()
    }

    /// A page environment over the given stores; the agent colours in force are `colours`.
    fn with_env<R>(
        prefs: &PrefStore,
        look: &LookStore,
        colours: [&str; 3],
        f: impl FnOnce(&PageEnv<'_>) -> R,
    ) -> R {
        let face_of: &dyn Fn(&str) -> String = &face;
        let env = PageEnv {
            prefs,
            look,
            shells: None,
            verb: VerbState::Off,
            home: String::new(),
            version: "0.0.0".to_string(),
            copyright: String::new(),
            diag: DiagInfo {
                verbose: false,
                dir: String::new(),
            },
            diag_marked: false,
            nvidia: false,
            dictation_wired: false,
            theme_colours: ThemeColours {
                accent: String::new(),
                background: String::new(),
                secondary: String::new(),
                surface: String::new(),
            },
            agent_colours: colours.map(str::to_string),
            face_of,
            mods: None,
            machines: None,
            temp_helper: None,
            accounts: None,
        };
        f(&env)
    }

    fn fresh<R>(f: impl FnOnce(&PageEnv<'_>) -> R) -> R {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["#ff0000", "#00ff00", "#0000ff"], f)
    }

    /// A look whose indicator is Bar, so the Mark colours section is drawn.
    fn bar_look(prefs: PrefStore) -> LookStore {
        let look = LookStore::new(prefs);
        look.set_agent_indicator(AgentIndicator::Minimal);
        look
    }

    /// The row with this id on the built page.
    fn the_row(page: &PageModel, id: &str) -> RowModel {
        row_of(page, id)
            .unwrap_or_else(|| panic!("row {id} is on the page"))
            .clone()
    }

    fn section_of<'p>(page: &'p PageModel, id: &str) -> &'p SectionModel {
        page.sections
            .iter()
            .find(|s| s.id == id)
            .unwrap_or_else(|| panic!("section {id} is on the page"))
    }

    #[test]
    fn the_marks_rows_are_the_indicator_then_the_badge() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["#ff0000", "#00ff00", "#0000ff"], |env| {
            let page = build(env);
            let ids: Vec<&str> = page.sections.iter().map(|s| s.id).collect();
            let mut want = vec!["marks", "quickview", "colours", "notify"];
            if device_section_drawn() {
                want.push("device");
            }
            assert_eq!(ids, want);
            let mut rows = vec![
                "agent-indicator",
                "taskbar-badge",
                "quickview-on",
                "quickview-ai-claude",
                "quickview-ai-codex",
                "quickview-ai-agy",
                "agent-color",
                "agent-done-color",
                "agent-question-color",
                "notify-ask",
            ];
            if device_section_drawn() {
                rows.push("device-shutdown");
            }
            assert_eq!(all_row_ids(&page), rows);
        });
    }

    /// Rule 1319: on macOS the Agents page ends with the Device panel section, its one switch on by default and
    /// stored under `flare.device.shutdown_on_quit`; elsewhere the section is not drawn.
    #[test]
    fn the_device_section_ends_the_page_on_macos_only() {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            if !device_section_drawn() {
                assert!(page.sections.iter().all(|s| s.id != "device"));
                return;
            }
            assert_eq!(page.sections.last().map(|s| s.id), Some("device"));
            let row = the_row(&page, "device-shutdown");
            assert_eq!(row.control, Control::Switch { on: true });
            assert_eq!(
                def("device-shutdown").keys,
                &["flare.device.shutdown_on_quit"]
            );
        });
        crate::agent_prefs::set_device_shutdown_on_quit(&prefs, false);
        with_env(&prefs, &look, ["", "", ""], |env| {
            if device_section_drawn() {
                assert_eq!(
                    the_row(&build(env), "device-shutdown").control,
                    Control::Switch { on: false }
                );
            }
        });
    }

    #[test]
    fn the_indicator_offers_ring_and_bar_and_stores_bar_as_minimal() {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            let row = the_row(&page, "agent-indicator");
            assert_eq!(
                row.control,
                Control::Segmented {
                    value: "ring".to_string(),
                    options: opts(&[("ring", "Ring"), ("minimal", "Bar")]),
                }
            );
        });
        look.set_agent_indicator(AgentIndicator::Minimal);
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            match the_row(&page, "agent-indicator").control {
                Control::Segmented { value, .. } => assert_eq!(value, "minimal"),
                other => panic!("the indicator is a segmented control, not {other:?}"),
            }
        });
    }

    #[test]
    fn each_indicator_has_its_own_subtext() {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            assert_eq!(
                the_row(&page, "agent-indicator").sub,
                "One small mark at the end of the tab, in its ink."
            );
        });
        look.set_agent_indicator(AgentIndicator::Minimal);
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            assert_eq!(
                the_row(&page, "agent-indicator").sub,
                "A line under the tab while it works."
            );
        });
    }

    #[test]
    fn every_switch_reads_on_unless_stored_zero() {
        const SWITCHES: [&str; 1] = ["taskbar-badge"];
        for id in SWITCHES {
            let key = def(id).keys[0];
            let prefs = PrefStore::memory();
            let look = LookStore::new(PrefStore::memory());

            with_env(&prefs, &look, ["", "", ""], |env| {
                let page = build(env);
                assert_eq!(
                    the_row(&page, id).control,
                    Control::Switch { on: true },
                    "{id} is on when fresh"
                );
            });

            prefs.set(key, "0");
            with_env(&prefs, &look, ["", "", ""], |env| {
                let page = build(env);
                assert_eq!(
                    the_row(&page, id).control,
                    Control::Switch { on: false },
                    "{id} is off when stored 0"
                );
            });

            prefs.set(key, "x");
            with_env(&prefs, &look, ["", "", ""], |env| {
                let page = build(env);
                assert_eq!(
                    the_row(&page, id).control,
                    Control::Switch { on: true },
                    "{id} reads on for any value other than 0"
                );
            });
        }
    }

    /// The owner (2026-10-24): the question notification is off until it is switched on.
    #[test]
    fn the_question_notification_switch_reads_off_unless_stored_one() {
        let key = def("notify-ask").keys[0];
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        for (stored, on) in [
            (None, false),
            (Some("1"), true),
            (Some("0"), false),
            (Some("x"), false),
        ] {
            if let Some(v) = stored {
                prefs.set(key, v);
            }
            with_env(&prefs, &look, ["", "", ""], |env| {
                let page = build(env);
                assert_eq!(
                    the_row(&page, "notify-ask").control,
                    Control::Switch { on },
                    "stored {stored:?}"
                );
            });
        }
    }

    /// The owner (2026-12-04): Exact status from Claude Code is always on, so the page has no
    /// row for it. Usage in the sidebar lives in the Quick view section (provider tabs), so the
    /// Claude Code section has no rows and is not drawn.
    #[test]
    fn there_is_no_exact_status_row_and_the_quick_view_has_its_own_section() {
        let prefs = PrefStore::memory();
        prefs.set("flare.term.agentHooks", "0");
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            assert!(row_of(&page, "agent-hooks").is_none());
            assert!(page.sections.iter().all(|s| s.id != "claude"));
            assert_eq!(section_of(&page, "quickview").blocks.len(), 4);
        });
        assert!(row("agent-hooks").is_none());
    }

    /// Rule 1404: "Usage in the sidebar" opens the Quick view section (provider tabs), on by default; with horizontal
    /// tabs it is greyed, drawn off, cannot be pressed and says why, and the stored choice is kept.
    #[test]
    fn usage_in_the_sidebar_is_greyed_with_horizontal_tabs() {
        use crate::tab_layout::{TabLayout, set_tab_layout};
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            let ids: Vec<&str> = section_of(&page, "quickview")
                .blocks
                .iter()
                .filter_map(|b| match b {
                    BlockModel::Row(r) => Some(r.id),
                    _ => None,
                })
                .collect();
            assert_eq!(
                ids,
                vec![
                    "quickview-on",
                    "quickview-ai-claude",
                    "quickview-ai-codex",
                    "quickview-ai-agy"
                ]
            );
            let row = the_row(&page, "quickview-on");
            assert_eq!(row.label, "Usage in the sidebar");
            assert_eq!(row.sub, QUICKVIEW_SUB);
            assert_eq!(row.control, Control::Switch { on: true });
            assert!(row.tap && !row.off);
        });
        set_tab_layout(&prefs, TabLayout::Horizontal);
        with_env(&prefs, &look, ["", "", ""], |env| {
            let row = the_row(&build(env), "quickview-on").clone();
            assert_eq!(row.sub, QUICKVIEW_SUB_HORIZONTAL);
            assert_eq!(row.control, Control::Switch { on: false });
            assert!(row.off && !row.tap);
        });
        assert!(
            crate::quick_view::quickview_on(&prefs),
            "the stored choice is kept"
        );
    }

    #[test]
    fn the_mark_colours_save_lights_with_the_setup_but_not_with_a_window_colour_alone() {
        // One store under both, as the app has it: the window colour and the look share it.
        let prefs = PrefStore::memory();
        let look = bar_look(prefs.clone());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let action = section_of(&build(env), "colours")
                .action
                .clone()
                .expect("the Mark colours heading has a Save");
            assert!(!action.dirty);
            assert_eq!(action.title, SAVE_CLEAN);
        });

        // A picked window Background is not a setup change: the heading stays clean.
        prefs.set("flare.window.background", "#101010");
        with_env(&prefs, &look, ["", "", ""], |env| {
            let action = section_of(&build(env), "colours")
                .action
                .clone()
                .expect("a heading action");
            assert!(
                !action.dirty,
                "a window colour alone does not light this Save"
            );
        });

        // A picked mark colour is a setup change: the heading lights.
        look.set_agent_colour(AgentColourState::Working, "#22c55e");
        with_env(&prefs, &look, ["", "", ""], |env| {
            let action = section_of(&build(env), "colours")
                .action
                .clone()
                .expect("a heading action");
            assert!(action.dirty);
            assert_eq!(action.title, SAVE_TITLE);
        });
    }

    #[test]
    fn a_mark_colour_follows_the_theme_until_picked() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            let row = the_row(&page, "agent-color");
            assert!(!row.reset, "no Reset before a colour is picked");
            assert_eq!(row.sub, "Follows the accent.");
        });

        look.set_agent_colour(AgentColourState::Working, "#22c55e");
        with_env(&prefs, &look, ["#22c55e", "", ""], |env| {
            let page = build(env);
            let row = the_row(&page, "agent-color");
            assert!(row.reset, "Reset shows once a colour is picked");
            assert_eq!(row.sub, "Your own colour.");
        });
    }

    #[test]
    fn the_three_colour_rows_say_what_they_follow_and_a_picked_one_says_it_is_yours() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        let rows = [
            ("agent-color", "Agent working colour", "Follows the accent."),
            (
                "agent-done-color",
                "Agent finished colour",
                "Follows the theme green.",
            ),
            (
                "agent-question-color",
                "Agent question colour",
                "Follows the theme.",
            ),
        ];
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            for (id, label, sub) in rows {
                let row = the_row(&page, id);
                assert_eq!(row.label, label);
                assert_eq!(row.sub, sub, "{id} follows");
                assert!(!row.reset, "{id}: no Reset before a pick");
            }
        });
        look.set_agent_colour(AgentColourState::Working, "#111111");
        look.set_agent_colour(AgentColourState::Finished, "#222222");
        look.set_agent_colour(AgentColourState::Question, "#333333");
        with_env(&prefs, &look, ["#111111", "#222222", "#333333"], |env| {
            let page = build(env);
            for (id, _, _) in rows {
                let row = the_row(&page, id);
                assert_eq!(row.sub, "Your own colour.", "{id} is picked");
                assert!(row.reset, "{id}: Reset once picked");
            }
        });
    }

    #[test]
    fn the_swatch_shows_the_colour_in_force() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["#111111", "#222222", "#333333"], |env| {
            let page = build(env);
            let expected = [
                ("agent-color", "#111111"),
                ("agent-done-color", "#222222"),
                ("agent-question-color", "#333333"),
            ];
            for (id, colour) in expected {
                match the_row(&page, id).control {
                    Control::Colour { value, range, .. } => {
                        assert_eq!(value, colour, "{id} shows the colour in force");
                        assert_eq!(range, AlphaRange::default(), "full alpha range");
                    }
                    other => panic!("{id} is a colour control, not {other:?}"),
                }
            }
        });
    }

    /// Max (2026-11-11): the Mark colours are hidden with the Ring style, whose marks wear the
    /// tab name's ink. Ring is the fresh indicator.
    #[test]
    fn ring_draws_no_mark_colours_section() {
        fresh(|env| {
            let page = build(env);
            let ids: Vec<&str> = page.sections.iter().map(|s| s.id).collect();
            let mut want = vec!["marks", "quickview", "notify"];
            if device_section_drawn() {
                want.push("device");
            }
            assert_eq!(ids, want);
            for id in ["agent-color", "agent-done-color", "agent-question-color"] {
                assert!(row_of(&page, id).is_none(), "{id} is not drawn with Ring");
            }
            assert!(!mark_colours_drawn(AgentIndicator::Ring));
            assert!(!mark_colours_drawn(AgentIndicator::Off));
            assert!(!mark_colours_drawn(AgentIndicator::Full));
        });
    }

    #[test]
    fn bar_draws_the_mark_colours_with_their_save() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            let colours = section_of(&page, "colours");
            assert_eq!(colours.title, "Mark colours");
            assert_eq!(colours.blocks.len(), 3);
            let action = colours.action.clone().expect("the heading has a Save");
            assert!(!action.dirty);
            assert_eq!(action.title, SAVE_CLEAN);
        });
    }

    #[test]
    fn switching_the_indicator_hides_and_reshows_the_mark_colours() {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        let has_colours = |look: &LookStore| {
            with_env(&prefs, look, ["", "", ""], |env| {
                build(env).sections.iter().any(|s| s.id == "colours")
            })
        };
        assert!(!has_colours(&look), "Ring: hidden");
        look.set_agent_indicator(AgentIndicator::Minimal);
        assert!(has_colours(&look), "Bar: shown");
        look.set_agent_indicator(AgentIndicator::Ring);
        assert!(!has_colours(&look), "back to Ring: hidden again");
        look.set_agent_indicator(AgentIndicator::Minimal);
        assert!(has_colours(&look), "Bar again: shown again");
    }

    /// Rule 1485: the helper's row is drawn only when the app says the PC is one it reads, under Usage in the
    /// sidebar, with its one button.
    #[test]
    fn the_temp_helper_row_shows_its_state_and_one_button() {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            assert!(
                row_of(&build(env), TEMP_HELPER_ROW).is_none(),
                "not a supported PC"
            );
        });
        let r = temp_helper_row(&TempHelperRow {
            sub: "Reads the CPU's own sensor. Not installed.".into(),
            button: Some(("install", "Install")),
            warn: false,
        });
        assert_eq!(r.label, "CPU temperature helper");
        assert_eq!(r.icon, "chip");
        assert_eq!(r.buttons.len(), 1);
        assert_eq!(
            (r.buttons[0].id, r.buttons[0].label.as_str()),
            ("install", "Install")
        );
        assert!(
            r.buttons[0].tip.is_empty(),
            "a labelled button has no tooltip"
        );
        let busy = temp_helper_row(&TempHelperRow {
            sub: "Installing. Windows asks for admin rights.".into(),
            button: None,
            warn: false,
        });
        assert!(busy.buttons.is_empty());
    }

    /// Rule 1469: one switch per AI; an AI not found here is greyed and says so; the last tab shown cannot be hidden.
    #[test]
    fn the_ais_in_the_quick_view_hide_their_tabs_but_never_the_last() {
        use crate::quick_view::{hidden_ais, set_ai_shown, set_found_ais};
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        set_found_ais(&prefs, &[AIS[0], AIS[2]]);
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            let codex = the_row(&page, "quickview-ai-codex");
            assert_eq!(codex.sub, AI_NOT_FOUND);
            assert!(codex.off && !codex.tap);
            assert_eq!(codex.control, Control::Switch { on: false });
            let agy = the_row(&page, "quickview-ai-agy");
            assert!(agy.tap && !agy.off);
            assert!(agy.sub.contains("restores your agy status line"));
        });
        assert!(set_ai_shown(&prefs, "claude", false));
        assert_eq!(hidden_ais(&prefs), vec!["claude"]);
        assert!(
            !set_ai_shown(&prefs, "agy", false),
            "the last tab shown stays"
        );
        with_env(&prefs, &look, ["", "", ""], |env| {
            let agy = the_row(&build(env), "quickview-ai-agy").clone();
            assert!(agy.off && !agy.tap, "locked");
            assert_eq!(agy.control, Control::Switch { on: true });
        });
        assert!(set_ai_shown(&prefs, "claude", true));
        assert!(hidden_ais(&prefs).is_empty());
        assert!(!set_ai_shown(&prefs, "nope", false));
    }
}
