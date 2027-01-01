use super::{Cell, Vm, ABS, U, V};
use crate::aot::cell::NativeCell;
use crate::aot::entry::AsyncArray;
use std::collections::VecDeque;

type Outcome = Result<V, V>;
fn value(result: Outcome) -> V {
    match result {
        Ok(v) | Err(v) => v,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Group {
    All,
    AllKeyed(V),
    Settled,
    SettledKeyed(V),
    Any,
    Race,
}

impl Group {
    pub(crate) fn keys(self) -> Option<V> {
        match self {
            Self::AllKeyed(keys) | Self::SettledKeyed(keys) => Some(keys),
            _ => None,
        }
    }

    pub(crate) fn collects(self, rejected: bool) -> bool {
        match self {
            Self::All | Self::AllKeyed(_) => !rejected,
            Self::Settled | Self::SettledKeyed(_) => true,
            Self::Any => rejected,
            Self::Race => false,
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Then(V, V),
    Chain { yes: V, no: V, reject: V },
    Resume,
    Finally(V),
    Restore(Outcome),
    Forward(u64),
    Group(Group, usize),
    ArrayItem(AsyncArray),
}

#[derive(Clone, Copy)]
struct Reaction {
    next: V,
    action: Action,
}
impl Reaction {
    fn trace(&self, roots: &mut Vec<V>) {
        roots.push(self.next);
        match self.action {
            Action::Then(yes, no) => roots.extend([yes, no]),
            Action::Chain { yes, no, reject } => roots.extend([yes, no, reject]),
            Action::Finally(f) => roots.push(f),
            Action::Restore(result) => roots.push(value(result)),
            Action::ArrayItem(state) => state.trace(roots),
            Action::Group(kind, _) => roots.extend(kind.keys()),
            Action::Resume | Action::Forward(_) => (),
        }
    }
}

enum Job {
    Callback(V),
    Cleanup(V),
    Run(Reaction, Outcome),
    Adopt {
        target: V,
        generation: u64,
        src: V,
        then: V,
    },
}
#[derive(Default)]
pub(super) struct Jobs {
    queue: VecDeque<Job>,
    scanned: usize,
    draining: bool,
    pub(super) rejection_hook: Option<V>,
    rejected: Vec<V>,
}
impl Jobs {
    pub(super) fn idle(&self) -> bool {
        !self.draining && self.queue.is_empty()
    }
    pub(super) fn cleanup(&mut self, owner: V) {
        self.queue.push_back(Job::Cleanup(owner));
    }
    pub(super) fn trace(&self, roots: &mut Vec<V>) {
        self.trace_hooks(roots);
        self.trace_jobs(0..self.queue.len(), roots);
    }
    pub(super) fn begin_scan(&mut self) {
        self.scanned = 0;
    }
    pub(super) fn scan(&mut self, roots: &mut Vec<V>, limit: usize) -> usize {
        let count = (self.queue.len() - self.scanned).min(limit);
        self.trace_jobs(self.scanned..self.scanned + count, roots);
        self.scanned += count;
        count
    }
    pub(super) fn trace_hooks(&self, roots: &mut Vec<V>) {
        roots.extend(self.rejection_hook);
        roots.extend(self.rejected.iter().copied());
    }
    fn trace_jobs(&self, range: std::ops::Range<usize>, roots: &mut Vec<V>) {
        for job in self.queue.range(range) {
            match *job {
                Job::Callback(f) | Job::Cleanup(f) => roots.push(f),
                Job::Run(reaction, outcome) => {
                    reaction.trace(roots);
                    roots.push(value(outcome))
                }
                Job::Adopt {
                    target, src, then, ..
                } => roots.extend([target, src, then]),
            }
        }
    }
}

#[derive(Default)]
enum Status {
    #[default]
    Pending,
    Group {
        items: V,
        remaining: usize,
    },
    Settled(Outcome),
}

#[derive(Default)]
pub(super) struct PromiseState {
    pub(super) handled: bool,
    status: Status,
    waiting: Vec<Reaction>,
    generation: u64,
}
impl PromiseState {
    pub(super) fn trace(&self, roots: &mut Vec<V>) {
        self.trace_range(roots, 0, self.waiting.len());
    }

    pub(super) fn trace_range(&self, roots: &mut Vec<V>, start: usize, end: usize) -> bool {
        if start == 0 {
            match self.status {
                Status::Pending => {}
                Status::Group { items, .. } => roots.push(items),
                Status::Settled(result) => roots.push(value(result)),
            }
        }
        for reaction in &self.waiting[start..end.min(self.waiting.len())] {
            reaction.trace(roots)
        }
        end < self.waiting.len()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum PromiseFn {
    Resolver {
        target: V,
        generation: u64,
        reject: bool,
    },
    Executor([V; 2]),
    Finally {
        constructor: V,
        callback: V,
        reject: bool,
    },
    Restore(Outcome),
    Element {
        group: V,
        kind: Group,
        index: usize,
        reject: bool,
        finish: [V; 2],
    },
}
impl PromiseFn {
    pub(super) fn trace(&self, roots: &mut Vec<V>) {
        match *self {
            Self::Resolver { target, .. } => roots.push(target),
            Self::Executor(pair) => roots.extend(pair),
            Self::Finally {
                constructor,
                callback,
                ..
            } => roots.extend([constructor, callback]),
            Self::Restore(result) => roots.push(value(result)),
            Self::Element {
                group,
                kind,
                finish,
                ..
            } => {
                roots.extend([group, finish[0], finish[1]]);
                roots.extend(kind.keys());
            }
        }
    }
}

impl Vm {
    pub(crate) fn promise_new(&mut self) -> V {
        self.alloc(Cell::Promise(PromiseState::default()))
    }

    pub(crate) fn promise_error(&mut self, name: &str, message: &str) -> V {
        self.error_object(name, message.to_owned())
    }

    pub(crate) fn ready_for_await(&self, p: V) -> Option<V> {
        if self.jobs.queue.is_empty() && self.jobs.draining {
            self.promise_state(p)?.ok()
        } else {
            None
        }
    }

    pub(crate) fn promise_state(&self, p: V) -> Option<Outcome> {
        if let Some(Cell::Promise(state)) = self.cell(p)
            && let Status::Settled(result) = state.status
        {
            Some(result)
        } else {
            None
        }
    }

    pub(super) fn promise_resolve(&mut self, v: V) -> V {
        if matches!(self.cell(v), Some(Cell::Promise(_))) {
            return v;
        }
        let p = self.promise_new();
        self.promise_settle(p, false, v);
        p
    }

    pub(crate) fn promise_settle(&mut self, promise: V, rejected: bool, v: V) {
        self.resolve_at(promise, 0, if rejected { Err(v) } else { Ok(v) })
    }

    fn finish_promise(&mut self, target: V, outcome: Outcome) {
        let Some(Cell::Promise(p)) = self.cell_mut(target) else {
            return;
        };
        if matches!(p.status, Status::Settled(_)) {
            return;
        }
        p.status = Status::Settled(outcome);
        let report = outcome.is_err() && !p.handled;
        let reactions = std::mem::take(&mut p.waiting);
        if report && self.jobs.rejection_hook.is_some() {
            self.jobs.rejected.push(target);
        }
        self.jobs
            .queue
            .extend(reactions.into_iter().map(|r| Job::Run(r, outcome)));
    }

    fn resolve_at(&mut self, target: V, generation: u64, outcome: Outcome) {
        let Some(Cell::Promise(p)) = self.cell_mut(target) else {
            return;
        };
        if matches!(p.status, Status::Settled(_)) || p.generation != generation {
            return;
        }
        // Claim both resolver functions before reading then, including during adoption.
        p.generation += 1;
        let generation = p.generation;
        let Ok(src) = outcome else {
            return self.finish_promise(target, outcome);
        };
        if target == src {
            let why = self.promise_error("TypeError", "Cannot resolve a promise with itself");
            return self.finish_promise(target, Err(why));
        }
        let then = match self.cell(src) {
            Some(Cell::Promise(_)) if !self.native_cells.wrappers.contains_key(&src) => U,
            Some(Cell::Promise(_)) => match crate::aot::entry::wrapper_method(self, src, "then") {
                Ok(then) if self.callable(then) => then,
                Ok(_) => return self.finish_promise(target, outcome),
                Err(e) => {
                    let error = if self.failed() {
                        self.take_exception()
                    } else {
                        self.promise_error("TypeError", &e)
                    };
                    return self.finish_promise(target, Err(error));
                }
            },
            Some(Cell::Aot(
                NativeCell::String(_) | NativeCell::BigInt(_) | NativeCell::Symbol(_),
            )) => {
                return self.finish_promise(target, outcome);
            }
            Some(cell) if cell.object().is_some() || matches!(cell, Cell::Aot(..)) => {
                let f = self.get(src, "then");
                if self.failed() {
                    let reason = self.take_exception();
                    return self.finish_promise(target, Err(reason));
                }
                if !self.callable(f) {
                    return self.finish_promise(target, outcome);
                }
                f
            }
            _ => return self.finish_promise(target, outcome),
        };
        self.jobs.queue.push_back(Job::Adopt {
            target,
            generation,
            src,
            then,
        });
    }

    fn attach_reaction(&mut self, promise: V, reaction: Reaction) {
        let Some(Cell::Promise(state)) = self.cell_mut(promise) else {
            self.fail("Promise method requires a promise");
            return;
        };
        state.handled = true;
        if let Status::Settled(result) = state.status {
            self.jobs.queue.push_back(Job::Run(reaction, result));
        } else {
            state.waiting.push(reaction);
        }
    }

    pub(super) fn promise_then(&mut self, promise: V, success: V, failure: V) -> V {
        let next = self.promise_new();
        self.promise_then_into(promise, success, failure, next);
        next
    }

    pub(crate) fn resume_when_settled(&mut self, awaited: V, frame: V) {
        let promise = self.promise_resolve(awaited);
        self.attach_reaction(
            promise,
            Reaction {
                next: frame,
                action: Action::Resume,
            },
        );
    }

    pub(crate) fn promise_then_into(&mut self, promise: V, success: V, failure: V, next: V) {
        self.attach_reaction(
            promise,
            Reaction {
                next,
                action: Action::Then(success, failure),
            },
        );
    }

    pub(crate) fn promise_chain(&mut self, promise: V, yes: V, no: V, [resolve, reject]: [V; 2]) {
        self.attach_reaction(
            promise,
            Reaction {
                next: resolve,
                action: Action::Chain { yes, no, reject },
            },
        );
    }

    pub(crate) fn promise_function(&mut self, f: PromiseFn) -> V {
        self.alloc(Cell::PromiseFn(f))
    }

    pub(crate) fn promise_function_arity(&self, handle: V) -> Option<i32> {
        let Cell::PromiseFn(f) = self.cell(handle)? else {
            return None;
        };
        Some(match f {
            PromiseFn::Executor(_) => 2,
            PromiseFn::Restore(_) => 0,
            _ => 1,
        })
    }

    pub(crate) fn capability_pair(&self, executor: V) -> Option<[V; 2]> {
        match self.cell(executor)? {
            Cell::PromiseFn(PromiseFn::Executor(pair)) => Some(*pair),
            _ => None,
        }
    }

    pub(crate) fn resolvers(&mut self, target: V, generation: u64) -> [V; 2] {
        [false, true].map(|reject| {
            self.promise_function(PromiseFn::Resolver {
                target,
                generation,
                reject,
            })
        })
    }
    pub(super) fn promise_fn_call(&mut self, fun: V, f: PromiseFn, args: &[V]) -> V {
        let input = args.first().copied().unwrap_or(U);
        let outcome = |reject| if reject { Err(input) } else { Ok(input) };
        match f {
            PromiseFn::Resolver {
                target,
                generation,
                reject,
            } => {
                self.resolve_at(target, generation, outcome(reject));
            }
            PromiseFn::Executor([U, U]) => {
                if let Some(Cell::PromiseFn(PromiseFn::Executor(pair))) = self.cell_mut(fun) {
                    *pair = [input, args.get(1).copied().unwrap_or(U)];
                }
            }
            PromiseFn::Executor(_) => {
                let error = self.promise_error("TypeError", "Promise executor was already called.");
                return self.raise(error);
            }
            PromiseFn::Finally {
                constructor,
                callback,
                reject,
            } => {
                return crate::aot::entry::promise_finally(
                    self,
                    constructor,
                    callback,
                    outcome(reject),
                )
                .unwrap_or_else(|e| self.fail(e));
            }
            PromiseFn::Restore(Ok(v)) => return v,
            PromiseFn::Restore(Err(e)) => return self.raise(e),
            PromiseFn::Element {
                group,
                kind,
                index,
                reject,
                finish,
            } => {
                if let Some(result) = self.group_item(group, kind, index, outcome(reject)) {
                    self.call(finish[usize::from(result.is_err())], U, &[value(result)]);
                }
            }
        }
        U
    }

    fn call_outcome(&mut self, f: V, receiver: V, args: &[V]) -> Outcome {
        self.outcome(f, receiver, args, false)
    }
    fn outcome(&mut self, f: V, receiver: V, args: &[V], managed: bool) -> Outcome {
        let result = self.dispatch_inner(f, receiver, args, U, managed);
        if self.failed() {
            Err(self.take_exception())
        } else {
            Ok(result)
        }
    }
    pub(crate) fn execute_promise(&mut self, promise: V, executor: V) {
        self.executor(promise, 0, executor, U, false);
    }

    fn executor(&mut self, promise: V, generation: u64, f: V, receiver: V, managed: bool) {
        let pair = self.resolvers(promise, generation);
        let result = self.scoped_roots(&[promise, f, receiver, pair[0], pair[1]], |m| {
            m.outcome(f, receiver, &pair, managed)
        });
        if let Err(why) = result {
            self.resolve_at(promise, generation, Err(why));
        }
    }

    fn run_reaction(&mut self, Reaction { next, action }: Reaction, input: Outcome) {
        let managed = self.gc.checkpoint;
        let result = match action {
            Action::Resume => {
                if let Err(e) = crate::aot::entry::resume(self, next, input) {
                    self.fail(e);
                }
                return;
            }
            Action::Then(yes, no) | Action::Chain { yes, no, .. } => {
                let callback = if input.is_ok() { yes } else { no };
                if self.callable(callback) {
                    self.outcome(callback, U, &[value(input)], managed)
                } else {
                    input
                }
            }
            Action::Finally(callback) => {
                if !self.callable(callback) {
                    input
                } else {
                    match self.outcome(callback, U, &[], managed) {
                        Err(reason) => Err(reason),
                        Ok(returned) => {
                            let settled = self.promise_resolve(returned);
                            let barrier = self.promise_new();
                            self.attach_reaction(
                                settled,
                                Reaction {
                                    next: barrier,
                                    action: Action::Restore(input),
                                },
                            );
                            Ok(barrier)
                        }
                    }
                }
            }
            Action::Restore(prior) => input.and(prior),
            Action::Forward(generation) => return self.resolve_at(next, generation, input),
            Action::Group(kind, index) => {
                if let Some(result) = self.group_item(next, kind, index, input) {
                    self.resolve_at(next, 0, result);
                }
                return;
            }
            Action::ArrayItem(state) => {
                if let Err(e) = state.resume(self, next, input) {
                    let reason = self.promise_error("TypeError", &e);
                    self.promise_settle(next, true, reason);
                }
                return;
            }
        };
        if let Action::Chain { reject, .. } = action {
            let callback = if result.is_ok() { next } else { reject };
            self.dispatch_inner(callback, U, &[value(result)], U, managed);
        } else {
            self.resolve_at(next, 0, result);
        }
    }

    pub(super) fn drain_jobs(&mut self) {
        if self.jobs.draining || self.failed() {
            return;
        }
        self.jobs.draining = true;
        while let Some(job) = self.jobs.queue.pop_front() {
            self.jobs.scanned = self.jobs.scanned.saturating_sub(1);
            if self.budget == 0 {
                self.fail("Microtask budget exhausted");
                break;
            }
            self.budget -= 1;
            let base = self.gc.roots.len();
            match job {
                Job::Callback(callback) => {
                    self.gc.roots.push(callback);
                    self.dispatch_inner(callback, U, &[], U, self.gc.checkpoint);
                }
                Job::Cleanup(owner) => {
                    self.finish_cleanup();
                    if let Some(Cell::Aot(cell)) = self.cell(owner) {
                        let address = cell.address();
                        if let Some((callback, held, more)) = self
                            .native_cells
                            .finalizers
                            .get_mut(&address)
                            .and_then(|registry| registry.take_ready())
                        {
                            if more {
                                self.jobs.cleanup(owner);
                            }
                            self.gc.roots.extend([owner, callback, held]);
                            self.dispatch_inner(callback, U, &[held], U, self.gc.checkpoint);
                        }
                    }
                }
                Job::Run(reaction, outcome) => {
                    reaction.trace(&mut self.gc.roots);
                    self.gc.roots.push(value(outcome));
                    self.run_reaction(reaction, outcome)
                }
                Job::Adopt {
                    target,
                    generation,
                    src,
                    then,
                } => {
                    if then == U {
                        self.attach_reaction(
                            src,
                            Reaction {
                                next: target,
                                action: Action::Forward(generation),
                            },
                        )
                    } else {
                        self.executor(target, generation, then, src, self.gc.checkpoint)
                    }
                }
            }
            self.gc.roots.truncate(base);
            if self.failed() {
                break;
            }
        }
        // A handler attached by a later microtask still counts as handled.
        if !self.failed() {
            for p in std::mem::take(&mut self.jobs.rejected) {
                if let Some(callback) = self.jobs.rejection_hook
                    && let Some(Cell::Promise(state)) = self.cell(p)
                    && !state.handled
                    && let Status::Settled(Err(reason)) = state.status
                {
                    let _ = self.call_outcome(callback, U, &[p, reason]);
                }
            }
        }
        self.jobs.draining = false;
        if self.gc.checkpoint && self.depth == 0 && self.native_cells.active.is_null() {
            self.gc.kept.clear();
        }
    }

    pub(crate) fn await_array_item(&mut self, next: V, item: V, state: AsyncArray) {
        let p = self.promise_resolve(item);
        self.attach_reaction(
            p,
            Reaction {
                next,
                action: Action::ArrayItem(state),
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn aggregate(&mut self, name: &str, list: V) -> V {
        self.promise_call(name, U, &[list], false)
    }

    pub(crate) fn start_group(&mut self) -> V {
        let items = self.array(Vec::new());
        // Keep one count for the iterator while a user-provided then can run synchronously.
        self.alloc(Cell::Promise(PromiseState {
            status: Status::Group {
                items,
                remaining: 1,
            },
            ..Default::default()
        }))
    }

    pub(crate) fn add_group_item(&mut self, group: V) {
        let Some(Cell::Promise(PromiseState {
            status: Status::Group { items, remaining },
            ..
        })) = self.cell_mut(group)
        else {
            return;
        };
        *remaining += 1;
        let items = *items;
        self.mutate_items(items, |list| list.push(ABS));
    }

    pub(crate) fn finish_group(&mut self, group: V, kind: Group) -> Option<Outcome> {
        let Cell::Promise(PromiseState {
            status: Status::Group { items, remaining },
            ..
        }) = self.cell_mut(group)?
        else {
            return None;
        };
        *remaining -= 1;
        let (items, last) = (*items, *remaining == 0);
        last.then(|| self.group_done(kind, items))
    }

    fn group_done(&mut self, kind: Group, items: V) -> Outcome {
        if let Some(keys) = kind.keys() {
            return crate::aot::entry::keyed_result(self, keys, items)
                .map_err(|e| self.promise_error("TypeError", &e));
        }
        let items = if self.native_cells.owner.is_null() && self.native_cells.active.is_null() {
            items
        } else {
            match crate::aot::entry::array_result(self, items) {
                Ok(v) => v,
                Err(e) => {
                    return Err(self.promise_error("TypeError", &e));
                }
            }
        };
        if matches!(kind, Group::Any) {
            let reason = self.promise_error("AggregateError", "All promises were rejected");
            self.define_data(reason, "errors", items, 2);
            Err(reason)
        } else {
            Ok(items)
        }
    }

    fn group_item(
        &mut self,
        target: V,
        kind: Group,
        index: usize,
        outcome: Outcome,
    ) -> Option<Outcome> {
        if !kind.collects(outcome.is_err()) {
            return Some(outcome);
        }
        let Cell::Promise(PromiseState {
            status: Status::Group { items: list, .. },
            ..
        }) = *self.cell(target)?
        else {
            return None;
        };
        // allSettled shares this once-only guard between both callbacks.
        if self.items(list)?.get(index) != Some(&ABS) {
            return None;
        }
        let item = if !matches!(kind, Group::Settled | Group::SettledKeyed(_)) {
            value(outcome)
        } else if !self.native_cells.owner.is_null() || !self.native_cells.active.is_null() {
            match crate::aot::entry::settlement(self, value(outcome), outcome.is_err()) {
                Ok(item) => item,
                Err(e) => return Some(Err(self.promise_error("TypeError", &e))),
            }
        } else {
            let pair = self.object(None);
            let (kind, key) = if outcome.is_ok() {
                ("fulfilled", "value")
            } else {
                ("rejected", "reason")
            };
            let tag = self.string(kind.into());
            self.set(pair, "status", tag);
            self.set(pair, key, value(outcome));
            pair
        };
        self.items_mut(list)?[index] = item;
        self.finish_group(target, kind)
    }

    fn promise_group(&mut self, kind: Group, source: V) -> V {
        let target = self.promise_new();
        let items = match self.cell(source) {
            Some(Cell::List(_) | Cell::Typed) => self.sequence_snapshot(source).unwrap(),
            _ if let Some(text) = self.str_ref(source) => text
                .to_owned()
                .chars()
                .map(|c| self.string(c.to_string()))
                .collect(),
            Some(Cell::Map(_)) => {
                let list = self.map_call("entries", source, &[]);
                self.items(list).cloned().unwrap_or_default()
            }
            _ => {
                let reason =
                    self.promise_error("TypeError", "Promise aggregation requires an iterable");
                self.promise_settle(target, true, reason);
                return target;
            }
        };
        if !matches!(kind, Group::Race) {
            let list = self.array(vec![ABS; items.len()]);
            if items.is_empty() {
                let result = self.group_done(kind, list);
                self.resolve_at(target, 0, result);
                return target;
            }
            if let Some(Cell::Promise(state)) = self.cell_mut(target) {
                state.status = Status::Group {
                    items: list,
                    remaining: items.len(),
                }
            }
        }
        for (index, item) in items.into_iter().enumerate() {
            let promise = self.promise_resolve(item);
            self.attach_reaction(
                promise,
                Reaction {
                    next: target,
                    action: Action::Group(kind, index),
                },
            );
            if self.failed() {
                break;
            }
        }
        target
    }

    pub(super) fn promise_call(&mut self, key: &str, receiver: V, args: &[V], managed: bool) -> V {
        let a = args.first().copied().unwrap_or(U);
        let b = args.get(1).copied().unwrap_or(U);
        match key {
            "Promise" => {
                if !self.callable(a) {
                    return self.fail("Promise executor must be callable");
                }
                let p = self.promise_new();
                self.executor(p, 0, a, U, managed);
                p
            }
            "Promise.resolve" => self.promise_resolve(a),
            "Promise.reject" => {
                let p = self.promise_new();
                self.promise_settle(p, true, a);
                p
            }
            "Promise.withResolvers" => {
                let promise = self.promise_new();
                let [resolve, reject] = self.resolvers(promise, 0);
                let out = self.object(None);
                for (k, v) in [
                    ("promise", promise),
                    ("resolve", resolve),
                    ("reject", reject),
                ] {
                    self.set(out, k, v);
                }
                out
            }
            "Promise.try" => {
                let p = self.promise_new();
                let result = self.scoped_roots(&[p], |m| {
                    m.outcome(a, U, args.get(1..).unwrap_or_default(), managed)
                });
                self.resolve_at(p, 0, result);
                p
            }
            "Promise.all" => self.promise_group(Group::All, a),
            "Promise.allSettled" => self.promise_group(Group::Settled, a),
            "Promise.any" => self.promise_group(Group::Any, a),
            "Promise.race" => self.promise_group(Group::Race, a),
            "Promise.prototype.then" => self.promise_then(receiver, a, b),
            "Promise.prototype.catch" => self.promise_then(receiver, U, a),
            "Promise.prototype.finally" => {
                let next = self.promise_new();
                self.attach_reaction(
                    receiver,
                    Reaction {
                        next,
                        action: Action::Finally(a),
                    },
                );
                next
            }
            "queueMicrotask" => {
                if !self.callable(a) {
                    return self.fail("queueMicrotask requires a callback");
                }
                self.jobs.queue.push_back(Job::Callback(a));
                U
            }
            _ => self.fail(format!("Unsupported promise method {key}")),
        }
    }
}
