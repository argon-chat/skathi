//! nusb's futures and streams waited on from a thread of our own, with no runtime: the thread
//! parks, and nusb's waker unparks it.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::Thread;
use std::time::{Duration, Instant};

use futures_core::Stream;

struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// A waker for the calling thread.
pub(crate) fn waker() -> Waker {
    Waker::from(Arc::new(Unpark(std::thread::current())))
}

/// How often a wait looks whether it was given up on.
pub(crate) const SLICE: Duration = Duration::from_millis(20);

/// Polls `f` until it is ready, or `None` once `deadline` passes or `stop` says so.
pub(crate) fn wait<F: Future>(
    f: F,
    deadline: Option<Instant>,
    stop: impl Fn() -> bool,
) -> Option<F::Output> {
    let mut f = std::pin::pin!(f);
    let waker = waker();
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return Some(v);
        }
        if stop() {
            return None;
        }
        let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
        if left.is_some_and(|l| l.is_zero()) {
            return None;
        }
        std::thread::park_timeout(left.map_or(SLICE, |l| l.min(SLICE)));
    }
}

/// The items `s` has ready now, without waiting; `None` once it ended.
pub(crate) fn ready<S: Stream + Unpin>(s: &mut S, cx: &mut Context) -> Option<Vec<S::Item>> {
    let mut out = Vec::new();
    loop {
        match Pin::new(&mut *s).poll_next(cx) {
            Poll::Ready(Some(item)) => out.push(item),
            Poll::Ready(None) => return None,
            Poll::Pending => return Some(out),
        }
    }
}
