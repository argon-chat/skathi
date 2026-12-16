use base64ct::{Base64UrlUnpadded, Encoding};
use redjs::webapi::crypto::*;

type Mutation = Box<dyn Fn(&mut Jwk)>;

fn hex(text: &str) -> Bytes {
    Bytes::new(
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect(),
    )
}

fn b64(bytes: &[u8]) -> String {
    Base64UrlUnpadded::encode_string(bytes)
}

fn lines(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('|').collect())
}

fn row(name: &str) -> &'static Algorithm {
    sk_iot_crypto::registry().lookup(name, Op::Import).unwrap()
}

fn params(algorithm: &'static Algorithm, fields: Vec<(&'static str, Value)>) -> Params {
    Params { algorithm, fields }
}

fn opts(usages: &[&str]) -> Options {
    Options {
        extractable: true,
        usages: Usages::from_names(usages.iter().copied()).unwrap(),
    }
}

fn import(p: &Params, f: Format, data: KeyData, usages: &[&str]) -> Result<KeyHandle> {
    p.algorithm.import.unwrap()(p, f, data, opts(usages))
}

fn raw(bytes: Bytes) -> KeyData {
    KeyData::Raw(bytes)
}

fn jwk(json: &str) -> KeyData {
    KeyData::Jwk(serde_json::from_str(json).unwrap())
}

fn export(k: &KeyHandle, f: Format) -> Bytes {
    match k.algorithm.export.unwrap()(k, f).unwrap() {
        KeyData::Raw(b) => b,
        KeyData::Jwk(_) => panic!("expected bytes"),
    }
}

fn export_jwk(k: &KeyHandle) -> Jwk {
    match k.algorithm.export.unwrap()(k, Format::Jwk).unwrap() {
        KeyData::Jwk(j) => j,
        KeyData::Raw(_) => panic!("expected a JWK"),
    }
}

fn curve(name: &str) -> Vec<(&'static str, Value)> {
    let name = ["P-256", "P-384", "P-521"]
        .into_iter()
        .find(|c| *c == name)
        .unwrap();
    vec![("namedCurve", Value::String(name.into()))]
}

fn derive(p: &Params, private: &KeyHandle, public: &KeyHandle, bits: Option<u32>) -> Result<Bytes> {
    let p = Params {
        algorithm: p.algorithm,
        fields: vec![("public", Value::Key(public.clone()))],
    };
    p.algorithm.derive_bits.unwrap()(&p, private, bits)
}

const ED25519_PKCS8: &str = "302e020100300506032b657004220420";
const X25519_PKCS8: &str = "302e020100300506032b656e04220420";

#[test]
fn ed25519_rfc8032_and_wycheproof() {
    let p = params(row("Ed25519"), vec![]);
    let (mut verified, mut rejected) = (0, 0);
    for v in lines(include_str!("../testdata/ed25519.txt")) {
        if v[0] == "rfc8032" {
            let private = import(
                &p,
                Format::Pkcs8,
                raw(hex(&format!("{ED25519_PKCS8}{}", v[2]))),
                &["sign"],
            )
            .unwrap();
            assert_eq!(export_jwk(&private).x.unwrap(), b64(&hex(v[3])), "{}", v[1]);
            let sig = p.algorithm.sign.unwrap()(&p, &private, &hex(v[4])).unwrap();
            assert_eq!(sig, hex(v[5]), "{}", v[1]);
            let public = import(&p, Format::Raw, raw(hex(v[3])), &["verify"]).unwrap();
            assert!(p.algorithm.verify.unwrap()(&p, &public, &sig, &hex(v[4])).unwrap());
            continue;
        }
        let public = import(&p, Format::Raw, raw(hex(v[4])), &["verify"]).unwrap();
        let ok = p.algorithm.verify.unwrap()(&p, &public, &hex(v[6]), &hex(v[5])).unwrap();
        match v[2] {
            "valid" => assert!(ok, "case {}", v[1]),
            "invalid" => assert!(!ok, "case {}", v[1]),
            _ if v[3].contains("SmallOrderPublicKey") => assert!(!ok, "case {}", v[1]),
            _ => {}
        }
        if ok {
            verified += 1
        } else {
            rejected += 1
        }
    }
    assert!(verified > 100 && rejected > 60);
}

