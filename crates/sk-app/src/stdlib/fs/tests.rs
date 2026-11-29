use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::access::{Check, Grants, Resolved};
use super::dirs::Layout;
use super::error::{Access, Failure};
use super::ops::{self, Payload, WriteOptions};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sk-app-fs-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(crate::permissions::canonical(&dir).unwrap())
    }

    fn dir(&self, name: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn grants(read: &[&Path], write: &[&Path]) -> Grants {
    Grants {
        own: Vec::new(),
        host: Vec::new(),
        read: read.iter().map(|p| p.to_path_buf()).collect(),
        write: write.iter().map(|p| p.to_path_buf()).collect(),
        embedded: false,
    }
}

fn check(grants: &Grants) -> Check<'_> {
    Check::new("fs.test", grants)
}

fn reach(grants: &Grants, path: &Path, access: Access) -> Result<Resolved, Failure> {
    let c = check(grants);
    let path = c.path(&path.to_string_lossy())?;
    c.target(&path, access)
}

fn code<T>(r: Result<T, Failure>) -> Option<&'static str> {
    r.err().map(|f| f.code.unwrap_or(f.name))
}

/// Links need a privilege on Windows that a test run may not have; such a test then checks nothing.
fn link(target: &Path, at: &Path) -> bool {
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    let made = if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    };
    if made.is_err() {
        eprintln!("skipped: this account cannot create links");
    }
    made.is_ok()
}

#[derive(Clone, Copy, Debug)]
enum DirLink {
    Symlink,
    #[cfg(windows)]
    Junction,
}

/// Junctions need no privilege, so on Windows the folder-link tests always run in one form.
const DIR_LINKS: &[DirLink] = &[
    DirLink::Symlink,
    #[cfg(windows)]
    DirLink::Junction,
];

fn dir_link(kind: DirLink, target: &Path, at: &Path) -> bool {
    match kind {
        DirLink::Symlink => link(target, at),
        #[cfg(windows)]
        DirLink::Junction => {
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(at.to_string_lossy().replace('/', "\\"))
                .arg(target.to_string_lossy().replace('/', "\\"))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "a junction needs no privilege: {}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            true
        }
    }
}

const FORBIDDEN: Option<&str> = Some("EFORBIDDEN");

#[test]
fn a_path_outside_the_list_is_refused_and_one_inside_is_not() {
    let s = Scratch::new("list");
    let allowed = s.dir("allowed");
    s.dir("allowed2");
    s.dir("outside");
    let g = grants(&[&allowed], &[]);
    assert!(reach(&g, &allowed.join("missing.txt"), Access::Read).is_ok());
    assert_eq!(
        code(reach(&g, &s.0.join("outside/x"), Access::Read)),
        FORBIDDEN
    );
    assert_eq!(
        code(reach(&g, &s.0.join("allowed2/x"), Access::Read)),
        FORBIDDEN,
        "a sibling sharing the name's start is not inside"
    );
    assert_eq!(code(reach(&g, &s.0, Access::Read)), FORBIDDEN);
}

#[test]
fn dot_dot_cannot_climb_out() {
    let s = Scratch::new("dotdot");
    let allowed = s.dir("allowed/sub");
    let allowed = allowed.parent().unwrap().to_path_buf();
    s.dir("outside");
    let g = grants(&[&allowed], &[]);
    assert_eq!(
        code(reach(&g, &allowed.join("../outside/x"), Access::Read)),
        FORBIDDEN
    );
    assert_eq!(
        code(reach(
            &g,
            &allowed.join("missing/../../outside"),
            Access::Read
        )),
        FORBIDDEN
    );
    assert!(reach(&g, &allowed.join("sub/../x"), Access::Read).is_ok());
}

#[test]
fn dot_dot_after_a_link_climbs_from_where_the_link_leads() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("linkdotdot");
        let allowed = s.dir("allowed");
        let deep = s.dir("outside/deep");
        if !dir_link(kind, &deep, &allowed.join("link")) {
            continue;
        }
        let g = grants(&[&allowed], &[]);
        // As text this is allowed/b; on disk it is outside/b.
        assert_eq!(
            code(reach(&g, &allowed.join("link/../b"), Access::Read)),
            FORBIDDEN,
            "{kind:?}"
        );
    }
}

