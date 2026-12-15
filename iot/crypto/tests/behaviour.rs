use redjs::{api::Context, webapi::crypto::Registry};
use std::time::{Duration, Instant};

fn context(registry: Registry) -> Context {
    let c = Context::new();
    // SAFETY: the context is fresh and owned by this thread.
    unsafe {
        assert_eq!(redjs::ffi::redjs_web_install(c.raw()), 0);
        assert_eq!(
            redjs::webapi::install_with_crypto(c.raw(), "", "", registry),
            0
        );
    }
    c
}

fn value(c: &Context, name: &str) -> String {
    c.to_rust_string(c.global_get(name).unwrap()).unwrap()
}

fn run(c: &Context, body: &str) {
    let src = format!(
        r#"globalThis.testResult = null;
    (async () => {{
      const subtle=crypto.subtle, bytes=(...args)=>new Uint8Array(args);
      const eq=(a,b)=>{{ if (JSON.stringify(a)!==JSON.stringify(b)) throw Error(JSON.stringify([a,b])); }};
      const rejects=async(p,name)=>{{try{{await p;}}catch(e){{eq(e.name,name);return;}}throw Error("expected "+name);}};
      const hex=b=>Array.from(new Uint8Array(b),v=>v.toString(16).padStart(2,'0')).join('');
      {body}
    }})().then(()=>testResult="pass", e=>testResult=String(e)+" "+e.stack);0"#
    );
    c.eval(&src).unwrap();
    let start = Instant::now();
    loop {
        // SAFETY: the worker loop takes the same VM lock around a pump.
        unsafe {
            redjs::ffi::redjs_lock(c.raw());
            redjs::ffi::redjs_pump(c.raw(), 7, &mut Default::default());
            redjs::ffi::redjs_unlock(c.raw());
        }
        let result = value(c, "testResult");
        if result != "null" {
            assert_eq!(result, "pass");
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "promise did not settle"
        );
        std::thread::yield_now();
    }
}

#[test]
fn key_pairs_sign_verify_and_keep_private_keys_inside() {
    run(
        &context(sk_iot_crypto::registry()),
        r#"
      const msg=new TextEncoder().encode("firmware");
      for(const [alg,sign] of [[{name:"Ed25519"},"Ed25519"],
                               [{name:"ECDSA",namedCurve:"P-256"},{name:"ECDSA",hash:"SHA-256"}],
                               [{name:"ECDSA",namedCurve:"P-384"},{name:"ECDSA",hash:"SHA-384"}],
                               [{name:"ECDSA",namedCurve:"P-521"},{name:"ECDSA",hash:"SHA-512"}]]){
        const {publicKey,privateKey}=await subtle.generateKey(alg,false,["sign","verify"]);
        eq([publicKey.type,publicKey.extractable,publicKey.usages],["public",true,["verify"]]);
        eq([privateKey.type,privateKey.extractable,privateKey.usages],["private",false,["sign"]]);
        eq(publicKey.algorithm,alg);
        eq(Object.isFrozen(privateKey.algorithm),true);
        const sig=await subtle.sign(sign,privateKey,msg);
        eq(await subtle.verify(sign,publicKey,sig,msg),true);
        new Uint8Array(sig)[0]^=1;
        eq(await subtle.verify(sign,publicKey,sig,msg),false);
        for(const f of ["pkcs8","jwk","raw","spki"]) await rejects(subtle.exportKey(f,privateKey),"InvalidAccessError");
        await rejects(subtle.sign(sign,publicKey,msg),"InvalidAccessError");
        await rejects(subtle.generateKey(alg,true,["verify"]),"SyntaxError");
        await rejects(subtle.generateKey(alg,true,["sign","deriveBits"]),"SyntaxError");
        const spki=await subtle.exportKey("spki",publicKey);
        const raw=await subtle.exportKey("raw",publicKey);
        const back=await subtle.importKey("spki",spki,alg,true,["verify"]);
        eq(hex(await subtle.exportKey("raw",back)),hex(raw));
        const wrapper=await subtle.generateKey({name:"AES-GCM",length:256},false,["wrapKey","unwrapKey"]);
        const p={name:"AES-GCM",iv:bytes(1)};
        await rejects(subtle.wrapKey("pkcs8",privateKey,wrapper,p),"InvalidAccessError");
        const open=await subtle.generateKey(alg,true,["sign","verify"]);
        for(const f of ["pkcs8","jwk"]){
          const wrapped=await subtle.wrapKey(f,open.privateKey,wrapper,p);
          const k=await subtle.unwrapKey(f,wrapped,wrapper,p,alg,false,["sign"]);
          eq([k.type,k.extractable],["private",false]);
          eq(await subtle.verify(sign,open.publicKey,await subtle.sign(sign,k,msg),msg),true);
        }
        const jwk=await subtle.exportKey("jwk",open.privateKey);
        eq([jwk.ext,jwk.key_ops,typeof jwk.d],[true,["sign"],"string"]);
        await rejects(subtle.importKey("jwk",{...jwk,d:undefined},alg,true,["sign"]),"SyntaxError");
      }
      await rejects(subtle.generateKey({name:"ECDSA",namedCurve:"P-192"},true,["sign"]),"NotSupportedError");
      await rejects(subtle.generateKey({name:"ECDSA"},true,["sign"]),"TypeError");
    "#,
    );
}

