//! `"permissions"` in sk.config.json: what the app's code may reach outside the sandbox of the web
//! platform. The list is checked here, before the system is asked for anything.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use crate::json::{self, Json};

#[derive(Default, Debug)]
pub(crate) struct Permissions {
    /// A library's name in `dlopen()` and where it is.
    pub ffi: Vec<(String, String)>,
    /// Whether a pointer may be made from a bare address.
    pub ffi_address: bool,
    /// The programs `skathi:process` may start.
    #[cfg_attr(not(feature = "process"), allow(dead_code))]
    pub process: Vec<ProcessEntry>,
    /// The paths `skathi:fs` may read, as listed: absolute or `$HOME`-style.
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub fs_read: Vec<String>,
    /// The paths `skathi:fs` may write, and read.
    #[cfg_attr(not(feature = "fs"), allow(dead_code))]
    pub fs_write: Vec<String>,
    /// The ports `skathi:serial` may open.
    #[cfg_attr(not(feature = "serial"), allow(dead_code))]
    pub serial: Vec<SerialRule>,
    /// What `$APP` stands for.
    pub app_dir: PathBuf,
}

/// `\\?\C:\x` is `C:\x`, and `\\?\UNC\host\share` is `\\host\share`; other paths stay.
#[cfg_attr(not(any(feature = "process", feature = "fs")), allow(dead_code))]
pub(crate) fn plain(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    let Some(s) = path.to_str() else { return path };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Windows file names compare without case.
#[cfg_attr(not(feature = "process"), allow(dead_code))]
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// The file itself: links followed, `.` and `..` gone, and on Windows the long name in the case
/// on disk, without trailing dots or spaces.
#[cfg_attr(not(any(feature = "process", feature = "fs")), allow(dead_code))]
pub(crate) fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    std::fs::canonicalize(path).map(plain)
}

