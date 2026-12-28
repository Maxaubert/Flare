//! The Agents page model (M7 Task 22).
//!
//! Sections in order: Quick view (Usage in the sidebar, the CPU temperature helper and one switch per AI; Claude Code
//! had only Exact status, always on since 2026-12-04, so it is no longer drawn), Notifications, Automatic messages, Sleep
//! and, on macOS, the Device panel. The tab marks and their colours are on the Tabs page (`page::tabs`, issue #442).

use super::{
    BlockModel, Button, Control, PageEnv, PageModel, RowModel, SectionModel, opts, plain_row,
    section, switch_row,
};
use crate::agent_prefs::{
    device_shutdown_on_quit, keep_awake_on, limit_continue_on, notify_ask_on, notify_done_on,
    notify_failed_on, notify_limit_on, pr_tell_on,
};
use crate::chat_prefs::{self, NewAgentTab};
use crate::quick_view::{AIS, found_ais, hidden_ais, quickview_on, shown_ais};
use crate::rows::{RowDef, row};

/// The Agents page id.
const PAGE_ID: &str = "agents";

/// The Agents page: the quick view, Notifications, Automatic messages, Sleep and the Device panel (macOS only).
pub fn build(env: &PageEnv<'_>) -> PageModel {
    // Claude Code has no rows left (Exact status is always on since 2026-12-04, and Usage in the sidebar moved to
    // its own Quick view section with the provider tabs), so it is not drawn.
    let mut sections = vec![quickview_section(env)];
    if chat_prefs::rows_drawn() {
        sections.push(chat_section(env));
    }
    sections.extend([
        notify_section(env),
        messages_section(env),
        sleep_section(env),
    ]);
    if device_section_drawn() {
        sections.push(device_section(env));
    }
    PageModel {
        id: PAGE_ID,
        label: "Agents",
        sections,
    }
}

/// The table entry of a row this page draws. Every id passed here is in the tables.
fn def(id: &str) -> &'static RowDef {
    row(id).expect("the Agents page draws only rows of the tables")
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

/// The quick view's words: where the card is and how to pick what it shows.
pub const QUICKVIEW_SUB: &str = "Limits plus CPU and RAM at the sidebar foot. Click it to pick.";

/// "Usage in the sidebar" (rule 1404).
fn quickview_row(prefs: &crate::kv::PrefStore) -> RowModel {
    RowModel {
        sub: QUICKVIEW_SUB.to_string(),
        ..switch_row(def("quickview-on"), quickview_on(prefs))
    }
}

/// The Chat section: the switch, then what a new agent tab opens in, greyed while the switch is off. Only in a build with
/// the chat in it.
fn chat_section(env: &PageEnv<'_>) -> SectionModel {
    let on = chat_prefs::chat_on(env.prefs);
    let mut new_tabs = plain_row(
        def("chat-new-tabs"),
        Control::Select {
            value: chat_prefs::new_agent_tab_choice(env.prefs)
                .word()
                .to_string(),
            options: opts(&[
                (NewAgentTab::Terminal.word(), "Terminal"),
                (NewAgentTab::Chat.word(), "Chat"),
            ]),
        },
    );
    new_tabs.off = !on;
    section(
        "chat",
        vec![
            BlockModel::Row(switch_row(def("chat-on"), on)),
            BlockModel::Row(new_tabs),
        ],
    )
}

/// The Notifications section: the switch for the notification of a question (Surfaces stage 7), then one for each way an
/// agent stops.
fn notify_section(env: &PageEnv<'_>) -> SectionModel {
    let rows = [
        ("notify-ask", notify_ask_on(env.prefs)),
        ("notify-done", notify_done_on(env.prefs)),
        ("notify-failed", notify_failed_on(env.prefs)),
        ("notify-limit", notify_limit_on(env.prefs)),
    ];
    section(
        "notify",
        rows.map(|(id, on)| BlockModel::Row(switch_row(def(id), on)))
            .into(),
    )
}

/// The Sleep section (rule 296): the switch that keeps the machine awake while its agents work.
fn sleep_section(env: &PageEnv<'_>) -> SectionModel {
    section(
        "sleep",
        vec![BlockModel::Row(switch_row(
            def("keep-awake"),
            keep_awake_on(env.prefs),
        ))],
    )
}

