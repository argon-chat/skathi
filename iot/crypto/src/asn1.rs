use der::{
    asn1::{AnyRef, BitStringRef, ObjectIdentifier, OctetStringRef},
    Decode, Encode,
};
use pkcs8::PrivateKeyInfoRef;
use redjs::webapi::crypto::{Bytes, Error, Result};
use spki::{AlgorithmIdentifierRef, SubjectPublicKeyInfoRef};

pub struct Spki<'a> {
    pub oid: ObjectIdentifier,
    pub params: Option<AnyRef<'a>>,
    pub key: &'a [u8],
}

pub struct Pkcs8<'a> {
    pub oid: ObjectIdentifier,
    pub params: Option<AnyRef<'a>>,
    pub key: &'a [u8],
    pub public: Option<&'a [u8]>,
}

fn malformed() -> Error {
    Error::data("Malformed key data")
}

pub fn spki(data: &[u8]) -> Result<Spki<'_>> {
    let info = SubjectPublicKeyInfoRef::from_der(data).map_err(|_| malformed())?;
    Ok(Spki {
        oid: info.algorithm.oid,
        params: info.algorithm.parameters,
        key: info.subject_public_key.as_bytes().ok_or_else(malformed)?,
    })
}

pub fn pkcs8(data: &[u8]) -> Result<Pkcs8<'_>> {
    let info = PrivateKeyInfoRef::from_der(data).map_err(|_| malformed())?;
    let public = match info.public_key {
        Some(bits) => Some(bits.as_bytes().ok_or_else(malformed)?),
        None => None,
    };
    Ok(Pkcs8 {
        oid: info.algorithm.oid,
        params: info.algorithm.parameters,
        key: info.private_key.as_bytes(),
        public,
    })
}

pub fn octets(data: &[u8]) -> Result<&[u8]> {
    <&OctetStringRef>::from_der(data)
        .map(|o| o.as_bytes())
        .map_err(|_| malformed())
}

pub fn oid_param(params: Option<AnyRef<'_>>) -> Result<ObjectIdentifier> {
    params
        .ok_or_else(malformed)?
        .decode_as::<ObjectIdentifier>()
        .map_err(|_| malformed())
}

fn failed() -> Error {
    Error::operation("Cannot encode the key")
}

pub fn encode(value: &impl Encode) -> Result<Bytes> {
    let len = usize::try_from(value.encoded_len().map_err(|_| failed())?).map_err(|_| failed())?;
    let mut out = Bytes::new(vec![0; len]);
    value.encode_to_slice(&mut out).map_err(|_| failed())?;
    Ok(out)
}

pub fn write_spki(oid: ObjectIdentifier, params: Option<AnyRef<'_>>, key: &[u8]) -> Result<Bytes> {
    encode(&SubjectPublicKeyInfoRef {
        algorithm: AlgorithmIdentifierRef {
            oid,
            parameters: params,
        },
        subject_public_key: BitStringRef::from_bytes(key).map_err(|_| failed())?,
    })
}

pub fn write_pkcs8(oid: ObjectIdentifier, params: Option<AnyRef<'_>>, key: &[u8]) -> Result<Bytes> {
    let algorithm = AlgorithmIdentifierRef {
        oid,
        parameters: params,
    };
    encode(&PrivateKeyInfoRef::new(
        algorithm,
        OctetStringRef::new(key).map_err(|_| failed())?,
    ))
}

pub fn write_octets(key: &[u8]) -> Result<Bytes> {
    encode(&OctetStringRef::new(key).map_err(|_| failed())?)
}
