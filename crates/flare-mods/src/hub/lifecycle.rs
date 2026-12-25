//! The hub's part of install, update, remove and the helper program (plugins phase 7, design 9 and 13).
//!
//! - **Install and update** come in two steps, both on a worker, with the window in between: [`Hub::stage_install`]
//!   unpacks and checks the zip in the staging folder (nothing changes yet; a downgrade is refused here), the window
//!   stops the plugin's views and helper when it replaces one that is on ([`Hub::pause`] keeps them from starting
//!   again meanwhile), and [`Hub::commit_install`] puts the folder in place, records where it came from and its hash,
//!   and scans. The scan decides what the plugin may do: a new plugin is off (an install never turns one on); an
//!   update that asks for more permissions, or names another author, homepage, source or protocol, is turned off until
//!   it is approved again, which is the existing consent check of `reconcile`. A change of maker also wipes its storage
//!   and its browser profile, so a new owner never reads what the old one kept, and forgets the person's choices of
//!   its permissions, so a new owner never gets the old one's "Always allow".
//! - **Remove** ([`Hub::remove_plugin`]): the window turns the plugin off first; here its folder goes to the Recycle
//!   Bin, and its approval, install record, storage, helper log and browser profile are forgotten.
//! - **The helper** ([`Hub::helper_of`]): only a protocol 2 plugin that is on, holds `process` in its live grant and
//!   declares a helper gets one, and not while it is paused or stopped.
//!
//! Each step holds the hub's disk lock, so a scan, an install and a removal never run at once.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flare_ctl::{Grant, Permission};

use super::{Change, Config, Hub, ProfileDirs, Recycle};
use crate::enabled::{EnabledStore, Identity};
use crate::install::{self, Staged};

/// Where the helpers' logs are kept: `plugins-logs` beside the switch file (the profile's folder).
pub fn logs_dir(cfg: &Config) -> PathBuf {
    cfg.state_file
        .parent()
        .map_or_else(|| cfg.dir.join(".logs"), Path::to_path_buf)
        .join("plugins-logs")
}

/// A zip unpacked and checked, waiting for the window to stop what it replaces.
#[derive(Debug)]
pub struct StagedInstall {
    pub staged: Staged,
    /// The `https` address it was downloaded from; None for a file.
    pub source: Option<String>,
    /// The folder of the file it came from; None for a download.
    pub folder: Option<String>,
    /// A plugin of the same id is installed.
    pub replaces: bool,
    /// That plugin is on (its views and helper are stopped before the commit).
    pub was_on: bool,
}

impl StagedInstall {
    pub fn id(&self) -> &str {
        self.staged.id()
    }
}

/// What an install did, for Settings and the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub version: String,
    /// It replaced a copy of the same id (an update).
    pub replaced: bool,
    /// It was on and the new version must be approved again (more permissions, another maker or source).
    pub needs_approval: bool,
    /// Why the choices made for another maker's copy are still in the switch file, when they could not be cleared.
    pub choices_kept: Option<String>,
    /// What the scan after it changed.
    pub change: Change,
}

impl Installed {
    /// The sentence Settings shows.
    pub fn sentence(&self) -> String {
        let done = match (self.replaced, self.needs_approval) {
            (true, true) => format!(
                "{} was updated to {}. It asks for more than you allowed, so it is off until you turn it on again.",
                self.name, self.version
            ),
            (true, false) => format!("{} was updated to {}.", self.name, self.version),
            (false, _) => format!(
                "{} {} is installed. It is off: read what it asks for, then turn it on.",
                self.name, self.version
            ),
        };
        match &self.choices_kept {
            Some(why) => format!(
                "{done} The permission choices made for the copy before it could not be cleared: {why}."
            ),
            None => done,
        }
    }
}

impl Hub {
    /// Where removed and replaced plugin folders go (the app keeps the Recycle Bin; a test deletes them).
    pub fn set_recycle(&self, r: Recycle) {
        *self.recycle.lock().unwrap_or_else(|e| e.into_inner()) = r;
    }

    /// The browser profile folders of a plugin, for a removal to delete (the app's; the WebView2 folders).
    pub fn set_profile_dirs(&self, p: ProfileDirs) {
        *self.profiles.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
    }

    /// Where the helpers' logs are.
    pub fn logs_dir(&self) -> PathBuf {
        logs_dir(&self.cfg)
    }

