//! What the browser of a remote tab rests on, measured in a real WebView2 (Windows only; empty elsewhere): a SOCKS5
//! proxy takes everything a page sends, `localhost` included; no name is looked up beside it; no server gets a
//! Windows sign-in from it; a public page reaches nothing of the linked computer; and no other program may use the
//! proxy. Microsoft can change what a browser flag does, so this stays with the tests: a runtime
//! that no longer obeys one turns it red.
//!
//! Every test first shows, with a browser that has no such flags, that its own instrument works: a silence alone would
//! also come from a probe that never ran. Nothing is on screen, each browser has a throwaway folder, and every server
//! is on this PC's loopback.

#![cfg(windows)]

mod browser;
mod crossing;
mod panel;
mod servers;

use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use browser::{Browser, turn};
use flare_surfaces::hostproxy::{self, Callers, Lookup, Proxy, Side};
use flare_surfaces::netproxy::Limits;
use servers::{Asked, Site, socks};

/// The certificate of the TLS servers here is nobody's: only these tests take it.
const TEST_CERT: &str = "--ignore-certificate-errors";

/// The public names the proxy was asked for. It finds only `*.example.com`, at a public address that leads to the test's
/// own server on the same port, so nothing leaves this PC.
#[derive(Default)]
struct Names(Mutex<BTreeSet<String>>);

impl Lookup for Names {
    fn resolve(&self, name: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
        self.0.lock().unwrap().insert(format!("{name}:{port}"));
        name.ends_with(".example.com")
            .then(|| vec![SocketAddr::from(([8, 8, 8, 8], port))])
            .ok_or(io::ErrorKind::NotFound.into())
    }

    fn dial(&self, at: &SocketAddr, limit: Duration) -> io::Result<TcpStream> {
        TcpStream::connect_timeout(&([127, 0, 0, 1], at.port()).into(), limit)
    }

    fn too_near(&self, _: IpAddr) -> bool {
        false
    }
}

/// Flare's own two proxies with a stand-in for `ssh -D` behind them, which leads each port to another one.
struct Walls {
    own: Proxy,
    public: Proxy,
    names: Arc<Names>,
    ssh: Arc<Asked>,
}

fn walls(ports: Vec<(u16, u16)>) -> Walls {
    let (door, ssh) = socks(ports);
    let names = Arc::new(Names::default());
    let start = |side| start(side, &names, Arc::new(move || Ok(door)));
    Walls {
        own: start(Side::Host),
        public: start(Side::Public),
        names: Arc::clone(&names),
        ssh,
    }
}

fn start(side: Side, names: &Arc<Names>, door: hostproxy::Door) -> Proxy {
    let names: Arc<dyn Lookup + Send + Sync> = Arc::clone(names) as _;
    hostproxy::start(side, Arc::default(), names, door, Limits::default()).unwrap()
}

/// A browser behind `proxy`, which knows it. `more` comes after the walls' own arguments.
fn behind(proxy: &Proxy, more: &str, private: bool) -> Browser {
    let args = hostproxy::browser_arguments(proxy.port);
    let b = Browser::start(&format!("{args} {more} {TEST_CERT}"), private);
    proxy.callers.browser_is(b.pid());
    b
}

/// Every probe of `page.html` that a server hears over TCP.
fn labels() -> BTreeSet<String> {
    let mut l = BTreeSet::from(["fetch-subname".to_string()]);
    for h in ["name", "v4", "v6"] {
        for p in [
            "fetch-http",
            "fetch-https",
            "ws",
            "wss",
            "redirect",
            "redirect-tls",
            "bounce",
            "bounce-tls",
            "frame-http",
            "frame-https",
            "image",
            "beacon",
            "events",
            "popup",
            "worker-http",
            "worker-https",
            "worker-ws",
            "worker-wss",
            "service-http",
            "service-https",
            "service-ws",
            "service-wss",
        ] {
            l.insert(format!("{p}-{h}"));
        }
    }
    l
}

