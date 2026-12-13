//! The row readers of `flare_agent` on screens recorded from the real Claude Code 2.1.346 (rule 1582;
//! `fixtures/claude_box`, the recordings of rule 1570). They are read as the window reads them: the "Claude sessions"
//! rows and the account moves type "/exit" only in a box whose text they know.

use std::time::{Duration, Instant};

use flare_agent::background::looks_like_background_work;
use flare_agent::indicator::SCREEN_TAIL_ROWS;
use flare_agent::question::{looks_like_question, prompt_draft, prompt_text};
use flare_term::emulator::Emulator;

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

/// `named` sets carry the session's name in the box's top rule: before rule 1582 each read as "no box", so an idle
/// Claude was never ended or moved. (`caret-inside`: the letter under the caret is reverse video, read as a blank.)
#[test]
fn every_recorded_box_reads_its_text() {
    for (set, cols) in [("plain-120", 120), ("named-120", 120), ("named-60", 60)] {
        for (stage, text) in [
            ("empty", ""),
            ("typed", "hello world"),
            ("two-lines", "hello world second line"),
            ("caret-inside", "hello world second l ne"),
        ] {
            let name = format!("{set}-{stage}");
            let e = screen(&name, cols);
            let rows = e.typed_tail(SCREEN_TAIL_ROWS);
            assert_eq!(prompt_text(&rows).as_deref(), Some(text), "{name}");
            assert_eq!(prompt_draft(&rows), Some(!text.is_empty()), "{name}");
            assert!(!looks_like_question(&e.watch_rows()), "{name}");
            assert!(!looks_like_background_work(&rows), "{name}");
        }
    }
}
