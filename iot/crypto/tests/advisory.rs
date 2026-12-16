mod common;
use common::{context, run};
use redjs::webapi::crypto::advisories;

#[test]
fn p256_keys_are_discouraged_once_per_process() {
    let c = context(sk_iot_crypto::registry());
    run(
        &c,
        r#"
      for(const namedCurve of ["P-384","P-521"]){
        const s=await subtle.generateKey({name:"ECDSA",namedCurve},true,["sign","verify"]);
        await subtle.sign({name:"ECDSA",hash:"SHA-256"},s.privateKey,bytes(1));
        const pkcs8=await subtle.exportKey("pkcs8",s.privateKey);
        await subtle.importKey("pkcs8",pkcs8,{name:"ECDSA",namedCurve},false,["sign"]);
        const a=await subtle.generateKey({name:"ECDH",namedCurve},false,["deriveBits"]);
        await subtle.deriveBits({name:"ECDH",public:a.publicKey},a.privateKey,8);
      }
    "#,
    );
    assert!(advisories().is_empty());
    run(
        &c,
        r#"
      const raw=await subtle.exportKey("raw",(await subtle.generateKey({name:"ECDH",namedCurve:"P-256"},true,["deriveBits"])).publicKey);
      for(let i=0;i<2;i++){
        await subtle.importKey("raw",raw,{name:"ECDH",namedCurve:"P-256"},true,[]);
        const s=await subtle.generateKey({name:"ECDSA",namedCurve:"P-256"},false,["sign","verify"]);
        await subtle.sign({name:"ECDSA",hash:"SHA-256"},s.privateKey,bytes(1));
      }
    "#,
    );
    assert_eq!(advisories().len(), 1);
}