#[test]
fn x25519_rfc7748_and_wycheproof() {
    let p = params(row("X25519"), vec![]);
    let private = |scalar: &[u8]| {
        let mut der = hex(X25519_PKCS8);
        der.extend_from_slice(scalar);
        import(&p, Format::Pkcs8, raw(der), &["deriveBits"]).unwrap()
    };
    let public = |u: &[u8]| import(&p, Format::Raw, raw(Bytes::new(u.to_vec())), &[]).unwrap();
    let mut zero = 0;
    for v in lines(include_str!("../testdata/x25519.txt")) {
        match v[0] {
            "rfc7748" => {
                let k = private(&hex(v[2]));
                let out = derive(&p, &k, &public(&hex(v[3])), None).unwrap();
                assert_eq!(out, hex(v[4]), "{}", v[1]);
                if v[3].starts_with("09") {
                    assert_eq!(export_jwk(&k).x.unwrap(), b64(&hex(v[4])));
                }
            }
            "iterate" => {
                let (mut k, mut u) = (
                    hex(&format!("09{}", "00".repeat(31))),
                    hex(&format!("09{}", "00".repeat(31))),
                );
                for _ in 0..v[1].parse::<u32>().unwrap() {
                    let next = derive(&p, &private(&k), &public(&u), None).unwrap();
                    u = std::mem::replace(&mut k, next);
                }
                assert_eq!(k, hex(v[2]));
            }
            _ => {
                let keys = import(&p, Format::Jwk, jwk(v[4]), &["deriveBits"])
                    .and_then(|ours| Ok((ours, import(&p, Format::Jwk, jwk(v[5]), &[])?)));
                let shared = hex(v[6]);
                match (v[2], keys) {
                    ("invalid", Err(e)) => assert_eq!(e.0, "DataError", "case {}", v[1]),
                    ("invalid", Ok(_)) => panic!("case {} imported", v[1]),
                    (_, Ok((ours, theirs))) => {
                        let out = derive(&p, &ours, &theirs, None);
                        if shared.iter().all(|b| *b == 0) {
                            assert_eq!(out.unwrap_err().0, "OperationError", "case {}", v[1]);
                            zero += 1;
                        } else {
                            assert_eq!(out.unwrap(), shared, "case {}", v[1]);
                            let bits = derive(&p, &ours, &theirs, Some(13)).unwrap();
                            assert_eq!(bits.len(), 2);
                            assert_eq!(bits[0], shared[0]);
                            assert_eq!(bits[1], shared[1] & 0xf8);
                        }
                    }
                    (_, Err(e)) => panic!("case {}: {e:?}", v[1]),
                }
            }
        }
    }
    assert!(zero > 10);
}

fn ec_private_jwk(curve: &str, d: &[u8], x: &[u8], y: &[u8]) -> KeyData {
    KeyData::Jwk(Jwk {
        kty: Some("EC".into()),
        crv: Some(curve.into()),
        d: Some(zeroize::Zeroizing::new(b64(d))),
        x: Some(b64(x)),
        y: Some(b64(y)),
        ..Jwk::default()
    })
}

#[test]
fn ecdsa_rfc6979_and_wycheproof() {
    let ecdsa = row("ECDSA");
    let hash = |h: &str| {
        let name = ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]
            .into_iter()
            .find(|n| *n == h)
            .unwrap();
        ("hash", Value::Hash(name))
    };
    let mut key = None;
    let mut checked = 0;
    for v in lines(include_str!("../testdata/ecdsa.txt")) {
        match v[0] {
            "rfc6979" => {
                let p = params(ecdsa, curve(v[1]));
                let private = import(
                    &p,
                    Format::Jwk,
                    ec_private_jwk(v[1], &hex(v[3]), &hex(v[4]), &hex(v[5])),
                    &["sign"],
                )
                .unwrap();
                let s = params(ecdsa, vec![hash(v[2])]);
                let sig = ecdsa.sign.unwrap()(&s, &private, &hex(v[6])).unwrap();
                let public = import(
                    &p,
                    Format::Raw,
                    raw(hex(&format!("04{}{}", v[4], v[5]))),
                    &["verify"],
                )
                .unwrap();
                for sig in [sig, hex(v[7])] {
                    assert!(ecdsa.verify.unwrap()(&s, &public, &sig, &hex(v[6])).unwrap());
                }
            }
            "key" => {
                let p = params(ecdsa, curve(v[1]));
                key = Some((
                    import(&p, Format::Raw, raw(hex(v[3])), &["verify"]).unwrap(),
                    params(ecdsa, vec![hash(v[2])]),
                ));
            }
            _ => {
                let (public, s) = key.as_ref().unwrap();
                let ok = ecdsa.verify.unwrap()(s, public, &hex(v[4]), &hex(v[3])).unwrap();
                assert_eq!(ok, v[1] == "valid", "case {} {}", v[0], v[2]);
                checked += 1;
            }
        }
    }
    assert!(checked > 1000);
}