    /// Unpacks and checks `zip` in the staging folder (a worker). Nothing is installed yet. Refused, with one sentence:
    /// a zip against the rules, a manifest that is not valid, and an older version of an installed plugin.
    pub fn stage_install(&self, zip: &Path, source: Option<&str>) -> Result<StagedInstall, String> {
        let _disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let staged = install::stage(zip, &self.cfg.dir)?;
        let new = &staged.found.manifest;
        let (replaces, was_on, old_version) = {
            let g = self.lock();
            let old = g.found.iter().find(|f| f.manifest.id == new.id);
            (
                old.is_some() || self.cfg.dir.join(&new.id).exists(),
                g.on.contains(&new.id),
                old.map(|f| f.manifest.version.clone()),
            )
        };
        if let Some(old) = old_version
            && crate::manifest::compare_versions(&new.version, &old) == Ordering::Less
        {
            return Err(format!(
                "This is version {} of {}, older than the installed {old}. Remove it first to install an older one.",
                new.version, new.name
            ));
        }
        Ok(StagedInstall {
            staged,
            source: source.map(str::to_string),
            folder: source
                .is_none()
                .then(|| zip.parent().and_then(Path::to_str).map(str::to_string))
                .flatten()
                .filter(|f| !f.is_empty()),
            replaces,
            was_on,
        })
    }

    /// Keeps the plugin's views and helper from starting until the install that replaces it is done.
    pub fn pause(&self, id: &str) {
        self.lock().paused.insert(id.to_string());
    }

    /// The install that paused the plugin did not go ahead.
    pub fn unpause(&self, id: &str) {
        self.lock().paused.remove(id);
    }

    pub fn is_paused(&self, id: &str) -> bool {
        self.lock().paused.contains(id)
    }

    /// Puts the staged plugin in place (a worker; the window stopped what it replaces), records where it came from and
    /// its hash, and scans. A change of maker or source wipes its storage and browser profile, and the person's choices
    /// of its permissions.
    pub fn commit_install(&self, s: StagedInstall) -> Result<Installed, String> {
        let _disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        let id = s.id().to_string();
        let (name, version) = (
            s.staged.found.manifest.name.clone(),
            s.staged.found.manifest.version.clone(),
        );
        let maker =
            |author: &Option<String>, homepage: &Option<String>, source: &Option<String>| {
                (author.clone(), homepage.clone(), source.clone())
            };
        let new_maker = maker(
            &s.staged.found.manifest.author,
            &s.staged.found.manifest.homepage,
            &s.source,
        );
        let (old_maker, approved_maker) = {
            let g = self.lock();
            let old = g.found.iter().find(|f| f.manifest.id == id).map(|f| {
                maker(
                    &f.manifest.author,
                    &f.manifest.homepage,
                    &g.installed.get(&id).and_then(|i| i.source.clone()),
                )
            });
            let approved = g
                .identity
                .get(&id)
                .map(|who| maker(&who.author, &who.homepage, &who.source));
            (old, approved)
        };
        // With no old copy to ask (its folder was deleted by hand) the maker is the one the approval names. The choices
        // stay only for the maker they were made for; with no approval either, nobody can say, so they go. The storage
        // and the browser profile go only when the maker is known to be another.
        let known_maker = old_maker.or(approved_maker);
        let keep_choices = known_maker.as_ref().is_some_and(|old| *old == new_maker);
        let another_maker = known_maker.is_some_and(|old| old != new_maker);
        let hash = s.staged.hash.clone();
        let recycle = Arc::clone(&self.recycle.lock().unwrap_or_else(|e| e.into_inner()));
        let committed = install::commit(s.staged, &self.cfg.dir, &*recycle);
        let committed = match committed {
            Ok(c) => c,
            Err(why) => {
                self.lock().paused.remove(&id);
                return Err(why);
            }
        };
        let record = Identity {
            source: s.source.clone(),
            folder: s.folder.clone(),
            hash: Some(hash.clone()),
            ..Identity::default()
        };
        if let Err(why) = self.with_store(|st| {
            st.set_installed(&id, s.source.as_deref(), s.folder.as_deref(), Some(&hash))
        }) {
            log::warn!("where plugin {id} came from was not saved: {why}");
        }
        // Cleared on disk already here, so a run that ends before the scan leaves no old "Always allow" behind. The
        // clear after the scan is the one that counts.
        if !keep_choices && let Err(why) = self.with_store(|st| st.clear_choices(&id)) {
            log::warn!("the choices of the old plugin {id} are not cleared on disk yet: {why}");
        }
        {
            let mut g = self.lock();
            g.installed.insert(id.clone(), record);
            // What was started for the old copy is never applied to the new one.
            *g.generations.entry(id.clone()).or_insert(0) += 1;
            // Until the scan has read the new manifest the hub still holds the old one with its grant: no view or
            // helper starts over the new files, and what the person held back stays held back.
            g.paused.insert(id.clone());
        }
        if another_maker {
            log::info!(
                "plugin {id}: another maker or source; its storage and browser profile are wiped"
            );
            self.wipe_data(&id);
        }
        let change = self.scan_locked();
        // From here a choice is one for the new maker. Memory and file go under the store's lock, so a persist runs
        // before both and is cleared, or after both and writes none of the old ones.
        let choices_kept = if keep_choices {
            None
        } else {
            self.with_store(|st| {
                self.lock().choices.remove(&id);
                st.clear_choices(&id)
            })
            .err()
        };
        if let Some(why) = &choices_kept {
            log::warn!("the choices made for the old plugin {id} were not cleared on disk: {why}");
        }
        self.lock().paused.remove(&id);
        let needs_approval = self.lock().needs.contains(&id);
        log::info!(
            "plugin {id}: {} {version}",
            if committed.replaced {
                "updated to"
            } else {
                "installed"
            }
        );
        Ok(Installed {
            id,
            name,
            version,
            replaced: committed.replaced,
            needs_approval,
            choices_kept,
            change,
        })
    }

