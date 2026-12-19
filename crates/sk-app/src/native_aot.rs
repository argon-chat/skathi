//! Native application images for `sk build --aot`.
//! A selected image is trusted executable code. Its compiler, host table, preludes and
//! JavaScript source must all match this host.
#![cfg_attr(not(feature = "prod"), allow(dead_code))]
use crate::json::{self, Json};
use sk_runtime::{
    redjs::{aot, api::Error},
    JsRuntime,
};
use std::{cell::RefCell, ffi::OsStr, fs::File, path::Path};

const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
mod container;
#[cfg(sk_aot_kernels)]
pub(crate) mod kernels;
pub(crate) mod scripts;

const SCHEMA: &str = "skathi.native-aot";
const TRANSFORM: &str = "opaque-host-v1";
const APP_PRELUDES_TRANSFORM: &str = "opaque-host-preludes-v2";
const CLOSED_APP_TRANSFORM: &str = "opaque-host-closed-preludes-v3";
const TARGET: &str = env!("SK_AOT_TARGET");

struct Plan {
    entry: u32,
    includes_preludes: bool,
    closed: bool,
}
thread_local! { static PLAN: RefCell<Option<Plan>> = const { RefCell::new(None) }; }

fn field<'a>(manifest: &'a Json, name: &str) -> Result<&'a str, String> {
    manifest
        .get(name)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("native AOT manifest lacks {name}"))
}
fn equal(manifest: &Json, name: &str, expected: &str) -> Result<(), String> {
    if field(manifest, name)? == expected {
        Ok(())
    } else {
        Err(format!("native AOT {name} differs from this host build"))
    }
}
fn identity(text: &str) -> Result<[u8; 16], String> {
    if text.len() != 32 || !text.is_ascii() {
        return Err("invalid AOT identity".into());
    }
    let mut result = [0; 16];
    for (index, byte) in result.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16)
            .map_err(|_| "invalid AOT identity")?;
    }
    Ok(result)
}
fn positive_integer(manifest: &Json, name: &str, max: f64) -> Option<f64> {
    manifest
        .get(name)
        .and_then(Json::as_f64)
        .filter(|n| n.is_finite() && *n >= 1.0 && *n <= max && n.fract() == 0.0)
}

fn preludes() -> Vec<u8> {
    let mut preludes = crate::PRELUDE_JS.as_bytes().to_vec();
    preludes.push(0);
    preludes.extend_from_slice(crate::WINDOW_PRELUDE_JS.as_bytes());
    preludes
}

/// What an image must have been compiled against to run on this host; `--sk-host-info` reports it.
pub(crate) fn host_identity() -> Json {
    Json::obj(vec![
        ("target", Json::s(TARGET)),
        ("frontend", Json::s(aot::FRONTEND_REVISION)),
        ("engine", Json::s(aot::ENGINE_VERSION)),
        ("tableId", Json::s(aot::BUILD_TABLE_ID)),
        ("compileOptions", Json::s(aot::COMPILE_OPTIONS)),
        ("transform", Json::s(TRANSFORM)),
        ("closedTransform", Json::s(CLOSED_APP_TRANSFORM)),
        ("preludeSha256", Json::s(aot::digest_hex(&preludes()))),
        (
            "preludeScripts",
            Json::arr(vec![
                Json::s(crate::PRELUDE_JS),
                Json::s(crate::WINDOW_PRELUDE_JS),
            ]),
        ),
    ])
}

