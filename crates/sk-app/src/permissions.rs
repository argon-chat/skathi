//! `"permissions"` in sk.config.json: what the app's code may reach outside the sandbox of the web
//! platform. The list is checked here, before the system is asked for anything.

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use crate::json::{self, Json};

mod isolate;
mod network;
#[cfg(not(feature = "mini"))]
pub(crate) use isolate::{forget_isolate, forget_realm, set_isolate, set_realm, Owner};
pub(crate) use isolate::{give_place, of, take_place, Scope};
#[cfg_attr(not(feature = "sockets"), allow(unused_imports))]
pub(crate) use network::{AddressRule, Dest};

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
    /// The HID devices `skathi:hid` may open.
    #[cfg_attr(not(feature = "hid"), allow(dead_code))]
    pub hid: Vec<HidRule>,
    /// The USB devices `skathi:usb` may open.
    #[cfg_attr(not(feature = "usb"), allow(dead_code))]
    pub usb: Vec<UsbRule>,
    /// Where `skathi:network` may connect over TCP; a malformed rule is left out.
    #[cfg_attr(not(feature = "sockets"), allow(dead_code))]
    pub tcp: Vec<AddressRule>,
    /// The capture permissions (`"microphone"`, `"camera"`) granted without asking, in a host without dialogs.
    #[cfg_attr(feature = "dialogs", allow(dead_code))]
    pub media: Vec<String>,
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

/// A rule of `"permissions.hid"`: a USB HID interface by the vendor's id, and optionally the
/// product's, the serial number and the interface number; with a usage page, and a usage, only
/// the collections that have them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidRule {
    pub vendor_id: u16,
    pub product_id: Option<u16>,
    /// Compared as [`SerialUsb::serial_number`] is.
    pub serial_number: Option<String>,
    pub interface: Option<u8>,
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
}

impl HidRule {
    pub fn new(vendor_id: u16) -> HidRule {
        HidRule {
            vendor_id,
            product_id: None,
            serial_number: None,
            interface: None,
            usage_page: None,
            usage: None,
        }
    }

    pub fn product_id(mut self, id: u16) -> HidRule {
        self.product_id = Some(id);
        self
    }

    pub fn serial_number(mut self, serial: impl Into<String>) -> HidRule {
        self.serial_number = Some(serial.into());
        self
    }

    pub fn interface(mut self, number: u8) -> HidRule {
        self.interface = Some(number);
        self
    }

    pub fn usage_page(mut self, page: u16) -> HidRule {
        self.usage_page = Some(page);
        self
    }

    /// A usage means something only on its page.
    pub fn usage(mut self, page: u16, usage: u16) -> HidRule {
        self.usage_page = Some(page);
        self.usage = Some(usage);
        self
    }
}

/// A malformed rule allows nothing.
fn hid_rule(e: &Json) -> Option<HidRule> {
    const KEYS: [&str; 6] = [
        "vendorId",
        "productId",
        "serialNumber",
        "interface",
        "usagePage",
        "usage",
    ];
    match e {
        Json::Obj(entries) if entries.iter().all(|(k, _)| KEYS.contains(&k.as_str())) => {}
        _ => return None,
    }
    let interface = |v: &Json| {
        let n = v.as_f64()?;
        (n.fract() == 0.0 && (0.0..=255.0).contains(&n)).then_some(n as u8)
    };
    let serial_number = |v: &Json| {
        let s = v.as_str()?;
        (!s.is_empty()).then(|| s.to_string())
    };
    let rule = HidRule {
        vendor_id: usb_id(e.get("vendorId")?)?,
        product_id: optional(e.get("productId"), usb_id)?,
        serial_number: optional(e.get("serialNumber"), serial_number)?,
        interface: optional(e.get("interface"), interface)?,
        usage_page: optional(e.get("usagePage"), usb_id)?,
        usage: optional(e.get("usage"), usb_id)?,
    };
    (rule.usage.is_none() || rule.usage_page.is_some()).then_some(rule)
}