#[test]
fn agreement_derives_matching_hmac_and_aes_keys() {
    run(
        &context(sk_iot_crypto::registry()),
        r#"
      for(const [alg,max] of [[{name:"X25519"},256],[{name:"ECDH",namedCurve:"P-256"},256],
                              [{name:"ECDH",namedCurve:"P-384"},384],[{name:"ECDH",namedCurve:"P-521"},528]]){
        const a=await subtle.generateKey(alg,false,["deriveKey","deriveBits"]);
        const b=await subtle.generateKey(alg,true,["deriveKey","deriveBits"]);
        eq([a.publicKey.usages,a.privateKey.usages],[[],["deriveKey","deriveBits"]]);
        const peer=await subtle.importKey("raw",await subtle.exportKey("raw",b.publicKey),alg,true,[]);
        const ab=await subtle.deriveBits({name:alg.name,public:peer},a.privateKey,null);
        const ba=await subtle.deriveBits({name:alg.name,public:a.publicKey},b.privateKey,null);
        eq([ab.byteLength*8,hex(ab)],[max,hex(ba)]);
        eq(hex(await subtle.deriveBits({name:alg.name,public:peer},a.privateKey,12)),hex(ab).slice(0,2)+(new Uint8Array(ab)[1]&0xf0).toString(16).padStart(2,"0"));
        await rejects(subtle.deriveBits({name:alg.name,public:peer},a.privateKey,max+8),"OperationError");
        await rejects(subtle.deriveBits({name:alg.name,public:a.privateKey},b.privateKey,8),"InvalidAccessError");
        await rejects(subtle.deriveBits({name:alg.name,public:peer},a.publicKey,8),"InvalidAccessError");
        const hmac={name:"HMAC",hash:"SHA-256",length:256};
        const ka=await subtle.deriveKey({name:alg.name,public:peer},a.privateKey,hmac,false,["sign"]);
        const kb=await subtle.deriveKey({name:alg.name,public:a.publicKey},b.privateKey,hmac,true,["verify"]);
        eq(hex(await subtle.exportKey("raw",kb)),hex(ab).slice(0,64));
        const msg=bytes(1,2,3);
        eq(await subtle.verify("HMAC",kb,await subtle.sign("HMAC",ka,msg),msg),true);
        await rejects(subtle.deriveKey({name:alg.name,public:peer},a.privateKey,{name:"HMAC",hash:"SHA-512"},false,["sign"]),"OperationError");
        const aes={name:"AES-GCM",length:256};
        const ea=await subtle.deriveKey({name:alg.name,public:peer},a.privateKey,aes,false,["encrypt"]);
        const eb=await subtle.deriveKey({name:alg.name,public:a.publicKey},b.privateKey,aes,false,["decrypt"]);
        const iv=bytes(9,9,9,9,9,9,9,9,9,9,9,9);
        eq(hex(await subtle.decrypt({name:"AES-GCM",iv},eb,await subtle.encrypt({name:"AES-GCM",iv},ea,msg))),"010203");
        await rejects(subtle.importKey("raw",await subtle.exportKey("raw",b.publicKey),alg,true,["deriveBits"]),"SyntaxError");
      }
      const x=await subtle.generateKey({name:"X25519"},false,["deriveBits"]);
      const e=await subtle.generateKey({name:"ECDH",namedCurve:"P-256"},false,["deriveBits"]);
      const e384=await subtle.generateKey({name:"ECDH",namedCurve:"P-384"},false,["deriveBits"]);
      await rejects(subtle.deriveBits({name:"ECDH",public:x.publicKey},e.privateKey,8),"InvalidAccessError");
      await rejects(subtle.deriveBits({name:"ECDH",public:e384.publicKey},e.privateKey,8),"InvalidAccessError");
      const zero=await subtle.importKey("raw",new Uint8Array(32),"X25519",true,[]);
      await rejects(subtle.deriveBits({name:"X25519",public:zero},x.privateKey,null),"OperationError");
    "#,
    );
}

