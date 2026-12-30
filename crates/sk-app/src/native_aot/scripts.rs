//! Each bundled worker and audio worklet has a native image in its own container.
use super::container;
use super::manifest::{
    compiler, digest_hex, equal, field, identity, positive_integer, MAX_IMAGE_BYTES, TARGET,
};
use crate::json::{self, Json};
use sk_runtime::redjs::webapi::worker::{self, ScriptKind};
use std::{collections::HashMap, path::Path};

const SCHEMA: &str = "skathi.native-aot.scripts";
const TRANSFORM: &str = "opaque-host-script-v1";
pub(super) const MAX_MANIFEST_BYTES: usize = 1 << 20;

struct Entry {
    kind: ScriptKind,
    key: String,
    container: String,
    image_sha256: String,
    image_bytes: u64,
    identity: [u8; 16],
    entry: u32,
}

fn entry(script: &Json) -> Result<Entry, String> {
    let kind = match field(script, "kind")? {
        "worker" => ScriptKind::Worker,
        "worklet" => ScriptKind::Worklet,
        other => return Err(format!("unknown script kind {other:?}")),
    };
    equal(script, "transform", TRANSFORM)?;
    let container = field(script, "image")?;
    if container.is_empty()
        || container.contains(['/', '\\', ':', '\0'])
        || container.starts_with('.')
    {
        return Err(format!(
            "the native image container {container:?} is not a plain file name"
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
fn entries(text: &str) -> Result<Vec<Entry>, String> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err("the manifest is too large".into());
    }
    let manifest = json::parse(text).ok_or("the manifest is not valid JSON")?;
    equal(&manifest, "schema", SCHEMA)?;
    if manifest.get("version").and_then(Json::as_f64) != Some(1.0) {
        return Err("unsupported manifest version".into());
    }
    let [frontend, engine, table_id, options] = compiler();
    equal(&manifest, "target", TARGET)?;
    equal(&manifest, "frontend", frontend)?;
    equal(&manifest, "engine", engine)?;
    equal(&manifest, "tableId", table_id)?;
    equal(&manifest, "compileOptions", options)?;
    let Some(Json::Arr(scripts)) = manifest.get("scripts") else {
        return Err("the manifest lists no scripts".into());
    };
    scripts.iter().map(entry).collect()
}

pub(super) fn prepare(text: &str, dir: &Path) -> Result<(), String> {
    let mut scripts = HashMap::new();
    for entry in entries(text)? {
        let path = dir.join(&entry.container);
        let bytes = container::load(&path)
            .map_err(|error| format!("Cannot load {}: {error}", path.display()))?;
        if bytes.len() as u64 != entry.image_bytes || digest_hex(bytes) != entry.image_sha256 {
            return Err(format!(
                "{} differs from the native script manifest. Rebuild the app.",
                entry.container
            ));
        }
        let image = sk_mini_runtime::aot::Image::parse(bytes)?;
        if image.identity() != &entry.identity {
            return Err(format!("Wrong AOT image identity for {}.", entry.container));
        }
        image
            .check_application(entry.entry, false)
            .map_err(|error| format!("{}: {error}", entry.container))?;
        let script = worker::ScriptImage {
            bytes,
            identity: entry.identity,
            entry: entry.entry,
        };
        if scripts.insert(entry.key, (entry.kind, script)).is_some() {
            return Err("Duplicate script in the native manifest. Rebuild the app.".into());
        }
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script() -> Json {
        Json::obj(vec![
            ("kind", Json::s("worker")),
            ("script", Json::s("_vn/fs/0a1b2c3d/echo.js")),
            ("image", Json::s("primes.worker.image.dll")),
            ("imageSha256", Json::s(digest_hex(b"image"))),
            ("imageBytes", Json::n(5.0)),
            ("entry", Json::n(1.0)),
            ("identity", Json::s("00000000000000000000000000000000")),
            ("transform", Json::s(TRANSFORM)),
            ("sourceBundleSha256", Json::s(digest_hex(b"bundle"))),
        ])
    }

    fn manifest(scripts: Vec<Json>) -> Json {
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
        assert_eq!(
            entries(&manifest(vec![script()]).to_json()).unwrap().len(),
            1
        );
        for name in [
            "schema",
            "target",
            "frontend",
            "engine",
            "tableId",
            "compileOptions",
        ] {
            let mut document = manifest(vec![script()]);
            change(&mut document, name, Json::s("stale"));
            assert!(entries(&document.to_json()).is_err(), "{name}");
        }
    }

    #[test]
    fn one_bad_script_rejects_the_manifest_before_any_container_is_loaded() {
        let mut escaping = script();
        change(&mut escaping, "image", Json::s("../worker.image.dll"));
        let mut other_transform = script();
        change(&mut other_transform, "transform", Json::s("opaque-host-v1"));
        for bad in [escaping, other_transform] {
            assert!(entries(&manifest(vec![script(), bad]).to_json()).is_err());
        }
    }
}
