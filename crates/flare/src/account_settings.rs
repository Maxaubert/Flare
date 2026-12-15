//! The settings every Claude account shares (rule 1625, spec `docs/superpowers/specs/2026-12-13-accounts-design.md`,
//! "Shared settings"). An extra account's `settings.json` and `settings.local.json` are hard links to the user's own in
//! `~/.claude`. Claude saves them by a temp file and a rename, so a setting changed in an account ends in a file of its
//! own. [`share_settings`] carries that change into the user's file and links the account again. It compares both files
//! with the version they last had in common, which is kept in the account's folder ([`BASE_DIR`]).
//!
//! All of it is file work for the accounts worker or a tab's start worker, under `accounts::LINKING`. These files can
//! hold secrets (`env`): no key, value or text of them is ever logged.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::accounts::{JsonMap, aside_name, is_link, remove_link, text_at, write_owner_only};

/// The files of `~/.claude` that a change in an extra account is carried into.
pub const SETTINGS: [&str; 2] = ["settings.json", "settings.local.json"];
/// The shared files that are only ever linked from the user's own: a changed copy is kept aside.
pub const PLAIN: [&str; 2] = ["CLAUDE.md", "keybindings.json"];
/// The folder in an account that remembers what each shared file was when it was last the same as the user's.
pub const BASE_DIR: &str = ".flare-shared";
/// The lists under `permissions` that are merged entry by entry.
const RULE_LISTS: [&str; 4] = ["allow", "deny", "ask", "additionalDirectories"];
const PERMISSIONS: &str = "permissions";

// ---- the merge (pure) ----

/// `main` with the changes `acct` made since `base`. The count is how many keys both changed to something else: there
/// `main` keeps its own.
pub fn merge(base: &JsonMap, main: &JsonMap, acct: &JsonMap) -> (JsonMap, usize) {
    let mut lost = 0;
    let out = merge_maps(base, main, acct, &[], &mut lost);
    (out, lost)
}

fn merge_maps(
    base: &JsonMap,
    main: &JsonMap,
    acct: &JsonMap,
    at: &[&str],
    lost: &mut usize,
) -> JsonMap {
    // Starts as `main`, so its order and every key only it has stay.
    let mut out = main.clone();
    let removed = base.keys().filter(|k| !acct.contains_key(*k));
    for k in acct.keys().chain(removed) {
        let path: Vec<&str> = at.iter().copied().chain([k.as_str()]).collect();
        match merge_value(base.get(k), main.get(k), acct.get(k), &path, lost) {
            Some(v) => {
                if out.get(k) != Some(&v) {
                    out.insert(k.clone(), v);
                }
            }
            // `remove` would move the last key into the gap.
            None => {
                out.shift_remove(k);
            }
        }
    }
    out
}

fn merge_value(
    base: Option<&Value>,
    main: Option<&Value>,
    acct: Option<&Value>,
    at: &[&str],
    lost: &mut usize,
) -> Option<Value> {
    if acct == base || acct == main {
        return main.cloned();
    }
    if main == base {
        return acct.cloned();
    }
    let empty = JsonMap::new();
    let map = |v: Option<&Value>| v.and_then(Value::as_object).cloned();
    let merged = match at {
        [PERMISSIONS, list] if RULE_LISTS.contains(list) => {
            merge_rules(base, main, acct).map(Value::Array)
        }
        // Claude drops the whole key with its last rule: none is an empty one.
        [PERMISSIONS] if [main, acct].iter().all(|v| v.is_none_or(Value::is_object)) => {
            Some(Value::Object(merge_maps(
                &map(base).unwrap_or_default(),
                &map(main).unwrap_or_default(),
                &map(acct).unwrap_or_default(),
                at,
                lost,
            )))
        }
        _ => match (main, acct) {
            (Some(Value::Object(m)), Some(Value::Object(a))) => {
                let b = base.and_then(Value::as_object).unwrap_or(&empty);
                Some(Value::Object(merge_maps(b, m, a, at, lost)))
            }
            _ => None,
        },
    };
    let Some(merged) = merged else {
        *lost += 1;
        return main.cloned();
    };
    let nothing = merged.as_array().is_some_and(Vec::is_empty)
        || merged.as_object().is_some_and(JsonMap::is_empty);
    (main.is_some() || !nothing).then_some(merged)
}

/// `main`'s entries without those the account removed, then those the account added. None when one is not a list.
fn merge_rules(
    base: Option<&Value>,
    main: Option<&Value>,
    acct: Option<&Value>,
) -> Option<Vec<Value>> {
    let list = |v: Option<&Value>| match v {
        None => Some(Vec::new()),
        Some(Value::Array(a)) => Some(a.clone()),
        Some(_) => None,
    };
    let (main, acct) = (list(main)?, list(acct)?);
    let base = list(base).unwrap_or_default();
    let mut out: Vec<Value> = main
        .into_iter()
        .filter(|e| acct.contains(e) || !base.contains(e))
        .collect();
    for e in acct {
        if !base.contains(&e) && !out.contains(&e) {
            out.push(e);
        }
    }
    Some(out)
}

/// Whether the account's file was started over and not changed: most of what `base` and `main` have is gone, or nothing
/// of `base` is left as it was and there is more than one difference. Claude takes an empty or missing file for no
/// settings and saves its one change alone, which would read as "the user removed all the rest".
fn started_over(base: &JsonMap, main: &JsonMap, acct: &JsonMap) -> bool {
    let gone = base
        .keys()
        .filter(|k| main.contains_key(*k) && !acct.contains_key(*k))
        .count();
    let kept = base.iter().filter(|(k, v)| acct.get(*k) == Some(v)).count();
    let set = acct.iter().filter(|(k, v)| base.get(*k) != Some(v)).count();
    (gone >= 2 && gone * 2 > base.len()) || (gone >= 1 && kept == 0 && gone + set >= 2)
}

const BOM: char = '\u{feff}';

/// The settings in `text`; None when it is not a JSON object.
fn parse(text: &str) -> Option<JsonMap> {
    match serde_json::from_str(text.strip_prefix(BOM).unwrap_or(text)) {
        Ok(Value::Object(o)) => Some(o),
        _ => None,
    }
}

/// `map` written the way `like` is: its indent, its line ends and its last line end.
fn text_like(map: &JsonMap, like: &str) -> io::Result<String> {
    let body = like.strip_prefix(BOM).unwrap_or(like).trim_end();
    let indent: Option<String> = body.split_once('\n').map(|(_, rest)| {
        rest.chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect()
    });
    let mut text = match indent {
        None if body.contains('"') => serde_json::to_string(map)?,
        indent => {
            let indent = indent.filter(|i| !i.is_empty()).unwrap_or("  ".into());
            // A line end inside a string is always written `\n`, so each line starts with serde's own indent.
            let lines: Vec<String> = serde_json::to_string_pretty(map)?
                .lines()
                .map(|l| {
                    let inner = l.trim_start_matches(' ');
                    indent.repeat((l.len() - inner.len()) / 2) + inner
                })
                .collect();
            lines.join("\n")
        }
    };
    if like.ends_with('\n') {
        text.push('\n');
    }
    if like.contains("\r\n") {
        text = text.replace('\n', "\r\n");
    }
    if like.starts_with(BOM) {
        text.insert(0, BOM);
    }
    Ok(text)
}

