//! The images of an app's workers and audio worklet modules. `sk build --aot` compiles each into
//! an image of its own, in a container of its own beside the app's. Every container is mapped
//! before the first context exists, because that is when the engine can make room for it; the
//! image inside is checked and loaded on the thread that runs the script, when it starts.
use super::{container, equal, field, identity, image_directory, positive_integer, TARGET};
use crate::json::{self, Json};
use sk_runtime::redjs::{aot, webapi::worker};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, OnceLock},
};

const SCHEMA: &str = "skathi.native-aot.scripts";
const TRANSFORM: &str = "opaque-host-script-v1";
const MAX_MANIFEST_BYTES: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScriptKind {
    Worker,
    Worklet,
}

struct Script {
    kind: ScriptKind,
    bytes: &'static [u8],
    identity: [u8; 16],
    entry: u32,
    image_sha256: String,
    source_sha256: String,
    container: String,
    /// Whether the image is the one the manifest names; hashed once, when the script first runs.
    intact: OnceLock<bool>,
}

static SCRIPTS: OnceLock<HashMap<String, Script>> = OnceLock::new();
static REPORTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn report_once(key: &str, why: &str) {
    let mut reported = REPORTED.lock().unwrap();
    if !reported.iter().any(|seen| seen == key) {
        reported.push(key.to_string());
        eprintln!("[native-aot] {key} runs from its source: {why}");
    }
}

struct Entry {
    kind: ScriptKind,
    key: String,
    container: String,
    image_sha256: String,
    image_bytes: u64,
    source_sha256: String,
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
        image_bytes: positive_integer(script, "imageBytes", super::cache::MAX_IMAGE_BYTES as f64)
            .ok_or("invalid native image size")? as u64,
        source_sha256: field(script, "sourceBundleSha256")?.to_string(),
        identity: identity(field(script, "identity")?)?,
        entry: positive_integer(script, "entry", u32::MAX as f64).ok_or("invalid AOT entry")?
            as u32,
    })
}

/// The scripts a manifest lists, once it is known to be for this host.
fn entries(text: &str) -> Result<Vec<Result<Entry, String>>, String> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err("the manifest is too large".into());
    }
    let manifest = json::parse(text).ok_or("the manifest is not valid JSON")?;
    equal(&manifest, "schema", SCHEMA)?;
    if manifest.get("version").and_then(Json::as_f64) != Some(1.0) {
        return Err("unsupported manifest version".into());
    }
    equal(&manifest, "target", TARGET)?;
    equal(&manifest, "frontend", aot::FRONTEND_REVISION)?;
    equal(&manifest, "engine", aot::ENGINE_VERSION)?;
    equal(&manifest, "tableId", aot::BUILD_TABLE_ID)?;
    equal(&manifest, "compileOptions", aot::COMPILE_OPTIONS)?;
    let Some(Json::Arr(scripts)) = manifest.get("scripts") else {
        return Err("the manifest lists no scripts".into());
    };
    Ok(scripts.iter().map(entry).collect())
}

/// The containers of the script images the payload lists.
#[cfg(target_os = "macos")]
pub(super) fn containers(
    payload: &crate::payload::AppPayload,
    beside: Option<&Path>,
) -> Vec<std::path::PathBuf> {
    let (Some(text), Some(dir)) = (
        payload.scripts_native_manifest(),
        beside.map(image_directory),
    ) else {
        return Vec::new();
    };
    entries(text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| Some(dir.join(entry.ok()?.container)))
        .collect()
}