#[test]
fn a_link_out_of_the_list_is_refused() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("linkout");
        let allowed = s.dir("allowed");
        let outside = s.dir("outside");
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        if !dir_link(kind, &outside, &allowed.join("out")) {
            continue;
        }
        let g = grants(&[&allowed], &[]);
        assert_eq!(
            code(reach(&g, &allowed.join("out/secret.txt"), Access::Read)),
            FORBIDDEN,
            "{kind:?}"
        );
        assert_eq!(
            code(ops::read_bytes(&check(&g), &allowed.join("out/secret.txt"))),
            FORBIDDEN,
            "{kind:?}"
        );
    }
}

#[test]
fn a_path_outside_the_list_is_refused_before_the_disk_says_anything_about_it() {
    let s = Scratch::new("oracle");
    let allowed = s.dir("allowed");
    let outside = s.dir("outside");
    std::fs::write(outside.join("notes.txt"), b"x").unwrap();
    std::fs::write(allowed.join("file.txt"), b"x").unwrap();
    let g = grants(&[&allowed], &[]);
    let c = check(&g);
    for path in [outside.join("notes.txt/x"), outside.join("missing/x")] {
        assert_eq!(
            code(ops::exists(&c, &path)),
            FORBIDDEN,
            "{}",
            path.display()
        );
        assert_eq!(code(ops::stat(&c, &path, true)), FORBIDDEN);
        assert_eq!(code(ops::stat(&c, &path, false)), FORBIDDEN);
    }
    assert!(!ops::exists(&c, &allowed.join("file.txt/x")).unwrap());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let closed = s.dir("closed");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&closed).is_err() {
            assert_eq!(code(ops::stat(&c, &closed.join("x"), true)), FORBIDDEN);
        }
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

#[test]
fn a_dangling_link_out_is_its_target_and_cannot_be_written_through() {
    let s = Scratch::new("dangling");
    let allowed = s.dir("allowed");
    let outside = s.dir("outside");
    let planted = outside.join("planted.txt");
    std::fs::write(&planted, b"").unwrap();
    let made = link(&planted, &allowed.join("dangling.txt"));
    std::fs::remove_file(&planted).unwrap();
    if !made {
        return;
    }
    let g = grants(&[], &[&allowed]);
    let resolved = reach(&g, &allowed.join("dangling.txt"), Access::Read);
    assert_eq!(code(resolved), FORBIDDEN);
    let wrote = ops::write(
        &check(&g),
        &allowed.join("dangling.txt"),
        Payload::Bytes(b"x".to_vec()),
        WriteOptions::default(),
    );
    assert_eq!(code(wrote), FORBIDDEN);
    assert!(!planted.exists(), "nothing was created outside");
}

#[test]
fn a_missing_tail_is_allowed_where_its_folder_would_be() {
    let s = Scratch::new("tail");
    let allowed = s.dir("allowed");
    let g = grants(&[&allowed], &[]);
    let r = reach(&g, &allowed.join("a/b/c.txt"), Access::Read).unwrap();
    assert!(!r.exists());
    assert_eq!(r.existing, allowed.components().count());
    let missing_root = allowed.join("later");
    let g = grants(&[&missing_root], &[]);
    assert!(reach(&g, &missing_root.join("x/y"), Access::Read).is_ok());
    assert_eq!(code(reach(&g, &allowed.join("x"), Access::Read)), FORBIDDEN);
}

#[test]
fn case_is_compared_as_the_file_system_compares_it() {
    let s = Scratch::new("case");
    let allowed = s.dir("Allowed");
    let g = grants(&[&allowed], &[]);
    let other_case = s.0.join("ALLOWED").join("x");
    let insensitive = cfg!(any(windows, target_os = "macos"));
    assert_eq!(
        reach(&g, &other_case, Access::Read).is_ok(),
        insensitive,
        "an existing folder in another case"
    );
    let missing = allowed.join("NotYet");
    let g = grants(&[&missing], &[]);
    assert_eq!(
        reach(&g, &allowed.join("notyet").join("x"), Access::Read).is_ok(),
        insensitive,
        "a folder not there yet in another case"
    );
}

