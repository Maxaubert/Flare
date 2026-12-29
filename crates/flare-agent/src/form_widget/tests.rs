use super::*;

fn screens(file: &str, name: &str) -> Vec<String> {
    let all: serde_json::Value = serde_json::from_str(file).expect("fixture parses");
    all[name]
        .as_array()
        .unwrap_or_else(|| panic!("fixture {name}"))
        .iter()
        .map(|v| v.as_str().expect("row").to_string())
        .collect()
}

/// A measured screen (`question_widget_screens.json`).
fn measured(name: &str) -> Vec<String> {
    screens(
        include_str!("../../tests/fixtures/question_widget_screens.json"),
        name,
    )
}

/// A derived screen (`form_screens.json`).
fn derived(name: &str) -> Vec<String> {
    screens(include_str!("../../tests/fixtures/form_screens.json"), name)
}

fn words(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| (*s).to_string()).collect()
}

fn features() -> Vec<String> {
    words(&[
        "Single choice",
        "Multi select",
        "Free text",
        "Review screen",
    ])
}

/// What Claude Code's widget does with one input, on the read page (the derived behaviour the plans expect; a test
/// changes it to show a refusal).
fn apply(s: &FormScreen, input: &FormInput, text_row: u8) -> FormScreen {
    let mut s = s.clone();
    let last = if s.has_next { text_row + 1 } else { text_row };
    let pos = match s.cursor {
        Some(FormCursor::Option(n)) => n,
        Some(FormCursor::Next) => text_row + 1,
        None => 0,
    };
    let at = |p: u8| {
        if p > text_row {
            FormCursor::Next
        } else {
            FormCursor::Option(p)
        }
    };
    match input {
        FormInput::Key(FormKey::Down) => s.cursor = Some(at((pos + 1).min(last))),
        FormInput::Key(FormKey::Up) => s.cursor = Some(at(pos.saturating_sub(1).max(1))),
        FormInput::Key(FormKey::Space) => {
            let o = &mut s.options[usize::from(pos) - 1];
            o.tick = o.tick.map(|t| !t);
        }
        FormInput::Text(t) => {
            // Typing replaces the row's stand-in words, then adds to what it holds.
            let o = &mut s.options[usize::from(pos) - 1];
            if norm(&o.label) == "type something" {
                o.label = t.clone();
            } else {
                o.label.push_str(t);
            }
        }
        FormInput::Key(FormKey::Right | FormKey::Enter) => {
            s.page = FormPage::Question("The next question?".into());
        }
        FormInput::Key(FormKey::BackTab) => panic!("no form answer presses Shift+Tab"),
    }
    s
}

/// Runs every step of `plan` through [`apply`], checking each: all Done.
fn run_all(plan: &FormPlan) -> FormScreen {
    let tr = plan.text_row.unwrap_or(plan.start.options.len() as u8);
    let mut s = plan.start.clone();
    for (k, step) in plan.steps.iter().enumerate() {
        assert_eq!(
            check_step(plan, k, Some(&s), false),
            StepCheck::Wait,
            "step {k} before its key"
        );
        s = apply(&s, &step.input, tr);
        assert_eq!(
            check_step(plan, k, Some(&s), false),
            StepCheck::Done,
            "step {k}: {step:?}"
        );
    }
    s
}

