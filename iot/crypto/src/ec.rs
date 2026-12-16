use crate::{asn1, jwk};
use der::asn1::{AnyRef, ObjectIdentifier};
use ecdsa::{
    hazmat::{sign_prehashed_rfc6979, verify_prehashed},
    EcdsaCurve, Signature, SignatureSize,
};
use elliptic_curve::{
    array::ArraySize,
    sec1::{FromSec1Point, ModulusSize, ToSec1Point},
    CurveArithmetic, FieldBytesSize, NonZeroScalar, PublicKey,
};
use redjs::webapi::crypto::*;
use sec1::{EcParameters, EcPrivateKey};
use sha2::digest::{block_api::BlockSizeUser, Digest};
use zeroize::Zeroizing;

const ID_EC_PUBLIC_KEY: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.2.1");

#[derive(Clone, Copy, PartialEq)]
enum Curve {
    P256,
    P384,
    P521,
}

impl Curve {
    fn named(name: Option<&str>) -> Result<Self> {
        match name {
            Some("P-256") => Ok(Self::P256),
            Some("P-384") => Ok(Self::P384),
            Some("P-521") => Ok(Self::P521),
            _ => Err(Error::unsupported("Unsupported named curve")),
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::P256 => "P-256",
            Self::P384 => "P-384",
            Self::P521 => "P-521",
        }
    }
    fn oid(self) -> ObjectIdentifier {
        ObjectIdentifier::new_unwrap(match self {
            Self::P256 => "1.2.840.10045.3.1.7",
            Self::P384 => "1.3.132.0.34",
            Self::P521 => "1.3.132.0.35",
        })
    }
    fn from_oid(oid: ObjectIdentifier) -> Option<Self> {
        [Self::P256, Self::P384, Self::P521]
            .into_iter()
            .find(|c| c.oid() == oid)
    }
    fn size(self) -> usize {
        match self {
            Self::P256 => 32,
            Self::P384 => 48,
            Self::P521 => 66,
        }
    }
    fn jws(self) -> &'static str {
        match self {
            Self::P256 => "ES256",
            Self::P384 => "ES384",
            Self::P521 => "ES512",
        }
    }
}

macro_rules! curve {
    ($curve:expr, $c:ident => $body:expr) => {
        match $curve {
            Curve::P256 => {
                type $c = p256::NistP256;
                $body
            }
            Curve::P384 => {
                type $c = p384::NistP384;
                $body
            }
            Curve::P521 => {
                type $c = p521::NistP521;
                $body
            }
        }
    };
}

struct Public {
    curve: Curve,
    point: Vec<u8>,
}

struct Private {
    curve: Curve,
    d: Zeroizing<Vec<u8>>,
    point: Vec<u8>,
}

impl KeyMaterial for Public {}
impl KeyMaterial for Private {}

fn point(curve: Curve, bytes: &[u8]) -> Result<Vec<u8>> {
    fn check<C>(bytes: &[u8]) -> Option<Vec<u8>>
    where
        C: CurveArithmetic,
        FieldBytesSize<C>: ModulusSize,
        C::AffinePoint: FromSec1Point<C> + ToSec1Point<C>,
    {
        let key = PublicKey::<C>::from_sec1_bytes(bytes).ok()?;
        Some(key.to_sec1_point(false).as_bytes().to_vec())
    }
    curve!(curve, C => check::<C>(bytes))
        .ok_or_else(|| Error::data("The public key is not a valid point"))
}

fn private(curve: Curve, d: &[u8]) -> Result<Private> {
    let invalid = || Error::data("Invalid private key");
    if d.len() > curve.size() {
        return Err(invalid());
    }
    let mut padded = Zeroizing::new(vec![0; curve.size()]);
    padded[curve.size() - d.len()..].copy_from_slice(d);
    let point = curve!(curve, C => {
        let secret = elliptic_curve::SecretKey::<C>::from_slice(&padded).map_err(|_| invalid())?;
        secret.public_key().to_sec1_point(false).as_bytes().to_vec()
    });
    Ok(Private {
        curve,
        d: padded,
        point,
    })
}

fn generate_private(curve: Curve) -> Result<Private> {
    loop {
        let mut d = Zeroizing::new(vec![0; curve.size()]);
        getrandom::fill(&mut d).map_err(|_| Error::operation("Key generation failed"))?;
        if curve == Curve::P521 {
            d[0] &= 1;
        }
        if let Ok(k) = private(curve, &d) {
            return Ok(k);
        }
    }
}

struct Rules {
    public: &'static [&'static str],
    private: &'static [&'static str],
    usage: &'static str,
    ecdsa: bool,
}

const ECDSA_RULES: Rules = Rules {
    public: &["verify"],
    private: &["sign"],
    usage: "sig",
    ecdsa: true,
};
const ECDH_RULES: Rules = Rules {
    public: &[],
    private: &["deriveKey", "deriveBits"],
    usage: "enc",
    ecdsa: false,
};

