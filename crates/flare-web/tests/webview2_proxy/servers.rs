//! The trial's servers, all on this PC's loopback: a web server that writes down which labels reached it, the UDP
//! ports beside it, and a small SOCKS5 proxy that leads a port to another one.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

const LIMIT: Duration = Duration::from_secs(20);

/// What a server saw. A sign-in header is kept as its presence and its scheme only, never its content.
#[derive(Default)]
pub struct Seen {
    /// Connections taken, a request in them or not.
    pub accepts: AtomicUsize,
    /// Datagrams heard on the plain port's number: a peer connection's.
    pub peer: AtomicUsize,
    /// Datagrams heard on the TLS port's number: QUIC, a WebTransport's.
    pub quic: AtomicUsize,
    /// The `/hit/<label>` paths asked for.
    pub hits: Mutex<BTreeMap<String, usize>>,
    /// `<label> <header> <scheme>` of each request that carried a sign-in header.
    pub signed: Mutex<Vec<String>>,
    /// `/drop?<url>` sends the browser on to the address once this is set; until then it hangs up.
    pub answers: AtomicBool,
    /// The `/auth/` labels that were asked for at all.
    pub challenged: Mutex<BTreeMap<String, usize>>,
    /// What the last request for each `/came/<label>` said of where it comes from.
    pub came: Mutex<BTreeMap<String, Came>>,
}

/// What a request says of where it comes from: the names of its cookies, and three headers ("-" is none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Came {
    pub cookies: String,
    pub site: String,
    pub referer: String,
    pub origin: String,
}

impl Seen {
    pub fn hit(&self, label: &str) -> bool {
        self.hits.lock().unwrap().contains_key(label)
    }
}

/// One web server: the same pages on a plain port and a TLS port, each on `127.0.0.1` and `[::1]`, and UDP sockets on
/// the same numbers.
pub struct Site {
    pub plain: u16,
    pub tls: u16,
    pub seen: Arc<Seen>,
}

impl Site {
    /// `who` is the word every `/hit/` page answers with.
    pub fn start(who: &'static str) -> Self {
        let seen = Arc::new(Seen::default());
        let config = Arc::new(tls_config());
        let plain = bind_all(&seen, who, None);
        let tls = bind_all(&seen, who, Some(config));
        Self { plain, tls, seen }
    }
}

fn tls_config() -> rustls::ServerConfig {
    let cert = CertificateDer::from_pem_slice(include_bytes!("test-only-cert.pem")).unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("test-only-key.pem")).unwrap();
    // Marked deprecated for its key exchange; this server is the test's own, on loopback, and ring is what ureq brings.
    #[allow(deprecated)]
    let ring = Arc::new(rustls::crypto::ring::default_provider());
    rustls::ServerConfig::builder_with_provider(ring)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .unwrap()
}

/// One free port number, taken for TCP and UDP on both loopback addresses.
fn bind_all(seen: &Arc<Seen>, who: &'static str, tls: Option<Arc<rustls::ServerConfig>>) -> u16 {
    // Spread over the numbers below Windows' own range (49152 and up). There it hands out neighbours, and it can hold
    // back 600 in a row for UDP, so 200 tries one after the other all failed. RandomState is a new number each time.
    for _ in 0..200 {
        let port = 20_000 + (RandomState::new().build_hasher().finish() % 25_000) as u16;
        let Ok(v4) = TcpListener::bind(("127.0.0.1", port)) else {
            continue;
        };
        let v6_at: SocketAddr = format!("[::1]:{port}").parse().unwrap();
        let (Ok(v6), Ok(u4), Ok(u6)) = (
            TcpListener::bind(v6_at),
            UdpSocket::bind(("127.0.0.1", port)),
            UdpSocket::bind(v6_at),
        ) else {
            continue;
        };
        for l in [v4, v6] {
            let (seen, tls) = (Arc::clone(seen), tls.clone());
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    seen.accepts.fetch_add(1, Ordering::SeqCst);
                    let (seen, tls) = (Arc::clone(&seen), tls.clone());
                    std::thread::spawn(move || {
                        let _ = s.set_read_timeout(Some(LIMIT));
                        let _ = match tls {
                            None => answer(s, &seen, who),
                            Some(c) => rustls::ServerConnection::new(c)
                                .map_err(io::Error::other)
                                .and_then(|c| answer(rustls::StreamOwned::new(c, s), &seen, who)),
                        };
                    });
                }
            });
        }
        for u in [u4, u6] {
            let (seen, tls) = (Arc::clone(seen), tls.is_some());
            std::thread::spawn(move || {
                let heard = if tls { &seen.quic } else { &seen.peer };
                let mut buf = [0u8; 2048];
                loop {
                    // An error here is a reply's "port unreachable" from an earlier read: go on listening.
                    if u.recv_from(&mut buf).is_ok() {
                        heard.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
        }
        return port;
    }
    panic!("no port number is free on both loopback addresses");
}

/// A request's path and its headers, read to the blank line.
fn head_of(s: &mut impl Read) -> io::Result<(String, Vec<(String, String)>)> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 64 * 1024 || s.read(&mut b)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head);
    let mut lines = text.lines();
    let path = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .unwrap_or_default()
        .to_string();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Ok((path, headers))
}