fn validate(
    manifest: &Json,
    source: &[u8],
    preludes: &[u8],
    image_digest: &str,
) -> Result<(Plan, [u8; 16]), String> {
    equal(manifest, "schema", SCHEMA)?;
    if manifest.get("version").and_then(Json::as_f64) != Some(1.0) {
        return Err("unsupported AOT manifest version".into());
    }
    equal(manifest, "stage", "native-image")?;
    equal(manifest, "kind", "application")?;
    equal(manifest, "target", TARGET)?;
    equal(manifest, "frontend", aot::FRONTEND_REVISION)?;
    equal(manifest, "engine", aot::ENGINE_VERSION)?;
    equal(manifest, "tableId", aot::BUILD_TABLE_ID)?;
    equal(manifest, "compileOptions", aot::COMPILE_OPTIONS)?;
    let transform = field(manifest, "transform")?;
    let includes_preludes = match transform {
        TRANSFORM => false,
        APP_PRELUDES_TRANSFORM | CLOSED_APP_TRANSFORM => true,
        _ => return Err("unsupported native AOT transform for this image kind".into()),
    };
    equal(manifest, "sourceBundleSha256", &aot::digest_hex(source))?;
    equal(manifest, "preludeSha256", &aot::digest_hex(preludes))?;
    equal(manifest, "imageSha256", image_digest)?;
    let entry =
        positive_integer(manifest, "entry", u32::MAX as f64).ok_or("invalid AOT entry")? as u32;
    let id = identity(field(manifest, "identity")?)?;
    Ok((
        Plan {
            entry,
            includes_preludes,
            closed: transform == CLOSED_APP_TRANSFORM,
        },
        id,
    ))
}

const MAX_MANIFEST_BYTES: u64 = 65_536;

/// Compact unless the app asks for the engine's own sizes: on Windows those commit about
/// 325 MB more, in pages an app of ordinary size never touches.
fn memory_profile(value: Option<&OsStr>) -> Result<aot::MemoryProfile, String> {
    match value {
        None => Ok(aot::MemoryProfile::Compact),
        Some(value) => match value.to_str() {
            Some("compact") => Ok(aot::MemoryProfile::Compact),
            Some("default") => Ok(aot::MemoryProfile::Default),
            _ => Err("SK_AOT_MEMORY_PROFILE must be compact or default".into()),
        },
    }
}

