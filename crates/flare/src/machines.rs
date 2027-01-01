//! The machines a remote tab can run on (remote sessions PR 5): `machines.json` in the profile, read by the link that
//! starts ssh, by `open.remote` (the agent's tool and `flare open --on`) and, from PR 7, by Settings > Machines.
//!
//! `{"machines":[{"id":"mac","name":"Mac Mini","kind":"mac","ssh":"mac-mini","user":"max","flare":"/Applications/..."}]}`
//!
//! Settings > Machines (PR 7, `machines_page`) adds and removes them; a hand edit still works. A machine whose id, host or user is not a plain word is left out when it is read
//! (no option smuggled into ssh's argv, rule 290); an unknown `kind` reads as no kind and is never written back
//! (rule 40). A read that is saved back is strict (`load_machines`, audit #3): a file that cannot be read whole, or that
//! holds an entry left out, is an error and is never saved over. Saving writes the whole file at once (`write_atomic`,
//! rule 36). Every read and write is a disk call:
//! a worker's, never the UI thread's (rule 34).

use crate::computer_look::ComputerIcon;
use flare_tabs::tabs::Os;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A machine a remote tab can run on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    pub id: String,
    pub name: String,
    /// `mac` or `pc`; anything else is no kind and reads as a Mac's shell (rule 40, never written back).
    pub kind: Option<Os>,
    /// The ssh host (an alias of `~/.ssh/config` or a name).
    pub ssh: String,
    pub user: Option<String>,
    /// Flare's executable on the host; `flare` (on the host's PATH) when not given.
    pub flare: String,
    /// The address ssh connects to, when it is not the `ssh` alias (a typed address, a paired machine; rule 1249).
    pub host: Option<String>,
    /// ssh's port on `host` (`-p`); ssh's own (22, or the config's) when not given.
    pub port: Option<u16>,
    /// Flare's own key for this machine (pairing): ssh offers only it (`IdentitiesOnly`, `-i`).
    pub key: Option<String>,
    /// Flare's own known-hosts file for this machine (pairing): ssh trusts only the host key in it.
    pub known_hosts: Option<String>,
    /// The SSH host key pinned when this machine was paired (its base64 field): pairing again finds the machine by it,
    /// never by a name the other computer says (rule 1259).
    pub host_key: Option<String>,
    /// The machine's own `.local` name, saved when it was paired (`Sams-Mac-Mini.local`): where it is looked for when
    /// its saved address no longer answers (rule 1373, `machine_follow`). None for a machine paired before this.
    pub hostname: Option<String>,
    /// The name it came with, kept while it has a name typed in Flare (2026-12-26): it is still looked for by it, and an
    /// emptied name goes back to it. None: `name` is that name.
    pub own_name: Option<String>,
    /// The icon picked for it; None is automatic, its system's logo.
    pub icon: Option<ComputerIcon>,
}

impl Machine {
    /// The icon it is drawn with; none when nothing was picked and its system is not known.
    pub fn look(&self) -> Option<ComputerIcon> {
        self.icon.or_else(|| ComputerIcon::of_system(self.kind))
    }

    /// What ssh is pointed at: the address when there is one, else the alias.
    pub fn target(&self) -> &str {
        self.host.as_deref().unwrap_or(&self.ssh)
    }
}

/// Pure: a host name a machine may be looked up by (rule 1373): ASCII letters, digits, `-` and `.`, never starting with
/// `-` or `.`, at most 253 characters.
pub fn host_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && !s.starts_with(['-', '.'])
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.'))
}

/// A file path that goes to ssh as one argv item or one option's value (a key, a known-hosts file, rule 1249): no
/// control character, never read as an option, none of `"` (it would end ssh's own quoting of the value) or `%`, and no
/// `${` (ssh expands `%` tokens and `${VAR}` in both).
pub fn path_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 1024
        && !s.starts_with('-')
        && !s.contains("${")
        && !s.chars().any(|c| c.is_control() || c == '"' || c == '%')
}

/// A word that goes to ssh as one argv item: printable, no space, never read as an option.
pub fn argv_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_graphic())
}

