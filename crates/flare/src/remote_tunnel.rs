//! The Preview chip of a remote tab (rule 1213): a local server address a remote tab prints (`http://localhost:5173`)
//! is the host's, so a click opens an ssh tunnel to the host first and the side panel shows the page through it.
//!
//! The tunnel is `ssh -N -o BatchMode=yes -o ExitOnForwardFailure=yes -o ControlMaster=no -o ControlPath=none
//! -L 127.0.0.1:<local>:localhost:<port> -- <host>` (no ControlMaster, rule 1215: a shared master would take the
//! forward and this ssh would end at once), built by [`tunnel_argv`] from the same machine entry the link uses: every
//! part an argv item of its own, never a shell string, no prompt, nothing run on the host. The local port is a free one on this machine's loopback only.
//! One tunnel per remote tab and host port, reused while the chip stands; it closes when the tab closes or the chip
//! goes (the window drops its [`Tunnel`]). A tunnel that does not come up in [`TUNNEL_WAIT`] is closed and said in one
//! line, never waited on by the UI thread (rule 34): the window opens it on a worker.
//!
//! Under `--e2e` no ssh is ever run: [`open_loopback`] stands in, a forwarder on this machine's loopback to the same
//! port, so a scenario's own server shows through the same code path.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::machines::{Machine, argv_word};

/// How long a tunnel may take to come up (ssh's login included) before it is closed and said. Longer than ssh's own
/// connect limit with time for the login, so a host that does not answer is said in ssh's words first.
pub const TUNNEL_WAIT: Duration = Duration::from_secs(30);
const _: () = assert!(TUNNEL_WAIT.as_secs() > crate::remote_link::CONNECT_TIMEOUT_S as u64);

/// An open tunnel: the local port it listens on, and whether it still carries. Dropping it closes it (off the UI
/// thread).
pub struct Tunnel {
    pub local_port: u16,
    closer: Option<Box<dyn FnOnce() + Send>>,
    alive: Box<dyn Fn() -> bool + Send>,
}

impl Tunnel {
    /// A tunnel that carries for as long as it is held (the loopback stand-in, the tests).
    pub fn new(local_port: u16, closer: Box<dyn FnOnce() + Send>) -> Self {
        Self::with_alive(local_port, closer, Box::new(|| true))
    }

    /// A tunnel that can end on its own (ssh exits when the link to the host dies): `alive` says whether it still
    /// carries. It must answer at once: the UI thread asks it.
    pub fn with_alive(
        local_port: u16,
        closer: Box<dyn FnOnce() + Send>,
        alive: Box<dyn Fn() -> bool + Send>,
    ) -> Self {
        Self {
            local_port,
            closer: Some(closer),
            alive,
        }
    }

    /// Whether the tunnel still carries (rule 1214): a tunnel whose ssh ended is dropped and opened again.
    pub fn alive(&self) -> bool {
        (self.alive)()
    }
}

impl std::fmt::Debug for Tunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tunnel({})", self.local_port)
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        if let Some(c) = self.closer.take() {
            c();
        }
    }
}

/// What a tunnel is opened to: the machine of the remote tab and the port its server prints on the host.
#[derive(Clone, Debug)]
pub struct TunnelAsk {
    pub machine: Machine,
    pub host_port: u16,
}

/// Opens a tunnel. BLOCKING: a worker's call. Production: [`open_ssh`]; `--e2e`: [`open_loopback`]; the tests a fake.
pub type TunnelOpener = Arc<dyn Fn(&TunnelAsk) -> Result<Tunnel, String> + Send + Sync>;

/// Pure: ssh's argv for the tunnel (rule 1213): the link's own words for the machine (`argv_word` host and user, `--`
/// before the host), no command, no prompt, the forward on this machine's loopback only, and ssh ends when the
/// forward cannot be made. None for a machine or a port that cannot be one.
pub fn tunnel_argv(ssh: &str, m: &Machine, local_port: u16, host_port: u16) -> Option<Vec<String>> {
    if host_port == 0 {
        return None;
    }
    let forward = format!("127.0.0.1:{local_port}:localhost:{host_port}");
    forward_argv(ssh, m, local_port, "-L", forward)
}

