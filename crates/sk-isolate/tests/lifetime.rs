use sk_isolate::{
    process::{self, Child},
    wire,
};
use std::{
    io::{self, Read, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn resources() -> usize {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
        let mut count = 0;
        // SAFETY: count is writable and the pseudo-handle names the test process.
        assert_ne!(
            unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) },
            0
        );
        count as usize
    }
    #[cfg(unix)]
    {
        std::fs::read_dir("/dev/fd").unwrap().count()
    }
}

fn watchdog(limit: Duration) -> impl Fn(&'static str) {
    use std::sync::{Arc, Mutex};
    let current = Arc::new(Mutex::new(("start", Instant::now())));
    let watched = current.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(100));
        let (name, since) = *watched.lock().unwrap();
        if since.elapsed() > limit {
            eprintln!("The lifetime test is stuck in phase: {name}");
            std::process::exit(101);
        }
    });
    move |name| *current.lock().unwrap() = (name, Instant::now())
}

fn wait(child: &mut Child) -> i64 {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(code) = child.try_wait().unwrap() {
            return code;
        }
        assert!(Instant::now() < until, "Helper did not exit");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(target_os = "linux")]
fn hard_limit_holds_from_exec() {
    if process::memory_mode() != "hard" {
        return;
    }
    let process::Spawned {
        mut child,
        mut input,
        mut output,
    } = process::spawn(Some(256 << 20)).unwrap();
    wire::write_frame(&mut input, b"cgroup").unwrap();
    let len = wire::read_length(&mut output).unwrap();
    let mut own = vec![0; len];
    output.read_exact(&mut own).unwrap();
    let own = String::from_utf8(own).unwrap();
    let group = own.trim().strip_prefix("0::").expect("unified cgroup");
    assert!(
        group.rsplit('/').next().unwrap().starts_with("sk-isolate-"),
        "{own}"
    );
    let max = std::fs::read_to_string(format!("/sys/fs/cgroup{group}/memory.max")).unwrap();
    assert_eq!(max.trim(), (256u64 << 20).to_string());
    wire::write_frame(&mut input, b"close").unwrap();
    assert_eq!(wait(&mut child), 0);
}

fn cycle(kill: bool) {
    let process::Spawned {
        mut child,
        mut input,
        mut output,
    } = process::spawn(None).unwrap();
    wire::write_frame(&mut input, b"hello").unwrap();
    let len = wire::read_length(&mut output).unwrap();
    let mut echoed = vec![0; len];
    output.read_exact(&mut echoed).unwrap();
    assert_eq!(echoed, b"hello");
    if kill {
        child.kill().unwrap();
    } else {
        wire::write_frame(&mut input, b"close").unwrap();
    }
    let code = wait(&mut child);
    assert_eq!(code == 0, !kill);
}

fn owner() -> ! {
    let process::Spawned {
        mut input,
        mut output,
        child: _child,
    } = process::spawn(None).unwrap();
    wire::write_frame(&mut input, b"park").unwrap();
    let mut pid = [0; 4];
    output.read_exact(&mut pid).unwrap();
    io::stdout().write_all(&pid).unwrap();
    io::stdout().flush().unwrap();
    io::stdin().read_exact(&mut [0]).unwrap();
    // Exit skips Child::drop, as a host crash would.
    std::process::exit(0);
}

#[cfg(unix)]
fn embedder_reaps_first() {
    let process::Spawned {
        mut child,
        mut input,
        ..
    } = process::spawn(None).unwrap();
    wire::write_frame(&mut input, b"close").unwrap();
    // SAFETY: this standalone test owns exactly one live child here.
    assert!(unsafe { libc::waitpid(-1, std::ptr::null_mut(), 0) } > 0);
    let status = child.try_wait().unwrap().unwrap();
    assert_eq!(child.exit_code(status), None);
    child.kill().unwrap();
}

#[cfg(windows)]
fn held_pipe_endpoints_do_not_block_shutdown() {
    use std::os::windows::io::OwnedHandle;
    let (reader, held_writer) = io::pipe().unwrap();
    let (held_reader, writer) = io::pipe().unwrap();
    let read = std::thread::spawn(move || {
        let mut file = std::fs::File::from(OwnedHandle::from(reader));
        assert!(file.read_exact(&mut [0]).is_err());
    });
    let write = std::thread::spawn(move || {
        let mut file = std::fs::File::from(OwnedHandle::from(writer));
        assert!(file.write_all(&vec![0; 1 << 20]).is_err());
    });
    let start = Instant::now();
    process::join_pipe_thread(read).unwrap();
    process::join_pipe_thread(write).unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    drop((held_reader, held_writer));
}

