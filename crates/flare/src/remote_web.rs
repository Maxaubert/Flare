//! The browser calls of a hidden session's agent, on their way to the viewer that shows the session (the browser panel
//! in remote tabs, host side).
//!
//! This Flare cannot call the viewer. It keeps the agent's call here, `remote.output` says that one waits, the viewer
//! takes it with `remote.web.take` and answers it with `remote.web.answer`, the picture in parts. Only the connection
//! that said `remote.web.ready` and follows the tab takes and answers; when it goes, so do its calls.
//!
//! Every method takes the one short lock and never waits. The agent's own call waits on its channel, on its worker
//! thread. Nothing here is logged: a call holds typed text and addresses.
//!
//! The words an agent hears say what is true: a call nobody took did nothing, a call that was taken and then lost may
//! have happened.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use flare_ctl::remote::{
    WEB_ANSWER_MAX, WEB_CALLS_MAX, WEB_FIRST_MAX, WEB_MARGIN, WEB_PART, WEB_PARTS_MAX, WEB_PICKUP,
};
use flare_ctl::{CtlError, Method, code};
use serde_json::{Value, json};

/// The most ended calls the viewer is told of at a time; past it the oldest is left to end at its own time there.
const DROPPED_MAX: usize = 16;
/// The longest message of an error the viewer sends, in characters.
const MESSAGE_MAX: usize = 8000;

const LOST_WAITING: &str =
    "the connection to the computer that shows this session broke; nothing was done";
const LOST_TAKEN: &str = "the connection to the computer that shows this session broke; the action may have happened, look again";
const NOT_TAKEN: &str =
    "the computer that shows this session cannot be reached now; nothing was done";
const LATE: &str = "the computer that shows this session did not answer in time; the action may have happened, look again";
const UNREADABLE: &str = "the answer of the computer that shows this session could not be read; the action may have happened, look again";
const PICTURE_LATE: &str = "the picture did not arrive in time";
const PICTURE_BROKEN: &str = "the picture did not arrive whole";

fn unavailable(msg: &str) -> CtlError {
    CtlError::new(code::UNAVAILABLE, msg)
}

type Answer = Result<Value, CtlError>;

/// One browser call of the agent.
struct Call {
    id: String,
    method: &'static str,
    params: Value,
    /// Nobody took it by then: it ends, and nothing was done.
    pick_by: Instant,
    /// It ends then, whatever came of it.
    end: Instant,
    taken: bool,
    /// How many parts the answer has, as its first part to arrive said.
    parts: u64,
    /// Part 0: the answer without its picture.
    first: Option<Value>,
    /// The parts after it, in place.
    picture: Vec<Option<String>>,
    /// The bytes that arrived.
    size: usize,
    done: Sender<Answer>,
}

/// The text of one part, read and checked before the lock is taken: the window's thread takes the lock too, and a big
/// part takes a while.
enum Body {
    /// Part 0.
    First(Answer),
    /// A later part: a piece of the picture's base64.
    Picture(String),
    /// Too long, or not what such a part holds.
    Wrong,
}

impl Body {
    fn read(part: u64, text: String) -> Self {
        let max = if part == 0 { WEB_FIRST_MAX } else { WEB_PART };
        if text.len() > max {
            return Self::Wrong;
        }
        if part == 0 {
            return match first_part(&text) {
                // Written out again it can be longer than it came (`9e15`), and with its picture it must still fit the
                // agent's line: a line that is too long would close the agent's connection.
                Some(Ok(v)) if v.to_string().len() > WEB_FIRST_MAX => Self::Wrong,
                Some(a) => Self::First(a),
                None => Self::Wrong,
            };
        }
        let base64 = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=');
        if text.is_empty() || !text.bytes().all(base64) {
            return Self::Wrong;
        }
        Self::Picture(text)
    }
}

/// What a part of an answer did.
enum Part {
    /// More are to come.
    More,
    /// The call is over with this.
    Over(Answer),
    /// The call is over with this answer and the pieces of its picture, put together once the lock is free.
    Whole(Value, Vec<String>),
}

