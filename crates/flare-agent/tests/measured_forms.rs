//! AskUserQuestion forms as Claude Code 2.1.351 draws them, MEASURED on 2026-12-17 with tools/question-probe (a hidden
//! ConPTY, a fake local API): `tests/fixtures/question_screens_measured.json`. Rules 1500 to 1506, 1683 and 1684.
//!
//! The `plan3` and `plan1` runs pressed exactly the keys the planner gives, a shot after each, and the fake API got the
//! answers back (Apple+Cherry, "teal", Monday+Friday; Apple+Cherry for the lone question), as `_about.answers_sent`
//! records. So replaying those shots through `check_step` is the planner against the real widget.

use flare_agent::form_widget::{
    FormCursor, FormPage, FormPlan, FormScreen, ReviewAction, StepCheck, check_step, plan_multi,
    plan_review, plan_text, read_form,
};
use flare_agent::live_prompt::{ChoicePick, PromptKind, choice_key, live_prompt};
use flare_agent::question::{looks_like_question, prompt_box_up};
use flare_agent::question_widget::{ShownQuestion, TabStyle, extract_question};
use serde_json::Value;
use std::sync::LazyLock;

static ALL: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("fixtures/question_screens_measured.json"))
        .expect("fixture parses")
});

fn at(name: &str) -> Vec<String> {
    ALL[name]
        .as_array()
        .unwrap_or_else(|| panic!("no shot {name}"))
        .iter()
        .map(|v| v.as_str().expect("row").to_string())
        .collect()
}

fn words(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| (*s).to_string()).collect()
}

fn fruits() -> Vec<String> {
    words(&["Apple", "Banana", "Cherry", "Mango"])
}

fn days() -> Vec<String> {
    words(&["Monday", "Wednesday", "Friday", "Sunday"])
}

fn form(name: &str) -> FormScreen {
    read_form(&at(name)).unwrap_or_else(|| panic!("{name} reads as a form"))
}

fn ticks(s: &FormScreen) -> Vec<Option<bool>> {
    s.options.iter().map(|o| o.tick).collect()
}

/// Every shot of a run, in the order taken (the fixture keeps it).
fn shots(run: &str) -> Vec<(String, Vec<String>)> {
    ALL.as_object()
        .unwrap()
        .keys()
        .filter(|k| k.starts_with(&format!("{run}/")))
        .map(|k| (k.clone(), at(k)))
        .collect()
}

#[test]
fn the_fixture_is_measured_on_2_1_351() {
    let about = &ALL["_about"];
    assert!(about["claude"].as_str().unwrap().starts_with("2.1.351"));
    assert!(about["how"].as_str().unwrap().starts_with("MEASURED"));
}

/// Rule 1683: the 2.1.351 page with several answers reads whole: the question, its tab row with no glyphs (`Ask`
/// first, Submit last, an answered tab ending in `✔`), the check boxes, the "Type something else" row and Next.
#[test]
fn a_page_with_several_answers_reads_whole() {
    let rows = at("form3/q1-initial");
    assert_eq!(
        extract_question(&rows),
        Some(ShownQuestion::Text("Which fruits do you like?".into()))
    );
    let s = form("form3/q1-initial");
    assert_eq!(s.style, TabStyle::Ask);
    assert_eq!(
        s.page,
        FormPage::Question("Which fruits do you like?".into())
    );
    let tabs: Vec<(&str, bool)> = s
        .tabs
        .iter()
        .map(|t| (t.label.as_str(), t.answered))
        .collect();
    assert_eq!(
        tabs,
        [("Fruits", false), ("Colour", false), ("Days", false)]
    );
    let labels: Vec<&str> = s.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Apple", "Banana", "Cherry", "Mango", "Type something else"]
    );
    assert_eq!(ticks(&s), vec![Some(false); 5]);
    assert_eq!(s.cursor, Some(FormCursor::Option(1)));
    assert!(s.has_next);
    // A tick shows in its box and on its tab at once.
    let t = form("form3/q1-space-apple");
    assert_eq!(ticks(&t)[0], Some(true));
    assert!(t.tabs[0].answered);
    // Left back onto a page keeps its ticks (derived before, measured now).
    assert_eq!(
        ticks(&form("form3/q1-left-back")),
        [
            Some(true),
            Some(false),
            Some(true),
            Some(false),
            Some(false)
        ]
    );
    // The cursor on Next.
    assert_eq!(form("plan3/q1-07-Down").cursor, Some(FormCursor::Next));
}

