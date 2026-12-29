//! The proxy of one linked computer's browser: a SOCKS5 door on this PC's loopback that every page of a remote tab goes
//! through, so an address means what it means on that computer (the host).
//!
//! | The page asks for | Where it goes ([`way`]) |
//! |---|---|
//! | `localhost`, `*.localhost`, `127.*`, `0.0.0.0`, `::1` | through ssh to the host's own loopback ([`Local`]) |
//! | a private address, a name that stays on a local network | through ssh to it, as the host sees it |
//! | a public name or address | direct: looked up here, checked, and connected to what was checked |
//! | a public name that points at a private address, this PC or a device beside it | refused |
//!
//! Nothing that is not public is ever connected to from here. The filtering proxy (`crate::netproxy`) has the same
//! wall for the public rows; this one also refuses a neighbour ([`beside_this_pc`]): with IPv6 a printer at home often
//! has a public address, the router keeps strangers from it, and this PC is inside.
//!
//! SOCKS5 and not HTTP: the browser then sends the name and leaves the lookup to the proxy, for `http:` and `ws:` too,
//! and there is no HTTP to parse. The host rows go to the SOCKS door that `ssh -D` opens ([`Door`]). They have no idle
//! limit while both sides are open: a quiet dev server's web socket would drop, and its page would load again by
//! itself.
//!
//! Measured with Windows' own OpenSSH 9.5 on both sides (2026-12-28): the door answers once the host has tried. A name
//! the host does not know is a close with no answer. A port where nothing listens is a yes after 2 s and then a close,
//! and `localhost` never gets past `::1` there, so this proxy asks for each loopback address itself ([`Local`]).
//!
//! A computer has two browsers and so two of these ([`Side`]): one shows the computer's own pages, one shows public
//! sites, and the public one's proxy has no host rows at all. A proxy cannot tell which page asks, and a public page
//! must not call the computer's `localhost`. The browser's own request events see no web socket (measured on WebView2
//! 159, 2026-12-28), so they are no wall.
//!
//! Only the processes of its own browser may use a port ([`Callers`]): it leads to the host. The door that `ssh -D`
//! opens has no such check and no sign-in: while ssh is up, any program on this PC that finds its port can use it.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use flare_base::tcp_owner::{Process, connection_owner};

use crate::netproxy::{Limits, listen, on_this_pc, relay};

/// The arguments of a browser whose every connection goes to this proxy on `port`. Measured on WebView2 159 by
/// `flare-web/tests/webview2_proxy`, which stays with the tests, since Microsoft can change what a flag does:
///
/// * the proxy takes `http:`, `https:`, `ws:` and `wss:`, `localhost` too (`<-loopback>`), and no UDP goes past it;
/// * the browser looks no name up itself (the resolver knows only the proxy's own address);
/// * Windows signs in to nobody. As the browser comes, a server on `localhost` that asks for NTLM or Negotiate gets an
///   answer with no question to the person, and here that server is another computer. The list must name one: an empty
///   one counts as no list;
/// * no page opens a window over the others: not one of a page's own, not a video's (the player's menu has it too), not
///   Windows' share window, not the colour picker of the whole screen, not a list of the devices on this PC, not a
///   picker of its files and folders (`<input type=file>` is Flare's to allow). The person's agent on that computer can
///   click, and such a window could look like one of Windows'. The browser has them turned off in every document, a new
///   window's first blank one too.
///
/// They stay the same for the life of the proxy, as a browser made again in its folder needs.
pub fn browser_arguments(port: u16) -> String {
    format!(
        "{} --proxy-server=socks5://127.0.0.1:{port} --proxy-bypass-list=<-loopback> \
         --host-resolver-rules=\"MAP * ~NOTFOUND, {}\" {NO_WINDOWS_ON_TOP} --auth-server-allowlist=flare.invalid",
        crate::app::WEBRTC_POLICY_FLAG,
        crate::modview::PROXY_EXCLUSION,
    )
}

/// No window of a page over the others ([`browser_arguments`]). `--disable-features` would name them too, but the
/// WebView2 loader has a list of its own there. No switch of that kind turns a video's off, a setting does.
const NO_WINDOWS_ON_TOP: &str = "--disable-blink-features=DocumentPictureInPictureAPI,WebShare,\
     EyeDropperAPI,WebUSB,WebHID,Serial,WebBluetooth,FileSystemAccessLocal \
     --blink-settings=pictureInPictureEnabled=false";

/// Which of a computer's two browsers a proxy serves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The browser of the computer's own pages. No page of a public site is ever opened in it.
    Host,
    /// The browser of public sites: every host row is refused, whoever asks.
    Public,
}

