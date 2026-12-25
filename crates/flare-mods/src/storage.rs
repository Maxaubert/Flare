//! A plugin's own store (plugins phase 5, design 7 and 13): one JSON object per plugin, at most [`MAX_BYTES`] as
//! written, kept in `<profile>\plugins-storage\<id>.json`.
//!
//! - `storage.get {key?}` gives one value (null when the key is not there) or the whole object; `storage.set {key,
//!   value}` sets one key (a null value removes it), `storage.set {value}` replaces the whole object. A set that would
//!   make the store larger than [`MAX_BYTES`] is refused with `too_large` and changes nothing.
//! - The object is read from the disk once, on the caller's thread (the control channel's worker, never the UI
//!   thread), and kept in memory; each plugin has its own lock, so a slow disk for one never holds another.
//! - A set is answered at once and written on a worker of its own: the first write right away, later ones at most
//!   every [`WRITE_EVERY`] (2 a second, design 13), each the newest state (sets in between are coalesced). A write
//!   goes to a `.tmp` file that is renamed over the old one, so the file is always a whole object (rule 36). A quit
//!   or a session end writes what still waits at once ([`Storage::flush_all`], rule 1328). A write that failed still
//!   waits: the next set and that flush write it again.
//! - A file that is not a JSON object (damaged, or edited by hand) reads as empty and is replaced by the next write.
//!   One the disk would not give (a lock, a device error) is neither: the call is refused and the next one reads again,
//!   so a set never replaces saved data nobody has read.
//!
//! The size is kept as the compact JSON the file holds, entry by entry, so a set never serialises the whole store.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use flare_ctl::{CtlError, code};
use flare_settings::atomic::write_atomic;
use serde_json::{Map, Value};

/// The most a plugin's store may be, as the compact JSON written to its file (design 7).
pub const MAX_BYTES: usize = 1024 * 1024;
/// The longest key, in characters.
pub const KEY_MAX: usize = 128;
/// Writes of one plugin's store are at least this far apart; sets in between are coalesced into the next.
pub const WRITE_EVERY: Duration = Duration::from_millis(500);
/// A file bigger than this is not read (it was not written by Flare); the store starts empty.
const READ_MAX: u64 = 2 * MAX_BYTES as u64;

/// Every plugin's store. Shared by the dispatcher's workers; holds no secret.
pub struct Storage {
    dir: PathBuf,
    slots: Mutex<HashMap<String, Arc<Store>>>,
    write_every: Duration,
}

/// One plugin's store: its state, and the lock its file writes take.
#[derive(Default)]
struct Store {
    state: Mutex<Slot>,
    /// Held from taking the state to the end of its write, by the writer and by [`Storage::flush_all`], so the writes
    /// land in the order they took the state and never share the `.tmp` file (rule 1328). [`Storage::wipe`] holds it
    /// too. Taken before `state`, never while `state` is held.
    io: Mutex<()>,
}

