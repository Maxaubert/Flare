//! The file drop flow of the terminal: dropped paths are typed, quoted for the shell that runs,
//! never followed by Enter, and only over a live shell (regression rule 143, rule 135).
#![allow(dead_code)] // wired by TermUi (Task 23); remove this line then

use std::path::Path;

use flare_shells::paste::{PathShell, path_shell_of, quote_paths, sanitize_paste};
use flare_term::handle::TermHandle;

/// Quiet time after the last dropped file before the batch is typed.
pub const DROP_QUIET_MS: u64 = 40;

/// The path as the text that is typed; None (said in the log, without the path) when it is not valid text: never lossy.
pub fn path_text(path: &Path) -> Option<String> {
    let text = path.to_str();
    if text.is_none() {
        log::warn!("a dropped path is not valid text; skipped");
    }
    text.map(str::to_string)
}

/// Collects the files of one drop (winit sends one event per file) into one batch, for the tab they were dropped on.
#[derive(Debug, Default)]
pub struct DropBatcher {
    tab: String,
    paths: Vec<String>,
    last_ms: u64,
}

impl DropBatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// winit delivers one DroppedFile per file; one that is not valid text is skipped ([`path_text`]).
    /// A file for another tab than the batch's starts a new one: the older files are let go.
    pub fn push(&mut self, tab: &str, path: &Path, now_ms: u64) {
        let Some(text) = path_text(path) else {
            return;
        };
        if self.tab != tab {
            self.paths.clear();
            self.tab = tab.to_string();
        }
        self.paths.push(text);
        self.last_ms = now_ms;
    }

    /// The batch's tab and its files, once `DROP_QUIET_MS` passed since the last push; None before, or when empty.
    pub fn take_ready(&mut self, now_ms: u64) -> Option<(String, Vec<String>)> {
        if self.paths.is_empty() || now_ms.saturating_sub(self.last_ms) < DROP_QUIET_MS {
            return None;
        }
        Some((self.tab.clone(), std::mem::take(&mut self.paths)))
    }

    pub fn is_pending(&self) -> bool {
        !self.paths.is_empty()
    }
}

/// `quote_paths(paths, Some(shell))`, then `None` unless `sanitize_paste(&t) == t` (the control filter); None
/// when empty or refused. No trailing space, no newline, no Enter.
pub fn drop_text(paths: &[String], shell: PathShell) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let text = quote_paths(paths, Some(shell))?;
    (sanitize_paste(&text) == text).then_some(text)
}

