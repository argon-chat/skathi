use crate::akp::{self, Private, Public, Scheme};
use der::asn1::ObjectIdentifier;
use getrandom::SysRng;
use ml_dsa::{
    EncodedSignature, EncodedVerifyingKey, ExpandedSigningKey, KeyExport, Seed, Signature,
    VerifyingKey,
};
use redjs::webapi::crypto::*;
use zeroize::Zeroizing;

const CONTEXT: &[Member] = &[Member("context", Idl::Buffer, false)];

fn context(p: &Params) -> Result<&[u8]> {
    let context = p.buffer("context");
    if context.len() > 255 {
        return Err(Error::operation("The context must be at most 255 bytes"));
    }
    Ok(context)
}

macro_rules! ml_dsa {
    ($row:ident, $set:ident, $params:ty, $name:literal, $oid:literal, $public:literal, $expanded:literal) => {
        pub struct $set;

        impl Scheme for $set {
            const NAME: &'static str = $name;
            const OID: ObjectIdentifier = ObjectIdentifier::new_unwrap($oid);
            const SEED: usize = 32;
            const PUBLIC: usize = $public;
            const EXPANDED: usize = $expanded;
            const USE: &'static str = "sig";
            const PUBLIC_USAGES: &'static [&'static str] = &["verify"];
            const PRIVATE_USAGES: &'static [&'static str] = &["sign"];
            type Key = ExpandedSigningKey<$params>;
            fn from_seed(seed: &[u8]) -> Self::Key {
                ExpandedSigningKey::from_seed(&Zeroizing::new(Seed::try_from(seed).unwrap()))
            }
            fn public(key: &Self::Key) -> Vec<u8> {
                key.verifying_key().to_bytes().to_vec()
            }
            #[allow(deprecated)]
            fn expanded(key: &Self::Key) -> Zeroizing<Vec<u8>> {
                let bytes = Zeroizing::new(key.to_expanded());
                Zeroizing::new(bytes.to_vec())
            }
        }

        pub static $row: Algorithm = Algorithm {
            params: &[ParamSet(Op::Sign, CONTEXT), ParamSet(Op::Verify, CONTEXT)],
            generate_pair: Some(akp::generate::<$set>),
            import: Some(akp::import::<$set>),
            export: Some(akp::export::<$set>),
            sign: Some(|p, k, data| {
                let context = context(p)?;
                let signature = k
                    .material::<Private<$set>>()?
                    .key
                    .sign_randomized(data, context, &mut SysRng)
                    .map_err(|_| Error::operation("Signing failed"))?;
                Ok(Bytes::new(signature.encode().to_vec()))
            }),
            verify: Some(|p, k, signature, data| {
                let context = context(p)?;
                let public = &k.material::<Public<$set>>()?.0;
                let Ok(public) = EncodedVerifyingKey::<$params>::try_from(public.as_slice()) else {
                    return Ok(false);
                };
                let signature = EncodedSignature::<$params>::try_from(signature)
                    .ok()
                    .and_then(|s| Signature::<$params>::decode(&s));
                Ok(signature.is_some_and(|s| {
                    VerifyingKey::<$params>::decode(&public).verify_with_context(data, context, &s)
                }))
            }),
            ..Algorithm::new($name)
        };
    };
}

ml_dsa!(
    ML_DSA_44,
    MlDsa44,
    ml_dsa::MlDsa44,
    "ML-DSA-44",
    "2.16.840.1.101.3.4.3.17",
    1312,
    2560
);
ml_dsa!(
    ML_DSA_65,
    MlDsa65,
    ml_dsa::MlDsa65,
    "ML-DSA-65",
    "2.16.840.1.101.3.4.3.18",
    1952,
    4032
);
ml_dsa!(
    ML_DSA_87,
    MlDsa87,
    ml_dsa::MlDsa87,
    "ML-DSA-87",
    "2.16.840.1.101.3.4.3.19",
    2592,
    4896
);