/// A class of USB interfaces an app claims only when a rule of `"permissions.usb"` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsbClass {
    Audio,
    /// Classes 02 and 0A.
    Cdc,
    Dfu,
    Hid,
    MassStorage,
    Printer,
    SmartCard,
    /// Classes 0E and 10.
    Video,
    Wireless,
}

impl UsbClass {
    pub const ALL: [UsbClass; 9] = [
        UsbClass::Audio,
        UsbClass::Cdc,
        UsbClass::Dfu,
        UsbClass::Hid,
        UsbClass::MassStorage,
        UsbClass::Printer,
        UsbClass::SmartCard,
        UsbClass::Video,
        UsbClass::Wireless,
    ];

    /// The name sk.config.json gives it.
    pub fn name(self) -> &'static str {
        match self {
            UsbClass::Audio => "audio",
            UsbClass::Cdc => "cdc",
            UsbClass::Dfu => "dfu",
            UsbClass::Hid => "hid",
            UsbClass::MassStorage => "mass-storage",
            UsbClass::Printer => "printer",
            UsbClass::SmartCard => "smart-card",
            UsbClass::Video => "video",
            UsbClass::Wireless => "wireless",
        }
    }

    pub fn from_name(name: &str) -> Option<UsbClass> {
        UsbClass::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// A rule of `"permissions.usb"`: a USB device by the vendor's id, and optionally the product's
/// and the serial number; the interfaces it may claim, all but the protected classes unless
/// listed, and the protected classes it may claim too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbRule {
    pub vendor_id: u16,
    pub product_id: Option<u16>,
    /// Compared as [`SerialUsb::serial_number`] is.
    pub serial_number: Option<String>,
    pub interfaces: Option<Vec<u8>>,
    pub protected_interfaces: Vec<UsbClass>,
}

impl UsbRule {
    pub fn new(vendor_id: u16) -> UsbRule {
        UsbRule {
            vendor_id,
            product_id: None,
            serial_number: None,
            interfaces: None,
            protected_interfaces: Vec::new(),
        }
    }

    pub fn product_id(mut self, id: u16) -> UsbRule {
        self.product_id = Some(id);
        self
    }

    pub fn serial_number(mut self, serial: impl Into<String>) -> UsbRule {
        self.serial_number = Some(serial.into());
        self
    }

    /// Only these interface numbers may be claimed.
    pub fn interfaces(mut self, numbers: impl IntoIterator<Item = u8>) -> UsbRule {
        self.interfaces = Some(numbers.into_iter().collect());
        self
    }

    /// Interfaces of this protected class may be claimed too.
    pub fn protected_interface(mut self, class: UsbClass) -> UsbRule {
        if !self.protected_interfaces.contains(&class) {
            self.protected_interfaces.push(class);
        }
        self
    }
}

/// A malformed rule allows nothing.
fn usb_rule(e: &Json) -> Option<UsbRule> {
    const KEYS: [&str; 5] = [
        "vendorId",
        "productId",
        "serialNumber",
        "interfaces",
        "protectedInterfaces",
    ];
    match e {
        Json::Obj(entries) if entries.iter().all(|(k, _)| KEYS.contains(&k.as_str())) => {}
        _ => return None,
    }
    let number = |v: &Json| {
        let n = v.as_f64()?;
        (n.fract() == 0.0 && (0.0..=255.0).contains(&n)).then_some(n as u8)
    };
    let serial_number = |v: &Json| {
        let s = v.as_str()?;
        (!s.is_empty()).then(|| s.to_string())
    };
    let interfaces = |v: &Json| v.as_arr()?.iter().map(number).collect::<Option<Vec<u8>>>();
    let classes = |v: &Json| {
        v.as_arr()?
            .iter()
            .map(|c| UsbClass::from_name(c.as_str()?))
            .collect::<Option<Vec<UsbClass>>>()
    };
    Some(UsbRule {
        vendor_id: usb_id(e.get("vendorId")?)?,
        product_id: optional(e.get("productId"), usb_id)?,
        serial_number: optional(e.get("serialNumber"), serial_number)?,
        interfaces: optional(e.get("interfaces"), interfaces)?,
        protected_interfaces: optional(e.get("protectedInterfaces"), classes)?.unwrap_or_default(),
    })
}

