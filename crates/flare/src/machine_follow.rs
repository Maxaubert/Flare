//! Finding a linked machine again after its address changed (rule 1373; Max, 2026-11-25: the router moved the Mac from
//! the address pairing saved, and the folder browser waited on "Loading..." with nothing to say).
//!
//! A paired machine is saved with the address it was reached at, the SSH host key it proved then (`host_key`) and
//! Flare's own known-hosts file, where that key is pinned for that address (rule 1259). A link to it
//! ([`connect`], called by `SshConnector`, so a remote tab, its reconnects and the folder browser all follow):
//!
//! 1. **The saved address first, briefly.** When it is an IP address, one plain TCP connect to ssh's port, at most
//!    [`PROBE_WAIT`]. Something there: ssh as always. Nothing there: the user's own ssh config may still reach that
//!    address another way (a `ProxyJump`, a `HostName`, a `Port`), which a plain connect knows nothing of, so
//!    `ssh -G` is asked, at most [`CONFIG_WAIT`]; it reads the config and opens no connection. Another way, or no
//!    answer to read: ssh as always. The plain way: ssh is not started at it at all.
//! 2. **Then its names.** Only when ssh could not reach it, could not find it, or met another key there (another device
//!    may have the address now): the machine's `.local` names are asked on the network itself (mDNS, at most
//!    [`LOOKUP_WAIT`], never the system's resolver, whose cache can hold an old address): the name saved when it was
//!    paired (`hostname`), `<name>.local` for a machine paired before that, and the name its own Flare answers while
//!    Computer sharing is on (`pairing::mdns_host`).
//! 3. **An address is followed only when the machine proves its key there.** ssh runs at the new address with
//!    `HostKeyAlias` still the saved address's pin and strict checking, so ssh itself checks that the computer there
//!    holds the private half of the key pinned at pairing. A name, an announcement or an address is never proof. A
//!    computer with another key is never followed: the link fails with "Its identity changed. Pair again".
//! 4. **Proven: the new address is saved.** The key is pinned for the new address too, then `machines.json` takes the
//!    new address (read strict and written whole, audit #3 and rule 36). Nothing is written before the proof.
//!
//! A machine that is not paired (an alias from `~/.ssh/config`, a typed address with no pinned key) is never followed:
//! there is no key to prove. Every call here is BLOCKING: a link worker's (rule 34).

use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::machines::{Machine, host_word};
use crate::pair_keys::{PublicKey, host_pattern, pin_host};
use crate::remote_link::{LinkError, ssh_argv};
use crate::ssh_problem::{NOT_REACHED, SshProblem, sort_down};

/// How long the saved address (and each new one) may take to accept a TCP connect on ssh's port.
pub const PROBE_WAIT: Duration = Duration::from_secs(3);
/// How long the network is asked for the machine's names.
pub const LOOKUP_WAIT: Duration = Duration::from_secs(3);
/// How long `ssh -G` may take to say what the user's ssh config makes of the saved address.
pub const CONFIG_WAIT: Duration = Duration::from_secs(3);
/// Once one name answered, how much longer the others may take.
const FOUND_GRACE: Duration = Duration::from_millis(400);
/// The most new addresses tried.
const ADDRS_MAX: usize = 6;

/// The network calls of following: a port, so a test needs no network.
pub trait Net: Send + Sync {
    /// BLOCKING (up to `wait`): whether `ip` accepts a TCP connect on `port`.
    fn reaches(&self, ip: IpAddr, port: u16, wait: Duration) -> bool;
    /// BLOCKING (up to `wait`): the addresses the network answers for `names` (each `<label>.local.`).
    fn lookup(&self, names: &[String], wait: Duration) -> Vec<IpAddr>;
    /// BLOCKING (up to `wait`): what `argv` (`ssh -G`, see [`config_argv`]) prints; None when it failed or took longer.
    fn ssh_config(&self, argv: &[String], wait: Duration) -> Option<String>;
}

/// The real network: a TCP connect, and mDNS through `mdns-sd` (a daemon of its own, so the Add a machine dialog's
/// browse is never touched).
pub struct RealNet;

impl Net for RealNet {
    fn reaches(&self, ip: IpAddr, port: u16, wait: Duration) -> bool {
        std::net::TcpStream::connect_timeout(&SocketAddr::new(ip, port), wait).is_ok()
    }

