use redjs::webapi::crypto::*;

fn hex(text: &str) -> Bytes {
    Bytes::new(
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect(),
    )
}

fn lines(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('|').collect())
}

fn params(name: &str, fields: Vec<(&'static str, Value)>) -> Params {
    let algorithm = sk_iot_crypto::registry().lookup(name, Op::Import).unwrap();
    Params { algorithm, fields }
}

fn import(p: &Params, f: Format, data: &[u8], usages: &[&str]) -> Result<KeyHandle> {
    let opts = Options {
        extractable: true,
        usages: Usages::from_names(usages.iter().copied()).unwrap(),
    };
    p.algorithm.import.unwrap()(p, f, KeyData::Raw(Bytes::new(data.to_vec())), opts)
}

fn export(k: &KeyHandle, f: Format) -> Bytes {
    match k.algorithm.export.unwrap()(k, f).unwrap() {
        KeyData::Raw(b) => b,
        KeyData::Jwk(_) => panic!("expected bytes"),
    }
}

fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match body.len() {
        n if n < 0x80 => out.push(n as u8),
        n if n < 0x100 => out.extend([0x81, n as u8]),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend_from_slice(body);
    out
}

fn pkcs8(oid: &[u8], private_key: &[u8]) -> Vec<u8> {
    let algorithm = tlv(0x30, &tlv(0x06, oid));
    tlv(
        0x30,
        &[&[2, 1, 0][..], &algorithm, &tlv(0x04, private_key)].concat(),
    )
}

fn oid(name: &str) -> Vec<u8> {
    let last = match name {
        "ML-KEM-512" => [4, 4, 1],
        "ML-KEM-768" => [4, 4, 2],
        "ML-KEM-1024" => [4, 4, 3],
        "ML-DSA-44" => [4, 3, 17],
        "ML-DSA-65" => [4, 3, 18],
        _ => [4, 3, 19],
    };
    [&[0x60, 0x86, 0x48, 0x01, 0x65, 0x03][..], &last].concat()
}

fn both(name: &str, seed: &[u8], expanded: &[u8]) -> Vec<u8> {
    let inner = tlv(0x30, &[tlv(0x04, seed), tlv(0x04, expanded)].concat());
    pkcs8(&oid(name), &inner)
}

fn error<T>(r: Result<T>) -> &'static str {
    match r {
        Ok(_) => "none",
        Err(e) => e.0,
    }
}

fn check_expanded_forms(name: &str, usage: &str, seed: &[u8], expanded: &[u8]) {
    let p = params(name, vec![]);
    let k = import(&p, Format::Pkcs8, &both(name, seed, expanded), &[usage]).unwrap();
    assert_eq!(export(&k, Format::RawSeed), Bytes::new(seed.to_vec()));
    assert_eq!(
        export(&k, Format::Pkcs8),
        Bytes::new(pkcs8(&oid(name), &tlv(0x80, seed)))
    );
    let mut wrong = expanded.to_vec();
    wrong[expanded.len() / 2] ^= 1;
    assert_eq!(
        error(import(
            &p,
            Format::Pkcs8,
            &both(name, seed, &wrong),
            &[usage]
        )),
        "DataError"
    );
    let short = &expanded[..expanded.len() - 1];
    assert_eq!(
        error(import(
            &p,
            Format::Pkcs8,
            &both(name, seed, short),
            &[usage]
        )),
        "DataError"
    );
    let only = pkcs8(&oid(name), &tlv(0x04, expanded));
    assert_eq!(
        error(import(&p, Format::Pkcs8, &only, &[usage])),
        "NotSupportedError"
    );
}

fn encapsulate(p: &Params, k: &KeyHandle) -> Result<Encapsulated> {
    p.algorithm.encapsulate.unwrap()(p, k)
}

fn decapsulate(p: &Params, k: &KeyHandle, c: &[u8]) -> Result<Bytes> {
    p.algorithm.decapsulate.unwrap()(p, k, c)
}

