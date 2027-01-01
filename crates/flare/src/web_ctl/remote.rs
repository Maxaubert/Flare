//! The pages of remote tabs, in the browsers of the linked computer their tab is on (`flare_web::remote`), while
//! `remote_browser::on` says so.
//!
//! Every plain page of a tab is made in [`WebCtl::open_tab`], whoever asked for it, and there alone its browser is
//! chosen: by the tab's [`Place`]. A remote tab whose computer cannot be used gets a line, never the person's own
//! browser. The window says the places before every sync ([`WebCtl::set_places`]); a page whose tab's place changed
//! (the list of computers was read, a computer was removed or has another key) is closed.
//!
//! A page of the computer needs its ssh, which a worker opens (rule 34). The tab waits: it has no view yet, or still
//! shows the page before. The answer counts only while the tab still waits for that one ([`RemotePage::wait`]).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use flare_surfaces::hostproxy::Side;
use flare_web::remote::{Computer, RemoteBrowser, side_for};

use super::*;
use crate::host_tunnels::{DoorOpener, HostPage, HostTunnels, Times, computer};
use crate::machines::Machine;
use crate::remote_browser::{DELETE_FOR, Folders};

/// The computer of a remote tab, as the window knows it now. A tab on this computer has none.
#[derive(Clone, Debug)]
pub enum Place {
    Linked(Box<Machine>),
    /// The list of linked computers was not read yet: a page waits for it.
    Unread,
    /// The list has no such computer any more; its name.
    Gone(String),
    /// It is not in what could be read of a broken list; its name.
    Unsure(String),
}

impl Place {
    /// The same computer, also after its name or its address changed.
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Linked(a), Self::Linked(b)) => computer(a) == computer(b),
            (Self::Unread, Self::Unread)
            | (Self::Gone(_), Self::Gone(_))
            | (Self::Unsure(_), Self::Unsure(_)) => true,
            _ => false,
        }
    }
}

/// What `WebCtl` knows of the linked computers.
pub(super) struct Remote {
    on: bool,
    pub(super) tunnels: HostTunnels,
    places: HashMap<String, Place>,
    folders: Option<Folders>,
    /// The removed computers whose folders are being deleted now.
    going: Arc<Mutex<HashSet<(String, String)>>>,
    token: u64,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            on: false,
            // The window hands over the real one: a test never starts ssh.
            tunnels: HostTunnels::new(
                Arc::new(|m| Err(format!("there is no ssh to {} here", m.name))),
                Times::default(),
            ),
            places: HashMap::new(),
            folders: None,
            going: Arc::default(),
            token: 0,
        }
    }
}

/// The page of a remote tab.
pub(super) struct RemotePage {
    place: Place,
    /// None: the place has no browser for it.
    door: Option<(HostPage, RemoteBrowser)>,
    /// The backend has a view for it.
    made: bool,
    /// Where it goes once the computer's ssh is up, and which answer counts.
    wait: Option<(u64, String)>,
    /// It did not come as far as a browser (no ssh, no such computer, a Stop): no fault of the web view.
    unreached: bool,
}

impl RemotePage {
    /// Nothing is there to show yet.
    pub(super) fn has_no_view(&self) -> bool {
        !self.made
    }

    pub(super) fn unreached(&self) -> bool {
        self.unreached
    }
}

impl WebCtl {
    /// Startup: how the door to a computer is opened, and where the browsers' folders are. Sweeps what a removed
    /// computer left behind, on a worker.
    pub fn set_remote(&mut self, opener: DoorOpener, folders: Folders) {
        if !crate::remote_browser::on() {
            return;
        }
        self.remote.on = true;
        self.remote.tunnels = HostTunnels::new(opener, Times::default());
        self.remote.folders = Some(folders.clone());
        worker("flare-remote-sweep", move || folders.sweep());
    }

