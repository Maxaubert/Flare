//! The proxy of a linked computer's browser over real sockets: this PC and the computer have a server on the same port
//! number, and the stand-in for `ssh -D` leads to the computer's.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flare_surfaces::hostproxy::{self, Callers, Door, Lookup, Side};
use flare_surfaces::netproxy::Limits;

/// A server that says `word` and then echoes; counts its connections.
fn server(word: &'static str) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&count);
    std::thread::spawn(move || {
        for mut s in l.incoming().flatten() {
            n.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let _ = s.write_all(word.as_bytes());
                let mut buf = [0u8; 1024];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 || s.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, count)
}

/// A stand-in for `ssh -D`: every request is written down and led to `to`. Like ssh, it says yes before it looks
/// whether anything answers there.
fn ssh_door(to: u16) -> (u16, Arc<Mutex<Vec<Vec<u8>>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let seen = Arc::clone(&seen);
            std::thread::spawn(move || -> io::Result<()> {
                let mut hello = [0u8; 3];
                c.read_exact(&mut hello)?;
                assert_eq!(hello, [5, 1, 0]);
                c.write_all(&[5, 0])?;
                let mut ask = vec![0u8; 5];
                c.read_exact(&mut ask)?;
                let left = match ask[3] {
                    1 => 3 + 2,
                    4 => 15 + 2,
                    _ => usize::from(ask[4]) + 2,
                };
                let mut rest = vec![0u8; left];
                c.read_exact(&mut rest)?;
                ask.extend(rest);
                seen.lock().unwrap().push(ask);
                c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
                let mut s = TcpStream::connect(("127.0.0.1", to))?;
                let (mut c2, mut s2) = (c.try_clone()?, s.try_clone()?);
                std::thread::spawn(move || {
                    let _ = io::copy(&mut c2, &mut s2);
                    let _ = s2.shutdown(std::net::Shutdown::Write);
                });
                io::copy(&mut s, &mut c)?;
                c.shutdown(std::net::Shutdown::Both)
            });
        }
    });
    (port, asked)
}

/// Every name points at this PC, and nothing is near: the worst answers a lookup can give.
struct Lies;

impl Lookup for Lies {
    fn resolve(&self, _: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))])
    }

    fn too_near(&self, _: IpAddr) -> bool {
        false
    }
}

/// Every public address is beside this PC, so a test that asks for any address sends nothing out.
struct Shut;

impl Lookup for Shut {
    fn resolve(&self, _: &str, _: u16) -> io::Result<Vec<SocketAddr>> {
        Err(io::ErrorKind::NotFound.into())
    }

    fn too_near(&self, _: IpAddr) -> bool {
        true
    }
}

fn limits() -> Limits {
    Limits {
        head_time: Duration::from_millis(500),
        idle: Duration::from_millis(300),
        ..Limits::default()
    }
}

/// A proxy that takes this test's own connections.
fn open_to_all(
    side: Side,
    names: Arc<dyn Lookup + Send + Sync>,
    door: Door,
    limits: Limits,
) -> u16 {
    hostproxy::start(side, Arc::new(Callers::any_program()), names, door, limits)
        .unwrap()
        .port
}

fn proxy(door: Door) -> u16 {
    proxy_with(door, limits())
}

fn proxy_with(door: Door, limits: Limits) -> u16 {
    open_to_all(Side::Host, Arc::new(Lies), door, limits)
}

fn client(port: u16) -> TcpStream {
    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s
}

/// The address part of a request for a name.
fn name(n: &str) -> Vec<u8> {
    let mut v = vec![3, n.len() as u8];
    v.extend(n.as_bytes());
    v
}

/// Greets and asks for `address` (its kind first) at `to`; the proxy's code.
fn ask(c: &mut TcpStream, address: &[u8], to: u16) -> u8 {
    c.write_all(&[5, 1, 0]).unwrap();
    let mut two = [0u8; 2];
    c.read_exact(&mut two).unwrap();
    assert_eq!(two, [5, 0]);
    let mut v = vec![5, 1, 0];
    v.extend(address);
    v.extend(to.to_be_bytes());
    c.write_all(&v).unwrap();
    let mut answer = [0u8; 10];
    c.read_exact(&mut answer).unwrap();
    assert_eq!(answer[0], 5);
    answer[1]
}

const LOOP4: [u8; 5] = [1, 127, 0, 0, 1];

