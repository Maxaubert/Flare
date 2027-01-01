//! The two browsers of one linked computer, for the web panels of its remote tabs: one shows the computer's own pages
//! (`localhost` there is the computer's), the other shows public sites. Neither is the person's own browser: each has
//! its own folder, so its own sign-ins, and sends everything through a proxy of its own (`flare_surfaces::hostproxy`).
//!
//! Two, because a public page must not call the computer's `localhost`, and nothing in one browser can hold it back:
//! the proxy cannot tell which page asks, and the browser's request event is told of no web socket. So the public
//! browser's proxy has no way to the computer at all, and no public page is ever opened in the other one, as a page, a
//! frame or a pop-up. Scripts, fonts and requests that the computer's own page takes from public sites still work.
//!
//! A page that goes to the other side is opened in the other browser ([`crossing`]).

use std::path::{Path, PathBuf};

use flare_surfaces::app::sibling_folder;
use flare_surfaces::hostproxy::{Proxy, Side, browser_arguments};
use sha2::{Digest, Sha256};

/// One linked computer, as its browsers' folders are named. The same id with another key is another computer, and finds
/// none of the first one's sign-ins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Computer(u128);

impl Computer {
    /// `id` is the computer's id in `machines.json`, `who` its host key, or its ssh target when it has none
    /// (`host_tunnels::computer`).
    pub fn new(id: &str, who: &str) -> Self {
        let mut h = Sha256::new();
        // The length keeps two different pairs from being the same bytes.
        h.update((id.len() as u64).to_be_bytes());
        h.update(id);
        h.update(who);
        let mut half = [0u8; 16];
        half.copy_from_slice(&h.finalize()[..16]);
        Self(u128::from_be_bytes(half))
    }

    /// The folder of the browser of `side`, beside the web panel's (`data_dir`). Both go when the computer is removed.
    pub fn folder(self, data_dir: &Path, side: Side) -> PathBuf {
        let tail = match side {
            Side::Host => "",
            Side::Public => "-public",
        };
        sibling_folder(data_dir, &format!("remote-{:032x}{tail}", self.0))
    }

    /// Whose folder `name` is, one beside the web panel's (`data_dir`), and whether it only waits to be deleted
    /// ([`waste`]). None for any name that [`Computer::folder`] and [`waste`] do not make, to the letter.
    pub fn of_folder(data_dir: &Path, name: &str) -> Option<(Self, bool)> {
        let (kept, going) = match name.strip_suffix(WASTE) {
            Some(kept) => (kept, true),
            None => (name, false),
        };
        let tail = kept.rsplit_once("-remote-")?.1;
        let hash = tail.strip_suffix("-public").unwrap_or(tail);
        let who = Self(u128::from_str_radix(hash, 16).ok()?);
        [Side::Host, Side::Public]
            .iter()
            .any(|s| who.folder(data_dir, *s).file_name() == Some(kept.as_ref()))
            .then_some((who, going))
    }
}

const WASTE: &str = "-gone";

/// The name a computer's folder has while it is deleted. It gets it only once its browser ended: Windows renames no
/// folder that holds an open file.
pub fn waste(folder: &Path) -> PathBuf {
    let mut name = folder.file_name().unwrap_or_default().to_os_string();
    name.push(WASTE);
    folder.with_file_name(name)
}

/// What the web host needs for the browsers of one computer. The proxies must be the same for as long as Flare runs: a
/// browser that is made again in its folder needs the same arguments.
#[derive(Clone, Debug)]
pub struct RemoteBrowser {
    pub computer: Computer,
    own: Proxy,
    public: Proxy,
    /// More browser arguments. For the real-browser tests alone (their server's certificate); empty in the app.
    pub test_arguments: &'static str,
}

impl RemoteBrowser {
    /// `own` is a proxy of `Side::Host`, `public` one of `Side::Public`.
    pub fn new(computer: Computer, own: Proxy, public: Proxy) -> Self {
        Self {
            computer,
            own,
            public,
            test_arguments: "",
        }
    }

    pub fn proxy(&self, side: Side) -> &Proxy {
        match side {
            Side::Host => &self.own,
            Side::Public => &self.public,
        }
    }

