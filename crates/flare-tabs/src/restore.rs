//! SavedTabs, parse_tabs, plan_restore, peek_state, settle_restore, SessionLookup (Task 13).
//!
//! Sources: PT/src/main/{tabsStore,planRestore}.ts, PT/src/renderer/src/lib/restorePlan.ts.
//! The restore never types into a shell: a resume travels as the startup command (`Spawn::resume`).

use crate::tabs::{MachineTag, Pending, Tab, TabKind, TabState};
use flare_agent::kinds::{AGY_RESUME, AgentKind, CLAUDE_NEW, CODEX_RESUME};
use flare_agent::resume::real_folder;
use flare_agent::signal::is_session_id;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Most tabs a saved strip keeps: a sanity cap on a hand-edited or damaged file, far above what anyone
/// opens (nothing in the strip or the model limits the tabs, so a lower cap lost tabs 51 and up, with
/// their resumes, at the next launch: review #11).
pub const MAX_TABS: usize = 500;

/// The `session` a saved Claude tab holds when its Claude never named a session: nothing was sent in it, so there is
/// nothing to resume and it comes back as a new blank Claude (rule 1286).
pub const SESSION_NEW: &str = "new";

/// The longest machine id or host tab id a saved remote tab keeps.
const REMOTE_ID_MAX: usize = 128;

/// One saved tab: its folder and the resumable agent it hosted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedTab {
    /// The name the user gave the tab (2026-12-26), as [`tab_name`] keeps it. None: its automatic name.
    pub name: Option<String>,
    pub cwd: String,
    pub agent: Option<AgentKind>,
    /// Some for a remote tab (remote sessions PR 3): `cwd` is then the host's folder, and `agent` is the agent its host
    /// last named, kept for the tab's icon only (rule 1390): the host owns the session and its resume, so nothing here
    /// ever resumes it, and its host's first status corrects it.
    pub remote: Option<SavedRemote>,
    /// A local Claude tab only (rule 1286): the Claude session its hooks (or its resume) named, a lower-case UUID, or
    /// [`SESSION_NEW`] when its Claude never named one because nothing was sent. None: not known (a file from before
    /// the key, or a Flare whose hooks are off); the restore then hands it the folder's newest free session.
    pub session: Option<String>,
    /// A local tab only (rule 1542): the extra accounts its shell ran under, as (ai, id) pairs (`claude`, `codex`; an
    /// 8 hex character id). Empty: the default accounts, and the key is left out of the file.
    pub accounts: Vec<(String, String)>,
    /// A local Claude or Codex tab shown as a chat, not as a terminal. The key is `"view":"chat"`; anything else, and no
    /// key, is a terminal. An older Flare does not know the key and resumes the agent in the terminal.
    pub chat: bool,
}

/// What a chat tab talks to: the chat's own facts, since no agent runs under the tab's shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatTab {
    pub agent: AgentKind,
    /// The session (Claude) or thread (Codex) of the chat, a lower-case UUID. None: nothing was sent yet.
    pub session: Option<String>,
}

/// The word a chat tab saves under `view`.
const VIEW_CHAT: &str = "chat";

/// Whether a chat can talk to this agent.
pub fn can_chat(agent: AgentKind) -> bool {
    match agent {
        AgentKind::Claude => true,
        AgentKind::Codex => true,
        AgentKind::Agy => false,
    }
}

/// The longest name a tab keeps, in characters.
pub const NAME_MAX: usize = 80;