fn loop6() -> Vec<u8> {
    let mut v = vec![0u8; 17];
    (v[0], v[16]) = (4, 1);
    v
}

/// As [`ask`], for a proxy that may close instead: None then.
fn try_ask(c: &mut TcpStream, address: &[u8], to: u16) -> Option<u8> {
    let mut v = vec![5, 1, 0, 5, 1, 0];
    v.extend(address);
    v.extend(to.to_be_bytes());
    c.write_all(&v).ok()?;
    let mut answer = [0u8; 12];
    c.read_exact(&mut answer).ok()?;
    Some(answer[3])
}

/// The proxy closed `c` (or reset it) before `limit`.
fn closed_within(c: &mut TcpStream, limit: Duration) -> bool {
    let from = Instant::now();
    match c.set_read_timeout(Some(limit)) {
        // macOS answers EINVAL once the other side has closed the connection; a read then never waits.
        Err(e) if cfg!(target_os = "macos") && e.kind() == io::ErrorKind::InvalidInput => {}
        set => set.unwrap(),
    }
    let ended = loop {
        match c.read(&mut [0u8; 64]) {
            Ok(0) => break true,
            Ok(_) => {}
            Err(e) => {
                break !matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                );
            }
        }
    };
    ended && from.elapsed() < limit
}

fn word(c: &mut TcpStream) -> String {
    let mut b = [0u8; 4];
    c.read_exact(&mut b).unwrap();
    String::from_utf8(b.to_vec()).unwrap()
}

#[test]
fn localhost_in_every_form_is_the_hosts_and_this_pcs_server_is_never_reached() {
    let (mine, reached) = server("mine");
    let (hosts, _) = server("host");
    let (door, asked) = ssh_door(hosts);
    let port = proxy(Arc::new(move || Ok(door)));
    // The host's own loopback, in the family the page named, `::1` for a name.
    for (address, first) in [
        (name("localhost"), loop6()),
        (name("app.localhost"), loop6()),
        (loop6(), loop6()),
        (LOOP4.to_vec(), LOOP4.to_vec()),
        (vec![1, 0, 0, 0, 0], LOOP4.to_vec()),
        (vec![1, 127, 9, 9, 9], LOOP4.to_vec()),
    ] {
        asked.lock().unwrap().clear();
        let mut c = client(port);
        assert_eq!(ask(&mut c, &address, mine), 0, "{address:?}");
        assert_eq!(word(&mut c), "host", "{address:?}");
        c.write_all(b"ping").unwrap();
        assert_eq!(word(&mut c), "ping");
        let mut want = vec![5, 1, 0];
        want.extend(first);
        want.extend(mine.to_be_bytes());
        assert_eq!(asked.lock().unwrap()[0], want, "{address:?}");
    }
    assert_eq!(reached.load(Ordering::SeqCst), 0);
}

#[test]
fn a_private_address_reaches_the_host_in_its_own_form() {
    let (hosts, _) = server("host");
    let (door, asked) = ssh_door(hosts);
    let port = proxy(Arc::new(move || Ok(door)));
    let mut v6 = vec![4, 0xfd];
    v6.extend([0; 14]);
    v6.push(7);
    for address in [name("box.local"), vec![1, 192, 168, 1, 10], v6] {
        let mut c = client(port);
        assert_eq!(ask(&mut c, &address, 80), 0);
        assert_eq!(word(&mut c), "host");
        let got = asked.lock().unwrap().pop().unwrap();
        assert_eq!(got[3..got.len() - 2], address[..]);
    }
}

