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
            let o = &mut s.options[usize::from(pos) - 1];
            o.label = t.clone();
        }
        FormInput::Key(FormKey::Right | FormKey::Enter) => {
            s.page = FormPage::Question("The next question?".into());
        }
    }
    s
}

/// Runs every step of `plan` through [`apply`], checking each: all Done.
fn run_all(plan: &FormPlan) -> FormScreen {
    let tr = plan.text_row.unwrap_or(plan.start.options.len() as u8);
    let mut s = plan.start.clone();
    for (k, step) in plan.steps.iter().enumerate() {
        assert_eq!(
            check_step(plan, k, Some(&s)),
            StepCheck::Wait,
            "step {k} before its key"
        );
        s = apply(&s, &step.input, tr);
        assert_eq!(
            check_step(plan, k, Some(&s)),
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
    assert_eq!(check_step(&plan, 3, Some(&two)), StepCheck::Done);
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
    assert_eq!(check_step(&plan, 0, Some(&s)), StepCheck::Wait);
    // Down moved two rows: wrong.
    let two = apply(
        &apply(&s, &FormInput::Key(FormKey::Down), tr),
        &FormInput::Key(FormKey::Down),
        tr,
    );
    assert!(matches!(
        check_step(&plan, 0, Some(&two)),
        StepCheck::Wrong(_)
    ));
    let one = apply(&s, &FormInput::Key(FormKey::Down), tr);
    assert_eq!(check_step(&plan, 0, Some(&one)), StepCheck::Done);
    // Space ticked another row (the cursor was elsewhere): wrong, and nothing more would be pressed.
    let mut other = one.clone();
    other.options[0].tick = Some(true);
    assert!(
        matches!(check_step(&plan, 1, Some(&other)), StepCheck::Wrong(w) if w.contains("check boxes"))
    );
    // The form moved on before the Space: wrong. No form read at all: wrong.
    let mut moved = one.clone();
    moved.page = FormPage::Question("Another?".into());
    assert!(matches!(
        check_step(&plan, 1, Some(&moved)),
        StepCheck::Wrong(_)
    ));
    assert!(matches!(check_step(&plan, 1, None), StepCheck::Wrong(_)));
    // Right: the same page waits, another page or none is done.
    let ticked = apply(&one, &FormInput::Key(FormKey::Space), tr);
    assert_eq!(check_step(&plan, 1, Some(&ticked)), StepCheck::Done);
    assert_eq!(check_step(&plan, 2, Some(&ticked)), StepCheck::Wait);
    assert_eq!(check_step(&plan, 2, None), StepCheck::Done);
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
        ["Down", "Down", "type \"Dot run one\"", "Enter"]
    );
    run_all(&plan);
    let typed = read_form(&derived("derived-name-typed")).unwrap();
    assert_eq!(check_step(&plan, 2, Some(&typed)), StepCheck::Done);
    // Part of the text shown: wait; other words: wrong.
    let mut part = typed.clone();
    part.options[2].label = "Dot run".into();
    assert_eq!(check_step(&plan, 2, Some(&part)), StepCheck::Wait);
    part.options[2].label = "Dot rum one".into();
    assert!(matches!(
        check_step(&plan, 2, Some(&part)),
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
    assert_eq!(check_step(&plan, 2, Some(&wrapped)), StepCheck::Done);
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
