//! What one isolate context may reach: a set narrower than the app's, fixed at `create`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sk_runtime::redjs::context::ContextId;

use super::Permissions;

/// The isolate behind a scope: whether it still runs, and its byte budget.
pub(crate) trait Owner: Send + Sync + std::panic::RefUnwindSafe {
    fn alive(&self) -> bool;
    /// `false` when `bytes` do not fit; the isolate is then ended.
    fn reserve(&self, bytes: usize) -> bool;
    fn try_reserve(&self, bytes: usize) -> bool {
        self.reserve(bytes)
    }
    fn release(&self, bytes: usize);
}

pub(crate) struct Scope {
    pub permissions: Permissions,
    /// The fs grants as the app wrote them, expanded and with `.` and `..` taken out.
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub spelled_read: Vec<PathBuf>,
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub spelled_write: Vec<PathBuf>,
    owner: Arc<dyn Owner>,
    pub image_jobs: AtomicUsize,
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub fs_jobs: AtomicUsize,
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub watchers: AtomicUsize,
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub handles: AtomicUsize,
    #[cfg_attr(not(feature = "sockets"), allow(dead_code))]
    pub sockets: AtomicUsize,
}

impl Scope {
    pub fn new(
        permissions: Permissions,
        spelled_read: Vec<PathBuf>,
        spelled_write: Vec<PathBuf>,
        owner: Arc<dyn Owner>,
    ) -> Arc<Self> {
        Arc::new(Self {
            permissions,
            spelled_read,
            spelled_write,
            owner,
            image_jobs: AtomicUsize::new(0),
            fs_jobs: AtomicUsize::new(0),
            watchers: AtomicUsize::new(0),
            handles: AtomicUsize::new(0),
            sockets: AtomicUsize::new(0),
        })
    }

    fn denied(&self) -> Arc<Self> {
        Self::new(
            Permissions::default(),
            Vec::new(),
            Vec::new(),
            self.owner.clone(),
        )
    }

    pub fn try_reserve(&self, bytes: usize) -> bool {
        self.owner.try_reserve(bytes)
    }

    pub fn alive(&self) -> bool {
        self.owner.alive()
    }

    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub fn reserve(&self, bytes: usize) -> bool {
        bytes == 0 || self.owner.reserve(bytes)
    }

    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub fn release(&self, bytes: usize) {
        if bytes > 0 {
            self.owner.release(bytes);
        }
    }

    /// The fs roots, as resolved at `create` and as the app wrote them. A write grant also reads.
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub fn fs_roots(&self, write: bool) -> impl Iterator<Item = &Path> {
        let p = &self.permissions;
        let read = (!write).then_some(p.fs_read.iter()).into_iter().flatten();
        let spelled = (!write)
            .then_some(self.spelled_read.iter())
            .into_iter()
            .flatten();
        p.fs_write.iter().chain(read).map(Path::new).chain(
            self.spelled_write
                .iter()
                .chain(spelled)
                .map(PathBuf::as_path),
        )
    }
}

/// Takes one place of `own` (at most `per`) and one of `all` (at most `cap`), or neither.
#[cfg_attr(not(any(feature = "fs", feature = "sockets")), allow(dead_code))]
pub(crate) fn take_place(own: &AtomicUsize, per: usize, all: &AtomicUsize, cap: usize) -> bool {
    let add = |limit: usize| move |n: usize| (n < limit).then_some(n + 1);
    if own
        .try_update(Ordering::AcqRel, Ordering::Acquire, add(per))
        .is_err()
    {
        return false;
    }
    if all
        .try_update(Ordering::AcqRel, Ordering::Acquire, add(cap))
        .is_err()
    {
        own.fetch_sub(1, Ordering::AcqRel);
        return false;
    }
    true
}

#[cfg_attr(not(any(feature = "fs", feature = "sockets")), allow(dead_code))]
pub(crate) fn give_place(own: &AtomicUsize, all: &AtomicUsize) {
    own.fetch_sub(1, Ordering::AcqRel);
    all.fetch_sub(1, Ordering::AcqRel);
}

thread_local! {
    static ISOLATE: RefCell<Option<(ContextId, Arc<Scope>, Arc<Scope>)>> =
        const { RefCell::new(None) };
}

pub(crate) fn set_isolate(context: ContextId, scope: Arc<Scope>) {
    let denied = scope.denied();
    ISOLATE.with(|slot| slot.replace(Some((context, scope, denied))));
}

pub(crate) fn forget_isolate() {
    ISOLATE.with(|slot| slot.take());
}

/// The scope of `context` when this thread runs an isolate, `None` for the app's contexts. On an
/// isolate's thread a context that is not the isolate's gets a scope that allows nothing, so an
/// unexpected lookup never falls back to the app's authority.
pub(crate) fn of(context: ContextId) -> Option<Arc<Scope>> {
    ISOLATE.with(|slot| {
        slot.borrow().as_ref().map(|(id, scope, denied)| {
            if *id == context {
                scope.clone()
            } else {
                denied.clone()
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Unlimited;

    impl Owner for Unlimited {
        fn alive(&self) -> bool {
            true
        }
        fn reserve(&self, _: usize) -> bool {
            true
        }
        fn release(&self, _: usize) {}
    }

    #[test]
    fn another_context_on_an_isolate_thread_gets_nothing() {
        std::thread::spawn(|| {
            assert!(of(ContextId(7)).is_none());
            let permissions = Permissions {
                fs_read: vec!["/granted".into()],
                ..Default::default()
            };
            let scope = Scope::new(permissions, Vec::new(), Vec::new(), Arc::new(Unlimited));
            set_isolate(ContextId(7), scope);
            assert_eq!(of(ContextId(7)).unwrap().permissions.fs_read, ["/granted"]);
            let other = of(ContextId(8)).expect("a scope, never the app's authority");
            assert!(other.permissions.fs_read.is_empty() && other.fs_roots(false).count() == 0);
            forget_isolate();
            assert!(of(ContextId(7)).is_none());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_place_is_taken_from_both_counters_or_from_neither() {
        let (a, b, all) = (
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        );
        assert!(take_place(&a, 2, &all, 3));
        assert!(take_place(&a, 2, &all, 3));
        assert!(!take_place(&a, 2, &all, 3));
        assert!(take_place(&b, 2, &all, 3));
        assert!(!take_place(&b, 2, &all, 3));
        assert_eq!(b.load(Ordering::Acquire), 1);
        give_place(&a, &all);
        assert!(take_place(&b, 2, &all, 3));
    }
}
