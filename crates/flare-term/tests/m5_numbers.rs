//! M5 numbers (Task 28 of `docs/superpowers/plans/2026-10-17-flare-m5.md`): timings of the
//! input paths, printed and not gated. Run on a release build with:
//!
//! `cargo test --release -p flare-term --test m5_numbers -- --ignored --nocapture`

use std::time::Instant;

use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use flare_term::emulator::{DecorReq, Emulator};
use flare_term::find::{CountJob, FindOpts, Finder};
use flare_term::sel_text::selection_text;
use flare_term::term_buf::TermBuf;

fn line_text(i: usize) -> String {
    format!(
        "{i:06} the quick brown fox jumps over the lazy dog https://example.com/item/{i} \u{27E6}C:\\w\\src\\main.rs:{i}\u{27E7}"
    )
}

fn fill(emu: &mut Emulator, lines: usize) {
    let mut s = String::new();
    for i in 0..lines {
        s.push_str(&line_text(i));
        s.push_str("\r\n");
    }
    let _ = emu.feed(s.as_bytes());
}

fn decor_once(emu: &mut Emulator, find_open: bool) -> usize {
    let mut req = DecorReq {
        cwd: None,
        ink_key: 1,
        hover: None,
        find_open,
        ink: None,
    };
    let d = emu.decor(&mut req);
    d.links.len() + d.find.len() + d.selection.len()
}

#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn m5_decor_200x60_with_links_selection_and_find() {
    let mut emu = Emulator::new(200, 60);
    fill(&mut emu, 40);
    let mut sel = Selection::new(
        SelectionType::Simple,
        Point::new(Line(2), Column(0)),
        Side::Left,
    );
    sel.update(Point::new(Line(5), Column(40)), Side::Right);
    emu.term_mut().selection = Some(sel);
    emu.find_set("example");

    let t = Instant::now();
    let painted = decor_once(&mut emu, true);
    let first = t.elapsed().as_secs_f64() * 1000.0;

    let calls = 200;
    let t = Instant::now();
    for _ in 0..calls {
        let _ = decor_once(&mut emu, true);
    }
    let steady = t.elapsed().as_secs_f64() * 1000.0 / f64::from(calls);
    println!(
        "m5 decor 200x60 (40 link lines, selection, find bar): first call {first:.3} ms, \
         steady mean {steady:.4} ms over {calls} calls, {painted} spans"
    );
}

#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn m5_link_scan_viewport_of_10000_lines_of_scrollback() {
    let mut emu = Emulator::new(120, 40);
    fill(&mut emu, 10_040);
    let history = emu.history_size();
    emu.scroll_view(i32::try_from(history).unwrap_or(i32::MAX));

    let t = Instant::now();
    let spans = decor_once(&mut emu, false);
    let cold = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "m5 link scan, viewport at the top of {history} lines of scrollback: first call {cold:.3} ms, \
         {spans} spans"
    );
}

#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn m5_count_job_find_next_and_selection_text_over_10000_lines() {
    let mut emu = Emulator::new(120, 40);
    fill(&mut emu, 10_040);
    let total = emu.total_rows();
    let cols = emu.cols();
    let history = emu.history_size();
    println!("m5 buffer: {total} rows ({history} of history), {cols} columns");

    // CountJob: one whole pass in slices; the longest slice is what the UI thread waits for.
    let finder = Finder::new("fox", FindOpts::default()).expect("a non-empty query");
    let mut job = CountJob::new(finder, total);
    let clock_start = Instant::now();
    let clock = move || clock_start.elapsed().as_secs_f64() * 1000.0;
    let mut longest = 0.0_f64;
    let mut slices = 0_usize;
    let pass = Instant::now();
    loop {
        let t = Instant::now();
        let done = job.step(&TermBuf::all(emu.term()), cols, &clock);
        longest = longest.max(t.elapsed().as_secs_f64() * 1000.0);
        slices += 1;
        if done {
            break;
        }
    }
    let total_ms = pass.elapsed().as_secs_f64() * 1000.0;
    println!(
        "m5 CountJob over {total} rows: total {total_ms:.2} ms in {slices} slices, longest slice {longest:.3} ms, {} matches",
        job.results().len()
    );

    // find_next: the next match after the anchor, repeated.
    let calls = 20;
    let t = Instant::now();
    for _ in 0..calls {
        let _ = emu.find_next("fox", false);
    }
    let per = t.elapsed().as_secs_f64() * 1000.0 / f64::from(calls);
    println!("m5 find_next over {total} rows: mean {per:.3} ms per call over {calls} calls");

    // The worst find_next: a query with no match walks the whole buffer and wraps.
    let t = Instant::now();
    let none = emu.find_next("zzzz-not-there", false);
    let miss = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "m5 find_next with no match over {total} rows: {miss:.2} ms (found: {})",
        none.is_some()
    );

    // A dense query: every slice also sorts what it found so far (find_step's results()).
    emu.find_set("e");
    let t = Instant::now();
    let mut steps = 0_usize;
    let mut longest_step = 0.0_f64;
    let clock_start = Instant::now();
    let clock = move || clock_start.elapsed().as_secs_f64() * 1000.0;
    loop {
        let s = Instant::now();
        let _ = emu.find_step(&clock);
        longest_step = longest_step.max(s.elapsed().as_secs_f64() * 1000.0);
        steps += 1;
        if emu.find_view().done {
            break;
        }
    }
    println!(
        "m5 find_step for \"e\" over {total} rows: total {:.2} ms in {steps} steps, longest step {longest_step:.3} ms, {} highlighted",
        t.elapsed().as_secs_f64() * 1000.0,
        emu.find_view().count
    );

    // selection_text: every row of the buffer.
    let end_row = total.saturating_sub(1);
    let t = Instant::now();
    let text = selection_text(
        &TermBuf::all(emu.term()),
        cols,
        (0, 0),
        (end_row, cols),
        false,
    );
    let st = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "m5 selection_text over {total} rows: {st:.2} ms, {} characters",
        text.len()
    );
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Mean ms per call of `f` over `calls`, median of `runs` runs.
fn timed(runs: usize, calls: u32, mut f: impl FnMut()) -> f64 {
    let v = (0..runs)
        .map(|_| {
            let t = Instant::now();
            for _ in 0..calls {
                f();
            }
            t.elapsed().as_secs_f64() * 1000.0 / f64::from(calls)
        })
        .collect();
    median(v)
}