impl Side {
    /// The browser that shows the page at `url`; None for an address with no server (`about:blank`, `blob:`), which
    /// stays where it is. It asks the proxy's own rule, so a page is never called the host's when its connection would
    /// go to a public server. What the rule refuses is public: nothing of the host is there.
    pub fn of(url: &str) -> Option<Self> {
        struct Nothing;
        impl Lookup for Nothing {
            fn resolve(&self, _: &str, _: u16) -> io::Result<Vec<SocketAddr>> {
                Err(io::ErrorKind::NotFound.into())
            }
            fn too_near(&self, _: IpAddr) -> bool {
                false
            }
        }
        let lower = url.trim_start().to_ascii_lowercase();
        if !lower.starts_with("http:") && !lower.starts_with("https:") {
            return None;
        }
        let target = url::Url::parse(url).ok().and_then(|u| {
            let port = u.port_or_known_default()?;
            Some(match u.host()? {
                url::Host::Domain(d) => (Target::Name(d.into()), port),
                url::Host::Ipv4(ip) => (Target::Ip(ip.into()), port),
                url::Host::Ipv6(ip) => (Target::Ip(ip.into()), port),
            })
        });
        let own = target.is_some_and(|(t, port)| {
            matches!(way(&t, port, &Nothing), Way::Local(_) | Way::Host(_))
        });
        Some(if own { Self::Host } else { Self::Public })
    }

    /// The way of [`way`] for this side's proxy.
    fn way(self, target: &Target, port: u16, system: &dyn Lookup) -> Way {
        match way(target, port, system) {
            Way::Local(_) | Way::Host(_) if self == Self::Public => {
                Way::Refused("a public page asked for the linked computer")
            }
            way => way,
        }
    }
}

/// The loopback port of the ssh SOCKS door to the host, opened first when it is not up. BLOCKING: a connection's own
/// thread asks. An error refuses that connection.
pub type Door = Arc<dyn Fn() -> Result<u16, String> + Send + Sync>;

/// Where the page asked to go, as the SOCKS5 request named it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Name(String),
    Ip(IpAddr),
}

/// Where a connection goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// Through ssh to the host's own loopback, this address of it first.
    Local(Local),
    /// Through ssh to this name or address, as the host sees it.
    Host(Target),
    /// From this PC to one of these checked public addresses.
    Direct(Vec<SocketAddr>),
    Refused(&'static str),
}

/// The loopback address of the host that is asked for first. The other one is asked when it does not answer: a dev
/// server often listens on one of the two only, and a page's `localhost` says neither. The host's ssh is not left to
/// pick: on Windows it stops at the first address, and a server on `127.0.0.1` alone was never reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Local {
    /// `127.*` and `0.0.0.0`.
    V4,
    /// `[::1]`, and `localhost`, as a browser on the host tries it.
    V6,
}

impl Local {
    fn addresses(self) -> [IpAddr; 2] {
        let (v4, v6) = (Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into());
        match self {
            Local::V4 => [v4, v6],
            Local::V6 => [v6, v4],
        }
    }
}

/// How long the first loopback address may take before the second one is asked beside it.
const SECOND: Duration = Duration::from_millis(50);

/// What [`way`] asks the system.
pub trait Lookup {
    fn resolve(&self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>>;
    /// Whether a public address is this PC's own or a device's beside it.
    fn too_near(&self, ip: IpAddr) -> bool;
    /// Connects to an address that [`way`] let through. Only the tests have another one: their public site is on
    /// this PC.
    fn dial(&self, at: &SocketAddr, limit: Duration) -> io::Result<TcpStream> {
        TcpStream::connect_timeout(at, limit)
    }
}

/// The real one.
pub struct System;

impl Lookup for System {
    fn resolve(&self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        (name, port).to_socket_addrs().map(Iterator::collect)
    }

