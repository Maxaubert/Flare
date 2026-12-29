//! Claude Code's AskUserQuestion form read whole off the screen, and the keys that fill one of its pages (session
//! bridge, forms; rules 1500 to 1506).
//!
//! A form shows one page at a time under its tab row (`←  ☐ Color  ☒ Features  ☐ Name  ✔ Submit  →`): a question with
//! numbered options, or after the last one the review of the answers ("Review your answers", then "Submit answers"
//! and "Cancel"). [`read_form`] reads the page: the tabs and which are answered (`☒`), the options with their check
//! boxes (`[ ]`, `[✔]`) when the question takes several answers, the cursor row (`❯`), the "Next" row and, on the
//! review, the answers listed.
//!
//! What a plugin may give, and the keys it takes ([`plan_multi`], [`plan_text`], [`plan_review`]):
//! - **Several answers.** The set of reported options to tick. Each is reached with Down or Up and ticked with Space;
//!   an option already ticked that was asked for gets no key, one ticked that was not asked for refuses the whole
//!   answer (nothing is ever unticked). Then Right moves on to the next page (2.1.301), or Down onto "Next" and Enter
//!   (2.1.351, where Right leaves only from an option's row).
//! - **A typed answer** (the "Type something" row) on a question that takes one answer: the cursor is moved onto that
//!   row, the text typed, and Enter pressed once the row shows exactly that text.
//! - **The review:** Submit or Cancel, the cursor moved onto that row, then Enter.
//!
//! The whole plan is made from one reading of the screen before the first key, and each step says what the screen
//! must show after its key ([`Expect`]). [`check_step`] compares: the expected screen goes on to the next key, the
//! screen from before the key waits a little, anything else stops the plan with nothing more pressed. So a key never
//! lands on a row that was not read, and no option that was not asked for is ever ticked.
//!
//! Measured on Claude Code 2.1.301 (`tests/fixtures/question_widget_screens.json`): Space ticks the `❯` row, Right shows
//! the next question, typed text stands in the "Type something" row, the review's rows; there Down, Up and Enter on the
//! review are derived (`form_screens.json`). Measured on 2.1.351 (`tests/fixtures/question_screens_measured.json`,
//! 2026-12-17, tools/question-probe), every key the plans press: Down and Up move the `❯` one row, Space ticks, Enter on
//! "Next" moves on, Left back keeps the ticks, typed text replaces "Type something else" at once, Enter on the review
//! presses the `❯` row; and the planner's keys drove a real claude to submit. The step checks hold either way: a key
//! that does something else stops the plan.

use regex::Regex;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::LazyLock;

use crate::question_widget::{
    MORE_OPTIONS, ShownQuestion, TabStyle, ask_review, extract_question, tab_labels, tab_row,
    with_whole_tab_row,
};

/// The longest typed answer (characters).
pub const TEXT_MAX: usize = 500;
/// The most keys one answer may press.
pub const MAX_STEPS: usize = 40;

static OPTION_ROW: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(❯\s*)?([0-9]{1,2})\.(?:\s+(.*?))?\s*$").expect("OPTION_ROW")
});
static TICK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[(.)\]\s*(.*)$").expect("TICK"));
/// The row under the options that moves on: "Next", or "Submit" on a 2.1.351 form of one question.
static NEXT_ROW: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(❯\s*)?(?:Next|Submit)\s*$").expect("NEXT_ROW"));
static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*─{3,}\s*$").expect("RULE"));
static REVIEW_Q: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*●\s+(.*?)\s*$").expect("REVIEW_Q"));
static REVIEW_A: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*→\s+(.*?)\s*$").expect("REVIEW_A"));
static NOT_ALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)not answered all questions").expect("NOT_ALL"));
/// The form key's hash key: random for each run of Flare.
static FORM_KEY: LazyLock<RandomState> = LazyLock::new(RandomState::new);

/// A key a form answer presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormKey {
    Up,
    Down,
    Right,
    Space,
    Enter,
    /// Shift+Tab: approves a plan with the words typed (`plan`). No form answer presses it.
    BackTab,
}

