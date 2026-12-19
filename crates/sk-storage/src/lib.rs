//! The bytes half of Web Storage: the `localStorage` file, its folder, optional encryption at rest, and
//! Skathi's `appStorage`. The browser-facing surface and the `StorageHost`
//! trait live in redjs; IndexedDB (feature `indexeddb`) shares this folder and encryption setting.
//!
//! Default folder: `%LOCALAPPDATA%\<app name>\storage` (local, not roaming: DPAPI sealing does not survive
//! roaming). App name, first hit wins: `SK_APP_NAME`, the name given to [`install`], the exe's file stem.
//!
//! Encryption is sticky: a folder that already holds a sealed area keeps that format unless
//! `setStorageFolder(path, { encrypted: false })` says otherwise.
//!
//! Writes replace the whole file by rename; two processes on one folder are last-writer-wins, so give
//! concurrent dev instances different `SK_APP_NAME`s. [`pump`] coalesces writes to one per frame and
//! failed writes retry at most once per second.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sk_runtime::redjs::webapi::storage::{self as api, StorageEntry, StorageHost};
use sk_runtime::redjs::webapi::util::*;
use sk_runtime::{host, host_fn, JsRuntime};

pub mod cookies;
pub mod crypt;
pub mod file;
pub mod folders;
pub mod http_cache;
#[cfg(feature = "indexeddb")]
pub mod idb;
pub mod partition;

pub use folders::{user_folder, KINDS};

#[derive(Default)]
struct State {
    folder: PathBuf,
    encrypted: bool,
    /// Whether the app said which format it wants; makes encryption sticky across restarts.
    encryption_explicit: bool,
    snapshot: Vec<StorageEntry>,
    loaded: bool,
    dirty: bool,
    retry_after: Option<Instant>,
    error: Option<String>,
    retire: Option<PathBuf>,
    damaged: Option<PathBuf>,
}

pub struct FileStorage {
    state: Mutex<State>,
}

fn storage() -> &'static FileStorage {
    static S: OnceLock<FileStorage> = OnceLock::new();
    S.get_or_init(|| FileStorage {
        state: Mutex::new(State::default()),
    })
}

impl FileStorage {
    fn snapshot(&self) -> Option<Vec<StorageEntry>> {
        let state = self.state.lock().unwrap();
        state.loaded.then(|| state.snapshot.clone())
    }

    fn note(&self, st: &mut State, what: String) {
        eprintln!("[storage] {what}");
        st.error = Some(what);
    }

    /// Reads the area from `folder` in whichever format is there; `migrate` when it must be re-written.
    fn read_folder(&self, st: &mut State) -> (Vec<StorageEntry>, bool) {
        let plain = file::plain_path(&st.folder);
        let sealed = file::sealed_path(&st.folder);

        // Sticky encryption: an existing sealed area decides the format.
        if !st.encryption_explicit && !st.encrypted && sealed.exists() {
            eprintln!(
                "[storage] {} is encrypted and nothing asked for plaintext — keeping it encrypted",
                sealed.display()
            );
            st.encrypted = true;
        }

        let (want, other) = if st.encrypted {
            (&sealed, &plain)
        } else {
            (&plain, &sealed)
        };

        match self.read_one(st, want) {
            Some(entries) => (entries, false),
            None => match self.read_one(st, other) {
                Some(entries) => {
                    eprintln!(
                        "[storage] migrating {} into {} ({})",
                        other.display(),
                        want.display(),
                        if st.encrypted {
                            "encrypting"
                        } else {
                            "decrypting"
                        }
                    );
                    st.retire = Some(other.clone());
                    (entries, true)
                }
                None => (Vec::new(), false),
            },
        }
    }

    fn read_one(&self, st: &mut State, path: &Path) -> Option<Vec<StorageEntry>> {
        let sealed = path.extension().is_some_and(|e| e == "sealed");
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                self.note(st, format!("Could not read {}: {e}", path.display()));
                return Some(Vec::new());
            }
        };
        let data = if sealed {
            let Some(provider) = crypt::provider() else {
                self.note(
                    st,
                    "This platform has no localStorage decryption provider".into(),
                );
                return Some(Vec::new());
            };
            file::unseal_bytes(provider, &raw)
        } else {
            Ok(raw)
        };
        let (entries, damaged) = match data {
            Ok(bytes) => file::recover(&bytes),
            Err(_) => (Vec::new(), true),
        };
        if damaged {
            let count = entries.len();
            self.note(st, format!("localStorage was damaged. Recovered {count} entries. The original will be saved before writing."));
            st.damaged = Some(path.to_owned());
        }
        Some(entries)
    }

    fn write_due(&self, st: &mut State, now: Instant) -> Result<bool, String> {
        if st.retry_after.is_some_and(|retry| now < retry) {
            return Ok(false);
        }
        let result = self.write_now(st);
        if result.is_err() {
            st.retry_after = Some(now + Duration::from_secs(1));
        }
        result
    }

    fn write_now(&self, st: &mut State) -> Result<bool, String> {
        if !st.dirty {
            return Ok(false);
        }
        let json = file::encode_utf16(&st.snapshot);
        let (path, bytes) = if st.encrypted {
            let p = crypt::provider()
                .ok_or_else(|| String::from("this platform has no encryption provider"))?;
            (file::sealed_path(&st.folder), file::seal(p, &json)?)
        } else {
            (file::plain_path(&st.folder), json.into_bytes())
        };
        preserve_damaged(st)?;
        file::write_atomic(&path, &bytes)
            .map_err(|e| format!("could not write {}: {e}", path.display()))?;
        retire(st)?;
        st.dirty = false;
        st.retry_after = None;
        st.error = None;
        Ok(true)
    }
}

