use redjs::webapi::crypto::{Op, Registry};
use std::collections::BTreeMap;

fn main() {
    let registry = Registry::default();
    let mut methods = BTreeMap::new();
    for (name, op) in [
        ("digest", Op::Digest),
        ("sign", Op::Sign),
        ("verify", Op::Verify),
        ("encrypt", Op::Encrypt),
        ("decrypt", Op::Decrypt),
        ("generateKey", Op::Generate),
        ("importKey", Op::Import),
        ("exportKey", Op::Export),
        ("wrapKey", Op::Wrap),
        ("unwrapKey", Op::Unwrap),
        ("deriveBits", Op::Derive),
        ("deriveKey", Op::Derive),
        ("derivedKeyType", Op::Length),
        ("encapsulateKey", Op::Encapsulate),
        ("encapsulateBits", Op::Encapsulate),
        ("decapsulateKey", Op::Decapsulate),
        ("decapsulateBits", Op::Decapsulate),
    ] {
        let names = registry
            .algorithms()
            .iter()
            .filter(|a| {
                if matches!(op, Op::Length) && matches!(a.name, "PBKDF2" | "HKDF") {
                    return false;
                }
                a.supports(op)
                    || op == Op::Wrap && a.supports(Op::Encrypt)
                    || op == Op::Unwrap && a.supports(Op::Decrypt)
            })
            .map(|a| a.name)
            .collect::<Vec<_>>();
        if !names.is_empty() || matches!(op, Op::Encapsulate | Op::Decapsulate) {
            methods.insert(name, names);
        }
    }
    println!("{}", serde_json::to_string(&methods).unwrap());
}