impl FormKey {
    pub fn name(self) -> &'static str {
        match self {
            FormKey::Up => "Up",
            FormKey::Down => "Down",
            FormKey::Right => "Right",
            FormKey::Space => "Space",
            FormKey::Enter => "Enter",
            FormKey::BackTab => "Shift+Tab",
        }
    }

    /// The bytes of the key, with the terminal's cursor-key mode.
    pub fn bytes(self, app_cursor: bool) -> &'static [u8] {
        match (self, app_cursor) {
            (FormKey::Up, false) => b"\x1b[A",
            (FormKey::Up, true) => b"\x1bOA",
            (FormKey::Down, false) => b"\x1b[B",
            (FormKey::Down, true) => b"\x1bOB",
            (FormKey::Right, false) => b"\x1b[C",
            (FormKey::Right, true) => b"\x1bOC",
            (FormKey::Space, _) => b" ",
            (FormKey::Enter, _) => b"\r",
            (FormKey::BackTab, _) => b"\x1b[Z",
        }
    }
}

/// One tab of the tab row, Submit left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormTab {
    pub label: String,
    /// Its box is `☒`: the question has an answer.
    pub answered: bool,
}

/// One numbered row of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormOption {
    pub number: u8,
    /// Its words, the check box left out.
    pub label: String,
    /// Its check box: None when it has none (a question that takes one answer, the review).
    pub tick: Option<bool>,
    /// The indented rows under it (a description, or the rest of a wrapped typed answer).
    pub more: Vec<String>,
}

/// Where the `❯` stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormCursor {
    Option(u8),
    Next,
}

/// What the page is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormPage {
    /// A question, with its words.
    Question(String),
    /// The review: each question and the answer listed, and whether all were answered.
    Review {
        answers: Vec<(String, String)>,
        complete: bool,
    },
}

/// A form's page as read off the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormScreen {
    pub page: FormPage,
    pub tabs: Vec<FormTab>,
    pub options: Vec<FormOption>,
    pub cursor: Option<FormCursor>,
    /// The page has a "Next" row (a question that takes several answers; "Submit" on a 2.1.351 form of one question).
    pub has_next: bool,
    /// The layout of the widget (Claude Code 2.1.301 or 2.1.351), which decides the keys that leave a page.
    pub style: TabStyle,
}

