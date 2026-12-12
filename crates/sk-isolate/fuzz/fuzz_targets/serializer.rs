#![no_main]

use libfuzzer_sys::fuzz_target;
use redjs::{
    api::{Context, Value},
    webapi::serialize,
};
use sk_isolate::wire;

thread_local! {
    static VM: Context = {
        let cx=Context::with_options("useJIT=false");
        // SAFETY: this thread owns the fresh context and installs the serializer once.
        unsafe { serialize::install(cx.raw()); }
        cx.eval(r#"globalThis.makeArgs = data => {
            const buffer = new Uint8Array(data).buffer;
            const values = data.map((n,i) => {
                switch(n % 10) {
                    case 0: return new Set([n, i]);
                    case 1: return new Map([[n, String.fromCharCode(256*n+i)]]);
                    case 2: return new Uint8Array(buffer,i,1);
                    case 3: return Object.assign([],{"4294967295":n});
                    case 4: return {n,bytes:buffer};
                    case 5: return new Date(n);
                    case 6: return BigInt(n);
                    case 7: return [true,null,undefined,n];
                    case 8: return String.fromCharCode(n*256+i);
                    default: return n;
                }
            });
            return [[values,buffer],buffer];
        }"#).unwrap();
        cx
    };
}

fuzz_target!(|input: &[u8]| {
    VM.with(|cx| {
        let data = &input[..input.len().min(128)];
        let array = cx.array(data.len() as u32).unwrap();
        cx.protect(array);
        for (i, &n) in data.iter().enumerate() {
            cx.set_index(array, i as u32, Value::number(f64::from(n)))
                .unwrap();
        }
        let pair = cx
            .call(
                cx.global_get("makeArgs").unwrap(),
                Value::undefined(),
                &[array],
            )
            .unwrap();
        cx.protect(pair);
        let args = cx.get_index(pair, 0).unwrap();
        let buffer = cx.get_index(pair, 1).unwrap();
        // SAFETY: both values are rooted in pair in this thread's context.
        let encoded =
            unsafe { serialize::serialize_isolate(cx.raw(), args.0, &[buffer.0], &mut |_| true) }
                .unwrap();
        assert_eq!(encoded.attachments.len(), 1);
        assert_eq!(
            wire::validate_clone(&encoded.bytes, &[data.len()])
                .unwrap()
                .0,
            2
        );
        // SAFETY: these bytes and attachments came directly from the serializer above.
        let round = unsafe { serialize::deserialize(cx.raw(), encoded) }.unwrap();
        assert_eq!(cx.array_length(Value(round)).unwrap(), 2);
        cx.unprotect(pair);
        cx.unprotect(array);
    });
});
