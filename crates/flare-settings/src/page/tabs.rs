//! The Tabs page model (issue #442): how the tabs look.
//!
//! Sections in order: the tab marks (the indicator, the agent animations, then the taskbar badge; the finished, rainbow,
//! question and failed marks are always on, their switches removed 2026-12-04), what a sidebar row shows under its name
//! (rule 1819) and the mark colours (three colour rows;
//! a pick saves at once, rule 1807). The mark colours are drawn only while the indicator is Bar: the Ring marks are mono,
//! in the tab name's ink, so the three colours change nothing on them (Max, 2026-11-11: "these should be hidden if you
//! use the ring style"). The one Ring surface that still wears them is the dots on the +N button of an overflowing strip;
//! a pick made under Bar stays in force there (regression rule 1140). Last come the git worktrees (`worktrees`).

use super::{
    BlockModel, Control, PageEnv, PageModel, RowModel, SectionModel, opts, plain_row, section,
    switch_row,
};
use crate::agent_prefs::{agent_moves_on, taskbar_badge_on};
use crate::look::{AgentColourState, AgentIndicator};
use crate::rows::{RowDef, row};
use crate::tab_layout::{TabLayout, tab_layout};
use crate::tab_line::tab_line;
use flare_theme::colour_contrast::AlphaRange;

/// The subtext of each indicator choice (PT's `INDICATOR_SUB`, Ring and Bar).
const RING_SUB: &str = "One small mark at the end of the tab.";
const BAR_SUB: &str = "A line under the tab while it works.";

/// A mark colour that is picked (PT's `OWN`).
const OWN_COLOUR: &str = "Your own colour.";

/// The Tabs page id.
const PAGE_ID: &str = "tabs";

/// The second line's subtext with horizontal tabs, where no row has one.
const LINE_SUB_HORIZONTAL: &str = "Only with vertical tabs.";

/// The Tabs page: the marks, the second line, with Bar only the marks' colours, and the git worktrees.
pub fn build(env: &PageEnv<'_>) -> PageModel {
    let mut sections = vec![marks_section(env), line_section(env)];
    if mark_colours_drawn(env.look.agent_indicator()) {
        sections.push(colours_section(env));
    }
    sections.extend(super::worktrees::sections(env.worktrees));
    PageModel {
        id: PAGE_ID,
        label: "Tabs",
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
    row(id).expect("the Tabs page draws only rows of the tables")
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
        BlockModel::Row(switch_row(def("agent-moves"), agent_moves_on(env.prefs))),
        BlockModel::Row(switch_row(
            def("taskbar-badge"),
            taskbar_badge_on(env.prefs),
        )),
    ];
    section("marks", blocks)
}

/// The second line of a sidebar row (rule 1819): greyed with horizontal tabs, the stored choice kept.
fn line_section(env: &PageEnv<'_>) -> SectionModel {
    let open = tab_layout(env.prefs) == TabLayout::Vertical;
    let mut row = plain_row(
        def("tab-line"),
        Control::Select {
            value: tab_line(env.prefs).word().to_string(),
            options: opts(&[
                ("path", "Path"),
                ("context", "Context bar"),
                ("model", "Model"),
                ("effort", "Effort"),
                ("branch", "Branch"),
                ("hidden", "Hidden"),
            ]),
        },
    );
    if !open {
        row.sub = LINE_SUB_HORIZONTAL.to_string();
    }
    row.off = !open;
    section("tab-line", vec![BlockModel::Row(row)])
}

