use sk_runtime::{testing::on_js_thread, JsRuntime};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[test]
fn web_crypto_globals() {
    on_js_thread(|| {
        JsRuntime::with(|rt| {
            rt.eval("if (!(crypto instanceof Crypto && crypto.subtle instanceof SubtleCrypto && CryptoKey.prototype.constructor === CryptoKey)) throw Error('Web Crypto globals')", "globals.js").unwrap();
        })
    });
}

#[test]
#[ignore = "requires WebCryptoAPI from the pinned WPT checkout"]
fn web_platform_tests() {
    let root = std::env::var("SK_WEBCRYPTO_WPT").unwrap();
    on_js_thread(move || {
        JsRuntime::with(|rt| {
            let mut failed = Vec::new();
            for path in [
                "digest/digest",
                "generateKey/successes_AES-GCM",
                "generateKey/successes_AES-CTR",
                "generateKey/successes_AES-CBC",
                "generateKey/successes_AES-KW",
                "generateKey/successes_HMAC",
                "generateKey/failures_AES-CBC",
                "generateKey/failures_AES-CTR",
                "generateKey/failures_AES-GCM",
                "generateKey/failures_AES-KW",
                "generateKey/failures_HMAC",
                "import_export/symmetric_importKey",
                "wrapKey_unwrapKey/aes_kw_unwrapKey_failures",
                "wrapKey_unwrapKey/wrapKey_unwrapKey",
                "derive_bits_keys/hkdf",
                "derive_bits_keys/pbkdf2",
                "encrypt_decrypt/aes_gcm",
                "encrypt_decrypt/aes_gcm_256_iv",
                "encrypt_decrypt/aes_cbc",
                "encrypt_decrypt/aes_ctr",
                "sign_verify/hmac",
            ] {
                let file = Path::new(&root).join(format!("{path}.https.any.js"));
                let source = std::fs::read_to_string(&file).unwrap();
                let mut script = String::from("globalThis.wptResult=null; (async()=>{\n");
                script.push_str(include_str!("../../../packages/test/webcrypto/harness.js"));
                for dep in source
                    .lines()
                    .filter_map(|line| line.strip_prefix("// META: script="))
                {
                    if dep == "/common/subset-tests.js" {
                        continue;
                    }
                    script.push('\n');
                    script.push_str(
                        &std::fs::read_to_string(file.parent().unwrap().join(dep)).unwrap(),
                    );
                }
                script.push('\n');
                script.push_str(&source);
                script.push_str("\nreturn runCases()})().then(n=>wptResult='pass '+n,e=>wptResult=String(e)+' '+e.stack);0");
                rt.eval(&script, path).unwrap();
                let start = Instant::now();
                loop {
                    rt.pump(7);
                    let result = rt
                        .ctx()
                        .to_rust_string(rt.ctx().global_get("wptResult").unwrap())
                        .unwrap();
                    if result != "null" {
                        eprintln!("{path} {result}");
                        if !result.starts_with("pass ") {
                            failed.push(path)
                        }
                        break;
                    }
                    assert!(start.elapsed() < Duration::from_secs(90), "{path}");
                    std::thread::yield_now();
                }
            }
            assert!(failed.is_empty(), "{failed:?}");
        })
    });
}
