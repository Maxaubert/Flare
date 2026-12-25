//! Rule 1980: Codex's question form on screens recorded from the real program (codex-cli 0.180.0,
//! `fixtures/codex_box/question-*`, made by `agent_record.rs`), fed through Flare's own terminal model.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use flare_agent::agy_question::extract_agy_question;
use flare_agent::codex_question::extract_codex_question;
use flare_agent::question_widget::{ShownQuestion, extract_question};
use flare_term::emulator::Emulator;

fn fixtures(dir: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(dir)
}

fn raw(name: &str) -> Vec<u8> {
    let path = fixtures("codex_box").join(format!("{name}.raw"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn rows_of(bytes: &[u8], cols: usize, rows: usize) -> Vec<String> {
    let mut e = Emulator::new(cols, rows);
    e.feed(bytes);
    e.release_sync_if_due(Instant::now() + Duration::from_secs(5));
    e.screen_rows()
}

fn page(name: &str, cols: usize, rows: usize) -> Vec<String> {
    rows_of(&raw(name), cols, rows)
}

/// Question `n` of `size`, with the words `s`.
fn asked(n: usize, size: usize, s: &str) -> Option<ShownQuestion> {
    Some(ShownQuestion::Numbered {
        index: n - 1,
        size,
        text: s.into(),
    })
}

const COLOUR: &str = "Pick a colour?";
const SERVICE: &str = "When the installer finds the search service already running from an earlier version, which of \
                       these steps should it take before it replaces the files on the disk?";
/// What page 1 of its two pages shows of it, 120 columns wide.
const SERVICE_START: &str = "When the installer finds the search service already running from an earlier version, which \
                             of these steps should it";
const LISTED: &str = "Two ways are open: 1. Rebuild it. 2. Patch it. Which one do you want?";

/// Each recorded page: its name, the tab's size and the question on it: its number, how many there are, and its words (None:
/// it must read as nothing).
type Page = (
    &'static str,
    usize,
    usize,
    Option<(usize, usize, &'static str)>,
);
const PAGES: [Page; 35] = [
    ("question-1", 120, 40, Some((1, 3, COLOUR))),
    // The option taken away with Backspace: no mark, and no notes in the hint.
    ("question-1-none", 120, 40, Some((1, 3, COLOUR))),
    // "1. foo" typed as notes: it looks like an option.
    ("question-1-notes", 120, 40, Some((1, 3, COLOUR))),
    ("question-1-noted", 120, 40, Some((1, 3, COLOUR))),
    ("question-2", 120, 40, Some((2, 3, SERVICE))),
    ("question-2-down", 120, 40, Some((2, 3, SERVICE))),
    ("question-2-own", 120, 40, Some((2, 3, SERVICE))),
    ("question-3", 120, 40, Some((3, 3, LISTED))),
    // Every question has an answer: the header has no count.
    ("question-3-none-left", 120, 40, Some((3, 3, LISTED))),
    ("question-1-notes-cols50", 50, 40, Some((1, 3, COLOUR))),
    ("question-2-cols50", 50, 40, Some((2, 3, SERVICE))),
    ("question-2-own-cols50", 50, 40, Some((2, 3, SERVICE))),
    ("question-3-cols50", 50, 40, Some((3, 3, LISTED))),
    // The header is cut, "(3 unanswered", and a long list scrolls.
    ("question-1-cols30", 30, 40, Some((1, 3, COLOUR))),
    ("question-2-cols30", 30, 40, Some((2, 3, SERVICE))),
    ("question-2-down-cols30", 30, 40, Some((2, 3, SERVICE))),
    ("question-2-own-cols30", 30, 40, Some((2, 3, SERVICE))),
    ("question-3-cols30", 30, 40, Some((3, 3, LISTED))),
    ("question-one-notes-rows", 120, 40, Some((1, 1, COLOUR))),
    // So short that no blank row stands around the options; with notes open their field is not drawn at all.
    ("question-one-rows6", 120, 6, Some((1, 1, COLOUR))),
    ("question-one-rows6-notes", 120, 6, Some((1, 1, COLOUR))),
    // The same with the list scrolled to the second option.
    ("question-one-rows6-down", 120, 6, Some((1, 1, COLOUR))),
    ("question-one-rows8-notes", 120, 8, Some((1, 1, COLOUR))),
    (
        "question-tall",
        120,
        40,
        Some((1, 2, "Which of these files should go?")),
    ),
    (
        "question-tall-end",
        120,
        40,
        Some((1, 2, "Which of these files should go?")),
    ),
    // An option of two paragraphs.
    (
        "question-gap",
        120,
        40,
        Some((1, 1, "Which way do you want?")),
    ),
    // Words that look like the form's own rows: which are which cannot be told, only its number.
    ("question-odd", 120, 40, Some((1, 1, ""))),
    // Page 1 with too few words to tell the question by ("Two ways are open:").
    ("question-paged", 120, 10, Some((1, 1, ""))),
    ("question-paged-cols50", 50, 12, Some((1, 1, ""))),
    // Page 1 with enough of them.
    ("question-paged-rows6", 120, 6, Some((1, 1, SERVICE_START))),
    // No page of a question.
    ("question-unanswered", 120, 40, None),
    ("question-unanswered-cols50", 50, 40, None),
    ("question-done", 120, 40, None),
    ("question-done-cols50", 50, 40, None),
    ("async-questions", 120, 40, None),
];

#[test]
fn every_recorded_page_of_codexs_form_reads_its_question() {
    for (name, cols, rows, want) in PAGES {
        let rows = page(name, cols, rows);
        assert_eq!(
            extract_codex_question(&rows),
            want.and_then(|(n, size, words)| asked(n, size, words)),
            "{name}: {rows:#?}"
        );
        assert_eq!(extract_question(&rows), None, "{name}: no form of Claude's");
        assert_eq!(
            extract_agy_question(&rows),
            None,
            "{name}: no form of agy's"
        );
    }
}

#[test]
fn no_other_recorded_screen_reads_as_codexs_question() {
    let mut seen = 0;
    for dir in ["agy_box", "codex_box", "claude_box"] {
        for f in std::fs::read_dir(fixtures(dir)).unwrap() {
            let path = f.unwrap().path();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            if path.extension().is_none_or(|e| e != "raw")
                || (dir == "codex_box" && name.starts_with("question-"))
            {
                continue;
            }
            let rows = rows_of(&std::fs::read(&path).unwrap(), 120, 40);
            assert_eq!(extract_codex_question(&rows), None, "{dir}/{name}");
            seen += 1;
        }
    }
    assert!(seen > 80, "{seen} recordings");
}

/// The questions read on the way when the output comes in small pieces, each once until another one shows.
fn read_on_the_way(e: &mut Emulator, bytes: &[u8], got: &mut Vec<ShownQuestion>) {
    for b in bytes.chunks(16) {
        e.feed(b);
        if let Some(q) = extract_codex_question(&e.screen_rows())
            && got.last() != Some(&q)
        {
            got.push(q);
        }
    }
}

/// Every cut of the recorded output, as a slow program or a busy PC could leave it: right words or none.
#[test]
fn a_half_drawn_page_never_reads_as_other_words() {
    for (name, cols, rows, least) in [
        ("question-done", 120, 40, 5),
        ("question-done-cols50", 50, 40, 5),
        ("question-3-cols30", 30, 40, 5),
        ("question-paged-rows6", 120, 6, 1),
        ("question-paged", 120, 10, 1),
        ("question-paged-cols50", 50, 12, 1),
        ("question-odd", 120, 40, 1),
    ] {
        let mut got = Vec::new();
        read_on_the_way(&mut Emulator::new(cols, rows), &raw(name), &mut got);
        for q in &got {
            assert!(
                [
                    asked(1, 3, COLOUR),
                    asked(2, 3, SERVICE),
                    asked(3, 3, LISTED),
                    asked(1, 1, SERVICE_START),
                    asked(1, 1, ""),
                ]
                .contains(&Some(q.clone())),
                "{name}: {q:?}"
            );
        }
        assert!(got.len() >= least, "{name}: {got:?}");
    }
}

/// Where the size of the tab changed in `question-long-back`: after that many bytes, to columns and rows.
const SIZES: [(usize, usize, usize); 3] = [(15388, 50, 40), (19118, 120, 12), (21290, 120, 40)];

/// Through a resize, with the old frame reflowed until Codex draws again: the question or none. At 12 rows it is
/// paged and reads as its start.
#[test]
fn a_resize_leaves_no_other_words() {
    let bytes = raw("question-long-back");
    let mut e = Emulator::new(120, 40);
    let mut got = Vec::new();
    let mut at = 0;
    for (end, cols, rows) in SIZES {
        read_on_the_way(&mut e, &bytes[at..end], &mut got);
        let now = extract_codex_question(&e.screen_rows());
        assert_eq!(
            now,
            asked(
                1,
                1,
                if e.rows() == 12 {
                    SERVICE_START
                } else {
                    SERVICE
                }
            ),
            "{end}"
        );
        e.resize(cols, rows);
        if let Some(q) = extract_codex_question(&e.screen_rows()) {
            got.push(q);
        }
        at = end;
    }
    read_on_the_way(&mut e, &bytes[at..], &mut got);
    assert_eq!(
        extract_codex_question(&e.screen_rows()),
        asked(1, 1, SERVICE)
    );
    assert!(
        got.iter()
            .all(|q| [asked(1, 1, SERVICE), asked(1, 1, SERVICE_START)].contains(&Some(q.clone()))),
        "{got:?}"
    );
}

#[test]
fn a_form_that_is_not_the_lowest_thing_or_not_whole_reads_as_nothing() {
    let form = page("question-2", 120, 40);
    assert_eq!(extract_codex_question(&form), asked(2, 3, SERVICE));
    let last = form.iter().rposition(|r| !r.trim().is_empty()).unwrap();
    let under = |more: &[&str]| {
        let mut rows = form[..=last].to_vec();
        rows.extend(more.iter().map(|r| (*r).to_string()));
        extract_codex_question(&rows)
    };
    assert_eq!(under(&["› Ask Codex to do anything"]), None, "a prompt");
    assert_eq!(under(&["", "PS C:\\>"]), None, "a shell");
    assert_eq!(
        under(&["", "", ""]),
        asked(2, 3, SERVICE),
        "blank rows only"
    );
    // Another header above, of an older frame or in words the agent wrote.
    let mut two = form.clone();
    two[12] = "  Question 1/3 (3 unanswered)".into();
    assert_eq!(extract_codex_question(&two), None, "two headers");
    // The parts it is known by.
    for (what, find) in [
        ("the header", "  Question 2/3 (2 unanswered)"),
        (
            "an option",
            "    2. Back up the index               A copy is made first.",
        ),
        (
            "the first option",
            "  › 1. Stop the service (Recommended)  It is stopped first",
        ),
        ("the hint", "  tab to add notes | enter to submit answer"),
    ] {
        let mut rows = form.clone();
        let at = rows.iter().rposition(|r| r.starts_with(find)).expect(what);
        rows[at] = "x".into();
        assert_eq!(extract_codex_question(&rows), None, "without {what}");
    }
    // A header that says something not known: a countdown, numbers that do not fit.
    let at = form
        .iter()
        .rposition(|r| r.starts_with("  Question 2/3"))
        .unwrap();
    for header in [
        "  Question 2/3 (2 unanswered) · page 3/2 (alt+pgup/alt+pgdn)",
        "  Question 2/3 (2 unanswered) · page 0/2 (alt+pgup/alt+pgdn)",
        "  Question 2/3 (2 unanswered) · auto-resolves in 1m 00s",
        "  Question 4/3 (2 unanswered)",
        "  Question 0/3 (2 unanswered)",
        "  Question 2/3 (4 unanswered)",
        "  Question 2/3 (2 to go)",
        "Question 2/3 (2 unanswered)",
    ] {
        let mut rows = form.clone();
        rows[at] = header.into();
        assert_eq!(extract_codex_question(&rows), None, "{header}");
    }
}

/// The recorded page `name` with the first row that starts with `find` replaced by `with`.
fn with_row(name: &str, cols: usize, rows: usize, find: &str, with: &[&str]) -> Vec<String> {
    let mut form = page(name, cols, rows);
    let at = form.iter().position(|r| r.starts_with(find)).expect(find);
    form.splice(at..=at, with.iter().map(|r| (*r).to_string()));
    form
}

#[test]
fn the_first_page_of_a_long_question_reads_as_its_visible_start() {
    // Every question answered: no count. Then the header of a narrow tab, which has its paging keys in the hint.
    for header in [
        "  Question 2/3 (2 unanswered) · page 1/2 (alt+pgup/alt+pgdn)",
        "  Question 2/3 · page 1/12 (ctrl+up/ctrl+down)",
        "  page 1/2 · Q2/3",
    ] {
        let rows = with_row("question-paged-rows6", 120, 6, "  Question 1/1", &[header]);
        assert_eq!(
            extract_codex_question(&rows),
            asked(2, 3, SERVICE_START),
            "{header}"
        );
    }
    let narrow = with_row(
        "question-paged-cols50",
        50,
        12,
        "  Two ways are open:",
        &["  When the installer finds the search service"],
    );
    assert_eq!(
        extract_codex_question(&narrow),
        asked(1, 1, "When the installer finds the search service")
    );
}

/// Its words are from the middle or the end, by which the question cannot be told: only the number is given.
#[test]
fn a_later_page_of_a_long_question_reads_as_its_number_only() {
    let read = |header: &str| {
        let rows = with_row("question-paged-rows6", 120, 6, "  Question 1/1", &[header]);
        extract_codex_question(&rows)
    };
    for header in [
        "  Question 2/3 (1 unanswered) · page 2/2 (alt+pgup/alt+pgdn)",
        "  Question 2/3 · page 10/12 (alt+pgup/alt+pgdn)",
        "  page 2/2 · Q2/3",
    ] {
        assert_eq!(read(header), asked(2, 3, ""), "{header}");
    }
    for header in [
        "  Question 1/1 (1 unanswered) · page 1",
        "  Question 2/1 (1 unanswered) · page 1/2 (alt+pgup/alt+pgdn)",
        "  Question 1/1 (1 unanswered) · page 3/2 (alt+pgup/alt+pgdn)",
        "  page 1/2 · Q2/1",
        "  page 0/2 · Q1/1",
    ] {
        assert_eq!(read(header), None, "{header}");
    }
}

#[test]
fn a_question_too_long_to_send_reads_as_its_number_only() {
    let long = format!("  {}", "word ".repeat(500));
    let rows = with_row("question-1", 120, 40, "  Pick a colour?", &[&long]);
    assert_eq!(extract_codex_question(&rows), asked(1, 3, ""));
    // Not drawn yet.
    let rows = with_row("question-1", 120, 40, "  Pick a colour?", &[""]);
    assert_eq!(extract_codex_question(&rows), None);
}

/// A row like the header is the question's own when it stands right under the header; after a blank row it could be
/// either.
#[test]
fn a_row_like_the_header_leaves_the_number_only_when_it_is_sure_which_one_counts() {
    let find = "  take before it replaces";
    let like = "  Question 1/2 (2 unanswered)";
    let rows = with_row("question-2", 120, 40, find, &[like, "  Which one?"]);
    assert_eq!(extract_codex_question(&rows), asked(2, 3, SERVICE_START));
    let rows = with_row("question-2", 120, 40, find, &["", like, "  Which one?"]);
    assert_eq!(extract_codex_question(&rows), None);
}

#[test]
fn a_question_with_rows_like_the_options_reads_as_its_words_above_them() {
    let find = "  take before it replaces";
    for like in [
        "    1. Stop it",
        "  › 1. Stop it",
        "  tab to add notes | enter to submit answer",
    ] {
        let rows = with_row("question-2", 120, 40, find, &[like, "", "  Which one?"]);
        assert_eq!(
            extract_codex_question(&rows),
            asked(2, 3, SERVICE_START),
            "{like}"
        );
    }
    // Too few words above them.
    let rows = with_row(
        "question-1",
        120,
        40,
        "  Pick a colour?",
        &["  Pick one:", "    1. Red"],
    );
    assert_eq!(extract_codex_question(&rows), asked(1, 3, ""));
}

/// Notes open with no room for their field: the chosen option's mark is not the notes' one, also with a list of the
/// question's own over it that looks like options.
#[test]
fn an_option_is_never_taken_for_the_notes() {
    let rows = |notes: &[&str]| -> Vec<String> {
        [
            "  Question 1/1 (1 unanswered)",
            "  Which way is right for this?",
            "    1. Rebuild it",
            "    2. Patch it",
            "",
            "  › 1. Yes",
            "    2. No",
        ]
        .iter()
        .chain(notes)
        .chain(&["", "  tab or esc to clear notes | enter to submit answer"])
        .map(|r| (*r).to_string())
        .collect()
    };
    let start = asked(1, 1, "Which way is right for this?");
    assert_eq!(extract_codex_question(&rows(&[])), start, "no field");
    let field = rows(&["", "  › 1. foo"]);
    assert_eq!(extract_codex_question(&field), start, "a field");
}

/// A list that scrolled starts at a number over 1, which counts only when the hint says where in the list it is.
#[test]
fn a_scrolled_list_counts_only_with_its_place_in_the_hint() {
    let form = page("question-tall-end", 120, 40);
    let hint = form
        .iter()
        .rposition(|r| r.starts_with("  option 61/61 | "))
        .unwrap();
    let mut rows = form.clone();
    rows[hint] = rows[hint].replace("option 61/61 | ", "");
    assert_eq!(extract_codex_question(&rows), None);
}
