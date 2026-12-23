//! macOS: a short helper run (agy, the accounts' checks, git and gh for the git marks) in a process group of its own,
//! so a timeout ends everything it started, not only the program itself (the Windows runs use a job object for the
//! same, rule 1911); with `low`, at nice 10, the match for Windows' below-normal priority (rule 1912).

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use crate::{Signal, signal_group};

/// The nice value of a `low` run: below normal, never idle (a check still has to answer within its timeout).
pub const LOW_NICE: libc::c_int = 10;

/// Makes the program `cmd` starts lead a new process group (its pid is the group's id), and with `low` run at
/// [`LOW_NICE`]. Everything it starts inherits both. Call before `spawn`; it owns the command's `process_group`, and
/// with `low` adds a `pre_exec`.
pub fn own_group(cmd: &mut Command, low: bool) {
    cmd.process_group(0);
    if low {
        // SAFETY: setpriority is async-signal-safe and the only call between fork and exec; a failure (a parent
        // already nicer than 10) leaves the priority as it was and the run goes on.
        unsafe {
            cmd.pre_exec(|| {
                libc::setpriority(libc::PRIO_PROCESS, 0, LOW_NICE);
                Ok(())
            });
        }
    }
}

/// Ends a child started with [`own_group`] and every process in its group (`killpg`, then the child itself), and
/// reaps it. A program it left in another group or session is not reached.
pub fn kill_group(child: &mut Child) {
    signal_group(child.id(), Signal::Kill);
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{alive, wait_for_exit};
    use std::process::Stdio;
    use std::time::Duration;

    fn nice_of(low: bool) -> String {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "/bin/ps -o nice= -p $$"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        own_group(&mut cmd, low);
        let out = cmd.output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn a_low_run_is_niced_and_a_normal_one_is_not() {
        assert_eq!(nice_of(true), LOW_NICE.to_string());
        // A normal run keeps the test's own nice (CI runners run at -10, not 0).
        // SAFETY: getpriority reads this process's nice value and touches no memory.
        let own = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert_eq!(nice_of(false), own.to_string());
    }

    #[test]
    fn killing_the_group_ends_what_the_program_started() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(format!(
                "/bin/sleep 30 & echo $! > '{}'; wait",
                pid_file.display()
            ))
            .stdin(Stdio::null());
        own_group(&mut cmd, true);
        let mut child = cmd.spawn().unwrap();
        let mut grandchild = None;
        for _ in 0..200 {
            if let Some(p) = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
            {
                grandchild = Some(p);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let grandchild = grandchild.expect("the sleep started");
        assert!(alive(grandchild));
        kill_group(&mut child);
        assert!(wait_for_exit(grandchild, Duration::from_secs(5)));
        assert!(!alive(grandchild));
    }
}
