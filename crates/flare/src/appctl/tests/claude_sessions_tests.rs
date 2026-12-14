//! The tab menu's "Claude sessions" rows (rules 1380 to 1382) in the real window controller: fake shells, the agent's
//! title and hook signals as Claude prints them, the menu picked through `menu_picked`, the busy question answered
//! through the dialog's own callbacks, and the keys read back from what each fake shell was sent.

use slint::Model;

use super::*;
use crate::claude_sessions::{
    COMPACT_LATER, COMPACT_TAB, END_TAB, ENTER_AFTER_MS, GROUP, INTERRUPT_SETTLE_MS, START_TAB,
};

const SID: &str = "5a1d0c2e-1111-4222-8333-94445555a666";

fn written(f: &Fx, cwd: &str) -> String {
    String::from_utf8_lossy(&f.made_with(cwd)[0].written()).into_owned()
}

fn id_of(f: &Fx, cwd: &str) -> String {
    let i = f.cwds().iter().position(|c| c == cwd).expect("a tab there");
    f.ids()[i].clone()
}

/// The shell of `cwd` printed its prompt (Flare's prompt hook reports the folder: OSC 7 for a Mac folder, which OSC 9;9
/// does not take).
fn prompt(f: &Fx, cwd: &str) {
    let before = f.ctl.borrow().hub.prompts_seen(&id_of(f, cwd));
    if cwd.starts_with('/') {
        f.say(cwd, &format!("\x1b]7;file://{cwd}\x07"));
    } else {
        f.say(cwd, &format!("\x1b]9;9;{cwd}\x07"));
    }
    f.pump_until("the prompt report", |f| {
        f.ctl.borrow().hub.prompts_seen(&id_of(f, cwd)) > before
    });
}

/// A plain shell at its prompt the poll has looked at: no agent.
fn plain_shell(f: &Fx, cwd: &str) -> String {
    let id = id_of(f, cwd);
    f.ctl.borrow().hub.queue_poll_answer(&id, false, None);
    f.ctl.borrow_mut().host_wake();
    prompt(f, cwd);
    assert!(f.ctl.borrow().hub.polled(&id));
    id
}

/// Claude draws its prompt box holding `text`, as it does at rest and after each key.
fn boxed(f: &Fx, cwd: &str, text: &str) {
    let id = id_of(f, cwd);
    let rule = "\u{2500}".repeat(40);
    f.say(
        cwd,
        &format!("\r\n{rule}\r\n\u{276f} {text}\r\n{rule}\r\n  auto mode on"),
    );
    let want = text.to_string();
    f.pump_until("the box", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        flare_agent::question::prompt_text(&h.typed_tail(flare_agent::indicator::SCREEN_TAIL_ROWS))
            == Some(want.clone())
    });
}

/// Claude idle in `cwd`, its session named by its hooks, its prompt box empty.
fn idle_claude(f: &Fx, cwd: &str) -> String {
    let id = f.claude_in(cwd);
    boxed(f, cwd, "");
    f.say(
        cwd,
        &format!("\x1b]777;flare-agent;state=done;session={SID}\x07"),
    );
    f.pump_until("the session", |f| {
        f.ctl.borrow().hub.last_claude_session(&id) == Some(SID)
    });
    f.pump_until("idle", |f| !f.ctl.borrow().hub.working(&id));
    id
}

fn working(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    f.say(cwd, OSC_WORKING);
    f.pump_until("working", |f| f.ctl.borrow().hub.working(&id));
}

fn rests(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    f.say(cwd, OSC_DONE);
    f.pump_until("at rest", |f| !f.ctl.borrow().hub.working(&id));
}

/// The labels of `tab`'s menu.
fn menu_labels(f: &Fx, tab: &str) -> Vec<String> {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let rows = f.h.comp.get_menu_rows();
    let labels = (0..rows.row_count())
        .map(|i| rows.row_data(i).unwrap().label.to_string())
        .collect();
    f.ctl.borrow_mut().close_menu();
    labels
}

