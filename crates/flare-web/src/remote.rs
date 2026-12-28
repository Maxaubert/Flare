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

/// `scheme://host:port` of a page of the computer; None for any other address.
pub fn origin(url: &str) -> Option<String> {
    (Side::of(url) == Some(Side::Host))
        .then(|| flare_surfaces::web::web_origin(url))
        .flatten()
        .map(|o| o.ascii_serialization())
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
