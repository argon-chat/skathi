use crate::akp::{self, Private, Public, Scheme};
use der::asn1::ObjectIdentifier;
use ml_kem::{Ciphertext, Decapsulate, DecapsulationKey, EncapsulationKey, Key, Seed, B32};
use redjs::webapi::crypto::*;
use zeroize::Zeroizing;

macro_rules! ml_kem {
    ($row:ident, $set:ident, $params:ty, $name:literal, $oid:literal, $public:literal, $expanded:literal) => {
        pub struct $set;

        impl Scheme for $set {
            const NAME: &'static str = $name;
            const OID: ObjectIdentifier = ObjectIdentifier::new_unwrap($oid);
            const SEED: usize = 64;
            const PUBLIC: usize = $public;
            const EXPANDED: usize = $expanded;
            const USE: &'static str = "enc";
            const PUBLIC_USAGES: &'static [&'static str] = &["encapsulateKey", "encapsulateBits"];
            const PRIVATE_USAGES: &'static [&'static str] = &["decapsulateKey", "decapsulateBits"];
            type Key = DecapsulationKey<$params>;
            fn from_seed(seed: &[u8]) -> Self::Key {
                DecapsulationKey::from_seed(Seed::try_from(seed).unwrap())
            }
            fn public(key: &Self::Key) -> Vec<u8> {
                use ml_kem::KeyExport;
                key.encapsulation_key().to_bytes().to_vec()
            }
            #[allow(deprecated)]
            fn expanded(key: &Self::Key) -> Zeroizing<Vec<u8>> {
                use ml_kem::ExpandedKeyEncoding;
                let bytes = Zeroizing::new(key.to_expanded_bytes());
                Zeroizing::new(bytes.to_vec())
            }
        }

        pub static $row: Algorithm = Algorithm {
            generate_pair: Some(akp::generate::<$set>),
            import: Some(akp::import::<$set>),
            export: Some(akp::export::<$set>),
            encapsulate: Some(|_, k| {
                let ek = Key::<EncapsulationKey<$params>>::try_from(
                    k.material::<Public<$set>>()?.0.as_slice(),
                )
                .ok()
                .and_then(|bytes| EncapsulationKey::<$params>::new(&bytes).ok())
                .ok_or_else(|| Error::operation("The encapsulation key check failed"))?;
                let mut m = Zeroizing::new(B32::default());
                getrandom::fill(&mut m).map_err(|_| Error::operation("Encapsulation failed"))?;
                let (ciphertext, shared) = ek.encapsulate_deterministic(&m);
                let shared = Zeroizing::new(shared);
                Ok(Encapsulated {
                    shared_key: Bytes::new(shared.to_vec()),
                    ciphertext: Bytes::new(ciphertext.to_vec()),
                })
            }),
            decapsulate: Some(|_, k, ciphertext| {
                let ciphertext = Ciphertext::<$params>::try_from(ciphertext)
                    .map_err(|_| Error::operation("The ciphertext has the wrong length"))?;
                let shared =
                    Zeroizing::new(k.material::<Private<$set>>()?.key.decapsulate(&ciphertext));
                Ok(Bytes::new(shared.to_vec()))
            }),
            ..Algorithm::new($name)
        };
    };
}

ml_kem!(
    ML_KEM_512,
    MlKem512,
    ml_kem::MlKem512,
    "ML-KEM-512",
    "2.16.840.1.101.3.4.4.1",
    800,
    1632
);
ml_kem!(
    ML_KEM_768,
    MlKem768,
    ml_kem::MlKem768,
    "ML-KEM-768",
    "2.16.840.1.101.3.4.4.2",
    1184,
    2400
);
ml_kem!(
    ML_KEM_1024,
    MlKem1024,
    ml_kem::MlKem1024,
    "ML-KEM-1024",
    "2.16.840.1.101.3.4.4.3",
    1568,
    3168
);