#[cfg(windows)]
fn short_name(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: a NUL-terminated path and a buffer as long as said.
    let n = unsafe {
        sk_windows::raw::GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32)
    } as usize;
    let short = PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    (n > 0 && n < buf.len() && short != path).then_some(short)
}

#[cfg(windows)]
#[test]
fn a_short_name_reaches_the_same_folder_as_the_long_one() {
    let s = Scratch::new("short");
    let long = s.dir("A long folder name");
    let Some(short) = short_name(&long) else {
        eprintln!("skipped: the volume makes no 8.3 names");
        return;
    };
    let g = grants(&[&long], &[]);
    assert!(reach(&g, &short.join("x"), Access::Read).is_ok());
    let g = grants(&[&short], &[]);
    assert!(reach(&g, &long.join("x"), Access::Read).is_ok());
    s.dir("A long folder name 2");
    let g = grants(&[&long], &[]);
    assert_eq!(
        code(reach(&g, &s.0.join("A long folder name 2/x"), Access::Read)),
        FORBIDDEN
    );
}

#[cfg(windows)]
#[test]
fn device_names_streams_and_device_paths_are_not_paths() {
    let s = Scratch::new("names");
    let g = grants(&[&s.0], &[]);
    let c = check(&g);
    let base = s.0.to_string_lossy().into_owned();
    for bad in [
        format!(r"{base}\CON"),
        format!(r"{base}\nul.txt"),
        format!(r"{base}\COM1\x"),
        format!(r"{base}\a.txt:stream"),
        format!(r"{base}\a.txt::$DATA"),
        format!(r"{base}\trailing."),
        format!(r"{base}\trailing "),
        format!(r"\\?\{base}\x"),
        r"//./C:/x".to_string(),
        r"//?/C:/x".to_string(),
        r"\\.\C:\x".to_string(),
        r"\\?\C:\x".to_string(),
        r"C:x".to_string(),
        r"\x".to_string(),
        "relative".to_string(),
    ] {
        assert_eq!(code(c.path(&bad)), Some("TypeError"), "{bad}");
    }
}

#[cfg(windows)]
#[test]
fn a_network_path_is_refused_without_the_disk_unless_a_root_is_on_its_share() {
    let none = grants(&[], &[]);
    let c = check(&none);
    // `path` is the check that never touches the disk or the network.
    assert_eq!(code(c.path(r"\\sk-test.invalid\share\x")), FORBIDDEN);
    assert_eq!(code(c.path(r"//sk-test.invalid/share/x")), FORBIDDEN);
    let root = PathBuf::from(r"\\SK-TEST.invalid\Share\granted");
    let g = grants(&[&root], &[]);
    assert!(check(&g).path(r"\\sk-test.invalid\share\other").is_ok());
    assert_eq!(
        code(check(&g).path(r"\\sk-test.invalid\other-share\x")),
        FORBIDDEN
    );
}

#[cfg(unix)]
#[test]
fn a_relative_path_is_not_taken() {
    let g = grants(&[], &[]);
    assert_eq!(code(check(&g).path("relative/x")), Some("TypeError"));
    assert_eq!(code(check(&g).path("/a\0b")), Some("TypeError"));
}

/// The host's folders as the host lays them out, around the app's own ones.
fn host_dirs_refused(profile: &Path, layout: &Layout, host: Vec<PathBuf>, granted: &Path) {
    std::fs::create_dir_all(&host[0]).unwrap();
    std::fs::write(host[0].join("permissions.json"), b"{}").unwrap();
    let g = Grants {
        own: layout.all().map(Path::to_path_buf).to_vec(),
        host,
        read: vec![granted.to_path_buf()],
        write: vec![granted.to_path_buf()],
        embedded: false,
    };
    let c = check(&g);
    for (path, refused) in [
        (g.host[0].join("permissions.json"), true),
        (profile.join("cache").join("http").join("x"), true),
        (profile.join("webview").join("x"), true),
        (layout.data.join("settings.json"), false),
        (layout.cache.join("x"), false),
        (layout.logs.join("x"), false),
    ] {
        let read = c
            .path(&path.to_string_lossy())
            .and_then(|p| c.target(&p, Access::Read));
        assert_eq!(code(read).is_some(), refused, "{}", path.display());
    }
    assert_eq!(
        code(ops::read_bytes(&c, &g.host[0].join("permissions.json"))),
        FORBIDDEN
    );
}

