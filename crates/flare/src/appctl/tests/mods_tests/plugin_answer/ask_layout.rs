//! The session bridge on Claude Code 2.1.351's AskUserQuestion form (rule 1683): Max's live test of 2026-12-17 (fruits
//! with several answers, a colour typed, days with several answers), through `tabs.list` and `tabs.answer`. The
//! stand-in draws and behaves as the screens measured with tools/question-probe
//! (`flare-agent/tests/fixtures/question_screens_measured.json`): no glyphs on the tab row, a hint worded after the
//! cursor's row, Right leaving only from an option's row, Enter on Next moving on, and a review listed by tab label.

use super::*;

const Q_FRUITS: &str = "Which fruits do you like?";
const Q_COLOUR: &str = "What is your favourite colour? Type it if it is not listed.";
const Q_DAYS: &str = "Which days work for you?";
const FRUITS: [&str; 4] = ["Apple", "Banana", "Cherry", "Mango"];
const DAYS: [&str; 4] = ["Monday", "Wednesday", "Friday", "Sunday"];

/// A stand-in for the 2.1.351 form, driven by the keys Flare writes into the tab.
#[derive(Default)]
struct AskSim {
    page: usize,
    cursor: usize,
    fruits: [bool; 4],
    days: [bool; 4],
    typed: String,
    colour: Option<String>,
    done: bool,
    seen: usize,
}

impl AskSim {
    fn multi(&self) -> bool {
        self.page == 0 || self.page == 2
    }

    /// The typed row's number on this page.
    fn type_row(&self) -> usize {
        if self.multi() { 5 } else { 3 }
    }

    fn last(&self) -> usize {
        match self.page {
            0 | 2 => 6,
            1 => 3,
            _ => 2,
        }
    }

    fn row(&self, n: usize, words: &str) -> String {
        if self.cursor == n {
            format!("  ❯ {n}. {words}")
        } else {
            format!("    {n}. {words}")
        }
    }