/// Words compared: one space between words, case ignored, a trailing full stop dropped.
pub fn norm(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_end_matches('.').trim().to_lowercase()
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The form on these rows (the last tab row is the live one), or None when no form page can be read whole: no tab
/// row, no hint row under a question, options not numbered 1, 2, 3 ..., or two cursors.
pub fn read_form(rows: &[String]) -> Option<FormScreen> {
    if crate::question::input_box_up(rows) {
        return None;
    }
    let rows = &*with_whole_tab_row(rows);
    let shown = extract_question(rows)?;
    let (tab, style) = tab_row(rows)?;
    let tabs: Vec<FormTab> = tab_labels(&rows[tab], style)?
        .into_iter()
        .map(|(label, answered)| FormTab { label, answered })
        .collect();
    let (page, block) = match shown {
        ShownQuestion::Text(t) | ShownQuestion::Numbered { text: t, .. } => {
            // The widget must be the lowest thing on the rows (rule 1507).
            let hint = crate::question_widget::lowest_hint(rows, tab)?;
            (FormPage::Question(t), &rows[tab + 1..hint])
        }
        ShownQuestion::Review if style != TabStyle::Arrows => {
            // 2.1.351: no heading and no warning; a question left out reads "Not answered".
            let answers = ask_review(rows, tab)?;
            let hint = crate::question_widget::lowest_hint(rows, tab)?;
            let complete = tabs.iter().all(|t| t.answered)
                && answers.len() == tabs.len()
                && answers.iter().all(|(q, a)| {
                    !q.trim().is_empty() && !a.trim().is_empty() && norm(a) != "not answered"
                });
            (FormPage::Review { answers, complete }, &rows[tab + 1..hint])
        }
        ShownQuestion::Review => {
            let block = &rows[tab + 1..];
            let mut answers = Vec::new();
            let mut q: Option<String> = None;
            for r in block {
                if let Some(c) = REVIEW_Q.captures(r) {
                    q = Some(c[1].to_string());
                } else if let Some(c) = REVIEW_A.captures(r)
                    && let Some(question) = q.take()
                {
                    answers.push((question, c[1].to_string()));
                } else if let Some(question) = q.as_mut()
                    && !r.trim().is_empty()
                {
                    // A long question wraps onto the rows under its `●`.
                    question.push(' ');
                    question.push_str(r.trim());
                }
            }
            // Complete only on a positive reading (rule 1508): no warning, every tab answered, one non-empty answer
            // listed for each. A review that does not parse so, or whose warning is worded otherwise, is not.
            let complete = !block.iter().any(|r| NOT_ALL.is_match(r))
                && tabs.iter().all(|t| t.answered)
                && answers.len() == tabs.len()
                && answers
                    .iter()
                    .all(|(q, a)| !q.trim().is_empty() && !a.trim().is_empty());
            (FormPage::Review { answers, complete }, block)
        }
    };
    let mut options: Vec<FormOption> = Vec::new();
    let mut cursors: Vec<FormCursor> = Vec::new();
    let mut has_next = false;
    // Rows after the options' start that are not under an option (a rule, "Next") end the option above.
    let mut open = false;
    for r in block {
        if let Some(c) = OPTION_ROW.captures(r) {
            let number: u8 = c[2].parse().ok()?;
            let words = c.get(3).map_or("", |m| m.as_str()).to_string();
            let (label, tick) = match TICK.captures(&words) {
                Some(t) => (t[2].to_string(), Some(&t[1] != " ")),
                // 2.1.351 marks the answer given to a question that takes one with a trailing `✔`.
                None if style != TabStyle::Arrows => match words.strip_suffix(" ✔") {
                    Some(w) => (w.trim_end().to_string(), None),
                    None => (words, None),
                },
                None => (words, None),
            };
            if c.get(1).is_some() {
                cursors.push(FormCursor::Option(number));
            }
            options.push(FormOption {
                number,
                label,
                tick,
                more: Vec::new(),
            });
            open = true;
        } else if let Some(c) = NEXT_ROW.captures(r) {
            has_next = true;
            if c.get(1).is_some() {
                cursors.push(FormCursor::Next);
            }
            open = false;
        } else if RULE.is_match(r) || r.trim().is_empty() || MORE_OPTIONS.is_match(r) {
            open = false;
        } else if open
            && r.starts_with(char::is_whitespace)
            && let Some(o) = options.last_mut()
        {
            o.more.push(r.trim().to_string());
        } else {
            open = false;
        }
    }
    let in_order = options
        .iter()
        .enumerate()
        .all(|(i, o)| usize::from(o.number) == i + 1);
    if !in_order || options.is_empty() || cursors.len() > 1 {
        return None;
    }
    Some(FormScreen {
        page,
        tabs,
        options,
        cursor: cursors.first().copied(),
        has_next,
        style,
    })
}

/// A keyed digest of the form's tab labels (`f` and 16 hex): the same form on every page, another form with other tabs
/// another key. Random for each run, so it is only compared inside the run that gave it.
pub fn form_key(tabs: &[FormTab]) -> String {
    let mut h = FORM_KEY.build_hasher();
    for t in tabs {
        h.write(norm(&t.label).as_bytes());
        h.write(b"\n");
    }
    format!("f{:016x}", h.finish())
}

impl FormScreen {
    /// The form's key ([`form_key`]).
    pub fn form(&self) -> String {
        form_key(&self.tabs)
    }

    /// What does not change while a page is filled in: the page's words, the tabs' labels and the options' words, the
    /// typed-answer row's left out (typing changes it). Ticks, the tabs' boxes and the cursor are left out too.
    fn shape(&self, text_row: Option<u8>) -> String {
        let page = match &self.page {
            FormPage::Question(t) => format!("q:{t}"),
            FormPage::Review { .. } => "review".to_string(),
        };
        let tabs: Vec<String> = self.tabs.iter().map(|t| norm(&t.label)).collect();
        let opts: Vec<String> = self
            .options
            .iter()
            .filter(|o| Some(o.number) != text_row)
            .map(|o| format!("{}:{}", o.number, norm(&o.label)))
            .collect();
        format!("{page}\n{}\n{}", tabs.join("|"), opts.join("|"))
    }

    fn ticks(&self) -> Vec<Option<bool>> {
        self.options.iter().map(|o| o.tick).collect()
    }

    /// The words the typed-answer row `n` shows, its wrapped rows joined.
    fn row_text(&self, n: u8) -> Option<String> {
        let o = self.options.get(usize::from(n).checked_sub(1)?)?;
        let mut words = vec![o.label.clone()];
        words.extend(o.more.iter().cloned());
        Some(words.join(" "))
    }

    /// The ticked options' words, for the listing.
    pub fn ticked(&self) -> Vec<String> {
        self.options
            .iter()
            .filter(|o| o.tick == Some(true))
            .map(|o| o.label.clone())
            .collect()
    }
}

/// What a step types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormInput {
    Key(FormKey),
    Text(String),
}