    fn lookup(&self, names: &[String], wait: Duration) -> Vec<IpAddr> {
        use mdns_sd::{HostnameResolutionEvent as Ev, RecvTimeoutError};
        if names.is_empty() {
            return Vec::new();
        }
        let d = match mdns_sd::ServiceDaemon::new() {
            Ok(d) => d,
            Err(e) => {
                log::info!("machines: no mDNS to look a machine up: {e}");
                return Vec::new();
            }
        };
        let ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        let mut asks: Vec<_> = names
            .iter()
            .filter_map(|n| d.resolve_hostname(n, Some(ms)).ok())
            .map(Some)
            .collect();
        let until = Instant::now() + wait;
        let mut first: Option<Instant> = None;
        let mut found: Vec<IpAddr> = Vec::new();
        while asks.iter().any(Option::is_some) {
            let end = first.map_or(until, |f| (f + FOUND_GRACE).min(until));
            if Instant::now() >= end {
                break;
            }
            for slot in &mut asks {
                let Some(rx) = slot else { continue };
                // sync-ok: a link worker looks the machine up, every wait capped by `wait`
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(Ev::AddressesFound(_, addrs)) => {
                        for a in addrs {
                            let ip = a.to_ip_addr();
                            if !found.contains(&ip) {
                                found.push(ip);
                            }
                        }
                        first.get_or_insert_with(Instant::now);
                    }
                    Ok(Ev::SearchTimeout(_) | Ev::SearchStopped(_))
                    | Err(RecvTimeoutError::Disconnected) => *slot = None,
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                }
            }
        }
        let _ = d.shutdown();
        found
    }

    fn ssh_config(&self, argv: &[String], wait: Duration) -> Option<String> {
        let (exe, args) = argv.split_first()?;
        let mut cmd = std::process::Command::new(exe); // sync-ok: a link worker asks ssh for its config
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window, ever.
            cmd.creation_flags(0x0800_0000);
        }
        let end = Instant::now() + wait;
        let mut child = cmd.spawn().ok()?;
        let out = child.stdout.take();
        let (tx, rx) = mpsc::channel();
        // Read on a thread of its own: the pipe can fill before ssh ends, and a command of the config's `Match exec`
        // could hold it open. A thread that cannot start drops `tx`, which ends the wait below at once.
        let started = std::thread::Builder::new()
            .name("flare-ssh-config".into())
            .spawn(move || {
                let mut said = Vec::new();
                if out.is_some_and(|mut o| o.read_to_end(&mut said).is_ok()) {
                    let _ = tx.send(said);
                }
            });
        if let Err(e) = started {
            log::warn!("could not read ssh's config: {e}");
        }
        // sync-ok: a link worker, capped by `wait`
        let said = rx.recv_timeout(wait).ok();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return said
                        .filter(|_| status.success())
                        .map(|s| String::from_utf8_lossy(&s).into_owned());
                }
                Ok(None) if said.is_some() && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(10)); // sync-ok: a link worker; ssh is ending
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait(); // sync-ok: a link worker, after a kill: the child is gone at once
                    return None;
                }
            }
        }
    }
}

/// Pure: whether a machine can be followed: it was paired (its host key pinned in Flare's own known-hosts file) and
/// is reached at an address of its own.
pub fn followable(m: &Machine) -> bool {
    m.host_key.is_some() && m.known_hosts.is_some() && m.host.is_some()
}

/// Pure: `<name>.local` when a computer's name is one DNS label (letters, digits and inner dashes, 63 at most), as a
/// Mac's or a PC's own computer name is (`Sams-Mac-Mini`, `DESKTOP-4F2K`); none for a name with a space or an
/// apostrophe ("Sam's PC"), which is no host name.
pub fn local_name(name: &str) -> Option<String> {
    let label = name.strip_suffix(".local").unwrap_or(name);
    let ok = !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then(|| format!("{label}.local"))
}

/// Pure: a `.local` name as mDNS asks it: ending in `.local.`.
fn mdns_name(h: &str) -> String {
    if h.ends_with(".local.") {
        h.to_string()
    } else if h.ends_with(".local") {
        format!("{h}.")
    } else {
        format!("{}.local.", h.trim_end_matches('.'))
    }
}

/// Pure: the names a machine is asked for on the network, in order, each once: the `.local` name saved at pairing,
/// `<name>.local` (a machine paired before names were saved), and the name its own Flare answers while Computer
/// sharing is on.
pub fn lookup_names(m: &Machine) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |n: String| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    if let Some(h) = m.hostname.as_deref().filter(|h| host_word(h)) {
        add(mdns_name(h));
    }
    // Its own name, not one typed for it in Flare: the network knows only that one.
    let name = m.own_name.as_deref().unwrap_or(&m.name);
    if let Some(l) = local_name(name.trim()) {
        add(mdns_name(&l));
    }
    if !name.trim().is_empty() {
        add(crate::pairing::mdns_host(name));
    }
    out
}

/// Pure: the addresses worth trying, in order: none twice, not the saved one, no loopback, unspecified or link-local
/// IPv6 address (it needs a zone the lookup does not give), IPv4 first, at most `ADDRS_MAX`.
pub fn usable(found: Vec<IpAddr>, saved: Option<IpAddr>) -> Vec<IpAddr> {
    let mut out: Vec<IpAddr> = Vec::new();
    for ip in found {
        let link_local_v6 = matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80);
        if Some(ip) == saved
            || out.contains(&ip)
            || ip.is_loopback()
            || ip.is_unspecified()
            || link_local_v6
        {
            continue;
        }
        out.push(ip);
    }
    out.sort_by_key(IpAddr::is_ipv6);
    out.truncate(ADDRS_MAX);
    out
}

/// Pure: the machine at `addr`: its address there, and its alias too when the alias was the old address.
pub fn moved(m: &Machine, addr: &str) -> Machine {
    let mut n = m.clone();
    if m.ssh == m.target() {
        n.ssh = addr.to_string();
    }
    n.host = Some(addr.to_string());
    n
}

/// Pure: the name the machine's key is pinned under in Flare's known-hosts file: its saved address (with the port
/// when it is not 22), as pairing pinned it.
pub fn pin_alias(m: &Machine) -> String {
    host_pattern(m.target(), m.port.unwrap_or(22))
}