/// Pure: ssh's argv for a SOCKS door to the machine (`host_tunnels`): the tunnel's own words with `-D` for `-L`, so ssh
/// answers on this machine's loopback only and connects from the host to whatever it is asked for.
pub fn door_argv(ssh: &str, m: &Machine, local_port: u16) -> Option<Vec<String>> {
    forward_argv(ssh, m, local_port, "-D", format!("127.0.0.1:{local_port}"))
}

fn forward_argv(
    ssh: &str,
    m: &Machine,
    local_port: u16,
    kind: &str,
    forward: String,
) -> Option<Vec<String>> {
    if !argv_word(&m.ssh) || local_port == 0 {
        return None;
    }
    // The machine's own options (rule 1249): the connect timeout, the keepalive (a tunnel whose network changed ends,
    // so rule 1214 opens it again), Flare's key and known-hosts file, the port.
    let opts = crate::remote_link::machine_opts(m)?;
    let mut argv = vec![
        ssh.to_string(),
        "-N".into(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "ExitOnForwardFailure=yes".into(),
        // Rule 1215: never handed to a ControlMaster of the viewer's ssh config, whose master would take the forward
        // and let this ssh exit at once (the tunnel would read as ended and be opened again on every click).
        "-o".into(),
        "ControlMaster=no".into(),
        "-o".into(),
        "ControlPath=none".into(),
        kind.into(),
        forward,
    ];
    argv.extend(opts);
    argv.extend(crate::remote_link::machine_dest(m));
    Some(argv)
}

/// Pure: the address the side panel opens for a chip's address once its tunnel listens on `local_port`: the same
/// scheme, path and query on this machine's loopback. None for anything that is no http or https address.
pub fn tunnel_url(chip_url: &str, local_port: u16) -> Option<String> {
    let (scheme, rest) = chip_url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    if rest[..cut].is_empty() || local_port == 0 {
        return None;
    }
    let tail = &rest[cut..];
    let tail = if tail.is_empty() || !tail.starts_with('/') {
        format!("/{tail}")
    } else {
        tail.to_string()
    };
    Some(format!(
        "{}://127.0.0.1:{local_port}{tail}",
        scheme.to_ascii_lowercase()
    ))
}

/// A free port on this machine's loopback, as the system hands one out.
pub fn free_port() -> std::io::Result<u16> {
    let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    Ok(l.local_addr()?.port())
}

/// Whether something listens on this machine's loopback at `port`.
fn listens(port: u16) -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(200),
    )
    .is_ok()
}

/// BLOCKING (it reads the TCP table): whether the forward on `port` is up and is ssh's own: something listens there and
/// every listener is `pid` or a process below it (a wrapper's ssh). Another program that took the port between
/// [`free_port`] and ssh's own bind never counts, so the page never shows its answers.
fn forward_ready(port: u16, pid: u32) -> bool {
    use flare_win::tcp_owner::{listener_pids, listening_in_tree, only_owner};
    // ssh itself is asked for first, in the forward's own family (127.0.0.1): the usual case, with no process list read.
    listens(port) && (only_owner(&listener_pids(port), pid) || listening_in_tree(port, pid))
}

/// BLOCKING (it starts ssh and waits for the forward): the real tunnel. A worker's call.
pub fn open_ssh(ask: &TunnelAsk, wait: Duration) -> Result<Tunnel, String> {
    // Flare's key made private again before ssh reads it (rule 1277).
    crate::remote_link::keep_key_private(&ask.machine);
    start_ssh(&ask.machine.name, wait, |ssh, local| {
        tunnel_argv(ssh, &ask.machine, local, ask.host_port)
    })
}

/// BLOCKING, as [`open_ssh`]: ssh as a SOCKS door to `machine` ([`door_argv`]). A worker's call.
pub fn open_door(machine: &Machine, wait: Duration) -> Result<Tunnel, String> {
    crate::remote_link::keep_key_private(machine);
    start_ssh(&machine.name, wait, |ssh, local| {
        door_argv(ssh, machine, local)
    })
}