fn preserve_damaged(st: &mut State) -> Result<(), String> {
    if let Some(path) = &st.damaged {
        file::backup(path).map_err(|e| format!("Could not preserve damaged localStorage: {e}"))?;
        st.damaged = None;
    }
    Ok(())
}

fn retire(st: &mut State) -> Result<(), String> {
    if let Some(old) = &st.retire {
        match std::fs::remove_file(old) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "could not retire migrated {}: {error}",
                    old.display()
                ))
            }
        }
        st.retire = None;
    }
    Ok(())
}

fn widen(entries: &[(String, String)]) -> Vec<StorageEntry> {
    entries
        .iter()
        .map(|(k, v)| (k.as_str().into(), v.as_str().into()))
        .collect()
}

impl StorageHost for FileStorage {
    fn load(&self) -> Vec<(String, String)> {
        api::utf8_snapshot(&self.load_utf16())
    }
    fn store(&self, entries: &[(String, String)]) {
        self.store_utf16(&widen(entries))
    }

    fn load_utf16(&self) -> Vec<StorageEntry> {
        let mut st = self.state.lock().unwrap();
        if st.folder.as_os_str().is_empty() {
            st.folder = default_folder(None);
        }
        let (entries, migrate) = self.read_folder(&mut st);
        st.snapshot = entries.clone();
        st.loaded = true;
        st.dirty = migrate;
        entries
    }

    fn store_utf16(&self, entries: &[StorageEntry]) {
        let mut st = self.state.lock().unwrap();
        st.snapshot = entries.to_vec();
        st.loaded = true;
        st.dirty = true;
    }

    fn describe(&self) -> String {
        let st = self.state.lock().unwrap();
        st.folder.display().to_string()
    }
}

pub fn default_folder(app_name: Option<&str>) -> PathBuf {
    let name = resolve_app_name(app_name);
    match folders::user_folder("LOCALAPPDATA", &name) {
        Ok(p) => p.join("storage"),
        Err(e) => {
            // No known-folder API and no HOME: beside the exe beats no storage.
            eprintln!("[storage] no local app data folder ({e}); falling back beside the exe");
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."))
                .join(format!("{name}-storage"))
        }
    }
}

/// The folder name the app's storage goes under, for other per-app folders to match it.
pub fn app_folder_name(from_embedder: Option<&str>) -> String {
    resolve_app_name(from_embedder)
}

pub(crate) fn resolve_app_name(from_embedder: Option<&str>) -> String {
    let env = std::env::var("SK_APP_NAME").ok();
    let stem = exe_stem().unwrap_or_default();
    pick_app_name(env.as_deref(), from_embedder, &stem)
}

/// The program's file stem; under the dynamic loader `current_exe` is the loader, so `argv[0]` is used.
pub(crate) fn exe_stem() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let program = if cfg!(target_os = "linux") && is_dynamic_loader(&exe) {
        PathBuf::from(std::env::args_os().next()?)
    } else {
        exe
    };
    program
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
}

fn is_dynamic_loader(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            ["ld-linux", "ld64.so", "ld-musl"]
                .iter()
                .any(|p| name.starts_with(p))
        })
}

fn pick_app_name(env: Option<&str>, embedder: Option<&str>, exe_stem: &str) -> String {
    for candidate in [env, embedder, Some(exe_stem)] {
        if let Some(n) = candidate.filter(|n| !n.is_empty()) {
            return sanitize(n);
        }
    }
    sanitize("")
}

fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    let trimmed = cleaned.trim_matches(['-', '.'].as_slice());
    if trimmed.is_empty() {
        String::from("vue-native-app")
    } else {
        trimmed.to_string()
    }
}

/// Points the backend at `folder` (created) and sets encryption; `None` leaves the format as is. Safe at any time.
pub fn set_storage_folder(folder: &Path, encrypted: Option<bool>) -> Result<PathBuf, String> {
    if encrypted == Some(true) && crypt::provider().is_none() {
        return Err(format!(
            "encrypted storage is not available on this platform — refusing to write plaintext \
             into {} after being asked for encryption",
            folder.display()
        ));
    }
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("could not create {}: {e}", folder.display()))?;
    let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let folder = strip_verbatim(&folder);

    let r = relocate(&folder, encrypted);
    // IndexedDB latches its folder at first use; call outside the State lock, its host takes it.
    #[cfg(feature = "indexeddb")]
    idb::storage_changed(&folder, encrypted);
    http_cache::storage_changed(encrypted);
    r.map(|()| folder)
}

