use redjs::api::Context;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const FILES: &[&str] = &[
    "generateKey/successes_Ed25519",
    "generateKey/successes_X25519",
    "generateKey/successes_ECDSA",
    "generateKey/successes_ECDH",
    "generateKey/failures_Ed25519",
    "generateKey/failures_X25519",
    "generateKey/failures_ECDSA",
    "generateKey/failures_ECDH",
    "import_export/okp_importKey_Ed25519",
    "import_export/okp_importKey_X25519",
    "import_export/okp_importKey_failures_Ed25519",
    "import_export/okp_importKey_failures_X25519",
    "import_export/okp_malformed_asn1",
    "import_export/okp_fixed_length",
    "import_export/ec_importKey",
    "import_export/ec_importKey_failures_ECDSA",
    "import_export/ec_importKey_failures_ECDH",
    "sign_verify/eddsa_curve25519",
    "sign_verify/eddsa_small_order_points",
    "sign_verify/ecdsa",
    "derive_bits_keys/cfrg_curves_bits_curve25519",
    "derive_bits_keys/cfrg_curves_keys_curve25519",
    "derive_bits_keys/ecdh_bits",
    "derive_bits_keys/ecdh_keys",
    "wrapKey_unwrapKey/wrapKey_unwrapKey",
    "modern-algos/generateKey/successes_ML-KEM",
    "modern-algos/generateKey/failures_ML-KEM",
    "modern-algos/generateKey/successes_ML-DSA",
    "modern-algos/generateKey/failures_ML-DSA",
    "modern-algos/import_export/ML-KEM_importKey",
    "modern-algos/import_export/ML-DSA_importKey",
    "modern-algos/encap_decap/encap_decap_bits",
    "modern-algos/encap_decap/encap_decap_keys",
    "modern-algos/sign_verify/mldsa",
];

#[test]
#[ignore = "requires WebCryptoAPI from the pinned WPT checkout"]
fn web_platform_tests() {
    let root = std::env::var("SK_WEBCRYPTO_WPT").unwrap();
    let mut failed = Vec::new();
    for path in FILES {
        let c = Context::new();
        // SAFETY: the context is fresh and owned by this thread.
        unsafe {
            assert_eq!(redjs::ffi::redjs_web_install(c.raw()), 0);
            assert_eq!(
                redjs::webapi::install_with_crypto(c.raw(), "", "", sk_iot_crypto::registry()),
                0
            );
        }
        let file = Path::new(&root).join(format!("{path}.https.any.js"));
        let source = std::fs::read_to_string(&file).unwrap();
        let mut script = String::from(
            "globalThis.wptResult=null; globalThis.wptSkip=/RSA|MLKEM[0-9]/; (async()=>{\n",
        );
        script.push_str(include_str!("../../../packages/test/webcrypto/harness.js"));
        for dep in source
            .lines()
            .filter_map(|l| l.strip_prefix("// META: script="))
        {
            if dep == "/common/subset-tests.js" {
                continue;
            }
            script.push('\n');
            script.push_str(&std::fs::read_to_string(file.parent().unwrap().join(dep)).unwrap());
        }
        script.push('\n');
        script.push_str(&source);
        script.push_str("\nreturn runCases()})().then(n=>wptResult='pass '+n,e=>wptResult=String(e)+' '+e.stack);0");
        c.eval(&script).unwrap();
        let start = Instant::now();
        loop {
            // SAFETY: the worker loop takes the same VM lock around a pump.
            unsafe {
                redjs::ffi::redjs_lock(c.raw());
                redjs::ffi::redjs_pump(c.raw(), 7, &mut Default::default());
                redjs::ffi::redjs_unlock(c.raw());
            }
            let result = c
                .to_rust_string(c.global_get("wptResult").unwrap())
                .unwrap();
            if result != "null" {
                eprintln!("{path} {result}");
                if !result.starts_with("pass ") {
                    failed.push(path);
                }
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(300), "{path}");
            std::thread::yield_now();
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