/// Rules 1445 and 1683: the multi-select page is a choice prompt with a digest (the bug of 2026-12-17: it had none), and
/// the digest does not change when the cursor moves, though 2.1.351 rewords its hint for the cursor's row.
#[test]
fn a_page_with_several_answers_has_a_digest_the_cursor_leaves_alone() {
    let p = live_prompt(&at("form3/q1-initial")).expect("a prompt with a digest");
    assert_eq!(p.kind, PromptKind::Choice);
    assert_eq!(p.text, "Which fruits do you like?");
    assert!(p.digest.starts_with('d') && p.digest.len() == 17);
    let moved = live_prompt(&at("form3/q1-down")).unwrap();
    assert_eq!(moved.digest, p.digest);
    // The single-answer page: the hint differs on the typed row, the digest does not.
    let a = live_prompt(&at("form3/q2-down")).unwrap();
    let b = live_prompt(&at("form3/q2-down-to-type")).unwrap();
    assert_eq!(a.digest, b.digest);
    assert!(
        !p.rows.iter().any(|r| r.contains("esc to cancel")),
        "the hint is not in the digest: {:?}",
        p.rows
    );
    // A digit is never a choice on it (a digit toggles a box there, measured).
    assert!(choice_key(&p.options, &fruits(), &ChoicePick::Index(1)).is_err());
    assert_ne!(
        ticks(&form("digits/d-q1-digit-2")),
        ticks(&form("digits/d-q1-initial"))
    );
}

/// Rule 1683: every measured page of a question, under any hint, reads as a question, a prompt and a form, and counts
/// as a question on screen; once submitted, none does.
#[test]
fn every_measured_question_page_reads() {
    let mut pages = 0;
    for (name, rows) in ALL
        .as_object()
        .unwrap()
        .keys()
        // Options scrolled out above ("↑ 3 more"): read in part, its own test.
        .filter(|k| {
            !k.starts_with('_') && *k != "wide4-40-short/w4s-down4" && *k != "wide4-40-short/final"
        })
        .map(|k| (k, at(k)))
    {
        if input_box_up_rows(&rows) {
            assert!(read_form(&rows).is_none(), "{name}");
            assert!(live_prompt(&rows).is_none(), "{name}");
            continue;
        }
        pages += 1;
        assert!(looks_like_question(&rows), "{name}: a question on screen");
        assert!(read_form(&rows).is_some(), "{name}: a form");
        let p = live_prompt(&rows).unwrap_or_else(|| panic!("{name}: a prompt"));
        let review = matches!(extract_question(&rows), Some(ShownQuestion::Review));
        assert_eq!(
            p.kind,
            if review {
                PromptKind::Review
            } else {
                PromptKind::Choice
            },
            "{name}"
        );
    }
    assert!(pages > 80, "{pages}");
}

fn input_box_up_rows(rows: &[String]) -> bool {
    prompt_box_up(rows)
}