/// Opens `tab`'s menu and picks the row that starts with `label`.
fn pick(f: &Fx, tab: &str, label: &str) {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let rows = f.h.comp.get_menu_rows();
    let i = (0..rows.row_count())
        .find(|&i| rows.row_data(i).unwrap().label.starts_with(label))
        .unwrap_or_else(|| panic!("no row {label}"));
    f.ctl.borrow_mut().menu_picked(i32::try_from(i).unwrap());
}

/// Lets the clock run `ms` and the controller's timer body take it.
fn later(f: &Fx, ms: u64) {
    f.clock.set(f.clock.get() + ms);
    f.ctl.borrow_mut().tick();
    f.pump();
}

/// Rule 1380: this tab's row and the flyout's counts follow the tabs; nothing shows with nothing to act on.
#[test]
fn the_rows_follow_the_tabs_and_show_their_counts() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let c = plain_shell(&f, "C:\\c");
    let a = idle_claude(&f, "C:\\a");
    let labels = menu_labels(&f, &a);
    assert!(labels.iter().any(|l| l == END_TAB), "{labels:?}");
    assert!(labels.iter().any(|l| l == GROUP));
    assert!(labels.iter().any(|l| l == "End all Claude sessions (1)"));
    assert!(
        !labels.iter().any(|l| l.starts_with("Restart")),
        "{labels:?}"
    );
    assert!(labels.iter().any(|l| l == "Start Claude in all tabs (1)"));
    let labels = menu_labels(&f, &c);
    assert!(labels.iter().any(|l| l == START_TAB), "{labels:?}");
    assert!(!labels.iter().any(|l| l == END_TAB));
    // b has no prompt report yet and the poll never looked: neither row, and it is not counted.
    let b = id_of(&f, "C:\\b");
    let labels = menu_labels(&f, &b);
    assert!(!labels.iter().any(|l| l == START_TAB || l == END_TAB));
    assert_eq!(labels[0], "Close tab", "the tab's own rows stay first");
}

/// Rule 1380: with no Claude and no free shell, the flyout is not there at all.
#[test]
fn nothing_to_act_on_shows_no_row() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = id_of(&f, "C:\\a");
    let labels = menu_labels(&f, &a);
    assert!(
        !labels
            .iter()
            .any(|l| l == GROUP || l == START_TAB || l == END_TAB),
        "{labels:?}"
    );
}

/// Rule 1381: End all types "/exit" in each idle Claude, the Enter 300 ms later, and every tab stays open.
#[test]
fn end_all_types_exit_then_enter_and_keeps_every_tab() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let c = plain_shell(&f, "C:\\c");
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    pick(&f, &a, "End all Claude sessions");
    assert!(!f.h.comp.get_dialog_open(), "no question: nobody works");
    f.pump_until("the exits", |f| {
        written(f, "C:\\a") == "/exit" && written(f, "C:\\b") == "/exit"
    });
    boxed(&f, "C:\\a", "/exit");
    boxed(&f, "C:\\b", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enters", |f| {
        written(f, "C:\\a") == "/exit\r" && written(f, "C:\\b") == "/exit\r"
    });
    assert_eq!(written(&f, "C:\\c"), "", "the plain shell gets nothing");
    prompt(&f, "C:\\a");
    prompt(&f, "C:\\b");
    assert!(f.ctl.borrow().claude_running().is_empty(), "both done");
    assert_eq!(f.ids(), [a, b, c], "no tab closed");
}

