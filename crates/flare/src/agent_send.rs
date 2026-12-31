//! What goes to the agent of a tab, by Flare itself or for the person (docs/surfaces/chat-page.md). A terminal gets it
//! typed, a chat gets it as what it means. The one function is `AppCtl::send_to_agent` (`appctl/send_glue.rs`): nothing
//! else in this crate types for a feature, and the test here fails when something starts to.
//!
//! A chat tab has a plain shell behind it. It never gets a byte: besides this module's branch, its `TermHandle` takes no
//! typing at all (`TermHandle::hold_typing`), which also covers the keys, the mouse and the wheel of the terminal.

use flare_term::handle::{PluginInput, SessionKey};

use crate::plugin_answer::AnswerReq;

/// Why a chat does not take something: the short line the note over the tab shows.
pub const CHAT_CANNOT: &str = "This chat cannot take that yet";

/// What a chat is asked to do. It holds the person's words, so it has no `Debug`: nothing of it can reach the log.
// The chat's own code reads the fields.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy)]
pub enum ChatSend<'a> {
    /// Words for the message box, after what is there. The person sends them.
    Draft(&'a str),
    /// A message, sent now or after the turn.
    Message(&'a str),
    /// Files for the message box, as full paths of this machine.
    Files(&'a [String]),
    Compact,
    /// End the session. `now`: stop the turn at work first; else after it.
    End {
        now: bool,
    },
    Start,
    /// A plugin's answer to the question `id`, whose words had this `digest` when the plugin read them.
    Answer {
        id: &'a str,
        digest: &'a str,
        answer: &'a AnswerReq,
    },
}

/// The chat as the window sees it. UI thread only, called while the window's controller is borrowed: it queues and
/// returns, and never calls the controller back from inside.
pub trait ChatPort {
    /// Hands `what` to the chat of `tab`. An error is the plain reason the person reads; nothing was taken then.
    ///
    /// The terminal's checks of its screen do not run for a chat, so these are the port's:
    /// - an `Answer` counts only for the question that is open now, with this id, digest and kind, and only once. It can
    ///   allow a command, so anything else is refused;
    /// - a `Message` never answers an open question.
    fn send(&self, tab: &str, what: ChatSend<'_>) -> Result<(), &'static str>;

    /// [`ChatSend::Files`] is of use at all: asked before the person picks some.
    fn takes_files(&self) -> bool {
        true
    }
}

/// What a terminal gets typed.
pub enum Typed<'a> {
    /// The session runners' fixed words.
    Session(SessionKey<'a>),
    Plugin(PluginInput<'a>),
    /// A paste that waits at the prompt.
    Unsent(&'a str),
    Paste(&'a str),
    Text(&'a str),
    /// Files as quoted paths; `remote`: copied to the tab's machine first.
    Files {
        paths: Vec<String>,
        remote: bool,
    },
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    /// The methods that put bytes into a shell: `TermHandle`'s, and the one of `TermUi` that ends in one.
    const WRITES: [&str; 13] = [
        "send_key(",
        "send_text(",
        "paste(",
        "paste_unsent(",
        "plugin_input(",
        "session_key(",
        "remote_input(",
        "write_report(",
        "write_reply(",
        "cd(",
        "wheel(",
        "wheel_lines(",
        "send_files(",
    ];
    /// The other ways: a drop's own function, and the session manager itself.
    const OTHER_WRITES: [&str; 3] = ["type_dropped(", "manager().write", "mgr.write"];

    /// Every line outside the tests that has such a call, by file, and why it may: a feature that types goes through
    /// `AppCtl::send_to_agent` instead. The keys, the mouse and the paste of the terminal in front stay direct, and a
    /// chat tab's handle takes none of them.
    const ALLOWED: [(&str, usize); 9] = [
        // The shared function.
        ("appctl/send_glue.rs", 6),
        // A viewer's typing on a session this machine hosts for it: a hidden session is never a chat.
        ("appctl/remote_glue.rs", 1),
        // Not a shell: the dictation host's own `paste` (two calls of it, one of a link), which ends in the function.
        ("dictation_ctl.rs", 4),
        // The step a drop, Attach and the function's `Files` end in.
        ("drop_flow.rs", 2),
        // The end-to-end wheel, through the window's own path.
        ("e2e_glue.rs", 1),
        // The screenshot tool's own shell.
        ("headless.rs", 1),
        // The theme report a program asked for.
        ("look_ctl.rs", 2),
        // The terminal in front: click arrows, prompt keys, the clipboard, mouse reports, a drop's batch.
        ("term_ui.rs", 11),
        // The window's keys, input method and wheel.
        ("window.rs", 6),
    ];

    /// The lines of `src` outside its test modules, comments left out. A test module starts and ends at column 0, also in
    /// the middle of a file, or is a file of its own.
    fn code(src: &str) -> Vec<&str> {
        let mut out = Vec::new();
        let mut lines = src.lines().peekable();
        while let Some(l) = lines.next() {
            let module = |n: &&str| {
                (n.starts_with("mod ") || n.starts_with("pub(crate) mod ")) && n.ends_with('{')
            };
            if l == "#[cfg(test)]" && lines.peek().is_some_and(module) {
                for t in lines.by_ref() {
                    if t == "}" {
                        break;
                    }
                }
            } else if !l.trim_start().starts_with("//") {
                out.push(l);
            }
        }
        out
    }

    fn sources(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if p.is_dir() {
                if !["appctl/tests", "ui_tests"].contains(&name.as_str()) {
                    sources(&p, root, out);
                }
            } else if name.ends_with(".rs")
                && !name.ends_with("_tests.rs")
                && name != "agent_send.rs"
            {
                let text = std::fs::read_to_string(&p).unwrap(); // sync-ok: test code only, never the app
                out.push((name, text.replace("\r\n", "\n")));
            }
        }
    }

    fn is_write(line: &str) -> bool {
        // `RcKey::session_key()` only names a key.
        let line = line.replace(".session_key()", "");
        OTHER_WRITES.iter().any(|w| line.contains(w))
            || WRITES
                .iter()
                .any(|w| line.contains(&format!(".{w}")) || line.contains(&format!("::{w}")))
    }

    fn writes(text: &str) -> Vec<String> {
        // Where the session manager is at hand, under whatever name, each `write` counts; `write(true)` opens a file.
        let manager = text.contains("SessionManager") || text.contains("manager()");
        let raw = |l: &str| manager && l.contains(".write(") && !l.contains(".write(true)");
        code(text)
            .into_iter()
            .filter(|l| is_write(l) || raw(l))
            .map(|l| l.trim().to_string())
            .collect()
    }

    /// A new direct write into a tab fails here: send it with `AppCtl::send_to_agent`, which knows what a chat gets.
    #[test]
    fn nothing_types_into_a_tab_outside_the_shared_function() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &root, &mut files);
        assert!(files.len() > 100, "the sources were found");
        let allowed: BTreeMap<&str, usize> = ALLOWED.into_iter().collect();
        for (name, text) in &files {
            let found = writes(text);
            assert_eq!(
                found.len(),
                allowed.get(name.as_str()).copied().unwrap_or(0),
                "{name}: {found:#?}"
            );
        }
    }

    /// The check above sees a write in a feature's file.
    #[test]
    fn a_new_direct_write_is_seen() {
        let new = "fn f(h: &TermHandle) {\n    h.send_text(\"x\");\n}\n// h.send_text(\n#[cfg(test)]\nmod tests {\n    h.paste(\"x\");\n}\n";
        assert_eq!(writes(new), ["h.send_text(\"x\");"]);
        assert_eq!(writes("    if h.session_key(SessionKey::Enter) {").len(), 1);
        assert_eq!(writes("    TermHandle::paste(&h, text);").len(), 1);
        assert_eq!(writes("    mgr.write(&id, b\"x\");").len(), 1);
        let named = "let shells = self.deps.host.manager();\nshells.write(&id, b\"x\");";
        assert_eq!(writes(named).len(), 1, "under another name");
        assert!(writes("    let k = key.session_key();").is_empty());
    }
}