const CURVE: &[Member] = &[Member("namedCurve", Idl::String, true)];
const HASH: &[Member] = &[Member("hash", Idl::Hash, true)];

pub static ECDSA: Algorithm = Algorithm {
    params: &[
        ParamSet(Op::Generate, CURVE),
        ParamSet(Op::Import, CURVE),
        ParamSet(Op::Sign, HASH),
        ParamSet(Op::Verify, HASH),
    ],
    generate_pair: Some(|p, opts| generate(p, opts, &ECDSA_RULES)),
    import: Some(|p, f, data, opts| import(p, f, data, opts, &ECDSA_RULES)),
    export: Some(export),
    sign: Some(sign),
    verify: Some(verify),
    advisory: Some(advisory),
    ..Algorithm::new("ECDSA")
};

pub static ECDH: Algorithm = Algorithm {
    params: &[
        ParamSet(Op::Generate, CURVE),
        ParamSet(Op::Import, CURVE),
        ParamSet(Op::Derive, &[Member("public", Idl::Key, true)]),
    ],
    generate_pair: Some(|p, opts| generate(p, opts, &ECDH_RULES)),
    import: Some(|p, f, data, opts| import(p, f, data, opts, &ECDH_RULES)),
    export: Some(export),
    derive_bits: Some(derive),
    advisory: Some(advisory),
    ..Algorithm::new("ECDH")
};

/// Said once per process, the first time a P-256 key is created or used.
pub const P256_ADVISORY: &str =
    "P-256 is not recommended: its security is under review. Use P-384, \
     Ed25519 or ML-DSA for signatures and X25519 or ML-KEM for key agreement.";

fn advisory(params: &KeyParams) -> Option<&'static str> {
    (params.named_curve == Some(Curve::P256.name())).then_some(P256_ADVISORY)
}

fn params(curve: Curve) -> KeyParams {
    KeyParams {
        named_curve: Some(curve.name()),
        ..KeyParams::default()
    }
}

fn generate(p: &Params, opts: Options, rules: &Rules) -> Result<KeyPair> {
    let all: Vec<_> = rules.public.iter().chain(rules.private).copied().collect();
    opts.usages.only(&all)?;
    let curve = Curve::named(p.string("namedCurve"))?;
    let k = generate_private(curve)?;
    let public = Public {
        curve,
        point: k.point.clone(),
    };
    Ok(KeyPair {
        public: KeyHandle::new(
            p.algorithm,
            params(curve),
            KeyKind::Public,
            Options {
                extractable: true,
                usages: opts.usages.intersection(rules.public),
            },
            Box::new(public),
        )?,
        private: KeyHandle::new(
            p.algorithm,
            params(curve),
            KeyKind::Private,
            Options {
                extractable: opts.extractable,
                usages: opts.usages.intersection(rules.private),
            },
            Box::new(k),
        )?,
    })
}

fn import(p: &Params, f: Format, data: KeyData, opts: Options, rules: &Rules) -> Result<KeyHandle> {
    let curve = Curve::named(p.string("namedCurve"))?;
    let wrong_curve = || Error::data("The key is on another curve");
    let public = |point: Vec<u8>| {
        KeyHandle::new(
            p.algorithm,
            params(curve),
            KeyKind::Public,
            opts,
            Box::new(Public { curve, point }),
        )
    };
    let private_key = |k: Private| {
        KeyHandle::new(
            p.algorithm,
            params(curve),
            KeyKind::Private,
            opts,
            Box::new(k),
        )
    };
    match (f, data) {
        (Format::Spki, KeyData::Raw(data)) => {
            opts.usages.only(rules.public)?;
            let spki = asn1::spki(&data)?;
            if spki.oid != ID_EC_PUBLIC_KEY {
                return Err(Error::data("The key is not an EC key"));
            }
            let named = Curve::from_oid(asn1::oid_param(spki.params)?).ok_or_else(wrong_curve)?;
            let point = point(named, spki.key)?;
            if named != curve {
                return Err(wrong_curve());
            }
            public(point)
        }
        (Format::Pkcs8, KeyData::Raw(data)) => {
            opts.usages.only(rules.private)?;
            let info = asn1::pkcs8(&data)?;
            if info.oid != ID_EC_PUBLIC_KEY {
                return Err(Error::data("The key is not an EC key"));
            }
            let oid = asn1::oid_param(info.params)?;
            let named = Curve::from_oid(oid).ok_or_else(wrong_curve)?;
            let ec = <EcPrivateKey as der::Decode>::from_der(info.key)
                .map_err(|_| Error::data("Malformed EC private key"))?;
            if ec
                .parameters
                .is_some_and(|EcParameters::NamedCurve(o)| o != oid)
            {
                return Err(wrong_curve());
            }
            let k = private(named, ec.private_key)?;
            if ec
                .public_key
                .is_some_and(|q| point(named, q).ok().as_ref() != Some(&k.point))
            {
                return Err(Error::data("The public key does not match the private key"));
            }
            if named != curve {
                return Err(wrong_curve());
            }
            private_key(k)
        }
        (Format::Raw | Format::RawPublic, KeyData::Raw(data)) => {
            opts.usages.only(rules.public)?;
            public(point(curve, &data)?)
        }
        (Format::Jwk, KeyData::Jwk(j)) => {
            let has_d = j.d.is_some();
            opts.usages
                .only(if has_d { rules.private } else { rules.public })?;
            jwk::check(&j, "EC", rules.usage, opts)?;
            if j.crv.as_deref() != Some(curve.name()) {
                return Err(wrong_curve());
            }
            if rules.ecdsa && j.alg.as_deref().is_some_and(|a| a != curve.jws()) {
                return Err(Error::data("JWK alg does not match the curve"));
            }
            let mut sec1 = vec![4];
            sec1.extend_from_slice(&jwk::decode(j.x.as_deref(), "x", curve.size())?);
            sec1.extend_from_slice(&jwk::decode(j.y.as_deref(), "y", curve.size())?);
            let q = point(curve, &sec1)?;
            if !has_d {
                return public(q);
            }
            let k = private(
                curve,
                &jwk::decode(j.d.as_deref().map(String::as_str), "d", curve.size())?,
            )?;
            if k.point != q {
                return Err(Error::data("JWK x and y do not match d"));
            }
            private_key(k)
        }
        _ => Err(Error::unsupported("Unsupported key format")),
    }
}