fn prose_line(i: usize) -> String {
    format!(
        "{i:06} Compiling flare-term v0.1.0 (crates/flare-term) warning: unused variable `x` in fn main, \
         the quick brown fox jumps over the lazy dog and keeps running past the end of {i}"
    )
}

/// Perf 2026-12-23: per-frame decoration on screens a tab really shows, median of 7 runs.
#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn perf_decor_frames() {
    // A full 200x60 screen of plain prose (no link, no mark): the common shell or build log case.
    let mut emu = Emulator::new(200, 60);
    let mut s = String::new();
    for i in 0..200 {
        s.push_str(&prose_line(i));
        s.push_str("\r\n");
    }
    let _ = emu.feed(s.as_bytes());
    let runs = std::env::var("PERF_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7);
    let plain = timed(runs.min(7), 300, || {
        let _ = decor_once(&mut emu, false);
    });
    println!("perf decor 200x60 plain prose, unchanged screen: {plain:.4} ms per call");

    // The link fixture (a URL and a file mark on every line), unchanged screen.
    let mut emu = Emulator::new(200, 60);
    fill(&mut emu, 200);
    let links = timed(runs, 300, || {
        let _ = decor_once(&mut emu, false);
    });
    println!("perf decor 200x60 links on every line, unchanged screen: {links:.4} ms per call");

    // Streaming: one new line, then the frame (the feed is in the number).
    let mut i = 200;
    let stream = timed(7, 300, || {
        let l = format!("{}\r\n", line_text(i));
        i += 1;
        let _ = emu.feed(l.as_bytes());
        let _ = decor_once(&mut emu, false);
    });
    let mut j = 0;
    let feed_only = timed(7, 300, || {
        let l = format!("{}\r\n", line_text(j));
        j += 1;
        let _ = emu.feed(l.as_bytes());
    });
    println!(
        "perf decor 200x60 links, one new line per frame: {stream:.4} ms per frame ({feed_only:.4} ms of it the feed)"
    );
}

/// Perf 2026-12-23: streaming once the scrollback is full (the steady state of a long session), where
/// every new line moves every row's absolute index: links on every line, and plain prose.
#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn perf_decor_full_history() {
    let mut emu = Emulator::new(200, 60);
    fill(&mut emu, 10_100);
    let calls: u32 = std::env::var("PERF_CALLS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let mut i = 10_100;
    let links = timed(7, calls, || {
        let l = format!("{}\r\n", line_text(i));
        i += 1;
        let _ = emu.feed(l.as_bytes());
        let _ = decor_once(&mut emu, false);
    });
    println!(
        "perf decor 200x60 full history, links, one new line per frame: {links:.4} ms per frame"
    );
    let mut emu = Emulator::new(200, 60);
    let mut s = String::new();
    for i in 0..10_100 {
        s.push_str(&prose_line(i));
        s.push_str("\r\n");
    }
    let _ = emu.feed(s.as_bytes());
    let mut i = 10_100;
    let plain = timed(7, 300, || {
        let l = format!("{}\r\n", prose_line(i));
        i += 1;
        let _ = emu.feed(l.as_bytes());
        let _ = decor_once(&mut emu, false);
    });
    println!(
        "perf decor 200x60 full history, plain prose, one new line per frame: {plain:.4} ms per frame"
    );
}

