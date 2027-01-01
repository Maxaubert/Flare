//! The accounts' state on the UI thread (rules 1533 to 1541): the store, what was read of each account, the statuses,
//! the inline remove question. Shared by the quick view (which switches the account in use) and Settings > Accounts
//! (which manages them and has no pick; rules 1538 and 1586 say when it still changes it). Every read, check and file change runs on a worker through the
//! [`AccountsIo`] door and answers by `UiMsg::Accounts`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use flare_settings::page::accounts::{
    AccountRow, AccountsInfo, NEW_ACCOUNT, WeekUsed, checked_text,
};

use crate::account_limits::{AccountUse, MAIN, Unread, Who};
use crate::account_moves::Why;
use crate::accounts::{
    AccountRead, Accounts, AccountsIo, DEFAULT_ID, Email, Io, Login, Status, initial, multi,
};
use crate::appctl::{Post, UiMsg};
use crate::auto_switch::{Decision, Facts, LIMIT_PCT, REFUSED_S, Reading, Refusal, Wait};
use crate::live_switch::{Done, Fail, Watch, Watched};
use crate::usage_api::{BACKGROUND_S, EVERY_S, FRESH_S, Failure, Held, Pacer};
use crate::usage_feed::{AgentKind, AiUsage, Window};
use crate::usage_keep::Saved;

/// How often the live login is looked at for a refresh of another account's (rule 1665), in seconds.
pub const WATCH_S: i64 = 15;
/// Right after a switch (rule 1732) the live login is looked at at once, then every [`WATCH_FAST_S`] for
/// [`WATCH_AFTER_SWITCH_S`]: a session still on the old login may refresh it and write it back in that stretch.
pub const WATCH_FAST_S: i64 = 3;
pub const WATCH_AFTER_SWITCH_S: i64 = 300;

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

/// What the usage call of an account not in use gave.
#[derive(Debug)]
pub struct UseAnswer {
    ai: &'static str,
    id: String,
    /// The account's email when it was asked: another one by now is another login's answer.
    email: Option<Email>,
    result: Result<AccountUse, Unread>,
}