type Parts<'a> = (Curve, &'a [u8], Option<&'a [u8]>);

fn parts(k: &KeyHandle) -> Result<Parts<'_>> {
    if let Ok(q) = k.material::<Public>() {
        return Ok((q.curve, &q.point, None));
    }
    let d = k.material::<Private>()?;
    Ok((d.curve, &d.point, Some(&d.d)))
}

fn export(k: &KeyHandle, f: Format) -> Result<KeyData> {
    let (curve, q, d) = parts(k)?;
    let oid = curve.oid();
    match (f, d) {
        (Format::Spki, None) => {
            asn1::write_spki(ID_EC_PUBLIC_KEY, Some(AnyRef::from(&oid)), q).map(KeyData::Raw)
        }
        (Format::Raw | Format::RawPublic, None) => Ok(KeyData::Raw(Bytes::new(q.to_vec()))),
        (Format::Pkcs8, Some(d)) => {
            let inner = asn1::encode(&EcPrivateKey {
                private_key: d,
                parameters: None,
                public_key: Some(q),
            })?;
            asn1::write_pkcs8(ID_EC_PUBLIC_KEY, Some(AnyRef::from(&oid)), &inner).map(KeyData::Raw)
        }
        (Format::Jwk, d) => {
            let mut j = jwk::export(k, "EC");
            let n = curve.size();
            j.crv = Some(curve.name().into());
            j.x = Some(jwk::encode(&q[1..1 + n]));
            j.y = Some(jwk::encode(&q[1 + n..]));
            j.d = d.map(jwk::secret);
            Ok(KeyData::Jwk(j))
        }
        (Format::Spki | Format::Raw | Format::RawPublic | Format::Pkcs8, _) => {
            Err(Error::access("The key type does not export in this format"))
        }
        _ => Err(Error::unsupported("Unsupported key format")),
    }
}

fn hash(p: &Params) -> Result<&'static str> {
    match p.get("hash") {
        Some(Value::Hash(h @ ("SHA-1" | "SHA-256" | "SHA-384" | "SHA-512"))) => Ok(h),
        _ => Err(Error::unsupported("Unsupported hash")),
    }
}

macro_rules! hashed {
    ($hash:expr, $f:ident, $curve:ty, $($arg:expr),*) => {
        match $hash {
            "SHA-1" => $f::<$curve, sha1::Sha1>($($arg),*),
            "SHA-256" => $f::<$curve, sha2::Sha256>($($arg),*),
            "SHA-384" => $f::<$curve, sha2::Sha384>($($arg),*),
            _ => $f::<$curve, sha2::Sha512>($($arg),*),
        }
    };
}

fn sign_with<C, D>(d: &[u8], data: &[u8], ad: &[u8]) -> Result<Bytes>
where
    C: EcdsaCurve + CurveArithmetic,
    D: Digest + BlockSizeUser,
    SignatureSize<C>: ArraySize,
{
    let secret = elliptic_curve::SecretKey::<C>::from_slice(d)
        .map_err(|_| Error::operation("Invalid private key"))?;
    let scalar = Zeroizing::new(NonZeroScalar::<C>::from(&secret));
    let (sig, _) = sign_prehashed_rfc6979::<C, D>(&scalar, &D::digest(data), ad);
    Ok(Bytes::new(sig.to_bytes().to_vec()))
}