/// Rule 1683: a page with one answer: options without boxes, the answer given marked with a trailing `✔` (left out of
/// its words), a digit picks it, and typed text stands in the "Type something else" row.
#[test]
fn a_page_with_one_answer_reads_and_takes_a_digit_or_text() {
    let s = form("form3/q2-right");
    let labels: Vec<&str> = s.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(labels, ["Red", "Blue", "Type something else"]);
    assert_eq!(ticks(&s), vec![None; 3]);
    assert!(!s.has_next);
    let p = live_prompt(&at("form3/q2-right")).unwrap();
    assert_eq!(
        choice_key(&p.options, &words(&["Red", "Blue"]), &ChoicePick::Index(2)),
        Ok(2)
    );
    let back = form("form2/f2-review-left");
    assert_eq!(back.options[0].label, "Small");
    assert_eq!(form("form3/q2-type-teal").options[2].label, "teal");
    // The lone question with one answer: `Ask · Colour`, no Submit tab.
    let lone = form("single1/s1-initial");
    assert_eq!(lone.style, TabStyle::AskLone);
    assert_eq!(lone.tabs.len(), 1);
    assert_eq!(lone.tabs[0].label, "Colour");
}

/// Rule 1503: the 2.1.351 review has no heading: `Label:  answer` rows, then Submit answers and Cancel. It is complete
/// only when every tab is answered and no answer reads "Not answered"; a long answer wrapped over rows is joined.
#[test]
fn the_review_reads_with_its_answers_by_tab() {
    let rows = at("form3/review-right");
    assert_eq!(extract_question(&rows), Some(ShownQuestion::Review));
    let s = form("form3/review-right");
    assert_eq!(
        s.page,
        FormPage::Review {
            answers: vec![
                ("Fruits".into(), "Apple, Cherry".into()),
                ("Colour".into(), "teal".into()),
                ("Days".into(), "Monday, Friday".into()),
            ],
            complete: true,
        }
    );
    let p = live_prompt(&rows).unwrap();
    assert_eq!(p.kind, PromptKind::Review);
    assert!(
        p.rows.iter().any(|r| r == "Fruits: Apple, Cherry"),
        "{:?}",
        p.rows
    );
    assert_eq!(
        plan_review(&s, ReviewAction::Submit).unwrap().keys(),
        ["Enter"]
    );
    assert_eq!(
        plan_review(&s, ReviewAction::Cancel).unwrap().keys(),
        ["Down", "Enter"]
    );
    // A question left out: not complete, so no submit; cancel stays.
    let part = form("form2/f2-q2-enter-small");
    assert!(matches!(
        part.page,
        FormPage::Review {
            complete: false,
            ..
        }
    ));
    assert!(plan_review(&part, ReviewAction::Submit).is_err());
    assert!(plan_review(&part, ReviewAction::Cancel).is_ok());
    // A wrapped answer (70 columns).
    let FormPage::Review { answers, complete } = form("long1-70/l1-pick-small").page else {
        panic!("a review");
    };
    assert!(complete);
    assert_eq!(
        answers[0].1,
        "Stop the running service and wait for it to exit cleanly before going on, a much longer typed answer that \
         has to wrap onto the next row of this narrow tab"
    );
}

/// A label wrapped over two rows matches its reported words.
#[test]
fn a_wrapped_option_matches_its_reported_words() {
    let s = form("long1-70/l1-initial");
    let rep = words(&[
        "Stop the running service and wait for it to exit cleanly before going on",
        "Back up the index",
    ]);
    let plan = plan_multi(&s, &rep, &words(&["Back up the index"])).expect("a plan");
    assert_eq!(plan.keys(), ["Down", "Space", "Down", "Down", "Enter"]);
}

/// Replays `plan` against the shots of `run` named `<page>-NN-...`: each key's shot must check Done.
fn replay(run: &str, page: &str, plan: &FormPlan) {
    let names: Vec<(String, Vec<String>)> = shots(run)
        .into_iter()
        .filter(|(k, _)| k.starts_with(&format!("{run}/{page}-")) && !k.ends_with("-00-start"))
        .collect();
    assert_eq!(
        names.len(),
        plan.steps.len(),
        "{run}/{page}: a shot per key"
    );
    for (k, (name, rows)) in names.iter().enumerate() {
        let now = read_form(rows);
        // As the glue reads it (rule 1510): no form, and Claude's prompt box up.
        let gone = now.is_none() && prompt_box_up(rows);
        assert_eq!(
            check_step(plan, k, now.as_ref(), gone),
            StepCheck::Done,
            "{name} after {}",
            plan.steps[k].input.name()
        );
    }
}