fn answer(mut s: impl Read + Write, seen: &Seen, who: &str) -> io::Result<()> {
    let (path, headers) = head_of(&mut s)?;
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let (route, query) = path.split_once('?').unwrap_or((&path, ""));
    if let Some(label) = route.strip_prefix("/hit/") {
        *seen.hits.lock().unwrap().entry(label.into()).or_default() += 1;
        if let Some(key) = header("sec-websocket-key") {
            write!(
                s,
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {}\r\n\r\n",
                accept_key(key)
            )?;
            // One text frame with the server's word, then stay until the page goes.
            s.write_all(&[0x81, who.len() as u8])?;
            s.write_all(who.as_bytes())?;
            s.flush()?;
            let _ = s.read(&mut [0u8; 64]);
            return Ok(());
        }
        return page(&mut s, "200 OK", "text/plain", "", who);
    }
    if let Some(label) = route.strip_prefix("/came/") {
        let of = |name| header(name).unwrap_or("-").to_string();
        let mut cookies: Vec<_> = of("cookie")
            .split("; ")
            .map(|c| c.split('=').next().unwrap_or_default().to_string())
            .collect();
        cookies.sort();
        let came = Came {
            cookies: cookies.join(" "),
            site: of("sec-fetch-site"),
            referer: of("referer"),
            origin: of("origin"),
        };
        seen.came.lock().unwrap().insert(label.into(), came);
        return page(&mut s, "200 OK", "text/html", "", "came");
    }
    if let Some(label) = route.strip_prefix("/auth/") {
        // `/auth/<scheme>/<status>/<anything>`: asks for a sign-in until a request carries a header for it.
        let mut signed = false;
        for name in ["authorization", "proxy-authorization"] {
            if let Some(v) = header(name) {
                let scheme = v.split(' ').next().unwrap_or_default();
                seen.signed
                    .lock()
                    .unwrap()
                    .push(format!("{label} {name} {scheme}"));
                signed = true;
            }
        }
        *seen
            .challenged
            .lock()
            .unwrap()
            .entry(label.into())
            .or_default() += 1;
        if signed {
            return page(&mut s, "200 OK", "text/html", "", "signed");
        }
        let mut parts = label.split('/');
        let scheme = parts.next().unwrap_or_default();
        return match parts.next() {
            Some("407") => page(
                &mut s,
                "407 Proxy Authentication Required",
                "text/html",
                &format!("Proxy-Authenticate: {scheme}\r\n"),
                "asked",
            ),
            _ => page(
                &mut s,
                "401 Unauthorized",
                "text/html",
                &format!("WWW-Authenticate: {scheme}\r\n"),
                "asked",
            ),
        };
    }
    if route == "/drop" && !seen.answers.load(Ordering::SeqCst) {
        return Ok(());
    }
    // `/slow?<url>`: a redirect that takes its time.
    if route == "/slow" {
        std::thread::sleep(Duration::from_secs(4));
    }
    // `/flip?<url>`: a page the first time, a redirect to the address from then on.
    let first = route == "/flip" && {
        let mut hits = seen.hits.lock().unwrap();
        let n = hits.entry(query.into()).or_default();
        *n += 1;
        *n == 1
    };
    match route {
        "/flip" if first => page(&mut s, "200 OK", "text/html", "", "flip"),
        "/to" | "/flip" | "/drop" | "/slow" | "/refresh" => {
            let to = query
                .replace("%3A", ":")
                .replace("%2F", "/")
                .replace("%5B", "[")
                .replace("%5D", "]");
            if route == "/refresh" {
                let more = format!("Refresh: 0;url={to}\r\n");
                return page(&mut s, "200 OK", "text/html", &more, "refresh");
            }
            page(
                &mut s,
                "302 Found",
                "text/plain",
                &format!("Location: {to}\r\n"),
                "",
            )
        }
        // `/opener?<url>`: a pop-up whose script sends its opener on, when the click that opened it is long over.
        "/opener" => {
            let js = format!(
                "<script>setTimeout(() => {{ opener.location = '{query}'; }}, 7000)</script>"
            );
            page(&mut s, "200 OK", "text/html", "", &js)
        }
        // A page of a slow server.
        "/late" => {
            std::thread::sleep(Duration::from_secs(3));
            page(&mut s, "200 OK", "text/html", "", "late")
        }
        // A page that is not loaded for a long time.
        "/loading" => page(&mut s, "200 OK", "text/html", "", "<img src=/long>"),
        "/long" => {
            std::thread::sleep(Duration::from_secs(20));
            page(&mut s, "404 Not Found", "text/plain", "", "")
        }
        // `/top?<url>`: a frame whose script sends the whole page on.
        "/top" => {
            let js = format!("<script>top.location = '{query}'</script>");
            page(&mut s, "200 OK", "text/html", "", &js)
        }
        "/page" => page(&mut s, "200 OK", "text/html", "", include_str!("page.html")),
        "/attached" => {
            let more = "Content-Disposition: attachment; filename=a.txt\r\n";
            page(&mut s, "200 OK", "text/plain", more, "file")
        }
        "/asked" => {
            let of = |name| header(name).unwrap_or("nothing");
            let said = format!("{} {}", of("cookie"), of("sec-fetch-site"));
            page(&mut s, "200 OK", "text/html", "", &said)
        }
        "/blank" => page(
            &mut s,
            "200 OK",
            "text/html",
            "",
            "<!doctype html><title>blank</title>",
        ),
        "/worker.js" | "/service.js" => {
            let kind = if route == "/worker.js" {
                "worker"
            } else {
                "service"
            };
            let js = format!("const kind = '{kind}';\n{}", include_str!("worker.js"));
            page(&mut s, "200 OK", "text/javascript", "", &js)
        }
        _ => page(&mut s, "404 Not Found", "text/plain", "", ""),
    }
}