impl FormInput {
    pub fn name(&self) -> String {
        match self {
            FormInput::Key(k) => k.name().to_string(),
            FormInput::Text(t) => format!("type \"{t}\""),
        }
    }
}

/// What the screen must show after a step's key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expect {
    /// The same page, the cursor here, these check boxes, and when `typed` is set the typed-answer row showing it.
    At {
        cursor: FormCursor,
        ticks: Vec<Option<bool>>,
        typed: Option<String>,
    },
    /// The page moved on: another question, the review, or no form at all.
    Left,
}

/// One key and what it must lead to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormStep {
    pub input: FormInput,
    pub expect: Expect,
}

/// A whole answer's keys, made from one reading of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormPlan {
    pub steps: Vec<FormStep>,
    /// The page as read before the first key.
    pub start: FormScreen,
    /// The typed-answer row's number, when the page has one.
    pub text_row: Option<u8>,
    /// What was asked, for the log and the reply (the options' words, the text, or submit / cancel).
    pub picked: Vec<String>,
}

impl FormPlan {
    /// The keys, in words, for the log.
    pub fn keys(&self) -> Vec<String> {
        self.steps.iter().map(|s| s.input.name()).collect()
    }
}

/// How a step went, read off the screen after its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepCheck {
    /// The screen shows what the key should lead to.
    Done,
    /// The screen still shows what it showed before the key (or part of a typed text): look again a little later.
    Wait,
    /// Anything else: stop, nothing more is pressed.
    Wrong(String),
}

/// The option's words are `want`: its row alone, or with the rows wrapped under it (a long label goes on over the
/// indented rows under its number, its description after them).
fn label_is(o: &FormOption, want: &str) -> bool {
    let want = norm(want);
    let mut words = o.label.clone();
    if norm(&words) == want {
        return true;
    }
    for more in &o.more {
        words.push(' ');
        words.push_str(more);
        let n = norm(&words);
        if n == want {
            return true;
        }
        if !want.starts_with(&n) {
            return false;
        }
    }
    false
}

/// The words the typed-answer row shows before anything is typed: "Type something." (2.1.301) or "Type something
/// else" (2.1.351).
pub fn is_type_row(label: &str) -> bool {
    matches!(
        norm(label).as_str(),
        "type something" | "type something else"
    )
}

/// The checks every plan of a question makes: the page is a question whose first options are the reported ones, in
/// order, followed by the "Type something" row. Returns that row's number.
fn question_rows(s: &FormScreen, reported: &[String], several: bool) -> Result<u8, String> {
    if !matches!(s.page, FormPage::Question(_)) {
        return Err("the screen shows no question of the form".into());
    }
    if reported.is_empty() {
        return Err(
            "Flare has no reported options for this question, so nothing was pressed".into(),
        );
    }
    let n = reported.len();
    let shown = s.options.len();
    if shown <= n && s.options.iter().zip(reported).all(|(o, r)| label_is(o, r)) {
        return Err(
            "the tab is too short to show every option, so nothing was pressed: make it taller"
                .into(),
        );
    }
    let same = s.options.len() > n && reported.iter().zip(&s.options).all(|(r, o)| label_is(o, r));
    if !same {
        return Err(
            "the options on screen differ from the reported ones, so nothing was pressed".into(),
        );
    }
    let boxes = s.options[..=n].iter().all(|o| o.tick.is_some());
    let none = s.options[..=n].iter().all(|o| o.tick.is_none());
    if several && !(boxes && s.has_next) {
        return Err("the question on screen takes one answer: give one option".into());
    }
    if !several && !none {
        return Err(
            "the question on screen takes several answers: give the options to tick (labels)"
                .into(),
        );
    }
    Ok(n as u8 + 1)
}