fn verify_with<C, D>(q: &[u8], data: &[u8], sig: &[u8]) -> bool
where
    C: EcdsaCurve + CurveArithmetic,
    D: Digest,
    FieldBytesSize<C>: ModulusSize,
    C::AffinePoint: FromSec1Point<C> + ToSec1Point<C>,
    SignatureSize<C>: ArraySize,
{
    let (Ok(q), Ok(sig)) = (
        PublicKey::<C>::from_sec1_bytes(q),
        Signature::<C>::from_slice(sig),
    ) else {
        return false;
    };
    verify_prehashed::<C>(&q.to_projective(), &D::digest(data), &sig).is_ok()
}

// RFC 6979 section 3.6: fresh additional data keeps the nonce secret even if the
// deterministic derivation is faulted or observed through a side channel.
fn sign(p: &Params, k: &KeyHandle, data: &[u8]) -> Result<Bytes> {
    let mut ad = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *ad).map_err(|_| Error::operation("No randomness for the signature"))?;
    sign_hedged(p, k, data, &*ad)
}

fn sign_hedged(p: &Params, k: &KeyHandle, data: &[u8], ad: &[u8]) -> Result<Bytes> {
    let key = k.material::<Private>()?;
    let h = hash(p)?;
    curve!(key.curve, C => hashed!(h, sign_with, C, &key.d, data, ad))
}

fn verify(p: &Params, k: &KeyHandle, sig: &[u8], data: &[u8]) -> Result<bool> {
    let key = k.material::<Public>()?;
    let h = hash(p)?;
    Ok(curve!(key.curve, C => hashed!(h, verify_with, C, &key.point, data, sig)))
}

fn derive(p: &Params, k: &KeyHandle, length: Option<u32>) -> Result<Bytes> {
    let peer = p
        .key("public")
        .ok_or_else(|| Error::access("Missing peer key"))?;
    let theirs = peer.material::<Public>()?;
    let ours = k.material::<Private>()?;
    if ours.curve != theirs.curve {
        return Err(Error::access("The keys are on different curves"));
    }
    if length.is_some_and(|n| n as usize > theirs.curve.size() * 8) {
        return Err(Error::operation("The length exceeds the shared secret"));
    }
    let shared = curve!(ours.curve, C => {
        let secret = elliptic_curve::SecretKey::<C>::from_slice(&ours.d).map_err(|_| Error::operation("Invalid private key"))?;
        let public = PublicKey::<C>::from_sec1_bytes(&theirs.point).map_err(|_| Error::operation("Invalid public key"))?;
        Bytes::new(secret.diffie_hellman(&public).raw_secret_bytes().to_vec())
    });
    Ok(crate::truncate(&shared, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    fn hash(name: &str) -> Params {
        let h = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]
            .into_iter()
            .find(|n| *n == name)
            .unwrap();
        Params {
            algorithm: &ECDSA,
            fields: vec![("hash", Value::Hash(h))],
        }
    }

    fn signer(curve: Curve, d: &[u8]) -> KeyHandle {
        let opts = Options {
            extractable: false,
            usages: Usages::from_names(["sign"]).unwrap(),
        };
        let k = private(curve, d).unwrap();
        KeyHandle::new(&ECDSA, params(curve), KeyKind::Private, opts, Box::new(k)).unwrap()
    }

    #[test]
    fn without_additional_data_signatures_match_rfc6979() {
        let mut checked = 0;
        for l in include_str!("../testdata/ecdsa.txt").lines() {
            let v: Vec<&str> = l.split('|').collect();
            if v[0] != "rfc6979" {
                continue;
            }
            let curve = Curve::named(Some(v[1])).unwrap();
            let sig = sign_hedged(&hash(v[2]), &signer(curve, &hex(v[3])), &hex(v[6]), &[]);
            assert_eq!(*sig.unwrap(), hex(v[7]), "{} {}", v[1], v[2]);
            checked += 1;
        }
        assert_eq!(checked, 24);
    }

    #[test]
    fn signatures_of_one_message_differ_and_both_verify() {
        for curve in [Curve::P256, Curve::P384, Curve::P521] {
            let k = generate_private(curve).unwrap();
            let q = k.point.clone();
            let key = signer(curve, &k.d);
            let p = hash("SHA-256");
            let (a, b) = (sign(&p, &key, b"m").unwrap(), sign(&p, &key, b"m").unwrap());
            assert_ne!(a, b);
            for sig in [a, b] {
                let ok = curve!(curve, C => verify_with::<C, sha2::Sha256>(&q, b"m", &sig));
                assert!(ok);
            }
        }
    }
}
