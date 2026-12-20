use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

use sk_runtime::redjs::webapi::blob::{DiskFile, Range, Source as BlobSource};

use super::access::{Check, Grants, Resolved};
use super::dirs::Layout;
use super::error::{Access, Failure};
use super::handle::{self, Mode};
use super::live::Lane;
use super::ops::{self, Payload, WriteOptions};
use super::stream::{Sink, SinkMode, Source, Walk, WriteShared};
use super::watch::{self, Change, ChangeKind};
use crate::stdlib::text::Glob;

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
        picked: vec![],
        embedded: false,
        isolate: None,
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

/// The isolate behind a test scope: ended on demand, with a byte budget.
#[derive(Default)]
struct Plugin {
    ended: AtomicBool,
    held: AtomicUsize,
    budget: usize,
}

impl Plugin {
    fn with_budget(budget: usize) -> Arc<Plugin> {
        Arc::new(Plugin {
            budget,
            ..Plugin::default()
        })
    }
}

impl crate::permissions::Owner for Plugin {
    fn alive(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }
    fn reserve(&self, bytes: usize) -> bool {
        let fits = self
            .held
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|&t| t <= self.budget)
            })
            .is_ok();
        if !fits {
            self.ended.store(true, Ordering::Release);
        }
        fits
    }
    fn release(&self, bytes: usize) {
        self.held.fetch_sub(bytes, Ordering::AcqRel);
    }
}

/// `ceiling` with an isolate granted `read` and `write` within it.
fn isolated(ceiling: &mut Grants, read: &[&Path], write: &[&Path], owner: Arc<Plugin>) {
    let list = |l: &[&Path]| -> Vec<String> {
        l.iter().map(|p| p.to_string_lossy().into_owned()).collect()
    };
    let n = super::access::narrow(ceiling, &list(read), &list(write)).unwrap();
    let permissions = crate::permissions::Permissions {
        fs_read: n.read,
        fs_write: n.write,
        ..Default::default()
    };
    ceiling.isolate = Some(crate::permissions::Scope::new(
        permissions,
        n.spelled_read,
        n.spelled_write,
        owner,
    ));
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
            let out = crate::stdlib::test_command("cmd")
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

#[test]
fn explicit_isolate_roots_fit_the_app_ceiling_after_resolution() {
    let scratch = Scratch::new("isolate-roots");
    let own = scratch.dir("storage/data");
    let outside = scratch.dir("outside");
    let mut ceiling = grants(&[], &[]);
    ceiling.host.push(scratch.0.join("storage"));
    ceiling.own.push(own.clone());
    let ask = |p: &Path, write| {
        let paths = [p.to_string_lossy().into_owned()];
        if write {
            super::access::narrow(&ceiling, &[], &paths)
        } else {
            super::access::narrow(&ceiling, &paths, &[])
        }
    };
    assert_eq!(
        super::access::narrow(&ceiling, &[], &[]).unwrap(),
        super::Narrowed::default()
    );
    assert_eq!(
        ask(&own, true)
            .unwrap()
            .write
            .iter()
            .map(Path::new)
            .collect::<Vec<_>>(),
        [own.as_path()]
    );
    assert!(ask(&own.join("plugin"), false).is_ok());
    assert!(ask(&outside, false).is_err());
    assert!(ask(&own.join("../../outside"), true).is_err());
    for (i, &kind) in DIR_LINKS.iter().enumerate() {
        let alias = own.join(format!("outside-{i}"));
        if dir_link(kind, &outside, &alias) {
            assert!(ask(&alias, false).is_err());
            assert!(ask(&alias.join("new"), true).is_err());
        }
    }
    ceiling.read.push(outside.clone());
    let paths = [outside.to_string_lossy().into_owned()];
    assert!(super::access::narrow(&ceiling, &paths, &[]).is_ok());
    assert!(super::access::narrow(&ceiling, &[], &paths).is_err());
}

const FORBIDDEN: Option<&str> = Some("EFORBIDDEN");

#[test]
fn picked_handles_cover_only_the_granted_entry_and_mode() {
    let s = Scratch::new("picked");
    let dir = s.dir("picked");
    let child = dir.join("sub/file");
    let file = s.0.join("other");
    std::fs::write(&file, b"other").unwrap();
    assert_eq!(
        code(super::access::path_of(
            dir.clone(),
            sk_desktop::fs::Kind::Directory
        )),
        FORBIDDEN
    );
    let mut g = grants(&[], &[]);
    g.picked.push(super::access::Picked {
        path: dir.clone(),
        directory: true,
        write: false,
    });
    assert!(reach(&g, &dir, Access::Read).is_ok());
    assert!(reach(&g, &child, Access::Read).is_ok());
    assert_eq!(code(reach(&g, &child, Access::Write)), FORBIDDEN);
    for outside in [&s.0, &file, &dir.join("../other")] {
        assert_eq!(code(reach(&g, outside, Access::Read)), FORBIDDEN);
    }
    g.picked[0].write = true;
    assert!(reach(&g, &child, Access::Write).is_ok());
    g.picked.push(super::access::Picked {
        path: file.clone(),
        directory: false,
        write: true,
    });
    assert!(reach(&g, &file, Access::Read).is_ok());
    assert!(reach(&g, &file, Access::Write).is_ok());
    assert_eq!(
        code(reach(&g, &file.join("child"), Access::Read)),
        FORBIDDEN
    );
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    assert_eq!(code(reach(&g, &file, Access::Write)), FORBIDDEN);
}

#[test]
fn isolate_file_operations_use_the_delegated_mode_and_resolved_target() {
    let scratch = Scratch::new("isolate-ops");
    let own = scratch.dir("data");
    let input = scratch.dir("data/input");
    let output = scratch.dir("data/output");
    let private = scratch.dir("data/private");
    std::fs::write(input.join("value"), b"read").unwrap();
    let mut ceiling = grants(&[], &[]);
    ceiling.own.push(own);
    isolated(&mut ceiling, &[&input], &[&output], Arc::default());
    let check = check(&ceiling);
    assert_eq!(
        ops::read_bytes(&check, &input.join("value")).unwrap(),
        b"read"
    );
    let write = |p: &Path| {
        ops::write(
            &check,
            p,
            Payload::Bytes(b"written".to_vec()),
            WriteOptions::default(),
        )
    };
    write(&output.join("value")).unwrap();
    assert_eq!(
        ops::read_bytes(&check, &output.join("value")).unwrap(),
        b"written",
        "a write grant reads too, as the app's does"
    );
    assert_eq!(code(write(&input.join("value"))), FORBIDDEN);
    assert_eq!(code(ops::list(&check, &private)), FORBIDDEN);
    for (i, &kind) in DIR_LINKS.iter().enumerate() {
        let alias = output.join(format!("alias-{i}"));
        if dir_link(kind, &private, &alias) {
            assert_eq!(code(write(&alias.join("value"))), FORBIDDEN);
            assert!(super::confined::Entry::at(&alias.join("value")).is_err());
        }
    }
}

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
        picked: vec![],
        embedded: false,
        isolate: None,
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

fn drain(source: &mut Source, c: &Check) -> Result<Vec<u8>, Failure> {
    source.open(c)?;
    let stop = AtomicBool::new(false);
    let mut out = Vec::new();
    while let Some(chunk) = source.next(&stop)? {
        assert!(!chunk.is_empty());
        out.extend(chunk);
    }
    Ok(out)
}

#[test]
fn a_readable_source_reads_the_range_asked_for() {
    let s = Scratch::new("source");
    let dir = s.dir("dir");
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("f"), &bytes).unwrap();
    let g = grants(&[&dir], &[]);
    let c = check(&g);
    let whole = drain(&mut Source::new(dir.join("f"), 0, None, 4096), &c).unwrap();
    assert!(whole == bytes);
    let part = drain(
        &mut Source::new(dir.join("f"), 1000, Some(70_001), 65_536),
        &c,
    )
    .unwrap();
    assert!(part == bytes[1000..70_001]);
    let past = drain(&mut Source::new(dir.join("f"), 400_000, None, 4096), &c).unwrap();
    assert!(past.is_empty());
}

