use crate::json::{self, Json};
use std::collections::HashSet;
use std::fs;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pointer {
    slot: PathBuf,
    pid: u32,
    app_id: String,
    role: String,
}

fn directory() -> PathBuf {
    std::env::temp_dir().join("skathi").join("targets")
}

pub(super) fn role() -> &'static str {
    if crate::inspector::is_devtools_host() {
        "inspector"
    } else {
        "app"
    }
}

pub(super) fn publish() {
    if role() == "inspector" {
        return;
    }
    let pointer = Pointer {
        slot: std::path::absolute(crate::slot::dir()).unwrap_or_else(|_| crate::slot::dir()),
        pid: std::process::id(),
        app_id: crate::embed::desktop_id()
            .or_else(|| sk_desktop::launch::identity().map(|i| i.id.clone()))
            .or_else(crate::boot_mode::app_name)
            .unwrap_or_default(),
        role: role().into(),
    };
    if let Err(e) = write(&directory(), &pointer) {
        eprintln!("[devtools] could not publish target: {e}");
    }
}

fn write(dir: &Path, pointer: &Pointer) -> std::io::Result<()> {
    if pointer.role != "app" {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", pointer.pid));
    let temp = path.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(pointer)?)?;
    fs::rename(temp, path)
}

pub(crate) fn remove() {
    let _ = fs::remove_file(directory().join(format!("{}.json", std::process::id())));
}

fn read_pointers(dir: &Path) -> Vec<Pointer> {
    let mut pointers = Vec::new();
    let Ok(files) = fs::read_dir(dir) else {
        return pointers;
    };
    for entry in files.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(p) = fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Pointer>(&b).ok())
        else {
            continue;
        };
        if path != dir.join(format!("{}.json", p.pid)) || p.role != "app" {
            continue;
        }
        if !crate::slot::pid_alive(p.pid) {
            let _ = fs::remove_file(path);
            continue;
        }
        pointers.push(p);
    }
    pointers
}

fn read_target(dir: &Path, pointer: Option<&Pointer>, seen: &mut HashSet<u32>) -> Option<Json> {
    let text = std::fs::read_to_string(dir.join("devtools.json")).ok()?;
    let doc = json::parse(&text)?;
    let port = doc.get("port").and_then(Json::as_f64)? as u16;
    let token = doc.get("token").and_then(Json::as_str)?.to_string();
    let pid = doc.get("pid").and_then(Json::as_f64).unwrap_or(0.0);
    if doc.get("role").and_then(Json::as_str) == Some("inspector")
        || dir.starts_with(std::env::temp_dir().join("skathi").join("devtools"))
    {
        return None;
    }
    let pid = pid as u32;
    if pid == 0
        || pointer.is_some_and(|p| p.pid != pid)
        || !crate::slot::pid_alive(pid)
        || !seen.insert(pid)
    {
        return None;
    }
    let alive = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        std::time::Duration::from_millis(150),
    )
    .is_ok();
    Some(Json::obj(vec![
        (
            "slot",
            Json::s(dir.file_name().map_or_else(
                || dir.display().to_string(),
                |n| n.to_string_lossy().to_string(),
            )),
        ),
        ("dir", Json::s(dir.display().to_string())),
        ("port", Json::n(f64::from(port))),
        ("pid", Json::n(pid)),
        ("appId", Json::s(pointer.map_or("", |p| p.app_id.as_str()))),
        ("role", Json::s("app")),
        ("token", Json::s(token)),
        ("alive", Json::Bool(alive)),
        ("self", Json::Bool(pid == std::process::id())),
    ]))
}

/// Where handshakes may live: beside our own dist, the e2e slot pool, and each packaged app's
/// instance directories (see `crate::slot`).
fn scan_roots() -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    let own = crate::slot::path("devtools.json");
    if let Some(parent) = own.parent().and_then(|d| d.parent()) {
        roots.push(parent.to_path_buf());
        if let Some(packages) = parent.parent() {
            roots.push(packages.join("test").join(".sk-test").join("slots"));
        }
    }
    if let Ok(apps) = std::fs::read_dir(crate::slot::apps_root()) {
        for app in apps.flatten() {
            let path = app.path();
            if path.is_dir() && !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    roots
}

pub(super) fn collect_targets_json() -> String {
    let preferred = crate::inspector::mode()
        .and_then(|m| m.target.clone())
        .or_else(|| std::env::var("SK_DEVTOOLS_TARGET").ok())
        .unwrap_or_default();
    let pointers = read_pointers(&directory());
    let mut seen = HashSet::new();
    let mut targets: Vec<_> = pointers
        .iter()
        .filter_map(|p| read_target(&p.slot, Some(p), &mut seen))
        .collect();
    let mut dirs: Vec<std::path::PathBuf> = Vec::new();
    if !preferred.is_empty() {
        dirs.push(std::path::PathBuf::from(&preferred));
    }
    for root in scan_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("devtools.json").is_file() && !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    targets.extend(
        dirs.iter()
            .filter(|d| !pointers.iter().any(|p| p.slot == **d))
            .filter_map(|d| read_target(d, None, &mut seen)),
    );
    targets
        .sort_by_key(|target| target.get("dir").and_then(Json::as_str) != Some(preferred.as_str()));
    Json::obj(vec![
        (
            "preferred",
            if preferred.is_empty() {
                Json::Null
            } else {
                Json::s(preferred)
            },
        ),
        (
            "self",
            Json::obj(vec![
                ("pid", Json::n(std::process::id() as f64)),
                ("dir", Json::s(crate::slot::dir().display().to_string())),
            ]),
        ),
        ("targets", Json::arr(targets)),
    ])
    .to_json()
}

#[test]
fn discovery_excludes_inspectors_and_prunes_dead_pids() {
    let dir = crate::slot::for_tests().join("target-pointers");
    let mut p = Pointer {
        slot: dir.join("slot"),
        pid: std::process::id(),
        app_id: "example".into(),
        role: "inspector".into(),
    };
    write(&dir, &p).unwrap();
    assert!(read_pointers(&dir).is_empty());
    p.role = "app".into();
    write(&dir, &p).unwrap();
    let loaded = read_pointers(&dir);
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].slot, p.slot);
    assert_eq!(loaded[0].app_id, p.app_id);
    let path = dir.join(format!("{}.json", p.pid));
    fs::remove_file(path).unwrap();
    p.pid = u32::MAX;
    write(&dir, &p).unwrap();
    assert!(read_pointers(&dir).is_empty());
    assert!(!dir.join(format!("{}.json", p.pid)).exists());
    crate::slot::tidy_tests(&dir);
}
