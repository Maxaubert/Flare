//! One ssh and two proxies for each linked computer, for the browsers its remote tabs use (`flare_surfaces::hostproxy`):
//! one for the computer's own pages, where `localhost` is the computer's, and one for public sites, which has no way to
//! the computer and never asks for ssh.
//!
//! The proxies start with the computer's first page and keep their ports while Flare runs. The ssh is `ssh -D`
//! (`remote_tunnel::open_door`), one for every port of that computer: one tunnel for each port would start a login for
//! each port that a page tries. It opens with the first connection that needs it, or with [`HostPage::opener`], where a
//! failure is said in ssh's words; it is opened again when it ended on its own, and closed [`Times::keep`] after the
//! computer's last page closed. After a failed start the same words are the answer to every connection for
//! [`Times::rest`], with no new try; a page that is opened, or reloaded, tries at once. Everyone who asks while it starts waits for that one start, on a thread of their own, never the window's.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use flare_surfaces::hostproxy::{self, Callers, Door, Proxy, Side};
use flare_surfaces::netproxy::Limits;

use crate::machines::Machine;
use crate::remote_tunnel::Tunnel;

/// Opens the ssh SOCKS door to a computer. BLOCKING. The real one: `remote_tunnel::open_door`; the tests a stand-in.
pub type DoorOpener = Arc<dyn Fn(&Machine) -> Result<Tunnel, String> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub struct Times {
    /// How long ssh stays after the last page of its computer closed.
    pub keep: Duration,
    /// How long a failed start is the answer to a page's connections before the next try.
    pub rest: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            keep: Duration::from_secs(30),
            rest: Duration::from_secs(5),
        }
    }
}

/// Every linked computer's proxy and ssh. Dropped with the app: each ssh ends with it.
pub struct HostTunnels {
    opener: DoorOpener,
    times: Times,
    hosts: HashMap<(String, String), Arc<Host>>,
}

/// One computer.
struct Host {
    /// The proxy of the browser of its own pages, and the one of the browser of public sites.
    own: Proxy,
    public: Proxy,
    opener: DoorOpener,
    times: Times,
    state: Mutex<State>,
    /// A start ended.
    ended: Condvar,
}

struct State {
    /// The computer as `machines.json` had it when its last page opened (its address can change).
    machine: Machine,
    pages: usize,
    /// The computer was removed: its ssh ends with its last page, with no wait.
    gone: bool,
    /// When the last page closed.
    empty_since: Instant,
    ssh: Ssh,
}

impl State {
    /// A start that still runs ends itself when no page is open (`Host::door`).
    fn end_if_gone(&mut self) {
        if self.gone && self.pages == 0 && !matches!(self.ssh, Ssh::Starting) {
            self.ssh = Ssh::Down;
        }
    }
}

enum Ssh {
    Down,
    Starting,
    Up(Tunnel),
    Failed(Instant, String),
}

/// Which computer this is, also after its address or its name changed: its id with its pinned host key, or with what
/// ssh is pointed at when it has none, the port too (one address can lead to several computers). An id can be used again
/// for another computer.
pub fn computer(m: &Machine) -> (String, String) {
    let who = match (&m.host_key, m.port) {
        (Some(key), _) => key.clone(),
        (None, Some(port)) => format!("{}:{port}", m.target()),
        (None, None) => m.target().to_string(),
    };
    (m.id.clone(), who)
}

impl HostTunnels {
    pub fn new(opener: DoorOpener, times: Times) -> Self {
        Self {
            opener,
            times,
            hosts: HashMap::new(),
        }
    }

    /// A page of `machine` opens: its proxy, started now when it is the computer's first page. No ssh starts here. The
    /// computer counts the page until the answer is dropped.
    pub fn page(&mut self, machine: &Machine) -> Result<HostPage, String> {
        let key = computer(machine);
        if !self.hosts.contains_key(&key) {
            let host = Host::start(machine, &self.opener, self.times)
                .map_err(|e| format!("the browser for {} could not start: {e}", machine.name))?;
            self.hosts.insert(key.clone(), host);
        }
        let host = Arc::clone(&self.hosts[&key]);
        {
            let mut s = host.lock();
            s.machine = machine.clone();
            s.pages += 1;
            s.gone = false;
        }
        Ok(HostPage { host })
    }