/// A user name that goes to ssh as one argv item (`-l <user>`): a Windows account may have a space in its name
/// ("Ada Smith"), so a space inside is fine; never empty, never read as an option, no space at either end, no
/// control character, no quote of either kind, and no `%` or `${` (ssh may expand them) (rule 1258).
pub fn user_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && !s.starts_with('-')
        && s.trim() == s
        && !s.contains("${")
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\'' | '%' | '`'))
}

/// Pure: a key's base64 field as an `authorized_keys` line or a known-hosts line carries it: base64's letters only.
pub fn plain_base64(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 2048
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
}

/// Pure: the machines a `machines.json` names. A machine whose id or host is not a plain word, or whose user is not a
/// plain user name ([`user_word`]), is left out.
pub fn parse_machines(raw: &str) -> Vec<Machine> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(list) = v.get("machines").and_then(Value::as_array) else {
        return Vec::new();
    };
    let s = |m: &Value, k: &str| m.get(k).and_then(Value::as_str).map(str::to_string);
    list.iter()
        .filter_map(|m| {
            // An optional field that is there but not well formed leaves the machine out (rule 290), never half used.
            let opt = |k: &str, ok: fn(&str) -> bool| match m.get(k) {
                None | Some(Value::Null) => Some(None),
                Some(_) => s(m, k).filter(|v| ok(v)).map(Some),
            };
            let id = s(m, "id").filter(|i| argv_word(i))?;
            let user = opt("user", user_word)?;
            let host = opt("host", argv_word)?;
            let key = opt("key", path_word)?;
            let known_hosts = opt("known_hosts", path_word)?;
            let host_key = opt("host_key", plain_base64)?;
            let hostname = opt("hostname", host_word)?;
            let port = match m.get("port") {
                None | Some(Value::Null) => None,
                Some(p) => Some(
                    p.as_u64()
                        .and_then(|p| u16::try_from(p).ok())
                        .filter(|p| *p > 0)?,
                ),
            };
            // A machine with an address needs no alias: the address stands in (rule 1249).
            let ssh = s(m, "ssh")
                .or_else(|| host.clone())
                .filter(|h| argv_word(h))?;
            Some(Machine {
                name: s(m, "name")
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| id.clone()),
                kind: s(m, "kind").as_deref().and_then(Os::parse),
                flare: s(m, "flare")
                    .filter(|f| !f.trim().is_empty())
                    .unwrap_or_else(|| "flare".to_string()),
                id,
                ssh,
                user,
                host,
                port,
                key,
                known_hosts,
                host_key,
                hostname,
                // Neither goes to ssh: one that is not well formed is left out, not the machine.
                own_name: s(m, "own_name").filter(|n| !n.trim().is_empty()),
                icon: s(m, "icon").as_deref().and_then(ComputerIcon::parse),
            })
        })
        .collect()
}

/// Pure: the file's text for `machines`. A machine with no kind is written with none (rule 40: an unknown kind read
/// in is not turned into a guess).
pub fn machines_json(machines: &[Machine]) -> String {
    let list: Vec<Value> = machines
        .iter()
        .map(|m| {
            let mut v = json!({"id": m.id, "name": m.name, "ssh": m.ssh, "flare": m.flare});
            if let Some(k) = m.kind {
                v["kind"] = json!(match k {
                    Os::Mac => "mac",
                    Os::Pc => "pc",
                });
            }
            for (k, val) in [
                ("user", &m.user),
                ("host", &m.host),
                ("key", &m.key),
                ("known_hosts", &m.known_hosts),
                ("host_key", &m.host_key),
                ("hostname", &m.hostname),
                ("own_name", &m.own_name),
            ] {
                if let Some(val) = val {
                    v[k] = json!(val);
                }
            }
            if let Some(i) = m.icon {
                v["icon"] = json!(i.word());
            }
            if let Some(p) = m.port {
                v["port"] = json!(p);
            }
            v
        })
        .collect();
    serde_json::to_string_pretty(&json!({"machines": list})).unwrap_or_default()
}