#[derive(Default)]
struct Slot {
    /// The object, once read from the disk.
    map: Option<Map<String, Value>>,
    /// The compact JSON size of each entry (`"key":value`), and of the whole object.
    sizes: HashMap<String, usize>,
    bytes: usize,
    /// A change is not on the disk yet.
    dirty: bool,
    /// A writer thread owns the writes of this store.
    writing: bool,
    last_write: Option<Instant>,
    /// What the last write said when it failed.
    error: Option<String>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn bad(m: impl Into<String>) -> CtlError {
    CtlError::new(code::BAD_PARAMS, m)
}

/// The compact JSON size of `"key":value`.
fn entry_size(key: &str, value: &Value) -> usize {
    let k = serde_json::to_string(key).map_or(key.len() + 2, |s| s.len());
    let v = serde_json::to_string(value).map_or(0, |s| s.len());
    k + 1 + v
}

/// The compact JSON size of an object whose entries are `sizes`: the braces and a comma between two entries.
fn object_size(entries: usize, sum: usize) -> usize {
    2 + sum + entries.saturating_sub(1)
}

/// A key: 1 to [`KEY_MAX`] characters, no control character.
fn check_key(key: &str) -> Result<(), CtlError> {
    let n = key.chars().count();
    if n == 0 || n > KEY_MAX || key.chars().any(char::is_control) {
        return Err(bad(format!(
            "key is 1 to {KEY_MAX} characters with no control character"
        )));
    }
    Ok(())
}

fn too_large(bytes: usize) -> CtlError {
    CtlError::new(
        code::TOO_LARGE,
        format!(
            "a plugin's storage holds at most {} KB; this would make it {} KB",
            MAX_BYTES / 1024,
            bytes.div_ceil(1024)
        ),
    )
}

impl Slot {
    /// Reads the store from `file` the first time it is needed (on the caller's thread, a worker). Refused, with
    /// nothing loaded, when the file is there and the disk does not give it.
    fn load(&mut self, file: &Path) -> Result<(), CtlError> {
        if self.map.is_some() {
            return Ok(());
        }
        let map = read_object(file).map_err(|e| {
            log::warn!("a plugin's storage file could not be read: {e}");
            CtlError::new(
                code::INTERNAL,
                format!("the plugin's storage could not be read: {e}"),
            )
        })?;
        self.sizes = map
            .iter()
            .map(|(k, v)| (k.clone(), entry_size(k, v)))
            .collect();
        self.bytes = object_size(self.sizes.len(), self.sizes.values().sum());
        self.map = Some(map);
        Ok(())
    }
}

/// Whether `e` says there is no file. macOS answers NotADirectory when the store's folder is a file.
fn no_file(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// The object in `file`: empty when there is none, it is too big or it is not a JSON object. An error is the disk's:
/// the file is there and was not read.
fn read_object(file: &Path) -> io::Result<Map<String, Value>> {
    match std::fs::metadata(file) {
        // sync-ok: the control channel's worker, never the UI thread
        Ok(m) if m.len() > READ_MAX => {
            log::warn!("a plugin's storage file is too big to read; it starts empty");
            return Ok(Map::new());
        }
        Ok(_) => {}
        Err(e) if no_file(&e) => return Ok(Map::new()),
        Err(e) => return Err(e),
    }
    let text = match std::fs::read_to_string(file) {
        // sync-ok: the control channel's worker, never the UI thread
        Ok(t) => t,
        Err(e) if no_file(&e) => return Ok(Map::new()),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            log::warn!("a plugin's storage file is not text; it starts empty");
            return Ok(Map::new());
        }
        Err(e) => return Err(e),
    };
    Ok(match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(m)) => m,
        _ => {
            log::warn!("a plugin's storage file is not a JSON object; it starts empty");
            Map::new()
        }
    })
}