/// Rule 1500: a form's page is read whole: its tabs and which are answered, the options with their check boxes, the
/// cursor, the Next row, on the review the answers listed; the form's key is the same on every page of one form.
#[test]
fn a_form_page_is_read_whole() {
    let multi = read_form(&measured("run3-02-right")).expect("the multi page");
    assert_eq!(
        multi.page,
        FormPage::Question("Which platforms should the build cover?".into())
    );
    let labels: Vec<&str> = multi.tabs.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, ["Service", "Platforms", "Release name"]);
    assert!(multi.tabs.iter().all(|t| !t.answered));
    let opts: Vec<(&str, Option<bool>)> = multi
        .options
        .iter()
        .map(|o| (o.label.as_str(), o.tick))
        .collect();
    assert_eq!(
        opts,
        [
            ("Windows", Some(false)),
            ("Linux", Some(false)),
            ("macOS", Some(false)),
            ("Type something", Some(false)),
            ("Chat about this", None)
        ]
    );
    assert!(multi.has_next);
    assert_eq!(multi.cursor, Some(FormCursor::Option(1)));
    let ticked = read_form(&measured("run3-03-space-on-windows")).unwrap();
    assert_eq!(ticked.ticked(), ["Windows"]);
    assert!(ticked.tabs[1].answered, "the tab's box follows a tick");
    let typed = read_form(&measured("run3-07-type")).unwrap();
    assert_eq!(typed.cursor, Some(FormCursor::Option(3)));
    assert_eq!(typed.options[2].label, "Version Two");
    assert!(!typed.has_next);
    let first = read_form(&measured("run3-01-question-1")).unwrap();
    assert_eq!(first.form(), multi.form());
    assert_eq!(typed.form(), multi.form());
    assert_ne!(
        read_form(&measured("run2-01-question-1")).unwrap().form(),
        multi.form(),
        "another form, another key"
    );
    let review = read_form(&measured("run2-08-enter-answer")).expect("the review");
    assert_eq!(
        review.page,
        FormPage::Review {
            answers: vec![
                ("Pick a size?".into(), "Small".into()),
                ("Pick a shape?".into(), "Circle".into())
            ],
            complete: false
        }
    );
    let rows: Vec<&str> = review.options.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(rows, ["Submit answers", "Cancel"]);
    assert_eq!(review.cursor, Some(FormCursor::Option(1)));
    let done = read_form(&derived("derived-review-complete")).unwrap();
    assert!(matches!(done.page, FormPage::Review { complete: true, .. }));
    // No form: a prompt box, a permission prompt.
    let dashes = "─".repeat(40);
    assert_eq!(
        read_form(&words(&["● Done.", &dashes, "❯ ", &dashes])),
        None
    );
}

/// Rule 1501: several answers are ticked with Down and Space, each only once and only when asked; then Right.
#[test]
fn several_answers_tick_exactly_the_asked_options() {
    let s = read_form(&derived("derived-features-multi")).unwrap();
    let plan = plan_multi(&s, &features(), &words(&["free text", "Single choice"])).unwrap();
    assert_eq!(plan.keys(), ["Space", "Down", "Down", "Space", "Right"]);
    assert_eq!(plan.picked, ["Single choice", "Free text"]);
    let end = run_all(&plan);
    assert!(matches!(end.page, FormPage::Question(ref q) if q == "The next question?"));
    // The page after the two ticks (the derived screen) is what the last Space expects.
    let two = read_form(&derived("derived-features-two-ticked")).unwrap();
    assert_eq!(check_step(&plan, 3, Some(&two), false), StepCheck::Done);
    // Measured: Windows already ticked, Windows asked: no Space, only Right.
    let on = read_form(&measured("run3-03-space-on-windows")).unwrap();
    let rep = words(&["Windows", "Linux", "macOS"]);
    assert_eq!(
        plan_multi(&on, &rep, &words(&["Windows"])).unwrap().keys(),
        ["Right"]
    );
    assert_eq!(
        plan_multi(&on, &rep, &words(&["Windows", "macOS"]))
            .unwrap()
            .keys(),
        ["Down", "Down", "Space", "Right"]
    );
}

/// Rule 1501: refused before any key: an option not reported, one asked twice, none at all, a tick on screen not asked
/// for, a page that takes one answer, options on screen that differ.
#[test]
fn several_answers_are_refused_on_any_mismatch() {
    let s = read_form(&derived("derived-features-multi")).unwrap();
    for bad in [
        words(&["Everything"]),
        words(&["Free text", "free text"]),
        words(&[]),
        words(&["Type something"]),
        words(&["Chat about this"]),
    ] {
        assert!(plan_multi(&s, &features(), &bad).is_err(), "{bad:?}");
    }
    let on = read_form(&measured("run3-03-space-on-windows")).unwrap();
    let rep = words(&["Windows", "Linux", "macOS"]);
    let e = plan_multi(&on, &rep, &words(&["Linux"])).unwrap_err();
    assert!(e.contains("never unticks"), "{e}");
    let single = read_form(&measured("run3-01-question-1")).unwrap();
    assert!(
        plan_multi(
            &single,
            &words(&["Restart now", "Wait for reboot"]),
            &words(&["Restart now"])
        )
        .is_err()
    );
    assert!(
        plan_multi(
            &s,
            &words(&["Single choice", "Free text"]),
            &words(&["Free text"])
        )
        .is_err()
    );
    assert!(plan_multi(&s, &[], &words(&["Free text"])).is_err());
}

