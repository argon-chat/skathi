use super::*;
use std::ffi::OsStr;
use std::os::windows::{
    ffi::OsStrExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        JobObjects::*,
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::*,
        IO::{CreateIoCompletionPort, GetQueuedCompletionStatus},
    },
};

pub struct Child {
    process: OwnedHandle,
    job: OwnedHandle,
    events: OwnedHandle,
}

/// Serializes the lifetime of inheritable duplicates used by Skathi process launches.
pub fn inherit_stdio_guard() -> std::sync::MutexGuard<'static, ()> {
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SPAWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cancels pending pipe operations after child exit, including a read racing its first syscall.
pub fn join_pipe_thread(thread: std::thread::JoinHandle<()>) -> std::thread::Result<()> {
    while !thread.is_finished() {
        // SAFETY: the join handle owns the thread handle until join below.
        unsafe { windows_sys::Win32::System::IO::CancelSynchronousIo(thread.as_raw_handle()) };
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    thread.join()
}

fn handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller passes a newly created handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}
fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn inherit(h: &impl AsRawHandle) -> io::Result<OwnedHandle> {
    let mut dup = null_mut();
    // SAFETY: the duplicate lives through CreateProcessW.
    unsafe {
        check(DuplicateHandle(
            GetCurrentProcess(),
            h.as_raw_handle(),
            GetCurrentProcess(),
            &mut dup,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        ))?;
    }
    handle(dup)
}
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}
fn set_job<T>(job: &OwnedHandle, class: JOBOBJECTINFOCLASS, info: &T) -> io::Result<()> {
    // SAFETY: info has the layout selected by class at each call site.
    unsafe {
        check(SetInformationJobObject(
            job.as_raw_handle(),
            class,
            std::ptr::from_ref(info).cast(),
            size_of::<T>() as u32,
        ))
    }
}

struct Attributes(Vec<usize>);
impl Attributes {
    fn new(handles: &[HANDLE], job: &[HANDLE]) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: the first call measures the attribute list. All attribute values live through launch.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size);
            let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
            check(InitializeProcThreadAttributeList(
                storage.as_mut_ptr().cast(),
                2,
                0,
                &mut size,
            ))?;
            let mut list = Self(storage);
            for (key, value) in [
                (PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles),
                (PROC_THREAD_ATTRIBUTE_JOB_LIST, job),
            ] {
                check(UpdateProcThreadAttribute(
                    list.ptr(),
                    0,
                    key as usize,
                    value.as_ptr().cast(),
                    size_of_val(value),
                    null_mut(),
                    null(),
                ))?;
            }
            Ok(list)
        }
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: new initialized this attribute list.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}

pub(super) fn launch(exe: &Path, memory: Option<u64>) -> io::Result<Spawned> {
    let (reader, input) = io::pipe()?;
    let (output, writer) = io::pipe()?;
    let root =
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot is missing"))?;
    let cwd = wide(&root);
    let mut env = wide(&std::ffi::OsString::from_iter([
        OsStr::new("SystemRoot="),
        root.as_os_str(),
    ]));
    env.push(0);
    let application = wide(exe.as_os_str());
    let mut command = vec![u16::from(b'"')];
    command.extend(exe.as_os_str().encode_wide());
    command.extend("\" --sk-isolate\0".encode_utf16());
    // SAFETY: the attribute list atomically attaches the child to the non-inheritable job at creation.
    unsafe {
        let job = handle(CreateJobObjectW(null(), null()))?;
        let events = handle(CreateIoCompletionPort(
            windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
            null_mut(),
            0,
            1,
        ))?;
        let notify = JOBOBJECT_ASSOCIATE_COMPLETION_PORT {
            CompletionKey: null_mut(),
            CompletionPort: events.as_raw_handle(),
        };
        set_job(&job, JobObjectAssociateCompletionPortInformation, &notify)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        if let Some(n) = memory {
            limits.ProcessMemoryLimit = usize::try_from(n).map_err(io::Error::other)?;
            limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        }
        set_job(&job, JobObjectExtendedLimitInformation, &limits)?;
        let jobs = [job.as_raw_handle()];
        let nul = File::options().write(true).open("NUL")?;
        let _guard = inherit_stdio_guard();
        let child_in = inherit(&reader)?;
        let child_out = inherit(&writer)?;
        let child_err = inherit(&nul)?;
        let handles = [
            child_in.as_raw_handle(),
            child_out.as_raw_handle(),
            child_err.as_raw_handle(),
        ];
        let mut attrs = Attributes::new(&handles, &jobs)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attrs.ptr();
        let mut pi = PROCESS_INFORMATION::default();
        check(CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            env.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut pi,
        ))?;
        drop(handle(pi.hThread)?);
        Ok(Spawned {
            child: Child {
                process: handle(pi.hProcess)?,
                job,
                events,
            },
            input: File::from(OwnedHandle::from(input)),
            output: File::from(OwnedHandle::from(output)),
        })
    }
}
impl Child {
    pub fn cpu_time(&self) -> io::Result<std::time::Duration> {
        use windows_sys::Win32::Foundation::FILETIME;
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: the four outputs are writable and the helper handle permits process queries.
        unsafe {
            check(GetProcessTimes(
                self.process.as_raw_handle(),
                &mut created,
                &mut exit,
                &mut kernel,
                &mut user,
            ))?;
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Ok(std::time::Duration::from_nanos(
            ticks(kernel)
                .saturating_add(ticks(user))
                .saturating_mul(100),
        ))
    }
    pub fn exit_code(&self, status: i64) -> Option<i64> {
        Some(status)
    }
    pub fn kill(&mut self) -> io::Result<()> {
        // SAFETY: the job belongs to this helper.
        unsafe { check(TerminateJobObject(self.job.as_raw_handle(), 1)) }
    }
    pub fn try_wait(&mut self) -> io::Result<Option<i64>> {
        let mut code = 0;
        // SAFETY: the process handle remains open until drop.
        unsafe {
            match WaitForSingleObject(self.process.as_raw_handle(), 0) {
                WAIT_TIMEOUT => Ok(None),
                WAIT_OBJECT_0 => {
                    check(GetExitCodeProcess(self.process.as_raw_handle(), &mut code))?;
                    Ok(Some(i64::from(code)))
                }
                _ => Err(io::Error::last_os_error()),
            }
        }
    }
    pub fn resident(&self) -> io::Result<u64> {
        let mut info = PROCESS_MEMORY_COUNTERS::default();
        let size = size_of_val(&info) as u32;
        // SAFETY: info has the requested size and the process is open for query.
        unsafe {
            check(K32GetProcessMemoryInfo(
                self.process.as_raw_handle(),
                &mut info,
                size,
            ))?;
        }
        Ok(info.WorkingSetSize as u64)
    }
    pub fn memory_exceeded(&self) -> bool {
        let (mut message, mut key, mut process) = (0, 0, null_mut());
        // SAFETY: job completion packets put the process id in the overlapped field. It is never dereferenced.
        unsafe {
            while GetQueuedCompletionStatus(
                self.events.as_raw_handle(),
                &mut message,
                &mut key,
                &mut process,
                0,
            ) != 0
            {
                if message == 9 {
                    return true;
                }
            }
        }
        false
    }
}
pub fn memory_mode() -> &'static str {
    "hard"
}
/// Why this host cannot start helpers, if it cannot.
pub fn unavailable() -> Option<&'static str> {
    None
}
pub fn watch_parent() -> io::Result<()> {
    Ok(())
}
