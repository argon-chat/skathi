use crate::cookies;
use sk_runtime::redjs::webapi::cookies::CookieJar;
use sk_runtime::redjs::webapi::storage::StorageArea;
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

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
        if !valid(id) {
            return Err(
                "Use 1 to 64 ASCII letters, digits, dots, underscores or hyphens for partition"
                    .into(),
            );
        }
        let key = key(id);
        let storage = self.storage.join("isolates").join(&key);
        let cache = self.cache.join("isolates").join(&key);
        let old = self.storage.join("isolate-cookies").join(&key);
        let _writer = cookies::WRITING.lock().unwrap();
        migrate(&old, &storage)
            .map_err(|e| format!("Could not move the cookies for partition {id}: {e}"))?;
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

fn migrate(old: &Path, storage: &Path) -> io::Result<()> {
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

impl Partition {
    pub fn folders(&self) -> (PathBuf, PathBuf, Option<bool>) {
        let encrypted = crate::encryption_intent().or_else(|| {
            crate::http_cache::storage_is_encrypted(&crate::current_folder()).then_some(true)
        });
        (self.storage.clone(), self.cache.clone(), encrypted)
    }

    pub fn cookies(&self) -> Arc<CookieJar> {
        self.store.jar.clone()
    }

    pub fn cookie_bytes(&self) -> Result<u64, String> {
        let _writer = cookies::WRITING.lock().unwrap();
        self.store.flush()?;
        optional(fs::metadata(cookies::path_in(&self.storage)))
            .map(|meta| meta.map_or(0, |m| m.len()))
            .map_err(|e| format!("Could not measure isolate cookies: {e}"))
    }

    pub fn clear_cookies(&self) -> Result<(), String> {
        let _writer = cookies::WRITING.lock().unwrap();
        self.store.jar.clear();
        self.store.flush()?;
        Ok(())
    }

    pub fn delete(&self) -> Result<(), String> {
        let _writer = cookies::WRITING.lock().unwrap();
        self.store.discard();
        for dir in [&self.storage, &self.cache] {
            optional(fs::remove_dir_all(dir))
                .map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
        }
        Ok(())
    }
}

static WRITERS: Mutex<Vec<Weak<crate::FileStorage>>> = Mutex::new(Vec::new());

pub(crate) fn flush(force: bool) -> Result<(), String> {
    let mut writers = WRITERS.lock().unwrap();
    writers.retain(|w| w.strong_count() > 0);
    let mut result = Ok(());
    for writer in writers.iter().filter_map(Weak::upgrade) {
        let mut st = writer.state.lock().unwrap();
        if let Err(e) = if force {
            writer.write_now(&mut st)
        } else {
            writer.write_due(&mut st, std::time::Instant::now())
        } {
            result = Err(e);
        }
    }
    result
}

pub struct Local {
    pub area: Arc<StorageArea>,
    writer: Arc<crate::FileStorage>,
}

impl Local {
    pub fn open(folder: PathBuf, encrypted: Option<bool>) -> Result<Self, String> {
        let writer = Arc::new(crate::FileStorage {
            state: Mutex::new(crate::State {
                folder,
                encrypted: encrypted.unwrap_or_default(),
                encryption_explicit: encrypted.is_some(),
                ..Default::default()
            }),
        });
        let area = Arc::new(StorageArea::new(Some(writer.clone())));
        if let Some(error) = writer.state.lock().unwrap().error.clone() {
            return Err(error);
        }
        let mut writers = WRITERS.lock().unwrap();
        writers.retain(|w| w.strong_count() > 0);
        writers.push(Arc::downgrade(&writer));
        Ok(Self { area, writer })
    }

    pub fn pump(&self) {
        let mut st = self.writer.state.lock().unwrap();
        if let Err(e) = self.writer.write_due(&mut st, std::time::Instant::now()) {
            eprintln!("[storage] {e}")
        }
    }
    pub fn flush(&self) -> Result<(), String> {
        self.writer
            .write_now(&mut self.writer.state.lock().unwrap())
            .map(|_| ())
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if let Err(e) = self.flush() {
            eprintln!("[storage] {e}")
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
