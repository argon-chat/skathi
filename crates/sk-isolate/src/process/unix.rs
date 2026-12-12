use super::*;
#[cfg(target_os = "macos")]
use std::os::fd::AsRawFd;
use std::os::fd::OwnedFd;
#[cfg(target_os = "linux")]
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::net::UnixStream;

pub struct Child {
    pid: libc::pid_t,
    status: Option<i64>,
    reaped_elsewhere: bool,
    #[cfg(target_os = "linux")]
    pidfd: Option<OwnedFd>,
    #[cfg(target_os = "linux")]
    group: Option<Cgroup>,
}

/// A cgroup beside the host's own, with the helper's memory limit set before the helper joins it.
#[cfg(target_os = "linux")]
struct Cgroup {
    dir: std::path::PathBuf,
    procs: File,
}

#[cfg(target_os = "linux")]
impl Cgroup {
    fn create(limit: Option<u64>) -> io::Result<Self> {
        use std::{
            ffi::CString,
            fs,
            os::unix::ffi::OsStrExt,
            sync::atomic::{AtomicU64, Ordering},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let membership = fs::read_to_string("/proc/self/cgroup")?;
        let relative = membership
            .lines()
            .find_map(|s| s.strip_prefix("0::/"))
            .ok_or_else(|| io::Error::other("No unified cgroup"))?;
        if Path::new(relative)
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return Err(io::Error::other(
                "The cgroup is outside the delegated subtree",
            ));
        }
        // The host's cgroup holds processes, so a child of it gets no memory controller.
        let own = Path::new("/sys/fs/cgroup").join(relative);
        let base = own
            .parent()
            .filter(|_| !relative.is_empty())
            .unwrap_or(&own);
        // Moving the helper needs write access to the common ancestor's process list.
        let ancestor = CString::new(base.join("cgroup.procs").as_os_str().as_bytes())?;
        // SAFETY: the path is a valid C string.
        if unsafe { libc::access(ancestor.as_ptr(), libc::W_OK) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let dir = base.join(format!(
            "sk-isolate-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir)?;
        let made = |dir: &Path| -> io::Result<File> {
            let max = fs::OpenOptions::new()
                .write(true)
                .open(dir.join("memory.max"));
            match (max, limit) {
                (Ok(mut max), Some(n)) => io::Write::write_all(&mut max, n.to_string().as_bytes())?,
                (Ok(_), None) => (),
                (Err(e), _) => return Err(e),
            }
            fs::OpenOptions::new()
                .write(true)
                .open(dir.join("cgroup.procs"))
        };
        match made(&dir) {
            Ok(procs) => Ok(Self { dir, procs }),
            Err(e) => {
                let _ = fs::remove_dir(&dir);
                Err(e)
            }
        }
    }
}
#[cfg(target_os = "linux")]
impl Drop for Cgroup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.dir);
    }
}

pub fn memory_mode() -> &'static str {
    #[cfg(target_os = "linux")]
    if Cgroup::create(None).is_ok() {
        return "hard";
    }
    "polled"
}

/// Why this host cannot start helpers, if it cannot.
pub fn unavailable() -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    {
        static OUTSIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        (!*OUTSIDE.get_or_init(outside_app_sandbox))
            .then_some("Process isolates are unavailable under the macOS App Sandbox.")
    }
    #[cfg(target_os = "linux")]
    {
        static CLOEXEC_RANGE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // SAFETY: the range holds no descriptor, so a supporting kernel changes nothing.
        let supported = *CLOEXEC_RANGE.get_or_init(|| unsafe {
            libc::syscall(
                libc::SYS_close_range,
                u32::MAX - 1,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) == 0
        });
        (!supported).then_some(
            "Process isolates need Linux 5.11 or later to keep the app's descriptors out of the helper.",
        )
    }
}