fn colours_section(env: &PageEnv<'_>) -> SectionModel {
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
    // A pick saves at once (2026-12-21): there is no Save changes button and no Custom theme to save into.
    section("colours", blocks)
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
    use crate::page::agents::tests::{bar_look, fresh, section_of, the_row, with_env};
    use crate::page::{all_row_ids, row_of};

    #[test]
    fn the_tabs_page_holds_the_marks_and_their_colours() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["#ff0000", "#00ff00", "#0000ff"], |env| {
            let page = build(env);
            let ids: Vec<&str> = page.sections.iter().map(|s| s.id).collect();
            assert_eq!(ids, ["marks", "tab-line", "colours", "worktrees"]);
            assert_eq!(
                all_row_ids(&page),
                [
                    "agent-indicator",
                    "agent-moves",
                    "taskbar-badge",
                    "tab-line",
                    "agent-color",
                    "agent-done-color",
                    "agent-question-color",
                    "worktrees-list",
                ]
            );
        });
    }

    /// Rule 1818: the animations are off until switched on.
    #[test]
    fn the_agent_animations_switch_reads_off_unless_stored_one() {
        let key = def("agent-moves").keys[0];
        let look = LookStore::new(PrefStore::memory());
        for (stored, on) in [
            (None, false),
            (Some("1"), true),
            (Some("0"), false),
            (Some("x"), false),
        ] {
            let prefs = PrefStore::memory();
            if let Some(v) = stored {
                prefs.set(key, v);
            }
            with_env(&prefs, &look, ["", "", ""], |env| {
                let row = the_row(&build(env), "agent-moves");
                assert_eq!(row.label, "Agent animations");
                assert_eq!(row.control, Control::Switch { on }, "stored {stored:?}");
            });
        }
    }

    /// Rules 1819 and 1820: the six choices, Path first and in force; greyed with horizontal tabs, the choice kept.
    #[test]
    fn the_second_line_offers_six_choices_and_is_greyed_with_horizontal_tabs() {
        use crate::tab_layout::set_tab_layout;
        use crate::tab_line::{TabLine, set_tab_line};
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        let read = || {
            let mut got = None;
            with_env(&prefs, &look, ["", "", ""], |env| {
                let row = the_row(&build(env), "tab-line");
                let Control::Select { value, options } = &row.control else {
                    panic!("a dropdown, not {:?}", row.control);
                };
                let names: Vec<String> = options.iter().map(|o| o.name.clone()).collect();
                got = Some((value.clone(), names, row.sub.clone(), row.off));
            });
            got.expect("the row")
        };
        let (value, names, sub, off) = read();
        assert_eq!(
            names,
            ["Path", "Context bar", "Model", "Effort", "Branch", "Hidden"]
        );
        assert_eq!((value.as_str(), off), ("path", false));
        assert_eq!(sub, "Shown under each tab name.");
        set_tab_line(&prefs, TabLine::Branch);
        set_tab_layout(&prefs, TabLayout::Horizontal);
        let (value, _, sub, off) = read();
        assert_eq!((value.as_str(), off), ("branch", true));
        assert_eq!(sub, "Only with vertical tabs.");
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
                "One small mark at the end of the tab."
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

    /// Rule 1807: the Mark colours have no Save changes; a pick is stored at once and a new store reads it back.
    #[test]
    fn the_mark_colours_have_no_save_and_a_pick_is_kept_at_once() {
        let prefs = PrefStore::memory();
        let look = bar_look(prefs.clone());
        with_env(&prefs, &look, ["", "", ""], |env| {
            assert_eq!(section_of(&build(env), "colours").action, None);
        });
        let diag = crate::verb::FakeDiag::new("C:/diag", false);
        let ctx = crate::actions::Ctx {
            prefs: &prefs,
            look: &look,
            diag: &diag,
        };
        crate::actions::apply(
            &ctx,
            crate::actions::Event::ColourCommit {
                row: "agent-color".to_string(),
                stored: "#22c55e".to_string(),
            },
        );
        let again = LookStore::new(prefs.clone());
        assert_eq!(
            again.agent_colour_choice(AgentColourState::Working),
            "#22c55e"
        );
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
                "Follows the terminal green.",
            ),
            (
                "agent-question-color",
                "Agent question colour",
                "Follows the terminal colours.",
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
            assert_eq!(ids, ["marks", "tab-line", "worktrees"]);
            for id in ["agent-color", "agent-done-color", "agent-question-color"] {
                assert!(row_of(&page, id).is_none(), "{id} is not drawn with Ring");
            }
            assert!(!mark_colours_drawn(AgentIndicator::Ring));
            assert!(!mark_colours_drawn(AgentIndicator::Off));
            assert!(!mark_colours_drawn(AgentIndicator::Full));
        });
    }

    #[test]
    fn bar_draws_the_mark_colours_with_no_save() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let page = build(env);
            let colours = section_of(&page, "colours");
            assert_eq!(colours.title, "Mark colours");
            assert_eq!(colours.blocks.len(), 3);
            assert_eq!(colours.action, None, "no Save changes");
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
}
