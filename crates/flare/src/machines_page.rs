//! Settings > Machines (remote sessions PR 7): what the page shows and what its buttons do.
//!
//! The page is `flare_settings::page::machines`; this is its door to the disk and the links. Every read and write and
//! every link check runs on a worker (rule 34) and answers with a [`MachinesMsg`] the Settings controller hands back
//! here. The machines are `machines.json` (`crate::machines`, saved whole at once, rule 36); the form's hosts are the
//! plain names of `~/.ssh/config` (`crate::ssh_config`); a check is `remote.hello` over the machine's own ssh command
//! (`remote_link::hello_over`), or over the e2e's loopback, never a real ssh in a test.
//!
//! Adding a machine checks its link first and saves only a machine that answered: Flare is looked for on the host's
//! PATH, then where a PC's installs and the Mac app keep it (`machines::FLARE_CANDIDATES`, each quoted as its path
//! implies, `machines::probe_kinds`), and the host's own `remote.hello` says its system (the logo, and how its login
//! shell is quoted). Every save sends the new list to the window
//! (`UiMsg::Machines`), so the + menu and the tabs' logos follow at once.

use crate::computer_look::{ComputerIcon, MachineEdit};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use flare_settings::kv::PrefStore;
use flare_settings::page::machines::{
    AddForm, INCOMING_PREFIX, LinkStatus, MachineOs, MachineRow, MachinesInfo, NEARBY_PREFIX,
    NearbyChoice, SshHost,
};
use flare_tabs::tabs::Os;

use crate::pair_keys::PairFiles;
use crate::pairing::{HostEvent, Me, NoPairNet, PairMsg, PairNet, Pairing, ViewerEvent};
use crate::sharing::{NoSharingOs, Sharing, SharingOs};

use crate::appctl::{Post, UiMsg};
use crate::host_os::HostKey;
use crate::machines::{
    FLARE_CANDIDATES, FileMachines, Incoming, Machine, MachinesPort, failure_line, incoming_file,
    incoming_json, load_incoming, machine_id, os_of_hello, parse_incoming, probe_kinds, saved_kind,
};
use crate::remote_link::LinkError;
use crate::settings_ctl::SettingsMsg;

/// What a host said to a check: its Flare version and its system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelloFacts {
    pub version: String,
    pub os: Option<Os>,
}

/// The page's disk and links. BLOCKING, every call: a worker's.
pub trait MachinesIo: Send + Sync {
    /// The machines to show or use. A broken file shows what can be read of it.
    fn list(&self) -> Vec<Machine>;
    /// Audit #3: the machines for a read that is saved back. A file that cannot be read, or that holds an entry Flare
    /// leaves out, is the line that says so (no file is an empty list), so a save never wipes what it holds.
    fn load(&self) -> Result<Vec<Machine>, String> {
        Ok(self.list())
    }
    /// Saves the whole list. The real one refuses to write over a file [`MachinesIo::load`] refuses (audit #3).
    fn save(&self, list: &[Machine]) -> Result<(), String>;
    /// The plain hosts of `~/.ssh/config`.
    fn ssh_hosts(&self) -> Vec<String>;
    /// The plain hosts of `~/.ssh/config`, each with the computer it reaches (its `HostName`), so the drop-down can
    /// leave out a host that is a computer listed nearby (rule 1285). A host with no `HostName` reaches its own name.
    fn named_ssh_hosts(&self) -> Vec<SshHost> {
        self.ssh_hosts().iter().map(|h| SshHost::plain(h)).collect()
    }
    /// `remote.hello` over the machine's link.
    fn probe(&self, m: &Machine) -> Result<HelloFacts, LinkError>;
    /// The computers paired to reach this one (machine pairing PR 3, rule 1260).
    fn list_in(&self) -> Vec<Incoming> {
        Vec::new()
    }
    /// Audit #3: [`MachinesIo::load`] for the computers paired to reach this one.
    fn load_in(&self) -> Result<Vec<Incoming>, String> {
        Ok(self.list_in())
    }
    fn save_in(&self, _list: &[Incoming]) -> Result<(), String> {
        Ok(())
    }
    /// Empties the list when Computer sharing turns off. Its clean up removes every key Flare added by its tag, so
    /// this one write may replace a file that cannot be read (audit #3).
    fn clear_in(&self) -> Result<(), String> {
        self.save_in(&[])
    }
    /// The systems found for the SSH hosts before (rule 1278), by host. None by default.
    fn known_os(&self) -> HashMap<HostKey, MachineOs> {
        HashMap::new()
    }
    /// Looks up the system a host runs (its SSH greeting, then `uname -s` over ssh, `host_os`). None by default: no
    /// look is made.
    fn find_os(&self, _host: &SshHost) -> Option<MachineOs> {
        None
    }
    /// Keeps what was found, so the logos show at once the next time.
    fn remember_os(&self, _found: &[(HostKey, MachineOs)]) {}
}

/// The real disk and links: the profile's `machines.json` and `machines_in.json`, the home folder's ssh config, ssh
/// (or under `--e2e` the scenario's loopback command, `FLARE_E2E_REMOTE_COMMAND`).
pub struct RealMachinesIo {
    file: FileMachines,
    in_file: PathBuf,
    os_file: PathBuf,
    home: PathBuf,
    loopback: Option<Vec<String>>,
    /// The SSH hosts' systems are looked up (rule 1278): never under `--e2e`, where no real host is reached.
    look_up_os: bool,
}

impl RealMachinesIo {
    pub fn new(profile: &std::path::Path, home: PathBuf, loopback: Option<Vec<String>>) -> Self {
        Self {
            file: FileMachines::new(profile),
            in_file: incoming_file(profile),
            os_file: crate::host_os::cache_file(profile),
            home,
            look_up_os: loopback.is_none(),
            loopback,
        }
    }

    /// Whether the SSH hosts' systems are looked up (the window turns it off under `--e2e`).
    pub fn with_os_lookup(mut self, on: bool) -> Self {
        self.look_up_os = on && self.loopback.is_none();
        self
    }
}

impl MachinesIo for RealMachinesIo {
    fn list(&self) -> Vec<Machine> {
        self.file.list()
    }

    fn load(&self) -> Result<Vec<Machine>, String> {
        self.file.load()
    }

    fn save(&self, list: &[Machine]) -> Result<(), String> {
        // Never over a file that could not be read whole (audit #3): the user's hand edit stays to be fixed.
        self.file.load()?;
        self.file
            .save(list)
            .map_err(|e| format!("machines.json could not be saved: {e}"))
    }

    fn list_in(&self) -> Vec<Incoming> {
        std::fs::read_to_string(&self.in_file) // sync-ok: a worker's call
            .map(|raw| parse_incoming(raw.strip_prefix('\u{feff}').unwrap_or(&raw)))
            .unwrap_or_default()
    }

    fn load_in(&self) -> Result<Vec<Incoming>, String> {
        load_incoming(&self.in_file)
    }

    fn save_in(&self, list: &[Incoming]) -> Result<(), String> {
        // Never over a file that could not be read whole (audit #3): it is the record of the keys added.
        load_incoming(&self.in_file)?;
        flare_settings::atomic::write_atomic(&self.in_file, &incoming_json(list))
            .map_err(|e| format!("machines_in.json could not be saved: {e}"))
    }

    fn clear_in(&self) -> Result<(), String> {
        flare_settings::atomic::write_atomic(&self.in_file, &incoming_json(&[]))
            .map_err(|e| format!("machines_in.json could not be saved: {e}"))
    }

    fn ssh_hosts(&self) -> Vec<String> {
        crate::ssh_config::hosts_of_home(&self.home)
    }

    fn named_ssh_hosts(&self) -> Vec<SshHost> {
        crate::ssh_config::named_hosts_of_home(&self.home)
    }

    fn known_os(&self) -> HashMap<HostKey, MachineOs> {
        crate::host_os::read_cache(&self.os_file)
            .into_iter()
            .map(|(k, (os, _))| (k, os))
            .collect()
    }

    fn find_os(&self, host: &SshHost) -> Option<MachineOs> {
        if !self.look_up_os {
            return None;
        }
        crate::host_os::find_os(&crate::host_os::RealLookup, host)
    }

    fn remember_os(&self, found: &[(HostKey, MachineOs)]) {
        if let Err(e) = crate::host_os::remember(&self.os_file, found, crate::host_os::now_secs()) {
            log::warn!("{e}");
        }
    }

    fn probe(&self, m: &Machine) -> Result<HelloFacts, LinkError> {
        let argv = match &self.loopback {
            Some(l) => l.clone(),
            None => crate::remote_link::ssh_argv_ready(&crate::remote_link::ssh_exe(), m)
                .ok_or_else(|| {
                    LinkError::Down(format!("cannot build the ssh command for {}", m.ssh))
                })?,
        };
        crate::remote_link::hello_over(&argv).map(|info| HelloFacts {
            version: info.flare_version,
            os: os_of_hello(&info.os),
        })
    }
}

/// The scenes' machines (`--scene settings --settings-page machines`): a Mac that answers and a PC that does not, and
/// two ssh hosts. Nothing is read or saved, and no link is started.
pub struct SceneMachinesIo;

impl MachinesIo for SceneMachinesIo {
    fn list(&self) -> Vec<Machine> {
        vec![
            Machine {
                id: "mac-mini".into(),
                name: "Mac Mini".into(),
                kind: Some(Os::Mac),
                ssh: "mac".into(),
                user: None,
                flare: "flare".into(),
                ..Default::default()
            },
            Machine {
                id: "desk".into(),
                name: "Desk".into(),
                kind: Some(Os::Pc),
                ssh: "desk".into(),
                user: None,
                flare: "flare".into(),
                ..Default::default()
            },
        ]
    }
    fn save(&self, _list: &[Machine]) -> Result<(), String> {
        Ok(())
    }
    fn ssh_hosts(&self) -> Vec<String> {
        vec!["mac".into(), "desk".into(), "studio".into()]
    }
    fn probe(&self, m: &Machine) -> Result<HelloFacts, LinkError> {
        if m.ssh == "mac" {
            Ok(HelloFacts {
                version: crate::app_facts::version().to_string(),
                os: Some(Os::Mac),
            })
        } else {
            Err(LinkError::Down("the scene starts no link".into()))
        }
    }
}

