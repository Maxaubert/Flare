//! Drives a real `claude` through an AskUserQuestion form with Flare's own pieces: its pty (ConPTY, no window), its
//! terminal model (`Emulator::watch_rows`), and the session bridge's reader and planner (`flare_agent::form_widget`,
//! `flare_agent::live_prompt`). Each page is read, listed as a prompt with a digest, planned, and every key checked on
//! screen with `check_step`, as `tabs.answer` does. Run it only from tools/question-probe/drive.py, which gives it a
//! throwaway config, a fake local API and no outside network.
//!
//!     question_drive <claude.exe> <cwd> <form3|multi1|test4|wide4> [cols] [rows] [claude args...]
//!
//! With `QPROBE_LOOK` set it presses nothing: it prints how each page opening reads (the question, the digest, or why
//! not) and the rows, at the size given and then after every step in `QPROBE_LOOK`: a size (`60x40`) or a
//! key (`Down`), comma separated, `-` for none.
//!
//! Exits 0 when every page was answered and Claude's prompt box came back.

use flare_agent::form_widget::{
    FormInput, FormKey, FormPage, FormPlan, FormScreen, ReviewAction, StepCheck, check_step,
    plan_multi, plan_review, plan_text, read_form,
};
use flare_agent::live_prompt::live_prompt;
use flare_agent::question::prompt_box_up;
use flare_agent::question_watch::{QuestionWatch, RowSource};
use flare_agent::question_widget::{extract_question, unread_shape};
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
const WIDE4: [&str; 4] = [
    "Question 1: which of these long pieces of work would you like me to pick up next, in this session or in a new \
     one, before the end of the day?",
    "Question 2: which of these long pieces of work would you like me to pick up next, in this session or in a new \
     one, before the end of the day?",
    "Question 3: which of these long pieces of work would you like me to pick up next, in this session or in a new \
     one, before the end of the day?",
    "Question 4: which of these long pieces of work would you like me to pick up next, in this session or in a new \
     one, before the end of the day?",
];
const WIDE4_OPTIONS: &[&str] = &[
    "Merge the pull requests that are waiting for a review by you",
    "Rebase the pull requests that are waiting for a review by you",
    "Check the pull requests that are waiting for a review by you",
    "Close the pull requests that are waiting for a review by you",
];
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
        // Four questions with long tab labels (stub_api.py `wide4`): a narrow tab wraps the tab row.
        "wide4" => {
            let mut pages: Vec<Answer> = WIDE4
                .iter()
                .map(|q| Answer::Several(q, WIDE4_OPTIONS, &WIDE4_OPTIONS[1..3]))
                .collect();
            pages.push(Answer::Review(ReviewAction::Submit));
            pages
        }
        // Max's live form of 2026-12-19 (stub_api.py `test4`).
        "test4" => vec![Answer::Several(
            "Test of a multi-select question after the plugin restart. Pick any items. Which of these would you like \
             me to do next?",
            &[
                "Merge questions",
                "Rebase quick view",
                "Next issues",
                "Nothing now",
            ],
            &["Nothing now"],
        )],
        other => panic!("no answers for {other}"),
    }
}

struct Tab {
    emu: Emulator,
    rx: Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    _pty: PortablePty,
    /// The hub's question watch, fed as the hub feeds it: every chunk is output, a look 150 ms after output settles.
    watch: QuestionWatch,
    start: Instant,
    /// When each chunk came (ms since `start`), for the quiet gaps the watch needs.
    chunks: Vec<u64>,
}

/// The emulator's rows as the hub's watch reads them.
struct EmuRows<'a>(&'a Emulator);

impl RowSource for EmuRows<'_> {
    fn live_rows(&self) -> Vec<String> {
        self.0.watch_rows()
    }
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
            let now = self.ms();
            self.chunks.push(now);
            self.watch.on_output(now);
            self.look();
        }
        self.look();
    }

    fn ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// The hub's tick: a look when one is due.
    fn look(&mut self) {
        let now = self.ms();
        if self.watch.next_due().is_some_and(|d| d <= now) {
            let _ = self.watch.poll(now, &EmuRows(&self.emu));
        }
    }

    /// Watches the page for `ms` with no key, as the hub would while a plugin reads it: how often output came, the
    /// longest quiet gap, and what the watch and `extract_question` read.
    fn observe(&mut self, ms: u64) {
        let from = self.ms();
        let end = Instant::now() + Duration::from_millis(ms);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            self.pump(left.as_millis().min(50) as u64);
        }
        let to = self.ms();
        let looked = self.watch.looked_at();
        let mut times: Vec<u64> = self.chunks.iter().copied().filter(|t| *t >= from).collect();
        times.insert(0, from);
        times.push(to);
        let gap = times.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
        println!(
            "  watch over {ms} ms: {} chunks, longest quiet {gap} ms, last look {:?} ms before the end, watch reads {:?}, \
             extract_question {:?}",
            times.len() - 2,
            looked.map(|l| to.saturating_sub(l)),
            self.watch.current(),
            extract_question(&self.rows()),
        );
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
        dump_all(&self.rows());
        panic!("timed out waiting for {what}");
    }
}

