//! The question watch on a tab screen (Task 6). Ported from Prism Terminal's `questionWatch.ts` (Sonara #323).
//!
//! Watches one tab for Claude Code's question widget and says when the question showing changes: after
//! output settles (`delay_ms`), the live screen is read and the widget's question extracted. A change is
//! reported once; the widget gone resets, so the same question shown again later is reported again.
//! The glue calls `poll` at or after `next_due`; this struct never sleeps or runs a timer of its own.

use crate::question::permission_line;
use crate::question_widget::{ShownQuestion, extract_question, same_question};

/// The live screen rows of a terminal: the buffer's bottom, not the viewport, so a user scrolled up still
/// has the widget followed. The rows read are from `max(0, base_y - rows)` to `base_y + rows` of the
/// buffer, trailing blanks trimmed, so a widget taller than the pane (its tab row in scrollback) is found.
pub trait RowSource {
    /// The rows to read, top to bottom.
    fn live_rows(&self) -> Vec<String>;
}

/// The longest a look waits for output to settle (ms), counted from the first output not yet looked at (rule 1695).
pub const MAX_WAIT_MS: u64 = 1000;

/// Reads the question showing off screen rows.
pub type Reader = fn(&[String]) -> Option<ShownQuestion>;

/// The watch state for one tab.
pub struct QuestionWatch {
    /// What reads the rows: Claude's widget unless another agent's reader was given.
    read: Reader,
    /// The question at the last look, as it wrapped then; None once the widget is gone.
    last: Option<ShownQuestion>,
    /// The permission prompt's "Do you want to ...?" line at the last look, None when none showed (question bridge,
    /// phase 1). Kept beside `last`, never in it: what `current` and `poll` say is unchanged.
    permission: Option<String>,
    /// When the last look read the screen (ms), None before the first.
    looked: Option<u64>,
    /// The time (ms) the next look is due, or None when no output is pending a look.
    due: Option<u64>,
    /// How long output must settle before a look (150 in the app).
    delay_ms: u64,
    /// When the first output still waiting for a look came (ms), None when none waits. A look is never put off past
    /// `MAX_WAIT_MS` after it (rule 1695), so a tab that redraws without pause is still read.
    pending_since: Option<u64>,
    /// Set by `dispose`: no more looks report.
    disposed: bool,
}

impl QuestionWatch {
    /// A watch that looks `delay_ms` after output settles.
    pub fn new(delay_ms: u64) -> Self {
        Self::with_reader(delay_ms, extract_question)
    }

    /// The same watch over another agent's question screen (rule 1823).
    pub fn with_reader(delay_ms: u64, read: Reader) -> Self {
        QuestionWatch {
            read,
            last: None,
            permission: None,
            looked: None,
            due: None,
            delay_ms,
            pending_since: None,
            disposed: false,
        }
    }

    /// Output arrived at `now`: (re)arms the look at `now + delay_ms`, so a later output pushes it later, but never
    /// past `MAX_WAIT_MS` after the first output not yet looked at (rule 1695: a session that redraws every few
    /// ms, such as a spinner or a Remote Control status, would otherwise never be read).
    pub fn on_output(&mut self, now: u64) {
        if !self.disposed {
            let since = *self.pending_since.get_or_insert(now);
            self.due = Some((now + self.delay_ms).min(since + MAX_WAIT_MS.max(self.delay_ms)));
        }
    }

    /// The time (ms) the next look is due, if one is pending.
    pub fn next_due(&self) -> Option<u64> {
        self.due
    }

    /// Reads `src` when a look is due at or before `now`. Returns the question ONLY when it changed.
    pub fn poll(&mut self, now: u64, src: &dyn RowSource) -> Option<ShownQuestion> {
        if self.disposed {
            return None;
        }
        match self.due {
            Some(due) if now >= due => {}
            _ => return None,
        }
        self.due = None;
        self.pending_since = None;
        self.looked = Some(now);
        let rows = src.live_rows();
        let current = (self.read)(&rows);
        self.permission = permission_line(&rows);
        let same = same_question(current.as_ref(), self.last.as_ref());
        // Kept when it is the same one too: a plugin's answer needs the words as they wrap now. Not a later page, which
        // has no words: the ones known tell the next form's question from this one.
        if !(same
            && matches!(&current, Some(ShownQuestion::Numbered { text, .. }) if text.is_empty()))
        {
            self.last.clone_from(&current);
        }
        if same { None } else { current }
    }

    /// The question the widget showed at the last look, None once the widget was gone at a look.
    pub fn current(&self) -> Option<&ShownQuestion> {
        self.last.as_ref()
    }

