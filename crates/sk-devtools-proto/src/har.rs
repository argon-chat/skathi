//! HTTP Archives (HAR 1.2): captured requests as a file other tools read, and such a file as the
//! rows and details the Network panel shows.

use crate::network::Entry;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const OMITTED: &str = "left out of the export";

/// `details` are `net_detail` answers, a socket's with its `frames` under `ws`. Without `sensitive`
/// the values of cookies and of headers and query parameters that carry credentials stay behind.
pub fn export(details: &[Value], version: &str, sensitive: bool) -> Value {
    let mut entries: Vec<Value> = details.iter().filter_map(entry).collect();
    if !sensitive {
        entries.iter_mut().for_each(redact);
    }
    json!({"log": {
        "version": "1.2",
        "creator": {"name": "Skathi DevTools", "version": version},
        "pages": [],
        "entries": entries,
    }})
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn time(ms: f64) -> Option<String> {
    let t = jiff::Timestamp::from_millisecond(ms as i64).ok()?;
    Some(t.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
}

fn header(name: &str, value: &str) -> Value {
    json!({"name": name, "value": value})
}

/// `a=1; b=2` as HAR cookies.
fn cookies<'a>(pairs: impl Iterator<Item = &'a str>) -> Vec<Value> {
    pairs
        .map(|pair| {
            let (name, value) = pair.trim().split_once('=').unwrap_or(("", pair.trim()));
            header(name, value)
        })
        .collect()
}

fn entry(d: &Value) -> Option<Value> {
    let row = &d["entry"];
    let kind = text(&row["kind"]);
    if kind == "reload" {
        return None;
    }
    let started = time(d["at"].as_f64().or_else(|| row["at"].as_f64())?)?;
    let (req, res) = (&d["request"], &d["response"]);
    let url = match (text(&row["url"]), text(&res["url"])) {
        (asked, answered) if !asked.contains("://") && !answered.is_empty() => answered,
        (asked, _) => asked,
    };

    let sent = d["cookies"]["sent"].as_str();
    let lines = match list(&d["cookies"]["wire"]) {
        [] => list(&d["cookies"]["set"]),
        wire => wire,
    };
    let pairs = |headers: &Value| -> Vec<Value> {
        list(headers)
            .iter()
            .map(|h| header(text(&h[0]), text(&h[1])))
            .collect()
    };
    let mut asked = pairs(&req["headers"]);
    asked.extend(sent.map(|s| header("Cookie", s)));
    let mut answered = pairs(&res["headers"]);
    answered.extend(lines.iter().map(|l| header("Set-Cookie", text(l))));

    let mut request = json!({
        "method": row["method"].as_str().unwrap_or("GET"),
        "url": url,
        "httpVersion": text(&d["transport"]["protocol"]),
        "cookies": cookies(sent.into_iter().flat_map(|s| s.split(';'))),
        "headers": asked,
        "queryString": query(url),
        "headersSize": -1,
        "bodySize": size(&req["body"]).unwrap_or(0.),
    });
    let fields = list(&req["bodyInfo"]["fields"]);
    if let Some(data) = req["body"]["data"].as_str().filter(|_| fields.is_empty()) {
        request["postData"] = json!({"mimeType": text(&req["body"]["mime"]), "text": data});
        if req["body"]["encoding"] == "base64" {
            request["postData"]["encoding"] = "base64".into();
        }
    } else if !fields.is_empty() {
        let params: Vec<Value> = fields
            .iter()
            .map(|f| match f["file"].as_object() {
                Some(file) => json!({
                    "name": f["name"], "fileName": file.get("name"), "contentType": file.get("type"),
                }),
                None => json!({"name": f["name"], "value": f["value"]}),
            })
            .collect();
        request["postData"] =
            json!({"mimeType": "multipart/form-data", "params": params, "text": ""});
    }

    let body = &res["body"];
    let mime = row["type"].as_str().unwrap_or(text(&body["mime"]));
    let received = size(body).or_else(|| row["received"].as_f64());
    let mut content = json!({"size": received.unwrap_or(0.), "mimeType": mime});
    if let Some(data) = body["data"].as_str().filter(|_| body["stored"] != 0) {
        content["text"] = data.into();
        if body["encoding"] == "base64" {
            content["encoding"] = "base64".into();
        }
    }
    if body["truncated"] == true {
        content["comment"] = "only the start of the body was captured".into();
    }

    let total = [&row["ms"], &d["timing"]["bodyMs"]]
        .into_iter()
        .filter_map(Value::as_f64)
        .fold(0., f64::max);
    let wait = d["timing"]["headersMs"].as_f64().unwrap_or(total);
    let mut out = json!({
        "startedDateTime": started,
        "time": total,
        "request": request,
        "response": {
            "status": row["status"].as_f64().filter(|_| kind != "ws").unwrap_or(0.),
            "statusText": text(&res["statusText"]),
            "httpVersion": text(&d["transport"]["protocol"]),
            "cookies": cookies(lines.iter().filter_map(|l| text(l).split(';').next())),
            "headers": answered,
            "content": content,
            "redirectURL": "",
            "headersSize": -1,
            "bodySize": received.unwrap_or(-1.),
        },
        "cache": {},
        "timings": {"send": 0, "wait": wait, "receive": (total - wait).max(0.)},
        "_resourceType": match kind { "ws" => "websocket", "img" => "image", kind => kind },
    });
    if let Some(id) = d["transport"]["connectionId"]
        .as_f64()
        .filter(|id| *id > 0.)
    {
        out["connection"] = id.to_string().into();
    }
    if let Some((ip, _)) = text(&d["transport"]["remote"]).rsplit_once(':') {
        out["serverIPAddress"] = ip.trim_matches(['[', ']']).into();
    }
    if d["transport"]["cache"] == "hit" {
        out["_fromCache"] = "disk".into();
    }
    if let Some(why) = row["error"].as_str() {
        out["_error"] = why.into();
    }
    if kind == "ws" {
        out["_webSocketMessages"] = list(&d["ws"]["frames"]).iter().map(message).collect();
    }
    Some(out)
}

fn size(body: &Value) -> Option<f64> {
    body["total"].as_f64().or_else(|| body["stored"].as_f64())
}

/// A frame as Chromium writes it: seconds, opcode 1 for text and 2 for base64 bytes.
fn message(frame: &Value) -> Value {
    let bytes = frame["body"]["encoding"] == "base64" || frame["text"] != true;
    json!({
        "type": if frame["sent"] == true { "send" } else { "receive" },
        "time": frame["at"].as_f64().unwrap_or_default() / 1000.,
        "opcode": if bytes { 2 } else { 1 },
        "data": text(&frame["body"]["data"]),
        "_size": frame["size"],
        "_encoding": frame["body"]["encoding"],
    })
}

fn secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "sig" | "code" | "auth_code" | "device_code" | "user_code" | "pwd" | "otp"
    ) || name.ends_with("key")
        || name.ends_with("auth")
        || [
            "authorization",
            "cookie",
            "token",
            "secret",
            "passw",
            "apikey",
            "session",
            "signature",
            "credential",
            "jwt",
            "assertion",
            "verifier",
            "csrf",
            "xsrf",
        ]
        .iter()
        .any(|part| name.contains(part))
}

fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| bytes.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query(url: &str) -> Vec<Value> {
    let url = url.split('#').next().unwrap_or_default();
    let Some((_, query)) = url.split_once('?') else {
        return vec![];
    };
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (name, value) = p.split_once('=').unwrap_or((p, ""));
            header(&decode(name), &decode(value))
        })
        .collect()
}

fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char)
        } else {
            out.push_str(&format!("%{b:02X}"))
        }
    }
    out
}

/// How deep URLs in the parameters of URLs are read; what lies deeper is left out.
const NESTED: u8 = 5;

/// A parameter's value without the credentials of a URL or of parameters in it.
fn nested(value: &str, depth: u8) -> String {
    let inner = decode(value);
    if !inner.contains(['=', '@']) {
        return value.into();
    }
    if depth == NESTED {
        return String::new();
    }
    let kept = scrub(&inner, depth + 1);
    if kept == inner {
        value.into()
    } else {
        encode(&kept)
    }
}

/// A URL, absolute or not, or a list of parameters: without a user and password and without the
/// values of parameters that name a secret.
fn scrub(text: &str, depth: u8) -> String {
    let lead = text.find(['?', '#', '&', '=']).unwrap_or(text.len());
    let authority = match text[..lead].find("://") {
        Some(at) => Some(at + 3),
        None => text.starts_with("//").then_some(2),
    };
    let mut out = String::with_capacity(text.len());
    let (rest, params) = match authority {
        Some(at) => {
            out.push_str(&text[..at]);
            let rest = &text[at..];
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            let rest = rest[..end].rfind('@').map_or(rest, |at| &rest[at + 1..]);
            (rest, rest.find(['?', '#']).unwrap_or(rest.len()))
        }
        None if text[lead..].starts_with(['&', '=']) => (text, 0),
        None => (text, lead),
    };
    out.push_str(&rest[..params]);
    for part in rest[params..].split_inclusive(['?', '#', '&', ';']) {
        let pair = part.trim_end_matches(['?', '#', '&', ';']);
        match pair.split_once('=') {
            Some((name, value)) => {
                out.push_str(name);
                out.push('=');
                if !secret(&decode(name)) {
                    out.push_str(&nested(value, depth))
                }
            }
            None => out.push_str(&nested(pair, depth)),
        }
        out.push_str(&part[pair.len()..]);
    }
    out
}