fn relocate(folder: &Path, encrypted: Option<bool>) -> Result<(), String> {
    let folder = folder.to_path_buf();
    let s = storage();
    let mut st = s.state.lock().unwrap();
    let same_folder = st.folder == folder;
    let was_encrypted = st.encrypted;
    // `None` keeps the format under the sticky rule.
    let encrypted = match encrypted {
        Some(e) => {
            st.encryption_explicit = true;
            e
        }
        None => was_encrypted || (!st.encryption_explicit && file::sealed_path(&folder).exists()),
    };
    let moved = !same_folder || was_encrypted != encrypted;
    st.folder = folder.clone();
    if moved {
        st.retry_after = None;
    }
    st.encrypted = encrypted;
    st.error = None;
    if moved && st.loaded {
        // Flipping encryption in place retires the old-format file; a move leaves the old one.
        if same_folder && was_encrypted != encrypted {
            st.retire = Some(if was_encrypted {
                file::sealed_path(&folder)
            } else {
                file::plain_path(&folder)
            });
        }
        st.dirty = true;
        s.write_now(&mut st).map_err(|e| {
            st.error = Some(e.clone());
            e
        })?;
    }
    Ok(())
}

/// Where `localStorage` is now; `appStorage.setStorageFolder` can move it.
pub fn current_folder() -> PathBuf {
    let folder = storage().state.lock().unwrap().folder.clone();
    if folder.as_os_str().is_empty() {
        default_folder(embedder_app_name().as_deref())
    } else {
        folder
    }
}

#[cfg_attr(not(feature = "indexeddb"), allow(dead_code))]
fn encryption_intent() -> Option<bool> {
    let st = storage().state.lock().unwrap();
    st.encryption_explicit.then_some(st.encrypted)
}

fn strip_verbatim(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.len() > 2 && rest.as_bytes()[1] == b':' => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

/// Converts an existing localStorage file without loading the backend; the source is removed only
/// after a verified sealed file exists.
pub fn encrypt_local_storage_at(folder: &Path) -> Result<bool, String> {
    let provider =
        crypt::provider().ok_or("localStorage encryption is unavailable on this platform")?;
    encrypt_local_storage_with(folder, provider)
}

/// Move plaintext into the encrypted envelope before startup. The normal load handles recovery.
pub fn prepare_encrypted_local_storage(folder: &Path) -> Result<(), String> {
    let provider =
        crypt::provider().ok_or("localStorage encryption is unavailable on this platform")?;
    if file::plain_path(folder)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        migrate_local_storage(folder, provider, false)?;
    }
    Ok(())
}

fn encrypt_local_storage_with(
    folder: &Path,
    provider: &dyn crypt::SecretProvider,
) -> Result<bool, String> {
    migrate_local_storage(folder, provider, true)
}

fn migrate_local_storage(
    folder: &Path,
    provider: &dyn crypt::SecretProvider,
    validate_source: bool,
) -> Result<bool, String> {
    if !folder.is_absolute() {
        return Err("localStorage encryption requires an absolute profile directory".into());
    }
    let plain = file::plain_path(folder);
    let sealed = file::sealed_path(folder);
    let mut changed = false;
    match std::fs::read(&sealed) {
        Ok(bytes) => {
            file::decode_utf16(&file::unseal(provider, &bytes)?)
                .map_err(|e| format!("verifying {}: {e}", sealed.display()))?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let source = match std::fs::read(&plain) {
                Ok(source) => source,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(format!("reading {}: {error}", plain.display())),
            };
            if validate_source {
                let text = std::str::from_utf8(&source).map_err(|e| e.to_string())?;
                file::decode_utf16(text)?;
            }
            let bytes = file::seal_bytes(provider, &source)?;
            file::write_atomic(&sealed, &bytes)
                .map_err(|e| format!("sealing {}: {e}", plain.display()))?;
            let written = std::fs::read(&sealed)
                .map_err(|e| format!("verifying {}: {e}", sealed.display()))?;
            if file::unseal_bytes(provider, &written)? != source {
                return Err(
                    "encrypted localStorage did not round-trip; keeping plaintext source".into(),
                );
            }
            changed = true;
        }
        Err(error) => return Err(format!("reading {}: {error}", sealed.display())),
    }
    match std::fs::remove_file(&plain) {
        Ok(()) => changed = true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "could not retire plaintext {}: {error}",
                plain.display()
            ))
        }
    }
    Ok(changed)
}

pub fn flush() -> Result<bool, String> {
    let s = storage();
    let mut st = s.state.lock().unwrap();
    let r = s.write_now(&mut st);
    if let Err(e) = &r {
        st.error = Some(e.clone());
    }
    r
}

pub fn pump() {
    cookies::pump();
    let s = storage();
    let mut st = s.state.lock().unwrap();
    if !st.dirty {
        return;
    }
    if let Err(e) = s.write_due(&mut st, Instant::now()) {
        if st.error.as_deref() != Some(e.as_str()) {
            eprintln!("[storage] {e}");
        }
        st.error = Some(e);
    }
    if let Some(retry) = st.retry_after.filter(|_| st.dirty) {
        sk_runtime::frames::wake_at(retry);
    }
}