/// BLOCKING: starts the ssh whose argv `argv_of` builds (from ssh's path and the loopback port it must listen on) and
/// waits until it listens there.
fn start_ssh(
    name: &str,
    wait: Duration,
    argv_of: impl FnOnce(&str, u16) -> Option<Vec<String>>,
) -> Result<Tunnel, String> {
    let local = free_port().map_err(|e| format!("no free port here for the tunnel: {e}"))?;
    let argv = argv_of(&crate::remote_link::ssh_exe(), local)
        .ok_or_else(|| format!("cannot build the ssh command for {name}"))?;
    let (exe, args) = argv.split_first().expect("an argv has its program");
    let mut cmd = std::process::Command::new(exe); // sync-ok: a worker starts the tunnel, never the UI thread
    // ssh's stderr is kept (rule 1250): a tunnel that did not open says why in plain words.
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    // No console window, ever. In a job that ends it with Flare: a quit while it logs in does not wait for this thread.
    #[cfg(windows)]
    let started = flare_proc::job::start_held(&mut cmd)
        .map(|(child, job)| (child, Box::new(job) as Box<dyn Send>));
    #[cfg(not(windows))]
    let started = cmd
        .spawn()
        .map(|child| (child, Box::new(()) as Box<dyn Send>));
    let (mut child, held) =
        started.map_err(|e| format!("could not start ssh for the tunnel to {name}: {e}"))?;
    let tail = child
        .stderr
        .take()
        .map(crate::ssh_problem::StderrTail::read);
    let end = Instant::now() + wait;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let said = tail
                .as_ref()
                .map(|t| t.text(Duration::from_millis(500)))
                .unwrap_or_default();
            return Err(match crate::ssh_problem::sort(&said) {
                Some(p) => format!("the tunnel to {name} did not open: {}", p.line()),
                None => format!("the tunnel to {name} did not open (ssh ended: {status})"),
            });
        }
        if forward_ready(local, child.id()) {
            break;
        }
        if Instant::now() >= end {
            let _ = child.kill();
            let _ = child.wait(); // sync-ok: a worker, after a kill: the child is gone at once
            return Err(format!(
                "the tunnel to {name} did not open in {} s",
                wait.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100)); // sync-ok: a worker waits for the tunnel, capped by `wait`
    }
    // The child is shared: the closer kills it, and `alive` asks it (without waiting) whether ssh is still running.
    let child = Arc::new(std::sync::Mutex::new(child));
    let asked = Arc::clone(&child);
    Ok(Tunnel::with_alive(
        local,
        Box::new(move || {
            // The kill is at once (so a quit leaves no ssh behind); only the wait for its end is on a thread.
            if let Ok(mut c) = child.lock() {
                let _ = c.kill();
            }
            // Held until here: letting go ends whatever ssh started too.
            drop(held);
            let _ = std::thread::Builder::new()
                .name("flare-tunnel-close".into())
                .spawn(move || {
                    if let Ok(mut c) = child.lock() {
                        let _ = c.wait(); // sync-ok: a thread of its own, after a kill
                    }
                });
        }),
        Box::new(move || child_running(&asked)),
    ))
}

/// Whether a tunnel's ssh is still running: `try_wait` never blocks. A lock held elsewhere (the closer's kill) or an
/// error counts as running, so a tunnel is never dropped on a guess.
fn child_running(child: &std::sync::Mutex<std::process::Child>) -> bool {
    match child.try_lock() {
        Ok(mut c) => !matches!(c.try_wait(), Ok(Some(_))),
        Err(_) => true,
    }
}