/// The row a cursor stands on, as a number: the "Next" row counts as the one after `text_row`.
fn position(c: FormCursor, text_row: u8) -> u8 {
    match c {
        FormCursor::Option(n) => n,
        FormCursor::Next => text_row + 1,
    }
}

fn cursor_at(p: u8, text_row: u8) -> FormCursor {
    if p > text_row {
        FormCursor::Next
    } else {
        FormCursor::Option(p)
    }
}

/// The Down or Up steps from `from` to `to`, each expecting the cursor one row on.
fn moves(steps: &mut Vec<FormStep>, from: u8, to: u8, text_row: u8, ticks: &[Option<bool>]) -> u8 {
    let mut at = from;
    while at != to {
        let key = if to > at { FormKey::Down } else { FormKey::Up };
        at = if to > at { at + 1 } else { at - 1 };
        steps.push(FormStep {
            input: FormInput::Key(key),
            expect: Expect::At {
                cursor: cursor_at(at, text_row),
                ticks: ticks.to_vec(),
                typed: None,
            },
        });
    }
    at
}

fn too_long(steps: &[FormStep]) -> Result<(), String> {
    if steps.len() > MAX_STEPS {
        Err(format!("that answer needs more than {MAX_STEPS} keys"))
    } else {
        Ok(())
    }
}

/// The keys that tick exactly `wanted` (words of reported options) on a question that takes several answers, then
/// move on with Right. Refused: an option not reported, one asked twice, an option or the typed row ticked on screen
/// that was not asked for, no cursor on an option.
pub fn plan_multi(
    s: &FormScreen,
    reported: &[String],
    wanted: &[String],
) -> Result<FormPlan, String> {
    let text_row = question_rows(s, reported, true)?;
    if wanted.is_empty() {
        return Err("give at least one option to tick".into());
    }
    let mut want: Vec<u8> = Vec::new();
    for w in wanted {
        let mut hits = reported
            .iter()
            .enumerate()
            .filter(|(_, r)| norm(r) == norm(w));
        let (Some((i, _)), None) = (hits.next(), hits.next()) else {
            return Err(format!(
                "\"{w}\" is not one of the question's options, so nothing was pressed"
            ));
        };
        let n = i as u8 + 1;
        if want.contains(&n) {
            return Err(format!("\"{w}\" is asked twice"));
        }
        want.push(n);
    }
    want.sort_unstable();
    for o in &s.options[..usize::from(text_row)] {
        if o.tick == Some(true) && !want.contains(&o.number) {
            return Err(format!(
                "\"{}\" is ticked on screen but was not asked for; Flare never unticks, so nothing was pressed",
                o.label
            ));
        }
    }
    let Some(c) = s.cursor else {
        return Err("the cursor is not on an option, so nothing was pressed".into());
    };
    // On an option, the typed row or Next; a row under the typed one ("Chat about this") is refused before any key.
    if matches!(c, FormCursor::Option(n) if n > text_row) {
        return Err("the cursor is not on an option, so nothing was pressed".into());
    }
    let mut at = position(c, text_row);
    let mut ticks = s.ticks();
    let mut steps = Vec::new();
    for &n in &want {
        if ticks[usize::from(n) - 1] == Some(true) {
            continue;
        }
        at = moves(&mut steps, at, n, text_row, &ticks);
        ticks[usize::from(n) - 1] = Some(true);
        steps.push(FormStep {
            input: FormInput::Key(FormKey::Space),
            expect: Expect::At {
                cursor: FormCursor::Option(n),
                ticks: ticks.clone(),
                typed: None,
            },
        });
    }
    match s.style {
        // 2.1.301: Right shows the next question (measured).
        TabStyle::Arrows => {}
        // 2.1.351: Right leaves only from an option's row, and on a form of one question it moves to "Submit"; so the
        // cursor goes down onto the "Next" ("Submit") row and Enter presses it (measured 2026-12-17).
        TabStyle::Ask | TabStyle::AskLone => {
            if !s.has_next {
                return Err("the page shows no Next row, so nothing was pressed".into());
            }
            moves(&mut steps, at, text_row + 1, text_row, &ticks);
        }
    }
    steps.push(FormStep {
        input: FormInput::Key(if s.style == TabStyle::Arrows {
            FormKey::Right
        } else {
            FormKey::Enter
        }),
        expect: Expect::Left,
    });
    too_long(&steps)?;
    Ok(FormPlan {
        steps,
        start: s.clone(),
        text_row: Some(text_row),
        picked: want
            .iter()
            .map(|n| reported[usize::from(*n) - 1].clone())
            .collect(),
    })
}

