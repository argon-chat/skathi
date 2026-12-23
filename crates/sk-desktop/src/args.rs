//! The one argv parser: everything that reads this process's command line uses it, never `std::env::args()`.
//!
//! ```text
//!   <exe> [host flags…] [--] [app args…]
//!   <exe> [--sk-dist <slot>] --sk-protocol-launch -- <url, verbatim>
//! ```
//!
//! Host flags are only a leading run: `app.exe report.txt --devtools` passes two app arguments.
//! A protocol launch honours only `--sk-dist` and takes the URL from the raw command line
//! byte-exact, so a URL such as `myapp://x" --devtools "y` cannot inject host flags
//! (Electron CVE-2018-1000006 class).

use std::sync::OnceLock;

pub const PROTOCOL_LAUNCH: &str = "--sk-protocol-launch";
/// Written into protocol registrations by older builds; still accepted when parsing.
pub const LEGACY_PROTOCOL_LAUNCH: &str = "--vn-protocol-launch";
const ADAPTER: &str = "--sk-adapter";
pub(crate) const TOAST_ACTIVATION: &str = "--sk-toast-activation";

fn is_protocol_launch(a: &str) -> bool {
    a == PROTOCOL_LAUNCH || a == LEGACY_PROTOCOL_LAUNCH
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HostFlags {
    pub devtools: bool,
    pub toast_activation: bool,
    pub target: Option<String>,
    /// `--recording <file>`: a saved Performance recording for the inspector to open.
    pub recording: Option<String>,
    pub window: Option<String>,
    pub parent: Option<String>,
    pub devtools_open_ns: Option<u64>,
    /// `--sk-dist <slot>`: the dev dist slot; a browser-started process has no `SK_DIST`.
    pub sk_dist: Option<String>,
    /// `--sk-adapter <index|name>` or `--sk-adapter=…`: the GPU to draw with.
    pub adapter: Option<String>,
    /// `--sk-unregister-protocols`: remove this app's protocol keys and exit.
    pub unregister_protocols: bool,
    /// `--sk-host-info`: `sk build`'s host check (bare hosts only).
    pub host_info: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Args {
    pub exe: String,
    pub host: HostFlags,
    pub protocol_launch: bool,
    pub url: Option<String>,
    pub app_args: Vec<String>,
    pub argv: Vec<String>,
    pub ignored: Vec<String>,
}

const VALUE_FLAGS: &[&str] = &[
    "--target",
    "--recording",
    "--window",
    "--parent",
    "--devtools-open-ns",
    "--sk-dist",
    ADAPTER,
];
const BARE_FLAGS: &[&str] = &["--devtools", "--sk-unregister-protocols", "--sk-host-info"];

fn is_host_flag(a: &str) -> bool {
    VALUE_FLAGS.contains(&a) || BARE_FLAGS.contains(&a) || is_protocol_launch(a)
}

/// Parses `argv` (argv[0] included). `raw` is the unsplit command line, used only to recover a protocol URL.
pub fn parse(argv: &[String], raw: Option<&str>) -> Args {
    let mut out = Args {
        exe: argv.first().cloned().unwrap_or_default(),
        ..Args::default()
    };
    let mut seen: Vec<(String, Option<String>)> = Vec::new();
    let mut i = 1;
    let mut protocol_at: Option<usize> = None;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "--" {
            i += 1;
            break;
        }
        if is_protocol_launch(a) {
            protocol_at = Some(i);
            break;
        }
        if let Some(value) = a.strip_prefix(ADAPTER).and_then(|a| a.strip_prefix('=')) {
            seen.push((ADAPTER.to_string(), Some(value.to_string())));
            i += 1;
            continue;
        }
        if !is_host_flag(a) {
            break;
        }
        if VALUE_FLAGS.contains(&a) {
            let value = argv.get(i + 1).filter(|v| !v.starts_with("--")).cloned();
            if value.is_some() {
                i += 1;
            }
            seen.push((a.to_string(), value));
        } else {
            seen.push((a.to_string(), None));
        }
        i += 1;
    }

    if let Some(p) = protocol_at {
        out.protocol_launch = true;
        for (flag, value) in seen {
            if flag == "--sk-dist" {
                out.host.sk_dist = value;
            } else {
                out.ignored.push(flag);
            }
        }
        out.url = raw
            .and_then(|r| url_from_raw(r, p))
            .or_else(|| url_from_argv(argv, p))
            .filter(|u| !u.is_empty());
        out.argv = std::iter::once(out.exe.clone())
            .chain(out.url.clone())
            .collect();
        return out;
    }

    for (flag, value) in seen {
        match flag.as_str() {
            "--devtools" => out.host.devtools = true,
            "--target" => out.host.target = value,
            "--recording" => out.host.recording = value,
            "--window" => out.host.window = value,
            "--parent" => out.host.parent = value,
            "--devtools-open-ns" => out.host.devtools_open_ns = value.and_then(|v| v.parse().ok()),
            "--sk-dist" => out.host.sk_dist = value,
            ADAPTER => out.host.adapter = value,
            "--sk-unregister-protocols" => out.host.unregister_protocols = true,
            "--sk-host-info" => out.host.host_info = true,
            _ => {}
        }
    }
    out.app_args = argv.get(i..).map(<[String]>::to_vec).unwrap_or_default();

    let mut j = 1;
    out.argv.push(out.exe.clone());
    while j < argv.len() {
        let a = argv[j].as_str();
        if j < i && a.starts_with("--sk-") {
            if VALUE_FLAGS.contains(&a) && argv.get(j + 1).is_some_and(|v| !v.starts_with("--")) {
                j += 1;
            }
            j += 1;
            continue;
        }
        out.argv.push(argv[j].clone());
        j += 1;
    }
    out
}

fn url_from_argv(argv: &[String], marker: usize) -> Option<String> {
    let mut k = marker + 1;
    if argv.get(k).map(String::as_str) == Some("--") {
        k += 1;
    }
    let rest = argv.get(k..)?;
    if rest.is_empty() {
        return None;
    }
    Some(rest.join(" "))
}

fn url_from_raw(raw: &str, marker: usize) -> Option<String> {
    let tokens = split_command_line(raw);
    if !tokens
        .get(marker)
        .is_some_and(|t| is_protocol_launch(&t.text))
    {
        return None;
    }
    let mut k = marker + 1;
    if tokens.get(k).map(|t| t.text.as_str()) == Some("--") {
        k += 1;
    }
    let start = tokens.get(k)?.start;
    let rest = raw[start..].trim_end_matches([' ', '\t', '\r', '\n']);
    Some(strip_one_quote_pair(rest).to_string())
}

fn strip_one_quote_pair(s: &str) -> &str {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub text: String,
    pub start: usize,
}

/// Splits a Windows command line exactly as the C runtime does, keeping each argument's byte offset.
pub fn split_command_line(raw: &str) -> Vec<Token> {
    let b = raw.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let is_ws = |c: u8| c == b' ' || c == b'\t';

    let start = i;
    let mut text = Vec::new();
    if b.first() == Some(&b'"') {
        i += 1;
        while i < b.len() && b[i] != b'"' {
            text.push(b[i]);
            i += 1;
        }
        if i < b.len() {
            i += 1;
        }
        while i < b.len() && !is_ws(b[i]) {
            text.push(b[i]);
            i += 1;
        }
    } else {
        while i < b.len() && !is_ws(b[i]) {
            text.push(b[i]);
            i += 1;
        }
    }
    if !raw.is_empty() {
        out.push(Token {
            text: String::from_utf8_lossy(&text).into_owned(),
            start,
        });
    }

    loop {
        while i < b.len() && is_ws(b[i]) {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = i;
        let mut text: Vec<u8> = Vec::new();
        let mut in_quotes = false;
        while i < b.len() {
            let c = b[i];
            if c == b'\\' {
                let mut n = 0;
                while i < b.len() && b[i] == b'\\' {
                    n += 1;
                    i += 1;
                }
                if i < b.len() && b[i] == b'"' {
                    text.extend(std::iter::repeat_n(b'\\', n / 2));
                    if n % 2 == 1 {
                        text.push(b'"');
                        i += 1;
                    }
                } else {
                    text.extend(std::iter::repeat_n(b'\\', n));
                }
                continue;
            }
            if c == b'"' {
                if in_quotes && b.get(i + 1) == Some(&b'"') {
                    text.push(b'"');
                    i += 2;
                    continue;
                }
                in_quotes = !in_quotes;
                i += 1;
                continue;
            }
            if is_ws(c) && !in_quotes {
                break;
            }
            text.push(c);
            i += 1;
        }
        out.push(Token {
            text: String::from_utf8_lossy(&text).into_owned(),
            start,
        });
    }
    out
}

pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    quote_always(arg)
}

pub fn quote_always(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

static ARGS: OnceLock<Args> = OnceLock::new();

pub fn set_embedded(exe: String, app_args: Vec<String>) -> bool {
    let mut argv = vec![exe.clone()];
    argv.extend(app_args.iter().cloned());
    ARGS.set(Args {
        exe,
        host: HostFlags {
            toast_activation: process_toast_activation(),
            ..HostFlags::default()
        },
        app_args,
        argv,
        ..Args::default()
    })
    .is_ok()
}

pub fn process() -> &'static Args {
    ARGS.get_or_init(|| {
        let argv: Vec<String> = std::env::args_os()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        parse_process(
            &argv,
            raw_command_line().as_deref(),
            process_toast_activation(),
        )
    })
}

fn parse_process(argv: &[String], raw: Option<&str>, toast_activation: bool) -> Args {
    if !toast_activation {
        return parse(argv, raw);
    }
    let exe = argv.first().cloned().unwrap_or_default();
    Args {
        argv: vec![exe.clone()],
        exe,
        host: HostFlags {
            toast_activation: true,
            ..HostFlags::default()
        },
        ..Args::default()
    }
}

#[cfg(any(windows, test))]
pub(crate) fn is_toast_activation(argv: &[String]) -> bool {
    match argv {
        [_, marker] => marker == TOAST_ACTIVATION,
        [_, marker, embedding] => {
            marker == TOAST_ACTIVATION && embedding.eq_ignore_ascii_case("-Embedding")
        }
        _ => false,
    }
}

pub fn process_toast_activation() -> bool {
    #[cfg(windows)]
    {
        static TOAST: OnceLock<bool> = OnceLock::new();
        *TOAST.get_or_init(|| {
            sk_permissions::package::app_user_model_id().is_some()
                && is_toast_activation(
                    &std::env::args_os()
                        .map(|a| a.to_string_lossy().into_owned())
                        .collect::<Vec<_>>(),
                )
        })
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
pub fn raw_command_line() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCommandLineW() -> *const u16;
    }
    // SAFETY: the returned pointer is owned by the process and valid for its
    // lifetime; it is NUL-terminated.
    unsafe {
        let p = GetCommandLineW();
        if p.is_null() {
            return None;
        }
        let mut n = 0usize;
        while *p.add(n) != 0 {
            n += 1;
        }
        Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)))
    }
}