#[test]
fn a_readable_source_is_refused_outside_and_missing_where_nothing_is() {
    let s = Scratch::new("sourcerefused");
    let allowed = s.dir("allowed");
    let outside = s.dir("outside");
    std::fs::write(outside.join("f"), b"secret").unwrap();
    let g = grants(&[&allowed], &[]);
    let c = check(&g);
    assert_eq!(
        code(drain(
            &mut Source::new(outside.join("f"), 0, None, 4096),
            &c
        )),
        FORBIDDEN
    );
    assert_eq!(
        code(drain(
            &mut Source::new(allowed.join("f"), 0, None, 4096),
            &c
        )),
        Some("ENOENT")
    );
}

fn sink(path: &Path, append: bool, atomic: bool, exclusive: bool) -> Sink {
    Sink::new(
        path.to_path_buf(),
        SinkMode {
            append,
            atomic,
            exclusive,
        },
    )
}

fn bytes(b: &[u8]) -> Payload {
    Payload::Bytes(b.to_vec())
}

fn put(w: &mut Sink, b: &[u8]) -> Result<(), Failure> {
    w.write(bytes(b), &AtomicBool::new(false))
}

fn disk_file(path: &Path) -> Payload {
    let size = std::fs::metadata(path).unwrap().len();
    Payload::Blob(Range {
        source: BlobSource::Disk(std::sync::Arc::new(DiskFile {
            path: path.to_path_buf(),
            size,
            mtime: std::fs::metadata(path).unwrap().modified().ok(),
        })),
        offset: 0,
        len: size,
    })
}

fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn a_refused_sink_makes_nothing() {
    let s = Scratch::new("sinkrefused");
    let readable = s.dir("readable");
    let outside = s.dir("outside");
    let g = grants(&[&readable], &[]);
    let c = check(&g);
    for path in [outside.join("f"), readable.join("f")] {
        for atomic in [false, true] {
            assert_eq!(code(sink(&path, false, atomic, false).open(&c)), FORBIDDEN);
        }
    }
    assert!(names(&outside).is_empty());
    assert!(names(&readable).is_empty());
}

#[test]
fn an_atomic_sink_keeps_the_old_file_until_close_and_nothing_after_abort() {
    let s = Scratch::new("sinkatomic");
    let dir = s.dir("dir");
    let file = dir.join("settings.json");
    std::fs::write(&file, b"old").unwrap();
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let mut w = sink(&file, false, true, false);
    w.open(&c).unwrap();
    put(&mut w, b"new ").unwrap();
    put(&mut w, b"content").unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"old");
    w.close().unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"new content");
    let mut w = sink(&file, false, true, false);
    w.open(&c).unwrap();
    put(&mut w, b"half").unwrap();
    w.abort();
    assert_eq!(std::fs::read(&file).unwrap(), b"new content");
    assert_eq!(names(&dir), ["settings.json"]);
    let fresh = dir.join("fresh.json");
    let mut w = sink(&fresh, false, true, false);
    w.open(&c).unwrap();
    put(&mut w, b"x").unwrap();
    w.abort();
    assert_eq!(names(&dir), ["settings.json"]);
}

#[test]
fn a_plain_sink_takes_back_what_it_made_on_abort_but_not_what_it_appended() {
    let s = Scratch::new("sinkabort");
    let dir = s.dir("dir");
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let made = dir.join("made");
    let mut w = sink(&made, false, false, false);
    w.open(&c).unwrap();
    put(&mut w, b"x").unwrap();
    w.abort();
    assert!(!made.exists());
    let log = dir.join("log");
    std::fs::write(&log, b"kept\n").unwrap();
    let mut w = sink(&log, true, false, false);
    w.open(&c).unwrap();
    put(&mut w, b"added\n").unwrap();
    w.abort();
    assert_eq!(std::fs::read(&log).unwrap(), b"kept\nadded\n");
    std::fs::write(&log, b"kept\n").unwrap();
    let mut w = sink(&log, false, false, true);
    assert_eq!(code(w.open(&c)), Some("EEXIST"));
    let mut w = sink(&log, false, false, false);
    w.open(&c).unwrap();
    assert_eq!(
        std::fs::read(&log).unwrap(),
        b"kept\n",
        "cut at the first write"
    );
    w.close().unwrap();
    assert!(std::fs::read(&log).unwrap().is_empty());
}

#[test]
fn a_write_does_not_empty_the_file_it_reads_from() {
    let s = Scratch::new("ownsource");
    let dir = s.dir("dir");
    let file = dir.join("f");
    std::fs::write(&file, b"keep").unwrap();
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let mut reader = Source::new(file.clone(), 0, None, 2);
    reader.open(&c).unwrap();
    assert_eq!(
        reader.next(&AtomicBool::new(false)).unwrap().unwrap(),
        b"ke"
    );
    let mut w = sink(&file, false, false, false);
    w.open(&c).unwrap();
    assert_eq!(code(put(&mut w, b"x")), Some("EINVAL"));
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
    drop(reader);
    let mut w = sink(&file, false, false, false);
    w.open(&c).unwrap();
    put(&mut w, b"x").unwrap();
    w.close().unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"x");

    std::fs::write(&file, b"keep").unwrap();
    let wrote = ops::write(&c, &file, disk_file(&file), WriteOptions::default());
    assert_eq!(code(wrote), Some("EINVAL"));
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");

    let mut w = sink(&file, false, false, false);
    w.open(&c).unwrap();
    let wrote = w.write(disk_file(&file), &AtomicBool::new(false));
    assert_eq!(code(wrote), Some("EINVAL"));
    w.abort();
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}

#[test]
fn a_write_after_a_failed_one_is_not_made() {
    let s = Scratch::new("sticky");
    let dir = s.dir("dir");
    let file = dir.join("f");
    std::fs::write(&file, b"keep").unwrap();
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let mut reader = Source::new(file.clone(), 0, None, 2);
    reader.open(&c).unwrap();
    let mut w = sink(&file, false, false, false);
    w.open(&c).unwrap();
    let shared = WriteShared::new(w);
    assert_eq!(code(shared.write(bytes(b"first"))), Some("EINVAL"));
    drop(reader);
    shared.write(bytes(b"second")).unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}