/// Rules 1500, 1502, 1503 and 1683: the planner's keys on the real 2.1.351 form, step by step. Several answers tick with
/// Space, move with Down, and leave by Enter on the Next row (Right leaves only from an option's row, measured); a
/// typed answer goes into the "Type something else" row; the review submits with Enter. The fake API got exactly
/// Apple+Cherry, "teal" and Monday+Friday.
#[test]
fn the_planner_answers_the_measured_form() {
    answer_run("plan3");
}

/// Rules 1683 and 1684: the same form in the person's own setup (`max150`: their settings with hooks inert,
/// `"tui": "fullscreen"`, a copy of Flare's installed claude-plugin, `--permission-mode auto`, 150 by 42): nothing
/// stands under the hint, so each page reads as the hub's watch reads it, with a digest, and the planner answers it.
#[test]
fn the_planner_answers_the_form_in_a_max_like_fullscreen_session() {
    for (page, q) in [
        ("q1", "Which fruits do you like?"),
        (
            "q2",
            "What is your favourite colour? Type it if it is not listed.",
        ),
        ("q3", "Which days work for you?"),
    ] {
        let rows = at(&format!("max150/{page}-00-start"));
        assert_eq!(
            extract_question(&rows),
            Some(ShownQuestion::Text(q.to_string())),
            "{page}"
        );
        let live = live_prompt(&rows).unwrap_or_else(|| panic!("{page}: a prompt"));
        assert_eq!((live.kind, live.text.as_str()), (PromptKind::Choice, q));
    }
    assert_eq!(
        extract_question(&at("max150/review-00-start")),
        Some(ShownQuestion::Review)
    );
    answer_run("max150");
}

/// The planner's keys for Apple+Cherry, "teal", Monday+Friday and Submit, replayed on a run's shots, and the answers
/// the fake API got.
fn answer_run(run: &str) {
    let start = |page: &str| form(&format!("{run}/{page}-00-start"));
    let p1 = plan_multi(&start("q1"), &fruits(), &words(&["Apple", "Cherry"])).unwrap();
    assert_eq!(
        p1.keys(),
        [
            "Space", "Down", "Down", "Space", "Down", "Down", "Down", "Enter"
        ]
    );
    replay(run, "q1", &p1);
    let p2 = plan_text(&start("q2"), &words(&["Red", "Blue"]), "teal").unwrap();
    assert_eq!(
        p2.keys(),
        ["Down", "Down", "type \"t\"", "type \"eal\"", "Enter"]
    );
    replay(run, "q2", &p2);
    let p3 = plan_multi(&start("q3"), &days(), &words(&["Monday", "Friday"])).unwrap();
    assert_eq!(p3.keys(), p1.keys());
    replay(run, "q3", &p3);
    let review = start("review");
    let p4 = plan_review(&review, ReviewAction::Submit).unwrap();
    replay(run, "review", &p4);
    let sent = ALL["_about"]["answers_sent"][run][0].as_str().unwrap();
    for want in [
        "\"Which fruits do you like?\"=\"Apple, Cherry\"",
        "=\"teal\"",
        "\"Which days work for you?\"=\"Monday, Friday\"",
    ] {
        assert!(sent.contains(want), "{sent}");
    }
}

