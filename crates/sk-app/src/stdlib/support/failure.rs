//! What a failed call rejects with: an `Error` whose `name` is the web's, `code` Node's, `osError`
//! the system's number, and `path` the path it was about.

#![cfg_attr(
    not(any(feature = "fs", feature = "serial", feature = "hid", feature = "usb")),
    allow(dead_code)
)]

use std::ffi::c_void;
use std::io;
use std::path::Path;

use sk_runtime::redjs::webapi::util::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub name: &'static str,
    pub code: Option<&'static str>,
    pub os_error: Option<i32>,
    pub path: Option<String>,
    pub message: String,
}

impl Failure {
    pub fn new(name: &'static str, code: &'static str, message: impl Into<String>) -> Failure {
        Failure {
            name,
            code: Some(code),
            os_error: None,
            path: None,
            message: message.into(),
        }
    }

    /// An argument the call cannot take: a plain `TypeError` or `RangeError`.
    pub fn argument(name: &'static str, message: impl Into<String>) -> Failure {
        Failure {
            name,
            code: None,
            os_error: None,
            path: None,
            message: message.into(),
        }
    }

    pub fn at(mut self, path: &Path) -> Failure {
        self.path = Some(path.to_string_lossy().into_owned());
        self
    }

    pub unsafe fn to_js(&self, g: *mut c_void) -> u64 {
        unsafe {
            let global = sk_runtime::host::global(g);
            let ctor = match self.name {
                "TypeError" | "RangeError" => get(g, global, self.name),
                _ => get(g, global, "Error"),
            };
            let e = call(g, ctor, UNDEF, &[js_string(g, &self.message)]).unwrap_or(UNDEF);
            if !matches!(self.name, "TypeError" | "RangeError") {
                define(g, e, "name", js_string(g, self.name), 2);
            }
            if let Some(code) = self.code {
                define(g, e, "code", js_string(g, code), 0);
            }
            if let Some(n) = self.os_error {
                define(g, e, "osError", enc_f64(n as f64), 0);
            }
            if let Some(path) = &self.path {
                define(g, e, "path", js_string(g, path), 0);
            }
            e
        }
    }
}

pub(crate) fn name_of(code: &'static str, access: Access) -> &'static str {
    match code {
        "EFORBIDDEN" => "NotAllowedError",
        "EPERM" | "EACCES" => match access {
            Access::Read => "NotAllowedError",
            Access::Write => "NoModificationAllowedError",
        },
        "ENOENT" => "NotFoundError",
        "EEXIST" | "ENOTEMPTY" | "EXDEV" => "InvalidModificationError",
        "EISDIR" | "ENOTDIR" => "TypeMismatchError",
        "EBUSY" => "NoModificationAllowedError",
        "ENOSPC" | "EMFILE" => "QuotaExceededError",
        "ENOTSUP" => "NotSupportedError",
        "ENODEV" => "NetworkError",
        "ETIMEDOUT" => "TimeoutError",
        "ELOOP" | "ENAMETOOLONG" | "EINVAL" => "TypeError",
        _ => "InvalidStateError",
    }
}

#[cfg(windows)]
pub(crate) fn code_of(os: i32) -> &'static str {
    match os {
        2 | 3 | 15 | 53 | 67 => "ENOENT",
        5 | 19 => "EACCES",
        32 | 33 | 1175 | 1176 | 1177 => "EBUSY",
        80 | 183 => "EEXIST",
        145 => "ENOTEMPTY",
        267 => "ENOTDIR",
        39 | 112 => "ENOSPC",
        4 => "EMFILE",
        17 => "EXDEV",
        1 | 50 => "ENOTSUP",
        1921 => "ELOOP",
        206 => "ENAMETOOLONG",
        87 | 123 | 161 | 4390 => "EINVAL",
        _ => "EIO",
    }
}

#[cfg(unix)]
pub(crate) fn code_of(os: i32) -> &'static str {
    match os {
        libc::EPERM => "EPERM",
        libc::EACCES | libc::EROFS => "EACCES",
        libc::ENOENT => "ENOENT",
        libc::EEXIST => "EEXIST",
        libc::ENOTEMPTY => "ENOTEMPTY",
        libc::EISDIR => "EISDIR",
        libc::ENOTDIR => "ENOTDIR",
        libc::EBUSY | libc::ETXTBSY => "EBUSY",
        libc::ENOSPC | libc::EDQUOT => "ENOSPC",
        libc::EMFILE | libc::ENFILE => "EMFILE",
        libc::EXDEV => "EXDEV",
        libc::ELOOP => "ELOOP",
        libc::ENAMETOOLONG => "ENAMETOOLONG",
        libc::EINVAL => "EINVAL",
        e if e == libc::ENOTSUP || e == libc::EOPNOTSUPP => "ENOTSUP",
        _ => "EIO",
    }
}

/// An error without a system code: std's own refusals.
fn code_of_kind(kind: io::ErrorKind) -> &'static str {
    use io::ErrorKind as K;
    match kind {
        K::NotFound => "ENOENT",
        K::PermissionDenied => "EACCES",
        K::AlreadyExists => "EEXIST",
        K::InvalidInput => "EINVAL",
        K::Unsupported => "ENOTSUP",
        _ => "EIO",
    }
}

pub(crate) fn from_io(e: &io::Error, access: Access, what: &str, path: &Path) -> Failure {
    let code = e
        .raw_os_error()
        .map_or_else(|| code_of_kind(e.kind()), code_of);
    from_code(code, e.raw_os_error(), access, what, path, &e.to_string())
}

/// A system code `sk_desktop` passed on, or none.
pub(crate) fn from_os(
    os: Option<i32>,
    fallback: &'static str,
    access: Access,
    what: &str,
    path: &Path,
    detail: &str,
) -> Failure {
    let code = os.map_or(fallback, code_of);
    from_code(code, os, access, what, path, detail)
}

pub(crate) fn from_code(
    code: &'static str,
    os: Option<i32>,
    access: Access,
    what: &str,
    path: &Path,
    detail: &str,
) -> Failure {
    Failure {
        name: name_of(code, access),
        code: Some(code),
        os_error: os,
        path: Some(path.to_string_lossy().into_owned()),
        message: format!("{what}: {:?}: {detail}", path.to_string_lossy()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn code(os: i32) -> (&'static str, &'static str) {
        let f = from_io(
            &io::Error::from_raw_os_error(os),
            Access::Write,
            "fs.write",
            Path::new("x"),
        );
        (f.code.unwrap(), f.name)
    }

    #[test]
    fn an_errno_without_a_node_code_is_eio() {
        assert_eq!(code(libc::EIO), ("EIO", "InvalidStateError"));
        assert_eq!(code(libc::ENODEV), ("EIO", "InvalidStateError"));
    }
}
