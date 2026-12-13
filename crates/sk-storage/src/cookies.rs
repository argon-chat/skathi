//! The cookie jar's persistence: redjs's `CookieHost`, backed by `<storage folder>/cookies.sealed`.
//!
//! Always sealed, whatever `appStorage`'s `encrypted` setting: a session cookie is the login. Without a
//! provider the jar stays in memory and one advisory says so; it is never written as plaintext.
//!
//! The folder is latched at [`install`]; a later `setStorageFolder` moves `localStorage`, not the jar.
//!
//! The app jar is pumped once per frame. A single background worker coalesces named stores.
//! Shutdown flushes pending snapshots after any in-flight write.

use std::collections::HashMap;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use sk_runtime::redjs::webapi::cookies::{self as jar, Cookie, CookieHost, SameSite};

use crate::{crypt, file};

pub const FILE_NAME: &str = "cookies.sealed";
const FORMAT: &str = "vue-native/cookies";
const SEP: char = '\u{1}';

pub fn path_in(folder: &Path) -> PathBuf {
    folder.join(FILE_NAME)
}

struct State {
    folder: Option<PathBuf>,
    loaded: bool,
    migration_pending: bool,
    staged: Option<Vec<(String, String)>>,
    count: usize,
    error: Option<String>,
    retry: Option<Instant>,
}

impl State {
    const fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            loaded: false,
            migration_pending: false,
            staged: None,
            count: 0,
            error: None,
            retry: None,
        }
    }
}

pub struct Host {
    named: bool,
    state: Mutex<State>,
}

#[derive(Clone)]
pub(crate) struct Store {
    host: Arc<Host>,
    pub(crate) jar: Arc<jar::CookieJar>,
}

static STORES: LazyLock<Mutex<HashMap<PathBuf, Store>>> = LazyLock::new(Mutex::default);
pub(crate) static WRITING: Mutex<()> = Mutex::new(());
const MAX_SEALED_BYTES: u64 = 16 << 20;
const WRITE_INTERVAL: Duration = Duration::from_secs(2);
const RETRY_INTERVAL: Duration = Duration::from_secs(15);

fn schedule() {
    static WRITER: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
    let tx = WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(1);
        let result = std::thread::Builder::new()
            .name("sk-isolate-cookies".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    loop {
                        std::thread::sleep(WRITE_INTERVAL);
                        if flush_named(false).is_ok() {
                            break;
                        }
                    }
                }
            });
        if let Err(e) = result {
            eprintln!("[storage] cannot start the isolate cookie writer: {e}. Pending cookies will be flushed at shutdown");
        }
        tx
    });
    let _ = tx.try_send(());
}

fn store_in(folder: &Path) -> Store {
    let host = Arc::new(Host {
        named: true,
        state: Mutex::new(State::new(Some(folder.to_owned()))),
    });
    let jar = Arc::new(jar::CookieJar::new(Some(host.clone())));
    Store { host, jar }
}

pub(crate) fn named(folder: &Path) -> Store {
    let mut stores = STORES.lock().unwrap();
    if stores.len() == stores.capacity() && !stores.contains_key(folder) {
        stores.retain(|_, store| store.in_use());
    }
    stores
        .entry(folder.to_owned())
        .or_insert_with(|| store_in(folder))
        .clone()
}

impl Store {
    fn in_use(&self) -> bool {
        if Arc::strong_count(&self.jar) > 1 {
            return true;
        }
        let state = self.host.state.lock().unwrap();
        if state.staged.is_some() {
            return true;
        }
        let loaded = state.loaded;
        drop(state);
        // Session cookies never reach the host's staged snapshot.
        loaded && !self.jar.get(None).is_empty()
    }

    pub(crate) fn discard(&self) {
        self.jar.clear();
        let mut state = self.host.state.lock().unwrap();
        if state.staged.as_ref().is_some_and(Vec::is_empty) {
            state.staged = None;
            state.retry = None;
            state.error = None;
        }
    }

    pub(crate) fn flush(&self) -> Result<bool, String> {
        self.host.write_staged()
    }
}

static HOST: Host = Host {
    named: false,
    state: Mutex::new(State::new(None)),
};