/// A header's value or a message without the credentials in the URLs and parameters it has.
fn clean(text: &str) -> String {
    let between = |c: char| c.is_whitespace() || matches!(c, ',' | ';');
    text.split_inclusive(between)
        .map(|part| {
            let word = part.trim_end_matches(between);
            scrub(word, 0) + &part[word.len()..]
        })
        .collect()
}

fn redact(entry: &mut Value) {
    let omit = |item: &mut Value| {
        item["value"] = "".into();
        item["comment"] = OMITTED.into();
    };
    for side in ["request", "response"] {
        for item in entry[side]["cookies"].as_array_mut().into_iter().flatten() {
            omit(item);
        }
        for key in ["headers", "queryString"] {
            for item in entry[side][key].as_array_mut().into_iter().flatten() {
                if secret(text(&item["name"])) {
                    omit(item);
                } else {
                    item["value"] = clean(text(&item["value"])).into();
                }
            }
        }
    }
    entry["request"]["url"] = scrub(text(&entry["request"]["url"]), 0).into();
    if let Some(why) = entry["_error"].as_str() {
        entry["_error"] = clean(why).into();
    }
}

/// The largest file [`read`] opens.
pub const MAX_FILE: u64 = 64 << 20;
pub const MAX_REQUESTS: usize = 1000;
/// Per socket.
pub const MAX_MESSAGES: usize = 500;
const MAX_BODY: usize = 256 << 10;
const MAX_MESSAGE: usize = 16 << 10;
const MAX_HEADERS: usize = 200;
const MAX_TEXT: usize = 16 << 10;

/// What [`import`] reads: the rows of the list, and per `seq` what `net_detail` answers for one.
pub struct Archive {
    pub rows: Vec<Entry>,
    pub details: BTreeMap<u64, Value>,
    /// What of the file is not here, for the user to read.
    pub cut: Vec<String>,
}

pub fn read(path: &std::path::Path) -> Result<Archive, String> {
    use std::io::Read;
    let too_large = || {
        let most = MAX_FILE >> 20;
        format!("it is larger than {most} MB, the most the inspector opens")
    };
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > MAX_FILE {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(too_large());
    }
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let har = serde_json::from_slice(json).map_err(|e| format!("it is not JSON: {e}"))?;
    import(&har)
}

