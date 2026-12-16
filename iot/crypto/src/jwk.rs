use base64ct::{Base64UrlUnpadded, Encoding};
use redjs::webapi::crypto::{Bytes, Error, Jwk, KeyHandle, Options, Result};
use std::collections::HashSet;
use zeroize::Zeroizing;

pub fn check(jwk: &Jwk, kty: &str, usage: &str, opts: Options) -> Result<()> {
    if jwk.kty.as_deref() != Some(kty) {
        return Err(Error::data(format!("JWK kty must be {kty}")));
    }
    if !opts.usages.is_empty() && jwk.usage.as_deref().is_some_and(|u| u != usage) {
        return Err(Error::data("JWK use does not match the key"));
    }
    if let Some(ops) = &jwk.key_ops {
        let set: HashSet<_> = ops.iter().map(String::as_str).collect();
        if set.len() != ops.len() || !opts.usages.names().all(|n| set.contains(n)) {
            return Err(Error::data("Invalid JWK key_ops"));
        }
    }
    if jwk.ext == Some(false) && opts.extractable {
        return Err(Error::data("JWK ext forbids extraction"));
    }
    Ok(())
}

pub fn decode(value: Option<&str>, name: &str, len: usize) -> Result<Bytes> {
    let invalid = || Error::data(format!("Invalid JWK {name}"));
    let value = value.ok_or_else(invalid)?;
    let mut out = Bytes::new(vec![0; len]);
    match Base64UrlUnpadded::decode(value.as_bytes(), &mut out) {
        Ok(b) if b.len() == len => Ok(out),
        _ => Err(invalid()),
    }
}

pub fn encode(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

pub fn secret(bytes: &[u8]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(Base64UrlUnpadded::encoded_len(bytes)));
    let mut buf = Zeroizing::new(vec![0; Base64UrlUnpadded::encoded_len(bytes)]);
    if let Ok(s) = Base64UrlUnpadded::encode(bytes, &mut buf) {
        out.push_str(s);
    }
    out
}

pub fn export(key: &KeyHandle, kty: &str) -> Jwk {
    Jwk {
        kty: Some(kty.into()),
        key_ops: Some(key.options.usages.names().map(str::to_owned).collect()),
        ext: Some(key.options.extractable),
        ..Jwk::default()
    }
}