/// A worker's answer for the page.
#[derive(Debug)]
pub enum MachinesMsg {
    /// The machines, the computers that reach this one, the ssh hosts and the systems found for them before, read.
    Loaded {
        machines: Vec<Machine>,
        incoming: Vec<Incoming>,
        hosts: Vec<SshHost>,
        known_os: HashMap<HostKey, MachineOs>,
        /// Audit #3: why `machines.json` or `machines_in.json` cannot be saved over (a hand edit that broke it), shown
        /// as a notice. The lists show what could be read.
        problem: Option<String>,
    },
    /// One SSH host's system was looked up (rule 1278): what was found, None when nothing answered.
    HostOs { key: HostKey, os: Option<MachineOs> },
    /// A computer that reaches this one was removed (its key with it): the new list, or the line that says what stays.
    RemovedIn(Result<Vec<Incoming>, String>),
    /// Pairing (machine pairing PR 3).
    Pair(PairMsg),
    /// One machine's check: its Flare version, or the line that says why not.
    Checked {
        id: String,
        result: Result<String, String>,
    },
    /// The add form's check and save: the new list, or the form's red line.
    Added(Result<(Vec<Machine>, String), String>),
    /// A machine was removed: the new list, or the line that says why it stays (audit #43).
    Removed(Result<Vec<Machine>, String>),
    /// The menu of a computer's header changed a machine's name or icon: to be saved here.
    Edit { id: String, edit: MachineEdit },
    /// It was saved: the new list, or the line that says why not.
    Edited(Vec<Machine>),
    /// The Computer sharing switch's worker (machine pairing PR 2).
    Sharing(crate::sharing::SharingMsg),
}

/// The page's state on the UI thread.
pub struct MachinesPage {
    io: Arc<dyn MachinesIo>,
    post: Post,
    machines: Vec<Machine>,
    /// Each machine's last check in this run: its version and status.
    checks: HashMap<String, (String, LinkStatus)>,
    hosts: Vec<SshHost>,
    add: AddForm,
    /// A read is on its way (the page shows what it had until then).
    loading: bool,
    /// This computer's Computer sharing switch (machine pairing PR 2, rule 1252).
    sharing: Sharing,
    /// The computers paired to reach this one (machine pairing PR 3, rule 1260).
    incoming: Vec<Incoming>,
    /// Pairing: the nearby computers, the viewer's request, the host's listener and code dialog (PR 3).
    pairing: Pairing,
    /// The systems of the SSH hosts (rule 1278): found before (the cache) or in this visit.
    host_os: HashMap<HostKey, MachineOs>,
    /// The hosts being looked up now, and those looked up in this visit of the page (once a visit each).
    finding: HashSet<HostKey>,
    looked: HashSet<HostKey>,
}

/// Runs `f` on a named worker; a failure to start is logged.
fn worker(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::warn!("could not start {name}: {e}");
    }
}

fn os_of(kind: Option<Os>) -> Option<MachineOs> {
    kind.map(|k| match k {
        Os::Mac => MachineOs::Mac,
        Os::Pc => MachineOs::Pc,
    })
}

/// Pure: the machine the dialog names, before Flare is looked for on it (rule 1251): an SSH host as it is; a typed
/// address as its own host, with the User field's name (or the `user@` before the address) and a `:port` after it. Its
/// name is the host or the address. The one red line when it names none.
pub fn new_machine(form: &AddForm) -> Result<Machine, String> {
    use crate::machines::argv_word;
    use flare_settings::page::machines::TYPE_ADDRESS;
    let pick = form.pick.as_str();
    if pick == TYPE_ADDRESS {
        let mut address = form.address.trim();
        let mut user = form.user.trim().to_string();
        // A `user@` before the address is its user, unless the User field names one (the field wins); it never stays
        // in the address, where ssh would read it as the user again and "linked already" would miss it.
        if let Some((u, rest)) = address.split_once('@') {
            if user.is_empty() {
                user = u.to_string();
            }
            address = rest;
        }
        if address.contains('@') {
            return Err("Type the address with one @ at most.".into());
        }
        // One colon and digits after it is a port; an IPv6 address (several colons) is left whole, and one in brackets
        // may have a port after them (`[fe80::1]:2222`).
        let mut port = None;
        let parse_port = |p: &str| {
            p.parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| "Type a port from 1 to 65535 after the colon.".to_string())
        };
        if let Some(inner) = address.strip_prefix('[') {
            let Some((a, rest)) = inner.split_once(']') else {
                return Err("Type the address with no spaces.".into());
            };
            if let Some(p) = rest.strip_prefix(':') {
                port = Some(parse_port(p)?);
            } else if !rest.is_empty() {
                return Err("Type the address with no spaces.".into());
            }
            address = a;
        } else if address.matches(':').count() == 1
            && let Some((a, p)) = address.split_once(':')
        {
            port = Some(parse_port(p)?);
            address = a;
        }
        if address.is_empty() {
            return Err("Type an address.".into());
        }
        if !argv_word(address) {
            return Err("Type the address with no spaces.".into());
        }
        if !user.is_empty() && !argv_word(&user) {
            return Err("Type the user name with no spaces.".into());
        }
        return Ok(Machine {
            name: address.to_string(),
            ssh: address.to_string(),
            host: Some(address.to_string()),
            user: (!user.is_empty()).then_some(user),
            port,
            ..Machine::default()
        });
    }
    // A nearby computer (machine pairing PR 3) is paired with its code, not added here; its id is no plain word.
    if !argv_word(pick) {
        return Err("Pick a machine.".into());
    }
    Ok(Machine {
        name: pick.to_string(),
        ssh: pick.to_string(),
        ..Machine::default()
    })
}

impl MachinesPage {
    /// The page with a sharing switch that sets nothing up (`NoSharingOs`) and keeps its state in memory, until the
    /// window hands over the OS calls ([`Self::with_sharing_os`]) and Settings its store ([`Self::use_prefs`]).
    pub fn new(io: Arc<dyn MachinesIo>, post: Post) -> Self {
        let sharing = Sharing::new(
            Arc::new(NoSharingOs),
            PrefStore::memory(),
            Arc::clone(&post),
        );
        let pairing = Pairing::new(
            Arc::new(NoPairNet),
            Arc::new(NoSharingOs),
            None,
            Me::this_computer(),
            Arc::clone(&post),
        );
        Self {
            io,
            post,
            machines: Vec::new(),
            checks: HashMap::new(),
            hosts: Vec::new(),
            add: AddForm::default(),
            loading: false,
            sharing,
            incoming: Vec::new(),
            pairing,
            host_os: HashMap::new(),
            finding: HashSet::new(),
            looked: HashSet::new(),
        }
    }

    /// The OS calls the sharing switch makes (the real ones in the app, a fake in the tests).
    pub fn with_sharing_os(mut self, os: Arc<dyn SharingOs>) -> Self {
        self.pairing.set_os(Arc::clone(&os));
        self.sharing = Sharing::new(os, PrefStore::memory(), Arc::clone(&self.post));
        self.sync_host();
        self
    }

    /// Pairing (machine pairing PR 3): the network (`RealPairNet` in the app, a fake in the tests), Flare's key and
    /// known hosts in `files`, and this computer as it says itself.
    pub fn with_pairing(mut self, net: Arc<dyn PairNet>, files: PairFiles, me: Me) -> Self {
        let os = self.sharing.os();
        self.pairing.host(false, &self.io);
        self.pairing = Pairing::new(net, os, Some(files), me, Arc::clone(&self.post));
        self.sync_host();
        self
    }

    /// The settings store: the switch reads where it was left (on after a restart) and saves there from now on.
    pub fn use_prefs(&mut self, prefs: PrefStore) {
        self.sharing = Sharing::new(self.sharing.os(), prefs, Arc::clone(&self.post));
        self.sync_host();
    }

    /// The Computer sharing switch.
    pub fn sharing(&self) -> &Sharing {
        &self.sharing
    }

    /// Pairing's state (the host's code dialog).
    pub fn pairing(&self) -> &Pairing {
        &self.pairing
    }

    /// The host listens and is announced exactly while Computer sharing is on (rule 1256).
    fn sync_host(&mut self) {
        // The host's requests note an admin key in the switch's store, and turning off waits for them (rule 1258).
        self.pairing.set_prefs(self.sharing.prefs());
        self.sharing.set_before_off(self.pairing.drain());
        let on = self.sharing.is_on();
        // No pairing port free: the sharing dialog says so once (rule 1256); SSH itself stays shared.
        if let Some(line) = self.pairing.host(on, &self.io) {
            self.sharing.notice(line);
        }
    }

    /// The Computer sharing switch was flipped. Turning it off forgets the computers that reached this one: their keys
    /// go with the clean up (rule 1255). The host stops taking requests first, and the clean up waits for one that
    /// runs, so a key it adds meanwhile is cleaned up too (rule 1258).
    pub fn sharing_switch(&mut self, on: bool) {
        let was = self.sharing.is_on();
        if was && !on {
            self.pairing.host(false, &self.io);
        }
        self.sharing.switch(on);
        if was && !on {
            self.incoming.clear();
            // A request that still runs writes the list as it ends (its own entry, or the list from before it): the
            // list is emptied only after it ended, so no computer whose key the clean up removes stays listed.
            let (io, drain) = (Arc::clone(&self.io), self.pairing.drain());
            worker("flare-machines-save", move || {
                drain();
                let _one = crate::machines::incoming_lock();
                if let Err(e) = io.clear_in() {
                    log::warn!("{e}");
                }
            });
        }
        self.sync_host();
    }

    /// A button of the sharing dialog.
    pub fn sharing_button(&mut self, id: &str) {
        self.sharing.button(id);
        self.sync_host();
    }

    /// Escape, or the Settings tab closing: the sharing dialog's way out.
    pub fn sharing_dismiss(&mut self) {
        self.sharing.dismiss();
        self.sync_host();
    }

    /// Decline in the host's code dialog (or Escape there): the request ends (rule 1257).
    pub fn decline(&mut self) {
        self.pairing.decline();
    }

    fn say(post: &Post, m: MachinesMsg) {
        post(UiMsg::Settings(SettingsMsg::Machines(m)));
    }

    /// What the page shows now.
    pub fn info(&self) -> MachinesInfo {
        MachinesInfo {
            machines: self
                .machines
                .iter()
                .map(|m| {
                    let (version, status) = self.checks.get(&m.id).cloned().unwrap_or_default();
                    MachineRow {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        // A machine that never said its system draws the one found for its SSH host (rule 1278).
                        os: os_of(m.kind).or_else(|| self.os_of_machine(m)),
                        icon: m.icon.map_or("", ComputerIcon::word),
                        address: m.target().to_string(),
                        version,
                        status,
                    }
                })
                .chain(self.incoming.iter().map(|m| MachineRow {
                    // A computer that reaches this one is linked while its key is here (rule 1260).
                    id: format!("{INCOMING_PREFIX}{}", m.id),
                    name: m.name.clone(),
                    os: os_of(m.kind),
                    icon: "",
                    address: m.address.clone(),
                    version: m.version.clone(),
                    status: LinkStatus::Linked,
                }))
                .collect(),
            ssh_hosts: self
                .hosts
                .iter()
                .map(|h| SshHost {
                    os: self.os_of_host(h),
                    ..h.clone()
                })
                .collect(),
            nearby: self
                .pairing
                .nearby()
                .iter()
                .map(|n| NearbyChoice {
                    id: n.id.clone(),
                    name: n.name.clone(),
                    os: os_of(n.os),
                    addrs: n.addrs.iter().map(|a| a.to_string()).collect(),
                })
                .collect(),
            add: self.add.clone(),
            sharing: self.sharing.info(),
        }
    }

