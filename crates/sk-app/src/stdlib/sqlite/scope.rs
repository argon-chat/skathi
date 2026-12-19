use super::*;
use fs::{
    access::{self, Check, Grants},
    dirs,
};
use sql::{Access, Origin, Refusal};
use std::path::{Path, PathBuf};

pub(super) fn scope(grants: Grants) -> sql::Scope {
    let isolated = grants.isolate.is_some();
    let policy = move |path: &Path, access, origin: Origin<'_>| {
        let check = Check::new("SQLite", &grants);
        if !check.alive() {
            return Err(Refusal("The isolate has ended".into()));
        }
        let access = match access {
            Access::Read => failure::Access::Read,
            Access::Write => failure::Access::Write,
        };
        let refuse = |e: failure::Failure| Refusal(e.message);
        match origin {
            Origin::Main | Origin::Probe => {
                let path = check.path(&path.to_string_lossy()).map_err(refuse)?;
                if grants.isolate.is_none()
                    && let Some(layout) = dirs::layout()
                {
                    dirs::prepare(&path, layout).map_err(|e| Refusal(e.to_string()))?;
                }
                check.target(&path, access).map_err(refuse)?;
                Ok(())
            }
            Origin::Opened { file, real } => {
                check.opened(file, path, access).map_err(refuse)?;
                *real = access::held_path(file);
                Ok(())
            }
            Origin::Sidecar { file, expected } => {
                let expected = expected.map_or_else(|| access::lexical(path), Path::to_path_buf);
                if access::held_path(file).is_some_and(|p| access::same_path(&p, &expected)) {
                    Ok(())
                } else {
                    Err(Refusal(format!(
                        "SQLite sidecar {path:?} leads to a different file"
                    )))
                }
            }
        }
    };
    if isolated {
        sql::Scope::isolated(policy)
    } else {
        sql::Scope::new(dirs::layout().map(|l| l.data.clone()), policy)
    }
}

pub(super) fn resolve(
    name: &str,
    base: Option<&Path>,
    options: &mut sql::OpenOptions,
) -> Result<String, &'static str> {
    let mut name = name.to_owned();
    if let Some(uri) = name.strip_prefix("file:") {
        if uri.contains('#') {
            return Err("SQLite filenames do not support URI fragments");
        }
        let (file, query) = uri.split_once('?').unwrap_or((uri, ""));
        let file = match file.strip_prefix("//") {
            Some(rest) => {
                let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
                if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                    return Err("Use file:///path or file://localhost/path for a SQLite URI");
                }
                path
            }
            None => file,
        };
        let mut file = decode(file)?;
        let mut mode = false;
        for param in query.split('&').filter(|v| !v.is_empty()) {
            let param = decode(param)?;
            match param.as_str() {
                "immutable=1" => options.immutable = true,
                "mode=memory" if !mode => {
                    file = ":memory:".into();
                    mode = true;
                }
                "mode=ro" | "mode=rw" | "mode=rwc" if !mode => {
                    mode = true;
                    if options.readonly && param != "mode=ro" {
                        return Err("Choose a read-only SQLite mode");
                    }
                    options.readonly = param == "mode=ro";
                    options.create = param == "mode=rwc";
                }
                _ => return Err(
                    "Only mode=ro|rw|rwc|memory and immutable=1 are supported in SQLite filenames",
                ),
            }
        }
        #[cfg(windows)]
        if let [b'/', drive, b':', ..] = file.as_bytes()
            && drive.is_ascii_alphabetic()
        {
            file.remove(0);
        }
        name = file;
    }
    let name = name.as_str();
    if name.contains('\0') {
        return Err("SQLite filenames cannot contain NUL");
    }
    if options.immutable {
        options.readonly = true;
        options.create = false
    }
    if name.is_empty() || name == ":memory:" {
        return Ok(":memory:".into());
    }
    let mut path = PathBuf::from(name);
    if !path.is_absolute() {
        path = base
            .ok_or("Use an absolute SQLite path in an isolate")?
            .join(path);
    }
    if !path.is_absolute() {
        return Err("Use an absolute SQLite path");
    }
    access::lexical(&path)
        .into_os_string()
        .into_string()
        .map_err(|_| "Use a Unicode SQLite filename")
}

fn decode(s: &str) -> Result<String, &'static str> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let byte = s
                .get(i + 1..i + 3)
                .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or("Use %XX escapes in a SQLite URI")?;
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "Use a Unicode SQLite filename")
}

pub(super) fn path(g: G, name: &str, options: &mut sql::OpenOptions) -> Js<String> {
    let base = crate::permissions::of(tasks::owner(g))
        .is_none()
        .then(dirs::layout)
        .flatten()
        .map(|l| l.data.as_path());
    match resolve(name, base, options) {
        Ok(p) => Ok(p),
        // SAFETY: called from the current host callback.
        Err(msg) => unsafe { type_error(g, msg) },
    }
}