/// The proxy of the browser of public sites has no way to the host, in any spelling, and never asks for ssh.
#[test]
fn the_public_sides_proxy_leads_to_nothing_of_the_host() {
    let (hosts, reached) = server("host");
    let (door, asked) = ssh_door(hosts);
    let opened = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&opened);
    let door: Door = Arc::new(move || {
        n.fetch_add(1, Ordering::SeqCst);
        Ok(door)
    });
    let sides = [Side::Public, Side::Host]
        .map(|side| open_to_all(side, Arc::new(Lies), Arc::clone(&door), limits()));
    let mut ula = vec![4, 0xfd];
    ula.extend([0; 15]);
    for address in [
        name("localhost"),
        name("LOCALHOST."),
        name("app.localhost"),
        name("127.0.0.1"),
        name("0x7f.1"),
        name("[::1]"),
        name("box"),
        name("box.local"),
        name("192.168.1.9"),
        vec![1, 127, 0, 0, 1],
        vec![1, 0, 0, 0, 0],
        vec![1, 10, 9, 8, 7],
        vec![1, 100, 64, 0, 1],
        loop6(),
        ula,
    ] {
        let at = |port| ask(&mut client(port), &address, 5173);
        let before = opened.load(Ordering::SeqCst);
        assert_eq!(at(sides[0]), 2, "{address:?}");
        assert_eq!(opened.load(Ordering::SeqCst), before, "{address:?}");
        // The same address on the computer's own side does go there.
        assert_eq!(at(sides[1]), 0, "{address:?}");
    }
    assert!(reached.load(Ordering::SeqCst) > 0 && !asked.lock().unwrap().is_empty());
}

/// A program that is none of the browser's gets nothing, not one byte, also while the browser is known.
#[cfg(windows)]
#[test]
fn only_the_browsers_own_processes_may_use_the_port() {
    let (hosts, _) = server("host");
    let (door, asked) = ssh_door(hosts);
    let callers = Arc::new(Callers::default());
    let port = hostproxy::start(
        Side::Host,
        Arc::clone(&callers),
        Arc::new(Lies),
        Arc::new(move || Ok(door)),
        limits(),
    )
    .unwrap()
    .port;
    let refused = || {
        let mut c = client(port);
        let _ = c.write_all(&[5, 1, 0]);
        !matches!(c.read(&mut [0u8; 2]), Ok(n) if n > 0)
    };
    assert!(refused(), "no browser is known yet");
    // Another process is the browser: this one is above it, not below.
    let mut other = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "[Console]::In.ReadLine()"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    callers.browser_is(other.id());
    assert!(refused(), "this program did not start the browser's");
    assert!(asked.lock().unwrap().is_empty());
    // This program is the browser: the same request goes through.
    callers.browser_is(std::process::id());
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("localhost"), 5173), 0);
    assert_eq!(word(&mut c), "host");
    callers.browser_is(other.id());
    assert!(refused(), "the last browser's processes are taken no more");
    drop(other.stdin.take());
    let _ = other.wait();
}

#[test]
fn a_public_name_that_points_here_is_refused_and_no_ssh_starts() {
    let (mine, reached) = server("mine");
    let opened = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&opened);
    let port = proxy(Arc::new(move || {
        n.fetch_add(1, Ordering::SeqCst);
        Err("no".into())
    }));
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("rebind.example"), mine), 2);
    assert_eq!(reached.load(Ordering::SeqCst), 0);
    assert_eq!(opened.load(Ordering::SeqCst), 0);
    // A host row does ask for ssh, and a failed ssh is a refused connection, never one from here.
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("localhost"), mine), 4);
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    assert_eq!(reached.load(Ordering::SeqCst), 0);
}

/// A quiet web socket of a dev server stays: ten times the idle limit of a public site changes nothing.
#[test]
fn a_quiet_connection_to_the_host_is_not_closed() {
    let (hosts, _) = server("host");
    let (door, _) = ssh_door(hosts);
    let port = proxy(Arc::new(move || Ok(door)));
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("localhost"), 5173), 0);
    assert_eq!(word(&mut c), "host");
    std::thread::sleep(limits().idle * 10);
    c.write_all(b"ping").unwrap();
    assert_eq!(word(&mut c), "ping");
}

/// The browser left and the server does not notice: the limit counts now, so its two threads and its place go.
#[test]
fn a_silent_server_does_not_keep_the_tunnel_of_a_browser_that_left() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let (door, _) = ssh_door(l.local_addr().unwrap().port());
    let port = proxy(Arc::new(move || Ok(door)));
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("localhost"), 5173), 0);
    let (_held, _) = l.accept().unwrap();
    c.shutdown(std::net::Shutdown::Write).unwrap();
    // `_held` never answers and never closes; the proxy does, well inside the client's own ten seconds.
    let from = std::time::Instant::now();
    assert!(matches!(c.read(&mut [0u8; 1]), Ok(0) | Err(_)));
    assert!(
        from.elapsed() < Duration::from_secs(5),
        "{:?}",
        from.elapsed()
    );
}

