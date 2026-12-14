//! Records what the real Claude Code draws for its prompt box (rule 1235), for the fixtures in
//! `tests/fixtures/claude_box/`. Ignored: it needs `claude` on PATH. Run it by hand:
//! `FLARE_RECORD_CLAUDE=<folder> cargo test -p flare-term --test claude_record -- --ignored --nocapture`.
//!
//! Headless: the agent runs in a pseudo console, no window. It gets its own config folder and a stand-in API key,
//! so nothing of the owner's `~/.claude` is read or written, and no prompt is ever sent.
#![cfg(windows)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::Color;
use flare_term::emulator::{Emulator, TermEvent};
use flare_term::keys::KeyOs;
use flare_term::prompt_keys::{Input, PROMPT_KEYS, PromptKey, PromptSel, plan, read_box};
use flare_term::pty::{PortableSpawner, PtySpawner, SpawnSpec};

/// The width recorded at (FLARE_RECORD_CLAUDE_COLS, else 120).
fn cols() -> u16 {
    std::env::var("FLARE_RECORD_CLAUDE_COLS")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(120)
}
const ROWS: u16 = 40;
const KEY: &str = "sk-ant-api03-flare-recorder-stand-in-key-000000000000000000000000";

/// The default steps: empty, typed, a typed line break (backslash then Enter, Claude's own way on every terminal)
/// and the caret moved three cells back.
const STAGES: &str = "save 1-empty\ntype hello world\nsave 2-typed\nkeys \\\nkeys ^M\ntype second line\n\
                      save 3-two-lines\nkeys ^[[D^[[D^[[D\nsave 4-caret-inside\n";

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
/// `D` dim and inverse, `w` wide spacer), then each run of foreground colour.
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
            let fg = match cell.fg {
                Color::Named(n) => format!("{n:?}"),
                Color::Indexed(i) => format!("idx{i}"),
                Color::Spec(rgb) => format!("#{:02x}{:02x}{:02x}", rgb.r, rgb.g, rgb.b),
            };
            if runs.last().is_none_or(|(_, f)| *f != fg) {
                runs.push((c, fg));
            }
        }
        if text.trim().is_empty() && !codes.contains(['i', 'D']) {
            continue;
        }
        out.push_str(&format!("{r:02} T|{}\n", text.trim_end()));
        out.push_str(&format!("{r:02} A|{}\n", codes.trim_end_matches('.')));
        let runs: Vec<String> = runs.iter().map(|(c, f)| format!("{c}:{f}")).collect();
        out.push_str(&format!("{r:02} F|{}\n", runs.join(" ")));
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