/// Rule 1382: a busy Claude asks first; Cancel does nothing at all, the idle tab included.
#[test]
fn a_busy_claude_asks_and_cancel_does_nothing() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    pick(&f, &a, "End all Claude sessions");
    assert!(f.h.comp.get_dialog_open());
    assert_eq!(f.h.comp.get_dialog_title().as_str(), "1 session is working");
    assert_eq!(f.h.comp.get_dialog_alt_label().as_str(), "Wait");
    assert_eq!(f.h.comp.get_dialog_primary().as_str(), "End now");
    f.h.comp.invoke_dialog_cancel();
    assert!(!f.h.comp.get_dialog_open());
    assert_eq!(
        f.h.comp.get_dialog_alt_label().as_str(),
        "",
        "the next question has two buttons"
    );
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert_eq!(written(&f, "C:\\b"), "");
}

/// Rule 1382: Wait ends the idle one now and the busy one once it rests, with no key before that.
#[test]
fn wait_ends_the_busy_claude_once_it_rests() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    pick(&f, &a, "End all Claude sessions");
    f.h.comp.invoke_dialog_alt();
    assert!(!f.h.comp.get_dialog_open());
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    later(&f, 120_000);
    assert_eq!(written(&f, "C:\\b"), "", "nothing while it works");
    rests(&f, "C:\\b");
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    // The exit came from the terminal's drain, not the timer: the Enter still needs the timer running.
    assert!(f.ctl.borrow().timer_on, "the Enter has a timer");
    boxed(&f, "C:\\b", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("b's Enter", |f| written(f, "C:\\b") == "/exit\r");
}

/// Rule 1382: End now sends Escape to the busy Claude first, then ends it once it rests.
#[test]
fn end_now_interrupts_then_ends() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    working(&f, "C:\\a");
    pick(&f, &a, END_TAB);
    assert_eq!(f.h.comp.get_dialog_title().as_str(), "1 session is working");
    f.h.comp.invoke_dialog_confirm();
    f.pump_until("the Escape", |f| written(f, "C:\\a") == "\x1b");
    rests(&f, "C:\\a");
    later(&f, INTERRUPT_SETTLE_MS);
    f.pump_until("the exit", |f| written(f, "C:\\a") == "\x1b/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "\x1b/exit\r");
}

/// Rule 1381: Start Claude types the line in the free shell, resuming the session it last had.
#[test]
fn start_types_the_resume_line_of_the_last_session() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    let b = plain_shell(&f, "C:\\b");
    // a's Claude ends: the poll no longer finds it and its shell is back at the prompt.
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    pick(&f, &a, "Start Claude in all tabs (2)");
    f.pump_until("the lines", |f| {
        written(f, "C:\\a") == format!("claude --resume {SID}\r")
            && written(f, "C:\\b") == "claude\r"
    });
    // Typed once: the prompt is no longer fresh, so a second pick finds nothing to start.
    f.ctl.borrow_mut().host_wake();
    let labels = menu_labels(&f, &b);
    assert!(
        !labels.iter().any(|l| l.starts_with("Start Claude")),
        "{labels:?}"
    );
}

/// Rule 1381: a draft in Claude's prompt box keeps the tab: nothing is typed into it.
#[test]
fn a_draft_is_never_sent() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    // Claude's prompt box with unsent words, as it draws it.
    boxed(&f, "C:\\a", "half a thought");
    assert!(f.ctl.borrow().claude_facts(&a).draft());
    pick(&f, &a, END_TAB);
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(f.ctl.borrow().claude_running().is_empty());
}

/// Review: the shell reported its prompt after the last key (Claude quit, its mark not yet gone): "/exit" is never
/// typed into the shell.
#[test]
fn a_shell_back_at_its_prompt_gets_no_exit() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    prompt(&f, "C:\\a");
    assert!(
        f.ctl.borrow().claude_facts(&a).claude,
        "the mark is still there"
    );
    pick(&f, &a, END_TAB);
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert!(f.ctl.borrow().claude_running().is_empty());
}