impl Call {
    /// The answer without its picture, saying why there is none. None when part 0 did not come either.
    fn without_picture(&mut self, why: &str) -> Option<Value> {
        let mut v = self.first.take()?;
        // `flare-mcp` reads `image` first, so an empty one must not stay.
        if let Some(o) = v.as_object_mut() {
            o.remove("image");
        }
        v["image_error"] = json!(why);
        Some(v)
    }

    fn broken(&mut self) -> Part {
        Part::Over(
            self.without_picture(PICTURE_BROKEN)
                .ok_or_else(|| unavailable(UNREADABLE)),
        )
    }

    /// What this call comes to when its time is up.
    fn late(&mut self) -> Answer {
        if !self.taken {
            return Err(unavailable(NOT_TAKEN));
        }
        self.without_picture(PICTURE_LATE)
            .ok_or_else(|| unavailable(LATE))
    }

    /// What this call comes to when its viewer went.
    fn lost(&mut self) -> Answer {
        let why = if self.taken { LOST_TAKEN } else { LOST_WAITING };
        self.without_picture(PICTURE_BROKEN)
            .ok_or_else(|| unavailable(why))
    }

    /// Takes a part of `size` bytes.
    fn take_part(&mut self, part: u64, parts: u64, size: usize, body: Body) -> Part {
        if parts == 0
            || parts > WEB_PARTS_MAX
            || part >= parts
            || (self.parts != 0 && self.parts != parts)
        {
            return self.broken();
        }
        if self.parts == 0 {
            self.parts = parts;
            self.picture = vec![None; parts as usize - 1];
        }
        let have = match part {
            0 => self.first.is_some(),
            n => self.picture[n as usize - 1].is_some(),
        };
        if have {
            return Part::More;
        }
        self.size += size;
        if self.size > WEB_ANSWER_MAX {
            return self.broken();
        }
        match body {
            Body::First(Ok(v)) if parts == 1 => return Part::Over(Ok(v)),
            Body::First(Ok(v)) if v["image"].is_object() => self.first = Some(v),
            Body::First(Err(e)) => return Part::Over(Err(e)),
            Body::Picture(text) => self.picture[part as usize - 1] = Some(text),
            // No answer, or a picture is said to follow where the answer has none.
            Body::First(Ok(_)) | Body::Wrong => return self.broken(),
        }
        if self.picture.iter().any(Option::is_none) {
            return Part::More;
        }
        match self.first.take() {
            Some(v) => Part::Whole(v, self.picture.drain(..).flatten().collect()),
            None => Part::More,
        }
    }
}

/// Part 0 as JSON: `{"result": {..}}`, or `{"error": {"code", "message"}}`. None for anything else.
fn first_part(text: &str) -> Option<Answer> {
    let mut v: Value = serde_json::from_str(text).ok()?;
    let error = v.get("error").filter(|e| !e.is_null());
    if let Some(e) = error {
        let (c, m) = (e["code"].as_str()?, e["message"].as_str()?);
        // A code that closes a connection would close the agent's; an odd word is no code.
        let plain = (1..=32).contains(&c.len())
            && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            && !code::closes_client(c);
        let c = if plain { c } else { code::UNAVAILABLE };
        let m: String = m.chars().take(MESSAGE_MAX).collect();
        return Some(Err(CtlError::new(c, m)));
    }
    let r = v.get_mut("result")?.take();
    r.is_object().then_some(Ok(r))
}

/// The calls of one tab and the connection that takes them.
struct Desk {
    conn: u64,
    /// In the order they came. An ended call is gone from here.
    calls: Vec<Call>,
    /// Calls the viewer took whose agent went, each until the viewer answers it or its time is over. `remote.output`
    /// says them at every poll: one answer can be lost, and two viewers may poll.
    dropped: Vec<(String, Instant)>,
}

impl Desk {
    fn new(conn: u64) -> Self {
        Self {
            conn,
            calls: Vec::new(),
            dropped: Vec::new(),
        }
    }