// ---- the files ----

/// What [`share_settings`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shared {
    /// The user's own file has a new version: the other accounts are to be linked again.
    pub wrote: bool,
    /// A change could not be carried over (a file that is not JSON, one that cannot be written). Both files are as they
    /// were, and the next time tries again.
    pub left: bool,
}

enum Step {
    Done,
    Left,
    /// A file changed while it was worked on.
    Again,
}

/// The account's remembered copy of a shared file.
fn base_file(acct: &Path, name: &str) -> PathBuf {
    acct.join(BASE_DIR).join(name)
}

/// What is remembered while neither side has the file: no setting in common.
const NO_SETTINGS: &str = "{}";

/// Which file the account's name was when Flare hard linked it to the user's ([`remember_link`]).
fn link_file(acct: &Path, name: &str) -> PathBuf {
    acct.join(BASE_DIR).join(format!("{name}.link"))
}

/// The account's file is still the one Flare linked, so Claude saved nothing there: a text of its own is an edit in
/// place that was in the user's file too, until that one was replaced.
fn still_linked_file(acct: &Path, name: &str) -> bool {
    let was = text_at(&link_file(acct, name)).ok().flatten();
    was.is_some() && was == file_id(&acct.join(name))
}

fn file_id(p: &Path) -> Option<String> {
    // sync-ok: the accounts worker or a tab's start worker
    let f = std::fs::File::open(p).ok()?;
    flare_convo::tail::file_key(&f).map(|(volume, index)| format!("{volume}:{index}"))
}

/// Keeps which file the account's is now, when it is a hard link to the user's. A copy (another drive) has none: every
/// change in it is the account's own.
fn remember_link(main: &Path, acct: &Path, name: &str) {
    let file = link_file(acct, name);
    let id = file_id(main).filter(|id| file_id(&acct.join(name)).as_ref() == Some(id));
    if text_at(&file).ok().flatten() == id {
        return;
    }
    let kept = id.is_some_and(|id| write_owner_only(&file, id).is_ok());
    if !kept {
        // sync-ok: the accounts worker or a tab's start worker; Flare's own file
        let _ = std::fs::remove_file(&file);
    }
}

/// Carries the settings changed in the account `acct` into the user's own folder `main`, and links the account's files
/// to them again. Without `write_main` (an account that is not listed) nothing in `main` is written and a changed copy
/// stays as it is. Never fails: what went wrong is logged without a word of the files.
pub fn share_settings(main: &Path, acct: &Path, write_main: bool) -> Shared {
    share_settings_with(main, acct, write_main, &mut |_| {})
}

/// [`share_settings`], with `before_save` run before each last look at the files (a test seam).
pub fn share_settings_with(
    main: &Path,
    acct: &Path,
    write_main: bool,
    before_save: &mut dyn FnMut(&str),
) -> Shared {
    let mut all = Shared::default();
    for name in SETTINGS {
        let mut left = true;
        for _ in 0..3 {
            let save = &mut || before_save(name);
            match share_one(main, acct, name, write_main, &mut all.wrote, save) {
                Ok(Step::Done) => {
                    left = false;
                    break;
                }
                Ok(Step::Left) => break,
                Ok(Step::Again) => {}
                Err(e) => {
                    // The kind alone: a message could name a path.
                    log::warn!(
                        "accounts: {name} of a Claude account is not shared: {}",
                        e.kind()
                    );
                    break;
                }
            }
        }
        all.left |= left;
    }
    all
}

fn share_one(
    main_dir: &Path,
    acct: &Path,
    name: &str,
    write_main: bool,
    wrote: &mut bool,
    before_save: &mut dyn FnMut(),
) -> io::Result<Step> {
    let own = acct.join(name);
    if is_link(&own) {
        remove_link(&own)?;
    }
    let Some(main) = real_file(&main_dir.join(name))? else {
        return share_first(main_dir, acct, name, write_main, wrote);
    };
    let Some(main_text) = text_at(&main)? else {
        return Ok(Step::Again);
    };
    let acct_text = text_at(&own)?;
    let base_text = text_at(&base_file(acct, name)).unwrap_or(None);
    // What the account's file becomes linked to.
    let mut now = main_text.clone();
    if let Some(text) = acct_text.as_deref().filter(|t| *t != main_text) {
        let changed = base_text.as_deref() != Some(text);
        let Some(main_map) = parse(&main_text) else {
            log::warn!("accounts: the user's {name} is not JSON, a Claude account keeps its copy");
            return Ok(if changed { Step::Left } else { Step::Done });
        };
        if changed {
            let Some(acct_map) = parse(text) else {
                log::warn!("accounts: a Claude account's {name} is not JSON, it is not shared");
                return Ok(Step::Left);
            };
            // After the read, so a save that came meanwhile never passes for the linked file.
            let older = still_linked_file(acct, name);
            if older && same_file(&main, &own) {
                // One file with two texts: it is written to right now.
                return Ok(Step::Again);
            }
            let base = base_text.as_deref().and_then(parse);
            match base.filter(|b| !older && !started_over(b, &main_map, &acct_map)) {
                Some(base) => {
                    let (merged, lost) = merge(&base, &main_map, &acct_map);
                    if merged != main_map {
                        if !write_main {
                            return Ok(Step::Left);
                        }
                        if lost > 0 {
                            keep_aside(acct, name, text.as_bytes())?;
                        }
                        now = text_like(&merged, &main_text)?;
                        let texts = (main_text.as_str(), now.as_str(), text);
                        if !replace_main(&main, texts, acct, name, before_save)? {
                            return Ok(Step::Again);
                        }
                        *wrote = true;
                        // The account's text is shared from here on, also when it cannot be linked now: shared again
                        // later it would bring back what the user took out meanwhile.
                        remember(acct, name, text.as_bytes());
                    }
                    if lost > 0 {
                        log::info!("accounts: {lost} settings changed in two places, kept aside");
                        keep_aside(acct, name, text.as_bytes())?;
                    }
                }
                // Nothing says what the account changed and what is only old or lost here: the user's file stays as it is.
                None if acct_map != main_map && !acct_map.is_empty() => {
                    if !write_main {
                        return Ok(Step::Left);
                    }
                    log::info!(
                        "accounts: {name} of a Claude account differs, its copy is kept aside"
                    );
                    keep_aside(acct, name, text.as_bytes())?;
                }
                None => {}
            }
        }
    }
    let mine = acct_text.as_deref().map(str::as_bytes);
    if !link_own(&main, &own, mine, now.as_bytes())? {
        return Ok(Step::Again);
    }
    remember(acct, name, now.as_bytes());
    remember_link(&main, acct, name);
    Ok(Step::Done)
}