    /// Turns the switch on for a test, also where no build can have it on.
    #[cfg(test)]
    pub fn turn_remote_on(&mut self, opener: DoorOpener, folders: Option<Folders>, times: Times) {
        self.remote.on = true;
        self.remote.tunnels = HostTunnels::new(opener, times);
        self.remote.folders = folders;
    }

    /// The web panel of a remote tab is its computer's (`remote_browser::on`).
    pub fn remote_on(&self) -> bool {
        self.remote.on
    }

    /// The tab's pages are a linked computer's.
    pub fn is_remote(&self, tab: &str) -> bool {
        self.remote.places.contains_key(tab)
    }

    /// The page at `url` in this tab is there only on the tab's own computer: no other browser can show it.
    pub fn only_there(&self, tab: &str, url: &str) -> bool {
        self.is_remote(tab) && side_for(url) == Side::Host
    }

    /// Where every remote tab is now. A page that was opened for another place closes; the sync after this opens it
    /// again where it belongs, if its panel is still there.
    pub fn set_places(&mut self, places: HashMap<String, Place>) {
        let mut stale = Vec::new();
        for (tab, t) in self.tabs.iter_mut().filter(|(_, t)| t.app_host.is_none()) {
            match (&mut t.remote, places.get(tab)) {
                (None, None) => {}
                (Some(r), Some(now)) if r.place.same(now) => {
                    // A new address counts from the next ssh on.
                    if let (Place::Linked(was), Place::Linked(now)) = (&r.place, now)
                        && was != now
                    {
                        drop(self.remote.tunnels.page(now));
                    }
                    r.place = now.clone();
                }
                _ => stale.push(tab.clone()),
            }
        }
        self.remote.places = places;
        for tab in stale {
            self.close_tab(&tab);
        }
    }

    /// These computers were removed, or are others now; their pages are closed already. Their ssh ends, and their
    /// browsers' folders go once the browsers have ended.
    pub fn computers_gone(&mut self, gone: Vec<(String, String)>) {
        for key in &gone {
            self.remote.tunnels.forget(key);
        }
        let Some(folders) = self.remote.folders.clone().filter(|_| !gone.is_empty()) else {
            return;
        };
        let going = Arc::clone(&self.remote.going);
        lock(&going).extend(gone.iter().cloned());
        worker("flare-remote-delete", move || {
            folders.delete(&gone, DELETE_FOR);
            lock(&going).retain(|k| !gone.contains(k));
        });
    }

    /// The place whose browsers show the plain page that opens in `tab` (None: the person's own browser).
    pub(super) fn place_of(&self, tab: &str) -> Option<Place> {
        self.remote.places.get(tab).cloned()
    }

    /// Opens the page of a remote tab: in its computer's browser, or a line says why not.
    pub(super) fn open_linked(&mut self, tab: &str, url: &str, place: Place) {
        let door = match &place {
            Place::Unread => Ok(None),
            Place::Gone(name) => Err(format!("{name} is not in Settings > Machines any more")),
            Place::Unsure(name) => Err(format!(
                "the list of linked computers could not be read, and {name} is not in what is left of it"
            )),
            Place::Linked(m) => {
                let who = computer(m);
                if lock(&self.remote.going).contains(&who) {
                    Err(format!(
                        "Flare still deletes the old pages of {}; try again in a minute",
                        m.name
                    ))
                } else {
                    self.remote.tunnels.page(m).map(|page| {
                        let browser = RemoteBrowser::new(
                            Computer::new(&who.0, &who.1),
                            page.proxy(Side::Host).clone(),
                            page.proxy(Side::Public).clone(),
                        );
                        Some((page, browser))
                    })
                }
            }
        };
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        t.loading = door.is_ok();
        let (door, why) = match door {
            Ok(door) => (door, None),
            Err(why) => (None, Some((why, false))),
        };
        let unreached = why.is_some();
        t.failed = why;
        t.remote = Some(RemotePage {
            place,
            door,
            made: false,
            wait: None,
            unreached,
        });
        self.go_linked(tab, url);
    }