    /// Removes the plugin (a worker; the window turned it off and stopped it first): its folder to the Recycle Bin, and
    /// its approval, install record, storage, helper log and browser profile forgotten. Then scans.
    pub fn remove_plugin(&self, id: &str) -> Result<Change, String> {
        let _disk = self.disk.lock().unwrap_or_else(|e| e.into_inner());
        if !crate::manifest::valid_id(id) {
            return Err(format!("\"{id}\" is not a plugin id"));
        }
        let recycle = Arc::clone(&self.recycle.lock().unwrap_or_else(|e| e.into_inner()));
        install::remove(&self.cfg.dir, id, &*recycle)
            .map_err(|why| format!("The folder of {id} was not removed: {why}."))?;
        if let Err(why) = self.with_store(|st| st.forget(id)) {
            log::warn!("the approval of plugin {id} was not forgotten on disk: {why}");
        }
        {
            let mut g = self.lock();
            g.on.remove(id);
            g.approved.remove(id);
            g.identity.remove(id);
            g.installed.remove(id);
            g.needs.remove(id);
            g.stopped.remove(id);
            g.helper_stopped.remove(id);
            g.paused.remove(id);
            g.choices.remove(id);
            *g.generations.entry(id.to_string()).or_insert(0) += 1;
        }
        self.wipe_data(id);
        let _ = install::delete_path(&crate::helper::log_file(&self.logs_dir(), id));
        let mut old = crate::helper::log_file(&self.logs_dir(), id).into_os_string();
        old.push(".1");
        let _ = install::delete_path(Path::new(&old));
        log::info!("plugin {id}: removed");
        Ok(self.scan_locked())
    }

    /// Deletes what the plugin kept: its storage and its browser profile folders.
    fn wipe_data(&self, id: &str) {
        if let Err(why) = self.storage.wipe(id) {
            log::warn!("plugin {id}: {why}");
        }
        let dirs = self
            .profiles
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .map(|p| p(id))
            .unwrap_or_default();
        for d in dirs {
            if let Err(why) = install::delete_path(&d) {
                log::warn!("plugin {id}: its browser profile was not deleted: {why}");
            }
        }
    }

    /// Runs `f` on the switch file's store (loaded if no scan has yet).
    fn with_store(
        &self,
        f: impl FnOnce(&mut EnabledStore) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let st = store.get_or_insert_with(|| EnabledStore::load(self.cfg.state_file.clone())); // sync-ok: runs on a worker
        f(st)
    }

    // ---- the helper -------------------------------------------------------------------------------------------------

    /// What starting the plugin's helper takes, for a protocol 2 plugin that is on, holds `process` in its live grant
    /// and declares a helper, and is neither paused nor stopped. It carries the plugin's own token: a secret, for the
    /// helper's environment only.
    pub fn helper_of(&self, id: &str) -> Option<crate::helper::Spec> {
        let g = self.lock();
        if g.paused.contains(id) || g.helper_stopped.contains_key(id) {
            return None;
        }
        let token = g.tokens.token_of(id)?;
        let Some(Grant::Mod { permissions, .. }) = g.tokens.grant(token) else {
            return None;
        };
        if !permissions.contains(&Permission::Process) {
            return None;
        }
        let f = g
            .found
            .iter()
            .find(|f| f.manifest.id == id && f.manifest.is_plugin())?;
        let h = f.manifest.helper_here()?;
        Some(crate::helper::Spec {
            id: id.to_string(),
            folder: f.folder.clone(),
            command: h.command.clone(),
            args: h.args.clone(),
            token: token.to_string(),
        })
    }

    /// The plugins whose helper should run now ([`Hub::helper_of`] has one), by id.
    pub fn with_helper(&self) -> Vec<String> {
        let ids: Vec<String> = {
            let g = self.lock();
            g.found
                .iter()
                .filter(|f| f.manifest.is_plugin() && f.manifest.helper_here().is_some())
                .map(|f| f.manifest.id.clone())
                .collect()
        };
        ids.into_iter()
            .filter(|id| self.helper_of(id).is_some())
            .collect()
    }