/// The user has no such file. One the account made becomes it; one the user deleted is never brought back, nor one that
/// was there before anything was remembered: it can be what the user deleted.
fn share_first(
    main_dir: &Path,
    acct: &Path,
    name: &str,
    write_main: bool,
    wrote: &mut bool,
) -> io::Result<Step> {
    let own = acct.join(name);
    let base = text_at(&base_file(acct, name)).unwrap_or(None);
    let Some(text) = text_at(&own)? else {
        // From now on a file in the account is one it made.
        if base.as_deref() != Some(NO_SETTINGS) {
            remember(acct, name, NO_SETTINGS.as_bytes());
        }
        return Ok(Step::Done);
    };
    if base.as_ref() == Some(&text) {
        return Ok(Step::Done);
    }
    let map = parse(&text);
    if map.as_ref().is_some_and(JsonMap::is_empty) {
        return Ok(Step::Done);
    }
    // sync-ok: the accounts worker or a tab's start worker
    if map.is_none() || !write_main || !main_dir.is_dir() {
        return Ok(Step::Left);
    }
    let Some(base) = base else {
        log::info!("accounts: the user has no {name}, a Claude account's copy is kept aside");
        keep_aside(acct, name, text.as_bytes())?;
        remember(acct, name, text.as_bytes());
        return Ok(Step::Done);
    };
    if parse(&base).is_none_or(|b| !b.is_empty()) {
        return Ok(Step::Left);
    }
    let main = main_dir.join(name);
    let tmp = temp_beside(&main);
    let made = write_owner_only(&tmp, &text)
        .and_then(|()| flare_win::private_file::inherit_access(&tmp))
        // A link never replaces a file that came meanwhile, a rename would.
        // sync-ok: the accounts worker or a tab's start worker
        .and_then(|()| std::fs::hard_link(&tmp, &main));
    // sync-ok: the accounts worker or a tab's start worker; Flare's own temp file
    let _ = std::fs::remove_file(&tmp);
    match made {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Step::Again),
        Err(e) => return Err(e),
    }
    *wrote = true;
    remember(acct, name, text.as_bytes());
    if !link_own(&main, &own, Some(text.as_bytes()), text.as_bytes())? {
        return Ok(Step::Again);
    }
    remember_link(&main, acct, name);
    Ok(Step::Done)
}

/// Links the account's [`PLAIN`] files to the user's own, which is never written. A copy the account changed is kept
/// aside first (`CLAUDE.md.own`); one that only is the user's older file is not.
pub fn link_plain(main_dir: &Path, acct: &Path, name: &str) -> io::Result<()> {
    let own = acct.join(name);
    if is_link(&own) {
        remove_link(&own)?;
    }
    let Some(main) = real_file(&main_dir.join(name))? else {
        return Ok(());
    };
    for _ in 0..3 {
        let Some(theirs) = bytes_at(&main)? else {
            return Ok(());
        };
        let mine = bytes_at(&own)?;
        if let Some(mine) = &mine
            && *mine != theirs
            && bytes_at(&base_file(acct, name))?.as_ref() != Some(mine)
        {
            log::info!("accounts: {name} of a Claude account was changed there, it is kept aside");
            keep_aside(acct, name, mine)?;
        }
        if link_own(&main, &own, mine.as_deref(), &theirs)? {
            remember(acct, name, &theirs);
            return Ok(());
        }
    }
    Err(io::Error::other("the file keeps changing"))
}

/// Before an account's folder is deleted: each shared file with a change that is nowhere else is renamed aside, and
/// `accounts::remove_account` leaves it there.
pub fn keep_unshared(main_dir: &Path, acct: &Path) -> io::Result<()> {
    for name in SETTINGS.into_iter().chain(PLAIN) {
        let own = acct.join(name);
        if is_link(&own) {
            continue;
        }
        let Some(mine) = bytes_at(&own)? else {
            continue;
        };
        let known = |p: &Path| bytes_at(p).ok().flatten().as_ref() == Some(&mine);
        let nothing = SETTINGS.contains(&name)
            && std::str::from_utf8(&mine).is_ok_and(|t| parse(t).is_some_and(|m| m.is_empty()));
        if !nothing && !known(&base_file(acct, name)) && !known(&main_dir.join(name)) {
            log::info!("accounts: {name} of a removed Claude account was not shared, it stays");
            keep_aside(acct, name, &mine)?;
        }
    }
    Ok(())
}

/// `p` is a copy of a shared file kept aside (`settings.json.own`, `CLAUDE.md.own-2`).
pub fn is_kept(p: &Path) -> bool {
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    SETTINGS.into_iter().chain(PLAIN).any(|n| {
        name.strip_prefix(n)
            .is_some_and(|rest| rest.starts_with(crate::accounts::OWN_SUFFIX))
    })
}