/// The Automatic messages section (owner, 2026-12-25): one switch for each message Flare may type into an agent by
/// itself.
fn messages_section(env: &PageEnv<'_>) -> SectionModel {
    section(
        "agent-messages",
        vec![
            BlockModel::Row(switch_row(
                def("agent-continue-limit"),
                limit_continue_on(env.prefs),
            )),
            BlockModel::Row(switch_row(def("agent-tell-pr"), pr_tell_on(env.prefs))),
        ],
    )
}

/// The Device panel section (device panel PR 4b, rule 1319): drawn only on macOS, where the simulator runs (open
/// check 13: a row can be macOS only; Find leaves it out elsewhere too).
pub const fn device_section_drawn() -> bool {
    cfg!(target_os = "macos")
}

/// Whether a row of the tables is drawn on this OS and in this build: every row but the Device panel's off macOS, the
/// Explorer menu's off Windows and the chat's in a build without it.
pub fn row_drawn_on_this_os(id: &str) -> bool {
    match id {
        "device-shutdown" => device_section_drawn(),
        "explorer-verb" => cfg!(windows),
        "chat-on" | "chat-new-tabs" => chat_prefs::rows_drawn(),
        _ => true,
    }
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::kv::PrefStore;
    use crate::look::AgentIndicator;
    use crate::look::LookStore;
    use crate::page::{DiagInfo, all_row_ids, row_of};
    use crate::verb::VerbState;

    fn face(_: &str) -> String {
        String::new()
    }

    /// A page environment over the given stores; the agent colours in force are `colours`.
    pub(in crate::page) fn with_env<R>(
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
            agent_colours: colours.map(str::to_string),
            face_of,
            mods: None,
            machines: None,
            temp_helper: None,
            accounts: None,
            worktrees: None,
        };
        f(&env)
    }

    pub(in crate::page) fn fresh<R>(f: impl FnOnce(&PageEnv<'_>) -> R) -> R {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["#ff0000", "#00ff00", "#0000ff"], f)
    }

    /// A look whose indicator is Bar, so the Tabs page draws its Mark colours.
    pub(in crate::page) fn bar_look(prefs: PrefStore) -> LookStore {
        let look = LookStore::new(prefs);
        look.set_agent_indicator(AgentIndicator::Minimal);
        look
    }

    /// The row with this id on the built page.
    pub(in crate::page) fn the_row(page: &PageModel, id: &str) -> RowModel {
        row_of(page, id)
            .unwrap_or_else(|| panic!("row {id} is on the page"))
            .clone()
    }

    pub(in crate::page) fn section_of<'p>(page: &'p PageModel, id: &str) -> &'p SectionModel {
        page.sections
            .iter()
            .find(|s| s.id == id)
            .unwrap_or_else(|| panic!("section {id} is on the page"))
    }

    #[test]
    fn the_page_is_the_quick_view_then_notifications_then_sleep() {
        let prefs = PrefStore::memory();
        let look = bar_look(PrefStore::memory());
        with_env(&prefs, &look, ["#ff0000", "#00ff00", "#0000ff"], |env| {
            let page = build(env);
            let ids: Vec<&str> = page.sections.iter().map(|s| s.id).collect();
            let mut want = vec!["quickview", "notify", "agent-messages", "sleep"];
            if chat_prefs::rows_drawn() {
                want.insert(1, "chat");
            }
            if device_section_drawn() {
                want.push("device");
            }
            assert_eq!(ids, want);
            let mut rows = vec![
                "quickview-on",
                "quickview-ai-claude",
                "quickview-ai-codex",
                "quickview-ai-agy",
                "notify-ask",
                "notify-done",
                "notify-failed",
                "notify-limit",
                "agent-continue-limit",
                "agent-tell-pr",
                "keep-awake",
            ];
            if device_section_drawn() {
                rows.push("device-shutdown");
            }
            if chat_prefs::rows_drawn() {
                rows.splice(4..4, ["chat-on", "chat-new-tabs"]);
            }
            assert_eq!(all_row_ids(&page), rows);
        });
    }

    /// The Chat rows are on the page and found only in a build with the `chat` feature; there, the second one waits for
    /// the first.
    #[test]
    fn the_chat_rows_follow_the_build_switch() {
        let prefs = PrefStore::memory();
        let look = LookStore::new(PrefStore::memory());
        with_env(&prefs, &look, ["", "", ""], |env| {
            let there = cfg!(feature = "chat");
            for id in ["chat-on", "chat-new-tabs"] {
                assert_eq!(row_of(&build(env), id).is_some(), there, "{id}");
                assert_eq!(row_drawn_on_this_os(id), there, "{id}");
            }
            let rows = |env: &PageEnv<'_>| {
                let mut page = build(env);
                page.sections = vec![chat_section(env)];
                (the_row(&page, "chat-on"), the_row(&page, "chat-new-tabs"))
            };
            let (on, new) = rows(env);
            assert_eq!(on.control, Control::Switch { on: false });
            assert!(new.off);
            assert!(matches!(&new.control, Control::Select { value, .. } if value == "terminal"));
            chat_prefs::set_chat_on(&prefs, true);
            chat_prefs::set_new_agent_tab_word(&prefs, "chat");
            let (on, new) = rows(env);
            assert_eq!(on.control, Control::Switch { on: true });
            assert!(!new.off);
            assert!(matches!(&new.control, Control::Select { value, .. } if value == "chat"));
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

    /// Owner, 2026-12-25: the three notifications of an agent that stopped are off until each is switched on, and a
    /// switch draws its own key only.
    #[test]
    fn the_end_notification_switches_read_off_unless_stored_one() {
        const ENDS: [&str; 3] = ["notify-done", "notify-failed", "notify-limit"];
        for id in ENDS {
            let key = def(id).keys[0];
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
                    for row in ["notify-ask", "notify-done", "notify-failed", "notify-limit"] {
                        assert_eq!(
                            the_row(&page, row).control,
                            Control::Switch {
                                on: on && row == id
                            },
                            "{key} stored {stored:?}: {row}"
                        );
                    }
                });
            }
        }
    }

    /// Rule 296 (owner, 2026-12-25): the machine is kept awake for its own agents only once the switch is on.
    #[test]
    fn the_keep_awake_switch_reads_off_unless_stored_one() {
        let key = def("keep-awake").keys[0];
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
                let row = the_row(&build(env), "keep-awake");
                assert_eq!(row.control, Control::Switch { on }, "stored {stored:?}");
                assert!(row.tap && !row.off);
            });
        }
    }

    /// Each automatic message's switch reads its own key and is drawn off unless "1" is stored.
    #[test]
    fn the_automatic_message_switches_read_off_unless_stored_one() {
        let ids = ["agent-continue-limit", "agent-tell-pr"];
        let look = LookStore::new(PrefStore::memory());
        for id in ids {
            let prefs = PrefStore::memory();
            for (stored, on) in [
                (None, false),
                (Some("1"), true),
                (Some("0"), false),
                (Some("x"), false),
            ] {
                if let Some(v) = stored {
                    prefs.set(def(id).keys[0], v);
                }
                with_env(&prefs, &look, ["", "", ""], |env| {
                    let page = build(env);
                    for row in ids {
                        assert_eq!(
                            the_row(&page, row).control,
                            Control::Switch {
                                on: on && row == id
                            },
                            "{row} with {id} stored {stored:?}"
                        );
                    }
                });
            }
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

    /// Rule 1404: "Usage in the sidebar" opens the Quick view section (provider tabs), on by default. A
    /// profile that stored horizontal tabs, which are gone (issue #355), has the same row, never a greyed one.
    #[test]
    fn usage_in_the_sidebar_can_always_be_changed() {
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
        prefs.set("flare.window.tabLayout", "horizontal");
        with_env(&prefs, &look, ["", "", ""], |env| {
            let row = the_row(&build(env), "quickview-on");
            assert_eq!(row.sub, QUICKVIEW_SUB);
            assert_eq!(row.control, Control::Switch { on: true });
            assert!(row.tap && !row.off);
        });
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