#[test]
fn the_open_host_refuses_these_algorithms() {
    run(
        &context(Registry::default()),
        r#"
      const hmac=await subtle.generateKey({name:"HMAC",hash:"SHA-256"},false,["sign"]);
      for(const alg of [{name:"Ed25519"},{name:"X25519"},{name:"ECDSA",namedCurve:"P-256",hash:"SHA-256"},{name:"ECDH",namedCurve:"P-256",public:hmac}]){
        await rejects(subtle.generateKey(alg,true,["sign","deriveBits"]),"NotSupportedError");
        await rejects(subtle.importKey("raw",new Uint8Array(32),alg,true,[]),"NotSupportedError");
        await rejects(subtle.importKey("spki",new Uint8Array(32),alg,true,[]),"NotSupportedError");
        await rejects(subtle.sign(alg,hmac,bytes(1)),"NotSupportedError");
        await rejects(subtle.verify(alg,hmac,bytes(1),bytes(1)),"NotSupportedError");
        await rejects(subtle.deriveBits(alg,hmac,8),"NotSupportedError");
      }
      for(const name of ["ML-KEM-512","ML-KEM-768","ML-KEM-1024","ML-DSA-44","ML-DSA-65","ML-DSA-87"]){
        await rejects(subtle.generateKey(name,true,["sign","decapsulateBits"]),"NotSupportedError");
        await rejects(subtle.importKey("raw-seed",new Uint8Array(64),name,true,[]),"NotSupportedError");
        await rejects(subtle.encapsulateBits(name,hmac),"NotSupportedError");
        await rejects(subtle.decapsulateKey(name,hmac,bytes(1),"AES-GCM",true,["encrypt"]),"NotSupportedError");
        await rejects(subtle.sign(name,hmac,bytes(1)),"NotSupportedError");
      }
    "#,
    );
}