    /// Sends the page of a remote tab to `url`, after its computer's ssh when the page is there. False for any other
    /// tab's page.
    pub(super) fn go_linked(&mut self, tab: &str, url: &str) -> bool {
        let Some(t) = self.tabs.get_mut(tab) else {
            return false;
        };
        let Some(r) = t.remote.as_mut() else {
            return false;
        };
        let Some((page, _)) = &r.door else {
            return true;
        };
        r.wait = None;
        if side_for(url) == Side::Public {
            self.show_linked(tab, url);
            return true;
        }
        self.remote.token += 1;
        let token = self.remote.token;
        r.wait = Some((token, url.to_string()));
        t.loading = true;
        let (open, post, id) = (page.opener(), Arc::clone(&self.post), tab.to_string());
        worker("flare-remote-page", move || {
            post(UiMsg::Web(WebMsgBox(WebMsg::DoorOpen {
                tab: id,
                token,
                result: open(),
            })));
        });
        true
    }

    /// The ssh that a page waited for is up, or failed in its own words.
    pub(super) fn on_door(
        &mut self,
        tab: String,
        token: u64,
        result: Result<(), String>,
    ) -> Vec<WebOut> {
        let mut out = Vec::new();
        let Some(t) = self.tabs.get_mut(&tab) else {
            return out;
        };
        let Some(r) = t.remote.as_mut() else {
            return out;
        };
        let Some((_, url)) = r.wait.take_if(|w| w.0 == token) else {
            return out;
        };
        r.unreached = result.is_err();
        match result {
            Ok(()) => {
                self.show_linked(&tab, &url);
                out.push(WebOut::Changed);
            }
            Err(why) => {
                t.loading = false;
                t.going = None;
                self.on_failed(&mut out, tab, why, false);
            }
        }
        out
    }

    /// The page goes to `url` in its computer's browser. The first time its view is made, as [`WebCtl::open_tab`] makes
    /// any other: hidden, the next sync shows it.
    fn show_linked(&mut self, tab: &str, url: &str) {
        let (look, rect, ask) = self.placed(tab, self.last_box());
        let look_scale = self.scale;
        let Some(t) = self.tabs.get_mut(tab) else {
            return;
        };
        let Some(RemotePage {
            door: Some((_, browser)),
            made,
            ..
        }) = t.remote.as_mut()
        else {
            return;
        };
        let browser = browser.clone();
        if std::mem::replace(made, true) {
            if let Some(b) = self.backend() {
                b.navigate(tab, url);
            }
            return;
        }
        t.look = look;
        t.look_scale = look_scale;
        t.asked = ask;
        // What was sent before there was a view reached nobody.
        if self.bounds.as_ref().is_some_and(|(of, _)| of == tab) {
            self.bounds = None;
        }
        match self.backend() {
            Some(b) => {
                b.open_remote(tab, &browser, url, rect, false);
                if ask != PageAsk::default() {
                    b.set_page(tab, ask);
                }
            }
            None => {
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.failed = Some((NO_WEB_VIEW.to_string(), false));
                }
            }
        }
    }

    /// A step on a page that waits for its computer's ssh, or has no view. False: the step is the browser's.
    pub(super) fn step_linked(&mut self, tab: &str, nav: Nav) -> bool {
        let Some(t) = self.tabs.get_mut(tab) else {
            return false;
        };
        let Some(r) = t.remote.as_mut() else {
            return false;
        };
        if nav == Nav::Reload || r.wait.take().is_none() {
            // It comes anyway, or there is nothing to step.
            return r.wait.is_some() || !r.made;
        }
        t.loading = false;
        t.going = None;
        if r.made {
            t.url.clone_from(&t.committed);
            return nav == Nav::Stop;
        }
        r.unreached = true;
        t.failed = Some(("it was stopped".to_string(), false));
        true
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn worker(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(job) {
        log::warn!("could not start {name}: {e}");
    }
}