/// A computer paired to reach this one (machine pairing PR 3, rule 1260): this computer has its key in an
/// `authorized_keys` file, and shows it in Linked machines. It is never a machine to open a tab on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Incoming {
    pub id: String,
    pub name: String,
    pub kind: Option<Os>,
    /// The address it paired from.
    pub address: String,
    /// The Flare version it said when it paired.
    pub version: String,
    /// Its key (the base64 field of its `authorized_keys` line): removing it removes that line.
    pub key: String,
    /// The key went into Windows' `administrators_authorized_keys` (an administrator account): removing it needs the
    /// elevated script. `Some(false)`: the user's own `authorized_keys`, with no prompt. None: an entry written before
    /// Flare kept this, so Remove asks the switch's `adminKeys` and the account instead (rule 1260).
    pub admin: Option<bool>,
}

/// Pure: the computers `machines_in.json` names. One whose key is not plain base64 is left out.
pub fn parse_incoming(raw: &str) -> Vec<Incoming> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(list) = v.get("linked_in").and_then(Value::as_array) else {
        return Vec::new();
    };
    let s = |m: &Value, k: &str| {
        m.get(k)
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default()
    };
    list.iter()
        .filter_map(|m| {
            let key = s(m, "key");
            let plain = plain_base64(&key);
            let id = s(m, "id");
            (plain && argv_word(&id)).then(|| Incoming {
                admin: m.get("admin").and_then(Value::as_bool),
                name: Some(s(m, "name"))
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| id.clone()),
                id,
                kind: Os::parse(&s(m, "kind")),
                address: s(m, "address"),
                version: s(m, "version"),
                key,
            })
        })
        .collect()
}

/// Pure: the text of `machines_in.json`.
pub fn incoming_json(list: &[Incoming]) -> String {
    let list: Vec<Value> = list
        .iter()
        .map(|m| {
            let mut v = json!({
                "id": m.id,
                "name": m.name,
                "address": m.address,
                "version": m.version,
                "key": m.key,
            });
            if let Some(a) = m.admin {
                v["admin"] = json!(a);
            }
            if let Some(k) = m.kind {
                v["kind"] = json!(match k {
                    Os::Mac => "mac",
                    Os::Pc => "pc",
                });
            }
            v
        })
        .collect();
    serde_json::to_string_pretty(&json!({"linked_in": list})).unwrap_or_default()
}

/// `machines_in.json` in the profile: the computers paired to reach this one.
pub fn incoming_file(profile: &Path) -> PathBuf {
    profile.join("machines_in.json")
}

/// `machines.json` in the profile.
pub fn machines_file(profile: &Path) -> PathBuf {
    profile.join("machines.json")
}

/// BLOCKING (a file read): a worker's call. A missing or broken file is no machine. Only for a read that is shown or
/// used: a read that is saved back uses [`load_machines`] (audit #3).
pub fn read_machines(path: &Path) -> Vec<Machine> {
    std::fs::read_to_string(path) // sync-ok: a link worker, the control channel's worker or a test, never the UI thread
        .map(|raw| parse_machines(no_bom(&raw)))
        .unwrap_or_default()
}

/// A leading BOM (Notepad's UTF-8) is dropped, so a hand-edited file still reads.
fn no_bom(raw: &str) -> &str {
    raw.strip_prefix('\u{feff}').unwrap_or(raw)
}

/// Pure (audit #3): the entries of `key` in `raw`, for a read that is saved back. Blank text is an empty list. Text
/// that is not JSON, no `key` list, or an entry that `parse` leaves out is an error: saving the list over such a file
/// would wipe what it holds.
fn strict<T>(raw: &str, key: &str, parse: fn(&str) -> Vec<T>) -> Result<Vec<T>, String> {
    let raw = no_bom(raw);
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let v: Value = serde_json::from_str(raw).map_err(|_| "it is not valid JSON".to_string())?;
    let Some(n) = v.get(key).and_then(Value::as_array).map(Vec::len) else {
        return Err(format!("it has no \"{key}\" list"));
    };
    let list = parse(raw);
    match n - list.len() {
        0 => Ok(list),
        1 => Err("one entry in it is not one Flare can use".into()),
        bad => Err(format!("{bad} entries in it are not ones Flare can use")),
    }
}

/// Pure (audit #3): the machines of `machines.json`, or why the file cannot be saved over.
pub fn parse_machines_strict(raw: &str) -> Result<Vec<Machine>, String> {
    strict(raw, "machines", parse_machines)
}

