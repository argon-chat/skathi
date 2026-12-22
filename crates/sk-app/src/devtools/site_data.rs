//! `clear-data`: resets what the app stored, through the layers that own it.

use super::{err, indexeddb::Database, ok, wire, Destination};
use sk_runtime::redjs::webapi::http::cache;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use wire::{ClearData, ClearFailure};

struct Job {
    reply: Destination,
    out: ClearData,
    /// The database listing and each database it found, until they settle.
    left: usize,
}

thread_local! {
    static JOBS: RefCell<BTreeMap<u64, Job>> = const { RefCell::new(BTreeMap::new()) };
}

impl Job {
    fn send(mut self) {
        if !self.out.failed.iter().any(|f| f.what == "indexeddb") {
            self.out.cleared.push("indexeddb".into());
        }
        self.reply.send(ok(self.out));
    }
}

pub(super) fn clear(args: super::request::ClearData, reply: Destination, generation: u64) {
    let [storage, databases, caches, permissions] =
        [args.storage, args.indexeddb, args.caches, args.permissions].map(|on| on == Some(true));
    if !(storage || databases || caches || permissions) {
        reply.send(err(
            "Choose what to clear: storage, indexeddb, caches or permissions.",
        ));
        return;
    }
    let mut out = ClearData::default();
    let mut note = |what: &str, result: Result<(), String>| match result {
        Ok(()) => out.cleared.push(what.into()),
        Err(error) => out.failed.push(ClearFailure {
            what: what.into(),
            database: None,
            error,
        }),
    };
    if storage {
        note(
            "storage",
            super::storage_op("local", "clear", None, None)
                .and(super::storage_op("session", "clear", None, None))
                .map(drop),
        );
    }
    if caches {
        // An app without a cache folder has nothing to clear.
        note(
            "caches",
            cache::stats().map_or(Ok(()), |_| cache::clear().map(drop)),
        );
    }
    if permissions {
        note("permissions", sk_permissions::reset(None).map(drop));
    }
    if !databases {
        reply.send(ok(out));
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let job = Job {
        reply,
        out,
        left: 1,
    };
    JOBS.with_borrow_mut(|jobs| jobs.insert(id, job));
    if let Err(error) = super::indexeddb::wipe(id, generation) {
        settle(id, None, Err(error));
    }
}

/// One more database to wait for; `false` once the job was cancelled.
pub(super) fn expect(id: u64) -> bool {
    JOBS.with_borrow_mut(|jobs| jobs.get_mut(&id).map(|job| job.left += 1).is_some())
}

/// The listing (`None`) or a database of job `id` is done with.
pub(super) fn settle(id: u64, database: Option<String>, result: Result<Database, String>) {
    let done = JOBS.with_borrow_mut(|jobs| {
        let job = jobs.get_mut(&id)?;
        match (result, database) {
            (Ok(Database::Deleted), Some(name)) => job.out.databases.push(name),
            (Ok(Database::Kept), Some(name)) => job.out.emptied.push(name),
            (Ok(_), None) => {}
            (Err(error), database) => job.out.failed.push(ClearFailure {
                what: "indexeddb".into(),
                database,
                error,
            }),
        }
        job.left -= 1;
        (job.left == 0).then(|| jobs.remove(&id)).flatten()
    });
    if let Some(job) = done {
        job.send();
    }
}

pub(super) fn cancel() {
    for job in JOBS.take().into_values() {
        job.reply.send(err("Session ended"));
    }
}