/// The keys that type `text` into the "Type something" row of a question that takes one answer and press Enter once
/// the row shows it. Refused on a question with several answers, when the row already holds a draft, or with no cursor
/// on an option. The caller checked the text's characters (`plugin_answer::answer_text_refusal`); an empty, over-long
/// or control text is refused here again.
pub fn plan_text(s: &FormScreen, reported: &[String], text: &str) -> Result<FormPlan, String> {
    if text.trim().is_empty()
        || text.chars().count() > TEXT_MAX
        || text.chars().any(char::is_control)
    {
        return Err(format!(
            "a typed answer is one line of 1 to {TEXT_MAX} characters"
        ));
    }
    if text
        .chars()
        .next()
        .is_some_and(|c| c.is_whitespace() || c.is_ascii_digit())
    {
        return Err(
            "a typed answer may not start with a space or a digit (a digit off the Type something row picks an \
             option), so nothing was pressed"
                .into(),
        );
    }
    let text_row = question_rows(s, reported, false)?;
    let row = &s.options[usize::from(text_row) - 1];
    if !is_type_row(&row.label) || !row.more.is_empty() {
        return Err(
            "the Type something row already holds text: clear it in Flare first, nothing was pressed".into(),
        );
    }
    let Some(FormCursor::Option(c)) = s.cursor else {
        return Err("the cursor is not on an option, so nothing was pressed".into());
    };
    if c > text_row {
        return Err("the cursor is not on an option, so nothing was pressed".into());
    }
    let ticks = s.ticks();
    let mut steps = Vec::new();
    moves(&mut steps, c, text_row, text_row, &ticks);
    // The first character goes alone, and the rest only once the row shows exactly it (rule 1509): should the row not
    // take text, one character is all that lands, and it is never a digit (a digit off the row picks an option).
    let mut chars = text.chars();
    let first: String = chars.next().into_iter().collect();
    let rest: String = chars.collect();
    for (input, typed) in [(first.clone(), first), (rest, text.to_string())] {
        if input.is_empty() {
            continue;
        }
        steps.push(FormStep {
            input: FormInput::Text(input),
            expect: Expect::At {
                cursor: FormCursor::Option(text_row),
                ticks: ticks.clone(),
                typed: Some(typed),
            },
        });
    }
    steps.push(FormStep {
        input: FormInput::Key(FormKey::Enter),
        expect: Expect::Left,
    });
    too_long(&steps)?;
    Ok(FormPlan {
        steps,
        start: s.clone(),
        text_row: Some(text_row),
        picked: vec![text.to_string()],
    })
}

/// What a plugin may do on the review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewAction {
    Submit,
    Cancel,
}

impl ReviewAction {
    pub fn parse(s: &str) -> Option<ReviewAction> {
        match s {
            "submit" => Some(ReviewAction::Submit),
            "cancel" => Some(ReviewAction::Cancel),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ReviewAction::Submit => "submit",
            ReviewAction::Cancel => "cancel",
        }
    }
}