#[cfg(target_os = "macos")]
fn outside_app_sandbox() -> bool {
    use std::{
        ffi::{c_char, c_void},
        ptr::null,
    };
    type Ref = *const c_void;
    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        fn SecTaskCreateFromSelf(allocator: Ref) -> Ref;
        fn SecTaskCopyValueForEntitlement(task: Ref, entitlement: Ref, error: *mut Ref) -> Ref;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: Ref, string: *const c_char, encoding: u32) -> Ref;
        fn CFBooleanGetTypeID() -> usize;
        fn CFGetTypeID(value: Ref) -> usize;
        fn CFBooleanGetValue(value: Ref) -> u8;
        fn CFRelease(value: Ref);
    }
    // SAFETY: Create and Copy return owned CF objects. Read a Boolean only after checking its type.
    unsafe {
        let task = SecTaskCreateFromSelf(null());
        if task.is_null() {
            return false;
        }
        let key = CFStringCreateWithCString(
            null(),
            c"com.apple.security.app-sandbox".as_ptr(),
            0x0800_0100,
        );
        if key.is_null() {
            CFRelease(task);
            return false;
        }
        let mut error = null();
        let value = SecTaskCopyValueForEntitlement(task, key, &mut error);
        CFRelease(key);
        CFRelease(task);
        if !error.is_null() {
            CFRelease(error);
            if !value.is_null() {
                CFRelease(value);
            }
            return false;
        }
        if value.is_null() {
            return true;
        }
        let outside = CFGetTypeID(value) == CFBooleanGetTypeID() && CFBooleanGetValue(value) == 0;
        CFRelease(value);
        outside
    }
}

pub(super) fn launch(exe: &Path, memory: Option<u64>) -> io::Result<Spawned> {
    let (parent, guest) = UnixStream::pair()?;
    let input = File::from(OwnedFd::from(parent.try_clone()?));
    let output = File::from(OwnedFd::from(parent));
    #[cfg(target_os = "linux")]
    let group = memory.and_then(|limit| Cgroup::create(Some(limit)).ok());
    #[cfg(target_os = "linux")]
    let pid = start(exe, guest, group.as_ref().map(|g| g.procs.as_raw_fd()))?;
    #[cfg(target_os = "macos")]
    let pid = start(exe, guest)?;
    let child = Child {
        pid,
        status: None,
        reaped_elsewhere: false,
        #[cfg(target_os = "linux")]
        pidfd: {
            // SAFETY: a successful pidfd_open returns a new file descriptor owned by the supervisor.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as i32) })
        },
        #[cfg(target_os = "linux")]
        group,
    };
    #[cfg(target_os = "macos")]
    let _ = memory;
    Ok(Spawned {
        child,
        input,
        output,
    })
}