#[test]
fn a_port_where_nothing_listens_on_the_host_closes_at_once() {
    let nobody = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (door, _) = ssh_door(nobody);
    let port = proxy(Arc::new(move || Ok(door)));
    let mut c = client(port);
    assert_eq!(
        ask(&mut c, &name("localhost"), 5173),
        0,
        "ssh says yes first"
    );
    // Closed or reset, never left open.
    assert!(
        matches!(c.read(&mut [0u8; 1]), Ok(0))
            || c.write_all(b"x").is_err()
            || c.read(&mut [0u8; 1]).is_err()
    );
}

#[test]
fn bytes_that_come_one_at_a_time_or_right_after_the_request_are_kept() {
    let (hosts, _) = server("host");
    let (door, _) = ssh_door(hosts);
    let port = proxy(Arc::new(move || Ok(door)));
    let mut all = vec![5, 2, 2, 0, 5, 1, 0];
    all.extend(name("localhost"));
    all.extend(5173u16.to_be_bytes());
    all.extend(b"early");
    // In one piece, the first bytes for the server included.
    let mut c = client(port);
    c.write_all(&all).unwrap();
    let mut got = vec![0u8; 2 + 10 + 4 + 5];
    c.read_exact(&mut got).unwrap();
    assert_eq!(&got[12..], b"hostearly");
    // A byte at a time.
    let mut c = client(port);
    c.set_nodelay(true).unwrap();
    for b in &all {
        c.write_all(&[*b]).unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    c.read_exact(&mut got).unwrap();
    assert_eq!(&got[12..], b"hostearly");
}

#[test]
fn only_a_connect_with_no_sign_in_is_answered() {
    let port = proxy(Arc::new(|| Err("no".into())));
    let code = |bytes: &[u8], skip: usize| {
        let mut c = client(port);
        c.write_all(bytes).unwrap();
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got);
        got.get(skip).copied()
    };
    // SOCKS4, HTTP and silence: closed with no word.
    assert_eq!(code(&[4, 1, 0, 80, 127, 0, 0, 1, 0], 0), None);
    assert_eq!(code(b"GET http://localhost/ HTTP/1.1\r\n\r\n", 0), None);
    assert_eq!(code(&[], 0), None);
    // Only a sign-in is offered.
    assert_eq!(code(&[5, 1, 2], 1), Some(0xff));
    // Listening for a page, UDP, and a kind of address that is none.
    for command in [2, 3] {
        assert_eq!(
            code(&[5, 1, 0, 5, command, 0, 1, 127, 0, 0, 1, 0, 80], 3),
            Some(7)
        );
    }
    assert_eq!(code(&[5, 1, 0, 5, 1, 0, 9], 3), Some(8));
}

/// What a stand-in for `ssh -D` does with a request, given the address it asks for (its kind first).
type Act = dyn Fn(&[u8], &mut TcpStream) + Send + Sync;

/// A stand-in for `ssh -D` that reads a whole request and leaves the rest to `act`; the stream closes after it.
fn door_that(act: Box<Act>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let act: Arc<Act> = act.into();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let act = Arc::clone(&act);
            std::thread::spawn(move || -> io::Result<()> {
                c.read_exact(&mut [0u8; 3])?;
                c.write_all(&[5, 0])?;
                let mut head = [0u8; 4];
                c.read_exact(&mut head)?;
                let mut a = vec![0u8; if head[3] == 1 { 4 } else { 16 }];
                c.read_exact(&mut a)?;
                a.insert(0, head[3]);
                c.read_exact(&mut [0u8; 2])?;
                act(&a, &mut c);
                Ok(())
            });
        }
    });
    port
}

const YES: [u8; 10] = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];

/// A server on one loopback address of the host answers for `localhost` and for the other address too. A host with
/// Windows says yes for the dead one 2 s later and then closes; another host closes with no answer at once.
#[test]
fn a_server_on_one_loopback_address_of_the_host_is_found() {
    for lives_on in [LOOP4.to_vec(), loop6()] {
        for windows in [true, false] {
            let lives = lives_on.clone();
            let door = door_that(Box::new(move |a, c| {
                if a == lives {
                    let _ = c.write_all(&YES);
                    let _ = c.write_all(b"host");
                    let _ = c.read(&mut [0u8; 1]);
                } else if windows {
                    std::thread::sleep(Duration::from_secs(2));
                    let _ = c.write_all(&YES);
                }
            }));
            let port = proxy(Arc::new(move || Ok(door)));
            for address in [name("localhost"), LOOP4.to_vec(), loop6()] {
                let from = Instant::now();
                let mut c = client(port);
                assert_eq!(ask(&mut c, &address, 5173), 0, "{address:?}");
                assert_eq!(word(&mut c), "host", "{address:?}, windows: {windows}");
                assert!(from.elapsed() < Duration::from_millis(1500));
            }
        }
    }
}