/// The bytes with the working folder's name replaced by a placeholder of the same length (Claude's banner shows it,
/// whole or cut short with `…`), so a fixture carries no path of the machine it was recorded on.
fn scrub(raw: &[u8], work: &Path) -> Vec<u8> {
    let abs = work.to_string_lossy().into_owned();
    let mut names = vec![abs.clone()];
    if let Ok(home) = std::env::var("USERPROFILE")
        && let Some(rest) = abs.strip_prefix(&home)
    {
        names.push(format!("~{rest}"));
    }
    let mut out = raw.to_vec();
    for name in names {
        let chars: Vec<char> = name.chars().collect();
        for n in (8..=chars.len()).rev() {
            let cut: String = chars[..n].iter().collect();
            let find = if n == chars.len() {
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
    out
}

#[test]
#[ignore = "records the real Claude Code: run by hand with FLARE_RECORD_CLAUDE=<folder>"]
fn record_claude_prompt_box() {
    // The steps: FLARE_RECORD_CLAUDE_SCRIPT (a file) or the four stages of `fixtures/claude_box/README.md`.
    let script = std::env::var("FLARE_RECORD_CLAUDE_SCRIPT").map_or_else(
        |_| STAGES.to_string(),
        |p| std::fs::read_to_string(p).expect("script"),
    );
    drive(&script);
}

/// Every prompt key against the real Claude Code (rules 1235, 1618 to 1621): each step reads the box as Flare does,
/// sends what `plan` says, and reads what Claude made of it. Run it with and without CLAUDE_CODE_NATIVE_CURSOR=1 in
/// FLARE_RECORD_CLAUDE_ENV. Never sends a prompt.
#[test]
#[ignore = "drives the real Claude Code: run by hand with FLARE_RECORD_CLAUDE=<folder>"]
fn every_prompt_key_does_its_work_in_the_real_claude() {
    drive(include_str!("claude_keys.script"));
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

/// Starts Claude in a pseudo console and runs a script of steps, one per line.
fn drive(script: &str) {
    let Ok(out_dir) = std::env::var("FLARE_RECORD_CLAUDE") else {
        eprintln!("FLARE_RECORD_CLAUDE is not set; skipped");
        return;
    };
    // One kind of slash: the folder's name must be found in the output to be scrubbed from it.
    let out_dir = PathBuf::from(out_dir.replace('/', "\\"));
    let work = out_dir.join("proj");
    let cfg = out_dir.join("cfg");
    std::fs::create_dir_all(&work).expect("work folder");
    std::fs::create_dir_all(&cfg).expect("config folder");
    // Onboarding done, the stand-in key approved, the folder trusted: the prompt shows at once.
    let tail: String = KEY
        .chars()
        .rev()
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let work_s = work.to_string_lossy().replace('\\', "/");
    // Server flags to record under, a JSON object (`{"tengu_native_cursor":true}`, rule 1618).
    let features = std::env::var("FLARE_RECORD_CLAUDE_FEATURES").unwrap_or_else(|_| "{}".into());
    let state = format!(
        "{{\"hasCompletedOnboarding\":true,\"theme\":\"dark\",\"numStartups\":5,\
         \"cachedGrowthBookFeatures\":{features},\
         \"customApiKeyResponses\":{{\"approved\":[\"{tail}\"],\"rejected\":[]}},\
         \"projects\":{{\"{work_s}\":{{\"hasTrustDialogAccepted\":true,\"allowedTools\":[]}}}}}}"
    );
    // Another state altogether (`{}` with onboarding done shows the key and trust dialogs); `WORK` is the folder.
    let state =
        std::env::var("FLARE_RECORD_CLAUDE_STATE").map_or(state, |s| s.replace("WORK", &work_s));
    std::fs::write(cfg.join(".claude.json"), state).expect("state");
    // Settings to record under (Max's: `{"theme":"auto","tui":"fullscreen"}`).
    if let Ok(settings) = std::env::var("FLARE_RECORD_CLAUDE_SETTINGS") {
        std::fs::write(cfg.join("settings.json"), settings).expect("settings");
    }

    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| {
            let up = k.to_ascii_uppercase();
            !(up.starts_with("CLAUDE")
                || up.starts_with("ANTHROPIC")
                || up.starts_with("FLARE")
                || up == "TERM"
                || up == "COLORTERM"
                || up == "NO_COLOR"
                || up == "FORCE_COLOR")
        })
        .collect();
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env.push((
        "CLAUDE_CONFIG_DIR".into(),
        cfg.to_string_lossy().into_owned(),
    ));
    env.push(("ANTHROPIC_API_KEY".into(), KEY.into()));
    env.push(("DISABLE_AUTOUPDATER".into(), "1".into()));
    env.push((
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(),
        "1".into(),
    ));

    // More variables, one `NAME=value` per line; `NAME=` alone takes one away.
    for l in std::env::var("FLARE_RECORD_CLAUDE_ENV")
        .unwrap_or_default()
        .lines()
    {
        if let Some((k, v)) = l.split_once('=') {
            env.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
            if !v.is_empty() {
                env.push((k.into(), v.into()));
            }
        }
    }

    let exe = std::env::var("FLARE_RECORD_CLAUDE_EXE").unwrap_or_else(|_| "claude.exe".into());
    let spec = SpawnSpec {
        exe,
        // Extra arguments, one per line (`-n` and a name: Claude then shows the name in the box's top rule).
        args: std::env::var("FLARE_RECORD_CLAUDE_ARGS")
            .map(|a| a.lines().map(str::to_string).collect())
            .unwrap_or_default(),
        cwd: work.to_string_lossy().into_owned(),
        env,
        cols: cols(),
        rows: ROWS,
        remote: None,
    };
    let mut pty = PortableSpawner.spawn(&spec).expect("claude starts");
    let mut reader = pty.take_reader().expect("reader");
    let writer = Arc::new(Mutex::new(pty.take_writer().expect("writer")));
    let rec = Arc::new(Rec {
        emu: Mutex::new(Emulator::new(usize::from(cols()), usize::from(ROWS))),
        raw: Mutex::new(Vec::new()),
        titles: Mutex::new(Vec::new()),
        last: Mutex::new(Instant::now()),
    });
    let (r2, w2) = (Arc::clone(&rec), Arc::clone(&writer));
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
    let snap = |name: &str| {
        let raw = scrub(&lk(&rec.raw), &work);
        std::fs::write(out_dir.join(format!("{name}.raw")), &raw).expect("raw");
        // The dump is of the scrubbed bytes, read again: what a test that feeds the fixture sees.
        let mut e = Emulator::new(usize::from(cols()), usize::from(ROWS));
        e.feed(&raw);
        e.release_sync_if_due(Instant::now() + Duration::from_secs(5));
        let d = dump(&e);
        std::fs::write(out_dir.join(format!("{name}.dump")), &d).expect("dump");
        eprintln!("==== {name} ({} bytes)\n{d}", raw.len());
    };
    let save = |name: &str| {
        std::thread::sleep(Duration::from_millis(800)); // sync-ok: test
        wait_quiet(&rec, 1500, 20_000);
        snap(name);
    };
    wait_quiet(&rec, 3000, 40_000);
    save("0-start");
    // Any dialog left (a key, a trust ask) is answered by FLARE_RECORD_CLAUDE_ANSWERS: Enter per character `e`.
    for a in std::env::var("FLARE_RECORD_CLAUDE_ANSWERS")
        .unwrap_or_default()
        .chars()
    {
        if a == 'e' {
            send(b"\r");
        } else if a == 'u' {
            send(b"\x1b[A");
        }
        wait_quiet(&rec, 2000, 20_000);
    }
    let read = || {
        std::thread::sleep(Duration::from_millis(150)); // sync-ok: test
        wait_quiet(&rec, 250, 5_000);
        let e = lk(&rec.emu);
        let app_cursor = e.mode().app_cursor;
        (read_box(&e.prompt_screen()), app_cursor)
    };
    let mut sel: Option<PromptSel> = None;
    let mut cut = String::new();
    let mut wrong: Vec<String> = Vec::new();
    for (nr, l) in script.lines().enumerate() {
        if l.is_empty() || l.starts_with("--") {
            continue;
        }
        let (verb, arg) = l.split_once(' ').unwrap_or((l, ""));
        match verb {
            "save" => save(arg),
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
                    KeyOs::Windows,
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
                let got = read().0.map(|t| (t.text(), t.caret));
                if got.as_ref() != Ok(&want) {
                    wrong.push(format!("line {}: want {want:?}, got {got:?}", nr + 1));
                }
            }
            // Ctrl+Z until the prompt is this, three times at most.
            "undo" => {
                for _ in 0..3 {
                    let (t, app_cursor) = read();
                    match t {
                        Ok(t) if t.text() != arg => {
                            let undo = Input::Key(PromptKey::Undo);
                            let p = plan(undo, &t, None, app_cursor, KeyOs::Windows);
                            send(p.send.as_bytes());
                        }
                        _ => break,
                    }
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
    // Clear the prompt and leave without sending anything: Ctrl+C twice.
    send(b"\x03");
    std::thread::sleep(Duration::from_millis(300)); // sync-ok: test
    send(b"\x03");
    std::thread::sleep(Duration::from_millis(1500)); // sync-ok: test
    pty.kill();
    drop(pty);
    let _ = reader_thread.join(); // sync-ok: test, the pty is closed above
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