    /// The arguments of the browser of `side`.
    pub fn arguments(&self, side: Side) -> String {
        let walls = browser_arguments(self.proxy(side).port);
        if self.test_arguments.is_empty() {
            walls
        } else {
            format!("{walls} {}", self.test_arguments)
        }
    }
}

/// The browser for a page that Flare itself opens at `url`. An address with no server is nothing of the computer's.
pub fn side_for(url: &str) -> Side {
    Side::of(url).unwrap_or(Side::Public)
}

/// What becomes of a page's navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Crossing {
    /// It goes on where it is.
    Stay,
    /// It is stopped here and opened in the computer's other browser.
    Cross,
    /// A public page wanted to go to the computer by itself.
    Refuse,
}

/// A page in the browser of `side` goes to `uri`. The computer's own page may go to any public site. A public page gets
/// to the computer only after a click (`user`), or when it goes back to `came_from`, the origin of the computer's page
/// that sent the person there: a sign-in site does that with no click when the person is signed in already.
pub fn crossing(side: Side, uri: &str, user: bool, came_from: Option<&str>) -> Crossing {
    match Side::of(uri) {
        None => Crossing::Stay,
        Some(to) if to == side => Crossing::Stay,
        Some(Side::Public) => Crossing::Cross,
        Some(Side::Host)
            if user || (came_from.is_some() && origin(uri).as_deref() == came_from) =>
        {
            Crossing::Cross
        }
        Some(Side::Host) => Crossing::Refuse,
    }
}

/// How a navigation begins. The browser's word for a click is right only as long as Flare sends its views on with
/// `Page.navigate` (`go_by_flare` in the Windows host): it calls a page that `Navigate` asks for the person's own, and a
/// redirect has the word of what it follows, so a public page that Flare opened could send the person on to the computer
/// with no click (measured on WebView2 159).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The person's click on the page.
    Click,
    /// By itself: the page's script, a form it posts, its server's word to go on, or Flare.
    Itself,
    /// A reload or a step in the history.
    Again,
}

/// A navigation that a view's page begins, or that a server sends on.
#[derive(Clone, Copy, Debug)]
pub struct Going<'a> {
    pub nav: u64,
    /// The page that it leaves.
    pub from: &'a str,
    pub to: &'a str,
    pub start: Start,
    pub redirected: bool,
    /// No pop-up is over the page: a pop-up can send its opener on, and the browser does not say which of them did.
    pub alone: bool,
}

/// What a view knows of how its page got where it is, for [`crossing`].
#[derive(Debug, Default)]
pub struct Trail {
    /// On a public view: the sign-in that the computer's page sent the person to.
    sign_in: Option<SignIn>,
    /// The navigation that began last: its number, how it began and where it goes now.
    last: Option<(u64, Start, String)>,
}

/// A sign-in may go back to the computer with no click, once. That is the right of the site it began on, and of the
/// sites that it went on to by itself, until the person is on any other site. That one has none, also when it sends the
/// person to a site of the sign-in that sends them back: only what one of these sites sends goes to the computer.
#[derive(Debug)]
struct SignIn {
    /// The origin of the computer's page that sent the person there.
    back_to: String,
    /// The origins of the sign-in's own sites.
    sites: Vec<String>,
    /// The person went on to another site: no more sites come to these.
    left: bool,
}

impl Trail {
    /// A page of the computer (`came_from`) sends the person to `url`, this view's first page.
    pub fn sent_from(came_from: Option<String>, url: &str) -> Self {
        let sign_in = came_from
            .zip(web_origin(url))
            .map(|(back_to, site)| SignIn {
                back_to,
                sites: vec![site],
                left: false,
            });
        Self {
            sign_in,
            last: None,
        }
    }

    /// Flare goes elsewhere: the sign-in that could come back with no click is over.
    pub fn no_way_back(&mut self) {
        self.sign_in = None;
    }

