//! Runs a real agent program in a pseudo console (headless: no window) and takes it through a script of steps, for the
//! recorders `claude_record.rs` and `agent_record.rs`.
#![allow(dead_code)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::Color;
use flare_agent::kinds::AgentKind;
use flare_term::emulator::{Emulator, TermEvent};
use flare_term::keys::KeyOs;
use flare_term::prompt_keys::{Input, PROMPT_KEYS, PromptSel, agent_prompt, plan, read_prompt};
use flare_term::pty::{PortableSpawner, PtySpawner, SpawnSpec};

pub const ROWS: u16 = 40;

/// What to start: the program, its arguments and environment, the folder the recordings go to and the one it works in.
pub struct Launch {
    pub agent: AgentKind,
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub out_dir: PathBuf,
    pub work: PathBuf,
    pub cols: u16,
    pub rows: u16,
    /// Leave the question for the ground's colour (OSC 11) without an answer.
    pub no_ground: bool,
    /// Keys that answer what is asked before the prompt shows: `e` Enter, `u` Up.
    pub answers: String,
}

struct Rec {
    emu: Mutex<Emulator>,
    raw: Mutex<Vec<u8>>,
    titles: Mutex<Vec<String>>,
    last: Mutex<Instant>,
}

fn lk<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// One screen with per-cell flags: the row text, then a row of codes (`.` plain, `i` inverse, `d` dim,
/// `D` dim and inverse, `w` wide spacer), then each run of foreground colour and, where the row has any, of background colour.
fn dump(e: &Emulator) -> String {
    let grid = e.term().grid();
    let mut out = String::new();
    let (cl, cc) = e.cursor();
    out.push_str(&format!(
        "cursor {cl} {cc} shown={}\n",
        e.mode().cursor_visible
    ));
    for r in 0..e.rows() {
        let line = Line(i32::try_from(r).unwrap_or(0));
        let mut text = String::new();
        let mut codes = String::new();
        let mut runs: Vec<(usize, String)> = Vec::new();
        let mut grounds: Vec<(usize, String)> = Vec::new();
        for c in 0..e.cols() {
            let cell = &grid[Point::new(line, Column(c))];
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            text.push(ch);
            let inv = cell.flags.contains(Flags::INVERSE);
            let dim = cell.flags.contains(Flags::DIM);
            codes.push(if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                'w'
            } else {
                match (inv, dim) {
                    (true, true) => 'D',
                    (true, false) => 'i',
                    (false, true) => 'd',
                    _ => '.',
                }
            });
            for (colour, runs) in [(cell.fg, &mut runs), (cell.bg, &mut grounds)] {
                let name = match colour {
                    Color::Named(n) => format!("{n:?}"),
                    Color::Indexed(i) => format!("idx{i}"),
                    Color::Spec(rgb) => format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b),
                };
                if runs.last().is_none_or(|(_, f)| *f != name) {
                    runs.push((c, name));
                }
            }
        }
        let filled = grounds.iter().any(|(_, g)| g != "Background");
        if text.trim().is_empty() && !codes.contains(['i', 'D']) && !filled {
            continue;
        }
        out.push_str(&format!("{r:02} T|{}\n", text.trim_end()));
        out.push_str(&format!("{r:02} A|{}\n", codes.trim_end_matches('.')));
        for (mark, runs) in [('F', runs), ('B', grounds)] {
            let runs: Vec<String> = runs.iter().map(|(c, f)| format!("{c}:{f}")).collect();
            if mark == 'F' || filled {
                out.push_str(&format!("{r:02} {mark}|{}\n", runs.join(" ")));
            }
        }
    }
    out
}

fn wait_quiet(rec: &Rec, ms: u64, cap_ms: u64) {
    let cap = Instant::now() + Duration::from_millis(cap_ms);
    loop {
        let quiet = lk(&rec.last).elapsed();
        if quiet >= Duration::from_millis(ms) || Instant::now() >= cap {
            lk(&rec.emu).release_sync_if_due(Instant::now() + Duration::from_secs(5));
            return;
        }
        std::thread::sleep(Duration::from_millis(50)); // sync-ok: test
    }
}

/// From this many characters on, a piece of the folder's name is replaced with no `…` after it.
const BARE_CUT: usize = 20;