#[test]
fn the_hosts_folders_stay_closed_with_a_data_directory() {
    let s = Scratch::new("hostdata");
    let profile = s.dir("profile");
    let layout = Layout::under(&profile);
    // Storage sits at the root of a data directory.
    let host = vec![
        profile.clone(),
        profile.join("cache").join("http"),
        profile.join("webview"),
    ];
    host_dirs_refused(&profile, &layout, host, &s.0);
}

#[test]
fn the_hosts_folders_stay_closed_without_a_data_directory() {
    let s = Scratch::new("hostlocal");
    let local = s.dir("Local");
    let profile = local.join("app");
    let layout = Layout {
        data: profile.join("data"),
        config: s.0.join("Roaming").join("app").join("config"),
        cache: profile.join("cache").join("files"),
        logs: profile.join("logs"),
        temp: s.0.join("Temp").join("app"),
    };
    let host = vec![
        profile.join("storage"),
        profile.clone(),
        profile.join("cache").join("http"),
        profile.join("webview"),
    ];
    host_dirs_refused(&profile, &layout, host, &local);
}

#[test]
fn write_covers_read_and_read_does_not_cover_write() {
    let s = Scratch::new("modes");
    let dir = s.dir("dir");
    let writable = grants(&[], &[&dir]);
    assert!(reach(&writable, &dir.join("x"), Access::Read).is_ok());
    assert!(reach(&writable, &dir.join("x"), Access::Write).is_ok());
    let readable = grants(&[&dir], &[]);
    assert_eq!(
        code(reach(&readable, &dir.join("x"), Access::Write)),
        FORBIDDEN
    );
}

#[test]
fn a_link_out_can_be_removed_and_renamed_but_not_read_through() {
    let s = Scratch::new("entry");
    let allowed = s.dir("allowed");
    let outside = s.dir("outside");
    let file = outside.join("file.txt");
    std::fs::write(&file, b"keep").unwrap();
    if !link(&file, &allowed.join("out")) {
        return;
    }
    let g = grants(&[], &[&allowed]);
    let c = check(&g);
    ops::rename(&c, &allowed.join("out"), &allowed.join("moved"), false).unwrap();
    assert_eq!(code(ops::read_bytes(&c, &allowed.join("moved"))), FORBIDDEN);
    assert!(ops::stat(&c, &allowed.join("moved"), false).is_ok());
    assert_eq!(code(ops::stat(&c, &allowed.join("moved"), true)), FORBIDDEN);
    ops::remove(&c, &allowed.join("moved"), false, false).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}

#[test]
fn rename_and_copy_keep_an_existing_target_unless_told() {
    let s = Scratch::new("overwrite");
    let dir = s.dir("dir");
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    std::fs::write(dir.join("a"), b"a").unwrap();
    std::fs::write(dir.join("b"), b"b").unwrap();
    assert_eq!(
        code(ops::copy(&c, &dir.join("a"), &dir.join("b"), false, false)),
        Some("EEXIST")
    );
    assert_eq!(
        code(ops::rename(&c, &dir.join("a"), &dir.join("b"), false)),
        Some("EEXIST")
    );
    assert_eq!(std::fs::read(dir.join("b")).unwrap(), b"b");
    ops::copy(&c, &dir.join("a"), &dir.join("b"), true, false).unwrap();
    assert_eq!(std::fs::read(dir.join("b")).unwrap(), b"a");
    std::fs::write(dir.join("a"), b"a2").unwrap();
    ops::rename(&c, &dir.join("a"), &dir.join("b"), true).unwrap();
    assert_eq!(std::fs::read(dir.join("b")).unwrap(), b"a2");
    assert!(!dir.join("a").exists());
    let wrote = ops::write(
        &c,
        &dir.join("b"),
        Payload::Bytes(b"x".to_vec()),
        WriteOptions {
            exclusive: true,
            ..WriteOptions::default()
        },
    );
    assert_eq!(code(wrote), Some("EEXIST"));
}