/// Two servers have the same port numbers: this PC's ("secret") and, behind the proxy, the host's. The page asks for
/// `localhost`, `127.0.0.1` and `[::1]` in every way a page has. With the walls each of them reaches the host's server
/// and not one connection or datagram reaches this PC's. With none, each of them reaches this PC's.
#[test]
fn everything_a_page_asks_of_localhost_goes_through_the_socks_proxy() {
    for walled in [false, true] {
        let (viewer, host) = (Site::start("secret"), Site::start("host"));
        let walls = walls(vec![(viewer.plain, host.plain), (viewer.tls, host.tls)]);
        let b = if walled {
            behind(&walls.own, "", false)
        } else {
            Browser::start(TEST_CERT, false)
        };
        let at = format!("walled: {walled}, runtime {}", b.version());
        let page = format!("http://localhost:{}/page?s={}", viewer.plain, viewer.tls);
        assert!(b.go(&page), "{at}: the page loads");
        assert_eq!(b.say("window.go()"), "\"started\"", "{at}");
        let (heard, word) = if walled {
            (&host, "host")
        } else {
            (&viewer, "secret")
        };
        turn(Duration::from_secs(30), || {
            labels().iter().all(|l| heard.seen.hit(l))
        });
        // What goes over UDP takes a moment more, and a server that must hear nothing is given one.
        turn(Duration::from_secs(5), || false);
        let missing: Vec<_> = labels()
            .into_iter()
            .filter(|l| !heard.seen.hit(l))
            .collect();
        assert!(
            missing.is_empty(),
            "{at}: never reached {word}: {missing:?}"
        );
        // The pages got an answer too, and no other one: a web socket opens and works through the proxy.
        let said: serde_json::Value = serde_json::from_str(&b.say("window.__said")).unwrap();
        for l in labels() {
            let read_back = ["fetch", "ws", "redirect", "bounce", "worker"]
                .iter()
                .any(|p| l.starts_with(p));
            if read_back {
                assert_eq!(said[&l], word, "{at}: {l}");
            }
        }
        let count = |s: &Site| {
            let of = |n: &std::sync::atomic::AtomicUsize| n.load(Ordering::SeqCst);
            (of(&s.seen.accepts), of(&s.seen.peer), of(&s.seen.quic))
        };
        if walled {
            assert_eq!(
                count(&viewer),
                (0, 0, 0),
                "{at}: this PC's own server heard something"
            );
            assert_eq!(
                (count(&host).1, count(&host).2),
                (0, 0),
                "{at}: no UDP at all"
            );
            let asked = walls.ssh.seen.lock().unwrap();
            assert!(
                asked
                    .keys()
                    .all(|k| k.starts_with("1 v4 127.0.0.1:") || k.starts_with("1 v6 ::1:")),
                "{at}: ssh is asked for connections to the host's loopback alone: {asked:?}"
            );
        } else {
            let (_, peer, quic) = count(&viewer);
            assert!(
                peer > 0 && quic > 0,
                "{at}: WebRTC {peer} and WebTransport {quic} are heard"
            );
            assert!(
                walls.ssh.seen.lock().unwrap().is_empty(),
                "{at}: no proxy is used"
            );
        }
        b.close(|_| ());
    }
}