/// Review: no prompt box on the screen (a picker or menu of Claude's): nothing is typed.
#[test]
fn no_prompt_box_gets_no_exit() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    // A picker fills the screen's tail: the box is no longer among the rows read.
    let picker: String = (1..=20).map(|i| format!("\r\n  {i}. a model")).collect();
    f.say("C:\\a", &format!("\r\n  Select model{picker}"));
    f.pump_until("the box gone", |f| {
        f.ctl.borrow().claude_facts(&a).prompt_box.is_none()
    });
    pick(&f, &a, END_TAB);
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Review: the Enter waits for "/exit" to show in the box; with other words there it is never pressed.
#[test]
fn the_enter_waits_for_the_echo() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    pick(&f, &a, END_TAB);
    f.pump_until("the exit", |f| written(f, "C:\\a") == "/exit");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/exit", "no echo yet: no Enter");
    boxed(&f, "C:\\a", "hi/exit");
    later(&f, crate::claude_sessions::ECHO_WAIT_MS);
    assert_eq!(written(&f, "C:\\a"), "/exit", "never sends other words");
    assert!(f.ctl.borrow().claude_running().is_empty(), "given up");
}

/// `tab`'s status line reported its context (rule 1531): a number, or null (`None`).
fn context_report(f: &Fx, tab: &str, used: Option<f64>) {
    let params = serde_json::json!({ "context": used });
    ctl_call(
        f,
        crate::ctl_app::CtlOp::UsageReport {
            tab: tab.to_string(),
            report: crate::usage_feed::Report::default(),
            context: crate::usage_feed::ContextNews::from_params(&params),
        },
    )
    .expect("the report is taken");
}

/// `tab`'s menu as (label, hint, disabled, group) rows.
fn menu_full(f: &Fx, tab: &str) -> Vec<(String, String, bool, bool)> {
    f.ctl.borrow_mut().open_tab_menu(tab, 10.0, 10.0);
    let rows = f.h.comp.get_menu_rows();
    let out = (0..rows.row_count())
        .map(|i| {
            let r = rows.row_data(i).unwrap();
            (r.label.to_string(), r.hint.to_string(), r.disabled, r.group)
        })
        .collect();
    f.ctl.borrow_mut().close_menu();
    out
}

fn compact_of(f: &Fx, tab: &str) -> Option<(String, bool)> {
    let rows = menu_full(f, tab);
    let i = rows.iter().position(|r| r.0 == COMPACT_TAB)?;
    assert_eq!(
        rows[i + 1].0,
        END_TAB,
        "Compact sits right above End: {rows:?}"
    );
    assert!(
        rows[i].3 && !rows[i + 1].3,
        "Compact opens the group, End joins it"
    );
    Some((rows[i].1.clone(), rows[i].2))
}

/// Rule 1531: a Claude tab's menu shows "Compact" with its own context as the hint, none while not known, and a null
/// report (just after a compact) forgets it; another tab's report never shows there; a plain shell and a Codex tab get
/// no row; the quick view is not drawn for a context.
#[test]
fn compact_shows_the_tabs_own_context() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c", "C:\\d"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    let c = plain_shell(&f, "C:\\c");
    let d = id_of(&f, "C:\\d");
    f.ctl
        .borrow()
        .hub
        .queue_poll_answer(&d, true, Some(flare_agent::kinds::DetectedAgent::Codex));
    f.ctl.borrow_mut().host_wake();
    f.pump_until("codex", |f| {
        f.ctl.borrow().hub.agent_kind(&d) == Some(flare_agent::kinds::DetectedAgent::Codex)
    });
    assert_eq!(
        compact_of(&f, &a),
        Some((String::new(), false)),
        "not known yet"
    );
    context_report(&f, &a, Some(62.4));
    context_report(&f, &d, Some(10.0));
    assert_eq!(compact_of(&f, &a), Some(("62%".to_string(), false)));
    assert_eq!(
        compact_of(&f, &b),
        Some((String::new(), false)),
        "a's is a's own"
    );
    assert_eq!(compact_of(&f, &c), None, "a plain shell has none");
    assert_eq!(
        compact_of(&f, &d),
        None,
        "Codex: Flare cannot read its box yet"
    );
    assert!(
        !menu_full(&f, &a)
            .iter()
            .any(|r| r.0.starts_with("Compact all")),
        "no Compact all"
    );
    context_report(&f, &a, None);
    assert_eq!(
        compact_of(&f, &a),
        Some((String::new(), false)),
        "null forgets"
    );
}