    /// The page came to the front: the machines and the hosts are read again on a worker; the machines not checked in
    /// this run are checked once it answers.
    pub fn page_shown(&mut self) {
        if self.loading {
            return;
        }
        self.loading = true;
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        worker("flare-machines-read", move || {
            let machines = io.list();
            let incoming = io.list_in();
            let problem = io.load().err().or_else(|| io.load_in().err());
            let hosts = io.named_ssh_hosts();
            let known_os = io.known_os();
            Self::say(
                &post,
                MachinesMsg::Loaded {
                    machines,
                    incoming,
                    hosts,
                    known_os,
                    problem,
                },
            );
        });
    }

    /// The system Flare learnt by connecting to the computer an SSH host reaches (rule 1300; Max, 2026-11-18: the
    /// logo should come by itself once the computer is connected): a linked machine's `kind`, which its own
    /// `remote.hello` or the pairing said, for the host it names or one that reaches the same computer; else a computer
    /// that reaches this one, by the address it paired from. None while no link said it.
    fn os_learnt(&self, h: &SshHost) -> Option<MachineOs> {
        use flare_settings::page::machines::same_host;
        self.machines
            .iter()
            .filter(|m| m.kind.is_some())
            .find(|m| m.ssh == h.alias || same_host(m.target(), &h.host_name))
            .map(|m| m.kind)
            .or_else(|| {
                self.incoming
                    .iter()
                    .filter(|m| m.kind.is_some())
                    .find(|m| same_host(&m.address, &h.host_name))
                    .map(|m| m.kind)
            })
            .and_then(os_of)
    }

    /// The logo an SSH host draws in the drop-down: what a link said (rule 1300), else what its greeting or `uname`
    /// said (rule 1278), else none.
    fn os_of_host(&self, h: &SshHost) -> Option<MachineOs> {
        self.os_learnt(h)
            .or_else(|| self.host_os.get(&crate::host_os::key_of(h)).copied())
    }

    /// Keeps what a link said about an SSH host's computer in `host_os.json` (rule 1300), on a worker, so the logo
    /// stays after the machine is removed. True when something new was learnt.
    fn keep_learnt_os(&mut self) -> bool {
        let learnt: Vec<(HostKey, MachineOs)> = self
            .hosts
            .iter()
            .filter_map(|h| {
                let os = self.os_learnt(h)?;
                let key = crate::host_os::key_of(h);
                (self.host_os.get(&key) != Some(&os)).then_some((key, os))
            })
            .collect();
        if learnt.is_empty() {
            return false;
        }
        self.host_os.extend(learnt.iter().cloned());
        let io = Arc::clone(&self.io);
        worker("flare-machines-os-keep", move || io.remember_os(&learnt));
        true
    }

    /// The system found for a saved machine's SSH host (rule 1278): the host it names, else one that reaches the same
    /// computer. Shown only: a machine's `kind` stays what its host said.
    fn os_of_machine(&self, m: &Machine) -> Option<MachineOs> {
        let target = m.target();
        self.hosts
            .iter()
            .filter(|h| h.alias == m.ssh)
            .chain(self.hosts.iter().filter(|h| h.host_name == target))
            .find_map(|h| self.host_os.get(&crate::host_os::key_of(h)).copied())
    }