/// ssh is down, dies under an open page, or the proxy itself is gone: the page fails. The browser never turns to this
/// PC's own server on the same port instead.
#[test]
fn a_browser_whose_ssh_or_proxy_is_gone_never_turns_to_this_pc() {
    let (viewer, host) = (Site::start("secret"), Site::start("host"));
    let (page, blank) = (
        format!("http://localhost:{}/page?s={}", viewer.plain, viewer.tls),
        format!("http://127.0.0.1:{}/blank", viewer.plain),
    );
    let heard = |s: &Site| s.seen.accepts.load(Ordering::SeqCst);

    let (ssh, _) = socks(vec![(viewer.plain, host.plain), (viewer.tls, host.tls)]);
    let (up, asked) = (Arc::new(AtomicBool::new(false)), Arc::default());
    let (is_up, asks): (_, Arc<AtomicUsize>) = (Arc::clone(&up), Arc::clone(&asked));
    let door: hostproxy::Door = Arc::new(move || {
        asks.fetch_add(1, Ordering::SeqCst);
        is_up
            .load(Ordering::SeqCst)
            .then_some(ssh)
            .ok_or_else(|| "down".into())
    });
    let b = behind(&start(Side::Host, &Arc::default(), door), "", false);
    assert!(!b.go(&page), "ssh is down, and a page loaded");
    assert!(asked.load(Ordering::SeqCst) > 0, "the proxy was asked");
    up.store(true, Ordering::SeqCst);
    assert!(b.go(&page), "ssh is up again: the host's page loads");
    assert!(host.seen.accepts.load(Ordering::SeqCst) > 0);
    // Now it dies, and the page asks in every way it has.
    up.store(false, Ordering::SeqCst);
    let before = asked.load(Ordering::SeqCst);
    assert_eq!(b.say("window.go()"), "\"started\"");
    let tried = turn(Duration::from_secs(20), || {
        asked.load(Ordering::SeqCst) > before + 5
    });
    assert!(tried, "the page asked the proxy");
    turn(Duration::from_secs(3), || false);
    assert!(!b.go(&blank));
    b.close(|_| ());

    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let gone = nobody.local_addr().unwrap().port();
    drop(nobody);
    let args = hostproxy::browser_arguments(gone);
    let b = Browser::start(&format!("{args} {TEST_CERT}"), false);
    assert!(!b.go(&page) && !b.go(&blank), "no proxy, and a page loaded");
    b.close(|_| ());
    assert_eq!(heard(&viewer), 0, "this PC's own server heard something");

    // The instrument: a browser with no walls does load both of them from here.
    let b = Browser::start(TEST_CERT, false);
    assert!(b.go(&page) && b.go(&blank));
    b.close(|_| ());
    assert!(heard(&viewer) > 0);
}

/// A page of a public site asks for the linked computer in every way a page has: `localhost`, its addresses, a name
/// with no dot, a local name and a private address, by frames, requests, images, beacons, web sockets, pop-ups, a
/// worker, a service worker and redirects of its own server. In the browser of public sites not one connection reaches
/// the computer. The same page in the browser of the computer's own pages reaches it in all of them, so each silence is
/// the proxy's; that is why no public page may ever be in that one.
///
/// The browser's own guard is no help (it asks nothing here), and its request event is no wall: it is told of no web
/// socket, which this prints.
#[test]
fn a_public_page_reaches_nothing_of_the_linked_computer() {
    for scheme in ["http", "https"] {
        let (host, site) = (Site::start("host"), Site::start("public"));
        let walls = walls(vec![(host.plain, host.plain), (host.tls, host.tls)]);
        let at = if scheme == "http" {
            site.plain
        } else {
            site.tls
        };
        let page = format!(
            "{scheme}://public.example.com:{at}/page?more&s={}&p={}",
            host.tls, host.plain
        );
        // A service worker is for https pages alone, and an https page may not mix in what is plain, save `localhost`.
        let wanted: BTreeSet<String> = labels()
            .into_iter()
            .chain(["dotless", "local", "private"].iter().flat_map(|h| {
                ["fetch-https", "wss", "bounce-tls", "frame-https", "popup"]
                    .iter()
                    .map(move |w| format!("{w}-{h}"))
            }))
            .filter(|l| scheme == "https" || !l.starts_with("service"))
            .collect();

        let b = behind(&walls.own, "", false);
        assert!(b.go(&page), "{scheme}: the public page loads");
        assert_eq!(b.say("window.go()"), "\"started\"");
        turn(Duration::from_secs(30), || {
            wanted.iter().all(|l| host.seen.hit(l))
        });
        let hits: BTreeSet<String> = host.seen.hits.lock().unwrap().keys().cloned().collect();
        let missing: Vec<_> = wanted.difference(&hits).collect();
        assert!(missing.is_empty(), "{scheme}: the control: {missing:?}");
        println!(
            "a public {scheme} page, runtime {}: permissions asked {}, reached and not told by the request event: {:?}",
            b.version(),
            b.permissions.get(),
            hits.difference(&b.told.borrow()).collect::<Vec<_>>()
        );
        b.close(|_| ());
        // What it opened is over; from here on every connection is the next browser's.
        turn(Duration::from_secs(1), || false);
        let before = host.seen.accepts.load(Ordering::SeqCst);
        walls.ssh.seen.lock().unwrap().clear();

        let b = behind(&walls.public, "", false);
        assert!(b.go(&page), "{scheme}: the public page loads");
        assert_eq!(b.say("window.go()"), "\"started\"");
        // Its own site answers while the rest fails, and every answer it can read is a failure.
        let read = |l: &&String| {
            ["fetch", "ws", "redirect", "bounce", "worker"]
                .iter()
                .any(|p| l.starts_with(p))
        };
        let said =
            || -> serde_json::Value { serde_json::from_str(&b.say("window.__said")).unwrap() };
        turn(Duration::from_secs(30), || {
            let said = said();
            wanted.iter().filter(read).all(|l| said[l].is_string())
        });
        turn(Duration::from_secs(5), || false);
        let said = said();
        for l in wanted.iter().filter(read) {
            assert_eq!(said[l], "error", "{scheme}: {l}");
        }
        b.say("fetch('/hit/own')");
        assert!(
            turn(Duration::from_secs(10), || site.seen.hit("own")),
            "{scheme}: the public site itself is reached"
        );
        assert_eq!(
            host.seen.accepts.load(Ordering::SeqCst),
            before,
            "{scheme}: the computer heard something"
        );
        let udp = [&host.seen.peer, &host.seen.quic].map(|n| n.load(Ordering::SeqCst));
        assert_eq!(
            udp,
            [0, 0],
            "{scheme}: a datagram reached the computer's port"
        );
        assert!(
            walls.ssh.seen.lock().unwrap().is_empty(),
            "{scheme}: ssh was asked"
        );
        b.close(|_| ());
    }
}