fn page(s: &mut impl Write, status: &str, kind: &str, more: &str, body: &str) -> io::Result<()> {
    write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Access-Control-Allow-Origin: *\r\n{more}Connection: close\r\n\r\n{body}",
        body.len()
    )?;
    s.flush()
}

/// The answer to a web socket's key (RFC 6455): SHA-1 of the key and a fixed word, in base64.
fn accept_key(key: &str) -> String {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA1_ALG_HANDLE, BCryptHash};
    let text = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let mut sum = [0u8; 20];
    // SAFETY: the input and the output are live buffers of the lengths given; there is no secret.
    let rc = unsafe {
        BCryptHash(
            BCRYPT_SHA1_ALG_HANDLE,
            std::ptr::null(),
            0,
            text.as_ptr(),
            text.len() as u32,
            sum.as_mut_ptr(),
            sum.len() as u32,
        )
    };
    assert_eq!(rc, 0, "SHA-1");
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in sum.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - c.len()));
        for i in 0..4 {
            out.push(if i <= c.len() {
                LETTERS[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

/// What the trial's proxy was asked for.
#[derive(Default)]
pub struct Asked {
    /// `<command> <kind of address> <host>:<port>`, each once.
    pub seen: Mutex<BTreeMap<String, usize>>,
    /// Requests for a port with no way on: refused.
    pub refused: AtomicUsize,
    stop: AtomicBool,
}

/// A SOCKS5 proxy that leads `ports.0` to `ports.1` on 127.0.0.1, whatever the host is, and refuses the rest.
pub fn socks(ports: Vec<(u16, u16)>) -> (u16, Arc<Asked>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let asked = Arc::new(Asked::default());
    let shared = Arc::clone(&asked);
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            if shared.stop.load(Ordering::SeqCst) {
                break;
            }
            let (asked, ports) = (Arc::clone(&shared), ports.clone());
            std::thread::spawn(move || {
                let _ = serve(c, &asked, &ports);
            });
        }
    });
    (port, asked)
}

fn serve(mut c: TcpStream, asked: &Asked, ports: &[(u16, u16)]) -> io::Result<()> {
    c.set_read_timeout(Some(LIMIT))?;
    let mut two = [0u8; 2];
    c.read_exact(&mut two)?;
    if two[0] != 5 {
        *asked
            .seen
            .lock()
            .unwrap()
            .entry("not SOCKS5".into())
            .or_default() += 1;
        return Ok(());
    }
    let mut ways = vec![0u8; usize::from(two[1])];
    c.read_exact(&mut ways)?;
    c.write_all(&[5, 0])?;
    let mut head = [0u8; 4];
    c.read_exact(&mut head)?;
    let (kind, host) = match head[3] {
        1 => {
            let mut a = [0u8; 4];
            c.read_exact(&mut a)?;
            ("v4", std::net::Ipv4Addr::from(a).to_string())
        }
        4 => {
            let mut a = [0u8; 16];
            c.read_exact(&mut a)?;
            ("v6", std::net::Ipv6Addr::from(a).to_string())
        }
        _ => {
            let mut n = [0u8; 1];
            c.read_exact(&mut n)?;
            let mut a = vec![0u8; usize::from(n[0])];
            c.read_exact(&mut a)?;
            ("name", String::from_utf8_lossy(&a).into_owned())
        }
    };
    c.read_exact(&mut two)?;
    let port = u16::from_be_bytes(two);
    let line = format!("{} {kind} {host}:{port}", head[1]);
    *asked.seen.lock().unwrap().entry(line).or_default() += 1;
    let to = ports.iter().find(|(from, _)| *from == port && head[1] == 1);
    let Some((_, to)) = to else {
        asked.refused.fetch_add(1, Ordering::SeqCst);
        return c.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]);
    };
    let s = TcpStream::connect(("127.0.0.1", *to))?;
    c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    c.set_read_timeout(None)?;
    let (mut c2, mut s2) = (c.try_clone()?, s.try_clone()?);
    let (mut c, mut s) = (c, s);
    std::thread::spawn(move || {
        let _ = io::copy(&mut c2, &mut s2);
        let _ = s2.shutdown(Shutdown::Write);
    });
    let _ = io::copy(&mut s, &mut c);
    c.shutdown(Shutdown::Write)
}