#[test]
fn a_recursive_copy_copies_a_tree_and_stops_at_a_link() {
    let s = Scratch::new("copytree");
    let dir = s.dir("dir");
    let outside = s.dir("outside");
    std::fs::create_dir_all(dir.join("src/sub")).unwrap();
    std::fs::write(dir.join("src/sub/f.txt"), b"f").unwrap();
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    assert_eq!(
        code(ops::copy(
            &c,
            &dir.join("src"),
            &dir.join("dst"),
            false,
            false
        )),
        Some("EISDIR")
    );
    ops::copy(&c, &dir.join("src"), &dir.join("dst"), false, true).unwrap();
    assert_eq!(std::fs::read(dir.join("dst/sub/f.txt")).unwrap(), b"f");
    assert_eq!(
        code(ops::copy(
            &c,
            &dir.join("src"),
            &dir.join("src/sub/inner"),
            false,
            true
        )),
        Some("EINVAL")
    );
    for &kind in DIR_LINKS {
        let out = dir.join("src/out");
        let _ = std::fs::remove_dir(&out).or_else(|_| std::fs::remove_file(&out));
        if !dir_link(kind, &outside, &out) {
            continue;
        }
        assert_eq!(
            code(ops::copy(
                &c,
                &dir.join("src"),
                &dir.join(format!("dst-{kind:?}")),
                false,
                true
            )),
            Some("ENOTSUP"),
            "{kind:?}"
        );
    }
}

#[test]
fn a_copy_over_a_tree_does_not_write_through_a_link_in_it() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("copyover");
        let dir = s.dir("dir");
        let outside = s.dir("outside");
        std::fs::create_dir_all(dir.join("src/sub")).unwrap();
        std::fs::write(dir.join("src/sub/f.txt"), b"new").unwrap();
        std::fs::create_dir_all(dir.join("dst")).unwrap();
        if !dir_link(kind, &outside, &dir.join("dst/sub")) {
            continue;
        }
        let g = grants(&[], &[&dir]);
        let copied = ops::copy(&check(&g), &dir.join("src"), &dir.join("dst"), true, true);
        assert_eq!(code(copied), Some("ENOTSUP"), "{kind:?}");
        assert!(!outside.join("f.txt").exists(), "{kind:?}");
    }
    let s = Scratch::new("copyoverfile");
    let dir = s.dir("dir");
    let outside = s.dir("outside");
    std::fs::write(outside.join("rc"), b"keep").unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/rc"), b"new").unwrap();
    std::fs::create_dir_all(dir.join("dst")).unwrap();
    if !link(&outside.join("rc"), &dir.join("dst/rc")) {
        return;
    }
    let g = grants(&[], &[&dir]);
    let copied = ops::copy(&check(&g), &dir.join("src"), &dir.join("dst"), true, true);
    assert_eq!(code(copied), Some("ENOTSUP"));
    assert_eq!(std::fs::read(outside.join("rc")).unwrap(), b"keep");
}

#[test]
fn a_folder_holding_a_host_folder_is_not_moved_removed_or_copied_whole() {
    let s = Scratch::new("hostancestor");
    let work = s.dir("work");
    let storage = s.dir("work/share/app/storage");
    std::fs::write(storage.join("permissions.json"), b"{}").unwrap();
    let g = Grants {
        host: vec![storage.clone()],
        ..grants(&[], &[&work])
    };
    let c = check(&g);
    let share = work.join("share");
    assert_eq!(
        code(ops::rename(&c, &share, &work.join("share2"), false)),
        FORBIDDEN
    );
    assert_eq!(code(ops::remove(&c, &share, true, false)), FORBIDDEN);
    assert_eq!(
        code(ops::copy(&c, &share, &work.join("copy"), false, true)),
        FORBIDDEN
    );
    assert!(storage.join("permissions.json").exists());
    assert!(!work.join("copy").exists());
    std::fs::create_dir_all(work.join("other")).unwrap();
    ops::rename(&c, &work.join("other"), &work.join("other2"), false).unwrap();
}

