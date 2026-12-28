//! The proxy of a linked computer's browser over real sockets: this PC and the computer have a server on the same port
//! number, and the stand-in for `ssh -D` leads to the computer's.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flare_surfaces::hostproxy::{self, Door, Lookup};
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

fn limits() -> Limits {
    Limits {
        head_time: Duration::from_millis(500),
        idle: Duration::from_millis(300),
        ..Limits::default()
    }
}

fn proxy(door: Door) -> u16 {
    hostproxy::start(Arc::new(Lies), door, limits()).unwrap()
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
    let v6 = |last: u8| {
        let mut v = vec![4u8; 17];
        v[1..].fill(0);
        v[16] = last;
        v
    };
    for address in [
        name("localhost"),
        name("app.localhost"),
        vec![1, 127, 0, 0, 1],
        vec![1, 0, 0, 0, 0],
        v6(1),
    ] {
        let mut c = client(port);
        assert_eq!(ask(&mut c, &address, mine), 0, "{address:?}");
        assert_eq!(word(&mut c), "host", "{address:?}");
        c.write_all(b"ping").unwrap();
        assert_eq!(word(&mut c), "ping");
    }
    assert_eq!(reached.load(Ordering::SeqCst), 0);
    // Whatever the page wrote, the host is asked for `localhost`, so it picks the address family that answers there.
    let mut want = vec![5, 1, 0];
    want.extend(name("localhost"));
    want.extend(mine.to_be_bytes());
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 5);
    assert!(asked.iter().all(|a| *a == want), "{asked:?}");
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
