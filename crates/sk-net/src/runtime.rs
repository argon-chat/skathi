use std::future::Future;
use std::io;
use std::sync::Mutex;
use std::time::Duration;

use tokio::runtime::{Builder, Handle};
use tokio::task::JoinHandle;

static HANDLE: Mutex<Option<Handle>> = Mutex::new(None);

/// The `sk-net` thread's runtime, started on first use.
pub(crate) fn handle() -> io::Result<Handle> {
    let mut slot = HANDLE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(h) = &*slot {
        return Ok(h.clone());
    }
    let rt = Builder::new_current_thread().enable_all().build()?;
    let handle = rt.handle().clone();
    std::thread::Builder::new()
        .name("sk-net".into())
        .spawn(move || rt.block_on(std::future::pending::<()>()))?;
    raise_fd_limit();
    *slot = Some(handle.clone());
    Ok(handle)
}

pub struct TaskHandle(JoinHandle<()>);

impl TaskHandle {
    pub fn abort(&self) {
        self.0.abort();
    }

    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }
}

/// Runs `task` on the `sk-net` thread, where [`crate::connect`] and [`sleep`] must be awaited.
///
/// # Panics
/// When the thread cannot be started, as [`std::thread::spawn`] does.
pub fn spawn<F: Future<Output = ()> + Send + 'static>(task: F) -> TaskHandle {
    let handle = handle().unwrap_or_else(|e| panic!("the sk-net thread could not start: {e}"));
    TaskHandle(handle.spawn(task))
}

/// A timer of the `sk-net` thread; await it there.
pub async fn sleep(duration: Duration) {
    tokio::time::sleep(duration).await;
}

/// A process's soft limit of open files is often far below its hard one (256 under launchd on
/// macOS), and every socket is a file. Capped, as the programs this process starts inherit it.
#[cfg(unix)]
fn raise_fd_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: a plain out-parameter.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    let want = limit.rlim_max.min(8192);
    if want > limit.rlim_cur {
        limit.rlim_cur = want;
        // SAFETY: as above; a refusal leaves the limit as it was.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) };
    }
}

#[cfg(not(unix))]
fn raise_fd_limit() {}
