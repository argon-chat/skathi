//! What a message may not carry out of the machine: file paths, which name the user and their files.

pub fn homes() -> Vec<String> {
    let Some(home) = std::env::home_dir().filter(|h| h.is_absolute()) else {
        return Vec::new();
    };
    let home = home.to_string_lossy();
    let home = home.trim_end_matches(['/', '\\']);
    if home.len() < 2 {
        return Vec::new();
    }
    let mut homes = vec![home.to_string()];
    if cfg!(windows) {
        homes.push(home.replace('\\', "/"));
    }
    homes
}

fn starts_path(rest: &[u8], before: Option<u8>) -> bool {
    let boundary = before.is_none_or(|b| {
        !b.is_ascii_alphanumeric() && !matches!(b, b'/' | b'\\' | b':' | b'.' | b'<')
    });
    if !boundary {
        return false;
    }
    match rest {
        [drive, b':', b'\\' | b'/', ..] => drive.is_ascii_alphabetic(),
        [b'\\', b'\\', next, ..] => !next.is_ascii_whitespace(),
        [b'/', next, more @ ..] => {
            (next.is_ascii_alphanumeric() || matches!(next, b'.' | b'_'))
                && more
                    .iter()
                    .take_while(|b| !b.is_ascii_whitespace())
                    .any(|&b| b == b'/')
        }
        _ => false,
    }
}

const FILE_URL: &[u8] = b"file://";

fn end_of_path(bytes: &[u8], at: usize, before: Option<u8>) -> usize {
    let quote = before.filter(|b| matches!(b, b'"' | b'\'' | b'`'));
    bytes[at..]
        .iter()
        .position(|&b| match quote {
            Some(q) => b == q || b == b'\n',
            None => b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b')' | b',' | b';'),
        })
        .map_or(bytes.len(), |n| at + n)
}

/// Passes `text` to `put` with every absolute path in it as `<path>` and each of `homes` as `~`.
pub fn write(text: &str, homes: &[String], put: &mut dyn FnMut(&str)) {
    let bytes = text.as_bytes();
    let (mut kept, mut at) = (0, 0);
    while at < bytes.len() {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        if bytes[at..].starts_with(FILE_URL) {
            at += FILE_URL.len();
            put(&text[kept..at]);
            put("<path>");
            at = end_of_path(bytes, at, before);
            kept = at;
            continue;
        }
        if starts_path(&bytes[at..], before) {
            let end = end_of_path(bytes, at, before);
            put(&text[kept..at]);
            put("<path>");
            (kept, at) = (end, end);
            continue;
        }
        let home = homes.iter().find(|h| {
            bytes
                .get(at..at + h.len())
                .is_some_and(|t| t.eq_ignore_ascii_case(h.as_bytes()))
        });
        if let Some(home) = home {
            put(&text[kept..at]);
            put("~");
            at += home.len();
            kept = at;
            continue;
        }
        at += 1;
    }
    put(&text[kept..]);
}

/// The source file of a panic, without the folders of the machine that built it.
pub fn source(file: &str) -> &str {
    let absolute = file.starts_with(['/', '\\']) || file.as_bytes().get(1) == Some(&b':');
    if !absolute || file.starts_with("/rustc/") {
        return file;
    }
    for marker in [
        "/registry/src/",
        "\\registry\\src\\",
        "/git/checkouts/",
        "\\git\\checkouts\\",
    ] {
        if let Some(at) = file.find(marker) {
            let rest = &file[at + marker.len()..];
            return rest
                .find(['/', '\\'])
                .map_or(rest, |index| &rest[index + 1..]);
        }
    }
    let crate_dir = file
        .rfind("/src/")
        .or_else(|| file.rfind("\\src\\"))
        .and_then(|at| file[..at].rfind(['/', '\\']));
    match crate_dir.or_else(|| file.rfind(['/', '\\'])) {
        Some(at) => &file[at + 1..],
        None => file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redacted(text: &str) -> String {
        let mut out = String::new();
        write(text, &["C:\\Users\\Ann B".into()], &mut |s| out.push_str(s));
        out
    }

    #[test]
    fn no_absolute_path_of_a_message_survives() {
        for (text, expected) in [
            (
                r#"open "C:\Users\Ann B\my file.txt": denied"#,
                r#"open "<path>": denied"#,
            ),
            (r"open D:\data\x.db: denied", "open <path> denied"),
            (r"at \\server\share\x now", "at <path> now"),
            (
                "read /home/ann/x.txt (os error 2)",
                "read <path> (os error 2)",
            ),
            ("in 'C:/a b/c' twice /var/x/y", "in '<path>' twice <path>"),
            ("f@file:///home/ann/x.js:2:1", "f@file://<path>"),
            ("under C:\\Users\\Ann B", "under <path> B"),
        ] {
            assert_eq!(redacted(text), expected, "{text}");
        }
    }

    #[test]
    fn what_only_looks_like_a_path_stays() {
        for text in [
            "left: 1/2, right: 3",
            "https://example.com/a/b failed",
            "crates/sk-tree/src/lib.rs:12:5",
            "expected `/`",
            "ratio 3 / 4 / 5",
            "std::fmt::Error: x",
        ] {
            assert_eq!(redacted(text), text);
        }
    }

    #[test]
    fn a_source_file_loses_the_build_machine() {
        for (file, expected) in [
            ("crates/sk-app/src/js.rs", "crates/sk-app/src/js.rs"),
            (
                "/rustc/abc/library/core/src/cell.rs",
                "/rustc/abc/library/core/src/cell.rs",
            ),
            (
                "/Users/ci/.cargo/registry/src/index.crates.io-1/image-0.25.1/src/lib.rs",
                "image-0.25.1/src/lib.rs",
            ),
            (
                r"C:\Users\ann\work\editor\src\main.rs",
                r"editor\src\main.rs",
            ),
            (r"C:\Users\ann\main.rs", "main.rs"),
        ] {
            assert_eq!(source(file), expected);
        }
    }
}
