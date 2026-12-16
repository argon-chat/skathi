use crate::cookies;
use sk_runtime::redjs::webapi::cookies::CookieJar;
use sk_runtime::redjs::webapi::storage::StorageArea;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub struct Roots {
    pub(crate) storage: PathBuf,
    pub(crate) cache: PathBuf,
}

#[derive(Clone)]
pub struct Partition {
    storage: PathBuf,
    cache: PathBuf,
    store: cookies::Store,
}

fn valid(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

// Hex keeps IDs distinct on case-insensitive filesystems.
fn key(id: &str) -> String {
    id.bytes().map(|b| format!("{b:02x}")).collect()
}

fn decode(name: &str) -> Option<String> {
    if !(2..=128).contains(&name.len()) || !name.len().is_multiple_of(2) || !name.is_ascii() {
        return None;
    }
    let bytes = (0..name.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&name[i..i + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    let id = String::from_utf8(bytes).ok()?;
    (valid(&id) && key(&id) == name).then_some(id)
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn has_files(dir: &Path) -> io::Result<bool> {
    let Some(entries) = optional(fs::read_dir(dir))? else {
        return Ok(false);
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_file() || (kind.is_dir() && has_files(&entry.path())?) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Roots {
    pub fn installed(data_dir: Option<&Path>) -> Result<Self, String> {
        let storage =
            cookies::folder().ok_or("Install app storage before opening an isolate partition")?;
        let cache = match data_dir {
            Some(dir) => dir.join("cache"),
            None => {
                crate::default_folder(crate::embedder_app_name().as_deref()).with_file_name("cache")
            }
        };
        Ok(Self { storage, cache })
    }

    pub fn open(&self, id: &str) -> Result<Partition, String> {
        let p = self.handle(id)?;
        p.migrate()?;
        Ok(p)
    }

    pub fn handle(&self, id: &str) -> Result<Partition, String> {
        if !valid(id) {
            return Err(
                "Use 1 to 64 ASCII letters, digits, dots, underscores or hyphens for partition"
                    .into(),
            );
        }
        let key = key(id);
        let storage = self.storage.join("isolates").join(&key);
        let cache = self.cache.join("isolates").join(&key);
        let store = cookies::named(&storage);
        Ok(Partition {
            storage,
            cache,
            store,
        })
    }

    pub fn list(&self) -> Result<Vec<String>, String> {
        let _writer = cookies::WRITING.lock().unwrap();
        cookies::flush_pending(true)?;
        self.scan()
            .map_err(|e| format!("Could not list isolate partitions: {e}"))
    }

    fn scan(&self) -> io::Result<Vec<String>> {
        let mut ids = BTreeSet::new();
        for root in [
            self.storage.join("isolates"),
            self.storage.join("isolate-cookies"),
            self.cache.join("isolates"),
        ] {
            let Some(entries) = optional(fs::read_dir(root))? else {
                continue;
            };
            for entry in entries {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    && let Some(id) = entry.file_name().to_str().and_then(decode)
                    && has_files(&entry.path())?
                {
                    ids.insert(id);
                }
            }
        }
        Ok(ids.into_iter().collect())
    }
}

pub(crate) fn migrate_cookies(storage: &Path) -> io::Result<()> {
    let Some(parent) = storage.parent().filter(|p| p.ends_with("isolates")) else {
        return Ok(());
    };
    let Some(root) = parent.parent() else {
        return Ok(());
    };
    let Some(key) = storage.file_name() else {
        return Ok(());
    };
    let old = root.join("isolate-cookies").join(key);
    static MIGRATION: Mutex<()> = Mutex::new(());
    let _guard = MIGRATION.lock().unwrap();
    let old = &old;
    let src = cookies::path_in(old);
    if src.try_exists()? {
        let dest = cookies::path_in(storage);
        if dest.try_exists()? {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "Both cookie files exist. Keep only the jar you want to use.",
            ));
        }
        fs::create_dir_all(storage)?;
        fs::rename(src, dest)?;
        let _ = fs::remove_dir(old);
    }
    Ok(())
}

pub fn encryption(dir: &Path, intent: Option<bool>) -> Option<bool> {
    intent.or_else(|| {
        dir.parent()?
            .parent()
            .filter(|root| crate::http_cache::storage_is_encrypted(root))
            .map(|_| true)
    })
}

impl Partition {
    pub fn folders(&self) -> (PathBuf, PathBuf, Option<bool>) {
        (
            self.storage.clone(),
            self.cache.clone(),
            crate::encryption_intent(),
        )
    }

    pub fn cookies(&self) -> Arc<CookieJar> {
        self.store.jar.clone()
    }

    fn migrate(&self) -> Result<(), String> {
        migrate_cookies(&self.storage)
            .map_err(|e| format!("Could not migrate isolate cookies: {e}"))
    }
    pub fn cookie_bytes(&self) -> Result<u64, String> {
        self.migrate()?;
        let _writer = cookies::WRITING.lock().unwrap();
        self.store.flush()?;
        optional(fs::metadata(cookies::path_in(&self.storage)))
            .map(|meta| meta.map_or(0, |m| m.len()))
            .map_err(|e| format!("Could not measure isolate cookies: {e}"))
    }

    pub fn clear_cookies(&self) -> Result<(), String> {
        self.migrate()?;
        let _writer = cookies::WRITING.lock().unwrap();
        self.store.jar.clear();
        self.store.flush()?;
        Ok(())
    }

    pub fn delete(&self) -> Result<(), String> {
        self.migrate()?;
        let _writer = cookies::WRITING.lock().unwrap();
        self.store.discard();
        for dir in [&self.storage, &self.cache] {
            optional(fs::remove_dir_all(dir))
                .map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
        }
        Ok(())
    }
}

enum Write {
    Dirty,
    Flush(std::sync::mpsc::SyncSender<Result<(), String>>),
    Stop,
}

static WRITERS: Mutex<Vec<std::sync::Weak<std::sync::mpsc::Sender<Write>>>> =
    Mutex::new(Vec::new());

pub fn flush_until(deadline: std::time::Instant) -> Result<(), String> {
    let pending: Vec<_> = WRITERS
        .lock()
        .unwrap()
        .iter()
        .filter_map(|w| {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            w.upgrade()?.send(Write::Flush(tx)).ok()?;
            Some(rx)
        })
        .collect();
    let mut result = Ok(());
    for reply in pending {
        match reply.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
            Ok(Err(e)) => result = Err(e),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                return Err("Partition flush still pending".into())
            }
            _ => {}
        }
    }
    result
}

pub struct Local {
    pub area: Arc<StorageArea>,
    tx: Arc<std::sync::mpsc::Sender<Write>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Local {
    pub fn open(folder: PathBuf, encrypted: Option<bool>) -> Result<Self, String> {
        Self::open_with(folder, encrypted, || {})
    }

    fn open_with(
        folder: PathBuf,
        encrypted: Option<bool>,
        before_write: impl Fn() + Send + 'static,
    ) -> Result<Self, String> {
        let file = crate::FileStorage {
            state: Mutex::new(crate::State {
                folder,
                encrypted: encrypted.unwrap_or_default(),
                encryption_explicit: encrypted.is_some(),
                ..Default::default()
            }),
        };
        let (entries, migrate) = {
            let mut state = file.state.lock().unwrap();
            let loaded = file.read_folder(&mut state);
            if state.damaged.is_none() {
                if let Some(error) = state.error.take() {
                    return Err(error);
                }
            }
            loaded
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let queued = Arc::new(AtomicBool::new(false));
        let dirty = tx.clone();
        let notified = queued.clone();
        let area = Arc::new(StorageArea::from_utf16(entries, move || {
            // A queued flush must never displace a later dirty notification.
            if !notified.swap(true, Ordering::AcqRel) {
                let _ = dirty.send(Write::Dirty);
            }
        })?);
        let source = area.clone();
        let thread = std::thread::Builder::new()
            .name("sk-isolate-storage".into())
            .spawn(move || {
                use std::time::{Duration, Instant};
                let mut pending = migrate;
                let mut due = Instant::now() + Duration::from_secs(1);
                let write = || {
                    let snapshot = source.snapshot_utf16();
                    before_write();
                    let mut st = file.state.lock().unwrap();
                    crate::preserve_damaged(&mut st)?;
                    crate::file::write_partition(&st.folder, st.encrypted, &snapshot)?;
                    crate::retire(&mut st)
                };
                loop {
                    let command = if pending {
                        match rx.recv_timeout(due.saturating_duration_since(Instant::now())) {
                            Ok(msg) => Some(msg),
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(_) => None,
                        }
                    } else {
                        rx.recv().ok()
                    };
                    let reply = match command {
                        Some(Write::Dirty) => {
                            queued.store(false, Ordering::Release);
                            if !pending {
                                due = Instant::now() + Duration::from_secs(1)
                            }
                            pending = true;
                            if Instant::now() < due {
                                continue;
                            }
                            None
                        }
                        Some(Write::Flush(reply)) => Some(reply),
                        Some(Write::Stop) => break,
                        None if !pending => break,
                        None => None,
                    };
                    let mut result = if pending { write() } else { Ok(()) };
                    if result.is_err() && reply.is_some() {
                        std::thread::sleep(Duration::from_millis(50));
                        result = write();
                    }
                    pending = result.is_err();
                    due = Instant::now() + Duration::from_secs(1);
                    if let Some(tx) = reply {
                        let _ = tx.send(result);
                    } else if let Err(e) = result {
                        eprintln!("[storage] {e}")
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let tx = Arc::new(tx);
        let mut writers = WRITERS.lock().unwrap();
        writers.retain(|w| w.strong_count() > 0);
        writers.push(Arc::downgrade(&tx));
        Ok(Self {
            area,
            tx,
            thread: Mutex::new(Some(thread)),
        })
    }

    pub fn stop(&self) {
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = self.tx.send(Write::Stop);
            let _ = thread.join();
        }
    }

    pub fn flush(&self) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.tx
            .send(Write::Flush(tx))
            .map_err(|_| "Partition writer stopped")?;
        rx.recv().map_err(|_| "Partition writer stopped")?
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if self.thread.get_mut().unwrap().is_some() {
            if let Err(e) = self.flush() {
                eprintln!("[storage] {e}");
            }
            self.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_canonical_partition_directories_round_trip() {
        for id in ["", "a/b", "a\\b", "é", "a:b", &"a".repeat(65)] {
            assert!(decode(&key(id)).is_none());
        }
        for id in ["..", "a.B-c_9", &"x".repeat(64)] {
            assert_eq!(decode(&key(id)).as_deref(), Some(id));
        }
    }

    #[test]
    fn a_write_during_a_slow_flush_survives_the_shutdown_deadline() {
        use std::time::{Duration, Instant};
        let dir = std::env::temp_dir().join(format!("sk-storage-in-flight-{}", std::process::id()));
        let (entered, inside) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let first = AtomicBool::new(true);
        let local = Local::open_with(dir.clone(), Some(false), move || {
            if first.swap(false, Ordering::Relaxed) {
                entered.send(()).unwrap();
                let _ = wait.recv_timeout(Duration::from_secs(5));
            }
        })
        .unwrap();
        local.area.set("first", "value".into(), 128).unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        local.tx.send(Write::Flush(tx)).unwrap();
        inside.recv_timeout(Duration::from_secs(3)).unwrap();
        local.area.set("second", "later".into(), 128).unwrap();
        let start = Instant::now();
        assert!(flush_until(start + Duration::from_millis(50)).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
        release.send(()).unwrap();
        rx.recv_timeout(Duration::from_secs(2)).unwrap().unwrap();
        local.flush().unwrap();
        let entries =
            crate::file::decode(&fs::read_to_string(crate::file::plain_path(&dir)).unwrap())
                .unwrap();
        assert!(entries.contains(&("second".into(), "later".into())));
        drop(local);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_flush_retries_the_latest_snapshot() {
        let dir = std::env::temp_dir().join(format!("sk-storage-retry-{}", std::process::id()));
        let local = Local::open(dir.clone(), Some(false)).unwrap();
        let path = crate::file::plain_path(&dir);
        fs::create_dir_all(&path).unwrap();
        local.area.set("k", "first".into(), 128).unwrap();
        local.area.set("k", "second".into(), 128).unwrap();
        assert!(local.flush().is_err());
        fs::remove_dir(&path).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !path.is_file() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        assert!(path.is_file());
        drop(local);
        assert_eq!(
            Local::open(dir.clone(), None)
                .unwrap()
                .area
                .get("k")
                .as_deref(),
            Some("second")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn partitions_recover_before_replacing_the_area() {
        let dir = std::env::temp_dir().join(format!("sk-partition-recover-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = crate::file::plain_path(&dir);
        let raw = br#"{"entries":[["a","1"],["b","cut"#;
        fs::write(&path, raw).unwrap();
        {
            let local = Local::open(dir.clone(), Some(false)).unwrap();
            assert_eq!(local.area.keys(), ["a"]);
            local.area.set("c", "3".into(), 128).unwrap();
            local.flush().unwrap();
        }
        assert_eq!(fs::read(path.with_added_extension("corrupt")).unwrap(), raw);
        assert_eq!(
            Local::open(dir.clone(), None).unwrap().area.keys(),
            ["a", "c"]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn failed_authentication_keeps_ciphertext_without_loading_any_entries() {
        let dir =
            std::env::temp_dir().join(format!("sk-partition-damaged-seal-{}", std::process::id()));
        let path = crate::file::sealed_path(&dir);
        {
            let local = Local::open(dir.clone(), Some(true)).unwrap();
            local.area.set("secret", "hidden".into(), 128).unwrap();
            local.flush().unwrap();
        }
        let mut raw = fs::read(&path).unwrap();
        *raw.last_mut().unwrap() ^= 1;
        fs::write(&path, &raw).unwrap();
        {
            let local = Local::open(dir.clone(), None).unwrap();
            assert!(local.area.keys().is_empty());
            local.area.set("new", "3".into(), 128).unwrap();
            local.flush().unwrap();
        }
        assert_eq!(fs::read(path.with_added_extension("corrupt")).unwrap(), raw);
        assert_eq!(Local::open(dir.clone(), None).unwrap().area.keys(), ["new"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn local_storage_keeps_its_seal_on_reopen_and_retires_plaintext() {
        let dir = std::env::temp_dir().join(format!("sk-partition-local-{}", std::process::id()));
        {
            let local = Local::open(dir.clone(), Some(false)).unwrap();
            local
                .area
                .set("key", "partition value".into(), 128)
                .unwrap();
        }
        assert!(crate::file::plain_path(&dir).exists());
        {
            let local = Local::open(dir.clone(), Some(true)).unwrap();
            assert_eq!(local.area.get("key").as_deref(), Some("partition value"));
        }
        assert!(!crate::file::plain_path(&dir).exists());
        let sealed = fs::read(crate::file::sealed_path(&dir)).unwrap();
        assert!(!sealed.windows(15).any(|w| w == b"partition value"));
        {
            let local = Local::open(dir.clone(), None).unwrap();
            assert_eq!(local.area.get("key").as_deref(), Some("partition value"));
            local.area.set("key", "updated".into(), 128).unwrap();
        }
        assert!(!crate::file::plain_path(&dir).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn migration_listing_clear_and_delete_respect_both_roots() {
        let dir = std::env::temp_dir().join(format!("sk-partition-{}", std::process::id()));
        let roots = Roots {
            storage: dir.join("storage"),
            cache: dir.join("cache"),
        };
        let old = roots.storage.join("isolate-cookies").join(key("Id"));
        fs::create_dir_all(&old).unwrap();
        let data = b"sealed bytes";
        fs::write(cookies::path_in(&old), data).unwrap();
        let cache = roots.cache.join("isolates").join(key("id")).join("http");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("entry"), b"cache").unwrap();
        assert_eq!(roots.scan().unwrap(), ["Id", "id"]);
        let part = roots.open("Id").unwrap();
        assert!(!cookies::path_in(&old).exists());
        assert_eq!(fs::read(cookies::path_in(&part.storage)).unwrap(), data);
        assert_eq!(part.cookie_bytes().unwrap(), data.len() as u64);
        let sibling = part.storage.join("other");
        fs::write(&sibling, b"other").unwrap();
        part.clear_cookies().unwrap();
        assert!(!cookies::path_in(&part.storage).exists());
        assert!(sibling.exists());
        part.delete().unwrap();
        assert!(!part.storage.exists());
        assert_eq!(roots.scan().unwrap(), ["id"]);
        roots.open("id").unwrap().delete().unwrap();
        assert!(!cache.parent().unwrap().exists());
        assert!(roots.scan().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
