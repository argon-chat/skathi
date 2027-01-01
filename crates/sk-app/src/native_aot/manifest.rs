use crate::json::Json;
use sha2::{Digest, Sha256};

pub(crate) const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

pub(crate) fn compiler() -> [&'static str; 4] {
    use sk_mini_runtime::aot;
    let engine = env!("SK_JSC_PIN");
    assert_eq!(
        aot::ENGINE_VERSION,
        engine,
        "AOT toolchain and redjs pins differ"
    );
    [
        aot::FRONTEND_REVISION,
        engine,
        aot::BUILD_TABLE_ID,
        #[cfg(windows)]
        concat!(
            "x86_64;references=narrow;image=pic;threads=1;default-options@",
            env!("SK_JSC_PIN")
        ),
        #[cfg(target_os = "linux")]
        concat!(
            "x86_64;os=linux;references=narrow;image=pic;threads=1;default-options@",
            env!("SK_JSC_PIN")
        ),
        #[cfg(target_os = "macos")]
        concat!(
            "aarch64;os=macos;references=narrow;image=pic;threads=1;default-options@",
            env!("SK_JSC_PIN")
        ),
    ]
}

pub(crate) fn digest_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) const SCHEMA: &str = "skathi.native-aot";
pub(crate) const TRANSFORM: &str = "opaque-host-v1";
pub(crate) const APP_PRELUDES_TRANSFORM: &str = "opaque-host-preludes-v2";
pub(crate) const CLOSED_APP_TRANSFORM: &str = "opaque-host-closed-preludes-v3";
pub(crate) const TARGET: &str = env!("SK_AOT_TARGET");
#[cfg(target_os = "macos")]
pub(super) const APP_IMAGE: &str = "app.image.dylib";

pub(crate) struct Plan {
    pub(crate) entry: u32,
    pub(crate) kernel_sha256: Option<String>,
    pub(crate) closed: bool,
    pub(crate) source: Source,
}

pub(crate) struct Source {
    pub(crate) bundle_sha256: [u8; 32],
    pub(crate) line_offset: u32,
    pub(crate) line_count: Option<u32>,
}

fn source(manifest: &Json) -> Result<Source, String> {
    let mut bundle_sha256 = [0; 32];
    hex::decode_to_slice(field(manifest, "sourceBundleSha256")?, &mut bundle_sha256)
        .map_err(|_| "Invalid source bundle digest. Rebuild the app.")?;
    let line_offset = match manifest.get("sourceLineOffset") {
        None | Some(Json::Num(0.0)) => 0,
        Some(_) => positive_integer(manifest, "sourceLineOffset", u32::MAX as f64)
            .ok_or("Invalid source line offset. Rebuild the app.")? as u32,
    };
    let line_count = match manifest.get("sourceLineCount") {
        None => None,
        Some(_) => Some(
            positive_integer(
                manifest,
                "sourceLineCount",
                f64::from(u32::MAX - line_offset),
            )
            .ok_or("Invalid source line count. Rebuild the app.")? as u32,
        ),
    };
    Ok(Source {
        bundle_sha256,
        line_offset,
        line_count,
    })
}