/// What a worker says.
#[derive(Debug)]
pub enum AccountsMsg {
    /// A live switch ended (rule 1660): made live, or why not. `quiet`: the one at start (no toast).
    LiveDone {
        from: String,
        to: String,
        auto: bool,
        undo: bool,
        quiet: bool,
        result: Result<Done, Fail>,
    },
    /// The live-file watch looked (rule 1665).
    LiveWatched(Watched),
    /// The use of the accounts not in use, read with their own logins (rule 1666).
    Usages(Vec<UseAnswer>),
    /// The use of one account not in use, asked for the open popover.
    Limits(UseAnswer),
    /// The use of the accounts as the last run kept it (rule 2215), read at start before the store.
    Kept(Vec<Saved>),
    /// The store, read at start, and whether agy is on this PC.
    Loaded(Accounts, bool),
    /// The store, read by the restore's worker before any tab is spawned (rule 1609), and the saved tabs' accounts that
    /// are not listed any more.
    Stored(Accounts, Vec<(String, String)>),
    /// Account folders in the profile that the list read at start did not name (rule 1609).
    Unlisted(Vec<(&'static str, String)>),
    /// A folder made again for a removed account could not be deleted: tried again later.
    GhostLeft { ai: &'static str, id: String },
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
    /// A removed account's folder is gone (rule 1602), or still there with a warning in the log: tried again later.
    Dropped {
        ai: &'static str,
        id: String,
        ok: bool,
    },
    /// A listed account an older Flare made before its sign-in has no login, for sure (rule 1617).
    NeverSigned { ai: &'static str, id: String },
    /// Such an account has a login after all, one no file may show: remembered, as it may sign out later (rule 1617).
    WasSigned { ai: &'static str, id: String },
    /// The look at an account whose sign-in was given up ended (rule 1617).
    Discarded {
        ai: &'static str,
        id: String,
        left: Left,
    },
    /// The default account's sign-out ended (rule 1600): done, or the line its row says.
    SignedOut {
        ai: &'static str,
        result: Result<(), String>,
    },
    /// The removed default account's home is signed in again (rule 1603).
    DefaultBack { ai: &'static str, read: AccountRead },
    /// The look at a removed default account's home ended with no login there.
    DefaultStillOut,
    /// "/login" was typed in tab `tab` (rule 1604): its account, read and checked.
    LoginChecked {
        tab: String,
        id: String,
        read: AccountRead,
        status: Status,
    },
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

/// What became of an account whose sign-in was given up (rule 1617).
#[derive(Debug)]
pub enum Left {
    /// It had no login: its folder is deleted.
    Gone,
    /// It has a login after all.
    Login(AccountRead),
    /// The AI's own program did not say: looked at again later.
    Unsure,
    /// The folder could not be deleted: tried again later.
    Failed,
}

/// What the window does after a message.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// What the last run read of the accounts is here, after the store was (rule 2215): the card shows it.
    LastUse,
    /// Draw the quick view and the Accounts page again.
    Redraw,
    /// The account in use changed: new tabs get new variables, the usage follows (rule 1535).
    Switched(&'static str),
    /// An account just added finished its sign-in and is in use now (rule 1586): what a pick in the quick view does,
    /// the open Claude tabs' moves included.
    Added(&'static str),
    /// An account joined or left the list with the one in use as it was (rule 1617): new tabs and the windows follow.
    Listed(&'static str),
    /// An account left the list (rules 1538 and 1600), and whether it was the one in use: the window follows, and open
    /// Claude tabs on it move to the one in use now.
    Removed(&'static str, bool),
    /// Open this account's sign-in tab (rule 1537).
    SignIn(&'static str, String),
    /// The store was read at start: new tabs get the accounts in use, and only an AI whose account in use is an extra
    /// one forgets the numbers read so far (with the default accounts alone, nothing changes).
    Loaded,
    /// A live switch made `to` live (rule 1660; `moved`: the login changed, so the tabs follow on their next call).
    /// Not `quiet`: the toast says so, with Undo back to `from`. `undo`: the person pressed that Undo.
    LiveSwitched {
        from: String,
        to: String,
        auto: bool,
        undo: bool,
        quiet: bool,
        moved: bool,
    },
    /// A live switch failed; the live login is as it was (rule 1665).
    LiveFailed {
        still_on: String,
    },
    /// Another account's refreshed login was parked and the live one written back (rule 1665).
    LiveRestored,
    /// The computer signed in to another account, and not by this Flare (rule 2232).
    LiveElsewhere,
    /// At the limit and no account has room (rule 1666): said once.
    AllAtLimit,
    /// The use of accounts not in use was read, or could not be: only the quick view is drawn again.
    Limits,
    /// The same, and one of them came into use while it was asked: the quick view's own source takes over what the
    /// answer says ([`AccountsHub::limits_known`]).
    LimitsInUse(&'static str),
    Nothing,
}

/// Switching by itself (rule 1666): what is known of the accounts' use.
#[derive(Debug, Default)]
struct AutoState {
    last_switch: Option<i64>,
    /// "All accounts are at their limit" was said for this stretch at the limit.
    said_full: bool,
    /// The account in use's last reading, and a call seen refused for the limit since the last switch (a tab's
    /// `rate_limit` stop, or the relay's 429 when it runs).
    live_reading: Option<Reading>,
    refused: Option<Refusal>,
    /// The same call while a tab stands stopped on it, with the automatic switch off too: an account left then has no
    /// room for a switch by hand ([`AccountsHub::room_in`]).
    stands: Option<Refusal>,
    /// A refused call of a tab on Fable was dropped for a reading with room, and the tab is still stopped: that reading
    /// can lag, and Fable's limit alone switches nothing, so the next reading that shows it spent brings the call back.
    fable_later: bool,
    /// The accounts left at their limit, by the automatic switch or by hand: they count as spent until a reading shows
    /// room again, so no two accounts are switched back and forth.
    left: HashMap<String, LeftSpent>,
    /// The other accounts' readings, when they were last asked for, and whether a read runs.
    readings: HashMap<String, Reading>,
    read_at: Option<i64>,
    reading: bool,
    /// When the live login last changed: calls still under way then run on the old login, so for
    /// [`READINGS_WAIT_S`] what they say of the use is not the account in use's.
    moved_at: Option<i64>,
    /// For the log: why it switches, or why not (fixed words), each once per change. `said` is the last one.
    notes: Vec<&'static str>,
    said: Option<&'static str>,
}

/// An account that was left at its limit.
#[derive(Clone, Copy, Debug)]
struct LeftSpent {
    at: i64,
    /// When that limit resets, where a reading said so; without it the account counts as spent for [`REFUSED_S`].
    reset: Option<i64>,
    /// Only its Fable limit is spent.
    fable: bool,
}

impl AutoState {
    fn note(&mut self, why: &'static str) {
        if self.said != Some(why) {
            self.said = Some(why);
            self.notes.push(why);
        }
    }
}

/// An account's last good reading, kept while Flare runs.
#[derive(Clone, Debug)]
pub struct Kept {
    pub used: AccountUse,
    /// When it came (Unix seconds).
    pub at: i64,
    /// The account's email then.
    email: Option<Email>,
}

/// The use of the accounts, as the popover and the automatic switch both read it: one pace per account (rule 1410),
/// whoever asks. The readings are kept for the next start (rule 2215), the rest is in memory only.
#[derive(Debug, Default)]
struct LimitsState {
    pacers: HashMap<Key, Pacer>,
    kept: HashMap<Key, Kept>,
    /// What the last run kept is here: before that nothing is written over it.
    restored: bool,
    /// The newest text to keep, until a worker has written it.
    to_save: Arc<Mutex<Option<String>>>,
    /// Why the last try of an account gave nothing, and its earliest next try (Unix seconds).
    failed: HashMap<Key, (Unread, i64)>,
    /// The account asked now for the popover, one at a time.
    asking: Option<Key>,
    /// The account of each AI the window's own usage source asks.
    in_use: HashMap<&'static str, String>,
}

/// What is known of an account that is in use from now on ([`AccountsHub::limits_moved`]).
#[derive(Debug)]
pub struct Moved {
    pub held: Held,
    pub kept: Option<Kept>,
    /// Why its last try failed, while the wait after it lasts, and until when (Unix seconds).
    pub failed: Option<(Failure, i64)>,
}

/// The two emails are of two logins. An email that is not known says nothing.
fn other_login(a: Option<&Email>, b: Option<&Email>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if !a.same(b))
}

/// The account at `i` has the login of the account in use or of an earlier row (rule 1606): one account to its AI. Never
/// so for the account in use itself.
fn same_login(a: &flare_settings::accounts::AiAccounts, i: usize) -> bool {
    a.list[i].id != a.active
        && a.list.iter().enumerate().any(|(j, b)| {
            (b.id == a.active || j < i)
                && matches!((&a.list[i].email, &b.email), (Some(x), Some(y)) if x.same(y))
        })
}

/// Seconds on a clock that never steps, for the pace of the usage calls.
fn steady_clock() -> Arc<dyn Fn() -> i64 + Send + Sync> {
    let start = std::time::Instant::now();
    Arc::new(move || start.elapsed().as_secs() as i64)
}

/// How long after a switch the use a tab or the usage call reports is not taken for the account in use (rules 1671
/// and 1733): calls under way when the login changed end on the old one (a stream can run for a while), and with the
/// relay on its settle time is 35 s of that.
pub const READINGS_WAIT_S: i64 = 45;

/// The automatic switch looks at least this often while the account in use is at a limit.
const AUTO_LOOK_S: i64 = 60;

/// A live switch waiting for the one under way (rule 1660).
#[derive(Debug)]
struct NextLive {
    to: String,
    undo: bool,
    quiet: bool,
    /// The emails to tell the live login's owner by, taken when it was asked for (a removed account's included); None:
    /// the list as it is when it runs.
    emails: Option<Vec<(String, Option<String>)>>,
}

/// How long Flare waits before it tries again to delete a removed account's folder (rule 1602), in seconds.
const DROP_AGAIN_S: i64 = 60;
/// How long Flare waits before it asks again whether a given-up account has a login (rule 1617), in seconds.
const UNSURE_AGAIN_S: i64 = RECHECK_S;
/// The least time between two looks at a removed default account's home (rule 1603), in seconds.
const LOOK_AGAIN_S: i64 = 60;
/// The AI whose "/login" Flare answers (rule 1604).
const CLAUDE: &str = "claude";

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
    /// The Accounts page asks for a read, whatever the prompts say (rule 1617).
    again: bool,
    /// A worker reads this account now.
    reading: bool,
    /// The tab has closed and its last read is under way or done.
    last: bool,
    /// What the last read found, with no login file: kept for the check that may still say "Signed in".
    read: Option<AccountRead>,
}

/// An account: its AI and its id.
type Key = (String, String);

/// Whether "Switch account at the limit" is greyed (rule 1926): off Windows while the live switch is not on, where it
/// can do nothing. Windows keeps the row as it was.
pub fn auto_switch_off(windows: bool, live: bool) -> bool {
    !windows && !live
}

/// What [`AccountsHub::sign_in_step`] compares: it grows with each prompt of the tab's shell, and once when a Claude
/// there names its session (a login made inside Claude shows no prompt).
pub fn sign_in_mark(prompts: u64, session: bool) -> u64 {
    prompts * 2 + u64::from(session)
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
    /// Accounts whose folder is being made: their sign-in tab is about to open (rule 1617).
    opening: HashSet<Key>,
    /// Given-up accounts a worker looks at now, and when the ones it could not delete are looked at next (rule 1617).
    discarding: HashSet<Key>,
    discard_at: HashMap<Key, i64>,
    /// When the Accounts page last had the unfinished accounts looked at again.
    unfinished_look: Option<i64>,
    /// The page came before the saved list was read: its look runs once the list is here.
    page_waits: bool,
    /// The open sign-in tabs, by tab id.
    sign_ins: HashMap<String, SignInTab>,
    confirm: Option<(String, String)>,
    checking: HashSet<(String, String)>,
    /// The AIs whose default account signs out now (rule 1600), and why the last try of one failed.
    signing_out: HashSet<&'static str>,
    sign_out_failed: HashMap<&'static str, String>,
    /// Removed accounts' folders tried, and when (rule 1602).
    dropping: HashMap<(String, String), i64>,
    /// Folders that may be there for no listed account, and when each is looked at next (rule 1609): those found at
    /// start, and a minute later the place of each one deleted, as a program on its way out can make it again.
    ghosts: HashMap<(&'static str, String), i64>,
    /// The last look at each removed default account's home (rule 1603).
    looked: HashMap<&'static str, i64>,
    /// The tabs where "/login" was typed and whose account is being checked (rule 1604).
    login_asks: HashSet<String>,
    pick: Option<PickImage>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The usage calls' own clock ([`steady_clock`]).
    pace_clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The agy program is on this PC (its row and note show).
    agy_here: bool,
    /// The saves asked for so far, and the newest one written: two save workers never write an older store over a newer
    /// one.
    saves: Arc<(std::sync::atomic::AtomicU64, std::sync::Mutex<u64>)>,
    /// Claude tabs follow a switch live through the one live login file (rule 1730): Windows, not `--e2e`, and no
    /// `ANTHROPIC_BASE_URL` or `CLAUDE_CONFIG_DIR` of the person's own.
    live: bool,
    /// The relay's variables while the hidden fallback runs (rules 1660 to 1666 and 1731).
    relay: Option<Vec<(String, String)>>,
    /// A live switch found no live login it may make (a Mac whose keychain item a sign-out deleted, rule 1938): Claude
    /// tabs move the old way (their account's folder) until the next start, which tries the live switch again.
    live_lost: bool,
    /// A live switch runs (one at a time).
    live_busy: bool,
    /// A switch asked for while a live switch ran (a pick, an Undo, a removal): it runs when that one is done, the
    /// latest winning.
    live_next: Option<NextLive>,
    /// The live-file watch (rule 1665), whether a look runs, and when the last one started.
    watch: Arc<Mutex<Watch>>,
    watching: bool,
    watched_at: i64,
    /// Until when the watch looks every [`WATCH_FAST_S`] (rule 1732).
    watch_fast_until: i64,
    auto: AutoState,
    limits: LimitsState,
    /// How much of each account's weekly limit is used, as last drawn ([`AccountsHub::set_weeks`]).
    weeks: HashMap<Key, WeekUsed>,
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
            opening: HashSet::new(),
            discarding: HashSet::new(),
            discard_at: HashMap::new(),
            unfinished_look: None,
            page_waits: false,
            sign_ins: HashMap::new(),
            confirm: None,
            checking: HashSet::new(),
            signing_out: HashSet::new(),
            sign_out_failed: HashMap::new(),
            dropping: HashMap::new(),
            ghosts: HashMap::new(),
            looked: HashMap::new(),
            login_asks: HashSet::new(),
            pick: None,
            clock: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64)
            }),
            pace_clock: steady_clock(),
            agy_here: false,
            saves: Arc::new((
                std::sync::atomic::AtomicU64::new(0),
                std::sync::Mutex::new(0),
            )),
            live: false,
            relay: None,
            live_lost: false,
            live_busy: false,
            live_next: None,
            watch: Arc::new(Mutex::new(Watch::default())),
            watching: false,
            watched_at: i64::MIN / 2,
            watch_fast_until: i64::MIN / 2,
            auto: AutoState::default(),
            limits: LimitsState::default(),
            weeks: HashMap::new(),
        }
    }

    /// The live switch is on (rule 1730): new tabs get no Claude folder, and a Claude pick switches the live login.
    pub fn set_live(&mut self, on: bool) {
        self.live = on;
    }

    /// The relay fallback runs (rules 1662 and 1731): new tabs get its variables too. It implies the live switch.
    pub fn set_relay(&mut self, env: Option<Vec<(String, String)>>) {
        self.relay = env;
    }

    /// Claude tabs follow a switch live (rule 1730, or the relay fallback).
    pub fn live_mode(&self) -> bool {
        (self.live || self.relay.is_some()) && !self.live_lost
    }

    /// The relay fallback runs (rule 1731).
    pub fn relay_on(&self) -> bool {
        self.relay.is_some()
    }

    /// The relay's address, as its tabs' `ANTHROPIC_BASE_URL`.
    pub fn relay_url(&self) -> Option<String> {
        self.relay.as_ref().and_then(|e| {
            e.iter()
                .find(|(k, _)| k == crate::claude_relay::BASE_VAR)
                .map(|(_, v)| v.clone())
        })
    }

    /// The relay's variables, while it runs.
    pub fn relay_env(&self) -> Option<&[(String, String)]> {
        self.relay.as_deref().filter(|_| !self.live_lost)
    }

    /// The Claude accounts as (id, email): whose a live login is.
    fn claude_emails(&self) -> Vec<(String, Option<String>)> {
        self.store
            .claude
            .list
            .iter()
            .map(|a| {
                (
                    a.id.clone(),
                    a.email.as_ref().map(|e| e.as_str().to_ascii_lowercase()),
                )
            })
            .collect()
    }

    /// What the toast calls an account: its email, else "the default account" or "another account".
    pub fn claude_name(&self, id: &str) -> String {
        match self.store.claude.find(id).and_then(|a| a.email.clone()) {
            Some(e) => e.as_str().to_string(),
            None if id == DEFAULT_ID => "the default account".to_string(),
            None => "another account".to_string(),
        }
    }

    /// Makes Claude account `to` live on a worker (rule 1660). False when one runs already, `to` is in use or not
    /// listed.
    pub fn live_switch(&mut self, to: &str, auto: bool) -> bool {
        self.live_switch_by(to, auto, false)
    }

    fn live_switch_by(&mut self, to: &str, auto: bool, undo: bool) -> bool {
        if !self.live_mode()
            || !self.loaded
            || self.live_busy
            || self.store.active_id(CLAUDE) == to
            || self.store.claude.find(to).is_none()
        {
            return false;
        }
        let emails = self.claude_emails();
        self.live_switch_with(to, auto, undo, false, emails);
        true
    }

    /// A live switch runs.
    #[cfg(test)]
    pub fn live_busy(&self) -> bool {
        self.live_busy
    }

    /// A call refused for the limit was seen since the last switch (rule 1733).
    #[cfg(test)]
    pub fn limit_rejected(&self) -> bool {
        self.auto.refused.is_some()
    }

    /// A person's pick (rule 1667): it runs now, or right after the switch under way (never dropped).
    pub fn pick_live(&mut self, to: &str) {
        self.by_hand(to, false);
    }

    /// Undo on the toast: back to `to`, as [`AccountsHub::pick_live`]. No stopped tab goes on for it (rule 1862).
    pub fn undo_live(&mut self, to: &str) {
        self.by_hand(to, true);
    }

    fn by_hand(&mut self, to: &str, undo: bool) {
        if self.live_busy {
            self.live_next = Some(NextLive {
                to: to.to_string(),
                undo,
                quiet: false,
                emails: None,
            });
        } else {
            self.live_switch_by(to, false, undo);
        }
    }

    fn live_switch_with(
        &mut self,
        to: &str,
        auto: bool,
        undo: bool,
        quiet: bool,
        emails: Vec<(String, Option<String>)>,
    ) {
        self.live_busy = true;
        let from = self.store.active_id(CLAUDE).to_string();
        let to = to.to_string();
        self.work("live-switch", move |io, post| {
            let result = io.make_live(&to, &emails);
            Self::say(
                post,
                AccountsMsg::LiveDone {
                    from,
                    to,
                    auto,
                    undo,
                    quiet,
                    result,
                },
            );
        });
    }

    /// At start with the live switch on (rule 1660): the account in use is made live if it is not (the first start after
    /// this build, where `~/.claude` still holds the default account's login while an extra one is in use).
    fn live_sync(&mut self) {
        if !self.live_mode() || self.live_busy {
            return;
        }
        let to = self.store.active_id(CLAUDE).to_string();
        if self.store.claude.find(&to).is_none() {
            return;
        }
        let emails = self.claude_emails();
        self.live_switch_with(&to, false, false, true, emails);
    }

    /// The window's timer (rules 1665 and 1732): the live login is looked at every [`WATCH_S`], one look at a time; right
    /// after a switch at once, then every [`WATCH_FAST_S`] for [`WATCH_AFTER_SWITCH_S`]. A look is a hash of the file;
    /// only a changed file is asked about (rule 1670).
    pub fn live_tick(&mut self) {
        let now = (self.clock)();
        // The clock can step back: see auto_step.
        self.watched_at = self.watched_at.min(now);
        self.watch_fast_until = self.watch_fast_until.min(now + WATCH_AFTER_SWITCH_S);
        let every = if now < self.watch_fast_until {
            WATCH_FAST_S
        } else {
            WATCH_S
        };
        // With one Claude account there is no other account's login to tell apart: no look, no profile call.
        if !self.live_mode()
            || !self.loaded
            || self.watching
            || self.live_busy
            || self.store.claude.list.len() < 2
            || now - self.watched_at < every
        {
            return;
        }
        self.watching = true;
        self.watched_at = now;
        let live = self.store.active_id(CLAUDE).to_string();
        let emails = self.claude_emails();
        let watch = Arc::clone(&self.watch);
        self.work("live-watch", move |io, post| {
            let w = {
                let mut w = watch.lock().unwrap_or_else(PoisonError::into_inner);
                io.watch_live(&mut w, &live, &emails)
            };
            Self::say(post, AccountsMsg::LiveWatched(w));
        });
    }

    /// Rule 1732: right after the live login changed, the watch looks at once and then every [`WATCH_FAST_S`] for
    /// [`WATCH_AFTER_SWITCH_S`]. Without the relay a session on the old login takes whatever lands in the live file on
    /// its next call, so a stray refresh is put right within seconds.
    fn watch_after_switch(&mut self) {
        let now = (self.clock)();
        self.watch_fast_until = now + WATCH_AFTER_SWITCH_S;
        self.watched_at = i64::MIN / 2;
    }

    /// The account in use's use, from the quick view's usage call (rule 1666). `room`: the answer proves room in the
    /// 5-hour and the weekly limit ([`crate::usage_api::shows_room`]). It judges a refused call seen before it: with
    /// room that was a short limit of the server, and nothing is switched for it. None: these numbers judge no call.
    pub fn usage_seen(&mut self, r: Reading, room: Option<bool>) {
        if self.readings_stale() {
            return;
        }
        self.auto.live_reading = Some(r);
        if !r.spent() {
            self.auto.said_full = false;
        }
        let Some(room) = room else {
            return;
        };
        if self.auto.fable_later && self.auto.refused.is_none() && r.fable_spent() {
            self.limit_seen(true, true, false);
        }
        if let Some(x) = &mut self.auto.refused {
            if room && !r.spent_for(x.fable) {
                self.auto.fable_later = x.fable;
                self.auto.refused = None;
                self.auto.note("short-limit");
            } else {
                x.judged = true;
            }
        }
        if (self.auto.stands).is_some_and(|x| room && !r.spent_for(x.fable)) {
            self.auto.stands = None;
        }
    }

    /// The usage call of the account in use gave no reading: a refused call counts as the limit without one.
    pub fn usage_failed(&mut self) {
        if let Some(x) = &mut self.auto.refused {
            x.judged = true;
        }
    }

    /// The tests' word that account `id` is at its limit until `reset`.
    #[cfg(test)]
    pub fn set_spent(&mut self, id: &str, reset: i64) {
        let left = LeftSpent {
            at: (self.clock)(),
            reset: Some(reset),
            fable: false,
        };
        self.auto.left.insert(id.to_string(), left);
    }

    /// A call of the account in use was refused for its limit (rules 1666 and 1733: a tab's `rate_limit` stop, or the
    /// relay's 429): the other accounts are read again now. `fable`: the tab is on Fable. `ours`: its turn began after
    /// the last switch, so it is no call that ended on the old login. `ask`: a usage reading may come soon enough to
    /// judge it. False when it is not taken for the account in use's.
    pub fn limit_seen(&mut self, fable: bool, ours: bool, ask: bool) -> bool {
        if !ours && self.readings_stale() {
            return false;
        }
        let at = (self.clock)();
        // The other accounts are read again once per stretch at the limit, not at every refused call.
        let x = self.auto.refused.get_or_insert_with(|| {
            self.auto.read_at = None;
            Refusal {
                at,
                fable: false,
                other: false,
                judged: false,
            }
        });
        x.fable |= fable;
        x.other |= !fable;
        x.judged |= !ask;
        let x = *x;
        self.auto.stands = Some(self.auto.stands.map_or(x, |s| Refusal {
            at: s.at,
            fable: s.fable || x.fable,
            other: s.other || x.other,
            ..x
        }));
        self.auto.fable_later = false;
        true
    }

    /// How many seconds ago the first of the refused calls was seen.
    pub fn refused_ago(&self) -> Option<i64> {
        let x = self.auto.refused.or(self.auto.stands)?;
        Some((self.clock)() - x.at)
    }

    /// No tab is stopped on the refused calls any more (used again, or closed): they switch nothing.
    pub fn limit_gone(&mut self) {
        self.auto.refused = None;
        self.auto.stands = None;
        self.auto.fable_later = false;
    }

    /// Account `id` has room for a tab on Fable, as far as is known.
    pub fn fable_room(&self, id: &str) -> bool {
        !(self.auto.readings.get(id)).is_some_and(Reading::fable_spent)
    }

    /// Account `id` has room, as far as is known: for a switch by hand, which can go to any account (the automatic one
    /// picks). `fable`: for a tab on Fable. One that could not be read counts as one with room, as there.
    pub fn room_in(&self, id: &str, fable: bool) -> bool {
        let now = (self.clock)();
        let left = self.auto.left.get(id).is_some_and(|l| {
            (fable || !l.fable) && now < l.reset.unwrap_or(l.at.min(now) + REFUSED_S)
        });
        !left && self.spent_until(id, fable, now).is_none() && (!fable || self.fable_room(id))
    }

    /// Why the automatic switch did or did nothing since the last take, for the log.
    pub fn take_auto_notes(&mut self) -> Vec<&'static str> {
        std::mem::take(&mut self.auto.notes)
    }

    /// In how many seconds the automatic switch looks again by itself, while the account in use is at a limit: nothing
    /// else wakes a window whose tabs have all stopped. None: it waits for nothing, or an answer on its way wakes it.
    pub fn auto_wake_in(&self) -> Option<i64> {
        let spent = self.auto.live_reading.is_some_and(|r| r.spent());
        if !(spent || self.auto.refused.is_some()) || self.switch_pending() {
            return None;
        }
        let now = (self.clock)();
        let judged = self.auto.refused.filter(|r| !r.judged);
        [
            judged.map(|r| r.at + crate::auto_switch::JUDGE_S),
            (self.auto.last_switch).map(|t| t + crate::auto_switch::COOL_DOWN_S),
        ]
        .into_iter()
        .flatten()
        .map(|t| t - now)
        .filter(|s| *s > 0)
        .chain([AUTO_LOOK_S])
        .min()
    }

    /// "Switch account at the limit" can do something here: the live switch is on, with two or more Claude accounts.
    pub fn can_auto_switch(&self) -> bool {
        self.loaded && self.live_mode() && self.store.claude.several()
    }

    /// A live switch runs or waits, or the readings that decide about one are under way: the automatic messages wait.
    pub fn switch_pending(&self) -> bool {
        self.live_busy || self.live_next.is_some() || self.auto.reading
    }

    /// A reading after the reset showed room again: the refused call of before the reset switches nothing any more.
    pub fn limit_over(&mut self) {
        self.auto.refused = None;
        self.auto.stands = None;
        self.auto.fable_later = false;
        self.auto.live_reading = self.auto.live_reading.filter(|r| !r.spent());
    }

    /// Right after a switch: a reading may still be the old login's.
    fn readings_stale(&self) -> bool {
        let now = (self.clock)();
        self.auto
            .moved_at
            .is_some_and(|t| now - t < READINGS_WAIT_S)
    }

    /// The popover opened, or shows another AI now: an account whose reading is missing or over [`FRESH_S`] old is
    /// asked again as soon as its floor and any back-off allow (rule 1410).
    pub fn limits_opened(&mut self, ai: &str) {
        self.limits_prune(ai);
        let (now, wall) = ((self.pace_clock)(), (self.clock)());
        for ((of, id), pacer) in &mut self.limits.pacers {
            let kept = self.limits.kept.get(&(of.clone(), id.clone()));
            let fresh = kept.is_some_and(|k| (0..=FRESH_S).contains(&(wall - k.at)));
            if of == ai && !fresh {
                pacer.now_please(now);
            }
        }
    }

    /// Asks the next account of `ai` that is not in use and is due, while the popover shows them (`open`): one at a
    /// time, each answer starting the next through the window's draw.
    pub fn limits_step(&mut self, ai: &str, open: bool) {
        self.limits_ask(ai, open, 0);
    }

    /// [`Self::limits_step`] while no list shows them but the card does (rule 2217): each account once every
    /// [`BACKGROUND_S`], so its number is there when the list opens.
    pub fn limits_step_slow(&mut self, ai: &str) {
        self.limits_ask(ai, true, BACKGROUND_S);
    }

    /// Asks the next account of `ai` whose last try is at least `quiet` seconds ago.
    fn limits_ask(&mut self, ai: &str, open: bool, quiet: i64) {
        let Some(ai) = ai_static(ai).filter(|a| multi(a)) else {
            return;
        };
        // During a switch the logins are on the move, and the account asked could be the one in use a moment later.
        if !open
            || !self.loaded
            || self.limits.asking.is_some()
            || self.auto.reading
            || (ai == CLAUDE && self.live_busy)
            || self.store.of(ai).is_none_or(|a| a.list.len() < 2)
            || !self.io.reads_others(ai)
        {
            return;
        }
        self.limits_prune(ai);
        let now = (self.pace_clock)();
        let Some((id, email)) = self.limits_next(ai, now, quiet) else {
            return;
        };
        let key = (ai.to_string(), id.clone());
        self.limits
            .pacers
            .entry(key.clone())
            .or_default()
            .claim(now, None);
        self.limits.asking = Some(key);
        let started = self.work("limits", move |io, post| {
            let result = io.usage_of(ai, &id);
            Self::say(
                post,
                AccountsMsg::Limits(UseAnswer {
                    ai,
                    id,
                    email,
                    result,
                }),
            );
        });
        if !started {
            self.limits.asking = None;
        }
    }

    /// The first listed account of `ai` that is due: never the one in use (the quick view's own source asks it), nor
    /// one with the login of the account in use or of an earlier row.
    fn limits_next(&self, ai: &str, now: i64, quiet: i64) -> Option<(String, Option<Email>)> {
        let of = self.store.of(ai)?;
        of.list
            .iter()
            .enumerate()
            .filter(|(i, a)| a.id != of.active && !same_login(of, *i))
            .find(|(_, a)| {
                let key = (ai.to_string(), a.id.clone());
                // After a failure its own back-off says when.
                let failed = self.limits.failed.contains_key(&key);
                (self.limits.pacers.get(&key))
                    .is_none_or(|p| p.due(now, None) && (failed || p.quiet_for(now, quiet)))
            })
            .map(|(_, a)| (a.id.clone(), a.email.clone()))
    }

    /// Every listed account of `ai` with what is known of its limits, in the list's order, for the popover's block.
    /// `active` is what the quick view's own source read of the account in use and `active_failed` why its last try gave
    /// nothing; with no reading there, the last one kept of that account stands in. Empty with fewer than two accounts,
    /// and where the others cannot be read.
    pub fn limits_of_all(
        &self,
        ai: &str,
        active: &AiUsage,
        active_failed: Option<Unread>,
    ) -> Vec<Who> {
        let kind = AgentKind::parse(ai).filter(|_| multi(ai));
        let of = self.store.of(ai).filter(|a| a.list.len() >= 2);
        let (Some(kind), Some(of)) = (kind, of) else {
            return Vec::new();
        };
        if !self.loaded || !self.io.reads_others(ai) {
            return Vec::new();
        }
        let one = |i| self.who_of(ai, kind, of, i, active, active_failed);
        (0..of.list.len()).map(one).collect()
    }

    /// What is known of the limits of the account at place `i` of `of`, `ai`'s list; `active` and `active_failed` as in
    /// [`Self::limits_of_all`].
    fn who_of(
        &self,
        ai: &str,
        kind: AgentKind,
        of: &flare_settings::accounts::AiAccounts,
        i: usize,
        active: &AiUsage,
        active_failed: Option<Unread>,
    ) -> Who {
        let (now, a) = ((self.clock)(), &of.list[i]);
        let key = (ai.to_string(), a.id.clone());
        let in_use = a.id == of.active;
        let kept = self
            .limits
            .kept
            .get(&key)
            .filter(|k| !other_login(a.email.as_ref(), k.email.as_ref()));
        // After a removal the source still has the removed account's numbers, until the window hears of it.
        let asks = in_use && (!multi(ai) || self.limits.in_use.get(ai) == Some(&a.id));
        let own = asks.then_some(active).filter(|u| u.at.is_some());
        let used = MAIN.into_iter().filter_map(|w| {
            let last = kept.and_then(|k| k.used.main(w, k.at));
            match own {
                // The source leaves out a limit whose reset has passed: its row stays, with the dash.
                Some(u) => u
                    .main(w)
                    .cloned()
                    .or(last.filter(|l| l.resets_at.is_some_and(|t| t <= now))),
                None => last,
            }
        });
        let at = own.map_or(kept.map(|k| k.at), |u| u.at);
        let failed = if asks {
            active_failed
        } else {
            self.limits.failed.get(&key).map(|(why, _)| *why)
        };
        // The Accounts page's own check said so, and nothing was read of the account since.
        let checked_out = self.status.get(&key).is_some_and(|(s, t)| {
            *s == Status::SignedOut && at.is_none_or(|at| t.is_some_and(|t| at < t))
        });
        Who {
            name: a
                .email
                .as_ref()
                .map_or(NEW_ACCOUNT, |e| e.as_str())
                .to_string(),
            in_use,
            same_login: same_login(of, i),
            signed_out: checked_out
                || failed.is_some_and(|u| u.gone && u.failure == Failure::NoLogin),
            used: used.collect(),
            at,
            failed,
            ai: kind,
        }
    }

    /// Reads how much of the weekly limit of every listed account of `ai` is used for [`Self::info`]; true when something
    /// changed. `active` and `active_failed` as in [`Self::limits_of_all`], which draws nothing for one account alone;
    /// `off`: the user turned the reading of this AI's usage off; `none`: it has no limits to give (agy with an API key).
    pub fn set_weeks(
        &mut self,
        ai: &str,
        active: &AiUsage,
        active_failed: Option<Unread>,
        off: bool,
        none: bool,
    ) -> bool {
        let (Some(kind), Some(of)) = (AgentKind::parse(ai), self.store.of(ai)) else {
            return false;
        };
        let now = (self.clock)();
        let hidden = !self.io.reads_others(ai);
        let one = |(i, a): (usize, &flare_settings::accounts::Account)| {
            let key = (ai.to_string(), a.id.clone());
            let who = self.who_of(ai, kind, of, i, active, active_failed);
            // The page's own check said so, and nothing was read of the account since.
            let sign_in = self.status.get(&key).is_some_and(|(s, t)| {
                matches!(s, Status::SignedOut | Status::Expired)
                    && who.at.is_none_or(|at| t.is_some_and(|t| at < t))
            });
            // Only an answer of the account's own login proves that there is no weekly limit. agy has one source.
            let kept = self.limits.kept.get(&key);
            let no_limit = none
                || kept.is_some_and(|k| k.used.main(Window::Weekly, k.at).is_none())
                || (kind == AgentKind::Agy
                    && active.at.is_some()
                    && active.main(Window::Weekly).is_none());
            let facts = crate::account_week::Known {
                off,
                sign_in,
                no_limit,
                hidden: hidden && !who.in_use,
            };
            let week =
                crate::account_week::week(&who, facts, now, &crate::quick_items::local_fields);
            (key, week)
        };
        let new: Vec<(Key, WeekUsed)> = of.list.iter().enumerate().map(one).collect();
        self.weeks
            .retain(|k, _| k.0 != ai || new.iter().any(|(n, _)| n == k));
        let mut changed = false;
        for (key, week) in new {
            if self.weeks.get(&key) != Some(&week) {
                self.weeks.insert(key, week);
                changed = true;
            }
        }
        changed
    }

    /// Forgets what is kept of `ai`'s accounts that are not listed any more, and a reading of a login that another one
    /// took the place of.
    fn limits_prune(&mut self, ai: &str) {
        // Before the list is read every account would pass for a removed one.
        if !self.loaded {
            return;
        }
        let Some(a) = self.store.of(ai) else {
            return;
        };
        let l = &mut self.limits;
        let before = l.kept.len();
        let gone = |k: &Key| k.0 == ai && a.find(&k.1).is_none();
        l.pacers.retain(|k, _| !gone(k));
        l.failed.retain(|k, _| !gone(k));
        l.kept.retain(|k, r| {
            let now = a.find(&k.1).and_then(|x| x.email.as_ref());
            !gone(k) && (k.0 != ai || !other_login(now, r.email.as_ref()))
        });
        if l.kept.len() != before {
            self.limits_save();
        }
    }

    /// An answer about an account not in use: its pace and its reading, or why there is none. A failure keeps the last
    /// reading for the popover alone: the automatic switch tries an unreadable account last (rule 1666).
    fn limits_answer(&mut self, a: UseAnswer) {
        let Some(listed) = self.store.of(a.ai).and_then(|x| x.find(&a.id)) else {
            return;
        };
        let changed = other_login(listed.email.as_ref(), a.email.as_ref());
        let (now, wall) = ((self.pace_clock)(), (self.clock)());
        let key = (a.ai.to_string(), a.id);
        let pacer = self.limits.pacers.entry(key.clone()).or_default();
        pacer.tried(now, a.result.as_ref().map(|_| ()).map_err(|u| u.failure));
        let retry = wall + (pacer.next_at() - now);
        if key.0 == CLAUDE && (changed || a.result.is_err()) {
            self.auto.readings.remove(&key.1);
        }
        if changed {
            return;
        }
        match a.result {
            Ok(used) => self.limits_keep(key, used, wall, a.email),
            Err(why) => {
                self.limits.failed.insert(key, (why, retry));
            }
        }
    }

    /// When the limits that hold Claude account `id` at 100% have all reset, as its last reading has it.
    fn spent_until(&self, id: &str, fable: bool, now: i64) -> Option<i64> {
        let kept = self
            .limits
            .kept
            .get(&(CLAUDE.to_string(), id.to_string()))?;
        let AccountUse::Claude(r) = &kept.used else {
            return None;
        };
        let fable = (r.models.iter().flatten())
            .find(|m| fable && m.id() == crate::usage_feed::FABLE)
            .and_then(|m| m.limit);
        [r.five_hour, r.weekly, fable]
            .into_iter()
            .flatten()
            .filter(|l| l.used.round() >= f32::from(LIMIT_PCT) && l.resets_at > now)
            .map(|l| l.resets_at)
            .max()
    }

    fn limits_keep(&mut self, key: Key, used: AccountUse, at: i64, email: Option<Email>) {
        if key.0 == CLAUDE {
            let r = used.reading();
            let left = self.auto.left.get(&key.1);
            if left.is_some_and(|l| !r.empty() && !r.spent_for(l.fable)) {
                self.auto.left.remove(&key.1);
            }
            self.auto.readings.insert(key.1.clone(), r);
        }
        self.limits.failed.remove(&key);
        self.limits.kept.insert(key, Kept { used, at, email });
        self.limits_save();
    }

    /// Keeps the readings for the next start (rule 2215).
    fn limits_save(&self) {
        if !self.limits.restored {
            return;
        }
        let all = self.limits.kept.iter().map(|((ai, id), k)| Saved {
            ai: ai.clone(),
            id: id.clone(),
            email: k.email.clone(),
            at: k.at,
            used: k.used.clone(),
        });
        let text = crate::usage_keep::to_text(all.collect());
        let slot = Arc::clone(&self.limits.to_save);
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
        self.work("usage-keep", move |io, _| {
            // Written under the lock, so an older text never lands on a newer one.
            let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(t) = slot.take()
                && let Err(e) = io.save_usage(&t)
            {
                log::warn!("the last usage could not be kept: {e}");
            }
        });
    }

    /// The last reading of the account in use of `ai`, unless it is another login's.
    pub fn last_of_active(&self, ai: &str) -> Option<Kept> {
        let a = self.store.of(ai).filter(|_| self.loaded)?.active()?;
        let k = self.limits.kept.get(&(ai.to_string(), a.id.clone()))?;
        (!other_login(a.email.as_ref(), k.email.as_ref())).then(|| k.clone())
    }

    /// A good answer for an AI with one login (agy): kept for the next start.
    pub fn one_login_seen(&mut self, ai: &str, used: AiUsage, at: i64) {
        let Some(a) = self.store.of(ai).filter(|_| self.loaded) else {
            return;
        };
        if let Some(a) = a.active() {
            let (key, email) = ((ai.to_string(), a.id.clone()), a.email.clone());
            self.limits_keep(key, AccountUse::Codex(used), at, email);
        }
    }

    /// A good answer of the quick view's own source, read at `at`: the account in use's, kept for when it is not in use
    /// any more.
    pub fn limits_seen(&mut self, ai: &str, used: AccountUse, at: i64) {
        // Right after a live switch it may still be the old login's.
        if ai == CLAUDE && self.readings_stale() {
            return;
        }
        // A removal in Settings changes the account in use before the source hears of it: the answer is the old one's.
        if self.limits.in_use.get(ai).map(String::as_str) != Some(self.store.active_id(ai)) {
            return;
        }
        let Some(a) = self.store.of(ai).and_then(|x| x.active()) else {
            return;
        };
        let (key, email) = ((ai.to_string(), a.id.clone()), a.email.clone());
        self.limits_keep(key, used, at, email);
    }

    /// The account in use of `ai` changed: the pace goes over both ways (rule 1410). `left` is the pace of the source
    /// that asked the account left behind and `failed` why its last try gave nothing; the answer is what is known of
    /// the one in use now. None when it is the same account.
    pub fn limits_moved(&mut self, ai: &str, left: Held, failed: Option<Failure>) -> Option<Moved> {
        let ai = ai_static(ai)?;
        let to = self.store.active_id(ai).to_string();
        let known = self.limits.in_use.insert(ai, to.clone());
        let from = known.clone().unwrap_or_else(|| DEFAULT_ID.to_string());
        if from == to {
            return None;
        }
        let (now, wall) = ((self.pace_clock)(), (self.clock)());
        let key = (ai.to_string(), from);
        let mut pacer = Pacer::from_held(left, now, EVERY_S);
        if known.is_none() {
            // Which login the source read before the accounts were is not sure: the default account counts as asked.
            pacer = Pacer::default();
            pacer.claim(now, None);
        } else if let Some(failure) = failed {
            if ai == CLAUDE {
                self.auto.readings.remove(&key.1);
            }
            let why = Unread {
                failure,
                gone: false,
            };
            self.limits
                .failed
                .insert(key.clone(), (why, wall + (pacer.next_at() - now)));
        }
        self.limits.pacers.insert(key, pacer);
        self.limits_prune(ai);
        Some(self.limits_known(ai))
    }

    /// What is known of the account in use of `ai` from the time it was not.
    pub fn limits_known(&self, ai: &str) -> Moved {
        let (now, wall) = ((self.pace_clock)(), (self.clock)());
        let l = &self.limits;
        let key = (ai.to_string(), self.store.active_id(ai).to_string());
        Moved {
            held: l
                .pacers
                .get(&key)
                .map_or_else(|| Pacer::default().held(now), |p| p.held(now)),
            kept: l.kept.get(&key).cloned(),
            failed: l
                .failed
                .get(&key)
                .filter(|(_, retry)| *retry > wall)
                .map(|(why, retry)| (why.failure, *retry)),
        }
    }

    /// The quick view's own source asks this account now.
    fn source_asks(&self, a: &UseAnswer) -> bool {
        a.id == self.store.active_id(a.ai) && self.limits.in_use.get(a.ai) == Some(&a.id)
    }

    /// The store was read: with a default account in use, the usage source asked that one from the start.
    fn limits_loaded(&mut self) {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            if self.store.active_id(ai) == DEFAULT_ID {
                self.limits.in_use.insert(ai, DEFAULT_ID.to_string());
            }
        }
    }

    /// Switching by itself, on the window's timer (rule 1666): the other accounts' use is read every
    /// [`crate::auto_switch::PARKED_EVERY_S`] while it is on, and the policy decides. An account its pace holds back is
    /// left out and keeps its last reading.
    pub fn auto_step(&mut self, on: bool) -> Effect {
        if !on || !self.live_mode() || !self.loaded {
            self.auto.refused = None;
            self.auto.fable_later = false;
            self.auto.said = None;
            return Effect::Nothing;
        }
        let now = (self.clock)();
        // The clock can step back: a time ahead of it counts as now, so a wait lasts one interval at most.
        for at in [
            &mut self.auto.read_at,
            &mut self.auto.last_switch,
            &mut self.auto.moved_at,
        ] {
            *at = at.map(|t| t.min(now));
        }
        if let Some(x) = &mut self.auto.refused {
            x.at = x.at.min(now);
        }
        self.auto.left.retain(|_, l| {
            l.at = l.at.min(now);
            now < l.reset.unwrap_or(l.at + REFUSED_S)
        });
        let live = self.store.active_id(CLAUDE).to_string();
        let order: Vec<String> = self
            .store
            .claude
            .list
            .iter()
            .map(|a| a.id.clone())
            .filter(|id| {
                *id == live || self.logins.get(&(CLAUDE.to_string(), id.clone())) == Some(&true)
            })
            .collect();
        let due = self
            .auto
            .read_at
            .is_none_or(|t| now - t >= crate::auto_switch::PARKED_EVERY_S);
        if due && !self.auto.reading {
            let ask = self.auto_due(&order, &live);
            // With none to ask now, it is looked at again on the next step.
            if !ask.is_empty() {
                self.auto.read_at = Some(now);
                self.auto.reading = self.work("usage", move |io, post| {
                    let got = ask.into_iter().map(|(id, email)| UseAnswer {
                        ai: CLAUDE,
                        result: io.usage_of(CLAUDE, &id),
                        id,
                        email,
                    });
                    Self::say(post, AccountsMsg::Usages(got.collect()));
                });
            }
        }
        // A decision waits for the other accounts' readings asked for, and for a switch under way.
        let asking = self.limits.asking.as_ref().is_some_and(|k| k.0 == CLAUDE);
        if self.live_busy || self.auto.reading || asking {
            return Effect::Nothing;
        }
        let mut readings = self.auto.readings.clone();
        for (id, left) in &self.auto.left {
            let r = readings.entry(id.clone()).or_default();
            if left.fable {
                r.fable = Some(LIMIT_PCT);
            } else {
                r.five_hour = Some(LIMIT_PCT);
            }
        }
        let d = crate::auto_switch::decide(&Facts {
            on,
            live: &live,
            live_reading: self.auto.live_reading.as_ref(),
            refused: self.auto.refused,
            order: &order,
            readings: &readings,
            now,
            last_switch: self.auto.last_switch,
        });
        match d {
            Decision::Hold(why) => {
                match why {
                    Wait::Nothing => self.auto.said = None,
                    Wait::Usage => self.auto.note("asks-usage"),
                    Wait::CoolDown => self.auto.note("cool-down"),
                }
                Effect::Nothing
            }
            Decision::Switch(to) => {
                self.auto.note("switches");
                self.auto.last_switch = Some(now);
                self.live_switch(&to, true);
                Effect::Nothing
            }
            // The account still works for every other model: the tab's own words say what is spent.
            Decision::NowhereToGo { fable: true } => {
                self.auto.note("no-room-fable");
                Effect::Nothing
            }
            Decision::NowhereToGo { fable: false } => {
                self.auto.note("no-room");
                if std::mem::replace(&mut self.auto.said_full, true) {
                    Effect::Nothing
                } else {
                    Effect::AllAtLimit
                }
            }
        }
    }

    /// The accounts of `order` the automatic switch may ask now, each claimed: not `live`, not one asked right now for
    /// the popover, and none its floor or back-off holds.
    fn auto_due(&mut self, order: &[String], live: &str) -> Vec<(String, Option<Email>)> {
        let now = (self.pace_clock)();
        let mut out = Vec::new();
        for id in order.iter().filter(|id| *id != live) {
            let key = (CLAUDE.to_string(), id.clone());
            if self.limits.asking.as_ref() == Some(&key) {
                continue;
            }
            let pacer = self.limits.pacers.entry(key).or_default();
            pacer.now_please(now);
            if pacer.due(now, None) {
                pacer.claim(now, None);
                let email = self.store.claude.find(id).and_then(|a| a.email.clone());
                out.push((id.clone(), email));
            }
        }
        out
    }

    /// Both clocks (seconds), for the tests.
    #[cfg(test)]
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> AccountsHub {
        self.pace_clock = Arc::clone(&clock);
        self.clock = clock;
        self
    }

    /// The usage calls' own clock (seconds), for the tests: it never steps back.
    #[cfg(test)]
    pub fn with_pace_clock(mut self, clock: Arc<dyn Fn() -> i64 + Send + Sync>) -> AccountsHub {
        self.pace_clock = clock;
        self
    }

    pub fn set_pick(&mut self, pick: PickImage) {
        self.pick = Some(pick);
    }

    /// Runs `job` on a worker; false when none started (no answer comes then).
    fn work(&self, name: &str, job: impl FnOnce(&dyn AccountsIo, &Post) + Send + 'static) -> bool {
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        let started = std::thread::Builder::new()
            .name(format!("flare-accounts-{name}"))
            .spawn(move || job(&*io, &post));
        if let Err(e) = &started {
            log::warn!("accounts: a worker did not start: {e}");
        }
        started.is_ok()
    }

    fn say(post: &Post, m: AccountsMsg) {
        post(UiMsg::Accounts(m));
    }

    /// At start: the store is read, then each account's email and plan (files only; agy's run waits for the page).
    pub fn start(&self) {
        self.work("load", |io, post| {
            let a = io.load();
            Self::say(post, AccountsMsg::Kept(io.load_usage()));
            Self::say(post, AccountsMsg::Loaded(a.clone(), io.agy_here()));
            let unlisted: Vec<_> = crate::accounts::AIS
                .into_iter()
                .flat_map(|ai| io.folders(ai).into_iter().map(move |id| (ai, id)))
                .filter(|(ai, id)| !Self::knows(&a, ai, id))
                .collect();
            if !unlisted.is_empty() {
                Self::say(post, AccountsMsg::Unlisted(unlisted));
            }
            // The extra accounts in use share the user's setup again before their next session (rule 1539).
            for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
                let id = a.active_id(ai);
                if id != DEFAULT_ID {
                    io.relink(ai, id);
                }
            }
            // What was changed in any Claude account while Flare was closed (rule 1625).
            io.share_settings();
            let mut left_over = Vec::new();
            for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
                for acc in &a.of(ai).map(|x| x.list.clone()).unwrap_or_default() {
                    let read = io.read(ai, &acc.id);
                    if acc.never_signed() && !read.login {
                        left_over.push((ai, acc.id.clone()));
                    }
                    Self::say(
                        post,
                        AccountsMsg::Read {
                            ai,
                            id: acc.id.clone(),
                            read,
                        },
                    );
                }
                if a.of(ai).is_some_and(|x| x.default_removed) {
                    Self::look(io, post, ai, false);
                }
            }
            // Last: each asks a program.
            for (ai, id) in left_over {
                Self::look_never_signed(io, post, ai, id);
            }
        });
    }

    /// Asks whether a listed account with no sign of a login never had one (rule 1617). On a worker.
    fn look_never_signed(io: &dyn AccountsIo, post: &Post, ai: &'static str, id: String) {
        match io.login_there(ai, &id) {
            Login::No => Self::say(post, AccountsMsg::NeverSigned { ai, id }),
            Login::Yes => Self::say(post, AccountsMsg::WasSigned { ai, id }),
            Login::Unsure => {}
        }
    }

    /// Looks whether a removed default account's home is signed in again (rule 1603): its files first, and its status
    /// only when they hold a login, so nothing runs for a home that is signed out. With `page` Codex is asked anyway: its
    /// login may be in the system's keyring, where no file tells. On a worker.
    fn look(io: &dyn AccountsIo, post: &Post, ai: &'static str, page: bool) {
        let read = io.read(ai, DEFAULT_ID);
        let back = (read.login || read.email.is_some() || (page && ai == "codex"))
            && io.check(ai, DEFAULT_ID) == Status::SignedIn;
        Self::say(
            post,
            if back {
                AccountsMsg::DefaultBack { ai, read }
            } else {
                AccountsMsg::DefaultStillOut
            },
        );
    }

    /// The same look when something says the home may be signed in (the page opens, a usage answer came with no account
    /// listed): at most once a minute for an AI.
    pub fn look_for_defaults(&mut self) {
        let now = (self.clock)();
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let due = self
                .looked
                .get(ai)
                .is_none_or(|at| now - at >= LOOK_AGAIN_S);
            if !due || !self.store.of(ai).is_some_and(|x| x.default_removed) {
                continue;
            }
            self.looked.insert(ai, now);
            self.work("look", move |io, post| Self::look(io, post, ai, true));
        }
    }

    /// Account `id` of `ai` is listed, its sign-in has not finished (rule 1617), or its folder already waits to be
    /// deleted (rule 1602).
    fn knows(a: &Accounts, ai: &str, id: &str) -> bool {
        a.of(ai)
            .is_some_and(|x| x.knows(id) || x.leaving.iter().any(|l| l == id))
    }

    /// The door, for the restore's worker (rule 1609).
    pub fn io(&self) -> Io {
        Arc::clone(&self.io)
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
        let env = crate::accounts::tab_env(&self.io.profile(), &picks, &|ai, id| {
            self.store.of(ai).is_some_and(|x| x.find(id).is_some())
        });
        crate::accounts::live_env(env, self.live_mode(), self.relay_env())
    }

    /// No account of `ai` is in use (rule 1601): the last one was removed.
    pub fn no_account(&self, ai: &str) -> bool {
        self.store.of(ai).is_some_and(|a| a.active().is_none())
    }

    /// The account folders the usage sources read (rule 1536): None for a default account.
    pub fn publish_active_dirs(&self) {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let id = self.store.active_id(ai);
            // With the live switch on, Claude's account in use is always the live login at home (rule 1660).
            let dir = if ai == CLAUDE && self.live_mode() {
                None
            } else {
                crate::accounts::account_dir(&self.io.profile(), ai, id)
            };
            crate::accounts::set_active_dir(ai, dir);
        }
    }