/// Rule 1531: picking Compact types "/compact" in that tab only, its Enter only once the box reads "/compact", and
/// the kept percent is forgotten; while Claude works the row is greyed with "After this turn" and a pick types nothing.
#[test]
fn compact_types_in_its_tab_only_and_waits_for_no_turn() {
    let f = fx();
    f.open_tabs(&["C:\\a", "C:\\b"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    context_report(&f, &a, Some(96.0));
    pick(&f, &a, COMPACT_TAB);
    f.pump_until("/compact", |f| written(f, "C:\\a") == "/compact");
    later(&f, ENTER_AFTER_MS);
    assert_eq!(written(&f, "C:\\a"), "/compact", "no Enter before the echo");
    boxed(&f, "C:\\a", "/compact");
    later(&f, 0);
    f.pump_until("the Enter", |f| written(f, "C:\\a") == "/compact\r");
    assert_eq!(written(&f, "C:\\b"), "", "the other tab gets nothing");
    assert!(f.ctl.borrow().claude_running().is_empty(), "done at once");
    assert_eq!(f.ctl.borrow().usage.context_of(&a), None, "no stale 96%");
    // Working: greyed, and a pick (a menu drawn before the turn began) types nothing.
    working(&f, "C:\\b");
    assert_eq!(compact_of(&f, &b), Some((COMPACT_LATER.to_string(), true)));
    pick(&f, &b, COMPACT_TAB);
    later(&f, ENTER_AFTER_MS + 1000);
    assert_eq!(written(&f, "C:\\b"), "");
    assert!(!f.h.comp.get_dialog_open(), "no busy question for Compact");
    rests(&f, "C:\\b");
    assert_eq!(compact_of(&f, &b), Some((String::new(), false)));
}

/// Rule 1531 (review): the percent is the session's: when Claude leaves the tab it is forgotten, so a later Claude
/// there shows none until its own status line reports.
#[test]
fn compact_forgets_the_context_when_claude_leaves() {
    let f = fx();
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    context_report(&f, &a, Some(88.0));
    assert_eq!(f.ctl.borrow().usage.context_of(&a), Some(88));
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    f.pump_until("forgotten", |f| {
        f.ctl.borrow().usage.context_of(&a).is_none()
    });
}

/// The accounts of the sample (Claude: the default, `3fa9c2d1` signed in, `5be0a7c4` with no login), read at start
/// through the window's own queue.
fn with_accounts(f: &Fx) -> std::sync::Arc<crate::accounts::FakeIo> {
    let io = std::sync::Arc::new(crate::accounts::FakeIo::sample(std::path::PathBuf::from(
        "prof",
    )));
    io.set_no_login("claude", "5be0a7c4");
    let post: Post = {
        let q = f.q.clone();
        Arc::new(move |m| q.lock().unwrap().push_back(m))
    };
    let hub = Rc::new(RefCell::new(crate::accounts_page::AccountsHub::new(
        io.clone(),
        post,
    )));
    f.ctl.borrow_mut().set_accounts(hub.clone());
    hub.borrow().start();
    f.pump_until("the accounts", |f| {
        f.ctl
            .borrow()
            .accounts_hub()
            .is_some_and(|h| h.borrow().signed_in("claude", "3fa9c2d1"))
    });
    io
}

fn env_var(m: &flare_term::fake::FakeState, key: &str) -> Option<String> {
    m.spec()
        .env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.clone())
}

/// Rule 1544: a switch in the quick view moves an idle Claude tab: "/exit" the safe way, then a new shell in the same
/// tab under the new account resuming the same session with `--allow-account-switch`; the tab stays and `tabs.json`
/// keeps its new account. A busy tab is never touched until it rests.
#[test]
fn a_switch_moves_each_claude_tab_once_it_rests() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b", "C:\\c"]);
    let a = idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    let c = plain_shell(&f, "C:\\c");
    working(&f, "C:\\b");
    assert_eq!(f.ctl.borrow().quick_ai(), AgentKind::Claude);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("a's Enter", |f| written(f, "C:\\a") == "/exit\r");
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let old = &f.made_with("C:\\a")[0];
    assert!(old.killed(), "the old shell ended");
    let new = &f.made_with("C:\\a")[1];
    assert!(
        env_var(new, "CLAUDE_CONFIG_DIR").is_some_and(|v| v.ends_with("3fa9c2d1")),
        "the new account"
    );
    assert_eq!(env_var(new, "FLARE_RESUME_ID").as_deref(), Some(SID));
    let line = new.spec().args.join(" ");
    assert!(line.contains("--allow-account-switch"), "{line}");
    assert!(new.written().is_empty(), "nothing typed into the new shell");
    assert_eq!(
        f.ctl.borrow().model().accounts_of(&a),
        [("claude".to_string(), "3fa9c2d1".to_string())]
    );
    // tabs.json on disk keeps it (the save runs on a worker), so a restart brings the tab back under the new account.
    f.ctl.borrow_mut().refresh();
    let i = f.cwds().iter().position(|c| c == "C:\\a").unwrap();
    let want = vec![("claude".to_string(), "3fa9c2d1".to_string())];
    f.pump_until("tabs.json", |f| {
        std::fs::read_to_string(f.dir.path().join("tabs.json")) // sync-ok: test code only
            .ok()
            .map(|raw| flare_tabs::restore::parse_tabs(&raw))
            .is_some_and(|saved| saved.tabs.get(i).is_some_and(|t| t.accounts == want))
    });
    // The busy tab and the plain shell were not touched.
    assert_eq!(written(&f, "C:\\b"), "");
    assert_eq!(written(&f, "C:\\c"), "");
    assert_eq!(f.made_with("C:\\c").len(), 1);
    later(&f, 60_000);
    assert_eq!(written(&f, "C:\\b"), "", "nothing while it works");
    rests(&f, "C:\\b");
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    let ids = f.ids();
    let at = |id: &String| ids.iter().position(|x| x == id);
    assert!(
        at(&a) < at(&b) && at(&b) < at(&c) && at(&a).is_some(),
        "no tab closed or moved in the strip: {ids:?}"
    );
}