/// Rule 1501: a step whose screen shows another tick, a cursor that jumped, or the form gone mid-way stops the plan;
/// the screen from before the key waits.
#[test]
fn a_step_stops_on_any_screen_but_the_expected_one() {
    let s = read_form(&derived("derived-features-multi")).unwrap();
    let plan = plan_multi(&s, &features(), &words(&["Multi select"])).unwrap();
    assert_eq!(plan.keys(), ["Down", "Space", "Right"]);
    let tr = plan.text_row.unwrap();
    assert_eq!(check_step(&plan, 0, Some(&s), false), StepCheck::Wait);
    // Down moved two rows: wrong.
    let two = apply(
        &apply(&s, &FormInput::Key(FormKey::Down), tr),
        &FormInput::Key(FormKey::Down),
        tr,
    );
    assert!(matches!(
        check_step(&plan, 0, Some(&two), false),
        StepCheck::Wrong(_)
    ));
    let one = apply(&s, &FormInput::Key(FormKey::Down), tr);
    assert_eq!(check_step(&plan, 0, Some(&one), false), StepCheck::Done);
    // Space ticked another row (the cursor was elsewhere): wrong, and nothing more would be pressed.
    let mut other = one.clone();
    other.options[0].tick = Some(true);
    assert!(
        matches!(check_step(&plan, 1, Some(&other), false), StepCheck::Wrong(w) if w.contains("check boxes"))
    );
    // The form moved on before the Space: wrong. No form read at all: wrong.
    let mut moved = one.clone();
    moved.page = FormPage::Question("Another?".into());
    assert!(matches!(
        check_step(&plan, 1, Some(&moved), false),
        StepCheck::Wrong(_)
    ));
    assert!(matches!(
        check_step(&plan, 1, None, false),
        StepCheck::Wrong(_)
    ));
    // Right: the same page waits, another page is done; no form read is done only when the form is known to be gone
    // (rule 1510), else it waits.
    let ticked = apply(&one, &FormInput::Key(FormKey::Space), tr);
    assert_eq!(check_step(&plan, 1, Some(&ticked), false), StepCheck::Done);
    assert_eq!(check_step(&plan, 2, Some(&ticked), false), StepCheck::Wait);
    assert_eq!(check_step(&plan, 2, Some(&moved), false), StepCheck::Done);
    assert_eq!(check_step(&plan, 2, None, false), StepCheck::Wait);
    assert_eq!(check_step(&plan, 2, None, true), StepCheck::Done);
}

/// Rule 1502: a typed answer goes only into the "Type something" row of a question that takes one answer, and its
/// Enter only once the row shows it.
#[test]
fn a_typed_answer_goes_into_the_type_something_row_only() {
    let s = read_form(&derived("derived-name-question")).unwrap();
    let rep = words(&["Bridge test", "Form test"]);
    let plan = plan_text(&s, &rep, "Dot run one").unwrap();
    assert_eq!(
        plan.keys(),
        ["Down", "Down", "type \"D\"", "type \"ot run one\"", "Enter"]
    );
    run_all(&plan);
    let typed = read_form(&derived("derived-name-typed")).unwrap();
    assert_eq!(check_step(&plan, 3, Some(&typed), false), StepCheck::Done);
    // Part of the text shown: wait; other words: wrong.
    let mut part = typed.clone();
    part.options[2].label = "Dot run".into();
    assert_eq!(check_step(&plan, 3, Some(&part), false), StepCheck::Wait);
    part.options[2].label = "Dot rum one".into();
    assert!(matches!(
        check_step(&plan, 3, Some(&part), false),
        StepCheck::Wrong(_)
    ));
    // The measured typed row holds a draft already: refused. A page with check boxes: refused. Bad text: refused.
    let measured_typed = read_form(&measured("run3-07-type")).unwrap();
    assert!(
        plan_text(
            &measured_typed,
            &words(&["Keep the default", "Pick later"]),
            "x"
        )
        .is_err()
    );
    let multi = read_form(&derived("derived-features-multi")).unwrap();
    assert!(plan_text(&multi, &features(), "Something else").is_err());
    for bad in [
        "",
        "   ",
        "two\nlines",
        "esc\u{1b}[31m",
        &"x".repeat(TEXT_MAX + 1),
    ] {
        assert!(plan_text(&s, &rep, bad).is_err(), "{bad:?}");
    }
    assert!(plan_text(&s, &rep, &"x".repeat(TEXT_MAX)).is_ok());
    // A long answer wraps over rows: the joined rows count.
    let mut wrapped = typed.clone();
    wrapped.options[2].label = "Dot run".into();
    wrapped.options[2].more = vec!["one".into()];
    assert_eq!(check_step(&plan, 3, Some(&wrapped), false), StepCheck::Done);
}