    /// A navigation begins in the browser of `side`, or is redirected: what becomes of it.
    pub fn goes(&mut self, side: Side, g: Going) -> Crossing {
        // A redirect began as what it follows did, and the server before it sends the person on.
        let known = self.last.as_ref().filter(|(nav, ..)| *nav == g.nav);
        let (start, sender) = match known {
            _ if !g.redirected => (g.start, g.from),
            Some((_, start, at)) => (*start, at.as_str()),
            None => return crossing(side, g.to, false, None),
        };
        let sender = web_origin(sender);
        let own = |s: &SignIn| g.alone && sender.is_some_and(|o| s.sites.contains(&o));
        let own = self.sign_in.as_ref().is_some_and(own);
        let back_to = self.sign_in.as_ref().filter(|_| own);
        let back_to = back_to.map(|s| s.back_to.as_str());
        let what = crossing(side, g.to, start == Start::Click, back_to);
        if what == Crossing::Stay
            && let Some(s) = &mut self.sign_in
            && let Some(to) = web_origin(g.to)
            && !s.sites.contains(&to)
        {
            if own && start == Start::Itself && !s.left {
                s.sites.push(to);
            } else {
                s.left = true;
            }
        }
        if what == Crossing::Cross {
            self.sign_in = None;
        }
        self.last = Some((g.nav, start, g.to.to_string()));
        what
    }
}

fn web_origin(url: &str) -> Option<String> {
    flare_surfaces::web::web_origin(url).map(|o| o.ascii_serialization())
}