/// Rule 1545: once "/exit" and its Enter went to Claude, a shell slow to come back still gets the new account's
/// resume when its prompt shows; and an End the person picks stands (nothing starts again after it).
#[test]
fn a_slow_exit_still_moves_and_an_end_stands() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    working(&f, "C:\\b");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("a's Enter", |f| written(f, "C:\\a") == "/exit\r");
    later(&f, crate::claude_sessions::LEAVE_WAIT_MS + 1);
    assert_eq!(
        f.made_with("C:\\a").len(),
        1,
        "not before the shell is back"
    );
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    let new = &f.made_with("C:\\a")[1];
    assert_eq!(env_var(new, "FLARE_RESUME_ID").as_deref(), Some(SID));
    // b waits for its turn to end; the person ends it from the menu meanwhile: it ends, and is not started again.
    pick(&f, &b, END_TAB);
    assert!(f.h.comp.get_dialog_open(), "b is busy: the question");
    f.h.comp.invoke_dialog_alt();
    rests(&f, "C:\\b");
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    boxed(&f, "C:\\b", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("b's Enter", |f| written(f, "C:\\b") == "/exit\r");
    prompt(&f, "C:\\b");
    later(&f, 1000);
    assert_eq!(f.made_with("C:\\b").len(), 1, "the End stands");
}