#[cfg(not(windows))]
pub fn raw_command_line() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    fn both(raw: &str) -> Args {
        let argv: Vec<String> = split_command_line(raw)
            .into_iter()
            .map(|t| t.text)
            .collect();
        parse(&argv, Some(raw))
    }

    #[test]
    fn an_inspector_opens_a_recording_without_a_target() {
        let a = parse(
            &v(&["sk-app", "--devtools", "--recording", "a b.json"]),
            None,
        );
        assert_eq!(a.host.recording.as_deref(), Some("a b.json"));
        assert!(a.host.target.is_none());
    }

    #[test]
    fn the_inspector_command_line_still_parses() {
        let a = parse(
            &v(&[
                "sk-app.exe",
                "--devtools",
                "--target",
                "C:\\slot",
                "--parent",
                "42",
                "--devtools-open-ns",
                "12345678901234567",
                "--window",
                "7",
            ]),
            None,
        );
        assert!(a.host.devtools);
        assert_eq!(a.host.target.as_deref(), Some("C:\\slot"));
        assert_eq!(a.host.parent.as_deref(), Some("42"));
        assert_eq!(a.host.devtools_open_ns, Some(12345678901234567));
        assert_eq!(a.host.window.as_deref(), Some("7"));
        assert!(a.app_args.is_empty());
    }

    #[test]
    fn devtools_after_an_app_argument_is_data() {
        let a = parse(&v(&["app.exe", "report.txt", "--devtools"]), None);
        assert!(!a.host.devtools);
        assert_eq!(a.app_args, v(&["report.txt", "--devtools"]));
        assert_eq!(a.argv, v(&["app.exe", "report.txt", "--devtools"]));
    }

    #[test]
    fn devtools_after_a_double_dash_is_data() {
        let a = parse(&v(&["app.exe", "--", "--devtools", "--target", "x"]), None);
        assert!(!a.host.devtools);
        assert_eq!(a.host.target, None);
        assert_eq!(a.app_args, v(&["--devtools", "--target", "x"]));
    }

    #[test]
    fn an_unknown_leading_flag_ends_the_host_run() {
        let a = parse(&v(&["app.exe", "--verbose", "--devtools"]), None);
        assert!(!a.host.devtools);
        assert_eq!(a.app_args, v(&["--verbose", "--devtools"]));
    }

    #[test]
    fn a_value_flag_does_not_swallow_the_next_flag() {
        let a = parse(
            &v(&["app.exe", "--devtools", "--target", "--parent", "9"]),
            None,
        );
        assert!(a.host.devtools);
        assert_eq!(a.host.target, None);
        assert_eq!(a.host.parent.as_deref(), Some("9"));
    }

    #[test]
    fn sk_internals_are_not_part_of_app_argv() {
        let a = parse(&v(&["app.exe", "--sk-dist", "C:\\s", "notes.md"]), None);
        assert_eq!(a.host.sk_dist.as_deref(), Some("C:\\s"));
        assert_eq!(a.app_args, v(&["notes.md"]));
        assert_eq!(a.argv, v(&["app.exe", "notes.md"]));
        for flag in [
            &["--sk-adapter", "RTX 5070"][..],
            &["--sk-adapter=RTX 5070"],
        ] {
            let args = [&["app.exe"], flag, &["notes.md"]].concat();
            let c = parse(&v(&args), None);
            assert_eq!(c.host.adapter.as_deref(), Some("RTX 5070"));
            assert_eq!(c.argv, v(&["app.exe", "notes.md"]));
        }
        let b = parse(&v(&["app.exe", "--", "--sk-dist", "x"]), None);
        assert_eq!(b.argv, v(&["app.exe", "--", "--sk-dist", "x"]));
        assert_eq!(b.host.sk_dist, None);
    }

    #[test]
    fn a_packaged_toast_launch_keeps_the_broker_arguments_private() {
        for argv in [
            v(&["app.exe", TOAST_ACTIVATION]),
            v(&["app.exe", TOAST_ACTIVATION, "-Embedding"]),
        ] {
            assert!(is_toast_activation(&argv));
            let broker = parse_process(&argv, None, true);
            assert!(broker.host.toast_activation);
            assert_eq!(broker.argv, v(&["app.exe"]));
            assert!(broker.app_args.is_empty());

            let loose = parse_process(&argv, None, false);
            assert!(!loose.host.toast_activation);
            assert_eq!(loose.argv, argv);
        }
        assert!(!is_toast_activation(&v(&[
            "app.exe",
            "--",
            TOAST_ACTIVATION
        ])));
        assert!(!is_toast_activation(&v(&[
            "app.exe",
            TOAST_ACTIVATION,
            "document"
        ])));
    }

    #[test]
    fn a_protocol_launch_recovers_the_url_byte_exact() {
        let a = both(
            r#""C:\Program Files\Hello\Hello.exe" --sk-protocol-launch -- "myapp://a?b="c d"""#,
        );
        assert!(a.protocol_launch);
        assert_eq!(a.url.as_deref(), Some(r#"myapp://a?b="c d""#));
        assert!(a.app_args.is_empty());
        assert_eq!(
            a.argv,
            v(&[
                "C:\\Program Files\\Hello\\Hello.exe",
                r#"myapp://a?b="c d""#
            ])
        );
    }

    #[test]
    fn the_legacy_protocol_flag_still_parses() {
        for flag in [PROTOCOL_LAUNCH, LEGACY_PROTOCOL_LAUNCH] {
            let a = both(&format!(
                r#""C:\h.exe" --sk-dist "D:\s" {flag} -- "myapp://x?y=1""#
            ));
            assert!(a.protocol_launch, "{flag}");
            assert_eq!(a.url.as_deref(), Some("myapp://x?y=1"), "{flag}");
            assert_eq!(a.host.sk_dist.as_deref(), Some("D:\\s"), "{flag}");
            let b = parse(&v(&["h.exe", flag, "--", "myapp://a"]), None);
            assert_eq!(b.url.as_deref(), Some("myapp://a"), "{flag}");
        }
    }

    #[test]
    fn an_injected_devtools_inside_the_url_flips_nothing() {
        let url = r#"myapp://x" --devtools --target "C:\evil"#;
        let a = both(&format!(r#""C:\h.exe" --sk-protocol-launch -- "{url}""#));
        assert!(!a.host.devtools);
        assert_eq!(a.host.target, None);
        assert_eq!(a.url.as_deref(), Some(url));
        assert!(a.ignored.is_empty());
    }

    #[test]
    fn host_flags_in_front_of_the_marker_are_ignored_except_sk_dist() {
        let a = both(
            r#""C:\h.exe" --devtools --sk-dist "D:\dev slot" --target x --sk-protocol-launch -- "myapp://y""#,
        );
        assert!(a.protocol_launch);
        assert!(!a.host.devtools);
        assert_eq!(a.host.target, None);
        assert_eq!(a.host.sk_dist.as_deref(), Some("D:\\dev slot"));
        assert_eq!(a.ignored, v(&["--devtools", "--target"]));
        assert_eq!(a.url.as_deref(), Some("myapp://y"));
    }

    #[test]
    fn without_the_raw_line_the_url_is_rejoined() {
        let a = parse(
            &v(&["h.exe", "--sk-protocol-launch", "--", "myapp://a", "b"]),
            None,
        );
        assert_eq!(a.url.as_deref(), Some("myapp://a b"));
    }

    #[test]
    fn a_protocol_launch_with_no_url_has_none() {
        let a = both(r#""C:\h.exe" --sk-protocol-launch --"#);
        assert!(a.protocol_launch);
        assert_eq!(a.url, None);
        assert_eq!(a.argv, v(&["C:\\h.exe"]));
    }

    #[test]
    fn the_tokenizer_follows_the_c_runtime_rules() {
        let t = |raw: &str| -> Vec<String> {
            split_command_line(raw)
                .into_iter()
                .map(|t| t.text)
                .collect()
        };
        assert_eq!(
            t(r#""C:\a b\x.exe" one "two three""#),
            v(&["C:\\a b\\x.exe", "one", "two three"])
        );
        assert_eq!(t(r#"C:\x\y.exe a"#), v(&["C:\\x\\y.exe", "a"]));
        assert_eq!(t(r#"x "a\\" b"#), v(&["x", "a\\", "b"]));
        assert_eq!(t(r#"x a\"b"#), v(&["x", "a\"b"]));
        assert_eq!(t(r#"x a\\b"#), v(&["x", "a\\\\b"]));
        assert_eq!(t(r#"x "a""b""#), v(&["x", "a\"b"]));
        let toks = split_command_line("x   a\tb");
        assert_eq!(
            toks.iter().map(|t| t.start).collect::<Vec<_>>(),
            vec![0, 4, 6]
        );
    }

    #[test]
    fn quote_arg_round_trips_through_the_tokenizer() {
        for arg in [
            "plain",
            "with space",
            "C:\\dir with space\\",
            "a\"b",
            "",
            "trail\\",
            "x\\\"y",
            "\t",
        ] {
            let raw = format!("exe {}", quote_arg(arg));
            let toks = split_command_line(&raw);
            assert_eq!(toks.len(), 2, "{raw}");
            assert_eq!(toks[1].text, arg, "{raw}");
        }
    }
}