/// Pure (audit #3): the computers of `machines_in.json`, or why the file cannot be saved over.
pub fn parse_incoming_strict(raw: &str) -> Result<Vec<Incoming>, String> {
    strict(raw, "linked_in", parse_incoming)
}

/// BLOCKING (a file read), a worker's call (audit #3): the list in `path` for a read that is saved back. No file is an
/// empty list (a first run). A file that cannot be read, or that `parse` refuses, is the line that says so, and the
/// caller saves nothing.
pub fn load_list<T>(
    path: &Path,
    parse: fn(&str) -> Result<Vec<T>, String>,
) -> Result<Vec<T>, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let why = match std::fs::read_to_string(path) {
        // sync-ok: a worker's call
        Ok(raw) => match parse(&raw) {
            Ok(list) => return Ok(list),
            Err(why) => why,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => format!("it could not be read ({e})"),
    };
    Err(format!(
        "{name} was not changed: {why}. Fix the file or move it away, then try again."
    ))
}

/// BLOCKING: [`load_list`] for `machines.json`.
pub fn load_machines(path: &Path) -> Result<Vec<Machine>, String> {
    load_list(path, parse_machines_strict)
}

/// BLOCKING, a worker's call: the computers that `machines.json` surely lists, for what may be deleted or closed because a
/// computer is not in it. Or why nobody knows: Flare never saves a blank file, so one that is blank, not there, broken or
/// has an entry Flare cannot use is no list ([`load_machines`] takes the first two as an empty one).
pub fn sure_machines(path: &Path) -> Result<Vec<Machine>, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?; // sync-ok: a worker's call
    if no_bom(&raw).trim().is_empty() {
        return Err("it is blank".into());
    }
    parse_machines_strict(&raw)
}

/// Held while `machines.json` is read, changed and saved back: Add, Remove, a pairing and a machine that moved each
/// rewrite the whole list on a worker of their own, so two at once would lose a change. BLOCKING, a worker's call; never
/// held over a link or a prompt.
pub fn list_lock() -> std::sync::MutexGuard<'static, ()> {
    static LIST: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LIST.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// [`list_lock`] for `machines_in.json`: a Remove, a pairing on the host and the clean up of a turn off each rewrite
/// that list. BLOCKING, a worker's call; never held while a key goes in or out, which can wait at a prompt.
pub fn incoming_lock() -> std::sync::MutexGuard<'static, ()> {
    static INCOMING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    INCOMING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// BLOCKING: [`load_list`] for `machines_in.json`.
pub fn load_incoming(path: &Path) -> Result<Vec<Incoming>, String> {
    load_list(path, parse_incoming_strict)
}

/// The machines as the app reads them: a port, so a test needs no disk.
pub trait MachinesPort: Send + Sync {
    /// Every machine. BLOCKING for the real one: a worker's call.
    fn list(&self) -> Vec<Machine>;

    /// The machine called `id`.
    fn get(&self, id: &str) -> Option<Machine> {
        self.list().into_iter().find(|m| m.id == id)
    }
}

/// The profile's `machines.json`.
pub struct FileMachines {
    path: PathBuf,
}

impl FileMachines {
    pub fn new(profile: &Path) -> Self {
        Self {
            path: machines_file(profile),
        }
    }

    /// Writes the whole list at once (a temp file, then a rename, rule 36). BLOCKING: a worker's call.
    pub fn save(&self, machines: &[Machine]) -> std::io::Result<()> {
        flare_settings::atomic::write_atomic(&self.path, &machines_json(machines))
    }

    /// The list for a read that is saved back (audit #3): an unreadable or malformed file is an error. BLOCKING.
    pub fn load(&self) -> Result<Vec<Machine>, String> {
        load_machines(&self.path)
    }
}

impl MachinesPort for FileMachines {
    fn list(&self) -> Vec<Machine> {
        read_machines(&self.path)
    }
}

/// The folder a + menu row opens a remote shell in (remote sessions PR 7): `remote.open` reads this word as the host's
/// own home folder, which the viewer does not know. The tab shows the host's real folder once the host's first
/// `remote.status` names it (rule 1279), or its shell reports it.
pub const HOST_HOME: &str = "~";