    /// The computer `key` ([`computer`]) was removed: its ssh ends when its last page closes, now when none is open.
    /// Its proxies stay: when it is added again, its browser can be one that was kept, which knows only their ports.
    pub fn forget(&mut self, key: &(String, String)) {
        if let Some(host) = self.hosts.get(key) {
            let mut s = host.lock();
            s.gone = true;
            s.end_if_gone();
        }
    }

    /// Flare closes.
    pub fn clear(&mut self) {
        self.hosts.clear();
    }
}

/// A page of one computer: while it lives, the computer's ssh may be up.
pub struct HostPage {
    host: Arc<Host>,
}

impl HostPage {
    /// The proxy that the browser of `side` must use.
    pub fn proxy(&self, side: Side) -> &Proxy {
        match side {
            Side::Host => &self.host.own,
            Side::Public => &self.host.public,
        }
    }

    /// What opens the ssh when it is not up. BLOCKING (an ssh login): a worker's call. It counts as no page: once the
    /// page is closed it starts nothing. It is asked for by hand, so a start that failed before it is tried again.
    pub fn opener(&self) -> impl FnOnce() -> Result<(), String> + Send + 'static {
        let host = Arc::clone(&self.host);
        move || {
            let mut s = host.lock();
            if matches!(s.ssh, Ssh::Failed(..)) {
                s.ssh = Ssh::Down;
            }
            drop(s);
            host.door().map(drop)
        }
    }
}

impl Drop for HostPage {
    fn drop(&mut self) {
        let mut s = self.host.lock();
        s.pages -= 1;
        if s.pages > 0 {
            return;
        }
        s.empty_since = Instant::now();
        s.end_if_gone();
        drop(s);
        let (host, keep) = (Arc::downgrade(&self.host), self.host.times.keep);
        let _ = std::thread::Builder::new()
            .name("flare-host-tunnel-idle".into())
            .spawn(move || {
                let mut wait = Some(keep);
                while let Some(left) = wait {
                    std::thread::sleep(left); // sync-ok: a thread of its own
                    wait = host.upgrade().and_then(|h| h.close_idle());
                }
            });
    }
}

