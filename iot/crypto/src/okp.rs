use crate::{asn1, jwk, random};
use der::asn1::ObjectIdentifier;
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use redjs::webapi::crypto::*;
use subtle::ConstantTimeEq;
use x25519_dalek::{PublicKey, StaticSecret};

const ID_X25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.110");
const ID_ED25519: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.101.112");

struct Public([u8; 32]);
struct EdPrivate(SigningKey);
struct XPrivate(StaticSecret);
impl KeyMaterial for Public {}
impl KeyMaterial for EdPrivate {}
impl KeyMaterial for XPrivate {}

pub static ED25519: Algorithm = Algorithm {
    generate_pair: Some(|p, opts| generate(p, opts, Kind::Ed)),
    import: Some(|p, f, data, opts| import(p, f, data, opts, Kind::Ed)),
    export: Some(|k, f| export(k, f, Kind::Ed)),
    sign: Some(sign),
    verify: Some(verify),
    ..Algorithm::new("Ed25519")
};

pub static X25519: Algorithm = Algorithm {
    params: &[ParamSet(Op::Derive, &[Member("public", Idl::Key, true)])],
    generate_pair: Some(|p, opts| generate(p, opts, Kind::X)),
    import: Some(|p, f, data, opts| import(p, f, data, opts, Kind::X)),
    export: Some(|k, f| export(k, f, Kind::X)),
    derive_bits: Some(derive),
    ..Algorithm::new("X25519")
};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ed,
    X,
}

impl Kind {
    fn oid(self) -> ObjectIdentifier {
        match self {
            Kind::Ed => ID_ED25519,
            Kind::X => ID_X25519,
        }
    }
    fn crv(self) -> &'static str {
        match self {
            Kind::Ed => "Ed25519",
            Kind::X => "X25519",
        }
    }
    fn usage(self) -> &'static str {
        match self {
            Kind::Ed => "sig",
            Kind::X => "enc",
        }
    }
    fn public_usages(self) -> &'static [&'static str] {
        match self {
            Kind::Ed => &["verify"],
            Kind::X => &[],
        }
    }
    fn private_usages(self) -> &'static [&'static str] {
        match self {
            Kind::Ed => &["sign"],
            Kind::X => &["deriveKey", "deriveBits"],
        }
    }
    fn private(self, seed: &[u8; 32]) -> Box<dyn KeyMaterial> {
        match self {
            Kind::Ed => Box::new(EdPrivate(SigningKey::from_bytes(seed))),
            Kind::X => {
                let copy = zeroize::Zeroizing::new(*seed);
                Box::new(XPrivate(StaticSecret::from(*copy)))
            }
        }
    }
}

fn public_of(k: &KeyHandle) -> Result<[u8; 32]> {
    if let Ok(p) = k.material::<Public>() {
        return Ok(p.0);
    }
    if let Ok(s) = k.material::<EdPrivate>() {
        return Ok(s.0.verifying_key().to_bytes());
    }
    Ok(PublicKey::from(&k.material::<XPrivate>()?.0).to_bytes())
}

fn seed_of(k: &KeyHandle) -> Result<zeroize::Zeroizing<[u8; 32]>> {
    if let Ok(s) = k.material::<EdPrivate>() {
        return Ok(zeroize::Zeroizing::new(s.0.to_bytes()));
    }
    Ok(zeroize::Zeroizing::new(
        k.material::<XPrivate>()?.0.to_bytes(),
    ))
}

fn key(
    p: &Params,
    kind: KeyKind,
    opts: Options,
    material: Box<dyn KeyMaterial>,
) -> Result<KeyHandle> {
    KeyHandle::new(p.algorithm, KeyParams::default(), kind, opts, material)
}

fn generate(p: &Params, opts: Options, kind: Kind) -> Result<KeyPair> {
    let all: Vec<_> = kind
        .public_usages()
        .iter()
        .chain(kind.private_usages())
        .copied()
        .collect();
    opts.usages.only(&all)?;
    let private = key(
        p,
        KeyKind::Private,
        Options {
            extractable: opts.extractable,
            usages: opts.usages.intersection(kind.private_usages()),
        },
        kind.private(&*random::<32>()?),
    )?;
    Ok(KeyPair {
        public: key(
            p,
            KeyKind::Public,
            Options {
                extractable: true,
                usages: opts.usages.intersection(kind.public_usages()),
            },
            Box::new(Public(public_of(&private)?)),
        )?,
        private,
    })
}

fn bytes32(data: &[u8]) -> Result<[u8; 32]> {
    data.try_into()
        .map_err(|_| Error::data("The key must be 32 bytes"))
}