fn walked(g: &Grants, root: &Path, globs: &[&str], depth: Option<usize>) -> Vec<String> {
    let globs = globs.iter().map(|p| Glob::new(p, false).unwrap()).collect();
    let mut walk = Walk::new(root.to_path_buf(), root.to_path_buf(), globs, depth);
    let c = check(g);
    let mut out = Vec::new();
    loop {
        let (entries, done) = walk.batch(&c).unwrap();
        for e in entries {
            let rel = e.path.strip_prefix(root).unwrap();
            let rel = rel.to_string_lossy().replace('\\', "/");
            out.push(format!("{rel}:{}", e.kind.name()));
        }
        if done {
            return out;
        }
    }
}

#[test]
fn a_walk_goes_depth_first_filters_by_glob_and_stops_at_depth() {
    let s = Scratch::new("walk");
    let root = s.dir("root");
    std::fs::create_dir_all(root.join("a/deep")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::write(root.join("a/deep/x.ts"), b"").unwrap();
    std::fs::write(root.join("a/y.md"), b"").unwrap();
    std::fs::write(root.join("b/z.ts"), b"").unwrap();
    std::fs::write(root.join("top.ts"), b"").unwrap();
    let g = grants(&[&root], &[]);
    assert_eq!(
        walked(&g, &root, &[], None),
        [
            "a:directory",
            "a/deep:directory",
            "a/deep/x.ts:file",
            "a/y.md:file",
            "b:directory",
            "b/z.ts:file",
            "top.ts:file"
        ]
    );
    assert_eq!(
        walked(&g, &root, &["**/*.ts"], None),
        ["a/deep/x.ts:file", "b/z.ts:file", "top.ts:file"]
    );
    assert_eq!(
        walked(&g, &root, &["**/*.ts", "!b/**"], None),
        ["a/deep/x.ts:file", "top.ts:file"]
    );
    assert_eq!(
        walked(&g, &root, &[], Some(1)),
        ["a:directory", "b:directory", "top.ts:file"]
    );
    assert_eq!(
        walked(&g, &root, &["*/*"], Some(2)),
        ["a/deep:directory", "a/y.md:file", "b/z.ts:file"]
    );
}

#[test]
fn a_walk_yields_a_link_and_does_not_enter_it() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("walklink");
        let root = s.dir("root");
        let outside = s.dir("outside");
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        if !dir_link(kind, &outside, &root.join("out")) {
            continue;
        }
        let g = grants(&[&root], &[]);
        assert_eq!(walked(&g, &root, &[], None), ["out:symlink"], "{kind:?}");
    }
}

#[test]
fn a_walk_does_not_enter_a_folder_swapped_for_a_link_between_batches() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("walkswap");
        let root = s.dir("root");
        let outside = s.dir("outside");
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        for i in 0..300 {
            std::fs::write(root.join(format!("f{i:03}")), b"").unwrap();
        }
        std::fs::write(s.dir("root/z").join("inner.txt"), b"").unwrap();
        let g = grants(&[&root, &outside], &[]);
        let c = check(&g);
        let mut walk = Walk::new(root.clone(), root.clone(), Vec::new(), None);
        let (first, done) = walk.batch(&c).unwrap();
        assert!(!done && first.iter().all(|e| e.name.starts_with('f')));
        std::fs::rename(root.join("z"), s.0.join("moved")).unwrap();
        if !dir_link(kind, &outside, &root.join("z")) {
            continue;
        }
        let mut rest = Vec::new();
        loop {
            let (entries, done) = walk.batch(&c).unwrap();
            rest.extend(entries.into_iter().map(|e| e.name));
            if done {
                break;
            }
        }
        assert_eq!(rest.last().map(String::as_str), Some("z"), "{kind:?}");
        assert!(!rest.iter().any(|n| n == "secret.txt"), "{kind:?}");
    }
}

#[test]
fn a_walk_lists_a_host_folder_under_it_without_entering() {
    let s = Scratch::new("walkhost");
    let work = s.dir("work");
    let storage = s.dir("work/app/storage");
    std::fs::write(storage.join("permissions.json"), b"{}").unwrap();
    std::fs::write(work.join("app/notes.txt"), b"").unwrap();
    let g = Grants {
        host: vec![storage.clone()],
        ..grants(&[&work], &[])
    };
    assert_eq!(
        walked(&g, &work, &[], None),
        [
            "app:directory",
            "app/notes.txt:file",
            "app/storage:directory"
        ]
    );
    let c = check(&g);
    let mut walk = Walk::new(storage.clone(), storage.clone(), Vec::new(), None);
    assert_eq!(code(walk.batch(&c)), FORBIDDEN);
}

#[test]
fn a_walk_of_a_refused_or_missing_root_fails() {
    let s = Scratch::new("walkroot");
    let allowed = s.dir("allowed");
    let outside = s.dir("outside");
    let g = grants(&[&allowed], &[]);
    let c = check(&g);
    let mut walk = Walk::new(outside.clone(), outside, Vec::new(), None);
    assert_eq!(code(walk.batch(&c)), FORBIDDEN);
    let missing = allowed.join("missing");
    let mut walk = Walk::new(missing.clone(), missing, Vec::new(), None);
    assert_eq!(code(walk.batch(&c)), Some("ENOENT"));
}

fn handle_mode(write: bool) -> Mode {
    Mode {
        read: true,
        write,
        create: write,
        ..Mode::default()
    }
}

#[test]
fn a_handle_reads_and_writes_at_offsets_and_keeps_its_own_position() {
    let s = Scratch::new("handle");
    let dir = s.dir("dir");
    let path = dir.join("f");
    std::fs::write(&path, b"0123456789").unwrap();
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let mut file = handle::open(&c, &path, handle_mode(true)).unwrap().file;
    let go = AtomicBool::new(false);
    assert_eq!(handle::read(&mut file, 3, None, &go).unwrap(), b"012");
    assert_eq!(handle::read(&mut file, 2, Some(7), &go).unwrap(), b"78");
    assert_eq!(handle::read(&mut file, 3, None, &go).unwrap(), b"345");
    let wrote = handle::write(&mut file, &bytes(b"AB"), Some(0), "t", &path, &go).unwrap();
    assert_eq!(wrote, 2);
    handle::write(&mut file, &bytes(b"xy"), None, "t", &path, &go).unwrap();
    assert_eq!(handle::read(&mut file, 100, None, &go).unwrap(), b"89");
    assert!(handle::read(&mut file, 100, None, &go).unwrap().is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), b"AB2345xy89");
}

#[test]
fn a_handle_outside_the_list_is_refused_and_one_for_reading_cannot_make_a_file() {
    let s = Scratch::new("handlerefused");
    let readable = s.dir("readable");
    let outside = s.dir("outside");
    std::fs::write(outside.join("f"), b"x").unwrap();
    std::fs::write(readable.join("f"), b"x").unwrap();
    let g = grants(&[&readable], &[]);
    let c = check(&g);
    for mode in [handle_mode(false), handle_mode(true)] {
        assert_eq!(code(handle::open(&c, &outside.join("f"), mode)), FORBIDDEN);
    }
    assert_eq!(
        code(handle::open(&c, &readable.join("f"), handle_mode(true))),
        FORBIDDEN
    );
    assert!(handle::open(&c, &readable.join("f"), handle_mode(false)).is_ok());
    assert_eq!(
        code(handle::open(&c, &readable.join("new"), handle_mode(false))),
        Some("ENOENT")
    );
}

