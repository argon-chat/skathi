//! Native worker and audio worklet images in the executable or separate libraries.
use super::container;
use super::manifest::{
    compiler, digest_hex, equal, field, identity, positive_integer, MAX_IMAGE_BYTES, TARGET,
};
use crate::json::{self, Json};
#[cfg(not(test))]
use sk_runtime::redjs::webapi::worker;
use sk_runtime::redjs::webapi::worker::ScriptKind;
use std::path::Path;

const SCHEMA: &str = "skathi.native-aot.scripts";
const TRANSFORM: &str = "opaque-host-script-v1";
pub(super) const MAX_MANIFEST_BYTES: usize = 1 << 20;

#[cfg(not(test))]
pub(crate) static EXTERNAL: std::sync::OnceLock<()> = std::sync::OnceLock::new();

struct Manifest {
    embedded: bool,
    entries: Vec<Entry>,
}

struct Entry {
    kind: ScriptKind,
    key: String,
    container: String,
    image_sha256: String,
    image_bytes: u64,
    identity: [u8; 16],
    entry: u32,
}

fn entry(script: &Json, embedded_index: Option<usize>) -> Result<Entry, String> {
    let kind = match field(script, "kind")? {
        "worker" => ScriptKind::Worker,
        "worklet" => ScriptKind::Worklet,
        other => return Err(format!("unknown script kind {other:?}")),
    };
    equal(script, "transform", TRANSFORM)?;
    let container = field(script, "image")?;
    if let Some(index) = embedded_index {
        if container != format!("{index:04x}") {
            return Err("Invalid embedded script image ID. Rebuild the app.".into());
        }
    } else if container.is_empty()
        || container.contains(['/', '\\', ':', '\0'])
        || container.starts_with('.')
    {
        return Err(format!(
            "the native image container {container:?} is not a plain file name"
        ));
    }
    #[cfg(target_os = "linux")]
    if embedded_index.is_none()
        && !container.ends_with(match kind {
            ScriptKind::Worker => ".worker.image.so",
            ScriptKind::Worklet => ".worklet.image.so",
        })
    {
        return Err(format!(
            "Expected a Linux script library for {container:?}. Rebuild the app."
        ));
    }
    Ok(Entry {
        kind,
        key: field(script, "script")?.to_string(),
        container: container.to_string(),
        image_sha256: field(script, "imageSha256")?.to_string(),
        image_bytes: positive_integer(script, "imageBytes", MAX_IMAGE_BYTES as f64)
            .ok_or("invalid native image size")? as u64,
        identity: identity(field(script, "identity")?)?,
        entry: positive_integer(script, "entry", u32::MAX as f64).ok_or("invalid AOT entry")?
            as u32,
    })
}

/// The scripts a manifest lists, once it is known to be for this host.
fn manifest(text: &str) -> Result<Manifest, String> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err("the manifest is too large".into());
    }
    let manifest = json::parse(text).ok_or("the manifest is not valid JSON")?;
    equal(&manifest, "schema", SCHEMA)?;
    let embedded = match manifest.get("version").and_then(Json::as_f64) {
        Some(1.0) if manifest.get("place").is_none() => false,
        #[cfg(not(target_os = "macos"))]
        Some(2.0) => {
            equal(&manifest, "place", "executable")?;
            true
        }
        _ => {
            return Err(
                "Unsupported script manifest. Rebuild with a matching Mini workload.".into(),
            );
        }
    };
    let [frontend, engine, table_id, options] = compiler();
    equal(&manifest, "target", TARGET)?;
    equal(&manifest, "frontend", frontend)?;
    equal(&manifest, "engine", engine)?;
    equal(&manifest, "tableId", table_id)?;
    equal(&manifest, "compileOptions", options)?;
    let Some(Json::Arr(scripts)) = manifest.get("scripts") else {
        return Err("the manifest lists no scripts".into());
    };
    let mut keys = std::collections::HashSet::new();
    let mut entries = Vec::with_capacity(scripts.len());
    for (index, script) in scripts.iter().enumerate() {
        if !keys.insert(field(script, "script")?) {
            return Err("Duplicate script in the native manifest. Rebuild the app.".into());
        }
        entries.push(entry(script, embedded.then_some(index))?);
    }
    Ok(Manifest { embedded, entries })
}

impl Entry {
    fn library(&self, dir: &Path) -> Result<&'static [u8], String> {
        let path = dir.join(&self.container);
        container::load(&path).map_err(|error| format!("Cannot load {}: {error}", path.display()))
    }

    fn check<'a>(&self, bytes: &'a [u8]) -> Result<super::Image<'a>, String> {
        if bytes.len() as u64 != self.image_bytes || digest_hex(bytes) != self.image_sha256 {
            return Err(format!(
                "{} differs from the native script manifest. Rebuild the app.",
                self.key
            ));
        }
        let image = super::Image::parse(bytes)?;
        if image.identity() != &self.identity {
            return Err(format!("Wrong AOT image identity for {}.", self.key));
        }
        image
            .check_application(self.entry, false)
            .map_err(|error| format!("{}: {error}", self.key))?;
        Ok(image)
    }
}

pub(super) fn verify(text: &str, dir: &Path) -> Result<(), String> {
    let manifest = manifest(text)?;
    for entry in manifest.entries {
        if manifest.embedded {
            let path = dir.join(&entry.container).join("app.image");
            entry.check(&super::read_limited(&path, MAX_IMAGE_BYTES)?)?;
        } else {
            entry.check(entry.library(dir)?)?;
        }
    }
    Ok(())
}

