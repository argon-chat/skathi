use super::checkpoint;

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn callable_proxies_work_as_executors_and_reactions() {
    checkpoint(
        r#"
        class P extends Promise<number> {}
        const exec = new Proxy((resolve: (n: number) => void) => resolve(40), {});
        const handler = new Proxy((n: number) => n + 2, {});
        new P(exec).then(handler).then(n => { globalThis.answer = n; });
        "#,
        &[("answer", 42.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn resolve_reuses_only_promises_with_the_requested_constructor() {
    checkpoint(
        r#"
        class P extends Promise<number> {}
        const p = new P(resolve => resolve(40));
        const q = P.resolve(2);
        const base = Promise.resolve(p);
        const wrapped = P.resolve(base);
        globalThis.identity = P.resolve(p) === p && P.resolve(q) === q &&
            q instanceof P && base !== p && base.constructor === Promise &&
            wrapped !== base && wrapped instanceof P ? 1 : 0;
        const sum = wrapped.then(x => q.then(y => x + y));
        globalThis.derived = sum instanceof P ? 1 : 0;
        sum.then(n => { globalThis.answer = n; });
        "#,
        &[("identity", 1.), ("derived", 1.), ("answer", 42.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn static_methods_create_and_settle_subclass_promises() {
    checkpoint(
        r#"
        class P extends Promise<number> {}
        const pair = P.withResolvers<number>();
        const rejected = P.reject(3);
        const tried = P.try((a, b) => a + b, 4, 5);
        const all = P.all([pair.promise, tried]);
        const settled = P.allSettled([rejected]);
        const any = P.any([rejected, 6]);
        const race = P.race([7]);
        globalThis.derived = [pair.promise, rejected, tried, all, settled, any, race]
            .every(p => p instanceof P) ? 1 : 0;
        pair.resolve(8);
        pair.reject(0);
        all.then(a => { globalThis.allResult = a[0] * 10 + a[1]; });
        settled.then(a => { if (a[0].status === "rejected") globalThis.reason = a[0].reason; });
        any.then(n => { globalThis.anyResult = n; });
        race.then(n => { globalThis.raceResult = n; });
        "#,
        &[
            ("derived", 1.),
            ("allResult", 89.),
            ("reason", 3.),
            ("anyResult", 6.),
            ("raceResult", 7.),
        ],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn combinators_use_the_receivers_resolve_for_each_input() {
    checkpoint(
        r#"
        let calls = 0;
        class P extends Promise<number> {}
        Object.defineProperty(P, "resolve", { value(n: number) {
            if (this === P) ++calls;
            return Promise.resolve(n + 1);
        }});
        const result = P.all([19, 21]);
        globalThis.calls = calls;
        result.then(a => { globalThis.answer = a[0] + a[1]; });
        "#,
        &[("calls", 2.), ("answer", 42.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn chaining_uses_species_and_falls_back_to_promise_for_null() {
    checkpoint(
        r#"
        class Q extends Promise<number> {}
        class P extends Promise<number> {}
        Object.defineProperty(Q, Symbol.species, { value: null });
        Object.defineProperty(P, Symbol.species, { get() { return Q; } });
        const p = P.reject(40);
        const caught = p.catch(n => n + 2);
        const chained = p.then(undefined, n => n);
        const cleaned = p.finally(() => { globalThis.ran = 1; });
        const base = caught.then(n => { globalThis.answer = n; });
        globalThis.derived = p instanceof P && caught instanceof Q && chained instanceof Q &&
            cleaned instanceof Q && base.constructor === Promise ? 1 : 0;
        cleaned.catch(n => { globalThis.reason = n; });
        "#,
        &[
            ("derived", 1.),
            ("ran", 1.),
            ("answer", 42.),
            ("reason", 40.),
        ],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn then_defers_calls_to_custom_species_resolvers() {
    checkpoint(
        r#"
        class Result {
            constructor(executor) {
                executor(n => { globalThis.value = n; }, e => { globalThis.reason = e; });
            }
        }
        class P extends Promise<number> {}
        Object.defineProperty(P, Symbol.species, { value: Result });
        const p = new P(resolve => resolve(40));
        const a = p.then(n => n + 2);
        const b = p.then(() => { throw 7; });
        globalThis.deferred = a instanceof Result && b instanceof Result &&
            globalThis.value === undefined && globalThis.reason === undefined ? 1 : 0;
        "#,
        &[("deferred", 1.), ("value", 42.), ("reason", 7.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn then_throws_species_and_capability_errors_synchronously() {
    checkpoint(
        r#"
        const marker = {};
        class P extends Promise<number> {}
        const p = new P(() => {});
        Object.defineProperty(P, Symbol.species, { configurable: true, get() { throw marker; } });
        try { p.then(); } catch (e) { globalThis.thrown = e === marker ? 1 : 0; }
        Object.defineProperty(P, Symbol.species, { configurable: true, value: 1 });
        try { p.then(); } catch (e) { globalThis.invalid = e instanceof TypeError ? 1 : 0; }
        Object.defineProperty(P, Symbol.species, { value: class {} });
        try { p.then(); } catch (e) { globalThis.missing = e instanceof TypeError ? 1 : 0; }
        "#,
        &[("thrown", 1.), ("invalid", 1.), ("missing", 1.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn promise_adoption_applies_then_and_observes_own_constructor() {
    checkpoint(
        r#"
        class P extends Promise<number> {}
        const p = P.resolve(1);
        globalThis.same = P.try(() => p) === p ? 1 : 0;
        p.constructor = Promise;
        globalThis.changed = Promise.resolve(p) === p && P.resolve(p) !== p ? 1 : 0;
        const q = P.resolve(2);
        Object.defineProperty(q, "then", { value(resolve) { resolve(42); } });
        Promise.resolve(q).then(n => { globalThis.answer = n; });
        "#,
        &[("same", 1.), ("changed", 1.), ("answer", 42.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn combinators_close_on_abrupt_resolve_and_count_each_input_once() {
    checkpoint(
        r#"
        let closed = 0, reads = 0;
        function* values() {
            try { yield 1; yield 2; yield 3; } finally { ++closed; }
        }
        class P extends Promise<number> {}
        Object.defineProperty(P, "resolve", { get() {
            ++reads;
            return (n: number) => {
                if (n === 2) throw 42;
                return { then(yes, no) { yes(n); if (n === 3) no(9); yes(8); } };
            };
        }});
        P.all(values()).catch(e => { globalThis.reason = e; });
        P.allSettled([1, 3]).then(a => {
            if (a[0].status === "fulfilled" && a[1].status === "fulfilled")
                globalThis.answer = a[0].value * 10 + a[1].value;
        });
        globalThis.order = closed * 10 + reads;
        "#,
        &[("order", 12.), ("reason", 42.), ("answer", 13.)],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn keyed_combinators_keep_enumerable_keys_across_collection() {
    checkpoint(
        r#"
        class P extends Promise<number> {}
        const sym = Symbol("item");
        const pair = P.withResolvers<number>();
        const source = { first: pair.promise, second: 2, [sym]: 10 };
        Object.defineProperty(source, "hidden", { get() { throw 7; } });
        const all = P.allKeyed(source);
        const settled = P.allSettledKeyed({ fail: P.reject(3) });
        globalThis.derived = all instanceof P && settled instanceof P ? 1 : 0;
        all.then(result => {
            if (Object.getPrototypeOf(result) === null && Object.keys(result).join() === "first,second")
                globalThis.answer = result.first + result.second + result[sym];
        });
        settled.then(result => {
            if (result.fail.status === "rejected") globalThis.reason = result.fail.reason;
        });
        pair.resolve(30);
        "#,
        &[("derived", 1.), ("answer", 42.), ("reason", 3.)],
    );
}