fn ec_pkcs8(curve: &str, d: &[u8]) -> Bytes {
    use der::{
        asn1::{AnyRef, ObjectIdentifier, OctetStringRef},
        Encode,
    };
    let (oid, size) = match curve {
        "P-256" => ("1.2.840.10045.3.1.7", 32),
        "P-384" => ("1.3.132.0.34", 48),
        _ => ("1.3.132.0.35", 66),
    };
    let d = &d[d.len().saturating_sub(size)..];
    let mut padded = vec![0; size - d.len()];
    padded.extend_from_slice(d);
    let inner = sec1::EcPrivateKey {
        private_key: &padded,
        parameters: None,
        public_key: None,
    }
    .to_der()
    .unwrap();
    let oid = ObjectIdentifier::new_unwrap(oid);
    let info = pkcs8::PrivateKeyInfoRef::new(
        spki::AlgorithmIdentifierRef {
            oid: ObjectIdentifier::new_unwrap("1.2.840.10045.2.1"),
            parameters: Some(AnyRef::from(&oid)),
        },
        OctetStringRef::new(&inner).unwrap(),
    );
    Bytes::new(info.to_der().unwrap())
}

#[test]
fn ecdh_wycheproof_points_and_jwk() {
    let ecdh = row("ECDH");
    let (mut agreed, mut refused) = (0, 0);
    for v in lines(include_str!("../testdata/ecdh.txt")) {
        let p = params(ecdh, curve(v[1]));
        let keys = if v[0] == "point" {
            import(
                &p,
                Format::Pkcs8,
                raw(ec_pkcs8(v[1], &hex(v[6]))),
                &["deriveBits"],
            )
            .and_then(|ours| Ok((ours, import(&p, Format::Raw, raw(hex(v[5])), &[])?)))
        } else {
            import(&p, Format::Jwk, jwk(v[6]), &["deriveBits"])
                .and_then(|ours| Ok((ours, import(&p, Format::Jwk, jwk(v[5]), &[])?)))
        };
        let out = keys.and_then(|(ours, theirs)| derive(&p, &ours, &theirs, None));
        match (v[3], out) {
            ("invalid", Ok(_)) => panic!("case {} {} {} agreed", v[0], v[1], v[2]),
            ("invalid", Err(_)) => refused += 1,
            (_, Ok(shared)) => {
                assert_eq!(shared, hex(v[7]), "case {} {} {}", v[0], v[1], v[2]);
                agreed += 1;
            }
            ("acceptable", Err(_)) => refused += 1,
            (_, Err(e)) => panic!("case {} {} {}: {e:?}", v[0], v[1], v[2]),
        }
    }
    assert!(agreed > 900 && refused > 50);
}

struct Fixture(Vec<(String, String, Bytes)>);
impl Fixture {
    fn load() -> Self {
        Self(
            lines(include_str!("../testdata/openssl.txt"))
                .map(|v| (v[0].to_owned(), v[1].to_owned(), hex(v[2])))
                .collect(),
        )
    }
    fn get(&self, name: &str, item: &str) -> Bytes {
        self.0
            .iter()
            .find(|f| f.0 == name && f.1.starts_with(item))
            .unwrap()
            .2
            .clone()
    }
}

fn message() -> Bytes {
    let header = include_str!("../testdata/openssl.txt")
        .lines()
        .nth(1)
        .unwrap();
    hex(header.rsplit("= ").next().unwrap())
}