    /// The window stopped the plugin's helper (`Some(why)`: it ended too often, or did not start), or let it run again.
    pub fn set_helper_stopped(&self, id: &str, why: Option<&str>) {
        let mut g = self.lock();
        match why {
            Some(w) => g.helper_stopped.insert(id.to_string(), w.to_string()),
            None => g.helper_stopped.remove(id),
        };
    }

    pub fn helper_stopped(&self, id: &str) -> Option<String> {
        self.lock().helper_stopped.get(id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::Shown;
    use std::io::{Cursor, Write};

    fn plugin_json(version: &str, perms: &str, author: &str) -> String {
        format!(
            r#"{{"id":"demo","name":"Demo","version":"{version}","protocol":2,"description":"d","author":"{author}","permissions":{perms},"background":"bg.html"}}"#
        )
    }

    fn zip_file(dir: &Path, name: &str, manifest: &str) -> PathBuf {
        let mut cur = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut cur);
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("plugin.json", o).unwrap();
            w.write_all(manifest.as_bytes()).unwrap();
            w.start_file("bg.html", o).unwrap();
            w.write_all(b"<p>bg</p>").unwrap();
            w.finish().unwrap();
        }
        let p = dir.join(name);
        std::fs::write(&p, cur.into_inner()).unwrap(); // sync-ok: test code only
        p
    }

    struct World {
        dir: tempfile::TempDir,
        hub: Arc<Hub>,
    }

    fn world() -> World {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(Config {
            dir: dir.path().join("plugins"),
            old_mods_dir: None,
            state_file: dir.path().join("mods.json"),
        });
        hub.set_recycle(Arc::new(|p: &Path| install::delete_path(p)));
        let profile = dir.path().join("profiles");
        hub.set_profile_dirs(Arc::new(move |id: &str| vec![profile.join(id)]));
        hub.scan();
        World {
            dir,
            hub: Arc::new(hub),
        }
    }

    fn install(
        w: &World,
        name: &str,
        manifest: &str,
        source: Option<&str>,
    ) -> Result<Installed, String> {
        let z = zip_file(w.dir.path(), name, manifest);
        let staged = w.hub.stage_install(&z, source)?;
        w.hub.commit_install(staged)
    }

    fn turn_on(w: &World) {
        let f = w.hub.found("demo").unwrap();
        let shown = Shown {
            permissions: f
                .manifest
                .permissions
                .iter()
                .map(|p| crate::hub::permission_words(*p).to_string())
                .collect(),
            author: f.manifest.author.clone().unwrap_or_default(),
            homepage: String::new(),
        };
        w.hub.set_enabled_shown("demo", true, Some(&shown)).unwrap();
        w.hub.persist("demo").unwrap();
    }