    /// Looks up the system of each SSH host not looked up in this visit (rule 1278), at most `host_os::WORKERS` at
    /// once, each answering as it is found; what was found is kept on disk once all answered. A host that is a
    /// computer listed nearby is not looked up: it is not in the drop-down (rule 1285).
    fn find_host_os(&mut self) {
        let nearby = self.info().nearby;
        let todo: Vec<SshHost> = self
            .hosts
            .iter()
            .filter(|h| !self.looked.contains(&crate::host_os::key_of(h)))
            .filter(|h| {
                !nearby
                    .iter()
                    .any(|n| flare_settings::page::machines::same_computer(h, n))
            })
            .cloned()
            .collect();
        if todo.is_empty() {
            return;
        }
        for h in &todo {
            let key = crate::host_os::key_of(h);
            self.looked.insert(key.clone());
            self.finding.insert(key);
        }
        let n = todo.len().min(crate::host_os::WORKERS);
        let queue = Arc::new(std::sync::Mutex::new(todo));
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        worker("flare-machines-os", move || {
            let found = Arc::new(std::sync::Mutex::new(Vec::new()));
            let lookers: Vec<_> = (0..n)
                .filter_map(|i| {
                    let (io, post, queue, found) = (
                        Arc::clone(&io),
                        Arc::clone(&post),
                        Arc::clone(&queue),
                        Arc::clone(&found),
                    );
                    std::thread::Builder::new()
                        .name(format!("flare-machines-os-{i}"))
                        .spawn(move || Self::look_up(&*io, &post, &queue, &found))
                        .map_err(|e| log::warn!("could not start a system lookup: {e}"))
                        .ok()
                })
                .collect();
            for l in lookers {
                let _ = l.join(); // sync-ok: the lookup's own worker waits for its lookers
            }
            let found = std::mem::take(
                &mut *found
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            io.remember_os(&found);
        });
    }

    /// BLOCKING: one looker takes the hosts from the queue until it is empty and says each answer.
    fn look_up(
        io: &dyn MachinesIo,
        post: &Post,
        queue: &std::sync::Mutex<Vec<SshHost>>,
        found: &std::sync::Mutex<Vec<(HostKey, MachineOs)>>,
    ) {
        loop {
            let next = queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop();
            let Some(h) = next else {
                return;
            };
            let key = crate::host_os::key_of(&h);
            let os = io.find_os(&h);
            if let Some(os) = os {
                found
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((key.clone(), os));
            }
            Self::say(post, MachinesMsg::HostOs { key, os });
        }
    }

    /// Checks these machines one after the other on one worker.
    fn check(&mut self, ids: Vec<String>) {
        let list: Vec<Machine> = self
            .machines
            .iter()
            .filter(|m| ids.contains(&m.id))
            .cloned()
            .collect();
        if list.is_empty() {
            return;
        }
        for m in &list {
            let version = self
                .checks
                .get(&m.id)
                .map(|(v, _)| v.clone())
                .unwrap_or_default();
            self.checks
                .insert(m.id.clone(), (version, LinkStatus::Checking));
        }
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        let here = flare_ctl::REMOTE_PROTOCOL;
        worker("flare-machines-check", move || {
            for m in list {
                let result = io
                    .probe(&m)
                    .map(|f| f.version)
                    .map_err(|e| failure_line(m.target(), &e, here));
                Self::say(&post, MachinesMsg::Checked { id: m.id, result });
            }
        });
    }

    /// The ⋯ menu's Test.
    pub fn test(&mut self, id: &str) {
        self.check(vec![id.to_string()]);
    }

    /// The ⋯ menu's Remove: the list without it, saved on a worker. A computer that reaches this one goes with its key
    /// (rule 1260).
    pub fn remove(&mut self, id: &str) {
        if let Some(id) = id.strip_prefix(INCOMING_PREFIX) {
            let Some(gone) = self.incoming.iter().find(|m| m.id == id).cloned() else {
                return;
            };
            let (io, post, os, prefs) = (
                Arc::clone(&self.io),
                Arc::clone(&self.post),
                self.sharing.os(),
                self.sharing.prefs(),
            );
            // Only a key in the admin file needs the UAC prompt (rule 1260). An older entry that does not say where its
            // key went asks the switch's `adminKeys` and the account, so a key in the admin file is never left there.
            worker("flare-machines-save", move || {
                let admin = gone.admin.unwrap_or_else(|| {
                    flare_settings::machine_prefs::admin_keys(&prefs) || os.windows_admin()
                });
                // The list is read before the key goes (audit #3): a file that cannot be read is never saved over,
                // and the key stays with its record.
                let key_out = io
                    .load_in()
                    .and_then(|_| crate::sharing::remove_key(&*os, &gone.key, admin));
                // The prompt may have waited a while: the list is read again, so a computer paired meanwhile stays.
                // Held until the answer is posted, so the later list also arrives last.
                let _one = crate::machines::incoming_lock();
                let answer = key_out.and_then(|()| {
                    let list = without_key(io.load_in()?, &gone.key);
                    io.save_in(&list).map(|()| list)
                });
                Self::say(&post, MachinesMsg::RemovedIn(answer));
            });
            return;
        }
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        let id = id.to_string();
        worker("flare-machines-save", move || {
            // Held until the answers are posted, so of two removes the later list also arrives last.
            let _one = crate::machines::list_lock();
            // Audit #3 and #43: a file that cannot be read is never saved over, and a failed save is shown.
            let answer = io.load().and_then(|all| {
                let list: Vec<Machine> = all.into_iter().filter(|m| m.id != id).collect();
                io.save(&list).map(|()| list)
            });
            match &answer {
                Ok(list) => post(UiMsg::Machines(list.clone())),
                Err(e) => log::warn!("{e}"),
            }
            Self::say(&post, MachinesMsg::Removed(answer));
        });
    }

    /// Saves a machine's new name or icon. The window shows it already; when it cannot be saved the window takes the
    /// change back itself and says why. It gets no list then: a file that cannot be read would give an empty one.
    fn edit(&self, id: String, edit: MachineEdit) {
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        worker("flare-machines-save", move || {
            // As a remove: the later list also arrives last.
            let _one = crate::machines::list_lock();
            let answer = io.load().and_then(|mut list| {
                if let Some(m) = list.iter_mut().find(|m| m.id == id) {
                    edit.apply(m);
                    io.save(&list)?;
                }
                Ok(list)
            });
            match answer {
                Ok(list) => {
                    post(UiMsg::Machines(list.clone()));
                    Self::say(&post, MachinesMsg::Edited(list));
                }
                Err(line) => {
                    log::warn!("{line}");
                    post(UiMsg::MachineUnsaved { id, line });
                }
            }
        });
    }

    /// "+ Add a machine": the dialog opens with nothing picked ("Pick a machine"), Add waiting for a pick (rule 1251).
    /// The computers with Computer sharing on are looked for while it is open (rule 1256).
    pub fn open_form(&mut self) {
        self.add = AddForm {
            open: true,
            ..AddForm::default()
        };
        self.pairing.browse(true);
        // A host that answered nothing (off, or a VPN not up yet) is looked at again each time the dialog opens, so its
        // logo comes once it can be reached (rule 1300); one with a system is not.
        let (finding, found) = (&self.finding, &self.host_os);
        self.looked
            .retain(|k| finding.contains(k) || found.contains_key(k));
        self.find_host_os();
    }

    /// Cancel: the dialog closes, a pairing request ends (the other computer's code dialog closes with it), and no
    /// more computers are looked for. A link check that runs keeps the dialog until it answers.
    pub fn cancel_form(&mut self) {
        if !self.add.busy || self.add.pairing() {
            self.pairing.end_viewer();
            self.pairing.browse(false);
            self.add = AddForm::default();
        }
    }

    /// A pick in the Machine drop-down: a nearby computer (Flare connects and the other computer shows its code), an
    /// SSH host or "Type an address". A new pick clears the red line and ends any older pairing request.
    pub fn set_pick(&mut self, id: &str) {
        if id == self.add.pick && self.add.pairing() && self.pairing.viewer_to().is_some() {
            return;
        }
        self.add.pick = id.to_string();
        self.add.error = None;
        self.add.code.clear();
        self.add.ready = false;
        self.add.code_for.clear();
        self.pairing.end_viewer();
        if let Some(near) = id.strip_prefix(NEARBY_PREFIX) {
            match self.pairing.nearby_by_id(near) {
                Some(n) => {
                    self.add.code_for = n.name.clone();
                    self.pairing.start_viewer(near, Arc::clone(&self.io));
                }
                None => self.add.error = Some("Not answering".into()),
            }
        }
    }

    /// What is typed in the "Code shown on <name>" field (no rebuild: it keeps its caret). It clears the red line.
    pub fn set_code(&mut self, text: &str) {
        self.add.code = text.to_string();
        self.add.error = None;
    }

    /// What is typed in the Address field (no rebuild of the field: it keeps its caret). It clears the red line.
    pub fn set_address(&mut self, text: &str) {
        self.add.address = text.to_string();
        self.add.error = None;
    }

    /// What is typed in the optional User field.
    pub fn set_user(&mut self, text: &str) {
        self.add.user = text.to_string();
    }

    /// Add: the machine picked, or the address typed, is checked (Flare looked for where it may be) and saved once it
    /// answered.
    pub fn submit(&mut self) {
        if self.add.busy || !self.add.open {
            return;
        }
        // A nearby computer: the typed code goes to its request (rule 1257).
        if self.add.pairing() {
            if !self.add.can_add() {
                return;
            }
            let Some(digits) = crate::pair_wire::code_digits(&self.add.code) else {
                return;
            };
            if self.pairing.send_code(digits) {
                self.add.busy = true;
                self.add.error = None;
            }
            return;
        }
        let base = match new_machine(&self.add) {
            Ok(m) => m,
            Err(line) => {
                self.add.error = Some(line);
                return;
            }
        };
        if let Some(m) = self
            .machines
            .iter()
            .find(|m| m.target() == base.target() && m.port == base.port)
        {
            self.add.error = Some(format!(
                "{} is linked already, as {}.",
                base.target(),
                m.name
            ));
            return;
        }
        self.add.busy = true;
        self.add.error = None;
        let (io, post) = (Arc::clone(&self.io), Arc::clone(&self.post));
        worker("flare-machines-add", move || {
            // The list's lock is held until the answers are posted, so the later of two lists also arrives last.
            let (answer, _one) = match Self::add_on_worker(&*io, &base) {
                Ok((list, version, one)) => (Ok((list, version)), Some(one)),
                Err(line) => (Err(line), None),
            };
            if let Ok((list, _)) = &answer {
                post(UiMsg::Machines(list.clone()));
            }
            Self::say(&post, MachinesMsg::Added(answer));
        });
    }

    /// BLOCKING: finds Flare on the machine `base` names (its address, port and user kept), then saves it; the new
    /// list, the version it said and the list's lock (the caller posts the list under it), or the dialog's line.
    fn add_on_worker(
        io: &dyn MachinesIo,
        base: &Machine,
    ) -> Result<(Vec<Machine>, String, std::sync::MutexGuard<'static, ()>), String> {
        let here = flare_ctl::REMOTE_PROTOCOL;
        let host = base.target().to_string();
        let host = host.as_str();
        let name = base.name.as_str();
        let mut last = None;
        // Each path quoted the way its own shape says (rule 1207): the host's system is not known until it answers.
        let tries = FLARE_CANDIDATES
            .iter()
            .flat_map(|flare| probe_kinds(flare).into_iter().map(move |k| (*flare, k)));
        for (flare, kind) in tries {
            let probe = Machine {
                id: "new".into(),
                name: name.to_string(),
                kind,
                flare: flare.to_string(),
                ..base.clone()
            };
            match io.probe(&probe) {
                Ok(facts) => {
                    let one = crate::machines::list_lock();
                    // Audit #3: a file that cannot be read is the dialog's line, never saved over.
                    let mut list = io.load()?;
                    let taken: Vec<String> = list.iter().map(|m| m.id.clone()).collect();
                    let id = machine_id(name, &taken);
                    list.push(Machine {
                        id: id.clone(),
                        // The host's own word when its quoting is the one that answered (rule 1208).
                        kind: saved_kind(kind, facts.os, flare),
                        ..probe
                    });
                    io.save(&list)?;
                    return Ok((list, facts.version, one));
                }
                // A host that answered and refused is the answer: no other path is tried.
                Err(e @ LinkError::Refused(_)) => return Err(failure_line(host, &e, here)),
                // ssh itself said why (not answering, not paired, ...): no other path can answer, so none is tried
                // and Add waits one connect timeout, not one per path (rule 1250).
                Err(LinkError::Down(m)) if crate::ssh_problem::sort_down(&m).is_some() => {
                    return Err(failure_line(host, &LinkError::Down(m), here));
                }
                Err(e) => last = Some(e),
            }
        }
        Err(failure_line(
            host,
            &last.unwrap_or_else(|| LinkError::Down(String::new())),
            here,
        ))
    }

    /// A worker's answer. True when the page should be drawn again. A linked machine's system that a link said is
    /// kept for its SSH host after each (rule 1300).
    pub fn on_msg(&mut self, m: MachinesMsg) -> bool {
        let redraw = self.take_msg(m);
        self.keep_learnt_os() || redraw
    }

    fn take_msg(&mut self, m: MachinesMsg) -> bool {
        match m {
            MachinesMsg::Loaded {
                machines,
                incoming,
                hosts,
                known_os,
                problem,
            } => {
                self.loading = false;
                if let Some(line) = problem {
                    self.sharing.notice(line);
                }
                self.machines = machines;
                self.incoming = incoming;
                self.hosts = hosts;
                // A new visit: what was found before shows at once, and each host is looked up again in the background
                // the next time the dialog is open (now, when it is).
                self.host_os.extend(known_os);
                self.looked.retain(|k| self.finding.contains(k));
                if self.add.open {
                    self.find_host_os();
                }
                self.checks
                    .retain(|id, _| self.machines.iter().any(|m| &m.id == id));
                let unchecked: Vec<String> = self
                    .machines
                    .iter()
                    .filter(|m| !self.checks.contains_key(&m.id))
                    .map(|m| m.id.clone())
                    .collect();
                self.check(unchecked);
            }
            MachinesMsg::HostOs { key, os } => {
                self.finding.remove(&key);
                // Nothing answered (a timeout, a VPN in the way): what was found before stays.
                let Some(os) = os else {
                    return false;
                };
                return self.host_os.insert(key, os) != Some(os);
            }
            MachinesMsg::Checked { id, result } => {
                let entry = match result {
                    Ok(v) => (v, LinkStatus::Linked),
                    Err(line) => (String::new(), LinkStatus::Failed(line)),
                };
                self.checks.insert(id, entry);
            }
            MachinesMsg::Added(Ok((list, version))) => {
                let new: Vec<String> = list
                    .iter()
                    .filter(|m| !self.machines.iter().any(|o| o.id == m.id))
                    .map(|m| m.id.clone())
                    .collect();
                for id in new {
                    self.checks
                        .insert(id, (version.clone(), LinkStatus::Linked));
                }
                self.machines = list;
                self.add = AddForm::default();
                self.pairing.browse(false);
            }
            MachinesMsg::Added(Err(line)) => {
                self.add.busy = false;
                self.add.error = Some(line);
            }
            MachinesMsg::Removed(Ok(list)) => {
                self.checks.retain(|id, _| list.iter().any(|m| &m.id == id));
                self.machines = list;
            }
            MachinesMsg::Removed(Err(line)) => {
                self.sharing.notice(line);
            }
            MachinesMsg::Edit { id, edit } => {
                self.edit(id, edit);
                return false;
            }
            MachinesMsg::Edited(list) => self.machines = list,
            MachinesMsg::RemovedIn(Ok(list)) => self.incoming = list,
            MachinesMsg::RemovedIn(Err(line)) => {
                self.sharing.notice(line);
            }
            MachinesMsg::Sharing(m) => {
                let redraw = self.sharing.on_msg(m);
                self.sync_host();
                return redraw;
            }
            MachinesMsg::Pair(m) => return self.on_pair(m),
        }
        true
    }

    /// Pairing's answers (rules 1256 to 1260). True when the page should be drawn again.
    fn on_pair(&mut self, m: PairMsg) -> bool {
        match m {
            PairMsg::Nearby(list) => {
                self.pairing.set_nearby(list);
                // A nearby computer that went away while picked keeps its pick (its request may still run).
            }
            PairMsg::Viewer { run, event } => {
                if self.pairing.viewer_to().map(|(r, _)| r) != Some(run) {
                    return false;
                }
                match event {
                    ViewerEvent::Shown => self.add.ready = true,
                    ViewerEvent::Wrong => {
                        self.add.busy = false;
                        self.add.error = Some("Wrong code".into());
                    }
                    ViewerEvent::Failed(line) => {
                        self.pairing.viewer_ended(run);
                        self.add.busy = false;
                        self.add.ready = false;
                        self.add.error = Some(line);
                    }
                    ViewerEvent::Linked { list, id } => {
                        self.pairing.viewer_ended(run);
                        self.pairing.browse(false);
                        self.machines = list;
                        self.add = AddForm::default();
                        // The new machine is checked over ssh as any other (rule 1259).
                        self.checks.remove(&id);
                        self.check(vec![id]);
                    }
                }
            }
            PairMsg::Host(e) => {
                self.pairing.on_host(&e);
                // The request noted an admin key itself, the moment it went in (rule 1258). A request that ended
                // after sharing went off lists nothing: the clean up removed its key.
                if let HostEvent::Done {
                    linked: Some(list), ..
                } = e
                    && self.sharing.is_on()
                {
                    self.incoming = list;
                }
            }
        }
        true
    }

    /// The machines as last read or saved (the tests).
    #[cfg(test)]
    pub fn machines(&self) -> &[Machine] {
        &self.machines
    }
}

/// Pure: the list without the entries of the key that was taken out. By key, not by id: a computer that paired again
/// with a new key while Remove waited keeps its entry, because that key still lets it in.
fn without_key(mut list: Vec<Incoming>, key: &str) -> Vec<Incoming> {
    list.retain(|m| m.key != key);
    list
}

/// A disk and a set of hosts in memory, for the tests here and the ui tests.
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use flare_ctl::CtlError;
    use std::sync::Mutex;

