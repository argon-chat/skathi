use super::tasks::Job;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
const WORKERS: usize = 4;
/// Workers all isolates together may hold, so the app's calls always have one.
const ISOLATE_WORKERS: usize = WORKERS - 1;
const PER_ISOLATE_WORKERS: usize = 2;

pub(crate) type Scope = Option<Arc<crate::permissions::Scope>>;

#[derive(Default)]
struct Pool {
    waiting: VecDeque<Job>,
    /// Isolates' calls, taken in order among the isolates that are under their share.
    isolated: VecDeque<(Arc<crate::permissions::Scope>, Job)>,
    /// Workers held per isolate, by the address of its scope.
    holding: std::collections::HashMap<usize, usize>,
    threads: usize,
    idle: usize,
}

impl Pool {
    fn held(&self) -> usize {
        self.holding.values().sum()
    }

    /// The app's calls first, then an isolate's that fits its share; a call of an isolate that
    /// has ended is taken at once, to be answered without running.
    fn next(&mut self) -> Option<(Job, Option<usize>)> {
        if let Some(job) = self.waiting.pop_front() {
            return Some((job, None));
        }
        let room = self.held() < ISOLATE_WORKERS;
        let at = self.isolated.iter().position(|(scope, _)| {
            !scope.alive()
                || (room
                    && self.holding.get(&key(scope)).copied().unwrap_or(0) < PER_ISOLATE_WORKERS)
        })?;
        let (scope, job) = self.isolated.remove(at)?;
        if !scope.alive() {
            return Some((Box::new(move |_| job(false)), None));
        }
        *self.holding.entry(key(&scope)).or_default() += 1;
        Some((job, Some(key(&scope))))
    }
}

fn key(scope: &Arc<crate::permissions::Scope>) -> usize {
    Arc::as_ptr(scope) as usize
}

pub(crate) struct Workers {
    pool: Mutex<Option<Pool>>,
    work: Condvar,
    name: &'static str,
}

impl Workers {
    pub const fn new(name: &'static str) -> Self {
        Self {
            pool: Mutex::new(None),
            work: Condvar::new(),
            name,
        }
    }
    fn work(&'static self) {
        loop {
            let (job, held) = {
                let mut guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    let pool = guard.get_or_insert_with(Pool::default);
                    if let Some(next) = pool.next() {
                        break next;
                    }
                    pool.idle += 1;
                    guard = self.work.wait(guard).unwrap_or_else(|e| e.into_inner());
                    if let Some(pool) = guard.as_mut() {
                        pool.idle -= 1;
                    }
                }
            };
            job(true);
            if let Some(held) = held {
                let mut guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                let pool = guard.get_or_insert_with(Pool::default);
                if let Some(n) = pool.holding.get_mut(&held) {
                    *n -= 1;
                    if *n == 0 {
                        pool.holding.remove(&held);
                    }
                }
                let more = !pool.isolated.is_empty();
                drop(guard);
                if more {
                    self.work.notify_one();
                }
            }
        }
    }

    /// Calls past the four workers wait their turn: `Promise.all` over a big folder is ordinary code.
    pub fn submit(&'static self, job: Job) {
        self.submit_for(&None, job);
    }

    /// [`submit`] for the context whose scope is `scope`: an isolate's call waits for its share of
    /// the workers and is answered without running once the isolate has ended.
    pub fn submit_for(&'static self, scope: &Scope, job: Job) {
        let mut guard = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        let pool = guard.get_or_insert_with(Pool::default);
        match scope {
            Some(scope) => pool.isolated.push_back((scope.clone(), job)),
            None => pool.waiting.push_back(job),
        }
        if pool.idle == 0 && pool.threads < WORKERS {
            let spawned = std::thread::Builder::new()
                .name(format!("{}-{}", self.name, pool.threads))
                .spawn(move || self.work());
            if spawned.is_ok() {
                pool.threads += 1;
            } else if pool.threads == 0 {
                let unserved = std::mem::take(&mut pool.waiting);
                let isolated = std::mem::take(&mut pool.isolated);
                drop(guard);
                for job in unserved
                    .into_iter()
                    .chain(isolated.into_iter().map(|(_, j)| j))
                {
                    job(false);
                }
                return;
            }
        }
        drop(guard);
        self.work.notify_one();
    }
}
