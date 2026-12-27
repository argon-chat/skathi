use sk_runtime::{testing::on_js_thread, JsRuntime};

#[test]
fn web_crypto_globals() {
    on_js_thread(|| {
        JsRuntime::with(|rt| {
            rt.eval("if (!(crypto instanceof Crypto && crypto.subtle instanceof SubtleCrypto && CryptoKey.prototype.constructor === CryptoKey)) throw Error('Web Crypto globals')", "globals.js").unwrap();
        })
    });
}