pub(crate) fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

unsafe fn fail(g: *mut c_void, what: &str, e: &str) -> u64 {
    unsafe { host::throw(g, "TypeError", &format!("appStorage.{what}: {e}")) }
}

unsafe fn path_value(g: *mut c_void, p: &Path) -> u64 {
    unsafe { js_string(g, &p.display().to_string()) }
}

host_fn!(fn get_user_folder(g, args) {
    unsafe {
        let kind = host::string_arg(g, args.arg(0).0).unwrap_or_default();
        let sub = host::string_arg(g, args.arg(1).0).unwrap_or_default();
        match folders::user_folder(&kind, &sub) {
            Ok(p) => path_value(g, &p),
            Err(e) => fail(g, "getUserFolder", &e),
        }
    }
});

// Points `localStorage` (and IndexedDB, before its first use) at `path`. No `encrypted` keeps the
// current format, never "plaintext": a folder change must not silently decrypt.
host_fn!(fn set_storage_folder_fn(g, args) {
    unsafe {
        let path = host::string_arg(g, args.arg(0).0).unwrap_or_default();
        let options = args.arg(1).0;
        let said = if is_cell(options) { get(g, options, "encrypted") } else { UNDEF };
        let encrypted = (said != UNDEF).then(|| host::truthy(g, said));
        if path.trim().is_empty() {
            return fail(g, "setStorageFolder", "setStorageFolder needs a path");
        }
        match set_storage_folder(Path::new(&path), encrypted) {
            Ok(p) => path_value(g, &p),
            Err(e) => fail(g, "setStorageFolder", &e),
        }
    }
});

host_fn!(fn info_fn(g, _args) {
    unsafe { host::to_js(g, &info()) }
});

host_fn!(fn kinds_fn(g, _args) {
    unsafe { host::to_js(g, &info()["kinds"]) }
});

host_fn!(fn folder_fn(g, _args) {
    unsafe { host::to_js(g, &info()["folder"]) }
});

host_fn!(fn encrypted_fn(g, _args) {
    unsafe { host::to_js(g, &info()["encrypted"]) }
});

host_fn!(fn flush_fn(g, _args) {
    unsafe {
        match flush() {
            Ok(wrote) => enc_bool(wrote),
            Err(e) => fail(g, "flush", &e),
        }
    }
});

fn info() -> serde_json::Value {
    serde_json::from_str(&info_json()).unwrap_or_default()
}

fn info_json() -> String {
    let st = storage().state.lock().unwrap();
    let folder = if st.folder.as_os_str().is_empty() {
        default_folder(embedder_app_name().as_deref())
    } else {
        st.folder.clone()
    };
    let path = if st.encrypted {
        file::sealed_path(&folder)
    } else {
        file::plain_path(&folder)
    };
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let provider = crypt::provider().map(|p| p.name()).unwrap_or("");
    #[cfg(feature = "indexeddb")]
    let indexed_db = idb::info_json(&folder);
    #[cfg(not(feature = "indexeddb"))]
    let indexed_db = "null";
    let cookie_jar = cookies::info_json();
    let json = format!(
        "{{\"folder\":\"{}\",\"file\":\"{}\",\"encrypted\":{},\"bytes\":{},\"loaded\":{},\
          \"pending\":{},\"provider\":\"{}\",\"kinds\":[{}],\"error\":{},\"indexedDB\":{},\"cookies\":{}}}",
        json_escape(&folder.display().to_string()),
        json_escape(&path.display().to_string()),
        st.encrypted,
        bytes,
        st.loaded,
        st.dirty,
        json_escape(provider),
        KINDS.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(","),
        match &st.error {
            Some(e) => format!("\"{}\"", json_escape(e)),
            None => String::from("null"),
        },
        indexed_db,
        cookie_jar,
    );
    json
}

static APP_NAME: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn embedder_app_name() -> Option<String> {
    APP_NAME.lock().unwrap().clone()
}

/// Includes the last synchronous store even while persistence is pending.
pub fn inspect_local(
    context: &sk_runtime::redjs::api::Context,
    action: api::StorageAction,
) -> Option<Result<Vec<StorageEntry>, &'static str>> {
    if matches!(action, api::StorageAction::List) && api::has_unscoped_storage(context) {
        if let Some(entries) = storage().snapshot() {
            return Some(Ok(entries));
        }
    }
    api::inspect_area(context, true, action)
}