/// A tab's name as it is kept: one line, no control characters, no space around it, at most [`NAME_MAX`] characters.
/// None for an empty one: the tab has its automatic name.
pub fn tab_name(typed: &str) -> Option<String> {
    let line: String = typed
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let name: String = line.trim().chars().take(NAME_MAX).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

/// `,"name":".."` for a tab the user named; nothing for its automatic name.
fn name_key(name: Option<&str>) -> String {
    name.and_then(tab_name)
        .map(|n| format!(r#","name":{}"#, Value::String(n)))
        .unwrap_or_default()
}

/// The AIs whose account a tab can keep (rule 1542).
pub const ACCOUNT_AIS: [&str; 2] = [ACCOUNT_CLAUDE, ACCOUNT_CODEX];
const ACCOUNT_CLAUDE: &str = "claude";
const ACCOUNT_CODEX: &str = "codex";

/// Whether `id` names an extra account: 8 lower-case hex characters (as `flare_settings::accounts::valid_id`).
fn extra_account_id(id: &str) -> bool {
    id.len() == 8 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A saved tab's `accounts` object (rule 1542): `{"claude":"<id>","codex":"<id>"}`. Anything not shaped right is
/// dropped alone: the tab then runs under the default account, never another.
fn parse_accounts(v: Option<&Value>) -> Vec<(String, String)> {
    let Some(o) = v.and_then(Value::as_object) else {
        return Vec::new();
    };
    ACCOUNT_AIS
        .iter()
        .filter_map(|ai| {
            let id = o.get(*ai)?.as_str()?;
            extra_account_id(id).then(|| ((*ai).to_string(), id.to_string()))
        })
        .collect()
}

/// `,"accounts":{..}` for a local tab under an extra account; nothing for the default accounts (rule 1542).
fn accounts_key(accounts: &[(String, String)]) -> String {
    let kept: Vec<String> = ACCOUNT_AIS
        .iter()
        .filter_map(|ai| {
            accounts
                .iter()
                .find(|(a, id)| a == ai && extra_account_id(id))
                .map(|(a, id)| format!(r#""{a}":"{id}""#))
        })
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        format!(r#","accounts":{{{}}}"#, kept.join(","))
    }
}

/// The `session` a saved tab may hold: a lower-case UUID or [`SESSION_NEW`]; anything else reads as None.
pub fn saved_session(s: &str) -> Option<String> {
    (s == SESSION_NEW || is_session_id(s)).then(|| s.to_string())
}

/// A remote tab as `tabs.json` keeps it: `remote: {machine, host_tab, last_seq, open_id}`.
#[derive(Clone, Debug, Eq)]
pub struct SavedRemote {
    /// The machine's id in `machines.json`.
    pub machine: String,
    /// The host's id of the tab, once the host opened it: the restore attaches to it again (rule 288). None: the host
    /// never answered, and the restore opens a new one in the folder.
    pub host_tab: Option<String>,
    /// The host's output number the tab had read.
    pub last_seq: u64,
    /// The tab's `remote.open` id (rules 1210, 1307): after the host's Flare restarted, the tab finds its session by
    /// it. None: a tab saved before the key (it ends once its host tab is gone, as before).
    pub open_id: Option<String>,
}

/// `last_seq` is no reason to write `tabs.json` again (it moves with every poll): it is written whenever the file is.
impl PartialEq for SavedRemote {
    fn eq(&self, other: &Self) -> bool {
        self.machine == other.machine
            && self.host_tab == other.host_tab
            && self.open_id == other.open_id
    }
}

/// An id the file may hold: printable, short, no space or control character.
fn remote_id(v: Option<&Value>) -> Option<String> {
    let s = v?.as_str()?;
    let ok = !s.is_empty()
        && s.len() <= REMOTE_ID_MAX
        && s.chars()
            .all(|c| c.is_ascii_graphic() || (!c.is_ascii() && !c.is_control()));
    ok.then(|| s.to_string())
}

/// The `remote` object of a saved tab; anything not shaped right reads as None (rule 40), so the tab comes back as
/// a local one in that folder if the folder is here, and is dropped if it is not.
fn parse_remote(v: Option<&Value>) -> Option<SavedRemote> {
    let o = v?.as_object()?;
    let machine = remote_id(o.get("machine"))?;
    let host_tab = match o.get("host_tab") {
        None | Some(Value::Null) => None,
        Some(t) => Some(remote_id(Some(t))?),
    };
    let last_seq = match o.get("last_seq") {
        None | Some(Value::Null) => 0,
        Some(n) => n.as_u64()?,
    };
    // A bad open id is dropped alone (rule 40): the tab still attaches to its host tab, it only cannot find it again.
    let open_id = o
        .get("open_id")
        .and_then(Value::as_str)
        .filter(|s| valid_open_id(s))
        .map(str::to_string);
    Some(SavedRemote {
        machine,
        host_tab,
        last_seq,
        open_id,
    })
}

/// Most hidden sessions one machine holds (rule 1302, Max 2026-11-19): a 51st `remote.open` is refused, and a saved
/// file keeps no more.
pub const MAX_HIDDEN: usize = 50;

/// The longest opener name a hidden session keeps: a machine name, so the same limit `remote.hello` checks
/// (`flare_ctl::session::MAX_MACHINE_NAME`; the flare crate asserts they match). Rule 1306.
pub const MAX_OPENER_NAME: usize = 256;

/// The opener's name when it named none, or a name no check passes (rule 1306).
pub const OPENER_UNNAMED: &str = "another computer";

/// An opener name as every path checks it (rule 1306): trimmed, not empty, at most [`MAX_OPENER_NAME`] characters
/// and no control character. Used when a session opens, when its opener names itself again, and at restore.
pub fn valid_opener(name: &str) -> Option<&str> {
    let s = name.trim();
    (!s.is_empty() && s.chars().count() <= MAX_OPENER_NAME && !s.chars().any(char::is_control))
        .then_some(s)
}

/// A hidden session as `tabs.json` keeps it (rule 1302): a local session this machine runs for another machine's
/// Flare, never shown in the strip. Written as a tab with `hidden: {opener, open_id, cols, rows}` after the strip's
/// tabs, so an older Flare reads it as a local tab (rule 40).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedHidden {
    pub cwd: String,
    pub agent: Option<AgentKind>,
    /// As [`SavedTab::session`] (rule 1286).
    pub session: Option<String>,
    /// The machine that opened it, as its link named itself ("another computer" when it named none).
    pub opener: String,
    /// The opener's `open_id` (rule 1210), when it sent one.
    pub open_id: Option<String>,
    /// The opener's last size, so a restored session comes back at it and never at this window's size.
    pub size: Option<(u16, u16)>,
    /// As [`SavedTab::accounts`]: a session that is in an account's own folder resumes under that account only.
    pub accounts: Vec<(String, String)>,
}

/// The opener name the file holds, or [`OPENER_UNNAMED`] when it holds none [`valid_opener`] passes.
fn opener_name(v: Option<&Value>) -> String {
    v.and_then(Value::as_str)
        .and_then(valid_opener)
        .unwrap_or(OPENER_UNNAMED)
        .to_string()
}

/// An `open_id` as rule 1210 checks it: 1 to 64 ASCII letters, digits, `-` or `_`.
pub fn valid_open_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What a saved tab's `hidden` object holds: the opener, the open id and the size.
type HiddenKey = (String, Option<String>, Option<(u16, u16)>);

/// The `hidden` key of a saved tab. None only when the key is missing or null (a file from before rule 1302, rule
/// 40). Any other value is a hidden session, and it never comes back as a strip tab (rule 1306): a part that is not
/// shaped right reads as unknown (the opener as [`OPENER_UNNAMED`], no open id, no size).
fn parse_hidden(v: Option<&Value>) -> Option<HiddenKey> {
    let v = v.filter(|v| !v.is_null())?;
    let empty = serde_json::Map::new();
    let o = v.as_object().unwrap_or(&empty);
    let opener = opener_name(o.get("opener"));
    let open_id = o
        .get("open_id")
        .and_then(Value::as_str)
        .filter(|s| valid_open_id(s))
        .map(str::to_string);
    let dim = |k: &str| {
        o.get(k)
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n > 0)
    };
    let size = dim("cols").zip(dim("rows"));
    Some((opener, open_id, size))
}

/// The strip as `tabs.json` holds it, and the hidden sessions (rule 1302) the file keeps after it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SavedTabs {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    /// Never part of the strip: `active` counts `tabs` only.
    pub hidden: Vec<SavedHidden>,
}

impl SavedTabs {
    /// Every tab a terminal again: for a Flare that has no chat, or whose Chat setting is off.
    pub fn all_terminal(&mut self) {
        for t in &mut self.tabs {
            t.chat = false;
        }
    }
}

/// Defensive reader: anything not shaped right is an empty strip, never a crash.
pub fn parse_tabs(raw: &str) -> SavedTabs {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return SavedTabs::default();
    };
    let Some(list) = v.get("tabs").and_then(Value::as_array) else {
        return SavedTabs::default();
    };
    let mut hidden: Vec<SavedHidden> = Vec::new();
    // `active` indexes the well-shaped entries, hidden sessions included (they are written after the strip): each strip
    // tab's index among them, so a hidden one never shifts the front.
    let mut kept = 0usize;
    let mut at_of: Vec<usize> = Vec::new();
    let tabs: Vec<SavedTab> = list
        .iter()
        .filter_map(|e| {
            let cwd = e.get("cwd")?.as_str()?;
            if cwd.is_empty() {
                return None;
            }
            let at = kept;
            kept += 1;
            let remote = parse_remote(e.get("remote"));
            // A hidden session (rule 1302) is never a strip tab: it goes to its own list (rule 1306). Only a
            // well-shaped remote tab (it runs on another machine) is never hidden.
            if remote.is_none()
                && let Some((opener, open_id, size)) = parse_hidden(e.get("hidden"))
            {
                if hidden.len() < MAX_HIDDEN {
                    let agent = e
                        .get("agent")
                        .and_then(Value::as_str)
                        .and_then(AgentKind::parse);
                    let session = e
                        .get("session")
                        .and_then(Value::as_str)
                        .and_then(saved_session)
                        .filter(|_| agent == Some(AgentKind::Claude));
                    hidden.push(SavedHidden {
                        cwd: cwd.to_string(),
                        agent,
                        session,
                        opener,
                        open_id,
                        size,
                        accounts: parse_accounts(e.get("accounts")),
                    });
                }
                return None;
            }
            at_of.push(at);
            // A remote tab's agent is read for its icon only (rule 1390): `plan_restore_with` never resumes it, since
            // the host owns its session. A remote that no longer reads well makes a local shell, never a local agent:
            // its agent and folder are the host's, so resuming it here would start the wrong agent in the wrong place.
            let broken_remote = remote.is_none() && e.get("remote").is_some_and(|r| !r.is_null());
            let agent = e
                .get("agent")
                .and_then(Value::as_str)
                .and_then(AgentKind::parse)
                .filter(|_| !broken_remote);
            let chat = remote.is_none()
                && agent.is_some_and(can_chat)
                && e.get("view").and_then(Value::as_str) == Some(VIEW_CHAT);
            // Only a local Claude tab keeps its session (rule 1286), and a chat, which knows its own; a file from before
            // the key has none.
            let session = e
                .get("session")
                .and_then(Value::as_str)
                .and_then(saved_session)
                .filter(|_| remote.is_none() && (chat || agent == Some(AgentKind::Claude)));
            // Only a local tab keeps its accounts (rule 1542): a remote one runs on its host.
            let accounts = if remote.is_none() {
                parse_accounts(e.get("accounts"))
            } else {
                Vec::new()
            };
            Some(SavedTab {
                chat,
                name: e.get("name").and_then(Value::as_str).and_then(tab_name),
                accounts,
                cwd: cwd.to_string(),
                agent,
                remote,
                session,
            })
        })
        .collect();
    let mut tabs = tabs;
    tabs.truncate(MAX_TABS);
    let active = v
        .get("active")
        .and_then(Value::as_f64)
        .filter(|a| a.fract() == 0.0 && *a >= 0.0 && *a < kept as f64)
        .and_then(|a| at_of.iter().take(tabs.len()).position(|&i| i == a as usize))
        .unwrap_or(0);
    SavedTabs {
        tabs,
        active,
        hidden,
    }
}

/// `{"tabs":[{"cwd":..,"agent":..,"session":..}],"active":n}`; the agent key is left out for a plain shell, the session
/// key for any tab but a local Claude tab whose session is known (rule 1286). A remote tab is
/// `{"cwd":..,"agent":..,"remote":{"machine":..,"host_tab":..,"last_seq":n,"open_id":..}}` (`agent` for its icon only,
/// rule 1390, left out with none; `host_tab` left out until the host answered, `open_id` for a tab that has none).
/// A chat tab also has `"view":"chat"`. `name` is last, for any tab the user named.
pub fn tabs_json(s: &SavedTabs) -> String {
    // Written by hand: the key order (cwd, agent, session; tabs, then active) is part of the file shape.
    let quote = |t: &str| Value::String(t.to_string()).to_string();
    let tabs: Vec<String> = s
        .tabs
        .iter()
        .map(|t| match (&t.remote, t.agent) {
            (Some(r), agent) => {
                let agent = agent
                    .map(|a| format!(r#","agent":{}"#, quote(a.as_str())))
                    .unwrap_or_default();
                let host = r
                    .host_tab
                    .as_deref()
                    .map(|h| format!(r#","host_tab":{}"#, quote(h)))
                    .unwrap_or_default();
                let open_id = r
                    .open_id
                    .as_deref()
                    .map(|o| format!(r#","open_id":{}"#, quote(o)))
                    .unwrap_or_default();
                format!(
                    r#"{{"cwd":{}{agent},"remote":{{"machine":{}{},"last_seq":{}{}}}{}}}"#,
                    quote(&t.cwd),
                    quote(&r.machine),
                    host,
                    r.last_seq,
                    open_id,
                    name_key(t.name.as_deref())
                )
            }
            (None, Some(a)) => {
                let session = t
                    .session
                    .as_deref()
                    .filter(|_| t.chat || a == AgentKind::Claude)
                    .and_then(saved_session)
                    .map(|s| format!(r#","session":{}"#, quote(&s)))
                    .unwrap_or_default();
                let view = if t.chat && can_chat(a) {
                    format!(r#","view":{}"#, quote(VIEW_CHAT))
                } else {
                    String::new()
                };
                format!(
                    r#"{{"cwd":{},"agent":{}{}{}{}{}}}"#,
                    quote(&t.cwd),
                    quote(a.as_str()),
                    session,
                    accounts_key(&t.accounts),
                    view,
                    name_key(t.name.as_deref())
                )
            }
            (None, None) => format!(
                r#"{{"cwd":{}{}{}}}"#,
                quote(&t.cwd),
                accounts_key(&t.accounts),
                name_key(t.name.as_deref())
            ),
        })
        .chain(s.hidden.iter().take(MAX_HIDDEN).map(|h| {
            // Rule 1302: the agent and session keys as a local tab writes them, so an older Flare reads it as one.
            let agent = h
                .agent
                .map(|a| format!(r#","agent":{}"#, quote(a.as_str())))
                .unwrap_or_default();
            let session = h
                .session
                .as_deref()
                .filter(|_| h.agent == Some(AgentKind::Claude))
                .and_then(saved_session)
                .map(|s| format!(r#","session":{}"#, quote(&s)))
                .unwrap_or_default();
            let open_id = h
                .open_id
                .as_deref()
                .map(|o| format!(r#","open_id":{}"#, quote(o)))
                .unwrap_or_default();
            let size = h
                .size
                .map(|(c, r)| format!(r#","cols":{c},"rows":{r}"#))
                .unwrap_or_default();
            format!(
                r#"{{"cwd":{}{agent}{session}{},"hidden":{{"opener":{}{open_id}{size}}}}}"#,
                quote(&h.cwd),
                accounts_key(&h.accounts),
                quote(&h.opener),
            )
        }))
        .collect();
    format!(r#"{{"tabs":[{}],"active":{}}}"#, tabs.join(","), s.active)
}

/// A tab that comes back: where, what to resume, and the saved tab it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredTab {
    /// Rule 1542: Some for a saved tab, its own accounts (empty: the default ones); None for a new tab, which gets the
    /// accounts in use now.
    pub accounts: Option<Vec<(String, String)>>,
    pub cwd: String,
    pub resume: Option<String>,
    pub from: Option<usize>,
    /// Some for a remote tab: it attaches to its host session again (rule 288).
    pub remote: Option<SavedRemote>,
    /// Some for a chat tab: its shell starts plain (`resume` is None), since the chat is the session's one writer.
    pub chat: Option<ChatTab>,
}

/// A hidden session that comes back (rule 1302): hidden, never a strip tab, resumed as a local tab is (rule 1286).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoredHidden {
    pub cwd: String,
    pub resume: Option<String>,
    pub opener: String,
    pub open_id: Option<String>,
    pub size: Option<(u16, u16)>,
    /// The accounts it runs under again; `None` (none were saved): those in use now.
    pub accounts: Option<Vec<(String, String)>>,
}

/// What the restore decided.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Restored {
    pub tabs: Vec<RestoredTab>,
    pub active: usize,
    /// The hidden sessions that come back, after the strip.
    pub hidden: Vec<RestoredHidden>,
}

/// The HOOK POINT for agent resume (M6): the Claude session ids of a folder, newest first.
/// M3 ships `NoSessions`; M6 swaps in the reader of Claude's transcript store.
pub trait SessionLookup: Send + Sync {
    fn sessions(&self, cwd: &str) -> Vec<String>;

    /// BLOCKING (the restore worker): whether session `id` of `cwd` can be resumed, its transcript there holding a
    /// message the user sent (rule 1286). By default: the folder's lookup lists it.
    fn used(&self, cwd: &str, id: &str) -> bool {
        self.sessions(cwd).iter().any(|s| s == id)
    }

    /// BLOCKING (the restore worker): [`SessionLookup::used`] for a tab of the Claude account `account` (rule 1542):
    /// `None` for the default account, else an extra account's 8-hex id. Every account shares the user's own store of
    /// conversations (rule 1543), so by default it is the same question.
    fn used_in(&self, cwd: &str, id: &str, account: Option<&str>) -> bool {
        let _ = account;
        self.used(cwd, id)
    }
}

/// The M3 lookup: no sessions, so every Claude tab comes back as a plain shell.
pub struct NoSessions;

impl SessionLookup for NoSessions {
    fn sessions(&self, _cwd: &str) -> Vec<String> {
        Vec::new()
    }
}

/// Security: a folder that is a UNC path or holds a control character is never statted or spawned
/// in on restore (Windows would connect over SMB and could leak the user's NTLM hash). An explicit
/// user action may take a tab there; a restore never does.
/// The test is flare-shells' own (`is_unc`, `has_control`, the rule behind `folder_after_report`),
/// so mixed separators (`\/host/share`, `/\host\share`) and the device forms that reach SMB
/// (`\\?\UNC\`, `\\.\UNC\`) count too. On macOS the same rule (`is_remote`) refuses `//` paths, the
/// autofs mount points (`/net/<host>`, `/Network`) and a `.` or `..` segment.
pub fn is_unsafe_restore_folder(cwd: &str) -> bool {
    flare_shells::cwd::is_remote(cwd) || flare_shells::cwd::has_control(cwd)
}

/// Port of planRestore: drop gone folders, keep the active tab pointing right, hand Claude tabs of
/// one folder their sessions newest first. A session counts as used when the folder's lookup lists it.
pub fn plan_restore(
    saved: &SavedTabs,
    exists: &dyn Fn(&str) -> bool,
    sessions: &dyn Fn(&str) -> Vec<String>,
) -> Restored {
    plan_restore_with(saved, exists, sessions, &|cwd, id| {
        sessions(cwd).iter().any(|s| s == id)
    })
}

/// `plan_restore` with the "was this session used" check made explicit (rule 1286). A Claude tab that saved its
/// session resumes exactly that one when `used` says its transcript holds a user message and no tab before it took it;
/// otherwise (no transcript, nothing sent, or `new`) it starts a new blank Claude ([`CLAUDE_NEW`]), never another
/// session. A Claude tab with no saved session takes the newest session of its folder that no tab saved or took, and a
/// new blank Claude when none is left.
pub fn plan_restore_with(
    saved: &SavedTabs,
    exists: &dyn Fn(&str) -> bool,
    sessions: &dyn Fn(&str) -> Vec<String>,
    used: &dyn Fn(&str, &str) -> bool,
) -> Restored {
    plan_restore_in(saved, exists, sessions, &|cwd, id, account| {
        account.is_none() && used(cwd, id)
    })
}

/// [`plan_restore_with`] with each tab's Claude account (rule 1542): `used` reads the store of the account the tab ran
/// under. Every account shares the user's own store of conversations (rule 1543), so a Claude tab of an extra account
/// with no saved session gets the folder's newest free session as any other tab does.
pub fn plan_restore_in(
    saved: &SavedTabs,
    exists: &dyn Fn(&str) -> bool,
    sessions: &dyn Fn(&str) -> Vec<String>,
    used: &dyn Fn(&str, &str, Option<&str>) -> bool,
) -> Restored {
    let mut tabs: Vec<RestoredTab> = Vec::new();
    let mut active = 0usize;
    // The sessions tabs saved as theirs: a tab without one never takes them (rule 1286).
    // Hidden sessions (rule 1302) name theirs too: a strip tab never takes one.
    let named: HashSet<&str> = saved
        .tabs
        .iter()
        .filter(|t| t.remote.is_none() && t.agent == Some(AgentKind::Claude))
        .filter_map(|t| t.session.as_deref())
        .chain(
            saved
                .hidden
                .iter()
                .filter(|h| h.agent == Some(AgentKind::Claude))
                .filter_map(|h| h.session.as_deref()),
        )
        .filter(|s| *s != SESSION_NEW)
        .collect();
    // The sessions handed out so far: two tabs never resume one session.
    let mut taken: HashSet<String> = HashSet::new();
    // A chat keeps the session it had, unseen by `used`: the chat itself says when it is gone. It never takes another.
    let mut chats: HashMap<usize, ChatTab> = HashMap::new();
    for (i, t) in saved.tabs.iter().enumerate() {
        let Some(agent) = t
            .agent
            .filter(|a| t.chat && t.remote.is_none() && can_chat(*a))
        else {
            continue;
        };
        if !local_folder_ok(&t.cwd, exists) {
            continue;
        }
        let session = t
            .session
            .clone()
            .filter(|s| is_session_id(s) && taken.insert(s.clone()));
        chats.insert(i, ChatTab { agent, session });
    }
    let mut resume_of =
        |cwd: &str, agent: Option<AgentKind>, session: Option<&str>, account: Option<&str>| {
            match agent {
                Some(AgentKind::Codex) => Some(CODEX_RESUME.to_string()),
                Some(AgentKind::Agy) => Some(AGY_RESUME.to_string()),
                Some(AgentKind::Claude) => {
                    let id = match session {
                        Some(SESSION_NEW) => None,
                        Some(id) => Some(id.to_string())
                            .filter(|id| !taken.contains(id) && used(cwd, id, account)),
                        None => sessions(cwd)
                            .into_iter()
                            .find(|id| !named.contains(id.as_str()) && !taken.contains(id)),
                    };
                    Some(match id {
                        Some(id) => {
                            taken.insert(id.clone());
                            id
                        }
                        None => CLAUDE_NEW.to_string(),
                    })
                }
                None => None,
            }
        };
    for (i, t) in saved.tabs.iter().enumerate() {
        // A remote tab's folder is the host's: it is never statted here, and a path that would reach this machine's
        // network (a UNC path) is never used here either, since nothing here opens it (rule 287).
        let here = t.remote.is_none();
        if t.cwd.is_empty() || has_control(&t.cwd) || (here && !local_folder_ok(&t.cwd, exists)) {
            continue;
        }
        if i == saved.active {
            active = tabs.len();
        }
        let account = claude_account(&t.accounts).filter(|_| here);
        let chat = chats.remove(&i);
        let resume = resume_of(
            &t.cwd,
            t.agent.filter(|_| here && chat.is_none()),
            t.session.as_deref(),
            account,
        );
        tabs.push(RestoredTab {
            chat,
            accounts: here.then(|| t.accounts.clone()),
            cwd: t.cwd.clone(),
            resume,
            from: Some(i),
            remote: t.remote.clone(),
        });
    }
    // A hidden session comes back as a local tab does, in its own list (rule 1302); a gone folder drops it.
    let hidden = saved
        .hidden
        .iter()
        .take(MAX_HIDDEN)
        .filter(|h| !h.cwd.is_empty() && local_folder_ok(&h.cwd, exists))
        .map(|h| RestoredHidden {
            cwd: h.cwd.clone(),
            resume: resume_of(
                &h.cwd,
                h.agent,
                h.session.as_deref(),
                claude_account(&h.accounts),
            ),
            opener: h.opener.clone(),
            open_id: h.open_id.clone(),
            size: h.size,
            accounts: (!h.accounts.is_empty()).then(|| h.accounts.clone()),
        })
        .collect();
    let active = active.min(tabs.len().saturating_sub(1));
    Restored {
        tabs,
        active,
        hidden,
    }
}

/// The Claude account among a tab's accounts.
fn claude_account(accounts: &[(String, String)]) -> Option<&str> {
    let claude = accounts.iter().find(|(ai, _)| ai == "claude")?;
    Some(&claude.1)
}

fn has_control(cwd: &str) -> bool {
    flare_shells::cwd::has_control(cwd)
}

/// A local folder the restore may use: safe (no UNC, rule above) and there.
fn local_folder_ok(cwd: &str, exists: &dyn Fn(&str) -> bool) -> bool {
    !is_unsafe_restore_folder(cwd) && exists(cwd)
}

/// Folders handed over by the launch join AFTER the restored tabs; the last is then in front.
pub fn with_launch_folders(plan: &mut Restored, folders: &[String]) {
    if folders.is_empty() {
        return;
    }
    for f in folders {
        plan.tabs.push(RestoredTab {
            chat: None,
            accounts: None,
            cwd: f.clone(),
            resume: None,
            from: None,
            remote: None,
        });
    }
    plan.active = plan.tabs.len() - 1;
}

/// How long a folder may take to answer "is it there": past this the restore stops WAITING for it, so
/// one slow folder (an offline mapped drive that Windows spends a minute reconnecting, a USB disk
/// spinning up) cannot hold every tab and every queued hand-off. The tab is KEPT (stored-state rules
/// 36-41: only a folder that answered "gone" drops its tab), and the next save still writes it.
pub const STAT_DEADLINE: Duration = Duration::from_secs(3);

/// BLOCKING (a worker thread): stats every saved folder in parallel, asks `lookup` only for Claude
/// tabs in a folder that exists, then `plan_restore`. A reported UNC folder is never statted, and a
/// folder that does not answer within `STAT_DEADLINE` is kept, not dropped.
pub fn resolve_restore(
    saved: &SavedTabs,
    is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    lookup: Arc<dyn SessionLookup>,
) -> Restored {
    resolve_restore_within(saved, is_dir, lookup, STAT_DEADLINE)
}

/// `resolve_restore` with the stat deadline made explicit.
pub fn resolve_restore_within(
    saved: &SavedTabs,
    is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    lookup: Arc<dyn SessionLookup>,
    deadline: Duration,
) -> Restored {
    let (tx, rx) = std::sync::mpsc::channel::<(String, bool, Option<String>)>();
    let mut asked = 0usize;
    let mut seen = std::collections::HashSet::new();
    // A remote tab's folder is the host's: never statted here. A hidden session's is this machine's (rule 1302).
    let local = saved
        .tabs
        .iter()
        .filter(|t| t.remote.is_none())
        .map(|t| &t.cwd)
        .chain(saved.hidden.iter().map(|h| &h.cwd));
    for cwd in local {
        if cwd.is_empty() || is_unsafe_restore_folder(cwd) || !seen.insert(cwd.clone()) {
            continue;
        }
        let (is_dir, tx, cwd) = (Arc::clone(&is_dir), tx.clone(), cwd.clone());
        // Detached: a stat that never returns is left behind, not waited for.
        let spawned = std::thread::Builder::new()
            .name("flare-restore-stat".into())
            .spawn(move || {
                let ok = is_dir(&cwd);
                // Here, so that a drive that is away holds up nothing (rule 2219).
                let real = ok.then(|| real_folder(&cwd)).flatten();
                let _ = tx.send((cwd, ok, real));
            });
        if spawned.is_ok() {
            asked += 1;
        }
    }
    drop(tx);
    let end = Instant::now() + deadline;
    let mut present: HashMap<String, bool> = HashMap::new();
    // The real path of each folder that was reached through a link: Claude's sessions are kept under it.
    let mut real_of: HashMap<String, String> = HashMap::new();
    while present.len() < asked {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            // sync-ok: the restore worker, bounded by the deadline
            Ok((cwd, ok, real)) => {
                if let Some(real) = real {
                    real_of.insert(cwd.clone(), real);
                }
                present.insert(cwd, ok);
            }
            Err(_) => break,
        }
    }
    plan_restore_in(
        saved,
        &|p| present.get(p).copied().unwrap_or(true),
        &|p| {
            let mut ids = real_of.get(p).map_or_else(Vec::new, |r| lookup.sessions(r));
            for id in lookup.sessions(p) {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids
        },
        &|p, id, account| {
            lookup.used_in(p, id, account)
                || real_of
                    .get(p)
                    .is_some_and(|r| lookup.used_in(r, id, account))
        },
    )
}

/// The first frame: the placeholders and the id of each saved tab's slot.
pub struct Boot {
    pub state: TabState,
    pub slots: Vec<String>,
}

/// TABS FROM THE FIRST FRAME: every saved tab a placeholder, the saved one in front.
pub fn peek_state(saved: &SavedTabs, new_id: &mut dyn FnMut() -> String) -> Boot {
    let mut tabs = Vec::new();
    let mut slots = Vec::new();
    for t in &saved.tabs {
        let id = new_id();
        slots.push(id.clone());
        tabs.push(Tab {
            id,
            kind: TabKind::Shell,
            cwd: t.cwd.clone(),
            // A remote tab never resumes here: it wears its saved agent's icon (rule 1390) with no loading ring and no
            // resume skeleton. Nor does the shell of a chat tab.
            pending: Some(if t.agent.is_some() && t.remote.is_none() && !t.chat {
                Pending::Agent
            } else {
                Pending::Shell
            }),
            remote: t.remote.as_ref().map(|r| MachineTag::of_id(&r.machine)),
        });
    }
    let active_id = if slots.is_empty() {
        None
    } else {
        Some(slots[saved.active.min(slots.len() - 1)].clone())
    };
    Boot {
        state: TabState { tabs, active_id },
        slots,
    }
}

/// A shell to start for a restored tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spawn {
    /// Rule 1542: as [`RestoredTab::accounts`].
    pub accounts: Option<Vec<(String, String)>>,
    pub id: String,
    pub cwd: String,
    pub resume: Option<String>,
    /// Some for a remote tab: it attaches to its host session again and is not new work (rule 288).
    pub remote: Option<SavedRemote>,
    /// As [`RestoredTab::chat`].
    pub chat: Option<ChatTab>,
}

/// The settled strip and the shells to start.
pub struct Settled {
    pub state: TabState,
    pub spawn: Vec<Spawn>,
}

/// Port of settleRestore: each restored tab takes over its placeholder in place; a tab the user
/// closed meanwhile stays closed and spawns nothing; a tab the user opened meanwhile is kept.
pub fn settle_restore(
    s: &TabState,
    slots: &[String],
    r: &Restored,
    new_id: &mut dyn FnMut() -> String,
) -> Settled {
    settle_restore_from(s, slots, None, r, new_id)
}

/// `settle_restore`, told which placeholder the boot put in front (`peek_state`): a placeholder in front
/// that is NOT that one was clicked by the owner during the skeleton phase, and the restore keeps it
/// in front (review #66). `None` is unknown: a pending front is then never taken for a pick.
pub fn settle_restore_from(
    s: &TabState,
    slots: &[String],
    boot_front: Option<&str>,
    r: &Restored,
    new_id: &mut dyn FnMut() -> String,
) -> Settled {
    let mut spawn = Vec::new();
    // The id each answered tab ended up with (None: closed meanwhile), in the answer's own order.
    let mut by_at: Vec<Option<String>> = Vec::with_capacity(r.tabs.len());
    // The tab at `r.active` in the answer's own order; a tab closed meanwhile leaves no id, so counting
    // the spawned ones would shift the front onto its neighbour (audit 2026-10-20, L18).
    let mut front_id: Option<String> = None;
    let mut claims: HashMap<String, String> = HashMap::new(); // slot id -> restored cwd
    let mut extras: Vec<Tab> = Vec::new();
    for (at, rt) in r.tabs.iter().enumerate() {
        let id = match rt.from {
            Some(f) => {
                let Some(slot_id) = slots.get(f) else {
                    by_at.push(None);
                    continue;
                };
                let still_pending = s
                    .tabs
                    .iter()
                    .any(|t| &t.id == slot_id && t.pending.is_some());
                if !still_pending {
                    by_at.push(None);
                    continue;
                }
                claims.insert(slot_id.clone(), rt.cwd.clone());
                slot_id.clone()
            }
            None => {
                let id = new_id();
                extras.push(Tab {
                    id: id.clone(),
                    kind: TabKind::Shell,
                    cwd: rt.cwd.clone(),
                    pending: None,
                    remote: rt.remote.as_ref().map(|r| MachineTag::of_id(&r.machine)),
                });
                id
            }
        };
        if at == r.active {
            front_id = Some(id.clone());
        }
        by_at.push(Some(id.clone()));
        spawn.push(Spawn {
            chat: rt.chat.clone(),
            accounts: rt.accounts.clone(),
            id,
            cwd: rt.cwd.clone(),
            resume: rt.resume.clone(),
            remote: rt.remote.clone(),
        });
    }
    let remote_of: HashMap<&str, Option<MachineTag>> = spawn
        .iter()
        .map(|s| {
            (
                s.id.as_str(),
                s.remote.as_ref().map(|r| MachineTag::of_id(&r.machine)),
            )
        })
        .collect();
    let mut tabs: Vec<Tab> = Vec::new();
    for t in &s.tabs {
        if t.pending.is_none() {
            tabs.push(t.clone());
        } else if let Some(cwd) = claims.get(&t.id) {
            tabs.push(Tab {
                cwd: cwd.clone(),
                pending: None,
                remote: remote_of.get(t.id.as_str()).cloned().flatten(),
                ..t.clone()
            });
        }
    }
    tabs.extend(extras);
    // The front the owner chose: a tab of their own, or a placeholder they clicked while the strip was
    // still a skeleton (a pending front other than the one the boot picked).
    let picked = s.active_id.as_ref().filter(|a| {
        tabs.iter().any(|t| &t.id == *a)
            && s.tabs.iter().any(|t| {
                &t.id == *a && (t.pending.is_none() || boot_front.is_some_and(|b| b != a.as_str()))
            })
    });
    // Else the tab at the answer's `active`; if the owner closed it meanwhile, the next kept tab after
    // it, then the nearest before, never just the last of the strip.
    let near_front = || {
        by_at
            .iter()
            .skip(r.active + 1)
            .chain(by_at.iter().take(r.active).rev())
            .find_map(|x| x.clone())
    };
    let active_id = picked
        .cloned()
        .or(front_id)
        .or_else(near_front)
        .or_else(|| tabs.last().map(|t| t.id.clone()));
    Settled {
        state: TabState { tabs, active_id },
        spawn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn ids() -> impl FnMut() -> String {
        let mut n = 0;
        move || {
            n += 1;
            format!("t{n}")
        }
    }
    pub(super) fn all(_: &str) -> bool {
        true
    }
    pub(super) fn st(cwd: &str, agent: Option<AgentKind>) -> SavedTab {
        SavedTab {
            chat: false,
            name: None,
            accounts: Vec::new(),
            cwd: cwd.into(),
            agent,
            remote: None,
            session: None,
        }
    }
    fn rt(cwd: &str, resume: Option<&str>, from: Option<usize>) -> RestoredTab {
        RestoredTab {
            chat: None,
            // A saved local tab keeps its own accounts (the default ones here); a launch folder gets those in use.
            accounts: from.map(|_| Vec::new()),
            cwd: cwd.into(),
            resume: resume.map(String::from),
            from,
            remote: None,
        }
    }
    /// A name the user typed is saved with every kind of tab and read back; an automatic name writes no key.
    #[test]
    fn a_tabs_name_round_trips_and_no_name_writes_nothing() {
        let named = |mut t: SavedTab, name: &str| {
            t.name = Some(name.into());
            t
        };
        let mut far = st("/home/me/api", None);
        far.remote = Some(SavedRemote {
            machine: "mini".into(),
            host_tab: None,
            last_seq: 4,
            open_id: None,
        });
        let saved = SavedTabs {
            tabs: vec![
                named(st("C:\\a", None), "The \"api\""),
                named(st("C:\\b", Some(AgentKind::Claude)), "Claude\u{1f980}"),
                named(far, "Far away"),
                st("C:\\c", None),
            ],
            active: 1,
            hidden: Vec::new(),
        };
        let text = tabs_json(&saved);
        assert_eq!(text.matches("\"name\"").count(), 3, "{text}");
        assert_eq!(parse_tabs(&text), saved);
        let odd = r#"{"tabs":[{"cwd":"C:\\a","name":"  a\tb\u0007  "},{"cwd":"C:\\b","name":"  "},{"cwd":"C:\\c","name":4}],"active":0}"#;
        let names: Vec<Option<String>> = parse_tabs(odd).tabs.into_iter().map(|t| t.name).collect();
        assert_eq!(names, [Some("a b".to_string()), None, None]);
        assert_eq!(tab_name(&"x".repeat(200)).unwrap().len(), NAME_MAX);
    }

    /// Rule 1542: a local tab under an extra account keeps it in `tabs.json` and comes back under it; the default
    /// accounts write no key at all (the file is as before), and a bad key reads as the default account.
    #[test]
    fn a_tabs_own_accounts_round_trip_and_the_default_writes_nothing() {
        let mut a = st("C:\\a", Some(AgentKind::Claude));
        a.accounts = vec![
            ("claude".into(), "3fa9c2d1".into()),
            ("codex".into(), "0badf00d".into()),
        ];
        let b = st("C:\\b", None);
        let mut c = st("C:\\c", None);
        c.accounts = vec![("claude".into(), "aaaaaaaa".into())];
        let saved = SavedTabs {
            tabs: vec![a.clone(), b.clone(), c.clone()],
            active: 0,
            hidden: Vec::new(),
        };
        let text = tabs_json(&saved);
        assert!(
            text.contains(&format!(
                r#""accounts":{{"{ACCOUNT_CLAUDE}":"3fa9c2d1","{ACCOUNT_CODEX}":"0badf00d"}}"#
            )),
            "{text}"
        );
        assert_eq!(text.matches("accounts").count(), 2, "{text}");
        assert_eq!(parse_tabs(&text), saved);
        let plain = SavedTabs {
            tabs: vec![b.clone()],
            active: 0,
            hidden: Vec::new(),
        };
        assert!(!tabs_json(&plain).contains("accounts"));
        for bad in [
            r#"{"tabs":[{"cwd":"C:\\a","accounts":{"claude":"../../x"}}],"active":0}"#,
            r#"{"tabs":[{"cwd":"C:\\a","accounts":{"agy":"3fa9c2d1"}}],"active":0}"#,
            r#"{"tabs":[{"cwd":"C:\\a","accounts":{"claude":"default"}}],"active":0}"#,
            r#"{"tabs":[{"cwd":"C:\\a","accounts":"claude"}],"active":0}"#,
        ] {
            assert!(parse_tabs(bad).tabs[0].accounts.is_empty(), "{bad}");
        }
        let plan = plan_restore(&saved, &|_| true, &no_sessions);
        assert_eq!(plan.tabs[0].accounts.as_deref(), Some(&a.accounts[..]));
        assert_eq!(plan.tabs[1].accounts.as_deref(), Some(&[][..]));
    }

    /// Rule 1542: a Claude tab of an extra account resumes its session only when that account's store holds it, and
    /// with no saved session it never takes one of the default store.
    #[test]
    fn a_claude_tab_of_an_extra_account_resumes_from_the_shared_store() {
        const SID: &str = "0f1e2d3c-4b5a-4968-8778-695a4b3c2d1e";
        const OTHER: &str = "1f1e2d3c-4b5a-4968-8778-695a4b3c2d1e";
        let mut a = st("C:\\w", Some(AgentKind::Claude));
        a.session = Some(SID.into());
        a.accounts = vec![("claude".into(), "3fa9c2d1".into())];
        let mut b = st("C:\\w", Some(AgentKind::Claude));
        b.accounts = vec![("claude".into(), "3fa9c2d1".into())];
        let saved = SavedTabs {
            tabs: vec![a, b],
            active: 0,
            hidden: Vec::new(),
        };
        let default_store = |_: &str| vec![OTHER.to_string()];
        let in_account =
            |_: &str, id: &str, acct: Option<&str>| acct == Some("3fa9c2d1") && id == SID;
        let plan = plan_restore_in(&saved, &|_| true, &default_store, &in_account);
        assert_eq!(plan.tabs[0].resume.as_deref(), Some(SID));
        // Rule 1543: the accounts share one store of conversations, so a tab with no saved session takes the folder's
        // newest free one there, as a tab of the default account does.
        assert_eq!(plan.tabs[1].resume.as_deref(), Some(OTHER));
        // The lookup says the account's store lacks it: the saved session is not resumed.
        let only_default = |_: &str, id: &str, acct: Option<&str>| acct.is_none() && id == SID;
        let plan = plan_restore_in(&saved, &|_| true, &default_store, &only_default);
        assert_eq!(plan.tabs[0].resume.as_deref(), Some(CLAUDE_NEW));
    }

    fn no_sessions(_: &str) -> Vec<String> {
        vec![]
    }

    fn hd(cwd: &str, agent: Option<AgentKind>, session: Option<&str>) -> SavedHidden {
        SavedHidden {
            cwd: cwd.into(),
            agent,
            session: session.map(String::from),
            opener: "Mac Mini".into(),
            open_id: Some("o-1".into()),
            size: Some((90, 30)),
            accounts: Vec::new(),
        }
    }

    /// A hidden session of an account's own folder resumes under that account after a restart; one with none saved
    /// gets the accounts in use, as before.
    #[test]
    fn a_hidden_session_keeps_its_accounts_and_none_writes_no_key() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let mut own = hd("C:\\h", Some(AgentKind::Claude), Some(SID));
        own.accounts = vec![("claude".into(), "3fa9c2d1".into())];
        let s = SavedTabs {
            tabs: Vec::new(),
            active: 0,
            hidden: vec![own.clone(), hd("C:\\g", None, None)],
        };
        let json = tabs_json(&s);
        assert_eq!(json.matches("accounts").count(), 1, "{json}");
        assert_eq!(parse_tabs(&json), s);
        let used = |_: &str, _: &str, account: Option<&str>| account == Some("3fa9c2d1");
        let plan = plan_restore_in(&s, &|_| true, &no_sessions, &used);
        assert_eq!(plan.hidden[0].resume.as_deref(), Some(SID));
        assert_eq!(plan.hidden[0].accounts, Some(own.accounts));
        assert_eq!(plan.hidden[1].accounts, None);
    }

    /// Rule 1302: a hidden session is written after the strip as a tab with `hidden: {..}` (the agent and session keys
    /// as a local tab's), reads back into its own list, and `active` still names the strip tab.
    #[test]
    fn a_hidden_session_is_written_after_the_strip_and_reads_back_hidden() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let s = SavedTabs {
            tabs: vec![st("C:\\a", None), st("C:\\b", None)],
            active: 1,
            hidden: vec![hd("C:\\h", Some(AgentKind::Claude), Some(SID))],
        };
        let json = tabs_json(&s);
        assert_eq!(
            json,
            format!(
                r#"{{"tabs":[{{"cwd":"C:\\a"}},{{"cwd":"C:\\b"}},{{"cwd":"C:\\h","agent":"claude","session":"{SID}","hidden":{{"opener":"Mac Mini","open_id":"o-1","cols":90,"rows":30}}}}],"active":1}}"#
            )
        );
        assert_eq!(parse_tabs(&json), s);
        // A hidden entry before the strip (a hand-edited file) never shifts the front.
        let raw = r#"{"tabs":[{"cwd":"C:\\h","hidden":{"opener":"PC"}},{"cwd":"C:\\a"},{"cwd":"C:\\b"}],"active":2}"#;
        let p = parse_tabs(raw);
        assert_eq!(p.tabs, vec![st("C:\\a", None), st("C:\\b", None)]);
        assert_eq!(p.active, 1);
        assert_eq!(p.hidden[0].opener, "PC");
        assert_eq!(
            (p.hidden[0].open_id.as_ref(), p.hidden[0].size),
            (None, None)
        );
        // `active` on a hidden entry is the first strip tab.
        let raw =
            r#"{"tabs":[{"cwd":"C:\\a"},{"cwd":"C:\\h","hidden":{"opener":"PC"}}],"active":1}"#;
        assert_eq!(parse_tabs(raw).active, 0);
    }

    /// Rule 40: a file from before rule 1302 (no `hidden` key, or a null one) reads exactly as before.
    #[test]
    fn an_older_tabs_json_reads_as_before() {
        let raw = r#"{"tabs":[{"cwd":"C:\\a","agent":"claude"},{"cwd":"C:\\b","hidden":null}],"active":1}"#;
        let p = parse_tabs(raw);
        assert!(p.hidden.is_empty());
        assert_eq!(p.tabs.len(), 2);
        assert_eq!(p.active, 1);
        // A remote tab never turns hidden.
        let raw = r#"{"tabs":[{"cwd":"/p","remote":{"machine":"mac"},"hidden":{"opener":"PC"}}],"active":0}"#;
        let p = parse_tabs(raw);
        assert!(p.hidden.is_empty() && p.tabs[0].remote.is_some());
    }

    /// Rule 1306: a `hidden` entry that is not shaped right (no opener, an empty one, one too long, one with a control
    /// character, a bad open id, not an object) still comes back hidden, with the parts it got wrong unknown. It is
    /// never a strip tab, so a session another machine opened never shows on this screen.
    #[test]
    fn a_hidden_entry_with_a_bad_opener_restores_hidden_and_unnamed() {
        let long = "m".repeat(MAX_OPENER_NAME + 1);
        let long_entry = format!(r#"{{"opener":"{long}"}}"#);
        for bad in [
            r#"{"x":1}"#,
            r#"{"opener":""}"#,
            r#"{"opener":"P\u0007C"}"#,
            r#"{"opener":"Mac\nMini"}"#,
            r#"{"opener":7}"#,
            long_entry.as_str(),
            r#""PC""#,
        ] {
            let raw = format!(r#"{{"tabs":[{{"cwd":"C:\\h","hidden":{bad}}}],"active":0}}"#);
            let p = parse_tabs(&raw);
            assert!(p.tabs.is_empty(), "{bad}");
            assert_eq!(p.hidden.len(), 1, "{bad}");
            assert_eq!(p.hidden[0].opener, OPENER_UNNAMED, "{bad}");
        }
        // A bad open id is dropped; the good opener stays.
        let raw =
            r#"{"tabs":[{"cwd":"C:\\h","hidden":{"opener":"PC","open_id":"a b"}}],"active":0}"#;
        let p = parse_tabs(raw);
        assert!(p.tabs.is_empty());
        assert_eq!(p.hidden[0].opener, "PC");
        assert_eq!(p.hidden[0].open_id, None);
        // The longest name `remote.hello` takes comes back whole.
        let most = "m".repeat(MAX_OPENER_NAME);
        let raw =
            format!(r#"{{"tabs":[{{"cwd":"C:\\h","hidden":{{"opener":"{most}"}}}}],"active":0}}"#);
        assert_eq!(parse_tabs(&raw).hidden[0].opener, most);
    }

    /// Max 2026-11-19: a file keeps at most [`MAX_HIDDEN`] hidden sessions.
    #[test]
    fn a_file_keeps_at_most_fifty_hidden_sessions() {
        let items: Vec<String> = (0..MAX_HIDDEN + 5)
            .map(|i| format!(r#"{{"cwd":"C:\\h{i}","hidden":{{"opener":"PC"}}}}"#))
            .collect();
        let raw = format!(r#"{{"tabs":[{}],"active":0}}"#, items.join(","));
        assert_eq!(parse_tabs(&raw).hidden.len(), MAX_HIDDEN);
    }

    /// Rule 1286 for a hidden session: it resumes the Claude session it saved when it was used, comes back hidden
    /// (never a strip tab), a strip tab never takes its session, and a gone folder drops it.
    #[test]
    fn a_restored_hidden_session_resumes_its_used_claude_session() {
        const SID: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        let saved = SavedTabs {
            tabs: vec![st("C:\\w", Some(AgentKind::Claude))],
            active: 0,
            hidden: vec![
                hd("C:\\w", Some(AgentKind::Claude), Some(SID)),
                hd("C:\\gone", Some(AgentKind::Claude), Some(SID)),
                hd("C:\\w", None, None),
            ],
        };
        let r = plan_restore_with(
            &saved,
            &|p| !p.contains("gone"),
            &|_| vec![SID.to_string()],
            &|_, id| id == SID,
        );
        assert_eq!(r.tabs.len(), 1);
        assert_eq!(
            r.tabs[0].resume.as_deref(),
            Some(CLAUDE_NEW),
            "the strip tab never takes the hidden session's"
        );
        assert_eq!(r.hidden.len(), 2, "the gone folder is dropped");
        assert_eq!(r.hidden[0].resume.as_deref(), Some(SID));
        assert_eq!(r.hidden[0].opener, "Mac Mini");
        assert_eq!(r.hidden[0].open_id.as_deref(), Some("o-1"));
        assert_eq!(r.hidden[0].size, Some((90, 30)));
        assert_eq!(r.hidden[1].resume, None, "a plain shell");
        // Unused: a new blank Claude.
        let r = plan_restore_with(&saved, &all, &no_sessions, &|_, _| false);
        assert_eq!(r.hidden[0].resume.as_deref(), Some(CLAUDE_NEW));
    }

    #[test]
    fn parse_keeps_only_well_shaped_tabs() {
        let raw = r#"{"tabs":[{"cwd":"C:\\a","agent":"claude"},{"x":1},{"cwd":"C:\\b","agent":"vim"}],"active":9}"#;
        let p = parse_tabs(raw);
        assert_eq!(
            p.tabs,
            vec![st("C:\\a", Some(AgentKind::Claude)), st("C:\\b", None)]
        );
        assert_eq!(p.active, 0);
        assert_eq!(parse_tabs("not json"), SavedTabs::default());
    }

    #[test]
    fn parse_reads_foreign_files_as_empty() {
        for raw in [
            "null",
            "[]",
            "{}",
            r#"{"tabs":"no"}"#,
            r#"{"tabs":[null,1,"a",{"cwd":5},{"cwd":""}]}"#,
        ] {
            assert_eq!(parse_tabs(raw), SavedTabs::default(), "{raw}");
        }
    }

    #[test]
    fn parse_keeps_the_active_index_only_when_it_names_a_tab() {
        let mk = |a: &str| {
            parse_tabs(&format!(
                r#"{{"tabs":[{{"cwd":"C:\\a"}},{{"cwd":"C:\\b"}}],"active":{a}}}"#
            ))
            .active
        };
        assert_eq!(mk("1"), 1);
        assert_eq!(mk("2"), 0);
        assert_eq!(mk("-1"), 0);
        assert_eq!(mk("0.5"), 0);
        assert_eq!(mk(r#""1""#), 0);
        assert_eq!(mk("1.0"), 1);
    }

    #[test]
    fn parse_caps_a_runaway_list_at_the_sanity_cap() {
        let items: Vec<String> = (0..MAX_TABS + 30)
            .map(|i| format!(r#"{{"cwd":"C:\\d{i}"}}"#))
            .collect();
        let raw = format!(r#"{{"tabs":[{}],"active":0}}"#, items.join(","));
        assert_eq!(parse_tabs(&raw).tabs.len(), MAX_TABS);
    }

    #[test]
    fn the_file_shape_round_trips() {
        let s = SavedTabs {
            tabs: vec![st("C:\\a", Some(AgentKind::Claude)), st("C:\\b", None)],
            active: 1,
            hidden: Vec::new(),
        };
        let json = tabs_json(&s);
        assert_eq!(
            json,
            r#"{"tabs":[{"cwd":"C:\\a","agent":"claude"},{"cwd":"C:\\b"}],"active":1}"#
        );
        assert_eq!(parse_tabs(&json), s);
    }

    #[test]
    fn drops_a_gone_folder_and_keeps_the_active_tab_pointing_right() {
        let saved = SavedTabs {
            tabs: vec![st("C:\\gone", None), st("C:\\a", None), st("C:\\b", None)],
            active: 2,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &|p| p != "C:\\gone", &no_sessions);
        assert_eq!(
            r.tabs,
            vec![rt("C:\\a", None, Some(1)), rt("C:\\b", None, Some(2))]
        );
        assert_eq!(r.active, 1);
    }

    #[test]
    fn falls_back_to_the_first_tab_when_the_active_one_went() {
        let saved = SavedTabs {
            tabs: vec![st("C:\\a", None), st("C:\\gone", None)],
            active: 1,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &|p| p != "C:\\gone", &no_sessions);
        assert_eq!(r.tabs, vec![rt("C:\\a", None, Some(0))]);
        assert_eq!(r.active, 0);
    }

    #[test]
    fn an_empty_save_or_all_gone_is_an_empty_strip() {
        let empty = Restored::default();
        assert_eq!(
            plan_restore(&SavedTabs::default(), &all, &no_sessions),
            empty
        );
        let gone = SavedTabs {
            tabs: vec![st("C:\\gone", None)],
            active: 0,
            hidden: Vec::new(),
        };
        assert_eq!(plan_restore(&gone, &|_| false, &no_sessions), empty);
    }

    #[test]
    fn two_claude_tabs_in_one_folder_take_newest_and_second_newest() {
        let saved = SavedTabs {
            tabs: vec![
                st("C:\\a", Some(AgentKind::Claude)),
                st("c:\\A", Some(AgentKind::Claude)),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &|_| vec!["new-id".into(), "old-id".into()]);
        let got: Vec<_> = r.tabs.iter().map(|t| t.resume.clone()).collect();
        assert_eq!(
            got,
            vec![Some("new-id".to_string()), Some("old-id".to_string())]
        );
    }

    #[test]
    fn sessions_are_looked_up_by_the_tabs_own_folder() {
        let saved = SavedTabs {
            tabs: vec![
                st("C:\\a", Some(AgentKind::Claude)),
                st("C:\\a\\sub", Some(AgentKind::Claude)),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let asked = Mutex::new(Vec::<String>::new());
        plan_restore(&saved, &all, &|p| {
            asked.lock().unwrap().push(p.to_string());
            vec![]
        });
        assert_eq!(*asked.lock().unwrap(), vec!["C:\\a", "C:\\a\\sub"]);
    }

    /// Rule 1286: a Claude tab with no session left (none saved, none in the folder) comes back as a new blank
    /// Claude, not a plain shell.
    #[test]
    fn no_session_means_a_new_blank_claude() {
        let saved = SavedTabs {
            tabs: vec![st("C:\\a", Some(AgentKind::Claude))],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &no_sessions);
        assert_eq!(r.tabs, vec![rt("C:\\a", Some(CLAUDE_NEW), Some(0))]);
    }

    pub(super) fn sst(cwd: &str, session: &str) -> SavedTab {
        SavedTab {
            chat: false,
            name: None,
            accounts: Vec::new(),
            session: Some(session.into()),
            ..st(cwd, Some(AgentKind::Claude))
        }
    }

    const USED: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e50";
    const UNUSED: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e51";
    const OLDER: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e52";

    /// Rule 1286: the session key round-trips for a local Claude tab, `new` included, and a file from before the key
    /// still reads (no session); a bad value, a session on a shell or Codex tab, or on a remote tab is dropped.
    #[test]
    fn the_session_key_round_trips_and_old_files_still_read() {
        let s = SavedTabs {
            tabs: vec![
                sst("C:\\a", USED),
                sst("C:\\b", SESSION_NEW),
                st("C:\\c", Some(AgentKind::Claude)),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let json = tabs_json(&s);
        assert_eq!(
            json,
            format!(
                r#"{{"tabs":[{{"cwd":"C:\\a","agent":"claude","session":"{USED}"}},{{"cwd":"C:\\b","agent":"claude","session":"new"}},{{"cwd":"C:\\c","agent":"claude"}}],"active":0}}"#
            )
        );
        assert_eq!(parse_tabs(&json), s);
        // A file written before the key.
        let old = parse_tabs(r#"{"tabs":[{"cwd":"C:\\a","agent":"claude"}],"active":0}"#);
        assert_eq!(old.tabs, vec![st("C:\\a", Some(AgentKind::Claude))]);
        // Anything else is no session.
        // (One tab per line: the source guard reads two agent words on a line as a hand-written agent list.)
        let tabs = [
            r#"{"cwd":"C:\\a","agent":"claude","session":"x; rm"}"#.to_string(),
            format!(
                r#"{{"cwd":"C:\\b","agent":"claude","session":"{}"}}"#,
                USED.to_uppercase()
            ),
            format!(r#"{{"cwd":"C:\\c","session":"{USED}"}}"#),
            format!(r#"{{"cwd":"C:\\d","agent":"codex","session":"{USED}"}}"#),
            r#"{"cwd":"C:\\e","agent":"claude","session":7}"#.to_string(),
            r#"{"cwd":"C:\\f","agent":"claude","session":"claude:new"}"#.to_string(),
        ];
        let raw = format!(r#"{{"tabs":[{}],"active":0}}"#, tabs.join(","));
        assert!(parse_tabs(&raw).tabs.iter().all(|t| t.session.is_none()));
        let remote = parse_tabs(&format!(
            r#"{{"tabs":[{{"cwd":"/h","agent":"claude","session":"{USED}","remote":{{"machine":"m"}}}}],"active":0}}"#
        ));
        assert_eq!(remote.tabs[0].session, None);
        // A session on a tab that is not Claude is never written.
        let codex = SavedTabs {
            tabs: vec![SavedTab {
                chat: false,
                name: None,
                accounts: Vec::new(),
                session: Some(USED.into()),
                ..st("C:\\d", Some(AgentKind::Codex))
            }],
            active: 0,
            hidden: Vec::new(),
        };
        assert_eq!(
            tabs_json(&codex),
            r#"{"tabs":[{"cwd":"C:\\d","agent":"codex"}],"active":0}"#
        );
    }

    /// Rule 1286, Max 2026-11-18: a Claude tab resumes exactly its own session when that session was used; one whose
    /// session was never used (no transcript, or no user message in it) or that saved `new` comes back as a new blank
    /// Claude and never takes another session of the folder.
    #[test]
    fn a_tab_resumes_its_own_used_session_and_an_unused_one_comes_back_blank() {
        let saved = SavedTabs {
            tabs: vec![
                sst("C:\\w", UNUSED),
                sst("C:\\w", USED),
                sst("C:\\w", SESSION_NEW),
                sst("C:\\w", "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e59"),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        // The folder lists USED and OLDER; only USED holds a user message (UNUSED has an empty transcript).
        let list = |_: &str| vec![USED.to_string(), OLDER.to_string(), UNUSED.to_string()];
        let used = |_: &str, id: &str| id == USED || id == OLDER;
        let r = plan_restore_with(&saved, &all, &list, &used);
        let resumes: Vec<Option<&str>> = r.tabs.iter().map(|t| t.resume.as_deref()).collect();
        assert_eq!(
            resumes,
            vec![
                Some(CLAUDE_NEW),
                Some(USED),
                Some(CLAUDE_NEW),
                Some(CLAUDE_NEW)
            ]
        );
        assert!(
            !resumes.contains(&Some(OLDER)),
            "another session was picked"
        );
    }

    /// Rule 1286: a session a tab saved as its own is never handed to a tab without one, and one session is never
    /// resumed by two tabs; a tab without a session takes the newest free one, then a new blank Claude.
    #[test]
    fn a_saved_session_is_never_handed_to_another_tab() {
        let saved = SavedTabs {
            tabs: vec![
                st("C:\\w", Some(AgentKind::Claude)),
                sst("C:\\w", USED),
                sst("C:\\w", USED),
                st("C:\\w", Some(AgentKind::Claude)),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let list = |_: &str| vec![USED.to_string(), OLDER.to_string()];
        let used = |_: &str, _: &str| true;
        let r = plan_restore_with(&saved, &all, &list, &used);
        let resumes: Vec<Option<&str>> = r.tabs.iter().map(|t| t.resume.as_deref()).collect();
        assert_eq!(
            resumes,
            vec![Some(OLDER), Some(USED), Some(CLAUDE_NEW), Some(CLAUDE_NEW)]
        );
    }

    /// Rule 1286: the worker asks the lookup whether a saved session was used, in the tab's own folder.
    #[test]
    fn resolve_restore_asks_the_lookup_whether_the_saved_session_was_used() {
        struct Used;
        impl SessionLookup for Used {
            fn sessions(&self, _: &str) -> Vec<String> {
                vec![OLDER.to_string()]
            }
            fn used(&self, cwd: &str, id: &str) -> bool {
                cwd == "C:\\w" && id == USED
            }
        }
        let saved = SavedTabs {
            tabs: vec![sst("C:\\w", USED), sst("C:\\v", USED)],
            active: 0,
            hidden: Vec::new(),
        };
        let r = resolve_restore(&saved, Arc::new(|_: &str| true), Arc::new(Used));
        let resumes: Vec<Option<&str>> = r.tabs.iter().map(|t| t.resume.as_deref()).collect();
        assert_eq!(resumes, vec![Some(USED), Some(CLAUDE_NEW)]);
    }

    #[test]
    fn a_tab_without_an_agent_never_resumes() {
        let saved = SavedTabs {
            tabs: vec![st("C:\\a", None)],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &|_| vec!["new-id".into()]);
        assert_eq!(r.tabs, vec![rt("C:\\a", None, Some(0))]);
    }

    #[test]
    fn codex_gets_its_own_marker() {
        let saved = SavedTabs {
            tabs: vec![st("C:\\a", Some(AgentKind::Codex))],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &|_| panic!("codex must not ask for sessions"));
        assert_eq!(r.tabs[0].resume.as_deref(), Some("codex:last"));
    }

    #[test]
    fn agy_gets_its_own_marker_and_its_word_round_trips() {
        let saved = SavedTabs {
            tabs: vec![st("C:\\a", Some(AgentKind::Agy))],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &|_| panic!("agy must not ask for sessions"));
        assert_eq!(r.tabs[0].resume.as_deref(), Some("agy:last"));
        let p = parse_tabs(r#"{"tabs":[{"cwd":"C:\\a","agent":"agy"}],"active":0}"#);
        assert_eq!(p.tabs, vec![st("C:\\a", Some(AgentKind::Agy))]);
    }

    #[test]
    fn launch_folders_join_after_the_restored_tabs_and_the_last_is_in_front() {
        let mut plan = Restored {
            tabs: vec![rt("C:\\a", None, Some(0)), rt("C:\\b", None, Some(1))],
            active: 0,
            hidden: Vec::new(),
        };
        let unchanged = plan.clone();
        with_launch_folders(&mut plan, &[]);
        assert_eq!(plan, unchanged);
        with_launch_folders(&mut plan, &["D:\\x".into(), "D:\\y".into()]);
        assert_eq!(plan.tabs.len(), 4);
        assert_eq!(plan.tabs[2], rt("D:\\x", None, None));
        assert_eq!(plan.tabs[3], rt("D:\\y", None, None));
        assert_eq!(plan.active, 3);
    }

    struct Asked(Mutex<Vec<String>>);
    impl SessionLookup for Asked {
        fn sessions(&self, cwd: &str) -> Vec<String> {
            self.0.lock().unwrap().push(cwd.to_string());
            vec!["sess".into()]
        }
    }

    #[test]
    fn resolve_restore_stats_in_parallel_and_asks_only_for_claude_tabs_in_present_folders() {
        let saved = SavedTabs {
            tabs: vec![
                st("C:\\a", Some(AgentKind::Claude)),
                st("C:\\gone", Some(AgentKind::Claude)),
                st("C:\\b", None),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let now = Arc::new(AtomicUsize::new(0));
        let max = Arc::new(AtomicUsize::new(0));
        let (n2, m2) = (Arc::clone(&now), Arc::clone(&max));
        let is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync> = Arc::new(move |p| {
            let c = n2.fetch_add(1, Ordering::SeqCst) + 1;
            m2.fetch_max(c, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(100));
            n2.fetch_sub(1, Ordering::SeqCst);
            p != "C:\\gone"
        });
        let lookup = Arc::new(Asked(Mutex::new(vec![])));
        let r = resolve_restore(&saved, is_dir, lookup.clone());
        assert!(max.load(Ordering::SeqCst) >= 2);
        assert_eq!(*lookup.0.lock().unwrap(), vec!["C:\\a"]);
        assert_eq!(
            r.tabs,
            vec![
                rt("C:\\a", Some("sess"), Some(0)),
                rt("C:\\b", None, Some(2))
            ]
        );
    }

    /// Rule 2219: a tab opened through a link gets the session Claude keeps under the real folder, and one that saved none
    /// gets the newest there.
    #[test]
    fn a_tab_opened_through_a_folder_link_resumes_its_session() {
        const SAVED: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e5f";
        const NEWEST: &str = "3f2a9c1e-77aa-4c0d-9b1e-0a1b2c3d4e50";
        /// Knows the sessions of one folder, by its real path alone, as Claude's store does.
        struct OneFolder(String);
        impl SessionLookup for OneFolder {
            fn sessions(&self, cwd: &str) -> Vec<String> {
                if cwd.eq_ignore_ascii_case(&self.0) {
                    vec![NEWEST.to_string(), SAVED.to_string()]
                } else {
                    Vec::new()
                }
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let (to, link) = (tmp.path().join("real-place"), tmp.path().join("link"));
        std::fs::create_dir(&to).unwrap();
        #[cfg(windows)]
        {
            // A junction, as the person makes one: it needs no rights.
            let made = std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .args([&link, &to])
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(&to, &link).unwrap();
        let link = link.to_str().unwrap().to_string();
        let real = real_folder(&link).expect("a link has another real path");
        assert!(
            real.ends_with("real-place") && !real.starts_with(r"\\?"),
            "{real}"
        );

        let claude = |session: Option<&str>| SavedTab {
            session: session.map(str::to_string),
            ..st(&link, Some(AgentKind::Claude))
        };
        let other = SavedTab {
            session: Some(SAVED.to_string()),
            ..st(tmp.path().to_str().unwrap(), Some(AgentKind::Claude))
        };
        let back = |tabs: Vec<SavedTab>| -> Vec<Option<String>> {
            let saved = SavedTabs {
                tabs,
                active: 0,
                hidden: Vec::new(),
            };
            let is_dir = Arc::new(|p: &str| std::path::Path::new(p).is_dir());
            resolve_restore(&saved, is_dir, Arc::new(OneFolder(real.clone())))
                .tabs
                .into_iter()
                .map(|t| t.resume)
                .collect()
        };
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            back(vec![claude(Some(SAVED)), claude(None)]),
            [some(SAVED), some(NEWEST)]
        );
        assert_eq!(back(vec![other]), [some(CLAUDE_NEW)], "another folder");
    }

    #[test]
    fn one_folder_that_never_answers_does_not_hold_the_rest_and_keeps_its_tab() {
        let saved = SavedTabs {
            tabs: vec![st("Z:\\nas", None), st("C:\\a", None), st("C:\\b", None)],
            active: 0,
            hidden: Vec::new(),
        };
        let release = Arc::new(AtomicBool::new(false));
        let r2 = Arc::clone(&release);
        let is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync> = Arc::new(move |p| {
            if p == "Z:\\nas" {
                while !r2.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            true
        });
        let t = Instant::now();
        let r = resolve_restore_within(
            &saved,
            is_dir,
            Arc::new(NoSessions),
            Duration::from_millis(300),
        );
        let took = t.elapsed();
        release.store(true, Ordering::SeqCst);
        assert!(took < Duration::from_secs(2), "held for {took:?}");
        // The slow folder keeps its tab (and so its place in tabs.json); only a "gone" answer drops one.
        assert_eq!(
            r.tabs,
            vec![
                rt("Z:\\nas", None, Some(0)),
                rt("C:\\a", None, Some(1)),
                rt("C:\\b", None, Some(2))
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn restore_never_spawns_in_a_reported_unc_folder() {
        let saved = SavedTabs {
            tabs: vec![
                st("\\\\evil\\share", None),
                st("//evil/share", None),
                st("C:\\bad\u{7}dir", None),
                st("\\/evil/share", None),
                st("/\\evil\\share", None),
                st("\\\\?\\UNC\\evil\\share", None),
                st("\\\\.\\C:\\..\\UNC\\h\\s", None),
                st("//./C:/../UNC/h/s", None),
                st("C:\\c1\u{85}dir", None),
                st("C:\\ok", None),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &no_sessions);
        assert_eq!(r.tabs, vec![rt("C:\\ok", None, Some(9))]);
        // A device path naming a local drive is a local folder.
        assert!(!is_unsafe_restore_folder("\\\\?\\C:\\work"));
        // The parallel resolver never even stats them (a stat over SMB leaks the hash).
        let statted = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = Arc::clone(&statted);
        let is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync> = Arc::new(move |p| {
            s2.lock().unwrap().push(p.to_string());
            true
        });
        let r = resolve_restore(&saved, is_dir, Arc::new(NoSessions));
        assert_eq!(*statted.lock().unwrap(), vec!["C:\\ok"]);
        assert_eq!(r.tabs.len(), 1);
    }

    fn boot3() -> Boot {
        let saved = SavedTabs {
            tabs: vec![
                st("C:\\a", Some(AgentKind::Claude)),
                st("C:\\b", None),
                st("C:\\c", Some(AgentKind::Codex)),
            ],
            active: 2,
            hidden: Vec::new(),
        };
        peek_state(&saved, &mut ids())
    }

    #[test]
    fn peek_draws_every_saved_tab_as_a_placeholder() {
        let b = boot3();
        let got: Vec<_> = b
            .state
            .tabs
            .iter()
            .map(|t| (t.id.as_str(), t.cwd.as_str(), t.pending))
            .collect();
        assert_eq!(
            got,
            vec![
                ("t1", "C:\\a", Some(Pending::Agent)),
                ("t2", "C:\\b", Some(Pending::Shell)),
                ("t3", "C:\\c", Some(Pending::Agent)),
            ]
        );
        assert_eq!(b.state.active_id.as_deref(), Some("t3"));
        assert_eq!(b.slots, vec!["t1", "t2", "t3"]);
    }

    #[test]
    fn peek_of_an_empty_save_is_empty() {
        let b = peek_state(&SavedTabs::default(), &mut ids());
        assert_eq!(
            b.state,
            TabState {
                tabs: vec![],
                active_id: None
            }
        );
        assert!(b.slots.is_empty());
    }

    fn boot_abc() -> Boot {
        let saved = SavedTabs {
            tabs: vec![
                st("C:\\a", Some(AgentKind::Claude)),
                st("C:\\gone", None),
                st("C:\\c", None),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        peek_state(&saved, &mut ids())
    }

    fn tab_ids(s: &TabState) -> Vec<&str> {
        s.tabs.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn settle_takes_over_placeholders_in_place() {
        let b = boot_abc();
        let r = Restored {
            tabs: vec![
                rt("C:\\a", Some("sess-1"), Some(0)),
                rt("C:\\c", None, Some(2)),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let mut n = ids();
        let s = settle_restore(&b.state, &b.slots, &r, &mut n);
        assert_eq!(tab_ids(&s.state), vec!["t1", "t3"]);
        assert!(s.state.tabs.iter().all(|t| t.pending.is_none()));
        assert_eq!(s.state.tabs[0].cwd, "C:\\a");
        assert_eq!(s.state.active_id.as_deref(), Some("t1"));
        assert_eq!(
            s.spawn,
            vec![
                Spawn {
                    chat: None,
                    accounts: Some(Vec::new()),
                    id: "t1".into(),
                    cwd: "C:\\a".into(),
                    resume: Some("sess-1".into()),
                    remote: None,
                },
                Spawn {
                    chat: None,
                    accounts: Some(Vec::new()),
                    id: "t3".into(),
                    cwd: "C:\\c".into(),
                    resume: None,
                    remote: None,
                },
            ]
        );
    }

    #[test]
    fn a_handed_folder_comes_after_and_can_be_in_front() {
        let b = boot_abc();
        let r = Restored {
            tabs: vec![
                rt("C:\\a", None, Some(0)),
                rt("C:\\c", None, Some(2)),
                rt("D:\\handed", None, None),
            ],
            active: 2,
            hidden: Vec::new(),
        };
        let mut n = || "new".to_string();
        let s = settle_restore(&b.state, &b.slots, &r, &mut n);
        assert_eq!(tab_ids(&s.state), vec!["t1", "t3", "new"]);
        assert_eq!(s.state.active_id.as_deref(), Some("new"));
        assert_eq!(
            s.spawn.last().unwrap(),
            &Spawn {
                chat: None,
                accounts: None,
                id: "new".into(),
                cwd: "D:\\handed".into(),
                resume: None,
                remote: None,
            }
        );
    }

    #[test]
    fn a_tab_opened_meanwhile_is_kept_and_its_front_wins() {
        let b = boot_abc();
        let mut state = b.state.clone();
        state.tabs.push(Tab {
            id: "mine".into(),
            kind: TabKind::Shell,
            cwd: "C:\\x".into(),
            pending: None,
            remote: None,
        });
        state.active_id = Some("mine".into());
        let r = Restored {
            tabs: vec![rt("C:\\a", None, Some(0))],
            active: 0,
            hidden: Vec::new(),
        };
        let s = settle_restore(&state, &b.slots, &r, &mut ids());
        assert_eq!(tab_ids(&s.state), vec!["t1", "mine"]);
        assert_eq!(s.state.active_id.as_deref(), Some("mine"));
    }

    #[test]
    fn a_placeholder_closed_before_the_answer_stays_closed() {
        let b = boot_abc();
        let mut state = b.state.clone();
        state.tabs.retain(|t| t.id != "t1");
        state.active_id = Some("t3".into());
        let r = Restored {
            tabs: vec![rt("C:\\a", Some("x"), Some(0)), rt("C:\\c", None, Some(2))],
            active: 0,
            hidden: Vec::new(),
        };
        let s = settle_restore(&state, &b.slots, &r, &mut ids());
        assert_eq!(tab_ids(&s.state), vec!["t3"]);
        let spawned: Vec<_> = s.spawn.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(spawned, vec!["t3"]);
    }

    #[test]
    fn the_front_tab_is_the_one_at_active_even_when_an_earlier_placeholder_was_closed() {
        let b = boot_abc();
        let mut state = b.state.clone();
        state.tabs.retain(|t| t.id != "t1");
        state.active_id = None;
        let r = Restored {
            tabs: vec![
                rt("C:\\a", None, Some(0)),
                rt("C:\\c", None, Some(2)),
                rt("D:\\handed", None, None),
            ],
            active: 1,
            hidden: Vec::new(),
        };
        let mut n = || "new".to_string();
        let s = settle_restore(&state, &b.slots, &r, &mut n);
        assert_eq!(tab_ids(&s.state), vec!["t3", "new"]);
        assert_eq!(s.state.active_id.as_deref(), Some("t3"));
    }

    fn boot_all_three() -> (Boot, Restored) {
        let b = boot_abc();
        let r = Restored {
            tabs: vec![
                rt(r"C:\a", None, Some(0)),
                rt(r"C:\b", None, Some(1)),
                rt(r"C:\c", None, Some(2)),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        (b, r)
    }

    #[test]
    fn a_placeholder_the_owner_clicked_during_the_skeleton_stays_in_front() {
        let (b, r) = boot_all_three();
        let mut state = b.state.clone();
        // The boot fronted t1; the owner clicked the placeholder t2 before the answer.
        state.active_id = Some("t2".into());
        let s = settle_restore_from(&state, &b.slots, Some("t1"), &r, &mut ids());
        assert_eq!(s.state.active_id.as_deref(), Some("t2"));
        // Left alone, the boot front is simply the front the answer names.
        let s = settle_restore_from(&b.state, &b.slots, Some("t1"), &r, &mut ids());
        assert_eq!(s.state.active_id.as_deref(), Some("t1"));
    }

    #[test]
    fn a_launch_folder_still_fronts_over_the_untouched_boot_placeholder() {
        let (b, mut r) = boot_all_three();
        r.tabs.push(rt(r"D:\handed", None, None));
        r.active = 3;
        let mut n = || "new".to_string();
        let s = settle_restore_from(&b.state, &b.slots, Some("t1"), &r, &mut n);
        assert_eq!(s.state.active_id.as_deref(), Some("new"));
    }

    #[test]
    fn a_front_closed_before_the_answer_falls_to_the_next_kept_tab_not_the_last() {
        let (b, r) = boot_all_three();
        let mut state = b.state.clone();
        state.tabs.retain(|t| t.id != "t1");
        state.active_id = None;
        let s = settle_restore_from(&state, &b.slots, Some("t1"), &r, &mut ids());
        assert_eq!(tab_ids(&s.state), vec!["t2", "t3"]);
        assert_eq!(s.state.active_id.as_deref(), Some("t2"));
    }

    #[test]
    fn a_strip_of_more_than_fifty_tabs_is_saved_and_read_whole() {
        let tabs: Vec<SavedTab> = (0..120)
            .map(|i| SavedTab {
                chat: false,
                name: None,
                accounts: Vec::new(),
                cwd: format!(r"C:\w{i}"),
                agent: None,
                remote: None,
                session: None,
            })
            .collect();
        let json = tabs_json(&SavedTabs {
            tabs,
            active: 119,
            hidden: Vec::new(),
        });
        let back = parse_tabs(&json);
        assert_eq!(
            back.tabs.len(),
            120,
            "tabs 51 and up must survive a restart"
        );
        assert_eq!(back.active, 119);
    }

    #[test]
    fn every_folder_gone_leaves_nothing() {
        let b = boot_abc();
        let s = settle_restore(&b.state, &b.slots, &Restored::default(), &mut ids());
        assert!(s.state.tabs.is_empty());
        assert_eq!(s.state.active_id, None);
        assert!(s.spawn.is_empty());
    }

    #[cfg(not(windows))]
    #[test]
    fn restore_never_spawns_in_a_remote_folder_on_macos() {
        let saved = SavedTabs {
            tabs: vec![
                st("//evil/share", None),
                st("/net/evil/share", None),
                st("/NET/evil", None),
                st("/Network/Servers/evil/x", None),
                st("/tmp/../net/evil", None),
                st("/Users/me/bad\u{7}dir", None),
                st("/Users/me/c1\u{85}dir", None),
                st("/Users/me/ok", None),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let r = plan_restore(&saved, &all, &no_sessions);
        assert_eq!(r.tabs, vec![rt("/Users/me/ok", None, Some(7))]);
        let statted = Arc::new(Mutex::new(Vec::<String>::new()));
        let s2 = Arc::clone(&statted);
        let is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync> = Arc::new(move |p| {
            s2.lock().unwrap().push(p.to_string());
            true
        });
        let r = resolve_restore(&saved, is_dir, Arc::new(NoSessions));
        assert_eq!(*statted.lock().unwrap(), vec!["/Users/me/ok"]);
        assert_eq!(r.tabs.len(), 1);
    }

    #[cfg(not(windows))]
    #[test]
    fn posix_folders_round_trip_through_the_file_and_restore_from_real_folders() {
        let home = tempfile::tempdir().unwrap();
        let spaced = home.path().join("My Files").join("caf\u{e9} (1)");
        std::fs::create_dir_all(&spaced).unwrap();
        let spaced = spaced.to_string_lossy().into_owned();
        let gone = format!("{}/gone", home.path().to_string_lossy());
        let saved = SavedTabs {
            tabs: vec![
                st(&spaced, Some(AgentKind::Claude)),
                st(&gone, None),
                st("/", None),
            ],
            active: 2,
            hidden: Vec::new(),
        };
        let back = parse_tabs(&tabs_json(&saved));
        assert_eq!(back, saved, "the file keeps every POSIX folder as it was");
        let is_dir: Arc<dyn Fn(&str) -> bool + Send + Sync> =
            Arc::new(|p| std::path::Path::new(p).is_dir());
        let r = resolve_restore(&back, is_dir, Arc::new(NoSessions));
        let cwds: Vec<&str> = r.tabs.iter().map(|t| t.cwd.as_str()).collect();
        assert_eq!(cwds, vec![spaced.as_str(), "/"]);
        assert_eq!(r.active, 1, "the front tab still points at /");
    }
}

/// Remote sessions PR 3: a remote tab in `tabs.json` and through the restore.
#[cfg(test)]
mod remote_tests {
    use super::tests::{all, sst, st};
    use super::*;
    use crate::tabs::Os;

    fn remote_tab(cwd: &str, host_tab: Option<&str>, seq: u64) -> SavedTab {
        SavedTab {
            chat: false,
            name: None,
            accounts: Vec::new(),
            cwd: cwd.into(),
            agent: None,
            remote: Some(SavedRemote {
                machine: "mac".into(),
                host_tab: host_tab.map(str::to_string),
                last_seq: seq,
                open_id: None,
            }),
            session: None,
        }
    }

    fn local(cwd: &str) -> SavedTab {
        SavedTab {
            chat: false,
            name: None,
            accounts: Vec::new(),
            cwd: cwd.into(),
            agent: Some(AgentKind::Claude),
            remote: None,
            session: None,
        }
    }

    #[test]
    fn a_remote_tab_round_trips_through_tabs_json_beside_a_local_one() {
        let saved = SavedTabs {
            tabs: vec![
                local(r"C:\a"),
                remote_tab("/Users/max/proj", Some("t19-3"), 4096),
                remote_tab("/Users/max/new", None, 0),
            ],
            active: 1,
            hidden: Vec::new(),
        };
        let json = tabs_json(&saved);
        assert!(
            json.contains(
                r#"{"cwd":"/Users/max/proj","remote":{"machine":"mac","host_tab":"t19-3","last_seq":4096}}"#
            ),
            "{json}"
        );
        assert!(
            json.contains(r#"{"cwd":"C:\\a","agent":"claude"}"#),
            "{json}"
        );
        let back = parse_tabs(&json);
        assert_eq!(back, saved);
        assert_eq!(back.tabs[1].remote.as_ref().unwrap().last_seq, 4096);
        assert_eq!(back.tabs[2].remote.as_ref().unwrap().host_tab, None);
    }

    /// Rule 40: a `remote` that is not shaped right reads as a local tab; an agent saved beside a remote never resumes.
    #[test]
    fn a_broken_remote_reads_as_local_and_a_remote_never_resumes_an_agent() {
        for bad in [
            r#"{"machine":""}"#,
            r#"{"machine":3}"#,
            r#"{"machine":"mac","host_tab":5}"#,
            r#"{"machine":"mac","last_seq":-1}"#,
            r#"{"machine":"a b"}"#,
            r#""mac""#,
        ] {
            let raw = format!(r#"{{"tabs":[{{"cwd":"C:\\x","remote":{bad}}}],"active":0}}"#);
            let s = parse_tabs(&raw);
            assert_eq!(s.tabs.len(), 1, "{bad}");
            assert_eq!(s.tabs[0].remote, None, "{bad}");
            // Rule 1390: an agent saved beside a remote that no longer reads well is never resumed as a local one.
            let raw = format!(
                r#"{{"tabs":[{{"cwd":"C:\\x","agent":"claude","session":"new","remote":{bad}}}],"active":0}}"#
            );
            let s = parse_tabs(&raw);
            assert_eq!(s.tabs[0].remote, None, "{bad}");
            assert_eq!(s.tabs[0].agent, None, "{bad}");
            assert_eq!(s.tabs[0].session, None, "{bad}");
            let plan = plan_restore(&s, &|_| true, &|_| vec!["any".into()]);
            assert_eq!(plan.tabs[0].resume, None, "{bad}");
        }
        // A null remote is no remote: a local agent tab as before.
        let s =
            parse_tabs(r#"{"tabs":[{"cwd":"C:\\x","agent":"codex","remote":null}],"active":0}"#);
        assert_eq!(s.tabs[0].agent, Some(AgentKind::Codex));
        // Rule 1390: the agent beside a remote is read for the icon, and it never resumes nor brings a session.
        let raw = r#"{"tabs":[{"cwd":"/p","agent":"claude","session":"new","remote":{"machine":"mac","host_tab":"t1"}}],"active":0}"#;
        let s = parse_tabs(raw);
        assert_eq!(s.tabs[0].agent, Some(AgentKind::Claude));
        assert_eq!(s.tabs[0].session, None);
        assert_eq!(s.tabs[0].remote.as_ref().unwrap().last_seq, 0);
        let plan = plan_restore(&s, &|_| true, &|_| vec!["any".into()]);
        assert_eq!(plan.tabs[0].resume, None, "a remote tab never resumes here");
        assert!(plan.tabs[0].remote.is_some());
        assert_eq!(Os::parse("linux"), None);
        assert_eq!(Os::parse("mac"), Some(Os::Mac));
    }

    /// Rule 1390: a remote tab saves the agent its host named, for its icon from the first frame: written beside the
    /// remote, read back, and a placeholder that wears it with no loading ring (`Pending::Shell`, no resume skeleton).
    #[test]
    fn a_remote_tab_saves_its_agent_for_the_icon_and_never_resumes_it() {
        let mut claude = remote_tab("/Users/max/proj", Some("t7"), 5);
        claude.agent = Some(AgentKind::Claude);
        let mut codex = remote_tab("/Users/max/other", Some("t8"), 0);
        codex.agent = Some(AgentKind::Codex);
        let saved = SavedTabs {
            tabs: vec![claude, codex, remote_tab("/Users/max/sh", Some("t9"), 0)],
            active: 0,
            hidden: Vec::new(),
        };
        let json = tabs_json(&saved);
        assert!(
            json.contains(
                r#"{"cwd":"/Users/max/proj","agent":"claude","remote":{"machine":"mac","host_tab":"t7","last_seq":5}}"#
            ),
            "{json}"
        );
        assert!(
            json.contains(r#"{"cwd":"/Users/max/sh","remote":"#),
            "no agent, no key: {json}"
        );
        let back = parse_tabs(&json);
        assert_eq!(back, saved);
        let mut n = 0;
        let boot = peek_state(&back, &mut || {
            n += 1;
            format!("t{n}")
        });
        assert!(
            boot.state
                .tabs
                .iter()
                .all(|t| t.pending == Some(Pending::Shell))
        );
        let plan = plan_restore(&back, &|_| true, &|_| vec!["x".into()]);
        assert!(plan.tabs.iter().all(|t| t.resume.is_none()));
    }

    /// `last_seq` moving is no reason to write the file again.
    #[test]
    fn only_the_machine_and_the_host_tab_make_a_saved_remote_differ() {
        let a = remote_tab("/p", Some("t1"), 10);
        let b = remote_tab("/p", Some("t1"), 99);
        assert_eq!(a, b);
        assert_ne!(a, remote_tab("/p", Some("t2"), 10));
        // A tab that got its open id is written again (rule 1307).
        let mut c = remote_tab("/p", Some("t1"), 10);
        c.remote.as_mut().unwrap().open_id = Some("o-1".into());
        assert_ne!(a, c);
    }

    /// Rule 1307: a remote tab saves its open id and reads it back; a file from before the key reads as before (no
    /// open id, the rest kept), and a bad open id is dropped alone (rule 40).
    #[test]
    fn a_remote_tab_saves_and_restores_its_open_id() {
        let mut tab = remote_tab("/Users/max/proj", Some("t19-3"), 4096);
        tab.remote.as_mut().unwrap().open_id = Some("o_1-A".into());
        let saved = SavedTabs {
            tabs: vec![tab],
            active: 0,
            hidden: Vec::new(),
        };
        let json = tabs_json(&saved);
        assert!(
            json.contains(
                r#"{"cwd":"/Users/max/proj","remote":{"machine":"mac","host_tab":"t19-3","last_seq":4096,"open_id":"o_1-A"}}"#
            ),
            "{json}"
        );
        let back = parse_tabs(&json);
        assert_eq!(back, saved);
        assert_eq!(
            back.tabs[0].remote.as_ref().unwrap().open_id.as_deref(),
            Some("o_1-A")
        );
        for bad in [
            r#""a b""#,
            "5",
            r#""""#,
            &format!(r#""{}""#, "x".repeat(65)),
        ] {
            let raw = format!(
                r#"{{"tabs":[{{"cwd":"/p","remote":{{"machine":"mac","host_tab":"t1","open_id":{bad}}}}}],"active":0}}"#
            );
            let s = parse_tabs(&raw);
            let r = s.tabs[0].remote.as_ref().expect("still a remote tab");
            assert_eq!(
                (r.host_tab.as_deref(), r.open_id.as_deref()),
                (Some("t1"), None),
                "{bad}"
            );
        }
    }

    /// Rule 40: a `tabs.json` from before the open id reads as before.
    #[test]
    fn an_older_tabs_json_reads_as_before() {
        let raw = r#"{"tabs":[{"cwd":"/Users/max/proj","remote":{"machine":"mac","host_tab":"t7","last_seq":5}}],"active":0}"#;
        let s = parse_tabs(raw);
        assert_eq!(s.tabs[0], remote_tab("/Users/max/proj", Some("t7"), 5));
        assert_eq!(s.tabs[0].remote.as_ref().unwrap().open_id, None);
        assert_eq!(s.tabs[0].remote.as_ref().unwrap().last_seq, 5);
    }

    /// Rules 287, 288: the restore never stats a remote tab's folder, keeps it whatever this machine has at that path,
    /// and hands it back with its host tab to attach to, not as a resume.
    #[test]
    fn the_restore_keeps_a_remote_tab_without_a_stat_and_attaches_it() {
        let saved = SavedTabs {
            tabs: vec![
                remote_tab("/Users/max/proj", Some("t7"), 5),
                local(r"C:\gone"),
            ],
            active: 0,
            hidden: Vec::new(),
        };
        let statted = std::sync::Mutex::new(Vec::<String>::new());
        let r = plan_restore(
            &saved,
            &|p| {
                statted.lock().unwrap().push(p.to_string());
                false
            },
            &|_| vec!["5a1d0c2e-1111-4222-8333-94445555a666".into()],
        );
        assert_eq!(*statted.lock().unwrap(), vec![r"C:\gone".to_string()]);
        assert_eq!(r.tabs.len(), 1);
        assert_eq!(r.tabs[0].resume, None);
        assert_eq!(
            r.tabs[0].remote.as_ref().and_then(|x| x.host_tab.clone()),
            Some("t7".into())
        );
        let mut k = 0;
        let boot = peek_state(&saved, &mut || {
            k += 1;
            format!("s{k}")
        });
        let mut n = 0;
        let settled = settle_restore(&boot.state, &boot.slots, &r, &mut || {
            n += 1;
            format!("x{n}")
        });
        assert_eq!(settled.spawn.len(), 1);
        assert!(settled.spawn[0].remote.is_some());
        let tab = &settled.state.tabs[0];
        assert_eq!(tab.kind, TabKind::Shell);
        assert_eq!(tab.remote.as_ref().map(|m| m.id.as_str()), Some("mac"));
    }

    const CHAT_A: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const CHAT_B: &str = "1f8fad5b-d9cb-469f-a165-70867728950e";

    #[test]
    fn the_view_reads_back_and_everything_unknown_is_a_terminal() {
        let one =
            |json: &str| parse_tabs(&format!(r#"{{"tabs":[{json}],"active":0}}"#)).tabs[0].clone();
        let raw =
            format!(r#"{{"cwd":"C:\\a","agent":"codex","session":"{CHAT_A}","view":"chat"}}"#);
        let t = one(&raw);
        assert!(t.chat);
        assert_eq!(
            t.session.as_deref(),
            Some(CHAT_A),
            "a chat knows its thread"
        );
        assert_eq!(
            tabs_json(&SavedTabs {
                tabs: vec![t],
                ..SavedTabs::default()
            }),
            format!(r#"{{"tabs":[{raw}],"active":0}}"#)
        );
        for json in [
            r#"{"cwd":"C:\\a","agent":"claude"}"#,
            r#"{"cwd":"C:\\a","agent":"claude","view":"terminal"}"#,
            r#"{"cwd":"C:\\a","agent":"claude","view":"later"}"#,
            r#"{"cwd":"C:\\a","agent":"claude","view":true}"#,
            r#"{"cwd":"C:\\a","view":"chat"}"#,
            r#"{"cwd":"C:\\a","agent":"agy","view":"chat"}"#,
            r#"{"cwd":"/a","agent":"claude","view":"chat","remote":{"machine":"m"}}"#,
            r#"{"cwd":"C:\\a","agent":"claude","view":"chat","remote":{}}"#,
        ] {
            let t = one(json);
            assert!(!t.chat, "{json}");
            // And a terminal never writes the key.
            let back = tabs_json(&SavedTabs {
                tabs: vec![t],
                ..SavedTabs::default()
            });
            assert!(!back.contains("view"), "{back}");
        }
    }

    #[test]
    fn a_chat_comes_back_with_a_plain_shell_and_its_session_alone() {
        let chat = |session: &str| SavedTab {
            chat: true,
            ..sst(r"C:\a", session)
        };
        let saved = SavedTabs {
            tabs: vec![
                sst(r"C:\a", CHAT_A),
                chat(CHAT_A),
                chat(SESSION_NEW),
                st(r"C:\a", Some(AgentKind::Claude)),
            ],
            ..SavedTabs::default()
        };
        let plan = |s: &SavedTabs| {
            plan_restore(s, &all, &|_| vec![CHAT_A.to_string(), CHAT_B.to_string()])
        };
        let r = plan(&saved);
        let resumes: Vec<_> = r.tabs.iter().map(|t| t.resume.as_deref()).collect();
        // One writer for a session: the chat has it, so the terminal that saved it too starts anew.
        assert_eq!(resumes, [Some(CLAUDE_NEW), None, None, Some(CHAT_B)]);
        let chats: Vec<_> = r
            .tabs
            .iter()
            .map(|t| t.chat.as_ref().map(|c| c.session.as_deref()))
            .collect();
        assert_eq!(chats, [None, Some(Some(CHAT_A)), Some(None), None]);
        // The strip after it says the same again.
        let mut m = crate::model::TabModel::boot(&saved, 0);
        assert!(
            m.loading_ids().len() == 2,
            "a chat has no resume to wait for"
        );
        m.settle(&r);
        let back: Vec<bool> = m.saved().tabs.iter().map(|t| t.chat).collect();
        assert_eq!(back, [false, true, true, false]);
        // With no chat in this Flare the tab is a terminal that resumes its session.
        let mut off = saved;
        off.tabs.remove(0);
        off.all_terminal();
        let r = plan(&off);
        assert_eq!(r.tabs[0].resume.as_deref(), Some(CHAT_A));
        assert!(r.tabs.iter().all(|t| t.chat.is_none()));
    }
}
