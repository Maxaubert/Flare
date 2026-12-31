//! The person's notes on the changes, inside the window controller with a fake shell: typed at the agent's empty prompt as
//! one text, never submitted; refused in plain words, with the notes kept, when they could answer a question, join a
//! draft or run as a command; and kept per tab until they are sent, removed or the tab closes.

use std::path::Path;

use flare_convo::view::{FileDiff, RowKind, row};
use flare_surfaces::PanelKind;
use flare_term::prompt_keys::{BoxLine, BoxScreen};

use super::*;
use crate::ask_agent::{
    NOTE_NO_AGENT, NOTE_PROMPT_NOT_EMPTY, NOTE_PROMPT_UNREAD, NOTE_QUESTION_UP,
};
use crate::convo_ctl::{GitAnswer, Source};
use crate::git_review::{GitFile, GitList, State};

const FILE: &str = "src/a.rs";

/// Short enough for a terminal beside an open panel.
fn rule() -> String {
    "\u{2500}".repeat(24)
}

/// A live tab whose panel may read a conversation: from an empty folder, never the profile's.
fn window() -> (Fx, Arc<TermHandle>, Arc<flare_term::fake::FakeState>) {
    let (f, h, shell) = live(Opts::default());
    let dir = f.dir.path().join("claude");
    f.ctl.borrow_mut().set_convo_claude_dir(Some(dir));
    (f, h, shell)
}

/// Claude's prompt box with its caret after `first`, the first row between the rules. Drawn over what was there, as
/// Claude draws: `CSI 2J` would push the old box into the scrollback, where the question watch still reads it.
fn draw(h: &TermHandle, top: &str, first: &str) {
    let bottom = rule();
    feed(
        h,
        &format!("\x1b[H\x1b[J{top}\r\n{first}\x1b[7m \x1b[0m\r\n{bottom}\r\n  auto mode on"),
    );
}

/// Claude at its empty prompt, which takes a bracketed paste.
fn at_prompt(f: &Fx, h: &TermHandle) -> String {
    let tab = f.claude_in("C:\\a");
    feed(h, "\x1b[?2004h");
    empty_box(h);
    tab
}

/// Drawn again before each send: opening the panel gives the terminal another width.
fn empty_box(h: &TermHandle) {
    draw(h, &rule(), "\u{276f}\u{a0}");
}

/// The Changes panel of `tab` shows the diff of [`FILE`]: a header, then the lines 7 and 8, both new.
fn show_diff(f: &Fx, tab: &str) {
    let mut c = f.ctl.borrow_mut();
    if c.panels.open_convo_kind(tab).is_none() {
        assert!(c.open_convo_panel(tab, PanelKind::Changes));
    }
    c.convo.set_source(tab, Source::Uncommitted);
    c.refresh();
    let generation = c.convo.git_ask(tab).expect("an open panel").generation;
    let list = GitList {
        top: PathBuf::from("repo"),
        base: None,
        files: vec![GitFile {
            path: FILE.into(),
            state: State::NotStaged,
            added: Some(2),
            removed: None,
            on_disk: true,
            skip: None,
        }],
        total: 1,
        cut: false,
    };
    c.convo.on_git(
        tab,
        generation,
        GitAnswer {
            list: Some(Ok(Arc::new(list))),
            file: None,
        },
    );
    c.convo.select(tab, Some(FILE.into()));
    let diff = FileDiff {
        rows: vec![
            row(RowKind::Header, 0, 0, "Lines 7 to 8"),
            row(RowKind::Added, 0, 7, "one"),
            row(RowKind::Added, 0, 8, "/exit\x1b[201~\r"),
        ],
        truncated: false,
    };
    c.convo.on_git(
        tab,
        generation,
        GitAnswer {
            list: None,
            file: Some((FILE.into(), diff)),
        },
    );
}

/// The person writes `text` on row `at` of the diff.
fn add(f: &Fx, tab: &str, at: usize, text: &str) {
    show_diff(f, tab);
    assert!(f.ctl.borrow_mut().review_note_add(at, at, text));
}

fn send(f: &Fx) {
    f.ctl.borrow_mut().review_send();
    f.pump();
}