/// Rule 1683: a form of one question with several answers (`Ask · Fruits`) ends in a "Submit" row; the plan ticks and
/// presses it, which sends the answer (there is no review).
#[test]
fn the_planner_answers_the_lone_question() {
    let s = form("plan1/m1-00-start");
    assert_eq!(s.style, TabStyle::AskLone);
    let p = plan_multi(
        &s,
        &words(&["Apple", "Banana", "Cherry"]),
        &words(&["Apple", "Cherry"]),
    )
    .unwrap();
    assert_eq!(
        p.keys(),
        ["Space", "Down", "Down", "Space", "Down", "Down", "Enter"]
    );
    replay("plan1", "m1", &p);
    assert!(
        ALL["_about"]["answers_sent"]["plan1"][0]
            .as_str()
            .unwrap()
            .contains("=\"Apple, Cherry\"")
    );
}

/// Rule 1501: what the 2.1.351 widget does with keys the planner never presses stops a plan: Up at the top wraps to the
/// typed row, and Right from the Next row does nothing.
#[test]
fn keys_the_planner_avoids_would_stop_a_plan() {
    let start = form("explore/x-initial");
    let p = plan_multi(&start, &fruits(), &words(&["Banana"])).unwrap();
    assert_eq!(p.keys()[0], "Down");
    let wrapped = form("explore/x-up-at-top");
    assert!(matches!(
        check_step(&p, 0, Some(&wrapped), false),
        StepCheck::Wrong(_)
    ));
    // On the lone question Right does not leave: it moves the cursor onto the Submit row.
    let right = form("multi1/m1-right");
    assert_eq!(right.page, form("multi1/m1-space-cherry").page);
    assert_eq!(right.cursor, Some(FormCursor::Next));
}

/// Rule 1508: a review is complete only on a positive reading. Even with every tab marked answered, a row that reads
/// "Not answered" keeps Submit refused.
#[test]
fn a_not_answered_row_keeps_the_review_incomplete() {
    let rows: Vec<String> = at("form2/f2-q2-enter-small")
        .into_iter()
        .map(|r| r.replace("  Ask  Days   Size ✔", "  Ask  Days ✔   Size ✔"))
        .collect();
    let s = read_form(&rows).expect("the review reads");
    assert!(s.tabs.iter().all(|t| t.answered));
    assert!(matches!(
        s.page,
        FormPage::Review {
            complete: false,
            ..
        }
    ));
    assert!(plan_review(&s, ReviewAction::Submit).is_err());
}

/// Rule 1683: a 2.1.351 tab row counts only straight under the full-width rule the widget draws. The same words
/// anywhere else (Claude's own output quoting a form) give no form, no prompt and no digest.
#[test]
fn an_ask_row_without_the_rule_above_is_no_form() {
    for name in [
        "form3/q1-initial",
        "form3/review-right",
        "plan1/m1-00-start",
    ] {
        let rows: Vec<String> = at(name)
            .into_iter()
            .map(|r| {
                if r.starts_with("───") {
                    String::new()
                } else {
                    r
                }
            })
            .collect();
        assert!(read_form(&rows).is_none(), "{name}");
        assert!(live_prompt(&rows).is_none(), "{name}");
        assert!(extract_question(&rows).is_none(), "{name}");
    }
}