    fn state(w: &World) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(w.dir.path().join("mods.json")).unwrap())
            .unwrap() // sync-ok: test code only
    }

    #[test]
    fn an_install_lands_off_with_its_source_and_hash_recorded() {
        let w = world();
        let done = install(
            &w,
            "a.zip",
            &plugin_json("1.0.0", r#"["decorate"]"#, "me"),
            Some("https://example.com/demo.zip"),
        )
        .expect("installed");
        assert!(!done.replaced && !done.needs_approval);
        assert!(
            done.sentence().contains("is installed. It is off"),
            "{}",
            done.sentence()
        );
        assert!(w.hub.found("demo").is_some());
        assert!(
            !w.hub.is_enabled("demo"),
            "an install never turns a plugin on"
        );
        let s = state(&w);
        assert_eq!(s["mods"]["demo"]["on"], false);
        assert_eq!(
            s["mods"]["demo"]["installed"]["source"],
            "https://example.com/demo.zip"
        );
        assert!(crate::hash::is_hash(
            s["mods"]["demo"]["installed"]["hash"].as_str().unwrap()
        ));
        assert_eq!(
            w.hub.snapshot().mods[0].source.as_deref(),
            Some("https://example.com/demo.zip")
        );
        // Turning it on keeps the source with the approval.
        turn_on(&w);
        assert_eq!(
            state(&w)["mods"]["demo"]["source"],
            "https://example.com/demo.zip"
        );
    }

    #[test]
    fn an_update_that_asks_for_more_is_turned_off_and_needs_approval() {
        let w = world();
        install(
            &w,
            "a.zip",
            &plugin_json("1.0.0", r#"["decorate"]"#, "me"),
            None,
        )
        .unwrap();
        turn_on(&w);
        let before = w.hub.generation("demo");
        // The same permissions: it stays on, as a newer document.
        let same = install(
            &w,
            "b.zip",
            &plugin_json("1.1.0", r#"["decorate"]"#, "me"),
            None,
        )
        .unwrap();
        assert!(same.replaced && !same.needs_approval, "{same:?}");
        assert!(w.hub.is_enabled("demo"));
        assert!(
            w.hub.generation("demo") > before,
            "the generation moves on with an update"
        );
        // More: off until approved again.
        let more = install(
            &w,
            "c.zip",
            &plugin_json("1.2.0", r#"["decorate","tabs"]"#, "me"),
            None,
        )
        .unwrap();
        assert!(more.replaced && more.needs_approval, "{more:?}");
        assert!(more.sentence().contains("off until you turn it on again"));
        assert!(!w.hub.is_enabled("demo"));
        assert!(w.hub.snapshot().mods[0].needs_approval);
        assert!(more.change.revoked.contains(&"demo".to_string()));
        assert_eq!(w.hub.found("demo").unwrap().manifest.version, "1.2.0");
    }

    #[test]
    fn an_older_version_is_refused_and_nothing_changes() {
        let w = world();
        install(&w, "a.zip", &plugin_json("2.0.0", "[]", "me"), None).unwrap();
        let e = install(&w, "b.zip", &plugin_json("1.9.0", "[]", "me"), None).unwrap_err();
        assert!(e.contains("older than the installed 2.0.0"), "{e}");
        assert_eq!(w.hub.found("demo").unwrap().manifest.version, "2.0.0");
        let staging = w.dir.path().join("plugins").join(install::STAGING);
        assert_eq!(
            std::fs::read_dir(staging).unwrap().count(),
            0,
            "the refused stage is gone"
        ); // sync-ok: test code only
    }

    #[test]
    fn another_maker_or_source_turns_it_off_and_wipes_its_storage_and_profile() {
        let w = world();
        install(
            &w,
            "a.zip",
            &plugin_json("1.0.0", "[]", "me"),
            Some("https://a.example/x.zip"),
        )
        .unwrap();
        turn_on(&w);
        w.hub
            .storage()
            .set("demo", Some("k"), serde_json::json!(1))
            .unwrap();
        let file = w.hub.storage().file_of("demo");
        let t = std::time::Instant::now();
        while !file.exists() {
            assert!(t.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let profile = w.dir.path().join("profiles").join("demo");
        std::fs::create_dir_all(&profile).unwrap(); // sync-ok: test code only
        let moved = install(
            &w,
            "b.zip",
            &plugin_json("1.0.1", "[]", "me"),
            Some("https://b.example/x.zip"),
        )
        .unwrap();
        assert!(moved.needs_approval, "another source is a new approval");
        assert!(!w.hub.is_enabled("demo"));
        assert!(!file.exists(), "its storage is wiped");
        assert!(!profile.exists(), "its browser profile is wiped");
        assert_eq!(
            w.hub.storage().get("demo", Some("k")).unwrap(),
            serde_json::Value::Null
        );
    }

    /// The demo plugin with a permission to hold back and `fill`, from `source`, on, with choices made for both.
    fn installed_with_choices(source: &str) -> World {
        let w = world();
        install(
            &w,
            "a.zip",
            &plugin_json("1.0.0", r#"["decorate","tabs","fill"]"#, "me"),
            Some(source),
        )
        .unwrap();
        turn_on(&w);
        w.hub.set_choice("demo", "fill", "always").unwrap();
        w.hub.set_choice("demo", "tabs", "off").unwrap();
        w.hub.persist("demo").unwrap();
        assert!(w.hub.fills_without_asking("demo"));
        assert_eq!(state(&w)["mods"]["demo"]["fill"], "always");
        w
    }

    /// The next version of that plugin, asking for the same.
    fn install_next(w: &World, source: &str) -> Installed {
        install(
            w,
            "b.zip",
            &plugin_json("1.0.1", r#"["decorate","tabs","fill"]"#, "me"),
            Some(source),
        )
        .unwrap()
    }

    fn assert_no_choices(w: &World) {
        assert!(!w.hub.fills_without_asking("demo"));
        assert!(w.hub.choices_of("demo").is_default());
        let saved = state(w)["mods"]["demo"].clone();
        assert!(saved.get("fill").is_none(), "{saved}");
        assert!(saved.get("withheld").is_none(), "{saved}");
        let again = Hub::new(w.hub.config().clone());
        again.scan();
        assert!(again.choices_of("demo").is_default(), "after a restart");
    }

    #[test]
    fn another_maker_gets_none_of_the_choices_made_for_the_old_one() {
        let w = installed_with_choices("https://a.example/x.zip");
        // The same maker's update keeps them.
        let same = install_next(&w, "https://a.example/x.zip");
        assert!(!same.needs_approval);
        assert!(w.hub.fills_without_asking("demo"));
        let moved = install_next(&w, "https://b.example/x.zip");
        assert!(moved.needs_approval && moved.choices_kept.is_none());
        assert_no_choices(&w);
        assert!(!w.hub.is_paused("demo"));
        // Nor does approving the new maker bring them back.
        turn_on(&w);
        assert_no_choices(&w);
    }

    /// The wipe asks for the profile folders after the new files are in place and before the scan reads them: the
    /// moment in which the hub still holds the old maker's manifest.
    #[test]
    fn a_choice_saved_on_the_old_card_while_another_maker_is_installed_does_not_reach_it() {
        let w = installed_with_choices("https://a.example/x.zip");
        let hub = Arc::downgrade(&w.hub);
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::clone(&ran);
        w.hub.set_profile_dirs(Arc::new(move |id: &str| {
            let hub = hub.upgrade().unwrap();
            assert!(hub.is_paused(id), "nothing of it starts before the scan");
            hub.set_choice(id, "fill", "always").unwrap();
            let grant = hub.grant_of_mod(id).expect("the old copy's grant");
            assert!(
                !grant.permission_names().contains(&"tabs"),
                "what was held back stays held back"
            );
            hub.persist(id).unwrap();
            seen.store(true, std::sync::atomic::Ordering::SeqCst);
            Vec::new()
        }));
        // Another author at the same address: the old copy is still on in that moment.
        let moved = install(
            &w,
            "b.zip",
            &plugin_json("1.0.1", r#"["decorate","tabs","fill"]"#, "other"),
            Some("https://a.example/x.zip"),
        )
        .unwrap();
        assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
        assert!(moved.needs_approval && moved.choices_kept.is_none());
        assert!(!w.hub.is_paused("demo"));
        assert_no_choices(&w);
        turn_on(&w);
        assert_no_choices(&w);
    }

    #[test]
    fn a_plugin_whose_folder_was_deleted_by_hand_leaves_no_choices_for_another_maker() {
        let folder = |w: &World| w.dir.path().join("plugins").join("demo");
        // Off, so no approval says who made it.
        let w = installed_with_choices("https://a.example/x.zip");
        w.hub.set_enabled("demo", false).unwrap();
        w.hub.persist("demo").unwrap();
        std::fs::remove_dir_all(folder(&w)).unwrap(); // sync-ok: test code only
        w.hub.scan();
        assert!(!install_next(&w, "https://b.example/x.zip").replaced);
        assert_no_choices(&w);
        // Still on, and put back by the same maker: it stays on, so what was held back stays held back.
        let w = installed_with_choices("https://a.example/x.zip");
        std::fs::remove_dir_all(folder(&w)).unwrap(); // sync-ok: test code only
        w.hub.scan();
        install_next(&w, "https://a.example/x.zip");
        assert!(w.hub.is_enabled("demo"));
        assert_eq!(w.hub.choices_of("demo").withheld, [Permission::Tabs]);
    }

    #[test]
    fn a_plugin_whose_folder_was_deleted_by_hand_leaves_no_storage_for_another_maker() {
        for (source, kept) in [
            ("https://b.example/x.zip", false),
            ("https://a.example/x.zip", true),
        ] {
            let w = world();
            let json = plugin_json("1.0.0", "[]", "me");
            install(&w, "a.zip", &json, Some("https://a.example/x.zip")).unwrap();
            turn_on(&w);
            let store = w.hub.storage();
            store.set("demo", Some("k"), serde_json::json!(1)).unwrap();
            store.flush_all();
            assert!(store.file_of("demo").exists());
            std::fs::remove_dir_all(w.dir.path().join("plugins").join("demo")).unwrap(); // sync-ok: test code only
            w.hub.scan();
            install(&w, "b.zip", &json, Some(source)).unwrap();
            let want = if kept {
                serde_json::json!({"k": 1})
            } else {
                serde_json::json!({})
            };
            assert_eq!(store.get("demo", None).unwrap(), want, "{source}");
            assert_eq!(store.file_of("demo").exists(), kept, "{source}");
        }
    }

    #[test]
    fn choices_that_could_not_be_cleared_on_disk_are_told() {
        let w = installed_with_choices("https://a.example/x.zip");
        // A folder with a file in it where the switch file was: no save can land.
        let file = w.dir.path().join("mods.json");
        std::fs::remove_file(&file).unwrap(); // sync-ok: test code only
        std::fs::create_dir(&file).unwrap(); // sync-ok: test code only
        std::fs::write(file.join("x"), "x").unwrap(); // sync-ok: test code only
        let done = install_next(&w, "https://b.example/x.zip");
        assert!(done.choices_kept.is_some());
        assert!(
            done.sentence().contains("could not be cleared"),
            "{}",
            done.sentence()
        );
        assert!(!w.hub.fills_without_asking("demo"), "gone for this run");
    }

    /// A zip holding a protocol 1 `mod.json` (a panel) with `manifest` as its text.
    fn mod_zip(dir: &Path, name: &str, manifest: &str) -> PathBuf {
        let mut cur = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut cur);
            let o = zip::write::SimpleFileOptions::default();
            w.start_file("mod.json", o).unwrap();
            w.write_all(manifest.as_bytes()).unwrap();
            w.start_file("index.html", o).unwrap();
            w.write_all(b"<p>panel</p>").unwrap();
            w.finish().unwrap();
        }
        let p = dir.join(name);
        std::fs::write(&p, cur.into_inner()).unwrap(); // sync-ok: test code only
        p
    }

    #[test]
    fn a_protocol_1_mod_json_in_place_of_an_approved_plugin_is_a_new_approval() {
        let two = r#"{"id":"demo","name":"Demo","version":"1.0.0","protocol":2,"description":"d","author":"me","permissions":["decorate","panel"],"background":"bg.html","panel":{"entry":"bg.html","title":"P"}}"#;
        let one = r#"{"id":"demo","name":"Demo","version":"2.0.0","protocol":1,"description":"d","permissions":["panel"],"panel":{"entry":"index.html","title":"P"}}"#;
        for source in [
            Some("https://b.example/x.zip"),
            Some("https://a.example/x.zip"),
            None,
        ] {
            let w = world();
            install(&w, "a.zip", two, Some("https://a.example/x.zip")).unwrap();
            turn_on(&w);
            assert!(w.hub.is_enabled("demo"));
            let z = mod_zip(w.dir.path(), "b.zip", one);
            let staged = w.hub.stage_install(&z, source).unwrap();
            let done = w.hub.commit_install(staged).unwrap();
            assert!(!w.hub.found("demo").unwrap().manifest.is_plugin());
            assert!(
                done.needs_approval,
                "{source:?}: another protocol is a new approval"
            );
            assert!(!w.hub.is_enabled("demo"), "{source:?}");
        }
    }

    #[test]
    fn a_protocol_1_mod_from_another_address_is_a_new_approval_and_from_the_same_one_stays_on() {
        let one = |v: &str| {
            format!(
                r#"{{"id":"demo","name":"Demo","version":"{v}","protocol":1,"description":"d","permissions":["panel"],"panel":{{"entry":"index.html","title":"P"}}}}"#
            )
        };
        let w = world();
        let z = mod_zip(w.dir.path(), "a.zip", &one("1.0.0"));
        let staged = w
            .hub
            .stage_install(&z, Some("https://a.example/x.zip"))
            .unwrap();
        w.hub.commit_install(staged).unwrap();
        w.hub.set_enabled("demo", true).unwrap();
        w.hub.persist("demo").unwrap();
        let z = mod_zip(w.dir.path(), "b.zip", &one("1.0.1"));
        let staged = w
            .hub
            .stage_install(&z, Some("https://a.example/x.zip"))
            .unwrap();
        assert!(!w.hub.commit_install(staged).unwrap().needs_approval);
        assert!(w.hub.is_enabled("demo"), "the same address keeps it on");
        let z = mod_zip(w.dir.path(), "c.zip", &one("1.0.2"));
        let staged = w
            .hub
            .stage_install(&z, Some("https://b.example/x.zip"))
            .unwrap();
        assert!(w.hub.commit_install(staged).unwrap().needs_approval);
        assert!(!w.hub.is_enabled("demo"), "another address turns it off");
    }

    #[test]
    fn remove_forgets_the_approval_the_record_and_the_storage() {
        let w = world();
        install(
            &w,
            "a.zip",
            &plugin_json("1.0.0", r#"["decorate"]"#, "me"),
            Some("https://a.example/x.zip"),
        )
        .unwrap();
        turn_on(&w);
        w.hub
            .storage()
            .set("demo", Some("k"), serde_json::json!(1))
            .unwrap();
        let logs = w.hub.logs_dir();
        std::fs::create_dir_all(&logs).unwrap(); // sync-ok: test code only
        std::fs::write(crate::helper::log_file(&logs, "demo"), b"x").unwrap(); // sync-ok: test code only
        w.hub.set_enabled("demo", false).unwrap();
        w.hub.remove_plugin("demo").unwrap();
        assert!(w.hub.found("demo").is_none());
        assert!(!w.dir.path().join("plugins").join("demo").exists());
        assert!(
            state(&w)["mods"].get("demo").is_none(),
            "the approval and the record are gone"
        );
        assert!(!w.hub.storage().file_of("demo").exists());
        assert!(!crate::helper::log_file(&logs, "demo").exists());
        assert!(w.hub.snapshot().mods.is_empty());
        // Installed again, it is a new plugin: off, and nothing approved.
        install(
            &w,
            "b.zip",
            &plugin_json("1.0.0", r#"["decorate"]"#, "me"),
            None,
        )
        .unwrap();
        assert!(!w.hub.is_enabled("demo"));
        assert!(!w.hub.snapshot().mods[0].needs_approval);
    }

    #[test]
    fn only_a_plugin_that_is_on_and_holds_process_has_a_helper() {
        let w = world();
        let with_helper = r#"{"id":"demo","name":"Demo","version":"1.0.0","protocol":2,"description":"d","permissions":["process"],"helper":{"command":"bg.html.exe"},"helpers":{"macos":{"command":"bin/run"}},"background":"bg.html"}"#;
        // The helper must be a real file: write it beside the manifest by hand after the install fails on it.
        let z = zip_file(w.dir.path(), "a.zip", with_helper);
        assert!(
            w.hub
                .stage_install(&z, None)
                .unwrap_err()
                .contains("helper.command")
        );
        let folder = w.dir.path().join("plugins").join("demo");
        std::fs::create_dir_all(&folder).unwrap(); // sync-ok: test code only
        std::fs::write(folder.join("plugin.json"), with_helper).unwrap(); // sync-ok: test code only
        std::fs::write(folder.join("bg.html"), "x").unwrap(); // sync-ok: test code only
        std::fs::write(folder.join("bg.html.exe"), "x").unwrap(); // sync-ok: test code only
        std::fs::create_dir_all(folder.join("bin")).unwrap(); // sync-ok: test code only
        std::fs::write(folder.join("bin").join("run"), "x").unwrap(); // sync-ok: test code only
        w.hub.scan();
        assert!(w.hub.helper_of("demo").is_none(), "off: no helper");
        turn_on(&w);
        let spec = w.hub.helper_of("demo").expect("on with process: a helper");
        // Each system starts the program named for it (rule 1057).
        let want = if cfg!(target_os = "macos") {
            "bin/run"
        } else {
            "bg.html.exe"
        };
        assert_eq!(spec.command, want);
        assert_eq!(
            w.hub
                .grant_of_token(&spec.token)
                .map(|g| g.permission_names()),
            Some(vec!["process"])
        );
        assert_eq!(w.hub.with_helper(), vec!["demo".to_string()]);
        w.hub.set_helper_stopped("demo", Some("stopped"));
        assert!(w.hub.helper_of("demo").is_none());
        assert_eq!(w.hub.snapshot().mods[0].stopped.as_deref(), Some("stopped"));
        w.hub.set_helper_stopped("demo", None);
        w.hub.pause("demo");
        assert!(
            w.hub.helper_of("demo").is_none(),
            "paused for an update: no helper"
        );
    }

    /// A manifest written for Windows only (`helper`, an `.exe`) loads on every system; on a Mac it has no helper to
    /// start, and tools only its helper could answer are left out with a sentence that says why (rule 1057).
    #[test]
    fn a_windows_only_helper_runs_only_on_windows_and_a_mac_only_one_only_on_a_mac() {
        let w = world();
        let folder = w.dir.path().join("plugins").join("demo");
        std::fs::create_dir_all(folder.join("bin")).unwrap(); // sync-ok: test code only
        let windows_only = r#"{"id":"demo","name":"Demo","version":"1.0.0","protocol":2,"description":"d","permissions":["process","tools"],"helper":{"command":"bin/h.exe"},"tools":[{"name":"ping","description":"Answers.","input_schema":{"type":"object"}}]}"#;
        std::fs::write(folder.join("plugin.json"), windows_only).unwrap(); // sync-ok: test code only
        std::fs::write(folder.join("bin").join("h.exe"), "MZ").unwrap(); // sync-ok: test code only
        w.hub.scan();
        assert!(w.hub.found("demo").is_some(), "it loads everywhere");
        assert!(w.hub.snapshot().errors.is_empty());
        turn_on(&w);
        let here = w.hub.helper_of("demo");
        let notes = w.hub.snapshot().notes;
        if cfg!(target_os = "macos") {
            assert!(here.is_none(), "a Mac starts no .exe");
            assert!(!w.hub.answers_with_helper("demo"));
            assert!(
                notes
                    .iter()
                    .any(|n| n.contains("demo") && n.contains("another system")),
                "{notes:?}"
            );
        } else {
            assert_eq!(here.expect("Windows starts it").command, "bin/h.exe");
            assert!(w.hub.answers_with_helper("demo"));
        }
        // The other way round: a Mac program only.
        let mac_only = r#"{"id":"demo","name":"Demo","version":"1.0.1","protocol":2,"description":"d","permissions":["process"],"helpers":{"macos":{"command":"bin/h"}}}"#;
        std::fs::write(folder.join("plugin.json"), mac_only).unwrap(); // sync-ok: test code only
        std::fs::write(folder.join("bin").join("h"), "#!/bin/sh\n").unwrap(); // sync-ok: test code only
        w.hub.scan();
        turn_on(&w);
        assert_eq!(
            w.hub.helper_of("demo").map(|s| s.command),
            cfg!(target_os = "macos").then(|| "bin/h".to_string())
        );
    }
}