/// The bytes with the working folder's name replaced by a placeholder of the same length (Claude's banner shows it,
/// whole or cut short, with `…` or without), so a fixture carries no path of the machine it was recorded on.
fn scrub(raw: &[u8], work: &Path) -> Vec<u8> {
    let abs = work.to_string_lossy().into_owned();
    let mut names = vec![abs.clone()];
    // The agent's home, beside it.
    if let Some(out) = work.parent() {
        names.push(out.join("home").to_string_lossy().into_owned());
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        let short = names.iter().filter_map(|n| n.strip_prefix(&home));
        let short: Vec<String> = short.map(|rest| format!("~{rest}")).collect();
        names.extend(short);
    }
    // agy writes it with slashes.
    let plain = names.clone();
    names.extend(plain.iter().map(|n| n.replace('\\', "/")));
    // Codex quotes it as a string.
    names.extend(plain.iter().map(|n| n.replace('\\', "\\\\")));
    let mut out = raw.to_vec();
    for name in names {
        let chars: Vec<char> = name.chars().collect();
        for n in (8..=chars.len()).rev() {
            let cut: String = chars[..n].iter().collect();
            // agy cuts it at the edge of a narrow screen with no `…`: a long piece is replaced as it is.
            let find = if n == chars.len() || n >= BARE_CUT {
                cut.clone()
            } else {
                format!("{cut}\u{2026}")
            };
            let len = cut.len();
            let place: Vec<u8> = "~\\projects\\demo"
                .bytes()
                .chain(std::iter::repeat(b'-'))
                .take(len)
                .collect();
            let find = find.as_bytes();
            let mut i = 0;
            while i + find.len() <= out.len() {
                if out[i..].starts_with(find) {
                    out[i..i + len].copy_from_slice(&place);
                    i += find.len();
                } else {
                    i += 1;
                }
            }
        }
    }
    // Codex may draw only the end of it, over a frame that had its start: that piece goes too.
    let whole: Vec<char> = abs.chars().collect();
    for n in 1..whole.len().saturating_sub(BARE_CUT) {
        let end: String = whole[n..].iter().collect();
        let find = end.as_bytes();
        for i in 0..out.len().saturating_sub(find.len()) {
            if out[i..].starts_with(find) {
                out[i..i + find.len()].fill(b'-');
            }
        }
    }
    // Codex also names the temp folder, which lies in the owner's home.
    let user = std::env::var("USERNAME").unwrap_or_default();
    for sep in ["\\\\", "\\", "/"] {
        let find = format!("Users{sep}{user}").into_bytes();
        let hide = format!("Users{sep}{}", "x".repeat(user.len())).into_bytes();
        for i in 0..out.len().saturating_sub(find.len()) {
            if !user.is_empty() && out[i..].starts_with(&find) {
                out[i..i + find.len()].copy_from_slice(&hide);
            }
        }
    }
    // The repo allows no long dash, in the agent's own words either: the short one has the same width and length.
    for i in 0..out.len().saturating_sub(2) {
        if out[i..].starts_with("\u{2014}".as_bytes()) {
            out[i..i + 3].copy_from_slice("\u{2013}".as_bytes());
        }
    }
    out
}

/// The prompt key a script names, as its `Debug` writes it.
fn input_of(name: &str) -> Input {
    match name {
        "Type" => Input::Type,
        "Erase" => Input::Erase,
        "Left" => Input::Collapse(false),
        "Right" => Input::Collapse(true),
        _ => Input::Key(
            *PROMPT_KEYS
                .iter()
                .find(|k| format!("{k:?}") == name)
                .unwrap_or_else(|| panic!("no prompt key {name}")),
        ),
    }
}