#[test]
fn openssl_okp_keys_round_trip_and_agree() {
    let f = Fixture::load();
    let ed = params(row("Ed25519"), vec![]);
    let private = import(
        &ed,
        Format::Pkcs8,
        raw(f.get("ed25519-a", "pkcs8")),
        &["sign"],
    )
    .unwrap();
    assert_eq!(export(&private, Format::Pkcs8), f.get("ed25519-a", "pkcs8"));
    let public = import(
        &ed,
        Format::Spki,
        raw(f.get("ed25519-a", "spki")),
        &["verify"],
    )
    .unwrap();
    assert_eq!(export(&public, Format::Spki), f.get("ed25519-a", "spki"));
    let sig = ed.algorithm.sign.unwrap()(&ed, &private, &message()).unwrap();
    assert_eq!(sig, f.get("ed25519-a", "signature"));
    assert!(ed.algorithm.verify.unwrap()(&ed, &public, &sig, &message()).unwrap());
    let other = import(
        &ed,
        Format::Spki,
        raw(f.get("ed25519-b", "spki")),
        &["verify"],
    )
    .unwrap();
    assert!(!ed.algorithm.verify.unwrap()(&ed, &other, &sig, &message()).unwrap());

    let x = params(row("X25519"), vec![]);
    let a = import(
        &x,
        Format::Pkcs8,
        raw(f.get("x25519-a", "pkcs8")),
        &["deriveBits"],
    )
    .unwrap();
    assert_eq!(export(&a, Format::Pkcs8), f.get("x25519-a", "pkcs8"));
    let b = import(&x, Format::Spki, raw(f.get("x25519-b", "spki")), &[]).unwrap();
    assert_eq!(
        derive(&x, &a, &b, None).unwrap(),
        f.get("x25519-a", "shared")
    );
    let a_public = import(&x, Format::Spki, raw(f.get("x25519-a", "spki")), &[]).unwrap();
    assert_eq!(export_jwk(&a).x, export_jwk(&a_public).x);
}

fn p1363(der: &[u8], size: usize) -> Bytes {
    use der::{asn1::UintRef, Decode, Sequence};
    #[derive(Sequence)]
    struct Sig<'a> {
        r: UintRef<'a>,
        s: UintRef<'a>,
    }
    let sig = Sig::from_der(der).unwrap();
    let mut out = Bytes::new(vec![0; 2 * size]);
    for (i, n) in [sig.r.as_bytes(), sig.s.as_bytes()].into_iter().enumerate() {
        out[(i + 1) * size - n.len()..(i + 1) * size].copy_from_slice(n);
    }
    out
}

#[test]
fn openssl_ec_keys_round_trip_sign_and_agree() {
    let f = Fixture::load();
    for (c, size, h) in [
        ("P-256", 32, "SHA-256"),
        ("P-384", 48, "SHA-384"),
        ("P-521", 66, "SHA-512"),
    ] {
        let ecdsa = params(row("ECDSA"), curve(c));
        let name = format!("{c}-a");
        let private = import(&ecdsa, Format::Pkcs8, raw(f.get(&name, "pkcs8")), &["sign"]).unwrap();
        let public = import(&ecdsa, Format::Spki, raw(f.get(&name, "spki")), &["verify"]).unwrap();
        assert_eq!(export(&public, Format::Spki), f.get(&name, "spki"));
        let compressed = import(
            &ecdsa,
            Format::Spki,
            raw(f.get(&name, "spki-compressed")),
            &["verify"],
        )
        .unwrap();
        assert_eq!(
            export(&compressed, Format::Raw),
            export(&public, Format::Raw)
        );
        let again = import(
            &ecdsa,
            Format::Pkcs8,
            raw(export(&private, Format::Pkcs8)),
            &["sign"],
        )
        .unwrap();
        assert_eq!(export_jwk(&again).d, export_jwk(&private).d);
        assert_eq!(
            (export_jwk(&private).x, export_jwk(&private).y),
            (export_jwk(&public).x, export_jwk(&public).y)
        );
        let s = params(ecdsa.algorithm, vec![("hash", Value::Hash(h))]);
        let theirs = p1363(&f.get(&name, "signature-der"), size);
        assert!(ecdsa.algorithm.verify.unwrap()(&s, &public, &theirs, &message()).unwrap());
        let ours = ecdsa.algorithm.sign.unwrap()(&s, &private, &message()).unwrap();
        assert!(ecdsa.algorithm.verify.unwrap()(&s, &compressed, &ours, &message()).unwrap());

        let ecdh = params(row("ECDH"), curve(c));
        let a = import(
            &ecdh,
            Format::Pkcs8,
            raw(f.get(&name, "pkcs8")),
            &["deriveBits"],
        )
        .unwrap();
        let b = import(
            &ecdh,
            Format::Spki,
            raw(f.get(&format!("{c}-b"), "spki")),
            &[],
        )
        .unwrap();
        assert_eq!(derive(&ecdh, &a, &b, None).unwrap(), f.get(&name, "shared"));
        assert_eq!(
            derive(&ecdh, &a, &b, Some(size as u32 * 8 + 8))
                .unwrap_err()
                .0,
            "OperationError"
        );
    }
}