pub fn import(har: &Value) -> Result<Archive, String> {
    let entries = har["log"]["entries"]
        .as_array()
        .ok_or("the file is not an HTTP Archive: it has no log.entries")?;
    let mut out = Archive {
        rows: vec![],
        details: BTreeMap::new(),
        cut: vec![],
    };
    let mut cut = Cut::default();
    for (i, e) in entries.iter().take(MAX_REQUESTS).enumerate() {
        let seq = i as u64 + 1;
        let detail = detail(e, seq, &mut cut);
        let row = serde_json::from_value(detail["entry"].clone()).map_err(|e| e.to_string())?;
        out.rows.push(Entry::Row(Box::new(row)));
        out.details.insert(seq, detail);
    }
    if entries.len() > MAX_REQUESTS {
        let all = entries.len();
        out.cut
            .push(format!("only the first {MAX_REQUESTS} of {all} requests"));
    }
    for (n, one, many) in [
        (cut.messages, "message left out", "messages left out"),
        (cut.bodies, "body cut short", "bodies cut short"),
        (
            cut.texts,
            "long URL or header cut",
            "long URLs or headers cut",
        ),
    ] {
        if n > 0 {
            out.cut
                .push(format!("{n} {}", if n == 1 { one } else { many }))
        }
    }
    Ok(out)
}

/// What [`import`] cut, and the cutting of it.
#[derive(Default)]
struct Cut {
    messages: usize,
    bodies: usize,
    texts: usize,
}

impl Cut {
    fn text<'a>(&mut self, v: &'a Value) -> &'a str {
        let text = text(v);
        self.texts += usize::from(text.len() > MAX_TEXT);
        &text[..text.floor_char_boundary(MAX_TEXT)]
    }
    fn body<'a>(&mut self, data: &'a str, most: usize, bytes: bool) -> (&'a str, bool) {
        // Base64 ends where a group of four does.
        let most = if bytes { most / 3 * 4 } else { most };
        let cut = data.len() > most;
        self.bodies += usize::from(cut);
        (&data[..data.floor_char_boundary(most)], cut)
    }
}

fn compact(value: Value) -> Value {
    match value {
        Value::Object(o) => o
            .into_iter()
            .filter(|(_, v)| !v.is_null())
            .collect::<Map<_, _>>()
            .into(),
        v => v,
    }
}

fn positive(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| *n > 0.)
}

fn detail(e: &Value, seq: u64, cut: &mut Cut) -> Value {
    let (req, res) = (&e["request"], &e["response"]);
    let url = cut.text(&req["url"]);
    let content = &res["content"];
    let mime = cut.text(&content["mimeType"]);
    let kind = match text(&e["_resourceType"]) {
        "websocket" => "ws",
        _ if url.starts_with("ws://") || url.starts_with("wss://") => "ws",
        "image" => "img",
        "" if mime.starts_with("image/") => "img",
        "" => "other",
        _ => cut.text(&e["_resourceType"]),
    };
    let at = text(&e["startedDateTime"])
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_millisecond() as f64);
    let status = positive(&res["status"]);
    let error = [&e["_error"], &res["_error"]]
        .into_iter()
        .find(|e| e.is_string())
        .map(|e| cut.text(e));
    let received = positive(&content["size"]).or_else(|| positive(&res["bodySize"]));
    let method = req["method"].is_string().then(|| cut.text(&req["method"]));
    let row = compact(json!({
        "seq": seq, "kind": kind, "url": url, "method": method, "at": at,
        "ms": e["time"].as_f64(), "status": status, "error": error,
        "ok": status.map(|s| (200. ..300.).contains(&s)), "received": received,
        "type": Some(mime).filter(|m| !m.is_empty()),
    }));

    let mut headers = |side: &Value| -> Vec<Value> {
        let all = list(&side["headers"]);
        cut.texts += all.len().saturating_sub(MAX_HEADERS);
        all.iter()
            .take(MAX_HEADERS)
            .map(|h| json!([cut.text(&h["name"]), cut.text(&h["value"])]))
            .collect()
    };
    let (asked, answered) = (headers(req), headers(res));
    let mut body = |from: &Value, mime: &str| {
        let data = from["text"].as_str().filter(|s| !s.is_empty())?;
        let bytes = from["encoding"] == "base64";
        let (data, short) = cut.body(data, MAX_BODY, bytes);
        Some(json!({
            "encoding": if bytes { "base64" } else { "utf8" }, "data": data,
            "stored": data.len(), "mime": mime, "truncated": short || from["comment"].is_string(),
        }))
    };
    let sent = body(&req["postData"], text(&req["postData"]["mimeType"]));
    let received = body(content, mime);
    let timings = &e["timings"];
    let before: f64 = ["blocked", "dns", "connect", "send", "wait"]
        .iter()
        .filter_map(|k| positive(&timings[k]))
        .sum();
    let timing = match error {
        Some(_) => json!({"failedMs": e["time"]}),
        None => json!({
            "headersMs": before,
            "bodyMs": before + positive(&timings["receive"]).unwrap_or_default(),
        }),
    };
    let transport = compact(json!({
        "protocol": Some(cut.text(&req["httpVersion"])).filter(|s| !s.is_empty()),
        "connection": Some(cut.text(&e["connection"])).filter(|s| !s.is_empty()),
        "remote": Some(cut.text(&e["serverIPAddress"])).filter(|s| !s.is_empty()),
        "cache": Some(cut.text(&e["_fromCache"])).filter(|s| !s.is_empty()),
    }));
    let mut detail = json!({
        "entry": row,
        "timing": timing,
        "transport": transport,
        "request": {
            "headers": asked,
            "body": sent,
        },
        "response": {
            "status": status, "statusText": cut.text(&res["statusText"]), "headers": answered,
            "body": received,
        },
    });
    if kind == "ws" {
        let all = list(&e["_webSocketMessages"]);
        cut.messages += all.len().saturating_sub(MAX_MESSAGES);
        let frames: Vec<Value> = all
            .iter()
            .take(MAX_MESSAGES)
            .enumerate()
            .map(|(i, m)| frame(m, i as u64 + 1, cut))
            .collect();
        detail["ws"] = json!({"frames": frames});
    }
    detail
}

