//! The prompt reader on screens recorded from the real Codex 0.177.4 and Antigravity (agy) 1.5.30 (rule 1235;
//! `fixtures/codex_box` and `fixtures/agy_box`, made by `agent_record.rs`). That each key then does its work is proven
//! on the programs themselves, by `agent_keys.script`.

use std::time::{Duration, Instant};

use flare_agent::kinds::AgentKind;
use flare_term::emulator::Emulator;
use flare_term::prompt_keys::{
    AGY, AgentPrompt, CODEX, Unread, agent_prompt, agy_note, box_shape, read_prompt,
};

fn raw(a: &AgentPrompt, stage: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/{}_box/{stage}.raw", a.name));
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn screen(a: &AgentPrompt, stage: &str) -> Emulator {
    let mut e = Emulator::new(120, 40);
    e.feed(&raw(a, stage));
    e.release_sync_if_due(Instant::now() + Duration::from_secs(5));
    e
}

const AGENTS: [&AgentPrompt; 2] = [&CODEX, &AGY];

#[test]
fn every_recorded_box_reads_its_text_and_caret() {
    let two = "hello world\nsecond line";
    let wrapped = "aaaa bbbbbbbbb ccccccc ddddddddd eeeeee fffffffff ggggggg hhhhhhhh iiiiiiiiiii jjjjjjj kkkkkkkk \
                   lllllll mmmmmmmm nnnnnnnn";
    for a in AGENTS {
        let chip = if a.name == "codex" {
            "before [Pasted Content 2330 chars] after"
        } else {
            "before [Pasted text #1 +60 lines] after"
        };
        for (stage, text, caret) in [
            ("empty", "", 0),
            ("typed", "hello world", 11),
            ("typed-unfocused", "hello world", 11),
            ("running-typed", "hello world", 11),
            ("two-lines", two, 23),
            ("caret-inside", two, 20),
            ("wrapped", wrapped, wrapped.len()),
            ("chip", chip, 14),
            ("slash-menu", "/mod", 4),
            ("shell-typed", "ls -la", 6),
        ] {
            let s = screen(a, stage).prompt_screen();
            let t = read_prompt(a, &s)
                .unwrap_or_else(|w| panic!("{} {stage}: {w:?}; {}", a.name, box_shape(&s.lines)));
            assert_eq!(
                (t.text().as_str(), t.caret, t.hidden),
                (text, caret, (0, 0)),
                "{} {stage}",
                a.name
            );
            assert_eq!(t.shell, stage == "shell-typed", "{} {stage}", a.name);
        }
    }
}

/// Codex rules its box off instead when the terminal does not tell it the ground's colour.
#[test]
fn codexs_box_between_rules_reads_too() {
    for (stage, text) in [
        ("ruled-typed", "hello world"),
        ("ruled-two-lines", "hello world\nsecond line"),
    ] {
        let t = read_prompt(&CODEX, &screen(&CODEX, stage).prompt_screen()).expect(stage);
        assert_eq!((t.text().as_str(), t.caret), (text, text.len()), "{stage}");
    }
}

/// Rows out of sight are known of, so select all is all of it; the rows that say so are no typed text.
#[test]
fn a_tall_prompt_knows_that_rows_are_out_of_sight() {
    for a in AGENTS {
        for (stage, caret_row, above, below) in [
            ("tall-bottom", "row 45", true, false),
            ("tall-top", "row 1", false, true),
        ] {
            let t = read_prompt(a, &screen(a, stage).prompt_screen()).expect(stage);
            assert_eq!(
                (t.hidden.0 > 0, t.hidden.1 > 0),
                (above, below),
                "{} {stage}",
                a.name
            );
            let line = t.slice(t.line_start(t.caret), t.line_end(t.caret));
            assert_eq!(line, caret_row, "{} {stage}", a.name);
            assert!(
                t.text().lines().all(|l| l.starts_with("row ")),
                "{}",
                t.text()
            );
        }
    }
    let t = read_prompt(&AGY, &screen(&AGY, "tall-middle").prompt_screen()).expect("agy");
    assert_eq!(t.text().lines().count() + t.hidden.0 + t.hidden.1, 45);
}

/// A list to pick from is no prompt; nor is Codex's prompt while its file menu has Left and Right, or while its vim
/// mode takes letters for commands.
#[test]
fn a_picker_is_no_prompt() {
    for a in AGENTS {
        let got = read_prompt(a, &screen(a, "model-picker").prompt_screen());
        assert!(got.is_err(), "{}: {got:?}", a.name);
    }
    for (stage, why) in [
        ("file-menu", Unread::ArrowsTaken),
        ("vim-normal", Unread::VimMode),
    ] {
        let got = read_prompt(&CODEX, &screen(&CODEX, stage).prompt_screen());
        assert_eq!(got, Err(why), "{stage}");
    }
    let t = read_prompt(&AGY, &screen(&AGY, "file-menu").prompt_screen()).expect("agy");
    assert_eq!(t.text(), "see @not");
}

/// Their caret is the terminal's cursor: with it hidden there is none, and no key is planned (rule 1235).
#[test]
fn a_hidden_cursor_is_no_caret() {
    for a in AGENTS {
        let mut e = screen(a, "typed");
        assert!(read_prompt(a, &e.prompt_screen()).is_ok(), "{}", a.name);
        e.feed(b"\x1b[?25l");
        // Codex's filled box is found by the cursor, so without it there is no box at all.
        let got = read_prompt(a, &e.prompt_screen()).map(|t| t.text());
        assert!(
            matches!(got, Err(Unread::CursorHidden | Unread::NoRule)),
            "{}: {got:?}",
            a.name
        );
    }
}

/// A command picked in Codex's menu is one thing to its editor, as a paste is; a picked file is plain text.
#[test]
fn a_picked_command_is_one_step_in_codex() {
    let t = read_prompt(&CODEX, &screen(&CODEX, "command-picked").prompt_screen()).expect("codex");
    assert_eq!(t.chips, ["/model"]);
    assert_eq!((t.text().as_str(), t.caret), ("/model ", 2));
    let t = read_prompt(&CODEX, &screen(&CODEX, "file-picked").prompt_screen()).expect("codex");
    assert!(t.chips.is_empty());
    assert_eq!(t.text(), "see notes.txt ");
}

/// One agent's screen is never read as another's prompt by the row of the armed one.
#[test]
fn each_agent_has_its_own_row() {
    for (kind, name) in [
        (AgentKind::Claude, "claude"),
        (AgentKind::Codex, "codex"),
        (AgentKind::Agy, "agy"),
    ] {
        assert_eq!(agent_prompt(kind).name, name);
    }
    let codex = screen(&CODEX, "typed").prompt_screen();
    assert!(read_prompt(&AGY, &codex).is_err());
    let agy = screen(&AGY, "typed").prompt_screen();
    assert!(read_prompt(&CODEX, &agy).is_err());
}

/// A key may come while the agent draws: fed in small pieces, once the box is there it can be read at every piece, but for
/// the time Codex's file menu has the arrows.
#[test]
fn the_box_can_be_read_at_every_piece_of_the_output() {
    for a in AGENTS {
        for stage in ["caret-inside", "running-typed"] {
            let mut e = Emulator::new(120, 40);
            let (mut read, mut wrong) = (0, Vec::new());
            for (i, piece) in raw(a, stage).chunks(16).enumerate() {
                e.feed(piece);
                match read_prompt(a, &e.prompt_screen()) {
                    Ok(_) => read += 1,
                    Err(Unread::ArrowsTaken) if a.name == "codex" => {}
                    Err(why) if read > 0 => wrong.push((i, why)),
                    Err(_) => {}
                }
            }
            assert!(
                read > 50 && wrong.is_empty(),
                "{} {stage}: {read} read, {wrong:?}",
                a.name
            );
        }
    }
}

/// The dictation send's stages (2026-12-15 dictation spec, 5.3; `agent_send.script`, recorded 2026-12-16 with
/// Codex 0.177.4 and agy 1.5.31): a sent prompt reads empty again, and so does one whose Enter was queued while a
/// shell command ran (Codex lists it under "Queued follow-up inputs", agy as a `▸` row). The words before that Enter
/// read as typed.
#[test]
fn a_sent_or_queued_prompt_reads_empty_and_the_words_before_it_read_as_typed() {
    for a in AGENTS {
        for (stage, text) in [
            ("paste-sent", ""),
            ("paste-working", ""),
            ("paste-working-typed", "queued words"),
        ] {
            let s = screen(a, stage).prompt_screen();
            let t = read_prompt(a, &s)
                .unwrap_or_else(|w| panic!("{} {stage}: {w:?}; {}", a.name, box_shape(&s.lines)));
            assert_eq!(t.text(), text, "{} {stage}", a.name);
        }
    }
}

/// A pasted line break: Codex keeps two lines; agy 1.5.31 writes it as the text `[13;5u` (spec 5.4: agy's gate stays
/// shut, and a later opening must send one line).
#[test]
fn a_pasted_line_break_is_two_lines_in_codex_and_stray_text_in_agy() {
    let t = read_prompt(&CODEX, &screen(&CODEX, "paste-lines").prompt_screen()).expect("codex");
    assert_eq!(t.text(), "fix the build\nthen run the tests");
    let t = read_prompt(&AGY, &screen(&AGY, "paste-lines").prompt_screen()).expect("agy");
    assert_eq!(t.text(), "fix the build[13;5uthen run the tests");
}

/// Codex in vim NORMAL mode takes a paste as keys (`hello world` became ` world` on a new line): the box before it
/// must read as no prompt, so nothing is pasted. agy 1.5.31 did not turn vim on from `"vim": true` in its settings
/// (Escape, then `i`, typed an `i`), so its NORMAL mode is still not recorded and its gate stays shut.
#[test]
fn codex_in_vim_normal_mode_is_no_prompt_and_agys_vim_mode_is_not_yet_recorded() {
    let before = screen(&CODEX, "vim-normal-before").prompt_screen();
    assert_eq!(
        read_prompt(&CODEX, &before).map(|t| t.text()),
        Err(Unread::VimMode)
    );
    let after = read_prompt(&AGY, &screen(&AGY, "vim-insert-after").prompt_screen()).expect("agy");
    assert_eq!(after.text(), "hello worldi");
    let pasted = read_prompt(&AGY, &screen(&AGY, "paste-vim-normal").prompt_screen()).expect("agy");
    assert_eq!(pasted.text(), "hello world");
}

/// Rule 1813: the words the session rows type read back exactly with the command menu open, so the Enter may follow; a
/// turn Escape stopped leaves an empty box. agy's "Nothing to compact yet." is known by its hidden caret (Codex 0.177.4 and
/// agy 1.6.1, `agent_session.script`).
#[test]
fn the_session_rows_words_read_exactly_and_the_box_is_empty_after() {
    for a in AGENTS {
        for (stage, text) in [
            ("session-exit", "/exit"),
            ("session-compact", "/compact"),
            ("session-working", ""),
            ("session-escaped", ""),
        ] {
            let s = screen(a, stage).prompt_screen();
            let t = read_prompt(a, &s)
                .unwrap_or_else(|w| panic!("{} {stage}: {w:?}; {}", a.name, box_shape(&s.lines)));
            assert_eq!(
                (t.text().as_str(), t.shell, t.hidden),
                (text, false, (0, 0)),
                "{} {stage}",
                a.name
            );
        }
        let shell = read_prompt(a, &screen(a, "session-shell").prompt_screen()).expect(a.name);
        assert!(shell.is_empty() && shell.shell, "{}: an empty `!`", a.name);
    }
    let sent = |a| screen(a, "session-compact-sent").prompt_screen();
    assert!(read_prompt(&CODEX, &sent(&CODEX)).is_ok_and(|t| t.is_empty()));
    assert_eq!(read_prompt(&AGY, &sent(&AGY)), Err(Unread::CursorHidden));
    assert!(agy_note(&sent(&AGY)));
    let mut e = screen(&AGY, "session-compact-sent");
    e.feed(b"\x1b[?25h");
    assert!(!agy_note(&e.prompt_screen()), "with a caret it is a draft");
}