#[test]
fn malformed_and_mismatched_key_data_is_refused() {
    let f = Fixture::load();
    let ed = params(row("Ed25519"), vec![]);
    let x = params(row("X25519"), vec![]);
    let p256 = params(row("ECDSA"), curve("P-256"));
    let p384 = params(row("ECDSA"), curve("P-384"));
    let spki = f.get("ed25519-a", "spki");
    let pkcs8 = f.get("ed25519-a", "pkcs8");
    let ec_spki = f.get("P-256-a", "spki");
    let ec_pkcs8 = f.get("P-256-a", "pkcs8");
    let with = |mut b: Bytes, i: usize, v: u8| {
        b[i] = v;
        b
    };
    let mut trailing = spki.clone();
    trailing.push(0);
    let data_errors: Vec<(&Params, Format, Bytes, &[&str])> = vec![
        (
            &ed,
            Format::Spki,
            Bytes::new(spki[..spki.len() - 1].to_vec()),
            &["verify"],
        ),
        (&ed, Format::Spki, trailing, &["verify"]),
        (&ed, Format::Spki, with(spki.clone(), 0, 0x31), &["verify"]),
        (&x, Format::Spki, spki.clone(), &[]),
        (&ed, Format::Spki, f.get("x25519-a", "spki"), &["verify"]),
        (&ed, Format::Pkcs8, f.get("x25519-a", "pkcs8"), &["sign"]),
        (&ed, Format::Pkcs8, with(pkcs8.clone(), 14, 0x05), &["sign"]),
        (&ed, Format::Raw, Bytes::new(vec![1; 31]), &["verify"]),
        (&ed, Format::Spki, ec_spki.clone(), &["verify"]),
        (&p384, Format::Spki, ec_spki.clone(), &["verify"]),
        (&p384, Format::Pkcs8, ec_pkcs8.clone(), &["sign"]),
        (&p256, Format::Spki, spki.clone(), &["verify"]),
        (&p256, Format::Raw, Bytes::new(vec![0]), &["verify"]),
        (
            &p256,
            Format::Raw,
            with(export_point(&p256, &ec_spki), 64, 0),
            &["verify"],
        ),
        (
            &p256,
            Format::Raw,
            Bytes::new(export_point(&p256, &ec_spki)[..64].to_vec()),
            &["verify"],
        ),
    ];
    for (i, (p, format, data, usages)) in data_errors.into_iter().enumerate() {
        let e = import(p, format, raw(data), usages).unwrap_err();
        assert_eq!(e.0, "DataError", "case {i}: {e:?}");
    }
    for (p, format, data, usages) in [
        (&ed, Format::Spki, spki.clone(), &["sign"][..]),
        (&ed, Format::Pkcs8, pkcs8.clone(), &["verify"][..]),
        (
            &x,
            Format::Raw,
            Bytes::new(vec![9; 32]),
            &["deriveBits"][..],
        ),
        (&p256, Format::Spki, Bytes::new(vec![0]), &["sign"][..]),
    ] {
        assert_eq!(
            import(p, format, raw(data), usages).unwrap_err().0,
            "SyntaxError"
        );
    }
    let unknown = params(
        row("ECDSA"),
        vec![("namedCurve", Value::String("P-192".into()))],
    );
    assert_eq!(
        import(&unknown, Format::Spki, raw(ec_spki), &["verify"])
            .unwrap_err()
            .0,
        "NotSupportedError"
    );
    assert_eq!(
        import(
            &ed,
            Format::RawSeed,
            raw(Bytes::new(vec![0; 32])),
            &["sign"]
        )
        .unwrap_err()
        .0,
        "NotSupportedError"
    );
}