fn kept(f: &Fx, tab: &str) -> Vec<String> {
    let c = f.ctl.borrow();
    c.convo
        .notes(tab)
        .iter()
        .map(|n| n.text().to_string())
        .collect()
}

/// The words over the terminal, which are then taken away.
fn said(f: &Fx) -> String {
    let words = f.h.comp.get_ask_note().to_string();
    f.h.comp.set_ask_note("".into());
    words
}

/// All that the shell got, after time for more to come.
fn settled(f: &Fx, shell: &flare_term::fake::FakeState) -> String {
    std::thread::sleep(Duration::from_millis(60)); // sync-ok: test code only
    f.pump();
    f.drain_writes();
    String::from_utf8(shell.written()).expect("text")
}

#[test]
fn notes_arrive_as_one_paste_with_nothing_after_it_and_then_they_are_gone() {
    let (f, h, shell) = window();
    let tab = at_prompt(&f, &h);
    add(&f, &tab, 1, "why?");
    add(&f, &tab, 2, "not here");
    empty_box(&h);
    send(&f);
    let want = "\x1b[200~Review notes on the changes:\r\
                1. src/a.rs, line 7:\r> +one\rNote: why?\r\
                2. src/a.rs, line 8:\r> +/exit\u{241b}[201~\u{240d}\rNote: not here\x1b[201~";
    until_written(&shell, |w| w.len() >= want.len());
    assert_eq!(settled(&f, &shell), want, "once, and no Enter");
    assert_eq!(said(&f), "");
    assert!(kept(&f, &tab).is_empty());
    // Again, with nothing to send.
    empty_box(&h);
    send(&f);
    assert_eq!(settled(&f, &shell), want);
    assert_eq!(said(&f), "");
}

#[test]
fn without_bracketed_paste_the_notes_are_one_line_and_no_enter_is_written() {
    let (f, h, shell) = window();
    let tab = at_prompt(&f, &h);
    feed(&h, "\x1b[?2004l");
    add(&f, &tab, 1, "why?");
    empty_box(&h);
    send(&f);
    let want = "Review notes on the changes: 1. src/a.rs, line 7: > +one Note: why?";
    until_written(&shell, |w| w.len() >= want.len());
    assert_eq!(settled(&f, &shell), want);
}

#[test]
fn a_prompt_that_is_not_empty_or_cannot_be_read_gets_nothing_and_the_notes_stay() {
    let (f, h, shell) = window();
    let tab = at_prompt(&f, &h);
    add(&f, &tab, 1, "why?");
    let tall = format!(
        "\u{2500}\u{2500}\u{2500} \u{2191} 16 more {}",
        "\u{2500}".repeat(10)
    );
    let flat = rule();
    for (what, top, first, why) in [
        (
            "a draft",
            &flat,
            "\u{276f}\u{a0}hello",
            NOTE_PROMPT_NOT_EMPTY,
        ),
        ("a shell", &flat, "!\u{a0}", NOTE_PROMPT_NOT_EMPTY),
        ("rows out of sight", &tall, "  ", NOTE_PROMPT_NOT_EMPTY),
        ("no prompt mark", &flat, "\u{2610} ", NOTE_PROMPT_UNREAD),
    ] {
        draw(&h, top, first);
        send(&f);
        assert_eq!(said(&f), why, "{what}");
        assert_eq!(kept(&f, &tab), ["why?"], "{what}");
    }
    feed(&h, "\x1b[H\x1b[Jno box at all");
    send(&f);
    assert_eq!(said(&f), NOTE_PROMPT_UNREAD);
    assert_eq!(settled(&f, &shell), "", "nothing was written");
    // The same notes go once the prompt is empty.
    empty_box(&h);
    send(&f);
    assert_eq!(said(&f), "");
    assert!(kept(&f, &tab).is_empty());
}

