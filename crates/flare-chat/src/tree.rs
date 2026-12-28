//! A tool's process and all that it starts (rule 1053): nothing of it outlives Flare, a crash included, and
//! [`Tree::wait`] returns only when all of it is gone. An npm program is a script that starts Node: the script's own end
//! says nothing about the one that writes to the session.

use std::io;
use std::process::{Child, Command};
use std::time::Duration;

/// Between two looks at a tree that was told to end.
const LOOK: Duration = Duration::from_millis(10);

#[cfg(windows)]
pub(crate) struct Tree(flare_proc::job::Guard);

#[cfg(windows)]
impl Tree {
    /// Starts it with no window. Not for a window's thread.
    pub fn start(cmd: &mut Command) -> io::Result<(Child, Tree)> {
        let (child, guard) = flare_proc::job::start_held(cmd)?;
        Ok((child, Tree(guard)))
    }

    /// Ends all of it, without a wait.
    pub fn kill(&self) {
        self.0.end();
    }

    /// Waits for the program's own end, ends what it left running, and waits until that is gone.
    pub fn wait(&self, mut child: Child) {
        let _ = child.wait(); // sync-ok: the run's own thread, or a caller that killed it
        self.kill();
        while !self.0.empty() {
            // Again each time: one that was just being started may have missed the first.
            self.kill();
            std::thread::sleep(LOOK); // sync-ok: as above, and what is waited for was ended
        }
    }
}

/// A session and a group of its own with a guard (`flare_proc::guard`), ended in the order of rule 1055.
#[cfg(target_os = "macos")]
pub(crate) struct Tree {
    leader: u32,
    id: Option<flare_proc::guard::GuardId>,
    state: std::sync::Mutex<Held>,
}

#[cfg(target_os = "macos")]
struct Held {
    guard: Option<flare_proc::guard::Guard>,
    /// It may be reaped from here on: its pid is no longer ours to signal.
    ended: bool,
}

#[cfg(target_os = "macos")]
impl Tree {
    pub fn start(cmd: &mut Command) -> io::Result<(Child, Tree)> {
        let pending = flare_proc::guard::guard_command(cmd)?;
        let child = cmd.spawn()?;
        let guard = pending.started();
        let tree = Tree {
            leader: child.id(),
            id: guard.id(),
            state: std::sync::Mutex::new(Held {
                guard: Some(guard),
                ended: false,
            }),
        };
        Ok((child, tree))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Held> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn kill(&self) {
        let mut s = self.state();
        if let Some(mut g) = s.guard.take() {
            g.release();
        }
        if !s.ended {
            flare_proc::signal(self.leader, flare_proc::Signal::Kill);
        }
    }

    pub fn wait(&self, mut child: Child) {
        let unreaped = flare_proc::guard::wait_ended_unreaped(self.leader);
        self.state().ended = true;
        if !unreaped {
            let _ = child.wait(); // sync-ok: the run's own thread, or a caller that killed it
        }
        self.kill();
        if let Some(id) = self.id {
            // It ends the tree and then itself. Killed by the tool, it is gone, and the pass below does it.
            while !id.wait_gone(LOOK) {}
        }
        flare_proc::guard::end_session(self.leader);
        if unreaped {
            let _ = child.wait(); // sync-ok: it has ended already
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) struct Tree;

#[cfg(not(any(windows, target_os = "macos")))]
impl Tree {
    pub fn start(_: &mut Command) -> io::Result<(Child, Tree)> {
        let _ = LOOK;
        Err(io::Error::other("a chat is not built on this platform yet"))
    }

    pub fn kill(&self) {}

    pub fn wait(&self, _: Child) {}
}