/// Rule 1544: switching back to the account a waiting tab has cancels its move; a draft in the box holds it back.
#[test]
fn back_cancels_and_a_draft_holds_the_move() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    idle_claude(&f, "C:\\b");
    working(&f, "C:\\a");
    boxed(&f, "C:\\b", "half a thought");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\b"), "", "a draft is never joined by /exit");
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    rests(&f, "C:\\a");
    boxed(&f, "C:\\b", "");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "", "back to its own account: no move");
    assert_eq!(written(&f, "C:\\b"), "");
    assert_eq!(f.sp.made().len(), 2);
}

/// Rule 1544: an account with no login takes the switch, and no tab moves to it.
#[test]
fn no_tab_moves_to_an_account_with_no_login() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    f.ctl.borrow_mut().quick_account_picked("5be0a7c4");
    f.pump();
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
    assert_eq!(
        f.ctl
            .borrow()
            .accounts_hub()
            .map(|h| h.borrow().store().active_id("claude").to_string())
            .as_deref(),
        Some("5be0a7c4"),
        "the switch itself works"
    );
}

/// Rule 1544: a tab whose Claude ended and a new one started that has not named its session yet is not moved: the
/// move never resumes the conversation the tab had before.
#[test]
fn a_new_claude_is_never_moved_onto_the_tabs_old_conversation() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    f.agent_exits(&a);
    f.say("C:\\a", "\x1b]0;\x07");
    prompt(&f, "C:\\a");
    f.pump_until("a free", |f| !f.ctl.borrow().hub.agent_here(&a));
    f.claude_in("C:\\a");
    boxed(&f, "C:\\a", "");
    assert_eq!(f.ctl.borrow().hub.last_claude_session(&a), Some(SID));
    assert_eq!(f.ctl.borrow().hub.claude_session(&a), None);
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    later(&f, 1000);
    assert_eq!(written(&f, "C:\\a"), "");
}

/// Claude of a named session draws its empty box: the session's name in the top rule (recorded, rule 1582).
fn named_box(f: &Fx, cwd: &str) {
    let id = id_of(f, cwd);
    let rule = "\u{2500}".repeat(40);
    f.say(
        cwd,
        &format!(
            "\x1b[2J\x1b[H{} fix login \u{2500}\r\n\u{276f}\u{a0}\r\n{rule}\r\n  named",
            "\u{2500}".repeat(28)
        ),
    );
    f.pump_until("the named box", |f| {
        let c = f.ctl.borrow();
        let h = c.handle_of(&id).expect("a handle");
        h.typed_tail(1) == ["  named"]
    });
}

/// Rule 1582: a Claude whose session has a name moves as any other, and "End Claude session" ends it.
#[test]
fn a_named_session_moves_and_ends() {
    let f = fx();
    with_accounts(&f);
    f.open_tabs(&["C:\\a", "C:\\b"]);
    idle_claude(&f, "C:\\a");
    let b = idle_claude(&f, "C:\\b");
    named_box(&f, "C:\\a");
    named_box(&f, "C:\\b");
    pick(&f, &b, END_TAB);
    f.pump_until("b's exit", |f| written(f, "C:\\b") == "/exit");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
}

