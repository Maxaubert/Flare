//! JSON-lines framing over any byte pipe, with a size cap, a deadline and a stop flag.
//!
//! Reads never block in the OS: the reader asks the wire how many bytes are ready and naps a few
//! milliseconds when there are none (`Wire::wait_ready`: a sleep, or a wait that ends when bytes come). That is what lets a worker thread honour a deadline, notice a
//! stop request, and lets another thread write to the same pipe handle meanwhile (a synchronous
//! Windows handle serialises its calls, so a parked `ReadFile` would hold every writer out).

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A duplex byte pipe with a non-blocking "how much is ready" probe.
pub trait Wire {
    /// Reads what is ready right now, without waiting: `Ok(Some(0))` when nothing is, `Ok(None)` once
    /// the peer has closed and everything it wrote has been read. Data written before a close must
    /// still come out (a refusal line is written and the pipe closed straight after).
    fn poll_read(&self, buf: &mut [u8]) -> io::Result<Option<usize>>;
    /// Writes every byte or fails.
    fn write_all(&self, bytes: &[u8]) -> io::Result<()>;
    /// The reader's nap when nothing was ready: waits up to `max`, and may return early once bytes are ready. The
    /// default sleeps `max`. A wire with a reader thread of its own wakes at once (`StdioWire`, rule 1392).
    fn wait_ready(&self, max: Duration) {
        std::thread::sleep(max); // sync-ok: a channel worker thread, never the UI thread
    }
    /// The longest nap the reader takes between probes. A wire whose `wait_ready` wakes on data (and,
    /// on a server, on a queued event) may nap longer, so an idle connection wakes a few times a second
    /// instead of a hundred. It also bounds how late a raised stop flag is noticed.
    fn nap_cap(&self) -> Duration {
        POLL_MAX
    }
}

#[derive(Debug)]
pub enum ReadError {
    /// The peer closed the pipe (a partial last line is dropped).
    Closed,
    /// A line passed the cap.
    TooLong,
    /// The deadline passed with no complete line.
    Timeout,
    /// The stop flag was raised.
    Stopped,
    Io(io::Error),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Closed => f.write_str("the connection closed"),
            ReadError::TooLong => f.write_str("a message passed the size limit"),
            ReadError::Timeout => f.write_str("timed out"),
            ReadError::Stopped => f.write_str("stopped"),
            ReadError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// How long an idle reader sleeps between probes (the default `Wire::nap_cap`).
pub const POLL_MAX: Duration = Duration::from_millis(10);
const CHUNK: usize = 64 * 1024;

/// Splits a byte stream into lines, keeping what it has read past the last newline for next time.
pub struct LineReader {
    buf: Vec<u8>,
    /// Where the unread part of `buf` starts: lines are taken by moving this, not by shifting the
    /// buffer, so a read that holds hundreds of lines costs one pass, not one memmove per line.
    head: usize,
    /// Bytes after `head` already searched for a newline (none found), so a long line that
    /// arrives in pieces is scanned once, not once per piece.
    scanned: usize,
    /// Reused read scratch, so an idle poll does not zero-fill a fresh chunk.
    scratch: Box<[u8]>,
    cap: usize,
}

impl LineReader {
    /// `cap` is the longest line accepted, without its newline.
    pub fn new(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            head: 0,
            scanned: 0,
            scratch: vec![0u8; CHUNK].into_boxed_slice(),
            cap,
        }
    }

    /// Whether part of a line has been read but not its end. The server holds queued events back
    /// while this is true, so a big request is never interleaved with a big write of its own.
    pub fn has_partial(&self) -> bool {
        self.buf.len() > self.head
    }

    /// Bytes read and not yet taken as a line.
    fn pending(&self) -> usize {
        self.buf.len() - self.head
    }

    /// Appends freshly read bytes, first dropping the lines already taken (one move per read).
    fn append(&mut self, got: usize) {
        if self.head > 0 {
            self.buf.drain(..self.head);
            self.head = 0;
        }
        self.buf.extend_from_slice(&self.scratch[..got]);
    }

    /// Takes what is ready without waiting and keeps it for the next read: the server calls this while a call
    /// runs, so it can notice the client going away. False once the peer has closed (or the pipe broke). A line
    /// over the cap is left for `read_line` to refuse, so this never grows past it.
    pub fn pump(&mut self, wire: &impl Wire) -> bool {
        if self.pending() > self.cap {
            return true;
        }
        match wire.poll_read(&mut self.scratch) {
            Ok(Some(got)) => {
                self.append(got);
                true
            }
            Ok(None) | Err(_) => false,
        }
    }