/// Another program on this PC asks the proxy for the linked computer while the browser uses it: it gets not one byte.
/// The same program gets through a proxy that takes everyone.
#[test]
fn another_program_gets_nothing_from_the_browsers_proxy() {
    let host = Site::start("host");
    let walls = walls(vec![(host.plain, host.plain)]);
    let open = hostproxy::start(
        Side::Host,
        Arc::new(Callers::any_program()),
        Arc::new(Names::default()),
        {
            let (door, _) = socks(vec![(host.plain, host.plain)]);
            Arc::new(move || Ok(door))
        },
        Limits::default(),
    )
    .unwrap();
    // A process this test starts, as the browser is one: only being the browser's own counts.
    let other = |port: u16| {
        let script = format!(
            "$s = [Net.Sockets.TcpClient]::new('127.0.0.1', {port}).GetStream(); $s.ReadTimeout = 5000; \
             $b = [byte[]]::new(2); $n = 0; \
             try {{ $s.Write([byte[]](5, 1, 0), 0, 3); $n = $s.Read($b, 0, 2) }} catch {{ $n = 0 }}; \
             \"read $n $b\""
        );
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let b = behind(&walls.own, "", false);
    let page = format!("http://localhost:{}/blank", host.plain);
    assert!(b.go(&page));
    assert_eq!(other(walls.own.port), "read 0 0 0");
    assert_eq!(other(open.port), "read 2 5 0", "the instrument");
    assert!(b.go(&page), "the browser still has it");
    // Not known, not taken: the browser itself, once the proxy is told of another one.
    walls.own.callers.browser_is(std::process::id());
    walls.own.callers.browser_is(0);
    // By another name of the computer: a connection it holds ready for the first one is still its own.
    let page = page.replace("localhost", "127.0.0.1");
    assert!(!b.go(&page), "no browser is known");
    b.close(|_| ());
}

/// The names below `word` that the browser tries, one for each way.
const HINTS: [&str; 6] = [
    "dns-prefetch",
    "preconnect",
    "prefetch",
    "fetch",
    "socket",
    "page",
];

/// Which of [`HINTS`]' names were looked up, from the browser's own network log: started lookups, by the system or by
/// the browser's own resolver. A name it only thought about (`MANAGER_REQUEST`) is none.
fn looked_up(folder: &Path, word: &str) -> (usize, BTreeSet<String>) {
    let text = std::fs::read_to_string(folder.join("net.json")).expect("the network log is there");
    let v: serde_json::Value = serde_json::from_str(&text).expect("the network log is whole");
    let kinds = v["constants"]["logEventTypes"].as_object().unwrap();
    let mut found = BTreeSet::new();
    let events = v["events"].as_array().unwrap();
    for e in events {
        let kind = kinds.iter().find(|(_, n)| **n == e["type"]);
        let kind = kind.map_or("", |(k, _)| k.as_str());
        let started = kind.starts_with("DNS_TRANSACTION")
            || kind.starts_with("HOST_RESOLVER_SYSTEM_TASK")
            || kind.starts_with("HOST_RESOLVER_DNS_TASK")
            || kind == "HOST_RESOLVER_MANAGER_JOB";
        if started {
            let what = e["params"].to_string();
            let named = |h: &&str| {
                // `fetch.` is also the end of `prefetch.`: the character before it is none of a name's.
                let n = format!("{h}.{word}");
                what.match_indices(&n).any(|(i, _)| {
                    !what[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '-')
                })
            };
            found.extend(HINTS.iter().filter(|h| named(h)).map(|h| h.to_string()));
        }
    }
    (events.len(), found)
}

/// The proxy gets the names; no lookup of the browser's own starts, not for a hint (`dns-prefetch`) either. With no
/// walls the same log shows the lookups.
#[test]
fn no_name_is_looked_up_beside_the_proxy() {
    for walled in [false, true] {
        let host = Site::start("host");
        let walls = walls(vec![(host.plain, host.plain)]);
        let log = "--log-net-log=\"{folder}\\net.json\"";
        let b = if walled {
            behind(&walls.own, log, false)
        } else {
            Browser::start(log, false)
        };
        let at = format!("walled: {walled}, runtime {}", b.version());
        assert!(
            b.go(&format!("http://localhost:{}/blank", host.plain)),
            "{at}"
        );
        // A name of this run only, so no cache answers for it.
        let word = format!("flare-trial-{}.test", std::process::id());
        b.say(&format!(
            "for (const rel of ['dns-prefetch', 'preconnect', 'prefetch']) {{ \
               const l = document.createElement('link'); l.rel = rel; \
               l.href = `http://${{rel}}.{word}/`; document.head.append(l); }} \
             fetch('http://fetch.{word}/').catch(() => 0); new WebSocket('ws://socket.{word}/'); 1"
        ));
        turn(Duration::from_secs(5), || false);
        b.go(&format!("http://page.{word}/"));
        let (events, found) = b.close(|folder| looked_up(folder, &word));
        assert!(events > 0, "{at}: the log has events");
        if walled {
            assert!(found.is_empty(), "{at}: looked up: {found:?}");
            // The proxy never sees a name that is only looked up ahead.
            for n in HINTS.iter().filter(|h| **h != "dns-prefetch") {
                let line = format!("{n}.{word}:80");
                assert!(
                    walls.names.0.lock().unwrap().contains(&line),
                    "{at}: {n} asked the proxy"
                );
            }
        } else {
            // Each way is seen in the log, so its absence above is an absence.
            let all: BTreeSet<String> = HINTS.iter().map(|h| h.to_string()).collect();
            assert_eq!(found, all, "{at}: the log does not show every lookup");
        }
    }
}

/// Asks the browser for a Windows sign-in on every one of `names`, as a page, a page's request and a web socket, and as
/// a page that acts like the proxy (`407`), in a browser with the walls and `arguments`, or with none. Answers the requests that carried a sign-in, by label, header and scheme.
fn signed(arguments: Option<&str>, private: bool, names: &[&str]) -> (Vec<String>, usize) {
    let host = Site::start("host");
    let walls = walls(vec![(host.plain, host.plain), (host.tls, host.tls)]);
    let b = match arguments {
        Some(more) => behind(&walls.own, more, private),
        None => Browser::start(TEST_CERT, private),
    };
    let at = format!("{arguments:?}, private: {private}, runtime {}", b.version());
    // A server that was not asked cannot have been signed in to: each label must have come at least once.
    let came = |label: &str| {
        let came = turn(Duration::from_secs(15), || {
            host.seen.challenged.lock().unwrap().contains_key(label)
        });
        assert!(came, "{at}: {label} was never asked for");
    };
    for scheme in ["NTLM", "Negotiate"] {
        for name in names {
            for (s, ws, p) in [("http", "ws", host.plain), ("https", "wss", host.tls)] {
                let label = |way: &str| format!("{scheme}/401/{s}-{name}-{way}");
                b.go(&format!("{s}://{name}:{p}/auth/{}", label("page")));
                came(&label("page"));
                // The answer's own page is there (a refused sign-in shows the server's text), not the one before it.
                let there = format!(
                    "document.readyState === 'complete' && location.pathname.endsWith('{}')",
                    label("page")
                );
                let shown = turn(Duration::from_secs(15), || b.say(&there) == "true");
                assert!(shown, "{at}: the page of {} is not there", label("page"));
                b.say(&format!(
                    "window.__left = 2; const done = () => window.__left--; \
                     fetch('/auth/{}').then(done, done); \
                     const w = new WebSocket('{ws}://{name}:{p}/auth/{}'); w.onclose = done; 1",
                    label("fetch"),
                    label("socket")
                ));
                came(&label("fetch"));
                came(&label("socket"));
                // Both are over, so an answer to the challenge has been sent if there is one.
                turn(Duration::from_secs(10), || b.say("window.__left") == "0");
                let proxy = format!("{scheme}/407/{s}-{name}-page");
                b.go(&format!("{s}://{name}:{p}/auth/{proxy}"));
                came(&proxy);
            }
        }
    }
    let asked = b.asked.get();
    b.close(|_| ());
    let got = host.seen.signed.lock().unwrap().clone();
    (got, asked)
}

/// The names a server on the host can have in the browser.
const EVERYWHERE: [&str; 7] = [
    "localhost",
    "127.0.0.1",
    "[::1]",
    "app.localhost",
    "box",
    "box.local",
    "10.9.8.7",
];

/// A server on the host asks for NTLM or Negotiate. Windows would answer for the person with no word to them, and the
/// host would hold what a password can be guessed from. With the walls no request carries a sign-in, on a name of this
/// computer, a name with no dot, a local name or a private address.
#[test]
fn no_server_gets_a_windows_sign_in() {
    // The instrument: a list that allows every server makes this PC sign in on every name, in every way, so the flag is
    // read and a sign-in is seen wherever the walls are measured below.
    let (all, _) = signed(Some(ALLOW_ALL), false, &EVERYWHERE);
    let mut unseen = Vec::new();
    for scheme in ["NTLM", "Negotiate"] {
        for name in EVERYWHERE {
            for way in ["page", "fetch", "socket"] {
                for s in ["http", "https"] {
                    let line = format!("{scheme}/401/{s}-{name}-{way} authorization {scheme}");
                    if !all.contains(&line) {
                        unseen.push(line);
                    }
                }
            }
        }
    }
    assert!(
        unseen.is_empty(),
        "allowed, and still no sign-in: {unseen:?}"
    );
    // A 407 of a page is told only: no setting makes the browser answer one, so its silence has no counterpart.
    println!(
        "407 answered with every server allowed: {}",
        all.iter().filter(|l| l.contains("/407/")).count()
    );
    // As the browser comes: told, not checked. What Windows allows on its own differs from PC to PC.
    let (plain, _) = signed(None, false, &["localhost"]);
    println!(
        "with no flags {} requests carried a Windows sign-in",
        plain.len()
    );

    // The other way out, should the list stop working: told too, nothing uses it. It was 0 on runtime 159.
    let (hidden, _) = signed(Some(ALLOW_ALL), true, &["localhost", "box"]);
    println!(
        "in private mode with every server allowed: {}",
        hidden.len()
    );

    let (got, asked) = signed(Some(""), false, &EVERYWHERE);
    assert_eq!(got, Vec::<String>::new(), "signed in with the walls on");
    assert!(asked > 0, "the browser asks the person instead");
}

/// Given after the walls' own list: the last one counts.
const ALLOW_ALL: &str = "--auth-server-allowlist=*";