    /// `answers` says what each `(host, flare)` answers: the facts, or `(refused, message)`; a pair not listed is a
    /// link that never came up.
    #[derive(Default)]
    pub(crate) struct FakeIo {
        pub list: Mutex<Vec<Machine>>,
        pub hosts: Vec<String>,
        /// The hosts with their `HostName`s, when a test gives them (else `hosts`, each reaching its own name).
        pub named: Mutex<Vec<SshHost>>,
        pub answers: HashMap<(String, String), Result<HelloFacts, (bool, String)>>,
        pub probes: Mutex<Vec<(String, String, Option<Os>)>>,
        /// The computers that reach this one (machine pairing PR 3).
        pub incoming: Mutex<Vec<Incoming>>,
        /// What each host's system lookup finds, by its name (rule 1278); a host not listed answers nothing.
        pub os_answers: HashMap<String, MachineOs>,
        /// The systems kept (the cache), and the hosts looked up, in order.
        pub known: Mutex<HashMap<HostKey, MachineOs>>,
        pub os_asked: Mutex<Vec<String>>,
        /// Audit #3: the files cannot be read whole (a hand edit broke them): this line, and no save lands.
        pub broken: Mutex<Option<String>>,
        /// Audit #43: every save fails with this line (a locked file, a full disk).
        pub save_fails: Mutex<Option<String>>,
        /// The saves that landed, of both lists.
        pub saves: std::sync::atomic::AtomicUsize,
        /// How long a load of the machines takes after it read them.
        pub load_takes: Mutex<std::time::Duration>,
    }

