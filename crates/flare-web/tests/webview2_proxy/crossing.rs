//! What a server gets when a page leads the person over to the computer's other browser, and who may lead there with no
//! click. Nothing is on screen.

use std::time::Duration;

use flare_web::backend::{WebBackend, WebEvent};
use flare_web::remote::{Computer, RemoteBrowser};

use crate::browser::turn;
use crate::panel::{AT, Panels, SOON, remote, sent_on};
use crate::servers::{Came, Site};
use crate::{behind, walls};

/// One cookie of each kind, for the page's own site.
const COOKIES: &str = "document.cookie = 'strict=1; max-age=999; SameSite=Strict'; \
     document.cookie = 'lax=1; max-age=999; SameSite=Lax'; \
     document.cookie = 'none=1; max-age=999; SameSite=None; Secure'; 1";

/// The rule that Flare's way over rests on, in one browser that reaches both sides. A page's own way to another site
/// takes no cookie that is for the server's site alone. What Flare asks the browser for is the person's own way, also
/// with a referrer and called a link. An empty page is no site's, and its way is one from another site.
#[test]
fn only_a_page_goes_to_a_server_as_from_another_site() {
    let (host, site) = (Site::start("host"), Site::start("public"));
    let w = walls(vec![(host.plain, host.plain)]);
    let own = format!("http://localhost:{}", host.plain);
    let public = format!("https://public.example.com:{}", site.tls);
    let b = behind(&w.own, "", false);
    for (dir, from, to, server) in [("in", &public, &own, &host), ("out", &own, &public, &site)] {
        assert!(b.go(&format!("{to}/blank")));
        b.say(COOKIES);
        for (way, another) in [
            ("page", true),
            ("asked", false),
            ("asked-as-link", false),
            ("empty", true),
        ] {
            assert!(b.go(&format!("{from}/blank")));
            let label = format!("{dir}-{way}");
            let url = format!("{to}/came/{label}");
            let mut ask = serde_json::json!({ "url": url });
            match way {
                "page" => drop(b.say(&format!("location = '{url}'; 1"))),
                "empty" => {
                    b.cdp("Page.navigate", r#"{"url":"about:blank"}"#);
                    assert_eq!(b.say("location.href + self.origin"), "\"about:blanknull\"");
                    b.say(&format!("location.replace('{url}'); 1"));
                }
                _ => {
                    if way == "asked-as-link" {
                        ask["transitionType"] = "link".into();
                        ask["referrer"] = format!("{from}/blank").into();
                        ask["referrerPolicy"] = "unsafeUrl".into();
                    }
                    b.cdp("Page.navigate", &ask.to_string());
                }
            }
            let came = || server.seen.came.lock().unwrap().get(&label).cloned();
            assert!(turn(SOON, || came().is_some()), "{label}");
            let came = came().unwrap();
            println!("runtime {}: {label}: {came:?}", b.version());
            let want = if another {
                ("lax none", "cross-site")
            } else {
                ("lax none strict", "none")
            };
            assert_eq!((came.cookies.as_str(), came.site.as_str()), want, "{label}");
        }
    }
    b.close(|_| ());
}

/// What the server heard of `/came/<label>`.
fn came(d: &mut Desk, public: bool, label: &str) -> Came {
    let seen = if public { &d.site.seen } else { &d.host.seen };
    let heard =
        d.p.turn(SOON, |_| seen.came.lock().unwrap().contains_key(label));
    assert!(heard, "{label}: the server was not asked");
    seen.came.lock().unwrap()[label].clone()
}

/// The server's own cookies for its site alone stay behind, and it is told that another site sent the person.
fn from_another_site(came: &Came, label: &str) {
    assert_eq!(
        (came.cookies.as_str(), came.site.as_str()),
        ("lax none", "cross-site"),
        "{label}: {came:?}"
    );
}

/// A page that leads the person over to the other browser is another site to the server there, as it is in one browser:
/// with a click or on the way back without one, through a server and from a pop-up, and both ways over. Where Flare goes
/// by itself is the person's own way. Back leads to the page before, with no empty step between.
#[test]
fn a_server_sees_that_a_page_of_the_other_side_sent_the_person() {
    let mut d = Desk::new();
    let (own, public) = (d.own.clone(), d.public("login"));
    let (page, there) = (format!("{own}/blank"), format!("{public}/blank"));
    d.p.say("t", COOKIES);
    d.p.host.navigate("t", &there);
    d.p.is_at("t", &there);
    d.p.say("t", COOKIES);

    // The computer's page waits behind the public one.
    let link = |url: &str| {
        format!(
            "{{ const a = document.createElement('a'); a.href = '{url}'; document.body.append(a); a.click(); }}"
        )
    };
    d.p.told();
    d.p.click("t", &link(&format!("{own}/came/link")));
    from_another_site(&came(&mut d, false, "link"), "link");
    d.p.is_at("t", &format!("{own}/came/link"));
    d.p.wait();
    // The window is told of no empty page.
    let blank = |e: &WebEvent| match e {
        WebEvent::Url { url, .. }
        | WebEvent::Loading { url, .. }
        | WebEvent::Loaded { url, .. } => url == "about:blank",
        _ => false,
    };
    assert!(!d.p.told().iter().any(blank));
    d.p.host.go("t", flare_web::Nav::Back);
    d.p.is_at("t", &page);

    // The other way over, by the page's script, and back with no click.
    d.script(&format!("{public}/came/out"));
    from_another_site(&came(&mut d, true, "out"), "out");
    d.p.is_at("t", &format!("{public}/came/out"));
    assert_eq!(d.p.say("t", "history.length"), "1");
    d.script(&format!("{own}/came/by-itself"));
    from_another_site(&came(&mut d, false, "by-itself"), "by-itself");
    d.p.is_at("t", &format!("{own}/came/by-itself"));

    // Pop-ups, both ways.
    d.p.click(
        "t",
        &format!("window.open('{public}/came/pop-up-out', 'up', 'width=300,height=200')"),
    );
    from_another_site(&came(&mut d, true, "pop-up-out"), "pop-up-out");
    d.p.is_at("t", &format!("{public}/came/pop-up-out"));
    d.p.click(
        "t",
        &format!("window.open('{own}/came/pop-up-in', 'up', 'width=300,height=200')"),
    );
    from_another_site(&came(&mut d, false, "pop-up-in"), "pop-up-in");

    // No page waits behind: the view is new. Through the public server, and with signs that a script would read.
    d.anew(&there);
    d.p.told();
    let odd = format!("{own}/came/new?'%22%5C</script>${{1}}`\u{2028}");
    let to = sent_on(&public, "to", &odd);
    d.p.click("t", &format!("location = {}", serde_json::json!(to)));
    from_another_site(&came(&mut d, false, "new"), "new");
    assert!(d.p.turn(
        SOON,
        |p| p.say("t", "document.readyState + location.pathname") == "\"complete/came/new\""
    ));
    assert_eq!(d.p.say("t", "history.length"), "1");
    assert!(!d.p.told().iter().any(blank));

    // Flare's own way, over to the other browser and in the same one.
    for (label, from) in [("over", &there), ("same", &page)] {
        d.p.host.navigate("t", from);
        d.p.is_at("t", from);
        d.p.host.navigate("t", &format!("{own}/came/{label}"));
        let c = came(&mut d, false, label);
        assert_eq!(
            (c.cookies.as_str(), c.site.as_str()),
            ("lax none strict", "none"),
            "{label}"
        );
    }
    d.p.end();
}

/// The computer's page that waited is still one step back when the way back to the computer led on to another public
/// page, or to a file that is not saved.
#[test]
fn the_page_that_waited_is_found_after_a_way_back_that_showed_no_page() {
    let mut d = Desk::new();
    let (own, public) = (d.own.clone(), d.public("login"));
    let (page, there) = (format!("{own}/blank"), format!("{public}/blank"));
    d.p.say("t", "sessionStorage.kept = 'yes'; 1");
    d.script(&there);
    d.p.is_at("t", &there);
    let on = format!("{there}?on");
    d.p.click("t", &format!("location = '{}'", sent_on(&own, "to", &on)));
    d.p.is_at("t", &on);
    d.p.host.go("t", flare_web::Nav::Back);
    d.p.is_at("t", &page);
    assert_eq!(d.p.say("t", "sessionStorage.kept"), "\"yes\"");
    d.script(&there);
    d.p.is_at("t", &there);
    d.p.told();
    d.p.click("t", &format!("location = '{own}/attached'"));
    assert!(d.p.hears(|e| matches!(e, WebEvent::Refused { .. })));
    d.p.is_at("t", &page);
    d.p.end();
}

/// An address that the person gives while the way over is still being made is where the panel goes.
#[test]
fn flares_own_way_wins_over_a_page_that_leads_over() {
    let mut d = Desk::new();
    let there = format!("{}/blank", d.public("login"));
    let mine = format!("{}/blank?mine", d.own);
    for after in [10, 40, 100, 250, 600] {
        d.script(&there);
        d.p.is_at("t", &there);
        let go = format!("location = '{}'", d.hit("theirs"));
        d.p.host.run_script("t", 0, &go);
        d.p.turn(Duration::from_millis(after), |_| false);
        d.p.host.navigate("t", &mine);
        d.p.wait();
        d.p.is_at("t", &mine);
    }
    d.p.end();
}

/// A panel whose computer has a page open, and public sites that it can send the person to.
struct Desk {
    p: Panels,
    host: Site,
    site: Site,
    own: String,
    computer: RemoteBrowser,
}

impl Desk {
    fn new() -> Self {
        let (host, site) = (Site::start("host"), Site::start("public"));
        let w = walls(vec![(host.plain, host.plain), (host.tls, host.tls)]);
        let mut p = Panels::new();
        let own = format!("http://localhost:{}", host.plain);
        let page = format!("{own}/blank");
        let r = remote(Computer::new("studio", "key"), &w);
        p.host.open_remote("t", &r, &page, AT, true);
        p.is_at("t", &page);
        Self {
            p,
            host,
            site,
            own,
            computer: r,
        }
    }

    /// The panel opens anew at `url`, as the person's own way there.
    fn anew(&mut self, url: &str) {
        self.p.host.close("t");
        self.p.wait();
        self.p.host.open_remote("t", &self.computer, url, AT, true);
        self.p.is_at("t", url);
    }

    fn public(&self, name: &str) -> String {
        format!("https://{name}.example.com:{}", self.site.tls)
    }

    fn hit(&self, label: &str) -> String {
        format!("{}/hit/{label}", self.own)
    }

    /// The page's own script goes to `url`, with no click.
    fn script(&mut self, url: &str) {
        self.p.say("t", &format!("location = '{url}'; 1"));
    }

    /// The person clicks a link to `url` on the page and is there. The click is over when this returns: the browser
    /// takes what a page does in the seconds after one for the person's.
    fn click(&mut self, url: &str) {
        self.p.click("t", &format!("location = '{url}'"));
        self.p.is_at("t", url);
    }

    /// The page's script goes to the computer with no click and is refused.
    fn refused(&mut self, label: &str) {
        self.p.told();
        let url = self.hit(label);
        self.script(&url);
        self.is_refused(label);
    }

    fn is_refused(&mut self, label: &str) {
        let url = self.hit(label);
        let told = |e: &WebEvent| matches!(e, WebEvent::Refused { url: u, .. } if *u == url);
        assert!(self.p.hears(told), "{label} is not refused");
        self.p.wait();
        assert!(!self.host.seen.hit(label), "{label} reached the computer");
    }

    /// The page's script goes back to the computer with no click and is let through.
    fn comes_back(&mut self, label: &str) {
        let url = self.hit(label);
        self.script(&url);
        self.p.is_at("t", &url);
    }
}

/// The way back with no click is the sign-in site's: a site that the person went on to with a click has none, by its
/// own script, by its server or after steps in the history. The sign-in site has it still.
#[test]
fn a_site_that_the_person_clicked_on_to_has_no_way_back_to_the_computer() {
    let mut d = Desk::new();
    let (a, b, c) = (d.public("login"), d.public("other"), d.public("third"));
    d.script(&format!("{a}/blank"));
    d.p.is_at("t", &format!("{a}/blank"));
    d.click(&format!("{b}/blank"));
    d.refused("other");
    let bounced = sent_on(&b, "to", &d.hit("bounced"));
    d.p.told();
    d.script(&bounced);
    d.is_refused("bounced");
    // Back to the sign-in site and forward again.
    d.p.host.go("t", flare_web::Nav::Back);
    d.p.is_at("t", &format!("{a}/blank"));
    d.p.host.go("t", flare_web::Nav::Forward);
    d.p.is_at("t", &format!("{b}/blank"));
    d.refused("forward");
    // Where that site sends the person has none either.
    d.script(&format!("{c}/blank"));
    d.p.is_at("t", &format!("{c}/blank"));
    d.refused("third");
    // "Sign in with ...": the other site sends the person back to the first, and that one to the computer.
    d.script(&format!("{a}/blank?code=1"));
    d.p.is_at("t", &format!("{a}/blank?code=1"));
    d.comes_back("signed-in");
    d.p.end();
}

/// A site that the person clicked on to gets no way back by going to the sign-in site, whose server sends it back to
/// itself, as one does for any site that asks it who the person is.
#[test]
fn a_bounce_off_the_sign_in_site_gives_no_way_back_to_the_computer() {
    let mut d = Desk::new();
    let (a, b) = (d.public("login"), d.public("other"));
    d.script(&format!("{a}/blank"));
    d.p.is_at("t", &format!("{a}/blank"));
    d.click(&format!("{b}/blank"));
    let again = format!("{b}/blank?again");
    d.script(&sent_on(&a, "to", &again));
    d.p.is_at("t", &again);
    d.refused("bounce");
    d.p.end();
}

/// The way back is to the one page that the person came from, also for a public server that the computer's page sends the
/// person to and that sends them on at once.
#[test]
fn the_first_public_server_leads_to_no_other_page_of_the_computer() {
    let mut d = Desk::new();
    let other = format!("http://127.0.0.1:{}/hit/at-once", d.host.plain);
    let to = sent_on(&d.public("login"), "to", &other);
    d.script(&to);
    assert!(d.p.hears(|e| matches!(e, WebEvent::Refused { url, .. } if *url == other)));
    d.p.wait();
    assert!(!d.host.seen.hit("at-once"));
    d.p.end();
}

/// The other site's server sends the person to the sign-in site, whose server goes on to the computer.
#[test]
fn a_sign_in_with_another_site_comes_back_through_the_first() {
    let mut d = Desk::new();
    let (a, b) = (d.public("login"), d.public("other"));
    d.script(&format!("{a}/blank"));
    d.p.is_at("t", &format!("{a}/blank"));
    d.click(&format!("{b}/blank"));
    let back = sent_on(&a, "to", &d.hit("through"));
    d.script(&back);
    let end = d.hit("through");
    d.p.is_at("t", &end);
    d.p.end();
}

/// A sign-in that goes on to a second site by itself comes back from there: by redirects, by a script and by a form that
/// the page posts.
#[test]
fn a_sign_in_that_goes_over_a_second_site_by_itself_comes_back() {
    let mut d = Desk::new();
    let (a, b) = (d.public("login"), d.public("other"));
    // All in one: the computer's page, the first site, the second one, the computer.
    let end = d.hit("all-at-once");
    let over = sent_on(&b, "to", &end).replace("://", "%3A%2F%2F");
    d.script(&format!("{a}/to?{over}"));
    d.p.is_at("t", &end);
    // The second site shows a page, and its script goes on.
    d.script(&sent_on(&a, "to", &format!("{b}/blank")));
    d.p.is_at("t", &format!("{b}/blank"));
    d.comes_back("redirected");
    d.script(&format!("{a}/blank"));
    d.p.is_at("t", &format!("{a}/blank"));
    d.p.say(
        "t",
        &format!(
            "{{ const f = document.createElement('form'); f.method = 'post'; f.action = '{b}/blank?posted'; \
               document.body.append(f); f.submit(); }} 1"
        ),
    );
    d.p.is_at("t", &format!("{b}/blank?posted"));
    d.comes_back("posted");
    d.p.end();
}

/// The way back is used once, also when the person does not get there: here two pages went to and fro too often, so the
/// public one stays.
#[test]
fn the_way_back_to_the_computer_is_used_once() {
    let mut d = Desk::new();
    let (page, there) = (
        format!("{}/blank", d.own),
        format!("{}/blank", d.public("login")),
    );
    d.anew(&there);
    d.p.host.navigate("t", &page);
    d.p.is_at("t", &page);
    for _ in 0..4 {
        d.script(&there);
        d.p.is_at("t", &there);
        d.script(&page);
        d.p.is_at("t", &page);
    }
    d.script(&there);
    d.p.is_at("t", &there);
    // One change of browser too many.
    d.refused("stopped");
    // Later there may be more of them, but this sign-in has had its way back.
    d.p.turn(Duration::from_secs(20), |_| false);
    d.refused("again");
    d.p.end();
}

/// A pop-up of the sign-in page can send that page somewhere: what it does is not the sign-in's.
#[test]
fn a_pop_up_of_the_sign_in_site_does_not_send_the_person_to_the_computer() {
    let mut d = Desk::new();
    let (a, b) = (d.public("login"), d.public("other"));
    let there = format!("{a}/blank");
    d.script(&there);
    d.p.is_at("t", &there);
    let end = d.hit("by-pop-up");
    d.p.click(
        "t",
        &format!("window.up = window.open('{b}/opener?{end}', 'up', 'width=300,height=200')"),
    );
    d.is_refused("by-pop-up");
    // The sign-in page itself goes back once the pop-up is closed, as after "sign in with ..." in a pop-up.
    d.p.say("t", "up.close(); 1");
    assert!(d.p.turn(SOON, |p| p.probe("t").popups.is_empty()));
    d.comes_back("after-pop-up");
    d.p.end();
}

/// Where the panel's page is once it changes no more.
fn settled(d: &mut Desk) -> String {
    d.p.turn(Duration::from_secs(6), |_| false);
    d.p.say("t", "location.href")
}

/// Another address of the person's wins over a way over that is still under way, on either side and also when the server
/// it leads to is slow. The step back from it is the page before: not the empty page, and not where the other page led.
#[test]
fn flares_own_way_during_a_way_over_leaves_the_history_as_it_was() {
    let mut d = Desk::new();
    let (page, there) = (
        format!("{}/blank", d.own),
        format!("{}/blank", d.public("login")),
    );
    let mut bad = Vec::new();
    for mine in [
        format!("{}/blank?mine", d.public("mine")),
        format!("{}/blank?mine", d.own),
    ] {
        for after in [0, 5, 10, 20, 100, 1500] {
            let what = format!("{mine} after {after} ms");
            let label = format!("theirs-{}-{after}", mine.starts_with("http:"));
            d.anew(&page);
            d.p.say("t", "sessionStorage.kept = 'yes'; 1");
            d.script(&there);
            d.p.is_at("t", &there);
            let theirs = sent_on(&d.own, "slow", &d.hit(&label));
            d.p.host
                .run_script("t", 0, &format!("location = '{theirs}'"));
            d.p.turn(Duration::from_millis(after), |_| false);
            d.p.host.navigate("t", &mine);
            let at = settled(&mut d);
            if at != format!("\"{mine}\"") {
                bad.push(format!("{what}: at {at}"));
                continue;
            }
            d.p.host.go("t", flare_web::Nav::Back);
            let at = settled(&mut d);
            let kept = d.p.say("t", "sessionStorage.kept");
            // The page may not have led over yet: the public page is then the one before.
            let early = after < 100 && at == format!("\"{there}\"");
            if !early && (at != format!("\"{page}\"") || kept != "\"yes\"") {
                bad.push(format!("{what}: back is {at} {kept}"));
            }
            if d.host.seen.hit(&label) {
                bad.push(format!("{what}: the other address was opened"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    d.p.end();
}

/// A step in the history, a reload or a stop while the way over is under way ends on a page, never on the empty one.
#[test]
fn a_step_during_a_way_over_never_ends_on_the_empty_page() {
    use flare_web::Nav;
    let mut d = Desk::new();
    let (page, there) = (
        format!("{}/blank", d.own),
        format!("{}/blank", d.public("login")),
    );
    let mut bad = Vec::new();
    for waits in [true, false] {
        for nav in [Nav::Back, Nav::Forward, Nav::Reload, Nav::Stop] {
            for after in if waits {
                &[10, 40, 100, 1500][..]
            } else {
                &[1500]
            } {
                let what = format!("waits {waits}, {nav:?} after {after} ms");
                let end = d.hit("stepped");
                let slow = sent_on(&d.own, "slow", &end);
                if waits {
                    d.anew(&page);
                    d.script(&there);
                    d.p.is_at("t", &there);
                    d.p.host.run_script("t", 0, &format!("location = '{slow}'"));
                } else {
                    d.anew(&there);
                    let ask = serde_json::json!({
                        "expression": format!("location = '{slow}'"), "userGesture": true
                    });
                    d.p.host.cdp("t", 0, "Runtime.evaluate", &ask.to_string());
                }
                d.p.turn(Duration::from_millis(*after), |_| false);
                d.p.host.go("t", nav);
                let at = settled(&mut d);
                if !waits && nav == Nav::Stop && at == "\"about:blank\"" {
                    // There is no page before it. A reload goes there after all.
                    d.p.host.go("t", Nav::Reload);
                    d.p.is_at("t", &end);
                    continue;
                }
                if ![&page, &there, &end]
                    .iter()
                    .any(|u| at == format!("\"{u}\""))
                {
                    bad.push(format!("{what}: at {at}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    d.p.end();
}

/// A reload while the way over is under way asks for the address as the page did. After a stop or a step back it asks for
/// nothing, and neither it nor a second stop keeps the page before from coming back, also from a slow server. An address of
/// the person's is asked for again as theirs.
#[test]
fn a_reload_during_a_way_over_is_not_the_persons_own_way() {
    use flare_web::Nav;
    let mut d = Desk::new();
    let (late, there) = (
        format!("{}/late", d.own),
        format!("{}/blank", d.public("login")),
    );
    d.p.say("t", COOKIES);
    for (label, steps) in [
        ("reload", &[Nav::Reload][..]),
        ("stop-reload", &[Nav::Stop, Nav::Reload]),
        ("back-reload", &[Nav::Back, Nav::Reload]),
        ("stop-stop", &[Nav::Stop, Nav::Stop]),
        ("mine", &[Nav::Reload]),
    ] {
        d.anew(&late);
        d.script(&there);
        d.p.is_at("t", &there);
        let slow = sent_on(&d.own, "slow", &format!("{}/came/{label}", d.own));
        if label == "mine" {
            d.script(&sent_on(&d.own, "slow", &d.hit("theirs")));
        } else {
            d.script(&slow);
        }
        d.p.turn(Duration::from_millis(1500), |_| false);
        if label == "mine" {
            d.p.host.navigate("t", &slow);
            d.p.turn(Duration::from_millis(500), |_| false);
        }
        for step in steps {
            d.p.host.go("t", *step);
        }
        let at = settled(&mut d);
        let heard = d.host.seen.came.lock().unwrap().get(label).cloned();
        match (label, heard) {
            ("reload", Some(c)) => from_another_site(&c, label),
            ("mine", Some(c)) => assert_eq!(
                (c.cookies.as_str(), c.site.as_str()),
                ("lax none strict", "none")
            ),
            (_, None) => assert_eq!(at, format!("\"{late}\""), "{label}"),
            (_, Some(c)) => panic!("{label} opened the address: {c:?}"),
        }
    }
    d.p.end();
}

/// A page that led over just before the person gave an address, and that the window did not deal with yet.
#[test]
fn an_address_of_the_person_wins_over_a_way_over_that_waits_its_turn() {
    let mut d = Desk::new();
    let there = format!("{}/blank", d.public("login"));
    let mine = format!("{there}?mine");
    d.script(&there);
    d.p.is_at("t", &there);
    let go = format!("location = '{}'", d.hit("waits"));
    d.p.host.run_script("t", 0, &go);
    // The browser's events come, and the window takes none of them.
    turn(Duration::from_secs(2), || false);
    d.p.host.navigate("t", &mine);
    d.p.wait();
    d.p.is_at("t", &mine);
    assert!(!d.host.seen.hit("waits"));
    d.p.end();
}

/// A computer's page that was still loading when it led to the sign-in does not stop the way back.
#[test]
fn a_page_that_still_loads_lets_the_sign_in_come_back() {
    let mut d = Desk::new();
    let there = format!("{}/blank", d.public("login"));
    // The public browser is there already.
    d.script(&there);
    d.p.is_at("t", &there);
    for n in 0..4 {
        let loading = format!("{}/loading?{n}", d.own);
        d.p.host.navigate("t", &loading);
        assert!(d.p.turn(SOON, |p| p.say("t", "location.href")
            == format!("\"{loading}\"")));
        d.script(&there);
        d.p.is_at("t", &there);
        d.comes_back(&format!("loaded-{n}"));
    }
    d.p.end();
}

/// The plain way back, many times: it is never refused, and a place in the address and signs of a script come through.
#[test]
fn the_plain_way_back_always_gets_there() {
    let mut d = Desk::new();
    let (page, there) = (
        format!("{}/blank", d.own),
        format!("{}/blank", d.public("login")),
    );
    for n in 0..8 {
        d.anew(&page);
        d.p.told();
        d.script(&there);
        d.p.is_at("t", &there);
        let end = d.hit(&format!("again-{n}?a='b'&c=%22%0A#token=<x>\\\\"));
        d.p.say("t", &format!("location = {}; 1", serde_json::json!(end)));
        let label = format!("again-{n}");
        let host = &d.host;
        let there = d.p.turn(SOON, |_| host.seen.hit(&label));
        assert!(there, "{label}");
        let hash = d.p.turn(SOON, |p| {
            p.say("t", "location.hash").starts_with("\"#token=")
        });
        assert!(hash, "{label}: the place is lost");
        assert!(
            !d.p.told()
                .iter()
                .any(|e| matches!(e, WebEvent::Refused { .. }))
        );
    }
    d.p.end();
}

/// A frame of another site on the sign-in page has no way back of its own: the browser lets it send the whole page nowhere
/// before the person clicked in it.
#[test]
fn a_frame_on_the_sign_in_page_does_not_send_the_person_to_the_computer() {
    let mut d = Desk::new();
    let there = format!("{}/blank", d.public("login"));
    d.script(&there);
    d.p.is_at("t", &there);
    let frame = format!("{}/top?{}", d.public("other"), d.hit("frame"));
    let js = format!(
        "{{ const f = document.createElement('iframe'); f.src = '{frame}'; f.onload = () => {{ window.shown = 1; }}; \
           document.body.append(f); }} 1"
    );
    d.p.say("t", &js);
    d.p.wait();
    assert_eq!(d.p.say("t", "window.shown"), "1");
    assert!(!d.host.seen.hit("frame"));
    d.comes_back("sign-in");
    d.p.end();
}