fn read_sealed(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let oversized =
        || std::io::Error::new(ErrorKind::InvalidData, "sealed cookie file exceeds 16 MiB");
    if file.metadata()?.len() > MAX_SEALED_BYTES {
        return Err(oversized());
    }
    let mut raw = Vec::new();
    file.take(MAX_SEALED_BYTES + 1).read_to_end(&mut raw)?;
    if raw.len() > MAX_SEALED_BYTES as usize {
        return Err(oversized());
    }
    Ok(raw)
}

fn remove_store(folder: &Path) -> Result<(), String> {
    let path = path_in(folder);
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != ErrorKind::NotFound
    {
        return Err(format!("could not remove {}: {e}", path.display()));
    }
    Ok(())
}

impl Host {
    fn note(&self, st: &mut State, what: String) {
        eprintln!("[storage] cookies: {what}");
        st.error = Some(what);
    }

    fn read(&self, st: &mut State) -> Vec<Cookie> {
        let Some(folder) = st.folder.clone() else {
            return Vec::new();
        };
        if self.named
            && let Err(e) = crate::partition::migrate_cookies(&folder)
        {
            st.migration_pending = true;
            self.note(st, format!("Could not migrate isolate cookies: {e}"));
            return Vec::new();
        }
        st.migration_pending = false;
        let path = path_in(&folder);
        let raw = match if self.named {
            read_sealed(&path)
        } else {
            std::fs::read(&path)
        } {
            Ok(raw) => raw,
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    self.note(
                        st,
                        format!(
                            "could not read {}: {e} — starting with no cookies",
                            path.display()
                        ),
                    );
                }
                return Vec::new();
            }
        };
        let Some(p) = crypt::provider() else {
            self.note(
                st,
                format!(
                    "{} is sealed and this platform has no decryption provider",
                    path.display()
                ),
            );
            return Vec::new();
        };
        let text = match file::unseal(p, &raw) {
            Ok(t) => t,
            Err(e) => {
                self.note(
                    st,
                    format!(
                        "could not decrypt {}: {e} — starting with no cookies",
                        path.display()
                    ),
                );
                return Vec::new();
            }
        };
        match file::decode(&text) {
            Ok(entries) => {
                let cookies: Vec<Cookie> =
                    entries.iter().filter_map(|(k, v)| unpack(k, v)).collect();
                if cookies.len() != entries.len() {
                    self.note(
                        st,
                        format!(
                            "{} unreadable record(s) in {} skipped",
                            entries.len() - cookies.len(),
                            path.display()
                        ),
                    );
                }
                st.count = cookies.len();
                cookies
            }
            Err(e) => {
                self.note(
                    st,
                    format!(
                        "could not read {}: {e} — starting with no cookies",
                        path.display()
                    ),
                );
                Vec::new()
            }
        }
    }

    fn write_staged(&self) -> Result<bool, String> {
        let (folder, entries) = {
            let mut st = self.state.lock().unwrap();
            if st.migration_pending && st.staged.is_some() {
                st.error = None;
                let existing = self.read(&mut st);
                if let Some(why) = st.error.clone() {
                    st.migration_pending = true;
                    st.retry = Some(Instant::now() + RETRY_INTERVAL);
                    return Err(why);
                }
                let pending = st.staged.as_mut().unwrap();
                for cookie in existing {
                    if !pending.iter().filter_map(|(k, v)| unpack(k, v)).any(|c| {
                        c.name == cookie.name && c.domain == cookie.domain && c.path == cookie.path
                    }) {
                        pending.push(pack(&cookie));
                    }
                }
            }
            let Some(entries) = st.staged.take() else {
                return Ok(false);
            };
            let Some(folder) = st.folder.clone() else {
                return Ok(false);
            };
            (folder, entries)
        };
        let path = path_in(&folder);
        let r = if self.named && entries.is_empty() {
            remove_store(&folder)
        } else {
            let Some(p) = crypt::provider() else {
                return Ok(false);
            };
            file::seal(p, &file::encode_as(FORMAT, &entries)).and_then(|bytes| {
                file::write_atomic(&path, &bytes)
                    .map_err(|e| format!("could not write {}: {e}", path.display()))
            })
        };
        let mut st = self.state.lock().unwrap();
        match r {
            Ok(()) => {
                st.error = None;
                st.retry = None;
                Ok(true)
            }
            Err(e) => {
                if self.named {
                    st.retry = Some(Instant::now() + RETRY_INTERVAL);
                }
                if st.staged.is_none() {
                    st.staged = Some(entries);
                }
                if st.error.as_deref() != Some(e.as_str()) {
                    eprintln!("[storage] cookies: {e}");
                }
                st.error = Some(e.clone());
                Err(e)
            }
        }
    }
}