    /// Ends the calls whose time is up.
    fn settle(&mut self, now: Instant) {
        self.dropped.retain(|(_, end)| now < *end);
        self.calls.retain_mut(|c| {
            if now < c.end && (c.taken || now < c.pick_by) {
                return true;
            }
            let r = c.late();
            let _ = c.done.send(r);
            false
        });
    }

    /// The viewer went: every call ends.
    fn close(self) {
        for mut c in self.calls {
            let r = c.lost();
            let _ = c.done.send(r);
        }
    }
}

/// A call that waits for its answer.
pub struct Waiting {
    pub id: String,
    pub answer: Receiver<Answer>,
}

/// A call as the viewer takes it.
pub struct Taken {
    pub id: String,
    pub method: &'static str,
    pub params: Value,
    /// The time it has left: two computers' clocks differ, so it is never a clock time.
    pub left_ms: u64,
}

/// The browser calls of the hidden tabs, by tab. Shared by the control channel's workers.
#[derive(Default)]
pub struct WebCalls {
    desks: Mutex<HashMap<String, Desk>>,
}

impl WebCalls {
    fn lk(&self) -> MutexGuard<'_, HashMap<String, Desk>> {
        self.desks.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether a viewer takes the browser calls of `tab`.
    pub fn is_ready(&self, tab: &str) -> bool {
        self.lk().contains_key(tab)
    }

    /// `conn` takes the calls of `tab` from now. The last one to say so has them: another connection's calls end. The
    /// same one saying it again changes nothing. The caller knows that `conn` follows the tab
    /// (`RemoteHost::web_ready`).
    pub(crate) fn bind(&self, tab: &str, conn: u64) {
        let mut desks = self.lk();
        if desks.get(tab).is_some_and(|d| d.conn == conn) {
            return;
        }
        if let Some(old) = desks.insert(tab.to_string(), Desk::new(conn)) {
            old.close();
        }
    }

    /// `conn` takes no more calls of `tab`. Another connection's hold stays.
    pub fn unbind(&self, tab: &str, conn: u64) {
        let mut desks = self.lk();
        if desks.get(tab).is_some_and(|d| d.conn == conn)
            && let Some(old) = desks.remove(tab)
        {
            old.close();
        }
    }

    /// `conn` ended: it takes no calls of any tab.
    pub(crate) fn gone(&self, conn: u64) {
        let mut desks = self.lk();
        let tabs: Vec<String> = desks
            .iter()
            .filter(|(_, d)| d.conn == conn)
            .map(|(t, _)| t.clone())
            .collect();
        for t in tabs {
            if let Some(old) = desks.remove(&t) {
                old.close();
            }
        }
    }

    /// The tab is gone.
    pub(crate) fn forget_tab(&self, tab: &str) {
        if let Some(old) = self.lk().remove(tab) {
            old.close();
        }
    }

    /// Puts a call in the tab's queue. None when no viewer takes this tab's calls: the caller goes on as it does today.
    pub fn submit(
        &self,
        tab: &str,
        method: Method,
        params: Value,
        now: Instant,
    ) -> Option<Result<Waiting, CtlError>> {
        let mut desks = self.lk();
        let desk = desks.get_mut(tab)?;
        desk.settle(now);
        if desk.calls.len() >= WEB_CALLS_MAX {
            return Some(Err(CtlError::new(
                code::BUSY,
                format!(
                    "{WEB_CALLS_MAX} browser calls of this tab wait for their answer; try again after them"
                ),
            )));
        }
        let (done, answer) = mpsc::channel();
        let id = flare_term::session::new_ctl_token();
        desk.calls.push(Call {
            id: id.clone(),
            method: method.name(),
            params,
            pick_by: now + WEB_PICKUP,
            end: now + method.timeout().saturating_sub(WEB_MARGIN),
            taken: false,
            parts: 0,
            first: None,
            picture: Vec::new(),
            size: 0,
            done,
        });
        Some(Ok(Waiting { id, answer }))
    }