#[test]
fn lattice_keys_encapsulate_sign_and_check_their_jwk() {
    run(
        &context(sk_iot_crypto::registry()),
        r#"
      for(const [name,ct] of [["ML-KEM-512",768],["ML-KEM-768",1088],["ML-KEM-1024",1568]]){
        const all=["encapsulateKey","encapsulateBits","decapsulateKey","decapsulateBits"];
        const {publicKey,privateKey}=await subtle.generateKey(name,false,all);
        eq([publicKey.algorithm,publicKey.usages,privateKey.usages,privateKey.extractable],[{name},all.slice(0,2),all.slice(2),false]);
        const {ciphertext,sharedKey}=await subtle.encapsulateKey(name,publicKey,{name:"AES-GCM",length:256},true,["encrypt"]);
        eq(ciphertext.byteLength,ct);
        const opened=await subtle.decapsulateKey(name,privateKey,ciphertext,"AES-GCM",false,["decrypt"]);
        const iv=bytes(1,2,3,4,5,6,7,8,9,10,11,12);
        eq(hex(await subtle.decrypt({name:"AES-GCM",iv},opened,await subtle.encrypt({name:"AES-GCM",iv},sharedKey,bytes(42)))),"2a");
        const bits=await subtle.encapsulateBits(name,publicKey);
        eq(hex(await subtle.decapsulateBits(name,privateKey,bits.ciphertext)),hex(bits.sharedKey));
        const tampered=new Uint8Array(bits.ciphertext); tampered[ct-1]^=1;
        const rejected=await subtle.decapsulateBits(name,privateKey,tampered);
        eq(rejected.byteLength,32);
        eq(hex(rejected)!==hex(bits.sharedKey),true);
        eq(hex(await subtle.decapsulateBits(name,privateKey,tampered)),hex(rejected));
        await rejects(subtle.decapsulateBits(name,privateKey,tampered.slice(1)),"OperationError");
        await rejects(subtle.encapsulateBits(name,privateKey),"InvalidAccessError");
        await rejects(subtle.decapsulateBits(name,publicKey,bits.ciphertext),"InvalidAccessError");
        for(const f of ["pkcs8","raw-seed","jwk"]) await rejects(subtle.exportKey(f,privateKey),"InvalidAccessError");
        await rejects(subtle.generateKey(name,true,["sign"]),"SyntaxError");
        const open=await subtle.generateKey(name,true,all);
        const jwk=await subtle.exportKey("jwk",open.privateKey);
        eq([jwk.kty,jwk.alg,jwk.key_ops,jwk.ext,typeof jwk.priv,typeof jwk.pub],["AKP",name,all.slice(2),true,"string","string"]);
        const back=await subtle.importKey("jwk",jwk,name,true,["decapsulateBits"]);
        eq(hex(await subtle.exportKey("raw-seed",back)),hex(await subtle.exportKey("raw-seed",open.privateKey)));
        const other=await subtle.exportKey("jwk",(await subtle.generateKey(name,true,all)).publicKey);
        for(const bad of [{kty:"OKP"},{alg:name==="ML-KEM-512"?"ML-KEM-768":"ML-KEM-512"},{alg:undefined},{use:"sig"},{pub:other.pub},{pub:undefined},
                          {priv:jwk.priv.slice(0,-2)},{ext:false},{key_ops:["decapsulateKey"]}])
          await rejects(subtle.importKey("jwk",{...jwk,...bad},name,true,["decapsulateBits"]),"DataError");
        await rejects(subtle.importKey("jwk",jwk,name,true,["encapsulateBits"]),"SyntaxError");
        const pub={kty:"AKP",alg:name,pub:jwk.pub};
        eq((await subtle.importKey("jwk",pub,name,true,["encapsulateBits"])).type,"public");
      }
      const msg=new TextEncoder().encode("firmware");
      for(const name of ["ML-DSA-44","ML-DSA-65","ML-DSA-87"]){
        const {publicKey,privateKey}=await subtle.generateKey(name,false,["sign","verify"]);
        const context=bytes(1,2,3);
        const sig=await subtle.sign({name,context},privateKey,msg);
        eq(await subtle.verify({name,context},publicKey,sig,msg),true);
        eq(await subtle.verify(name,publicKey,sig,msg),false);
        eq(await subtle.verify({name,context:bytes(1,2)},publicKey,sig,msg),false);
        const plain=await subtle.sign(name,privateKey,msg);
        eq(await subtle.verify({name,context:new Uint8Array(0)},publicKey,plain,msg),true);
        await rejects(subtle.sign({name,context:new Uint8Array(256)},privateKey,msg),"OperationError");
        await rejects(subtle.verify({name,context:new Uint8Array(256)},publicKey,sig,msg),"OperationError");
        await rejects(subtle.sign(name,publicKey,msg),"InvalidAccessError");
        await rejects(subtle.generateKey(name,true,["encapsulateBits"]),"SyntaxError");
        const jwk=await subtle.exportKey("jwk",publicKey);
        eq([jwk.kty,jwk.alg,jwk.key_ops],["AKP",name,["verify"]]);
        await rejects(subtle.importKey("jwk",{...jwk,use:"enc"},name,true,["verify"]),"DataError");
        const spki=await subtle.importKey("spki",await subtle.exportKey("spki",publicKey),name,true,["verify"]);
        eq(await subtle.verify({name,context},spki,sig,msg),true);
      }
      const kem=await subtle.generateKey("ML-KEM-768",true,["decapsulateBits"]);
      await rejects(subtle.importKey("spki",await subtle.exportKey("spki",kem.publicKey),"ML-KEM-512",true,[]),"DataError");
      await rejects(subtle.importKey("pkcs8",await subtle.exportKey("pkcs8",kem.privateKey),"ML-DSA-65",true,["sign"]),"DataError");
    "#,
    );
}

#[test]
fn a_cloned_key_pair_signs_in_a_worker() {
    run(
        &context(sk_iot_crypto::registry()),
        r#"
      const pair=await subtle.generateKey({name:"Ed25519"},false,["sign","verify"]);
      const src="onmessage=async e=>{const {privateKey,publicKey}=e.data;const m=new Uint8Array([7]);"+
        "const s=await crypto.subtle.sign('Ed25519',privateKey,m);postMessage([s,await crypto.subtle.verify('Ed25519',publicKey,s,m)])}";
      const w=new Worker("data:text/javascript;base64,"+btoa(src));
      try {
        const got=new Promise((resolve,reject)=>{w.onmessage=e=>resolve(e.data);w.onerror=reject});
        w.postMessage(pair);
        const [sig,ok]=await got;
        eq(ok,true);
        eq(hex(sig),hex(await subtle.sign("Ed25519",pair.privateKey,bytes(7))));
      } finally { w.terminate() }
    "#,
    );
}
