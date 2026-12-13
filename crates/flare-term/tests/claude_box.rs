//! The prompt reader on screens recorded from the real Claude Code 2.1.346 (rule 1570; `fixtures/claude_box`,
//! made by `claude_record.rs`). Each fixture is the pty's bytes up to that moment: an empty prompt, "hello world"
//! typed, a second line after a typed break, and the caret moved three cells back. `plain` is a session with no
//! name, `named` one whose name sits in the box's top rule (every live session is named), at 120 and 60 columns.

use std::time::{Duration, Instant};

use flare_term::emulator::Emulator;
use flare_term::prompt_keys::{box_shape, read_box};

fn screen(name: &str, cols: usize) -> Emulator {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/claude_box")
        .join(format!("{name}.raw"));
    let raw = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut e = Emulator::new(cols, 40);
    e.feed(&raw);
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
            let t = read_box(&e.prompt_lines(), e.cols()).unwrap_or_else(|| {
                panic!("{name}: no box; shape {}", box_shape(&e.prompt_lines()))
            });
            assert_eq!(
                (t.text().as_str(), t.caret, t.rows),
                (text, caret, rows),
                "{name}"
            );
        }
    }
}

/// What the recordings show of the box (2.1.346): a plain bottom rule, a top rule with the session's name, the mark
/// `❯`, and the caret in reverse video (Claude hides the terminal's cursor on it).
#[test]
fn the_recorded_shapes() {
    let named = screen("named-120-typed", 120);
    // The notice rows and the footer start with a sign and a blank too (`▎`, `⏸`): they read as marks.
    assert_eq!(box_shape(&named.prompt_lines()), "MMMTLMRM inv=1");
    assert!(!named.mode().cursor_visible);
    assert_eq!(named.cursor(), (37, 13), "the cursor sits on the caret");
    let plain = screen("plain-120-typed", 120);
    assert!(box_shape(&plain.prompt_lines()).ends_with("TRMRM inv=1"));
    let cut = screen("named-60-two-lines", 60);
    assert!(box_shape(&cut.prompt_lines()).ends_with("TLMTRM inv=1"));
}