    /// The next non-empty line (newline and a trailing `\r` stripped).
    pub fn read_line(
        &mut self,
        wire: &impl Wire,
        deadline: Option<Instant>,
        stop: &AtomicBool,
    ) -> Result<Vec<u8>, ReadError> {
        self.read_line_with(wire, deadline, stop, &mut || Ok(()))
    }

    /// `read_line`, calling `idle` before every nap that falls between whole messages (never while
    /// part of a line is buffered). The server uses it to flush queued events to the client from
    /// the one thread that touches the wire.
    pub fn read_line_with(
        &mut self,
        wire: &impl Wire,
        deadline: Option<Instant>,
        stop: &AtomicBool,
        idle: &mut dyn FnMut() -> io::Result<()>,
    ) -> Result<Vec<u8>, ReadError> {
        let mut nap = Duration::from_millis(1);
        loop {
            while let Some(off) = self.buf[self.head + self.scanned..]
                .iter()
                .position(|b| *b == b'\n')
            {
                let pos = self.head + self.scanned + off;
                let mut line: Vec<u8> = self.buf[self.head..=pos].to_vec();
                self.head = pos + 1;
                self.scanned = 0;
                if self.head == self.buf.len() {
                    self.buf.clear();
                    self.head = 0;
                }
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if line.len() > self.cap {
                    return Err(ReadError::TooLong);
                }
                if !line.iter().all(u8::is_ascii_whitespace) {
                    return Ok(line);
                }
            }
            self.scanned = self.pending();
            if self.pending() > self.cap {
                return Err(ReadError::TooLong);
            }
            if stop.load(Ordering::SeqCst) {
                return Err(ReadError::Stopped);
            }
            if deadline.is_some_and(|d| Instant::now() >= d) {
                return Err(ReadError::Timeout);
            }
            match wire.poll_read(&mut self.scratch) {
                Err(e) => return Err(ReadError::Io(e)),
                Ok(None) => return Err(ReadError::Closed),
                Ok(Some(0)) => {
                    // Not while half a line is in: a big request being written must never meet a
                    // big event write from this side (both would block on full pipe buffers).
                    if !self.has_partial() {
                        idle().map_err(ReadError::Io)?;
                    }
                    // Never past the deadline, so a timeout is as exact as before with a longer nap.
                    let now = Instant::now();
                    wire.wait_ready(
                        deadline.map_or(nap, |d| nap.min(d.saturating_duration_since(now))),
                    );
                    nap = (nap * 2).min(wire.nap_cap());
                }
                Ok(Some(got)) => {
                    self.append(got);
                    nap = Duration::from_millis(1);
                }
            }
        }
    }
}

/// Writes one message as a line. Refuses a message over the cap instead of sending one the peer
/// would have to drop.
pub fn write_line(wire: &impl Wire, line: &[u8], cap: usize) -> io::Result<()> {
    if line.len() > cap + 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "message passes the size limit",
        ));
    }
    wire.write_all(line)
}

#[cfg(any(test, feature = "testing"))]
pub mod testwire {
    //! An in-memory wire for tests: two queues, one per direction. Other crates reach it with the `testing`
    //! feature (remote sessions: a loopback link without ssh).
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct Half {
        pub data: VecDeque<u8>,
        pub closed: bool,
    }

    /// One end: reads from `rx`, writes to `tx`.
    #[derive(Clone)]
    pub struct MemWire {
        pub rx: Arc<Mutex<Half>>,
        pub tx: Arc<Mutex<Half>>,
        /// Shared by the clones of this end.
        _open: Arc<OpenEnd>,
    }

    /// Closes an end when its last clone is dropped, as a pipe's is: the other end reads its end.
    struct OpenEnd(Arc<Mutex<Half>>);

    impl Drop for OpenEnd {
        fn drop(&mut self) {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        }
    }

    pub fn pair() -> (MemWire, MemWire) {
        let a = Arc::new(Mutex::new(Half::default()));
        let b = Arc::new(Mutex::new(Half::default()));
        (
            MemWire {
                rx: a.clone(),
                tx: b.clone(),
                _open: Arc::new(OpenEnd(b.clone())),
            },
            MemWire {
                rx: b,
                tx: a.clone(),
                _open: Arc::new(OpenEnd(a)),
            },
        )
    }