/// Rule 1503: the review is answered with its own Submit or Cancel row only, and a submit only when every question
/// was answered.
#[test]
fn the_review_is_submitted_or_cancelled_by_its_own_rows() {
    let done = read_form(&derived("derived-review-complete")).unwrap();
    let submit = plan_review(&done, ReviewAction::Submit).unwrap();
    assert_eq!(submit.keys(), ["Enter"]);
    let cancel = plan_review(&done, ReviewAction::Cancel).unwrap();
    assert_eq!(cancel.keys(), ["Down", "Enter"]);
    let partial = read_form(&measured("run2-08-enter-answer")).unwrap();
    assert!(plan_review(&partial, ReviewAction::Submit).is_err());
    assert_eq!(
        plan_review(&partial, ReviewAction::Cancel).unwrap().keys(),
        ["Down", "Enter"]
    );
    let question = read_form(&derived("derived-features-multi")).unwrap();
    assert!(plan_review(&question, ReviewAction::Submit).is_err());
    // A long question wraps onto the rows under its mark: read whole.
    let mut rows = derived("derived-review-complete");
    let i = rows
        .iter()
        .position(|r| r.contains("Which bridge"))
        .unwrap();
    rows[i] = " ● Which bridge features should I".into();
    rows.insert(i + 1, "   test? (pick any)".into());
    let FormPage::Review { answers, .. } = read_form(&rows).unwrap().page else {
        panic!("the review");
    };
    assert_eq!(
        answers[1].0,
        "Which bridge features should I test? (pick any)"
    );
    let mut twice = done.clone();
    twice.options[1].label = "Submit answers".into();
    assert!(plan_review(&twice, ReviewAction::Submit).is_err());
    assert_eq!(ReviewAction::parse("submit"), Some(ReviewAction::Submit));
    assert_eq!(ReviewAction::parse("chat"), None);
}

/// Rule 1500: the keys' bytes follow the terminal's cursor-key mode.
#[test]
fn form_keys_are_plain_keys() {
    assert_eq!(FormKey::Down.bytes(false), b"\x1b[B");
    assert_eq!(FormKey::Down.bytes(true), b"\x1bOB");
    assert_eq!(FormKey::Right.bytes(false), b"\x1b[C");
    assert_eq!(FormKey::Space.bytes(true), b" ");
    assert_eq!(FormKey::Enter.bytes(false), b"\r");
}

/// A permission box as Claude Code draws it.
fn permission_box() -> Vec<String> {
    words(&[
        "╭──────────────────────────────────────────╮",
        "│ Bash command                             │",
        "│   rm -rf build                           │",
        "│ Do you want to proceed?                  │",
        "│ ❯ 1. Yes                                 │",
        "│   2. Yes, and don't ask again            │",
        "│   3. No                                  │",
        "╰──────────────────────────────────────────╯",
    ])
}

/// Rule 1507: rows that look like a form page with anything under the hint (a permission box Claude asks after
/// printing them, any other output) read as no question and no form, for the planner, the live prompt and the hub
/// alike. Blank rows and the hint's own wrapped words under it are fine, and a form whose options say Yes and No reads.
#[test]
fn a_form_page_counts_only_as_the_lowest_thing_on_screen() {
    for name in [
        "derived-features-two-ticked",
        "derived-features-multi",
        "derived-name-question",
        "derived-name-typed",
    ] {
        let rows = derived(name);
        assert!(read_form(&rows).is_some(), "{name} reads");
        let mut padded = rows.clone();
        padded.extend(["".to_string(), "   ".to_string()]);
        assert!(
            read_form(&padded).is_some(),
            "{name} with blank rows under it reads"
        );
        for under in [
            permission_box(),
            words(&["● Bash(rm -rf build)"]),
            words(&["  1. Yes"]),
        ] {
            let mut r = rows.clone();
            r.extend(under.iter().cloned());
            assert_eq!(read_form(&r), None, "{name} with {under:?} under it");
            assert_eq!(
                crate::question_widget::extract_question(&r),
                None,
                "{name}: the hub"
            );
            assert!(
                crate::live_prompt::live_prompt(&r)
                    .is_none_or(|p| p.kind != crate::live_prompt::PromptKind::Choice),
                "{name}: the live prompt"
            );
        }
    }
    // Every measured question screen still reads.
    let all: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/question_widget_screens.json"
    ))
    .unwrap();
    for (name, rows) in all.as_object().unwrap() {
        let rows: Vec<String> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        let tab = crate::question_widget::tab_row(&rows).map(|(t, _)| t);
        let asks = tab.is_some_and(|t| {
            rows[t..]
                .iter()
                .any(|r| r.trim_start().starts_with("Enter to select"))
                && !rows[t..].iter().any(|r| r.contains("Review your answers"))
        });
        if asks {
            assert!(
                crate::question_widget::extract_question(&rows).is_some(),
                "{name} still reads"
            );
        }
    }
    // A form question whose options are Yes and No reads.
    let mut yes_no = derived("derived-name-question");
    for r in &mut yes_no {
        *r = r.replace("Bridge test", "Yes").replace("Form test", "No");
    }
    let s = read_form(&yes_no).expect("a yes/no form question");
    assert_eq!(s.options[0].label, "Yes");
}