fn strings(v: Option<&Json>) -> Vec<String> {
    v.and_then(Json::as_arr)
        .map(|list| {
            list.iter()
                .filter_map(|e| Some(e.as_str()?.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// A rule of `"permissions.serial"`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "serial"), allow(dead_code))]
pub(crate) enum SerialRule {
    /// A path or name, `*` standing for the rest of a name, or `"*"`.
    Port(String),
    Usb(SerialUsb),
}

/// The serial ports of a USB device, wherever it is plugged in: the vendor's id, and optionally
/// the product's, the device's serial number and the interface of a device with several ports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialUsb {
    pub vendor_id: u16,
    pub product_id: Option<u16>,
    /// Compared exactly, but without ASCII case on Windows, which reports serial numbers in
    /// capitals.
    pub serial_number: Option<String>,
    pub interface: Option<u8>,
}

impl SerialUsb {
    pub fn new(vendor_id: u16) -> SerialUsb {
        SerialUsb {
            vendor_id,
            product_id: None,
            serial_number: None,
            interface: None,
        }
    }

    pub fn product_id(mut self, id: u16) -> SerialUsb {
        self.product_id = Some(id);
        self
    }

    pub fn serial_number(mut self, serial: impl Into<String>) -> SerialUsb {
        self.serial_number = Some(serial.into());
        self
    }

    pub fn interface(mut self, number: u8) -> SerialUsb {
        self.interface = Some(number);
        self
    }
}

/// An id as the config writes it: four hex digits.
fn usb_id(v: &Json) -> Option<u16> {
    let s = v.as_str()?;
    if s.len() != 4 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(s, 16).ok()
}

/// A malformed rule allows nothing.
fn serial_rule(e: &Json) -> Option<SerialRule> {
    if let Some(s) = e.as_str() {
        return Some(SerialRule::Port(s.to_string()));
    }
    let only = |v: &Json, known: &[&str]| match v {
        Json::Obj(entries) => entries.iter().all(|(k, _)| known.contains(&k.as_str())),
        _ => false,
    };
    if !only(e, &["usb"]) {
        return None;
    }
    let usb = e.get("usb")?;
    if !only(usb, &["vendorId", "productId", "serialNumber", "interface"]) {
        return None;
    }
    let interface = |v: &Json| {
        let n = v.as_f64()?;
        (n.fract() == 0.0 && (0.0..=255.0).contains(&n)).then_some(n as u8)
    };
    let serial_number = |v: &Json| {
        let s = v.as_str()?;
        (!s.is_empty()).then(|| s.to_string())
    };
    Some(SerialRule::Usb(SerialUsb {
        vendor_id: usb_id(usb.get("vendorId")?)?,
        product_id: optional(usb.get("productId"), usb_id)?,
        serial_number: optional(usb.get("serialNumber"), serial_number)?,
        interface: optional(usb.get("interface"), interface)?,
    }))
}

/// `Some(None)` for a key left out, `None` for one that is malformed.
fn optional<T>(v: Option<&Json>, read: impl Fn(&Json) -> Option<T>) -> Option<Option<T>> {
    match v {
        None => Some(None),
        Some(v) => read(v).map(Some),
    }
}

/// The arguments a program of `"permissions.process"` may be started with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProcessArgs {
    /// None at all.
    #[default]
    None,
    /// Any.
    Any,
    /// Exactly these, one rule per position.
    Only(Vec<ProcessArg>),
}

/// The rule for one argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProcessArg {
    /// This string and no other.
    Is(String),
    /// A regular expression the whole argument matches (Rust `regex` syntax).
    Matches(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessEntry {
    pub name: String,
    pub path: String,
    pub args: ProcessArgs,
}

fn process_entry(e: &Json) -> Option<ProcessEntry> {
    let args = match e.get("args") {
        None | Some(Json::Bool(false)) => ProcessArgs::None,
        Some(Json::Bool(true)) => ProcessArgs::Any,
        Some(Json::Arr(list)) => ProcessArgs::Only(
            list.iter()
                .map(|rule| match rule {
                    Json::Str(s) => Some(ProcessArg::Is(s.clone())),
                    other => Some(ProcessArg::Matches(
                        other.get("pattern")?.as_str()?.to_string(),
                    )),
                })
                .collect::<Option<_>>()?,
        ),
        Some(_) => return None,
    };
    Some(ProcessEntry {
        name: e.get("name")?.as_str()?.to_string(),
        path: e.get("path")?.as_str()?.to_string(),
        args,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Library {
    File(PathBuf),
    /// A name the system's loader looks up in its own folders.
    System(String),
}

impl Permissions {
    pub fn parse(text: &str, app_dir: PathBuf) -> Permissions {
        let Some(v) = json::parse(text) else {
            return Permissions::default();
        };
        let entry = |e: &Json| {
            Some((
                e.get("name")?.as_str()?.to_string(),
                e.get("path")?.as_str()?.to_string(),
            ))
        };
        Permissions {
            ffi: v
                .get("ffi")
                .and_then(Json::as_arr)
                .map(|list| list.iter().filter_map(entry).collect())
                .unwrap_or_default(),
            ffi_address: v.get("ffiAddress").and_then(Json::as_bool) == Some(true),
            process: v
                .get("process")
                .and_then(Json::as_arr)
                .map(|list| list.iter().filter_map(process_entry).collect())
                .unwrap_or_default(),
            fs_read: strings(v.get("fs").and_then(|fs| fs.get("read"))),
            fs_write: strings(v.get("fs").and_then(|fs| fs.get("write"))),
            serial: v
                .get("serial")
                .and_then(Json::as_arr)
                .map(|list| list.iter().filter_map(serial_rule).collect())
                .unwrap_or_default(),
            app_dir,
        }
    }

    pub fn library(&self, name: &str) -> Result<Library, String> {
        let Some((_, path)) = self.ffi.iter().find(|(n, _)| n == name) else {
            let example = format!(
                r#""permissions": {{ "ffi": [{{ "name": "{name}", "path": "$APP/lib/{name}" }}] }}"#
            );
            return Err(if self.ffi.is_empty() {
                format!("skathi:ffi may load only the libraries sk.config.json lists, and it lists none; add {example}")
            } else {
                format!("the library \"{name}\" is not in \"permissions.ffi\" of sk.config.json; add {example}")
            });
        };
        locate(path, &self.app_dir)
            .ok_or_else(|| format!("\"permissions.ffi\": the path of \"{name}\", {path:?}, must be $APP/<a path inside the app> or $SYSTEM/<a library name>"))
    }
}

fn locate(path: &str, app_dir: &Path) -> Option<Library> {
    if let Some(name) = path.strip_prefix("$SYSTEM/") {
        let plain = !name.is_empty() && !name.contains(['/', '\\', ':']) && !name.starts_with('.');
        return plain.then(|| Library::System(system_name(name)));
    }
    let inside = Path::new(path.strip_prefix("$APP/")?);
    let stays = inside
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    if !stays || inside.file_name().is_none() {
        return None;
    }
    let candidates = candidates(&app_dir.join(inside));
    let found = candidates.iter().find(|c| c.is_file());
    Some(Library::File(found.unwrap_or(&candidates[0]).clone()))
}

const EXTENSION: &str = if cfg!(windows) {
    "dll"
} else if cfg!(target_vendor = "apple") {
    "dylib"
} else {
    "so"
};

fn system_name(name: &str) -> String {
    if cfg!(windows) && Path::new(name).extension().is_none() {
        format!("{name}.dll")
    } else {
        name.to_string()
    }
}

/// `lib/sqlite3` is `lib/sqlite3.dll` on Windows, and `lib/sqlite3.so` or `lib/libsqlite3.so` elsewhere.
fn candidates(path: &Path) -> Vec<PathBuf> {
    if path.extension().is_some() {
        return vec![path.to_path_buf()];
    }
    let mut out = vec![path.with_extension(EXTENSION)];
    if !cfg!(windows) {
        if let Some(file) = path.file_name().and_then(|f| f.to_str()) {
            out.push(path.with_file_name(format!("lib{file}.{EXTENSION}")));
        }
    }
    out
}

static CURRENT: OnceLock<Permissions> = OnceLock::new();

/// An embedded app has what its embedder allowed and nothing from the payload: the process is the embedder's.
pub(crate) fn current() -> &'static Permissions {
    CURRENT.get_or_init(|| {
        if crate::embed::active() {
            return crate::embed::permissions();
        }
        match crate::boot_mode::permissions() {
            Some((text, app_dir)) => Permissions::parse(&text, app_dir),
            None => Permissions::default(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(path: &str) -> Permissions {
        let text = format!(r#"{{"ffi":[{{"name":"db","path":"{path}"}}]}}"#);
        Permissions::parse(&text, std::env::temp_dir().join("sk-permissions-test"))
    }

    #[test]
    fn a_library_is_found_by_its_listed_name_only() {
        let p = allowed("$APP/lib/db");
        let expected = p.app_dir.join("lib").join(format!("db.{EXTENSION}"));
        assert_eq!(p.library("db"), Ok(Library::File(expected)));
        assert!(p.library("other").unwrap_err().contains("\"other\""));
        assert!(Permissions::default()
            .library("db")
            .unwrap_err()
            .contains("lists none"));
    }

    #[test]
    fn a_path_cannot_leave_the_app_or_name_a_folder_of_the_system() {
        for path in [
            "$APP/../db",
            "$APP//etc/db",
            "$APP/",
            "C:/Windows/db.dll",
            "db",
            "$SYSTEM/../db",
            "$SYSTEM/sub/db",
            "$SYSTEM/",
        ] {
            assert!(allowed(path).library("db").is_err(), "{path}");
        }
    }

    #[test]
    fn a_system_library_is_a_bare_name() {
        let expected = if cfg!(windows) {
            "user32.dll"
        } else {
            "user32"
        };
        assert_eq!(
            allowed("$SYSTEM/user32").library("db"),
            Ok(Library::System(expected.into()))
        );
    }

    #[test]
    fn a_process_entry_with_a_malformed_argument_rule_allows_nothing() {
        let p = Permissions::parse(
            r#"{"process":[
                {"name":"a","path":"$APP/a"},
                {"name":"b","path":"$APP/b","args":true},
                {"name":"c","path":"$APP/c","args":["status",{"pattern":"^-"}]},
                {"name":"d","path":"$APP/d","args":["x",{"regex":"y"}]},
                {"name":"e","path":"$APP/e","args":"any"}
            ]}"#,
            PathBuf::new(),
        );
        let args: Vec<_> = p
            .process
            .iter()
            .map(|e| (e.name.as_str(), &e.args))
            .collect();
        assert_eq!(
            args,
            [
                ("a", &ProcessArgs::None),
                ("b", &ProcessArgs::Any),
                (
                    "c",
                    &ProcessArgs::Only(vec![
                        ProcessArg::Is("status".into()),
                        ProcessArg::Matches("^-".into())
                    ])
                ),
            ]
        );
    }

    #[test]
    fn a_serial_rule_is_a_port_or_a_usb_device_and_a_malformed_one_allows_nothing() {
        let p = Permissions::parse(
            r#"{"serial":[
                "/dev/ttyUSB*",
                {"usb":{"vendorId":"0403","productId":"6001","serialNumber":"A50285BI","interface":1}},
                {"usb":{"vendorId":"1A86"}},
                {"usb":{"vendorId":"403"}},
                {"usb":{"vendorId":"+403"}},
                {"usb":{"vendorId":"0403","productId":6001}},
                {"usb":{"vendorId":"0403","interface":1.5}},
                {"usb":{"vendorId":"0403","interface":256}},
                {"usb":{"productId":"6001"}},
                {"usb":{"vendorId":"0403","serialNumber":""}},
                {"usb":{"vendorId":"0403","serial":"A50285BI"}},
                {"usb":{"vendorId":"0403"},"linux":"/dev/ttyS0"},
                {"linux":"/dev/ttyS0"}
            ]}"#,
            PathBuf::new(),
        );
        assert_eq!(
            p.serial,
            [
                SerialRule::Port("/dev/ttyUSB*".into()),
                SerialRule::Usb(
                    SerialUsb::new(0x0403)
                        .product_id(0x6001)
                        .serial_number("A50285BI")
                        .interface(1)
                ),
                SerialRule::Usb(SerialUsb::new(0x1a86)),
            ]
        );
    }

    #[test]
    fn making_pointers_from_addresses_is_its_own_permission() {
        assert!(!allowed("$APP/db").ffi_address);
        let p = Permissions::parse(r#"{"ffi":[],"ffiAddress":true}"#, PathBuf::new());
        assert!(p.ffi_address);
    }
}