impl Storage {
    /// The stores kept in `dir` (one file per plugin).
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            slots: Mutex::new(HashMap::new()),
            write_every: WRITE_EVERY,
        }
    }

    /// A test's own spacing of the writes.
    pub fn with_write_every(mut self, every: Duration) -> Self {
        self.write_every = every;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file of the plugin's store (the id is a manifest id: no path in it).
    pub fn file_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn slot(&self, id: &str) -> Arc<Store> {
        Arc::clone(lock(&self.slots).entry(id.to_string()).or_default())
    }

    /// `storage.get`: the value of `key` (null when it is not there), or the whole object.
    pub fn get(&self, id: &str, key: Option<&str>) -> Result<Value, CtlError> {
        if let Some(k) = key {
            check_key(k)?;
        }
        let slot = self.slot(id);
        let mut s = lock(&slot.state);
        s.load(&self.file_of(id))?;
        let map = s.map.as_ref().expect("loaded");
        Ok(match key {
            Some(k) => map.get(k).cloned().unwrap_or(Value::Null),
            None => Value::Object(map.clone()),
        })
    }

    /// `storage.set`: `key` to `value` (null removes it), or with no key the whole object (`value` must be one).
    /// Refused with `too_large`, changing nothing, when the store would pass [`MAX_BYTES`]. The write follows on a
    /// worker.
    pub fn set(&self, id: &str, key: Option<&str>, value: Value) -> Result<(), CtlError> {
        if let Some(k) = key {
            check_key(k)?;
        }
        let slot = self.slot(id);
        {
            let mut s = lock(&slot.state);
            s.load(&self.file_of(id))?;
            match key {
                Some(k) => {
                    let old = s.sizes.get(k).copied();
                    let sum: usize = s.sizes.values().sum::<usize>() - old.unwrap_or(0);
                    let count = s.sizes.len() - usize::from(old.is_some());
                    if value.is_null() {
                        if old.is_none() {
                            return Ok(());
                        }
                        s.map.as_mut().expect("loaded").remove(k);
                        s.sizes.remove(k);
                        s.bytes = object_size(count, sum);
                    } else {
                        let size = entry_size(k, &value);
                        let bytes = object_size(count + 1, sum + size);
                        if bytes > MAX_BYTES {
                            return Err(too_large(bytes));
                        }
                        s.map.as_mut().expect("loaded").insert(k.to_string(), value);
                        s.sizes.insert(k.to_string(), size);
                        s.bytes = bytes;
                    }
                }
                None => {
                    let Value::Object(map) = value else {
                        return Err(bad(
                            "with no key, value is the whole store and must be an object",
                        ));
                    };
                    for k in map.keys() {
                        check_key(k)?;
                    }
                    let sizes: HashMap<String, usize> = map
                        .iter()
                        .map(|(k, v)| (k.clone(), entry_size(k, v)))
                        .collect();
                    let bytes = object_size(sizes.len(), sizes.values().sum());
                    if bytes > MAX_BYTES {
                        return Err(too_large(bytes));
                    }
                    s.map = Some(map);
                    s.sizes = sizes;
                    s.bytes = bytes;
                }
            }
            s.dirty = true;
            if s.writing {
                // The writer that runs takes this change in its next write.
                return Ok(());
            }
            s.writing = true;
        }
        self.start_writer(id, slot);
        Ok(())
    }

    /// The bytes the plugin's store takes now, as its file would hold it (tests and the probe); 0 when it cannot be
    /// read.
    pub fn bytes_of(&self, id: &str) -> usize {
        let slot = self.slot(id);
        let mut s = lock(&slot.state);
        match s.load(&self.file_of(id)) {
            Ok(()) => s.bytes,
            Err(_) => 0,
        }
    }

    /// Whether every change of the plugin's store is on the disk (or failed to get there).
    pub fn is_idle(&self, id: &str) -> bool {
        let slot = self.slot(id);
        let s = lock(&slot.state);
        !s.writing
    }

    /// What the last write of the plugin's store said, when it failed.
    pub fn last_error(&self, id: &str) -> Option<String> {
        let slot = self.slot(id);
        let s = lock(&slot.state);
        s.error.clone()
    }

    /// The plugin's store is let go from memory (the next call reads its file again), unless it holds a change that is
    /// not on the disk.
    pub fn forget(&self, id: &str) {
        let slot = self.slot(id);
        let mut s = lock(&slot.state);
        if !s.writing && !s.dirty {
            *s = Slot::default();
        }
    }

    /// Deletes the plugin's store, in memory and on disk (the plugin was removed, or its maker changed). A write in
    /// flight is waited for first, however slow, so it cannot bring the file back. A writer that sleeps out its spacing
    /// keeps its turn and finds nothing to write. When the file cannot be deleted the store is empty all the same, and
    /// the next write (a set's, or the quit's flush) replaces the old file. Runs on a worker.
    pub fn wipe(&self, id: &str) -> Result<(), String> {
        let slot = self.slot(id);
        let _io = lock(&slot.io);
        // Held until the file is gone, so no call reads the old file back in between.
        let mut s = lock(&slot.state);
        *s = Slot {
            writing: s.writing,
            last_write: s.last_write,
            ..Slot::default()
        };
        match std::fs::remove_file(self.file_of(id)) {
            // sync-ok: runs on a worker (install or remove)
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => {
                // Empty and waiting to be written: a read must not fetch what the old file still holds.
                s.map = Some(Map::new());
                s.bytes = object_size(0, 0);
                s.dirty = true;
                Err(format!("its storage could not be deleted: {e}"))
            }
        }
    }

    /// One writer per store, on its own thread: it writes the newest state, at most every `write_every`, until
    /// nothing is left to write.
    fn start_writer(&self, id: &str, slot: Arc<Store>) {
        let file = self.file_of(id);
        let dir = self.dir.clone();
        let every = self.write_every;
        let job = {
            let slot = Arc::clone(&slot);
            move || {
                loop {
                    let wait = {
                        let s = lock(&slot.state);
                        s.last_write
                            .map_or(Duration::ZERO, |t| every.saturating_sub(t.elapsed()))
                    };
                    if !wait.is_zero() {
                        std::thread::sleep(wait); // sync-ok: the storage writer's own thread
                    }
                    if !write_dirty(&slot, &file, &dir, true) {
                        return;
                    }
                }
            }
        };
        if let Err(e) = std::thread::Builder::new()
            .name("flare-plugin-storage".into())
            .spawn(job)
        {
            log::warn!("could not start the plugin storage writer: {e}");
            let mut s = lock(&slot.state);
            s.writing = false;
            s.error = Some(e.to_string());
        }
    }

    /// Writes every store with a change not on the disk yet, now, on the caller's thread: Flare quits or the session
    /// ends, and a writer still sleeping out its spacing would die with the process (rule 1328). A write in flight
    /// is waited for, never raced. A writer that wakes afterwards finds nothing left and ends.
    pub fn flush_all(&self) {
        let stores: Vec<(String, Arc<Store>)> = lock(&self.slots)
            .iter()
            .map(|(id, s)| (id.clone(), Arc::clone(s)))
            .collect();
        for (id, store) in stores {
            write_dirty(&store, &self.file_of(&id), &self.dir, false);
        }
    }
}