#[test]
fn ml_kem_acvp_and_wycheproof() {
    let mut seen = [0; 4];
    for v in lines(include_str!("../testdata/mlkem.txt")) {
        let p = params(v[1], vec![]);
        match v[0] {
            "keygen" => {
                let private =
                    import(&p, Format::RawSeed, &hex(v[2]), &["decapsulateBits"]).unwrap();
                let public =
                    import(&p, Format::RawPublic, &hex(v[3]), &["encapsulateBits"]).unwrap();
                let Encapsulated {
                    shared_key,
                    ciphertext,
                } = encapsulate(&p, &public).unwrap();
                assert_eq!(decapsulate(&p, &private, &ciphertext).unwrap(), shared_key);
                if !v[4].is_empty() {
                    check_expanded_forms(v[1], "decapsulateBits", &hex(v[2]), &hex(v[4]));
                }
                seen[0] += 1;
            }
            "ekcheck" => {
                let public =
                    import(&p, Format::RawPublic, &hex(v[3]), &["encapsulateBits"]).unwrap();
                let expected = if v[2] == "pass" {
                    "none"
                } else {
                    "OperationError"
                };
                assert_eq!(error(encapsulate(&p, &public)), expected, "{}", v[3]);
                seen[1] += 1;
            }
            "decaps" => {
                let private = import(&p, Format::RawSeed, &hex(v[4]), &["decapsulateBits"]);
                if v[6].is_empty() {
                    assert_eq!(error(private), "DataError", "case {}", v[2]);
                    continue;
                }
                let private = private.unwrap();
                if !v[5].is_empty() {
                    let jwk = match p.algorithm.export.unwrap()(&private, Format::Jwk).unwrap() {
                        KeyData::Jwk(j) => j,
                        KeyData::Raw(_) => unreachable!(),
                    };
                    let public = import(&p, Format::RawPublic, &hex(v[5]), &[]).unwrap();
                    assert_eq!(jwk.r#pub, Some(base64(&export(&public, Format::RawPublic))));
                }
                let shared = decapsulate(&p, &private, &hex(v[6]));
                match v[3] {
                    "valid" => assert_eq!(shared.unwrap(), hex(v[7]), "case {}", v[2]),
                    _ => assert_eq!(error(shared), "OperationError", "case {}", v[2]),
                }
                seen[2] += 1;
            }
            "encaps" => {
                let public =
                    import(&p, Format::RawPublic, &hex(v[3]), &["encapsulateKey"]).unwrap();
                assert_eq!(
                    error(encapsulate(&p, &public)),
                    "OperationError",
                    "case {}",
                    v[2]
                );
                seen[3] += 1;
            }
            _ => unreachable!(),
        }
    }
    assert_eq!(seen, [9, 12, 48, 9]);
}

fn base64(bytes: &[u8]) -> String {
    use base64ct::{Base64UrlUnpadded, Encoding};
    Base64UrlUnpadded::encode_string(bytes)
}

fn verify(p: &Params, k: &KeyHandle, sig: &[u8], msg: &[u8]) -> Result<bool> {
    p.algorithm.verify.unwrap()(p, k, sig, msg)
}

fn with_context(name: &str, context: &[u8]) -> Params {
    params(
        name,
        vec![("context", Value::Buffer(Bytes::new(context.to_vec())))],
    )
}

#[test]
fn ml_dsa_acvp_and_wycheproof() {
    let mut seen = [0; 4];
    let mut public = None;
    for v in lines(include_str!("../testdata/mldsa.txt")) {
        match v[0] {
            "keygen" => {
                let p = params(v[1], vec![]);
                let private = import(&p, Format::RawSeed, &hex(v[2]), &["sign"]).unwrap();
                let public = import(&p, Format::RawPublic, &hex(v[3]), &["verify"]).unwrap();
                let msg = b"firmware image 1.0.3";
                let p = with_context(v[1], b"update");
                let sig = p.algorithm.sign.unwrap()(&p, &private, msg).unwrap();
                assert!(verify(&p, &public, &sig, msg).unwrap());
                assert!(!verify(&with_context(v[1], b"other"), &public, &sig, msg).unwrap());
                assert!(!verify(&params(v[1], vec![]), &public, &sig, msg).unwrap());
                if !v[4].is_empty() {
                    check_expanded_forms(v[1], "sign", &hex(v[2]), &hex(v[4]));
                }
                seen[0] += 1;
            }
            "sigver" => {
                let p = with_context(v[1], &hex(v[5]));
                let public = import(&p, Format::RawPublic, &hex(v[3]), &["verify"]).unwrap();
                assert_eq!(
                    verify(&p, &public, &hex(v[6]), &hex(v[4])).unwrap(),
                    v[2] == "pass"
                );
                seen[1] += 1;
            }
            "seedkey" => {
                let p = params(v[1], vec![]);
                let private = import(&p, Format::Pkcs8, &hex(v[3]), &["sign"]).unwrap();
                assert_eq!(export(&private, Format::Pkcs8), hex(v[3]));
                assert_eq!(export(&private, Format::RawSeed), hex(v[2]));
                let public = import(&p, Format::RawPublic, &hex(v[4]), &["verify"]).unwrap();
                let sig = p.algorithm.sign.unwrap()(&p, &private, b"m").unwrap();
                assert!(verify(&p, &public, &sig, b"m").unwrap());
                seen[2] += 1;
            }
            "key" => {
                let p = params(v[1], vec![]);
                public = Some((v[1], import(&p, Format::RawPublic, &hex(v[2]), &["verify"])));
            }
            _ => {
                let (name, key) = public.as_ref().unwrap();
                let (case, result, flags, msg, ctx, sig) = (v[0], v[1], v[2], v[3], v[4], v[5]);
                let ok = match key {
                    Err(e) => {
                        assert_eq!(e.0, "DataError", "case {case}");
                        false
                    }
                    Ok(key) => {
                        match verify(&with_context(name, &hex(ctx)), key, &hex(sig), &hex(msg)) {
                            Err(e) => {
                                assert!(
                                    flags.contains("InvalidContext") && e.0 == "OperationError"
                                );
                                false
                            }
                            Ok(ok) => ok,
                        }
                    }
                };
                assert_eq!(ok, result == "valid", "case {case} {flags}");
                seen[3] += 1;
            }
        }
    }
    assert_eq!(seen, [9, 9, 3, 21]);
}

#[test]
fn malformed_lattice_keys_are_refused() {
    let p = params("ML-KEM-768", vec![]);
    let pair = p.algorithm.generate_pair.unwrap()(
        &p,
        Options {
            extractable: true,
            usages: Usages::from_names(["encapsulateBits", "decapsulateBits"]).unwrap(),
        },
    )
    .unwrap();
    let seed = export(&pair.private, Format::RawSeed);
    let public = export(&pair.public, Format::RawPublic);
    let spki = export(&pair.public, Format::Spki);
    let der = export(&pair.private, Format::Pkcs8);
    let usages = ["decapsulateBits"];
    let cases: Vec<(Format, Vec<u8>, &[&str], &str)> = vec![
        (Format::RawSeed, seed[..63].to_vec(), &usages, "DataError"),
        (
            Format::RawSeed,
            [&seed[..], &[0]].concat(),
            &usages,
            "DataError",
        ),
        (
            Format::RawPublic,
            public[..public.len() - 1].to_vec(),
            &["encapsulateBits"],
            "DataError",
        ),
        (Format::RawPublic, public.to_vec(), &usages, "SyntaxError"),
        (
            Format::Raw,
            public.to_vec(),
            &["encapsulateBits"],
            "NotSupportedError",
        ),
        (
            Format::Pkcs8,
            pkcs8(&oid("ML-KEM-512"), &tlv(0x80, &seed)),
            &usages,
            "DataError",
        ),
        (
            Format::Pkcs8,
            pkcs8(&oid("ML-KEM-768"), &tlv(0x80, &seed[..32])),
            &usages,
            "DataError",
        ),
        (
            Format::Pkcs8,
            pkcs8(&oid("ML-KEM-768"), &tlv(0xa0, &seed)),
            &usages,
            "DataError",
        ),
        (
            Format::Pkcs8,
            [&der[..], &[0]].concat(),
            &usages,
            "DataError",
        ),
        (
            Format::Spki,
            spki[..spki.len() - 1].to_vec(),
            &["encapsulateBits"],
            "DataError",
        ),
        (
            Format::Spki,
            der.to_vec(),
            &["encapsulateBits"],
            "DataError",
        ),
    ];
    for (i, (f, data, usages, expected)) in cases.into_iter().enumerate() {
        assert_eq!(error(import(&p, f, &data, usages)), expected, "case {i}");
    }
    let mut spki_512 = spki.to_vec();
    let at = spki_512
        .windows(9)
        .position(|w| w == oid("ML-KEM-768"))
        .unwrap();
    spki_512[at + 8] = 1;
    assert_eq!(error(import(&p, Format::Spki, &spki_512, &[])), "DataError");

    let dsa = with_context("ML-DSA-44", &[0; 256]);
    let pair = dsa.algorithm.generate_pair.unwrap()(
        &dsa,
        Options {
            extractable: false,
            usages: Usages::from_names(["sign", "verify"]).unwrap(),
        },
    )
    .unwrap();
    assert_eq!(
        error(dsa.algorithm.sign.unwrap()(&dsa, &pair.private, b"m")),
        "OperationError"
    );
    assert_eq!(
        error(verify(&dsa, &pair.public, &[0; 2420], b"m")),
        "OperationError"
    );
    let dsa = params("ML-DSA-44", vec![]);
    let sig = dsa.algorithm.sign.unwrap()(&dsa, &pair.private, b"m").unwrap();
    assert_ne!(
        sig,
        dsa.algorithm.sign.unwrap()(&dsa, &pair.private, b"m").unwrap()
    );
    assert!(!verify(&dsa, &pair.public, &sig[..sig.len() - 1], b"m").unwrap());
    assert!(!verify(&dsa, &pair.public, &[&sig[..], &[0]].concat(), b"m").unwrap());
}
