//! `dirs`: the app's own folders, the user's folders, and the folders the host keeps for itself.
//! Reading a path touches no disk; an own folder is made when a call first lands in it.

#![cfg_attr(not(feature = "fs"), allow(dead_code))]

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Layout {
    pub data: PathBuf,
    pub config: PathBuf,
    pub cache: PathBuf,
    pub logs: PathBuf,
    pub temp: PathBuf,
}

impl Layout {
    /// Everything under the data directory `Builder::data_dir` or `SK_DATA_DIR` names.
    pub fn under(root: &Path) -> Layout {
        Layout {
            data: root.join("data"),
            config: root.join("config"),
            cache: root.join("cache").join("files"),
            logs: root.join("logs"),
            temp: root.join("tmp"),
        }
    }

    pub fn all(&self) -> [&Path; 5] {
        [
            &self.data,
            &self.config,
            &self.cache,
            &self.logs,
            &self.temp,
        ]
    }
}

/// The name the app's storage folder has, so its other folders match it.
fn app_name() -> String {
    #[cfg(feature = "storages")]
    {
        sk_storage::app_folder_name(crate::boot_mode::app_name().as_deref())
    }
    #[cfg(not(feature = "storages"))]
    {
        let picked = std::env::var("SK_APP_NAME")
            .ok()
            .filter(|n| !n.is_empty())
            .or_else(crate::boot_mode::app_name)
            .or_else(|| {
                std::env::current_exe()
                    .ok()?
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let cleaned: String = picked
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                    c
                } else {
                    '-'
                }
            })
            .take(64)
            .collect();
        match cleaned.trim_matches(['-', '.']) {
            "" => "vue-native-app".into(),
            name => name.into(),
        }
    }
}

#[cfg(unix)]
fn absolute_var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn home() -> Option<PathBuf> {
    std::env::home_dir().filter(|p| p.is_absolute())
}

#[cfg(windows)]
fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the returned string is freed with the allocator that made it.
    unsafe {
        let wide = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = wide.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(wide.0.cast()));
        path.filter(|p| p.is_absolute())
    }
}

#[cfg(windows)]
fn platform_layout(name: &str) -> Option<Layout> {
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData};
    let local = known_folder(&FOLDERID_LocalAppData)?.join(name);
    let roaming = known_folder(&FOLDERID_RoamingAppData)?.join(name);
    Some(Layout {
        data: local.join("data"),
        config: roaming.join("config"),
        cache: local.join("cache").join("files"),
        logs: local.join("logs"),
        temp: std::env::temp_dir().join(name),
    })
}

#[cfg(target_os = "macos")]
fn platform_layout(name: &str) -> Option<Layout> {
    let home = home()?;
    let library = home.join("Library");
    let support = library.join("Application Support").join(name);
    let caches = library.join("Caches").join(name);
    // The shared /tmp is never used: another user could have made the name there first.
    let temp = absolute_var("TMPDIR")
        .map(|t| t.join(name))
        .unwrap_or_else(|| caches.join("tmp"));
    Some(Layout {
        data: support.join("data"),
        config: support.join("config"),
        cache: caches.join("files"),
        logs: library.join("Logs").join(name),
        temp,
    })
}

#[cfg(target_os = "linux")]
fn platform_layout(name: &str) -> Option<Layout> {
    let home = home();
    let xdg =
        |var: &str, default: &str| absolute_var(var).or_else(|| Some(home.as_ref()?.join(default)));
    let cache = xdg("XDG_CACHE_HOME", ".cache")?.join(name);
    let temp = absolute_var("XDG_RUNTIME_DIR")
        .map(|r| r.join(name))
        .unwrap_or_else(|| cache.join("tmp"));
    Some(Layout {
        data: xdg("XDG_DATA_HOME", ".local/share")?
            .join(name)
            .join("data"),
        config: xdg("XDG_CONFIG_HOME", ".config")?.join(name),
        cache: cache.join("files"),
        logs: xdg("XDG_STATE_HOME", ".local/state")?
            .join(name)
            .join("logs"),
        temp,
    })
}

/// The app's five folders; `None` without a home or a known-folder answer.
pub(crate) fn layout() -> Option<&'static Layout> {
    LAYOUT
        .get_or_init(|| match crate::embed::data_dir() {
            Some(root) => Some(Layout::under(root)),
            None => platform_layout(&app_name()),
        })
        .as_ref()
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct User {
    pub home: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub desktop: Option<PathBuf>,
}

#[cfg(windows)]
fn user_folders() -> User {
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads};
    User {
        home: home(),
        documents: known_folder(&FOLDERID_Documents),
        downloads: known_folder(&FOLDERID_Downloads),
        desktop: known_folder(&FOLDERID_Desktop),
    }
}

#[cfg(target_os = "macos")]
fn user_folders() -> User {
    let home = home();
    User {
        documents: home.as_ref().map(|h| h.join("Documents")),
        downloads: home.as_ref().map(|h| h.join("Downloads")),
        desktop: home.as_ref().map(|h| h.join("Desktop")),
        home,
    }
}

/// `XDG_<key>_DIR` of `user-dirs.dirs`: `"$HOME/<path>"` or an absolute path. One set to the home
/// folder itself means the folder is off, and `$DOCUMENTS` must not grow into all of home.
#[cfg(any(target_os = "linux", test))]
fn xdg_user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| {
        l.strip_prefix(key)
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    })?;
    let value = line.split_once('=')?.1.trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) if rest.trim_matches('/').is_empty() || !rest.starts_with('/') => return None,
        Some(rest) => home.join(rest.trim_matches('/')),
        None if value.starts_with('/') => PathBuf::from(value.trim_end_matches('/')),
        None => return None,
    };
    (path != home).then_some(path)
}