    /// Ends the tab's calls whose time is up. The worker of a waiting call asks this at each of its looks.
    pub fn settle(&self, tab: &str, now: Instant) {
        if let Some(d) = self.lk().get_mut(tab) {
            d.settle(now);
        }
    }

    /// The agent of this call went. One the viewer took is said to it, so it ends the job there.
    pub fn cancel(&self, tab: &str, id: &str) {
        let mut desks = self.lk();
        let Some(d) = desks.get_mut(tab) else { return };
        let Some(i) = d.calls.iter().position(|c| c.id == id) else {
            return;
        };
        let c = d.calls.remove(i);
        if c.taken {
            if d.dropped.len() >= DROPPED_MAX {
                d.dropped.remove(0);
            }
            d.dropped.push((c.id, c.end));
        }
    }

    /// What `remote.output` says as `web`: how many calls wait to be taken, and the taken ones to end. None when there
    /// is nothing to say, so an answer is then what it always was.
    pub fn news(&self, tab: &str, now: Instant) -> Option<Value> {
        let mut desks = self.lk();
        let d = desks.get_mut(tab)?;
        d.settle(now);
        let waiting = d.calls.iter().filter(|c| !c.taken).count();
        if waiting == 0 && d.dropped.is_empty() {
            return None;
        }
        let mut v = json!({"waiting": waiting});
        if !d.dropped.is_empty() {
            v["cancel"] = d.dropped.iter().map(|(id, _)| json!(id)).collect();
        }
        Some(v)
    }

