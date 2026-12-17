//! Drives a real `claude` through an AskUserQuestion form with Flare's own pieces: its pty (ConPTY, no window), its
//! terminal model (`Emulator::watch_rows`), and the session bridge's reader and planner (`flare_agent::form_widget`,
//! `flare_agent::live_prompt`). Each page is read, listed as a prompt with a digest, planned, and every key checked on
//! screen with `check_step`, as `tabs.answer` does. Run it only from tools/question-probe/drive.py, which gives it a
//! throwaway config, a fake local API and no outside network.
//!
//!     question_drive <claude.exe> <cwd> <form3|multi1> [cols] [rows]
//!
//! Exits 0 when every page was answered and Claude's prompt box came back.

use flare_agent::form_widget::{
    FormInput, FormPage, FormPlan, FormScreen, ReviewAction, StepCheck, check_step, plan_multi,
    plan_review, plan_text, read_form,
};
use flare_agent::live_prompt::live_prompt;
use flare_agent::question::prompt_box_up;
use flare_term::emulator::{Emulator, TermEvent};
use flare_term::pty::{PortablePty, PtyProcess, SpawnSpec};
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

enum Answer {
    Several(
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
    ),
    Typed(&'static str, &'static [&'static str], &'static str),
    Review(ReviewAction),
}

const FRUITS: &[&str] = &["Apple", "Banana", "Cherry", "Mango"];
const DAYS: &[&str] = &["Monday", "Wednesday", "Friday", "Sunday"];

fn answers(shape: &str) -> Vec<Answer> {
    match shape {
        "form3" => vec![
            Answer::Several("Which fruits do you like?", FRUITS, &["Apple", "Cherry"]),
            Answer::Typed(
                "What is your favourite colour? Type it if it is not listed.",
                &["Red", "Blue"],
                "teal",
            ),
            Answer::Several("Which days work for you?", DAYS, &["Monday", "Friday"]),
            Answer::Review(ReviewAction::Submit),
        ],
        "multi1" => vec![Answer::Several(
            "Which fruits do you like?",
            &["Apple", "Banana", "Cherry"],
            &["Apple", "Cherry"],
        )],
        other => panic!("no answers for {other}"),
    }
}

struct Tab {
    emu: Emulator,
    rx: Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    _pty: PortablePty,
}

impl Tab {
    /// Feeds what arrived within `ms`, writing the terminal's replies back.
    fn pump(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Ok(bytes) = self.rx.recv_timeout(left) else {
                break;
            };
            for ev in self.emu.feed(&bytes) {
                if let TermEvent::Reply(r) = ev {
                    let _ = self.writer.write_all(&r);
                }
            }
        }
    }

    fn rows(&self) -> Vec<String> {
        self.emu.watch_rows()
    }

    fn write(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).expect("write");
        self.writer.flush().expect("flush");
    }

    fn wait(&mut self, what: &str, secs: u64, ok: impl Fn(&[String]) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            self.pump(100);
            if ok(&self.rows()) {
                return;
            }
        }
        dump(&self.rows());
        panic!("timed out waiting for {what}");
    }
}

fn dump(rows: &[String]) {
    for r in rows.iter().filter(|r| !r.trim().is_empty()) {
        eprintln!("| {r}");
    }
}

fn run_plan(tab: &mut Tab, plan: &FormPlan) {
    println!("  keys: {:?}", plan.keys());
    for (k, step) in plan.steps.iter().enumerate() {
        let app_cursor = tab.emu.mode().app_cursor;
        match &step.input {
            FormInput::Key(key) => tab.write(key.bytes(app_cursor)),
            FormInput::Text(t) => tab.write(t.as_bytes()),
        }
        let end = Instant::now() + Duration::from_secs(8);
        loop {
            tab.pump(60);
            let rows = tab.rows();
            let now = read_form(&rows);
            // As the glue reads it (rule 1510): no form, and Claude's prompt box up.
            let gone = now.is_none() && prompt_box_up(&rows);
            match check_step(plan, k, now.as_ref(), gone) {
                StepCheck::Done => break,
                StepCheck::Wait if Instant::now() < end => {}
                StepCheck::Wait => {
                    dump(&rows);
                    panic!("step {k} ({}) never showed", step.input.name());
                }
                StepCheck::Wrong(why) => {
                    dump(&rows);
                    panic!("step {k} ({}) stopped: {why}", step.input.name());
                }
            }
        }
    }
}

/// Refuses to start unless the environment is drive.py's sandbox: the API on loopback and every other request sent to
/// the dead proxy. A direct run would hand the real account's login to `claude`.
fn sandboxed() -> bool {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    var("ANTHROPIC_BASE_URL").starts_with("http://127.0.0.1:")
        && var("HTTPS_PROXY") == "http://127.0.0.1:9"
        && var("HTTP_PROXY") == "http://127.0.0.1:9"
        && !var("CLAUDE_CONFIG_DIR").is_empty()
}

fn main() {
    if !sandboxed() {
        eprintln!("question_drive runs only inside tools/question-probe/drive.py's sandbox");
        std::process::exit(2);
    }
    let args: Vec<String> = std::env::args().collect();
    let (exe, cwd, shape) = (&args[1], &args[2], args[3].as_str());
    let cols: u16 = args.get(4).map_or(120, |c| c.parse().expect("cols"));
    let rows: u16 = args.get(5).map_or(40, |r| r.parse().expect("rows"));
    let spec = SpawnSpec {
        exe: exe.clone(),
        args: Vec::new(),
        cwd: cwd.clone(),
        env: std::env::vars().collect(),
        cols,
        rows,
        remote: None,
    };
    let mut pty = PortablePty::spawn(&spec).expect("spawn claude");
    let mut reader = pty.take_reader().expect("reader");
    let writer = pty.take_writer().expect("writer");
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 65536];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    let mut tab = Tab {
        emu: Emulator::new(usize::from(cols), usize::from(rows)),
        rx,
        writer,
        _pty: pty,
    };
    tab.wait("Claude's prompt box", 60, prompt_box_up);
    tab.pump(1500);
    tab.write(b"Ask me the probe questions.");
    tab.pump(500);
    tab.write(b"\r");
    for answer in answers(shape) {
        let want = match &answer {
            Answer::Several(q, ..) | Answer::Typed(q, ..) => Some(*q),
            Answer::Review(_) => None,
        };
        tab.wait("the next page", 40, |r| {
            read_form(r).is_some_and(|s| match (&s.page, want) {
                (FormPage::Question(t), Some(q)) => t == q,
                (FormPage::Review { .. }, None) => true,
                _ => false,
            })
        });
        tab.pump(300);
        let rows = tab.rows();
        let live = live_prompt(&rows).expect("the page is a prompt with a digest");
        let s: FormScreen = read_form(&rows).expect("the page reads");
        println!(
            "page: {} \"{}\" digest {} ({} options, style {:?})",
            live.kind.name(),
            live.text,
            live.digest,
            live.options.len(),
            s.style
        );
        let owned = |l: &[&str]| l.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let plan = match answer {
            Answer::Several(_, rep, want) => plan_multi(&s, &owned(rep), &owned(want)),
            Answer::Typed(_, rep, text) => plan_text(&s, &owned(rep), text),
            Answer::Review(action) => plan_review(&s, action),
        }
        .unwrap_or_else(|e| panic!("refused: {e}"));
        run_plan(&mut tab, &plan);
    }
    tab.wait("Claude's prompt box after the form", 30, prompt_box_up);
    tab.pump(3000);
    println!("done: every page answered, the prompt box is back");
}
