//! Who may lead the person from a public site to the linked computer with no click. Nothing is on screen.

use std::time::Duration;

use flare_web::backend::{WebBackend, WebEvent};
use flare_web::remote::{Computer, RemoteBrowser};

use crate::panel::{AT, Panels, SOON, remote, sent_on};
use crate::servers::Site;
use crate::walls;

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
