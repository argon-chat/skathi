use crate::{asn1, jwk};
use der::{
    asn1::{AnyRef, ObjectIdentifier, OctetStringRef},
    Decode, Tag, TagNumber, Tagged,
};
use redjs::webapi::crypto::*;
use std::marker::PhantomData;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub trait Scheme: 'static {
    const NAME: &'static str;
    const OID: ObjectIdentifier;
    const SEED: usize;
    const PUBLIC: usize;
    const EXPANDED: usize;
    const USE: &'static str;
    const PUBLIC_USAGES: &'static [&'static str];
    const PRIVATE_USAGES: &'static [&'static str];
    type Key: Send + Sync + 'static;
    fn from_seed(seed: &[u8]) -> Self::Key;
    fn public(key: &Self::Key) -> Vec<u8>;
    fn expanded(key: &Self::Key) -> Zeroizing<Vec<u8>>;
}

pub struct Public<S>(pub Vec<u8>, PhantomData<fn() -> S>);
pub struct Private<S: Scheme> {
    seed: Zeroizing<Vec<u8>>,
    pub key: S::Key,
    public: Vec<u8>,
}
impl<S: Scheme> KeyMaterial for Public<S> {}
impl<S: Scheme> KeyMaterial for Private<S> {}

impl<S: Scheme> Private<S> {
    fn new(seed: &[u8]) -> Result<Self> {
        if seed.len() != S::SEED {
            return Err(Error::data(format!(
                "An {} seed must be {} bytes",
                S::NAME,
                S::SEED
            )));
        }
        let key = S::from_seed(seed);
        Ok(Self {
            seed: Zeroizing::new(seed.to_vec()),
            public: S::public(&key),
            key,
        })
    }
}

fn public_key<S: Scheme>(bytes: &[u8]) -> Result<Box<dyn KeyMaterial>> {
    if bytes.len() != S::PUBLIC {
        return Err(Error::data(format!(
            "An {} public key must be {} bytes",
            S::NAME,
            S::PUBLIC
        )));
    }
    Ok(Box::new(Public::<S>(bytes.to_vec(), PhantomData)))
}

fn public_of<S: Scheme>(k: &KeyHandle) -> Result<&[u8]> {
    if let Ok(p) = k.material::<Public<S>>() {
        return Ok(&p.0);
    }
    Ok(&k.material::<Private<S>>()?.public)
}

fn key(
    p: &Params,
    kind: KeyKind,
    opts: Options,
    material: Box<dyn KeyMaterial>,
) -> Result<KeyHandle> {
    KeyHandle::new(p.algorithm, KeyParams::default(), kind, opts, material)
}

pub fn generate<S: Scheme>(p: &Params, opts: Options) -> Result<KeyPair> {
    let all: Vec<_> = S::PUBLIC_USAGES
        .iter()
        .chain(S::PRIVATE_USAGES)
        .copied()
        .collect();
    opts.usages.only(&all)?;
    let mut seed = Zeroizing::new(vec![0; S::SEED]);
    getrandom::fill(&mut seed).map_err(|_| Error::operation("Key generation failed"))?;
    let private = Private::<S>::new(&seed)?;
    let public = Box::new(Public::<S>(private.public.clone(), PhantomData));
    Ok(KeyPair {
        public: key(
            p,
            KeyKind::Public,
            Options {
                extractable: true,
                usages: opts.usages.intersection(S::PUBLIC_USAGES),
            },
            public,
        )?,
        private: key(
            p,
            KeyKind::Private,
            Options {
                extractable: opts.extractable,
                usages: opts.usages.intersection(S::PRIVATE_USAGES),
            },
            Box::new(private),
        )?,
    })
}

fn seed_of_pkcs8<S: Scheme>(data: &[u8]) -> Result<Private<S>> {
    let malformed = || Error::data("Malformed key data");
    let choice = AnyRef::from_der(data).map_err(|_| malformed())?;
    match choice.tag() {
        Tag::ContextSpecific {
            constructed: false,
            number: TagNumber(0),
        } => Private::new(choice.value()),
        Tag::OctetString => Err(Error::unsupported(
            "Private keys in the expanded format are not supported",
        )),
        Tag::Sequence => {
            let (seed, expanded) = choice
                .sequence(|r| {
                    let seed = <&OctetStringRef>::decode(r)?;
                    let expanded = <&OctetStringRef>::decode(r)?;
                    Ok::<_, der::Error>((seed.as_bytes(), expanded.as_bytes()))
                })
                .map_err(|_| malformed())?;
            let key = Private::<S>::new(seed)?;
            let ours = S::expanded(&key.key);
            if expanded.len() != S::EXPANDED || !bool::from(ours.ct_eq(expanded)) {
                return Err(Error::data("The seed does not match the expanded key"));
            }
            Ok(key)
        }
        _ => Err(malformed()),
    }
}