/// Pure: ssh's argv for the machine at a new address, made to prove the pinned key there: the usual argv
/// (`ssh_argv`: Flare's key only, Flare's known-hosts file only, strict checking) with its `HostKeyAlias` put back to
/// the saved address's pin, so ssh checks the key it meets against that pin and nothing else, and `CheckHostIP=no`, so
/// the new address is never looked up or learned on its own. None for a machine with no pin.
pub fn trial_argv(ssh: &str, m: &Machine, addr: &str) -> Option<Vec<String>> {
    let mut argv = ssh_argv(ssh, &moved(m, addr))?;
    // `ssh_argv` names the new address's pin, which does not exist yet: the old one is the proof.
    let alias = argv.iter().position(|a| a.starts_with("HostKeyAlias="))?;
    argv[alias] = format!("HostKeyAlias={}", pin_alias(m));
    let at = argv.iter().position(|a| a == "BatchMode=yes")? + 1;
    argv.splice(at..at, ["-o".to_string(), "CheckHostIP=no".to_string()]);
    Some(argv)
}

/// Pure: the question to ssh about a machine's own link: the link's argv ([`ssh_argv`]) with `-G` first, so ssh prints
/// the settings it would use there and ends, and with no remote command. None when there is no such argv.
pub fn config_argv(ssh: &str, m: &Machine) -> Option<Vec<String>> {
    let mut argv = ssh_argv(ssh, m)?;
    argv.pop();
    argv.insert(1, "-G".into());
    Some(argv)
}

/// Pure: whether `text` (what `ssh -G` printed for `ip`) says that ssh does not simply connect to `ip` on `port`: it
/// goes through a jump host or a command, or to another host or port. Text with no host or no port in it cannot be
/// read, and counts as another way: ssh itself then decides.
pub fn goes_another_way(text: &str, ip: IpAddr, port: u16) -> bool {
    let (mut host_read, mut port_read) = (false, false);
    for line in text.lines() {
        let Some((word, value)) = line.trim().split_once(char::is_whitespace) else {
            continue;
        };
        let value = value.trim();
        let another = match word.to_ascii_lowercase().as_str() {
            "proxyjump" | "proxycommand" => !value.eq_ignore_ascii_case("none"),
            "hostname" => {
                host_read = true;
                value.parse::<IpAddr>().ok() != Some(ip)
            }
            "port" => {
                port_read = true;
                value.parse::<u16>().ok() != Some(port)
            }
            _ => false,
        };
        if another {
            return true;
        }
    }
    !(host_read && port_read)
}

/// BLOCKING (up to [`CONFIG_WAIT`]): whether ssh is to be started at the saved address although nothing answers a
/// plain connect to `ip` there: the user's ssh config reaches it another way, or could not be read.
fn config_reaches(m: &Machine, ssh: &str, net: &dyn Net, ip: IpAddr, port: u16) -> bool {
    let text = config_argv(ssh, m).and_then(|a| net.ssh_config(&a, CONFIG_WAIT));
    let another = text
        .as_deref()
        .is_none_or(|t| goes_another_way(t, ip, port));
    if another {
        log::info!(
            "machines: {} does not answer directly; ssh tries it by the ssh config",
            m.id
        );
    }
    another
}

/// Pure: what ssh said, sorted (none for a refusal of Flare's own, or words that are no case).
fn problem(e: &LinkError) -> Option<SshProblem> {
    match e {
        LinkError::Down(m) => sort_down(m),
        LinkError::Refused(_) => None,
    }
}

/// Pure: whether a failed link at the saved address is one to look further for: nothing answered, the name was not
/// found, or a computer with another key holds the address now.
pub fn may_follow(e: &LinkError) -> bool {
    matches!(
        problem(e),
        Some(SshProblem::NotAnswering | SshProblem::NotFound | SshProblem::IdentityChanged)
    )
}

/// BLOCKING (a link worker's): the machine's link, followed to a new address when the saved one no longer reaches it
/// (see the module text). `start` starts ssh with an argv and says hello. The machine as it should now be saved comes
/// back with the link when it was found at a new address.
pub fn connect<T>(
    m: &Machine,
    ssh: &str,
    net: &dyn Net,
    start: &mut dyn FnMut(&[String]) -> Result<T, LinkError>,
) -> Result<(T, Option<Machine>), LinkError> {
    let cannot = || LinkError::Down(format!("cannot build the ssh command for {}", m.id));
    let argv = ssh_argv(ssh, m).ok_or_else(cannot)?;
    if !followable(m) {
        return start(&argv).map(|t| (t, None));
    }
    let port = m.port.unwrap_or(22);
    let saved = m.target().parse::<IpAddr>().ok();
    let first = match saved {
        // The ssh config is asked only when the check found nothing: a machine that answers costs nothing more.
        Some(ip)
            if !net.reaches(ip, port, PROBE_WAIT) && !config_reaches(m, ssh, net, ip, port) =>
        {
            LinkError::Down(format!(
                "{NOT_REACHED}nothing answered at {ip} port {port} within {} s",
                PROBE_WAIT.as_secs()
            ))
        }
        _ => match start(&argv) {
            Ok(t) => return Ok((t, None)),
            Err(e) if may_follow(&e) => e,
            Err(e) => return Err(e),
        },
    };
    let names = lookup_names(m);
    let found = usable(net.lookup(&names, LOOKUP_WAIT), saved);
    log::info!(
        "machines: {} did not answer at {}; looked up {names:?}: {found:?}",
        m.id,
        m.target()
    );
    let mut other_key: Option<LinkError> = None;
    // A refusal of the host's own comes only after ssh proved the key there: it is the answer to show.
    let mut refused: Option<LinkError> = None;
    for ip in found {
        if !net.reaches(ip, port, PROBE_WAIT) {
            continue;
        }
        let addr = ip.to_string();
        let Some(argv) = trial_argv(ssh, m, &addr) else {
            continue;
        };
        match start(&argv) {
            Ok(t) => return Ok((t, Some(moved(m, &addr)))),
            // Another computer, or another key: never followed.
            Err(e) if problem(&e) == Some(SshProblem::IdentityChanged) => {
                log::warn!(
                    "machines: {addr} answers for {} but does not prove its key",
                    m.id
                );
                other_key = Some(e);
            }
            Err(e @ LinkError::Refused(_)) => {
                log::info!("machines: {} refused at {addr}: {e}", m.id);
                refused.get_or_insert(e);
            }
            Err(e) => log::info!("machines: {} not reached at {addr}: {e}", m.id),
        }
    }
    Err(refused.or(other_key).unwrap_or(first))
}

