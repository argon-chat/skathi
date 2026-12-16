//! The on-disk shape of a storage area: one file per area (whole-file rename is the crash-safe update,
//! and per-key files would leave key names legible). `localStorage.json` is plaintext JSON;
//! `localStorage.sealed` is an 8-byte header (`VNSTOR`, format version, provider id) plus the ciphertext
//! of the same JSON, so a file sealed by one provider refuses to open under another.

use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::crypt::SecretProvider;
use sk_runtime::redjs::webapi::storage::{StorageEntry, StorageString};

pub const PLAIN_NAME: &str = "localStorage.json";
pub const SEALED_NAME: &str = "localStorage.sealed";

const MAGIC: &[u8; 6] = b"VNSTOR";
const FORMAT_VERSION: u8 = 1;
const HEADER_LEN: usize = 8;

pub fn plain_path(folder: &Path) -> PathBuf {
    folder.join(PLAIN_NAME)
}

pub fn sealed_path(folder: &Path) -> PathBuf {
    folder.join(SEALED_NAME)
}

pub fn encode(entries: &[(String, String)]) -> String {
    encode_as("vue-native/storage", entries)
}

pub fn encode_as(format: &str, entries: &[(String, String)]) -> String {
    let mut s = String::from("{\n  \"format\": ");
    write_json_string(&mut s, format);
    s.push_str(",\n  \"version\": 1,\n  \"entries\": [");
    for (i, (k, v)) in entries.iter().enumerate() {
        s.push_str(if i == 0 { "\n    " } else { ",\n    " });
        s.push('[');
        write_json_string(&mut s, k);
        s.push_str(", ");
        write_json_string(&mut s, v);
        s.push(']');
    }
    if !entries.is_empty() {
        s.push_str("\n  ");
    }
    s.push_str("]\n}\n");
    s
}

fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        push_json_char(out, c);
    }
    out.push('"');
}

fn push_json_char(out: &mut String, c: char) {
    match c {
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).unwrap(),
        c => out.push(c),
    }
}

/// Returns Unicode text, replacing unpaired surrogates. Use [`decode_utf16`] for Web Storage.
pub fn decode(text: &str) -> Result<Vec<(String, String)>, String> {
    Ok(decode_utf16(text)?
        .into_iter()
        .map(|(k, v)| (k.to_string_lossy(), v.to_string_lossy()))
        .collect())
}

/// Reads Web Storage entries without normalizing unpaired UTF-16 code units.
pub fn decode_utf16(text: &str) -> Result<Vec<StorageEntry>, String> {
    let b = text.as_bytes();
    let mut p = Parser { text, b, i: 0 };
    p.ws();
    p.expect(b'{')?;
    let mut entries = None;
    loop {
        p.ws();
        if p.eat(b'}') {
            break;
        }
        let name = p.string()?;
        p.ws();
        p.expect(b':')?;
        p.ws();
        if name.units().iter().copied().eq("entries".encode_utf16()) {
            entries = Some(p.entries()?);
        } else {
            p.skip_value()?;
        }
        p.ws();
        if !p.eat(b',') {
            p.ws();
            p.expect(b'}')?;
            break;
        }
    }
    entries.ok_or_else(|| String::from("no \"entries\" member"))
}