impl CookieHost for Host {
    fn load(&self) -> Vec<Cookie> {
        let mut st = self.state.lock().unwrap();
        st.loaded = true;
        self.read(&mut st)
    }

    fn try_load(&self) -> Option<Vec<Cookie>> {
        let mut st = self.state.lock().unwrap();
        let cookies = self.read(&mut st);
        st.loaded = !st.migration_pending;
        st.loaded.then_some(cookies)
    }

    fn store(&self, cookies: &[Cookie]) {
        if crypt::provider().is_none() && !(self.named && cookies.is_empty()) {
            advise_memory_only();
            return;
        }
        let entries: Vec<(String, String)> = cookies.iter().map(pack).collect();
        let mut st = self.state.lock().unwrap();
        if st.folder.is_none() {
            return;
        }
        st.count = entries.len();
        st.staged = Some(entries);
        drop(st);
        if self.named {
            schedule();
        }
    }

    fn describe(&self) -> String {
        match &self.state.lock().unwrap().folder {
            Some(f) => path_in(f).display().to_string(),
            None => String::from("(no folder)"),
        }
    }
}

fn advise_memory_only() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        eprintln!(
            "[storage] cookies: this platform has no encryption provider, and cookies are credentials, \
             so they are never written in plaintext — the jar is IN MEMORY ONLY and signing in does \
             not survive a restart"
        );
    });
}

fn pack(c: &Cookie) -> (String, String) {
    let b = |v: bool| if v { "1" } else { "0" };
    let record = [
        c.domain.as_str(),
        c.path.as_str(),
        b(c.host_only),
        b(c.secure),
        b(c.http_only),
        c.same_site.as_str(),
        &c.expires.map(|e| e.to_string()).unwrap_or_default(),
        &c.creation.to_string(),
        &c.last_access.to_string(),
        c.value.as_str(),
    ]
    .join(&SEP.to_string());
    (c.name.clone(), record)
}

fn unpack(name: &str, record: &str) -> Option<Cookie> {
    let f: Vec<&str> = record.splitn(10, SEP).collect();
    if f.len() != 10 {
        return None;
    }
    let flag = |s: &str| match s {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    };
    Some(Cookie {
        name: name.to_string(),
        value: f[9].to_string(),
        domain: f[0].to_string(),
        path: f[1].to_string(),
        host_only: flag(f[2])?,
        secure: flag(f[3])?,
        http_only: flag(f[4])?,
        same_site: SameSite::parse(f[5]),
        expires: Some(f[6].parse().ok()?),
        creation: f[7].parse().ok()?,
        last_access: f[8].parse().ok()?,
    })
}

pub fn install(folder: PathBuf) {
    HOST.state.lock().unwrap().folder = Some(folder);
    jar::set_host(&HOST);
    let _ = jar::get(None);
}

pub fn folder() -> Option<PathBuf> {
    HOST.state.lock().unwrap().folder.clone()
}

pub fn pump() {
    let _ = HOST.write_staged();
}

fn write_stores(hosts: &[Arc<Host>], force: bool) -> Result<bool, String> {
    let mut result = Ok(false);
    for host in hosts {
        let written = {
            let st = host.state.lock().unwrap();
            if !force && st.retry.is_some_and(|at| Instant::now() < at) {
                Err(st.error.clone().unwrap_or_default())
            } else {
                drop(st);
                host.write_staged()
            }
        };
        result = result.and_then(|any| written.map(|w| any || w));
    }
    result
}

fn flush_named(force: bool) -> Result<bool, String> {
    let _writer = WRITING.lock().unwrap();
    flush_pending(force)
}

pub(crate) fn flush_pending(force: bool) -> Result<bool, String> {
    let hosts: Vec<_> = STORES
        .lock()
        .unwrap()
        .values()
        .map(|s| s.host.clone())
        .collect();
    write_stores(&hosts, force)
}

pub fn flush() -> Result<bool, String> {
    let app = HOST.write_staged();
    let named = flush_named(true)?;
    Ok(app? || named)
}