    fn rows(&self) -> Vec<String> {
        let rule = "─".repeat(60);
        if self.done {
            return vec![
                "● Thanks, noted.".into(),
                String::new(),
                rule.clone(),
                "❯ ".into(),
                rule,
            ];
        }
        let mark = |on: bool, l: &str| {
            if on {
                format!("{l} ✔")
            } else {
                l.to_string()
            }
        };
        let mut r = vec![
            "❯ Ask me the probe questions.".to_string(),
            String::new(),
            rule,
            format!(
                "  Ask  {}   {}   {}   Submit",
                mark(self.fruits.iter().any(|t| *t), "Fruits"),
                mark(self.colour.is_some(), "Colour"),
                mark(self.days.iter().any(|t| *t), "Days")
            ),
            String::new(),
        ];
        let hint = if self.page == 3 || (!self.multi() && self.cursor < 3) {
            "  ↑/↓ to navigate · ←/→ to switch · enter to select · esc to cancel"
        } else if self.cursor == self.type_row() && self.multi() {
            "  ↑/↓ to navigate · enter to confirm · ctrl+g to edit in Notepad · esc to cancel"
        } else if self.cursor == self.type_row() {
            "  ↑/↓ to navigate · enter to submit · ctrl+g to edit in Notepad · esc to cancel"
        } else if self.cursor == 6 {
            "  ↑/↓ to navigate · enter to confirm · esc to cancel"
        } else {
            "  ↑/↓ to navigate · ←/→ to switch · space to toggle · esc to cancel"
        };
        match self.page {
            0 | 2 => {
                let (q, names, ticks) = if self.page == 0 {
                    (Q_FRUITS, FRUITS, self.fruits)
                } else {
                    (Q_DAYS, DAYS, self.days)
                };
                r.push(format!("  {q}"));
                for (i, name) in names.iter().enumerate() {
                    let b = if ticks[i] { "[✔]" } else { "[ ]" };
                    r.push(self.row(i + 1, &format!("{b} {name}")));
                    r.push("           A description.".into());
                }
                r.push(self.row(5, "[ ] Type something else"));
                r.push(
                    if self.cursor == 6 {
                        "  ❯    Next"
                    } else {
                        "       Next"
                    }
                    .into(),
                );
            }
            1 => {
                r.push(format!("  {Q_COLOUR}"));
                r.push(self.row(1, "Red"));
                r.push("       Warm.".into());
                r.push(self.row(2, "Blue"));
                r.push("       Cool.".into());
                let t = if self.typed.is_empty() {
                    "Type something else"
                } else {
                    self.typed.as_str()
                };
                r.push(self.row(3, t));
            }
            _ => {
                let list = |names: [&str; 4], ticks: [bool; 4]| {
                    names
                        .iter()
                        .zip(ticks)
                        .filter(|(_, t)| *t)
                        .map(|(n, _)| *n)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                r.push(format!("  Fruits:  {}", list(FRUITS, self.fruits)));
                r.push(format!(
                    "  Colour:  {}",
                    self.colour.clone().unwrap_or("Not answered".into())
                ));
                r.push(format!("  Days:    {}", list(DAYS, self.days)));
                r.push(String::new());
                r.push(self.row(1, "Submit answers"));
                r.push(self.row(2, "Cancel"));
            }
        }
        r.push(String::new());
        r.push(hint.into());
        r
    }

    fn tick(&mut self, n: usize) {
        if (1..=4).contains(&n) {
            let t = if self.page == 0 {
                &mut self.fruits
            } else {
                &mut self.days
            };
            t[n - 1] = !t[n - 1];
        }
    }

    fn next_page(&mut self) {
        self.page += 1;
        self.cursor = 1;
    }

    /// Applies the bytes written since the last look; true when the screen changed.
    fn take(&mut self, all: &[u8]) -> bool {
        let new = all[self.seen.min(all.len())..].to_vec();
        self.seen = all.len();
        let mut i = 0;
        while i < new.len() {
            if new[i] == 0x1b && i + 2 < new.len() {
                let on_option = self.cursor < self.type_row();
                match new[i + 2] {
                    // Up at the top wraps to the typed row (measured).
                    b'A' => {
                        self.cursor = if self.cursor == 1 {
                            self.type_row()
                        } else {
                            self.cursor - 1
                        }
                    }
                    b'B' => self.cursor = (self.cursor + 1).min(self.last()),
                    // Right leaves only from an option's row (measured).
                    b'C' if on_option && self.page < 3 => self.next_page(),
                    _ => {}
                }
                i += 3;
                continue;
            }
            let b = new[i];
            i += 1;
            let on_type = self.cursor == self.type_row() && self.page < 3;
            match b {
                b'\r' if self.page == 3 => self.done = true,
                b'\r' if self.multi() && self.cursor == 6 => self.next_page(),
                b'\r' if self.multi() && on_type => self.cursor = 6,
                // Enter on an option of a page with several answers toggles it (measured).
                b'\r' if self.multi() => self.tick(self.cursor),
                b'\r' if on_type && !self.typed.is_empty() => {
                    self.colour = Some(self.typed.clone());
                    self.next_page();
                }
                b'\r' if !on_type => {
                    self.colour = Some(["Red", "Blue"][self.cursor - 1].into());
                    self.next_page();
                }
                _ if on_type && self.page == 1 => self.typed.push(b as char),
                b' ' if self.multi() => self.tick(self.cursor),
                b'1'..=b'4' if self.multi() => self.tick(usize::from(b - b'0')),
                _ => {}
            }
        }
        true
    }
}

fn ask_report() -> Value {
    let opts = |l: &[&str]| l.iter().map(|o| json!({"label": o})).collect::<Vec<_>>();
    json!({"kind": "choice", "questions": [
        {"text": Q_FRUITS, "header": "Fruits", "multi": true, "options": opts(&FRUITS)},
        {"text": Q_COLOUR, "header": "Colour", "options": opts(&["Red", "Blue"])},
        {"text": Q_DAYS, "header": "Days", "multi": true, "options": opts(&DAYS)},
    ]})
}

fn ask_call(f: &Fx, slot: &Slot, sim: &std::cell::RefCell<AskSim>, n: u64, params: Value) -> Value {
    std::thread::sleep(Duration::from_millis(
        crate::plugin_answer::ANSWER_QUIET_MS + 50,
    )); // sync-ok: test code only
    bg_message(
        f,
        slot,
        "bridge",
        &json!({"t": "call", "id": n, "method": "tabs.answer", "params": params}).to_string(),
    );
    let mut got = None;
    f.pump_until("the form answer's reply", |f| {
        let all = written(f, "C:\\a");
        if all.len() > sim.borrow().seen && sim.borrow_mut().take(&all) {
            f.say("C:\\a", &paint(&sim.borrow().rows()));
        }
        got = bg_posts(slot, "bridge")
            .into_iter()
            .find(|v| v["t"] == "reply" && v["id"] == n);
        got.is_some()
    });
    got.unwrap()
}

/// Rules 1500 to 1505 and 1683, the bug of 2026-12-17: on 2.1.351 the page with several answers is listed with a
/// digest, and the whole form is answered: Apple and Cherry, "teal" typed, Monday and Friday, Submit on the review it
/// lists by tab label.
#[test]
fn the_2_1_351_form_is_answered_page_by_page() {
    let (f, a, _b) = two_tabs();
    let slot = with_fake(&f);
    let _w = world(&f, |r| {
        bare_plugin(r, "bridge", &["input", "tabs", "sessions"])
    });
    f.ctl
        .borrow_mut()
        .set_plugin_helpers(f.dir.path().join("plugins-logs"), "p".into());
    turn(&f, "bridge", true);
    bg_up(&f, &slot, "bridge");
    f.say("C:\\a", TITLE_IDLE);
    f.pump_until("the agent", |f| f.agent_here(&a));
    report(&f, &a, ask_report());
    f.say("C:\\a", ASK);
    let sim = std::cell::RefCell::new(AskSim {
        cursor: 1,
        ..AskSim::default()
    });
    sim.borrow_mut().seen = written(&f, "C:\\a").len();
    f.say("C:\\a", &paint(&sim.borrow().rows()));
    let mut n = 2000;
    // Fruits: listed with a digest (it had none), several answers.
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_FRUITS));
    assert_eq!(
        (q["index"].clone(), q["multi"].clone()),
        (json!(1), json!(true)),
        "{q}"
    );
    assert_eq!(q["ticked"], json!([]));
    let labels: Vec<&str> = q["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Fruits", "Colour", "Days"]);
    let form = q["form"].clone();
    let before = written(&f, "C:\\a").len();
    let v = ask_call(
        &f,
        &slot,
        &sim,
        1,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "labels": ["Apple", "Cherry"]}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert_eq!(v["result"]["now"]["text"], Q_COLOUR);
    assert_eq!(
        &written(&f, "C:\\a")[before..],
        b" \x1b[B\x1b[B \x1b[B\x1b[B\x1b[B\r",
        "Space, Down, Down, Space, Down to Next, Enter"
    );
    assert_eq!(sim.borrow().fruits, [true, false, true, false]);
    // Colour: typed.
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_COLOUR));
    assert_eq!(q["typed_answer"], true, "{q}");
    let v = ask_call(
        &f,
        &slot,
        &sim,
        2,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "text": "teal"}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert_eq!(sim.borrow().colour.as_deref(), Some("teal"));
    // Days.
    let q = listed_page(&f, &slot, &mut n, &a, "choice", Some(Q_DAYS));
    let v = ask_call(
        &f,
        &slot,
        &sim,
        3,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "choice", "labels": ["Monday", "Friday"]}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert_eq!(sim.borrow().days, [true, false, true, false]);
    // The review lists the answers by tab label; it is this form's, complete, and submitted.
    let q = listed_page(&f, &slot, &mut n, &a, "review", None);
    assert_eq!(q["form"], form);
    assert_eq!(q["complete"], true, "{q}");
    assert_eq!(
        q["review_answers"][0],
        json!({"question": "Fruits", "answer": "Apple, Cherry"})
    );
    assert_eq!(q["review_answers"][1]["answer"], "teal");
    let v = ask_call(
        &f,
        &slot,
        &sim,
        4,
        json!({"tab": a, "id": q["id"], "digest": q["digest"], "kind": "review", "action": "submit", "form": form}),
    );
    assert_eq!(v["result"]["answered"], true, "{v}");
    assert!(sim.borrow().done);
}