    /// The permission prompt's "Do you want to ...?" line at the last look, None when none showed.
    pub fn permission(&self) -> Option<&str> {
        self.permission.as_deref()
    }

    /// When the last look read the screen (ms), None before the first: what `current` and `permission` say is as old
    /// as this.
    pub fn looked_at(&self) -> Option<u64> {
        self.looked
    }

    /// Stops the watch: no more polls report, and no output arms one.
    pub fn dispose(&mut self) {
        self.disposed = true;
        self.due = None;
        self.permission = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::cell::RefCell;

    /// A named screen from the fixture the PT source measured (`question_widget_screens.json`).
    fn at(name: &str) -> Vec<String> {
        let all: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/question_widget_screens.json"
        ))
        .expect("fixture parses");
        all[name]
            .as_array()
            .expect("fixture key is an array")
            .iter()
            .map(|v| v.as_str().expect("row is a string").to_string())
            .collect()
    }

    /// A buffer of `lines`, `rows` high: the last `rows` lines are the live screen, the rest scrollback.
    struct FakeRows {
        lines: RefCell<Vec<String>>,
        rows: usize,
    }

    impl FakeRows {
        fn new(rows: usize) -> Self {
            FakeRows {
                lines: RefCell::new(Vec::new()),
                rows,
            }
        }
    }

    impl RowSource for FakeRows {
        fn live_rows(&self) -> Vec<String> {
            let lines = self.lines.borrow();
            let base_y = lines.len().saturating_sub(self.rows);
            let from = base_y.saturating_sub(self.rows);
            let to = (base_y + self.rows).min(lines.len());
            lines[from..to].to_vec()
        }
    }

    /// A watch, a fake buffer and a clock, driven the way the glue drives it.
    struct Harness {
        watch: QuestionWatch,
        rows: FakeRows,
        now: u64,
        got: Vec<ShownQuestion>,
    }

    impl Harness {
        fn new(rows: usize) -> Self {
            Harness {
                watch: QuestionWatch::new(150),
                rows: FakeRows::new(rows),
                now: 0,
                got: Vec::new(),
            }
        }

        /// Output arrives: the buffer becomes `lines` and the watch hears it.
        fn write(&mut self, lines: Vec<String>) {
            *self.rows.lines.borrow_mut() = lines;
            self.watch.on_output(self.now);
        }

        /// Time passes by `ms`; the glue polls once the look is due.
        fn advance(&mut self, ms: u64) {
            self.now += ms;
            if let Some(due) = self.watch.next_due()
                && self.now >= due
                && let Some(shown) = self.watch.poll(self.now, &self.rows)
            {
                self.got.push(shown);
            }
        }
    }

    fn text(s: &str) -> ShownQuestion {
        ShownQuestion::Text(s.to_string())
    }

    #[test]
    fn reports_each_change_of_question_once_after_output_settles() {
        let mut h = Harness::new(40);
        h.write(at("run2-01-question-1"));
        h.write(at("run2-01-question-1"));
        assert!(h.got.is_empty());
        h.advance(150);
        assert_eq!(h.got, vec![text("Pick a colour?")]);
        h.write(at("run2-01-question-1"));
        h.advance(150);
        assert_eq!(h.got.len(), 1);
        h.write(at("run2-02-right"));
        h.advance(150);
        h.write(at("run2-08-enter-answer"));
        h.advance(150);
        assert_eq!(
            h.got,
            vec![
                text("Pick a colour?"),
                text("Pick a size?"),
                ShownQuestion::Review
            ]
        );
    }

    #[test]
    fn a_screen_that_never_stops_redrawing_is_still_read_within_the_max_wait() {
        // Rule 1695: output every 50 ms (under the 150 ms settle) used to put the look off for ever.
        let mut h = Harness::new(40);
        for _ in 0..(MAX_WAIT_MS / 50 + 4) {
            h.write(at("run2-01-question-1"));
            h.advance(50);
        }
        assert_eq!(h.got, vec![text("Pick a colour?")]);
        // The next burst gets its own wait, from its first output.
        let start = h.now;
        h.write(at("run2-02-right"));
        while h.got.len() < 2 && h.now - start <= MAX_WAIT_MS + 50 {
            h.advance(50);
            h.write(at("run2-02-right"));
        }
        assert_eq!(h.got[1], text("Pick a size?"));
        assert!(h.now - start <= MAX_WAIT_MS + 50);
    }

    /// Codex as recorded at 120 and 60 columns: it breaks a long address where the row ends (rule 1980).
    #[test]
    fn a_question_that_wraps_at_another_place_is_not_reported_again() {
        let form = |question: &[&str]| -> Vec<String> {
            ["", "  Question 1/1 (1 unanswered)"]
                .iter()
                .chain(question)
                .chain(&[
                    "",
                    "  › 1. Red   A warm shade.",
                    "    2. Blue  A cool shade.",
                    "",
                    "  tab to add notes | enter to submit answer | esc to interrupt",
                ])
                .map(|r| (*r).to_string())
                .collect()
        };
        let mut h = Harness::new(40);
        h.watch = QuestionWatch::with_reader(150, crate::codex_question::extract_codex_question);
        h.write(form(&["  Is https://example.com/a/very/long/path right?"]));
        h.advance(150);
        h.write(form(&[
            "  Is https://example.com/a/",
            "  very/long/path right?",
        ]));
        h.advance(150);
        assert_eq!(
            h.got,
            vec![ShownQuestion::Numbered {
                index: 0,
                size: 1,
                text: "Is https://example.com/a/very/long/path right?".into()
            }]
        );
    }

    #[test]
    fn a_question_that_wraps_at_another_place_is_kept_as_the_screen_shows_it_now() {
        let form = |question: &[&str]| -> Vec<String> {
            let mut rows = at("run2-01-question-1");
            let q = rows.iter().position(|r| r.starts_with("Pick a colour?"));
            let q = q.expect("the question");
            rows.splice(q..=q, question.iter().map(|r| (*r).to_string()));
            rows
        };
        let mut h = Harness::new(40);
        h.write(form(&["Delete C:\\demo\\docu", "ments\\cache?"]));
        h.advance(150);
        h.write(form(&["Delete C:\\demo\\documents\\cache?"]));
        h.advance(150);
        assert_eq!(h.got, vec![text("Delete C:\\demo\\docu ments\\cache?")]);
        assert_eq!(
            h.watch.current(),
            Some(&text("Delete C:\\demo\\documents\\cache?"))
        );
    }

    #[test]
    fn reports_the_same_question_again_after_the_widget_went_away() {
        let mut h = Harness::new(40);
        h.write(at("run2-02-right"));
        h.advance(150);
        h.write(vec!["PS C:\\> ".to_string()]);
        h.advance(150);
        h.write(at("run2-02-right"));
        h.advance(150);
        assert_eq!(h.got, vec![text("Pick a size?"), text("Pick a size?")]);
    }

    #[test]
    fn finds_a_widget_taller_than_the_pane() {
        let mut h = Harness::new(8);
        h.write(at("run2-02-right"));
        h.advance(150);
        assert_eq!(h.got, vec![text("Pick a size?")]);
    }

    #[test]
    fn follows_the_newer_of_two_widget_frames() {
        let mut h = Harness::new(50);
        h.write(at("run2-01-question-1"));
        h.advance(150);
        let mut both = at("run2-01-question-1");
        both.extend(at("run2-02-right"));
        h.write(both);
        h.advance(150);
        assert_eq!(h.got, vec![text("Pick a colour?"), text("Pick a size?")]);
    }

    #[test]
    fn reads_the_live_screen_while_the_user_has_scrolled_up() {
        let mut h = Harness::new(30);
        let mut lines = at("run2-01-question-1");
        lines.extend(std::iter::repeat_n("output".to_string(), 40));
        lines.extend(at("run2-02-right"));
        h.write(lines);
        h.advance(150);
        assert_eq!(h.got, vec![text("Pick a size?")]);
    }

    #[test]
    fn stops_on_dispose() {
        let mut h = Harness::new(40);
        h.write(at("run2-02-right"));
        h.watch.dispose();
        h.advance(500);
        h.write(at("run2-01-question-1"));
        h.advance(500);
        assert!(h.got.is_empty());
        assert_eq!(h.watch.next_due(), None);
    }

    /// Rule 1441: a permission prompt's line is kept beside the question, at each look, and goes with the prompt. What
    /// `poll` and `current` say is unchanged: a permission prompt is no widget question.
    #[test]
    fn keeps_the_permission_line_beside_the_question_and_drops_it_with_the_prompt() {
        let prompt: Vec<String> = [
            " Bash command",
            "",
            "   echo hi",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let mut h = Harness::new(40);
        assert_eq!(h.watch.looked_at(), None);
        h.write(prompt);
        h.advance(150);
        assert!(h.watch.looked_at().is_some(), "the look is dated");
        assert_eq!(h.watch.permission(), Some("Do you want to proceed?"));
        assert!(h.got.is_empty() && h.watch.current().is_none());
        h.write(vec!["PS C:\\> ".to_string()]);
        h.advance(150);
        assert_eq!(h.watch.permission(), None);
    }
}