#[test]
fn a_question_or_no_agent_gets_nothing_and_the_notes_stay() {
    let (f, h, shell) = window();
    let tab = f.ctl.borrow().front_id().unwrap();
    // A plain shell, whatever is on its screen.
    add(&f, &tab, 1, "why?");
    empty_box(&h);
    send(&f);
    assert_eq!(said(&f), NOTE_NO_AGENT);
    assert_eq!(kept(&f, &tab), ["why?"]);
    at_prompt(&f, &h);
    feed(
        &h,
        "\x1b[H\x1b[J Do you want to proceed?\r\n \u{276f} 1. Yes\r\n   2. No",
    );
    send(&f);
    assert_eq!(said(&f), NOTE_QUESTION_UP);
    assert_eq!(kept(&f, &tab), ["why?"]);
    assert_eq!(settled(&f, &shell), "", "nothing reached the question");
}

#[test]
fn a_note_that_is_refused_says_why_and_is_not_kept() {
    let (f, _h, _shell) = window();
    let tab = f.ctl.borrow().front_id().unwrap();
    show_diff(&f, &tab);
    for (at, text, why) in [
        (0, "on a header", crate::review_notes::NO_LINES),
        (9, "on no row", crate::review_notes::NO_LINES),
        (1, " ", crate::review_notes::NO_TEXT),
    ] {
        assert!(!f.ctl.borrow_mut().review_note_add(at, at, text));
        assert_eq!(said(&f), why);
    }
    assert!(kept(&f, &tab).is_empty());
}

#[test]
fn notes_outlive_the_panel_and_the_session_and_go_with_their_tab() {
    let (f, h, _shell) = window();
    let tab = at_prompt(&f, &h);
    for text in ["one", "two", "three"] {
        add(&f, &tab, 1, text);
    }
    // Another source, a closed panel, another session.
    f.ctl.borrow_mut().convo.set_source(&tab, Source::Branch);
    f.ctl.borrow_mut().refresh();
    f.h.comp.invoke_panel_close();
    f.pump();
    assert!(!f.ctl.borrow().convo.active(), "the panel is closed");
    for session in [
        "11111111-2222-4333-8444-555555555555",
        "22222222-2222-4333-8444-555555555555",
    ] {
        f.say(
            "C:\\a",
            &format!("\x1b]777;flare-agent;state=done;session={session}\x07"),
        );
        f.pump_until("the session", |f| {
            f.ctl.borrow().hub.claude_session(&tab) == Some(session)
        });
    }
    assert_eq!(kept(&f, &tab), ["one", "two", "three"]);
    // Claude cannot see them (rule 188).
    let state = f.ctl.borrow().convo.state_json(&tab).to_string();
    assert!(!state.contains("three"), "{state}");
    f.ctl.borrow_mut().review_note_remove(1);
    f.ctl.borrow_mut().review_note_remove(7);
    assert_eq!(kept(&f, &tab), ["one", "three"]);
    f.ctl.borrow_mut().close_now(&tab);
    assert!(kept(&f, &tab).is_empty());
}

#[test]
fn a_remote_tab_takes_no_notes() {
    let (f, _h, _shell) = window();
    f.ctl
        .borrow_mut()
        .on_msg(UiMsg::Machines(vec![super::app_keys_tests::mini()]));
    let tab = f.ctl.borrow_mut().open_remote("mac", "/srv/p", None, true);
    assert_eq!(f.ctl.borrow().front_id().as_ref(), Some(&tab));
    show_diff(&f, &tab);
    assert!(!f.ctl.borrow_mut().review_note_add(1, 1, "why?"));
    assert!(kept(&f, &tab).is_empty());
    // Not even one that got there another way is sent.
    f.ctl
        .borrow_mut()
        .convo
        .add_note(&tab, 1, 1, "why?")
        .unwrap();
    send(&f);
    assert_eq!(said(&f), "", "it never got as far as the agent check");
    assert_eq!(kept(&f, &tab), ["why?"]);
}

/// Rule 188: only the panel's own controls send notes. No control method, plugin call or remote call names them.
#[test]
fn no_control_method_and_no_plugin_reaches_the_notes() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in [
        "ctl_app.rs",
        "mods_ctl.rs",
        "plugin_sessions.rs",
        "remote_host.rs",
        "serve_remote.rs",
        "web_ctl.rs",
        "appctl/sessions_glue.rs",
    ] {
        let text = std::fs::read_to_string(src.join(file)).unwrap(); // sync-ok: test code only
        for name in [
            "review_send",
            "review_note_",
            "notes_text",
            "review_notes::",
        ] {
            assert!(!text.contains(name), "{file} has {name}");
        }
    }
}