/// Types the text with `TermHandle::send_text` (raw, like Prism Terminal's `termInput`: a drop is not a paste).
/// The shell is `path_shell_of(handle.shell_id())`, read HERE; `handle.shell_id() == None` types nothing and
/// returns false.
pub fn type_dropped(handle: &TermHandle, paths: &[String]) -> bool {
    let Some(id) = handle.shell_id() else {
        return false;
    };
    let Some(text) = drop_text(paths, path_shell_of(Some(&id))) else {
        return false;
    };
    handle.send_text(&text);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_shells::list::ShellDef;
    use flare_term::fake::{FakeShells, FakeSpawner, FakeState};
    use flare_term::handle::StartOptions;
    use flare_term::session::{SessionManager, SessionOptions};
    use std::ffi::OsString;
    #[cfg(windows)]
    use std::os::windows::ffi::OsStringExt;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn p(s: &str) -> String {
        s.to_string()
    }

    /// What `take_ready` gives for these files dropped on tab `a`.
    fn batch(paths: &[&str]) -> Option<(String, Vec<String>)> {
        Some((p("a"), paths.iter().map(|s| p(s)).collect()))
    }

    #[test]
    fn a_file_for_another_tab_starts_a_new_batch() {
        let mut b = DropBatcher::new();
        b.push("b", Path::new("one.txt"), 0);
        b.push("a", Path::new("two.txt"), 10);
        assert_eq!(b.take_ready(60), batch(&["two.txt"]));
    }

    #[test]
    fn a_burst_is_one_batch() {
        let mut b = DropBatcher::new();
        b.push("a", Path::new(r"C:\a.txt"), 0);
        b.push("a", Path::new(r"C:\b.txt"), 1);
        b.push("a", Path::new(r"C:\c.txt"), 2);
        assert_eq!(b.take_ready(30), None);
        assert_eq!(
            b.take_ready(42),
            batch(&[r"C:\a.txt", r"C:\b.txt", r"C:\c.txt"])
        );
        assert_eq!(b.take_ready(100), None);
        assert!(!b.is_pending());
    }

    #[test]
    fn a_later_file_extends_the_wait() {
        let mut b = DropBatcher::new();
        b.push("a", Path::new(r"C:\a.txt"), 0);
        b.push("a", Path::new(r"C:\b.txt"), 30);
        assert_eq!(b.take_ready(50), None);
        assert_eq!(b.take_ready(70), batch(&[r"C:\a.txt", r"C:\b.txt"]));
    }

    #[test]
    fn two_bursts_are_two_batches() {
        let mut b = DropBatcher::new();
        b.push("a", Path::new(r"C:\a.txt"), 0);
        assert_eq!(b.take_ready(40), batch(&[r"C:\a.txt"]));
        b.push("a", Path::new(r"C:\b.txt"), 100);
        assert_eq!(b.take_ready(140), batch(&[r"C:\b.txt"]));
    }

    #[test]
    fn a_path_that_is_not_utf8_is_skipped() {
        #[cfg(windows)]
        let bad = OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xD800]);
        #[cfg(not(windows))]
        let bad = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'/', 0xff])
        };
        let mut b = DropBatcher::new();
        b.push("a", Path::new(&bad), 0);
        b.push("a", Path::new(r"C:\ok.txt"), 1);
        assert_eq!(b.take_ready(100), batch(&[r"C:\ok.txt"]));
    }

    #[cfg(windows)]
    #[test]
    fn a_path_that_is_not_text_is_left_out() {
        let bad = OsString::from_wide(&[0x43, 0x3a, 0x5c, 0xD800]);
        assert_eq!(path_text(Path::new(&bad)), None);
        assert_eq!(
            path_text(Path::new(r"C:\My Dir\å.txt")).as_deref(),
            Some(r"C:\My Dir\å.txt")
        );
    }

    #[test]
    fn a_path_with_spaces_is_quoted_for_powershell() {
        assert_eq!(
            drop_text(&[p(r"C:\My Dir\a b.txt")], PathShell::PowerShell).as_deref(),
            Some(r"'C:\My Dir\a b.txt'")
        );
    }

    #[test]
    fn a_dollar_expression_stays_inert() {
        assert_eq!(
            drop_text(
                &[p(r"C:\d\report$(Start-Process calc).pdf")],
                PathShell::PowerShell
            )
            .as_deref(),
            Some(r"'C:\d\report$(Start-Process calc).pdf'")
        );
    }

    #[test]
    fn quotes_inside_are_doubled_including_curly_ones() {
        assert_eq!(
            drop_text(&[p(r"C:\Max's")], PathShell::PowerShell).as_deref(),
            Some(r"'C:\Max''s'")
        );
        assert_eq!(
            drop_text(&[p("C:\\Max\u{2019}s")], PathShell::PowerShell).as_deref(),
            Some("'C:\\Max\u{2019}\u{2019}s'")
        );
    }

    #[test]
    fn cmd_quotes_with_double_quotes_and_refuses_percent_bang_and_quote() {
        assert_eq!(
            drop_text(&[p(r"C:\a b")], PathShell::Cmd).as_deref(),
            Some(r#""C:\a b""#)
        );
        assert_eq!(drop_text(&[p(r"C:\100%")], PathShell::Cmd), None);
        assert_eq!(drop_text(&[p(r"C:\a!b")], PathShell::Cmd), None);
        assert_eq!(drop_text(&[p("C:\\a\"b")], PathShell::Cmd), None);
    }

    #[test]
    fn bash_uses_single_quotes_with_the_escape() {
        assert_eq!(
            drop_text(&[p("/mnt/c/it's")], PathShell::Bash).as_deref(),
            Some(r"'/mnt/c/it'\''s'")
        );
    }

    #[test]
    fn a_control_character_in_a_name_types_nothing() {
        for shell in [PathShell::PowerShell, PathShell::Cmd, PathShell::Bash] {
            for bad in [
                "C:\\a\u{1b}b",
                "C:\\a\u{7}b",
                "C:\\a\u{7f}b",
                "C:\\a\u{9b}b",
            ] {
                assert_eq!(drop_text(&[p(bad)], shell), None, "{bad:?} {shell:?}");
            }
        }
    }

    #[test]
    fn several_files_are_joined_by_one_space_and_never_end_in_enter() {
        let t = drop_text(&[p(r"C:\a"), p(r"C:\b")], PathShell::PowerShell).unwrap();
        assert_eq!(t, r"'C:\a' 'C:\b'");
        assert!(!t.contains('\r') && !t.contains('\n'));
        assert!(!t.ends_with(' '));
    }

    #[test]
    fn an_empty_drop_is_none() {
        assert_eq!(drop_text(&[], PathShell::PowerShell), None);
    }

    /// macOS: a Finder drop is POSIX paths, quoted for the tab's shell (zsh and bash alike, fish
    /// its own way), joined by one space, never followed by Enter.
    #[cfg(not(windows))]
    #[test]
    fn a_mac_drop_is_quoted_for_zsh_bash_and_fish() {
        use flare_shells::paste::path_shell_of;
        let files = [p("/Users/me/My Files/it's.txt"), p("/tmp/$HOME `x`")];
        for id in ["zsh", "bash"] {
            assert_eq!(
                drop_text(&files, path_shell_of(Some(id))).as_deref(),
                Some(r"'/Users/me/My Files/it'\''s.txt' '/tmp/$HOME `x`'"),
                "{id}"
            );
        }
        assert_eq!(
            drop_text(&files, path_shell_of(Some("fish"))).as_deref(),
            Some(r"'/Users/me/My Files/it\'s.txt' '/tmp/$HOME `x`'")
        );
        assert_eq!(
            drop_text(&[p("/tmp/a\u{1b}b")], path_shell_of(Some("zsh"))),
            None
        );
    }

    fn wait_for_shell(handle: &TermHandle) {
        let t = Instant::now();
        while handle.shell_id().is_none() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The fake pty's bytes from `from` on, once `want` bytes arrived (the session's writer thread
    /// writes asynchronously) or five seconds passed.
    fn bytes_after(fake: &FakeState, from: usize, want: usize) -> Vec<u8> {
        let t = Instant::now();
        loop {
            let w = fake.written();
            if w.len() >= from + want || t.elapsed() > Duration::from_secs(5) {
                return w[from.min(w.len())..].to_vec();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn handle_with(
        defs: Vec<ShellDef>,
    ) -> (Arc<SessionManager>, Arc<TermHandle>, Arc<FakeSpawner>) {
        let sp = FakeSpawner::new();
        let mgr = SessionManager::new(
            sp.clone(),
            FakeShells::with(defs),
            SessionOptions::default(),
        );
        let handle = TermHandle::new("d1", Arc::clone(&mgr), 80, 24);
        (mgr, handle, sp)
    }

    fn shell_def(id: &str, name: &str, exe: &str) -> ShellDef {
        ShellDef {
            id: id.to_string(),
            name: name.to_string(),
            exe: exe.to_string(),
            args: Vec::new(),
        }
    }

    #[test]
    fn type_dropped_writes_the_exact_text_and_marks_typing() {
        let (_mgr, handle, sp) = handle_with(vec![shell_def("pwsh", "PowerShell 7", "pwsh.exe")]);
        handle.start(StartOptions {
            root: "C:\\x".to_string(),
            shell_id: Some("pwsh".to_string()),
            ..StartOptions::default()
        });
        wait_for_shell(&handle);
        let fake = Arc::clone(&sp.made()[0]);
        let before = fake.written().len();
        assert!(type_dropped(&handle, &[p(r"C:\a b.txt")]));
        let text = b"'C:\\a b.txt'";
        let written = bytes_after(&fake, before, text.len());
        assert_eq!(written, text);
        assert!(!written.contains(&0x0d));
        assert!(!written.contains(&0x0a));
        assert!(handle.last_typed().is_some());
    }

    #[test]
    fn type_dropped_quotes_for_the_shell_that_runs() {
        let (_mgr, handle, sp) = handle_with(vec![shell_def("cmd", "Command Prompt", "cmd.exe")]);
        handle.start(StartOptions {
            root: "C:\\x".to_string(),
            shell_id: None,
            ..StartOptions::default()
        });
        wait_for_shell(&handle);
        assert_eq!(handle.shell_id().as_deref(), Some("cmd"));
        let fake = Arc::clone(&sp.made()[0]);
        let before = fake.written().len();
        assert!(type_dropped(&handle, &[p(r"C:\a b.txt")]));
        let text = br#""C:\a b.txt""#;
        assert_eq!(bytes_after(&fake, before, text.len()), text);
    }

    #[test]
    fn type_dropped_before_the_shell_started_types_nothing() {
        let (_mgr, handle, sp) = handle_with(vec![shell_def("pwsh", "PowerShell 7", "pwsh.exe")]);
        assert!(!type_dropped(&handle, &[p(r"C:\a.txt")]));
        assert!(sp.made().is_empty());
        assert!(handle.last_typed().is_none());
    }
}