pub fn info_json() -> String {
    let st = HOST.state.lock().unwrap();
    let file = st.folder.as_deref().map(path_in);
    let bytes = file
        .as_deref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .unwrap_or(0);
    format!(
        "{{\"file\":{},\"sealed\":true,\"bytes\":{},\"persisted\":{},\"pending\":{},\"error\":{}}}",
        match &file {
            Some(p) => format!("\"{}\"", crate::json_escape(&p.display().to_string())),
            None => String::from("null"),
        },
        bytes,
        st.count,
        st.staged.is_some(),
        match &st.error {
            Some(e) => format!("\"{}\"", crate::json_escape(e)),
            None => String::from("null"),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("sk-storage-cookies-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn host_in(folder: &Path) -> Host {
        Host {
            named: false,
            state: Mutex::new(State::new(Some(folder.to_path_buf()))),
        }
    }

    fn sample() -> Vec<Cookie> {
        vec![
            Cookie {
                name: "sid".into(),
                value: "s3cret-value".into(),
                domain: "argon.gl".into(),
                path: "/".into(),
                host_only: false,
                secure: true,
                http_only: true,
                same_site: SameSite::None,
                expires: Some(4_000_000_000),
                creation: 1_700_000_000_000_001,
                last_access: 1_700_000_000_000_002,
            },
            Cookie {
                name: String::new(),
                value: "nameless=has an equals; and spaces".into(),
                domain: "localhost".into(),
                path: "/a/b".into(),
                host_only: true,
                secure: false,
                http_only: false,
                same_site: SameSite::Unspecified,
                expires: Some(1),
                creation: 3,
                last_access: 4,
            },
        ]
    }

    #[test]
    fn unused_jars_can_be_reclaimed_without_losing_sessions_or_live_handles() {
        let store = store_in(&temp("unused"));
        assert!(!store.in_use());
        let handle = store.jar.clone();
        assert!(store.in_use());
        handle
            .set(jar::HostCookie {
                url: "https://example.test/".into(),
                name: "session".into(),
                value: "private".into(),
                domain: None,
                path: None,
                secure: true,
                http_only: true,
                same_site: SameSite::Strict,
                expires: None,
            })
            .unwrap();
        drop(handle);
        store.flush().unwrap();
        assert!(store.in_use());
        store.discard();
        assert!(!store.in_use());
    }

    #[test]
    fn oversized_store_is_rejected_before_decryption() {
        let dir = temp("oversized");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::File::create(path_in(&dir))
            .unwrap()
            .set_len(MAX_SEALED_BYTES + 1)
            .unwrap();
        let mut host = host_in(&dir);
        host.named = true;
        assert!(host.load().is_empty());
        assert!(host
            .state
            .lock()
            .unwrap()
            .error
            .as_deref()
            .unwrap()
            .contains("16 MiB"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn failed_named_writes_back_off_without_blocking_other_stores_and_shutdown_flushes() {
        let root = temp("retry");
        std::fs::create_dir_all(&root).unwrap();
        let a = store_in(&root.join("61"));
        let b = store_in(&root.join("62"));
        let blocked = a.host.state.lock().unwrap().folder.clone().unwrap();
        std::fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        std::fs::write(&blocked, b"blocked").unwrap();
        let hosts = [a.host.clone(), b.host.clone()];
        a.host.store(&sample()[..1]);
        b.host.store(&sample()[..1]);
        assert!(write_stores(&hosts, false).is_err());
        assert_eq!(b.host.load(), sample()[..1]);
        std::fs::remove_file(&blocked).unwrap();
        a.host.store(&sample());
        assert!(write_stores(&hosts, false).is_err());
        assert!(!blocked.exists());
        let key = Path::new("test-shutdown-flush");
        STORES.lock().unwrap().insert(
            key.into(),
            Store {
                host: a.host.clone(),
                jar: a.jar.clone(),
            },
        );
        assert_eq!(flush(), Ok(true));
        STORES.lock().unwrap().remove(key);
        assert_eq!(a.host.load(), sample());
        assert_eq!(write_stores(&hosts, true), Ok(false));
        a.jar.clear();
        assert_eq!(write_stores(&hosts, true), Ok(true));
        assert!(!path_in(&blocked).exists());
        assert_eq!(b.host.load(), sample()[..1]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn named_jars_seal_separately_and_reload_only_persistent_cookies() {
        let dir = temp("named");
        let old = dir.join("isolate-cookies").join("4964");
        let a = store_in(&old);
        let url = "https://example.test/";
        for (name, expires) in [
            (
                "persistent",
                Some(std::time::SystemTime::now() + std::time::Duration::from_secs(600)),
            ),
            ("session", None),
        ] {
            a.jar
                .set(jar::HostCookie {
                    url: url.into(),
                    name: name.into(),
                    value: "secret".into(),
                    domain: None,
                    path: None,
                    secure: true,
                    http_only: true,
                    same_site: SameSite::Strict,
                    expires,
                })
                .unwrap();
        }
        assert_eq!(a.host.write_staged(), Ok(true));
        assert!(host_in(&dir).load().is_empty());
        let roots = crate::partition::Roots {
            storage: dir.clone(),
            cache: dir.join("cache"),
        };
        assert!(roots.open("id").unwrap().cookies().get(None).is_empty());
        let restored = roots.open("Id").unwrap();
        let live = restored.cookies().get(Some(url));
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].name, "persistent");
        assert!(live[0].http_only);
        assert!(!path_in(&old).exists());
        restored.clear_cookies().unwrap();
        assert!(store_in(&dir.join("isolates/4964"))
            .jar
            .get(None)
            .is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_round_trips_every_field() {
        for c in sample() {
            let (k, v) = pack(&c);
            assert_eq!(unpack(&k, &v), Some(c));
        }
        assert_eq!(unpack("x", "too\u{1}few"), None);
        assert_eq!(
            unpack(
                "x",
                "d\u{1}/\u{1}2\u{1}0\u{1}0\u{1}\u{1}1\u{1}2\u{1}3\u{1}v"
            ),
            None,
            "a bad flag"
        );
        assert_eq!(
            unpack("x", "d\u{1}/\u{1}1\u{1}0\u{1}0\u{1}\u{1}\u{1}2\u{1}3\u{1}v"),
            None,
            "no expiry"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn migration_retries_before_a_staged_change_can_replace_a_jar() {
        let root = temp("migration-retry");
        let folder = root.join("isolates/61");
        let old = root.join("isolate-cookies/61");
        let original = sample();
        for dir in [&folder, &old] {
            let h = host_in(dir);
            h.store(&original[..1]);
            h.write_staged().unwrap();
        }
        let h = store_in(&folder).host;
        assert!(h.try_load().is_none());
        h.store(&original[1..]);
        assert!(h.write_staged().is_err());
        assert_eq!(host_in(&folder).load(), original[..1]);
        std::fs::remove_file(path_in(&folder)).unwrap();
        assert!(h.write_staged().unwrap());
        let saved = host_in(&folder).load();
        assert!(original.iter().all(|c| saved.contains(c)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn store_stages_pump_seals_and_a_fresh_host_loads_the_same_jar() {
        let dir = temp("round");
        let h = host_in(&dir);
        h.store(&sample());
        assert!(!path_in(&dir).exists(), "store only stages");
        assert_eq!(h.write_staged(), Ok(true));
        assert_eq!(h.write_staged(), Ok(false), "one write per staged change");
        let raw = std::fs::read(path_in(&dir)).unwrap();
        for needle in ["s3cret-value", "sid", "argon.gl", "entries"] {
            assert!(
                !raw.windows(needle.len()).any(|w| w == needle.as_bytes()),
                "{needle:?} is legible"
            );
        }
        assert_eq!(host_in(&dir).load(), sample());
        h.store(&sample()[..1]);
        h.store(&sample()[1..]);
        h.write_staged().unwrap();
        assert_eq!(host_in(&dir).load(), sample()[1..].to_vec());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn an_unreadable_file_is_an_empty_jar_and_an_error_not_a_failure() {
        let dir = temp("bad");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(path_in(&dir), b"not sealed at all").unwrap();
        let h = host_in(&dir);
        assert!(h.load().is_empty());
        assert!(h.state.lock().unwrap().error.is_some());
        h.store(&sample());
        h.write_staged().unwrap();
        assert_eq!(host_in(&dir).load(), sample());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_file_is_an_empty_jar_and_no_folder_stages_nothing() {
        let dir = temp("none");
        assert!(host_in(&dir).load().is_empty());
        let h = Host {
            named: false,
            state: Mutex::new(State::new(None)),
        };
        h.store(&sample());
        assert_eq!(h.write_staged(), Ok(false));
    }
}
