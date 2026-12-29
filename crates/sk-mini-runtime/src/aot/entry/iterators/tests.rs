use super::super::{tests::compile_named, Image, Instance, Value};

fn fixture(source: &str, body: impl FnOnce(&mut Instance<'_>, &Value)) {
    let bytes = compile_named(
        "entry.cjs",
        &format!("globalThis.probe = function probe{source};"),
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Instance::new(&image).unwrap();
    // SAFETY: the module only installs the test function in this instance.
    unsafe { m.evaluate(1) }.unwrap();
    let f = m.global("probe").unwrap();
    body(&mut m, &f);
}

fn check(source: &str, expected: &str) {
    fixture(source, |m, f| {
        // SAFETY: the probe only accesses local JS values and the instance's builtins.
        let result = unsafe { m.call(f, &[]) }.unwrap();
        assert_eq!(m.text(&result).unwrap(), expected);
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn constructor_and_wrappers_preserve_identity_and_cache_next() {
    check(
        r#"() {
            let errors = 0;
            try { Iterator(); } catch (e) { if (e instanceof TypeError) errors++; }
            try { new Iterator(); } catch (e) { if (e instanceof TypeError) errors++; }
            class Counter extends Iterator {
                next() { return { done: true }; }
            }
            const counter = new Counter();
            const result = { done: false, value: 42 };
            let reads = 0;
            const source = {
                get next() { reads++; return () => result; },
                return() { return result; }
            };
            const wrapper = Iterator.from(source);
            const first = wrapper.next();
            const second = wrapper.next();
            return [errors, counter instanceof Iterator, Iterator.from(counter) === counter,
                Iterator.prototype.constructor === Iterator,
                wrapper[Symbol.iterator]() === wrapper, first === result, second === first,
                wrapper.return() === result, reads, Iterator.from("a😀").toArray().length].join();
        }"#,
        "2,true,true,true,true,true,true,true,1,2",
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn lazy_chain_keeps_suspended_inner_iterator_alive() {
    fixture(
        r#"(helper) {
            if (helper) return helper.toArray().join();
            let calls = 0;
            const chain = [1,2,3,4].values().drop(1)
                .filter((x, i) => i !== 1)
                .map((x, i) => { calls++; return x + i; })
                .flatMap((x, i) => [x, x + 10 + i]).take(3);
            if (calls !== 0 || chain.next().value !== 2 || calls !== 1) throw 1;
            return chain;
        }"#,
        |m, f| {
            // SAFETY: the returned helper remains rooted while the instance collects.
            let helper = unsafe { m.call(f, &[Value::UNDEFINED]) }.unwrap();
            m.collect(true);
            // SAFETY: the same instance resumes the suspended helper.
            let result = unsafe { m.call(f, &[helper]) }.unwrap();
            assert_eq!(m.text(&result).unwrap(), "12,5");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn for_of_closes_a_helper_and_advances_strings_by_code_point() {
    check(
        r#"() {
            const log = [];
            function read(iterable, limit) {
                for (const value of iterable) {
                    log.push(value);
                    if (--limit === 0) break;
                }
            }
            function* values() {
                try { yield 1; yield 2; } finally { log.push("closed"); }
            }
            const helper = values().map(x => x + 3);
            read(helper, 1);
            log.push(helper.next().done);
            read("a😀b", 3);
            return log.join();
        }"#,
        "4,closed,true,a,😀,b",
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn reentrant_close_distinguishes_start_from_yield() {
    check(
        r#"() {
            const log = [];
            let it;
            const source = {
                next() { return {value: 1, done: false}; },
                return() {
                    try { log.push(it.return().done); } catch (e) { log.push(e instanceof TypeError); }
                    try { log.push(it.next().done ? "done" : "value"); }
                    catch (e) { log.push(e instanceof TypeError ? "busy" : "other"); }
                    return {};
                }
            };
            it = Iterator.prototype.filter.call(source, () => true);
            it.return();
            it.return();
            it = Iterator.prototype.take.call(source, Infinity);
            it.next();
            it.return();
            it.return();
            return log.join();
        }"#,
        "true,done,true,busy",
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn flat_map_closes_in_order_and_preserves_the_original_throw() {
    check(
        r#"() {
            const log = [];
            const outer = {
                next() { return { value: 1 }; },
                return() { log.push("outer"); throw 2; }
            };
            const inner = {
                next() { return { value: 2 }; },
                return() { log.push("inner"); throw 3; }
            };
            const make = () => Iterator.prototype.flatMap.call(outer, () => inner);
            const a = make();
            a.next();
            try { a.return(); } catch (e) { log.push(e); }
            log.push(a.next().done);
            inner.next = () => { throw 4; };
            const b = make();
            try { b.next(); } catch (e) { log.push(e); }
            log.push(b.return().done);
            try { Iterator.prototype.map.call(outer, () => { throw 5; }).next(); }
            catch (e) { log.push(e); }
            return log.join();
        }"#,
        "inner,outer,3,true,outer,4,true,outer,5",
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn argument_validation_and_step_failures_have_distinct_close_rules() {
    check(
        r#"() {
            const log = [];
            let i = 0;
            const source = {
                get next() {
                    log.push("next");
                    return () => ++i === 1 ? {get value() { throw 1; }} :
                        {get done() { throw 2; }};
                },
                return() { log.push("close"); return {}; }
            };
            const p = Iterator.prototype;
            try { p.take.call(source, NaN); } catch (e) { log.push(e instanceof RangeError); }
            try { p.filter.call(source, 0); } catch (e) { log.push(e instanceof TypeError); }
            try { p.drop.call(source, 1.5).next(); } catch (e) { log.push(e); }
            try { p.toArray.call(source); } catch (e) { log.push(e); }
            const invalid = p.map.call({next: null}, x => x);
            try { invalid.next(); } catch (e) { log.push(e instanceof TypeError); }
            log.push(invalid.next().done);
            return log.join();
        }"#,
        "close,true,close,true,next,2,next,2,true,true",
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn iterator_consumers_use_indices_and_close_only_on_short_circuit() {
    check(
        r#"() {
            const log = [];
            function* values() { yield 3; yield 4; }
            const op = (a, x, i) => { log.push(i); return (a || 0) + x; };
            log.push(values().reduce(op));
            log.push(values().reduce(op, undefined));
            log.push(values().reduce(op, 2));
            try { [].values().reduce(op); } catch (e) { log.push(e instanceof TypeError); }
            values().forEach((x, i) => log.push(x + i));
            const it = {
                next() { return {value: 9}; },
                return() { log.push("close"); return {}; }
            };
            const p = Iterator.prototype;
            log.push(p.some.call(it, x => x === 9));
            log.push(p.every.call(it, x => x < 9));
            log.push(p.find.call(it, x => x === 9));
            return log.join();
        }"#,
        "1,7,0,1,7,0,1,9,true,3,5,close,true,close,false,close,9",
    );
}