/// Where Settings > Machines looks for Flare on a host it adds (remote sessions PR 7, rules 1207 and 1208), in this
/// order: on the login shell's PATH, then a PC's two installs (Stable, then Dev) under cmd's `%LOCALAPPDATA%`, the same
/// two under PowerShell's `$env:LOCALAPPDATA` (a PowerShell login shell with a space in the profile folder answers only
/// there), then where the Mac app keeps it. The first that answers `remote.hello` is the one saved.
pub const FLARE_CANDIDATES: [&str; 6] = [
    "flare",
    r"%LOCALAPPDATA%\StableFlare\current\FlareStable.exe",
    r"%LOCALAPPDATA%\Flare\current\Flare.exe",
    r"$env:LOCALAPPDATA\StableFlare\current\FlareStable.exe",
    r"$env:LOCALAPPDATA\Flare\current\Flare.exe",
    "/Applications/Flare.app/Contents/MacOS/flare",
];

/// Pure: how a candidate is quoted when it is probed, in the order to try (rule 1207), since the host's system is not
/// known until it answers. A PC path (a leading `%LOCALAPPDATA%`, `$env:LOCALAPPDATA` or a drive letter) gets the
/// PC's `cmd /c` form only; a `/` path gets the sh form only (no kind); a bare name gets the sh form, then the PC form.
pub fn probe_kinds(flare: &str) -> Vec<Option<Os>> {
    let b = flare.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    if drive
        || flare.starts_with(crate::remote_link::PC_LOCAL_APP_DATA)
        || flare.starts_with(crate::remote_link::PC_LOCAL_APP_DATA_PWSH)
    {
        vec![Some(Os::Pc)]
    } else if flare.starts_with('/') {
        vec![None]
    } else {
        vec![None, Some(Os::Pc)]
    }
}

/// Pure: the kind a machine is saved with once `flare`, probed in `answered`'s quoting, said hello and named `named`
/// (rule 1208). The kind is both the logo and the quoting every later link uses, so the host's own word is kept only
/// when its quoting is the one that answered; otherwise the quoting that answered is kept. A Windows host whose login
/// shell is Git Bash answers sh's form and names itself a PC: saved as a PC, its links would send `cmd /c` to bash,
/// which rewrites `/c` to `C:/`.
pub fn saved_kind(answered: Option<Os>, named: Option<Os>, flare: &str) -> Option<Os> {
    use crate::remote_link::remote_command;
    named
        .filter(|os| remote_command(Some(*os), flare) == remote_command(answered, flare))
        .or(answered)
}

/// Pure: the system `remote.hello` named (`mac`, `pc`); any other word is no kind (rule 40).
pub fn os_of_hello(word: &str) -> Option<Os> {
    Os::parse(word)
}

/// Pure: an id for a new machine named `name`: its letters and digits in lower case, a dash for the rest, never one
/// of `taken` (`-2`, `-3` and so on after it), always one plain argv word.
pub fn machine_id(name: &str, taken: &[String]) -> String {
    let mut base = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            base.push(c.to_ascii_lowercase());
        } else if !base.ends_with('-') && !base.is_empty() {
            base.push('-');
        }
    }
    let base = base.trim_end_matches('-');
    let base: String = if base.is_empty() { "machine" } else { base }
        .chars()
        .take(40)
        .collect();
    if !taken.contains(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken.contains(id))
        .unwrap_or(base)
}

/// Pure: the one red line a failed link check shows under the add form, or the grey line under a machine's row (owner
/// picks, remote sessions PR 7 and 2026-11-13). A protocol refusal says which side to update; the version line names both protocols, the
/// host's first, whichever end noticed (rule 278). `here` is this Flare's remote protocol.
pub fn failure_line(host: &str, e: &crate::remote_link::LinkError, here: u32) -> String {
    use crate::remote_link::LinkError;
    match e {
        LinkError::Refused(err) if err.code == flare_ctl::code::UNSUPPORTED_PROTOCOL => {
            let nums: Vec<u64> = err
                .message
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|s| s.parse().ok())
                .collect();
            let there = nums.iter().copied().find(|n| *n != u64::from(here));
            match there {
                Some(t) => format!(
                    "Flare there speaks remote protocol {t}, here {here}. Update {}.",
                    if t < u64::from(here) {
                        "it there"
                    } else {
                        "Flare here"
                    }
                ),
                None => err.message.clone(),
            }
        }
        LinkError::Refused(err) if err.code == flare_ctl::code::HOST_NOT_READY => {
            err.message.clone()
        }
        LinkError::Refused(err) => format!("{host} said: {}", err.message),
        // What ssh said, in plain words when it is one of the cases (rule 1250).
        LinkError::Down(m) => match crate::ssh_problem::sort_down(m) {
            Some(p) => p.line().to_string(),
            None => format!("No Flare answered over SSH on {host}."),
        },
    }
}