pub(crate) fn field<'a>(manifest: &'a Json, name: &str) -> Result<&'a str, String> {
    manifest
        .get(name)
        .and_then(Json::as_str)
        .ok_or_else(|| format!("native AOT manifest lacks {name}"))
}
pub(crate) fn equal(manifest: &Json, name: &str, expected: &str) -> Result<(), String> {
    if field(manifest, name)? == expected {
        Ok(())
    } else {
        Err(format!("native AOT {name} differs from this host build"))
    }
}
pub(crate) fn identity(text: &str) -> Result<[u8; 16], String> {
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
pub(crate) fn positive_integer(manifest: &Json, name: &str, max: f64) -> Option<f64> {
    manifest
        .get(name)
        .and_then(Json::as_f64)
        .filter(|n| n.is_finite() && *n >= 1.0 && *n <= max && n.fract() == 0.0)
}

pub(crate) fn preludes() -> Vec<u8> {
    let mut preludes = crate::PRELUDE_JS.as_bytes().to_vec();
    preludes.push(0);
    preludes.extend_from_slice(crate::WINDOW_PRELUDE_JS.as_bytes());
    preludes
}

/// What an image must have been compiled against to run on this host; `--sk-host-info` reports it.
pub(crate) fn host_identity() -> Json {
    let [frontend, engine, table_id, options] = compiler();
    Json::obj(vec![
        ("target", Json::s(TARGET)),
        ("frontend", Json::s(frontend)),
        ("engine", Json::s(engine)),
        ("tableId", Json::s(table_id)),
        ("compileOptions", Json::s(options)),
        ("transform", Json::s(TRANSFORM)),
        ("closedTransform", Json::s(CLOSED_APP_TRANSFORM)),
        ("preludeSha256", Json::s(digest_hex(&preludes()))),
        (
            "preludeScripts",
            Json::arr(vec![
                Json::s(crate::PRELUDE_JS),
                Json::s(crate::WINDOW_PRELUDE_JS),
            ]),
        ),
    ])
}

pub(super) fn check_scripts(manifest: &Json, scripts: Option<&str>) -> Result<(), String> {
    // The digest is optional for compatibility with existing workloads.
    if let Some(expected) = manifest.get("scriptsManifestSha256") {
        let text = scripts.ok_or("Missing native script manifest. Rebuild the app.")?;
        if text.len() > super::scripts::MAX_MANIFEST_BYTES
            || expected.as_str() != Some(&digest_hex(text.as_bytes()))
        {
            return Err(
                "The app manifest differs from the native script manifest. Rebuild the app.".into(),
            );
        }
    }
    Ok(())
}

pub(crate) fn validate_image(
    manifest: &Json,
    preludes: &[u8],
    image_digest: &str,
) -> Result<(Plan, [u8; 16]), String> {
    let [frontend, engine, table_id, options] = compiler();
    equal(manifest, "schema", SCHEMA)?;
    if manifest.get("version").and_then(Json::as_f64) != Some(1.0) {
        return Err("unsupported AOT manifest version".into());
    }
    equal(manifest, "stage", "native-image")?;
    equal(manifest, "kind", "application")?;
    #[cfg(target_os = "macos")]
    {
        equal(manifest, "place", "beside")?;
        equal(manifest, "image", APP_IMAGE)?;
    }
    equal(manifest, "target", TARGET)?;
    equal(manifest, "frontend", frontend)?;
    equal(manifest, "engine", engine)?;
    equal(manifest, "tableId", table_id)?;
    equal(manifest, "compileOptions", options)?;
    let transform = field(manifest, "transform")?;
    if !matches!(transform, APP_PRELUDES_TRANSFORM | CLOSED_APP_TRANSFORM) {
        return Err(
            "The AOT image must include the host preludes. Rebuild the app with sk build --aot."
                .into(),
        );
    }
    equal(manifest, "preludeSha256", &digest_hex(preludes))?;
    equal(manifest, "imageSha256", image_digest)?;
    let entry =
        positive_integer(manifest, "entry", u32::MAX as f64).ok_or("invalid AOT entry")? as u32;
    let id = identity(field(manifest, "identity")?)?;
    Ok((
        Plan {
            entry,
            source: source(manifest)?,
            kernel_sha256: match manifest.get("kernelF32Sha256") {
                Some(Json::Str(value)) => Some(value.clone()),
                Some(_) => return Err("Invalid SIMD kernel digest. Rebuild the app.".into()),
                None => None,
            },
            closed: transform == CLOSED_APP_TRANSFORM,
        },
        id,
    ))
}

pub(crate) const MAX_MANIFEST_BYTES: u64 = 65_536;

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest() -> Json {
        let [frontend, engine, table_id, options] = compiler();
        Json::obj(vec![
            ("schema", Json::s(SCHEMA)),
            ("version", Json::n(1.0)),
            ("stage", Json::s("native-image")),
            ("kind", Json::s("application")),
            #[cfg(target_os = "macos")]
            ("place", Json::s("beside")),
            #[cfg(target_os = "macos")]
            ("image", Json::s(APP_IMAGE)),
            ("target", Json::s(TARGET)),
            ("frontend", Json::s(frontend)),
            ("engine", Json::s(engine)),
            ("tableId", Json::s(table_id)),
            ("compileOptions", Json::s(options)),
            ("transform", Json::s(APP_PRELUDES_TRANSFORM)),
            ("sourceBundleSha256", Json::s(digest_hex(b"source"))),
            ("sourceLineOffset", Json::n(12.0)),
            ("preludeSha256", Json::s(digest_hex(b"preludes"))),
            ("imageSha256", Json::s(digest_hex(b"image"))),
            ("entry", Json::n(1.0)),
            ("identity", Json::s("00000000000000000000000000000000")),
        ])
    }

    fn validate(name: &str, value: Json) -> Result<Plan, String> {
        let mut document = manifest();
        let Json::Obj(entries) = &mut document else {
            unreachable!()
        };
        entries.retain(|(key, _)| key != name);
        entries.push((name.to_owned(), value));
        validate_image(&document, b"preludes", &digest_hex(b"image")).map(|(plan, _)| plan)
    }

    #[test]
    fn rejects_stale_artifacts_before_loading_native_code() {
        for name in [
            "schema",
            #[cfg(target_os = "macos")]
            "place",
            #[cfg(target_os = "macos")]
            "image",
            "stage",
            "kind",
            "target",
            "frontend",
            "engine",
            "tableId",
            "compileOptions",
            "transform",
            "sourceBundleSha256",
            "sourceLineOffset",
            "sourceLineCount",
            "preludeSha256",
            "imageSha256",
            "identity",
        ] {
            assert!(validate(name, Json::s("stale")).is_err(), "{name}");
        }
    }

    #[test]
    fn only_images_with_compiled_preludes_can_run() {
        assert!(validate("transform", Json::s(TRANSFORM)).is_err());
        for (transform, closed) in [
            (APP_PRELUDES_TRANSFORM, false),
            (CLOSED_APP_TRANSFORM, true),
        ] {
            let plan = validate("transform", Json::s(transform)).unwrap();
            assert_eq!(plan.closed, closed);
            assert_eq!(plan.entry, 1);
            assert!(plan.kernel_sha256.is_none());
        }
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
            assert!(validate("entry", Json::n(entry)).is_err());
        }
    }

    #[test]
    fn source_locations_survive_omitting_the_bundle() {
        let plan = validate("sourceLineCount", Json::n(5.0)).unwrap();
        assert_eq!(
            hex::encode(plan.source.bundle_sha256),
            digest_hex(b"source")
        );
        assert_eq!(plan.source.line_offset, 12);
        assert_eq!(plan.source.line_count, Some(5));
        let old = validate("sourceLineOffset", Json::n(0.0)).unwrap();
        assert_eq!(old.source.line_offset, 0);
        assert_eq!(old.source.line_count, None);
        assert!(validate("sourceLineCount", Json::n(u32::MAX)).is_err());
    }

    #[test]
    fn app_requires_the_script_manifest_it_was_built_with() {
        let app = Json::obj(vec![(
            "scriptsManifestSha256",
            Json::s(digest_hex(b"scripts")),
        )]);
        assert!(check_scripts(&app, Some("scripts")).is_ok());
        assert!(check_scripts(&app, None).is_err());
        assert!(check_scripts(&app, Some("other")).is_err());
        assert!(check_scripts(&manifest(), None).is_ok());
        assert!(check_scripts(&manifest(), Some("legacy")).is_ok());
    }

    #[test]
    fn mapped_kernels_require_their_manifest_digest() {
        let expected = digest_hex(b"kernel");
        let plan = validate("kernelF32Sha256", Json::s(&expected)).unwrap();
        assert_eq!(plan.kernel_sha256, Some(expected));
        assert!(validate("kernelF32Sha256", Json::Null).is_err());
    }

    #[test]
    fn host_advertises_the_preludes_the_compiler_must_embed() {
        let host = host_identity();
        assert_eq!(
            host.get("preludeScripts"),
            Some(&Json::arr(vec![
                Json::s(crate::PRELUDE_JS),
                Json::s(crate::WINDOW_PRELUDE_JS)
            ]))
        );
        assert_eq!(
            host.get("preludeSha256"),
            Some(&Json::s(digest_hex(&preludes())))
        );
    }
}
