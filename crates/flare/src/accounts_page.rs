//! The accounts' state on the UI thread (rules 1533 to 1541): the store, what was read of each account, the statuses,
//! the inline remove question. Shared by the quick view (which switches the account in use) and Settings > Accounts
//! (which manages them and has no pick; rules 1538 and 1586 say when it still changes it). Every read, check and file change runs on a worker through the
//! [`AccountsIo`] door and answers by `UiMsg::Accounts`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use flare_settings::page::accounts::{AccountRow, AccountsInfo, checked_text};

use crate::account_moves::Why;
use crate::accounts::{AccountRead, Accounts, AccountsIo, DEFAULT_ID, Io, Status, initial, multi};
use crate::appctl::{Post, UiMsg};

/// How long a status stays fresh while the page shows (rule 1536): a check older than this runs again.
pub const RECHECK_S: i64 = 5 * 60;

/// Bumped whenever an account's own picture changes: the window's copy of each picture is made again then. (Slint's
/// own `load_from_path` keeps a picture by its path, and an account's picture always has the same path, so a second
/// "Change avatar…" would show the first picture until Flare restarts.)
static PICTURES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn pictures_changed() {
    PICTURES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

thread_local! {
    static PICTURE_CACHE: std::cell::RefCell<(u64, HashMap<String, Option<slint::Image>>)> =
        std::cell::RefCell::new((0, HashMap::new()));
}

/// An account's own picture as the window draws it (rule 1541): a 128 px PNG Flare made, read once per change of the
/// pictures and kept (UI thread).
pub fn avatar_image(path: &str) -> Option<slint::Image> {
    let now = PICTURES.load(std::sync::atomic::Ordering::SeqCst);
    PICTURE_CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.0 != now {
            *c = (now, HashMap::new());
        }
        c.1.entry(path.to_string())
            .or_insert_with(|| {
                // sync-ok: a 128 px picture of Flare's own, read once per change of the pictures
                let bytes = std::fs::read(path).ok()?;
                let rgba = image::load_from_memory(&bytes).ok()?.to_rgba8();
                let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                );
                Some(slint::Image::from_rgba8(buf))
            })
            .clone()
    })
}