#[test]
fn a_file_granted_by_its_own_path_can_be_made_by_the_call() {
    let s = Scratch::new("filegrant");
    let file = s.dir("dir").join("settings.json");
    let g = grants(&[], &[&file]);
    let write = |exclusive| {
        ops::write(
            &check(&g),
            &file,
            Payload::Bytes(b"{}".to_vec()),
            WriteOptions {
                exclusive,
                ..WriteOptions::default()
            },
        )
    };
    write(false).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"{}");
    assert_eq!(code(write(true)), Some("EEXIST"));
}

#[test]
fn a_copy_onto_the_source_itself_is_refused_and_keeps_it() {
    let s = Scratch::new("copyself");
    let dir = s.dir("dir");
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    std::fs::write(dir.join("a"), b"keep").unwrap();
    std::fs::hard_link(dir.join("a"), dir.join("b")).unwrap();
    for to in ["a", "b"] {
        assert_eq!(
            code(ops::copy(&c, &dir.join("a"), &dir.join(to), true, false)),
            Some("EINVAL"),
            "{to}"
        );
    }
    assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"keep");
}

#[cfg(unix)]
#[test]
fn a_pipe_is_refused_at_once_and_a_device_still_reads() {
    use std::os::unix::ffi::OsStrExt;
    let s = Scratch::new("fifo");
    let dir = s.dir("dir");
    let fifo = dir.join("pipe");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path that lives across the call.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let g = grants(&[], &[&dir, Path::new("/dev/null")]);
    let c = check(&g);
    assert_eq!(code(ops::read_bytes(&c, &fifo)), Some("ENOTSUP"));
    let wrote = ops::append(&c, &fifo, Payload::Bytes(b"x".to_vec()), false);
    assert_eq!(code(wrote), Some("ENOTSUP"));
    assert!(ops::read_bytes(&c, Path::new("/dev/null"))
        .unwrap()
        .is_empty());
}

#[test]
fn a_name_on_disk_on_one_side_only_is_another_entry() {
    let root = Resolved {
        path: PathBuf::from("/v/cs/Projects"),
        existing: 4,
    };
    let sibling = Resolved {
        path: PathBuf::from("/v/cs/projects/x"),
        existing: 3,
    };
    assert!(!super::access::covers(&root, &sibling));
    let inside = Resolved {
        path: PathBuf::from("/v/cs/Projects/x"),
        existing: 4,
    };
    assert!(super::access::covers(&root, &inside));
}

#[test]
fn a_recursive_remove_does_not_follow_a_link() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("removetree");
        let dir = s.dir("dir");
        let outside = s.dir("outside");
        std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
        std::fs::create_dir_all(dir.join("tree")).unwrap();
        if !dir_link(kind, &outside, &dir.join("tree/out")) {
            continue;
        }
        let g = grants(&[], &[&dir]);
        ops::remove(&check(&g), &dir.join("tree"), true, false).unwrap();
        assert!(!dir.join("tree").exists(), "{kind:?}");
        assert!(outside.join("keep.txt").exists(), "{kind:?}");
    }
}

#[test]
fn text_loses_its_bom_and_a_bad_byte_is_fatal_only_when_asked() {
    let s = Scratch::new("text");
    let dir = s.dir("dir");
    let g = grants(&[&dir], &[]);
    std::fs::write(dir.join("bom.txt"), b"\xEF\xBB\xBFhi \xFF").unwrap();
    let bytes = ops::read_bytes(&check(&g), &dir.join("bom.txt")).unwrap();
    assert_eq!(
        ops::decode(&bytes, encoding_rs::UTF_8, false).unwrap(),
        "hi \u{FFFD}"
    );
    assert!(ops::decode(&bytes, encoding_rs::UTF_8, true).is_none());
    assert_eq!(
        ops::decode(b"\xEF\xBB\xBFok", encoding_rs::UTF_8, true).unwrap(),
        "ok"
    );
}