/// Held by every test that takes a handle slot, so the count is not moved under the limit test.
static SLOTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn slots() -> std::sync::MutexGuard<'static, ()> {
    SLOTS.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn handles_past_the_limit_are_refused_until_one_closes() {
    let _slots = slots();
    let mut held = Vec::new();
    while let Some(slot) = handle::Slot::take_for(&None) {
        held.push(slot);
        assert!(held.len() <= handle::LIMIT);
    }
    assert!(handle::Slot::take_for(&None).is_none());
    held.pop();
    assert!(handle::Slot::take_for(&None).is_some());
}

#[test]
fn a_lane_runs_its_jobs_one_at_a_time_in_order() {
    use std::sync::{Arc, Mutex};
    let lane = Lane::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let running = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for i in 0..40 {
        let (seen, running) = (seen.clone(), running.clone());
        lane.push(Box::new(move |_| {
            assert!(!running.swap(true, Ordering::SeqCst), "two jobs at once");
            std::thread::sleep(std::time::Duration::from_millis(if i % 7 == 0 {
                5
            } else {
                0
            }));
            seen.lock().unwrap().push(i);
            running.store(false, Ordering::SeqCst);
        }));
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while seen.lock().unwrap().len() < 40 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(*seen.lock().unwrap(), (0..40).collect::<Vec<_>>());
}

#[cfg(unix)]
#[test]
fn a_handle_takes_a_pipe_without_blocking_on_the_open() {
    use std::os::unix::ffi::OsStrExt;
    let s = Scratch::new("handlefifo");
    let dir = s.dir("dir");
    let fifo = dir.join("pipe");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path that lives across the call.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let write_only = Mode {
        read: false,
        write: true,
        ..Mode::default()
    };
    assert_eq!(code(handle::open(&c, &fifo, write_only)), Some("ENOTSUP"));
    let opened = handle::open(&c, &fifo, handle_mode(false)).unwrap();
    assert!(opened.blocking);
}

#[cfg(unix)]
fn terminal() -> (std::fs::File, PathBuf) {
    use std::os::fd::FromRawFd;
    // ptsname answers in storage shared by the process; ptsname_r is not on every macOS.
    static PTSNAME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    // SAFETY: each call takes the descriptor posix_openpt gave; ptsname's answer is checked and
    // copied out while the lock is held.
    unsafe {
        let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(fd >= 0);
        let main = std::fs::File::from_raw_fd(fd);
        assert_eq!(libc::grantpt(fd), 0);
        assert_eq!(libc::unlockpt(fd), 0);
        let _lock = PTSNAME.lock().unwrap_or_else(|e| e.into_inner());
        let name = libc::ptsname(fd);
        assert!(!name.is_null());
        let path = PathBuf::from(std::ffi::CStr::from_ptr(name).to_str().unwrap());
        (main, path)
    }
}

#[cfg(unix)]
fn stop_after(ms: u64) -> (std::sync::Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let set = stop.clone();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
        set.store(true, Ordering::Release);
    });
    (stop, thread)
}

#[cfg(unix)]
#[test]
fn a_readable_device_leaves_the_pool_and_a_waiting_read_ends_on_close() {
    let _slots = slots();
    let (_main, tty) = terminal();
    let g = grants(&[tty.parent().unwrap()], &[]);
    let c = check(&g);
    let mut source = Source::new(tty, 0, None, 4096);
    assert!(
        !source.open(&c).unwrap(),
        "moved off the pool before a read"
    );
    let (stop, stopper) = stop_after(200);
    let started = std::time::Instant::now();
    assert!(source.next(&stop).unwrap().is_none());
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    stopper.join().unwrap();
}