/// What a worker says.
#[derive(Debug)]
pub enum AccountsMsg {
    /// The store, read at start, and whether agy is on this PC.
    Loaded(Accounts, bool),
    /// What was read of an account.
    Read {
        ai: &'static str,
        id: String,
        read: AccountRead,
    },
    /// An account's status.
    Status {
        ai: &'static str,
        id: String,
        status: Status,
    },
    /// A new account's folder is made (or not): its sign-in tab opens.
    Made {
        ai: &'static str,
        id: String,
        ok: bool,
    },
    /// A removed account's folder is gone, or left with a warning in the log.
    Removed,
    /// The account switched to has its shared conversations linked again (or not, `ok` false): open tabs move to it
    /// only once they are (rule 1545).
    Linked {
        ai: &'static str,
        id: String,
        ok: bool,
    },
    /// The file picker answered for an account's avatar.
    Picked {
        ai: &'static str,
        id: String,
        file: Option<PathBuf>,
    },
    /// A picture was copied in (or not).
    Avatar {
        ai: &'static str,
        id: String,
        ok: bool,
    },
    /// An account read because its sign-in tab `tab` came back to its shell, or closed (rule 1587).
    SignInRead {
        tab: String,
        ai: &'static str,
        id: String,
        read: AccountRead,
    },
    /// The same account's status after that read: the last answer for that end of the sign-in.
    SignInChecked {
        tab: String,
        ai: &'static str,
        id: String,
        status: Status,
    },
    /// Open the sign-in tab of an account (Settings asks the window).
    SignIn { ai: &'static str, id: String },
}

/// What the window does after a message.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Draw the quick view and the Accounts page again.
    Redraw,
    /// The account in use changed: new tabs get new variables, the usage follows (rule 1535).
    Switched(&'static str),
    /// An account just added finished its sign-in and is in use now (rule 1586): what a pick in the quick view does,
    /// the open Claude tabs' moves included.
    Added(&'static str),
    /// Open this account's sign-in tab (rule 1537).
    SignIn(&'static str, String),
    /// The store was read at start: new tabs get the accounts in use, and only an AI whose account in use is an extra
    /// one forgets the numbers read so far (with the default accounts alone, nothing changes).
    Loaded,
    Nothing,
}

/// The file picker for a picture: (where to start, its answer).
pub type PickImage = std::rc::Rc<dyn Fn(Box<dyn FnOnce(Option<PathBuf>) + Send>)>;

fn ai_static(ai: &str) -> Option<&'static str> {
    crate::accounts::AIS.iter().copied().find(|a| *a == ai)
}

/// An account's sign-in tab while it is open (rule 1587).
struct SignInTab {
    ai: &'static str,
    id: String,
    /// The tab's prompt reports at the last read: a newer one means the sign-in's command ended.
    prompts: u64,
    /// A worker reads this account now.
    reading: bool,
    /// The tab has closed and its last read is under way or done.
    last: bool,
}

pub struct AccountsHub {
    io: Io,
    post: Post,
    store: Accounts,
    loaded: bool,
    status: HashMap<(String, String), (Status, Option<i64>)>,
    /// Whether each account's login file was there at its last read (rule 1544).
    logins: HashMap<(String, String), bool>,
    /// Accounts switched to whose conversations are not linked yet (rule 1545): no tab moves to them until they are.
    unlinked: HashSet<(String, String)>,
    /// Accounts added in this run whose sign-in has not finished (rule 1586): the one that finishes is in use at once.
    adding: HashSet<(String, String)>,
    /// The open sign-in tabs, by tab id.
    sign_ins: HashMap<String, SignInTab>,
    confirm: Option<(String, String)>,
    checking: HashSet<(String, String)>,
    pick: Option<PickImage>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The agy program is on this PC (its row and note show).
    agy_here: bool,
    /// The saves asked for so far, and the newest one written: two save workers never write an older store over a newer
    /// one.
    saves: Arc<(std::sync::atomic::AtomicU64, std::sync::Mutex<u64>)>,
}

pub type Hub = std::rc::Rc<std::cell::RefCell<AccountsHub>>;

impl AccountsHub {
    pub fn new(io: Io, post: Post) -> AccountsHub {
        AccountsHub {
            io,
            post,
            store: Accounts::default(),
            loaded: false,
            status: HashMap::new(),
            logins: HashMap::new(),
            unlinked: HashSet::new(),
            adding: HashSet::new(),
            sign_ins: HashMap::new(),
            confirm: None,
            checking: HashSet::new(),
            pick: None,
            clock: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64)
            }),
            agy_here: false,
            saves: Arc::new((
                std::sync::atomic::AtomicU64::new(0),
                std::sync::Mutex::new(0),
            )),
        }
    }

    /// The clock (seconds), for the tests.
    #[cfg(test)]
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> AccountsHub {
        self.clock = clock;
        self
    }

    pub fn set_pick(&mut self, pick: PickImage) {
        self.pick = Some(pick);
    }

    fn work(&self, name: &str, job: impl FnOnce(&dyn AccountsIo, &Post) + Send + 'static) {
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        let started = std::thread::Builder::new()
            .name(format!("flare-accounts-{name}"))
            .spawn(move || job(&*io, &post));
        if let Err(e) = started {
            log::warn!("accounts: a worker did not start: {e}");
        }
    }

    fn say(post: &Post, m: AccountsMsg) {
        post(UiMsg::Accounts(m));
    }

    /// At start: the store is read, then each account's email and plan (files only; agy's run waits for the page).
    pub fn start(&self) {
        self.work("load", |io, post| {
            let a = io.load();
            Self::say(post, AccountsMsg::Loaded(a.clone(), io.agy_here()));
            // The extra accounts in use share the user's setup again before their next session (rule 1539).
            for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
                let id = a.active_id(ai);
                if id != DEFAULT_ID {
                    io.relink(ai, id);
                }
            }
            for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
                for acc in &a.of(ai).map(|x| x.list.clone()).unwrap_or_default() {
                    let read = io.read(ai, &acc.id);
                    Self::say(
                        post,
                        AccountsMsg::Read {
                            ai,
                            id: acc.id.clone(),
                            read,
                        },
                    );
                }
            }
        });
    }

    pub fn store(&self) -> &Accounts {
        &self.store
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    /// The profile folder.
    pub fn profile(&self) -> PathBuf {
        self.io.profile()
    }

    /// The variables a new tab gets now (rule 1535).
    pub fn tab_env(&self) -> Vec<(String, String)> {
        let picks = crate::accounts::tab_accounts(&self.store);
        crate::accounts::tab_env(&self.io.profile(), &picks, &|ai, id| {
            self.store.of(ai).is_some_and(|x| x.find(id).is_some())
        })
    }

    /// The account folders the usage sources read (rule 1536): None for a default account.
    pub fn publish_active_dirs(&self) {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let id = self.store.active_id(ai);
            crate::accounts::set_active_dir(
                ai,
                crate::accounts::account_dir(&self.io.profile(), ai, id),
            );
        }
    }

    /// The Settings page opened: every account is read again and each status older than [`RECHECK_S`] is checked,
    /// one worker each (rule 1536).
    pub fn page_shown(&mut self) {
        let now = (self.clock)();
        let mut list: Vec<(&'static str, String)> = Vec::new();
        for ai in crate::accounts::AIS {
            if ai == "agy" && !self.agy_here {
                continue;
            }
            for acc in self
                .store
                .of(ai)
                .map(|x| x.list.clone())
                .unwrap_or_default()
            {
                list.push((ai, acc.id.clone()));
            }
        }
        for (ai, id) in list {
            let key = (ai.to_string(), id.clone());
            let fresh = self
                .status
                .get(&key)
                .and_then(|(_, at)| *at)
                .is_some_and(|at| now - at < RECHECK_S);
            if fresh || self.checking.contains(&key) {
                continue;
            }
            self.checking.insert(key);
            self.status
                .entry((ai.to_string(), id.clone()))
                .and_modify(|s| s.0 = Status::Checking)
                .or_insert((Status::Checking, None));
            self.work("check", move |io, post| {
                let read = io.read(ai, &id);
                Self::say(
                    post,
                    AccountsMsg::Read {
                        ai,
                        id: id.clone(),
                        read,
                    },
                );
                let status = io.check(ai, &id);
                Self::say(post, AccountsMsg::Status { ai, id, status });
            });
        }
    }

    /// What the Accounts page shows.
    pub fn info(&self) -> AccountsInfo {
        let now = (self.clock)();
        let profile = self.io.profile();
        let mut rows = Vec::new();
        for ai in crate::accounts::AIS {
            if ai == "agy" && !self.agy_here {
                continue;
            }
            let Some(list) = self.store.of(ai) else {
                continue;
            };
            for acc in &list.list {
                let key = (ai.to_string(), acc.id.clone());
                let (status, at) = self
                    .status
                    .get(&key)
                    .cloned()
                    .unwrap_or((Status::Unknown, None));
                let checked = match (&status, at) {
                    (Status::SignedIn, Some(at)) => checked_text(now - at),
                    _ => String::new(),
                };
                rows.push(AccountRow {
                    ai,
                    id: acc.id.clone(),
                    email: acc
                        .email
                        .as_ref()
                        .map(|e| e.as_str().to_string())
                        .unwrap_or_default(),
                    initial: initial(acc.email.as_ref(), ai),
                    avatar: acc
                        .avatar
                        .then(|| crate::accounts::avatar_file(&profile, ai, &acc.id))
                        .flatten()
                        .map(|p| p.to_string_lossy().into_owned()),
                    plan: acc.plan.clone().unwrap_or_default(),
                    in_use: list.active == acc.id,
                    status,
                    checked,
                    confirm: self.confirm.as_ref() == Some(&key),
                    default: acc.is_default(),
                });
            }
        }
        AccountsInfo {
            rows,
            agy_note: self.agy_here,
        }
    }

    fn save(&self) {
        let a = self.store.clone();
        let saves = Arc::clone(&self.saves);
        let n = saves.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        self.work("save", move |io, _| {
            let mut written = saves
                .1
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // A newer store was written already: this one is stale.
            if *written > n {
                return;
            }
            match io.save(&a) {
                Ok(()) => *written = n,
                Err(e) => log::warn!("accounts: accounts.json was not saved: {e}"),
            }
        });
    }

    /// The quick view picked an account (rule 1534): it is in use from now on, for new tabs; the window moves the open
    /// Claude tabs (rule 1544).
    pub fn switch(&mut self, ai: &str, id: &str) -> Effect {
        let Some(ai) = ai_static(ai) else {
            return Effect::Nothing;
        };
        if self.store.active_id(ai) == id || !self.store.set_active(ai, id) {
            return Effect::Nothing;
        }
        self.save();
        self.publish_active_dirs();
        // The account is read again (files only): one signed in since the last read shows its email and plan.
        let id = id.to_string();
        if id != DEFAULT_ID {
            self.unlinked.insert((ai.to_string(), id.clone()));
        }
        self.work("switch", move |io, post| {
            if id != DEFAULT_ID {
                let ok = io.relink(ai, &id);
                Self::say(
                    post,
                    AccountsMsg::Linked {
                        ai,
                        id: id.clone(),
                        ok,
                    },
                );
            }
            let read = io.read(ai, &id);
            Self::say(post, AccountsMsg::Read { ai, id, read });
        });
        Effect::Switched(ai)
    }

    /// An account's sign-in tab opened (rule 1587): its account is read each time the tab's shell shows its prompt
    /// again, until it is signed in, and once more when the tab closes.
    pub fn sign_in_opened(&mut self, tab: &str, ai: &str, id: &str, prompts: u64) {
        if let Some(ai) = ai_static(ai) {
            self.sign_ins.insert(
                tab.to_string(),
                SignInTab {
                    ai,
                    id: id.to_string(),
                    prompts,
                    reading: false,
                    last: false,
                },
            );
        }
    }

    /// A sign-in tab is open: [`AccountsHub::sign_in_step`] has something to look at.
    pub fn signing_in(&self) -> bool {
        !self.sign_ins.is_empty()
    }

    /// Looks at the sign-in tabs (rule 1587). `prompts` is how many prompts the tab's shell has shown, None once the tab
    /// is gone. A new prompt or a close reads the account on a worker, one at a time for a tab.
    pub fn sign_in_step(&mut self, prompts: &dyn Fn(&str) -> Option<u64>) {
        let mut go = Vec::new();
        for (tab, s) in &mut self.sign_ins {
            if s.reading || s.last {
                continue;
            }
            match prompts(tab) {
                Some(n) if n <= s.prompts => continue,
                Some(n) => s.prompts = n,
                None => s.last = true,
            }
            s.reading = true;
            go.push((tab.clone(), s.ai, s.id.clone()));
        }
        for (tab, ai, id) in go {
            self.work("signed-in", move |io, post| {
                let read = io.read(ai, &id);
                Self::say(
                    post,
                    AccountsMsg::SignInRead {
                        tab: tab.clone(),
                        ai,
                        id: id.clone(),
                        read,
                    },
                );
                let status = io.check(ai, &id);
                Self::say(
                    post,
                    AccountsMsg::SignInChecked {
                        tab,
                        ai,
                        id,
                        status,
                    },
                );
            });
        }
    }

    /// An account added in this run reads as signed in (rule 1586): it is in use from now on.
    fn added(&mut self, ai: &'static str, id: &str) -> Effect {
        if !self.adding.remove(&(ai.to_string(), id.to_string())) {
            return Effect::Redraw;
        }
        match self.switch(ai, id) {
            Effect::Switched(ai) => Effect::Added(ai),
            // Picked by hand before its sign-in ended: its tabs wait for this read already.
            _ => Effect::Redraw,
        }
    }

    /// Open tabs may be moved to this account now (the tests read it; the window asks for the reason).
    #[cfg(test)]
    pub fn signed_in(&self, ai: &str, id: &str) -> bool {
        self.move_block(ai, id).is_none()
    }

    /// Why no tab may move to this account now (rules 1544 and 1584); None when one may: the default account always; an
    /// extra one when its last check said "Signed in", or, with no check yet, when its last read found its login file.
    /// "Signed out" and "Login expired" never: a session moved to an account with no login would stop at its sign-in.
    pub fn move_block(&self, ai: &str, id: &str) -> Option<Why> {
        if id == DEFAULT_ID {
            return None;
        }
        let key = (ai.to_string(), id.to_string());
        // Its conversations are not linked yet: a moved tab would find no session (rule 1545).
        if self.unlinked.contains(&key) {
            return Some(Why::NotLinked);
        }
        let login = match self.status.get(&key).map(|(s, _)| s) {
            Some(Status::SignedIn) => true,
            Some(Status::SignedOut | Status::Expired) => false,
            // Not checked (the checks run while the Accounts page shows): the login file says.
            _ => self.logins.get(&key).copied().unwrap_or(false),
        };
        (!login).then_some(Why::NotSignedIn)
    }

    /// Links the shared setup of these extra accounts again, on a worker (rule 1539): a tab starts under them.
    pub fn relink_all(&self, picks: &[(String, String)]) {
        let picks: Vec<(&'static str, String)> = picks
            .iter()
            .filter(|(_, id)| id != DEFAULT_ID)
            .filter_map(|(ai, id)| Some((ai_static(ai)?, id.clone())))
            .collect();
        if picks.is_empty() {
            return;
        }
        self.work("relink", move |io, _| {
            for (ai, id) in &picks {
                io.relink(ai, id);
            }
        });
    }

    /// "Add account" (rule 1537): a new account of `ai` with its own folder; its sign-in tab opens once the folder is
    /// made. agy keeps one login (rule 1533): nothing.
    pub fn add(&mut self, ai: &str) -> Effect {
        let Some(ai) = ai_static(ai).filter(|a| multi(a)) else {
            return Effect::Nothing;
        };
        let id = loop {
            let id = crate::accounts::new_id();
            if self.store.of(ai).is_some_and(|x| x.find(&id).is_none()) {
                break id;
            }
        };
        if !self.store.add(ai, &id) {
            return Effect::Nothing;
        }
        self.adding.insert((ai.to_string(), id.clone()));
        self.save();
        let mk = id.clone();
        self.work("make", move |io, post| {
            let ok = match io.make(ai, &mk) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("accounts: a {ai} account's folder was not made: {e}");
                    false
                }
            };
            Self::say(post, AccountsMsg::Made { ai, id: mk, ok });
        });
        Effect::Redraw
    }

    /// The ⋯ menu's Remove: the question opens in the row.
    pub fn ask_remove(&mut self, ai: &str, id: &str) {
        if id != DEFAULT_ID {
            self.confirm = Some((ai.to_string(), id.to_string()));
        }
    }

    pub fn cancel_remove(&mut self) {
        self.confirm = None;
    }

    /// The question's Remove (rule 1538): the account leaves the store at once (the one in use falls back to the
    /// default) and its folder is removed on a worker, links first.
    pub fn remove(&mut self, ai: &str, id: &str) -> Effect {
        self.confirm = None;
        let Some(ai) = ai_static(ai) else {
            return Effect::Nothing;
        };
        let was_active = self.store.active_id(ai) == id;
        if id == DEFAULT_ID || !self.store.remove(ai, id) {
            return Effect::Nothing;
        }
        self.status.remove(&(ai.to_string(), id.to_string()));
        // A removed account is never a move's target again (rule 1545).
        self.logins.remove(&(ai.to_string(), id.to_string()));
        self.unlinked.remove(&(ai.to_string(), id.to_string()));
        self.adding.remove(&(ai.to_string(), id.to_string()));
        self.sign_ins.retain(|_, s| !(s.ai == ai && s.id == id));
        self.save();
        let rm = id.to_string();
        self.work("remove", move |io, post| {
            if let Err(e) = io.remove(ai, &rm) {
                log::warn!("accounts: a removed {ai} account's folder is left: {e}");
            }
            io.drop_avatar(ai, &rm);
            Self::say(post, AccountsMsg::Removed);
        });
        if was_active {
            self.publish_active_dirs();
            Effect::Switched(ai)
        } else {
            Effect::Redraw
        }
    }

    /// "Change avatar…" or a press on the avatar (rule 1541): the file picker opens at once.
    pub fn pick_avatar(&self, ai: &str, id: &str) {
        let (Some(ai), Some(pick)) = (ai_static(ai), self.pick.clone()) else {
            return;
        };
        let (post, id) = (Arc::clone(&self.post), id.to_string());
        pick(Box::new(move |file| {
            Self::say(&post, AccountsMsg::Picked { ai, id, file });
        }));
    }

    /// "Use the default avatar".
    pub fn default_avatar(&mut self, ai: &str, id: &str) -> Effect {
        let Some(ai) = ai_static(ai) else {
            return Effect::Nothing;
        };
        if !self.store.set_avatar(ai, id, false) {
            return Effect::Nothing;
        }
        pictures_changed();
        self.save();
        let id = id.to_string();
        self.work("avatar", move |io, _| io.drop_avatar(ai, &id));
        Effect::Redraw
    }

    /// The folder "Open its folder" shows.
    pub fn folder(&self, ai: &str, id: &str) -> Option<PathBuf> {
        self.io.folder(ai, id)
    }

    /// A worker's answer.
    pub fn on_msg(&mut self, m: AccountsMsg) -> Effect {
        match m {
            AccountsMsg::Loaded(a, agy) => {
                self.store = a;
                self.agy_here = agy;
                self.loaded = true;
                self.publish_active_dirs();
                Effect::Loaded
            }
            AccountsMsg::Read { ai, id, read } => {
                self.logins.insert((ai.to_string(), id.clone()), read.login);
                if self.store.set_read(ai, &id, read.email, read.plan) {
                    self.save();
                }
                Effect::Redraw
            }
            AccountsMsg::SignInRead { tab, ai, id, read } => {
                let key = (ai.to_string(), id.clone());
                // The account was removed while the worker read.
                if !self.sign_ins.contains_key(&tab) {
                    return Effect::Nothing;
                }
                // What an earlier check said, or one still under way will say, is about the time before this sign-in.
                self.status.remove(&key);
                self.checking.remove(&key);
                let login = read.login;
                self.logins.insert(key, login);
                if self.store.set_read(ai, &id, read.email, read.plan) {
                    self.save();
                }
                if login {
                    self.added(ai, &id)
                } else {
                    Effect::Redraw
                }
            }
            AccountsMsg::SignInChecked {
                tab,
                ai,
                id,
                status,
            } => {
                let Some(s) = self.sign_ins.get_mut(&tab) else {
                    return Effect::Nothing;
                };
                s.reading = false;
                let last = s.last;
                let key = (ai.to_string(), id.clone());
                let signed = status == Status::SignedIn
                    || (status == Status::Unknown
                        && self.logins.get(&key).copied().unwrap_or(false));
                let at = (status != Status::Unknown).then(|| (self.clock)());
                self.status.insert(key.clone(), (status, at));
                if signed || last {
                    self.sign_ins.remove(&tab);
                }
                if signed {
                    return self.added(ai, &id);
                }
                // The tab closed with no login: the sign-in was given up, and nothing switches (rule 1586).
                if last && !self.sign_ins.values().any(|s| s.ai == ai && s.id == id) {
                    self.adding.remove(&key);
                }
                Effect::Redraw
            }
            AccountsMsg::Status { ai, id, status } => {
                let key = (ai.to_string(), id);
                // A sign-in ended while this check ran (rule 1587): its answer is older than that sign-in's own.
                if !self.checking.remove(&key) {
                    return Effect::Nothing;
                }
                let at = (status != Status::Unknown).then(|| (self.clock)());
                self.status.insert(key, (status, at));
                Effect::Redraw
            }
            AccountsMsg::Made { ai, id, ok } => {
                if ok {
                    Effect::SignIn(ai, id)
                } else {
                    self.adding.remove(&(ai.to_string(), id));
                    Effect::Redraw
                }
            }
            AccountsMsg::Removed => Effect::Redraw,
            AccountsMsg::Linked { ai, id, ok } => {
                if ok {
                    self.unlinked.remove(&(ai.to_string(), id));
                }
                Effect::Redraw
            }
            AccountsMsg::Picked { ai, id, file } => {
                if let Some(file) = file {
                    self.work("avatar", move |io, post| {
                        let ok = match io.import_avatar(ai, &id, &file) {
                            Ok(()) => true,
                            Err(e) => {
                                log::warn!("accounts: the picture was not used: {e}");
                                false
                            }
                        };
                        Self::say(post, AccountsMsg::Avatar { ai, id, ok });
                    });
                }
                Effect::Nothing
            }
            AccountsMsg::Avatar { ai, id, ok } => {
                if ok {
                    pictures_changed();
                }
                if ok && self.store.set_avatar(ai, &id, true) {
                    self.save();
                }
                Effect::Redraw
            }
            AccountsMsg::SignIn { ai, id } => Effect::SignIn(ai, id),
        }
    }

    /// An account's sign-in tab was asked for: it is checked again once the page shows next.
    pub fn forget_status(&mut self, ai: &str, id: &str) {
        self.status.remove(&(ai.to_string(), id.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::FakeIo;
    use std::sync::Mutex;

    type Seen = Arc<Mutex<Vec<UiMsg>>>;

    fn hub() -> (AccountsHub, Arc<FakeIo>, Seen) {
        let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let post: Post = Arc::new(move |m| s.lock().unwrap().push(m));
        let h = AccountsHub::new(io.clone(), post).with_clock(Arc::new(|| 1_000_000));
        (h, io, seen)
    }

    /// Runs the workers' answers through the hub until none come.
    fn settle(h: &mut AccountsHub, seen: &Seen) -> Vec<Effect> {
        let mut out = Vec::new();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let msgs: Vec<UiMsg> = std::mem::take(&mut *seen.lock().unwrap());
            if msgs.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(20));
                if !seen.lock().unwrap().is_empty() {
                    continue;
                }
                if std::time::Instant::now() > end || !out.is_empty() {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    if seen.lock().unwrap().is_empty() {
                        return out;
                    }
                }
                continue;
            }
            for m in msgs {
                if let UiMsg::Accounts(m) = m {
                    out.push(h.on_msg(m));
                }
            }
        }
    }

    #[test]
    fn the_store_loads_and_the_reads_fill_the_rows() {
        let (mut h, _io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        let info = h.info();
        assert_eq!(
            info.rows.len(),
            5,
            "three Claude accounts, one Codex and agy's"
        );
        assert_eq!(info.rows[0].email, "name@example.com");
        assert!(info.rows[0].in_use && info.rows[0].default);
        assert_eq!(info.rows[1].email, "work@company.com");
        assert_eq!(info.rows[1].plan, "Pro");
        assert!(!info.rows[1].in_use);
    }

    /// Rule 1536: the checks run when the page shows, and a fresh one is not run again.
    #[test]
    fn the_page_checks_once_then_keeps_a_fresh_status() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.page_shown();
        assert!(h.info().rows.iter().all(|r| r.status == Status::Checking));
        settle(&mut h, &seen);
        let info = h.info();
        assert_eq!(info.rows[0].status, Status::SignedIn);
        assert_eq!(info.rows[0].checked, "Checked just now");
        assert_eq!(info.rows[2].status, Status::SignedOut);
        assert_eq!(info.rows[3].status, Status::Expired);
        let checks = io.calls().iter().filter(|c| c.starts_with("check")).count();
        h.page_shown();
        settle(&mut h, &seen);
        assert_eq!(
            io.calls().iter().filter(|c| c.starts_with("check")).count(),
            checks
        );
    }

    /// Rule 1534 and 1535: a switch changes the account in use and the new tabs' variables; the default adds none.
    #[test]
    fn a_switch_changes_what_new_tabs_get() {
        let (mut h, _io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        assert!(h.tab_env().is_empty());
        assert_eq!(h.switch("claude", "3fa9c2d1"), Effect::Switched("claude"));
        let env = h.tab_env();
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].0, "CLAUDE_CONFIG_DIR");
        assert_eq!(h.switch("claude", "3fa9c2d1"), Effect::Nothing);
        assert_eq!(h.switch("claude", "nothere1"), Effect::Nothing);
        h.switch("claude", DEFAULT_ID);
        assert!(h.tab_env().is_empty());
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1534: a switch reads the account again (a new one signed in since shows its email), and the store's
    /// first read with the default accounts alone switches nothing (rule 1542).
    #[test]
    fn a_switch_reads_the_account_again_and_the_first_read_switches_nothing() {
        let (mut h, io, seen) = hub();
        h.start();
        let fx = settle(&mut h, &seen);
        assert!(fx.contains(&Effect::Loaded));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Switched(_))));
        assert_eq!(h.add("codex"), Effect::Redraw);
        settle(&mut h, &seen);
        let new = h.store().codex.list.last().unwrap().id.clone();
        let reads = |io: &FakeIo| {
            io.calls()
                .iter()
                .filter(|c| **c == format!("read codex {new}"))
                .count()
        };
        let before = reads(&io);
        assert_eq!(h.switch("codex", &new), Effect::Switched("codex"));
        settle(&mut h, &seen);
        assert_eq!(reads(&io), before + 1);
        assert!(io.calls().contains(&format!("relink codex {new}")));
        h.switch("codex", DEFAULT_ID);
        crate::accounts::set_active_dir("codex", None);
    }

    /// Rule 1544: open tabs move only to an account that is signed in: the default always; an extra one once its read
    /// found its login file, or a check said "Signed in"; "Signed out" and "Login expired" never.
    #[test]
    fn a_move_waits_for_a_signed_in_account() {
        let (mut h, io, seen) = hub();
        io.set_no_login("claude", "5be0a7c4");
        assert!(!h.signed_in("claude", "3fa9c2d1"), "not read yet");
        assert!(h.signed_in("claude", DEFAULT_ID));
        h.start();
        settle(&mut h, &seen);
        assert!(h.signed_in("claude", "3fa9c2d1"));
        assert!(!h.signed_in("claude", "5be0a7c4"), "no login file");
        // The page's checks of both are under way.
        for id in ["3fa9c2d1", "5be0a7c4"] {
            h.checking.insert(("claude".into(), id.into()));
        }
        h.on_msg(AccountsMsg::Status {
            ai: "claude",
            id: "3fa9c2d1".into(),
            status: Status::Expired,
        });
        assert!(!h.signed_in("claude", "3fa9c2d1"), "Login expired");
        h.on_msg(AccountsMsg::Status {
            ai: "claude",
            id: "5be0a7c4".into(),
            status: Status::SignedIn,
        });
        assert!(h.signed_in("claude", "5be0a7c4"), "a check said Signed in");
        // Rule 1545: an account switched to takes moves only once its conversations are linked again.
        assert_eq!(h.switch("claude", "5be0a7c4"), Effect::Switched("claude"));
        assert!(!h.signed_in("claude", "5be0a7c4"), "not linked yet");
        settle(&mut h, &seen);
        assert!(h.signed_in("claude", "5be0a7c4"));
    }

    /// Rule 1537: Add makes the folder, then asks for the sign-in tab; agy has no Add.
    #[test]
    fn add_makes_the_folder_then_signs_in() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        assert_eq!(h.add("agy"), Effect::Nothing);
        assert_eq!(h.add("codex"), Effect::Redraw);
        let fx = settle(&mut h, &seen);
        let new = h.store().codex.list.last().unwrap().id.clone();
        assert!(fx.contains(&Effect::SignIn("codex", new.clone())));
        assert!(io.calls().contains(&format!("make codex {new}")));
        assert_eq!(
            h.store().codex.active,
            DEFAULT_ID,
            "no switch before its sign-in ends"
        );
    }

    fn reads(io: &FakeIo, id: &str) -> usize {
        let want = format!("read codex {id}");
        io.calls().iter().filter(|c| **c == want).count()
    }

    /// Rules 1586 and 1587: the sign-in tab back at its shell has its account read; with no login nothing switches; the
    /// next time its email and plan show and it is in use.
    #[test]
    fn a_finished_sign_in_shows_the_account_and_puts_it_in_use() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.add("codex");
        settle(&mut h, &seen);
        let new = h.store().codex.list.last().unwrap().id.clone();
        io.set_no_login("codex", &new);
        h.sign_in_opened("t", "codex", &new, 0);
        h.sign_in_step(&|_| Some(0));
        assert_eq!(reads(&io, &new), 0, "the sign-in still runs");
        // Ctrl+C in the sign-in: the prompt shows, no login.
        h.sign_in_step(&|_| Some(1));
        h.sign_in_step(&|_| Some(1));
        let fx = settle(&mut h, &seen);
        assert!(fx.iter().all(|e| *e == Effect::Redraw), "{fx:?}");
        assert_eq!(reads(&io, &new), 1, "one read a prompt");
        assert_eq!(h.store().codex.active, DEFAULT_ID);
        assert_eq!(h.move_block("codex", &new), Some(Why::NotSignedIn));
        // The person signs in from the same tab: the file says so before the check does.
        io.set_read("codex", &new, "new@example.com", "Plus");
        io.set_status("codex", &new, Status::SignedIn);
        h.sign_in_step(&|_| Some(2));
        let fx = settle(&mut h, &seen);
        assert!(fx.contains(&Effect::Added("codex")), "{fx:?}");
        assert_eq!(h.store().codex.active, new);
        let row = h.info().rows.into_iter().find(|r| r.id == new).unwrap();
        assert_eq!(
            (row.email.as_str(), row.plan.as_str(), row.in_use),
            ("new@example.com", "Plus", true)
        );
        assert!(h.signed_in("codex", &new));
        assert!(!h.signing_in(), "its tab is a plain shell now");
        h.switch("codex", DEFAULT_ID);
        crate::accounts::set_active_dir("codex", None);
    }

    /// Rule 1587: a check the Accounts page started before the sign-in ended answers late: it never overrules the
    /// sign-in's own read and check, so a move to the account is not held back.
    #[test]
    fn a_check_from_before_a_sign_in_never_overrules_it() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        io.set_read("claude", "5be0a7c4", "side@example.com", "Pro");
        h.page_shown();
        h.sign_in_opened("t", "claude", "5be0a7c4", 0);
        h.on_msg(AccountsMsg::SignInRead {
            tab: "t".into(),
            ai: "claude",
            id: "5be0a7c4".into(),
            read: io.read("claude", "5be0a7c4"),
        });
        h.on_msg(AccountsMsg::SignInChecked {
            tab: "t".into(),
            ai: "claude",
            id: "5be0a7c4".into(),
            status: Status::SignedIn,
        });
        h.on_msg(AccountsMsg::Status {
            ai: "claude",
            id: "5be0a7c4".into(),
            status: Status::SignedOut,
        });
        assert_eq!(h.move_block("claude", "5be0a7c4"), None);
    }

    /// Rule 1586: a sign-in tab closed with no login switches nothing, then or later; one closed right after its login
    /// still counts.
    #[test]
    fn an_abandoned_sign_in_switches_nothing() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.add("codex");
        settle(&mut h, &seen);
        let new = h.store().codex.list.last().unwrap().id.clone();
        io.set_no_login("codex", &new);
        h.sign_in_opened("t", "codex", &new, 0);
        h.sign_in_step(&|_| None);
        settle(&mut h, &seen);
        assert!(!h.signing_in());
        assert_eq!(h.store().codex.active, DEFAULT_ID);
        // "Sign in" in Settings later: the account is read, and it is not put in use.
        io.set_read("codex", &new, "new@example.com", "Plus");
        io.set_status("codex", &new, Status::SignedIn);
        h.sign_in_opened("u", "codex", &new, 0);
        h.sign_in_step(&|_| None);
        let fx = settle(&mut h, &seen);
        assert!(!fx.iter().any(|e| matches!(e, Effect::Added(_))));
        assert_eq!(h.store().codex.active, DEFAULT_ID);
        assert!(h.info().rows.iter().any(|r| r.email == "new@example.com"));
        // Added, signed in, and the tab closed before its prompt showed.
        h.add("codex");
        settle(&mut h, &seen);
        let third = h.store().codex.list.last().unwrap().id.clone();
        io.set_read("codex", &third, "third@example.com", "Pro");
        h.sign_in_opened("v", "codex", &third, 0);
        h.sign_in_step(&|_| None);
        settle(&mut h, &seen);
        assert_eq!(h.store().codex.active, third);
        h.switch("codex", DEFAULT_ID);
        crate::accounts::set_active_dir("codex", None);
    }

    /// Rule 1538: Remove asks first, never takes the default, and the one in use falls back to the default.
    #[test]
    fn remove_asks_then_removes_and_never_the_default() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.ask_remove("claude", DEFAULT_ID);
        assert!(h.info().rows.iter().all(|r| !r.confirm));
        h.ask_remove("claude", "3fa9c2d1");
        assert!(h.info().rows[1].confirm);
        h.cancel_remove();
        assert!(!h.info().rows[1].confirm);
        assert_eq!(h.remove("claude", DEFAULT_ID), Effect::Nothing);
        h.switch("claude", "3fa9c2d1");
        assert_eq!(h.remove("claude", "3fa9c2d1"), Effect::Switched("claude"));
        settle(&mut h, &seen);
        assert_eq!(h.store().claude.active, DEFAULT_ID);
        assert!(io.calls().contains(&"remove claude 3fa9c2d1".to_string()));
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1541: a picked picture is copied in and the row shows it; the default avatar takes it away.
    #[test]
    fn a_picked_picture_becomes_the_avatar() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.on_msg(AccountsMsg::Picked {
            ai: "claude",
            id: DEFAULT_ID.into(),
            file: Some(PathBuf::from("me.png")),
        });
        settle(&mut h, &seen);
        assert!(io.calls().contains(&"avatar claude default".to_string()));
        assert!(h.info().rows[0].avatar.is_some());
        h.default_avatar("claude", DEFAULT_ID);
        assert!(h.info().rows[0].avatar.is_none());
        // A cancelled picker changes nothing.
        h.on_msg(AccountsMsg::Picked {
            ai: "claude",
            id: DEFAULT_ID.into(),
            file: None,
        });
        assert!(h.info().rows[0].avatar.is_none());
    }
}
