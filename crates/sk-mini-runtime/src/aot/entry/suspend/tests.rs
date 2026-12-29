use super::super::{tests::compile, Instance};
use crate::aot::Image;

fn run(source: &str, expected: f64) {
    let bytes = compile(source);
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: this test pins the compiled fixture throughout its microtask checkpoint.
    unsafe {
        let ctx = m.context();
        m.evaluate(1).unwrap();
        m.collect(true);
        redjs::web::checkpoint(ctx);
    }
    m.after_wave();
    assert!(!m.vm.failed());
    assert_eq!(
        m.global("answer").and_then(|v| v.as_number()),
        Some(expected)
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn sync_generator() {
    run(
        r#"
        function* seq(n:number){ const sent=yield n; yield n+sent; return 3; }
        const g=seq(10);
        const first=g.next();
        const second=g.next(19);
        const last=g.next();
        globalThis.answer=first.value+second.value+(last.done?last.value:0);
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn delegated_generator() {
    run(
        r#"
        function* seq(){yield 1; yield* [2,3,4]; yield 5;}
        let sum=0;
        for(const n of seq()){sum+=n;}
        globalThis.answer=sum;
    "#,
        15.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn async_generator() {
    run(
        r#"
        async function* seq(){yield await Promise.resolve(40);yield 2;}
        async function main(){
            const g=seq();
            const one=await g.next();
            const two=await g.next();
            globalThis.answer=Number(one.value)+Number(two.value);
        }
        main();
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn promise_reactions() {
    run(
        r#"
        function chain(start:Promise<number>, increment:number){
            start.then(v=>v+increment).then(x=>x*2).then(answer=>{globalThis.answer=answer});
        }
        chain(Promise.resolve(19),2);
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn async_iteration() {
    run(
        r#"
        async function main(){
            let result=0;
            for await(const n of [Promise.resolve(40),Promise.resolve(2)]){result+=n;}
            globalThis.answer=result;
        }
        main();
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn dynamic_generator_return_after_await() {
    run(
        r#"
        function* seq(s:string){ try {yield s + "A"; yield s+"B";} finally {globalThis.closed=1;} }
        async function main(){
            const seq1=seq("x");
            const call=(key:string,arg?:string)=>Reflect.apply(Reflect.get(seq1,key),seq1,[arg]) as IteratorResult<string,string>;
            const one=call("next");
            await Promise.resolve();
            const two=call("next");
            const last=call("return","xC");
            globalThis.answer=(one.value==="xA"&&two.value==="xB"&&last.done&&last.value==="xC"&&globalThis.closed===1)?42:0;
        }
        main();
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn async_generator_queue() {
    run(
        r#"
        async function* seq(){yield await Promise.resolve(40);yield 2;return 3;}
        async function main(){
            const g=seq();
            const p=g.next();
            const q=g.next();
            const r=g.next();
            const one=await p;
            const two=await q;
            const three=await r;
            globalThis.answer=Number(one.value)+Number(two.value)+(three.done?Number(three.value):0);
        }
        main();
    "#,
        45.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn await_inside_enumeration() {
    run(
        r#"
        async function main(obj:Record<string,number>){
            let result=0;
            for (const key in obj){result += await Promise.resolve(obj[key]);}
            globalThis.answer=result;
        }
        main({one:10,two:32});
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn throw_rejects_the_returned_promise() {
    run(
        r#"
        async function main(){throw 42;}
        main().catch(x=>{globalThis.answer=x;});
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn rejected_await_inside_try() {
    run(
        r#"
        async function main(input:Promise<number>){
            try {globalThis.answer=await input;} catch (err) {globalThis.answer=err;}
        }
        main(Promise.reject(42));
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn caught_rejection_settles_outer_await() {
    run(
        r#"
        async function read() {
            const response = await Promise.resolve({status: 40});
            const n = await Promise.resolve(2);
            try {
                await Promise.reject(new TypeError("revoked"));
                return 0;
            } catch {
                return response.status + n;
            }
        }
        async function invoke(probe) {
            try { globalThis.answer = await probe.read(); }
            catch { globalThis.answer = -1; }
        }
        invoke({read});
        "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn awaited_call_returns_a_string_from_catch() {
    run(
        r#"
        async function read() {
            await Promise.resolve("first");
            await Promise.resolve("second");
            try {
                await Promise.reject("oops");
                return "ok";
            } catch {
                return "caught";
            }
        }
        async function run() {
            globalThis.answer = (await read()) === "caught" ? 42 : 0;
        }
        run();
        "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn resumed_async_return_adopts_a_promise() {
    let bytes = compile(
        r#"
        async function inner(input: Promise<number>) {
            const n = await input;
            return Promise.resolve(n + 1);
        }
        async function outer(input: Promise<number>) {
            globalThis.answer = await inner(input);
        }
        outer(Promise.resolve(41));
        "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the owner stays pinned until its own microtask queue drains.
    unsafe {
        let g = m.context();
        m.evaluate(1).unwrap();
        assert!(m.global("answer").is_none());
        m.collect(true);
        redjs::web::checkpoint(g);
    }
    m.after_wave();
    assert!(!m.vm.failed());
    assert!(m.vm.native_cells.suspended.is_empty());
    assert_eq!(m.global("answer").unwrap().as_number(), Some(42.));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn saved_frame_resumes_after_gc_and_a_second_await() {
    let bytes = compile(
        r#"
        async function work(input: Promise<number>) {
            const state = { name: "value", offset: 2 };
            const n = await input;
            const m = await Promise.resolve(n+state.offset);
            globalThis.answer=state.name+m;
            return m;
        }
        work(Promise.resolve(40)).then(n=>{globalThis.done=n});
    "#,
    );
    let image = Image::parse(&bytes).unwrap();
    let mut m = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the owner stays pinned until its own microtask queue drains.
    unsafe {
        let g = m.context();
        m.evaluate(1).unwrap();
        assert!(m.global("answer").is_none());
        m.collect(true);
        redjs::web::checkpoint(g);
    }
    m.after_wave();
    assert!(!m.vm.failed());
    assert!(m.vm.native_cells.suspended.is_empty());
    let result = m.global("answer").unwrap();
    assert_eq!(m.text(&result).unwrap(), "value42");
    assert_eq!(m.global("done").unwrap().as_number(), Some(42.));
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn generator_catches_throw() {
    run(
        r#"
        function* seq(){try { yield 1; } catch (x){ yield x; }}
        const g=seq();
        g.next();
        globalThis.answer=g.throw(42).value;
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn for_await_over_async_generator() {
    run(
        r#"
        async function* seq(n:number){ yield await Promise.resolve(n); yield 2; }
        async function main(){
            let result=0;
            for await(const n of seq(40)){result+=n;}
            globalThis.answer=result;
        }
        main();
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn mixed_all_settled() {
    run(
        r#"
        async function main(){
            const results=await Promise.allSettled([Promise.resolve(40),Promise.reject(2)]);
            if(results[0].status==="fulfilled"&&results[1].status==="rejected")
                globalThis.answer=results[0].value+results[1].reason;
        }
        main();
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn throw_after_await() {
    run(
        r#"
        async function main(){await Promise.resolve();throw 42;}
        main().catch(x=>{globalThis.answer=x;});
    "#,
        42.,
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn async_generator_recovers_from_rejected_await() {
    run(
        r#"
        async function* seq(p:Promise<number>){try{yield await p;}catch(reason){yield Number(reason)+1;}}
        async function main(){
            const g=seq(Promise.reject(41));
            globalThis.answer=(await g.next()).value;
        }
        main();
    "#,
        42.,
    );
}