/// Writes the store's newest state to `file` when it holds a change not on the disk yet; false when it holds none or
/// the write failed. The state is taken and written under the store's io lock. For its `writer`, finding nothing to
/// write ends its turn (`writing` turns false under the same lock a set checks, so no change is left without a writer).
/// So does a failed write: the change stays `dirty`, for the writer the next set starts or the quit's flush, and no
/// thread tries a full or blocked disk for ever.
fn write_dirty(store: &Store, file: &Path, dir: &Path, writer: bool) -> bool {
    let _io = lock(&store.io);
    let data = {
        let mut s = lock(&store.state);
        if !s.dirty {
            if writer {
                s.writing = false;
            }
            return false;
        }
        s.dirty = false;
        serde_json::to_string(s.map.as_ref().unwrap_or(&Map::new())).unwrap_or_else(|_| "{}".into())
    };
    let _ = std::fs::create_dir_all(dir); // sync-ok: the storage writer's thread, or the quit flush
    let result = write_atomic(file, &data);
    let mut s = lock(&store.state);
    s.last_write = Some(Instant::now());
    if let Err(e) = result {
        log::warn!("a plugin's storage was not written: {e}");
        s.error = Some(e.to_string());
        s.dirty = true;
        if writer {
            s.writing = false;
        }
        return false;
    }
    s.error = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wait_idle(s: &Storage, id: &str) {
        let t = Instant::now();
        while !s.is_idle(id) {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "the write never ended"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn on_disk(s: &Storage, id: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(s.file_of(id)).unwrap()).unwrap()
    }

    #[test]
    fn a_key_is_set_read_back_removed_and_written_as_one_object() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path().join("plugins-storage"));
        assert_eq!(s.get("todo", Some("a")).unwrap(), Value::Null);
        assert_eq!(s.get("todo", None).unwrap(), json!({}));
        s.set("todo", Some("a"), json!([1, 2])).unwrap();
        s.set("todo", Some("b"), json!({"x": "y"})).unwrap();
        assert_eq!(s.get("todo", Some("a")).unwrap(), json!([1, 2]));
        s.set("todo", Some("a"), Value::Null).unwrap();
        assert_eq!(s.get("todo", None).unwrap(), json!({"b": {"x": "y"}}));
        wait_idle(&s, "todo");
        assert_eq!(on_disk(&s, "todo"), json!({"b": {"x": "y"}}));
        // No temp file is left beside it.
        let names: Vec<String> = std::fs::read_dir(s.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["todo.json"]);
        // Another run reads it back from the file.
        let again = Storage::new(dir.path().join("plugins-storage"));
        assert_eq!(again.get("todo", Some("b")).unwrap(), json!({"x": "y"}));
        // Each plugin has its own store.
        assert_eq!(again.get("other", None).unwrap(), json!({}));
    }

    #[test]
    fn the_size_is_the_compact_json_the_file_holds() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        assert_eq!(s.bytes_of("p"), 2);
        s.set("p", Some("a"), json!("x\"y")).unwrap();
        s.set("p", Some("é"), json!({"n": [1, 2.5, null]})).unwrap();
        s.set("p", Some("a"), json!(true)).unwrap();
        let whole = serde_json::to_string(&s.get("p", None).unwrap()).unwrap();
        assert_eq!(s.bytes_of("p"), whole.len());
        s.set("p", Some("a"), Value::Null).unwrap();
        let whole = serde_json::to_string(&s.get("p", None).unwrap()).unwrap();
        assert_eq!(s.bytes_of("p"), whole.len());
        s.set("p", None, json!({"k": 1, "l": "two"})).unwrap();
        assert_eq!(s.bytes_of("p"), r#"{"k":1,"l":"two"}"#.len());
        wait_idle(&s, "p");
    }

    #[test]
    fn a_set_past_one_megabyte_is_too_large_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        let half = "x".repeat(600 * 1024);
        s.set("p", Some("a"), json!(half)).unwrap();
        let e = s.set("p", Some("b"), json!(half)).unwrap_err();
        assert_eq!(e.code, code::TOO_LARGE);
        assert!(e.message.contains("1024 KB"), "{}", e.message);
        assert_eq!(s.get("p", Some("b")).unwrap(), Value::Null);
        // Replacing the same key with one as big still fits; a whole store too big is refused the same way.
        s.set("p", Some("a"), json!(half.clone() + "y")).unwrap();
        let e = s
            .set("p", None, json!({"a": half, "b": "x".repeat(600 * 1024)}))
            .unwrap_err();
        assert_eq!(e.code, code::TOO_LARGE);
        // Exactly at the limit is allowed: `{"k":"..."}` of MAX_BYTES.
        let fill = "z".repeat(MAX_BYTES - r#"{"k":""}"#.len());
        s.set("q", Some("k"), json!(fill)).unwrap();
        assert_eq!(s.bytes_of("q"), MAX_BYTES);
        assert_eq!(
            s.set("q", Some("l"), json!(1)).unwrap_err().code,
            code::TOO_LARGE
        );
        wait_idle(&s, "p");
        wait_idle(&s, "q");
        assert_eq!(
            on_disk(&s, "p")["a"].as_str().unwrap().len(),
            600 * 1024 + 1
        );
        assert!(on_disk(&s, "p").get("b").is_none());
    }

    #[test]
    fn bad_keys_and_a_whole_store_that_is_not_an_object_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        for k in ["", "a\nb", "\u{1b}[x"] {
            assert_eq!(
                s.set("p", Some(k), json!(1)).unwrap_err().code,
                code::BAD_PARAMS,
                "{k:?}"
            );
            assert_eq!(s.get("p", Some(k)).unwrap_err().code, code::BAD_PARAMS);
        }
        let long = "k".repeat(KEY_MAX + 1);
        assert_eq!(
            s.set("p", Some(&long), json!(1)).unwrap_err().code,
            code::BAD_PARAMS
        );
        assert!(s.set("p", Some(&"k".repeat(KEY_MAX)), json!(1)).is_ok());
        for v in [json!([1]), json!("x"), json!(null)] {
            assert_eq!(s.set("p", None, v).unwrap_err().code, code::BAD_PARAMS);
        }
        assert_eq!(
            s.set("p", None, json!({"a\u{7}": 1})).unwrap_err().code,
            code::BAD_PARAMS
        );
        wait_idle(&s, "p");
    }

    #[test]
    fn sets_close_together_are_coalesced_and_the_file_ends_with_the_newest_state() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path()).with_write_every(Duration::from_millis(150));
        for i in 0..40 {
            s.set("p", Some("n"), json!(i)).unwrap();
        }
        // The first write may be out at once; the rest wait for the spacing and land as one.
        assert!(!s.is_idle("p"));
        wait_idle(&s, "p");
        assert_eq!(on_disk(&s, "p"), json!({"n": 39}));
        assert!(s.last_error("p").is_none());
    }

    #[test]
    fn a_flush_writes_a_set_still_waiting_for_its_spacing_at_once() {
        // Rule 1328: Flare quits while the writer sleeps out the spacing; the flush on the way out writes it.
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path()).with_write_every(Duration::from_secs(60));
        s.set("p", Some("n"), json!(1)).unwrap();
        // The first write goes out at once; wait for it to land.
        let t = Instant::now();
        while !s.file_of("p").exists() || on_disk(&s, "p") != json!({"n": 1}) {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "the first write never landed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        s.set("p", Some("n"), json!(2)).unwrap();
        s.set("q", None, json!({"k": "v"})).unwrap();
        s.flush_all();
        assert_eq!(on_disk(&s, "p"), json!({"n": 2}));
        assert_eq!(on_disk(&s, "q"), json!({"k": "v"}));
        // A store with nothing waiting is left alone; a second flush has nothing to do.
        let untouched = s.file_of("r");
        let _ = s.get("r", None).unwrap();
        s.flush_all();
        assert!(!untouched.exists());
    }

    #[test]
    fn a_wipe_waits_for_a_write_in_flight_and_the_file_stays_gone() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        let slot = s.slot("p");
        std::thread::scope(|scope| {
            // A slow write holds the store's io lock.
            let io = lock(&slot.io);
            let (tx, rx) = std::sync::mpsc::channel();
            let store = &s;
            let wipe = scope.spawn(move || {
                tx.send(()).unwrap();
                store.wipe("p")
            });
            // The time counts from the wipe's thread running, not from its spawn.
            rx.recv().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            let early = wipe.is_finished();
            // It lands now.
            std::fs::write(s.file_of("p"), r#"{"old":1}"#).unwrap();
            drop(io);
            wipe.join().unwrap().unwrap();
            assert!(!early, "the wipe did not wait for the write");
        });
        assert!(!s.file_of("p").exists());
        assert_eq!(s.get("p", None).unwrap(), json!({}));
    }

    #[test]
    fn a_wipe_that_cannot_delete_the_file_still_gives_nothing_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        // A folder where the file is: it cannot be deleted as a file on any system.
        std::fs::create_dir(s.file_of("p")).unwrap();
        assert!(s.wipe("p").is_err());
        assert_eq!(s.get("p", None).unwrap(), json!({}));
        // The old file is there and readable again: it is not read, and the quit's flush replaces it.
        std::fs::remove_dir(s.file_of("p")).unwrap();
        std::fs::write(s.file_of("p"), r#"{"old":1}"#).unwrap();
        assert_eq!(s.get("p", None).unwrap(), json!({}));
        s.flush_all();
        assert_eq!(on_disk(&s, "p"), json!({}));
    }

    #[test]
    fn a_wipe_leaves_the_sleeping_writer_its_turn() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path()).with_write_every(Duration::from_secs(60));
        s.set("p", Some("n"), json!(1)).unwrap();
        let t = Instant::now();
        while !s.file_of("p").exists() {
            assert!(
                t.elapsed() < Duration::from_secs(5),
                "the first write never landed"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        // The writer sleeps out its 60 s with this change.
        s.set("p", Some("n"), json!(2)).unwrap();
        s.wipe("p").unwrap();
        assert!(!s.file_of("p").exists());
        assert_eq!(s.get("p", None).unwrap(), json!({}));
        assert!(!s.is_idle("p"), "no second writer may start beside it");
        s.set("p", Some("m"), json!(3)).unwrap();
        s.flush_all();
        assert_eq!(on_disk(&s, "p"), json!({"m": 3}));
    }

    #[test]
    fn a_damaged_or_foreign_file_reads_as_empty_and_the_next_set_replaces_it_whole() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        std::fs::write(s.file_of("p"), "{not json").unwrap();
        std::fs::write(s.file_of("q"), "[1,2]").unwrap();
        assert_eq!(s.get("p", None).unwrap(), json!({}));
        assert_eq!(s.get("q", None).unwrap(), json!({}));
        s.set("p", Some("a"), json!(1)).unwrap();
        wait_idle(&s, "p");
        assert_eq!(on_disk(&s, "p"), json!({"a": 1}));
    }

    #[test]
    fn a_file_the_disk_does_not_give_is_an_error_and_never_an_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let s = Storage::new(dir.path());
        // A folder where the file is: it is there, and reading it fails on every system.
        std::fs::create_dir(s.file_of("p")).unwrap();
        assert_eq!(s.get("p", None).unwrap_err().code, code::INTERNAL);
        assert_eq!(
            s.set("p", Some("b"), json!(2)).unwrap_err().code,
            code::INTERNAL
        );
        assert_eq!(s.bytes_of("p"), 0);
        assert!(s.is_idle("p"), "a refused set writes nothing");
        // The next call reads again, and a set then adds to what was saved.
        std::fs::remove_dir(s.file_of("p")).unwrap();
        std::fs::write(s.file_of("p"), r#"{"a":1}"#).unwrap();
        assert_eq!(s.get("p", Some("a")).unwrap(), json!(1));
        s.set("p", Some("b"), json!(2)).unwrap();
        wait_idle(&s, "p");
        assert_eq!(on_disk(&s, "p"), json!({"a": 1, "b": 2}));
    }

    #[test]
    fn a_failed_write_is_kept_as_the_last_error_and_the_store_in_memory_stays() {
        let dir = tempfile::tempdir().unwrap();
        // The store's folder is a file: no write can land.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "x").unwrap();
        let s = Storage::new(&blocked);
        s.set("p", Some("a"), json!(1)).unwrap();
        wait_idle(&s, "p");
        assert!(s.last_error("p").is_some());
        assert_eq!(s.get("p", Some("a")).unwrap(), json!(1));
    }

    #[test]
    fn a_failed_write_is_written_by_the_flush_or_the_next_set_once_the_disk_allows_it() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "x").unwrap();
        let s = Storage::new(&blocked).with_write_every(Duration::from_millis(20));
        for id in ["p", "q"] {
            s.set(id, Some("a"), json!(1)).unwrap();
            wait_idle(&s, id);
            // Letting it go would lose the change.
            s.forget(id);
            assert_eq!(s.get(id, Some("a")).unwrap(), json!(1));
        }
        std::fs::remove_file(&blocked).unwrap();
        // The next set starts a writer again.
        s.set("q", Some("b"), json!(2)).unwrap();
        wait_idle(&s, "q");
        assert_eq!(on_disk(&s, "q"), json!({"a": 1, "b": 2}));
        // The quit writes what no set followed.
        s.flush_all();
        assert_eq!(on_disk(&s, "p"), json!({"a": 1}));
        assert!(s.last_error("p").is_none());
    }
}