/// `scheme://host:port` of a page of the computer; None for any other address.
pub fn origin(url: &str) -> Option<String> {
    (Side::of(url) == Some(Side::Host))
        .then(|| web_origin(url))
        .flatten()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;

    use flare_surfaces::hostproxy::{Lookup, start};
    use flare_surfaces::netproxy::Limits;

    struct NoNames;

    impl Lookup for NoNames {
        fn resolve(&self, _: &str, _: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
            Err(std::io::ErrorKind::NotFound.into())
        }

        fn too_near(&self, _: std::net::IpAddr) -> bool {
            true
        }
    }

    /// Browsers whose proxies lead nowhere and know no caller.
    pub(crate) fn browser(computer: Computer) -> RemoteBrowser {
        let proxy = |side| {
            let door = Arc::new(|| Err("no ssh here".into()));
            start(
                side,
                Arc::default(),
                Arc::new(NoNames),
                door,
                Limits::default(),
            )
            .unwrap()
        };
        RemoteBrowser::new(computer, proxy(Side::Host), proxy(Side::Public))
    }

    #[test]
    fn each_side_has_its_own_proxy_and_the_app_adds_no_argument() {
        let r = browser(Computer::new("studio", "key"));
        let (own, public) = (r.arguments(Side::Host), r.arguments(Side::Public));
        assert_ne!(own, public);
        assert_eq!(own, browser_arguments(r.proxy(Side::Host).port));
        assert_eq!(public, browser_arguments(r.proxy(Side::Public).port));
    }

    #[test]
    fn two_computers_and_two_sides_never_share_a_folder() {
        let dir = Path::new("data").join("WebView2");
        let all = [
            Computer::new("studio", "key a"),
            // The same id for another computer, the same computer by another id, and bytes that only differ in where
            // the id ends.
            Computer::new("studio", "key b"),
            Computer::new("studio2", "key a"),
            Computer::new("studi", "okey a"),
        ];
        let folders: std::collections::HashSet<PathBuf> = all
            .iter()
            .flat_map(|c| [Side::Host, Side::Public].map(|s| c.folder(&dir, s)))
            .collect();
        assert_eq!(folders.len(), 8);
        for f in &folders {
            let name = f.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with("WebView2-remote-"), "{name}");
            assert!(!name.contains("studio"), "an id may hold a slash: {name}");
            assert_eq!(f.parent(), dir.parent());
        }
        assert_eq!(
            all[0].folder(&dir, Side::Host),
            Computer::new("studio", "key a").folder(&dir, Side::Host)
        );
    }

    #[test]
    fn only_a_computers_own_folder_name_is_read_as_one() {
        let dir = Path::new("data").join("WebView2");
        let c = Computer::new("studio", "key a");
        for side in [Side::Host, Side::Public] {
            let f = c.folder(&dir, side);
            let name = |f: &Path| f.file_name().unwrap().to_str().unwrap().to_string();
            assert_eq!(
                Computer::of_folder(&dir, &name(&f)),
                Some((c, false)),
                "{f:?}"
            );
            assert_eq!(
                Computer::of_folder(&dir, &name(&waste(&f))),
                Some((c, true))
            );
        }
        let hash = "0123456789abcdef0123456789abcdef";
        assert!(Computer::of_folder(&dir, &format!("WebView2-remote-{hash}")).is_some());
        for other in [
            "WebView2".to_string(),
            "WebView2-app".into(),
            "WebView2-remote-".into(),
            "WebView2-remote-0123".into(),
            format!("WebView2-remote-{}", hash.to_uppercase()),
            format!("WebView2-remote-+{}", &hash[1..]),
            format!("WebView2-remote-{hash}0"),
            format!("WebView2-remote-{hash}-public-public"),
            format!("WebView2-remote-{hash}-gone-gone"),
            format!("WebView2-remote-{hash}-old"),
            format!("Other-remote-{hash}"),
            format!("WebView2-x-remote-{hash}"),
            hash.into(),
        ] {
            assert_eq!(Computer::of_folder(&dir, &other), None, "{other}");
        }
    }

    const OWN: &str = "http://localhost:1/in";

    /// The view of a sign-in that the computer's page began at the site `a`.
    fn sign_in() -> Trail {
        Trail::sent_from(origin(OWN), "https://a.example/in")
    }

    /// One navigation in the public browser. A redirect has no page of its own to come from.
    fn goes(t: &mut Trail, nav: u64, from: &str, to: &str, start: Start) -> Crossing {
        let g = Going {
            nav,
            from,
            to,
            start,
            redirected: from.is_empty(),
            alone: true,
        };
        t.goes(Side::Public, g)
    }

    #[test]
    fn a_redirect_is_a_click_only_after_a_click() {
        use {Crossing::*, Start::*};
        let (a, b) = ("https://a.example/", "https://b.example/");
        let mut t = Trail::default();
        assert_eq!(goes(&mut t, 1, a, b, Itself), Stay);
        assert_eq!(goes(&mut t, 1, "", OWN, Click), Refuse, "by any word");
        assert_eq!(goes(&mut t, 2, a, b, Click), Stay);
        assert_eq!(goes(&mut t, 1, "", OWN, Click), Refuse, "an older one");
        assert_eq!(goes(&mut t, 3, "", OWN, Click), Refuse, "of nothing known");
        assert_eq!(goes(&mut t, 2, "", b, Itself), Stay);
        assert_eq!(goes(&mut t, 2, "", OWN, Itself), Cross);
        assert_eq!(goes(&mut t, 4, a, b, Itself), Stay);
        assert_eq!(goes(&mut t, 2, "", OWN, Click), Refuse, "the click is over");
        assert_eq!(goes(&mut t, 5, a, b, Again), Stay);
        assert_eq!(goes(&mut t, 5, "", OWN, Click), Refuse, "a reload");
    }

    #[test]
    fn the_way_back_is_used_once_and_ends_when_flare_goes_elsewhere() {
        use {Crossing::*, Start::*};
        let a = "https://a.example/in";
        let mut t = sign_in();
        let other = "http://localhost:2/";
        assert_eq!(goes(&mut t, 1, a, other, Itself), Refuse, "another origin");
        assert_eq!(goes(&mut t, 2, a, OWN, Itself), Cross);
        assert_eq!(goes(&mut t, 3, a, OWN, Itself), Refuse, "a second time");
        assert_eq!(goes(&mut t, 4, a, OWN, Click), Cross);
        let mut t = sign_in();
        t.no_way_back();
        assert_eq!(goes(&mut t, 1, a, OWN, Itself), Refuse);
    }

    #[test]
    fn the_way_back_is_the_sign_ins_own_sites() {
        use {Crossing::*, Start::*};
        let [a, b, c] = ["a", "b", "c"].map(|n| format!("https://{n}.example/in"));
        let (a, b, c) = (a.as_str(), b.as_str(), c.as_str());
        // A click on to another site, and where that one goes by itself.
        let mut t = sign_in();
        assert_eq!(goes(&mut t, 1, a, b, Click), Stay);
        assert_eq!(goes(&mut t, 2, b, OWN, Itself), Refuse);
        assert_eq!(goes(&mut t, 3, b, c, Itself), Stay);
        assert_eq!(goes(&mut t, 4, c, OWN, Itself), Refuse);
        // A step in the history or a reload brings nobody in.
        assert_eq!(goes(&mut t, 5, a, b, Again), Stay);
        assert_eq!(goes(&mut t, 6, b, OWN, Itself), Refuse);
        // The server that a click led to sends it on: still a click, and the site at its end has no way of its own.
        assert_eq!(goes(&mut t, 7, a, a, Click), Stay);
        assert_eq!(goes(&mut t, 7, "", b, Click), Stay);
        assert_eq!(goes(&mut t, 8, b, OWN, Itself), Refuse);
        // The other site sends the person back to the first.
        assert_eq!(goes(&mut t, 9, b, a, Itself), Stay);
        assert_eq!(goes(&mut t, 9, "", OWN, Itself), Cross);

        // That other site gets no way of its own by a bounce off the first one: by its server, or by a page of it that
        // posts a form back.
        let mut t = sign_in();
        assert_eq!(goes(&mut t, 1, a, b, Click), Stay);
        assert_eq!(goes(&mut t, 2, b, a, Itself), Stay);
        assert_eq!(goes(&mut t, 2, "", b, Itself), Stay);
        assert_eq!(goes(&mut t, 3, b, OWN, Itself), Refuse, "by the server");
        let mut t = sign_in();
        assert_eq!(goes(&mut t, 1, a, b, Click), Stay);
        assert_eq!(goes(&mut t, 2, b, a, Itself), Stay);
        assert_eq!(goes(&mut t, 3, a, b, Itself), Stay);
        assert_eq!(goes(&mut t, 4, b, OWN, Itself), Refuse, "by a page");
        assert_eq!(goes(&mut t, 5, b, a, Itself), Stay);
        assert_eq!(goes(&mut t, 6, a, OWN, Itself), Cross);

        // A sign-in that goes on by itself: redirects, then a script.
        let mut t = sign_in();
        assert_eq!(goes(&mut t, 1, "about:blank", a, Itself), Stay);
        assert_eq!(goes(&mut t, 1, "", b, Itself), Stay);
        assert_eq!(goes(&mut t, 2, b, c, Itself), Stay);
        assert_eq!(goes(&mut t, 3, c, OWN, Itself), Cross);

        // While a pop-up is there, nobody knows who sent the page on.
        let mut t = sign_in();
        for to in [b, OWN] {
            let g = Going {
                nav: 1,
                from: a,
                to,
                start: Itself,
                redirected: false,
                alone: false,
            };
            assert_eq!(t.goes(Side::Public, g), if to == b { Stay } else { Refuse });
        }
        assert_eq!(goes(&mut t, 2, b, OWN, Itself), Refuse);
        assert_eq!(goes(&mut t, 3, a, OWN, Itself), Cross);
    }

    #[test]
    fn a_public_page_gets_to_the_computer_only_after_a_click_or_back_to_where_it_came_from() {
        use Crossing::*;
        let (own, public) = ("http://localhost:3000/a", "https://login.example.com/");
        for user in [false, true] {
            assert_eq!(crossing(Side::Host, own, user, None), Stay);
            assert_eq!(crossing(Side::Host, "http://box.local/", user, None), Stay);
            assert_eq!(crossing(Side::Host, public, user, None), Cross);
            assert_eq!(crossing(Side::Public, public, user, None), Stay);
            for s in [Side::Host, Side::Public] {
                assert_eq!(crossing(s, "about:blank", user, None), Stay);
            }
        }
        assert_eq!(crossing(Side::Public, own, true, None), Cross);
        assert_eq!(crossing(Side::Public, own, false, None), Refuse);
        let back = origin(own);
        assert!(back.is_some());
        assert_eq!(crossing(Side::Public, own, false, back.as_deref()), Cross);
        for other in [
            "http://localhost:3001/a",
            "https://localhost:3000/a",
            "http://127.0.0.1:3000/a",
        ] {
            assert_eq!(
                crossing(Side::Public, other, false, back.as_deref()),
                Refuse
            );
        }
        assert_eq!(origin(public), None, "a public page is no way back");
    }
}