/// Two servers of the host share a port number, one on each loopback address: the page gets the one it named, each
/// time, also over a slow ssh.
#[test]
fn two_servers_on_one_port_of_the_host_are_told_apart() {
    // One ssh connection carries both answers, so they come in the order they were asked for, also on a busy PC.
    let line = Mutex::new(());
    let door = door_that(Box::new(move |a, c| {
        let turn = line.lock().unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let _ = c.write_all(&YES);
        let _ = c.write_all(if a[0] == 1 { b"four" } else { b"six6" });
        drop(turn);
        let _ = c.read(&mut [0u8; 1]);
    }));
    let port = proxy(Arc::new(move || Ok(door)));
    for _ in 0..5 {
        for (address, want) in [
            (name("localhost"), "six6"),
            (loop6(), "six6"),
            (LOOP4.to_vec(), "four"),
        ] {
            let mut c = client(port);
            assert_eq!(ask(&mut c, &address, 5173), 0);
            assert_eq!(word(&mut c), want, "{address:?}");
        }
    }
}

/// An ssh door that answers wrong, late or not at all ends in a refusal in its time, and this PC's server on the same
/// port is not tried instead.
#[test]
fn a_door_that_misbehaves_is_a_refusal_and_never_a_way_to_this_pc() {
    let (mine, reached) = server("mine");
    let acts: Vec<(&str, Box<Act>)> = vec![
        ("closes", Box::new(|_, _| ())),
        (
            "never answers",
            Box::new(|_, c| {
                let _ = c.read(&mut [0u8; 1]);
            }),
        ),
        (
            "refuses",
            Box::new(|_, c| {
                let _ = c.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]);
            }),
        ),
        (
            "is no SOCKS",
            Box::new(|_, c| {
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
            }),
        ),
        (
            "has no such address kind",
            Box::new(|_, c| {
                let _ = c.write_all(&[5, 0, 0, 9, 0, 0, 0, 0, 0, 0]);
            }),
        ),
        (
            "stops half way",
            Box::new(|_, c| {
                let _ = c.write_all(&YES[..6]);
                let _ = c.read(&mut [0u8; 1]);
            }),
        ),
    ];
    let quick = Limits {
        connect_time: Duration::from_millis(400),
        ..limits()
    };
    for (what, act) in acts {
        let door = door_that(act);
        let port = proxy_with(Arc::new(move || Ok(door)), quick);
        for address in [name("localhost"), name("box.local")] {
            // `box.local` goes out as a name, which this stand-in does not read: closed or stuck, both are fine here.
            let mut c = client(port);
            let from = Instant::now();
            assert_eq!(ask(&mut c, &address, mine), 4, "{what}: {address:?}");
            assert!(from.elapsed() < Duration::from_secs(5), "{what}");
        }
    }
    // An ssh that has just died: nobody listens on its port.
    let nobody = TcpListener::bind("127.0.0.1:0").unwrap();
    let gone = nobody.local_addr().unwrap().port();
    drop(nobody);
    let port = proxy_with(Arc::new(move || Ok(gone)), quick);
    assert_eq!(ask(&mut client(port), &name("localhost"), mine), 4);
    assert_eq!(reached.load(Ordering::SeqCst), 0);
}

/// ssh dies while a page's connection is open: the page is told by the close.
#[test]
fn an_ssh_that_dies_closes_the_pages_connection() {
    let door = door_that(Box::new(|_, c| {
        let _ = c.write_all(&YES);
        let _ = c.write_all(b"host");
        std::thread::sleep(Duration::from_millis(200));
    }));
    let port = proxy(Arc::new(move || Ok(door)));
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("localhost"), 5173), 0);
    assert_eq!(word(&mut c), "host");
    assert!(closed_within(&mut c, Duration::from_secs(5)));
}