fn export_point(p: &Params, spki: &[u8]) -> Bytes {
    export(
        &import(p, Format::Spki, raw(Bytes::new(spki.to_vec())), &["verify"]).unwrap(),
        Format::Raw,
    )
}

#[test]
fn jwk_members_are_validated() {
    let f = Fixture::load();
    let ed = params(row("Ed25519"), vec![]);
    let private = import(
        &ed,
        Format::Pkcs8,
        raw(f.get("ed25519-a", "pkcs8")),
        &["sign"],
    )
    .unwrap();
    let good = export_jwk(&private);
    let wrong_x = export_jwk(
        &import(
            &ed,
            Format::Spki,
            raw(f.get("ed25519-b", "spki")),
            &["verify"],
        )
        .unwrap(),
    )
    .x;
    let okp: Vec<Mutation> = vec![
        Box::new(|j| j.kty = Some("EC".into())),
        Box::new(|j| j.crv = Some("X25519".into())),
        Box::new(|j| j.alg = Some("ES256".into())),
        Box::new(|j| j.usage = Some("enc".into())),
        Box::new(|j| j.key_ops = Some(vec!["verify".into()])),
        Box::new(|j| j.key_ops = Some(vec!["sign".into(), "sign".into()])),
        Box::new(|j| j.ext = Some(false)),
        Box::new(|j| j.x = None),
        Box::new(|j| j.x = Some("AAAA".into())),
        Box::new(|j| j.d = Some(zeroize::Zeroizing::new("AAAA".into()))),
        Box::new(|j| {
            j.d = Some(zeroize::Zeroizing::new(format!(
                "{}=",
                j.d.as_deref().unwrap()
            )))
        }),
        Box::new(move |j| j.x = wrong_x.clone()),
    ];
    for (i, change) in okp.iter().enumerate() {
        let mut j = clone(&good);
        change(&mut j);
        assert_eq!(
            import(&ed, Format::Jwk, KeyData::Jwk(j), &["sign"])
                .unwrap_err()
                .0,
            "DataError",
            "OKP case {i}"
        );
    }
    let mut eddsa = clone(&good);
    eddsa.alg = Some("EdDSA".into());
    assert!(import(&ed, Format::Jwk, KeyData::Jwk(eddsa), &["sign"]).is_ok());

    let p256 = params(row("ECDSA"), curve("P-256"));
    let ec = export_jwk(
        &import(
            &p256,
            Format::Pkcs8,
            raw(f.get("P-256-a", "pkcs8")),
            &["sign"],
        )
        .unwrap(),
    );
    let other = export_jwk(
        &import(
            &p256,
            Format::Spki,
            raw(f.get("P-256-b", "spki")),
            &["verify"],
        )
        .unwrap(),
    );
    let ec_cases: Vec<Mutation> = vec![
        Box::new(|j| j.kty = Some("OKP".into())),
        Box::new(|j| j.crv = Some("P-384".into())),
        Box::new(|j| j.alg = Some("ES384".into())),
        Box::new(|j| j.alg = Some("RS256".into())),
        Box::new(|j| j.usage = Some("enc".into())),
        Box::new(|j| j.y = None),
        Box::new(|j| j.d = Some(zeroize::Zeroizing::new(b64(&[1; 31])))),
        Box::new(move |j| j.y = other.y.clone()),
        Box::new(|j| j.x = Some(b64(&[0; 32]))),
    ];
    for (i, change) in ec_cases.iter().enumerate() {
        let mut j = clone(&ec);
        change(&mut j);
        assert_eq!(
            import(&p256, Format::Jwk, KeyData::Jwk(j), &["sign"])
                .unwrap_err()
                .0,
            "DataError",
            "EC case {i}"
        );
    }
    let mut es = clone(&ec);
    es.alg = Some("ES256".into());
    es.usage = Some("sig".into());
    assert!(import(&p256, Format::Jwk, KeyData::Jwk(es), &["sign"]).is_ok());
    let ecdh = params(row("ECDH"), curve("P-256"));
    let mut any_alg = clone(&ec);
    any_alg.alg = Some("ECDH-ES".into());
    any_alg.key_ops = None;
    assert!(import(&ecdh, Format::Jwk, KeyData::Jwk(any_alg), &["deriveBits"]).is_ok());
}

fn clone(j: &Jwk) -> Jwk {
    serde_json::from_str(&serde_json::to_string(j).unwrap()).unwrap()
}