/// The file itself: a link (dotfiles) is followed, so it is written through and never replaced. None when there is none;
/// a link to nothing is an error.
fn real_file(p: &Path) -> io::Result<Option<PathBuf>> {
    if is_link(p) {
        // sync-ok: the accounts worker or a tab's start worker
        return std::fs::canonicalize(p).map(Some);
    }
    // sync-ok: the accounts worker or a tab's start worker
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_file() => Ok(Some(p.to_path_buf())),
        Ok(_) => Err(io::Error::other("not a file")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn bytes_at(p: &Path) -> io::Result<Option<Vec<u8>>> {
    // sync-ok: the accounts worker or a tab's start worker
    match std::fs::read(p) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A temp name beside `file`, of this process alone: another Flare on the same home never writes into it.
fn temp_beside(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    file.with_file_name(format!(".{name}.flare-{}.tmp", std::process::id()))
}

/// Where the user's file as it was before Flare's last write is kept: beside the account folders, owner only.
pub fn backup_file(acct: &Path, name: &str) -> PathBuf {
    acct.with_file_name(format!("main-{name}.bak"))
}

/// The user's own file gets the text `new`, in one step, when it is still `old` and the account's `mine`. False when not. The
/// file before it is kept once ([`backup_file`]), and who may read the file stays the same.
fn replace_main(
    main: &Path,
    (old, new, mine): (&str, &str, &str),
    acct: &Path,
    name: &str,
    before_save: &mut dyn FnMut(),
) -> io::Result<bool> {
    // sync-ok: the accounts worker or a tab's start worker
    if std::fs::metadata(main)?.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let own = acct.join(name);
    write_owner_only(&backup_file(acct, name), old)?;
    let tmp = temp_beside(main);
    let saved = write_owner_only(&tmp, new)
        .and_then(|()| flare_win::private_file::same_access(main, &tmp))
        .and_then(|()| {
            before_save();
            if text_at(main)?.as_deref() != Some(old) || text_at(&own)?.as_deref() != Some(mine) {
                return Ok(false);
            }
            // sync-ok: the accounts worker or a tab's start worker
            std::fs::rename(&tmp, main).map(|()| true)
        });
    // sync-ok: the accounts worker or a tab's start worker; Flare's own temp file
    let _ = std::fs::remove_file(&tmp);
    saved
}

/// Whether two names are one file.
fn same_file(a: &Path, b: &Path) -> bool {
    file_id(a).is_some_and(|id| file_id(b) == Some(id))
}

/// The account's file becomes a hard link to the user's (a copy on another drive), when it is still `expected` and the
/// user's is still `now`. False when not. One that is linked already is left alone.
fn link_own(main: &Path, own: &Path, expected: Option<&[u8]>, now: &[u8]) -> io::Result<bool> {
    if expected.is_some() && same_file(main, own) {
        return Ok(true);
    }
    let tmp = temp_beside(own);
    // sync-ok: the accounts worker or a tab's start worker; one a crash left behind
    let _ = std::fs::remove_file(&tmp);
    // sync-ok: the accounts worker or a tab's start worker
    if std::fs::hard_link(main, &tmp).is_err() {
        if expected.is_some() && bytes_at(main)?.as_deref() == expected {
            return Ok(true);
        }
        // sync-ok: another drive: a copy, made again when the user's file changes
        std::fs::copy(main, &tmp)?;
    }
    let done = match (bytes_at(&tmp), bytes_at(own)) {
        // sync-ok: the account folder's own name only
        (Ok(new), Ok(old)) if new.as_deref() == Some(now) && old.as_deref() == expected => {
            std::fs::rename(&tmp, own).map(|()| true)
        }
        (Ok(_), Ok(_)) => Ok(false),
        (Err(e), _) | (_, Err(e)) => Err(e),
    };
    // sync-ok: the accounts worker or a tab's start worker; Flare's own temp name
    let _ = std::fs::remove_file(&tmp);
    done
}

/// Keeps what the shared file is now, owner only. One that cannot be written is dropped: a wrong one would be worse
/// than none.
fn remember(acct: &Path, name: &str, now: &[u8]) {
    let file = base_file(acct, name);
    if bytes_at(&file).is_ok_and(|b| b.as_deref() == Some(now)) {
        return;
    }
    // sync-ok: the accounts worker or a tab's start worker
    let wrote = std::fs::create_dir_all(acct.join(BASE_DIR)).and_then(|()| {
        let tmp = temp_beside(&file);
        write_owner_only(&tmp, now)?;
        // sync-ok: the accounts worker or a tab's start worker
        std::fs::rename(&tmp, &file)
    });
    if let Err(e) = wrote {
        log::warn!(
            "accounts: the shared {name} could not be remembered: {}",
            e.kind()
        );
        // sync-ok: the accounts worker or a tab's start worker; Flare's own file
        let _ = std::fs::remove_file(&file);
    }
}

/// Keeps `text` as `<name>.own` (then `.own-2`), owner only, unless a kept copy has the same text.
fn keep_aside(acct: &Path, name: &str, text: &[u8]) -> io::Result<()> {
    // sync-ok: the accounts worker or a tab's start worker
    let there = std::fs::read_dir(acct)?.flatten().any(|e| {
        let of_it = e.file_name().to_string_lossy().starts_with(name);
        of_it && is_kept(&e.path()) && bytes_at(&e.path()).ok().flatten().as_deref() == Some(text)
    });
    if there {
        return Ok(());
    }
    write_owner_only(&aside_name(acct, name), text)
}

/// Rule 1625 on fixture folders: a home, a profile and made-up settings. No real home is touched.
#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::*;
    use crate::accounts::{Accounts, AccountsIo, RealIo, account_dir};

    const A: &str = "3fa9c2d1";
    const B: &str = "5be0a7c4";

    /// A home with settings, and a profile that lists two extra Claude accounts, made and linked.
    struct Pc {
        t: tempfile::TempDir,
        io: RealIo,
    }

    impl Pc {
        fn new(settings: &Value) -> Pc {
            let t = tempfile::tempdir().unwrap();
            let (home, profile) = (t.path().join("home"), t.path().join("profile"));
            std::fs::create_dir_all(home.join(".claude")).unwrap();
            std::fs::create_dir_all(&profile).unwrap();
            let io = RealIo {
                profile,
                home: Some(home),
            };
            let pc = Pc { t, io };
            std::fs::write(pc.main(), pretty(settings)).unwrap();
            let mut a = Accounts::default();
            assert!(a.add("claude", A) && a.add("claude", B));
            pc.io.save(&a).unwrap();
            pc.io.make("claude", A).unwrap();
            pc.io.make("claude", B).unwrap();
            pc
        }
        fn main(&self) -> PathBuf {
            self.home().join("settings.json")
        }
        fn home(&self) -> PathBuf {
            self.t.path().join("home").join(".claude")
        }
        fn dir(&self, id: &str) -> PathBuf {
            account_dir(&self.io.profile, "claude", id).unwrap()
        }
        fn own(&self, id: &str) -> PathBuf {
            self.dir(id).join("settings.json")
        }
        fn relink(&self, id: &str) {
            assert!(self.io.relink("claude", id));
        }
        /// The user's file and every account's hold `v`.
        fn all_are(&self, v: &Value) {
            for p in [self.main(), self.own(A), self.own(B)] {
                assert_eq!(&at(&p), v, "{}", p.display());
            }
        }
    }

    fn pretty(v: &Value) -> String {
        serde_json::to_string_pretty(v).unwrap()
    }

    fn text(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    fn at(p: &Path) -> Value {
        serde_json::from_str(&text(p)).unwrap()
    }

    /// Saves as Claude does: a temp file and a rename, which breaks a hard link.
    fn save_text(p: &Path, text: &str) {
        let tmp = p.with_file_name("settings.json.tmp.1");
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(&tmp, p).unwrap();
    }

    fn change(p: &Path, f: impl FnOnce(&mut Value)) {
        let mut v = at(p);
        f(&mut v);
        save_text(p, &pretty(&v));
    }

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        n.sort();
        n
    }

    fn sample() -> Value {
        json!({
            "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "one"}]}]},
            "env": {"DUMMY": "1"},
            "theme": "dark",
            "permissions": {"allow": ["Read", "Bash(ls)"], "deny": ["Bash(rm)"]},
            "someKeyOfTomorrow": [1, {"x": null}],
        })
    }

    /// Rule 1625: a change in one account reaches the user's file at its relink, and another account at its own.
    #[test]
    fn a_setting_changed_in_one_account_reaches_all() {
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| {
            v["theme"] = json!("light");
            v["permissions"]["allow"] = json!(["Bash(ls)", "Edit"]);
        });
        pc.relink(A);
        pc.relink(B);
        let mut want = sample();
        want["theme"] = json!("light");
        want["permissions"]["allow"] = json!(["Bash(ls)", "Edit"]);
        pc.all_are(&want);
        // The user's key order stays.
        let keys: Vec<String> = at(&pc.main())
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let order = ["hooks", "env", "theme", "permissions", "someKeyOfTomorrow"];
        assert_eq!(keys, order);
    }

    /// Rule 1625: the sweep brings a change of either account, and one of the default account, to all of them.
    #[test]
    fn one_sweep_shares_the_changes_of_every_account() {
        let pc = Pc::new(&sample());
        change(&pc.main(), |v| v["model"] = json!("m"));
        change(&pc.own(A), |v| v["env"]["DUMMY_A"] = json!("a"));
        change(&pc.own(B), |v| {
            v["permissions"]["allow"] = json!(["Read", "Bash(ls)", "Glob"]);
            v.as_object_mut().unwrap().shift_remove("theme");
        });
        pc.io.share_settings();
        let mut want = sample();
        want["model"] = json!("m");
        want["env"]["DUMMY_A"] = json!("a");
        want["permissions"]["allow"] = json!(["Read", "Bash(ls)", "Glob"]);
        want.as_object_mut().unwrap().shift_remove("theme");
        pc.all_are(&want);
        // Linked again: a change in place is everywhere at once.
        assert!(same_file(&pc.main(), &pc.own(A)) && same_file(&pc.main(), &pc.own(B)));
        assert!(!pc.dir(A).join("settings.json.own").exists());
    }

    /// Rule 1625, key by key: base, main, account, the result and how many the account lost.
    #[test]
    fn the_merge_goes_key_by_key_and_rule_by_rule() {
        let p = |allow: Value| json!({ "permissions": { "allow": allow } });
        let cases = [
            // Both changed the same key: the user's file wins, also against a removal.
            (
                json!({"a":1}),
                json!({"a":2}),
                json!({"a":3}),
                json!({"a":2}),
                1,
            ),
            (json!({"a":1}), json!({"a":2}), json!({}), json!({"a":2}), 1),
            (json!({"a":1}), json!({}), json!({"a":3}), json!({}), 1),
            (
                json!({"a":1}),
                json!({"a":3}),
                json!({"a":3}),
                json!({"a":3}),
                0,
            ),
            // One side only.
            (
                json!({"a":1,"b":1,"c":1}),
                json!({"a":1,"b":1,"c":1}),
                json!({"b":1,"c":1}),
                json!({"b":1,"c":1}),
                0,
            ),
            (json!({"a":1}), json!({}), json!({"a":1}), json!({}), 0),
            (
                json!({}),
                json!({"m":1}),
                json!({"n":1}),
                json!({"m":1,"n":1}),
                0,
            ),
            // Deeper keys on their own; another list is one value.
            (
                json!({"env":{"x":1}}),
                json!({"env":{"x":1,"m":1}}),
                json!({"env":{"a":1}}),
                json!({"env":{"m":1,"a":1}}),
                0,
            ),
            (
                json!({"l":[1]}),
                json!({"l":[1,2]}),
                json!({"l":[1,3]}),
                json!({"l":[1,2]}),
                1,
            ),
            // Rules: an added and a removed one of each side carry over.
            (
                p(json!(["a", "b", "c"])),
                p(json!(["m", "a", "b"])),
                p(json!(["b", "c", "n"])),
                p(json!(["m", "b", "n"])),
                0,
            ),
            // Claude drops the key with its last rule.
            (
                p(json!(["a"])),
                p(json!(["a", "m"])),
                json!({}),
                p(json!(["m"])),
                0,
            ),
            (
                p(json!(["a"])),
                json!({}),
                p(json!(["a", "n"])),
                p(json!(["n"])),
                0,
            ),
            (
                p(json!(["a"])),
                p(json!("odd")),
                p(json!(["a", "n"])),
                p(json!("odd")),
                1,
            ),
        ];
        for (base, main, acct, want, lost) in cases {
            let o = |v: &Value| v.as_object().unwrap().clone();
            let (got, n) = merge(&o(&base), &o(&main), &o(&acct));
            assert_eq!(
                (Value::Object(got), n),
                (want, lost),
                "{base} {main} {acct}"
            );
        }
    }

    /// Rule 1625: where both changed the same key the user's file wins, and the account's copy is kept aside once.
    #[test]
    fn a_change_in_two_places_keeps_the_users_and_the_other_aside() {
        let pc = Pc::new(&sample());
        change(&pc.main(), |v| v["theme"] = json!("light"));
        change(&pc.own(A), |v| {
            v["theme"] = json!("blue");
            v["model"] = json!("m");
        });
        let copy = text(&pc.own(A));
        pc.relink(A);
        pc.relink(A);
        pc.relink(B);
        let mut want = sample();
        want["theme"] = json!("light");
        want["model"] = json!("m");
        pc.all_are(&want);
        assert_eq!(text(&pc.dir(A).join("settings.json.own")), copy);
        assert!(!pc.dir(A).join("settings.json.own-2").exists());
        assert!(flare_win::private_file::is_private(&pc.dir(A).join("settings.json.own")).unwrap());
    }

    /// Rule 1625: an account an older Flare linked has no remembered version. Nothing says whether its copy is changed or
    /// only old, so the user's file stays to the byte (a removed rule never comes back) and the copy is kept aside.
    #[test]
    fn without_a_remembered_version_the_users_file_stays() {
        let pc = Pc::new(&sample());
        std::fs::remove_dir_all(pc.dir(A).join(BASE_DIR)).unwrap();
        change(&pc.own(A), |v| {
            v["permissions"]["allow"] = json!(["Read", "OldRule"])
        });
        let (before, copy) = (text(&pc.main()), text(&pc.own(A)));
        pc.relink(A);
        assert_eq!(text(&pc.main()), before);
        assert_eq!(text(&pc.own(A)), before);
        assert_eq!(text(&pc.dir(A).join("settings.json.own")), copy);
        // From now on it is remembered.
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        pc.relink(A);
        assert_eq!(at(&pc.main())["theme"], "light");
    }

    /// Rule 1625: a file that is not a JSON object, on either side, changes nothing, and the next time works.
    #[test]
    fn a_broken_file_leaves_both_as_they_are() {
        for bad in ["{ \"theme\": ", "", "[1]", "// note\n{}"] {
            let pc = Pc::new(&sample());
            change(&pc.own(A), |v| v["theme"] = json!("light"));
            let (good, mine) = (text(&pc.main()), text(&pc.own(A)));
            save_text(&pc.main(), bad);
            pc.relink(A);
            pc.relink(B);
            assert_eq!(
                (text(&pc.main()).as_str(), text(&pc.own(A))),
                (bad, mine.clone())
            );
            assert_eq!(text(&pc.own(B)), good, "a broken file is not handed on");
            save_text(&pc.main(), &good);
            save_text(&pc.own(A), bad);
            pc.relink(A);
            assert_eq!((text(&pc.main()), text(&pc.own(A)).as_str()), (good, bad));
            save_text(&pc.own(A), &mine);
            pc.relink(A);
            assert_eq!(at(&pc.main())["theme"], "light");
            assert_eq!(names(&pc.home()), ["settings.json"]);
        }
    }

    /// Rule 1625: nothing is written when nothing changed, the same settings written another way included; a write keeps the
    /// file before it, owner only, outside `~/.claude`.
    #[test]
    fn only_a_real_change_is_written_and_the_file_before_it_is_kept() {
        let pc = Pc::new(&sample());
        let time = |p: &Path| std::fs::metadata(p).unwrap().modified().unwrap();
        let (before, at_first) = (text(&pc.main()), time(&pc.main()));
        let bak = backup_file(&pc.dir(A), "settings.json");
        for _ in 0..2 {
            pc.io.share_settings();
            pc.relink(A);
            save_text(&pc.own(A), &sample().to_string());
        }
        pc.io.share_settings();
        assert_eq!(
            (text(&pc.main()), time(&pc.main())),
            (before.clone(), at_first)
        );
        assert_eq!(text(&pc.own(A)), before);
        assert!(!bak.exists() && !pc.dir(A).join("settings.json.own").exists());
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        pc.io.share_settings();
        assert_eq!(text(&bak), before);
        let second = text(&pc.main());
        change(&pc.own(B), |v| v["theme"] = json!("blue"));
        pc.io.share_settings();
        assert_eq!(
            text(&bak),
            second,
            "one backup: the last file before a write"
        );
        for p in [bak, pc.dir(A).join(BASE_DIR).join("settings.json")] {
            assert!(flare_win::private_file::is_private(&p).unwrap());
        }
        assert_eq!(names(&pc.home()), ["settings.json"], "no temp file is left");
    }

    /// Rule 1625: the user's indent, line ends, last line end and byte order mark stay.
    #[test]
    fn the_users_way_of_writing_stays() {
        for (like, want) in [
            ("{\n\t\"a\": 1\n}\n", "{\n\t\"a\": 2\n}\n"),
            (
                "\u{feff}{\r\n    \"a\": 1\r\n}",
                "\u{feff}{\r\n    \"a\": 2\r\n}",
            ),
            ("{\"a\":1}", "{\"a\":2}"),
            ("{}", "{\n  \"a\": 2\n}"),
        ] {
            let map = json!({"a": 2}).as_object().unwrap().clone();
            assert_eq!(text_like(&map, like).unwrap(), want);
            assert!(parse(want).is_some());
        }
    }

    /// Rule 1625: a save that lands between the read and the write, in either file, is read again and never lost.
    #[test]
    fn a_save_that_comes_meanwhile_is_never_lost() {
        for theirs in [true, false] {
            let pc = Pc::new(&sample());
            change(&pc.own(A), |v| v["theme"] = json!("light"));
            let late = if theirs { pc.main() } else { pc.own(A) };
            let mut n = 0;
            let did = share_settings_with(&pc.home(), &pc.dir(A), true, &mut |_| {
                n += 1;
                if n == 1 {
                    change(&late, |v| v["late"] = json!(true));
                }
            });
            assert_eq!(
                (did, n),
                (
                    Shared {
                        wrote: true,
                        left: false
                    },
                    2
                )
            );
            let mut want = sample();
            want["theme"] = json!("light");
            want["late"] = json!(true);
            pc.relink(B);
            pc.all_are(&want);
        }
        // One that never rests is left for the next time.
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        let mut n = 0;
        let did = share_settings_with(&pc.home(), &pc.dir(A), true, &mut |_| {
            n += 1;
            change(&pc.main(), |v| v["late"] = json!(n));
        });
        assert_eq!(
            did,
            Shared {
                wrote: false,
                left: true
            }
        );
        assert_eq!(at(&pc.main())["theme"], "dark");
        assert_eq!(at(&pc.own(A))["theme"], "light");
    }

    /// Rule 1625: a file only one side has. One the account made becomes the user's; one the user deleted stays deleted.
    #[test]
    fn a_file_only_one_side_has() {
        let pc = Pc::new(&sample());
        let local = |dir: PathBuf| dir.join("settings.local.json");
        std::fs::write(local(pc.dir(A)), r#"{"permissions":{"allow":["Read"]}}"#).unwrap();
        pc.io.share_settings();
        for dir in [pc.home(), pc.dir(B)] {
            assert_eq!(at(&local(dir))["permissions"]["allow"], json!(["Read"]));
        }
        std::fs::remove_file(local(pc.home())).unwrap();
        change(&local(pc.dir(A)), |v| v["theme"] = json!("light"));
        pc.io.share_settings();
        assert!(!local(pc.home()).exists());
        assert_eq!(at(&local(pc.dir(A)))["theme"], "light", "kept, not shared");
        // The account lost its file: that is no change, it gets the user's again.
        std::fs::remove_file(pc.own(A)).unwrap();
        pc.relink(A);
        pc.all_are(&sample());
    }

    /// Rule 1625: a `settings.json` that is a link itself (dotfiles) is written through, and stays a link.
    #[test]
    fn a_linked_settings_file_is_written_through() {
        let pc = Pc::new(&sample());
        let real = pc.t.path().join("dotfiles").join("claude.json");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::rename(pc.main(), &real).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, pc.main()).unwrap();
        #[cfg(windows)]
        if let Err(e) = std::os::windows::fs::symlink_file(&real, pc.main()) {
            // Windows lets only an admin, or a PC in developer mode, make one.
            eprintln!("skipped: no file link can be made here ({e})");
            return;
        }
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        pc.io.share_settings();
        assert!(is_link(&pc.main()));
        assert_eq!(at(&real)["theme"], "light");
        assert_eq!(at(&pc.own(B))["theme"], "light");
        assert_eq!(names(real.parent().unwrap()), ["claude.json"]);
        // The file behind the link is gone: nothing is made in its place.
        std::fs::remove_file(&real).unwrap();
        change(&pc.own(A), |v| v["theme"] = json!("blue"));
        pc.relink(A);
        assert!(is_link(&pc.main()) && !real.exists());
        assert_eq!(at(&pc.own(A))["theme"], "blue");
    }

    /// Rule 1625: a write-protected file of the user's stays as it is.
    #[test]
    fn a_read_only_settings_file_is_never_replaced() {
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        let first = std::fs::metadata(pc.main()).unwrap().permissions();
        let mut locked = first.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(pc.main(), locked).unwrap();
        pc.relink(A);
        let left = (at(&pc.main()), at(&pc.own(A))["theme"].clone());
        std::fs::set_permissions(pc.main(), first).unwrap();
        assert_eq!(left, (sample(), json!("light")));
    }

    /// Rule 1625: the user's `CLAUDE.md` and `keybindings.json` are never written. A copy the account changed is kept aside;
    /// one that is only the user's older file is not.
    #[test]
    fn a_changed_claude_md_is_kept_aside_and_never_shared() {
        let pc = Pc::new(&sample());
        for (name, first, mine, theirs) in [
            ("CLAUDE.md", "rules", "my rules", "new rules"),
            ("keybindings.json", "{}", "{\"a\":1}", "{\"b\":1}"),
        ] {
            let (main, own) = (pc.home().join(name), pc.dir(A).join(name));
            let aside = pc.dir(A).join(format!("{name}.own"));
            std::fs::write(&main, first).unwrap();
            pc.relink(A);
            save_text(&main, theirs);
            pc.relink(A);
            assert_eq!(text(&own), theirs);
            assert!(!aside.exists(), "only an older file");
            save_text(&own, mine);
            pc.relink(A);
            pc.relink(A);
            assert_eq!(
                (text(&main).as_str(), text(&own).as_str()),
                (theirs, theirs)
            );
            assert_eq!(text(&aside), mine);
            assert!(!pc.dir(A).join(format!("{name}.own-2")).exists());
        }
    }

    /// Rule 1625: a shared name that cannot be read as a file stops neither a new account nor the other files.
    #[test]
    fn one_bad_shared_file_does_not_stop_a_new_account() {
        let pc = Pc::new(&sample());
        std::fs::create_dir_all(pc.home().join("CLAUDE.md")).unwrap();
        std::fs::write(pc.home().join("keybindings.json"), "{}").unwrap();
        pc.io.make("claude", "77777777").unwrap();
        assert_eq!(at(&pc.own("77777777")), sample());
        assert_eq!(text(&pc.dir("77777777").join("keybindings.json")), "{}");
    }

    /// Rule 1625: removing an account shares its last change first, takes the remembered version away with the folder, and
    /// writes nothing afterwards, not even from a folder made again.
    #[test]
    fn a_removed_account_shares_its_last_change_and_nothing_after() {
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        let mut a = pc.io.load();
        assert!(a.remove("claude", A));
        pc.io.save(&a).unwrap();
        pc.io.remove("claude", A).unwrap();
        assert_eq!(at(&pc.main())["theme"], "light");
        assert!(!pc.dir(A).exists());
        a.claude.leaving.clear();
        pc.io.save(&a).unwrap();
        // Its Claude, still running, makes the folder again.
        let before = text(&pc.main());
        std::fs::create_dir_all(pc.dir(A)).unwrap();
        std::fs::write(pc.own(A), r#"{"theme":"ghost"}"#).unwrap();
        pc.io.share_settings();
        pc.relink(A);
        assert!(pc.io.remove_ghost("claude", A).unwrap());
        assert_eq!(text(&pc.main()), before);
        assert!(!pc.dir(A).exists());
    }

    /// Rule 1625: a change that cannot be shared when its account is removed stays as `settings.json.own`; the login and
    /// the remembered version go.
    #[test]
    fn a_removed_accounts_unshared_change_stays() {
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        let mine = text(&pc.own(A));
        save_text(&pc.main(), "{ broken");
        std::fs::write(pc.dir(A).join(".credentials.json"), "x").unwrap();
        for _ in 0..2 {
            pc.io.remove("claude", A).unwrap();
            assert!(pc.io.remove_ghost("claude", A).unwrap());
            assert_eq!(names(&pc.dir(A)), ["settings.json.own"]);
        }
        assert_eq!(text(&pc.dir(A).join("settings.json.own")), mine);
        assert_eq!(text(&pc.main()), "{ broken");
    }

    /// Rule 1625: while the saved list cannot be read nothing is written to the user's file, and nothing is lost.
    #[test]
    fn an_account_that_is_not_listed_writes_nothing() {
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| v["theme"] = json!("light"));
        let before = text(&pc.main());
        std::fs::write(pc.io.profile.join("accounts.json"), "{ broken").unwrap();
        pc.relink(A);
        pc.io.share_settings();
        assert_eq!(text(&pc.main()), before);
        assert_eq!(at(&pc.own(A))["theme"], "light");
    }

    /// Rule 1625: an edit in place (an editor) goes through the hard link, so it is in the account's file too. Taken back
    /// in the user's file by a rename, it is the user's older text there, no change of the account: a removed rule stays
    /// removed and one put back stays.
    #[test]
    fn an_edit_in_place_the_user_took_back_never_returns() {
        for list in ["allow", "deny"] {
            for (first, then) in [
                (json!(["Bash(ls)", "New"]), json!(["Bash(ls)"])),
                (json!([]), json!(["Bash(ls)"])),
            ] {
                let mut v = sample();
                v["permissions"][list] = json!(["Bash(ls)"]);
                let pc = Pc::new(&v);
                v["permissions"][list] = first;
                std::fs::write(pc.main(), pretty(&v)).unwrap();
                assert_eq!(at(&pc.own(A)), v, "one file");
                v["permissions"][list] = then;
                save_text(&pc.main(), &pretty(&v));
                pc.io.share_settings();
                pc.all_are(&v);
                // A change of the account is still one afterwards.
                change(&pc.own(A), |v| v["theme"] = json!("light"));
                pc.io.share_settings();
                assert_eq!(at(&pc.main())["theme"], "light");
            }
        }
    }

    /// Rule 1625: the first run where the user has no such file any more. The account's copy can be what the user deleted,
    /// so it is kept aside and not made the user's.
    #[test]
    fn without_a_remembered_version_a_deleted_file_is_not_made_again() {
        let pc = Pc::new(&sample());
        std::fs::remove_dir_all(pc.dir(A).join(BASE_DIR)).unwrap();
        std::fs::remove_file(pc.main()).unwrap();
        let copy = text(&pc.own(A));
        pc.io.share_settings();
        pc.io.share_settings();
        assert!(!pc.main().exists());
        assert_eq!(text(&pc.own(A)), copy, "the account works on with it");
        assert_eq!(text(&pc.dir(A).join("settings.json.own")), copy);
        // The user starts again: that is what every account gets.
        std::fs::write(pc.main(), pretty(&json!({"theme": "light"}))).unwrap();
        pc.io.share_settings();
        pc.all_are(&json!({"theme": "light"}));
    }

    /// Rule 1625: an account's file that lost most of its settings was started over (Claude takes an empty file for no
    /// settings and saves its one change). It never empties the user's file.
    #[test]
    fn an_account_file_started_over_never_empties_the_users() {
        for small in [
            json!({}),
            json!({"theme": "light"}),
            json!({"theme": "dark", "new": 1}),
        ] {
            let pc = Pc::new(&sample());
            let before = text(&pc.main());
            save_text(&pc.own(A), &pretty(&small));
            pc.io.share_settings();
            assert_eq!(text(&pc.main()), before, "{small}");
            pc.all_are(&sample());
            let aside = pc.dir(A).join("settings.json.own");
            assert_eq!(aside.exists(), small != json!({}));
        }
    }

    /// Rule 1625: what counts as started over, and what is a change.
    #[test]
    fn a_change_is_told_from_a_file_started_over() {
        for (base, acct, over) in [
            (json!({"a":1,"b":1}), json!({"a":2}), true),
            (json!({"a":1,"b":1,"c":1}), json!({"a":1}), true),
            (json!({"a":1}), json!({"n":1}), true),
            (json!({"a":1}), json!({}), false),
            (json!({"a":1,"b":1}), json!({"a":1}), false),
            (json!({"a":1,"b":1,"c":1}), json!({"a":1,"b":2}), false),
            (
                json!({"a":1,"b":1,"c":1,"d":1}),
                json!({"a":1,"b":1}),
                false,
            ),
            (json!({"a":1}), json!({"a":2,"n":1}), false),
            (json!({}), json!({"n":1}), false),
        ] {
            let o = |v: &Value| v.as_object().unwrap().clone();
            let got = started_over(&o(&base), &o(&base), &o(&acct));
            assert_eq!(got, over, "{base} {acct}");
        }
    }

    /// Rule 1625: the user's file has the change but the account's could not be linked (a program holds it). Taken back by
    /// the user before the next time, the change does not return.
    #[cfg(windows)]
    #[test]
    fn a_change_shared_without_its_link_is_not_shared_twice() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let pc = Pc::new(&sample());
        change(&pc.own(A), |v| {
            v["permissions"]["allow"] = json!(["Read", "Bash(ls)", "New"])
        });
        // Others may read and write it, not rename over it.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(3)
            .open(pc.own(A))
            .unwrap();
        pc.io.share_settings();
        assert_eq!(at(&pc.main())["permissions"]["allow"][2], "New");
        assert!(!same_file(&pc.main(), &pc.own(A)), "it could not be linked");
        change(&pc.main(), |v| {
            v["permissions"]["allow"] = json!(["Read", "Bash(ls)"])
        });
        drop(held);
        pc.io.share_settings();
        pc.all_are(&sample());
    }

    /// Rule 1625: a user's file another program holds open stays as it is, nothing is left beside it, and the next time
    /// works.
    #[cfg(windows)]
    #[test]
    fn a_held_settings_file_is_left_for_the_next_time() {
        use std::os::windows::fs::OpenOptionsExt as _;
        for share in [0, 1, 3] {
            let pc = Pc::new(&sample());
            change(&pc.own(A), |v| v["theme"] = json!("light"));
            let held = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(share)
                .open(pc.main())
                .unwrap();
            let did = share_settings(&pc.home(), &pc.dir(A), true);
            assert_eq!(
                did,
                Shared {
                    wrote: false,
                    left: true
                }
            );
            assert_eq!(at(&pc.own(A))["theme"], "light");
            assert_eq!(names(&pc.home()), ["settings.json"]);
            drop(held);
            assert_eq!(at(&pc.main()), sample());
            pc.io.share_settings();
            assert_eq!(at(&pc.own(B))["theme"], "light");
        }
    }

    /// Rule 1625: a write keeps every number's value, and of a key written twice the last one, as Claude reads it.
    #[test]
    fn numbers_and_doubled_keys_keep_what_they_mean() {
        let odd = r#"{"a":1.0,"b":1e3,"c":-0,"d":18446744073709551615,"e":0.1,"k":1,"k":2,"s":"\u0001 \" \\ \u00e9"}"#;
        let out = text_like(&parse(odd).unwrap(), odd).unwrap();
        let (was, is) = (parse(odd).unwrap(), parse(&out).unwrap());
        assert_eq!(was, is);
        assert_eq!((&is["k"], &is["d"]), (&json!(2), &json!(u64::MAX)));
        for (k, n) in [("a", 1.0), ("b", 1000.0), ("c", 0.0), ("e", 0.1)] {
            assert_eq!(is[k].as_f64(), Some(n));
        }
    }

    /// Rule 1625 with the real Claude Code: a plugin turned off under one account is off in the user's settings and under
    /// the other account. Temp folders, no login, no network. Run by hand: `cargo nextest run -p flare --run-ignored only
    /// the_real_claude`.
    #[test]
    #[ignore = "runs the installed claude"]
    fn the_real_claude_changes_a_setting_for_every_account() {
        let pc = Pc::new(&json!({"theme": "dark"}));
        let market = pc.t.path().join("market");
        std::fs::create_dir_all(market.join(".claude-plugin")).unwrap();
        std::fs::create_dir_all(market.join("p").join(".claude-plugin")).unwrap();
        std::fs::write(
            market.join(".claude-plugin").join("marketplace.json"),
            r#"{"name":"m","owner":{"name":"x"},"plugins":[{"name":"p","source":"./p","description":"d"}]}"#,
        )
        .unwrap();
        std::fs::write(
            market.join("p").join(".claude-plugin").join("plugin.json"),
            r#"{"name":"p","version":"1.0.0","description":"d"}"#,
        )
        .unwrap();
        std::fs::create_dir_all(pc.home().join("plugins")).unwrap();
        pc.relink(A);
        pc.relink(B);
        let home = pc.t.path().join("home");
        let dead = "http://127.0.0.1:9";
        let claude = |id: &str, args: &[&str]| {
            let mut c = std::process::Command::new("claude");
            c.args(args).current_dir(pc.t.path());
            for (k, _) in std::env::vars() {
                if k.starts_with("ANTHROPIC") || k.starts_with("CLAUDE") {
                    c.env_remove(k);
                }
            }
            for k in ["HOME", crate::app_facts::HOME_VAR] {
                c.env(k, &home);
            }
            for k in [
                "ANTHROPIC_BASE_URL",
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
            ] {
                c.env(k, dead);
            }
            c.env("CLAUDE_CONFIG_DIR", pc.dir(id));
            let out = c.output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout).into_owned()
                + &String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{args:?}: {said}");
        };
        claude(
            A,
            &["plugin", "marketplace", "add", &market.to_string_lossy()],
        );
        claude(A, &["plugin", "install", "p@m"]);
        assert!(
            !same_file(&pc.main(), &pc.own(A)),
            "Claude saved by a rename"
        );
        pc.io.share_settings();
        assert_eq!(at(&pc.own(B))["enabledPlugins"]["p@m"], true);
        claude(B, &["plugin", "disable", "p@m"]);
        pc.io.share_settings();
        let want = at(&pc.own(B));
        assert_eq!(
            (&want["enabledPlugins"]["p@m"], &want["theme"]),
            (&json!(false), &json!("dark"))
        );
        pc.all_are(&want);
    }
}
