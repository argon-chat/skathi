use redjs::{api::Context, webapi::crypto::Registry};
use std::time::{Duration, Instant};

pub fn context(registry: Registry) -> Context {
    let c = Context::new();
    // SAFETY: the context is fresh and owned by this thread.
    unsafe {
        assert_eq!(redjs::ffi::redjs_web_install(c.raw()), 0);
        assert_eq!(
            redjs::webapi::install_with_crypto(c.raw(), "", "", registry),
            0
        );
    }
    c
}

fn value(c: &Context, name: &str) -> String {
    c.to_rust_string(c.global_get(name).unwrap()).unwrap()
}

pub fn run(c: &Context, body: &str) {
    let src = format!(
        r#"globalThis.testResult = null;
    (async () => {{
      const subtle=crypto.subtle, bytes=(...args)=>new Uint8Array(args);
      const eq=(a,b)=>{{ if (JSON.stringify(a)!==JSON.stringify(b)) throw Error(JSON.stringify([a,b])); }};
      const rejects=async(p,name)=>{{try{{await p;}}catch(e){{eq(e.name,name);return;}}throw Error("expected "+name);}};
      const hex=b=>Array.from(new Uint8Array(b),v=>v.toString(16).padStart(2,'0')).join('');
      {body}
    }})().then(()=>testResult="pass", e=>testResult=String(e)+" "+e.stack);0"#
    );
    c.eval(&src).unwrap();
    let start = Instant::now();
    loop {
        // SAFETY: the worker loop takes the same VM lock around a pump.
        unsafe {
            redjs::ffi::redjs_lock(c.raw());
            redjs::ffi::redjs_pump(c.raw(), 7, &mut Default::default());
            redjs::ffi::redjs_unlock(c.raw());
        }
        let result = value(c, "testResult");
        if result != "null" {
            assert_eq!(result, "pass");
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "promise did not settle"
        );
        std::thread::yield_now();
    }
}