/// Rule 1583: a tab that moved once, untouched since (its new Claude resumed by itself, nothing typed), moves again: the
/// old shell's prompt never counts as the new shell's.
#[test]
fn a_moved_tab_moves_again_with_no_key_typed_in_it() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    let a = idle_claude(&f, "C:\\a");
    f.ctl.borrow_mut().quick_account_picked("3fa9c2d1");
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    boxed(&f, "C:\\a", "/exit");
    later(&f, ENTER_AFTER_MS);
    f.pump_until("a's Enter", |f| written(f, "C:\\a") == "/exit\r");
    prompt(&f, "C:\\a");
    f.pump_until("a's new shell", |f| f.made_with("C:\\a").len() == 2);
    // The resumed Claude draws its empty box in the new shell; nobody types.
    let rule = "\u{2500}".repeat(40);
    let new = f.made_with("C:\\a")[1].clone();
    new.feed(
        format!(
            "\x1b]0;\u{2733} Claude Code\x07\r\n{rule}\r\n\u{276f} \r\n{rule}\r\n  auto mode on"
        )
        .as_bytes(),
    );
    f.ctl
        .borrow()
        .hub
        .queue_poll_answer(&a, true, Some(flare_agent::kinds::DetectedAgent::Claude));
    f.pump_until("claude again", |f| {
        let t = f.ctl.borrow().claude_facts(&a);
        t.claude && !t.busy && t.prompt_box.as_deref() == Some("")
    });
    f.ctl
        .borrow_mut()
        .quick_account_picked(crate::accounts::DEFAULT_ID);
    f.pump_until("the second exit", |_| new.written() == b"/exit");
}

/// Rules 1580 and 1581: "Add account" opens the sign-in tab; once its sign-in ended the account shows its email and
/// plan, is in use, and the open Claude tabs move to it. Before that nothing switches.
#[test]
fn an_added_account_is_in_use_once_its_sign_in_ends() {
    let f = fx_with(Opts {
        shells: Some(vec![resume_pwsh()]),
        ..Opts::default()
    });
    f.start_restore_and_wait();
    let io = with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    let before = f.ids();
    f.ctl.borrow_mut().quick_account_add();
    f.pump_until("the sign-in tab", |f| f.ids().len() == before.len() + 1);
    let at = f
        .ids()
        .iter()
        .position(|t| !before.contains(t))
        .expect("the sign-in tab");
    let home = f.cwds()[at].clone();
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    let active = || hub.borrow().store().active_id("claude").to_string();
    let new = hub.borrow().store().claude.list.last().unwrap().id.clone();
    later(&f, 1000);
    assert_eq!(active(), crate::accounts::DEFAULT_ID, "still signing in");
    io.set_read("claude", &new, "new@example.com", "Max 5x");
    io.set_status("claude", &new, crate::accounts::Status::SignedIn);
    prompt(&f, &home);
    f.pump_until("the switch", |_| active() == new);
    let info = hub.borrow().info();
    let row = info.rows.iter().find(|r| r.id == new).expect("its row");
    assert_eq!(
        (row.email.as_str(), row.plan.as_str()),
        ("new@example.com", "Max 5x")
    );
    f.pump_until("a's exit", |f| written(f, "C:\\a") == "/exit");
    crate::accounts::set_active_dir("claude", None);
}

/// Rule 1580: the sign-in tab closed with no login: the account was read, and the account in use stays.
#[test]
fn a_closed_sign_in_tab_with_no_login_switches_nothing() {
    let f = fx();
    let io = with_accounts(&f);
    f.open_tabs(&["C:\\a"]);
    idle_claude(&f, "C:\\a");
    let before = f.ids();
    f.ctl.borrow_mut().quick_account_add();
    f.pump_until("the sign-in tab", |f| f.ids().len() == before.len() + 1);
    let tab = f.ids().into_iter().find(|t| !before.contains(t)).unwrap();
    let hub = f.ctl.borrow().accounts_hub().expect("the accounts");
    let new = hub.borrow().store().claude.list.last().unwrap().id.clone();
    f.ctl.borrow_mut().close_now(&tab);
    f.pump_until("the last read", |_| !hub.borrow().signing_in());
    assert!(io.calls().contains(&format!("read claude {new}")));
    assert_eq!(
        hub.borrow().store().active_id("claude"),
        crate::accounts::DEFAULT_ID
    );
    assert_eq!(written(&f, "C:\\a"), "");
}