/// The keys that press the review's own "Submit answers" or "Cancel": the cursor moved onto it, then Enter. Refused
/// on any other page, without exactly one row of those words, and a submit while the review says not every question
/// was answered.
pub fn plan_review(s: &FormScreen, action: ReviewAction) -> Result<FormPlan, String> {
    let FormPage::Review { complete, .. } = &s.page else {
        return Err("the screen shows no review of the answers".into());
    };
    if action == ReviewAction::Submit && !complete {
        return Err(
            "the review says not every question was answered: answer the rest or cancel".into(),
        );
    }
    let want = match action {
        ReviewAction::Submit => "submit answers",
        ReviewAction::Cancel => "cancel",
    };
    let mut hits = s.options.iter().filter(|o| norm(&o.label) == want);
    let (Some(target), None) = (hits.next(), hits.next()) else {
        return Err(format!(
            "the review shows no single \"{want}\" row, so nothing was pressed"
        ));
    };
    if s.options.iter().any(|o| o.tick.is_some()) {
        return Err("the review's rows are not as expected, so nothing was pressed".into());
    }
    let Some(FormCursor::Option(c)) = s.cursor else {
        return Err("the review shows no cursor, so nothing was pressed".into());
    };
    let last = s.options.len() as u8;
    let ticks = s.ticks();
    let mut steps = Vec::new();
    moves(&mut steps, c, target.number, last, &ticks);
    steps.push(FormStep {
        input: FormInput::Key(FormKey::Enter),
        expect: Expect::Left,
    });
    too_long(&steps)?;
    Ok(FormPlan {
        steps,
        start: s.clone(),
        text_row: None,
        picked: vec![action.name().to_string()],
    })
}

/// The screen's state as a step compares it: the cursor, the check boxes, the typed row's words.
fn state_of(
    s: &FormScreen,
    text_row: Option<u8>,
) -> (Option<FormCursor>, Vec<Option<bool>>, Option<String>) {
    (s.cursor, s.ticks(), text_row.and_then(|n| s.row_text(n)))
}

/// What the screen should have shown before step `k`'s key: the start, or step `k - 1`'s expectation.
fn before(plan: &FormPlan, k: usize) -> (Option<FormCursor>, Vec<Option<bool>>, Option<String>) {
    let start = state_of(&plan.start, plan.text_row);
    match k.checked_sub(1).and_then(|p| plan.steps.get(p)) {
        Some(FormStep {
            expect:
                Expect::At {
                    cursor,
                    ticks,
                    typed,
                },
            ..
        }) => (Some(*cursor), ticks.clone(), typed.clone().or(start.2)),
        _ => start,
    }
}

fn describe(c: Option<FormCursor>) -> String {
    match c {
        Some(FormCursor::Option(n)) => format!("option {n}"),
        Some(FormCursor::Next) => "Next".into(),
        None => "no row".into(),
    }
}

/// How step `k` of `plan` went, by the page now on screen (None: no form page could be read). `gone`: the form is
/// over for a reason the caller read positively (Claude's prompt box is up, or the tab no longer asks). A step that
/// leaves the page is done only on another readable page or with `gone`; an unreadable screen waits (rule 1510).
pub fn check_step(plan: &FormPlan, k: usize, now: Option<&FormScreen>, gone: bool) -> StepCheck {
    let Some(step) = plan.steps.get(k) else {
        return StepCheck::Wrong("no such step".into());
    };
    let same_page = now.is_some_and(|s| s.shape(plan.text_row) == plan.start.shape(plan.text_row));
    match &step.expect {
        Expect::Left => {
            if same_page || (now.is_none() && !gone) {
                StepCheck::Wait
            } else {
                StepCheck::Done
            }
        }
        Expect::At {
            cursor,
            ticks,
            typed,
        } => {
            let Some(s) = now.filter(|_| same_page) else {
                return StepCheck::Wrong(
                    "the form left this page before its keys were all pressed".into(),
                );
            };
            let (c, t, row) = state_of(s, plan.text_row);
            let typed_ok = typed
                .as_ref()
                .is_none_or(|want| row.as_deref().is_some_and(|r| squash(r) == squash(want)));
            if c == Some(*cursor) && t == *ticks && typed_ok {
                return StepCheck::Done;
            }
            let (bc, bt, brow) = before(plan, k);
            if c == bc && t == bt && (typed.is_none() || row == brow) {
                return StepCheck::Wait;
            }
            if let (Some(want), Some(r)) = (typed, row.as_deref())
                && c == Some(*cursor)
                && t == *ticks
                && squash(want).starts_with(&squash(r))
            {
                return StepCheck::Wait;
            }
            if t != *ticks {
                StepCheck::Wrong("the check boxes on screen are not the ones expected".into())
            } else if c != Some(*cursor) {
                StepCheck::Wrong(format!(
                    "the cursor is on {}, not on {}",
                    describe(c),
                    describe(Some(*cursor))
                ))
            } else {
                StepCheck::Wrong("the Type something row does not show the text".into())
            }
        }
    }
}

#[cfg(test)]
mod tests;
