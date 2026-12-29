use super::{Cell, Vm, U, V};
use std::collections::VecDeque;

type Outcome = Result<V, V>;
fn value(result: Outcome) -> V {
    match result {
        Ok(v) | Err(v) => v,
    }
}

#[derive(Clone, Copy)]
enum Group {
    All,
    Settled,
    Any,
    Race,
}

#[derive(Clone, Copy)]
enum Action {
    Then(V, V),
    Resume,
    Finally(V),
    Restore(Outcome),
    Forward(u64),
    Group(Group, usize),
    ArrayItem {
        list: V,
        index: usize,
        mapper: V,
        this: V,
        mapped: bool,
    },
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
            Action::Finally(f) => roots.push(f),
            Action::Restore(result) => roots.push(value(result)),
            Action::ArrayItem {
                list, mapper, this, ..
            } => roots.extend([list, mapper, this]),
            Action::Resume | Action::Forward(_) | Action::Group(..) => (),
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
        roots.extend(self.rejection_hook);
        roots.extend(self.rejected.iter().copied());
        for job in &self.queue {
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
pub(super) struct PromiseState {
    pub(super) handled: bool,
    result: Option<Outcome>,
    waiting: Vec<Reaction>,
    generation: u64,
    group: Option<(V, usize)>,
}
impl PromiseState {
    pub(super) fn trace(&self, roots: &mut Vec<V>) {
        if let Some(result) = self.result {
            roots.push(value(result))
        }
        if let Some((items, _)) = self.group {
            roots.push(items)
        }
        for reaction in &self.waiting {
            reaction.trace(roots)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Resolver {
    target: V,
    generation: u64,
    reject: bool,
}
impl Resolver {
    pub(super) fn trace(&self, roots: &mut Vec<V>) {
        roots.push(self.target)
    }
}

impl Vm {
    pub(crate) fn promise_new(&mut self) -> V {
        self.alloc(Cell::Promise(PromiseState::default()))
    }

    pub(crate) fn promise_error(&mut self, name: &str, message: &str) -> V {
        let error = self.object(None);
        let kind = self.string(name.to_owned());
        let text = self.string(message.to_owned());
        self.set(error, "name", kind);
        self.set(error, "message", text);
        error
    }

    pub(crate) fn ready_for_await(&self, p: V) -> Option<V> {
        if self.jobs.queue.is_empty() && self.jobs.draining {
            self.promise_state(p)?.ok()
        } else {
            None
        }
    }

    pub(crate) fn promise_state(&self, p: V) -> Option<Outcome> {
        match self.cell(p) {
            Some(Cell::Promise(state)) => state.result,
            _ => None,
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
        if p.result.is_some() {
            return;
        }
        p.result = Some(outcome);
        p.group = None;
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
        if p.result.is_some() || p.generation != generation {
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
            Some(Cell::Promise(_)) => U,
            Some(cell) if cell.object().is_some() => {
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
        if let Some(result) = state.result {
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

    pub(super) fn resolvers(&mut self, target: V, generation: u64) -> [V; 2] {
        [false, true].map(|reject| {
            self.alloc(Cell::Resolver(Resolver {
                target,
                generation,
                reject,
            }))
        })
    }
    pub(super) fn resolve_call(&mut self, r: Resolver, args: &[V]) -> V {
        let input = args.first().copied().unwrap_or(U);
        self.resolve_at(
            r.target,
            r.generation,
            if r.reject { Err(input) } else { Ok(input) },
        );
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
            Action::Then(yes, no) => {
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
            Action::Group(kind, index) => return self.group_item(next, kind, index, input),
            Action::ArrayItem {
                list,
                index,
                mapper,
                this,
                mapped,
            } => {
                let item = match input {
                    Ok(v) => v,
                    Err(reason) => return self.promise_settle(next, true, reason),
                };
                if mapper != U && !mapped {
                    let result =
                        self.outcome(mapper, this, &[item, super::num(index as f64)], managed);
                    let mapped = match result {
                        Ok(v) => self.promise_resolve(v),
                        Err(e) => return self.promise_settle(next, true, e),
                    };
                    self.attach_reaction(
                        mapped,
                        Reaction {
                            next,
                            action: Action::ArrayItem {
                                list,
                                index,
                                mapper,
                                this,
                                mapped: true,
                            },
                        },
                    );
                } else {
                    self.items_mut(list).unwrap()[index] = item;
                    self.await_array_item(next, list, index + 1, mapper, this);
                }
                return;
            }
        };
        self.resolve_at(next, 0, result);
    }

    pub(super) fn drain_jobs(&mut self) {
        if self.jobs.draining || self.failed() {
            return;
        }
        self.jobs.draining = true;
        while let Some(job) = self.jobs.queue.pop_front() {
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
                    && let Some(Err(reason)) = state.result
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

    pub(crate) fn start_async_array(&mut self, target: V, list: V, mapper: V, this: V) {
        self.await_array_item(target, list, 0, mapper, this);
    }

    fn await_array_item(&mut self, next: V, list: V, index: usize, mapper: V, this: V) {
        let Some(&v) = self.items(list).and_then(|items| items.get(index)) else {
            return self.group_done(next, Group::All, list);
        };
        let p = self.promise_resolve(v);
        self.attach_reaction(
            p,
            Reaction {
                next,
                action: Action::ArrayItem {
                    list,
                    index,
                    mapper,
                    this,
                    mapped: false,
                },
            },
        );
    }

    pub(crate) fn aggregate(&mut self, name: &str, list: V) -> V {
        self.promise_call(name, U, &[list], false)
    }

    fn group_done(&mut self, target: V, kind: Group, items: V) {
        let items = if self.native_cells.owner.is_null() && self.native_cells.active.is_null() {
            items
        } else {
            match crate::aot::entry::array_result(self, items) {
                Ok(v) => v,
                Err(e) => {
                    let error = self.promise_error("TypeError", &e);
                    return self.promise_settle(target, true, error);
                }
            }
        };
        if matches!(kind, Group::Any) {
            let reason = self.promise_error("AggregateError", "All promises were rejected");
            self.set(reason, "errors", items);
            self.promise_settle(target, true, reason);
        } else {
            self.promise_settle(target, false, items);
        }
    }

    fn group_item(&mut self, target: V, kind: Group, index: usize, outcome: Outcome) {
        if matches!(kind, Group::Race)
            || matches!(kind, Group::Any) && outcome.is_ok()
            || matches!(kind, Group::All) && outcome.is_err()
        {
            return self.resolve_at(target, 0, outcome);
        }
        let Some(Cell::Promise(p)) = self.cell_mut(target) else {
            return;
        };
        let Some((list, remaining)) = &mut p.group else {
            return;
        };
        *remaining -= 1;
        let (list, last) = (*list, *remaining == 0);
        let item = if matches!(kind, Group::Settled) {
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
        } else {
            value(outcome)
        };
        if let Some(values) = self.items_mut(list) {
            values[index] = item;
        }
        if last {
            self.group_done(target, kind, list)
        }
    }

    fn promise_group(&mut self, kind: Group, source: V) -> V {
        let target = self.promise_new();
        let items = match self.cell(source) {
            Some(Cell::List(items) | Cell::Typed(items, _)) => items.clone(),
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
            let list = self.array(vec![U; items.len()]);
            if items.is_empty() {
                self.group_done(target, kind, list);
                return target;
            }
            if let Some(Cell::Promise(state)) = self.cell_mut(target) {
                state.group = Some((list, items.len()))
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