#[cfg(not(test))]
pub(super) fn prepare(
    text: &str,
    dir: &Path,
    #[cfg(target_os = "linux")] images: &mut Vec<sk_crash::NativeImage>,
) -> Result<(), String> {
    let manifest = manifest(text)?;
    let mut scripts = std::collections::HashMap::new();
    for entry in manifest.entries {
        let bytes = if manifest.embedded {
            cfg_select! {
                target_os = "macos" => unreachable!("macOS requires signed image libraries"),
                _ => container::script(&entry.container).map_err(|error| format!("{}: {error}", entry.key))?,
            }
        } else {
            entry.library(dir)?
        };
        let _image = entry.check(bytes)?;
        #[cfg(target_os = "linux")]
        {
            // SAFETY: the checked script occupies dedicated pages of the retained ELF mapping.
            unsafe { _image.enable_execution()? };
            let name = if manifest.embedded {
                format!("sk/scripts/{}.image", entry.container)
            } else {
                entry.container
            };
            images.push(sk_crash::NativeImage::new(
                bytes,
                &name,
                Some(entry.identity),
                move |pc| _image.unwind_frame(pc),
            ));
        }
        let script = worker::ScriptImage {
            bytes,
            identity: entry.identity,
            entry: entry.entry,
        };
        scripts.insert(entry.key, (entry.kind, script));
    }
    if !worker::set_script_images(move |request| {
        let (kind, script) = scripts.get(request.path)?;
        (*kind == request.kind).then_some(*script)
    }) || !worker::set_script_runtime(|kind, image| {
        // SAFETY: the provider above serves only verified images mapped for the process lifetime.
        unsafe { sk_mini_runtime::script_runtime(kind, image) }
    }) {
        return Err("A native script provider is already installed.".into());
    }
    if !manifest.embedded {
        let _ = EXTERNAL.set(());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script() -> Json {
        Json::obj(vec![
            ("kind", Json::s("worker")),
            ("script", Json::s("_vn/fs/0a1b2c3d/echo.js")),
            (
                "image",
                Json::s(if cfg!(target_os = "linux") {
                    "primes.worker.image.so"
                } else {
                    "primes.worker.image.dll"
                }),
            ),
            ("imageSha256", Json::s(digest_hex(b"image"))),
            ("imageBytes", Json::n(5.0)),
            ("entry", Json::n(1.0)),
            ("identity", Json::s("00000000000000000000000000000000")),
            ("transform", Json::s(TRANSFORM)),
            ("sourceBundleSha256", Json::s(digest_hex(b"bundle"))),
        ])
    }

    fn document(scripts: Vec<Json>) -> Json {
        let [frontend, engine, table_id, options] = compiler();
        Json::obj(vec![
            ("schema", Json::s(SCHEMA)),
            ("version", Json::n(1.0)),
            ("target", Json::s(TARGET)),
            ("frontend", Json::s(frontend)),
            ("engine", Json::s(engine)),
            ("tableId", Json::s(table_id)),
            ("compileOptions", Json::s(options)),
            ("scripts", Json::arr(scripts)),
        ])
    }

    fn change(document: &mut Json, name: &str, value: Json) {
        let Json::Obj(entries) = document else {
            unreachable!()
        };
        *entries.iter_mut().find(|(key, _)| key == name).unwrap() = (name.to_string(), value);
    }

    #[test]
    fn a_manifest_for_another_compiler_or_engine_lists_nothing() {
        let parsed = manifest(&document(vec![script()]).to_json()).unwrap();
        assert!(!parsed.embedded);
        assert!(matches!(parsed.entries[0].kind, ScriptKind::Worker));
        for name in [
            "schema",
            "target",
            "frontend",
            "engine",
            "tableId",
            "compileOptions",
        ] {
            let mut document = document(vec![script()]);
            change(&mut document, name, Json::s("stale"));
            assert!(manifest(&document.to_json()).is_err(), "{name}");
        }
    }

    #[test]
    fn one_bad_script_rejects_the_manifest_before_any_container_is_loaded() {
        let mut escaping = script();
        change(&mut escaping, "image", Json::s("../worker.image.dll"));
        let mut other_transform = script();
        change(&mut other_transform, "transform", Json::s("opaque-host-v1"));
        for bad in [escaping, other_transform] {
            assert!(manifest(&document(vec![bad]).to_json()).is_err());
        }
        assert!(manifest(&document(vec![script(), script()]).to_json()).is_err());
    }

    #[test]
    fn embedded_scripts_only_use_their_own_slots() {
        let mut first = script();
        change(&mut first, "image", Json::s("0000"));
        let mut second = script();
        change(&mut second, "script", Json::s("_vn/fs/11223344/tone.js"));
        change(&mut second, "kind", Json::s("worklet"));
        for id in ["0000", "../worker", "tone.worklet.image.so", "0001"] {
            change(&mut second, "image", Json::s(id));
            let mut doc = document(vec![first.clone(), second.clone()]);
            change(&mut doc, "version", Json::n(2.0));
            assert!(manifest(&doc.to_json()).is_err());
            let Json::Obj(fields) = &mut doc else {
                unreachable!()
            };
            fields.push(("place".into(), Json::s("executable")));
            let result = manifest(&doc.to_json());
            if id == "0001" && !cfg!(target_os = "macos") {
                assert!(result.unwrap().embedded);
            } else {
                assert!(result.is_err());
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_scripts_require_their_own_kind_of_shared_library() {
        let mut document = script();
        for name in [
            "primes.worker.image",
            "primes.worklet.image.so",
            "primes.worker.image.dll",
        ] {
            change(&mut document, "image", Json::s(name));
            assert!(entry(&document, None).is_err());
        }
        change(&mut document, "image", Json::s("primes.worker.image.so"));
        assert!(entry(&document, None).is_ok());
    }
}
