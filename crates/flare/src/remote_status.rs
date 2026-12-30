//! The viewer's side of a remote tab's status (remote sessions PR 4, rule 294).
//!
//! A remote tab's processes and screen are the host's: the viewer's poll is blind to them and its screen is not read
//! for a question (rule 289). So the host says what its own marks say, as words: `remote.status` answers every host
//! tab with one state word (`working`, `question`, `done`, `failed`, `idle`), the agent, its Claude session and the
//! words of its question, and its folder ([`host_folder`], rule 1279). The tab's link polls it every second or two
//! ([`StatusPoll`]) and hands a change to the window (and, while the window's question mark is out of step with the
//! host's word, the same status too, rule 1814), which gives it to the hub (`AgentHub::on_remote_status`) and
//! takes the folder as the tab's own.
//!
//! What the hub makes of it ([`mark_of`]): a question and work are shown as the host says them; a finished turn or
//! a failure is never copied. When the host stops working, the viewer raises its own Finished or Failed mark only if
//! it showed the tab working and nobody here was looking, and its own looking clears it (rule 61). So a status read
//! again after a reconnect never raises a mark a second time.

use std::time::{Duration, Instant};

use flare_agent::indicator::RemoteMark;
use flare_ctl::remote::TabState;
use flare_term::remote_pty::HostStatus;
use serde_json::Value;

/// Pure: the mark a host status gives the viewer's hub; None for a word this end does not know (a newer host's word is
/// no news, rule 40).
pub fn mark_of(status: &HostStatus) -> Option<RemoteMark> {
    Some(match TabState::parse(&status.state)? {
        TabState::Working => RemoteMark::Working,
        TabState::Question => RemoteMark::Question,
        TabState::Done => RemoteMark::Finished,
        TabState::Failed => RemoteMark::Failed {
            kind: status.failed.clone(),
        },
        TabState::Idle => RemoteMark::Idle,
    })
}