/// Installs the backend into redjs and registers the extension surface. Call before any app code: the
/// area loads lazily, and a late install would hand the app an empty `localStorage`.
pub fn install(rt: &JsRuntime, app_name: Option<String>) {
    *APP_NAME.lock().unwrap() = app_name.clone();
    {
        let mut st = storage().state.lock().unwrap();
        if st.folder.as_os_str().is_empty() {
            st.folder = default_folder(app_name.as_deref());
        }
    }
    api::set_host(storage());
    cookies::install(current_folder());
    #[cfg(feature = "indexeddb")]
    idb::install();
    unsafe {
        let g = rt.raw();
        let obj = host::install_object(g, "__SK_STORAGE__", UNDEF);
        host::getter(g, obj, "kinds", kinds_fn);
        host::getter(g, obj, "folder", folder_fn);
        host::getter(g, obj, "encrypted", encrypted_fn);
        host::method(g, obj, "getUserFolder", 1, get_user_folder);
        host::method(g, obj, "setStorageFolder", 1, set_storage_folder_fn);
        host::method(g, obj, "info", 0, info_fn);
        host::method(g, obj, "flush", 0, flush_fn);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspection_reads_pending_writes_without_persistence() {
        let host = FileStorage {
            state: Mutex::new(State::default()),
        };
        assert!(host.snapshot().is_none());
        let entries = widen(&[("key".into(), "pending".into())]);
        host.store_utf16(&entries);
        assert_eq!(host.snapshot().unwrap(), entries);
        assert!(host.state.lock().unwrap().dirty);
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_sealed_write_or_plaintext_retirement_keeps_the_snapshot_pending() {
        use std::os::windows::fs::OpenOptionsExt;
        let base = std::env::temp_dir().join(format!(
            "sk-sealed-retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let entries = vec![("preference".to_string(), "preserved".to_string())];
        let plain = file::plain_path(&base);
        let sealed = file::sealed_path(&base);
        std::fs::write(&plain, file::encode(&entries)).unwrap();
        let backend = FileStorage {
            state: Mutex::new(State::default()),
        };
        let mut state = State {
            folder: base.clone(),
            encrypted: true,
            loaded: true,
            dirty: true,
            snapshot: widen(&entries),
            retire: Some(plain.clone()),
            ..State::default()
        };
        std::fs::create_dir(&sealed).unwrap();
        let now = Instant::now();
        assert!(backend.write_due(&mut state, now).is_err());
        assert!(state.dirty && plain.exists());
        std::fs::remove_dir(&sealed).unwrap();
        assert!(!backend
            .write_due(&mut state, now + Duration::from_millis(500))
            .unwrap());
        assert!(!sealed.exists());
        let locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&plain)
            .unwrap();
        assert!(backend
            .write_due(&mut state, now + Duration::from_secs(1))
            .is_err());
        assert!(state.dirty && state.retire.is_some() && plain.exists());
        drop(locked);
        assert!(!backend
            .write_due(&mut state, now + Duration::from_millis(1500))
            .unwrap());
        assert!(plain.exists());
        assert!(backend.write_now(&mut state).unwrap());
        assert!(
            !state.dirty
                && state.retry_after.is_none()
                && state.retire.is_none()
                && !plain.exists()
        );
        let bytes = std::fs::read(&sealed).unwrap();
        assert_eq!(
            file::decode(&file::unseal(crypt::provider().unwrap(), &bytes).unwrap()).unwrap(),
            entries
        );
        std::fs::remove_file(sealed).unwrap();
        std::fs::remove_dir(base).unwrap();
    }

    #[test]
    fn startup_encryption_preserves_values_and_retires_plaintext_only_after_verification() {
        struct Protector;
        impl crypt::SecretProvider for Protector {
            fn name(&self) -> &'static str {
                "test envelope"
            }
            fn id(&self) -> u8 {
                98
            }
            fn protect(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
                Ok(bytes.iter().map(|byte| byte ^ 0x5a).collect())
            }
            fn unprotect(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
                self.protect(bytes)
            }
        }
        let base = std::env::temp_dir().join(format!(
            "sk-encrypt-startup-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();
        let entries = vec![
            ("settings".into(), "private value π".into()),
            (vec![0xd800].into(), vec![0xdc00, 0xd800].into()),
        ];
        std::fs::write(file::plain_path(&base), file::encode_utf16(&entries)).unwrap();
        assert!(encrypt_local_storage_with(&base, &Protector).unwrap());
        assert!(!file::plain_path(&base).exists());
        let sealed = std::fs::read(file::sealed_path(&base)).unwrap();
        assert_eq!(
            file::decode_utf16(&file::unseal(&Protector, &sealed).unwrap()).unwrap(),
            entries
        );
        assert!(!sealed
            .windows(b"private value".len())
            .any(|bytes| bytes == b"private value"));
        assert!(!encrypt_local_storage_with(&base, &Protector).unwrap());
        std::fs::write(
            file::plain_path(&base),
            file::encode(&[("stale".into(), "old".into())]),
        )
        .unwrap();
        assert!(encrypt_local_storage_with(&base, &Protector).unwrap());
        assert_eq!(std::fs::read(file::sealed_path(&base)).unwrap(), sealed);
        std::fs::write(file::plain_path(&base), file::encode_utf16(&entries)).unwrap();
        std::fs::write(file::sealed_path(&base), b"broken ciphertext").unwrap();
        assert!(encrypt_local_storage_with(&base, &Protector).is_err());
        assert!(file::plain_path(&base).is_file());
        std::fs::remove_file(file::plain_path(&base)).unwrap();
        std::fs::remove_file(file::sealed_path(&base)).unwrap();
        std::fs::write(file::plain_path(&base), b"broken json").unwrap();
        assert!(encrypt_local_storage_with(&base, &Protector).is_err());
        assert_eq!(
            std::fs::read(file::plain_path(&base)).unwrap(),
            b"broken json"
        );
        assert!(!file::sealed_path(&base).exists());
        std::fs::remove_file(file::plain_path(&base)).unwrap();
        std::fs::remove_dir(base).unwrap();
    }

    #[test]
    fn an_app_name_becomes_a_folder_name_that_windows_will_accept() {
        assert_eq!(sanitize("hello"), "hello");
        assert_eq!(sanitize("skathi — hello"), "skathi---hello");
        assert_eq!(sanitize("a/b\\c:d"), "a-b-c-d");
        assert_eq!(sanitize("My App 1.0"), "My-App-1.0");
        assert_eq!(sanitize(""), "vue-native-app");
        assert_eq!(sanitize("///"), "vue-native-app");
        assert_eq!(sanitize(".hidden."), "hidden");
        assert_eq!(sanitize(&"x".repeat(200)).len(), 64);
    }

    #[test]
    fn the_default_folder_is_local_app_data_and_ends_in_storage() {
        let p = default_folder(Some("unit-test-app"));
        assert!(p.is_absolute(), "{p:?}");
        assert!(p.ends_with("storage"), "{p:?}");
        assert!(
            p.to_string_lossy().contains("unit-test-app"),
            "the app name has to be in the path: {p:?}"
        );
        if cfg!(target_os = "windows") {
            let local = folders::user_folder("LOCALAPPDATA", "").unwrap();
            assert!(p.starts_with(&local), "{p:?} is not under {local:?}");
        }
    }

    #[test]
    fn json_escaping_survives_a_windows_path_and_a_quote() {
        assert_eq!(json_escape(r"C:\Users\x"), r"C:\\Users\\x");
        assert_eq!(json_escape("say \"hi\""), "say \\\"hi\\\"");
        assert_eq!(json_escape("a\nb"), "a\\nb");
        assert_eq!(json_escape("\u{1}"), "\\u0001");
    }

    #[test]
    fn app_storage_answers_paths_info_and_type_errors() {
        let out = sk_runtime::testing::on_js_thread(|| {
            sk_runtime::JsRuntime::with(|rt| {
                install(rt, Some("sk-storage-js-test".into()));
                let src = "const s = __SK_STORAGE__; const r = [typeof s.folder, s.kinds.length > 0, typeof s.encrypted, typeof s.info().bytes, \
                           s.info().kinds.join() === s.kinds.join()]; \
                           try { s.getUserFolder('nope'); } catch (e) { r.push(e instanceof TypeError); } \
                           try { s.setStorageFolder('  '); } catch (e) { r.push(e instanceof TypeError); } \
                           r.push(typeof s.flush()); r.join('|')";
                rt.ctx()
                    .eval(src)
                    .and_then(|v| rt.ctx().to_rust_string(v))
                    .unwrap_or_else(|_| "<threw>".into())
            })
        });
        assert_eq!(out, "string|true|boolean|number|true|true|true|boolean");
    }

    struct Temp(PathBuf);
    impl Temp {
        fn new(tag: &str) -> Temp {
            let p = std::env::temp_dir().join(format!("sk-storage-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            Temp(p)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static L: Mutex<()> = Mutex::new(());
        L.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn cold() {
        let mut st = storage().state.lock().unwrap();
        *st = State::default();
    }

    fn cycle(folder: &Path, encrypted: bool, entries: &[(String, String)]) {
        set_storage_folder(folder, Some(encrypted)).expect("set folder");
        let _ = storage().load();
        storage().store(entries);
        flush().expect("flush");
    }

    fn read_back(folder: &Path, encrypted: bool) -> Vec<(String, String)> {
        cold();
        set_storage_folder(folder, Some(encrypted)).expect("set folder");
        storage().load()
    }

    fn read_back_unconfigured(folder: &Path) -> Vec<(String, String)> {
        cold();
        storage().state.lock().unwrap().folder = folder.to_path_buf();
        storage().load()
    }

    #[test]
    fn invalid_utf8_is_recoverable_in_both_backends() {
        let _g = serial();
        let t = Temp::new("unreadable");
        std::fs::create_dir_all(&t.0).unwrap();
        std::fs::write(file::plain_path(&t.0), [0xff]).unwrap();
        assert!(partition::Local::open(t.0.clone(), Some(false))
            .unwrap()
            .area
            .keys()
            .is_empty());
        assert!(read_back(&t.0, false).is_empty());
        let next = vec![("key".into(), "new".into())];
        storage().store(&next);
        flush().unwrap();
        assert_eq!(read_back(&t.0, false), next);
        assert_eq!(
            std::fs::read(file::plain_path(&t.0).with_added_extension("corrupt")).unwrap(),
            [0xff]
        );
    }

    #[test]
    fn an_area_survives_a_restart_of_the_backend() {
        let _g = serial();
        let t = Temp::new("persist");
        let entries = vec![("theme".to_string(), "dark".to_string())];
        cycle(&t.0, false, &entries);
        assert!(file::plain_path(&t.0).exists(), "the file was written");
        assert_eq!(read_back(&t.0, false), entries);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn an_encrypted_area_round_trips_and_the_bytes_on_disk_are_not_plaintext() {
        let _g = serial();
        let t = Temp::new("sealed");
        let entries = vec![("token".to_string(), "s3cr3t-value".to_string())];
        cold();
        cycle(&t.0, true, &entries);
        let path = file::sealed_path(&t.0);
        assert!(path.exists(), "the sealed file was written");
        assert!(
            !file::plain_path(&t.0).exists(),
            "no plaintext file alongside it"
        );
        let raw = std::fs::read(&path).unwrap();
        assert!(
            !raw.windows(12).any(|w| w == b"s3cr3t-value"),
            "the secret is legible on disk"
        );
        assert_eq!(read_back(&t.0, true), entries);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn turning_encryption_on_migrates_the_existing_plaintext_area() {
        let _g = serial();
        let t = Temp::new("migrate");
        let entries = vec![("keep".to_string(), "me".to_string())];
        cold();
        cycle(&t.0, false, &entries);
        assert!(file::plain_path(&t.0).exists());

        assert_eq!(read_back(&t.0, true), entries, "the data came across");
        assert!(
            flush().expect("the migration write"),
            "the migration owes a write"
        );
        assert!(file::sealed_path(&t.0).exists(), "sealed file written");
        assert!(
            !file::plain_path(&t.0).exists(),
            "the plaintext copy must not be left behind next to the encrypted one"
        );
        assert_eq!(read_back(&t.0, true), entries);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn flipping_encryption_while_the_area_is_live_also_retires_the_old_file() {
        let _g = serial();
        let t = Temp::new("flip");
        let entries = vec![("k".to_string(), "v".to_string())];
        cold();
        cycle(&t.0, false, &entries);
        set_storage_folder(&t.0, Some(true)).expect("flip to encrypted");
        assert!(file::sealed_path(&t.0).exists());
        assert!(
            !file::plain_path(&t.0).exists(),
            "the plaintext copy is retired"
        );
        assert_eq!(read_back(&t.0, true), entries);
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn a_restart_that_says_nothing_keeps_an_encrypted_area_encrypted() {
        let _g = serial();
        let t = Temp::new("sticky");
        let entries = vec![("secret".to_string(), "value".to_string())];
        cold();
        cycle(&t.0, true, &entries);
        assert!(file::sealed_path(&t.0).exists());

        assert_eq!(read_back_unconfigured(&t.0), entries, "the data came back");
        assert!(
            storage().state.lock().unwrap().encrypted,
            "and it is still encrypted"
        );
        assert!(flush().is_ok());
        assert!(
            !file::plain_path(&t.0).exists(),
            "nothing was written in plaintext"
        );
        assert!(file::sealed_path(&t.0).exists());

        assert_eq!(read_back(&t.0, false), entries);
        assert!(flush().expect("the decryption write"));
        assert!(file::plain_path(&t.0).exists());
        assert!(
            !file::sealed_path(&t.0).exists(),
            "the sealed copy is retired"
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn a_folder_change_that_says_nothing_about_encryption_keeps_the_format() {
        let _g = serial();
        let a = Temp::new("keep-a");
        let b = Temp::new("keep-b");
        let entries = vec![("secret".to_string(), "value".to_string())];
        cold();
        cycle(&a.0, true, &entries);

        set_storage_folder(&a.0, None).expect("same folder");
        assert!(storage().state.lock().unwrap().encrypted);
        assert!(file::sealed_path(&a.0).exists());
        assert!(!file::plain_path(&a.0).exists(), "nothing was decrypted");

        set_storage_folder(&b.0, None).expect("move");
        assert!(file::sealed_path(&b.0).exists());
        assert!(!file::plain_path(&b.0).exists(), "the move did not decrypt");

        cold();
        set_storage_folder(&b.0, None).expect("cold, unsaid");
        assert_eq!(storage().load(), entries);
        let st = storage().state.lock().unwrap();
        assert!(st.encrypted, "the sealed area kept its format");
        assert!(
            !st.encryption_explicit,
            "and nothing was recorded as the app's choice"
        );
    }

    #[test]
    fn a_folder_change_that_says_nothing_keeps_an_explicit_plaintext_choice() {
        let _g = serial();
        let t = Temp::new("keep-plain");
        let entries = vec![("k".to_string(), "v".to_string())];
        cold();
        cycle(&t.0, false, &entries);
        set_storage_folder(&t.0, None).expect("same folder");
        let st = storage().state.lock().unwrap();
        assert!(!st.encrypted && st.encryption_explicit);
        drop(st);
        assert!(file::plain_path(&t.0).exists());
        assert!(!file::sealed_path(&t.0).exists());
    }

    #[test]
    fn a_corrupt_file_is_an_empty_area_and_a_recorded_error_not_a_panic() {
        let _g = serial();
        let t = Temp::new("corrupt");
        std::fs::create_dir_all(&t.0).unwrap();
        std::fs::write(file::plain_path(&t.0), b"{ this is not our file").unwrap();
        assert_eq!(read_back(&t.0, false), Vec::<(String, String)>::new());
        assert!(
            storage().state.lock().unwrap().error.is_some(),
            "the failure has to be visible in info()"
        );
    }

    #[test]
    fn failed_backup_preserves_the_original_and_retries_before_replacement() {
        let _g = serial();
        let t = Temp::new("recover");
        std::fs::create_dir_all(&t.0).unwrap();
        let path = file::plain_path(&t.0);
        let backup = path.with_added_extension("corrupt");
        let broken = br#"{"entries":[["a","1"],["bad","\u+123"],["z","2"]]}"#;
        std::fs::write(&path, broken).unwrap();
        let mut entries = read_back(&t.0, false);
        assert_eq!(
            entries,
            [("a".into(), "1".into()), ("z".into(), "2".into())]
        );
        assert!(!backup.exists());
        std::fs::create_dir(&backup).unwrap();
        entries.push(("new".into(), "3".into()));
        storage().store(&entries);
        assert!(flush().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), broken);
        std::fs::remove_dir(&backup).unwrap();
        flush().unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), broken);
        assert_eq!(read_back(&t.0, false), entries);
        std::fs::write(&path, []).unwrap();
        assert!(read_back(&t.0, false).is_empty());
        storage().store(&entries);
        flush().unwrap();
        assert!(std::fs::read(&backup).unwrap().is_empty());
        assert_eq!(read_back(&t.0, false), entries);
    }

    #[test]
    fn moving_the_folder_after_the_area_is_live_takes_the_data_with_it() {
        let _g = serial();
        let a = Temp::new("move-a");
        let b = Temp::new("move-b");
        let entries = vec![("k".to_string(), "v".to_string())];
        cold();
        cycle(&a.0, false, &entries);
        set_storage_folder(&b.0, Some(false)).expect("move");
        assert_eq!(read_back(&b.0, false), entries);
        assert!(
            file::plain_path(&a.0).exists(),
            "the old folder is left alone"
        );
    }

    #[test]
    fn a_folder_that_cannot_be_written_reports_rather_than_pretending() {
        let _g = serial();
        let t = Temp::new("blocked");
        std::fs::create_dir_all(&t.0).unwrap();
        let blocked = t.0.join("not-a-dir");
        std::fs::write(&blocked, b"x").unwrap();
        assert!(set_storage_folder(&blocked, Some(false)).is_err());
    }

    #[test]
    fn startup_preserves_the_original_for_recovery_inside_the_seal() {
        let p = crypt::envelope::FixedKey::new(8);
        let t = Temp::new("recover-startup");
        std::fs::create_dir_all(&t.0).unwrap();
        let base = std::fs::canonicalize(&t.0).unwrap();
        let raw = b"{\"entries\":[[\"kept\",\"value\"],[\"bad\",\"\xff";
        std::fs::write(file::plain_path(&base), raw).unwrap();
        assert!(migrate_local_storage(&base, &p, false).unwrap());
        assert!(!file::plain_path(&base).exists());
        let sealed = std::fs::read(file::sealed_path(&base)).unwrap();
        let plain = file::unseal_bytes(&p, &sealed).unwrap();
        assert_eq!(plain, raw);
        assert_eq!(
            file::recover(&plain),
            (vec![("kept".into(), "value".into())], true)
        );
    }

    #[test]
    fn startup_encryption_under_the_keychain_envelope_round_trips() {
        let p = crypt::envelope::FixedKey::new(8);
        let t = Temp::new("envelope-startup");
        std::fs::create_dir_all(&t.0).unwrap();
        let base = std::fs::canonicalize(&t.0).unwrap();
        let entries = vec![("session".to_string(), "private-token".to_string())];
        std::fs::write(file::plain_path(&base), file::encode(&entries)).unwrap();
        assert!(encrypt_local_storage_with(&base, &p).unwrap());
        assert!(!file::plain_path(&base).exists());
        let sealed = std::fs::read(file::sealed_path(&base)).unwrap();
        assert_eq!(&sealed[..8], b"VNSTOR\x01\x02");
        assert!(!sealed.windows(13).any(|w| w == b"private-token"));
        assert_eq!(
            file::decode(&file::unseal(&p, &sealed).unwrap()).unwrap(),
            entries
        );
        let other = crypt::envelope::FixedKey::new(9);
        assert!(encrypt_local_storage_with(&base, &other).is_err());
        assert_eq!(std::fs::read(file::sealed_path(&base)).unwrap(), sealed);
    }

    #[test]
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    fn asking_for_encryption_without_a_provider_is_refused_not_silently_plaintext() {
        let _g = serial();
        let t = Temp::new("no-provider");
        assert!(set_storage_folder(&t.0, Some(true)).is_err());
    }
}
