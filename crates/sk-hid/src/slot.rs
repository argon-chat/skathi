//! One native call at a time per device. A call that blocks in the system runs on a thread of its
//! own so it can be given up on; the thread, its buffer and the slot stay taken until the system
//! ends the call, and later calls wait for the slot within their own time rather than start
//! another.

use std::io;
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use crate::device::Call;

/// How often a call that waits looks whether it was given up on.
const SLICE: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(crate) struct Slot {
    busy: Mutex<bool>,
    freed: Condvar,
}

impl Slot {
    fn lock(&self) -> MutexGuard<'_, bool> {
        self.busy.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn free(&self) {
        *self.lock() = false;
        self.freed.notify_all();
    }

    fn given_up(call: &Call) -> bool {
        (call.cancelled)() || call.left().is_some_and(|l| l.is_zero())
    }

    /// Runs `f` once no earlier call is out, and waits for it as `call` allows.
    pub(crate) fn run<T: Send + 'static>(
        self: &Arc<Self>,
        call: &Call,
        f: impl FnOnce() -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        {
            let mut busy = self.lock();
            while *busy {
                if Self::given_up(call) {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                let wait = call.left().map_or(SLICE, |l| l.min(SLICE));
                busy = self
                    .freed
                    .wait_timeout(busy, wait)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            *busy = true;
        }
        let slot = self.clone();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("skathi-hid-call".into())
            .spawn(move || {
                let r = f();
                slot.free();
                let _ = tx.send(r);
            });
        if let Err(e) = spawned {
            self.free();
            return Err(e);
        }
        loop {
            let wait = call.left().map_or(SLICE, |l| l.min(SLICE));
            match rx.recv_timeout(wait) {
                Ok(r) => return r,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("the call's thread ended"))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if Self::given_up(call) {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use super::*;

    fn within(ms: u64) -> Option<Instant> {
        Some(Instant::now() + Duration::from_millis(ms))
    }

    #[test]
    fn a_call_that_hangs_holds_the_slot_and_later_calls_time_out_without_a_second_start() {
        let slot = Arc::new(Slot::default());
        let started = Arc::new(AtomicUsize::new(0));
        let (release, hold) = mpsc::channel::<()>();
        let never = || false;
        let call = |ms| Call {
            deadline: within(ms),
            cancelled: &never,
        };

        let counted = started.clone();
        let first = slot.run(&call(50), move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let _ = hold.recv();
            Ok(1)
        });
        assert_eq!(first.unwrap_err().kind(), io::ErrorKind::TimedOut);

        let counted = started.clone();
        let second = slot.run(&call(50), move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(2)
        });
        assert_eq!(second.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(started.load(Ordering::SeqCst), 1);

        release.send(()).unwrap();
        let counted = started.clone();
        let third = slot.run(&call(5000), move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(3)
        });
        assert_eq!(third.unwrap(), 3);
        assert_eq!(started.load(Ordering::SeqCst), 2);
    }
}