    /// Whether `machines.json`'s lock is held now (by any thread): another thread asks for it and does not get it.
    pub(crate) fn list_lock_held() -> bool {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(crate::machines::list_lock());
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_millis(200)) // sync-ok: a test waits for its threads
            .is_err()
    }

    impl FakeIo {
        fn may_save(&self) -> Result<(), String> {
            if let Some(e) = self.broken.lock().unwrap().clone() {
                return Err(e);
            }
            if let Some(e) = self.save_fails.lock().unwrap().clone() {
                return Err(e);
            }
            self.saves.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    impl MachinesIo for FakeIo {
        fn list(&self) -> Vec<Machine> {
            self.list.lock().unwrap().clone()
        }
        fn load(&self) -> Result<Vec<Machine>, String> {
            match self.broken.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => {
                    let list = self.list();
                    let takes = *self.load_takes.lock().unwrap();
                    std::thread::sleep(takes); // sync-ok: a test's fake disk is slow
                    Ok(list)
                }
            }
        }
        fn load_in(&self) -> Result<Vec<Incoming>, String> {
            match self.broken.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(self.list_in()),
            }
        }
        fn save(&self, list: &[Machine]) -> Result<(), String> {
            self.may_save()?;
            *self.list.lock().unwrap() = list.to_vec();
            Ok(())
        }
        fn ssh_hosts(&self) -> Vec<String> {
            self.hosts.clone()
        }
        fn named_ssh_hosts(&self) -> Vec<SshHost> {
            let named = self.named.lock().unwrap().clone();
            if named.is_empty() {
                self.hosts.iter().map(|h| SshHost::plain(h)).collect()
            } else {
                named
            }
        }
        fn probe(&self, m: &Machine) -> Result<HelloFacts, LinkError> {
            self.probes
                .lock()
                .unwrap()
                .push((m.ssh.clone(), m.flare.clone(), m.kind));
            match self.answers.get(&(m.ssh.clone(), m.flare.clone())) {
                Some(Ok(f)) => Ok(f.clone()),
                Some(Err((true, msg))) => Err(LinkError::Refused(CtlError::new(
                    "unsupported_protocol",
                    msg.clone(),
                ))),
                Some(Err((false, msg))) => Err(LinkError::Down(msg.clone())),
                _ => Err(LinkError::Down("ssh ended".into())),
            }
        }
        fn list_in(&self) -> Vec<Incoming> {
            self.incoming.lock().unwrap().clone()
        }
        fn save_in(&self, list: &[Incoming]) -> Result<(), String> {
            self.may_save()?;
            *self.incoming.lock().unwrap() = list.to_vec();
            Ok(())
        }
        fn clear_in(&self) -> Result<(), String> {
            self.incoming.lock().unwrap().clear();
            Ok(())
        }
        fn known_os(&self) -> HashMap<HostKey, MachineOs> {
            self.known.lock().unwrap().clone()
        }
        fn find_os(&self, host: &SshHost) -> Option<MachineOs> {
            self.os_asked.lock().unwrap().push(host.alias.clone());
            self.os_answers.get(&host.alias).copied()
        }
        fn remember_os(&self, found: &[(HostKey, MachineOs)]) {
            self.known.lock().unwrap().extend(found.iter().cloned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeIo;
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_computer_that_paired_again_with_a_new_key_keeps_its_entry() {
        let entry = |id: &str, key: &str| Incoming {
            id: id.into(),
            name: id.into(),
            kind: None,
            address: String::new(),
            version: String::new(),
            key: key.into(),
            admin: None,
        };
        let now = vec![entry("mac", "bmV3"), entry("pc", "cGM=")];
        assert_eq!(
            without_key(now.clone(), "b2xk"),
            now,
            "the new key stays listed"
        );
        assert_eq!(without_key(now, "bmV3"), vec![entry("pc", "cGM=")]);
    }

    /// The page and what its workers posted, run to the end.
    struct Rig {
        page: MachinesPage,
        io: Arc<FakeIo>,
        got: Arc<Mutex<Vec<UiMsg>>>,
    }

    impl Rig {
        fn new(io: FakeIo) -> Self {
            let io = Arc::new(io);
            let got = Arc::new(Mutex::new(Vec::new()));
            let g = Arc::clone(&got);
            let post: Post = Arc::new(move |m| g.lock().unwrap().push(m));
            Rig {
                page: MachinesPage::new(io.clone(), post),
                io,
                got,
            }
        }

        /// Waits for the workers' answers and hands them to the page; the window's lists come back.
        fn settle(&mut self) -> Vec<Vec<Machine>> {
            let mut lists = Vec::new();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let msgs: Vec<UiMsg> = self.got.lock().unwrap().drain(..).collect();
                for m in msgs {
                    match m {
                        UiMsg::Settings(SettingsMsg::Machines(m)) => {
                            self.page.on_msg(m);
                        }
                        UiMsg::Machines(l) => lists.push(l),
                        _ => {}
                    }
                }
                let busy = self.page.loading
                    || self.page.add.busy
                    || !self.page.finding.is_empty()
                    || self
                        .page
                        .checks
                        .values()
                        .any(|(_, s)| *s == LinkStatus::Checking);
                if !busy || std::time::Instant::now() > deadline {
                    return lists;
                }
                std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its workers
            }
        }
    }

    fn mac() -> Machine {
        Machine {
            id: "mac-mini".into(),
            name: "Mac Mini".into(),
            kind: Some(Os::Mac),
            ssh: "mini".into(),
            user: None,
            flare: "flare".into(),
            ..Default::default()
        }
    }

    fn facts(v: &str, os: Option<Os>) -> Result<HelloFacts, (bool, String)> {
        Ok(HelloFacts {
            version: v.into(),
            os,
        })
    }

    #[test]
    fn a_shown_page_reads_the_machines_and_hosts_and_checks_each_once() {
        let mut io = FakeIo {
            hosts: vec!["mini".into(), "studio".into()],
            ..FakeIo::default()
        };
        *io.list.get_mut().unwrap() = vec![mac()];
        io.answers.insert(
            ("mini".into(), "flare".into()),
            facts("0.2.0", Some(Os::Mac)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        let info = r.page.info();
        // Rule 1300: the linked Mac's host wears the system its hello said.
        assert_eq!(
            info.ssh_hosts,
            [
                SshHost {
                    os: Some(MachineOs::Mac),
                    ..SshHost::plain("mini")
                },
                SshHost::plain("studio")
            ]
        );
        assert_eq!(info.machines.len(), 1);
        assert_eq!(info.machines[0].status, LinkStatus::Linked);
        assert_eq!(info.machines[0].version, "0.2.0");
        assert_eq!(info.machines[0].os, Some(MachineOs::Mac));
        // Shown again: read again, but a machine checked in this run is not checked twice.
        r.page.page_shown();
        r.settle();
        assert_eq!(r.io.probes.lock().unwrap().len(), 1);
        // Test checks it again.
        r.page.test("mac-mini");
        r.settle();
        assert_eq!(r.io.probes.lock().unwrap().len(), 2);
    }

    #[test]
    fn adding_looks_for_flare_saves_only_what_answered_with_the_hosts_system() {
        let mut io = FakeIo {
            hosts: vec!["studio".into()],
            ..FakeIo::default()
        };
        // Not on the PATH; the Mac app answers.
        io.answers.insert(
            ("studio".into(), FLARE_CANDIDATES[5].into()),
            facts("0.2.0", Some(Os::Mac)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        assert_eq!(r.page.info().add.pick, "", "nothing picked yet");
        r.page.set_pick("studio");
        r.page.submit();
        assert!(r.page.info().add.busy);
        let lists = r.settle();
        let saved = r.io.list();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, "studio");
        assert_eq!(saved[0].name, "studio");
        assert_eq!(saved[0].ssh, "studio");
        assert_eq!(saved[0].host, None, "an SSH host keeps its config");
        assert_eq!(saved[0].kind, Some(Os::Mac));
        assert_eq!(saved[0].flare, FLARE_CANDIDATES[5]);
        // The window heard the new list (the + menu and the logos follow).
        assert_eq!(lists, vec![saved.clone()]);
        let info = r.page.info();
        assert!(!info.add.open, "the form closes");
        assert_eq!(info.machines[0].status, LinkStatus::Linked);
        // Every path was tried in order, each quoted as its shape says (rule 1207): the bare name in sh's form, then
        // the PC's; the PC installs in the PC's (cmd's variable, then PowerShell's, rule 1208); the Mac app in sh's.
        let probes = r.io.probes.lock().unwrap().clone();
        let want: Vec<(String, String, Option<Os>)> = [
            ("flare", None),
            ("flare", Some(Os::Pc)),
            (FLARE_CANDIDATES[1], Some(Os::Pc)),
            (FLARE_CANDIDATES[2], Some(Os::Pc)),
            (FLARE_CANDIDATES[3], Some(Os::Pc)),
            (FLARE_CANDIDATES[4], Some(Os::Pc)),
            (FLARE_CANDIDATES[5], None),
        ]
        .iter()
        .map(|(f, k)| ("studio".to_string(), f.to_string(), *k))
        .collect();
        assert_eq!(probes, want);
    }

    /// Rule 1207: a PC whose Flare is not on the PATH is found at its Stable install, through cmd, and saved as a PC
    /// with the path that answered (cmd expands `%LOCALAPPDATA%` there on every link).
    #[test]
    fn adding_a_pc_finds_its_stable_install_and_saves_it_as_a_pc() {
        let mut io = FakeIo {
            hosts: vec!["desk".into()],
            ..FakeIo::default()
        };
        io.answers.insert(
            ("desk".into(), FLARE_CANDIDATES[1].into()),
            facts("0.3.0", Some(Os::Pc)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.page.set_pick("desk");
        r.page.submit();
        r.settle();
        let saved = r.io.list();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].flare,
            r"%LOCALAPPDATA%\StableFlare\current\FlareStable.exe"
        );
        assert_eq!(saved[0].kind, Some(Os::Pc));
        assert_eq!(
            crate::remote_link::remote_command(saved[0].kind, &saved[0].flare).as_deref(),
            Some(r#"cmd /c "%LOCALAPPDATA%\StableFlare\current\FlareStable.exe" --serve-remote"#)
        );
        // The Dev install and the Mac app were never tried once Stable answered.
        let probes = r.io.probes.lock().unwrap().clone();
        assert_eq!(probes.len(), 3);
        assert_eq!(
            probes[2],
            ("desk".into(), FLARE_CANDIDATES[1].into(), Some(Os::Pc))
        );
    }

    /// Rule 1208: a PC whose login shell is PowerShell and whose profile folder holds a space (`C:\Users\John Doe`)
    /// does not answer at cmd's `%LOCALAPPDATA%` (PowerShell drops the quotes, cmd splits the expanded path); it is
    /// found at PowerShell's `$env:LOCALAPPDATA`, saved as a PC with that path, and linked with the same command.
    #[test]
    fn a_pc_whose_profile_folder_has_a_space_is_found_through_powershells_variable() {
        let mut io = FakeIo {
            hosts: vec!["desk".into()],
            ..FakeIo::default()
        };
        io.answers.insert(
            (
                "desk".into(),
                r"$env:LOCALAPPDATA\StableFlare\current\FlareStable.exe".into(),
            ),
            facts("0.3.0", Some(Os::Pc)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.page.set_pick("desk");
        r.page.submit();
        r.settle();
        let saved = r.io.list();
        assert_eq!(saved.len(), 1, "{:?}", r.page.info().add.error);
        assert_eq!(saved[0].kind, Some(Os::Pc));
        assert_eq!(
            crate::remote_link::remote_command(saved[0].kind, &saved[0].flare).as_deref(),
            Some(
                r#"cmd /c "$env:LOCALAPPDATA\StableFlare\current\FlareStable.exe" --serve-remote"#
            )
        );
        // cmd's variable was tried first for both installs, then PowerShell's Stable answered.
        let probes: Vec<String> =
            r.io.probes
                .lock()
                .unwrap()
                .iter()
                .map(|p| p.1.clone())
                .collect();
        assert_eq!(probes[2..], FLARE_CANDIDATES[1..4]);
    }

    /// Rule 1208: a Windows host whose ssh login shell is a POSIX shell (Git Bash) answers the bare name in sh's
    /// quoting and names itself a PC. It keeps the sh quoting that answered: the PC's `cmd /c` would reach bash, which
    /// rewrites `/c` to `C:/`, and every later link would hang.
    #[test]
    fn a_pc_that_answered_in_sh_quoting_keeps_that_quoting() {
        let mut io = FakeIo {
            hosts: vec!["bashpc".into()],
            ..FakeIo::default()
        };
        io.answers.insert(
            ("bashpc".into(), "flare".into()),
            facts("0.3.0", Some(Os::Pc)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.page.set_pick("bashpc");
        r.page.submit();
        r.settle();
        let saved = r.io.list();
        assert_eq!(saved.len(), 1);
        assert_eq!(r.io.probes.lock().unwrap()[0].2, None, "sh's form answered");
        assert_eq!(saved[0].kind, None);
        assert_eq!(
            crate::remote_link::remote_command(saved[0].kind, &saved[0].flare).as_deref(),
            Some("'flare' --serve-remote")
        );
    }

    /// Rule 1208: the system a host names is saved only when its quoting is the one that answered; otherwise the
    /// quoting that answered is kept.
    #[test]
    fn the_saved_kind_keeps_the_quoting_that_answered() {
        let (pc, mac) = (Some(Os::Pc), Some(Os::Mac));
        // A Mac's quoting is sh's: the logo is kept.
        assert_eq!(saved_kind(None, mac, "flare"), mac);
        assert_eq!(saved_kind(pc, pc, "flare"), pc);
        // A host that names no system keeps the quoting that answered.
        assert_eq!(saved_kind(pc, None, "flare"), pc);
        assert_eq!(saved_kind(None, None, "flare"), None);
        // A PC that answered in sh's quoting (Git Bash as its login shell) keeps sh's.
        assert_eq!(saved_kind(None, pc, "flare"), None);
    }

    #[test]
    fn each_candidate_is_probed_with_the_quoting_its_path_implies() {
        assert_eq!(
            FLARE_CANDIDATES,
            [
                "flare",
                r"%LOCALAPPDATA%\StableFlare\current\FlareStable.exe",
                r"%LOCALAPPDATA%\Flare\current\Flare.exe",
                r"$env:LOCALAPPDATA\StableFlare\current\FlareStable.exe",
                r"$env:LOCALAPPDATA\Flare\current\Flare.exe",
                "/Applications/Flare.app/Contents/MacOS/flare",
            ]
        );
        assert_eq!(probe_kinds("flare"), [None, Some(Os::Pc)]);
        assert_eq!(probe_kinds(FLARE_CANDIDATES[1]), [Some(Os::Pc)]);
        assert_eq!(probe_kinds(FLARE_CANDIDATES[3]), [Some(Os::Pc)]);
        assert_eq!(probe_kinds(r"D:\Tools\flare.exe"), [Some(Os::Pc)]);
        assert_eq!(probe_kinds("/opt/flare/bin/flare"), [None]);
        // Every candidate has a command in each quoting it is probed with.
        for flare in FLARE_CANDIDATES {
            for kind in probe_kinds(flare) {
                assert!(
                    crate::remote_link::remote_command(kind, flare).is_some(),
                    "{flare} {kind:?}"
                );
            }
        }
    }

    /// Rule 1251: the dialog opens with nothing picked; "Type an address" saves the address as the machine's own host,
    /// with the User field's name and a port after a colon, and runs ssh at that address.
    #[test]
    fn a_typed_address_is_checked_and_saved_with_its_user_and_port() {
        use flare_settings::page::machines::TYPE_ADDRESS;
        let mut io = FakeIo::default();
        io.answers.insert(
            ("192.0.2.139".into(), "flare".into()),
            facts("0.4.2", Some(Os::Mac)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        assert_eq!(r.page.info().add.pick, "", "nothing picked: Pick a machine");
        assert!(!r.page.info().add.can_add());
        r.page.set_pick(TYPE_ADDRESS);
        assert!(r.page.info().add.typing() && !r.page.info().add.can_add());
        r.page.set_address("192.0.2.139:2222");
        r.page.set_user("max");
        assert!(r.page.info().add.can_add());
        r.page.submit();
        r.settle();
        let saved = r.io.list();
        assert_eq!(saved.len(), 1, "{:?}", r.page.info().add.error);
        assert_eq!(saved[0].host.as_deref(), Some("192.0.2.139"));
        assert_eq!(saved[0].ssh, "192.0.2.139");
        assert_eq!(saved[0].user.as_deref(), Some("max"));
        assert_eq!(saved[0].port, Some(2222));
        assert_eq!(saved[0].name, "192.0.2.139");
        assert_eq!(r.page.info().machines[0].address, "192.0.2.139");
        assert!(!r.page.info().add.open, "the dialog closes");
        // The same address again is refused before any check.
        let probes = r.io.probes.lock().unwrap().len();
        r.page.open_form();
        r.page.set_pick(TYPE_ADDRESS);
        r.page.set_address("max@192.0.2.139:2222");
        r.page.submit();
        assert_eq!(
            r.page.info().add.error.as_deref(),
            Some("192.0.2.139 is linked already, as 192.0.2.139.")
        );
        assert_eq!(r.io.probes.lock().unwrap().len(), probes);
    }

    /// Rule 1250: when ssh itself said why the first try failed (here: refused), Add stops there with the plain line;
    /// no other Flare path is tried, so a host that is off costs one connect timeout, not one per path.
    #[test]
    fn a_reason_from_ssh_ends_the_add_after_one_try() {
        let mut io = FakeIo::default();
        for flare in FLARE_CANDIDATES {
            io.answers.insert(
                ("studio".into(), flare.to_string()),
                Err((
                    false,
                    "the link ended; ssh said: ssh: connect to host studio port 22: Connection refused"
                        .into(),
                )),
            );
        }
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.page.set_pick("studio");
        r.page.submit();
        r.settle();
        assert_eq!(r.page.info().add.error.as_deref(), Some("Not answering"));
        assert_eq!(r.io.probes.lock().unwrap().len(), 1, "one try only");
        assert!(r.io.list().is_empty());
    }

    /// Add posts its list while it still holds the list's lock, so the list of a Remove that runs next arrives later.
    #[test]
    fn an_add_posts_its_list_before_the_next_change_can_start() {
        let mut io = FakeIo::default();
        io.answers.insert(
            ("studio".into(), FLARE_CANDIDATES[0].to_string()),
            facts("0.4.2", Some(Os::Mac)),
        );
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let post: Post = Arc::new(move |m| {
            if matches!(
                m,
                UiMsg::Machines(_) | UiMsg::Settings(SettingsMsg::Machines(MachinesMsg::Added(_)))
            ) {
                let _ = tx.lock().unwrap().send(super::fake::list_lock_held());
            }
        });
        let mut page = MachinesPage::new(Arc::new(io), post);
        page.open_form();
        page.set_pick("studio");
        page.submit();
        for what in ["the window's list", "the page's list"] {
            let held = rx.recv_timeout(std::time::Duration::from_secs(10)); // sync-ok: a test waits for its workers
            assert_eq!(held, Ok(true), "{what}");
        }
    }

    /// Rule 1250: what a shell on the host printed (a Flare path that is not runnable) is no reason of ssh's: Add
    /// goes on to the next Flare path, which answers.
    #[test]
    fn a_shells_permission_denied_does_not_end_the_add() {
        let mut io = FakeIo::default();
        io.answers.insert(
            ("studio".into(), FLARE_CANDIDATES[0].to_string()),
            Err((
                false,
                format!(
                    "the link ended; ssh said: bash: {}: Permission denied",
                    FLARE_CANDIDATES[0]
                ),
            )),
        );
        io.answers.insert(
            ("studio".into(), FLARE_CANDIDATES[1].to_string()),
            facts("0.4.2", Some(Os::Mac)),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.page.set_pick("studio");
        r.page.submit();
        r.settle();
        let saved = r.io.list();
        assert_eq!(saved.len(), 1, "{:?}", r.page.info().add.error);
        assert_eq!(saved[0].flare, FLARE_CANDIDATES[1]);
    }

    /// Rule 1251: what the dialog names, before any check: `user@` and `:port` are read from a typed address, and an
    /// address, a user or a port that cannot be one is one red line.
    #[test]
    fn the_dialog_names_a_machine_or_says_why_not_in_one_line() {
        use flare_settings::page::machines::{NEARBY_PREFIX, TYPE_ADDRESS};
        let form = |pick: &str, address: &str, user: &str| AddForm {
            open: true,
            pick: pick.into(),
            address: address.into(),
            user: user.into(),
            ..AddForm::default()
        };
        let m = new_machine(&form(TYPE_ADDRESS, " max@studio.local ", "")).unwrap();
        assert_eq!(
            (m.target(), m.user.as_deref(), m.port),
            ("studio.local", Some("max"), None)
        );
        // The User field and a port after the colon.
        let m = new_machine(&form(TYPE_ADDRESS, "10.0.0.5:22", "admin")).unwrap();
        assert_eq!((m.user.as_deref(), m.port), (Some("admin"), Some(22)));
        let m = new_machine(&form(TYPE_ADDRESS, "fe80::1", "")).unwrap();
        assert_eq!((m.target(), m.port), ("fe80::1", None), "IPv6 stays whole");
        let m = new_machine(&form(TYPE_ADDRESS, "[fe80::1]:2222", "")).unwrap();
        assert_eq!(
            (m.target(), m.port),
            ("fe80::1", Some(2222)),
            "IPv6 in brackets"
        );
        let m = new_machine(&form(TYPE_ADDRESS, "[fe80::1]", "")).unwrap();
        assert_eq!((m.target(), m.port), ("fe80::1", None));
        // The User field wins over a `user@`, which never stays in the address.
        let m = new_machine(&form(TYPE_ADDRESS, "max@studio.local", "admin")).unwrap();
        assert_eq!(
            (m.target(), m.user.as_deref()),
            ("studio.local", Some("admin"))
        );
        let line = |f: AddForm| new_machine(&f).unwrap_err();
        assert_eq!(
            line(form(TYPE_ADDRESS, "a@b@studio", "")),
            "Type the address with one @ at most."
        );
        assert_eq!(
            line(form(TYPE_ADDRESS, "[fe80::1]x", "")),
            "Type the address with no spaces."
        );
        assert_eq!(line(form(TYPE_ADDRESS, "  ", "")), "Type an address.");
        assert_eq!(
            line(form(TYPE_ADDRESS, "my mac", "")),
            "Type the address with no spaces."
        );
        assert_eq!(
            line(form(TYPE_ADDRESS, "-oProxyCommand=x", "")),
            "Type the address with no spaces."
        );
        assert_eq!(
            line(form(TYPE_ADDRESS, "mac:99999", "")),
            "Type a port from 1 to 65535 after the colon."
        );
        assert_eq!(
            line(form(TYPE_ADDRESS, "mac", "a b")),
            "Type the user name with no spaces."
        );
        assert_eq!(line(form("", "", "")), "Pick a machine.");
        assert_eq!(
            line(form(&format!("{NEARBY_PREFIX}x"), "", "")),
            "Pick a machine."
        );
        let m = new_machine(&form("studio", "ignored", "ignored")).unwrap();
        assert_eq!(
            (m.ssh.as_str(), m.host.clone(), m.user.clone()),
            ("studio", None, None)
        );
    }

    #[test]
    fn a_failed_add_saves_nothing_and_shows_one_line_under_the_form() {
        let mut io = FakeIo {
            hosts: vec!["studio".into(), "nas".into()],
            ..FakeIo::default()
        };
        io.answers.insert(
            ("studio".into(), "flare".into()),
            Err((true, "remote protocol 1 here, 0 there".into())),
        );
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.page.set_pick("studio");
        r.page.submit();
        let lists = r.settle();
        assert!(lists.is_empty() && r.io.list().is_empty());
        let add = r.page.info().add;
        assert!(add.open && !add.busy);
        assert_eq!(
            add.error.as_deref(),
            Some("Flare there speaks remote protocol 0, here 1. Update it there.")
        );
        // A refusal is the answer: no other path or quoting was tried.
        assert_eq!(r.io.probes.lock().unwrap().len(), 1);
        // No Flare anywhere on nas: every path tried, one line.
        r.page.set_pick("nas");
        assert_eq!(r.page.info().add.error, None, "a new pick clears the line");
        r.page.submit();
        r.settle();
        assert_eq!(
            r.page.info().add.error.as_deref(),
            Some("No Flare answered over SSH on nas.")
        );
        // No host at all, and a host linked already, never reach a worker.
        r.page.set_pick("");
        r.page.submit();
        assert_eq!(r.page.info().add.error.as_deref(), Some("Pick a machine."));
        r.page.cancel_form();
        assert_eq!(r.page.info().add, AddForm::default());
    }

    #[test]
    fn remove_saves_the_list_without_it_and_tells_the_window() {
        let io = FakeIo::default();
        *io.list.lock().unwrap() = vec![mac()];
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.remove("mac-mini");
        // The remove's worker answers; the page reads the list it saved.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut lists = Vec::new();
        while (lists.is_empty() || !r.page.machines().is_empty())
            && std::time::Instant::now() < deadline
        {
            lists.extend(r.settle());
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its worker
        }
        assert_eq!(lists, vec![Vec::<Machine>::new()]);
        assert!(r.io.list().is_empty());
        assert!(r.page.machines().is_empty());
        assert!(r.page.info().machines.is_empty());
    }

    /// Two removes at once both land: the second reads the list only after the first saved it.
    #[test]
    fn two_removes_at_once_both_land() {
        let io = FakeIo::default();
        let nas = Machine {
            id: "nas".into(),
            name: "NAS".into(),
            ssh: "nas".into(),
            ..mac()
        };
        *io.list.lock().unwrap() = vec![mac(), nas];
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        *r.io.load_takes.lock().unwrap() = std::time::Duration::from_millis(100);
        r.page.remove("mac-mini");
        r.page.remove("nas");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut lists = Vec::new();
        while lists.len() < 2 && std::time::Instant::now() < deadline {
            lists.extend(r.settle());
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its workers
        }
        assert!(r.io.list().is_empty(), "{:?}", r.io.list());
        assert_eq!(
            lists.last(),
            Some(&Vec::new()),
            "the last list is the saved one"
        );
    }

    /// Runs `remove(id)` and waits for its worker's answer (a notice, or the row gone).
    fn remove_and_wait(r: &mut Rig, id: &str) -> Vec<Vec<Machine>> {
        r.page.remove(id);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut lists = Vec::new();
        while r.page.sharing.ask().is_none()
            && r.page.machines().iter().any(|m| m.id == id)
            && std::time::Instant::now() < deadline
        {
            lists.extend(r.settle());
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its worker
        }
        lists
    }

    fn notice(r: &Rig) -> Option<String> {
        match r.page.sharing.ask() {
            Some(crate::sharing::SharingAsk::Notice(line)) => Some(line.clone()),
            _ => None,
        }
    }

    fn edit_and_wait(r: &mut Rig, edit: MachineEdit) -> Vec<Machine> {
        let id = "mac-mini".to_string();
        r.page.on_msg(MachinesMsg::Edit { id, edit });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            // The window's list comes first, then the page's answer: both are in by the second look.
            if let Some(list) = r.settle().pop() {
                r.settle();
                std::thread::sleep(std::time::Duration::from_millis(50)); // sync-ok: a test waits for its worker
                r.settle();
                return list;
            }
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its worker
        }
    }

    /// The menu of a computer's header (2026-12-26): a new name and icon are saved, and the page shows them.
    #[test]
    fn a_new_name_and_icon_are_saved_and_shown_on_the_page() {
        let io = FakeIo::default();
        *io.list.lock().unwrap() = vec![mac()];
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        edit_and_wait(&mut r, MachineEdit::Name("Attic".into()));
        let list = edit_and_wait(&mut r, MachineEdit::Icon(Some(ComputerIcon::Server)));
        assert_eq!(r.io.list(), list);
        assert_eq!(r.page.machines(), list);
        assert_eq!(list[0].own_name.as_deref(), Some(mac().name.as_str()));
        let row = &r.page.info().machines[0];
        assert_eq!((row.name.as_str(), row.icon), ("Attic", "server"));
        let drawn = crate::settings_ctl::to_slint_machine(row, 0.0, 40.0);
        assert_eq!(
            (drawn.label.as_str(), drawn.vendor.as_str()),
            ("Attic", "server")
        );
    }

    /// One that cannot be saved is told to the window, with no list: a file that cannot be read would empty it.
    #[test]
    fn a_name_that_cannot_be_saved_sends_the_reason_and_no_list() {
        let io = FakeIo::default();
        *io.list.lock().unwrap() = vec![mac()];
        *io.save_fails.lock().unwrap() = Some("machines.json could not be saved: locked".into());
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        r.page.on_msg(MachinesMsg::Edit {
            id: "mac-mini".into(),
            edit: MachineEdit::Name("Attic".into()),
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let got = loop {
            let mut got = r.got.lock().unwrap();
            if !got.is_empty() {
                break got.drain(..).collect::<Vec<UiMsg>>();
            }
            drop(got);
            assert!(std::time::Instant::now() < deadline, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its worker
        };
        assert!(
            matches!(&got[..], [UiMsg::MachineUnsaved { id, line }]
                if id == "mac-mini" && line == "machines.json could not be saved: locked"),
            "one answer, and no list"
        );
        assert_eq!(r.page.machines(), [mac()]);
    }

    /// Audit #43: a Remove whose save fails says so in a notice; the row stays and the window hears no new list.
    #[test]
    fn a_remove_that_cannot_save_shows_a_notice_and_keeps_the_row() {
        let io = FakeIo::default();
        *io.list.lock().unwrap() = vec![mac()];
        *io.save_fails.lock().unwrap() = Some("machines.json could not be saved: locked".into());
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        let lists = remove_and_wait(&mut r, "mac-mini");
        assert_eq!(
            notice(&r).as_deref(),
            Some("machines.json could not be saved: locked")
        );
        assert!(lists.is_empty(), "the window keeps its list");
        assert_eq!(r.page.machines(), [mac()]);
        assert_eq!(r.io.list(), [mac()]);
    }

    /// Audit #3, on the disk: the real saves refuse to write over a file that cannot be read whole and leave its bytes
    /// as they were; with no file (a first run) both save. Turning sharing off may still empty machines_in.json.
    #[test]
    fn the_real_saves_never_write_over_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let io = RealMachinesIo::new(dir.path(), dir.path().to_path_buf(), Some(Vec::new()));
        let (path, inp) = (
            crate::machines::machines_file(dir.path()),
            incoming_file(dir.path()),
        );
        let incoming = Incoming {
            id: "mini".into(),
            name: "Mini".into(),
            key: "AAAA".into(),
            ..Default::default()
        };
        // A first run: no files.
        io.save(&[mac()]).unwrap();
        io.save_in(std::slice::from_ref(&incoming)).unwrap();
        assert_eq!(io.load(), Ok(vec![mac()]));
        assert_eq!(io.load_in(), Ok(vec![incoming.clone()]));
        // A hand edit with a trailing comma.
        let broken = r#"{"machines":[{"id":"a","ssh":"a"},]}"#;
        std::fs::write(&path, broken).unwrap();
        std::fs::write(&inp, broken).unwrap();
        assert!(io.load().is_err() && io.load_in().is_err());
        assert!(
            io.save(&[])
                .unwrap_err()
                .starts_with("machines.json was not changed")
        );
        assert!(
            io.save_in(&[])
                .unwrap_err()
                .starts_with("machines_in.json was not changed")
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        assert_eq!(std::fs::read_to_string(&inp).unwrap(), broken);
        io.clear_in().unwrap();
        assert_eq!(io.load_in(), Ok(Vec::new()));
    }

    /// Audit #3: a machines.json that cannot be read whole is never saved over. The page says so when it is shown;
    /// Remove and Add save nothing and say why.
    #[test]
    fn a_broken_machines_file_is_never_saved_over() {
        let mut io = FakeIo {
            hosts: vec!["studio".into()],
            ..FakeIo::default()
        };
        io.answers.insert(
            ("studio".into(), "flare".into()),
            facts("0.2.0", Some(Os::Mac)),
        );
        *io.list.get_mut().unwrap() = vec![mac()];
        let why = "machines.json was not changed: it is not valid JSON. Fix the file or move it away, then try again.";
        *io.broken.get_mut().unwrap() = Some(why.into());
        let mut r = Rig::new(io);
        r.page.page_shown();
        r.settle();
        assert_eq!(notice(&r).as_deref(), Some(why), "shown with the page");
        assert_eq!(r.page.machines(), [mac()], "what could be read shows");
        r.page
            .sharing
            .button(flare_settings::page::machines::SHARING_PRIMARY);
        assert!(notice(&r).is_none());
        let lists = remove_and_wait(&mut r, "mac-mini");
        assert_eq!(notice(&r).as_deref(), Some(why));
        assert!(lists.is_empty());
        assert_eq!(r.page.machines(), [mac()]);
        r.page.open_form();
        r.page.set_pick("studio");
        r.page.submit();
        let lists = r.settle();
        assert!(lists.is_empty());
        assert_eq!(r.page.info().add.error.as_deref(), Some(why));
        assert_eq!(
            r.io.saves.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "nothing was saved"
        );
    }

    /// Rule 1278 (Max, 2026-11-17: "id like it to show either the windows, linux or mac icon automatically depending
    /// on the device"): the system kept from before shows at once; opening the dialog looks each SSH host up once a
    /// visit, and what is found shows on its row and is kept; a host that answers nothing keeps what it had, or shows
    /// no logo. A saved machine that never said its system draws its host's, and its `kind` stays None.
    #[test]
    fn the_dialog_finds_each_ssh_hosts_system_and_keeps_it() {
        let mut io = FakeIo {
            hosts: vec!["hall-pc".into(), "pi".into(), "nas".into(), "old".into()],
            ..FakeIo::default()
        };
        io.os_answers.insert("hall-pc".into(), MachineOs::Pc);
        io.os_answers.insert("pi".into(), MachineOs::Linux);
        // Found on an earlier visit; nothing answers now (a VPN in the way).
        io.known
            .get_mut()
            .unwrap()
            .insert(("old".into(), "old".into()), MachineOs::Mac);
        *io.list.get_mut().unwrap() = vec![Machine {
            id: "pi".into(),
            name: "pi".into(),
            kind: None,
            ssh: "pi".into(),
            flare: "flare".into(),
            ..Default::default()
        }];
        let mut r = Rig::new(io);
        let systems = |r: &Rig| -> Vec<(String, Option<MachineOs>)> {
            r.page
                .info()
                .ssh_hosts
                .into_iter()
                .map(|h| (h.alias, h.os))
                .collect()
        };
        r.page.page_shown();
        r.settle();
        assert!(
            r.io.os_asked.lock().unwrap().is_empty(),
            "no look before the dialog opens"
        );
        assert_eq!(
            systems(&r),
            [
                ("hall-pc".to_string(), None),
                ("pi".into(), None),
                ("nas".into(), None),
                ("old".into(), Some(MachineOs::Mac)),
            ]
        );
        r.page.open_form();
        r.settle();
        assert_eq!(
            systems(&r),
            [
                ("hall-pc".to_string(), Some(MachineOs::Pc)),
                ("pi".into(), Some(MachineOs::Linux)),
                ("nas".into(), None),
                ("old".into(), Some(MachineOs::Mac)),
            ]
        );
        let mut asked = r.io.os_asked.lock().unwrap().clone();
        asked.sort();
        assert_eq!(asked, ["hall-pc", "nas", "old", "pi"]);
        // The saved machine draws its host's logo; its kind is left as it was.
        let info = r.page.info();
        assert_eq!(info.machines[0].os, Some(MachineOs::Linux));
        assert_eq!(r.page.machines()[0].kind, None);
        // Kept for the next time, once all answered.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while r.io.known.lock().unwrap().len() < 3 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its worker
        }
        assert_eq!(
            r.io.known
                .lock()
                .unwrap()
                .get(&("pi".to_string(), "pi".to_string())),
            Some(&MachineOs::Linux)
        );
        // Opened again in the same visit: a host with a system is not looked up twice; the one that answered nothing
        // is asked again (rule 1300), so it gets its logo once it can be reached.
        r.page.cancel_form();
        r.page.open_form();
        r.settle();
        assert_eq!(r.io.os_asked.lock().unwrap()[4..], ["nas"]);
        // A new visit looks them up again, in the background.
        r.page.page_shown();
        r.settle();
        assert_eq!(r.io.os_asked.lock().unwrap().len(), 9);
    }

    /// Rule 1300 (Max, 2026-11-18: "only the Mac has an icon in the machine picker, hall-pc doesn't have one. It should
    /// have a Windows icon, and that should be automatic if possible; otherwise don't show any icon, but only after
    /// it's connected"). hall-pc is off when the dialog first looks, so it has no logo; a host that answered nothing is
    /// asked again when the dialog opens again. Once a link said a computer's system (a machine added or paired, by
    /// the host it names or the same address; a computer that reaches this one), its SSH host wears that logo, and it
    /// is kept in the cache. What a greeting said never becomes a machine's `kind`.
    #[test]
    fn an_ssh_host_wears_the_system_its_link_said_once_connected() {
        let mut io = FakeIo::default();
        *io.named.get_mut().unwrap() = vec![
            SshHost {
                alias: "mac".into(),
                host_name: "192.0.2.120".into(),
                ..SshHost::default()
            },
            SshHost {
                alias: "hall-pc".into(),
                host_name: "198.51.100.52".into(),
                ..SshHost::default()
            },
            SshHost {
                alias: "desk".into(),
                host_name: "Desk.local".into(),
                ..SshHost::default()
            },
        ];
        // The Mac paired by its address (machines.json has no alias for it); only the Mac's greeting says nothing.
        *io.list.get_mut().unwrap() = vec![Machine {
            id: "office-mac-mini".into(),
            name: "Office-Mac-Mini".into(),
            kind: Some(Os::Mac),
            ssh: "192.0.2.120".into(),
            host: Some("192.0.2.120".into()),
            flare: "flare".into(),
            ..Default::default()
        }];
        // hall-pc's Stable install answers through cmd once it is up (rule 1207).
        io.answers.insert(
            ("hall-pc".into(), FLARE_CANDIDATES[1].into()),
            facts("0.3.0", Some(Os::Pc)),
        );
        let mut r = Rig::new(io);
        let systems = |r: &Rig| -> Vec<(String, Option<MachineOs>)> {
            r.page
                .info()
                .ssh_hosts
                .into_iter()
                .map(|h| (h.alias, h.os))
                .collect()
        };
        r.page.page_shown();
        r.settle();
        r.page.open_form();
        r.settle();
        assert_eq!(
            systems(&r),
            [
                ("mac".to_string(), Some(MachineOs::Mac)),
                ("hall-pc".into(), None),
                ("desk".into(), None),
            ],
            "the paired Mac's word shows on its host; hall-pc, off, has no logo"
        );
        // A computer that paired to reach this one, from Desk's address, said it is a PC.
        r.io.incoming.lock().unwrap().push(Incoming {
            id: "desk".into(),
            name: "Desk".into(),
            kind: Some(Os::Pc),
            address: "desk.local.".into(),
            key: "AAAA".into(),
            ..Default::default()
        });
        // hall-pc is connected: Add finds Flare there and its hello says it is a PC.
        r.page.set_pick("hall-pc");
        r.page.submit();
        r.settle();
        r.page.page_shown();
        r.settle();
        assert_eq!(
            systems(&r),
            [
                ("mac".to_string(), Some(MachineOs::Mac)),
                ("hall-pc".into(), Some(MachineOs::Pc)),
                ("desk".into(), Some(MachineOs::Pc)),
            ]
        );
        let evo = r
            .page
            .machines()
            .iter()
            .find(|m| m.ssh == "hall-pc")
            .cloned()
            .expect("hall-pc is linked");
        assert_eq!(evo.kind, Some(Os::Pc), "its kind is what its hello said");
        // Kept for the next time.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while r.io.known.lock().unwrap().len() < 3 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5)); // sync-ok: a test waits for its worker
        }
        let known = r.io.known.lock().unwrap().clone();
        assert_eq!(
            known.get(&("hall-pc".to_string(), "198.51.100.52".to_string())),
            Some(&MachineOs::Pc)
        );
        assert_eq!(
            known.get(&("mac".to_string(), "192.0.2.120".to_string())),
            Some(&MachineOs::Mac)
        );
    }
}
