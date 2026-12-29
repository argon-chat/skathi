use crate::json::Json;
use sha2::{Digest, Sha256};

pub(crate) const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

#[cfg(not(feature = "mini"))]
pub(crate) fn compiler() -> [&'static str; 4] {
    use sk_runtime::redjs::aot;
    [
        aot::FRONTEND_REVISION,
        aot::ENGINE_VERSION,
        aot::BUILD_TABLE_ID,
        aot::COMPILE_OPTIONS,
    ]
}

#[cfg(feature = "mini")]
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
        concat!(
            "x86_64;references=narrow;image=pic;threads=1;default-options@",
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

pub(crate) struct Plan {
    pub(crate) entry: u32,
    pub(crate) includes_preludes: bool,
    pub(crate) closed: bool,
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
    equal(manifest, "target", TARGET)?;
    equal(manifest, "frontend", frontend)?;
    equal(manifest, "engine", engine)?;
    equal(manifest, "tableId", table_id)?;
    equal(manifest, "compileOptions", options)?;
    let transform = field(manifest, "transform")?;
    let includes_preludes = match transform {
        TRANSFORM => false,
        APP_PRELUDES_TRANSFORM | CLOSED_APP_TRANSFORM => true,
        _ => return Err("unsupported native AOT transform for this image kind".into()),
    };
    equal(manifest, "preludeSha256", &digest_hex(preludes))?;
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

pub(crate) const MAX_MANIFEST_BYTES: u64 = 65_536;