/// Copies one way until either end closes.
fn pump(mut from: TcpStream, mut to: TcpStream) {
    let mut buf = [0u8; 16 * 1024];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 || to.write_all(&buf[..n]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}

/// BLOCKING (it binds a port): the `--e2e` stand-in for ssh (rule 1213): a forwarder on this machine's loopback from a
/// free port to `host_port` on the same loopback. Never a real ssh, never another machine.
pub fn open_loopback(ask: &TunnelAsk) -> Result<Tunnel, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| format!("no free port here for the tunnel: {e}"))?;
    let local = listener
        .local_addr()
        .map_err(|e| format!("no free port here for the tunnel: {e}"))?
        .port();
    let to = ask.host_port;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("flare-tunnel-loopback".into())
        .spawn(move || {
            for conn in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(client) = conn else { continue };
                let Ok(server) = TcpStream::connect((Ipv4Addr::LOCALHOST, to)) else {
                    continue;
                };
                if let (Ok(c2), Ok(s2)) = (client.try_clone(), server.try_clone()) {
                    std::thread::spawn(move || pump(client, server));
                    std::thread::spawn(move || pump(s2, c2));
                }
            }
        })
        .map_err(|e| format!("could not start the tunnel: {e}"))?;
    Ok(Tunnel::new(
        local,
        Box::new(move || {
            stop.store(true, Ordering::SeqCst);
            // Wakes the accept so the forwarder sees the stop and ends.
            let _ = TcpStream::connect_timeout(
                &SocketAddr::from((Ipv4Addr::LOCALHOST, local)),
                Duration::from_millis(200),
            );
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac(user: Option<&str>) -> Machine {
        Machine {
            id: "mac".into(),
            name: "Mac Mini".into(),
            kind: Some(flare_tabs::tabs::Os::Mac),
            ssh: "mini".into(),
            user: user.map(str::to_string),
            flare: "flare".into(),
            ..Default::default()
        }
    }

    /// Rules 1213 and 1215: the tunnel's argv is the link's machine entry, every part an item of its own: no command, no
    /// prompt, no ControlMaster connection of the viewer's ssh config, the forward on the loopback only, `--` before the
    /// host; a host or a user that could be an option is refused.
    #[test]
    fn the_tunnel_argv_is_the_links_machine_and_never_a_shell_string() {
        assert_eq!(
            tunnel_argv("ssh.exe", &mac(Some("max")), 50123, 5173).unwrap(),
            [
                "ssh.exe",
                "-N",
                "-o",
                "BatchMode=yes",
                "-o",
                "ExitOnForwardFailure=yes",
                "-o",
                "ControlMaster=no",
                "-o",
                "ControlPath=none",
                "-L",
                "127.0.0.1:50123:localhost:5173",
                "-o",
                "ConnectTimeout=15",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-l",
                "max",
                "--",
                "mini"
            ]
        );
        // Rule 1249: a paired machine's tunnel uses its address, port, Flare's key and known-hosts file.
        let paired = Machine {
            host: Some("192.0.2.139".into()),
            port: Some(2222),
            key: Some(r"C:\Users\John Doe\flare\id_flare_ed25519".into()),
            known_hosts: Some("/Users/max/flare/known_hosts".into()),
            ..mac(Some("max"))
        };
        let argv = tunnel_argv("ssh", &paired, 1, 2).unwrap();
        assert_eq!(
            argv[argv.len() - 20..],
            [
                "-o",
                "ConnectTimeout=15",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "IdentitiesOnly=yes",
                "-i",
                r"C:\Users\John Doe\flare\id_flare_ed25519",
                "-o",
                "UserKnownHostsFile=/Users/max/flare/known_hosts",
                "-o",
                "StrictHostKeyChecking=yes",
                "-p",
                "2222",
                "-l",
                "max",
                "--",
                "192.0.2.139"
            ]
        );
        let argv = tunnel_argv("ssh", &mac(None), 1, 2).unwrap();
        assert!(!argv.contains(&"-l".to_string()));
        assert_eq!(argv.last().map(String::as_str), Some("mini"));
        let mut bad = mac(None);
        bad.ssh = "-oProxyCommand=calc".into();
        assert_eq!(tunnel_argv("ssh", &bad, 1, 2), None);
        assert_eq!(tunnel_argv("ssh", &mac(Some("-oX")), 1, 2), None);
        assert_eq!(tunnel_argv("ssh", &mac(Some("Jo O'Neil")), 1, 2), None);
        // A Windows user with a space is one argv item (rule 1258).
        let argv = tunnel_argv("ssh", &mac(Some("Ada Smith")), 1, 2).unwrap();
        let l = argv.iter().position(|a| a == "-l").unwrap();
        assert_eq!(argv[l + 1], "Ada Smith");
        assert_eq!(tunnel_argv("ssh", &mac(None), 0, 2), None);
        assert_eq!(tunnel_argv("ssh", &mac(None), 1, 0), None);
    }

    /// The SOCKS door is the tunnel with one word changed: every option that keeps ssh from asking, from a shared
    /// master and from any address but the loopback is the same.
    #[test]
    fn the_socks_doors_argv_is_the_tunnels_with_another_forward() {
        let m = mac(Some("max"));
        let mut want = tunnel_argv("ssh.exe", &m, 50123, 5173).unwrap();
        let at = want.iter().position(|a| a == "-L").unwrap();
        want[at] = "-D".into();
        want[at + 1] = "127.0.0.1:50123".into();
        assert_eq!(door_argv("ssh.exe", &m, 50123).unwrap(), want);
        let mut bad = mac(None);
        bad.ssh = "-oProxyCommand=calc".into();
        assert_eq!(door_argv("ssh", &bad, 1), None);
        assert_eq!(door_argv("ssh", &mac(Some("-oX")), 1), None);
        assert_eq!(door_argv("ssh", &mac(None), 0), None);
        // Flare's key is made private before this ssh too (rule 1277).
        let text = include_str!("remote_tunnel.rs");
        let open = &text[text.find("pub fn open_door(").unwrap()..];
        assert!(open.find("keep_key_private(machine)").unwrap() < open.find("door_argv(").unwrap());
    }

    /// Rule 1213: the panel opens the chip's address on this machine's loopback at the tunnel's port, path and query
    /// kept; anything that is no web address maps to nothing.
    #[test]
    fn a_chips_address_maps_to_the_tunnels_port_on_the_loopback() {
        assert_eq!(
            tunnel_url("http://localhost:5173/", 50123).as_deref(),
            Some("http://127.0.0.1:50123/")
        );
        assert_eq!(
            tunnel_url("http://localhost:5173", 50123).as_deref(),
            Some("http://127.0.0.1:50123/")
        );
        assert_eq!(
            tunnel_url("HTTPS://127.0.0.1:8443/app?x=1#top", 7).as_deref(),
            Some("https://127.0.0.1:7/app?x=1#top")
        );
        assert_eq!(
            tunnel_url("http://[::1]:3000?q", 9).as_deref(),
            Some("http://127.0.0.1:9/?q")
        );
        for bad in [
            "file:///C:/x",
            "localhost:5173",
            "http:///x",
            "javascript://x",
        ] {
            assert_eq!(tunnel_url(bad, 9), None, "{bad}");
        }
        assert_eq!(tunnel_url("http://localhost:1/", 0), None);
    }

    /// Starts `cmd` with no window and no stdio.
    fn quiet(mut cmd: std::process::Command) -> std::process::Child {
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.spawn().unwrap()
    }

    /// A program that does nothing for `secs` seconds.
    fn long(secs: &str) -> std::process::Command {
        if cfg!(windows) {
            let mut c = std::process::Command::new("ping");
            c.args(["-n", secs, "127.0.0.1"]);
            c
        } else {
            let mut c = std::process::Command::new("sleep");
            c.arg(secs);
            c
        }
    }

    /// Rule 1213: the tunnel is up only when its own ssh holds the port: a listener of another program on it is not the
    /// forward.
    #[test]
    fn another_programs_listener_is_not_the_tunnels_forward() {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let mut ssh = quiet(long("30"));
        let foreign = forward_ready(port, ssh.id());
        let own = forward_ready(port, std::process::id());
        ssh.kill().unwrap();
        ssh.wait().unwrap();
        assert!(!foreign, "the listener is this program's, not the child's");
        assert!(own, "the listener's own program counts");
    }

    /// Rule 1214: an ssh tunnel's `alive` is whether its child still runs: true while it runs, false once it ended.
    #[test]
    fn a_tunnels_child_counts_as_running_only_until_it_ends() {
        let running = std::sync::Mutex::new(quiet(long("30")));
        assert!(child_running(&running));
        running.lock().unwrap().kill().unwrap();
        let ended = std::sync::Mutex::new(quiet(long("1")));
        let end = Instant::now() + Duration::from_secs(10);
        while child_running(&ended) {
            assert!(Instant::now() < end, "the child never ended");
            std::thread::sleep(Duration::from_millis(50));
        }
        let end = Instant::now() + Duration::from_secs(10);
        while child_running(&running) {
            assert!(Instant::now() < end, "the killed child still runs");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// This test program as a stand-in for ssh ([`a_stand_in_for_ssh`]), which does what `role` says.
    fn stand_in(role: &str) -> Vec<String> {
        let exe = std::env::current_exe().unwrap();
        let name = "remote_tunnel::tests::a_stand_in_for_ssh";
        [&exe.to_string_lossy(), name, "--exact", "--ignored", role]
            .map(String::from)
            .to_vec()
    }

    /// No test of its own: a port listens there, `silent` is an ssh that still logs in, and `flare` is a Flare that starts
    /// such a one and ends, in the middle of it, when its input does.
    #[test]
    #[ignore = "the program that other tests start"]
    fn a_stand_in_for_ssh() {
        let last = std::env::args_os().next_back().unwrap_or_default();
        let role = last.to_string_lossy();
        let _door = match role.as_ref() {
            "silent" => None,
            "flare" => {
                std::thread::spawn(|| {
                    start_ssh("Studio", TUNNEL_WAIT, |_, _| Some(stand_in("silent")))
                });
                let _ = std::io::stdin().read(&mut [0]);
                std::process::exit(0);
            }
            port => {
                let Ok(port) = port.parse::<u16>() else {
                    return;
                };
                Some(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap())
            }
        };
        std::thread::sleep(Duration::from_secs(60));
    }

    fn within_10s(mut done: impl FnMut() -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// Rule 2223: the ssh lives as long as its tunnel is held, and no longer.
    #[test]
    fn a_tunnels_ssh_runs_until_the_tunnel_is_dropped() {
        let t = start_ssh("Studio", TUNNEL_WAIT, |_, port| {
            Some(stand_in(&port.to_string()))
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let port = t.local_port;
        assert!(t.alive() && listens(port));
        drop(t);
        assert!(within_10s(|| !listens(port)));
    }

    /// Rule 2223: nothing kills an ssh that still logs in when Flare's process ends, so Windows has to.
    #[cfg(windows)]
    #[test]
    fn a_quit_while_ssh_logs_in_leaves_no_ssh_behind() {
        use std::os::windows::process::CommandExt;
        let argv = stand_in("flare");
        let mut flare = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .creation_flags(flare_proc::job::NO_WINDOW)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut ssh = None;
        assert!(
            within_10s(|| {
                let all =
                    flare_win::procs::snapshot_processes(&[flare.id()], &|c| c.contains("silent"));
                ssh = (all.into_iter().flatten()).find(|p| !p.cmd.is_empty());
                ssh.is_some()
            }),
            "it started"
        );
        let pid = ssh.unwrap().pid;
        // Past its start: it runs, and nobody has an answer from it.
        std::thread::sleep(Duration::from_millis(300));
        assert!(flare_proc::job::pid_alive(pid));
        drop(flare.stdin.take());
        flare.wait().unwrap();
        assert!(within_10s(|| !flare_proc::job::pid_alive(pid)));
    }

    /// Rule 1213's e2e stand-in: the loopback tunnel carries a request to the server's port and back, and once dropped
    /// it takes no new connection.
    #[test]
    fn the_loopback_tunnel_carries_a_request_and_closes_when_dropped() {
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = server.accept() {
                let mut buf = [0u8; 5];
                let _ = s.read_exact(&mut buf);
                let _ = s.write_all(b"pong:");
                let _ = s.write_all(&buf);
            }
        });
        let t = open_loopback(&TunnelAsk {
            machine: mac(None),
            host_port: port,
        })
        .unwrap();
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, t.local_port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.write_all(b"hello").unwrap();
        let mut got = [0u8; 10];
        c.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"pong:hello");
        let local = t.local_port;
        drop(t);
        let end = Instant::now() + Duration::from_secs(5);
        while listens(local) {
            assert!(Instant::now() < end, "the tunnel still listens");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