struct Parser<'a> {
    text: &'a str,
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.i < self.b.len() && self.b[self.i] == c {
            self.i += 1;
            return true;
        }
        false
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.eat(c) {
            return Ok(());
        }
        Err(format!(
            "expected {:?} at byte {}, found {:?}",
            c as char,
            self.i,
            self.b.get(self.i).map(|&c| c as char)
        ))
    }

    fn entries(&mut self) -> Result<Vec<StorageEntry>, String> {
        self.expect(b'[')?;
        let mut out = Vec::new();
        loop {
            self.ws();
            if self.eat(b']') {
                return Ok(out);
            }
            self.expect(b'[')?;
            self.ws();
            let k = self.string()?;
            self.ws();
            self.expect(b',')?;
            self.ws();
            let v = self.string()?;
            self.ws();
            self.expect(b']')?;
            out.push((k, v));
            self.ws();
            if !self.eat(b',') {
                self.ws();
                self.expect(b']')?;
                return Ok(out);
            }
        }
    }

    fn string(&mut self) -> Result<StorageString, String> {
        self.expect(b'"')?;
        let mut out = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.i) else {
                return Err(String::from("unterminated string"));
            };
            self.i += 1;
            match c {
                b'"' => return Ok(out.into()),
                b'\\' => {
                    let Some(&e) = self.b.get(self.i) else {
                        return Err(String::from("unterminated escape"));
                    };
                    self.i += 1;
                    match e {
                        b'"' => out.push('"' as u16),
                        b'\\' => out.push('\\' as u16),
                        b'/' => out.push('/' as u16),
                        b'b' => out.push('\u{8}' as u16),
                        b'f' => out.push('\u{c}' as u16),
                        b'n' => out.push('\n' as u16),
                        b'r' => out.push('\r' as u16),
                        b't' => out.push('\t' as u16),
                        b'u' => out.push(self.hex4()?),
                        other => return Err(format!("unknown escape \\{}", other as char)),
                    }
                }
                _ => {
                    let start = self.i - 1;
                    self.i += memchr::memchr2(b'"', b'\\', &self.b[self.i..])
                        .ok_or_else(|| String::from("unterminated string"))?;
                    let run = &self.text[start..self.i];
                    if out.is_empty() && self.b[self.i] == b'"' {
                        self.i += 1;
                        return Ok(run.into());
                    }
                    out.extend(run.encode_utf16());
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u16, String> {
        let end = self.i + 4;
        let s = self
            .b
            .get(self.i..end)
            .ok_or_else(|| String::from("truncated \\u escape"))?;
        let s = std::str::from_utf8(s).map_err(|e| e.to_string())?;
        let v = u16::from_str_radix(s, 16).map_err(|e| e.to_string())?;
        self.i = end;
        Ok(v)
    }

    fn skip_value(&mut self) -> Result<(), String> {
        self.ws();
        match self.b.get(self.i) {
            Some(b'"') => {
                self.string()?;
                Ok(())
            }
            Some(b'[') | Some(b'{') => {
                let (open, close) = if self.b[self.i] == b'[' {
                    (b'[', b']')
                } else {
                    (b'{', b'}')
                };
                let mut depth = 0usize;
                while let Some(&c) = self.b.get(self.i) {
                    match c {
                        b'"' => {
                            self.string()?;
                            continue;
                        }
                        c if c == open => depth += 1,
                        c if c == close => {
                            depth -= 1;
                            self.i += 1;
                            if depth == 0 {
                                return Ok(());
                            }
                            continue;
                        }
                        _ => {}
                    }
                    self.i += 1;
                }
                Err(String::from("unterminated array or object"))
            }
            Some(_) => {
                while let Some(&c) = self.b.get(self.i) {
                    if c == b',' || c == b'}' || c == b']' {
                        break;
                    }
                    self.i += 1;
                }
                Ok(())
            }
            None => Err(String::from("value expected")),
        }
    }
}

pub fn seal(p: &dyn SecretProvider, json: &str) -> Result<Vec<u8>, String> {
    let body = p.protect(json.as_bytes())?;
    let mut out = Vec::with_capacity(HEADER_LEN + body.len());
    out.extend_from_slice(MAGIC);
    out.push(FORMAT_VERSION);
    out.push(p.id());
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn unseal(p: &dyn SecretProvider, bytes: &[u8]) -> Result<String, String> {
    if bytes.len() < HEADER_LEN || &bytes[..6] != MAGIC {
        return Err(format!("not a {SEALED_NAME} file (bad magic)"));
    }
    if bytes[6] == CHUNKED && bytes[7] == p.id() {
        return unseal_chunks(p, &bytes[HEADER_LEN..]);
    }
    if bytes[6] != FORMAT_VERSION {
        return Err(format!(
            "storage file format version {} — this build writes version {FORMAT_VERSION}",
            bytes[6]
        ));
    }
    if bytes[7] != p.id() {
        return Err(format!(
            "this file was sealed by provider {} and this build has {} ({})",
            bytes[7],
            p.id(),
            p.name()
        ));
    }
    let plain = p.unprotect(&bytes[HEADER_LEN..])?;
    String::from_utf8(plain).map_err(|e| format!("decrypted bytes are not UTF-8: {e}"))
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic(path, |f| f.write_all(bytes))
}

fn atomic(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let save = || {
        let mut f = std::fs::File::create(&tmp)?;
        write(&mut f)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    };
    match save() {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

const CHUNKED: u8 = 2;
const CHUNK: usize = 256 << 10;

/// Writes the version 1 JSON format, escaping unpaired UTF-16 code units.
pub fn encode_utf16(entries: &[StorageEntry]) -> String {
    let mut bytes = Vec::new();
    write_entries(&mut bytes, entries).expect("writing to a Vec");
    String::from_utf8(bytes).expect("JSON is UTF-8")
}

fn write_entries(out: &mut dyn Write, entries: &[StorageEntry]) -> std::io::Result<()> {
    out.write_all(br#"{"format":"vue-native/storage","version":1,"entries":["#)?;
    let mut buf = String::new();
    for (i, (key, value)) in entries.iter().enumerate() {
        if i != 0 {
            out.write_all(b",")?;
        }
        out.write_all(b"[")?;
        write_units(out, &mut buf, key)?;
        out.write_all(b",")?;
        write_units(out, &mut buf, value)?;
        out.write_all(b"]")?;
    }
    out.write_all(b"]}\n")?;
    out.flush()
}

fn write_units(out: &mut dyn Write, buf: &mut String, s: &StorageString) -> std::io::Result<()> {
    buf.push('"');
    for unit in char::decode_utf16(s.units().iter().copied()) {
        match unit {
            Ok(c) => push_json_char(buf, c),
            Err(e) => write!(buf, "\\u{:04x}", e.unpaired_surrogate()).unwrap(),
        }
        if buf.len() >= 8192 {
            out.write_all(buf.as_bytes())?;
            buf.clear();
        }
    }
    buf.push('"');
    out.write_all(buf.as_bytes())?;
    buf.clear();
    Ok(())
}

pub(crate) fn write_partition(
    folder: &Path,
    encrypted: bool,
    entries: &[StorageEntry],
) -> Result<(), String> {
    use std::io::{BufWriter, Error};
    let path = if encrypted {
        sealed_path(folder)
    } else {
        plain_path(folder)
    };
    let encode = |out: &mut dyn Write| write_entries(out, entries);
    atomic(&path, |file| {
        if !encrypted {
            return encode(&mut BufWriter::with_capacity(CHUNK, file));
        }
        let provider =
            crate::crypt::provider().ok_or_else(|| Error::other("No encryption provider"))?;
        file.write_all(MAGIC)?;
        file.write_all(&[CHUNKED, provider.id()])?;
        let mut id = [0; 16];
        crate::crypt::random_bytes(&mut id).map_err(Error::other)?;
        let mut out = SealedWriter {
            file,
            provider,
            id,
            seq: 0,
            plain: Vec::with_capacity(CHUNK + 21),
        };
        encode(&mut out)?;
        out.emit(true)
    })
    .map_err(|e| format!("Could not write {}: {e}", path.display()))
}

// The protected stream id, sequence and final marker bind the chunks to one complete snapshot.
struct SealedWriter<'a> {
    file: &'a mut std::fs::File,
    provider: &'a dyn SecretProvider,
    id: [u8; 16],
    seq: u32,
    plain: Vec<u8>,
}
impl SealedWriter<'_> {
    fn emit(&mut self, last: bool) -> std::io::Result<()> {
        self.plain.extend_from_slice(&self.id);
        self.plain.extend_from_slice(&self.seq.to_le_bytes());
        self.plain.push(u8::from(last));
        let sealed = self
            .provider
            .protect(&self.plain)
            .map_err(std::io::Error::other)?;
        self.file.write_all(&(sealed.len() as u32).to_le_bytes())?;
        self.file.write_all(&sealed)?;
        self.seq += 1;
        self.plain.clear();
        Ok(())
    }
}
impl Write for SealedWriter<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if self.plain.len() == CHUNK {
            self.emit(false)?;
        }
        let n = b.len().min(CHUNK - self.plain.len());
        self.plain.extend_from_slice(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn unseal_chunks(p: &dyn SecretProvider, mut bytes: &[u8]) -> Result<String, String> {
    const BAD: &str = "Invalid sealed storage stream";
    let mut id = None;
    let mut out = Vec::new();
    for seq in 0u32.. {
        let (len, rest) = bytes.split_first_chunk::<4>().ok_or(BAD)?;
        let (sealed, next) = rest
            .split_at_checked(u32::from_le_bytes(*len) as usize)
            .ok_or(BAD)?;
        let plain = p.unprotect(sealed)?;
        let (data, meta) = plain.split_last_chunk::<21>().ok_or(BAD)?;
        let stream: [u8; 16] = meta[..16].try_into().unwrap();
        if *id.get_or_insert(stream) != stream
            || meta[16..20] != seq.to_le_bytes()
            || meta[20] != u8::from(next.is_empty())
            || data.len() > CHUNK
        {
            return Err(BAD.into());
        }
        out.extend_from_slice(data);
        if next.is_empty() {
            return String::from_utf8(out).map_err(|e| e.to_string());
        }
        bytes = next;
    }
    Err(BAD.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(entries: Vec<(String, String)>) {
        let text = encode(&entries);
        let back = decode(&text).unwrap_or_else(|e| panic!("{e}\n--- file ---\n{text}"));
        assert_eq!(back, entries);
    }

    #[test]
    fn an_empty_area_round_trips_and_is_still_valid_json_shaped() {
        let text = encode(&[]);
        assert!(text.contains("\"entries\": []"), "{text}");
        assert_eq!(decode(&text).unwrap(), Vec::<(String, String)>::new());
    }

    #[test]
    fn every_character_a_value_can_contain_survives() {
        round_trip(vec![
            ("quote\"key".into(), "back\\slash".into()),
            ("nl".into(), "line1\nline2\r\n".into()),
            ("tab".into(), "a\tb".into()),
            ("ctrl".into(), "\u{1}\u{1f}".into()),
            ("unicode".into(), "привет 😀 \u{fffd}".into()),
            ("empty".into(), String::new()),
            (String::new(), "empty key".into()),
            ("json".into(), r#"{"nested":["a","b"],"n":1}"#.into()),
        ]);
    }

    #[test]
    fn escaped_code_units_survive_as_keys_and_values() {
        let json = r#"{"version":1,"entries":[["\ud800","\ud800"],["\udc00","\udc00"],
            ["\udc00\ud800","\udc00\ud800"],["\ud800\udc00","\ud800\udc00"],
            ["\ud800\u0061","\ud800\u0061"],["\ufffd","\ufffd"],["after","after"]]}"#;
        let entries = decode_utf16(json).unwrap();
        let cases: &[&[u16]] = &[
            &[0xd800],
            &[0xdc00],
            &[0xdc00, 0xd800],
            &[0xd800, 0xdc00],
            &[0xd800, b'a' as u16],
            &[0xfffd],
        ];
        assert_eq!(entries.last(), Some(&("after".into(), "after".into())));
        assert_eq!(entries.len(), cases.len() + 1);
        for ((key, value), expected) in entries.iter().zip(cases) {
            assert_eq!(key.units(), *expected);
            assert_eq!(value.units(), *expected);
        }
        assert_eq!(decode_utf16(&encode_utf16(&entries)).unwrap(), entries);
    }

    #[test]
    fn long_utf8_runs_end_at_escapes_and_quotes() {
        let run = "漢😀".repeat(4096);
        round_trip(vec![(run.clone(), format!("{run}\"{run}\\{run}\n{run}"))]);
        let truncated = format!(r#"{{"entries":[["k","{run}"#);
        assert!(decode(&truncated).is_err());
    }

    #[test]
    fn an_unknown_member_is_skipped_rather_than_fatal() {
        let text = r#"{"format":"vue-native/storage","version":1,
            "writtenBy":{"app":"hello","pid":123},"tags":[1,2,3],"encrypted":false,
            "entries":[["k","v"]]}"#;
        assert_eq!(
            decode(text).unwrap(),
            vec![("k".to_string(), "v".to_string())]
        );
    }

    #[test]
    fn entries_may_come_before_other_members() {
        let text = r#"{"entries":[["a","1"]],"version":1}"#;
        assert_eq!(
            decode(text).unwrap(),
            vec![("a".to_string(), "1".to_string())]
        );
    }

    #[test]
    fn a_truncated_or_foreign_file_is_an_error_not_an_empty_area() {
        for bad in [
            "",
            "{",
            "{\"entries\":",
            "{\"entries\":[[\"a\"]]}",
            "{\"entries\":[[\"a\",\"b\"}]}",
            "{\"version\":1}",
            "not json at all",
        ] {
            assert!(decode(bad).is_err(), "{bad:?} must not parse");
        }
    }

    #[test]
    fn escapes_this_module_never_writes_are_still_read() {
        let text = r#"{"entries":[["a\/b","Aé😀"]]}"#;
        assert_eq!(
            decode(text).unwrap(),
            vec![("a/b".to_string(), "Aé😀".to_string())]
        );
    }

    #[test]
    fn write_atomic_replaces_an_existing_file_and_leaves_no_scratch_behind() {
        let dir = std::env::temp_dir().join(format!("sk-storage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("area.json");
        write_atomic(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        write_atomic(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "scratch files left behind: {leftovers:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn escaped_partition_chunks_require_a_complete_ordered_stream() {
        let p = crate::crypt::provider().unwrap();
        let dir = std::env::temp_dir().join(format!("sk-storage-chunks-{}", std::process::id()));
        let value = "\u{1}".repeat(128 << 10);
        write_partition(&dir, true, &[("key".into(), value.as_str().into())]).unwrap();
        let sealed = std::fs::read(sealed_path(&dir)).unwrap();
        assert_eq!(
            decode(&unseal(p, &sealed).unwrap()).unwrap(),
            [("key".to_string(), value)]
        );
        let first = HEADER_LEN
            + 4
            + u32::from_le_bytes(sealed[HEADER_LEN..HEADER_LEN + 4].try_into().unwrap()) as usize;
        assert!(unseal(p, &sealed[..first]).is_err());
        let mut missing = sealed.clone();
        missing.drain(HEADER_LEN..first);
        assert!(unseal(p, &missing).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn a_sealed_file_carries_a_header_and_does_not_contain_the_plaintext() {
        let p = crate::crypt::provider().unwrap();
        let json = encode(&[("token".into(), "hunter2".into())]);
        let sealed = seal(p, &json).unwrap();
        assert_eq!(&sealed[..6], MAGIC);
        assert_eq!(sealed[6], FORMAT_VERSION);
        assert_eq!(sealed[7], p.id());
        for needle in [
            b"hunter2".as_slice(),
            b"token".as_slice(),
            b"entries".as_slice(),
        ] {
            assert!(
                !sealed.windows(needle.len()).any(|w| w == needle),
                "{:?} is legible in the sealed file",
                std::str::from_utf8(needle).unwrap()
            );
        }
        assert_eq!(unseal(p, &sealed).unwrap(), json);
        assert_eq!(
            decode(&unseal(p, &sealed).unwrap()).unwrap(),
            vec![("token".to_string(), "hunter2".to_string())]
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn unsealing_something_that_is_not_ours_is_refused() {
        let p = crate::crypt::provider().unwrap();
        assert!(unseal(p, b"").is_err());
        assert!(unseal(p, b"not-a-sealed-file").is_err());
        let mut wrong_version = seal(p, "{}").unwrap();
        wrong_version[6] = 9;
        assert!(unseal(p, &wrong_version).is_err());
        let mut wrong_provider = seal(p, "{}").unwrap();
        wrong_provider[7] = 7;
        assert!(unseal(p, &wrong_provider).is_err());
    }
}