/// Rule 1508: a review is complete only on a positive reading: no warning, every tab answered, an answer listed for
/// each. A reworded warning or a review that does not parse leaves it incomplete, and a submit is refused.
#[test]
fn a_review_is_complete_only_when_read_so() {
    let rows = derived("derived-review-complete");
    let without = |drop: &str| -> Vec<String> {
        rows.iter().filter(|r| !r.contains(drop)).cloned().collect()
    };
    let mut cases = vec![
        // An answer row missing (a reworded or moved warning hides nothing else).
        without("→ Blue"),
        // No answers parse at all.
        rows.iter()
            .filter(|r| !r.contains('●') && !r.trim_start().starts_with('→'))
            .cloned()
            .collect::<Vec<_>>(),
    ];
    // A tab not answered, with no warning (reworded).
    cases.push(rows.iter().map(|r| r.replace("☒ Name", "☐ Name")).collect());
    // An empty answer.
    cases.push(
        rows.iter()
            .map(|r| {
                if r.contains("→ Dot run one") {
                    "   → ".to_string()
                } else {
                    r.clone()
                }
            })
            .collect(),
    );
    for (i, c) in cases.iter().enumerate() {
        let s = read_form(c).unwrap_or_else(|| panic!("case {i} reads"));
        assert!(
            matches!(
                s.page,
                FormPage::Review {
                    complete: false,
                    ..
                }
            ),
            "case {i}"
        );
        assert!(
            plan_review(&s, ReviewAction::Submit).is_err(),
            "case {i}: no submit"
        );
        assert!(
            plan_review(&s, ReviewAction::Cancel).is_ok(),
            "case {i}: cancel stays"
        );
    }
}

/// Rule 1509: a typed answer's first character goes alone and must show in the row before the rest is typed; a text
/// that starts with a digit or a space is refused before any key.
#[test]
fn a_typed_answer_starts_with_one_checked_character() {
    let s = read_form(&derived("derived-name-question")).unwrap();
    let rep = words(&["Bridge test", "Form test"]);
    for bad in ["1 run", "2", " Dot", "9 lives"] {
        let e = plan_text(&s, &rep, bad).unwrap_err();
        assert!(e.contains("digit"), "{bad:?}: {e}");
    }
    assert_eq!(
        plan_text(&s, &rep, "Z").unwrap().keys(),
        ["Down", "Down", "type \"Z\"", "Enter"]
    );
    let plan = plan_text(&s, &rep, "Dot 2").unwrap();
    assert_eq!(
        plan.keys(),
        ["Down", "Down", "type \"D\"", "type \"ot 2\"", "Enter"]
    );
    // The row did not take the first character (the widget is not in text entry): it waits, and nothing more is
    // typed; other words in the row are wrong.
    let on_row = apply(
        &apply(&s, &FormInput::Key(FormKey::Down), 3),
        &FormInput::Key(FormKey::Down),
        3,
    );
    assert_eq!(check_step(&plan, 2, Some(&on_row), false), StepCheck::Wait);
    let mut other = on_row.clone();
    other.options[2].label = "X".into();
    assert!(matches!(
        check_step(&plan, 2, Some(&other), false),
        StepCheck::Wrong(_)
    ));
    let first = apply(&on_row, &FormInput::Text("D".into()), 3);
    assert_eq!(check_step(&plan, 2, Some(&first), false), StepCheck::Done);
    run_all(&plan);
}

/// Rule 1501: the cursor on "Chat about this" (under the typed row) is refused before any key, not taken for Next.
#[test]
fn several_answers_refuse_a_cursor_under_the_typed_row() {
    let mut s = read_form(&derived("derived-features-multi")).unwrap();
    s.cursor = Some(FormCursor::Option(6));
    let e = plan_multi(&s, &features(), &words(&["Free text"])).unwrap_err();
    assert!(e.contains("not on an option"), "{e}");
    s.cursor = Some(FormCursor::Next);
    assert!(plan_multi(&s, &features(), &words(&["Free text"])).is_ok());
}