/// Perf 2026-12-23: find over 10,040 rows, median of 5 runs.
#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn perf_find_count() {
    let mut emu = Emulator::new(120, 40);
    fill(&mut emu, 10_040);
    let total = emu.total_rows();
    let cols = emu.cols();
    for q in ["fox", "zzzz-not-there", "e"] {
        let ms = timed(5, 3, || {
            let finder = Finder::new(q, FindOpts::default()).expect("a query");
            let mut job = CountJob::new(finder, total);
            let clock = || 0.0;
            while !job.step(&TermBuf::all(emu.term()), cols, &clock) {}
        });
        println!("perf CountJob {q:?} over {total} rows: {ms:.2} ms per pass");
    }
    let miss = timed(5, 3, || {
        let _ = emu.find_next("zzzz-not-there", false);
    });
    println!("perf find_next miss over {total} rows: {miss:.2} ms");
}

/// Perf 2026-12-23: what the agent glue reads per drained batch of a Claude tab (claude_glue.rs):
/// the screen rows, the screen tail, the typed tail and the prompt screen, on 200x50 with 10,000 lines
/// of history; and the screen tail when the bottom of the screen is blank (after a clear).
#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn perf_agent_readers() {
    let mut emu = Emulator::new(200, 50);
    let mut s = String::new();
    for i in 0..10_000 {
        s.push_str(&prose_line(i));
        s.push_str("\r\n");
    }
    s.push_str("\u{256d}\u{2500}\u{2500} claude \u{2500}\u{2500}\u{256e}\r\n\u{2502} > \x1b[2mType a message\x1b[0m \u{2502}\r\n\u{2570}\u{2500}\u{2500}\u{2500}\u{2500}\u{256f}\r\n  ? for shortcuts");
    let _ = emu.feed(s.as_bytes());
    let batch = timed(7, 200, || {
        std::hint::black_box(emu.screen_rows());
        std::hint::black_box(emu.text_tail(8));
        std::hint::black_box(emu.typed_tail(16));
        std::hint::black_box(emu.prompt_screen());
    });
    println!("perf agent readers per batch (200x50, 10k history): {batch:.4} ms");
    // A clear leaves the whole screen blank: the tail search walks up through the history.
    let _ = emu.feed(b"\x1b[H\x1b[2J");
    let blank = timed(7, 20, || {
        std::hint::black_box(emu.text_tail(8));
        std::hint::black_box(emu.typed_tail(16));
    });
    println!("perf agent tails with a blank screen: {blank:.4} ms");
}

/// Perf 2026-12-23: the output path's own scanners and the parser, per 32 MB fed in 64 KiB slices (as
/// `handle.rs` feeds them): plain log lines and coloured compiler-style lines.
#[test]
#[ignore = "benchmark: run with --release -- --ignored --nocapture"]
fn perf_output_path() {
    use flare_term::batcher::{BATCH_MAX_BYTES, BATCH_WINDOW, OutputBatcher};
    let plain: String = (0..2000)
        .map(|i| format!("{}\r\n", prose_line(i)))
        .collect();
    let colour: String = (0..2000)
        .map(|i| {
            format!(
                "\x1b[1m\x1b[32m   Compiling\x1b[0m crate-{i} v0.1.0 \x1b[33mwarning\x1b[0m: unused `x` at src/lib.rs:{i}\x1b[K\r\n"
            )
        })
        .collect();
    let total = 32 * 1024 * 1024;
    for (name, text) in [("plain", &plain), ("coloured", &colour)] {
        let mut stream = Vec::new();
        while stream.len() < total {
            stream.extend_from_slice(text.as_bytes());
        }
        stream.truncate(total);
        let batch = timed(5, 1, || {
            let mut b = OutputBatcher::new(BATCH_WINDOW, BATCH_MAX_BYTES);
            let now = Instant::now();
            for slice in stream.chunks(64 * 1024) {
                b.push(slice, now);
                std::hint::black_box(b.flush());
            }
        });
        let mut emu = Emulator::new(120, 40);
        let feed = timed(5, 1, || {
            for slice in stream.chunks(64 * 1024) {
                let _ = emu.feed(slice);
            }
        });
        println!(
            "perf output path {name} 32 MB: batcher push {batch:.2} ms, Emulator::feed {feed:.2} ms ({:.0} MB/s)",
            32.0 / (feed / 1000.0)
        );
    }
}