/// Rule 1507 on 2.1.351's measured pages: a stale frame of a form page with newer output under it (the session's own
/// rows after the form ended, a permission box, a tool line) gives no question, no form and no choice or review prompt,
/// so no digest covers it and no key goes to it. A stale page above a newer page reads as the newer one.
#[test]
fn a_stale_2_1_351_page_above_newer_output_is_no_question() {
    let after: Vec<String> = at("form3/final")
        .into_iter()
        .skip_while(|r| !r.starts_with("● Answered"))
        .collect();
    assert!(after.len() > 5, "the rows after the form");
    let permission = words(&[
        "╭──────────────────────────────────────────╮",
        "│ Bash command                             │",
        "│   rm -rf build                           │",
        "│ Do you want to proceed?                  │",
        "│ ❯ 1. Yes                                 │",
        "│   2. Yes, and don't ask again            │",
        "│   3. No                                  │",
        "╰──────────────────────────────────────────╯",
    ]);
    for page in [
        "form3/q1-initial",
        "form3/q2-right",
        "form3/review-right",
        "max150/q1-00-start",
        "max150/review-00-start",
        "plan1/m1-00-start",
    ] {
        let page_rows = at(page);
        assert!(extract_question(&page_rows).is_some(), "{page} alone reads");
        for (what, under) in [
            ("the rows after the form", after.clone()),
            ("a permission box", permission.clone()),
            ("a tool line", words(&["● Bash(rm -rf build)"])),
        ] {
            let mut rows = page_rows.clone();
            rows.extend(under);
            assert_eq!(extract_question(&rows), None, "{page} under {what}");
            assert!(read_form(&rows).is_none(), "{page} under {what}");
            assert!(
                live_prompt(&rows)
                    .is_none_or(|p| !matches!(p.kind, PromptKind::Choice | PromptKind::Review)),
                "{page} under {what}"
            );
        }
    }
    let mut both = at("form3/q1-initial");
    both.extend(at("form3/q2-right"));
    assert_eq!(
        extract_question(&both),
        Some(ShownQuestion::Text(
            "What is your favourite colour? Type it if it is not listed.".to_string()
        ))
    );
    let live = live_prompt(&both).expect("the newer page's prompt");
    assert_eq!(
        live.digest,
        live_prompt(&at("form3/q2-right")).unwrap().digest
    );
}

/// Rule 1776: Max's live form of 2026-12-19 (one multi-select question, its text over two or three rows, four options
/// with descriptions), measured at his tab's 90 columns and at 60, reads whole from the screen: the question, every
/// option, the ticks and a digest. The bridge had given only its id and kind.
#[test]
fn the_live_multi_select_form_of_2026_12_19_reads_whole() {
    let text = "Test of a multi-select question after the plugin restart. Pick any items. Which of these would you \
                like me to do next?";
    let labels = words(&[
        "Merge questions",
        "Rebase quick view",
        "Next issues",
        "Nothing now",
    ]);
    for run in ["test4-90", "test4-60"] {
        for shot in ["t4-initial", "t4-space", "t4-down"] {
            let name = format!("{run}/{shot}");
            let rows = at(&name);
            assert_eq!(
                extract_question(&rows),
                Some(ShownQuestion::Text(text.into())),
                "{name}"
            );
            let s = form(&name);
            assert_eq!(s.style, TabStyle::AskLone, "{name}");
            let got: Vec<String> = s.options.iter().map(|o| o.label.clone()).collect();
            assert_eq!(&got[..4], &labels[..], "{name}");
            let p = live_prompt(&rows).unwrap_or_else(|| panic!("{name}: a prompt"));
            assert_eq!(p.kind, PromptKind::Choice, "{name}");
            assert_eq!(p.text, text, "{name}");
        }
        let ticked = ticks(&form(&format!("{run}/t4-space")));
        assert_eq!(
            ticked[..4],
            [Some(true), Some(false), Some(false), Some(false)]
        );
    }
}

const TEST4_TEXT: &str = "Test of a multi-select question after the plugin restart. Pick any items. Which of these \
                          would you like me to do next?";
const TEST4_LABELS: [&str; 4] = [
    "Merge questions",
    "Rebase quick view",
    "Next issues",
    "Nothing now",
];