/// Hash and load this exact file object, including when a symlink is retargeted.
/// The native loader duplicates the handle; in-place writes stay disabled.
/// Atomic replacement leaves this original file object valid for execution.
fn open_image(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(0x8000_0000 | 0x2000_0000); // GENERIC_READ | GENERIC_EXECUTE
        options.share_mode(1 | 4); // FILE_SHARE_READ | FILE_SHARE_DELETE; no writes
    }
    options.open(path)
}
/// Where a selected image's bytes are. None of them can change while the process uses them:
/// files are opened denying writes, and the loader keeps a mapped module's file from being written.
enum Image {
    File(File),
    /// Sections of the running executable.
    Mapped(&'static [u8]),
    /// Sections mapped by the platform's shared-library loader.
    Module(&'static [u8]),
}
impl Image {
    fn digest(&mut self) -> std::io::Result<String> {
        match self {
            Image::File(file) => {
                use std::io::Seek;
                file.rewind()?;
                aot::digest_reader(file)
            }
            Image::Mapped(bytes) | Image::Module(bytes) => Ok(aot::digest_hex(bytes)),
        }
    }
    fn size(&self) -> std::io::Result<u64> {
        match self {
            Image::File(file) => Ok(file.metadata()?.len()),
            Image::Mapped(bytes) | Image::Module(bytes) => Ok(bytes.len() as u64),
        }
    }
    /// # Safety
    /// The bytes must have been checked against the trusted manifest.
    unsafe fn load(&self, id: [u8; 16], profile: aot::MemoryProfile) -> Result<(), String> {
        unsafe {
            match self {
                Image::File(file) => aot::load_image_file_with_profile(file, id, profile),
                Image::Mapped(bytes) => aot::load_mapped_image_with_profile(bytes, id, profile),
                Image::Module(bytes) => aot::load_module_image_with_profile(bytes, id, profile),
            }
        }
    }
}

/// Hashes the image where it lies; the time it took, when it is the one the manifest names.
fn verify(
    image: &mut Image,
    manifest: &Json,
    description: &str,
) -> Result<std::time::Duration, String> {
    let started = std::time::Instant::now();
    let image_digest = image.digest().map_err(|e| format!("{description}: {e}"))?;
    if field(manifest, "imageSha256")? != image_digest {
        return Err(format!(
            "the native image {description} differs from the one this app was built with: it was \
             changed or damaged after the build"
        ));
    }
    Ok(started.elapsed())
}

/// Loads a [`verify`]d image where it lies, and records the entry [`boot`] runs.
fn select(
    image: Image,
    hashed: std::time::Duration,
    selected: Plan,
    id: [u8; 16],
    profile: aot::MemoryProfile,
    description: &str,
) -> Result<(), String> {
    // The manifest inside a signed executable supplies provenance. A
    // checksum on a manually selected external image is only integrity/ABI.
    unsafe { image.load(id, profile) }?;
    drop(image);
    if selected.closed && !aot::has_closed_library() {
        return Err(format!(
            "{description} requires a closed image with a compiled library"
        ));
    }
    if !selected.closed && !aot::admits_host_files() {
        return Err(format!("{description} was compiled without admitting the host's own code; rebuild it with this SDK's compiler"));
    }
    if let Some(settings) = aot::memory_settings() {
        eprintln!(
            "[native-aot] structure heap {} KiB; cell cage {} MiB; source view read-only {}",
            settings.structure_heap_size_kb,
            settings.marked_block_cage_size_mb,
            settings.initial_image_read_only
        );
    }
    eprintln!(
        "[native-aot] selected application image {description} (entry {}, memory {profile:?}, sha256 checked in {:.1} ms)",
        selected.entry,
        hashed.as_secs_f64() * 1000.0
    );
    PLAN.with(|plan| *plan.borrow_mut() = Some(selected));
    Ok(())
}

/// On the actual VM thread, before ANY JSC initialization: a failure cannot
/// switch a selected process back to JIT.
pub(crate) fn prepare() -> Result<(), String> {
    #[cfg(feature = "prod")]
    return prepare_application();
    #[allow(unreachable_code)]
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppEngine {
    Auto,
    Jit,
}
fn app_engine(value: Option<&OsStr>) -> Result<AppEngine, String> {
    match value.map(OsStr::to_str) {
        None | Some(Some("auto")) => Ok(AppEngine::Auto),
        Some(Some("jit")) => Ok(AppEngine::Jit),
        _ => Err("SK_APP_ENGINE must be auto or jit".into()),
    }
}

/// The manifest of the app's image from its payload, and the script it is checked against.
fn application_image(payload: &crate::payload::AppPayload) -> Result<Option<(Json, &str)>, String> {
    let Some(text) = payload.native_manifest() else {
        return Ok(None);
    };
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("the native AOT manifest is too large".into());
    }
    let manifest = json::parse(text).ok_or("the native AOT manifest is not valid JSON")?;
    let script = payload
        .script()
        .ok_or("the package has a native image but no app.prod.js to check it against")?;
    Ok(Some((manifest, script)))
}

static APP_IMAGE_BESIDE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether the app's image was loaded from a container file rather than this executable.
pub(crate) fn app_image_beside() -> bool {
    APP_IMAGE_BESIDE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The container `sk build` put beside the payload.
fn application_container(
    manifest: &Json,
    beside: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    let name = field(manifest, "image")?;
    if name.is_empty() || name.contains(['/', '\\', ':', '\0']) || name.starts_with('.') {
        return Err(format!(
            "the native image container {name:?} is not a plain file name"
        ));
    }
    let dir = beside.ok_or("the native image's folder is unknown")?;
    Ok(image_directory(dir).join(name))
}

/// Where the manifest says `sk build` put the image: a container beside the payload, or
/// sections of this executable.
fn application_place(manifest: &Json, beside: Option<&Path>) -> Result<(Image, String), String> {
    match field(manifest, "place")? {
        "executable" => container::in_executable(container::APP_SECTION)
            .map(|bytes| (Image::Mapped(bytes), "in this executable".to_string()))
            .ok_or_else(|| "this executable carries no native image sections".to_string()),
        "beside" => {
            let path = application_container(manifest, beside)?;
            let bytes =
                container::load(&path, container::APP_SECTION).map_err(|error| {
                    match error.kind() {
                        std::io::ErrorKind::NotFound => format!("{} is missing", path.display()),
                        _ => format!("{}: {error}", path.display()),
                    }
                })?;
            APP_IMAGE_BESIDE.store(true, std::sync::atomic::Ordering::Relaxed);
            Ok((Image::Module(bytes), path.display().to_string()))
        }
        other => Err(format!("unsupported native image place {other:?}")),
    }
}

/// The aot-nojit workload's engine has no JIT: it runs an app only from its image.
#[cfg(feature = "no-jit")]
const WITHOUT_JIT: &str =
    "this exe is built on the aot-nojit workload, whose engine has no JIT, so it runs only \
    the app's native image";

#[cfg(feature = "prod")]
fn prepare_application() -> Result<(), String> {
    let Some(loaded) = crate::payload::get() else {
        #[cfg(feature = "no-interpreter")]
        return Err("this host needs an app payload with native preludes; publish the app with sk build --aot".into());
        #[cfg(not(feature = "no-interpreter"))]
        return Ok(());
    };
    let engine = app_engine(std::env::var_os("SK_APP_ENGINE").as_deref());
    #[cfg(feature = "no-jit")]
    if engine.clone()? == AppEngine::Jit {
        return Err(format!(
            "SK_APP_ENGINE=jit asks for the JIT, but {WITHOUT_JIT}. Unset SK_APP_ENGINE, or publish \
             the app without \"publishJit\": false (the no-devtools workload) to run it under the JIT."
        ));
    }
    let image = application_image(&loaded.payload).map_err(cannot_run)?;
    let Some((manifest, script)) = image else {
        #[cfg(feature = "no-jit")]
        return Err(format!(
            "the app has no native image, and {WITHOUT_JIT}. Publish it with --aot (\"aot\": true), \
             or without \"publishJit\": false."
        ));
        #[cfg(not(feature = "no-jit"))]
        return Ok(());
    };
    if engine.map_err(cannot_run)? == AppEngine::Jit {
        eprintln!(
            "[native-aot] SK_APP_ENGINE=jit: running app.prod.js instead of the native image"
        );
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    reserve_room(&manifest, &loaded.payload, loaded.dir.as_deref());
    prepare_image(&manifest, script, loaded.dir.as_deref())?;
    scripts::prepare(&loaded.payload, loaded.dir.as_deref());
    Ok(())
}

/// Room for the app's container and those of its workers and worklets, so that dyld puts them
/// together, where the engine can take the workers' and worklets' images beside the app's.
#[cfg(all(feature = "prod", target_os = "macos"))]
fn reserve_room(manifest: &Json, payload: &crate::payload::AppPayload, beside: Option<&Path>) {
    let scripts = scripts::containers(payload, beside);
    if scripts.is_empty() || field(manifest, "place") != Ok("beside") {
        return;
    }
    let Ok(app) = application_container(manifest, beside) else {
        return;
    };
    let paths: Vec<&Path> = std::iter::once(app.as_path())
        .chain(scripts.iter().map(|path| path.as_path()))
        .collect();
    sk_runtime::redjs::aot::reserve_macho_room(&paths);
}

fn cannot_run(error: String) -> String {
    format!(
        "this app's native image cannot run on this host ({error}). \
         Rebuild the app with `sk build --aot` from the sk that matches this host."
    )
}

fn image_directory(payload_dir: &Path) -> std::borrow::Cow<'_, Path> {
    #[cfg(target_os = "macos")]
    if payload_dir.ends_with("Contents/Resources") || payload_dir.ends_with("Contents/MacOS") {
        if let Some(contents) = payload_dir.parent() {
            if contents
                .parent()
                .and_then(Path::extension)
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
            {
                return contents.join("Frameworks").into();
            }
        }
    }
    payload_dir.into()
}

/// The image the manifest names is missing or not the one built with the app.
fn damaged(error: String) -> String {
    format!(
        "this app cannot start: {error}. Reinstall the app with every file it ships with, \
         or publish it again."
    )
}

#[cfg(feature = "prod")]
fn prepare_image(manifest: &Json, script: &str, beside: Option<&Path>) -> Result<(), String> {
    let profile =
        memory_profile(std::env::var_os("SK_AOT_MEMORY_PROFILE").as_deref()).map_err(cannot_run)?;
    let expected = field(manifest, "imageSha256").map_err(cannot_run)?;
    let (plan, id) =
        validate(manifest, script.as_bytes(), &preludes(), expected).map_err(cannot_run)?;
    if cfg!(feature = "no-interpreter") && !plan.includes_preludes {
        return Err(cannot_run("the native image requires the host to evaluate its preludes from source, but this host has no interpreter".into()));
    }
    let size = positive_integer(manifest, "imageBytes", MAX_IMAGE_BYTES as f64)
        .ok_or_else(|| cannot_run("invalid native image size".into()))? as u64;
    let (mut image, description) = application_place(manifest, beside).map_err(damaged)?;
    if image
        .size()
        .map_err(|e| damaged(format!("{description}: {e}")))?
        != size
    {
        return Err(damaged(format!(
            "the native image {description} differs from the one this app was built with: it was \
             changed or damaged after the build"
        )));
    }
    let hashed = verify(&mut image, manifest, &description).map_err(damaged)?;
    #[cfg(sk_aot_kernels)]
    kernels::prepare(manifest, &image).map_err(damaged)?;
    select(image, hashed, plan, id, profile, &description).map_err(cannot_run)?;
    if let Some(offset) = positive_integer(manifest, "sourceLineOffset", u32::MAX as f64) {
        let _ = SOURCE_LINE_OFFSET.set(offset as u32);
    }
    Ok(())
}

static SOURCE_LINE_OFFSET: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Lines of the image's input script before app.prod.js, from a manifest that records them.
pub(crate) fn source_line_offset() -> Option<u32> {
    SOURCE_LINE_OFFSET.get().copied()
}

pub(crate) fn selected() -> bool {
    PLAN.with(|plan| plan.borrow().is_some())
}

#[cfg(not(feature = "no-interpreter"))]
pub(crate) fn includes_preludes() -> bool {
    PLAN.with(|plan| plan.borrow().as_ref().is_some_and(|p| p.includes_preludes))
}

pub(crate) fn boot(rt: &JsRuntime) -> Result<bool, String> {
    let Some(entry) = PLAN.with(|plan| plan.borrow().as_ref().map(|p| p.entry)) else {
        return Ok(false);
    };
    let ctx = rt.ctx();
    // JS sees the realm's globalThis proxy, not JSC's raw JSGlobalObject.
    // Preserve identity for host WeakMaps and window/document event routing.
    let host = ctx
        .global_get("globalThis")
        .map_err(|error| error.to_string())?;
    ctx.global_set("__SK_AOT_HOST__", host)
        .map_err(|e| e.to_string())?;
    let started = std::time::Instant::now();
    match ctx.run_aot_module(entry) {
        Ok(aot::ModuleEvaluation::Fulfilled(_)) => {
            eprintln!(
                "[native-aot] application native entry completed in {} ms",
                started.elapsed().as_millis()
            );
            Ok(true)
        }
        Ok(aot::ModuleEvaluation::Pending(promise)) => {
            crate::observe_entry(rt, promise).map_err(|error| error.to_string())?;
            Ok(true)
        }
        Err(Error::Exception(value)) => {
            let e = rt.describe(value);
            Err(format!("{}\n{}", e.header, e.stack))
        }
        Err(error) => Err(error.to_string()),
    }
}
#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    fn a_static_or_file_payload_uses_the_bundle_frameworks() {
        use std::path::Path;
        for relative in ["Contents/Resources", "Contents/MacOS"] {
            let dir = Path::new("/work/My.APP").join(relative);
            assert_eq!(
                super::image_directory(&dir).as_ref(),
                Path::new("/work/My.APP/Contents/Frameworks")
            );
        }
        let external = Path::new("/work/Contents/Resources");
        assert_eq!(super::image_directory(external).as_ref(), external);
    }
    use super::*;
    struct TempArtifact(std::path::PathBuf);
    impl TempArtifact {
        fn new(bytes: &[u8]) -> Self {
            use std::io::Write;
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "sk-aot-manifest-{}-{}.bin",
                std::process::id(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            file.write_all(bytes).unwrap();
            Self(path)
        }
    }
    impl Drop for TempArtifact {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn verified_image_handle_pins_original_bytes_across_atomic_replacement() {
        let artifact = TempArtifact::new(b"trusted native image");
        let mut image = open_image(&artifact.0).unwrap();
        assert_eq!(
            aot::digest_reader(&mut image).unwrap(),
            aot::digest_hex(b"trusted native image")
        );
        assert!(std::fs::OpenOptions::new()
            .write(true)
            .open(&artifact.0)
            .is_err());
        let old = TempArtifact::new(b"placeholder");
        std::fs::remove_file(&old.0).unwrap();
        std::fs::rename(&artifact.0, &old.0).unwrap();
        std::fs::write(&artifact.0, b"a new artifact at the same path").unwrap();
        use std::io::Seek;
        image.rewind().unwrap();
        assert_eq!(
            aot::digest_reader(&mut image).unwrap(),
            aot::digest_hex(b"trusted native image")
        );
        assert!(std::fs::OpenOptions::new()
            .write(true)
            .open(&old.0)
            .is_err());
        drop(image);
        assert!(std::fs::OpenOptions::new().write(true).open(&old.0).is_ok());
    }
    fn valid() -> Json {
        Json::obj(vec![
            ("schema", Json::s(SCHEMA)),
            ("version", Json::n(1.0)),
            ("stage", Json::s("native-image")),
            ("kind", Json::s("application")),
            ("target", Json::s(TARGET)),
            ("frontend", Json::s(aot::FRONTEND_REVISION)),
            ("engine", Json::s(aot::ENGINE_VERSION)),
            ("tableId", Json::s(aot::BUILD_TABLE_ID)),
            ("compileOptions", Json::s(aot::COMPILE_OPTIONS)),
            ("transform", Json::s(TRANSFORM)),
            ("sourceBundleSha256", Json::s(aot::digest_hex(b"bundle"))),
            ("preludeSha256", Json::s(aot::digest_hex(b"preludes"))),
            ("imageSha256", Json::s(aot::digest_hex(b"image"))),
            ("imageBytes", Json::n(5.0)),
            ("image", Json::s("app.image.dll")),
            ("entry", Json::n(1.0)),
            ("identity", Json::s("00000000000000000000000000000000")),
        ])
    }
    fn change(document: &mut Json, name: &str, value: Json) {
        let Json::Obj(entries) = document else {
            unreachable!()
        };
        *entries.iter_mut().find(|(key, _)| key == name).unwrap() = (name.to_string(), value);
    }
    #[test]
    fn rejects_stale_artifacts_before_loading_native_code() {
        assert!(validate(&valid(), b"bundle", b"preludes", &aot::digest_hex(b"image")).is_ok());
        for name in [
            "kind",
            "target",
            "frontend",
            "engine",
            "tableId",
            "compileOptions",
            "transform",
            "sourceBundleSha256",
            "preludeSha256",
            "imageSha256",
        ] {
            let mut document = valid();
            change(&mut document, name, Json::s("stale"));
            assert!(validate(
                &document,
                b"bundle",
                b"preludes",
                &aot::digest_hex(b"image")
            )
            .is_err());
        }
        assert!(validate(
            &valid(),
            b"changed",
            b"preludes",
            &aot::digest_hex(b"image")
        )
        .is_err());
        assert!(validate(
            &valid(),
            b"bundle",
            b"preludes",
            &aot::digest_hex(b"corrupt")
        )
        .is_err());
    }
    #[test]
    fn only_the_application_transforms_can_include_the_host_preludes() {
        for (transform, expected) in [
            (TRANSFORM, Some(false)),
            (APP_PRELUDES_TRANSFORM, Some(true)),
            (CLOSED_APP_TRANSFORM, Some(true)),
        ] {
            let mut document = valid();
            change(&mut document, "transform", Json::s(transform));
            let result = validate(
                &document,
                b"bundle",
                b"preludes",
                &aot::digest_hex(b"image"),
            );
            let result = result
                .ok()
                .map(|(plan, _)| (plan.includes_preludes, plan.closed));
            assert_eq!(
                result,
                expected.map(|preludes| (preludes, transform == CLOSED_APP_TRANSFORM))
            );
        }
    }
    #[cfg(feature = "no-interpreter")]
    #[test]
    fn legacy_app_image_is_refused_before_loading_a_file_or_starting_jsc() {
        let mut document = valid();
        change(
            &mut document,
            "preludeSha256",
            Json::s(aot::digest_hex(&preludes())),
        );
        assert!(prepare_image(&document, "bundle", None)
            .unwrap_err()
            .contains("this host has no interpreter"));
    }
    #[test]
    fn entries_are_finite_positive_one_based_ids() {
        for entry in [
            0.0,
            -1.0,
            1.5,
            f64::NAN,
            f64::INFINITY,
            u32::MAX as f64 + 1.0,
        ] {
            let mut document = valid();
            change(&mut document, "entry", Json::n(entry));
            assert!(validate(
                &document,
                b"bundle",
                b"preludes",
                &aot::digest_hex(b"image")
            )
            .is_err());
        }
    }
    #[test]
    fn host_identity_names_what_validate_requires() {
        let host = host_identity();
        assert_eq!(
            host.get("preludeScripts"),
            Some(&Json::arr(vec![
                Json::s(crate::PRELUDE_JS),
                Json::s(crate::WINDOW_PRELUDE_JS)
            ]))
        );
        let mut document = valid();
        for name in [
            "target",
            "frontend",
            "engine",
            "tableId",
            "compileOptions",
            "transform",
            "preludeSha256",
        ] {
            let value = host.get(name).and_then(Json::as_str).unwrap().to_string();
            change(&mut document, name, Json::s(value));
        }
        assert!(validate(
            &document,
            b"bundle",
            &preludes(),
            &aot::digest_hex(b"image")
        )
        .is_ok());
    }

    fn payload(entries: &[(u16, &str, &[u8])]) -> crate::payload::AppPayload {
        crate::payload::AppPayload::from_bytes(sk_payload::write_unaligned(entries)).unwrap()
    }
    #[test]
    fn the_application_manifest_is_found_beside_its_script_in_the_payload() {
        use sk_payload::{kind, name};
        let manifest = valid().to_json();
        let full = payload(&[
            (kind::SCRIPT, name::SCRIPT, b"bundle"),
            (
                kind::NATIVE_MANIFEST,
                name::NATIVE_MANIFEST,
                manifest.as_bytes(),
            ),
        ]);
        let (found, script) = application_image(&full).unwrap().unwrap();
        assert_eq!(field(&found, "kind").unwrap(), "application");
        assert_eq!(script, "bundle");

        let plain = payload(&[(kind::SCRIPT, name::SCRIPT, b"bundle")]);
        assert!(application_image(&plain).unwrap().is_none());

        let no_script = payload(&[(
            kind::NATIVE_MANIFEST,
            name::NATIVE_MANIFEST,
            manifest.as_bytes(),
        )]);
        assert!(application_image(&no_script).is_err());
        let broken = payload(&[
            (kind::SCRIPT, name::SCRIPT, b"bundle"),
            (kind::NATIVE_MANIFEST, name::NATIVE_MANIFEST, b"{"),
        ]);
        assert!(application_image(&broken).is_err());
    }
    #[test]
    fn an_application_container_is_a_plain_file_beside_the_payload() {
        let mut document = valid();
        if let Json::Obj(entries) = &mut document {
            entries.push(("place".into(), Json::s("beside")));
        }
        for name in [
            "",
            "../app.image.dll",
            r"x\app.image.dll",
            "C:app.image.dll",
            ".hidden",
        ] {
            change(&mut document, "image", Json::s(name));
            let error = application_place(&document, Some(Path::new("probe")))
                .err()
                .unwrap();
            assert!(error.contains("not a plain file name"), "{name:?}: {error}");
        }
        change(&mut document, "image", Json::s("app.image.dll"));
        let error = application_place(&document, Some(Path::new("probe-missing")))
            .err()
            .unwrap();
        assert!(error.contains("is missing"), "{error}");
        change(&mut document, "place", Json::s("cache"));
        assert!(application_place(&document, None).is_err());
    }
}
