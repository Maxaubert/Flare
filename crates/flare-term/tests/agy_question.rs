//! Rule 1823: agy's question form on screens recorded from the real program (agy 1.6.1, `fixtures/agy_box/question-*`,
//! made by `agent_record.rs`), fed through Flare's own terminal model.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flare_agent::agy_question::extract_agy_question;
use flare_agent::question_widget::{ShownQuestion, extract_question};
use flare_term::emulator::Emulator;

fn fixtures(dir: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(dir)
}

fn fed(path: &Path, cols: usize) -> Emulator {
    let mut e = Emulator::new(cols, 40);
    e.feed(&std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())));
    e.release_sync_if_due(Instant::now() + Duration::from_secs(5));
    e
}

fn rows_of(path: &Path, cols: usize) -> Vec<String> {
    fed(path, cols).screen_rows()
}

fn stage(name: &str, cols: usize) -> Vec<String> {
    rows_of(&fixtures("agy_box").join(format!("{name}.raw")), cols)
}

fn text(s: &str) -> Option<ShownQuestion> {
    Some(ShownQuestion::Text(s.into()))
}

const SERVICE: &str = "When the installer finds the search service already running from an earlier version, which of \
                       these steps should it take before it replaces the files on the disk?";

#[test]
fn every_recorded_page_of_agys_form_reads_its_whole_question() {
    let list = "Two ways are open: 1. Rebuild it. 2. Patch it. Which one do you want?";
    for (name, cols, want) in [
        ("question-1", 120, "Pick a colour?"),
        ("question-2", 120, SERVICE),
        ("question-1-back", 120, "Pick a colour?"),
        ("question-2-own", 120, SERVICE),
        ("question-3-ticked", 120, "Which days work for you?"),
        ("question-2-cols50", 50, SERVICE),
        ("question-2-own-cols50", 50, SERVICE),
        ("question-2-cols30", 30, SERVICE),
        // An own answer was given: its words stand in the place of "Write-in...", wrapped at 30 columns.
        ("question-2-own-back", 120, SERVICE),
        ("question-2-own-again", 120, SERVICE),
        ("question-2-own-back-cols30", 30, SERVICE),
        ("question-2-own-again-cols30", 30, SERVICE),
        ("question-list", 120, list),
        ("question-status-line", 120, "Pick a colour?"),
    ] {
        let rows = stage(name, cols);
        assert_eq!(extract_agy_question(&rows), text(want), "{name}: {rows:#?}");
        assert_eq!(extract_question(&rows), None, "{name}: no form of Claude's");
    }
}

/// 60 options in 40 rows: agy draws only the end of the form, so its question is on no row, in the history neither.
#[test]
fn a_form_taller_than_the_screen_reads_as_nothing() {
    let rows = stage("question-tall", 120);
    assert!(rows.iter().any(|r| r == "  61. Write-in..."), "{rows:#?}");
    let all = fed(&fixtures("agy_box").join("question-tall.raw"), 120).watch_rows();
    assert!(!all.iter().any(|r| r.starts_with("Question 1/2")));
    assert_eq!(extract_agy_question(&rows), None);
}

#[test]
fn no_other_recorded_screen_reads_as_agys_question() {
    let mut seen = 0;
    for dir in ["agy_box", "codex_box", "claude_box"] {
        for f in std::fs::read_dir(fixtures(dir)).unwrap() {
            let path = f.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            if path.extension().is_none_or(|e| e != "raw")
                || (dir == "agy_box" && name.starts_with("question-") && name != "question-done")
            {
                continue;
            }
            let rows = rows_of(&path, 120);
            assert_eq!(extract_agy_question(&rows), None, "{dir}/{name}");
            seen += 1;
        }
    }
    assert!(seen > 60, "{seen} recordings");
}

/// Every cut of the recorded output, as a slow program or a busy PC could leave it: right words or none.
#[test]
fn a_half_drawn_page_never_reads_as_other_words() {
    let raw = std::fs::read(fixtures("agy_box").join("question-3-ticked.raw")).unwrap();
    let known = [
        text("Pick a colour?"),
        text(SERVICE),
        text("Which days work for you?"),
    ];
    let mut e = Emulator::new(120, 40);
    let mut got = Vec::new();
    for b in raw.chunks(16) {
        e.feed(b);
        if let Some(q) = extract_agy_question(&e.screen_rows()) {
            assert!(known.contains(&Some(q.clone())), "{q:?}");
            if got.last() != Some(&q) {
                got.push(q);
            }
        }
    }
    assert!(got.len() >= 3, "{got:?}");
}

#[test]
fn a_form_that_is_not_the_lowest_thing_or_not_whole_reads_as_nothing() {
    let form = stage("question-2", 120);
    assert!(extract_agy_question(&form).is_some());
    let last = form.iter().rposition(|r| !r.trim().is_empty()).unwrap();
    let under = |more: &[&str]| {
        let mut rows = form[..=last].to_vec();
        rows.extend(more.iter().map(|r| (*r).to_string()));
        extract_agy_question(&rows)
    };
    let rule = "─".repeat(120);
    assert_eq!(under(&[&rule, ">", &rule]), None, "a prompt box under it");
    assert_eq!(under(&["", "PS C:\\>"]), None, "a gap under it");
    assert_eq!(under(&["a", "b", "c", "d"]), None, "too many rows under it");
    // An older frame's header over this form's options.
    let first = form.iter().rposition(|r| r.starts_with("> 1.")).unwrap();
    let mut stale = form[..=last].to_vec();
    stale.extend_from_slice(&form[first - 1..=last]);
    assert_eq!(
        extract_agy_question(&stale),
        None,
        "the header is out of reach"
    );
    // The parts it is known by.
    for (what, find) in [
        ("the title", "Question"),
        ("the rule", rule.as_str()),
        ("an option", "  2. Back up the index"),
        ("the last option", "  4. Write-in..."),
    ] {
        let mut rows = form.clone();
        let at = rows.iter().rposition(|r| r == find).expect(what);
        rows[at] = "x".into();
        assert_eq!(extract_agy_question(&rows), None, "without {what}");
    }
}