    /// The Settings page opened: every account is read again and each status older than [`RECHECK_S`] is checked,
    /// one worker each (rule 1536).
    ///
    /// Before the saved list is read it waits: an answer about the empty list would save that one over it.
    pub fn page_shown(&mut self) {
        if !self.loaded {
            self.page_waits = true;
            return;
        }
        self.page_waits = false;
        self.look_for_defaults();
        let now = (self.clock)();
        // The accounts whose sign-in has not finished are looked at again too (rule 1617): one may have a login by now.
        if self.unfinished_look.is_none_or(|at| now - at >= RECHECK_S) {
            self.unfinished_look = Some(now);
            self.discard_at.clear();
            // Never a listed account's "Sign in again": its old login may still read as signed in, which would end the
            // watch before the new sign-in did.
            let store = &self.store;
            for s in self.sign_ins.values_mut() {
                s.again = store.of(s.ai).is_some_and(|a| a.adding.contains(&s.id));
            }
        }
        let mut list: Vec<(&'static str, String, bool)> = Vec::new();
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
                list.push((ai, acc.id.clone(), acc.never_signed()));
            }
        }
        for (ai, id, left_over) in list {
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
                let out = status == Status::SignedOut;
                Self::say(
                    post,
                    AccountsMsg::Status {
                        ai,
                        id: id.clone(),
                        status,
                    },
                );
                if left_over && out {
                    Self::look_never_signed(io, post, ai, id);
                }
            });
        }
    }

    /// The list is here: the look of a page that was opened before it.
    fn page_look_that_waited(&mut self) {
        if self.page_waits {
            self.page_shown();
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
            if list.list.is_empty() {
                rows.push(AccountRow::none_left(ai));
            }
            for (acc, notice) in list.list.iter().zip(list.notices()) {
                let key = (ai.to_string(), acc.id.clone());
                let (mut status, at) = self
                    .status
                    .get(&key)
                    .cloned()
                    .unwrap_or((Status::Unknown, None));
                let out = acc.is_default() && self.signing_out.contains(ai);
                if out {
                    status = Status::SigningOut;
                }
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
                    notice,
                    failed: match self.sign_out_failed.get(ai) {
                        Some(why) if acc.is_default() && !out => why.clone(),
                        _ => String::new(),
                    },
                    empty: false,
                    week: self.weeks.get(&key).cloned().unwrap_or_default(),
                });
            }
        }
        AccountsInfo {
            rows,
            agy_note: self.agy_here,
            // Switching at the limit runs only with the live switch (rule 1926), which this system lacks so far.
            // Windows keeps the row as it was.
            auto_off: auto_switch_off(cfg!(windows), self.live_mode()),
        }
    }

    fn save(&self) {
        // The list here is not the saved one yet: writing it would drop every account the user added.
        if !self.loaded {
            log::warn!("accounts: a change before the list was read is not saved");
            return;
        }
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
        // With the live switch on, a Claude pick switches the live login first (rule 1660); the store follows once it is done.
        if ai == CLAUDE && self.live_mode() {
            self.pick_live(id);
            return Effect::Nothing;
        }
        if self.store.active_id(ai) == id || !self.store.set_active(ai, id) {
            return Effect::Nothing;
        }
        self.save();
        self.now_in_use(ai);
        Effect::Switched(ai)
    }

    /// `ai`'s account in use changed (a pick, a finished "Add account", a removal): the usage sources follow it, its
    /// conversations are linked again before a tab moves to it (rule 1545), and it is read again (files only): one
    /// signed in since the last read shows its email and plan.
    fn now_in_use(&mut self, ai: &'static str) {
        self.publish_active_dirs();
        let Some(id) = self
            .store
            .of(ai)
            .and_then(|a| a.active())
            .map(|a| a.id.clone())
        else {
            return;
        };
        if id != DEFAULT_ID {
            self.unlinked.insert((ai.to_string(), id.clone()));
        }
        let share = ai == "claude" && self.shares_settings();
        self.work("switch", move |io, post| {
            // A setting changed in the account left behind is there before a tab starts in this one (rule 1625).
            if share {
                io.share_settings();
            }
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
                    again: false,
                    reading: false,
                    last: false,
                    read: None,
                },
            );
        }
    }

    /// An open tab (`tabs`: its id and an account its shell names) in the folder of an account whose sign-in has not
    /// finished is a sign-in tab (rule 1617): one restored after a restart, or one of an entry an older Flare made.
    pub fn watch_unfinished(&mut self, tabs: &[(String, String, String)]) {
        for (tab, ai, id) in tabs {
            if self.unfinished_is(ai, id) && !self.sign_ins.contains_key(tab) {
                self.sign_in_opened(tab, ai, id, 0);
            }
        }
    }

    /// This account's sign-in has not finished (rule 1617).
    fn unfinished_is(&self, ai: &str, id: &str) -> bool {
        self.store
            .of(ai)
            .is_some_and(|a| a.adding.iter().any(|x| x == id))
    }

    /// Looks at the accounts whose sign-in was given up (rule 1617): no tab of it is open or about to open, and no open
    /// tab's shell names its folder (`used`). A worker deletes the folder, links first, when there is no login there for
    /// sure. One it finds a login in is listed; any doubt keeps it, and it is asked again later.
    pub fn drop_unfinished(&mut self, used: &dyn Fn(&str, &str) -> bool) {
        let now = (self.clock)();
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let ids = self.store.of(ai).map(|a| a.adding.clone());
            for id in ids.unwrap_or_default() {
                let key = (ai.to_string(), id.clone());
                let waits = self.opening.contains(&key)
                    || self.discarding.contains(&key)
                    || self.sign_ins.values().any(|s| s.ai == ai && s.id == id)
                    || self.discard_at.get(&key).is_some_and(|at| now < *at);
                if waits || used(ai, &id) {
                    continue;
                }
                self.discarding.insert(key);
                self.work("discard", move |io, post| {
                    let left = match io.discard(ai, &id) {
                        Ok(Login::No) => Left::Gone,
                        Ok(Login::Yes) => Left::Login(io.read(ai, &id)),
                        Ok(Login::Unsure) => Left::Unsure,
                        Err(e) => {
                            log::warn!("accounts: a given-up {ai} account's folder is left: {e}");
                            Left::Failed
                        }
                    };
                    Self::say(post, AccountsMsg::Discarded { ai, id, left });
                });
            }
        }
    }

    /// A sign-in tab is open: [`AccountsHub::sign_in_step`] has something to look at.
    pub fn signing_in(&self) -> bool {
        !self.sign_ins.is_empty()
    }

    /// Looks at the sign-in tabs (rule 1587). `prompts` is the tab's [`sign_in_mark`], None once the tab
    /// is gone. A new prompt or a close reads the account on a worker, one at a time for a tab.
    pub fn sign_in_step(&mut self, prompts: &dyn Fn(&str) -> Option<u64>) {
        let mut go = Vec::new();
        for (tab, s) in &mut self.sign_ins {
            if s.reading || s.last {
                continue;
            }
            match prompts(tab) {
                Some(n) if n <= s.prompts && !s.again => continue,
                Some(n) => s.prompts = n,
                None => s.last = true,
            }
            s.again = false;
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

    /// An account reads as signed in. One being added is listed only now (rule 1617), and it is in use from now on (rule
    /// 1586). So is any account that signed in while none was in use (rule 1601).
    fn added(&mut self, ai: &'static str, id: &str, read: Option<AccountRead>) -> Effect {
        let new = self.list_it(ai, id, read);
        if !(self.adding.remove(&(ai.to_string(), id.to_string())) || new) && !self.no_account(ai) {
            return Effect::Redraw;
        }
        match self.switch(ai, id) {
            Effect::Switched(ai) => Effect::Added(ai),
            // Picked by hand before its sign-in ended: its tabs wait for this read already.
            _ => Effect::Redraw,
        }
    }

    /// A login was seen in this account: it is listed when it was being added (true then), and what was read is kept.
    fn list_it(&mut self, ai: &str, id: &str, read: Option<AccountRead>) -> bool {
        let new = self.store.finish(ai, id);
        let told = read.is_some_and(|r| self.store.set_read(ai, id, r.email, r.plan));
        if self.store.saw_login(ai, id) || told || new {
            self.save();
        }
        new
    }

    /// Open tabs may be moved to this account now (the tests read it; the window asks for the reason).
    #[cfg(test)]
    pub fn signed_in(&self, ai: &str, id: &str) -> bool {
        self.move_block(ai, id).is_none()
    }

    /// Why no tab may move to this account now (rules 1544 and 1584); None when one may: the default account always while
    /// it is listed, and with no account in use (rule 1601: a moved tab is then as a new one, whose Claude asks for its
    /// own login); an extra one when its last check said "Signed in", or, with no check yet, when its last read found its login file.
    /// "Signed out" and "Login expired" never: a session moved to an account with no login would stop at its sign-in.
    pub fn move_block(&self, ai: &str, id: &str) -> Option<Why> {
        if id == DEFAULT_ID {
            let may = self
                .store
                .of(ai)
                .is_some_and(|a| a.find(DEFAULT_ID).is_some() || a.active().is_none());
            return (!may).then_some(Why::NotSignedIn);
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

    /// Claude has an extra account, so a setting changed in one is to reach the others (rule 1625).
    fn shares_settings(&self) -> bool {
        let a = &self.store.claude;
        self.loaded
            && (a.list.iter().any(|x| x.id != DEFAULT_ID)
                || !a.adding.is_empty()
                || !a.leaving.is_empty())
    }

    /// A Claude ended or a tab closed: a setting changed there reaches the other accounts now (rule 1625). On a worker.
    pub fn share_settings(&self) {
        if self.shares_settings() {
            self.work("settings", |io, _| io.share_settings());
        }
    }

    /// Links the shared setup of these extra accounts again, on a worker (rule 1539): a tab starts under them. A tab
    /// under the default account only has the settings shared first (rule 1625).
    pub fn relink_all(&self, picks: &[(String, String)]) {
        let picks: Vec<(&'static str, String)> = picks
            .iter()
            .filter(|(_, id)| id != DEFAULT_ID)
            // Never the folder of an account that is gone: one made again there would get the user's links (rule 1609).
            .filter(|(ai, id)| !self.loaded || Self::knows(&self.store, ai, id))
            .filter_map(|(ai, id)| Some((ai_static(ai)?, id.clone())))
            .collect();
        if picks.is_empty() {
            return self.share_settings();
        }
        let share = self.shares_settings();
        self.work("relink", move |io, _| {
            if share {
                io.share_settings();
            }
            for (ai, id) in &picks {
                io.relink(ai, id);
            }
        });
    }

    /// "Add account" (rule 1537): a folder of its own for a new account of `ai`; its sign-in tab opens once the folder is
    /// made, and it is an account only once its sign-in finished (rule 1617). One whose sign-in has not finished is used
    /// again, so there are never two. agy keeps one login (rule 1533): nothing.
    pub fn add(&mut self, ai: &str) -> Effect {
        let Some(ai) = ai_static(ai).filter(|a| multi(a)) else {
            return Effect::Nothing;
        };
        if let Some(id) = self.unfinished(ai) {
            self.make(ai, id);
            return Effect::Redraw;
        }
        let id = loop {
            let id = crate::accounts::new_id();
            if !Self::knows(&self.store, ai, &id) {
                break id;
            }
        };
        if !self.store.begin(ai, &id) {
            return Effect::Nothing;
        }
        self.save();
        self.make(ai, id);
        Effect::Redraw
    }

    /// The folder of an account to add, then its sign-in tab (by [`AccountsMsg::Made`]).
    fn make(&mut self, ai: &'static str, id: String) {
        let key = (ai.to_string(), id.clone());
        self.adding.insert(key.clone());
        self.opening.insert(key);
        self.work("make", move |io, post| {
            let ok = match io.make(ai, &id) {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("accounts: a {ai} account's folder was not made: {e}");
                    false
                }
            };
            Self::say(post, AccountsMsg::Made { ai, id, ok });
        });
    }

    /// This account's login is known not to work: its last check said so, or, with no check, its last read found no
    /// login file.
    pub fn login_out(&self, ai: &str, id: &str) -> bool {
        let key = (ai.to_string(), id.to_string());
        match self.status.get(&key).map(|(s, _)| s) {
            Some(Status::SignedIn) => false,
            Some(Status::SignedOut | Status::Expired) => true,
            _ => self.logins.get(&key).is_some_and(|l| !l),
        }
    }

    /// This open tab is an account's sign-in tab: every link in it is part of the sign-in.
    pub fn is_sign_in_tab(&self, tab: &str) -> bool {
        self.sign_ins.contains_key(tab)
    }

    /// The open sign-in tabs of this account.
    pub fn sign_in_tabs_of(&self, ai: &str, id: &str) -> Vec<String> {
        self.sign_ins
            .iter()
            .filter(|(_, s)| s.ai == ai && s.id == id && !s.last)
            .map(|(tab, _)| tab.clone())
            .collect()
    }

    /// "/login" was typed in Claude tab `tab`, whose shell runs under `id` (rule 1604). It never overwrites an account:
    /// one that is signed out or expired gets its own "Sign in again"; with a login that works (or an account that is
    /// not listed any more) the person wants another one, so it is "Add account". `refused`: the tab's last turn failed
    /// on its login, which says expired at once (`claude auth status` still says signed in then). The check runs on a
    /// worker; typed again meanwhile, nothing more starts.
    pub fn login_typed(&mut self, tab: &str, id: &str, refused: bool) -> Effect {
        if self.login_asks.contains(tab) {
            return Effect::Nothing;
        }
        if self.store.claude.find(id).is_none() {
            return self.add(CLAUDE);
        }
        if refused {
            self.forget_status(CLAUDE, id);
            return Effect::SignIn(CLAUDE, id.to_string());
        }
        self.login_asks.insert(tab.to_string());
        let (tab, id) = (tab.to_string(), id.to_string());
        self.work("login", move |io, post| {
            let ai = CLAUDE;
            let read = io.read(ai, &id);
            let status = io.check(ai, &id);
            Self::say(
                post,
                AccountsMsg::LoginChecked {
                    tab,
                    id,
                    read,
                    status,
                },
            );
        });
        Effect::Nothing
    }

    /// The account of `ai` whose sign-in has not finished (rule 1617), the one with an open sign-in tab first, and none
    /// being deleted now. Never a listed one: it may have a login no file shows, and a sign-in would replace it.
    fn unfinished(&self, ai: &str) -> Option<String> {
        let a = self.store.of(ai)?;
        a.adding
            .iter()
            .filter(|id| !self.discarding.contains(&(ai.to_string(), (*id).clone())))
            .max_by_key(|id| !self.sign_in_tabs_of(ai, id).is_empty())
            .cloned()
    }

    /// A read or a check of this run found this account's login.
    fn login_seen(&self, ai: &str, id: &str) -> bool {
        let key = (ai.to_string(), id.to_string());
        self.logins.get(&key).copied().unwrap_or(false)
            || self.status.get(&key).map(|(s, _)| s) == Some(&Status::SignedIn)
    }

    /// The ⋯ menu's Remove: the question opens in the row.
    pub fn ask_remove(&mut self, ai: &str, id: &str) {
        if multi(ai) {
            if id == DEFAULT_ID
                && let Some(ai) = ai_static(ai)
            {
                self.sign_out_failed.remove(ai);
            }
            self.confirm = Some((ai.to_string(), id.to_string()));
        }
    }

    pub fn cancel_remove(&mut self) {
        self.confirm = None;
    }

    /// The question's Remove. An extra account leaves the list at once (rule 1538). The default one is signed out first,
    /// on a worker, with the AI's own command (rule 1600): it leaves the list only once that worked.
    pub fn remove(&mut self, ai: &str, id: &str) -> Effect {
        self.confirm = None;
        let Some(ai) = ai_static(ai) else {
            return Effect::Nothing;
        };
        if id != DEFAULT_ID {
            return self.take_out(ai, id);
        }
        if !multi(ai) || self.store.of(ai).is_none_or(|a| a.find(id).is_none()) {
            return Effect::Nothing;
        }
        if self.signing_out.insert(ai) {
            self.sign_out_failed.remove(ai);
            self.work("sign-out", move |io, post| {
                let result = io.sign_out_default(ai);
                Self::say(post, AccountsMsg::SignedOut { ai, result });
            });
        }
        Effect::Redraw
    }

    /// An account leaves the list: the one in use falls back to the default, else to the next (rule 1601). An extra
    /// one's folder is deleted once no tab runs under it ([`AccountsHub::drop_left`]).
    fn take_out(&mut self, ai: &'static str, id: &str) -> Effect {
        let was_active = self.store.active_id(ai) == id;
        // The removed account's email still names its live login (rule 1660).
        let emails = self.claude_emails();
        if !self.store.remove(ai, id) {
            return Effect::Nothing;
        }
        // A removed account is never a move's target again (rule 1545), and no late answer is about it.
        let key = (ai.to_string(), id.to_string());
        self.status.remove(&key);
        self.logins.remove(&key);
        self.unlinked.remove(&key);
        self.adding.remove(&key);
        self.checking.remove(&key);
        self.sign_ins.retain(|_, s| !(s.ai == ai && s.id == id));
        self.save();
        let rm = id.to_string();
        self.work("avatar", move |io, _| io.drop_avatar(ai, &rm));
        if was_active {
            self.now_in_use(ai);
            // With the live switch on, the account in use now is made live (rule 1660; its login is parked in the removed
            // one's folder, which goes once no tab names it).
            if ai == CLAUDE && self.live_mode() && self.store.claude.active().is_some() {
                let to = self.store.active_id(ai).to_string();
                if self.live_busy {
                    // Never two switches at once: this one runs right after the one under way.
                    self.live_next = Some(NextLive {
                        to,
                        undo: false,
                        quiet: true,
                        emails: Some(emails),
                    });
                } else {
                    self.live_switch_with(&to, false, false, true, emails);
                }
            }
        }
        Effect::Removed(ai, was_active)
    }

    /// This Claude account was removed and its folder is deleted (rule 1602): a Claude started in a shell that still
    /// names the folder keeps its conversations there, in no store another account reads.
    pub fn claude_gone(&self, id: &str) -> bool {
        let a = &self.store.claude;
        self.loaded && id != DEFAULT_ID && !a.knows(id) && !a.leaving.iter().any(|x| x == id)
    }

    /// A removed account's folder is still there (rule 1602), or may be there again (rule 1609), or a sign-in has not
    /// finished (rule 1617).
    pub fn leaving(&self) -> bool {
        !self.ghosts.is_empty()
            || crate::accounts::AIS
                .into_iter()
                .filter_map(|ai| self.store.of(ai))
                .any(|a| !a.leaving.is_empty() || !a.adding.is_empty())
    }

    /// Deletes the folders of removed accounts (rule 1602), links first, on a worker. `used` says whether an open tab
    /// still runs the account: its folder holds the link to the conversations, so it stays until the tab has moved or
    /// closed. A folder that could not be deleted is tried again a minute later, and after a restart.
    pub fn drop_left(&mut self, used: &dyn Fn(&str, &str) -> bool) {
        let now = (self.clock)();
        for ai in crate::accounts::AIS {
            let ids = self
                .store
                .of(ai)
                .map(|a| a.leaving.clone())
                .unwrap_or_default();
            // Never the user's own folder (it has no path there either, `account_dir`).
            // A live switch may still park a login in a removed Claude account's folder: it goes after.
            if ai == CLAUDE && self.live_busy {
                continue;
            }
            for id in ids.into_iter().filter(|id| id != DEFAULT_ID) {
                let key = (ai.to_string(), id.clone());
                let due = self
                    .dropping
                    .get(&key)
                    .is_none_or(|at| now - at >= DROP_AGAIN_S);
                if !due || used(ai, &id) {
                    continue;
                }
                self.dropping.insert(key, now);
                self.work("remove", move |io, post| {
                    let ok = match io.remove(ai, &id) {
                        Ok(()) => true,
                        Err(e) => {
                            log::warn!("accounts: a removed {ai} account's folder is left: {e}");
                            false
                        }
                    };
                    Self::say(post, AccountsMsg::Dropped { ai, id, ok });
                });
            }
        }
    }

    /// Deletes the folders made again for removed accounts (rule 1609), on a worker, once no open tab names them. The
    /// worker keeps one that holds a login or conversations.
    pub fn drop_ghosts(&mut self, used: &dyn Fn(&str, &str) -> bool) {
        let now = (self.clock)();
        let store = &self.store;
        // Asked again here: an account added since the look at start is listed by now.
        self.ghosts
            .retain(|(ai, id), _| !Self::knows(store, ai, id));
        let due: Vec<(&'static str, String)> = self
            .ghosts
            .iter()
            .filter(|((ai, id), at)| **at <= now && !used(ai, id))
            .map(|(k, _)| k.clone())
            .collect();
        for (ai, id) in due {
            self.ghosts.remove(&(ai, id.clone()));
            self.work("ghost", move |io, post| match io.remove_ghost(ai, &id) {
                Ok(true) => {}
                Ok(false) => log::info!(
                    "accounts: the folder of a removed {ai} account stays: it holds a login or conversations"
                ),
                Err(e) => {
                    log::warn!("accounts: a removed {ai} account's folder is left: {e}");
                    Self::say(post, AccountsMsg::GhostLeft { ai, id });
                }
            });
        }
    }

    /// "Keep this login" (rule 1606): the login that took the account's place is the right one.
    pub fn keep_login(&mut self, ai: &str, id: &str) -> Effect {
        if !self.store.keep_login(ai, id) {
            return Effect::Nothing;
        }
        self.save();
        Effect::Redraw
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
            AccountsMsg::LiveDone {
                from,
                to,
                auto,
                undo,
                quiet,
                result,
            } => {
                self.live_busy = false;
                let effect = match result {
                    Ok(done) => {
                        let changed = self.store.active_id(CLAUDE) != to;
                        if changed && self.store.set_active(CLAUDE, &to) {
                            self.save();
                        }
                        let moved = done == Done::Switched;
                        if changed || moved {
                            self.now_in_use(CLAUDE);
                        }
                        // Not moved: another Flare here made that account live first. What was read and refused is
                        // the old account's then too.
                        if moved || changed {
                            let spent = (self.auto.live_reading.take()).is_some_and(|r| r.spent());
                            let refused = self.auto.refused.take();
                            let stands = self.auto.stands.take();
                            self.auto.fable_later = false;
                            let refused = if auto { refused } else { stands };
                            if from != to && (auto || refused.is_some()) {
                                let fable = !spent && refused.is_some_and(|x| x.only_fable());
                                let now = (self.clock)();
                                let reset = self.spent_until(&from, fable, now);
                                // By hand it can be long after the call that was refused.
                                let at = stands.filter(|_| !auto).map_or(now, |x| x.at.min(now));
                                let left = LeftSpent { at, reset, fable };
                                self.auto.left.insert(from.clone(), left);
                            }
                            self.auto.said = None;
                            self.auto.moved_at = Some((self.clock)());
                            self.watch_after_switch();
                        }
                        if !auto && !quiet {
                            self.auto.said_full = false;
                        }
                        Effect::LiveSwitched {
                            from,
                            to,
                            auto,
                            undo,
                            quiet,
                            moved,
                        }
                    }
                    Err(Fail::NoLiveLogin) => {
                        // No live login to change, and none may be made (rule 1938): the live switch steps aside and
                        // the account moves the old way, so new tabs are signed in through its own folder.
                        log::warn!(
                            "accounts: no live Claude login to switch; tabs move by their account's folder"
                        );
                        self.live_lost = true;
                        self.auto.live_reading = None;
                        if auto {
                            self.auto.note("no-live-login");
                        }
                        if !auto && self.store.active_id(CLAUDE) != to {
                            self.switch(CLAUDE, &to)
                        } else {
                            self.now_in_use(CLAUDE);
                            Effect::Switched(CLAUDE)
                        }
                    }
                    Err(f) => {
                        log::warn!("accounts: a live switch did not happen: {f:?}");
                        if auto {
                            self.auto.note("failed");
                        }
                        if quiet {
                            Effect::Redraw
                        } else {
                            Effect::LiveFailed { still_on: from }
                        }
                    }
                };
                match self.live_next.take() {
                    Some(NextLive {
                        to,
                        undo,
                        quiet,
                        emails: Some(emails),
                    }) if self.store.claude.find(&to).is_some() => {
                        self.live_switch_with(&to, false, undo, quiet, emails);
                    }
                    Some(next) => {
                        self.live_switch_by(&next.to, false, next.undo);
                    }
                    None => {}
                }
                effect
            }
            AccountsMsg::LiveWatched(w) => {
                self.watching = false;
                match w {
                    Watched::Restored(id) => {
                        log::info!(
                            "accounts: a refreshed login of another account was parked (rule 1665)"
                        );
                        self.logins.insert((CLAUDE.to_string(), id), true);
                        self.auto.moved_at = Some((self.clock)());
                        self.watch_after_switch();
                        Effect::LiveRestored
                    }
                    Watched::Elsewhere => Effect::LiveElsewhere,
                    _ => Effect::Nothing,
                }
            }
            AccountsMsg::Usages(got) => {
                self.auto.reading = false;
                let mut in_use = false;
                for a in got {
                    in_use |= self.source_asks(&a);
                    self.limits_answer(a);
                }
                if in_use {
                    Effect::LimitsInUse(CLAUDE)
                } else {
                    Effect::Limits
                }
            }
            AccountsMsg::Limits(a) => {
                self.limits.asking = None;
                let (ai, in_use) = (a.ai, self.source_asks(&a));
                self.limits_answer(a);
                if in_use {
                    Effect::LimitsInUse(ai)
                } else {
                    Effect::Limits
                }
            }
            AccountsMsg::Kept(all) => {
                self.limits.restored = true;
                for s in all {
                    let k = Kept {
                        used: s.used,
                        at: s.at,
                        email: s.email,
                    };
                    self.limits.kept.entry((s.ai, s.id)).or_insert(k);
                }
                // The restore's worker may have read the store first.
                if self.loaded {
                    Effect::LastUse
                } else {
                    Effect::Nothing
                }
            }
            AccountsMsg::Loaded(a, agy) => {
                self.agy_here = agy;
                // The restore's worker read it first, and it may have changed since.
                if self.loaded {
                    return Effect::Redraw;
                }
                self.store = a;
                self.loaded = true;
                self.limits_loaded();
                self.publish_active_dirs();
                self.live_sync();
                self.page_look_that_waited();
                Effect::Loaded
            }
            AccountsMsg::Stored(a, gone) => {
                let first = !self.loaded;
                if first {
                    self.store = a;
                    self.loaded = true;
                    self.limits_loaded();
                    self.publish_active_dirs();
                    self.page_look_that_waited();
                }
                // A saved tab that names an account not listed any more proves a removal, also one by a Flare that did
                // not write it down: conversations cross accounts from then on (rule 1602).
                let mut changed = None;
                for (ai, id) in &gone {
                    if !Self::knows(&self.store, ai, id) && self.store.note_removal(ai) {
                        changed = ai_static(ai);
                    }
                }
                if changed.is_some() {
                    self.save();
                }
                match changed {
                    _ if first => Effect::Loaded,
                    // The list was read before: the window hears of the removal now, so the tabs about to come back may
                    // resume across accounts.
                    Some(ai) => Effect::Removed(ai, false),
                    None => Effect::Redraw,
                }
            }
            AccountsMsg::Unlisted(found) => {
                let now = (self.clock)();
                self.ghosts.extend(found.into_iter().map(|k| (k, now)));
                Effect::Redraw
            }
            AccountsMsg::GhostLeft { ai, id } => {
                self.ghosts.insert((ai, id), (self.clock)() + DROP_AGAIN_S);
                Effect::Nothing
            }
            AccountsMsg::Read { ai, id, read } => {
                let login = read.login;
                self.logins.insert((ai.to_string(), id.clone()), login);
                let told = self.store.set_read(ai, &id, read.email, read.plan);
                if (login && self.store.saw_login(ai, &id)) || told {
                    self.save();
                }
                Effect::Redraw
            }
            AccountsMsg::SignInRead { tab, ai, id, read } => {
                let key = (ai.to_string(), id.clone());
                // The account was removed while the worker read.
                let Some(s) = self.sign_ins.get_mut(&tab) else {
                    return Effect::Nothing;
                };
                // What an earlier check said, or one still under way will say, is about the time before this sign-in.
                self.status.remove(&key);
                self.checking.remove(&key);
                self.logins.insert(key, read.login);
                if read.login {
                    return self.added(ai, &id, Some(read));
                }
                s.read = Some(read.clone());
                if self.store.set_read(ai, &id, read.email, read.plan) {
                    self.save();
                }
                Effect::Redraw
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
                let read = s.read.take();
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
                    return self.added(ai, &id, read);
                }
                // The tab closed with no login: the sign-in was given up, nothing switches (rule 1586), and its folder
                // goes next (rule 1617).
                if last && !self.sign_ins.values().any(|s| s.ai == ai && s.id == id) {
                    self.adding.remove(&key);
                }
                Effect::Redraw
            }
            AccountsMsg::Status { ai, id, status } => {
                let key = (ai.to_string(), id.clone());
                // A sign-in ended while this check ran (rule 1587): its answer is older than that sign-in's own.
                if !self.checking.remove(&key) {
                    return Effect::Nothing;
                }
                let at = (status != Status::Unknown).then(|| (self.clock)());
                let signed = status == Status::SignedIn;
                self.status.insert(key, (status, at));
                // With no account in use, one that is signed in is taken (rule 1601).
                if signed && self.no_account(ai) {
                    return self.added(ai, &id, None);
                }
                if signed && self.store.saw_login(ai, &id) {
                    self.save();
                }
                Effect::Redraw
            }
            AccountsMsg::NeverSigned { ai, id } => {
                let in_use = self.store.active_id(ai) == id;
                // Something may have said otherwise since the worker looked.
                if self.login_seen(ai, &id) || !self.store.unlist(ai, &id) {
                    return Effect::Nothing;
                }
                let key = (ai.to_string(), id);
                self.status.remove(&key);
                self.checking.remove(&key);
                self.confirm.take_if(|c| *c == key);
                self.save();
                if in_use {
                    self.now_in_use(ai);
                    return Effect::Removed(ai, true);
                }
                Effect::Listed(ai)
            }
            AccountsMsg::WasSigned { ai, id } => {
                if self.store.saw_login(ai, &id) {
                    self.save();
                }
                Effect::Nothing
            }
            AccountsMsg::Discarded { ai, id, left } => {
                let key = (ai.to_string(), id.clone());
                let now = (self.clock)();
                self.discarding.remove(&key);
                match left {
                    Left::Gone => {
                        self.logins.remove(&key);
                        self.status.remove(&key);
                        self.discard_at.remove(&key);
                        // A program on its way out may make the folder again (rule 1609).
                        self.ghosts.insert((ai, id.clone()), now + DROP_AGAIN_S);
                        if self.store.forget(ai, &id) {
                            self.save();
                        }
                        Effect::Nothing
                    }
                    Left::Login(read) => {
                        self.logins.insert(key, read.login);
                        if self.no_account(ai) {
                            return self.added(ai, &id, Some(read));
                        }
                        self.list_it(ai, &id, Some(read));
                        Effect::Listed(ai)
                    }
                    Left::Unsure => {
                        self.discard_at.insert(key, now + UNSURE_AGAIN_S);
                        Effect::Nothing
                    }
                    Left::Failed => {
                        self.discard_at.insert(key, now + DROP_AGAIN_S);
                        Effect::Nothing
                    }
                }
            }
            AccountsMsg::Made { ai, id, ok } => {
                self.opening.remove(&(ai.to_string(), id.clone()));
                if ok {
                    Effect::SignIn(ai, id)
                } else {
                    self.adding.remove(&(ai.to_string(), id));
                    Effect::Redraw
                }
            }
            AccountsMsg::Dropped { ai, id, ok } => {
                if ok {
                    self.dropping.remove(&(ai.to_string(), id.clone()));
                    self.ghosts
                        .insert((ai, id.clone()), (self.clock)() + DROP_AGAIN_S);
                    if self.store.left(ai, &id) {
                        self.save();
                    }
                }
                Effect::Nothing
            }
            AccountsMsg::SignedOut { ai, result } => {
                self.signing_out.remove(ai);
                match result {
                    Ok(()) => {
                        // The next look at this home is a new one: nothing read before the sign-out counts.
                        self.looked.remove(ai);
                        self.take_out(ai, DEFAULT_ID)
                    }
                    Err(why) => {
                        self.sign_out_failed.insert(ai, why);
                        Effect::Redraw
                    }
                }
            }
            AccountsMsg::DefaultBack { ai, read } => {
                if !self.store.restore_default(ai) {
                    return Effect::Nothing;
                }
                let key = (ai.to_string(), DEFAULT_ID.to_string());
                self.logins.insert(key.clone(), read.login);
                self.status
                    .insert(key, (Status::SignedIn, Some((self.clock)())));
                self.store.set_read(ai, DEFAULT_ID, read.email, read.plan);
                self.save();
                Effect::Redraw
            }
            AccountsMsg::DefaultStillOut => Effect::Nothing,
            AccountsMsg::LoginChecked {
                tab,
                id,
                read,
                status,
            } => {
                self.login_asks.remove(&tab);
                let works = match status {
                    Status::SignedIn => true,
                    Status::SignedOut | Status::Expired => false,
                    _ => read.login,
                };
                if works || self.store.claude.find(&id).is_none() {
                    return self.add(CLAUDE);
                }
                Effect::SignIn(CLAUDE, id)
            }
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
    use crate::usage_feed::{NamedLimit, Report, Window};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI64, Ordering};

    /// Rule 1926: off Windows the auto-switch row is greyed while the live switch is off; Windows keeps it.
    #[test]
    fn the_auto_switch_row_is_greyed_only_off_windows_without_live() {
        assert!(auto_switch_off(false, false));
        assert!(!auto_switch_off(false, true));
        assert!(!auto_switch_off(true, false));
        assert!(!auto_switch_off(true, true));
    }

    type Seen = Arc<Mutex<Vec<UiMsg>>>;

    fn hub() -> (AccountsHub, Arc<FakeIo>, Seen) {
        let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let post: Post = Arc::new(move |m| s.lock().unwrap().push(m));
        let h = AccountsHub::new(io.clone(), post).with_clock(Arc::new(|| 1_000_000));
        (h, io, seen)
    }

    /// The page opened before the saved list was read: nothing is asked or saved until it is here, or the default list
    /// goes over the user's accounts. Then the page's look runs.
    #[test]
    fn a_page_opened_before_the_list_is_read_never_saves_over_it() {
        let (mut h, io, seen) = hub();
        let before = io.load();
        assert!(before.claude.list.len() > 1, "accounts to lose");
        h.page_shown();
        // An answer that comes too early is not saved either.
        h.on_msg(AccountsMsg::Read {
            ai: CLAUDE,
            id: DEFAULT_ID.into(),
            read: AccountRead {
                email: flare_settings::accounts::Email::new("name@example.com"),
                plan: Some("Pro".into()),
                login: true,
            },
        });
        std::thread::sleep(std::time::Duration::from_millis(100)); // sync-ok: test code only
        assert_eq!(io.load(), before, "the saved list is as it was");
        assert!(seen.lock().unwrap().is_empty(), "no worker answered");
        h.start();
        settle(&mut h, &seen);
        let ids =
            |a: &Accounts| -> Vec<String> { a.claude.list.iter().map(|x| x.id.clone()).collect() };
        assert_eq!(ids(h.store()), ids(&before));
        assert_eq!(ids(&io.load()), ids(&before));
        assert!(
            io.calls().iter().any(|c| c.starts_with("check claude")),
            "the page's look ran after it"
        );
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
                // A worker that a busy machine holds back still has its answer to give: each one has a clone of `post`.
                let waits = h.live_busy || h.watching || Arc::strong_count(&h.post) > 1;
                if std::time::Instant::now() > end || (!out.is_empty() && !waits) {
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
        io.store.lock().unwrap().add("codex", "00c0ffee");
        io.set_read("codex", "00c0ffee", "two@example.com", "Plus");
        h.start();
        let fx = settle(&mut h, &seen);
        assert!(fx.contains(&Effect::Loaded));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Switched(_))));
        let new = "00c0ffee".to_string();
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
        let new = signs_in(&fx, "codex");
        assert_eq!(h.store().codex.adding, [new.as_str()]);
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
        let new = add_open(&mut h, &seen, "codex", "t");
        io.set_no_login("codex", &new);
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

    /// Rules 1586 and 1617: a sign-in tab closed with no login switches nothing, and the account goes with its folder;
    /// one closed right after its login still counts. While the check fails nothing is deleted, and it is asked again.
    #[test]
    fn an_abandoned_sign_in_leaves_nothing() {
        let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
        let (h, io, seen) = hub();
        let clock = Arc::clone(&now);
        let mut h = h.with_clock(Arc::new(move || {
            clock.load(std::sync::atomic::Ordering::SeqCst)
        }));
        h.start();
        settle(&mut h, &seen);
        let looks = |io: &FakeIo, id: &str| -> Vec<String> {
            let c = io.calls().into_iter();
            c.filter_map(|c| {
                c.strip_prefix(&format!("discard codex {id} "))
                    .map(str::to_string)
            })
            .collect()
        };
        let new = add_open(&mut h, &seen, "codex", "t");
        io.set_status("codex", &new, Status::Unknown);
        h.drop_unfinished(&|_, _| false);
        h.sign_in_step(&|_| Some(1));
        settle(&mut h, &seen);
        h.drop_unfinished(&|_, _| false);
        settle(&mut h, &seen);
        assert!(looks(&io, &new).is_empty(), "Ctrl+C: its tab is still open");
        h.sign_in_step(&|_| None);
        settle(&mut h, &seen);
        assert!(!h.signing_in());
        h.drop_unfinished(&|ai, id| ai == "codex" && id == new);
        settle(&mut h, &seen);
        assert!(looks(&io, &new).is_empty(), "a shell names its folder");
        h.drop_unfinished(&|_, _| false);
        settle(&mut h, &seen);
        h.drop_unfinished(&|_, _| false);
        assert_eq!(looks(&io, &new), ["Unsure"], "the check failed: kept");
        assert!(h.store().codex.knows(&new));
        assert!(row(&h, "codex", &new).is_none());
        now.fetch_add(UNSURE_AGAIN_S, std::sync::atomic::Ordering::SeqCst);
        io.set_status("codex", &new, Status::SignedOut);
        h.drop_unfinished(&|_, _| false);
        settle(&mut h, &seen);
        assert_eq!(looks(&io, &new), ["Unsure", "No"]);
        assert!(!h.store().codex.knows(&new));
        let saved = io.store.lock().unwrap().codex.clone();
        assert!(saved.adding.is_empty() && saved.leaving.is_empty() && !saved.crossed);
        assert_eq!(h.store().codex.active, DEFAULT_ID);
        // A login found only then (Codex's keyring): it is listed, and nothing switches.
        let late = add_open(&mut h, &seen, "codex", "u");
        assert_ne!(late, new);
        h.sign_in_step(&|_| None);
        settle(&mut h, &seen);
        io.set_status("codex", &late, Status::SignedIn);
        h.drop_unfinished(&|_, _| false);
        let fx = settle(&mut h, &seen);
        assert!(fx.contains(&Effect::Listed("codex")), "{fx:?}");
        assert!(row(&h, "codex", &late).is_some_and(|r| !r.in_use));
        // Added, signed in, and the tab closed before its prompt showed.
        let third = add_open(&mut h, &seen, "codex", "v");
        io.set_read("codex", &third, "third@example.com", "Pro");
        h.sign_in_step(&|_| None);
        settle(&mut h, &seen);
        assert_eq!(h.store().codex.active, third);
        h.switch("codex", DEFAULT_ID);
        crate::accounts::set_active_dir("codex", None);
    }

    /// Rule 1617: added again while the last read of the closed tab, or the delete, is under way: the account whose
    /// tab is about to open is never deleted, and one that is being deleted is never used again.
    #[test]
    fn add_again_never_meets_the_delete() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        let first = add_open(&mut h, &seen, "claude", "t");
        h.sign_in_step(&|_| None);
        h.add("claude");
        h.drop_unfinished(&|_, _| false);
        assert_eq!(signs_in(&settle(&mut h, &seen), "claude"), first);
        assert!(!io.calls().iter().any(|c| c.starts_with("discard")));
        h.drop_unfinished(&|_, _| false);
        h.add("claude");
        assert_ne!(signs_in(&settle(&mut h, &seen), "claude"), first);
        assert_eq!(h.store().claude.adding.len(), 1, "the first one is gone");
    }

    /// Rule 1538: Remove asks first, and the one in use falls back to the default.
    #[test]
    fn remove_asks_then_removes_the_account() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.ask_remove("agy", DEFAULT_ID);
        assert!(h.info().rows.iter().all(|r| !r.confirm), "agy has none");
        assert_eq!(h.remove("agy", DEFAULT_ID), Effect::Nothing);
        h.ask_remove("claude", "3fa9c2d1");
        assert!(h.info().rows[1].confirm);
        h.cancel_remove();
        assert!(!h.info().rows[1].confirm);
        h.switch("claude", "3fa9c2d1");
        assert_eq!(
            h.remove("claude", "3fa9c2d1"),
            Effect::Removed("claude", true)
        );
        settle(&mut h, &seen);
        assert_eq!(h.store().active_id("claude"), DEFAULT_ID);
        assert!(!io.calls().iter().any(|c| c.starts_with("sign-out")));
        crate::accounts::set_active_dir("claude", None);
    }

    fn row(h: &AccountsHub, ai: &str, id: &str) -> Option<AccountRow> {
        h.info().rows.into_iter().find(|r| r.ai == ai && r.id == id)
    }

    /// Rules 1600, 1601 and 1603: the default account in use is signed out with the AI's own command and only then
    /// leaves the list; the next account is in use; Flare deletes nothing of the home; a restart does not bring the row
    /// back, and a login made there later does.
    #[test]
    fn the_default_account_signs_out_leaves_and_comes_back_signed_in() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.ask_remove("claude", DEFAULT_ID);
        assert!(h.info().rows[0].confirm);
        assert_eq!(h.remove("claude", DEFAULT_ID), Effect::Redraw);
        assert_eq!(h.remove("claude", DEFAULT_ID), Effect::Redraw, "twice");
        let r = row(&h, "claude", DEFAULT_ID).expect("there until it is out");
        assert_eq!(r.status, Status::SigningOut);
        let seen_effects = settle(&mut h, &seen);
        assert!(seen_effects.contains(&Effect::Removed("claude", true)));
        assert!(row(&h, "claude", DEFAULT_ID).is_none());
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        let calls = io.calls();
        let outs = calls.iter().filter(|c| *c == "sign-out claude").count();
        assert_eq!(outs, 1);
        assert!(!calls.contains(&"remove claude default".to_string()));

        // A restart: still gone.
        let again = |io: &Arc<FakeIo>| {
            let seen: Seen = Arc::new(Mutex::new(Vec::new()));
            let s = Arc::clone(&seen);
            let post: Post = Arc::new(move |m| s.lock().unwrap().push(m));
            let mut h = AccountsHub::new(io.clone(), post).with_clock(Arc::new(|| 1_000_000));
            h.start();
            settle(&mut h, &seen);
            (h, seen)
        };
        let (h2, _) = again(&io);
        assert!(row(&h2, "claude", DEFAULT_ID).is_none());
        // A login file that no longer works is no login (rule 1603).
        io.set_read("claude", DEFAULT_ID, "name@example.com", "Ultra");
        let (mut h3, seen3) = again(&io);
        assert!(row(&h3, "claude", DEFAULT_ID).is_none());
        // Signed in again outside Flare: the open page finds it, and the account in use stays.
        io.set_status("claude", DEFAULT_ID, Status::SignedIn);
        h3.page_shown();
        settle(&mut h3, &seen3);
        assert!(row(&h3, "claude", DEFAULT_ID).is_some());
        assert_eq!(h3.store().active_id("claude"), "3fa9c2d1");
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1603: a removed Codex account whose login is in the system's keyring (no file tells) is found when the page
    /// opens; the start asks no program for it.
    #[test]
    fn a_login_no_file_shows_is_found_when_the_page_opens() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.remove("codex", DEFAULT_ID);
        settle(&mut h, &seen);
        assert!(h.no_account("codex"));
        io.set_status("codex", DEFAULT_ID, Status::SignedIn);
        io.calls.lock().unwrap().clear();
        h.start();
        settle(&mut h, &seen);
        assert!(!io.calls().contains(&"check codex default".to_string()));
        assert!(h.no_account("codex"));
        h.page_shown();
        settle(&mut h, &seen);
        assert!(row(&h, "codex", DEFAULT_ID).is_some());
        crate::accounts::set_active_dir("codex", None);
    }

    /// Rule 1600: a sign-out that fails keeps the row and says why, and asking again clears the line.
    #[test]
    fn a_failed_sign_out_keeps_the_row_and_says_why() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        *io.sign_out_fails.lock().unwrap() = Some("Claude was not signed out: x.".into());
        h.remove("claude", DEFAULT_ID);
        settle(&mut h, &seen);
        let r = row(&h, "claude", DEFAULT_ID).expect("the row stays");
        assert_eq!(r.note(), "Claude was not signed out: x.");
        assert!(r.in_use);
        assert_ne!(r.status, Status::SigningOut);
        h.ask_remove("claude", DEFAULT_ID);
        assert_eq!(row(&h, "claude", DEFAULT_ID).unwrap().note(), "");
    }

    /// Rule 1601: with the only account gone the page says so, new tabs get no account variable, and the next account
    /// that signs in is in use.
    #[test]
    fn the_last_account_leaves_an_empty_list() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        h.remove("codex", DEFAULT_ID);
        settle(&mut h, &seen);
        assert!(h.no_account("codex"));
        let none: Vec<_> = h.info().rows.into_iter().filter(|r| r.empty).collect();
        assert_eq!(none.len(), 1);
        assert_eq!(none[0].ai, "codex");
        assert!(h.tab_env().iter().all(|(k, _)| k != "CODEX_HOME"));
        let new = add_open(&mut h, &seen, "codex", "t");
        assert!(h.no_account("codex"), "not signed in yet");
        assert!(h.info().rows.iter().any(|r| r.ai == "codex" && r.empty));
        io.set_read("codex", &new, "new@example.com", "Plus");
        io.set_status("codex", &new, Status::SignedIn);
        h.sign_in_step(&|_| Some(1));
        settle(&mut h, &seen);
        assert_eq!(h.store().active_id("codex"), new);
        crate::accounts::set_active_dir("codex", None);
    }

    /// Rule 1602: a removed account's folder is deleted once no tab runs under it, and a restart still knows of it.
    #[test]
    fn a_removed_folder_waits_for_its_tabs() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        let gone = || io.calls().contains(&"remove claude 3fa9c2d1".to_string());
        assert_eq!(
            h.remove("claude", "3fa9c2d1"),
            Effect::Removed("claude", false)
        );
        h.drop_left(&|ai, id| ai == "claude" && id == "3fa9c2d1");
        settle(&mut h, &seen);
        assert!(!gone(), "a tab runs under it");
        assert!(io.store.lock().unwrap().claude.leaving == ["3fa9c2d1"]);
        h.drop_left(&|_, _| false);
        settle(&mut h, &seen);
        assert!(gone());
        assert!(h.store().claude.leaving.is_empty());
        assert!(io.store.lock().unwrap().claude.leaving.is_empty());
    }

    /// Rule 1609: a folder no account is listed for goes once no tab names it; one of an account added since the look at
    /// start never does. The place of a folder just deleted is looked at once more a minute later.
    #[test]
    fn a_folder_made_again_waits_for_its_tabs_and_a_new_account_keeps_its_own() {
        let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
        let (h, io, seen) = hub();
        let clock = Arc::clone(&now);
        let mut h = h.with_clock(Arc::new(move || {
            clock.load(std::sync::atomic::Ordering::SeqCst)
        }));
        let key = |id: &str| ("claude".to_string(), id.to_string());
        *io.folders.lock().unwrap() = vec![key("ff3d02f9"), key("3fa9c2d1"), key("00c0ffee")];
        h.start();
        settle(&mut h, &seen);
        let ghosts = || -> Vec<String> {
            let c = io.calls();
            c.into_iter()
                .filter(|c| c.starts_with("remove-ghost"))
                .collect()
        };
        h.store.add("claude", "00c0ffee");
        h.drop_ghosts(&|_, id| id == "ff3d02f9");
        settle(&mut h, &seen);
        assert!(ghosts().is_empty(), "a tab names it");
        h.drop_ghosts(&|_, _| false);
        settle(&mut h, &seen);
        assert_eq!(ghosts(), ["remove-ghost claude ff3d02f9"]);
        assert!(!h.leaving());
        h.remove("claude", "3fa9c2d1");
        h.drop_left(&|_, _| false);
        settle(&mut h, &seen);
        h.drop_ghosts(&|_, _| false);
        now.fetch_add(DROP_AGAIN_S, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(ghosts().len(), 1, "not at once");
        h.drop_ghosts(&|_, _| false);
        settle(&mut h, &seen);
        assert_eq!(ghosts()[1..], ["remove-ghost claude 3fa9c2d1"]);
    }

    /// Rules 1604 and 1605: "/login" adds an account when the tab's login works, signs the same account in again when
    /// it does not, and typed again never leaves a second unfinished one.
    #[test]
    fn a_typed_login_adds_or_renews_and_never_overwrites() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        let count = |h: &AccountsHub| h.store().claude.list.len();
        let signs = |e: &[Effect], id: &str| e.contains(&Effect::SignIn("claude", id.to_string()));
        let before = count(&h);
        // Signed out: renewed, never added.
        h.login_typed("tab-1", "5be0a7c4", false);
        assert!(signs(&settle(&mut h, &seen), "5be0a7c4"));
        // Its last turn failed on the login: at once, whatever a check would say.
        assert_eq!(
            h.login_typed("tab-1", DEFAULT_ID, true),
            Effect::SignIn("claude", DEFAULT_ID.into())
        );
        // Expired by its check: the same.
        io.set_status("claude", "3fa9c2d1", Status::Expired);
        h.login_typed("tab-1", "3fa9c2d1", false);
        assert!(signs(&settle(&mut h, &seen), "3fa9c2d1"));
        assert_eq!(count(&h), before);
        // A login that works: a new account, in its own folder.
        h.login_typed("tab-1", DEFAULT_ID, false);
        assert_eq!(h.login_typed("tab-1", DEFAULT_ID, false), Effect::Nothing);
        let e = settle(&mut h, &seen);
        let new = signs_in(&e, "claude");
        assert_eq!(h.store().claude.adding, [new.as_str()]);
        assert_eq!(count(&h), before, "no account before its sign-in");
        // Left unfinished and typed again: the same new account.
        h.login_typed("tab-2", DEFAULT_ID, false);
        assert!(signs(&settle(&mut h, &seen), &new));
        assert_eq!(h.store().claude.adding.len(), 1);
    }

    /// The id of the account whose sign-in tab the effects open.
    fn signs_in(fx: &[Effect], ai: &str) -> String {
        fx.iter()
            .find_map(|e| match e {
                Effect::SignIn(a, id) if *a == ai => Some(id.clone()),
                _ => None,
            })
            .expect("a sign-in tab")
    }

    /// "Add account", up to its sign-in tab `tab`.
    fn add_open(h: &mut AccountsHub, seen: &Seen, ai: &str, tab: &str) -> String {
        h.add(ai);
        let id = signs_in(&settle(h, seen), ai);
        h.sign_in_opened(tab, ai, &id, 0);
        id
    }

    fn rows_of(h: &AccountsHub, ai: &str) -> Vec<String> {
        let rows = h.info().rows.into_iter();
        rows.filter(|r| r.ai == ai && !r.empty)
            .map(|r| r.id)
            .collect()
    }

    /// The same files read by a Flare that starts again.
    fn restarted(io: &Arc<FakeIo>) -> (AccountsHub, Seen) {
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let post: Post = Arc::new(move |m| s.lock().unwrap().push(m));
        let mut h = AccountsHub::new(io.clone(), post).with_clock(Arc::new(|| 1_000_000));
        h.start();
        settle(&mut h, &seen);
        (h, seen)
    }

    /// Rule 1617: an added account is nowhere before its sign-in finished: no row, no count, never one to fall back to.
    /// It shows, in use, the moment its sign-in finished.
    #[test]
    fn an_added_account_shows_only_once_it_is_signed_in() {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let (mut h, io, seen) = hub();
            h.start();
            settle(&mut h, &seen);
            let before = rows_of(&h, ai);
            let several = h.store().of(ai).unwrap().several();
            let new = add_open(&mut h, &seen, ai, "t");
            h.page_shown();
            settle(&mut h, &seen);
            assert_eq!(rows_of(&h, ai), before, "{ai}");
            assert_eq!(h.store().of(ai).unwrap().several(), several);
            assert_eq!(h.switch(ai, &new), Effect::Nothing, "no pick of it");
            for id in &before {
                h.remove(ai, id);
                settle(&mut h, &seen);
            }
            assert!(h.no_account(ai), "{ai}: never the next one");
            assert!(h.info().rows.iter().any(|r| r.ai == ai && r.empty));
            io.set_read(ai, &new, "new@example.com", "Pro");
            io.set_status(ai, &new, Status::SignedIn);
            h.sign_in_step(&|_| Some(1));
            let fx = settle(&mut h, &seen);
            assert!(fx.iter().any(|e| matches!(e, Effect::Added(_))), "{fx:?}");
            let row = row(&h, ai, &new).expect("its row");
            assert!(row.in_use && row.email == "new@example.com");
            crate::accounts::set_active_dir(ai, None);
        }
    }

    /// Rule 1617: "Add account" again while one is unfinished is the same account, for both AIs.
    #[test]
    fn add_again_uses_the_unfinished_account() {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let (mut h, _io, seen) = hub();
            h.start();
            settle(&mut h, &seen);
            let first = add_open(&mut h, &seen, ai, "t");
            h.add(ai);
            assert_eq!(signs_in(&settle(&mut h, &seen), ai), first, "{ai}");
        }
    }

    /// Rule 1617: an entry an older Flare left (no email, no login) goes at start. One that has, had or may have a login
    /// stays: no email could be read, the check failed, the check finds one no file shows, or it signed out since.
    #[test]
    fn a_left_over_new_account_goes_at_start_and_any_doubt_keeps_it() {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let shown = |set: &dyn Fn(&FakeIo)| {
                let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
                io.store.lock().unwrap().add(ai, "00c0ffee");
                set(&io);
                let (h, _) = restarted(&io);
                (rows_of(&h, ai).contains(&"00c0ffee".to_string()), io)
            };
            assert!(!shown(&|_| {}).0, "{ai}: never signed in");
            // Also the one in use: the default is in use again, or none is.
            let (there, io) = shown(&|io| {
                // Signed out, or it would be listed again (rule 1603).
                io.set_no_login(ai, DEFAULT_ID);
                io.set_status(ai, DEFAULT_ID, Status::SignedOut);
                let mut s = io.store.lock().unwrap();
                let ids: Vec<String> = s
                    .of(ai)
                    .unwrap()
                    .list
                    .iter()
                    .map(|x| x.id.clone())
                    .collect();
                assert!(s.set_active(ai, "00c0ffee"));
                for id in ids.iter().filter(|id| *id != "00c0ffee") {
                    s.remove(ai, id);
                }
            });
            assert!(!there, "{ai}");
            let left = io.store.lock().unwrap().of(ai).unwrap().clone();
            assert!(left.active().is_none() && left.adding == ["00c0ffee"]);
            crate::accounts::set_active_dir(ai, None);
            let (there, _) = shown(&|io| {
                assert!(io.store.lock().unwrap().set_active(ai, "00c0ffee"));
                io.set_status(ai, "00c0ffee", Status::Unknown);
            });
            assert!(there, "{ai}: in use and not sure");
            crate::accounts::set_active_dir(ai, None);
            assert!(shown(&|io| io.set_status(ai, "00c0ffee", Status::Unknown)).0);
            assert!(shown(&|io| io.set_status(ai, "00c0ffee", Status::SignedIn)).0);
            let (there, _) = shown(&|io| {
                io.set_read(ai, "00c0ffee", "", "");
                io.set_status(ai, "00c0ffee", Status::Expired);
            });
            assert!(there, "{ai}: a login with no email");
            // A login only the program knows of (a keyring) is never signed in over by "Add account".
            let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
            io.store.lock().unwrap().add(ai, "00c0ffee");
            io.set_status(ai, "00c0ffee", Status::SignedIn);
            let (mut h, seen) = restarted(&io);
            h.add(ai);
            assert_ne!(signs_in(&settle(&mut h, &seen), ai), "00c0ffee", "{ai}");
            let (_, io) = shown(&|io| {
                io.set_read(ai, "00c0ffee", "", "");
                io.set_status(ai, "00c0ffee", Status::Expired);
            });
            // That login goes later: the account was signed in once, so it stays.
            io.set_no_login(ai, "00c0ffee");
            io.set_status(ai, "00c0ffee", Status::SignedOut);
            let (mut h, seen) = restarted(&io);
            h.page_shown();
            settle(&mut h, &seen);
            assert!(rows_of(&h, ai).contains(&"00c0ffee".to_string()), "{ai}");
        }
    }

    /// Rule 1617: a login only the program knows of (a keyring), seen at start, is remembered: signed out later without
    /// the Accounts page ever opened, the account stays.
    #[test]
    fn a_keyring_login_seen_at_start_is_remembered() {
        for ai in crate::accounts::AIS.into_iter().filter(|a| multi(a)) {
            let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
            io.store.lock().unwrap().add(ai, "00c0ffee");
            io.set_status(ai, "00c0ffee", Status::SignedIn);
            restarted(&io);
            io.set_status(ai, "00c0ffee", Status::SignedOut);
            let (h, _) = restarted(&io);
            assert!(rows_of(&h, ai).contains(&"00c0ffee".to_string()), "{ai}");
        }
    }

    /// Rules 1587 and 1617: the Accounts page looks again at an unfinished sign-in, also in a shell that never showed a
    /// prompt. It never ends the watch of a listed account's "Sign in again", whose old login still reads as signed in.
    #[test]
    fn the_page_looks_again_at_unfinished_sign_ins_only() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        let new = add_open(&mut h, &seen, "codex", "t");
        h.sign_in_opened("again", "claude", "3fa9c2d1", 4);
        io.set_read("codex", &new, "new@example.com", "Plus");
        io.set_status("codex", &new, Status::SignedIn);
        let marks = |t: &str| Some(if t == "again" { 4 } else { 0 });
        h.sign_in_step(&marks);
        settle(&mut h, &seen);
        assert!(row(&h, "codex", &new).is_none(), "nothing said so yet");
        h.page_shown();
        h.sign_in_step(&marks);
        settle(&mut h, &seen);
        assert!(row(&h, "codex", &new).is_some_and(|r| r.in_use));
        assert_eq!(h.sign_in_tabs_of("claude", "3fa9c2d1"), ["again"]);
        crate::accounts::set_active_dir("codex", None);
    }
    /// Rule 1606: a login that changed and one that two rows share are said on the rows; "Keep this login" ends it.
    #[test]
    fn a_changed_or_shared_login_is_said_on_the_row() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        assert!(h.info().rows.iter().all(|r| r.note().is_empty()));
        io.set_read("claude", DEFAULT_ID, "work@company.com", "Pro");
        h.page_shown();
        settle(&mut h, &seen);
        let d = row(&h, "claude", DEFAULT_ID).unwrap();
        assert!(d.note().contains("name@example.com"), "{}", d.note());
        assert!(
            row(&h, "claude", "3fa9c2d1").unwrap().note().is_empty(),
            "one word for a pair, on the row that changed"
        );
        assert_eq!(h.keep_login("claude", DEFAULT_ID), Effect::Redraw);
        let d = row(&h, "claude", DEFAULT_ID).unwrap();
        assert!(!d.note().contains("name@example.com"));
        assert!(d.note().is_empty());
        let twin = row(&h, "claude", "3fa9c2d1").unwrap();
        assert!(!twin.note().is_empty(), "still the same login twice");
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

    // ---- the live switch (rules 1660 to 1667) ----

    const RELAY_URL: &str = "http://127.0.0.1:4545";

    fn live_hub() -> (AccountsHub, Arc<FakeIo>, Seen) {
        let (mut h, io, seen) = hub();
        h.set_relay(Some(crate::claude_relay::env_for(RELAY_URL)));
        h.start();
        settle(&mut h, &seen);
        (h, io, seen)
    }

    /// Rule 1662: with the relay on, new tabs get its three variables and never a Claude folder; Codex's stays.
    #[test]
    fn with_the_relay_new_tabs_get_its_variables_and_no_claude_folder() {
        let (mut h, io, seen) = live_hub();
        let env = h.tab_env();
        assert!(
            env.iter()
                .any(|(k, v)| k == "ANTHROPIC_BASE_URL" && v == RELAY_URL)
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL" && v == "1")
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "CLAUDE_GATEWAY_ALLOW_LOOPBACK" && v == "1")
        );
        // The start made the account in use live, quietly (it was already).
        assert!(io.calls().iter().any(|c| c == "make-live claude default"));
        // A pick switches the live login first; the store follows once that is done.
        assert_eq!(h.switch("claude", "3fa9c2d1"), Effect::Nothing);
        assert_eq!(
            h.store().active_id("claude"),
            DEFAULT_ID,
            "not before the login is live"
        );
        let effects = settle(&mut h, &seen);
        assert!(effects.contains(&Effect::LiveSwitched {
            from: DEFAULT_ID.into(),
            to: "3fa9c2d1".into(),
            auto: false,
            undo: false,
            quiet: false,
            moved: true,
        }));
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        let env = h.tab_env();
        assert!(env.iter().all(|(k, _)| k != "CLAUDE_CONFIG_DIR"), "{env:?}");
        assert!(env.iter().any(|(k, _)| k == "ANTHROPIC_BASE_URL"));
        assert_eq!(
            crate::accounts::active_dir("claude"),
            None,
            "the usage reads the live login"
        );
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1665: a failed live switch leaves the account in use as it was and says so.
    #[test]
    fn a_failed_live_switch_keeps_the_account_in_use() {
        let (mut h, io, seen) = live_hub();
        *io.live_fails.lock().unwrap() = Some(Fail::OwnerUnknown);
        h.switch("claude", "3fa9c2d1");
        let effects = settle(&mut h, &seen);
        assert!(effects.contains(&Effect::LiveFailed {
            still_on: DEFAULT_ID.into()
        }));
        assert_eq!(h.store().active_id("claude"), DEFAULT_ID);
        assert_eq!(h.claude_name(DEFAULT_ID), "name@example.com");
    }

    /// Rule 1938: with no live login a Mac may make (a sign-out deleted the keychain item), the live switch steps aside:
    /// the pick moves by the old way (tabs get the account's folder, whose own item holds its login), never a quiet
    /// failure that leaves every new tab signed out.
    #[test]
    fn with_no_live_login_to_change_a_pick_moves_the_old_way() {
        let (mut h, io, seen) = live_hub();
        assert!(h.live_mode());
        *io.live_fails.lock().unwrap() = Some(Fail::NoLiveLogin);
        h.switch("claude", "3fa9c2d1");
        let effects = settle(&mut h, &seen);
        assert!(effects.contains(&Effect::Switched("claude")), "{effects:?}");
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        assert!(!h.live_mode(), "live mode steps aside");
        let env = h.tab_env();
        assert!(
            env.iter().any(|(k, _)| k == "CLAUDE_CONFIG_DIR"),
            "the account's folder again: {env:?}"
        );
        assert!(
            env.iter().all(|(k, _)| k != "ANTHROPIC_BASE_URL"),
            "{env:?}"
        );
        // The next pick moves the old way at once.
        assert_eq!(h.switch("claude", DEFAULT_ID), Effect::Switched("claude"));
    }

    /// One live switch at a time; one to the account in use or to an unknown one does nothing.
    #[test]
    fn a_live_switch_runs_once_at_a_time() {
        let (mut h, io, seen) = live_hub();
        assert!(!h.live_switch(DEFAULT_ID, false), "already in use");
        assert!(!h.live_switch("nothere1", false));
        assert!(h.live_switch("3fa9c2d1", false));
        assert!(!h.live_switch("5be0a7c4", false), "one runs");
        settle(&mut h, &seen);
        let makes = io
            .calls()
            .iter()
            .filter(|c| {
                c.starts_with("make-live claude 3fa9c2d1")
                    || c.starts_with("make-live claude 5be0a7c4")
            })
            .count();
        assert_eq!(makes, 1);
    }

    /// A pick made while a live switch runs (the start's own, or an earlier pick) is not lost: the latest one runs once
    /// that switch is done (rule 1660).
    #[test]
    fn a_pick_while_a_live_switch_runs_follows_it() {
        let (mut h, io, seen) = live_hub();
        assert!(h.live_switch("3fa9c2d1", false));
        assert_eq!(h.switch("claude", "5be0a7c4"), Effect::Nothing);
        assert_eq!(h.switch("claude", DEFAULT_ID), Effect::Nothing);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while h.store().active_id("claude") != DEFAULT_ID || h.live_busy {
            settle(&mut h, &seen);
            assert!(std::time::Instant::now() < end, "the later pick never ran");
        }
        let calls = io.calls();
        let makes: Vec<&String> = calls
            .iter()
            .filter(|c| c.starts_with("make-live claude"))
            .collect();
        assert_eq!(
            makes[makes.len() - 2..],
            ["make-live claude 3fa9c2d1", "make-live claude default"]
        );
        assert!(
            !calls.iter().any(|c| c == "make-live claude 5be0a7c4"),
            "only the latest pick runs"
        );
    }

    /// The live switch as it runs by default (rule 1730): the live file alone, no relay.
    fn plain_live_hub() -> (AccountsHub, Arc<FakeIo>, Seen) {
        let (mut h, io, seen) = hub();
        h.set_live(true);
        h.start();
        settle(&mut h, &seen);
        (h, io, seen)
    }

    /// Rule 1730: by default new tabs get none of the relay's variables (Claude talks to api.anthropic.com, so Remote
    /// Control works) and no Claude folder; a pick still switches the live login, and the store follows.
    #[test]
    fn by_default_new_tabs_get_no_relay_variables_and_a_pick_switches_live() {
        let (mut h, io, seen) = plain_live_hub();
        assert!(h.live_mode());
        assert!(!h.relay_on());
        assert_eq!(h.relay_url(), None);
        let no_relay = |env: &[(String, String)]| {
            [
                crate::claude_relay::BASE_VAR,
                crate::claude_relay::FIRST_PARTY_VAR,
                crate::claude_relay::LOOPBACK_VAR,
                "CLAUDE_CONFIG_DIR",
            ]
            .iter()
            .all(|v| env.iter().all(|(k, _)| k != v))
        };
        assert!(no_relay(&h.tab_env()), "{:?}", h.tab_env());
        assert_eq!(h.switch("claude", "3fa9c2d1"), Effect::Nothing);
        let effects = settle(&mut h, &seen);
        assert!(effects.contains(&Effect::LiveSwitched {
            from: DEFAULT_ID.into(),
            to: "3fa9c2d1".into(),
            auto: false,
            undo: false,
            quiet: false,
            moved: true,
        }));
        assert!(io.calls().iter().any(|c| c == "make-live claude 3fa9c2d1"));
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        assert!(no_relay(&h.tab_env()), "{:?}", h.tab_env());
        assert_eq!(
            crate::accounts::active_dir("claude"),
            None,
            "the usage reads the live login"
        );
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1731: the hidden relay fallback puts the relay's three variables back.
    #[test]
    fn the_relay_fallback_restores_its_variables() {
        let (mut h, _io, seen) = hub();
        h.set_live(true);
        h.set_relay(Some(crate::claude_relay::env_for(RELAY_URL)));
        h.start();
        settle(&mut h, &seen);
        assert!(h.relay_on());
        let env = h.tab_env();
        for (var, want) in [
            (crate::claude_relay::BASE_VAR, RELAY_URL),
            (crate::claude_relay::FIRST_PARTY_VAR, "1"),
            (crate::claude_relay::LOOPBACK_VAR, "1"),
        ] {
            assert!(
                env.iter().any(|(k, v)| k == var && v == want),
                "{var} in {env:?}"
            );
        }
    }

    /// Rule 1733: with no relay, the usage call's reading alone switches by itself at the limit.
    #[test]
    fn without_the_relay_the_usage_call_switches_at_the_limit() {
        let (mut h, io, seen) = plain_live_hub();
        signed_in_all(&mut h);
        io.usages.lock().unwrap().push((
            "3fa9c2d1".into(),
            Reading {
                five_hour: Some(10),
                weekly: Some(20),
                ..Reading::default()
            },
        ));
        // What `quick_api` hands in from the OAuth usage call.
        h.usage_seen(
            Reading {
                five_hour: Some(40),
                weekly: Some(100),
                ..Reading::default()
            },
            Some(false),
        );
        h.auto_step(true);
        settle(&mut h, &seen);
        h.auto_step(true);
        let effects = settle(&mut h, &seen);
        assert!(effects.contains(&Effect::LiveSwitched {
            from: DEFAULT_ID.into(),
            to: "3fa9c2d1".into(),
            auto: true,
            undo: false,
            quiet: false,
            moved: true,
        }));
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1732: the watch looks every 15 s; right after a switch it looks at once, then every 3 s for 5 minutes, then
    /// every 15 s again.
    #[test]
    fn the_watch_looks_often_for_a_while_after_a_switch() {
        let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
        let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let post: Post = Arc::new(move |m| s.lock().unwrap().push(m));
        let n = Arc::clone(&now);
        let mut h = AccountsHub::new(io.clone(), post).with_clock(Arc::new(move || {
            n.load(std::sync::atomic::Ordering::SeqCst)
        }));
        h.set_live(true);
        h.start();
        settle(&mut h, &seen);
        let looks = |io: &FakeIo| {
            io.calls()
                .iter()
                .filter(|c| c.starts_with("watch claude"))
                .count()
        };
        let step = |h: &mut AccountsHub, secs: i64| {
            now.fetch_add(secs, std::sync::atomic::Ordering::SeqCst);
            h.live_tick();
            settle(h, &seen);
        };
        // No look due: nothing starts (no settle, which would wait for an answer that never comes).
        let quiet = |h: &mut AccountsHub, secs: i64| {
            now.fetch_add(secs, std::sync::atomic::Ordering::SeqCst);
            h.live_tick();
            !h.watching
        };
        step(&mut h, 0);
        assert_eq!(looks(&io), 1);
        assert!(quiet(&mut h, WATCH_FAST_S), "15 s apart before a switch");
        h.switch("claude", "3fa9c2d1");
        settle(&mut h, &seen);
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        step(&mut h, 0);
        assert_eq!(looks(&io), 2, "at once after the switch");
        assert!(io.calls().iter().any(|c| c == "watch claude 3fa9c2d1"));
        step(&mut h, WATCH_FAST_S);
        assert_eq!(looks(&io), 3, "every 3 s after it");
        step(&mut h, WATCH_FAST_S);
        assert_eq!(looks(&io), 4);
        step(&mut h, WATCH_AFTER_SWITCH_S);
        assert_eq!(looks(&io), 5);
        assert!(
            quiet(&mut h, WATCH_FAST_S),
            "15 s apart again after 5 minutes"
        );
        step(&mut h, WATCH_S - WATCH_FAST_S);
        assert_eq!(looks(&io), 6);
        crate::accounts::set_active_dir("claude", None);
    }

    /// Without the live switch a pick is the old switch: the store at once, the tabs move the old way (rule 1544).
    #[test]
    fn without_the_relay_a_pick_is_the_old_switch() {
        let (mut h, io, seen) = hub();
        h.start();
        settle(&mut h, &seen);
        assert_eq!(h.switch("claude", "3fa9c2d1"), Effect::Switched("claude"));
        assert!(io.calls().iter().all(|c| !c.starts_with("make-live")));
        h.switch("claude", DEFAULT_ID);
        crate::accounts::set_active_dir("claude", None);
    }

    fn signed_in_all(h: &mut AccountsHub) {
        for id in [DEFAULT_ID, "3fa9c2d1", "5be0a7c4"] {
            h.logins.insert(("claude".into(), id.into()), true);
        }
    }

    /// Rule 1666: off by default nothing happens; on, at the limit, the next signed-in account with room is made live,
    /// and the toast says the switch was by itself.
    #[test]
    fn at_the_limit_the_next_account_with_room_takes_over() {
        let (mut h, io, seen) = live_hub();
        signed_in_all(&mut h);
        io.usages.lock().unwrap().push((
            "3fa9c2d1".into(),
            Reading {
                five_hour: Some(10),
                weekly: Some(20),
                ..Reading::default()
            },
        ));
        h.usage_seen(
            Reading {
                five_hour: Some(100),
                weekly: Some(40),
                ..Reading::default()
            },
            Some(false),
        );
        assert_eq!(h.auto_step(false), Effect::Nothing);
        assert!(
            io.calls().iter().all(|c| !c.starts_with("usage")),
            "off: no usage call"
        );
        // On: the other accounts are read first, then the decision.
        h.auto_step(true);
        settle(&mut h, &seen);
        assert!(io.calls().iter().any(|c| c == "usage claude 3fa9c2d1"));
        h.auto_step(true);
        let effects = settle(&mut h, &seen);
        assert!(effects.contains(&Effect::LiveSwitched {
            from: DEFAULT_ID.into(),
            to: "3fa9c2d1".into(),
            auto: true,
            undo: false,
            quiet: false,
            moved: true,
        }));
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        crate::accounts::set_active_dir("claude", None);
    }

    #[test]
    fn with_no_room_anywhere_it_says_so_once() {
        let (mut h, io, seen) = live_hub();
        signed_in_all(&mut h);
        for id in ["3fa9c2d1", "5be0a7c4"] {
            io.usages.lock().unwrap().push((
                id.into(),
                Reading {
                    five_hour: Some(100),
                    weekly: Some(0),
                    ..Reading::default()
                },
            ));
        }
        h.limit_seen(false, false, false);
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!(h.auto_step(true), Effect::AllAtLimit);
        assert_eq!(h.auto_step(true), Effect::Nothing, "said once");
        assert_eq!(h.store().active_id("claude"), DEFAULT_ID);
    }

    fn steps(h: &mut AccountsHub, seen: &Seen) {
        for _ in 0..3 {
            h.auto_step(true);
            // With no worker started there is no answer to wait for.
            if Arc::strong_count(&h.post) > 1 || !seen.lock().unwrap().is_empty() {
                settle(h, seen);
            }
        }
    }

    /// Rule 1733: the reading after a refused call decides. Room: no switch; none to be had: a switch at once.
    #[test]
    fn a_refused_call_is_judged_by_the_reading_after_it() {
        let half = Reading {
            five_hour: Some(50),
            weekly: Some(50),
            ..Reading::default()
        };
        let (mut h, _io, seen, now) = timed_hub(true);
        assert!(h.limit_seen(false, true, true));
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID, "it waits");
        assert!(h.auto_wake_in().is_some_and(|s| s > 0 && s <= 60));
        h.usage_seen(half, Some(true));
        assert!(!h.limit_rejected());
        assert_eq!(h.auto_wake_in(), None);
        now.fetch_add(crate::auto_switch::JUDGE_S, Ordering::SeqCst);
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID);
        assert_eq!(h.take_auto_notes(), ["asks-usage", "short-limit"]);
        // The next one, and the usage call gives nothing.
        assert!(h.limit_seen(false, true, true));
        h.usage_failed();
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), WORK);
        assert_eq!(h.take_auto_notes(), ["switches"]);
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// The account left on a refused call, with old numbers that still show room, is not the way back.
    #[test]
    fn two_refused_accounts_are_not_switched_back_and_forth() {
        let (mut h, io, seen, now) = timed_hub(true);
        set_use(&io, SIDE, 100);
        set_use(&io, DEFAULT_ID, 100);
        h.auto.readings.insert(
            DEFAULT_ID.into(),
            Reading {
                five_hour: Some(80),
                ..Reading::default()
            },
        );
        fail(&io, DEFAULT_ID, Failure::Network);
        h.limit_seen(false, true, false);
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), WORK);
        now.fetch_add(crate::auto_switch::COOL_DOWN_S + 1, Ordering::SeqCst);
        h.limit_seen(false, true, false);
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), WORK, "nowhere to go");
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// Rule 1862: an account that the person leaves while a tab stands refused there has no room, with the automatic switch
    /// on and off, and whoever made the login live. A short limit of the server, and a stop that is over, are no refusal.
    #[test]
    fn an_account_left_by_hand_at_its_limit_has_no_room() {
        let half = Reading {
            five_hour: Some(50),
            weekly: Some(50),
            ..Reading::default()
        };
        for on in [true, false] {
            for elsewhere in [true, false] {
                let (mut h, io, seen, now) = timed_hub(true);
                fail(&io, DEFAULT_ID, Failure::Network);
                assert!(h.room_in(DEFAULT_ID, false));
                h.limit_seen(false, true, true);
                h.auto_step(on);
                settle(&mut h, &seen);
                assert!(h.refused_ago().is_some(), "an older answer is known");
                now.fetch_add(20, Ordering::SeqCst);
                if elsewhere {
                    *io.live.lock().unwrap() = WORK.to_string();
                }
                h.pick_live(WORK);
                settle(&mut h, &seen);
                assert_eq!(h.store().active_id(CLAUDE), WORK);
                assert!(!h.room_in(DEFAULT_ID, false), "{on} {elsewhere}");
                // What the old one was refused says nothing of the next ones.
                h.pick_live(SIDE);
                settle(&mut h, &seen);
                assert!(h.room_in(WORK, false), "{on} {elsewhere}");
                now.store(T + crate::auto_switch::REFUSED_S, Ordering::SeqCst);
                assert!(h.room_in(DEFAULT_ID, false), "worth a try");
            }
            for short in [true, false] {
                let (mut h, _io, seen, _) = timed_hub(true);
                h.limit_seen(false, true, true);
                h.auto_step(on);
                settle(&mut h, &seen);
                if short {
                    h.usage_seen(half, Some(true));
                } else {
                    h.limit_gone();
                }
                h.pick_live(WORK);
                settle(&mut h, &seen);
                assert!(h.room_in(DEFAULT_ID, false), "{on} {short}");
            }
        }
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// The account left at 100% cannot be read any more: it is no way back before its reset, or a few hours without one.
    #[test]
    fn an_account_left_at_its_limit_is_no_way_back_before_its_reset() {
        use crate::usage_feed::{Limit, Report};
        let full = Reading {
            five_hour: Some(100),
            weekly: Some(20),
            ..Reading::default()
        };
        for reset in [None, Some(T + 900)] {
            let (mut h, io, seen, now) = timed_hub(true);
            set_use(&io, SIDE, 100);
            fail(&io, DEFAULT_ID, Failure::Expired);
            if let Some(resets_at) = reset {
                let used = Report {
                    five_hour: Some(Limit {
                        used: 100.0,
                        resets_at,
                    }),
                    ..Report::default()
                };
                h.limits_seen(CLAUDE, AccountUse::Claude(used), T);
            }
            h.usage_seen(full, Some(false));
            steps(&mut h, &seen);
            assert_eq!(h.store().active_id(CLAUDE), WORK);
            now.fetch_add(crate::auto_switch::COOL_DOWN_S + 1, Ordering::SeqCst);
            h.usage_seen(full, Some(false));
            steps(&mut h, &seen);
            assert_eq!(h.store().active_id(CLAUDE), WORK, "nowhere to go");
            let over = reset.unwrap_or(T + crate::auto_switch::REFUSED_S);
            now.store(over + 1, Ordering::SeqCst);
            steps(&mut h, &seen);
            assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID, "worth a try");
            crate::accounts::set_active_dir(CLAUDE, None);
        }
    }

    /// Another Flare on this computer made the account live first: what the old one was refused does not follow.
    #[test]
    fn a_switch_that_another_flare_made_first_leaves_the_old_limit_behind() {
        let (mut h, io, seen, now) = timed_hub(true);
        *io.live.lock().unwrap() = WORK.to_string();
        h.limit_seen(false, true, false);
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), WORK);
        assert!(!h.limit_rejected());
        now.fetch_add(crate::auto_switch::COOL_DOWN_S + 1, Ordering::SeqCst);
        h.usage_failed();
        steps(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), WORK, "it was never refused");
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// The first reading after a Fable stop can lag: the next one that shows Fable spent still switches.
    #[test]
    fn a_fable_stop_is_not_lost_to_a_reading_that_lags() {
        let with = |fable: u8| Reading {
            five_hour: Some(10),
            weekly: Some(10),
            fable: Some(fable),
        };
        for gone in [false, true] {
            let (mut h, _io, seen, _) = timed_hub(true);
            h.limit_seen(true, true, true);
            h.usage_seen(with(99), Some(true));
            steps(&mut h, &seen);
            assert!(!h.limit_rejected());
            if gone {
                // The tab was used again meanwhile.
                h.limit_gone();
            }
            h.usage_seen(with(100), Some(true));
            steps(&mut h, &seen);
            let want = if gone { DEFAULT_ID } else { WORK };
            assert_eq!(h.store().active_id(CLAUDE), want);
            crate::accounts::set_active_dir(CLAUDE, None);
        }
    }

    /// The relay's numbers of one call do not judge another call that was refused.
    #[test]
    fn a_relay_reading_judges_no_refused_call() {
        let (mut h, _io, seen, _) = timed_hub(true);
        h.limit_seen(false, true, true);
        let r = Reading {
            five_hour: Some(50),
            ..Reading::default()
        };
        h.usage_seen(r, None);
        steps(&mut h, &seen);
        assert!(h.limit_rejected());
        assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID, "still not judged");
    }

    /// A tab stopped on Fable's own limit switches to an account with room there, and nowhere when there is none.
    #[test]
    fn a_fable_stop_looks_for_room_for_fable() {
        let with = |fable: u8| Reading {
            five_hour: Some(10),
            weekly: Some(10),
            fable: Some(fable),
        };
        for (work, side, want) in [(100, 20, SIDE), (100, 100, DEFAULT_ID)] {
            let (mut h, io, seen, _) = timed_hub(true);
            io.usages.lock().unwrap().clear();
            for (id, fable) in [(WORK, work), (SIDE, side)] {
                io.usages
                    .lock()
                    .unwrap()
                    .push((id.to_string(), with(fable)));
            }
            h.usage_seen(with(100), Some(true));
            steps(&mut h, &seen);
            assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID, "no tab stopped");
            h.limit_seen(true, true, true);
            h.usage_seen(with(100), Some(true));
            steps(&mut h, &seen);
            assert_eq!(h.store().active_id(CLAUDE), want);
            assert_eq!(h.fable_room(WORK), work < 100);
            crate::accounts::set_active_dir(CLAUDE, None);
        }
    }

    // ---- review (2026-12-16): what a break-it pass found ----

    /// An Undo (or a pick) made while a switch runs is never dropped: it runs right after.
    #[test]
    fn an_undo_while_a_switch_runs_follows_it() {
        let (mut h, io, seen) = live_hub();
        assert!(h.live_switch("3fa9c2d1", false));
        h.pick_live(DEFAULT_ID);
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            settle(&mut h, &seen);
            if !h.live_busy && h.live_next.is_none() {
                break;
            }
            assert!(std::time::Instant::now() < end, "the Undo never ran");
        }
        assert_eq!(h.store().active_id("claude"), DEFAULT_ID);
        assert_eq!(io.live.lock().unwrap().as_str(), DEFAULT_ID);
        crate::accounts::set_active_dir("claude", None);
    }

    /// Removing the account in use while a switch runs never starts a second switch at the same time: it waits, and the
    /// live login and the store end on the same account.
    #[test]
    fn removing_the_account_in_use_during_a_switch_waits_for_it() {
        let (mut h, io, seen) = live_hub();
        h.pick_live("3fa9c2d1");
        settle(&mut h, &seen);
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        assert!(h.live_switch("5be0a7c4", false));
        h.remove("claude", "3fa9c2d1");
        assert!(h.live_busy, "one switch at a time");
        assert!(h.live_next.is_some(), "the removal's switch waits");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            settle(&mut h, &seen);
            if !h.live_busy && h.live_next.is_none() {
                break;
            }
            assert!(
                std::time::Instant::now() < end,
                "the removal's switch never ran"
            );
        }
        assert_eq!(
            io.live.lock().unwrap().as_str(),
            h.store().active_id("claude"),
            "the live login is the account in use"
        );
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1666: a clock that steps back never holds the reads, the cool-down or the wait after a switch for longer
    /// than their own time.
    #[test]
    fn a_clock_that_steps_back_holds_nothing_for_longer_than_its_interval() {
        let now = Arc::new(AtomicI64::new(1_000_000));
        let n = Arc::clone(&now);
        // The usage calls' own clock never steps back.
        let steady = Arc::new(AtomicI64::new(0));
        let s = Arc::clone(&steady);
        let (h, io, seen) = hub();
        let mut h = h
            .with_clock(Arc::new(move || n.load(Ordering::SeqCst)))
            .with_pace_clock(Arc::new(move || s.load(Ordering::SeqCst)));
        h.set_live(true);
        h.start();
        settle(&mut h, &seen);
        signed_in_all(&mut h);
        let reads = |io: &FakeIo| {
            io.calls()
                .iter()
                .filter(|c| c.starts_with("usage claude 3fa9c2d1"))
                .count()
        };
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!(reads(&io), 1);
        h.auto.last_switch = Some(1_000_000);
        h.auto.moved_at = Some(1_000_000);
        now.fetch_sub(3_600, Ordering::SeqCst);
        assert_eq!(h.auto_step(true), Effect::Nothing);
        assert!(!h.auto.reading, "a step back asks nothing by itself");
        assert!(h.readings_stale());
        now.fetch_add(READINGS_WAIT_S, Ordering::SeqCst);
        assert!(!h.readings_stale());
        now.fetch_add(
            crate::auto_switch::PARKED_EVERY_S - READINGS_WAIT_S,
            Ordering::SeqCst,
        );
        steady.fetch_add(crate::auto_switch::PARKED_EVERY_S, Ordering::SeqCst);
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!(reads(&io), 2);
        assert!(
            h.auto
                .last_switch
                .is_some_and(|t| now.load(Ordering::SeqCst) - t >= crate::auto_switch::COOL_DOWN_S)
        );
    }

    // ---- the other accounts' limits (rule 1410) ----

    const T: i64 = 1_000_000;
    const WORK: &str = "3fa9c2d1";
    const SIDE: &str = "5be0a7c4";

    /// The sample's accounts, all signed in, on a clock the test moves; both extra ones at 10% and 20%.
    fn timed_hub(live: bool) -> (AccountsHub, Arc<FakeIo>, Seen, Arc<AtomicI64>) {
        let now = Arc::new(AtomicI64::new(T));
        let n = Arc::clone(&now);
        let (h, io, seen) = hub();
        let mut h = h.with_clock(Arc::new(move || n.load(Ordering::SeqCst)));
        for id in [WORK, SIDE] {
            set_use(&io, id, 10);
        }
        h.set_live(live);
        h.start();
        settle(&mut h, &seen);
        signed_in_all(&mut h);
        (h, io, seen, now)
    }

    /// Rule 2215: the readings of one run are there in the next one, for the list and never for the automatic switch.
    #[test]
    fn the_last_use_is_there_after_a_restart() {
        let (mut h, io, seen, now) = timed_hub(false);
        h.limits_step(CLAUDE, true);
        settle(&mut h, &seen);
        assert_eq!(kept_at(&h, WORK), Some(T));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while io.usage_file.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < end, "it was never kept");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let text = io.usage_file.lock().unwrap().clone();
        now.store(T + 7_200, Ordering::SeqCst);
        let (mut h, io, seen) = hub();
        *io.usage_file.lock().unwrap() = text;
        h.start();
        settle(&mut h, &seen);
        assert_eq!(kept_at(&h, WORK), Some(T), "its real time");
        assert_eq!(kept_at(&h, SIDE), None, "this one was not asked yet");
        assert!(h.auto.readings.is_empty(), "too old to switch on");
    }

    /// Rule 2217: with no list open each account is asked once, then again after 15 minutes; an open list does not wait.
    #[test]
    fn the_accounts_not_in_use_are_asked_slowly() {
        let (mut h, io, seen, now) = timed_hub(false);
        let slow = |h: &mut AccountsHub| {
            for _ in 0..4 {
                h.limits_step_slow(CLAUDE);
                settle(h, &seen);
            }
            (asked(&io, WORK), asked(&io, SIDE))
        };
        assert_eq!(slow(&mut h), (1, 1));
        now.store(T + BACKGROUND_S - 1, Ordering::SeqCst);
        assert_eq!(slow(&mut h), (1, 1));
        now.store(T + BACKGROUND_S, Ordering::SeqCst);
        assert_eq!(slow(&mut h), (2, 2));
        now.store(T + BACKGROUND_S + EVERY_S, Ordering::SeqCst);
        assert_eq!(slow(&mut h), (2, 2));
        h.limits_step(CLAUDE, true);
        settle(&mut h, &seen);
        assert_eq!(asked(&io, WORK), 3);
        // One that failed is tried again as soon as its own wait allows.
        let (mut h, io, seen, now) = timed_hub(false);
        fail(&io, WORK, Failure::Network);
        for (at, want) in [(0, 1), (EVERY_S - 1, 1), (EVERY_S, 2)] {
            now.store(T + at, Ordering::SeqCst);
            for _ in 0..3 {
                h.limits_step_slow(CLAUDE);
                settle(&mut h, &seen);
            }
            assert_eq!(asked(&io, WORK), want, "after {at} s");
        }
    }

    fn set_use(io: &FakeIo, id: &str, five: u8) {
        let mut u = io.usages.lock().unwrap();
        u.retain(|(i, _)| i != id);
        u.push((
            id.into(),
            Reading {
                five_hour: Some(five),
                weekly: Some(20),
                ..Reading::default()
            },
        ));
    }

    fn fail(io: &FakeIo, id: &str, failure: Failure) {
        io.use_fails.lock().unwrap().push((
            (CLAUDE.into(), id.into()),
            Unread {
                failure,
                gone: false,
            },
        ));
    }

    /// How often account `id` was asked for its use.
    fn asked(io: &FakeIo, id: &str) -> usize {
        let want = format!("usage claude {id}");
        io.calls().iter().filter(|c| **c == want).count()
    }

    /// The popover opens and asks every account that is due.
    fn open_round(h: &mut AccountsHub, seen: &Seen) {
        h.limits_opened(CLAUDE);
        loop {
            h.limits_step(CLAUDE, true);
            if h.limits.asking.is_none() {
                return;
            }
            settle(h, seen);
        }
    }

    fn claude_key(id: &str) -> Key {
        (CLAUDE.to_string(), id.to_string())
    }

    fn kept_at(h: &AccountsHub, id: &str) -> Option<i64> {
        h.limits.kept.get(&claude_key(id)).map(|k| k.at)
    }

    /// The words of each listed account's weekly limit, after [`AccountsHub::set_weeks`].
    fn weeks(h: &mut AccountsHub, ai: &str, active: &AiUsage, off: bool) -> Vec<(String, String)> {
        h.set_weeks(ai, active, None, off, false);
        let rows = h.info().rows;
        (rows.iter())
            .filter(|r| r.ai == ai && !r.empty)
            .map(|r| (r.week.text.clone(), r.week.sub.clone()))
            .collect()
    }

    /// A reading with a 5-hour limit all used and `weekly` percent of the week, made at `now`.
    fn usage(now: i64, weekly: Option<f32>) -> AiUsage {
        let limit = |w, name: &str, u| {
            crate::usage_feed::NamedLimit::pct(None, w, name, u, Some(now + 86_400))
        };
        AiUsage {
            limits: std::iter::once(limit(Window::FiveHour, "5-hour", 100.0))
                .chain(weekly.map(|u| limit(Window::Weekly, "Weekly", u)))
                .collect(),
            at: Some(now),
            ..AiUsage::default()
        }
    }

    /// The percent used of the weekly limit reaches the page's rows for every account, also an AI's only one, and
    /// [`AccountsHub::set_weeks`] says whether something changed.
    #[test]
    fn every_listed_account_gets_what_is_used_of_its_week() {
        let (mut h, io, seen, _now) = timed_hub(false);
        assert_eq!(
            weeks(&mut h, CLAUDE, &AiUsage::default(), false)[1].1,
            "Asking"
        );
        open_round(&mut h, &seen);
        let own = usage(T, Some(26.0));
        assert!(h.set_weeks(CLAUDE, &own, None, false, false));
        assert!(
            !h.set_weeks(CLAUDE, &own, None, false, false),
            "nothing new"
        );
        let got = weeks(&mut h, CLAUDE, &own, false);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].0, "26% used");
        assert_eq!(
            (got[1].0.as_str(), got[2].0.as_str()),
            ("20% used", "20% used")
        );
        assert!(got.iter().all(|g| g.1.starts_with("Resets ")), "{got:?}");
        // One login alone: the popover has no list for it, the page has its row.
        let agy = weeks(&mut h, "agy", &usage(T, Some(100.0)), false);
        assert_eq!(agy.len(), 1);
        assert_eq!(agy[0].0, "100% used");
        // agy's own answer: its one group is its weekly limit. Its reset passed: the next answer is on its way.
        let mut real =
            crate::agy_usage::parse_usage(include_str!("../tests/fixtures/agy_usage.json"))
                .unwrap();
        real.at = Some(T);
        for l in &mut real.limits {
            l.resets_at = Some(T + 3_600);
        }
        assert_eq!(weeks(&mut h, "agy", &real, false)[0].0, "59% used");
        let agy = weeks(&mut h, "agy", &real.live(T + 3_600), false);
        assert_eq!(agy[0].1, "Asking");
        // An answer without a weekly limit says so, and no 5-hour number stands in.
        let agy = weeks(&mut h, "agy", &usage(T, None), false);
        assert_eq!(agy[0].0, "No weekly limit");
        h.set_weeks("agy", &AiUsage::default(), None, false, true);
        let agy = h.info().rows.into_iter().find(|r| r.ai == "agy").unwrap();
        assert_eq!(agy.week.text, "No weekly limit", "an API key has none");
        // Where a login not in use cannot be read (Claude on a Mac), its row says so and the one in use has its number.
        io.hides_others.lock().unwrap().push(CLAUDE);
        h.limits.kept.clear();
        let got = weeks(&mut h, CLAUDE, &own, false);
        assert_eq!(got[0].0, "26% used");
        assert_eq!(got[1].0, "Not read on a Mac");
        // The user's choice: no number, and why.
        let codex = weeks(&mut h, "codex", &AiUsage::default(), true);
        assert!(!codex.is_empty());
        assert!(
            codex
                .iter()
                .all(|c| c.0 == "Usage is off" || c.0 == "Sign in to see it"),
            "{codex:?}"
        );
    }

    /// Rule 1410: the popover and the automatic switch share one pace per account, and the readings too.
    #[test]
    fn an_account_is_never_asked_twice_in_a_minute_whoever_asks() {
        let (mut h, io, seen, now) = timed_hub(true);
        for id in [WORK, SIDE] {
            set_use(&io, id, 100);
        }
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 1));
        now.store(T + 59, Ordering::SeqCst);
        h.limit_seen(false, false, false);
        assert_eq!(
            h.auto_step(true),
            Effect::AllAtLimit,
            "decided from what the popover read"
        );
        assert!(!h.auto.reading && asked(&io, WORK) == 1);
        now.store(T + 60, Ordering::SeqCst);
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (2, 2));
        // The other way round.
        now.store(T + 119, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (2, 2));
        now.store(T + 120, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (3, 3));
    }

    /// Rule 1410: a busy answer holds that account alone for ten minutes, against the popover and the automatic switch.
    #[test]
    fn a_busy_answer_holds_an_account_for_ten_minutes() {
        let (mut h, io, seen, now) = timed_hub(true);
        fail(&io, WORK, Failure::Busy);
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 1));
        now.store(T + 300, Ordering::SeqCst);
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 2));
        now.store(T + 599, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 3));
        now.store(T + 600, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!(asked(&io, WORK), 2);
    }

    /// Rule 1410: closed, no call at all; open, one account at a time, never the one in use, and each again only after
    /// two minutes.
    #[test]
    fn the_others_are_asked_only_while_the_popover_is_open_one_at_a_time() {
        let (mut h, io, seen, now) = timed_hub(false);
        h.limits_opened(CLAUDE);
        h.limits_step(CLAUDE, false);
        h.limits_step("agy", true);
        h.limits_step("codex", true);
        assert!(h.limits.asking.is_none(), "closed, or one account alone");
        h.limits_step(CLAUDE, true);
        h.limits_step(CLAUDE, true);
        assert_eq!(h.limits.asking, Some(claude_key(WORK)));
        assert_eq!(settle(&mut h, &seen), [Effect::Limits]);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 0));
        // Closed after the first answer: the run stops there.
        h.limits_step(CLAUDE, false);
        assert!(h.limits.asking.is_none());
        h.limits_step(CLAUDE, true);
        settle(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 1));
        assert_eq!(asked(&io, DEFAULT_ID), 0);
        // Left open.
        now.store(T + EVERY_S - 1, Ordering::SeqCst);
        h.limits_step(CLAUDE, true);
        assert!(h.limits.asking.is_none());
        now.store(T + EVERY_S, Ordering::SeqCst);
        h.limits_step(CLAUDE, true);
        assert!(h.limits.asking.is_some());
        settle(&mut h, &seen);
        assert_eq!(asked(&io, WORK), 2);
    }

    /// Rule 1666: an account the automatic switch may not ask yet keeps what was last read of it, and a failed try
    /// keeps the popover's last reading with its own time.
    #[test]
    fn an_account_skipped_by_its_pace_keeps_its_reading() {
        let (mut h, io, seen, now) = timed_hub(true);
        open_round(&mut h, &seen);
        now.store(T + 10, Ordering::SeqCst);
        assert_eq!(h.auto_step(true), Effect::Nothing);
        assert!(!h.auto.reading, "none is due: no worker");
        let read = h.auto.readings.get(WORK).and_then(|r| r.five_hour);
        assert_eq!(read, Some(10));
        fail(&io, WORK, Failure::Network);
        now.store(T + 200, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!(asked(&io, WORK), 2);
        assert_eq!(kept_at(&h, WORK), Some(T));
        assert_eq!(kept_at(&h, SIDE), Some(T + 200));
        let why = h.limits.failed.get(&claude_key(WORK));
        assert_eq!(why.map(|(u, _)| u.failure), Some(Failure::Network));
    }

    /// Rule 1666: an account whose last try failed is tried last, whoever asked it: the popover, or the source of the
    /// account in use before a switch.
    #[test]
    fn a_failed_try_takes_an_old_reading_from_the_automatic_switch() {
        let (mut h, io, seen, now) = timed_hub(true);
        open_round(&mut h, &seen);
        assert!(h.auto.readings.contains_key(WORK));
        fail(&io, WORK, Failure::Refused);
        now.store(T + 200, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (2, 2));
        assert!(!h.auto.readings.contains_key(WORK));
        assert_eq!(kept_at(&h, WORK), Some(T), "the popover still has it");
        h.limit_seen(false, false, false);
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!(h.store().active_id(CLAUDE), SIDE);

        let (mut h, _io, seen, _) = timed_hub(false);
        open_round(&mut h, &seen);
        let none = || Pacer::default().held(0);
        h.switch(CLAUDE, WORK);
        assert!(h.limits_moved(CLAUDE, none(), None).is_some());
        assert!(h.auto.readings.contains_key(WORK));
        h.switch(CLAUDE, SIDE);
        assert!(
            h.limits_moved(CLAUDE, none(), Some(Failure::Busy))
                .is_some()
        );
        assert!(!h.auto.readings.contains_key(WORK));
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// Two rows with one login are one account to the endpoint: only the first is asked, and none when it is the one
    /// in use.
    #[test]
    fn two_rows_with_one_login_are_asked_once() {
        for same in ["Work@company.com", "Name@example.com"] {
            let (mut h, io, seen) = hub();
            io.set_read(CLAUDE, SIDE, same, "Pro");
            h.start();
            settle(&mut h, &seen);
            open_round(&mut h, &seen);
            assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (1, 0), "{same}");
        }
    }

    /// Rule 1410: a switch gives the account left behind the pace of the source that asked it, and that source the pace
    /// and the last reading of the account in use now.
    #[test]
    fn a_switch_hands_the_pace_over_both_ways() {
        let (mut h, io, seen, now) = timed_hub(false);
        open_round(&mut h, &seen);
        now.store(T + 20, Ordering::SeqCst);
        assert_eq!(h.switch(CLAUDE, WORK), Effect::Switched(CLAUDE));
        settle(&mut h, &seen);
        // The default account was asked 10 s ago and was busy, on the source's own clock.
        let mut source = Pacer::default();
        source.claim(500, None);
        source.tried(500, Err(Failure::Busy));
        let moved = h
            .limits_moved(CLAUDE, source.held(510), Some(Failure::Busy))
            .expect("another account");
        assert_eq!(moved.kept.as_ref().map(|k| k.at), Some(T));
        assert_eq!(moved.failed, None);
        let mut source = Pacer::from_held(moved.held, 0, EVERY_S);
        source.now_please(0);
        assert!(!source.due(39, None) && source.due(40, None));
        assert!(
            h.limits_moved(CLAUDE, source.held(0), None).is_none(),
            "the same account"
        );
        now.store(T + 609, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!(asked(&io, DEFAULT_ID), 0, "its back-off went with it");
        assert_eq!(asked(&io, WORK), 1, "in use now");
        now.store(T + 610, Ordering::SeqCst);
        open_round(&mut h, &seen);
        assert_eq!(asked(&io, DEFAULT_ID), 1);
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// Rule 1536: an answer that comes between the removal of the account in use and the source's own switch is the
    /// removed account's, never kept as the new one's.
    #[test]
    fn an_answer_after_a_removal_is_not_the_new_accounts() {
        let (mut h, _io, seen, _) = timed_hub(false);
        let none = || Pacer::default().held(0);
        let used = || AccountUse::Claude(Report::default());
        h.switch(CLAUDE, WORK);
        settle(&mut h, &seen);
        assert!(h.limits_moved(CLAUDE, none(), None).is_some());
        h.limits_seen(CLAUDE, used(), T);
        assert_eq!(kept_at(&h, WORK), Some(T));
        assert_eq!(h.remove(CLAUDE, WORK), Effect::Removed(CLAUDE, true));
        assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID);
        h.limits_seen(CLAUDE, used(), T);
        assert_eq!(kept_at(&h, DEFAULT_ID), None);
        assert!(!h.auto.readings.contains_key(DEFAULT_ID));
        assert!(h.limits_moved(CLAUDE, none(), None).is_some());
        h.limits_seen(CLAUDE, used(), T);
        assert_eq!(kept_at(&h, DEFAULT_ID), Some(T));
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// Between a removal and the source's own switch the source still has the removed account's numbers: they are never
    /// drawn as the new account's, nor why its last try failed.
    #[test]
    fn after_a_removal_the_old_numbers_are_not_the_new_accounts() {
        let (mut h, _io, seen, _) = timed_hub(false);
        let none = || Pacer::default().held(0);
        h.switch(CLAUDE, WORK);
        settle(&mut h, &seen);
        assert!(h.limits_moved(CLAUDE, none(), None).is_some());
        let old = usage(T, Some(26.0));
        let busy = Some(Unread {
            failure: Failure::Busy,
            gone: false,
        });
        assert_eq!(weeks(&mut h, CLAUDE, &old, false)[1].0, "26% used");
        assert_eq!(h.remove(CLAUDE, WORK), Effect::Removed(CLAUDE, true));
        assert_eq!(h.store().active_id(CLAUDE), DEFAULT_ID);
        assert_eq!(weeks(&mut h, CLAUDE, &old, false)[0].1, "Asking");
        assert_eq!(h.limits_of_all(CLAUDE, &old, busy)[0].failed, None);
        assert!(h.limits_moved(CLAUDE, none(), None).is_some());
        assert_eq!(weeks(&mut h, CLAUDE, &old, false)[0].0, "26% used");
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// Rule 1410: an account that came into use while it was asked gives its source the pace that answer ends with.
    #[test]
    fn an_answer_under_way_at_a_switch_goes_to_the_source() {
        let (mut h, io, seen, _) = timed_hub(false);
        fail(&io, WORK, Failure::Busy);
        h.limits_opened(CLAUDE);
        h.limits_step(CLAUDE, true);
        assert_eq!(h.limits.asking, Some(claude_key(WORK)));
        h.switch(CLAUDE, WORK);
        let moved = h
            .limits_moved(CLAUDE, Pacer::default().held(0), None)
            .expect("another account");
        assert!(moved.failed.is_none(), "not known yet");
        assert!(settle(&mut h, &seen).contains(&Effect::LimitsInUse(CLAUDE)));
        let known = h.limits_known(CLAUDE);
        assert_eq!(known.failed, Some((Failure::Busy, T + 600)));
        let source = Pacer::from_held(known.held, 0, EVERY_S);
        assert!(!source.due(599, None) && source.due(600, None));
        crate::accounts::set_active_dir(CLAUDE, None);
    }

    /// What each account's limits are drawn from: the source's own reading for the account in use, the last one kept
    /// for the others, with why there is none.
    #[test]
    fn every_account_gives_its_own_limits_and_state() {
        let (mut h, io, seen, now) = timed_hub(false);
        let active = AiUsage {
            limits: vec![NamedLimit::pct(
                None,
                Window::FiveHour,
                "5-hour",
                55.0,
                Some(T + 60),
            )],
            at: Some(T),
            ..AiUsage::default()
        };
        let all = h.limits_of_all(CLAUDE, &active, None);
        let names: Vec<&str> = all.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "name@example.com",
                "work@company.com",
                "side.project@example.com"
            ]
        );
        assert_eq!(all.iter().position(|w| w.in_use), Some(0));
        assert_eq!((all[0].at, all[0].used[0].used), (Some(T), Some(55.0)));
        assert!(all[1].at.is_none() && all[1].used.is_empty() && !all[1].signed_out);
        assert!(h.limits_of_all("codex", &active, None).is_empty(), "one");
        assert!(h.limits_of_all("agy", &active, None).is_empty());

        io.use_fails.lock().unwrap().push((
            (CLAUDE.into(), SIDE.into()),
            Unread {
                failure: Failure::NoLogin,
                gone: true,
            },
        ));
        open_round(&mut h, &seen);
        let all = h.limits_of_all(CLAUDE, &active, None);
        assert_eq!((all[1].at, all[1].used[0].used), (Some(T), Some(10.0)));
        assert_eq!(all[1].used.len(), 2);
        assert!(all[2].signed_out && all[2].used.is_empty());

        // A check of the Accounts page counts until a later reading says otherwise.
        let out = |t| (Status::SignedOut, Some(t));
        h.status.insert(claude_key(WORK), out(T));
        assert!(!h.limits_of_all(CLAUDE, &active, None)[1].signed_out);
        h.status.insert(claude_key(WORK), out(T + 1));
        assert!(h.limits_of_all(CLAUDE, &active, None)[1].signed_out);

        // The source has nothing of the account in use: its last kept reading, with the failure.
        let kept = |five| {
            AccountUse::Claude(Report {
                five_hour: Some(crate::usage_feed::Limit {
                    used: five,
                    resets_at: T + 600,
                }),
                ..Report::default()
            })
        };
        h.limits_seen(CLAUDE, kept(33.0), T);
        let why = Unread {
            failure: Failure::Busy,
            gone: false,
        };
        let first = |h: &AccountsHub, u: &AiUsage| h.limits_of_all(CLAUDE, u, Some(why)).remove(0);
        let w = first(&h, &AiUsage::default());
        assert_eq!((w.at, w.used[0].used), (Some(T), Some(33.0)));
        assert_eq!(w.failed, Some(why));
        // It has a reading and leaves out a limit that has reset: the row stays; one it never gave is not made up.
        let bare = AiUsage {
            at: Some(T),
            ..AiUsage::default()
        };
        assert!(first(&h, &bare).used.is_empty());
        now.store(T + 600, Ordering::SeqCst);
        assert_eq!(first(&h, &bare).used.len(), 1);
    }

    /// The rows with a login already shown say so, and a reading of another login is not this account's.
    #[test]
    fn a_twin_is_named_and_a_reading_of_another_login_is_left_out() {
        let (mut h, _io, seen, _) = timed_hub(false);
        open_round(&mut h, &seen);
        let read = |id: &str, email: &str| AccountsMsg::Read {
            ai: CLAUDE,
            id: id.into(),
            read: AccountRead {
                email: Email::new(email),
                plan: None,
                login: true,
            },
        };
        h.on_msg(read(WORK, "other@example.com"));
        h.on_msg(read(SIDE, "Name@example.com"));
        let all = h.limits_of_all(CLAUDE, &AiUsage::default(), None);
        assert_eq!((all[1].at, all[1].used.len()), (None, 0));
        let same: Vec<bool> = all.iter().map(|w| w.same_login).collect();
        assert_eq!(same, [false, false, true]);
    }

    /// On a Mac another Claude account's login may be in the keychain: no block, rather than a false "Signed out".
    #[test]
    fn a_mac_claude_draws_no_block() {
        let (mut h, io, seen, _) = timed_hub(false);
        assert_eq!(h.limits_of_all(CLAUDE, &AiUsage::default(), None).len(), 3);
        io.hides_others.lock().unwrap().push(CLAUDE);
        assert!(
            h.limits_of_all(CLAUDE, &AiUsage::default(), None)
                .is_empty()
        );
        open_round(&mut h, &seen);
        assert_eq!((asked(&io, WORK), asked(&io, SIDE)), (0, 0));
    }

    /// Another login took an account's place: the old one's reading goes, also one still under way.
    #[test]
    fn a_changed_login_drops_the_old_reading() {
        let (mut h, _io, seen, _) = timed_hub(false);
        open_round(&mut h, &seen);
        assert_eq!(kept_at(&h, WORK), Some(T));
        h.on_msg(AccountsMsg::Read {
            ai: CLAUDE,
            id: WORK.into(),
            read: AccountRead {
                email: Email::new("other@example.com"),
                plan: None,
                login: true,
            },
        });
        h.limits_opened(CLAUDE);
        assert_eq!(kept_at(&h, WORK), None);
        assert!(kept_at(&h, SIDE).is_some());
        h.on_msg(AccountsMsg::Limits(UseAnswer {
            ai: CLAUDE,
            id: WORK.into(),
            email: Email::new("work@company.com"),
            result: Ok(AccountUse::Claude(Report::default())),
        }));
        assert_eq!(kept_at(&h, WORK), None);
    }

    /// Rules 1665 and 1732: a clock that steps back never holds the live-login watch for longer than its interval, nor
    /// keeps it fast for longer than its time after a switch.
    #[test]
    fn a_clock_that_steps_back_never_holds_the_watch() {
        let now = Arc::new(AtomicI64::new(1_000_000));
        let n = Arc::clone(&now);
        let (h, io, seen) = hub();
        let mut h = h.with_clock(Arc::new(move || n.load(Ordering::SeqCst)));
        h.set_live(true);
        h.start();
        settle(&mut h, &seen);
        let looks = |io: &FakeIo| {
            io.calls()
                .iter()
                .filter(|c| c.starts_with("watch claude"))
                .count()
        };
        h.watch_fast_until = 1_000_000 + WATCH_AFTER_SWITCH_S;
        h.live_tick();
        settle(&mut h, &seen);
        assert_eq!(looks(&io), 1);
        now.fetch_sub(3_600, Ordering::SeqCst);
        h.live_tick();
        assert!(!h.watching, "a step back looks at nothing by itself");
        assert_eq!(
            h.watch_fast_until,
            now.load(Ordering::SeqCst) + WATCH_AFTER_SWITCH_S
        );
        now.fetch_add(WATCH_S, Ordering::SeqCst);
        h.live_tick();
        assert!(h.watching, "one interval later it looks again");
        settle(&mut h, &seen);
        assert_eq!(looks(&io), 2);
        crate::accounts::set_active_dir("claude", None);
    }

    /// Rule 1666: right after a switch, the old login's calls still under way say it is at its limit. That is not the
    /// new account's limit: no second switch, no "All accounts are at their limit".
    #[test]
    fn the_old_logins_limit_right_after_a_switch_is_not_the_new_ones() {
        let now = Arc::new(std::sync::atomic::AtomicI64::new(1_000_000));
        let io = Arc::new(FakeIo::sample(PathBuf::from("prof")));
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let s = Arc::clone(&seen);
        let post: Post = Arc::new(move |m| s.lock().unwrap().push(m));
        let n = Arc::clone(&now);
        let mut h = AccountsHub::new(io.clone(), post).with_clock(Arc::new(move || {
            n.load(std::sync::atomic::Ordering::SeqCst)
        }));
        h.set_relay(Some(crate::claude_relay::env_for(RELAY_URL)));
        h.start();
        settle(&mut h, &seen);
        signed_in_all(&mut h);
        for id in [DEFAULT_ID, "3fa9c2d1", "5be0a7c4"] {
            io.usages.lock().unwrap().push((
                id.into(),
                Reading {
                    five_hour: Some(10),
                    weekly: Some(10),
                    ..Reading::default()
                },
            ));
        }
        h.limit_seen(false, false, false);
        h.auto_step(true);
        settle(&mut h, &seen);
        h.auto_step(true);
        settle(&mut h, &seen);
        assert_eq!(h.store().active_id("claude"), "3fa9c2d1");
        // Within the settle time the old login's calls still end at the limit; then the cool-down passes.
        now.fetch_add(10, std::sync::atomic::Ordering::SeqCst);
        h.limit_seen(false, false, false);
        h.usage_seen(
            Reading {
                five_hour: Some(100),
                weekly: Some(100),
                ..Reading::default()
            },
            Some(false),
        );
        now.fetch_add(
            crate::auto_switch::COOL_DOWN_S,
            std::sync::atomic::Ordering::SeqCst,
        );
        for _ in 0..3 {
            let e = h.auto_step(true);
            settle(&mut h, &seen);
            assert_eq!(e, Effect::Nothing);
        }
        assert_eq!(
            h.store().active_id("claude"),
            "3fa9c2d1",
            "no second switch"
        );
        crate::accounts::set_active_dir("claude", None);
    }
}