fn dump(rows: &[String]) {
    for r in rows.iter().filter(|r| !r.trim().is_empty()) {
        eprintln!("| {r}");
    }
}

/// Every row, blank ones too, numbered: what Flare's terminal model holds (QPROBE_DUMP set).
fn dump_all(rows: &[String]) {
    for (i, r) in rows.iter().enumerate() {
        eprintln!("{i:3}|{r}");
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

/// Prints how the page on screen reads, then resizes the tab to each `<cols>x<rows>` of `sizes` as the app does (the
/// terminal model and the pty) and prints it again: at once, and once Claude has drawn it anew.
fn look_at_sizes(tab: &mut Tab, sizes: &str) {
    let say = |tab: &Tab, when: &str| {
        let rows = tab.rows();
        println!(
            "{when}: question {:?}, prompt {}, form {}, why {:?}",
            extract_question(&rows),
            live_prompt(&rows).is_some(),
            read_form(&rows).is_some(),
            unread_shape(&rows),
        );
    };
    tab.pump(3000);
    say(tab, "start");
    dump_all(&tab.rows());
    for size in sizes.split(',') {
        if let Some(key) = [FormKey::Down, FormKey::Up, FormKey::Right, FormKey::Space]
            .into_iter()
            .find(|k| k.name() == size)
        {
            let app_cursor = tab.emu.mode().app_cursor;
            tab.write(key.bytes(app_cursor));
            tab.pump(1000);
            say(tab, size);
            dump_all(&tab.rows());
            continue;
        }
        if !size.contains('x') {
            continue;
        }
        let (cols, rows) = size.split_once('x').expect("<cols>x<rows>");
        let (cols, rows): (u16, u16) = (cols.parse().expect("cols"), rows.parse().expect("rows"));
        tab.emu.resize(usize::from(cols), usize::from(rows));
        tab._pty.resize(cols, rows).expect("resize");
        for wait in [0, 100, 400, 3000] {
            tab.pump(wait);
            say(tab, &format!("{size} +{wait} ms"));
        }
        dump_all(&tab.rows());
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
        args: args.iter().skip(6).cloned().collect(),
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
        watch: QuestionWatch::new(150),
        start: Instant::now(),
        chunks: Vec::new(),
    };
    // Only the `❯` row, not `prompt_box_up`: a look must also start where that reader does not know the box.
    tab.wait("Claude's prompt box", 60, |r| {
        r.iter().any(|r| r.starts_with('❯'))
    });
    tab.pump(1500);
    if std::env::var_os("QPROBE_LOOK").is_some() {
        println!("box: up {}", prompt_box_up(&tab.rows()));
    }
    tab.write(b"Ask me the probe questions.");
    tab.pump(500);
    tab.write(b"\r");
    // A notice that a fake gateway brings up in auto mode (its classifier billing) stands before the form: Enter goes on.
    let end = Instant::now() + Duration::from_secs(20);
    while Instant::now() < end {
        tab.pump(200);
        let rows = tab.rows();
        if read_form(&rows).is_some()
            || (std::env::var_os("QPROBE_LOOK").is_some()
                && rows
                    .iter()
                    .any(|r| r.to_lowercase().contains("esc to cancel")))
        {
            break;
        }
        if rows
            .iter()
            .any(|r| r.trim() == "enter to continue · esc to cancel")
        {
            println!("pressed Enter on the auto mode notice");
            tab.write(b"\r");
            tab.pump(1000);
        }
    }
    if let Ok(sizes) = std::env::var("QPROBE_LOOK") {
        look_at_sizes(&mut tab, &sizes);
        return;
    }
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
        if std::env::var_os("QPROBE_DUMP").is_some() {
            dump_all(&rows);
        }
        tab.observe(4000);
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