/// Pure: the one line a call naming an unknown machine is refused with: the name, and the names there are.
pub fn unknown_machine(id: &str, known: &[Machine]) -> String {
    if known.is_empty() {
        return format!("no machine called {id}: machines.json in Flare's profile names none");
    }
    let names: Vec<&str> = known.iter().map(|m| m.id.as_str()).collect();
    format!(
        "no machine called {id} in machines.json; the machines are {}",
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mac() -> Machine {
        Machine {
            id: "mac".into(),
            name: "Mac Mini".into(),
            kind: Some(Os::Mac),
            ssh: "mac-mini".into(),
            user: Some("max".into()),
            flare: "/Applications/Flare.app/Contents/MacOS/flare".into(),
            ..Default::default()
        }
    }

    /// Rule 36: a save is one whole file, read back the same; the temp file does not stay.
    #[test]
    fn a_saved_list_reads_back_the_same_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().expect("tmp");
        let file = FileMachines::new(dir.path());
        assert!(file.list().is_empty(), "no file is no machine");
        let pc = Machine {
            id: "pc".into(),
            name: "PC".into(),
            kind: Some(Os::Pc),
            ssh: "desk".into(),
            user: None,
            flare: "C:\\Program Files\\Flare\\flare.exe".into(),
            ..Default::default()
        };
        file.save(&[mac(), pc.clone()]).expect("save");
        assert_eq!(file.list(), vec![mac(), pc]);
        assert_eq!(file.get("mac"), Some(mac()));
        assert_eq!(file.get("nas"), None);
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["machines.json"]);
    }

    /// The name and icon given in Flare are kept; a word that is no icon is automatic, and the machine stays.
    #[test]
    fn a_machines_own_name_and_icon_read_back() {
        let mut m = mac();
        crate::computer_look::MachineEdit::Name("Studio".into()).apply(&mut m);
        m.icon = Some(ComputerIcon::Server);
        let raw = machines_json(std::slice::from_ref(&m));
        assert_eq!(parse_machines(&raw), [m.clone()]);
        assert_eq!(m.look(), Some(ComputerIcon::Server));
        let odd = parse_machines(&raw.replace("\"server\"", "\"toaster\""));
        assert_eq!(
            (odd[0].icon, odd[0].look()),
            (None, Some(ComputerIcon::Apple))
        );
        assert!(
            !machines_json(&[mac()]).contains("icon"),
            "nothing picked, nothing written"
        );
    }

    /// Audit #3: a read that is saved back. No file and a blank file are an empty list (a first run); a file that is
    /// not JSON, has no list, or has an entry Flare leaves out is an error, never an empty or shorter list.
    #[test]
    fn a_broken_list_file_is_an_error_and_no_file_is_an_empty_list() {
        let dir = tempfile::tempdir().expect("tmp");
        let file = FileMachines::new(dir.path());
        let path = machines_file(dir.path());
        let inp = incoming_file(dir.path());
        assert_eq!(file.load(), Ok(Vec::new()), "no file");
        assert_eq!(load_incoming(&inp), Ok(Vec::new()), "no file");
        std::fs::write(&path, "  \n").unwrap();
        assert_eq!(file.load(), Ok(Vec::new()), "a blank file");
        file.save(&[mac()]).unwrap();
        assert_eq!(file.load(), Ok(vec![mac()]));
        let good = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("\u{feff}{good}")).unwrap();
        assert_eq!(file.load(), Ok(vec![mac()]), "a BOM");
        // The documented hand edit with a trailing comma.
        let comma = good.replacen("}\n  ]", "},\n  ]", 1);
        assert_ne!(comma, good);
        for broken in [
            comma,
            "{}".to_string(),
            r#"{"machines":{}}"#.to_string(),
            good.replace("mac-mini", "-oProxyCommand=x"),
        ] {
            std::fs::write(&path, &broken).unwrap();
            let e = file.load().expect_err(&broken);
            assert!(e.starts_with("machines.json was not changed"), "{e}");
        }
        assert!(
            parse_machines_strict(r#"{"machines":[{"id":"a","ssh":"a"},{"id":"-b"}]}"#)
                .unwrap_err()
                .contains("one entry")
        );
        std::fs::write(&inp, "no").unwrap();
        assert!(
            load_incoming(&inp)
                .unwrap_err()
                .starts_with("machines_in.json")
        );
        // Bytes that are not UTF-8: the read itself fails.
        std::fs::write(&inp, [0xff, 0xfe, 0x00, 0xc3]).unwrap();
        assert!(load_incoming(&inp).is_err());
    }

    /// Rule 1260: the computers that reach this one read back as written; one whose key is no plain base64 (it would
    /// reach a script) or whose id is no plain word is left out.
    #[test]
    fn the_computers_that_reach_this_one_read_back_and_a_strange_key_is_left_out() {
        let mac = Incoming {
            id: "sam-s-mac-mini".into(),
            name: "Sam's Mac mini".into(),
            kind: Some(Os::Mac),
            address: "192.0.2.120".into(),
            version: "0.4.2".into(),
            key: "AAAAC3NzaC1lZDI1NTE5AAAAIA+/=".into(),
            admin: Some(true),
        };
        let text = incoming_json(std::slice::from_ref(&mac));
        assert_eq!(parse_incoming(&text), vec![mac.clone()]);
        // Which file holds the key is kept (rule 1260). An entry written before it was says nothing: None, never "the
        // user's own file", so Remove does not leave a key in the admin file behind.
        let old = text.replace("\"admin\": true", "\"x\": 1");
        assert_eq!(parse_incoming(&old)[0].admin, None);
        let unknown = Incoming {
            admin: None,
            ..mac.clone()
        };
        let written = incoming_json(std::slice::from_ref(&unknown));
        assert!(!written.contains("admin"), "{written}");
        assert_eq!(parse_incoming(&written), vec![unknown]);
        let evil = text.replace("AAAAC3NzaC1lZDI1NTE5AAAAIA+/=", "AAAA'; Remove-Item x");
        assert!(parse_incoming(&evil).is_empty());
        assert!(parse_incoming("{}").is_empty() && parse_incoming("no").is_empty());
        assert_eq!(
            incoming_file(Path::new("p")),
            Path::new("p").join("machines_in.json")
        );
    }

    /// Rule 1258: a Windows user name with a space is one user, kept as written; a user that is empty, starts with a
    /// dash, has a quote, a control character, `%` or `${`, or a space at either end is no user and its machine is
    /// left out. The pinned host key is kept with the machine (rule 1259), and one that is no plain base64 is refused.
    #[test]
    fn a_user_with_a_space_is_one_user_and_a_strange_one_is_left_out() {
        for ok in ["max", "Ada Smith", "J. O Neil", "user@corp", "DOMAIN\\max"] {
            assert!(user_word(ok), "{ok:?}");
        }
        for bad in [
            "",
            "-oProxyCommand=x",
            " max",
            "max ",
            "Jo O'Neil",
            "a\"b",
            "a\nb",
            "a%h",
            "${HOME}",
            "a`b",
        ] {
            assert!(!user_word(bad), "{bad:?}");
        }
        let pc = Machine {
            id: "pc".into(),
            name: "PC".into(),
            ssh: "192.0.2.139".into(),
            user: Some("Ada Smith".into()),
            flare: "flare".into(),
            host_key: Some("AAAAC3NzaC1lZDI1NTE5AAAAIA+/=".into()),
            ..Default::default()
        };
        let text = machines_json(std::slice::from_ref(&pc));
        assert_eq!(parse_machines(&text), vec![pc]);
        assert!(parse_machines(&text.replace("Ada Smith", "-oX")).is_empty());
        assert!(parse_machines(&text.replace("AAAAC3NzaC1lZDI1NTE5AAAAIA+/=", "AA AA")).is_empty());
    }

    /// Rule 40: a kind this build does not know reads as none and is not written back as a guess.
    #[test]
    fn an_unknown_kind_reads_as_none_and_is_written_as_none() {
        let raw = r#"{"machines":[{"id":"nas","ssh":"nas","kind":"beos"}]}"#;
        let ms = parse_machines(raw);
        assert_eq!(ms[0].kind, None);
        assert!(!machines_json(&ms).contains("kind"));
        assert_eq!(ms[0].name, "nas");
        assert_eq!(ms[0].flare, "flare");
    }

    #[test]
    fn an_unknown_machine_is_refused_with_the_names_there_are() {
        assert_eq!(
            unknown_machine("nas", &[mac()]),
            "no machine called nas in machines.json; the machines are mac"
        );
        assert!(unknown_machine("nas", &[]).contains("names none"));
    }

    #[test]
    fn a_new_machines_id_is_a_plain_word_from_its_name_and_never_one_taken() {
        assert_eq!(machine_id("Mac Mini", &[]), "mac-mini");
        assert_eq!(machine_id("  Sam's PC!! ", &[]), "sam-s-pc");
        assert_eq!(machine_id("---", &[]), "machine");
        assert_eq!(machine_id("Ærlig", &[]), "rlig");
        let taken = vec!["mac-mini".to_string(), "mac-mini-2".to_string()];
        assert_eq!(machine_id("Mac mini", &taken), "mac-mini-3");
        for n in ["Mac Mini", "-x", "a b c", "ÆØÅ"] {
            assert!(argv_word(&machine_id(n, &[])), "{n}");
        }
    }

    /// The owner's one red line: a version refusal says which side to update, whichever end noticed (rule 278).
    #[test]
    fn a_failed_check_is_one_line_that_says_what_to_do() {
        use crate::remote_link::LinkError;
        use flare_ctl::CtlError;
        let refused = |code: &str, msg: &str| LinkError::Refused(CtlError::new(code, msg));
        // The viewer noticed: "remote protocol 2 here, 1 there".
        let older = refused("unsupported_protocol", "remote protocol 2 here, 1 there");
        assert_eq!(
            failure_line("studio", &older, 2),
            "Flare there speaks remote protocol 1, here 2. Update it there."
        );
        // The host noticed, in its own words: "remote protocol 3 here, 2 there".
        let newer = refused("unsupported_protocol", "remote protocol 3 here, 2 there");
        assert_eq!(
            failure_line("studio", &newer, 2),
            "Flare there speaks remote protocol 3, here 2. Update Flare here."
        );
        let not_ready = refused("host_not_ready", "open Flare there once");
        assert_eq!(failure_line("desk", &not_ready, 1), "open Flare there once");
        assert_eq!(
            failure_line("desk", &LinkError::Down("the link ended".into()), 1),
            "No Flare answered over SSH on desk."
        );
        assert_eq!(
            failure_line("desk", &refused("unavailable", "no"), 1),
            "desk said: no"
        );
        // Rule 1250: what ssh said is the line when it is one of the cases.
        let said = |s: &str| LinkError::Down(format!("the link ended; ssh said: {s}"));
        assert_eq!(
            failure_line(
                "desk",
                &said("ssh: connect to host desk port 22: Connection refused"),
                1
            ),
            "Not answering"
        );
        assert_eq!(
            failure_line("desk", &said("max@desk: Permission denied (publickey)."), 1),
            "Not paired with this computer"
        );
        assert_eq!(
            failure_line("desk", &said("Host key verification failed."), 1),
            "Its identity changed. Pair again"
        );
        assert_eq!(
            failure_line(
                "desk",
                &said("ssh: Could not resolve hostname desk: No such host is known."),
                1
            ),
            "Can't find it on the network"
        );
        assert_eq!(
            failure_line("desk", &said("some other words"), 1),
            "No Flare answered over SSH on desk."
        );
        assert_eq!(os_of_hello("mac"), Some(Os::Mac));
        assert_eq!(os_of_hello("other"), None);
    }
}