fn screen(rows: &[&str], cursor: (usize, usize)) -> BoxScreen {
    BoxScreen {
        lines: rows
            .iter()
            .enumerate()
            .map(|(i, r)| BoxLine::text(i, &format!("{r:<40}")))
            .collect(),
        cols: 40,
        cursor: Some(cursor),
    }
}

#[test]
fn only_an_empty_prompt_that_can_be_read_takes_notes() {
    use super::review_glue::prompt_refusal;
    let r = rule();
    let full = Some(NOTE_PROMPT_NOT_EMPTY);
    let unread = Some(NOTE_PROMPT_UNREAD);
    let claude = AgentKind::Claude;
    let codex = AgentKind::Codex;
    let agy = AgentKind::Agy;
    for (kind, first, below, at, want) in [
        (claude, "\u{276f} ", "", (1, 2), None),
        (claude, "> ", "", (1, 2), None),
        (claude, "\u{276f} hi", "", (1, 4), full),
        // At the draft's first letter.
        (claude, "\u{276f} hi", "", (1, 2), full),
        // The other modes: a shell, and the marks the reader does not name.
        (claude, "! ", "", (1, 2), full),
        (claude, "# ", "", (1, 2), full),
        (claude, "& ", "", (1, 2), full),
        // A question's row, and a caret somewhere else.
        (claude, "\u{2610} ", "", (1, 2), unread),
        (claude, "\u{276f} ", "", (3, 0), unread),
        (codex, "\u{203a} ", "", (1, 2), None),
        (codex, "\u{203a} hi", "", (1, 4), full),
        (codex, "! ", "", (1, 2), full),
        (codex, "\u{203a} ", "  NORMAL", (1, 2), unread),
        (codex, "\u{276f} ", "", (1, 2), unread),
        (agy, "> ", "", (1, 2), None),
        (agy, "> hi", "", (1, 4), full),
        (agy, "! ", "", (1, 2), full),
    ] {
        let got = prompt_refusal(kind, &screen(&[&r, first, &r, below], at));
        assert_eq!(got, want, "{kind:?} {first:?} {below:?} {at:?}");
    }
    // A grey suggestion is not typed text.
    let mut ghost = screen(&[&r, "\u{276f} fix it", &r], (1, 2));
    for c in &mut ghost.lines[1].cells[2..] {
        c.ghost = true;
    }
    assert_eq!(prompt_refusal(claude, &ghost), None);
    // No box.
    assert_eq!(prompt_refusal(claude, &screen(&["x"], (0, 0))), unread);
}

#[test]
fn notes_for_a_chat_go_to_it_or_stay() {
    let (f, h, shell) = window();
    let tab = at_prompt(&f, &h);
    add(&f, &tab, 1, "why?");
    let before = settled(&f, &shell);
    let chat = flare_tabs::restore::ChatTab {
        agent: AgentKind::Claude,
        session: None,
    };
    assert!(f.ctl.borrow_mut().set_tab_chat(&tab, Some(chat)));
    send(&f);
    assert_eq!(said(&f), crate::agent_send::CHAT_CANNOT);
    assert_eq!(kept(&f, &tab), ["why?"]);
    assert_eq!(settled(&f, &shell), before);
    let port = Rc::new(Drafts::default());
    f.ctl.borrow_mut().chat_port = Some(port.clone());
    send(&f);
    let sent = port.0.borrow().clone();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("why?"));
    assert!(kept(&f, &tab).is_empty(), "sent, so they go");
    assert_eq!(said(&f), "");
    assert_eq!(settled(&f, &shell), before);
}

/// A chat that takes words for its message box and nothing else.
#[derive(Default)]
struct Drafts(RefCell<Vec<String>>);

impl crate::agent_send::ChatPort for Drafts {
    fn send(&self, _: &str, what: crate::agent_send::ChatSend<'_>) -> Result<(), &'static str> {
        let crate::agent_send::ChatSend::Draft(t) = what else {
            return Err("not words for the box");
        };
        self.0.borrow_mut().push(t.to_string());
        Ok(())
    }
}