/// Maps the container of every script image the payload lists and has the engine make room for
/// them. Call it on the VM thread after the app's image is selected and before the first context.
/// A script whose image cannot be used is left out, and runs from its source.
pub(super) fn prepare(payload: &crate::payload::AppPayload, beside: Option<&Path>) {
    let Some(text) = payload.scripts_native_manifest() else {
        return;
    };
    let listed = match entries(text) {
        Ok(listed) => listed,
        Err(error) => {
            eprintln!(
                "[native-aot] the images of this app's workers and worklets are not used ({error}); they run from their source"
            );
            return;
        }
    };
    let Some(dir) = beside.map(image_directory) else {
        return;
    };
    let mut mapped = Vec::new();
    for listed in listed {
        let found = listed.and_then(|entry| {
            let path = dir.join(&entry.container);
            let bytes = container::load(&path, container::APP_SECTION)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if bytes.len() as u64 != entry.image_bytes {
                return Err(format!(
                    "{} differs from the one this app was built with",
                    path.display()
                ));
            }
            Ok((entry, bytes))
        });
        match found {
            Ok(found) => mapped.push(found),
            Err(error) => eprintln!("[native-aot] a script image is not used: {error}"),
        }
    }
    if mapped.is_empty() {
        return;
    }
    let images: Vec<&'static [u8]> = mapped.iter().map(|(_, bytes)| *bytes).collect();
    // SAFETY: each image lies in a module the loader mapped, which is never freed.
    let admitted = unsafe { aot::admit_further_images(&images) };
    let mut scripts = HashMap::new();
    for ((entry, bytes), admitted) in mapped.into_iter().zip(admitted) {
        if !admitted {
            eprintln!(
                "[native-aot] {} cannot be placed beside the app's image in this process; {} runs from its source",
                entry.container, entry.key
            );
            continue;
        }
        scripts.insert(
            entry.key,
            Script {
                kind: entry.kind,
                bytes,
                identity: entry.identity,
                entry: entry.entry,
                image_sha256: entry.image_sha256,
                source_sha256: entry.source_sha256,
                container: entry.container,
                intact: OnceLock::new(),
            },
        );
    }
    eprintln!(
        "[native-aot] {} script images beside the app's",
        scripts.len()
    );
    if SCRIPTS.set(scripts).is_ok() {
        worker::set_script_images(|request| {
            let kind = match request.kind {
                worker::ScriptKind::Worker => ScriptKind::Worker,
                worker::ScriptKind::Worklet => ScriptKind::Worklet,
            };
            image_for(kind, request.path, request.source)
        });
    }
}

/// The image built from exactly `source`, the script stored under `key`. Any thread.
fn image_for(kind: ScriptKind, key: &str, source: &[u8]) -> Option<worker::ScriptImage> {
    let script = SCRIPTS.get()?.get(key)?;
    if script.kind != kind {
        report_once(key, "its image was built for another kind of script");
        return None;
    }
    if aot::digest_hex(source) != script.source_sha256 {
        report_once(key, "its image was built from a different script");
        return None;
    }
    let intact = *script.intact.get_or_init(|| {
        let intact = aot::digest_hex(script.bytes) == script.image_sha256;
        if intact {
            eprintln!(
                "[native-aot] {key} runs from its image in {}",
                script.container
            );
        }
        intact
    });
    if !intact {
        report_once(
            key,
            &format!(
                "{} was changed or damaged after the build",
                script.container
            ),
        );
        return None;
    }
    Some(worker::ScriptImage {
        bytes: script.bytes,
        identity: script.identity,
        entry: script.entry,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script() -> Json {
        Json::obj(vec![
            ("kind", Json::s("worker")),
            ("script", Json::s("_vn/fs/0a1b2c3d/echo.js")),
            ("image", Json::s("primes.worker.image.dll")),
            ("imageSha256", Json::s(aot::digest_hex(b"image"))),
            ("imageBytes", Json::n(5.0)),
            ("entry", Json::n(1.0)),
            ("identity", Json::s("00000000000000000000000000000000")),
            ("transform", Json::s(TRANSFORM)),
            ("sourceBundleSha256", Json::s(aot::digest_hex(b"bundle"))),
        ])
    }

    fn manifest(scripts: Vec<Json>) -> Json {
        Json::obj(vec![
            ("schema", Json::s(SCHEMA)),
            ("version", Json::n(1.0)),
            ("target", Json::s(TARGET)),
            ("frontend", Json::s(aot::FRONTEND_REVISION)),
            ("engine", Json::s(aot::ENGINE_VERSION)),
            ("tableId", Json::s(aot::BUILD_TABLE_ID)),
            ("compileOptions", Json::s(aot::COMPILE_OPTIONS)),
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
    fn one_bad_script_does_not_take_the_others_with_it() {
        let mut escaping = script();
        change(&mut escaping, "image", Json::s("../worker.image.dll"));
        let mut other_transform = script();
        change(&mut other_transform, "transform", Json::s("opaque-host-v1"));
        let listed =
            entries(&manifest(vec![escaping, script(), other_transform]).to_json()).unwrap();
        let usable: Vec<bool> = listed.iter().map(Result::is_ok).collect();
        assert_eq!(usable, [false, true, false]);
    }
}