    impl MemWire {
        pub fn close(&self) {
            self.tx.lock().unwrap().closed = true;
        }
    }

    impl Wire for MemWire {
        fn poll_read(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            let mut h = self.rx.lock().unwrap();
            if h.data.is_empty() && h.closed {
                return Ok(None);
            }
            let n = buf.len().min(h.data.len());
            for slot in buf.iter_mut().take(n) {
                *slot = h.data.pop_front().unwrap();
            }
            Ok(Some(n))
        }

        fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
            self.tx.lock().unwrap().data.extend(bytes.iter().copied());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testwire::pair;
    use super::*;

    fn stop() -> AtomicBool {
        AtomicBool::new(false)
    }

    fn soon() -> Option<Instant> {
        Some(Instant::now() + Duration::from_millis(200))
    }

    #[test]
    fn splits_lines_and_keeps_the_remainder() {
        let (a, b) = pair();
        b.write_all(b"one\ntwo\npart").unwrap();
        let mut r = LineReader::new(1024);
        assert_eq!(r.read_line(&a, soon(), &stop()).unwrap(), b"one");
        assert_eq!(r.read_line(&a, soon(), &stop()).unwrap(), b"two");
        assert!(matches!(
            r.read_line(&a, soon(), &stop()),
            Err(ReadError::Timeout)
        ));
        b.write_all(b"ial\n").unwrap();
        assert_eq!(r.read_line(&a, soon(), &stop()).unwrap(), b"partial");
    }

    #[test]
    fn strips_carriage_returns_and_skips_blank_lines() {
        let (a, b) = pair();
        b.write_all(b"\n\r\n   \nhi\r\n").unwrap();
        let mut r = LineReader::new(1024);
        assert_eq!(r.read_line(&a, soon(), &stop()).unwrap(), b"hi");
    }

    #[test]
    fn a_line_over_the_cap_is_too_long_with_or_without_newline() {
        let (a, b) = pair();
        b.write_all(&[b'x'; 100]).unwrap();
        let mut r = LineReader::new(50);
        assert!(matches!(
            r.read_line(&a, soon(), &stop()),
            Err(ReadError::TooLong)
        ));
        let (a, b) = pair();
        let mut long = vec![b'x'; 60];
        long.push(b'\n');
        b.write_all(&long).unwrap();
        let mut r = LineReader::new(50);
        assert!(matches!(
            r.read_line(&a, soon(), &stop()),
            Err(ReadError::TooLong)
        ));
    }

    #[test]
    fn a_line_exactly_at_the_cap_passes() {
        let (a, b) = pair();
        let mut l = vec![b'x'; 50];
        l.push(b'\n');
        b.write_all(&l).unwrap();
        let mut r = LineReader::new(50);
        assert_eq!(r.read_line(&a, soon(), &stop()).unwrap().len(), 50);
    }

    #[test]
    fn closing_reports_closed_after_the_data_is_read() {
        let (a, b) = pair();
        b.write_all(b"last\n").unwrap();
        b.close();
        let mut r = LineReader::new(1024);
        assert_eq!(r.read_line(&a, soon(), &stop()).unwrap(), b"last");
        assert!(matches!(
            r.read_line(&a, soon(), &stop()),
            Err(ReadError::Closed)
        ));
    }

    #[test]
    fn a_partial_line_then_close_is_dropped() {
        let (a, b) = pair();
        b.write_all(b"never ends").unwrap();
        b.close();
        let mut r = LineReader::new(1024);
        assert!(matches!(
            r.read_line(&a, soon(), &stop()),
            Err(ReadError::Closed)
        ));
    }

    #[test]
    fn the_stop_flag_ends_a_wait() {
        let (a, _b) = pair();
        let flag = AtomicBool::new(true);
        let mut r = LineReader::new(1024);
        assert!(matches!(
            r.read_line(&a, None, &flag),
            Err(ReadError::Stopped)
        ));
    }