/// Pure: Flare's known-hosts text with `key` (a saved `host_key`) pinned for `pattern` too, its type taken from the
/// line that pins it now. None when no line pins that key (nothing to copy).
pub fn repin(text: &str, pattern: &str, key: &str) -> Option<String> {
    let kind = text.lines().find_map(|l| {
        let mut w = l.split_ascii_whitespace();
        let (_, kind, k) = (w.next()?, w.next()?, w.next()?);
        (k == key).then(|| kind.to_string())
    })?;
    Some(pin_host(
        text,
        pattern,
        &PublicKey {
            kind,
            key: key.to_string(),
        },
    ))
}

/// BLOCKING (two reads and two whole-file writes, a link worker's): a machine proven at a new address is saved there:
/// its key pinned for the new address in Flare's known-hosts file, then `machines.json`'s entry with the same id and
/// the same host key takes the new address. A file that cannot be read whole is never saved over (audit #3), and an
/// address another paired machine is saved at with another key is never taken (its pin stays its own).
pub fn save_moved(machines: &Path, was: &Machine, now: &Machine) -> Result<(), String> {
    let (Some(key), Some(known), Some(addr)) = (&was.host_key, &was.known_hosts, &now.host) else {
        return Err("only a paired machine is followed".into());
    };
    // Both files are read, changed and saved whole: a Remove or a pairing at the same time waits.
    let _one = crate::machines::list_lock();
    let known = Path::new(known);
    let text = std::fs::read_to_string(known).map_err(|e| e.to_string())?; // sync-ok: a link worker
    let pattern = host_pattern(addr, now.port.unwrap_or(22));
    let pinned = repin(&text, &pattern, key)
        .ok_or_else(|| "the machine's key is not pinned in Flare's known hosts".to_string())?;
    let mut list = crate::machines::load_machines(machines)?;
    // Another paired machine saved at that address relies on the pin there: replacing it would let that machine's next
    // link open this computer under its name. Not saved; this link still runs, and the next one follows again.
    if let Some(other) = list.iter().find(|e| {
        e.id != was.id
            && e.host_key.as_deref().is_some_and(|k| k != key.as_str())
            && host_pattern(e.target(), e.port.unwrap_or(22)) == pattern
    }) {
        return Err(format!("{} is saved at {addr} with another key", other.id));
    }
    let Some(entry) = list
        .iter_mut()
        .find(|e| e.id == was.id && e.host_key.as_deref() == Some(key.as_str()))
    else {
        return Err(format!("{} is no longer in machines.json", was.id));
    };
    entry.host = now.host.clone();
    entry.ssh = now.ssh.clone();
    flare_settings::atomic::write_atomic(known, &pinned).map_err(|e| e.to_string())?;
    flare_settings::atomic::write_atomic(machines, &crate::machines::machines_json(&list))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flare_tabs::tabs::Os;
    use std::collections::HashMap;
    use std::sync::Mutex;

    const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIPinnedKeyOfTheMacMini0000000000000000";

    fn mac(known: &str) -> Machine {
        Machine {
            id: "sams-mac-mini".into(),
            name: "Sams-Mac-Mini".into(),
            kind: Some(Os::Mac),
            ssh: "192.0.2.242".into(),
            user: Some("max".into()),
            flare: "/Applications/Flare.app/Contents/MacOS/flare".into(),
            host: Some("192.0.2.242".into()),
            key: Some("/k/id_flare_ed25519".into()),
            known_hosts: Some(known.into()),
            host_key: Some(KEY.into()),
            ..Machine::default()
        }
    }

    /// A network in memory: the addresses that accept a connect, what each name answers, and what `ssh -G` prints
    /// (`config`; None is the answer of a config that does not name the address).
    #[derive(Default)]
    struct FakeNet {
        up: Vec<IpAddr>,
        names: HashMap<String, Vec<IpAddr>>,
        asked: Mutex<Vec<String>>,
        config: Option<String>,
        config_fails: bool,
        config_asked: Mutex<Vec<Vec<String>>>,
    }

    impl Net for FakeNet {
        fn reaches(&self, ip: IpAddr, _port: u16, _wait: Duration) -> bool {
            self.up.contains(&ip)
        }
        fn lookup(&self, names: &[String], _wait: Duration) -> Vec<IpAddr> {
            self.asked.lock().unwrap().extend(names.iter().cloned());
            names
                .iter()
                .flat_map(|n| self.names.get(n).cloned().unwrap_or_default())
                .collect()
        }
        fn ssh_config(&self, argv: &[String], _wait: Duration) -> Option<String> {
            self.config_asked.lock().unwrap().push(argv.to_vec());
            if self.config_fails {
                return None;
            }
            let port = argv
                .iter()
                .position(|a| a == "-p")
                .map_or("22", |at| argv[at + 1].as_str());
            let plain = || config_text(argv.last().unwrap(), port, "");
            Some(self.config.clone().unwrap_or_else(plain))
        }
    }

    /// What `ssh -G` prints (OpenSSH 9.5, cut short), with `more` lines at its end, where ssh puts a jump host.
    fn config_text(host: &str, port: &str, more: &str) -> String {
        format!(
            "host 192.0.2.242\nuser me\nhostname {host}\nport {port}\naddressfamily any\nbatchmode yes\n\
             hostbasedauthentication no\nproxyusefdpass no\nhostkeyalgorithms ssh-ed25519,rsa-sha2-512\n\
             connecttimeout 15\nipqos af21 cs1\n{more}"
        )
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    /// A stand-in for ssh: the address it was pointed at, and whether that computer proves the pinned key. A computer
    /// with another key answers as ssh does with strict checking.
    fn ssh_at<'a>(
        keys: &'a HashMap<&'static str, bool>,
    ) -> impl FnMut(&[String]) -> Result<String, LinkError> + 'a {
        move |argv: &[String]| {
            let at = argv[argv.len() - 2].clone();
            match keys.get(at.as_str()) {
                Some(true) => Ok(at),
                Some(false) => Err(LinkError::Down(
                    "the link ended; ssh said: Host key verification failed.".into(),
                )),
                None => Err(LinkError::Down(format!(
                    "the link ended; ssh said: ssh: connect to host {at} port 22: Connection timed out"
                ))),
            }
        }
    }

    /// Rule 1373: the saved address does not answer, the machine's `.local` name answers with a new address, and the
    /// computer there proves the pinned key: the link is made there and the moved machine comes back to be saved.
    #[test]
    fn the_same_key_at_a_new_address_is_followed() {
        let m = mac("/p/flare_known_hosts");
        let mut net = FakeNet {
            up: vec![ip("192.0.2.76")],
            ..FakeNet::default()
        };
        net.names.insert(
            "Sams-Mac-Mini.local.".into(),
            vec![ip("fe80::1"), ip("192.0.2.251"), ip("192.0.2.76")],
        );
        let keys = HashMap::from([("192.0.2.76", true)]);
        let mut tried: Vec<Vec<String>> = Vec::new();
        let mut ssh = ssh_at(&keys);
        let (link, now) = connect(&m, "ssh", &net, &mut |a: &[String]| {
            tried.push(a.to_vec());
            ssh(a)
        })
        .unwrap();
        assert_eq!(link, "192.0.2.76");
        let now = now.expect("moved");
        assert_eq!(now.host.as_deref(), Some("192.0.2.76"));
        assert_eq!(now.ssh, "192.0.2.76", "the alias was the old address");
        assert_eq!(now.host_key, m.host_key);
        // The saved address was never handed to ssh (its short check failed); .251 does not answer at all.
        assert_eq!(tried.len(), 1, "{tried:?}");
        let argv = &tried[0];
        for want in [
            "HostKeyAlias=192.0.2.242",
            "CheckHostIP=no",
            "StrictHostKeyChecking=yes",
            "UserKnownHostsFile=/p/flare_known_hosts",
            "IdentitiesOnly=yes",
        ] {
            assert!(argv.iter().any(|a| a == want), "{want}: {argv:?}");
        }
        assert_eq!(
            *net.asked.lock().unwrap(),
            ["Sams-Mac-Mini.local.", "Sams-Mac-Mini-flare.local."]
        );
    }

    /// Rule 1373: a computer at the new address that does not prove the pinned key is never followed, even when it
    /// answers to the machine's name; the link fails with the identity line, and nothing comes back to be saved.
    #[test]
    fn another_key_at_a_new_address_is_refused() {
        let m = mac("/p/kh");
        let mut net = FakeNet {
            up: vec![ip("192.0.2.9")],
            ..FakeNet::default()
        };
        net.names
            .insert("Sams-Mac-Mini.local.".into(), vec![ip("192.0.2.9")]);
        let keys = HashMap::from([("192.0.2.9", false)]);
        let mut ssh = ssh_at(&keys);
        let Err(e) = connect(&m, "ssh", &net, &mut ssh) else {
            panic!("another key is never followed");
        };
        assert_eq!(
            crate::machines::failure_line("Sams-Mac-Mini", &e, 1),
            "Its identity changed. Pair again"
        );
    }

    /// The saved address answers and proves the key: nothing is looked up. A machine found nowhere is "Not answering"
    /// after the short checks; one that is not paired is never followed; a refusal of the host's own is the answer.
    #[test]
    fn the_saved_address_is_used_when_it_answers_and_nothing_else_is_tried_otherwise() {
        let m = mac("/p/kh");
        let net = FakeNet {
            up: vec![ip("192.0.2.242")],
            ..FakeNet::default()
        };
        let keys = HashMap::from([("192.0.2.242", true)]);
        let mut ssh = ssh_at(&keys);
        let (link, now) = connect(&m, "ssh", &net, &mut ssh).unwrap();
        assert_eq!((link.as_str(), now), ("192.0.2.242", None));
        assert!(net.asked.lock().unwrap().is_empty());
        // Found nowhere: Flare's own check says so, in the plain words.
        let off = FakeNet::default();
        let e = connect(&m, "ssh", &off, &mut ssh).unwrap_err();
        assert_eq!(
            crate::machines::failure_line("Sams-Mac-Mini", &e, 1),
            "Not answering"
        );
        // An alias from ~/.ssh/config (no pinned key): ssh as always, nothing looked up.
        let alias = Machine {
            id: "nas".into(),
            name: "nas".into(),
            ssh: "nas".into(),
            flare: "flare".into(),
            ..Machine::default()
        };
        let quiet = FakeNet::default();
        assert!(connect(&alias, "ssh", &quiet, &mut ssh).is_err());
        assert!(quiet.asked.lock().unwrap().is_empty());
        // The host answered and refused: no other address is looked for.
        let refused = |_: &[String]| -> Result<String, LinkError> {
            Err(LinkError::Refused(flare_ctl::CtlError::new(
                "unsupported_protocol",
                "remote protocol 2 here, 1 there",
            )))
        };
        assert!(connect(&m, "ssh", &net, &mut { refused }).is_err());
        let net2 = FakeNet {
            up: vec![ip("192.0.2.242")],
            ..FakeNet::default()
        };
        let _ = connect(&m, "ssh", &net2, &mut { refused });
        assert!(net2.asked.lock().unwrap().is_empty());
    }

    #[test]
    fn names_addresses_and_the_alias_are_read_plainly() {
        assert_eq!(
            local_name("Sams-Mac-Mini").as_deref(),
            Some("Sams-Mac-Mini.local")
        );
        assert_eq!(
            local_name("DESKTOP-4F2K.local").as_deref(),
            Some("DESKTOP-4F2K.local")
        );
        for bad in ["Sam's PC", "", "-x", "a b", "æøå", &"x".repeat(64)] {
            assert_eq!(local_name(bad), None, "{bad}");
        }
        let mut m = mac("/p/kh");
        m.hostname = Some("studio.local".into());
        assert_eq!(
            lookup_names(&m),
            [
                "studio.local.",
                "Sams-Mac-Mini.local.",
                "Sams-Mac-Mini-flare.local."
            ]
        );
        m.name = "Sam's PC".into();
        m.hostname = None;
<<<<<<< HEAD
        assert_eq!(lookup_names(&m), ["Sam-s-PC-flare.local."]);
=======
        assert_eq!(lookup_names(&m), ["Max-s-PC-flare.local."]);
        // A name typed for it in Flare is not one the network knows.
        crate::computer_look::MachineEdit::Name("Attic".into()).apply(&mut m);
        assert_eq!(lookup_names(&m), ["Max-s-PC-flare.local."]);
>>>>>>> origin/main
        assert_eq!(
            usable(
                vec![
                    ip("fd00::5"),
                    ip("192.0.2.242"),
                    ip("127.0.0.1"),
                    ip("fe80::1"),
                    ip("192.0.2.76"),
                    ip("192.0.2.76"),
                ],
                Some(ip("192.0.2.242"))
            ),
            [ip("192.0.2.76"), ip("fd00::5")]
        );
        // A port that is not 22: the pin's own pattern.
        m.port = Some(2222);
        assert_eq!(pin_alias(&m), "[192.0.2.242]:2222");
        let argv = trial_argv("ssh", &m, "192.0.2.76").unwrap();
        assert_eq!(
            &argv[..5],
            ["ssh", "-o", "BatchMode=yes", "-o", "CheckHostIP=no"]
        );
        // One alias only, and it is the old address's pin: ssh keeps the first it reads.
        let aliases: Vec<&String> = argv
            .iter()
            .filter(|a| a.starts_with("HostKeyAlias="))
            .collect();
        assert_eq!(aliases, ["HostKeyAlias=[192.0.2.242]:2222"]);
        // No pin, no proof: such a machine is never tried elsewhere.
        let mut unpinned = m.clone();
        unpinned.host_key = None;
        assert_eq!(trial_argv("ssh", &unpinned, "192.0.2.76"), None);
        assert_eq!(argv[argv.len() - 2], "192.0.2.76");
        // The alias is kept when it is a name of its own.
        let mut named = mac("/p/kh");
        named.ssh = "mini".into();
        assert_eq!(moved(&named, "192.0.2.76").ssh, "mini");
        assert!(!followable(&Machine::default()));
    }

    /// Rule 1373: a proven move is saved: the key pinned for the new address too (its type copied from the pin there
    /// is), and the entry with that id and that key takes the new address; other entries and lines stay as they were.
    #[test]
    fn a_proven_move_is_saved_and_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("flare_known_hosts");
        std::fs::write(
            &known,
            format!("192.0.2.242 ssh-ed25519 {KEY}\n192.0.2.5 ssh-ed25519 AAAAother\n"),
        )
        .unwrap();
        let m = mac(&known.to_string_lossy());
        let other = Machine {
            id: "pc".into(),
            name: "PC".into(),
            ssh: "pc".into(),
            flare: "flare".into(),
            ..Machine::default()
        };
        let file = crate::machines::machines_file(dir.path());
        crate::machines::FileMachines::new(dir.path())
            .save(&[m.clone(), other.clone()])
            .unwrap();
        save_moved(&file, &m, &moved(&m, "192.0.2.76")).unwrap();
        let list = crate::machines::read_machines(&file);
        assert_eq!(list[0].host.as_deref(), Some("192.0.2.76"));
        assert_eq!(list[0].ssh, "192.0.2.76");
        assert_eq!(list[0].host_key.as_deref(), Some(KEY));
        assert_eq!(list[1], other);
        let text = std::fs::read_to_string(&known).unwrap();
        assert!(
            text.contains(&format!("192.0.2.76 ssh-ed25519 {KEY}\n")),
            "{text}"
        );
        assert!(text.contains("192.0.2.5 ssh-ed25519 AAAAother"), "{text}");
        // An entry whose key is not the one proven is never moved; a broken file is never saved over.
        let mut stranger = m.clone();
        stranger.host_key = Some("AAAAstranger".into());
        assert!(save_moved(&file, &stranger, &moved(&stranger, "192.0.2.99")).is_err());
        std::fs::write(&file, "{ not json").unwrap();
        assert!(save_moved(&file, &m, &moved(&m, "192.0.2.77")).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
        assert_eq!(repin("x ssh-ed25519 AAAAother\n", "y", KEY), None);
    }

    /// Rule 1373: a machine proven at an address another paired machine is saved at (with another key) is never saved
    /// there: the other machine's pin would become this one's key, and its next link would open this computer under
    /// its name. Both files stay as they were; a pin no saved machine uses is replaced as before.
    #[test]
    fn a_move_onto_another_machines_address_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let known = dir.path().join("flare_known_hosts");
        let pins = format!("192.0.2.242 ssh-ed25519 {KEY}\n192.0.2.5 ssh-ed25519 AAAAother\n");
        std::fs::write(&known, &pins).unwrap();
        let m = mac(&known.to_string_lossy());
        let mut pc = m.clone();
        pc.id = "pc".into();
        pc.name = "PC".into();
        pc.ssh = "192.0.2.5".into();
        pc.host = Some("192.0.2.5".into());
        pc.host_key = Some("AAAAother".into());
        let file = crate::machines::machines_file(dir.path());
        crate::machines::FileMachines::new(dir.path())
            .save(&[m.clone(), pc])
            .unwrap();
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(save_moved(&file, &m, &moved(&m, "192.0.2.5")).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        assert_eq!(std::fs::read_to_string(&known).unwrap(), pins);
        // A stale pin no saved machine uses is replaced.
        std::fs::write(&known, format!("{pins}192.0.2.8 ssh-ed25519 AAAAstale\n")).unwrap();
        save_moved(&file, &m, &moved(&m, "192.0.2.8")).unwrap();
        let text = std::fs::read_to_string(&known).unwrap();
        assert!(
            text.contains(&format!("192.0.2.8 ssh-ed25519 {KEY}\n")),
            "{text}"
        );
        assert!(!text.contains("AAAAstale"), "{text}");
    }

    /// A computer at the new address that proved the key and then refused (its Flare's own answer) is that answer, not
    /// "Not answering" from the saved address.
    #[test]
    fn a_refusal_at_the_new_address_is_the_answer() {
        let m = mac("/p/kh");
        let mut net = FakeNet {
            up: vec![ip("192.0.2.76")],
            ..FakeNet::default()
        };
        net.names
            .insert("Sams-Mac-Mini.local.".into(), vec![ip("192.0.2.76")]);
        let e = connect(
            &m,
            "ssh",
            &net,
            &mut |_: &[String]| -> Result<String, LinkError> {
                Err(LinkError::Refused(flare_ctl::CtlError::new(
                    "unsupported_protocol",
                    "remote protocol 2 here, 1 there",
                )))
            },
        )
        .unwrap_err();
        assert!(matches!(e, LinkError::Refused(_)), "{e:?}");
    }

    /// Rule 1373: nothing answers a plain connect to the saved address, but the user's ssh config reaches it another
    /// way (away from home): ssh is started there once, the link comes back unmoved, and nothing is looked up.
    #[test]
    fn an_address_the_ssh_config_reaches_another_way_is_tried() {
        let m = mac("/p/kh");
        let keys = HashMap::from([("192.0.2.242", true)]);
        for config in [
            config_text("192.0.2.242", "22", "proxyjump me@jump.example.org\n"),
            config_text(
                "192.0.2.242",
                "22",
                "proxycommand ssh -W %h:%p jump.example.org\n",
            ),
            config_text("studio.example.net", "22", ""),
            config_text("192.0.2.242", "2200", ""),
        ] {
            let net = FakeNet {
                config: Some(config.clone()),
                ..FakeNet::default()
            };
            let mut ssh = ssh_at(&keys);
            let mut count = 0;
            let (link, now) = connect(&m, "ssh", &net, &mut |a: &[String]| {
                count += 1;
                ssh(a)
            })
            .unwrap_or_else(|e| panic!("{e}: {config}"));
            assert_eq!((link.as_str(), now), ("192.0.2.242", None), "{config}");
            assert_eq!(count, 1, "{config}");
            assert!(net.asked.lock().unwrap().is_empty(), "{config}");
        }
    }

    /// Rule 1373: a saved address with no way of its own in the ssh config, where nothing answers, is never handed to
    /// ssh (which would wait its whole connect limit): the short check is the answer, and the names are asked.
    #[test]
    fn a_plain_route_that_does_not_answer_is_never_handed_to_ssh() {
        for port in [None, Some(2222)] {
            let mut m = mac("/p/kh");
            m.port = port;
            let net = FakeNet::default();
            let mut count = 0;
            let e = connect(&m, "ssh", &net, &mut |_: &[String]| {
                count += 1;
                Ok(())
            })
            .unwrap_err();
            assert_eq!(count, 0, "{port:?}");
            assert!(e.to_string().contains(NOT_REACHED), "{e}");
            assert_eq!(net.config_asked.lock().unwrap().len(), 1, "{port:?}");
            assert!(!net.asked.lock().unwrap().is_empty(), "{port:?}");
        }
    }

    /// Rule 1373: when `ssh -G` fails or takes too long, ssh itself is started at the saved address and decides.
    #[test]
    fn a_config_that_cannot_be_read_leaves_it_to_ssh() {
        let m = mac("/p/kh");
        let net = FakeNet {
            config_fails: true,
            ..FakeNet::default()
        };
        let keys = HashMap::from([("192.0.2.242", true)]);
        let mut ssh = ssh_at(&keys);
        let (link, now) = connect(&m, "ssh", &net, &mut ssh).unwrap();
        assert_eq!((link.as_str(), now), ("192.0.2.242", None));
        assert!(net.asked.lock().unwrap().is_empty());
    }

    /// Rule 1373: the way the ssh config gives does not reach the machine either (home again, the jump host off): the
    /// machine is still looked for by its names, and followed when it proves its key.
    #[test]
    fn a_route_that_fails_still_looks_for_the_machine() {
        let m = mac("/p/kh");
        let mut net = FakeNet {
            up: vec![ip("192.0.2.76")],
            config: Some(config_text(
                "192.0.2.242",
                "22",
                "proxyjump me@jump.example.org\n",
            )),
            ..FakeNet::default()
        };
        net.names
            .insert("Sams-Mac-Mini.local.".into(), vec![ip("192.0.2.76")]);
        let keys = HashMap::from([("192.0.2.76", true)]);
        let mut ssh = ssh_at(&keys);
        let mut tried: Vec<String> = Vec::new();
        let (link, now) = connect(&m, "ssh", &net, &mut |a: &[String]| {
            tried.push(a[a.len() - 2].clone());
            ssh(a)
        })
        .unwrap();
        assert_eq!(link, "192.0.2.76");
        assert_eq!(
            now.and_then(|n| n.host).as_deref(),
            Some("192.0.2.76"),
            "moved"
        );
        assert_eq!(tried, ["192.0.2.242", "192.0.2.76"]);
    }

    /// Rule 1373: a machine that answers at its saved address costs no `ssh -G`.
    #[test]
    fn the_saved_address_that_answers_never_asks_the_ssh_config() {
        let m = mac("/p/kh");
        let net = FakeNet {
            up: vec![ip("192.0.2.242")],
            ..FakeNet::default()
        };
        let keys = HashMap::from([("192.0.2.242", true)]);
        assert!(connect(&m, "ssh", &net, &mut ssh_at(&keys)).is_ok());
        assert!(net.config_asked.lock().unwrap().is_empty());
    }

    /// The question is the link's own argv, so ssh answers for that very link, and it runs nothing on the host.
    #[test]
    fn the_config_question_is_the_links_own_argv_and_runs_nothing() {
        let mut m = mac("/p/kh");
        m.port = Some(2222);
        let link = ssh_argv("ssh", &m).unwrap();
        assert!(link.last().unwrap().contains("--serve-remote"), "{link:?}");
        let mut asked = config_argv("ssh", &m).unwrap();
        assert!(
            !asked.iter().any(|a| a.contains("--serve-remote")),
            "{asked:?}"
        );
        assert_eq!(asked.last().unwrap(), "192.0.2.242");
        let at = asked.iter().position(|a| a == "-p").expect("the port");
        assert_eq!(asked[at + 1], "2222");
        assert_eq!(asked.remove(1), "-G");
        assert_eq!(asked, link[..link.len() - 1]);
    }

    #[test]
    fn the_ssh_configs_way_is_read_plainly() {
        let at = ip("192.0.2.242");
        let other = |text: &str| goes_another_way(text, at, 22);
        let plain = config_text("192.0.2.242", "22", "");
        assert!(!other(&plain));
        assert!(!other(&plain.replace('\n', "\r\n")), "CRLF line ends");
        assert!(!other(&format!("{plain}proxyjump none\n")));
        assert!(!other(&format!("{plain}proxycommand none\r\n")));
        assert!(other(&format!("{plain}proxyjump jump.example.org\r\n")));
        assert!(other(&format!("{plain}ProxyCommand nc %h %p\n")));
        assert!(other(&config_text("192.0.2.7", "22", "")));
        assert!(other(&config_text("studio.example.net", "22", "")));
        assert!(other(&config_text("192.0.2.242", "2200", "")));
        // The port asked for is the machine's own, and an IPv6 address may be written another way.
        assert!(goes_another_way(&plain, at, 2222));
        let v6 = config_text("fd00::5", "22", "");
        assert!(!goes_another_way(&v6, ip("fd00:0:0:0:0:0:0:5"), 22));
        // Nothing to read: ssh decides.
        for text in ["", "hostname 192.0.2.242\n", "port 22\n", "no such option"] {
            assert!(other(text), "{text:?}");
        }
    }

    /// The real call: what a program prints comes back, one that fails or is not there is None, and one that does not
    /// end is stopped at the limit. A plain program stands in for ssh, so no ssh client or config is needed.
    #[test]
    fn the_config_question_ends_in_time() {
        let run = |argv: &[&str], wait: Duration| {
            let argv: Vec<String> = argv.iter().map(ToString::to_string).collect();
            RealNet.ssh_config(&argv, wait)
        };
        let (says, fails, hangs): (&[&str], &[&str], &[&str]) = if cfg!(windows) {
            (
                &["cmd.exe", "/c", "echo", "port", "22"],
                &["cmd.exe", "/c", "exit", "3"],
                &["ping.exe", "-n", "60", "127.0.0.1"],
            )
        } else {
            (
                &["/bin/sh", "-c", "echo port 22"],
                &["/bin/sh", "-c", "exit 3"],
                &["/bin/sleep", "60"],
            )
        };
        let long = Duration::from_secs(20);
        assert_eq!(run(says, long).as_deref().map(str::trim), Some("port 22"));
        assert_eq!(run(fails, long), None);
        assert_eq!(run(&["flare-no-such-program"], long), None);
        assert_eq!(run(&[], long), None);
        let start = Instant::now();
        assert_eq!(run(hangs, Duration::from_millis(300)), None);
        assert!(start.elapsed() < Duration::from_secs(20));
    }
}