/// Rule 1795: what Claude Code 2.1.353 draws around the form does not hide it. A named session (`--name`, `/rename`) has
/// the rule with its name under the hint, long names cut to the width; plan mode has the plan's file between the
/// widget's rule and the tab row. The very form Max had on 2026-12-19 read as unknown in a named session.
#[test]
fn a_form_in_a_named_session_or_in_plan_mode_reads_whole() {
    for run in ["test4-90-named", "test4-40-longname", "test4-90-planmode"] {
        for shot in ["t4-initial", "t4-space", "t4-down"] {
            let name = format!("{run}/{shot}");
            let rows = at(&name);
            assert_eq!(
                extract_question(&rows),
                Some(ShownQuestion::Text(TEST4_TEXT.into())),
                "{name}"
            );
            assert!(looks_like_question(&rows), "{name}");
            let p = live_prompt(&rows).unwrap_or_else(|| panic!("{name}: a prompt"));
            assert!(
                !p.rows.iter().any(|r| r.contains("session")),
                "the session's name is not in the prompt: {:?}",
                p.rows
            );
        }
        let s = form(&format!("{run}/t4-initial"));
        let plan = plan_multi(&s, &words(&TEST4_LABELS), &words(&["Nothing now"])).expect("a plan");
        assert_eq!(
            plan.keys(),
            ["Down", "Down", "Down", "Space", "Down", "Down", "Enter"]
        );
    }
}

/// Rules 1510 and 1795: in a named session the planner's keys check step by step, and the last one is seen to end the
/// form: Claude's prompt box is up, its top border holding the name.
#[test]
fn the_planner_answers_the_form_in_a_named_session() {
    let s = form("plan1-named/m1-00-start");
    let rep = words(&["Apple", "Banana", "Cherry"]);
    let plan = plan_multi(&s, &rep, &words(&["Apple", "Cherry"])).expect("a plan");
    replay("plan1-named", "m1", &plan);
    let end = at("plan1-named/final");
    assert!(prompt_box_up(&end));
    assert_eq!(
        flare_agent::question::prompt_text(&end).as_deref(),
        Some("")
    );
    let sent = ALL["_about"]["answers_sent"]["plan1-named"][0]
        .as_str()
        .unwrap();
    assert!(sent.contains("\"Apple, Cherry\""), "{sent}");
}

/// Rules 1507 and 1795: only the rule with a name, as wide as the widget's own and the very last row, may stand under the
/// hint. A permission box over it, words in its place, a rule of another width or a row under it: no question to answer.
#[test]
fn only_a_named_sessions_own_rule_may_stand_under_the_hint() {
    let rows = at("test4-90-named/t4-initial");
    let name = rows.last().unwrap().clone();
    let hint_last = &rows[..rows.len() - 1];
    let unread = |tail: &[&str], what: &str| {
        let mut r = hint_last.to_vec();
        r.extend(tail.iter().map(|t| (*t).to_string()));
        assert_eq!(extract_question(&r), None, "{what}");
        assert!(read_form(&r).is_none(), "{what}");
        assert!(
            live_prompt(&r).is_none_or(|p| p.kind == PromptKind::Permission),
            "{what}"
        );
    };
    let rule = "─".repeat(90);
    unread(
        &[
            &rule,
            " Bash command",
            "",
            "   cargo test",
            "",
            " Do you want to proceed?",
            " ❯ 1. Yes",
            "   2. No",
            "",
            " esc to cancel · tab to amend",
            &name,
        ],
        "a permission box",
    );
    unread(&[&name, "❯ ", &rule], "the prompt box");
    unread(&[&name, "more output"], "output under it");
    unread(&["my-session"], "words");
    unread(&[&rule], "a plain rule");
    unread(&["──── my-session ─"], "a rule of another width");
    unread(&[&name, &name], "two of them");
}