    fn too_near(&self, ip: IpAddr) -> bool {
        on_this_pc(ip) || beside_this_pc(ip)
    }
}

/// Whether `ip` is in the network of the address this PC would send from to reach it. No way to it counts as beside:
/// nothing is lost. Nothing is sent (a UDP "connect" only picks the way).
pub fn beside_this_pc(ip: IpAddr) -> bool {
    let any: SocketAddr = match ip {
        IpAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        IpAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    UdpSocket::bind(any)
        .and_then(|s| s.connect((ip, 443)).map(|()| s))
        .and_then(|s| s.local_addr())
        .map_or(true, |own| same_network(own.ip(), ip))
}

/// Pure: the same /64 for IPv6, the same /24 for IPv4.
fn same_network(a: IpAddr, b: IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a.octets()[..3] == b.octets()[..3],
        (IpAddr::V6(a), IpAddr::V6(b)) => a.octets()[..8] == b.octets()[..8],
        _ => false,
    }
}

/// Where a connection to `target` goes. The one rule of this proxy: it connects to nothing this did not give it.
pub fn way(target: &Target, port: u16, system: &dyn Lookup) -> Way {
    if port == 0 {
        return Way::Refused("there is no port 0");
    }
    let name = match target {
        Target::Ip(ip) => return way_of_ip(*ip, port, system),
        Target::Name(n) => n.trim_end_matches('.').to_ascii_lowercase(),
    };
    // An address in the name field, in any spelling a browser reads as one (`127.1`, `0x7f000001`).
    if let Ok(ip) = name.trim_matches(['[', ']']).parse::<Ipv6Addr>() {
        return way_of_ip(ip.into(), port, system);
    }
    // Before the parser, which would read `%31` as `1`.
    if !plain_name(&name) {
        return Way::Refused("that is not a plain host name");
    }
    match url::Host::parse(&name) {
        Ok(url::Host::Ipv4(ip)) => return way_of_ip(ip.into(), port, system),
        Ok(url::Host::Domain(d)) if d == name => {}
        _ => return Way::Refused("that is not a plain host name"),
    }
    if names_keys(&name) {
        return Way::Refused(KEYS);
    }
    if name == "localhost" || name.ends_with(".localhost") {
        return Way::Local(Local::V6);
    }
    if crate::net::local_name(&name) {
        return Way::Host(Target::Name(name));
    }
    let Ok(found) = system.resolve(&name, port) else {
        return Way::Refused("the name was not found");
    };
    let kept: Vec<SocketAddr> = found
        .into_iter()
        // `::ffff:8.8.8.8` is `8.8.8.8`, so both checks see the address that is connected to.
        .map(|a| SocketAddr::new(a.ip().to_canonical(), a.port()))
        .filter(|a| crate::net::ip_refusal(a.ip()).is_none() && !system.too_near(a.ip()))
        .collect();
    if kept.is_empty() {
        Way::Refused("the name points at no public address away from this PC")
    } else {
        Way::Direct(kept)
    }
}

/// Where a cloud computer gives out its own keys, beside 169.254.0.0/16 ([`private`]). A local name that the host's own
/// lookup leads there is not seen here.
const KEYS: &str = "a cloud computer's own keys are there";
/// Their names: `metadata` and `instance-data`, alone (a cloud computer's own lookup completes them) or as any part of a
/// name under `.internal`, such as `instance-data.eu-north-1.compute.internal`. `name` is lower case with no last dot.
fn names_keys(name: &str) -> bool {
    (!name.contains('.') || name.ends_with(".internal"))
        && name
            .split('.')
            .any(|part| matches!(part, "metadata" | "instance-data"))
}

/// The key addresses inside the private ranges: AWS `fd00:ec2::/32`, Google `fd20:ce::254`, OpenStack
/// `fe80::a9fe:a9fe`, Alibaba `100.100.100.200`.
fn gives_keys(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.octets() == [100, 100, 100, 200],
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[..2] == [0xfd00, 0xec2]
                || s == [0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254]
                || s == [0xfe80, 0, 0, 0, 0, 0, 0xa9fe, 0xa9fe]
        }
    }
}

fn way_of_ip(ip: IpAddr, port: u16, system: &dyn Lookup) -> Way {
    // `::ffff:127.0.0.1` is `127.0.0.1`.
    let ip = ip.to_canonical();
    if ip.is_loopback() || ip.is_unspecified() {
        return Way::Local(if ip.is_ipv4() { Local::V4 } else { Local::V6 });
    }
    if crate::net::ip_refusal(ip).is_none() {
        return if system.too_near(ip) {
            Way::Refused("the address is this PC's own or beside it")
        } else {
            Way::Direct(vec![SocketAddr::new(ip, port)])
        };
    }
    if gives_keys(ip) {
        return Way::Refused(KEYS);
    }
    if private(ip) {
        Way::Host(Target::Ip(ip))
    } else {
        Way::Refused("that address is on no network")
    }
}

/// An address of a private network, the shared range VPNs use included. Not public either, but never a way for the
/// host: multicast, documentation, reserved and the forms that carry another address inside. 169.254.0.0/16 is not one
/// either: a cloud computer answers there with its own keys, and no dev server lives there.
fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_private() || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

