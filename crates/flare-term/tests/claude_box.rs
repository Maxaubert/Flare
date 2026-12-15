//! The prompt reader on screens recorded from the real Claude Code 2.1.346 (rule 1570; `fixtures/claude_box`,
//! made by `claude_record.rs`). Each fixture is the pty's bytes up to that moment: an empty prompt, "hello world"
//! typed, a second line after a typed break, and the caret moved three cells back. `plain` is a session with no
//! name, `named` one whose name sits in the box's top rule (every live session is named), at 120 and 60 columns.

use std::time::{Duration, Instant};

use flare_term::emulator::Emulator;
use flare_term::prompt_keys::{Unread, box_shape, read_box};

fn raw(name: &str) -> Vec<u8> {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude_box")
        .join(format!("{name}.raw"));
    std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn screen(name: &str, cols: usize) -> Emulator {
    let mut e = Emulator::new(cols, 40);
    e.feed(&raw(name));
    e.release_sync_if_due(Instant::now() + Duration::from_secs(5));
    e
}

#[test]
fn every_recorded_box_reads_its_text_and_caret() {
    let two = "hello world\nsecond line";
    for (set, cols) in [("plain-120", 120), ("named-120", 120), ("named-60", 60)] {
        for (stage, text, caret, rows) in [
            ("empty", "", 0, (37, 37)),
            ("typed", "hello world", 11, (37, 37)),
            ("two-lines", two, 23, (36, 37)),
            ("caret-inside", two, 20, (36, 37)),
        ] {
            let name = format!("{set}-{stage}");
            let e = screen(&name, cols);
            assert!(
                e.mode().alt_screen,
                "{name}: Claude draws on the alt screen"
            );
            let s = e.prompt_screen();
            let t = read_box(&s).unwrap_or_else(|why| {
                panic!("{name}: no box, {why:?}; shape {}", box_shape(&s.lines))
            });
            assert_eq!(
                (t.text().as_str(), t.caret, t.rows),
                (text, caret, rows),
                "{name}"
            );
        }
    }
}

/// Max, 2026-12-14: Ctrl+A still went to the line's start. His Claude has the server flag `tengu_native_cursor`: it
/// draws no reverse-video caret and shows the terminal's own cursor instead (rule 1618). The same stages with it on,
/// and with the window out of focus, a command running, a menu open, a hint, a placeholder, a chip, a wrapped line,
/// and a prompt taller than the box.
#[test]
fn every_box_with_the_native_cursor_reads_its_text_and_caret() {
    let two = "hello world\nsecond line";
    let wrapped = "aaaa bbbbbbbbb ccccccc ddddddddd eeeeee fffffffff ggggggg hhhhhhhh iiiiiiiiiii jjjjjjj kkkkkkkk \
                   lllllll mmmmmmmm nnnnnnnn";
    let rows = |a: usize, b: usize| {
        (a..=b)
            .map(|n| format!("row {n}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let six = format!("{}\nsix", rows(1, 5));
    let bottom = format!("{}\nlast", rows(17, 30));
    for (stage, text, caret, hidden) in [
        ("empty", "", 0, (0, 0)),
        ("typed", "hello world", 11, (0, 0)),
        ("plain-typed", "hello world", 11, (0, 0)),
        ("typed-unfocused", "hello world", 11, (0, 0)),
        ("running-typed", "hello world", 11, (0, 0)),
        ("two-lines", two, 23, (0, 0)),
        ("caret-inside", two, 20, (0, 0)),
        ("wrapped", wrapped, wrapped.len(), (0, 0)),
        ("six-rows", &six, six.len(), (0, 0)),
        ("tall-bottom", &bottom, bottom.len(), (16, 0)),
        ("hint", "/rename ", 8, (0, 0)),
        ("slash-menu", "/mod", 4, (0, 0)),
        (
            "chip",
            "before [Pasted text #1 +11 lines] after",
            14,
            (0, 0),
        ),
        ("queued-placeholder", "", 0, (0, 0)),
    ] {
        let s = screen(&format!("native-{stage}"), 120).prompt_screen();
        assert!(box_shape(&s.lines).ends_with("inv=0"), "{stage}");
        let t = read_box(&s)
            .unwrap_or_else(|why| panic!("{stage}: {why:?}; shape {}", box_shape(&s.lines)));
        assert_eq!(
            (t.text().as_str(), t.caret, t.hidden),
            (text, caret, hidden),
            "{stage}"
        );
    }
    // The caret further up a tall prompt: rows out of sight above, below or both.
    for (stage, caret_row) in [("tall-middle", "row 16"), ("tall-top", "row 1")] {
        let t = read_box(&screen(&format!("native-{stage}"), 120).prompt_screen()).expect(stage);
        assert!(t.scrolled(), "{stage}: {:?}", t.hidden);
        let line = t.slice(t.line_start(t.caret), t.line_end(t.caret));
        assert_eq!(line, caret_row, "{stage}");
    }
}

/// Claude's own pickers and search fields are no prompt, the cursor hidden on them or shown in them (rule 1619).
#[test]
fn a_picker_is_no_prompt_with_the_native_cursor() {
    for (name, shown) in [
        ("native-model-picker", false),
        ("native-permissions-search", true),
    ] {
        let e = screen(name, 120);
        assert_eq!(e.mode().cursor_visible, shown, "{name}");
        assert_eq!(read_box(&e.prompt_screen()), Err(Unread::NoRule), "{name}");
    }
}

/// The terminal's cursor is the caret only while it is shown: the same recorded box with the cursor hidden is not read
/// (rule 1618). Claude hides it on its pickers and questions, where keys must not be planned as prompt edits.
#[test]
fn a_hidden_cursor_is_no_caret() {
    let mut e = screen("native-typed", 120);
    assert!(read_box(&e.prompt_screen()).is_ok(), "the cursor shown");
    e.feed(b"\x1b[?25l");
    assert_eq!(
        read_box(&e.prompt_screen()).map(|t| t.text()),
        Err(Unread::CursorHidden)
    );
    e.feed(b"\x1b[?25h");
    assert_eq!(
        read_box(&e.prompt_screen()).map(|t| (t.text(), t.caret)),
        Ok(("hello world".to_string(), 11))
    );
}

/// A key may come while Claude draws: fed in small pieces, the box is never there without its caret (rule 1618). Claude
/// hides the cursor while it draws, but inside a synchronized update, which the emulator holds back until it ends (its
/// first frames at the start have none). So a hidden cursor needs no second guess.
#[test]
fn the_caret_is_there_at_every_piece_of_the_output() {
    let mut read = 0;
    for name in [
        "native-caret-inside",
        "native-running-typed",
        "native-queued-placeholder",
        "native-tall-top",
        "named-120-caret-inside",
    ] {
        let mut e = Emulator::new(120, 40);
        let mut wrong = Vec::new();
        let raw = raw(name);
        let begin = b"\x1b[?2026h";
        let synced = raw
            .windows(begin.len())
            .position(|w| w == begin)
            .expect("a synchronized update");
        e.feed(&raw[..synced]);
        for (i, piece) in raw[synced..].chunks(16).enumerate() {
            e.feed(piece);
            match read_box(&e.prompt_screen()) {
                Ok(_) => read += 1,
                Err(Unread::NoRule) => {}
                Err(why) => wrong.push((i, why)),
            }
        }
        assert!(wrong.is_empty(), "{name}: {wrong:?}");
    }
    assert!(read > 500, "{read}");
}

/// What the recordings show of the box (2.1.346): a plain bottom rule, a top rule with the session's name, the mark
/// `❯`, and the caret in reverse video (Claude hides the terminal's cursor on it).
#[test]
fn the_recorded_shapes() {
    let named = screen("named-120-typed", 120);
    assert!(box_shape(&named.prompt_screen().lines).ends_with("TLMRT inv=1"));
    assert!(!named.mode().cursor_visible);
    assert_eq!(named.cursor(), (37, 13), "the cursor sits on the caret");
    let plain = screen("plain-120-typed", 120);
    assert!(box_shape(&plain.prompt_screen().lines).ends_with("TRMRT inv=1"));
    let cut = screen("named-60-two-lines", 60);
    assert!(box_shape(&cut.prompt_screen().lines).ends_with("TLMTRT inv=1"));
}