fn import(p: &Params, f: Format, data: KeyData, opts: Options, kind: Kind) -> Result<KeyHandle> {
    let public =
        |opts: Options, bytes: [u8; 32]| key(p, KeyKind::Public, opts, Box::new(Public(bytes)));
    let private = |opts: Options, data: &[u8]| -> Result<KeyHandle> {
        let mut seed = zeroize::Zeroizing::new([0; 32]);
        if data.len() != seed.len() {
            return Err(Error::data("The key must be 32 bytes"));
        }
        seed.copy_from_slice(data);
        key(p, KeyKind::Private, opts, kind.private(&seed))
    };
    match (f, data) {
        (Format::Spki, KeyData::Raw(data)) => {
            opts.usages.only(kind.public_usages())?;
            let spki = asn1::spki(&data)?;
            if spki.oid != kind.oid() || spki.params.is_some() {
                return Err(Error::data(format!("The key is not an {} key", kind.crv())));
            }
            public(opts, bytes32(spki.key)?)
        }
        (Format::Pkcs8, KeyData::Raw(data)) => {
            opts.usages.only(kind.private_usages())?;
            let info = asn1::pkcs8(&data)?;
            if info.oid != kind.oid() || info.params.is_some() {
                return Err(Error::data(format!("The key is not an {} key", kind.crv())));
            }
            let k = private(opts, asn1::octets(info.key)?)?;
            if info
                .public
                .is_some_and(|q| q != public_of(&k).unwrap_or_default())
            {
                return Err(Error::data("The public key does not match the private key"));
            }
            Ok(k)
        }
        (Format::Raw | Format::RawPublic, KeyData::Raw(data)) => {
            opts.usages.only(kind.public_usages())?;
            public(opts, bytes32(&data)?)
        }
        (Format::Jwk, KeyData::Jwk(j)) => {
            let has_d = j.d.is_some();
            opts.usages.only(if has_d {
                kind.private_usages()
            } else {
                kind.public_usages()
            })?;
            jwk::check(&j, "OKP", kind.usage(), opts)?;
            if j.crv.as_deref() != Some(kind.crv()) {
                return Err(Error::data(format!("JWK crv must be {}", kind.crv())));
            }
            if kind == Kind::Ed
                && j.alg
                    .as_deref()
                    .is_some_and(|a| a != "Ed25519" && a != "EdDSA")
            {
                return Err(Error::data("JWK alg does not match the key"));
            }
            let x = bytes32(&jwk::decode(j.x.as_deref(), "x", 32)?)?;
            if !has_d {
                return public(opts, x);
            }
            let d = jwk::decode(j.d.as_deref().map(String::as_str), "d", 32)?;
            let k = private(opts, &d)?;
            if public_of(&k)? != x {
                return Err(Error::data("JWK x does not match d"));
            }
            Ok(k)
        }
        _ => Err(Error::unsupported("Unsupported key format")),
    }
}

fn export(k: &KeyHandle, f: Format, kind: Kind) -> Result<KeyData> {
    let public_only = || {
        if k.kind == KeyKind::Public {
            Ok(())
        } else {
            Err(Error::access("Only a public key exports in this format"))
        }
    };
    match f {
        Format::Spki => {
            public_only()?;
            asn1::write_spki(kind.oid(), None, &public_of(k)?).map(KeyData::Raw)
        }
        Format::Pkcs8 => {
            if k.kind != KeyKind::Private {
                return Err(Error::access("Only a private key exports as pkcs8"));
            }
            let inner = asn1::write_octets(&*seed_of(k)?)?;
            asn1::write_pkcs8(kind.oid(), None, &inner).map(KeyData::Raw)
        }
        Format::Raw | Format::RawPublic => {
            public_only()?;
            Ok(KeyData::Raw(Bytes::new(public_of(k)?.to_vec())))
        }
        Format::Jwk => {
            let mut j = jwk::export(k, "OKP");
            if kind == Kind::Ed {
                j.alg = Some("Ed25519".into());
            }
            j.crv = Some(kind.crv().into());
            j.x = Some(jwk::encode(&public_of(k)?));
            if k.kind == KeyKind::Private {
                j.d = Some(jwk::secret(&*seed_of(k)?));
            }
            Ok(KeyData::Jwk(j))
        }
        _ => Err(Error::unsupported("Unsupported key format")),
    }
}

fn sign(_: &Params, k: &KeyHandle, data: &[u8]) -> Result<Bytes> {
    let key = &k.material::<EdPrivate>()?.0;
    Ok(Bytes::new(key.sign(data).to_bytes().to_vec()))
}

fn verify(_: &Params, k: &KeyHandle, sig: &[u8], data: &[u8]) -> Result<bool> {
    let Ok(public) = VerifyingKey::from_bytes(&k.material::<Public>()?.0) else {
        return Ok(false);
    };
    let Ok(sig) = <&[u8; 64]>::try_from(sig) else {
        return Ok(false);
    };
    Ok(public
        .verify_strict(data, &ed25519_dalek::Signature::from_bytes(sig))
        .is_ok())
}

fn derive(p: &Params, k: &KeyHandle, length: Option<u32>) -> Result<Bytes> {
    let peer = p
        .key("public")
        .ok_or_else(|| Error::access("Missing peer key"))?;
    if length.is_some_and(|n| n > 256) {
        return Err(Error::operation("X25519 derives at most 256 bits"));
    }
    let shared = k
        .material::<XPrivate>()?
        .0
        .diffie_hellman(&PublicKey::from(peer.material::<Public>()?.0));
    if shared.as_bytes().ct_eq(&[0; 32]).into() {
        return Err(Error::operation("The shared secret is zero"));
    }
    Ok(crate::truncate(shared.as_bytes(), length))
}