#[cfg(target_os = "linux")]
fn start(
    exe: &Path,
    guest: UnixStream,
    cgroup: Option<std::os::fd::RawFd>,
) -> io::Result<libc::pid_t> {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::from(OwnedFd::from(guest.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(guest)))
        .stderr(Stdio::null());
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: only async-signal-safe syscalls run between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                || libc::getppid() != parent
                || libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
            {
                return Err(io::Error::last_os_error());
            }
            // Joining before exec charges every page of the helper image to its limited cgroup.
            if let Some(fd) = cgroup
                && libc::write(fd, b"0".as_ptr().cast(), 1) != 1
            {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(
                libc::SYS_close_range,
                3u32,
                u32::MAX,
                libc::CLOSE_RANGE_CLOEXEC,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok(cmd.spawn()?.id() as libc::pid_t)
}

#[cfg(target_os = "macos")]
fn start(exe: &Path, guest: UnixStream) -> io::Result<libc::pid_t> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt, ptr};
    unsafe extern "C" {
        fn posix_spawn_file_actions_addchdir_np(
            actions: *mut libc::posix_spawn_file_actions_t,
            path: *const libc::c_char,
        ) -> libc::c_int;
    }
    let exe = CString::new(exe.as_os_str().as_bytes())?;
    let argv = [
        exe.as_ptr().cast_mut(),
        c"--sk-isolate".as_ptr().cast_mut(),
        ptr::null_mut(),
    ];
    let env = [ptr::null_mut()];
    let mut pid = 0;
    let check = |code| {
        if code == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(code))
        }
    };
    // SAFETY: argv, env, attributes and file actions stay live through posix_spawn.
    unsafe {
        let (mut actions, mut attr) = (ptr::null_mut(), ptr::null_mut());
        check(libc::posix_spawn_file_actions_init(&mut actions))?;
        let result = (|| {
            check(libc::posix_spawnattr_init(&mut attr))?;
            check(libc::posix_spawnattr_setflags(
                &mut attr,
                libc::POSIX_SPAWN_CLOEXEC_DEFAULT as i16,
            ))?;
            for fd in [0, 1] {
                check(libc::posix_spawn_file_actions_adddup2(
                    &mut actions,
                    guest.as_raw_fd(),
                    fd,
                ))?;
            }
            check(libc::posix_spawn_file_actions_addopen(
                &mut actions,
                2,
                c"/dev/null".as_ptr(),
                libc::O_WRONLY,
                0,
            ))?;
            check(posix_spawn_file_actions_addchdir_np(
                &mut actions,
                c"/".as_ptr(),
            ))?;
            check(libc::posix_spawn(
                &mut pid,
                exe.as_ptr(),
                &actions,
                &attr,
                argv.as_ptr(),
                env.as_ptr(),
            ))
        })();
        if !attr.is_null() {
            libc::posix_spawnattr_destroy(&mut attr);
        }
        libc::posix_spawn_file_actions_destroy(&mut actions);
        result?;
    }
    Ok(pid)
}