/// A name that goes to ssh: letters, digits, `-`, `_` and `.`, at most 253 characters.
fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with(['-', '.'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Starts the proxy of one of a computer's browsers on `127.0.0.1` with a port the system picks. It runs until the
/// process ends, so its browser gets the same arguments each time it is made. Only `callers` may use it.
pub fn start(
    side: Side,
    callers: Arc<Callers>,
    system: Arc<dyn Lookup + Send + Sync>,
    door: Door,
    limits: Limits,
) -> io::Result<Proxy> {
    let mine = Arc::clone(&callers);
    let port = listen(
        "flare-hostproxy",
        limits.connections,
        Arc::new(move |client| {
            // Before a byte of it is read.
            if callers.take(&client) {
                serve(client, side, &*system, &door, limits);
            } else {
                log::info!("a linked computer's browser: a connection of another program refused");
            }
        }),
    )?;
    Ok(Proxy {
        side,
        port,
        callers: mine,
    })
}

/// One running proxy, as the browser that must use it needs it.
#[derive(Clone, Debug)]
pub struct Proxy {
    /// Whose pages it is for. A browser of the other side refuses it.
    pub side: Side,
    /// Its port on this PC's loopback.
    pub port: u16,
    /// Who may use it: the browser says who it is.
    pub callers: Arc<Callers>,
}

/// The processes that may use one proxy: a browser's own and those it started (its network process is the one that
/// connects). Nobody until the browser is known, and nobody when Windows does not say who is at the other end. On a
/// Mac nobody yet: its connection table is not read.
#[derive(Debug, Default)]
pub struct Callers {
    /// For the tests of what the proxy does with a caller it takes.
    any: bool,
    taken: Mutex<Taken>,
}

#[derive(Debug, Default)]
struct Taken {
    browser: Option<Process>,
    /// Processes found below it. A number is used again for another process, so each has its start.
    known: Vec<Process>,
}

impl Callers {
    /// Takes every program on this PC. For tests: no browser of a linked computer may have it.
    pub fn any_program() -> Self {
        Self {
            any: true,
            ..Self::default()
        }
    }

    /// The browser's own process is `pid` from now on, and the last one's are taken no more. Said for each page that is
    /// made, before it goes anywhere: a browser that is used again has new processes.
    pub fn browser_is(&self, pid: u32) {
        let mut t = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let new = Process::now(pid);
        if t.browser != new {
            *t = Taken {
                browser: new,
                known: Vec::new(),
            };
        }
    }

    fn take(&self, client: &TcpStream) -> bool {
        if self.any {
            return true;
        }
        let (Ok(SocketAddr::V4(theirs)), Ok(SocketAddr::V4(ours))) =
            (client.peer_addr(), client.local_addr())
        else {
            return false;
        };
        let Some(who) = connection_owner(theirs, ours).and_then(Process::now) else {
            return false;
        };
        let browser = {
            let t = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
            if t.browser == Some(who) || t.known.contains(&who) {
                return true;
            }
            t.browser
        };
        // Every process is asked for its start, so this is not done under the lock, and once for each process.
        let Some(browser) = browser.filter(|b| who.is_below(*b)) else {
            return false;
        };
        let mut t = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if t.browser != Some(browser) {
            return false;
        }
        t.known.push(who);
        true
    }
}

/// SOCKS5's answers (RFC 1928).
const OK: u8 = 0;
const FAILED: u8 = 1;
const NOT_ALLOWED: u8 = 2;
const UNREACHABLE: u8 = 4;
const NO_SUCH_COMMAND: u8 = 7;
const NO_SUCH_ADDRESS: u8 = 8;

fn serve(mut client: TcpStream, side: Side, system: &dyn Lookup, door: &Door, limits: Limits) {
    let _ = client.set_nodelay(true);
    let (target, port) = match read_ask(&mut client, limits) {
        Ok(ask) => ask,
        Err(answer) => {
            if let Some(code) = answer {
                say(&mut client, code);
            }
            return;
        }
    };
    let (upstream, limited) = match side.way(&target, port, system) {
        Way::Refused(why) => {
            log::info!("a linked computer's browser: a connection refused ({why})");
            return say(&mut client, NOT_ALLOWED);
        }
        Way::Direct(at) => (
            first_that_answers(system, &at, limits.connect_time, limits.connect_time * 3),
            true,
        ),
        Way::Local(first) => (
            door()
                .ok()
                .and_then(|at| to_loopback(at, first, port, limits)),
            false,
        ),
        Way::Host(to) => (
            door()
                .ok()
                .and_then(|at| through(at, &to, port, limits).ok()),
            false,
        ),
    };
    let Some(upstream) = upstream else {
        return say(&mut client, UNREACHABLE);
    };
    let _ = upstream.set_nodelay(true);
    if client.write_all(&answer(OK)).is_ok() {
        relay(client, upstream, limits.idle, limited);
    }
}

/// A connection to the first of `at` that answers in `each`; no other one is tried after `whole`, so a name with
/// hundreds of silent addresses does not hold its thread for an hour.
fn first_that_answers(
    system: &dyn Lookup,
    at: &[SocketAddr],
    each: Duration,
    whole: Duration,
) -> Option<TcpStream> {
    let end = Instant::now() + whole;
    at.iter().find_map(|a| {
        let left = end.checked_duration_since(Instant::now())?.min(each);
        (!left.is_zero())
            .then(|| system.dial(a, left).ok())
            .flatten()
    })
}

/// A connection to the host's loopback at `port`: `first`'s address, and the other one as soon as that one is refused,
/// or beside it when it has not answered in [`SECOND`]. The first yes is taken and the other one is closed.
fn to_loopback(door_port: u16, first: Local, port: u16, limits: Limits) -> Option<TcpStream> {
    let (tell, told) = std::sync::mpsc::channel();
    let mut open = 0;
    for ip in first.addresses() {
        let tell = tell.clone();
        let asking = std::thread::Builder::new()
            .name("flare-hostproxy-ask".into())
            .stack_size(128 * 1024)
            .spawn(move || {
                let _ = tell.send(through(door_port, &Target::Ip(ip), port, limits).ok());
            });
        if asking.is_err() {
            continue;
        }
        open += 1;
        // sync-ok: a connection's own thread, 50 ms
        match told.recv_timeout(SECOND) {
            Ok(Some(s)) => return Some(s),
            Ok(None) => open -= 1,
            Err(_) => {}
        }
    }
    // Each asker ends in its own time and tells; one that could not has let go of its end.
    drop(tell);
    // sync-ok: a connection's own thread; each asker has `connect_time`
    (0..open).find_map(|_| told.recv().ok().flatten())
}

/// An answer with no address in it: a browser reads only its code.
fn answer(code: u8) -> [u8; 10] {
    [5, code, 0, 1, 0, 0, 0, 0, 0, 0]
}

fn say(client: &mut TcpStream, code: u8) {
    let _ = client.write_all(&answer(code));
    let _ = client.shutdown(std::net::Shutdown::Write);
}

/// Fills `buf` before `end`, however few bytes come at a time.
fn fill(s: &mut TcpStream, buf: &mut [u8], end: Instant) -> io::Result<()> {
    let mut at = 0;
    while at < buf.len() {
        let left = end
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)?;
        s.set_read_timeout(Some(left))?;
        match s.read(&mut buf[at..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => at += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Reads the greeting and the request: where to, or the answer to refuse with (None: just close). Exactly the bytes of
/// the request are read, so what the browser sent after them is still there for the tunnel.
fn read_ask(c: &mut TcpStream, limits: Limits) -> Result<(Target, u16), Option<u8>> {
    let end = Instant::now() + limits.head_time;
    let get = |c: &mut TcpStream, buf: &mut [u8]| fill(c, buf, end).map_err(|_| None);
    let mut two = [0u8; 2];
    get(c, &mut two)?;
    let [version, count] = two;
    if version != 5 {
        return Err(None);
    }
    let mut ways = vec![0u8; usize::from(count)];
    get(c, &mut ways)?;
    // Only "no sign-in" is known here; a client without it is told so and closed.
    let known = ways.contains(&0);
    c.write_all(&[5, if known { 0 } else { 0xff }])
        .map_err(|_| None)?;
    if !known {
        return Err(None);
    }
    let mut head = [0u8; 4];
    get(c, &mut head)?;
    if head[0] != 5 {
        return Err(Some(FAILED));
    }
    let target = match head[3] {
        1 => {
            let mut a = [0u8; 4];
            get(c, &mut a)?;
            Target::Ip(Ipv4Addr::from(a).into())
        }
        4 => {
            let mut a = [0u8; 16];
            get(c, &mut a)?;
            Target::Ip(Ipv6Addr::from(a).into())
        }
        3 => {
            let mut n = [0u8; 1];
            get(c, &mut n)?;
            let mut a = vec![0u8; usize::from(n[0])];
            get(c, &mut a)?;
            Target::Name(String::from_utf8(a).map_err(|_| Some(NOT_ALLOWED))?)
        }
        _ => return Err(Some(NO_SUCH_ADDRESS)),
    };
    get(c, &mut two)?;
    // Only CONNECT: no listening for a page, and no UDP, which would go past every check here.
    if head[1] != 1 {
        return Err(Some(NO_SUCH_COMMAND));
    }
    Ok((target, u16::from_be_bytes(two)))
}

/// A connection to `to` through the SOCKS door on `door_port` of this PC's loopback.
fn through(door_port: u16, to: &Target, port: u16, limits: Limits) -> io::Result<TcpStream> {
    let at = SocketAddr::from((Ipv4Addr::LOCALHOST, door_port));
    let mut s = TcpStream::connect_timeout(&at, limits.connect_time)?;
    let end = Instant::now() + limits.connect_time;
    let refused = || io::Error::from(io::ErrorKind::ConnectionRefused);
    s.write_all(&[5, 1, 0])?;
    let mut two = [0u8; 2];
    fill(&mut s, &mut two, end)?;
    if two != [5, 0] {
        return Err(refused());
    }
    let mut ask = vec![5, 1, 0];
    match to {
        Target::Ip(IpAddr::V4(a)) => {
            ask.push(1);
            ask.extend(a.octets());
        }
        Target::Ip(IpAddr::V6(a)) => {
            ask.push(4);
            ask.extend(a.octets());
        }
        Target::Name(n) => {
            ask.push(3);
            ask.push(u8::try_from(n.len()).map_err(|_| refused())?);
            ask.extend(n.as_bytes());
        }
    }
    ask.extend(port.to_be_bytes());
    s.write_all(&ask)?;
    let mut head = [0u8; 4];
    fill(&mut s, &mut head, end)?;
    if head[..2] != [5, 0] {
        return Err(refused());
    }
    // The address it says it sends from: read past, so the next byte is the server's.
    let rest = match head[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0u8; 1];
            fill(&mut s, &mut n, end)?;
            usize::from(n[0])
        }
        _ => return Err(refused()),
    };
    fill(&mut s, &mut vec![0u8; rest + 2], end)?;
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cloud computer's keys have many names: each is refused, and a dev server with a like name is not.
    #[test]
    fn every_name_of_a_cloud_computers_keys_is_refused() {
        for n in [
            "metadata",
            "METADATA.",
            "instance-data",
            "metadata.google.internal",
            "Metadata.Google.Internal.",
            "instance-data.ec2.internal",
            "instance-data.eu-north-1.compute.internal",
            "a.metadata.google.internal",
        ] {
            let plain = n.trim_end_matches('.').to_ascii_lowercase();
            assert!(names_keys(&plain), "{n}");
        }
        for n in [
            "metadata-app",
            "my-metadata.internal",
            "metadata.local",
            "box.internal",
            "internal",
        ] {
            assert!(!names_keys(n), "{n}");
        }
    }

    /// The side of an address is the proxy's own answer for it: what the public proxy refuses is never public here, and
    /// what goes to a public server is never the host's.
    #[test]
    fn a_page_is_the_hosts_only_when_its_connection_goes_to_the_host() {
        for (url, side) in [
            ("http://localhost:5173/", Side::Host),
            ("HTTPS://App.LocalHost/x", Side::Host),
            ("http://localhost./", Side::Host),
            ("http://127.1:80/", Side::Host),
            ("http://0x7f000001/", Side::Host),
            ("http://[::1]:3000/", Side::Host),
            ("http://[::ffff:10.0.0.1]/", Side::Host),
            ("http://10.9.8.7/", Side::Host),
            ("http://box/", Side::Host),
            ("http://box.local/", Side::Host),
            ("https://example.com/", Side::Public),
            ("https://localhost.example.com/", Side::Public),
            ("https://example.com/?u=http://localhost/", Side::Public),
            ("http://localhost@example.com/", Side::Public),
            ("https://8.8.8.8/", Side::Public),
            // Refused everywhere: never the host's.
            ("http://169.254.169.254/", Side::Public),
            ("http://metadata/", Side::Public),
            ("http://localhost:0/", Side::Public),
            ("http://a b/", Side::Public),
        ] {
            assert_eq!(Side::of(url), Some(side), "{url}");
            let Ok(u) = url::Url::parse(url) else {
                continue;
            };
            let t = Target::Name(u.host_str().unwrap().into());
            let port = u.port_or_known_default().unwrap();
            let host = matches!(way(&t, port, &Fake), Way::Local(_) | Way::Host(_));
            assert_eq!(host, side == Side::Host, "{url}");
            let shut = Side::Public.way(&t, port, &Fake);
            assert!(
                !matches!(shut, Way::Local(_) | Way::Host(_)),
                "{url}: {shut:?}"
            );
        }
        for url in [
            "about:blank",
            "blob:http://localhost/1",
            "data:text/html,x",
            "",
        ] {
            assert_eq!(Side::of(url), None, "{url}");
        }
    }

    #[test]
    fn the_browsers_arguments_hold_every_wall_and_are_the_same_each_time() {
        let a = browser_arguments(50123);
        for part in [
            crate::app::WEBRTC_POLICY_FLAG,
            "--proxy-server=socks5://127.0.0.1:50123 ",
            "--proxy-bypass-list=<-loopback> ",
            "--host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE 127.0.0.1\" ",
            "--disable-blink-features=DocumentPictureInPictureAPI,WebShare,EyeDropperAPI,WebUSB,WebHID,Serial,WebBluetooth,FileSystemAccessLocal ",
            "--blink-settings=pictureInPictureEnabled=false ",
        ] {
            assert!(a.contains(part), "{part}: {a}");
        }
        // Never an empty list, which lets Windows sign in on its own.
        assert!(a.ends_with("--auth-server-allowlist=flare.invalid"), "{a}");
        assert_eq!(a, browser_arguments(50123));
    }

    /// Names with the addresses they point at; every address of `2606:4700:1::/64` and `8.8.4.4` is too near.
    struct Fake;

    impl Lookup for Fake {
        fn resolve(&self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
            let ips: &[&str] = match name {
                "example.com" => &["2606:4700::1111", "8.8.8.8"],
                "to-private.example" => &["192.168.1.1", "10.0.0.1", "fd00::1"],
                "to-loopback.example" => &["127.0.0.1", "::1"],
                "to-own.example" => &["8.8.4.4"],
                "mapped-near.example" => &["::ffff:8.8.4.4"],
                "mapped-private.example" => &["::ffff:10.0.0.1", "::ffff:127.0.0.1"],
                "mapped-public.example" => &["::ffff:8.8.8.8"],
                "to-neighbour.example" => &["2606:4700:1::9"],
                "mixed.example" => &["127.0.0.1", "2606:4700:1::9", "8.8.8.8"],
                _ => return Err(io::ErrorKind::NotFound.into()),
            };
            Ok(ips
                .iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), port))
                .collect())
        }

        fn too_near(&self, ip: IpAddr) -> bool {
            ip == ip4("8.8.4.4") || same_network(ip, "2606:4700:1::1".parse().unwrap())
        }
    }

    fn ip4(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn name(s: &str) -> Target {
        Target::Name(s.into())
    }

    fn ip(s: &str) -> Target {
        Target::Ip(s.parse().unwrap())
    }

    #[test]
    fn every_spelling_of_this_computer_means_the_host() {
        for (first, spelled) in [
            (
                Local::V6,
                vec![
                    name("localhost"),
                    name("LocalHost."),
                    name("localhost.."),
                    name("app.localhost"),
                    name("a.b.localhost."),
                    name("::1"),
                    name("[::1]"),
                    name("0:0:0:0:0:0:0:1"),
                    ip("::1"),
                    ip("::"),
                ],
            ),
            (
                Local::V4,
                vec![
                    name("127.0.0.1"),
                    name("127.0.0.1."),
                    name("127.1"),
                    name("127.0.1"),
                    name("0177.0.0.1"),
                    name("0x7f.1"),
                    name("0X7F000001"),
                    name("2130706433"),
                    name("017700000001"),
                    name("0"),
                    name("0x"),
                    name("::ffff:7f00:1"),
                    name("[::ffff:127.0.0.1]"),
                    ip("127.0.0.1"),
                    ip("127.8.9.10"),
                    ip("0.0.0.0"),
                    ip("::ffff:127.0.0.1"),
                    ip("::ffff:0.0.0.0"),
                ],
            ),
        ] {
            for t in spelled {
                assert_eq!(way(&t, 5173, &Fake), Way::Local(first), "{t:?}");
            }
        }
    }

    /// The name is looked up once, and what is connected to is what that one lookup gave: a name that points somewhere
    /// else the next time has nobody to tell.
    #[test]
    fn a_name_that_changes_after_the_check_is_never_asked_again() {
        struct Changes(std::cell::Cell<usize>);
        impl Lookup for Changes {
            fn resolve(&self, _: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
                self.0.set(self.0.get() + 1);
                let ip = if self.0.get() == 1 {
                    "8.8.8.8"
                } else {
                    "127.0.0.1"
                };
                Ok(vec![SocketAddr::new(ip.parse().unwrap(), port)])
            }
            fn too_near(&self, _: IpAddr) -> bool {
                false
            }
        }
        let names = Changes(Default::default());
        let got = way(&name("rebind.example"), 80, &names);
        assert_eq!(got, Way::Direct(vec!["8.8.8.8:80".parse().unwrap()]));
        assert_eq!(names.0.get(), 1);
        // Asked anew, the new answer is checked anew.
        assert!(matches!(
            way(&name("rebind.example"), 80, &names),
            Way::Refused(_)
        ));
    }

    /// An IPv4 address in its IPv6 clothes is checked as the IPv4 one: this PC and its neighbours are known in it.
    #[test]
    fn an_ipv4_address_inside_an_ipv6_one_is_checked_as_ipv4() {
        for t in [name("mapped-near.example"), name("mapped-private.example")] {
            assert!(matches!(way(&t, 80, &Fake), Way::Refused(_)), "{t:?}");
        }
        assert_eq!(
            way(&name("mapped-public.example"), 80, &Fake),
            Way::Direct(vec!["8.8.8.8:80".parse().unwrap()])
        );
    }

    /// No address here answers (nothing is sent past this PC: port 1 of its own loopback).
    #[test]
    fn a_name_with_many_silent_addresses_ends_in_time() {
        let at = vec![SocketAddr::from(([127, 0, 0, 1], 1)); 2000];
        let from = Instant::now();
        let whole = Duration::from_millis(400);
        assert!(first_that_answers(&System, &at, Duration::from_millis(100), whole).is_none());
        assert!(from.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_private_address_or_a_local_name_goes_to_the_host_as_it_is() {
        for a in [
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.10",
            "100.64.0.1",
            "fd00::1",
            "fe80::1",
        ] {
            assert_eq!(way(&ip(a), 80, &Fake), Way::Host(ip(a)), "{a}");
            assert_eq!(way(&name(a), 80, &Fake), Way::Host(ip(a)), "{a} as a name");
        }
        assert_eq!(
            way(&ip("::ffff:10.0.0.1"), 80, &Fake),
            Way::Host(ip("10.0.0.1"))
        );
        for n in ["box", "box.local", "nas.lan", "db.internal", "x.home.arpa"] {
            assert_eq!(way(&name(n), 80, &Fake), Way::Host(name(n)), "{n}");
        }
        assert_eq!(
            way(&name("Box.LOCAL."), 80, &Fake),
            Way::Host(name("box.local"))
        );
    }

    #[test]
    fn a_public_name_or_address_goes_direct_to_what_was_checked() {
        let at = |s: &str| SocketAddr::new(s.parse().unwrap(), 443);
        assert_eq!(
            way(&name("example.com"), 443, &Fake),
            Way::Direct(vec![at("2606:4700::1111"), at("8.8.8.8")])
        );
        assert_eq!(
            way(&ip("8.8.8.8"), 443, &Fake),
            Way::Direct(vec![at("8.8.8.8")])
        );
        assert_eq!(
            way(&ip("2606:4700::1111"), 443, &Fake),
            Way::Direct(vec![at("2606:4700::1111")])
        );
        // Only the checked one of three is left.
        assert_eq!(
            way(&name("mixed.example"), 443, &Fake),
            Way::Direct(vec![at("8.8.8.8")])
        );
    }

    #[test]
    fn a_public_name_that_leads_inside_is_refused_and_never_sent_to_the_host() {
        for t in [
            name("to-private.example"),
            name("to-loopback.example"),
            name("to-own.example"),
            name("to-neighbour.example"),
            name("not-there.example"),
            ip("8.8.4.4"),
            ip("2606:4700:1::9"),
        ] {
            assert!(matches!(way(&t, 443, &Fake), Way::Refused(_)), "{t:?}");
        }
    }

    #[test]
    fn what_is_no_plain_host_or_on_no_network_is_refused() {
        for t in [
            name(""),
            name("."),
            name("-oProxyCommand=x"),
            name("a b"),
            name("a/b"),
            name("user@box"),
            name("box:80"),
            name("b\u{f8}x.local"),
            name("a\nb"),
            name("localhost\0.example"),
            name("fe80::1%eth0"),
            name("[::1%1]"),
            name("[127.0.0.1]"),
            name("::127.0.0.1"),
            name("1.2.3.4.5"),
            name("%31%32%37.0.0.1"),
            name("127.0.0.1%00"),
            name(".localhost"),
            name(&"a".repeat(254)),
            ip("169.254.169.254"),
            name("169.254.169.254"),
            ip("::ffff:169.254.169.254"),
            ip("fd00:ec2::254"),
            ip("fd00:ec2::23"),
            ip("fd20:ce::254"),
            ip("fe80::a9fe:a9fe"),
            ip("100.100.100.200"),
            name("0xa9fea9fe"),
            name("metadata"),
            name("instance-data"),
            name("Metadata.Google.Internal."),
            ip("224.0.0.1"),
            ip("255.255.255.255"),
            ip("192.0.2.1"),
            ip("ff02::1"),
            ip("64:ff9b::a00:1"),
            ip("2002:a00:1::1"),
        ] {
            assert!(matches!(way(&t, 80, &Fake), Way::Refused(_)), "{t:?}");
        }
        assert!(matches!(way(&name("localhost"), 0, &Fake), Way::Refused(_)));
    }

    #[test]
    fn a_neighbour_is_in_the_same_network() {
        for (a, b, same) in [
            ("2606:4700:1:2::1", "2606:4700:1:2:ffff::9", true),
            ("2606:4700:1:2::1", "2606:4700:1:3::1", false),
            ("8.8.8.1", "8.8.8.254", true),
            ("8.8.8.1", "8.8.9.1", false),
            ("8.8.8.1", "2606:4700::1", false),
        ] {
            assert_eq!(
                same_network(a.parse().unwrap(), b.parse().unwrap()),
                same,
                "{a} {b}"
            );
        }
    }

    /// The real one, with no packet sent: this PC's own address toward the internet is near, also as a neighbour.
    #[test]
    fn this_pcs_own_address_is_near() {
        for (any, far) in [
            ("0.0.0.0:0", "8.8.8.8:53"),
            ("[::]:0", "[2606:4700::1111]:53"),
        ] {
            let Ok(own) = UdpSocket::bind(any)
                .and_then(|s| s.connect(far).map(|()| s))
                .and_then(|s| s.local_addr())
            else {
                continue;
            };
            assert!(beside_this_pc(own.ip()));
            assert!(System.too_near(own.ip()));
        }
    }
}