fn dies_with_owner() {
    #[cfg(target_os = "linux")]
    // SAFETY: this test reaps the helper after its immediate parent exits.
    assert_eq!(
        unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) },
        0
    );
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        &mut cmd,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
    let mut parent = cmd
        .arg("--lifetime-owner")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut raw = [0; 4];
    parent.stdout.take().unwrap().read_exact(&mut raw).unwrap();
    let pid = u32::from_le_bytes(raw);
    #[cfg(windows)]
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    #[cfg(windows)]
    use windows_sys::Win32::{
        Foundation::WAIT_OBJECT_0,
        System::Threading::{
            OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
            PROCESS_TERMINATE,
        },
    };
    #[cfg(windows)]
    // SAFETY: the owner holds this helper alive until the acknowledgment below.
    let handle = unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
        assert!(!h.is_null());
        OwnedHandle::from_raw_handle(h)
    };
    parent.stdin.take().unwrap().write_all(&[1]).unwrap();
    assert!(parent.wait().unwrap().success());
    #[cfg(windows)]
    // SAFETY: this handle identifies only the helper started by the test.
    unsafe {
        let status = WaitForSingleObject(handle.as_raw_handle(), 5000);
        if status != WAIT_OBJECT_0 {
            TerminateProcess(handle.as_raw_handle(), 1);
        }
        assert_eq!(status, WAIT_OBJECT_0);
    }
    #[cfg(unix)]
    {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            #[cfg(target_os = "linux")]
            // SAFETY: the subreaper owns this orphan and waits only for its pid.
            if unsafe { libc::waitpid(pid as i32, std::ptr::null_mut(), libc::WNOHANG) }
                == pid as i32
            {
                break;
            }
            #[cfg(target_os = "macos")]
            // SAFETY: signal zero checks existence without signalling the process.
            if unsafe { libc::kill(pid as i32, 0) } != 0
                && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                break;
            }
            if Instant::now() >= until {
                // SAFETY: clean up the test helper if parent-death handling regresses.
                unsafe {
                    libc::kill(pid as i32, libc::SIGKILL);
                }
                panic!("Helper survived its owner");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--lifetime-owner") {
        owner();
    }
    if std::env::args().nth(1).as_deref() == Some(process::FLAG) {
        process::watch_parent().unwrap();
        let mut input = io::stdin().lock();
        let mut output = io::stdout().lock();
        while let Ok(n) = wire::read_length(&mut input) {
            let mut data = vec![0; n];
            input.read_exact(&mut data).unwrap();
            if data == b"close" {
                break;
            }
            if data == b"cgroup" {
                let own = std::fs::read("/proc/self/cgroup").unwrap_or_default();
                wire::write_frame(&mut output, &own).unwrap();
                continue;
            }
            if data == b"park" {
                output.write_all(&std::process::id().to_le_bytes()).unwrap();
                output.flush().unwrap();
                loop {
                    std::thread::park();
                }
            }
            wire::write_frame(&mut output, &data).unwrap();
        }
        return;
    }
    io::stdout().flush().unwrap();
    // Helpers die with this process, so exiting on a stuck phase leaves none behind.
    let phase = watchdog(Duration::from_secs(60));
    phase("helper dies with its owner");
    dies_with_owner();
    #[cfg(target_os = "linux")]
    {
        phase("hard memory limit");
        hard_limit_holds_from_exec();
    }
    #[cfg(unix)]
    {
        phase("embedder reaps the helper first");
        embedder_reaps_first();
    }
    #[cfg(windows)]
    {
        phase("held pipe endpoints do not block shutdown");
        held_pipe_endpoints_do_not_block_shutdown();
    }
    phase("first start and close");
    cycle(false);
    let before = resources();
    for i in 0..100 {
        phase("repeated start and teardown");
        cycle(i % 2 == 0);
    }
    assert_eq!(
        resources(),
        before,
        "process handles or pipe endpoints survived teardown"
    );
}