    /// The desk `conn` holds. `no_tab` when nobody holds it (attach and say ready again), `busy` when another viewer
    /// does (stop asking): the viewer acts differently on each.
    fn held<'a>(
        desks: &'a mut HashMap<String, Desk>,
        tab: &str,
        conn: u64,
    ) -> Result<&'a mut Desk, CtlError> {
        match desks.get_mut(tab) {
            Some(d) if d.conn == conn => Ok(d),
            Some(_) => Err(CtlError::new(
                code::BUSY,
                "another viewer has the browser calls of this tab",
            )),
            None => Err(CtlError::new(
                code::NO_TAB,
                "this connection takes no browser calls of that tab: send remote.attach and remote.web.ready first",
            )),
        }
    }

    /// Hands out the calls that wait, in order. Each is handed out once: a lost answer loses the call, and a click never
    /// runs twice.
    pub fn take(&self, tab: &str, conn: u64, now: Instant) -> Result<Vec<Taken>, CtlError> {
        let mut desks = self.lk();
        let d = Self::held(&mut desks, tab, conn)?;
        d.settle(now);
        Ok(d.calls
            .iter_mut()
            .filter(|c| !c.taken)
            .map(|c| {
                c.taken = true;
                Taken {
                    id: c.id.clone(),
                    method: c.method,
                    params: c.params.take(),
                    left_ms: c.end.saturating_duration_since(now).as_millis() as u64,
                }
            })
            .collect())
    }

    /// One part of the answer to call `id`. True while the host wants more parts of it. False when it takes no more: the
    /// answer is whole, the call ended before, no such call was handed out, or the part did not fit. None of these is an
    /// error, since the viewer reads an error as the loss of its hold on the tab.
    #[allow(clippy::too_many_arguments)] // the wire's own fields, and the time
    pub fn answer(
        &self,
        tab: &str,
        conn: u64,
        id: &str,
        part: u64,
        parts: u64,
        text: String,
        now: Instant,
    ) -> Result<bool, CtlError> {
        let size = text.len();
        let body = Body::read(part, text);
        let mut desks = self.lk();
        let d = Self::held(&mut desks, tab, conn)?;
        d.settle(now);
        d.dropped.retain(|(k, _)| k != id);
        let Some(i) = d.calls.iter().position(|c| c.taken && c.id == id) else {
            return Ok(false);
        };
        let (first, picture) = match d.calls[i].take_part(part, parts, size, body) {
            Part::More => return Ok(true),
            Part::Over(r) => (r, None),
            Part::Whole(v, pieces) => (Ok(v), Some(pieces)),
        };
        let c = d.calls.remove(i);
        drop(desks);
        let _ = c.done.send(first.map(|mut v| {
            if let Some(pieces) = picture {
                v["image"]["data"] = json!(pieces.concat());
            }
            v
        }));
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const TAB: &str = "t1";
    const VIEWER: u64 = 7;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn bound() -> (WebCalls, Instant) {
        let w = WebCalls::default();
        w.bind(TAB, VIEWER);
        (w, Instant::now())
    }

    fn submit(w: &WebCalls, m: Method, at: Instant) -> Waiting {
        let Some(Ok(c)) = w.submit(TAB, m, json!({"n": 1}), at) else {
            panic!("the call was not kept");
        };
        c
    }

    /// A look the viewer took at `at`.
    fn taken_look(w: &WebCalls, at: Instant) -> Waiting {
        let c = submit(w, Method::BrowserLook, at);
        assert_eq!(w.take(TAB, VIEWER, at).unwrap().len(), 1);
        c
    }

    fn part(w: &WebCalls, id: &str, part: u64, parts: u64, text: &str, at: Instant) -> bool {
        w.answer(TAB, VIEWER, id, part, parts, text.into(), at)
            .expect("the viewer still has the tab")
    }

    fn over(c: &Waiting) -> Answer {
        c.answer.try_recv().expect("the call is over")
    }

    fn why(c: &Waiting) -> String {
        let e = over(c).expect_err("no answer came");
        assert_eq!(e.code, code::UNAVAILABLE);
        e.message
    }

    fn look_text() -> String {
        json!({"result": {"elements": ["a"], "image": {"mime": "image/png", "width": 2}}})
            .to_string()
    }

    /// Every call is handed out in order and once, with the time it has left, and only to the connection that said it
    /// takes them.
    #[test]
    fn calls_are_handed_out_in_order_and_each_once() {
        let (w, t0) = bound();
        assert!(w.news(TAB, t0).is_none(), "nothing waits: nothing is said");
        let a = submit(&w, Method::BrowserOpen, t0);
        let b = submit(&w, Method::PanelState, t0 + secs(1));
        assert_eq!(w.news(TAB, t0 + secs(1)), Some(json!({"waiting": 2})));
        assert_eq!(
            w.take(TAB, 8, t0).err().map(|e| e.code).as_deref(),
            Some(code::BUSY)
        );
        let got = w.take(TAB, VIEWER, t0 + secs(2)).unwrap();
        assert_eq!(
            got.iter()
                .map(|t| (t.id.as_str(), t.method, t.left_ms))
                .collect::<Vec<_>>(),
            [
                (a.id.as_str(), "browser.open", 53_000),
                (b.id.as_str(), "panel.state", 9_000)
            ]
        );
        assert_eq!(got[0].params, json!({"n": 1}));
        assert!(w.take(TAB, VIEWER, t0 + secs(2)).unwrap().is_empty());
        assert!(w.news(TAB, t0 + secs(2)).is_none());
        assert_ne!(a.id, b.id);
        assert!(a.id.len() <= flare_ctl::remote::WEB_ID_MAX);
    }

    /// A call nobody takes within 8 s did nothing and says so, and is never handed out after that. A taken one, whose
    /// answer was lost on the way too, ends at its method's time with other words.
    #[test]
    fn a_call_ends_at_its_pick_up_time_or_at_its_methods_time() {
        let (w, t0) = bound();
        let c = submit(&w, Method::BrowserClick, t0);
        w.settle(TAB, t0 + secs(7));
        assert!(c.answer.try_recv().is_err(), "it still waits");
        assert!(w.take(TAB, VIEWER, t0 + secs(8)).unwrap().is_empty());
        assert!(why(&c).ends_with("nothing was done"));

        let c = submit(&w, Method::BrowserClick, t0);
        w.take(TAB, VIEWER, t0 + secs(7)).unwrap();
        w.settle(TAB, t0 + secs(54));
        assert!(c.answer.try_recv().is_err(), "it still runs");
        w.settle(TAB, t0 + secs(55));
        assert!(why(&c).ends_with("may have happened, look again"));

        for m in [Method::PanelState, Method::PanelClose] {
            let c = submit(&w, m, t0);
            w.take(TAB, VIEWER, t0).unwrap();
            w.settle(TAB, t0 + secs(9));
            assert!(c.answer.try_recv().is_err());
            w.settle(TAB, t0 + secs(10));
            assert!(why(&c).contains("did not answer in time"));
        }
        // Each ends inside the channel's own time, so the words are these.
        for m in [Method::BrowserWait, Method::PanelState, Method::PanelClose] {
            assert!(m.timeout() > WEB_MARGIN && m.timeout() - WEB_MARGIN > WEB_PICKUP);
        }
    }

    #[test]
    fn at_most_four_calls_of_a_tab_wait_taken_or_not() {
        let (w, t0) = bound();
        let mut kept: Vec<Waiting> = (0..3)
            .map(|_| submit(&w, Method::BrowserLook, t0))
            .collect();
        w.take(TAB, VIEWER, t0).unwrap();
        kept.push(submit(&w, Method::BrowserLook, t0));
        let fifth = |at| w.submit(TAB, Method::BrowserLook, json!({}), at);
        assert!(fifth(t0).is_some_and(|r| r.is_err_and(|e| e.code == code::BUSY)));
        assert!(!part(&w, &kept[0].id, 0, 1, r#"{"result": {}}"#, t0));
        assert!(fifth(t0).is_some_and(|r| r.is_ok()), "one ended");
    }

    #[test]
    fn a_picture_is_put_together_from_its_parts_in_any_order_and_twice_is_once() {
        let (w, t0) = bound();
        let c = taken_look(&w, t0);
        assert!(part(&w, &c.id, 2, 3, "Zg==", t0));
        assert!(part(&w, &c.id, 0, 3, &look_text(), t0));
        assert!(part(&w, &c.id, 2, 3, "AAAA", t0), "a part it has");
        assert!(part(&w, &c.id, 0, 3, "not json", t0), "a part it has");
        assert!(c.answer.try_recv().is_err());
        assert!(!part(&w, &c.id, 1, 3, "Zm9v", t0));
        assert_eq!(
            over(&c).unwrap(),
            json!({"elements": ["a"], "image": {"mime": "image/png", "width": 2, "data": "Zm9vZg=="}})
        );
        assert!(!part(&w, &c.id, 1, 3, "Zm9v", t0), "the call is over");
    }

    /// A picture that is not whole in time costs the picture, not the list: `image` goes, since the agent's tool reads
    /// it before `image_error`.
    #[test]
    fn a_late_picture_leaves_the_rest_of_the_answer() {
        let (w, t0) = bound();
        let late = taken_look(&w, t0);
        part(&w, &late.id, 0, 3, &look_text(), t0);
        part(&w, &late.id, 1, 3, "Zm9v", t0);
        w.settle(TAB, t0 + secs(55));
        assert_eq!(
            over(&late).unwrap(),
            json!({"elements": ["a"], "image_error": "the picture did not arrive in time"})
        );
        let lost = taken_look(&w, t0);
        part(&w, &lost.id, 0, 3, &look_text(), t0);
        w.gone(VIEWER);
        assert_eq!(over(&lost).unwrap()["image_error"], PICTURE_BROKEN);
    }

    /// An answer that breaks a limit ends its call at once, and never with an error to the viewer: that would read as
    /// the loss of the tab.
    #[test]
    fn an_answer_with_a_wrong_part_or_size_is_dropped() {
        let (w, t0) = bound();
        let big = "A".repeat(WEB_PART + 1);
        // It fits as it came, but not as it is written to the agent.
        let grows = format!(
            r#"{{"result": {{"n": [{}1]}}}}"#,
            "9e15,".repeat(WEB_FIRST_MAX / 8)
        );
        assert!(grows.len() < WEB_FIRST_MAX);
        let huge = json!({"result": {"t": "A".repeat(WEB_FIRST_MAX)}}).to_string();
        for (n, of, text) in [
            (0, 0, look_text()),
            (3, 3, "Zm9v".into()),
            (0, WEB_PARTS_MAX + 1, look_text()),
            (0, u64::MAX, look_text()),
            (0, 1, huge),
            (0, 1, grows),
            // Too long as it came, though not as it is written.
            (
                0,
                1,
                format!(r#"{{"result": {{}}{}}}"#, " ".repeat(WEB_FIRST_MAX)),
            ),
            (0, 1, "[]".into()),
            (0, 1, r#"{"result": 3}"#.into()),
            (0, 1, r#"{"error": {"code": 3}}"#.into()),
            (0, 2, r#"{"result": {"no": "picture"}}"#.into()),
            (1, 2, big.clone()),
            (1, 2, String::new()),
            (1, 2, "Zm9v\n".into()),
        ] {
            let c = taken_look(&w, t0);
            assert!(!part(&w, &c.id, n, of, &text, t0), "{n} of {of}");
            assert_eq!(why(&c), UNREADABLE, "{n} of {of}");
        }
        // The number of parts is what the first one said, and a broken picture leaves the list.
        for (n, of, text) in [(1, 4, "Zm9v"), (1, 3, big.as_str())] {
            let c = taken_look(&w, t0);
            assert!(part(&w, &c.id, 0, 3, &look_text(), t0));
            assert!(!part(&w, &c.id, n, of, text, t0));
            assert_eq!(over(&c).unwrap()["image_error"], PICTURE_BROKEN);
        }
        // An id nobody was given, and one of a call that was not handed out.
        let c = submit(&w, Method::BrowserLook, t0);
        assert!(!part(&w, "nope", 0, 1, r#"{"result": {}}"#, t0));
        assert!(!part(&w, &c.id, 0, 1, r#"{"result": {}}"#, t0));
        assert!(c.answer.try_recv().is_err(), "it still waits");
    }

    /// Nothing asked about the call since its time was up: each way in looks at the time itself.
    #[test]
    fn a_call_whose_time_is_up_is_over_for_every_method() {
        let (w, t0) = bound();
        let c = taken_look(&w, t0);
        assert!(!part(&w, &c.id, 0, 1, r#"{"result": {}}"#, t0 + secs(55)));
        assert_eq!(why(&c), LATE);

        let old: Vec<Waiting> = (0..WEB_CALLS_MAX)
            .map(|_| submit(&w, Method::BrowserLook, t0))
            .collect();
        assert!(w.news(TAB, t0 + secs(8)).is_none(), "nothing waits now");
        assert!(old.iter().all(|c| why(c) == NOT_TAKEN));

        let old: Vec<Waiting> = (0..WEB_CALLS_MAX)
            .map(|_| submit(&w, Method::BrowserLook, t0))
            .collect();
        submit(&w, Method::BrowserLook, t0 + secs(8));
        assert!(
            old.iter().all(|c| why(c) == NOT_TAKEN),
            "their places are free"
        );
    }

    /// The largest answer that is taken still fits the agent's line: one that did not would close its connection.
    #[test]
    fn the_largest_answer_fits_the_agents_line() {
        const { assert!(WEB_FIRST_MAX + WEB_ANSWER_MAX + 1024 < flare_ctl::proto::MAX_LINE) };
    }

    #[test]
    fn all_parts_together_have_a_limit() {
        let (w, t0) = bound();
        let c = taken_look(&w, t0);
        let full = "A".repeat(WEB_PART);
        assert!(part(&w, &c.id, 0, WEB_PARTS_MAX, &look_text(), t0));
        for n in 1..WEB_PARTS_MAX - 1 {
            assert!(part(&w, &c.id, n, WEB_PARTS_MAX, &full, t0), "{n}");
        }
        assert!(!part(
            &w,
            &c.id,
            WEB_PARTS_MAX - 1,
            WEB_PARTS_MAX,
            &full,
            t0
        ));
        assert_eq!(over(&c).unwrap()["image_error"], PICTURE_BROKEN);
    }

    /// The viewer's own error is the agent's, but for a code that would close the agent's connection or is no code.
    #[test]
    fn the_viewers_error_reaches_the_agent_and_never_closes_it() {
        let (w, t0) = bound();
        for (said, want) in [
            ("interrupted", "interrupted"),
            ("covered", "covered"),
            ("too_large", code::UNAVAILABLE),
            ("unauthorized", code::UNAVAILABLE),
            ("Odd word", code::UNAVAILABLE),
            ("", code::UNAVAILABLE),
        ] {
            let c = taken_look(&w, t0);
            let text = json!({"error": {"code": said, "message": "m".repeat(9000)}}).to_string();
            assert!(!part(&w, &c.id, 0, 1, &text, t0));
            let e = over(&c).unwrap_err();
            assert_eq!((e.code.as_str(), e.message.len()), (want, MESSAGE_MAX));
        }
    }

    /// An agent that went: a call nobody took is just gone. A taken one is said at every poll, since a poll's answer can
    /// be lost and two viewers may poll, until the viewer answers it or its time is over.
    #[test]
    fn a_cancelled_call_is_said_until_the_viewer_answers_it_or_its_time_is_over() {
        let (w, t0) = bound();
        let c = submit(&w, Method::BrowserWait, t0);
        w.cancel(TAB, &c.id);
        assert!(w.news(TAB, t0).is_none());
        assert!(w.take(TAB, VIEWER, t0).unwrap().is_empty());

        let a = taken_look(&w, t0);
        let b = taken_look(&w, t0 + secs(1));
        w.cancel(TAB, &a.id);
        w.cancel(TAB, &b.id);
        let want = json!({"waiting": 0, "cancel": [a.id, b.id]});
        assert_eq!(w.news(TAB, t0), Some(want.clone()));
        assert_eq!(w.news(TAB, t0), Some(want), "said again");
        assert!(!part(&w, &a.id, 0, 1, r#"{"result": {}}"#, t0));
        assert_eq!(
            w.news(TAB, t0),
            Some(json!({"waiting": 0, "cancel": [b.id]}))
        );
        assert!(w.news(TAB, t0 + secs(56)).is_none());
        for _ in 0..DROPPED_MAX + 3 {
            let c = taken_look(&w, t0);
            w.cancel(TAB, &c.id);
        }
        let v = w.news(TAB, t0).unwrap();
        assert_eq!(v["cancel"].as_array().map(Vec::len), Some(DROPPED_MAX));
    }

    /// Two viewers: the last one to say it is ready has the tab. The other's calls end with the truth about each, and it
    /// is told that another has the tab, which is not what a lost hold says.
    #[test]
    fn the_last_viewer_to_say_ready_has_the_calls() {
        let (w, t0) = bound();
        let taken = taken_look(&w, t0);
        let waiting = submit(&w, Method::BrowserClick, t0);
        w.bind(TAB, VIEWER);
        assert!(
            taken.answer.try_recv().is_err(),
            "the same one said it again"
        );
        w.bind(TAB, 8);
        assert_eq!(why(&taken), LOST_TAKEN);
        assert_eq!(why(&waiting), LOST_WAITING);
        let code_of = |r: Result<bool, CtlError>| r.err().map(|e| e.code);
        assert_eq!(
            code_of(w.answer(TAB, VIEWER, &taken.id, 0, 1, String::new(), t0)).as_deref(),
            Some(code::BUSY)
        );
        w.unbind(TAB, VIEWER);
        w.gone(VIEWER);
        assert!(w.is_ready(TAB), "the other one's leaving takes nothing");
        w.unbind(TAB, 8);
        assert!(!w.is_ready(TAB));
        assert!(w.submit(TAB, Method::BrowserLook, json!({}), t0).is_none());
        assert_eq!(
            code_of(w.answer(TAB, 8, "x", 0, 1, String::new(), t0)).as_deref(),
            Some(code::NO_TAB)
        );
    }
}