pub fn import<S: Scheme>(p: &Params, f: Format, data: KeyData, opts: Options) -> Result<KeyHandle> {
    let wrong = || Error::data(format!("The key is not an {} key", S::NAME));
    match (f, data) {
        (Format::Spki, KeyData::Raw(data)) => {
            opts.usages.only(S::PUBLIC_USAGES)?;
            let spki = asn1::spki(&data)?;
            if spki.oid != S::OID || spki.params.is_some() {
                return Err(wrong());
            }
            key(p, KeyKind::Public, opts, public_key::<S>(spki.key)?)
        }
        (Format::Pkcs8, KeyData::Raw(data)) => {
            opts.usages.only(S::PRIVATE_USAGES)?;
            let info = asn1::pkcs8(&data)?;
            if info.oid != S::OID || info.params.is_some() {
                return Err(wrong());
            }
            let private = seed_of_pkcs8::<S>(info.key)?;
            if info.public.is_some_and(|q| q != private.public) {
                return Err(Error::data("The public key does not match the private key"));
            }
            key(p, KeyKind::Private, opts, Box::new(private))
        }
        (Format::RawPublic, KeyData::Raw(data)) => {
            opts.usages.only(S::PUBLIC_USAGES)?;
            key(p, KeyKind::Public, opts, public_key::<S>(&data)?)
        }
        (Format::RawSeed, KeyData::Raw(data)) => {
            opts.usages.only(S::PRIVATE_USAGES)?;
            key(
                p,
                KeyKind::Private,
                opts,
                Box::new(Private::<S>::new(&data)?),
            )
        }
        (Format::Jwk, KeyData::Jwk(j)) => {
            let private = j.r#priv.is_some();
            opts.usages.only(if private {
                S::PRIVATE_USAGES
            } else {
                S::PUBLIC_USAGES
            })?;
            if j.kty.as_deref() != Some("AKP") {
                return Err(Error::data("JWK kty must be AKP"));
            }
            if j.alg.as_deref() != Some(S::NAME) {
                return Err(Error::data(format!("JWK alg must be {}", S::NAME)));
            }
            jwk::check(&j, "AKP", S::USE, opts)?;
            let public = jwk::decode(j.r#pub.as_deref(), "pub", S::PUBLIC)?;
            if !private {
                return key(p, KeyKind::Public, opts, public_key::<S>(&public)?);
            }
            let seed = jwk::decode(j.r#priv.as_deref().map(String::as_str), "priv", S::SEED)?;
            let private = Private::<S>::new(&seed)?;
            if private.public != *public {
                return Err(Error::data("JWK pub does not match priv"));
            }
            key(p, KeyKind::Private, opts, Box::new(private))
        }
        _ => Err(Error::unsupported("Unsupported key format")),
    }
}

pub fn export<S: Scheme>(k: &KeyHandle, f: Format) -> Result<KeyData> {
    let only = |kind: KeyKind| {
        if k.kind == kind {
            Ok(())
        } else {
            Err(Error::access(format!(
                "Only a {} key exports in this format",
                kind.name()
            )))
        }
    };
    match f {
        Format::Spki => {
            only(KeyKind::Public)?;
            asn1::write_spki(S::OID, None, public_of::<S>(k)?).map(KeyData::Raw)
        }
        Format::Pkcs8 => {
            only(KeyKind::Private)?;
            let seed = &k.material::<Private<S>>()?.seed;
            let mut inner = Bytes::new(Vec::with_capacity(seed.len() + 2));
            inner.extend_from_slice(&[0x80, seed.len() as u8]);
            inner.extend_from_slice(seed);
            asn1::write_pkcs8(S::OID, None, &inner).map(KeyData::Raw)
        }
        Format::RawPublic => {
            only(KeyKind::Public)?;
            Ok(KeyData::Raw(Bytes::new(public_of::<S>(k)?.to_vec())))
        }
        Format::RawSeed => {
            only(KeyKind::Private)?;
            Ok(KeyData::Raw(Bytes::new(
                k.material::<Private<S>>()?.seed.to_vec(),
            )))
        }
        Format::Jwk => {
            let mut j = jwk::export(k, "AKP");
            j.alg = Some(S::NAME.into());
            j.r#pub = Some(jwk::encode(public_of::<S>(k)?));
            if k.kind == KeyKind::Private {
                j.r#priv = Some(jwk::secret(&k.material::<Private<S>>()?.seed));
            }
            Ok(KeyData::Jwk(j))
        }
        _ => Err(Error::unsupported("Unsupported key format")),
    }
}