/// The server takes no more of an upload and the browser leaves: its end is behind bytes nobody reads. The tunnel and
/// its place go all the same.
#[test]
fn a_stuck_upload_does_not_keep_the_tunnel_of_a_browser_that_left() {
    let deaf = TcpListener::bind("127.0.0.1:0").unwrap();
    let (door, _) = ssh_door(deaf.local_addr().unwrap().port());
    let one = Limits {
        connections: 1,
        ..limits()
    };
    let port = proxy_with(Arc::new(move || Ok(door)), one);
    let mut c = client(port);
    assert_eq!(ask(&mut c, &name("localhost"), 5173), 0);
    let (_held, _) = deaf.accept().unwrap();
    c.set_write_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let mut sent = 0;
    while sent < 256 * 1024 * 1024 {
        match c.write(&[0u8; 64 * 1024]) {
            Ok(n) => sent += n,
            Err(_) => break,
        }
    }
    assert!(sent < 256 * 1024 * 1024, "the upload never got stuck");
    drop(c);
    let end = Instant::now() + Duration::from_secs(8);
    while try_ask(&mut client(port), &name("localhost"), 5173) != Some(0) {
        assert!(Instant::now() < end, "its place is never free again");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A client that stops at any point of the request is closed when the request's time is over, and its place is free.
#[test]
fn a_client_that_stops_half_way_is_closed_in_time() {
    let (hosts, _) = server("host");
    let (door, _) = ssh_door(hosts);
    let few = Limits {
        connections: 4,
        ..limits()
    };
    let port = proxy_with(Arc::new(move || Ok(door)), few);
    let mut all = vec![5, 1, 0, 5, 1, 0];
    all.extend(name("localhost"));
    all.extend(5173u16.to_be_bytes());
    for stops_at in 0..all.len() {
        let mut c = client(port);
        c.write_all(&all[..stops_at]).unwrap();
        assert!(
            closed_within(&mut c, Duration::from_secs(5)),
            "still open after {stops_at} bytes"
        );
    }
    // A byte now and then does not buy more time.
    let mut c = client(port);
    let from = Instant::now();
    while c.write_all(&[5]).is_ok() {
        assert!(from.elapsed() < Duration::from_secs(5), "still open");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(ask(&mut client(port), &name("localhost"), 5173), 0);
}

#[test]
fn past_the_most_connections_one_more_is_closed_and_places_come_back() {
    let (hosts, _) = server("host");
    let (door, _) = ssh_door(hosts);
    let few = Limits {
        connections: 8,
        ..limits()
    };
    let port = proxy_with(Arc::new(move || Ok(door)), few);
    let open: Vec<_> = (0..8)
        .map(|_| {
            let mut c = client(port);
            assert_eq!(ask(&mut c, &name("localhost"), 5173), 0);
            c
        })
        .collect();
    for _ in 0..20 {
        assert_eq!(try_ask(&mut client(port), &name("localhost"), 5173), None);
    }
    drop(open);
    let end = Instant::now() + Duration::from_secs(8);
    while try_ask(&mut client(port), &name("localhost"), 5173) != Some(0) {
        assert!(Instant::now() < end, "no place came back");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Bytes with no meaning, some of them after a good start: the proxy ends each of them, reaches nothing on this PC and
/// still serves.
#[test]
fn bytes_with_no_meaning_reach_nothing_and_stop_nothing() {
    let (mine, reached) = server("mine");
    let (hosts, _) = server("host");
    let (door, _) = ssh_door(hosts);
    let port = open_to_all(
        Side::Host,
        Arc::new(Shut),
        Arc::new(move || Ok(door)),
        limits(),
    );
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let starts: [&[u8]; 4] = [&[], &[5, 1, 0], &[5, 1, 0, 5, 1, 0], &[5, 1, 0, 5, 1, 0, 3]];
    std::thread::scope(|s| {
        for i in 0..200 {
            let mut bytes = starts[i % starts.len()].to_vec();
            bytes.extend((0..next() % 80).map(|_| next() as u8));
            bytes.extend(mine.to_be_bytes());
            s.spawn(move || {
                let mut c = client(port);
                let _ = c.write_all(&bytes);
                let _ = c.shutdown(std::net::Shutdown::Write);
                assert!(closed_within(&mut c, Duration::from_secs(9)), "{bytes:?}");
            });
        }
    });
    assert_eq!(reached.load(Ordering::SeqCst), 0);
    assert_eq!(ask(&mut client(port), &name("localhost"), mine), 0);
}