/// Rule 1795: a narrow tab wraps the tab row of a form with long tab labels; every page and the review read whole, the
/// tabs in order with their ticks.
#[test]
fn a_wrapped_tab_row_is_read_whole() {
    let labels = [
        "Pull requests",
        "Next issues",
        "Release plan",
        "Housekeeping",
    ];
    for shot in ["w4-initial", "w4-space", "w4-right"] {
        let name = format!("wide4-60/{shot}");
        let s = form(&name);
        assert_eq!(s.style, TabStyle::Ask, "{name}");
        let got: Vec<&str> = s.tabs.iter().map(|t| t.label.as_str()).collect();
        assert_eq!(got, labels, "{name}");
        assert!(
            matches!(&s.page, FormPage::Question(q) if q.starts_with("Question ") && q.ends_with("end of the day?")),
            "{name}: {:?}",
            s.page
        );
        assert!(live_prompt(&at(&name)).is_some(), "{name}");
    }
    assert!(form("wide4-60/w4-space").tabs[0].answered);
    let FormPage::Review { answers, complete } = form("wide4-60/w4-review").page else {
        panic!("a review");
    };
    assert!(!complete);
    assert_eq!(
        answers[0],
        (
            "Pull requests".to_string(),
            "Merge the pull requests that are waiting for a review by you".to_string()
        )
    );
    // Not joined without the widget's rule over it, or with no blank row under it.
    let rows = at("wide4-60/w4-initial");
    let tab = rows.iter().position(|r| r.starts_with("  Ask  ")).unwrap();
    let mut unruled = rows.clone();
    unruled[tab - 1] = "Some words".into();
    assert_eq!(extract_question(&unruled), None);
    let mut filled = rows;
    filled[tab + 2] = "Some words".into();
    assert_eq!(extract_question(&filled), None);
}

/// Rule 1795: a tab too short for every option gives the question's words (never the "↑ 3 more" row with them), and
/// nothing is planned on the options left: an answer is refused before any key.
#[test]
fn a_form_partly_off_screen_is_read_but_not_answered() {
    let labels: Vec<String> = ["Merge", "Rebase", "Check", "Close"]
        .iter()
        .map(|w| format!("{w} the pull requests that are waiting for a review by you"))
        .collect();
    let text = "Question 1: which of these long pieces of work would you like me to pick up next, in this session or \
                in a new one, before the end of the day?";
    for shot in ["w4s-initial", "w4s-down4"] {
        assert_eq!(
            extract_question(&at(&format!("wide4-40-short/{shot}"))),
            Some(ShownQuestion::Text(text.into())),
            "{shot}"
        );
    }
    let s = form("wide4-40-short/w4s-initial");
    assert_eq!(s.options.len(), 2);
    let why = plan_multi(&s, &labels, &labels[..1]).expect_err("refused");
    assert!(why.contains("too short"), "{why}");
    let rows = at("wide4-40-short/w4s-down4");
    assert!(read_form(&rows).is_none() && live_prompt(&rows).is_none());
}

/// Rule 1795: a description that starts with words of the widget's hint is no hint.
#[test]
fn a_description_worded_like_the_hint_does_not_hide_the_form() {
    let rows: Vec<String> = at("multi1/m1-initial")
        .into_iter()
        .map(|r| r.replace("Crisp and sweet.", "Enter to confirm a dialog."))
        .collect();
    assert!(
        rows.iter()
            .any(|r| r.contains("Enter to confirm a dialog."))
    );
    assert_eq!(
        extract_question(&rows),
        Some(ShownQuestion::Text("Which fruits do you like?".into()))
    );
    assert!(live_prompt(&rows).is_some() && read_form(&rows).is_some());
}

/// Rule 1795: while a tab is made narrower, the rows drawn at the old width stand cut at the new one until Claude draws
/// them anew. Such a page never passes for the reported question: its digest is another one and nothing is planned.
#[test]
fn a_page_cut_at_a_narrower_width_is_not_the_reported_question() {
    let whole = live_prompt(&at("test4-90/t4-initial")).unwrap();
    for cols in 20..80 {
        let rows: Vec<String> = at("test4-90/t4-initial")
            .iter()
            .map(|r| {
                r.chars()
                    .take(cols)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect();
        assert_ne!(
            extract_question(&rows),
            Some(ShownQuestion::Text(TEST4_TEXT.into())),
            "{cols}"
        );
        assert!(
            live_prompt(&rows).is_none_or(|p| p.digest != whole.digest),
            "{cols}"
        );
    }
}