/// `Some(None)` for a key left out, `None` for one that is malformed.
fn optional<T>(v: Option<&Json>, read: impl Fn(&Json) -> Option<T>) -> Option<Option<T>> {
    match v {
        None => Some(None),
        Some(v) => read(v).map(Some),
    }
}

pub(crate) fn address_rules(v: Option<&Json>) -> Vec<AddressRule> {
    strings(v)
        .iter()
        .filter_map(|r| AddressRule::parse(r))
        .collect()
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
            hid: v
                .get("hid")
                .and_then(Json::as_arr)
                .map(|list| list.iter().filter_map(hid_rule).collect())
                .unwrap_or_default(),
            usb: v
                .get("usb")
                .and_then(Json::as_arr)
                .map(|list| list.iter().filter_map(usb_rule).collect())
                .unwrap_or_default(),
            tcp: address_rules(v.get("network").and_then(|n| n.get("tcp"))),
            media: strings(v.get("media")),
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

/// The permission question in a host without dialogs: Allow for what `"permissions.media"` lists,
/// Block for the rest, and no window.
#[cfg(not(feature = "dialogs"))]
pub(crate) fn answer_from_config(
    q: sk_permissions::Question,
    reply: Box<dyn FnOnce(Option<usize>) + Send>,
) {
    let granted = current().media.iter().any(|m| m == q.capability.web_name());
    reply(Some(if granted { 0 } else { 1 }));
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
    fn network_rules_come_from_tcp_and_a_malformed_one_is_left_out() {
        let p = Permissions::parse(
            r#"{"network":{"tcp":["10.0.0.1:502","127.1:80",7,"*.plant.local:1883"],"udp":["10.0.0.1:9"]}}"#,
            PathBuf::new(),
        );
        assert_eq!(
            p.tcp,
            [
                AddressRule::parse("10.0.0.1:502").unwrap(),
                AddressRule::parse("*.plant.local:1883").unwrap()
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
    fn a_hid_rule_names_a_device_by_hex_ids_and_a_malformed_one_allows_nothing() {
        let p = Permissions::parse(
            r#"{"hid":[
                {"vendorId":"1209","productId":"0001","serialNumber":"SKPROBE01","interface":2,"usagePage":"FF00","usage":"0001"},
                {"vendorId":"16c0"},
                {"vendorId":"1209","usagePage":65280},
                {"vendorId":"1209","usagePage":"ff00","usage":"1"},
                {"vendorId":"1209","usage":"0001"},
                {"vendorId":"1209","interface":-1},
                {"vendorId":"1209","usb":{}},
                {"productId":"0001"},
                "1209"
            ]}"#,
            PathBuf::new(),
        );
        assert_eq!(
            p.hid,
            [
                HidRule::new(0x1209)
                    .product_id(0x0001)
                    .serial_number("SKPROBE01")
                    .interface(2)
                    .usage(0xff00, 0x0001),
                HidRule::new(0x16c0),
            ]
        );
    }

    #[test]
    fn a_usb_rule_names_a_device_and_the_protected_classes_it_opens_and_a_malformed_one_allows_nothing(
    ) {
        let p = Permissions::parse(
            r#"{"usb":[
                {"vendorId":"1209","productId":"0001","serialNumber":"SKPROBE01","interfaces":[3],"protectedInterfaces":["smart-card","cdc"]},
                {"vendorId":"16c0"},
                {"vendorId":"1209","protectedInterfaces":["keyboard"]},
                {"vendorId":"1209","protectedInterfaces":"cdc"},
                {"vendorId":"1209","interfaces":[256]},
                {"vendorId":"1209","interface":3},
                {"productId":"0001"}
            ]}"#,
            PathBuf::new(),
        );
        assert_eq!(
            p.usb,
            [
                UsbRule::new(0x1209)
                    .product_id(0x0001)
                    .serial_number("SKPROBE01")
                    .interfaces([3])
                    .protected_interface(UsbClass::SmartCard)
                    .protected_interface(UsbClass::Cdc),
                UsbRule::new(0x16c0),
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