#[cfg(unix)]
#[test]
fn a_handle_read_waiting_on_a_device_gives_up_when_stopped() {
    use std::io::Write;
    let (mut main, tty) = terminal();
    let g = grants(&[tty.parent().unwrap()], &[]);
    let c = check(&g);
    let opened = handle::open(&c, &tty, handle_mode(false)).unwrap();
    assert!(opened.blocking);
    let mut file = opened.file;
    main.write_all(b"hi\n").unwrap();
    let go = AtomicBool::new(false);
    assert_eq!(handle::read(&mut file, 16, None, &go).unwrap(), b"hi\n");
    let (stop, stopper) = stop_after(200);
    let started = std::time::Instant::now();
    assert!(handle::read(&mut file, 16, None, &stop).is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    stopper.join().unwrap();
}

#[cfg(unix)]
#[test]
fn a_file_chunk_whose_path_became_a_pipe_is_refused_before_the_target_is_made() {
    use std::os::unix::ffi::OsStrExt;
    let s = Scratch::new("blobfifo");
    let dir = s.dir("dir");
    let fifo = dir.join("pipe");
    let c_path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: a NUL-terminated path that lives across the call.
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let out = dir.join("out");
    let wrote = ops::write(&c, &out, disk_file(&fifo), WriteOptions::default());
    assert_eq!(code(wrote), Some("ENOTSUP"));
    assert!(!out.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn a_file_that_reports_no_size_is_still_read() {
    let stat = PathBuf::from("/proc/self/stat");
    assert_eq!(std::fs::metadata(&stat).unwrap().len(), 0);
    let g = grants(&[Path::new("/proc")], &[]);
    let c = check(&g);
    let mut file = handle::open(&c, &stat, handle_mode(false)).unwrap().file;
    let read = handle::read(&mut file, 4096, None, &AtomicBool::new(false)).unwrap();
    assert!(!read.is_empty());
    let streamed = drain(&mut Source::new(stat.clone(), 0, None, 4096), &c).unwrap();
    assert!(!streamed.is_empty());
    let snapshot = ops::snapshot(&c, &stat).unwrap();
    assert!(snapshot.bytes.is_some_and(|b| !b.is_empty()));
}

/// The watch tests share the one system watcher and the watcher count.
static WATCHING: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn watching() -> std::sync::MutexGuard<'static, ()> {
    WATCHING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Changes seen until `done` holds for them, or the deadline passes.
fn seen(w: &watch::Watch, done: impl Fn(&[Change]) -> bool) -> Vec<Change> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut out = Vec::new();
    loop {
        for batch in w.take() {
            if let watch::Batch::Changes(c) = batch {
                out.extend(c);
            }
        }
        if done(&out) || std::time::Instant::now() > deadline {
            return out;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn has(changes: &[Change], kind: ChangeKind, path: &Path) -> bool {
    changes.iter().any(|c| c.kind == kind && c.path == path)
}

/// Made or changed: FSEvents keeps a path's earlier flags, so a change can come as `created`.
fn touched(changes: &[Change], path: &Path) -> bool {
    has(changes, ChangeKind::Created, path) || has(changes, ChangeKind::Modified, path)
}

#[test]
fn a_watch_sees_files_made_changed_renamed_and_removed() {
    let _w = watching();
    let s = Scratch::new("watch");
    let root = s.dir("root");
    let g = grants(&[&root], &[]);
    let c = check(&g);
    let w = watch::arm(&c, &root, true).unwrap();
    let a = root.join("a.txt");
    std::fs::write(&a, b"one").unwrap();
    let got = seen(&w, |c| touched(c, &a));
    assert!(touched(&got, &a), "{got:?}");
    std::fs::write(&a, b"two").unwrap();
    let got = seen(&w, |c| touched(c, &a));
    assert!(touched(&got, &a), "{got:?}");
    let b = root.join("b.txt");
    std::fs::rename(&a, &b).unwrap();
    let got = seen(&w, |c| has(c, ChangeKind::Renamed, &b) || touched(c, &b));
    let paired = got.iter().any(|c| {
        c.kind == ChangeKind::Renamed && c.path == b && c.from.as_deref() == Some(a.as_path())
    });
    // FSEvents does not pair the two names of a rename.
    assert!(
        paired || (cfg!(target_os = "macos") && has(&got, ChangeKind::Created, &b)),
        "{got:?}"
    );
    std::fs::create_dir(root.join("sub")).unwrap();
    let deep = root.join("sub").join("deep.txt");
    std::fs::write(&deep, b"x").unwrap();
    let got = seen(&w, |c| touched(c, &deep));
    assert!(touched(&got, &deep), "{got:?}");
    std::fs::remove_file(&b).unwrap();
    let got = seen(&w, |c| has(c, ChangeKind::Removed, &b));
    assert!(has(&got, ChangeKind::Removed, &b), "{got:?}");
    w.discard();
}

#[test]
fn a_watched_file_outlives_an_atomic_save_and_hears_only_itself() {
    let _w = watching();
    let s = Scratch::new("watchfile");
    let dir = s.dir("dir");
    let file = dir.join("settings.json");
    let mut previous = String::from("{}");
    std::fs::write(&file, &previous).unwrap();
    let g = grants(&[], &[&dir]);
    let c = check(&g);
    let w = watch::arm(&c, &file, false).unwrap();
    let atomic = WriteOptions {
        atomic: true,
        ..WriteOptions::default()
    };
    for round in 0..3 {
        let next = format!("{{\"n\":{round}}}");
        let save = || ops::write(&c, &file, bytes(next.as_bytes()), atomic);
        let mut saved = save();
        // ReplaceFileW error 1175 leaves the original and the swap under their own names.
        for ms in [10, 20, 40] {
            if !matches!(&saved, Err(e) if cfg!(windows) && e.os_error == Some(1175)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(ms));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), previous);
            saved = save();
        }
        saved.unwrap();
        let got = seen(&w, |c| !c.is_empty());
        let replaced = |c: &Change| {
            c.kind == ChangeKind::Modified
                || (cfg!(target_os = "macos") && c.kind == ChangeKind::Created)
        };
        assert!(
            got.iter().all(|c| c.path == file && replaced(c)),
            "round {round}: {got:?}"
        );
        assert!(!got.is_empty(), "round {round}: the watch went quiet");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), next);
        previous = next;
    }
    std::fs::write(dir.join("other.json"), b"{}").unwrap();
    std::fs::write(&file, b"last").unwrap();
    let got = seen(&w, |c| touched(c, &file));
    assert!(got.iter().all(|c| c.path == file), "{got:?}");
    assert!(touched(&got, &file), "{got:?}");
    w.discard();
}

#[test]
fn a_watch_says_nothing_about_a_host_folder_inside_it() {
    let _w = watching();
    let s = Scratch::new("watchhost");
    let root = s.dir("root");
    let host = s.dir("root/storage");
    let g = Grants {
        host: vec![host.clone()],
        ..grants(&[&root], &[])
    };
    let c = check(&g);
    let w = watch::arm(&c, &root, true).unwrap();
    std::fs::write(host.join("permissions.json"), b"{}").unwrap();
    let marker = root.join("marker.txt");
    std::fs::write(&marker, b"x").unwrap();
    let got = seen(&w, |c| c.iter().any(|c| c.path == marker));
    assert!(got.iter().any(|c| c.path == marker), "{got:?}");
    assert!(!got.iter().any(|c| c.path.starts_with(&host)), "{got:?}");
    w.discard();
}

#[test]
fn closing_a_watch_lets_the_system_watch_go() {
    let _w = watching();
    let s = Scratch::new("watchclose");
    let root = s.dir("root");
    let g = grants(&[&root], &[]);
    let c = check(&g);
    let first = watch::arm(&c, &root, false).unwrap();
    let second = watch::arm(&c, &root, true).unwrap();
    first.discard();
    assert!(watch::watched(&root));
    second.discard();
    assert!(!watch::watched(&root));
    let again = watch::arm(&c, &root, false).unwrap();
    let late = root.join("late.txt");
    std::fs::write(&late, b"x").unwrap();
    let got = seen(&again, |c| touched(c, &late));
    assert!(touched(&got, &late), "{got:?}");
    again.discard();
}

#[test]
fn watches_past_the_limit_are_refused_until_one_closes() {
    let _w = watching();
    let s = Scratch::new("watchlimit");
    let root = s.dir("root");
    let g = grants(&[&root], &[]);
    let c = check(&g);
    let mut open = Vec::new();
    for _ in 0..watch::LIMIT {
        open.push(watch::arm(&c, &root, false).unwrap());
    }
    assert_eq!(code(watch::arm(&c, &root, false)), Some("EMFILE"));
    open.pop().unwrap().close();
    open.push(watch::arm(&c, &root, false).unwrap());
    for w in open {
        w.discard();
    }
}

#[test]
fn watches_asked_for_by_workers_that_end_at_once_give_their_places_back() {
    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    use std::time::{Duration, Instant};

    let _w = watching();
    let root = super::dirs::layout()
        .expect("the app's folders")
        .temp
        .join(format!("sk-watch-ended-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let _gone = Scratch(root.clone());
    sk_runtime::testing::on_js_thread(move || {
        sk_runtime::JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let context = rt.ctx();
            let me = context.id().0;
            let path = root.to_string_lossy().into_owned();
            let watched = |what: &str| {
                context
                    .eval(&format!(
                        "globalThis.__res = null; __sk_std.fs.fs.watch({path:?}).then((w) => {{ w.close(); __res = 'ok'; }}, (e) => {{ __res = String(e.code ?? e.name); }}); 0"
                    ))
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(20);
                loop {
                    rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                    let got = context
                        .eval("String(__res)")
                        .and_then(|v| context.read_string(v))
                        .unwrap();
                    if got != "null" {
                        return got;
                    }
                    assert!(Instant::now() < deadline, "{what}: fs.watch never settled");
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            assert_eq!(watched("before"), "ok");
            let body = format!("__sk_std.fs.fs.watch({path:?}).catch(() => {{}}); close();");
            for _ in 0..(watch::LIMIT / 8 + 2) {
                context
                    .eval(&format!(
                        "for (let i = 0; i < 8; i++) new Worker('data:text/javascript,' + encodeURIComponent({body:?})); 0"
                    ))
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(20);
                while sk_runtime::redjs::webapi::worker::live_workers()
                    .iter()
                    .any(|w| w.parent == me)
                {
                    assert!(Instant::now() < deadline, "a worker never ended");
                    rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let got = watched("after");
                if got == "ok" {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "the window cannot watch any more: {got}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
        })
    });
}

#[test]
fn a_watch_of_a_path_outside_the_grants_is_refused() {
    let _w = watching();
    let s = Scratch::new("watchrefused");
    let allowed = s.dir("allowed");
    let outside = s.dir("outside");
    let g = grants(&[&allowed], &[]);
    let c = check(&g);
    assert_eq!(code(watch::arm(&c, &outside, true)), FORBIDDEN);
    assert_eq!(
        code(watch::arm(&c, &allowed.join("missing"), false)),
        Some("ENOENT")
    );
}

#[test]
fn a_batch_folds_the_changes_of_one_path() {
    let p = |n: &str| PathBuf::from(n);
    let ch = |kind, path: &str| Change {
        kind,
        path: p(path),
        from: None,
    };
    let folded = watch::coalesce(
        vec![
            ch(ChangeKind::Created, "a"),
            ch(ChangeKind::Modified, "a"),
            ch(ChangeKind::Removed, "a"),
            ch(ChangeKind::Removed, "b"),
            ch(ChangeKind::Created, "b"),
            ch(ChangeKind::Modified, "c"),
            ch(ChangeKind::Modified, "c"),
            ch(ChangeKind::Removed, "d"),
            ch(ChangeKind::Created, "d"),
            ch(ChangeKind::Removed, "d"),
        ],
        None,
    );
    assert_eq!(
        folded,
        [
            ch(ChangeKind::Modified, "b"),
            ch(ChangeKind::Modified, "c"),
            ch(ChangeKind::Removed, "d"),
        ]
    );
}

/// Changes seen until `marker` shows, so everything before it has been settled.
fn until_marker(w: &watch::Watch, root: &Path) -> Vec<Change> {
    let marker = root.join("marker.txt");
    std::fs::write(&marker, b"x").unwrap();
    let got = seen(w, |c| touched(c, &marker));
    assert!(touched(&got, &marker), "{got:?}");
    got
}

#[test]
fn a_moved_watched_folder_ends_the_watch_and_tells_nothing_from_its_new_place() {
    let _w = watching();
    let s = Scratch::new("watchmoved");
    let granted = s.dir("granted");
    let private = s.dir("private");
    let root = s.dir("granted/proj");
    let g = grants(&[&granted], &[]);
    let c = check(&g);
    let w = watch::arm(&c, &root, true).unwrap();
    let moved = private.join("proj");
    std::fs::rename(&root, &moved).unwrap();
    std::fs::write(moved.join("secret.txt"), b"secret").unwrap();
    let got = seen(&w, |c| has(c, ChangeKind::Removed, &root));
    assert!(has(&got, ChangeKind::Removed, &root), "{got:?}");
    assert!(got.iter().all(|c| c.path == root), "{got:?}");
    assert!(w.is_closed());
    assert!(!watch::watched(&root));
}

#[test]
fn a_removed_watched_folder_ends_the_watch() {
    let _w = watching();
    let s = Scratch::new("watchremoved");
    let root = s.dir("root");
    let g = grants(&[&s.0], &[]);
    let c = check(&g);
    let w = watch::arm(&c, &root, false).unwrap();
    std::fs::write(root.join("a.txt"), b"x").unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let got = seen(&w, |c| has(c, ChangeKind::Removed, &root));
    assert!(has(&got, ChangeKind::Removed, &root), "{got:?}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !w.is_closed() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(w.is_closed());
}

#[test]
fn a_rename_into_the_watch_does_not_name_a_closed_source() {
    let _w = watching();
    let s = Scratch::new("watchrenamein");
    let root = s.dir("root");
    let host = s.dir("root/storage");
    let outside = s.dir("outside");
    let g = Grants {
        host: vec![host.clone()],
        ..grants(&[&root], &[])
    };
    let c = check(&g);
    let w = watch::arm(&c, &root, true).unwrap();
    std::fs::write(outside.join("x.txt"), b"x").unwrap();
    std::fs::write(host.join("y.txt"), b"y").unwrap();
    let x = root.join("x.txt");
    let y = root.join("y.txt");
    std::fs::rename(outside.join("x.txt"), &x).unwrap();
    std::fs::rename(host.join("y.txt"), &y).unwrap();
    let mut got = seen(&w, |c| {
        c.iter().any(|c| c.path == x) && c.iter().any(|c| c.path == y)
    });
    got.extend(until_marker(&w, &root));
    assert!(got.iter().any(|c| c.path == x), "{got:?}");
    assert!(got.iter().any(|c| c.path == y), "{got:?}");
    assert!(
        got.iter()
            .all(|c| c.from.is_none() && !c.path.starts_with(&host)),
        "{got:?}"
    );
    w.discard();
}

#[test]
fn nested_watches_each_hear_a_change_once() {
    let _w = watching();
    let s = Scratch::new("watchnested");
    let root = s.dir("root");
    let inner = s.dir("root/c");
    let g = grants(&[&root], &[]);
    let c = check(&g);
    let outer = watch::arm(&c, &root, true).unwrap();
    let nested = watch::arm(&c, &inner, false).unwrap();
    let f = inner.join("f.txt");
    std::fs::write(&f, b"x").unwrap();
    std::fs::remove_file(&f).unwrap();
    let got = until_marker(&outer, &root);
    let first = got.iter().find(|c| c.path == f).map(|c| c.kind);
    assert_ne!(first, Some(ChangeKind::Removed), "{got:?}");
    nested.discard();
    outer.discard();
}

#[test]
fn a_recursive_watch_does_not_follow_a_link_out() {
    for &kind in DIR_LINKS {
        let _w = watching();
        let s = Scratch::new("watchlink");
        let root = s.dir("root");
        let outside = s.dir("outside");
        if !dir_link(kind, &outside, &root.join("out")) {
            continue;
        }
        let g = grants(&[&root, &outside], &[]);
        let c = check(&g);
        let w = watch::arm(&c, &root, true).unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
        let got = until_marker(&w, &root);
        let out = root.join("out");
        assert!(
            !got.iter()
                .any(|c| c.path.starts_with(&out) && c.path != out),
            "{kind:?}: {got:?}"
        );
        w.discard();
    }
}

#[test]
fn a_folder_moved_into_a_recursive_watch_shows_what_it_holds() {
    let _w = watching();
    let s = Scratch::new("watchmovedin");
    let root = s.dir("root");
    let inner = s.dir("staging/pack/inner");
    let big = s.dir("staging/big");
    std::fs::write(inner.parent().unwrap().join("a.txt"), b"a").unwrap();
    std::fs::write(inner.join("b.txt"), b"b").unwrap();
    for i in 0..4200 {
        std::fs::write(big.join(format!("{i}.txt")), b"x").unwrap();
    }
    let g = grants(&[&s.0], &[]);
    let c = check(&g);
    let w = watch::arm(&c, &root, true).unwrap();
    let pack = root.join("pack");
    std::fs::rename(inner.parent().unwrap(), &pack).unwrap();
    let held = [
        pack.join("a.txt"),
        pack.join("inner"),
        pack.join("inner").join("b.txt"),
    ];
    let got = seen(&w, |c| held.iter().all(|p| has(c, ChangeKind::Created, p)));
    for p in &held {
        assert!(has(&got, ChangeKind::Created, p), "{p:?}: {got:?}");
    }
    std::fs::rename(&big, root.join("big")).unwrap();
    let got = seen(&w, |c| has(c, ChangeKind::Rescan, &root));
    assert!(has(&got, ChangeKind::Rescan, &root), "{got:?}");
    w.discard();
}

#[test]
fn a_watched_file_named_like_a_swap_file_is_heard() {
    let _w = watching();
    let s = Scratch::new("watchswapname");
    let dir = s.dir("dir");
    let file = dir.join("notes.vnswap-1");
    std::fs::write(&file, b"one").unwrap();
    let g = grants(&[&dir], &[]);
    let c = check(&g);
    let w = watch::arm(&c, &file, false).unwrap();
    std::fs::write(&file, b"two").unwrap();
    let got = seen(&w, |c| touched(c, &file));
    assert!(touched(&got, &file), "{got:?}");
    w.discard();
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_name_js_cannot_hold_is_a_rescan_of_its_folder() {
    let _w = watching();
    let s = Scratch::new("watchname");
    let root = s.dir("root");
    #[cfg(windows)]
    let name = {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0xD800, u16::from(b'a')])
    };
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![0xff, b'a'])
    };
    let g = grants(&[&root], &[]);
    let c = check(&g);
    let w = watch::arm(&c, &root, true).unwrap();
    std::fs::write(root.join(&name), b"x").unwrap();
    let got = seen(&w, |c| has(c, ChangeKind::Rescan, &root));
    assert!(has(&got, ChangeKind::Rescan, &root), "{got:?}");
    assert!(got.iter().all(|c| c.path.to_str().is_some()), "{got:?}");
    w.discard();
}

#[test]
fn a_full_backlog_keeps_its_last_error() {
    let changes = |n: &str| {
        watch::Batch::Changes(vec![Change {
            kind: ChangeKind::Modified,
            path: PathBuf::from(n),
            from: None,
        }])
    };
    let mut queue: std::collections::VecDeque<watch::Batch> =
        (0..40).map(|i| changes(&i.to_string())).collect();
    queue.push_back(watch::Batch::Failed(Failure::new("Error", "EIO", "lost")));
    queue.extend((0..40).map(|i| changes(&i.to_string())));
    let rescan = Change {
        kind: ChangeKind::Rescan,
        path: PathBuf::from("root"),
        from: None,
    };
    watch::fold_backlog(&mut queue, rescan.clone());
    assert_eq!(queue.len(), 2);
    assert!(matches!(&queue[0], watch::Batch::Changes(c) if c == &[rescan]));
    assert!(matches!(&queue[1], watch::Batch::Failed(f) if f.code == Some("EIO")));
}

#[test]
fn stale_flags_end_a_batch_as_the_disk_is() {
    let ch = |kind, path: &str| Change {
        kind,
        path: PathBuf::from(path),
        from: None,
    };
    // FSEvents: "a" was made in an earlier batch and is now removed, its made flag sent again;
    // "b" was removed and made again.
    let gone: std::collections::HashSet<PathBuf> = [PathBuf::from("a")].into();
    let folded = watch::coalesce(
        vec![
            ch(ChangeKind::Created, "a"),
            ch(ChangeKind::Modified, "a"),
            ch(ChangeKind::Removed, "a"),
            ch(ChangeKind::Removed, "b"),
            ch(ChangeKind::Created, "b"),
            ch(ChangeKind::Modified, "b"),
        ],
        Some(&gone),
    );
    assert_eq!(
        folded,
        [ch(ChangeKind::Removed, "a"), ch(ChangeKind::Modified, "b")]
    );
    let present = std::collections::HashSet::new();
    let folded = watch::coalesce(
        vec![ch(ChangeKind::Created, "c"), ch(ChangeKind::Removed, "c")],
        Some(&present),
    );
    assert_eq!(folded, [ch(ChangeKind::Modified, "c")]);
}

fn isolate_scope(owner: Arc<Plugin>) -> super::live::Scope {
    Some(crate::permissions::Scope::new(
        Default::default(),
        Vec::new(),
        Vec::new(),
        owner,
    ))
}

#[test]
fn a_call_of_an_isolate_that_has_ended_is_answered_without_running() {
    let plugin = Arc::new(Plugin::default());
    let scope = isolate_scope(plugin.clone());
    plugin.ended.store(true, Ordering::Release);
    let (sent, got) = std::sync::mpsc::channel();
    let pool = sent.clone();
    super::live::submit_for(&scope, Box::new(move |runs| pool.send(runs).unwrap()));
    Lane::of(scope).push(Box::new(move |runs| sent.send(runs).unwrap()));
    for _ in 0..2 {
        let runs = got.recv_timeout(std::time::Duration::from_secs(10));
        assert_eq!(runs, Ok(false));
    }
}

#[test]
fn isolates_busy_on_every_worker_leave_one_to_the_app() {
    use std::time::{Duration, Instant};
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let hold = Arc::new(std::sync::Mutex::new(hold));
    let started = Arc::new(AtomicUsize::new(0));
    let scopes = [isolate_scope(Arc::default()), isolate_scope(Arc::default())];
    for scope in &scopes {
        for _ in 0..3 {
            let (hold, started) = (hold.clone(), started.clone());
            super::live::submit_for(
                scope,
                Box::new(move |_| {
                    started.fetch_add(1, Ordering::AcqRel);
                    let _ = hold.lock().unwrap().recv();
                }),
            );
        }
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while started.load(Ordering::Acquire) < 3 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(200));
    let (sent, got) = std::sync::mpsc::channel();
    super::live::submit(Box::new(move |runs| sent.send(runs).unwrap()));
    let app = got.recv_timeout(Duration::from_secs(5));
    for _ in 0..6 {
        let _ = release.send(());
    }
    assert_eq!(app, Ok(true), "the app's call waited behind the isolates'");
}

#[test]
fn an_isolate_has_a_bounded_number_of_calls_and_bytes_in_flight() {
    let plugin = Plugin::with_budget(super::live::ISOLATE_JOBS + 10);
    let scope = isolate_scope(plugin.clone());
    let tickets = (0..super::live::ISOLATE_JOBS)
        .map(|_| super::live::admit(&scope, "fs.test", 1).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        code(super::live::admit(&scope, "fs.test", 0)),
        Some("EAGAIN")
    );
    assert!(super::live::admit(&None, "fs.test", 0).is_ok());
    drop(tickets);
    assert_eq!(plugin.held.load(Ordering::Acquire), 0);
    assert_eq!(
        code(super::live::admit(
            &scope,
            "fs.test",
            super::live::ISOLATE_JOBS + 11
        )),
        Some("ENOMEM")
    );
    assert_eq!(plugin.held.load(Ordering::Acquire), 0);
}

#[test]
fn an_isolate_holds_only_its_share_of_file_handles() {
    let _slots = slots();
    let scope = isolate_scope(Arc::default());
    let held = std::iter::from_fn(|| handle::Slot::take_for(&scope))
        .take(handle::LIMIT)
        .collect::<Vec<_>>();
    assert!(held.len() < handle::LIMIT / 2, "{}", held.len());
    assert!(handle::Slot::take_for(&isolate_scope(Arc::default())).is_some());
    assert!(handle::Slot::take_for(&None).is_some());
    drop(held);
    assert!(handle::Slot::take_for(&scope).is_some());
}

#[test]
fn an_isolate_holds_only_its_share_of_watchers() {
    let _w = watching();
    let s = Scratch::new("isolate-watchers");
    let data = s.dir("data");
    let mut g = grants(&[], &[]);
    g.own.push(data.clone());
    isolated(&mut g, &[&data], &[], Arc::default());
    let c = check(&g);
    let mut open = Vec::new();
    let refused = loop {
        match watch::arm(&c, &data, false) {
            Ok(w) => open.push(w),
            Err(f) => break f,
        }
        assert!(open.len() < watch::LIMIT, "no isolate share");
    };
    assert_eq!(refused.code, Some("EMFILE"));
    assert!(open.len() < watch::LIMIT / 2);
    let app = grants(&[&data], &[]);
    watch::arm(&check(&app), &data, false).unwrap().discard();
    for w in open {
        w.discard();
    }
}

#[test]
fn an_isolate_watch_hears_a_rewrite_that_keeps_size_and_time() {
    let _w = watching();
    let s = Scratch::new("isolate-rewrite");
    let data = s.dir("data");
    let file = data.join("state.bin");
    std::fs::write(&file, b"aaaa").unwrap();
    let mut g = grants(&[], &[]);
    g.own.push(data.clone());
    isolated(&mut g, &[&data], &[], Arc::default());
    let w = watch::arm(&check(&g), &data, false).unwrap();
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    let next = data.join("next.bin");
    std::fs::write(&next, b"bbbb").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&next)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    std::fs::rename(&next, &file).unwrap();
    let got = seen(&w, |c| touched(c, &file));
    assert!(touched(&got, &file), "{got:?}");
    w.discard();
}

#[test]
fn an_isolate_path_outside_its_roots_as_written_is_refused_even_through_a_link_in() {
    for &kind in DIR_LINKS {
        let s = Scratch::new("isolate-lexical");
        let granted = s.dir("data/granted");
        let elsewhere = s.dir("data/elsewhere");
        std::fs::write(granted.join("f"), b"x").unwrap();
        if !dir_link(kind, &granted, &elsewhere.join("in")) {
            continue;
        }
        let mut g = grants(&[], &[]);
        g.own.push(s.0.join("data"));
        isolated(&mut g, &[&granted], &[], Arc::default());
        let c = check(&g);
        assert_eq!(ops::read_bytes(&c, &granted.join("f")).unwrap(), b"x");
        assert_eq!(
            code(ops::read_bytes(&c, &elsewhere.join("in/f"))),
            FORBIDDEN,
            "{kind:?}"
        );
    }
}

#[test]
fn an_atomic_write_needs_the_folder_its_temporary_file_goes_in() {
    let s = Scratch::new("isolate-atomic");
    let data = s.dir("data");
    let folder = s.dir("data/folder");
    let file = data.join("only.txt");
    std::fs::write(&file, b"old").unwrap();
    let mut g = grants(&[], &[]);
    g.own.push(data.clone());
    isolated(&mut g, &[], &[&file, &folder], Arc::default());
    let c = check(&g);
    let atomic = WriteOptions {
        atomic: true,
        ..WriteOptions::default()
    };
    assert_eq!(
        code(ops::write(&c, &file, bytes(b"new"), atomic)),
        FORBIDDEN
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"old");
    assert_eq!(
        std::fs::read_dir(&data).unwrap().count(),
        2,
        "a temporary file was left"
    );
    ops::write(&c, &file, bytes(b"new"), WriteOptions::default()).unwrap();
    ops::write(&c, &folder.join("a.txt"), bytes(b"a"), atomic).unwrap();
    assert_eq!(std::fs::read(folder.join("a.txt")).unwrap(), b"a");
}

fn nested(root: &Path, depth: usize) -> PathBuf {
    let mut p = root.to_path_buf();
    for _ in 0..depth {
        p.push("d");
    }
    p
}

#[test]
fn an_isolate_copies_and_removes_a_tree_one_level_at_a_time_up_to_a_depth() {
    let s = Scratch::new("isolate-deep");
    let data = s.dir("data");
    let plugin = Arc::new(Plugin::default());
    let mut g = grants(&[], &[]);
    g.own.push(data.clone());
    isolated(&mut g, &[], &[&data], plugin.clone());
    let c = check(&g);
    let shallow = data.join("shallow");
    std::fs::create_dir_all(nested(&shallow, 20)).unwrap();
    std::fs::write(nested(&shallow, 20).join("f"), b"x").unwrap();
    ops::copy(&c, &shallow, &data.join("copy"), false, true).unwrap();
    assert_eq!(
        std::fs::read(nested(&data.join("copy"), 20).join("f")).unwrap(),
        b"x"
    );
    ops::remove(&c, &data.join("copy"), true, false).unwrap();
    assert!(!data.join("copy").exists());

    let deep = data.join("deep");
    let bottom = nested(&deep, super::confined::MOST_DEPTH + 8);
    std::fs::create_dir_all(&bottom).unwrap();
    assert_eq!(
        code(ops::copy(&c, &deep, &data.join("deep-copy"), false, true)),
        Some("ENAMETOOLONG")
    );
    assert_eq!(
        code(ops::remove(&c, &deep, true, false)),
        Some("ENAMETOOLONG")
    );
    assert!(bottom.exists());

    plugin.ended.store(true, Ordering::Release);
    assert_eq!(
        code(ops::copy(&c, &shallow, &data.join("late"), false, true)),
        Some("ECANCELED")
    );
}

/// How an isolate opens a cloud or deduplicated file again for the system to fill in: relative to
/// the folder it holds, never by a name that leaves it.
#[cfg(windows)]
#[test]
fn an_entry_opened_with_its_reparse_point_processed_stays_in_its_folder() {
    use std::io::{Read, Write};
    let s = Scratch::new("processed");
    let data = s.dir("data");
    let file = data.join("f.txt");
    std::fs::write(&file, b"content").unwrap();
    std::fs::write(s.0.join("outside.txt"), b"secret").unwrap();
    let entry = super::confined::Entry::at(&file).unwrap();
    let mut text = String::new();
    entry
        .open_processed(ops::Open::Read)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "content");
    entry
        .open_processed(ops::Open::Write { new: false })
        .unwrap()
        .write_all(b"new")
        .unwrap();
    entry
        .open_processed(ops::Open::Append)
        .unwrap()
        .write_all(b"er")
        .unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"newer");
    for name in ["..\\outside.txt", "../outside.txt", "..", "data\\f.txt"] {
        let escape = super::confined::Entry {
            parent: entry.parent.try_clone().unwrap(),
            name: name.into(),
        };
        assert!(escape.open_processed(ops::Open::Read).is_err(), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_rename_that_keeps_the_target_links_then_unlinks_where_there_is_no_exclusive_rename() {
    let s = Scratch::new("link-rename");
    let dir = s.dir("d");
    std::fs::write(dir.join("a"), b"a").unwrap();
    std::fs::write(dir.join("taken"), b"t").unwrap();
    s.dir("d/folder");
    let at = |n: &str| super::confined::Entry::at(&dir.join(n)).unwrap();
    let swap = |from: &str, to: &str| {
        let (from, to) = (at(from), at(to));
        from.link_then_unlink(&from.c_name().unwrap(), &to, &to.c_name().unwrap())
    };
    assert_eq!(
        swap("a", "taken").unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(dir.join("a")).unwrap(), b"a");
    assert_eq!(std::fs::read(dir.join("taken")).unwrap(), b"t");
    swap("a", "free").unwrap();
    assert!(!dir.join("a").exists());
    assert_eq!(std::fs::read(dir.join("free")).unwrap(), b"a");
    assert!(swap("folder", "moved").is_err());
    assert!(dir.join("folder").is_dir());
}