impl Child {
    pub fn cpu_time(&self) -> io::Result<std::time::Duration> {
        #[cfg(target_os = "linux")]
        {
            let stat = std::fs::read_to_string(format!("/proc/{}/stat", self.pid))?;
            let (_, rest) = stat
                .rsplit_once(')')
                .ok_or_else(|| io::Error::other("Missing helper process statistics"))?;
            let mut fields = rest.split_whitespace().skip(11);
            let mut ticks = || {
                fields
                    .next()
                    .and_then(|n| n.parse::<u64>().ok())
                    .ok_or_else(|| io::Error::other("Missing helper CPU time"))
            };
            let total = ticks()?.saturating_add(ticks()?);
            // SAFETY: this constant selects the process clock tick rate.
            let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
            if hz <= 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(std::time::Duration::from_secs_f64(total as f64 / hz as f64))
        }
        #[cfg(target_os = "macos")]
        {
            #[repr(C)]
            struct Timebase {
                numer: u32,
                denom: u32,
            }
            unsafe extern "C" {
                fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
            }
            let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
            let mut base = Timebase { numer: 0, denom: 0 };
            // SAFETY: the flavor selects the layout of info; the timebase output is writable.
            unsafe {
                if libc::proc_pid_rusage(self.pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast())
                    != 0
                {
                    return Err(io::Error::last_os_error());
                }
                if mach_timebase_info(&mut base) != 0 || base.denom == 0 {
                    return Err(io::Error::other("Missing the Mach timebase"));
                }
                let info = info.assume_init();
                // The times are in Mach absolute time units, which are not nanoseconds on Apple silicon.
                let ticks = u128::from(info.ri_user_time) + u128::from(info.ri_system_time);
                let nanos = ticks * u128::from(base.numer) / u128::from(base.denom);
                Ok(std::time::Duration::from_nanos(
                    u64::try_from(nanos).unwrap_or(u64::MAX),
                ))
            }
        }
    }
    pub fn kill(&mut self) -> io::Result<()> {
        if self.try_wait()?.is_some() {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.pidfd {
            // SAFETY: the kernel binds this descriptor to the original process, across PID reuse.
            if unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    libc::SIGKILL,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            } != 0
            {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::ESRCH) {
                    return Err(e);
                }
            }
            return Ok(());
        }
        // SAFETY: waitpid just confirmed this pid is still our child.
        if unsafe { libc::kill(self.pid, libc::SIGKILL) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    fn wait(&mut self, options: i32) -> io::Result<Option<i64>> {
        if self.status.is_some() {
            return Ok(self.status);
        }
        let mut status = 0;
        loop {
            // SAFETY: waitpid writes the status of our own child.
            let pid = unsafe { libc::waitpid(self.pid, &mut status, options) };
            if pid == 0 {
                return Ok(None);
            }
            if pid > 0 {
                self.status = Some(if libc::WIFSIGNALED(status) {
                    -i64::from(libc::WTERMSIG(status))
                } else {
                    i64::from(libc::WEXITSTATUS(status))
                });
                return Ok(self.status);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ECHILD) {
                self.reaped_elsewhere = true;
                self.status = Some(0);
                return Ok(self.status);
            }
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
    pub fn try_wait(&mut self) -> io::Result<Option<i64>> {
        self.wait(libc::WNOHANG)
    }
    pub fn exit_code(&self, status: i64) -> Option<i64> {
        (!self.reaped_elsewhere).then_some(status)
    }
    pub fn resident(&self) -> io::Result<u64> {
        #[cfg(target_os = "linux")]
        {
            let stat = std::fs::read_to_string(format!("/proc/{}/statm", self.pid))?;
            let pages = stat
                .split_whitespace()
                .nth(1)
                .and_then(|n| n.parse::<u64>().ok())
                .ok_or_else(|| io::Error::other("Missing helper RSS"))?;
            // SAFETY: sysconf takes a constant query.
            Ok(pages * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64)
        }
        #[cfg(target_os = "macos")]
        {
            let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::uninit();
            // SAFETY: the flavor selects the size and layout of usage.
            unsafe {
                if libc::proc_pid_rusage(self.pid, libc::RUSAGE_INFO_V2, usage.as_mut_ptr().cast())
                    != 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(usage.assume_init().ri_phys_footprint)
            }
        }
    }
    pub fn memory_exceeded(&self) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(group) = &self.group {
            return std::fs::read_to_string(group.dir.join("memory.events")).is_ok_and(|s| {
                s.lines()
                    .any(|l| l.strip_prefix("oom ").is_some_and(|n| n != "0"))
            });
        }
        false
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        if self.status.is_none() {
            let _ = self.kill();
            let _ = self.wait(0);
        }
    }
}

pub fn watch_parent() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    // SAFETY: dumpability resets on exec and must be cleared in the helper.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "macos")]
    {
        let parent = std::os::unix::process::parent_id();
        if parent <= 1 {
            return Err(io::Error::other("The helper's parent has exited"));
        }
        std::thread::Builder::new()
            .name("sk-isolate-parent".into())
            .spawn(move || {
                // SAFETY: this thread owns the kqueue and watches the direct parent recorded before startup.
                unsafe {
                    let queue = libc::kqueue();
                    let mut event = libc::kevent {
                        ident: parent as _,
                        filter: libc::EVFILT_PROC,
                        flags: libc::EV_ADD,
                        fflags: libc::NOTE_EXIT,
                        data: 0,
                        udata: std::ptr::null_mut(),
                    };
                    if queue >= 0
                        && libc::kevent(queue, &event, 1, std::ptr::null_mut(), 0, std::ptr::null())
                            == 0
                        && std::os::unix::process::parent_id() == parent
                    {
                        loop {
                            if libc::kevent(
                                queue,
                                std::ptr::null(),
                                0,
                                &mut event,
                                1,
                                std::ptr::null(),
                            ) >= 0
                                || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                            {
                                break;
                            }
                        }
                    }
                    std::process::exit(1);
                }
            })?;
    }
    Ok(())
}
