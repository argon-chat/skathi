//! The asymmetric Web Crypto algorithms of the Skathi iot edition, as rows of redjs's algorithm table.

mod asn1;
mod ec;
mod jwk;
mod okp;

use redjs::webapi::crypto::{Bytes, Error, Registry, Result};
use zeroize::Zeroizing;

/// The open host's algorithms with Ed25519, X25519, ECDSA and ECDH added.
pub fn registry() -> Registry {
    let mut registry = Registry::default();
    register(&mut registry);
    registry
}

/// Adds this edition's algorithms to `registry`.
pub fn register(registry: &mut Registry) {
    for row in [&okp::ED25519, &okp::X25519, &ec::ECDSA, &ec::ECDH] {
        registry.register(row);
    }
}

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0; N]);
    getrandom::fill(&mut *bytes).map_err(|_| Error::operation("Key generation failed"))?;
    Ok(bytes)
}

fn truncate(secret: &[u8], bits: Option<u32>) -> Bytes {
    let Some(bits) = bits else {
        return Bytes::new(secret.to_vec());
    };
    let mut out = Bytes::new(secret[..bits.div_ceil(8) as usize].to_vec());
    if bits % 8 != 0 {
        *out.last_mut().unwrap() &= 0xff << (8 - bits % 8);
    }
    out
}