#[cfg(target_os = "linux")]
fn user_folders() -> User {
    let Some(home) = home() else {
        return User::default();
    };
    let file = absolute_var("XDG_CONFIG_HOME")
        .unwrap_or_else(|| home.join(".config"))
        .join("user-dirs.dirs");
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let dir = |key: &str, fallback: &str| {
        Some(xdg_user_dir(&text, key, &home).unwrap_or_else(|| home.join(fallback)))
    };
    User {
        documents: dir("XDG_DOCUMENTS_DIR", "Documents"),
        downloads: dir("XDG_DOWNLOAD_DIR", "Downloads"),
        desktop: dir("XDG_DESKTOP_DIR", "Desktop"),
        home: Some(home),
    }
}

pub(crate) fn user() -> &'static User {
    USER.get_or_init(user_folders)
}

static LAYOUT: OnceLock<Option<Layout>> = OnceLock::new();
static USER: OnceLock<User> = OnceLock::new();
static HOST: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Takes the app's folders in a process that runs for the app; `false` when this process has
/// already worked out folders of its own.
#[cfg(feature = "fs")]
pub(crate) fn adopt(layout: Option<Layout>, user: User, host: Vec<PathBuf>) -> bool {
    LAYOUT.set(layout).is_ok() && USER.set(user).is_ok() && HOST.set(host).is_ok()
}

/// `$HOME/x`, `$DOCUMENTS` and the rest as a path; `None` for a prefix this system has no folder for.
pub(crate) fn expand(entry: &str) -> Option<PathBuf> {
    let Some(rest) = entry.strip_prefix('$') else {
        return Some(PathBuf::from(entry));
    };
    let (name, tail) = match rest.find(['/', '\\']) {
        Some(at) => (&rest[..at], rest[at + 1..].trim_start_matches(['/', '\\'])),
        None => (rest, ""),
    };
    let user = user();
    let base = match name {
        "HOME" => user.home.clone(),
        "DOCUMENTS" => user.documents.clone(),
        "DOWNLOADS" => user.downloads.clone(),
        "DESKTOP" => user.desktop.clone(),
        _ => None,
    }?;
    Some(if tail.is_empty() {
        base
    } else {
        base.join(tail)
    })
}

/// The folders the host itself writes, as the host computes them.
pub(crate) fn host_roots() -> Vec<PathBuf> {
    if let Some(host) = HOST.get() {
        return host.clone();
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(root) = crate::embed::data_dir() {
        roots.push(root.to_path_buf());
    }
    #[cfg(feature = "storages")]
    {
        roots.push(sk_storage::current_folder());
        if let Some(folder) = sk_storage::cookies::folder() {
            if let Some(profile) = folder.parent() {
                roots.push(profile.to_path_buf());
            }
            roots.push(folder);
        }
        roots.extend(sk_storage::http_cache::folder());
        // A relative HOME makes a relative key folder, which storage then reads from the
        // current folder.
        #[cfg(target_os = "linux")]
        roots.extend(
            sk_storage::crypt::key_folder()
                .ok()
                .and_then(|p| std::path::absolute(p).ok()),
        );
    }
    #[cfg(feature = "webview")]
    roots.push(crate::webview_dir());
    #[cfg(all(feature = "prod", not(feature = "no-interpreter")))]
    roots.extend(crate::bytecode::cache_folder());
    #[cfg(all(feature = "notifications", any(target_os = "macos", windows)))]
    roots.extend(crate::notifications::image::cache::cache_root().ok());
    #[cfg(feature = "native-aot")]
    roots.extend(crate::native_aot::cache::root().ok());
    roots.retain(|p| p.is_absolute());
    roots
}

/// `..` and `.` gone without asking the disk, for deciding which own folder a path is meant for.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub(crate) fn below(path: &Path, root: &Path) -> bool {
    let (p, r): (Vec<_>, Vec<_>) = (path.components().collect(), root.components().collect());
    p.len() >= r.len()
        && p.iter().zip(&r).all(|(a, b)| {
            if cfg!(any(windows, target_os = "macos")) {
                a.as_os_str().to_string_lossy().to_lowercase()
                    == b.as_os_str().to_string_lossy().to_lowercase()
            } else {
                a == b
            }
        })
}

pub(crate) fn prepare(path: &Path, layout: &Layout) -> std::io::Result<()> {
    let path = lexical(path);
    for root in layout.all() {
        if below(&path, root) && std::fs::symlink_metadata(root).is_err() {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(root)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_folder_set_to_home_itself_is_no_folder() {
        let home = Path::new("/home/a");
        let text = "# comment\nXDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\nXDG_DESKTOP_DIR=\"$HOME/\"\nXDG_DOWNLOAD_DIR=\"/srv/dl\"\n";
        assert_eq!(
            xdg_user_dir(text, "XDG_DOCUMENTS_DIR", home),
            Some(home.join("Dokumente"))
        );
        assert_eq!(xdg_user_dir(text, "XDG_DESKTOP_DIR", home), None);
        assert_eq!(
            xdg_user_dir(text, "XDG_DOWNLOAD_DIR", home),
            Some(PathBuf::from("/srv/dl"))
        );
    }
}