impl Host {
    fn start(machine: &Machine, opener: &DoorOpener, times: Times) -> std::io::Result<Arc<Self>> {
        // The proxy's threads live as long as the process: they hold no computer, or its ssh would live as long too.
        let mine: Arc<Mutex<Weak<Self>>> = Arc::default();
        let asked = Arc::clone(&mine);
        let door: Door = Arc::new(move || {
            let host = asked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .upgrade();
            host.ok_or("Flare is closing")?.door()
        });
        let proxy = |side, door| {
            hostproxy::start(
                side,
                Arc::new(Callers::default()),
                Arc::new(hostproxy::System),
                door,
                Limits::default(),
            )
        };
        let host = Arc::new(Self {
            own: proxy(Side::Host, door)?,
            public: proxy(
                Side::Public,
                Arc::new(|| Err("a public page has no way there".into())),
            )?,
            opener: Arc::clone(opener),
            times,
            state: Mutex::new(State {
                machine: machine.clone(),
                pages: 0,
                gone: false,
                empty_since: Instant::now(),
                ssh: Ssh::Down,
            }),
            ended: Condvar::new(),
        });
        *mine.lock().unwrap_or_else(PoisonError::into_inner) = Arc::downgrade(&host);
        Ok(host)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// BLOCKING: the port of the ssh SOCKS door, opened first when it is not up. With no page open it starts nothing: a
    /// browser that is about to close can still ask.
    fn door(&self) -> Result<u16, String> {
        let mut s = self.lock();
        loop {
            match &s.ssh {
                Ssh::Up(t) if t.alive() => return Ok(t.local_port),
                Ssh::Failed(at, why) if at.elapsed() < self.times.rest => return Err(why.clone()),
                Ssh::Starting => {
                    // sync-ok: a connection's or a worker's own thread; the start has a limit of its own
                    s = self.ended.wait(s).unwrap_or_else(PoisonError::into_inner);
                }
                _ if s.pages == 0 => {
                    s.ssh = Ssh::Down;
                    return Err("no page of this computer is open".into());
                }
                _ => break,
            }
        }
        s.ssh = Ssh::Starting;
        let machine = s.machine.clone();
        drop(s);
        let failed = format!("the tunnel to {} did not open", machine.name);
        // On a thread of its own: the proxy's connection threads have a small stack, and a start that panics must not
        // leave everyone waiting for its end.
        let opener = Arc::clone(&self.opener);
        let opened = std::thread::Builder::new()
            .name("flare-host-tunnel".into())
            .spawn(move || opener(&machine))
            .ok()
            .and_then(|t| t.join().ok()) // sync-ok: as the wait above
            .unwrap_or(Err(failed));
        let mut s = self.lock();
        let answer = match opened {
            // Its last page closed meanwhile: nothing would close it later.
            Ok(_) if s.pages == 0 => {
                s.ssh = Ssh::Down;
                Err("no page of this computer is open".into())
            }
            Ok(t) => {
                let port = t.local_port;
                s.ssh = Ssh::Up(t);
                Ok(port)
            }
            Err(why) => {
                s.ssh = Ssh::Failed(Instant::now(), why.clone());
                Err(why)
            }
        };
        self.ended.notify_all();
        answer
    }

    /// Closes the ssh when no page has been open for [`Times::keep`]; answers what is left of that time (a page came and
    /// went since, or the sleep was a hair short).
    fn close_idle(&self) -> Option<Duration> {
        let mut s = self.lock();
        if s.pages > 0 {
            return None;
        }
        let left = self.times.keep.saturating_sub(s.empty_since.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
        if matches!(s.ssh, Ssh::Up(_)) {
            s.ssh = Ssh::Down;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    impl HostPage {
        fn open(&self) -> Result<(), String> {
            self.opener()()
        }
    }

    fn studio() -> Machine {
        Machine {
            id: "studio".into(),
            name: "Studio".into(),
            ssh: "studio".into(),
            ..Machine::default()
        }
    }

    fn times() -> Times {
        Times {
            keep: Duration::from_secs(1),
            rest: Duration::from_secs(1),
        }
    }

    /// A stand-in for ssh: counts its starts and its ends, can fail, be slow or die. Never a real ssh.
    #[derive(Default)]
    struct Ssh {
        starts: AtomicUsize,
        ends: AtomicUsize,
        fails: AtomicBool,
        slow: AtomicBool,
        dead: Arc<AtomicBool>,
        /// The address of the machine each start was for.
        to: Mutex<Vec<String>>,
        port: AtomicUsize,
    }

    impl Ssh {
        fn opener(self: &Arc<Self>) -> DoorOpener {
            let me = Arc::clone(self);
            Arc::new(move |m| {
                me.starts.fetch_add(1, Ordering::SeqCst);
                me.to.lock().unwrap().push(m.target().to_string());
                if me.slow.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(300));
                }
                if me.fails.load(Ordering::SeqCst) {
                    return Err("the tunnel to Studio did not open: no route".into());
                }
                me.dead.store(false, Ordering::SeqCst);
                let (dead, ended) = (Arc::clone(&me.dead), Arc::clone(&me));
                Ok(Tunnel::with_alive(
                    me.port.load(Ordering::SeqCst) as u16,
                    Box::new(move || {
                        ended.ends.fetch_add(1, Ordering::SeqCst);
                    }),
                    Box::new(move || !dead.load(Ordering::SeqCst)),
                ))
            })
        }

        /// How often it started and ended.
        fn count(&self) -> (usize, usize) {
            (
                self.starts.load(Ordering::SeqCst),
                self.ends.load(Ordering::SeqCst),
            )
        }

        fn ends_within(&self, n: usize, limit: Duration) -> bool {
            let end = Instant::now() + limit;
            while Instant::now() < end {
                if self.count().1 == n {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        }
    }

    fn tunnels() -> (HostTunnels, Arc<Ssh>) {
        let ssh = Arc::new(Ssh::default());
        (HostTunnels::new(ssh.opener(), times()), ssh)
    }

    #[test]
    fn one_ssh_serves_every_page_of_a_computer_and_starts_only_when_asked() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        let b = t.page(&studio()).unwrap();
        assert_eq!(a.proxy(Side::Host).port, b.proxy(Side::Host).port);
        assert_eq!(ssh.count(), (0, 0), "a page alone starts no ssh");
        // Many ask at once while it starts: one start, and all of them get it.
        ssh.slow.store(true, Ordering::SeqCst);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| a.open().unwrap());
            }
        });
        b.open().unwrap();
        assert_eq!(ssh.count(), (1, 0));
        // Another computer has its own proxy and its own ssh; so has a new computer with an old one's id.
        let other = Machine {
            ssh: "elsewhere".into(),
            ..studio()
        };
        let c = t.page(&other).unwrap();
        assert_ne!(a.proxy(Side::Host).port, c.proxy(Side::Host).port);
        c.open().unwrap();
        assert_eq!(ssh.count(), (2, 0));
        // The same address at another port can be another computer.
        let port = |p| Machine {
            port: Some(p),
            ..other.clone()
        };
        let (d, e) = (t.page(&port(2222)).unwrap(), t.page(&port(2223)).unwrap());
        assert_ne!(d.proxy(Side::Host).port, c.proxy(Side::Host).port);
        assert_ne!(d.proxy(Side::Host).port, e.proxy(Side::Host).port);
    }

    /// Many connections wait for a slow ssh that fails: one start, and all of them hear why.
    #[test]
    fn everyone_who_waits_for_a_slow_start_that_fails_hears_why() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        ssh.slow.store(true, Ordering::SeqCst);
        ssh.fails.store(true, Ordering::SeqCst);
        std::thread::scope(|s| {
            for _ in 0..16 {
                s.spawn(|| assert!(a.open().unwrap_err().contains("no route")));
            }
        });
        assert_eq!(ssh.count(), (1, 0));
    }

    /// The last page closes and a new one opens while ssh starts: the new page has that ssh.
    #[test]
    fn a_page_that_opens_while_ssh_starts_keeps_it() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        ssh.slow.store(true, Ordering::SeqCst);
        let host = Arc::clone(&a.host);
        let asking = std::thread::spawn(move || host.door());
        while ssh.count().0 == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(a);
        let b = t.page(&studio()).unwrap();
        assert!(asking.join().unwrap().is_ok());
        std::thread::sleep(times().keep * 2);
        b.open().unwrap();
        assert_eq!(ssh.count(), (1, 0));
    }

    #[test]
    fn a_paired_computer_is_the_same_one_at_a_new_address() {
        let (mut t, ssh) = tunnels();
        let paired = |at: &str, key: &str| Machine {
            host: Some(at.into()),
            host_key: Some(key.into()),
            ..studio()
        };
        let a = t.page(&paired("192.0.2.1", "AAAA")).unwrap();
        let b = t.page(&paired("192.0.2.9", "AAAA")).unwrap();
        assert_eq!(a.proxy(Side::Host).port, b.proxy(Side::Host).port);
        a.open().unwrap();
        assert_eq!(
            *ssh.to.lock().unwrap(),
            ["192.0.2.9"],
            "the address it has now"
        );
        let c = t.page(&paired("192.0.2.9", "BBBB")).unwrap();
        assert_ne!(
            a.proxy(Side::Host).port,
            c.proxy(Side::Host).port,
            "another key is another computer"
        );
    }

    #[test]
    fn ssh_closes_a_while_after_the_last_page_and_a_new_page_keeps_it() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        let proxy = a.proxy(Side::Host).port;
        a.open().unwrap();
        let b = t.page(&studio()).unwrap();
        drop(a);
        std::thread::sleep(times().keep * 2);
        assert_eq!(ssh.count(), (1, 0), "a page is still open");
        drop(b);
        assert_eq!(ssh.count(), (1, 0), "not at once");
        // A new page in time keeps it.
        let c = t.page(&studio()).unwrap();
        std::thread::sleep(times().keep * 2);
        c.open().unwrap();
        assert_eq!(ssh.count(), (1, 0));
        drop(c);
        assert!(
            ssh.ends_within(1, Duration::from_secs(10)),
            "closed after the last page"
        );
        // The next page has the same proxy and a new ssh.
        let d = t.page(&studio()).unwrap();
        assert_eq!(d.proxy(Side::Host).port, proxy);
        d.open().unwrap();
        assert_eq!(ssh.count(), (2, 1));
    }

    #[test]
    fn a_removed_computer_has_no_ssh_and_finds_its_proxies_when_it_is_added_again() {
        let ssh = Arc::new(Ssh::default());
        let long = Times {
            keep: Duration::from_secs(600),
            ..times()
        };
        let mut t = HostTunnels::new(ssh.opener(), long);
        let key = computer(&studio());
        let a = t.page(&studio()).unwrap();
        let ports = |p: &HostPage| [Side::Host, Side::Public].map(|s| p.proxy(s).port);
        let before = ports(&a);
        a.open().unwrap();
        // Its page closes before or after the removal: the ssh ends with both, at once.
        drop(a);
        assert_eq!(ssh.count(), (1, 0), "kept a while");
        t.forget(&key);
        assert_eq!(ssh.count(), (1, 1));
        let b = t.page(&studio()).unwrap();
        assert_eq!(ports(&b), before);
        b.open().unwrap();
        t.forget(&key);
        assert_eq!(ssh.count(), (2, 1), "a page is open");
        drop(b);
        assert_eq!(ssh.count(), (2, 2));
        // Added again it is a computer like any other.
        let c = t.page(&studio()).unwrap();
        c.open().unwrap();
        drop(c);
        assert_eq!(ssh.count(), (3, 2), "kept a while");
    }

    #[test]
    fn a_failed_start_is_tried_again_at_once_for_a_page_and_not_for_a_connection() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        ssh.fails.store(true, Ordering::SeqCst);
        let why = a.open().unwrap_err();
        assert!(why.contains("no route"), "{why}");
        assert_eq!(
            a.host.door().unwrap_err(),
            why,
            "the same words, with no new try"
        );
        assert_eq!(ssh.count(), (1, 0));
        std::thread::sleep(times().rest * 2);
        a.host.door().unwrap_err();
        assert_eq!(ssh.count(), (2, 0), "the rest is over");
        ssh.fails.store(false, Ordering::SeqCst);
        a.open().unwrap();
        assert_eq!(ssh.count(), (3, 0), "a page waits for no rest");
    }

    /// The proxy asks from a thread with a small stack; a start has a whole one, and one that panics is a failed one.
    #[test]
    fn a_start_has_its_own_stack_and_a_panic_is_a_failed_start() {
        let panics = Arc::new(AtomicBool::new(false));
        let p = Arc::clone(&panics);
        let opener: DoorOpener = Arc::new(move |_| {
            assert!(!p.load(Ordering::SeqCst), "a start that panics");
            let big = std::hint::black_box([1u8; 512 * 1024]);
            Ok(Tunnel::new(u16::from(big[7]), Box::new(|| {})))
        });
        let mut t = HostTunnels::new(opener, times());
        let a = t.page(&studio()).unwrap();
        let host = Arc::clone(&a.host);
        let small = std::thread::Builder::new().stack_size(128 * 1024);
        let port = small.spawn(move || host.door()).unwrap().join().unwrap();
        assert_eq!(port, Ok(1));
        drop(a);
        panics.store(true, Ordering::SeqCst);
        let mut other = studio();
        other.id = "other".into();
        let b = t.page(&other).unwrap();
        assert_eq!(b.open(), Err("the tunnel to Studio did not open".into()));
    }

    #[test]
    fn an_ssh_that_ended_on_its_own_is_opened_again() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        a.open().unwrap();
        ssh.dead.store(true, Ordering::SeqCst);
        // Many connections find it dead at once: one new start.
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| a.open().unwrap());
            }
        });
        assert_eq!(ssh.count(), (2, 1), "the old one is let go");
    }

    #[test]
    fn an_ssh_that_comes_up_after_the_last_page_closed_is_not_kept() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        ssh.slow.store(true, Ordering::SeqCst);
        let host = Arc::clone(&a.host);
        let asking = std::thread::spawn(move || host.door());
        while ssh.count().0 == 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(a);
        assert!(asking.join().unwrap().is_err());
        assert_eq!(ssh.count(), (1, 1));
    }

    #[test]
    fn dropping_the_tunnels_and_their_pages_ends_every_ssh() {
        let (mut t, ssh) = tunnels();
        let a = t.page(&studio()).unwrap();
        a.open().unwrap();
        drop(t);
        drop(a);
        assert!(ssh.ends_within(1, Duration::from_secs(10)));
    }

    /// Reads exactly `n` bytes.
    fn take(s: &mut TcpStream, n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        s.read_exact(&mut b).unwrap();
        b
    }

    /// Asks the proxy for `localhost` at port 5173; its code.
    fn ask(proxy: u16) -> (u8, TcpStream) {
        let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c.write_all(b"\x05\x01\x00\x05\x01\x00\x03\x09localhost\x14\x35")
            .unwrap();
        let got = take(&mut c, 12);
        (got[3], c)
    }

    /// The whole way: the browser's request, the proxy, ssh opened by it, the host. Once no page is open the proxy
    /// starts no ssh, and once Flare let go of it it leads nowhere. The public side never starts one.
    #[test]
    #[cfg_attr(not(windows), ignore = "a Mac does not say who connects yet")]
    fn the_first_connection_opens_ssh_and_none_does_with_no_page() {
        // The stand-in's SOCKS door: one word from "the host" for each request.
        let door = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let (mut t, ssh) = tunnels();
        ssh.port
            .store(door.local_addr().unwrap().port().into(), Ordering::SeqCst);
        std::thread::spawn(move || {
            for mut c in door.incoming().flatten() {
                take(&mut c, 3);
                c.write_all(&[5, 0]).unwrap();
                // `localhost` is the host's `::1` first.
                assert_eq!(
                    take(&mut c, 22)[3..20],
                    *b"\x04\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01"
                );
                c.write_all(b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00host")
                    .unwrap();
            }
        });
        let a = t.page(&studio()).unwrap();
        for side in [Side::Host, Side::Public] {
            a.proxy(side).callers.browser_is(std::process::id());
        }
        assert_eq!(ask(a.proxy(Side::Public).port).0, 2);
        assert_eq!(ssh.count(), (0, 0));
        let proxy = a.proxy(Side::Host).port;
        let (code, mut c) = ask(proxy);
        assert_eq!(code, 0);
        assert_eq!(take(&mut c, 4), b"host");
        assert_eq!(ssh.count(), (1, 0));
        drop(a);
        assert!(ssh.ends_within(1, Duration::from_secs(10)));
        assert_eq!(ask(proxy).0, 4);
        assert_eq!(ssh.count(), (1, 1), "no page, no ssh");
        drop(t);
        assert_eq!(ask(proxy).0, 4);
    }
}