fn frame(m: &Value, n: u64, cut: &mut Cut) -> Value {
    let data = text(&m["data"]);
    let bytes = match m["_encoding"].as_str() {
        Some(encoding) => encoding == "base64",
        None => m["opcode"] == 2,
    };
    let size = if bytes {
        data.trim_end_matches('=').len() * 3 / 4
    } else {
        data.len()
    };
    let size = m["_size"].as_f64().unwrap_or(size as f64);
    let (data, short) = cut.body(data, MAX_MESSAGE, bytes);
    json!({
        "n": n, "sent": m["type"] == "send", "at": m["time"].as_f64().unwrap_or_default() * 1000.,
        "size": size, "text": !bytes,
        "body": {
            "encoding": if bytes { "base64" } else { "utf8" }, "data": data,
            "stored": data.len(), "truncated": short,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exchange() -> Value {
        json!({
            "entry": {
                "seq": 4, "kind": "fetch", "at": 1445412480500.0, "ms": 120, "status": 201, "ok": true,
                "method": "POST", "type": "application/json", "received": 11,
                "url": "https://me:pw@api.test/v1?page=2&access_token=t0k3n#id_token=t0k3n",
            },
            "request": {
                "headers": [["authorization", "Bearer t0k3n"], ["accept", "*/*"],
                    ["referer", "https://api.test/?token=t0k3n"], ["x-api-key", "t0k3n"]],
                "body": {"encoding": "utf8", "data": "{\"a\":1}", "stored": 7, "mime": "application/json"},
            },
            "response": {
                "status": 201, "statusText": "Created", "headers": [["content-type", "application/json"]],
                "body": {"encoding": "base64", "data": "AAEC", "stored": 3, "total": 11, "truncated": true},
            },
            "cookies": {"sent": "sid=t0k3n; theme=t0k3n", "set": [], "wire": ["sid=t0k3n; Path=/; HttpOnly"]},
            "transport": {"protocol": "h2", "connectionId": 7, "remote": "[::1]:443", "cache": "off"},
            "timing": {"headersMs": 100, "bodyMs": 150},
        })
    }

    #[test]
    fn credentials_stay_behind_unless_they_are_asked_for() {
        let all = export(&[exchange()], "1", true);
        let request = &all["log"]["entries"][0]["request"];
        assert_eq!(request["headers"][0]["value"], "Bearer t0k3n");
        assert_eq!(request["cookies"][0], header("sid", "t0k3n"));
        let har = export(&[exchange()], "1", false);
        assert!(!har.to_string().contains("t0k3n"), "{har}");
        let request = &har["log"]["entries"][0]["request"];
        assert_eq!(
            request["url"],
            "https://api.test/v1?page=2&access_token=#id_token="
        );
        assert_eq!(request["queryString"][0]["value"], "2");
        assert_eq!(request["headers"][1]["value"], "*/*");
        assert_eq!(request["headers"][0]["name"], "authorization");
    }

    #[test]
    fn urls_and_messages_lose_their_credentials_wherever_they_are() {
        for (text, kept) in [
            ("/cb?code=t0k3n&state=1", "/cb?code=&state=1"),
            ("//me:t0k3n@a.test/x", "//a.test/x"),
            (
                "https://a.test/x?ids=1,2&jwt=t0k3n",
                "https://a.test/x?ids=1,2&jwt=",
            ),
            (
                "/cb?token=t0k3n&next=https://a.test/",
                "/cb?token=&next=https://a.test/",
            ),
            (
                "0; url=https://me:t0k3n@a.test/x?key=t0k3n",
                "0; url=https%3A%2F%2Fa.test%2Fx?key=",
            ),
            (
                "https://a.test/?token=t0k3n is blocked by the developer tools",
                "https://a.test/?token= is blocked by the developer tools",
            ),
            (
                "https://a.test/go?to=https%3A%2F%2Fb.test%2F%3Fa%3D1%26code%3Dt0k3n&x=a%20b",
                "https://a.test/go?to=https%3A%2F%2Fb.test%2F%3Fa%3D1%26code%3D&x=a%20b",
            ),
            (
                "/go?to=%2Fa%3Fto%3D%252Fb%253Fauth%253Dt0k3n",
                "/go?to=%2Fa%3Fto%3D%252Fb%253Fauth%253D",
            ),
            (
                "Fri, 02 Jan 2026 03:04:05 GMT",
                "Fri, 02 Jan 2026 03:04:05 GMT",
            ),
            ("text/html; charset=utf-8", "text/html; charset=utf-8"),
            ("/i?data=AAEC==&q=a+b", "/i?data=AAEC==&q=a+b"),
        ] {
            assert_eq!(clean(text), kept);
        }
        assert!(!clean(&format!("/?{}", "a=".repeat(1 << 20))).contains("a=a=a=a=a=a=a="));
    }

    #[test]
    fn names_of_credentials() {
        for name in [
            "Ocp-Apim-Subscription-Key",
            "x-functions-key",
            "X-Auth-Key",
            "X-Access-Key",
            "X-Auth",
            "access_key",
            "code",
            "jwt",
            "X-Amz-Signature",
            "Proxy-Authorization",
        ] {
            assert!(secret(name), "{name}");
        }
        for name in ["accept", "x-request-id", "page", "status_code", "author"] {
            assert!(!secret(name), "{name}");
        }
    }

    #[test]
    fn a_failed_request_and_a_redirect_leave_credentials_out() {
        let mut failed = exchange();
        failed["entry"]["error"] = json!(
            "https://me:pw@api.test/v1?page=2&access_token=t0k3n is blocked by the developer tools"
        );
        failed["entry"]["url"] =
            json!("https://api.test/v1?next=https%3A%2F%2Fb.test%2F%3Fcode%3Dt0k3n");
        failed["response"]["headers"] = json!([
            ["location", "/cb?code=t0k3n"],
            ["ocp-apim-subscription-key", "t0k3n"]
        ]);
        let har = export(&[failed], "1", false);
        assert!(!har.to_string().contains("t0k3n"), "{har}");
        assert!(!har.to_string().contains("me:pw"), "{har}");
        let entry = &har["log"]["entries"][0];
        assert_eq!(
            entry["_error"],
            "https://api.test/v1?page=2&access_token= is blocked by the developer tools"
        );
        assert_eq!(entry["response"]["headers"][0]["value"], "/cb?code=");
    }

    #[test]
    fn a_large_archive_is_cut_and_says_so() {
        let mut entries = vec![json!({"request": {"url": "https://a.test/"}}); MAX_REQUESTS + 5];
        entries[0] = json!({
            "_resourceType": "websocket",
            "request": {"url": format!("wss://a.test/{}", "x".repeat(MAX_TEXT))},
            "response": {"content": {"text": "A".repeat(4 * MAX_BODY), "encoding": "base64"}},
            "_webSocketMessages": vec![json!({"opcode": 1, "data": "hi"}); MAX_MESSAGES + 2],
        });
        entries[1]["request"]["postData"] = json!({"text": "\u{e9}".repeat(MAX_BODY)});
        let read = import(&json!({"log": {"entries": entries}})).unwrap();
        assert_eq!((read.rows.len(), read.cut.len()), (MAX_REQUESTS, 4));
        let first = &read.details[&1];
        assert_eq!(
            first["ws"]["frames"].as_array().unwrap().len(),
            MAX_MESSAGES
        );
        assert_eq!(first["response"]["body"]["truncated"], true);
        let kept = text(&first["response"]["body"]["data"]).len();
        assert_eq!((kept % 4, kept / 4 * 3 <= MAX_BODY), (0, true));
        assert_eq!(read.details[&2]["request"]["body"]["stored"], MAX_BODY);
    }

    #[test]
    fn a_file_over_the_limit_is_not_read() {
        let path = std::env::temp_dir().join(format!("sk-large-{}.har", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_FILE + 1).unwrap();
        drop(file);
        let started = std::time::Instant::now();
        let result = read(&path);
        std::fs::remove_file(&path).unwrap();
        assert!(result.is_err());
        assert!(started.elapsed().as_millis() < 100);
    }

    #[test]
    fn an_export_reads_back_as_the_request_it_was() {
        let socket = json!({
            "entry": {"seq": 9, "kind": "ws", "url": "wss://api.test/live", "at": 5000, "status": 1000},
            "at": 2000,
            "ws": {"frames": [
                {"n": 1, "sent": true, "at": 2500, "size": 2, "text": true,
                    "body": {"encoding": "utf8", "data": "hi", "stored": 2}},
                {"n": 2, "sent": false, "at": 2600, "size": 70000, "text": false,
                    "body": {"encoding": "base64", "data": "AAEC", "stored": 3}},
            ]},
        });
        let marker =
            json!({"entry": {"seq": 8, "kind": "reload", "url": "", "at": 1}, "detail": null});
        let har = export(&[exchange(), marker, socket], "1", true);
        assert_eq!(
            har["log"]["entries"][0]["startedDateTime"],
            "2015-10-21T07:28:00.500Z"
        );
        let read = import(&har).unwrap();
        assert_eq!(read.rows.len(), 2);
        let Entry::Row(row) = &read.rows[0] else {
            panic!("not a row")
        };
        assert_eq!((row.at, row.ms), (Some(1445412480500.), Some(150.)));
        assert_eq!((row.status, row.received), (Some(201.), Some(11.)));
        let d = &read.details[&1];
        assert_eq!(d["timing"], json!({"headersMs": 100.0, "bodyMs": 150.0}));
        assert_eq!(d["request"]["headers"][1], json!(["accept", "*/*"]));
        assert_eq!(d["request"]["body"]["data"], "{\"a\":1}");
        assert_eq!(d["response"]["body"]["encoding"], "base64");
        assert_eq!(d["response"]["body"]["truncated"], true);
        let frames = &read.details[&2]["ws"]["frames"];
        assert_eq!(
            (&frames[0]["sent"], &frames[0]["at"]),
            (&json!(true), &json!(2500.0))
        );
        assert_eq!(
            (&frames[1]["size"], &frames[1]["text"]),
            (&json!(70000.0), &json!(false))
        );
    }

    #[test]
    fn archives_of_other_tools_are_read_leniently() {
        assert!(import(&json!({"entries": []})).is_err());
        let har = json!({"log": {"entries": [
            {"startedDateTime": "2026-01-02T03:04:05.678+02:00", "time": 9.5,
                "request": {"method": "GET", "url": "https://a.test/i.png"},
                "response": {"status": 200, "content": {"mimeType": "image/png", "size": 3}},
                "timings": {"blocked": -1, "send": 1, "wait": 2, "receive": 3}},
            {"request": {"url": "https://a.test/"}},
        ]}});
        let read = import(&har).unwrap();
        let Entry::Row(row) = &read.rows[0] else {
            panic!("not a row")
        };
        assert_eq!(row.kind, "img");
        assert_eq!(read.details[&1]["timing"]["bodyMs"], 6.0);
        assert!(read.details[&2]["response"]["body"].is_null());
    }
}