    #[test]
    fn the_deadline_ends_a_wait() {
        let (a, _b) = pair();
        let mut r = LineReader::new(1024);
        let t = Instant::now();
        assert!(matches!(
            r.read_line(&a, Some(t + Duration::from_millis(30)), &stop()),
            Err(ReadError::Timeout)
        ));
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    /// Hands out a fixed line in 4 KB pieces.
    struct Trickle {
        left: std::cell::Cell<usize>,
        sent_nl: std::cell::Cell<bool>,
    }

    impl Wire for Trickle {
        fn poll_read(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            let left = self.left.get();
            if left > 0 {
                let n = left.min(4096).min(buf.len());
                buf[..n].fill(b'x');
                self.left.set(left - n);
                return Ok(Some(n));
            }
            if !self.sent_nl.replace(true) {
                buf[0] = b'\n';
                return Ok(Some(1));
            }
            Ok(None)
        }
        fn write_all(&self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_huge_line_in_small_pieces_is_not_rescanned() {
        let len = 16 * 1024 * 1024;
        let w = Trickle {
            left: std::cell::Cell::new(len),
            sent_nl: std::cell::Cell::new(false),
        };
        let mut r = LineReader::new(len);
        let t = Instant::now();
        let line = r.read_line(&w, None, &stop()).unwrap();
        assert_eq!(line.len(), len);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }

    #[test]
    fn idle_runs_between_messages_but_not_inside_one() {
        let (a, b) = pair();
        let mut r = LineReader::new(1024);
        let calls = std::cell::Cell::new(0);
        let soon = || Some(Instant::now() + Duration::from_millis(40));
        let _ = r.read_line_with(&a, soon(), &stop(), &mut || {
            calls.set(calls.get() + 1);
            Ok(())
        });
        assert!(calls.get() > 0);
        calls.set(0);
        b.write_all(b"half a line").unwrap();
        let _ = r.read_line_with(&a, soon(), &stop(), &mut || {
            calls.set(calls.get() + 1);
            Ok(())
        });
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn has_partial_tells_a_half_read_line_from_an_empty_buffer() {
        let (a, b) = pair();
        let mut r = LineReader::new(1024);
        assert!(!r.has_partial());
        b.write_all(b"half").unwrap();
        let _ = r.read_line(
            &a,
            Some(Instant::now() + Duration::from_millis(20)),
            &stop(),
        );
        assert!(r.has_partial());
        b.write_all(b"\n").unwrap();
        r.read_line(&a, soon(), &stop()).unwrap();
        assert!(!r.has_partial());
    }

    /// Hands out `lines` short lines, a 64 KB read at a time (a pipelined burst).
    struct Burst {
        data: Vec<u8>,
        at: std::cell::Cell<usize>,
    }

    impl Burst {
        fn new(lines: usize) -> Burst {
            let mut data = Vec::new();
            for i in 0..lines {
                data.extend_from_slice(format!("{{\"n\":{i:<90}}}\n").as_bytes());
            }
            Burst {
                data,
                at: std::cell::Cell::new(0),
            }
        }
    }

    impl Wire for Burst {
        fn poll_read(&self, buf: &mut [u8]) -> io::Result<Option<usize>> {
            let at = self.at.get();
            if at == self.data.len() {
                return Ok(None);
            }
            let n = (self.data.len() - at).min(buf.len());
            buf[..n].copy_from_slice(&self.data[at..at + n]);
            self.at.set(at + n);
            Ok(Some(n))
        }
        fn write_all(&self, _: &[u8]) -> io::Result<()> {
            Ok(())
        }
    }

    fn read_burst(lines: usize) -> Duration {
        let w = Burst::new(lines);
        let mut r = LineReader::new(1 << 20);
        let t = Instant::now();
        for i in 0..lines {
            let line = r.read_line(&w, None, &stop()).unwrap();
            assert!(line.starts_with(format!("{{\"n\":{i} ").as_bytes()));
        }
        let took = t.elapsed();
        assert!(matches!(
            r.read_line(&w, None, &stop()),
            Err(ReadError::Closed)
        ));
        took
    }

    #[test]
    fn a_burst_of_lines_comes_out_whole_and_in_order() {
        read_burst(20_000);
    }

    /// `cargo test --release -p flare-ctl --lib bench_line_burst -- --ignored --nocapture`
    #[test]
    #[ignore = "timing, run by hand"]
    fn bench_line_burst() {
        let mut ms: Vec<f64> = (0..7)
            .map(|_| read_burst(100_000).as_secs_f64() * 1e3)
            .collect();
        ms.sort_by(f64::total_cmp);
        eprintln!("100k lines of 100 B (9.6 MB): median {:.2} ms", ms[3]);
    }

    #[test]
    fn write_line_refuses_an_oversize_message() {
        let (a, _b) = pair();
        assert!(write_line(&a, &[b'x'; 200], 100).is_err());
        assert!(write_line(&a, b"ok\n", 100).is_ok());
    }
}
