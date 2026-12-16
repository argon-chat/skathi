declare const nameFromApp: string;
void crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign"]);
void crypto.subtle.importKey("jwk", { kty: "EC", crv: "P-256", x: "", y: "" }, { name: "ECDH", namedCurve: "P-384" }, true, []);
void crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-521" }, false, ["deriveBits"]);
void crypto.subtle.generateKey({ name: "ECDH", namedCurve: nameFromApp }, false, ["deriveBits"]);