/// Starts the program and runs a script of steps, one per line.
pub fn drive(launch: &Launch, script: &str) {
    let (out_dir, work, cols) = (&launch.out_dir, &launch.work, launch.cols);
    let spec = SpawnSpec {
        exe: launch.exe.clone(),
        args: launch.args.clone(),
        cwd: work.to_string_lossy().into_owned(),
        env: launch.env.clone(),
        cols,
        rows: launch.rows,
        remote: None,
    };
    let mut pty = PortableSpawner.spawn(&spec).expect("the program starts");
    let mut reader = pty.take_reader().expect("reader");
    let writer = Arc::new(Mutex::new(pty.take_writer().expect("writer")));
    let rec = Arc::new(Rec {
        emu: Mutex::new(Emulator::new(usize::from(cols), usize::from(launch.rows))),
        raw: Mutex::new(Vec::new()),
        titles: Mutex::new(Vec::new()),
        last: Mutex::new(Instant::now()),
    });
    let (r2, w2) = (Arc::clone(&rec), Arc::clone(&writer));
    let no_ground = launch.no_ground;
    let reader_thread = std::thread::spawn(move || {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            lk(&r2.raw).extend_from_slice(&buf[..n]);
            *lk(&r2.last) = Instant::now();
            let evs = {
                let mut e = lk(&r2.emu);
                let mut evs = e.feed(&buf[..n]);
                evs.extend(e.release_sync_if_due(Instant::now()));
                evs
            };
            for ev in evs {
                match ev {
                    TermEvent::Reply(b) if no_ground && b.starts_with(b"\x1b]11") => {}
                    TermEvent::Reply(b) => {
                        let mut w = lk(&w2);
                        let _ = w.write_all(&b);
                        let _ = w.flush();
                    }
                    TermEvent::Title(t) => lk(&r2.titles).push(t),
                    _ => {}
                }
            }
        }
    });
    let send = |b: &[u8]| {
        let mut w = lk(&writer);
        w.write_all(b).expect("write");
        w.flush().expect("flush");
    };
    // Where in the output the size changed: bytes, columns, rows.
    let sizes: Mutex<Vec<(usize, u16, u16)>> = Mutex::new(Vec::new());
    let snap = |name: &str| {
        let raw = scrub(&lk(&rec.raw), work);
        std::fs::write(out_dir.join(format!("{name}.raw")), &raw).expect("raw");
        // The dump is of the scrubbed bytes, read again: what a test that feeds the fixture sees.
        let mut e = Emulator::new(usize::from(cols), usize::from(launch.rows));
        let mut fed = 0;
        for (at, cols, rows) in lk(&sizes).iter() {
            e.feed(&raw[fed..*at]);
            e.resize(usize::from(*cols), usize::from(*rows));
            fed = *at;
        }
        e.feed(&raw[fed..]);
        e.release_sync_if_due(Instant::now() + Duration::from_secs(5));
        let d = dump(&e);
        std::fs::write(out_dir.join(format!("{name}.dump")), &d).expect("dump");
        eprintln!(
            "==== {name} ({} bytes, sizes {:?})\n{d}",
            raw.len(),
            lk(&sizes)
        );
    };
    let save = |name: &str| {
        std::thread::sleep(Duration::from_millis(800)); // sync-ok: test
        wait_quiet(&rec, 1500, 20_000);
        snap(name);
    };
    wait_quiet(&rec, 3000, 40_000);
    save("0-start");
    // Any dialog left (a key, a trust ask) is answered by `answers`: Enter per character `e`.
    for a in launch.answers.chars() {
        if a == 'e' {
            send(b"\r");
        } else if a == 'u' {
            send(b"\x1b[A");
        }
        wait_quiet(&rec, 2000, 20_000);
    }
    let read = || {
        // A busy PC can hold an agent's frame back for a while: wait for a longer quiet than it takes.
        std::thread::sleep(Duration::from_millis(150)); // sync-ok: test
        wait_quiet(&rec, 700, 10_000);
        let e = lk(&rec.emu);
        let app_cursor = e.mode().app_cursor;
        (
            read_prompt(agent_prompt(launch.agent), &e.prompt_screen()),
            app_cursor,
        )
    };
    let mut sel: Option<PromptSel> = None;
    let mut cut = String::new();
    let mut wrong: Vec<String> = Vec::new();
    for (nr, l) in script.lines().enumerate() {
        if l.is_empty() || l.starts_with("--") {
            continue;
        }
        let (verb, arg) = l.split_once(' ').unwrap_or((l, ""));
        // FLARE_RECORD_AGENT_TRACE: each step as it runs, to find where a program stopped.
        if std::env::var_os("FLARE_RECORD_AGENT_TRACE").is_some() {
            eprintln!("step {nr}: {}", l.chars().take(80).collect::<String>());
        }
        match verb {
            "save" => save(arg),
            // Another size, `resize 50 20`: the emulator first, then the program, as Flare does.
            "resize" => {
                let (c, r) = arg.split_once(' ').expect("columns and rows");
                let (c, r) = (
                    c.parse::<u16>().expect("cols"),
                    r.parse::<u16>().expect("rows"),
                );
                let mut e = lk(&rec.emu);
                let at = lk(&rec.raw).len();
                e.resize(usize::from(c), usize::from(r));
                lk(&sizes).push((at, c, r));
                pty.resize(c, r).expect("the program's size");
            }
            // Goes on once the live screen shows these words; the program is ended when they do not come.
            "need" => {
                let cap = Instant::now() + Duration::from_secs(20);
                while !lk(&rec.emu).screen_rows().iter().any(|r| r.contains(arg)) {
                    if Instant::now() > cap {
                        snap("missing");
                        pty.kill();
                        panic!("line {}: {arg:?} is not on the screen", nr + 1);
                    }
                    std::thread::sleep(Duration::from_millis(100)); // sync-ok: test
                }
            }
            // What is on the screen right now, not waiting for it to be still (while something runs).
            "snap" => snap(arg),
            "type" => {
                for c in arg.chars() {
                    send(c.to_string().as_bytes());
                    std::thread::sleep(Duration::from_millis(40)); // sync-ok: test
                }
            }
            // Bytes, `^[` for ESC, `^M` for Enter, `^?` for DEL and so on.
            "keys" => {
                let mut out = Vec::new();
                let mut it = arg.bytes();
                while let Some(b) = it.next() {
                    out.push(if b == b'^' {
                        it.next().unwrap_or(b'^') ^ 0x40
                    } else {
                        b
                    });
                }
                send(&out);
                std::thread::sleep(Duration::from_millis(300)); // sync-ok: test
            }
            // That many lines, with the Alt+Enter both Codex and agy take for a new line.
            "rows" => {
                for n in 1..=arg.parse::<usize>().expect("a number") {
                    if n > 1 {
                        send(b"\x1b\r");
                    }
                    for c in format!("row {n}").bytes() {
                        send(&[c]);
                        std::thread::sleep(Duration::from_millis(20)); // sync-ok: test
                    }
                }
                std::thread::sleep(Duration::from_millis(300)); // sync-ok: test
            }
            // The rows with text and the cursor, in short (to try keys out).
            "show" => {
                std::thread::sleep(Duration::from_millis(150)); // sync-ok: test
                wait_quiet(&rec, 250, 5_000);
                let e = lk(&rec.emu);
                let s = e.prompt_screen();
                eprintln!("-- {arg}: cursor {:?} of {:?}", s.cursor, e.cursor());
                for (i, l) in s.lines.iter().enumerate() {
                    let t: String = l.cells.iter().map(|c| c.c).collect();
                    if !t.trim().is_empty() {
                        eprintln!("   {i:02}|{}", t.trim_end());
                    }
                }
            }
            "sleep" => std::thread::sleep(Duration::from_millis(arg.parse().expect("ms"))), // sync-ok: test
            // A prompt key as Flare takes it: `press SelectAll`, `press Type x`, `press Erase`.
            "press" => {
                let (name, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let (t, app_cursor) = read();
                let mut t = match t {
                    Ok(t) => t,
                    Err(why) => {
                        wrong.push(format!("line {}: {l}: {why:?}", nr + 1));
                        continue;
                    }
                };
                let held = sel.take().filter(|s| t.still(s));
                let p = plan(
                    input_of(name),
                    &t,
                    held.as_ref(),
                    app_cursor,
                    // The keys as Flare plans them on this system (macOS 2026-12-23: Codex's undo differs there).
                    KeyOs::HOST,
                );
                send(p.send.as_bytes());
                if let Some(c) = p.copy {
                    cut = c;
                }
                if p.pass {
                    send(match name {
                        "Erase" => b"\x7f",
                        "Left" => b"\x1b[D",
                        "Right" => b"\x1b[C",
                        _ => text.as_bytes(),
                    });
                }
                sel = p.sel;
            }
            // The prompt and the caret, `\n` for a line break: `expect 3 one\ntwo`.
            "expect" => {
                let (caret, text) = arg.split_once(' ').unwrap_or((arg, ""));
                let want = (text.replace("\\n", "\n"), caret.parse().expect("a caret"));
                // The agent may stop between two frames of one answer: what counts is where it ends.
                let cap = Instant::now() + Duration::from_secs(15);
                let mut got = read().0.map(|t| (t.text(), t.caret));
                while got.as_ref() != Ok(&want) && Instant::now() < cap {
                    got = read().0.map(|t| (t.text(), t.caret));
                }
                if got.as_ref() != Ok(&want) {
                    wrong.push(format!("line {}: want {want:?}, got {got:?}", nr + 1));
                }
            }
            "cut" => {
                if cut != arg {
                    wrong.push(format!("line {}: want cut {arg:?}, got {cut:?}", nr + 1));
                }
            }
            _ => panic!("unknown step {l}"),
        }
    }
    let titles = lk(&rec.titles).clone();
    std::fs::write(out_dir.join("titles.txt"), titles.join("\n")).expect("titles");
    eprintln!("titles: {titles:?}");
    // Clear the prompt and leave without sending anything: Ctrl+C twice. The program may be gone after the first (Codex
    // on a Mac), and a write to its closed pty fails there, so these two are not checked.
    let quit = |b: &[u8]| {
        let mut w = lk(&writer);
        let _ = w.write_all(b).and_then(|()| w.flush());
    };
    quit(b"\x03");
    std::thread::sleep(Duration::from_millis(300)); // sync-ok: test
    quit(b"\x03");
    std::thread::sleep(Duration::from_millis(1500)); // sync-ok: test
    pty.kill();
    drop(pty);
    let _ = reader_thread.join(); // sync-ok: test, the pty is closed above
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