/// Pure: the status of host tab `tab` in a `remote.status` answer. None when the answer does not name it (the tab
/// closed on the host; the output poll hears `no_tab`).
pub fn status_of(answer: &Value, tab: &str) -> Option<HostStatus> {
    let t = answer["tabs"]
        .as_array()?
        .iter()
        .find(|t| t["tab"].as_str() == Some(tab))?;
    let word = |k: &str| t[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
    Some(HostStatus {
        state: word("state")?,
        agent: word("kind"),
        session: word("session").filter(|s| flare_agent::signal::is_session_id(s)),
        question: word("question_text"),
        permission: word("permission_text")
            .map(|p| p.chars().take(flare_ctl::remote::QUESTION_MAX).collect()),
        failed: word("failed"),
        // Remote sessions PR 7: the host's own window sizes the tab (someone typed there last). A host that does not
        // say it (an older Flare) is read as the viewer sizing it: the terminal stays.
        host_sized: word("sized").as_deref() == Some("host"),
        folder: word("folder").filter(|f| host_folder(f)),
        context: context_of(&t["context"]),
        compact: t.get("context").is_some(),
        asks: crate::pending_question::from_host(&t["asks"]),
    })
}

/// Pure (rule 1581): a host's `context` as a whole percent, 0 to 100; None for null or anything that is no number.
fn context_of(v: &Value) -> Option<u8> {
    v.as_f64()
        .filter(|f| f.is_finite())
        .map(|f| f.round().clamp(0.0, 100.0) as u8)
}

/// The longest folder a host's status may name, in characters; a longer one is no folder.
pub const FOLDER_MAX: usize = 1024;

/// Pure (rule 1279): whether the folder a host's status names may be a remote tab's folder. It is the host's path, so
/// it is judged by no platform's rules here (a Linux host's `/home/max` is fine on a Mac viewer), and it is refused
/// whole, never rewritten (a changed path names nothing on the host): no control or invisible character, no UNC or
/// device form that would reach a server, and at most [`FOLDER_MAX`] characters.
pub fn host_folder(f: &str) -> bool {
    !f.trim().is_empty()
        && f.chars().count() <= FOLDER_MAX
        && !f
            .chars()
            .any(|c| c.is_control() || flare_ctl::text::invisible(c))
        && !flare_shells::cwd::has_control(f)
        && !flare_shells::cwd::is_unc(f)
}

/// One remote tab's `remote.status` polls on its link worker: when the next is due, and the last status handed on.
pub struct StatusPoll {
    every: Duration,
    next: Option<Instant>,
    last: Option<HostStatus>,
    /// The host has no `remote.status` (an older Flare, `unknown_method`): not asked again on this link. Any other
    /// refusal leaves the polls on (rule 298).
    off: bool,
}

impl StatusPoll {
    pub fn new(every: Duration) -> Self {
        Self {
            every,
            next: None,
            last: None,
            off: false,
        }
    }

    /// The tab attached (again): ask at once, and the first answer is news even if it says what the last one did.
    pub fn attached(&mut self) {
        self.next = None;
        self.last = None;
        self.off = false;
    }

    /// Whether a poll is due at `now`; when it is, the next one is `every` later.
    pub fn due(&mut self, now: Instant) -> bool {
        if self.off || self.next.is_some_and(|n| now < n) {
            return false;
        }
        self.next = Some(now + self.every);
        true
    }

    /// The host has no `remote.status`.
    pub fn off(&mut self) {
        self.off = true;
    }

    /// The tab's status in `answer` when it differs from the last one handed on.
    pub fn news(&mut self, answer: &Value, tab: &str) -> Option<HostStatus> {
        let s = status_of(answer, tab)?;
        if self.last.as_ref() == Some(&s) {
            return None;
        }
        self.last = Some(s.clone());
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SID: &str = "11111111-1111-4111-8111-111111111111";

    fn st(state: &str) -> HostStatus {
        HostStatus {
            state: state.into(),
            ..HostStatus::default()
        }
    }

    /// Rule 294: question and work are shown as the host says; done and failed are an end, never a copied mark.
    #[test]
    fn each_host_state_word_maps_to_one_mark_and_an_unknown_word_to_none() {
        assert_eq!(mark_of(&st("working")), Some(RemoteMark::Working));
        assert_eq!(mark_of(&st("question")), Some(RemoteMark::Question));
        assert_eq!(mark_of(&st("done")), Some(RemoteMark::Finished));
        let mut f = st("failed");
        f.failed = Some("rate_limit".into());
        assert_eq!(
            mark_of(&f),
            Some(RemoteMark::Failed {
                kind: Some("rate_limit".into())
            })
        );
        assert_eq!(mark_of(&st("idle")), Some(RemoteMark::Idle));
        assert_eq!(mark_of(&st("blocked")), None);
    }

    #[test]
    fn a_status_answer_is_read_for_the_one_host_tab_and_only_as_words() {
        let answer = json!({"seq": 4, "tabs": [
            {"tab": "t1", "state": "idle"},
            {"tab": "t2", "state": "question", "kind": "claude", "session": SID,
             "question_text": "Overwrite it?", "folder": "/Users/max/p", "title": "p"},
            {"tab": "t3", "state": "working", "session": "../../etc/passwd"},
        ]});
        assert_eq!(
            status_of(&answer, "t2"),
            Some(HostStatus {
                state: "question".into(),
                agent: Some("claude".into()),
                session: Some(SID.into()),
                question: Some("Overwrite it?".into()),
                permission: None,
                failed: None,
                host_sized: false,
                folder: Some("/Users/max/p".into()),
                context: None,
                compact: false,
                asks: None,
            })
        );
        assert_eq!(
            status_of(&answer, "t3").unwrap().session,
            None,
            "a session that is not a UUID is dropped"
        );
        assert_eq!(status_of(&answer, "t9"), None);
        // Remote sessions PR 7: who sizes the tab, read as the host only when it says so.
        let sized = json!({"tabs": [{"tab": "a", "state": "idle", "sized": "host"},
                                     {"tab": "b", "state": "idle", "sized": "viewer"},
                                     {"tab": "c", "state": "idle", "sized": "elsewhere"}]});
        assert!(status_of(&sized, "a").unwrap().host_sized);
        assert!(!status_of(&sized, "b").unwrap().host_sized);
        assert!(!status_of(&sized, "c").unwrap().host_sized);
        assert_eq!(status_of(&json!({"tabs": [{"tab": "t1"}]}), "t1"), None);
        assert_eq!(status_of(&json!({}), "t1"), None);
    }

    /// Issue #393: the permission prompt's line comes under a key of its own, cut to the length a host may send; an older
    /// host sends none, and its answer reads as before.
    #[test]
    fn a_status_answer_carries_the_permission_line_apart_from_the_question() {
        let of = |line: Value| {
            let tab = json!({"tab": "a", "state": "question", "permission_text": line});
            status_of(&json!({ "tabs": [tab] }), "a").unwrap()
        };
        let s = of(json!("Do you want to proceed?"));
        assert_eq!(s.permission.as_deref(), Some("Do you want to proceed?"));
        assert_eq!(s.question, None);
        let long = of(json!("x".repeat(5000))).permission.unwrap();
        assert_eq!(long.len(), flare_ctl::remote::QUESTION_MAX);
        for none in [Value::Null, json!(""), json!(7)] {
            assert_eq!(of(none).permission, None);
        }
        let old = json!({"tabs": [{"tab": "a", "state": "question"}]});
        assert_eq!(status_of(&old, "a").unwrap(), st("question"));
    }

    /// Rule 1581: a host that says `context` (a number, or null while it knows none) answers `remote.compact`; its
    /// percent is clamped and rounded. An older host says no `context` and gets no Compact row.
    #[test]
    fn a_status_answer_says_the_context_and_whether_the_host_compacts() {
        let of = |c: Option<Value>| {
            let mut tab = json!({"tab": "a", "state": "idle", "kind": "claude"});
            if let Some(c) = c {
                tab["context"] = c;
            }
            let s = status_of(&json!({ "tabs": [tab] }), "a").unwrap();
            (s.compact, s.context)
        };
        assert_eq!(of(Some(json!(62.4))), (true, Some(62)));
        assert_eq!(of(Some(json!(130))), (true, Some(100)));
        assert_eq!(of(Some(Value::Null)), (true, None));
        assert_eq!(of(Some(json!("62"))), (true, None));
        assert_eq!(of(None), (false, None), "an older host");
        // A changed context is news for the poll.
        let mut poll = StatusPoll::new(Duration::from_secs(1));
        let answer = |c: Value| json!({"tabs": [{"tab": "a", "state": "idle", "context": c}]});
        assert!(poll.news(&answer(json!(10)), "a").is_some());
        assert!(poll.news(&answer(json!(10)), "a").is_none());
        assert!(poll.news(&answer(json!(11)), "a").is_some());
    }

    /// Rule 1279: the host's folder is read as it is, and a folder that is not a safe path is no folder.
    #[test]
    fn a_status_answer_gives_the_hosts_folder_only_when_it_is_a_safe_path() {
        let folder = |f: Value| {
            status_of(
                &json!({"tabs": [{"tab": "a", "state": "idle", "folder": f}]}),
                "a",
            )
            .unwrap()
            .folder
        };
        assert_eq!(
            folder(json!(r"C:\Users\Admin")),
            Some(r"C:\Users\Admin".into())
        );
        assert_eq!(
            folder(json!("/home/max/p  q")),
            Some("/home/max/p  q".into()),
            "kept as it is"
        );
        assert_eq!(folder(json!("")), None);
        assert_eq!(folder(json!("  ")), None);
        assert_eq!(folder(json!(7)), None);
        assert_eq!(
            folder(json!("C:\\a\u{1b}]0;x\u{7}")),
            None,
            "a control character"
        );
        assert_eq!(folder(json!("/a\nb")), None);
        assert_eq!(folder(json!("/a\u{85}b")), None, "a C1 control");
        assert_eq!(folder(json!("/a\u{202e}b")), None, "an invisible override");
        assert_eq!(folder(json!(r"\\evil\share")), None, "a UNC path");
        assert_eq!(folder(json!("//evil/share")), None);
        assert_eq!(folder(json!(format!("/{}", "a".repeat(FOLDER_MAX)))), None);
        assert_eq!(
            status_of(&json!({"tabs": [{"tab": "a", "state": "idle"}]}), "a")
                .unwrap()
                .folder,
            None,
            "an older host names none"
        );
    }

    #[test]
    fn the_poll_is_due_every_period_and_hands_on_only_a_change() {
        let t0 = Instant::now();
        let mut p = StatusPoll::new(Duration::from_millis(1500));
        assert!(p.due(t0), "the first poll is at once");
        assert!(!p.due(t0 + Duration::from_millis(1000)));
        assert!(p.due(t0 + Duration::from_millis(1500)));
        let a = json!({"tabs": [{"tab": "h1", "state": "working"}]});
        assert!(p.news(&a, "h1").is_some());
        assert!(
            p.news(&a, "h1").is_none(),
            "the same status twice is no news"
        );
        let b = json!({"tabs": [{"tab": "h1", "state": "done"}]});
        assert_eq!(p.news(&b, "h1").map(|s| s.state), Some("done".into()));
        // A reconnect asks at once, and its first answer is news again.
        p.attached();
        assert!(p.due(t0 + Duration::from_millis(1600)));
        assert!(p.news(&b, "h1").is_some());
        // An older host has no remote.status: not asked again until the next attach.
        p.off();
        assert!(!p.due(t0 + Duration::from_secs(60)));
        p.attached();
        assert!(p.due(t0 + Duration::from_secs(60)));
    }
}
