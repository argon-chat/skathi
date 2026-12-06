//! `skathi:gpu`'s native half: `loadShader(device, shader)` reads the set an imported `.slang`
//! compiled to, from the payload or, in dev, fresh from `<dist>/shaders`, and makes its module and layouts.

use std::ffi::c_void;

use sk_runtime::redjs::webapi::domexception;
use sk_runtime::redjs::webapi::util::*;

use super::support::*;

/// The reflection format this host reads; `sk` writes it as `SET_VERSION` in packages/cli/effects/gpu-shader.ts.
#[cfg(feature = "webgpu")]
const SET_VERSION: f64 = 1.0;

#[cfg(feature = "webgpu")]
mod set {
    use std::num::NonZeroU64;

    use sk_runtime::redjs_webgpu::shader_set::{SetEntry, SetGroup};
    use sk_runtime::redjs_webgpu::video::wgpu;

    use crate::json::Json;

    pub(super) enum SetError {
        Version(f64),
        Invalid(String),
    }

    fn invalid<T>(what: &str) -> Result<T, SetError> {
        Err(SetError::Invalid(what.to_string()))
    }

    fn text<'a>(o: &'a Json, key: &str, default: &'a str) -> &'a str {
        o.get(key).and_then(Json::as_str).unwrap_or(default)
    }

    fn uint(o: &Json, key: &str) -> Result<u32, SetError> {
        match o.get(key).and_then(Json::as_f64) {
            Some(n) if n >= 0.0 && n.fract() == 0.0 && n <= u32::MAX as f64 => Ok(n as u32),
            _ => invalid(key),
        }
    }

    fn view(o: &Json) -> Result<wgpu::TextureViewDimension, SetError> {
        Ok(match text(o, "viewDimension", "2d") {
            "1d" => wgpu::TextureViewDimension::D1,
            "2d" => wgpu::TextureViewDimension::D2,
            "2d-array" => wgpu::TextureViewDimension::D2Array,
            "cube" => wgpu::TextureViewDimension::Cube,
            "cube-array" => wgpu::TextureViewDimension::CubeArray,
            "3d" => wgpu::TextureViewDimension::D3,
            _ => return invalid("viewDimension"),
        })
    }

    fn storage_format(name: &str) -> Option<wgpu::TextureFormat> {
        use wgpu::TextureFormat as F;
        Some(match name {
            "r8unorm" => F::R8Unorm,
            "r8snorm" => F::R8Snorm,
            "r8uint" => F::R8Uint,
            "r8sint" => F::R8Sint,
            "rg8unorm" => F::Rg8Unorm,
            "rg8snorm" => F::Rg8Snorm,
            "rg8uint" => F::Rg8Uint,
            "rg8sint" => F::Rg8Sint,
            "rgba8unorm" => F::Rgba8Unorm,
            "rgba8snorm" => F::Rgba8Snorm,
            "rgba8uint" => F::Rgba8Uint,
            "rgba8sint" => F::Rgba8Sint,
            "bgra8unorm" => F::Bgra8Unorm,
            "r16uint" => F::R16Uint,
            "r16sint" => F::R16Sint,
            "r16float" => F::R16Float,
            "rg16uint" => F::Rg16Uint,
            "rg16sint" => F::Rg16Sint,
            "rg16float" => F::Rg16Float,
            "rgba16uint" => F::Rgba16Uint,
            "rgba16sint" => F::Rgba16Sint,
            "rgba16float" => F::Rgba16Float,
            "r32uint" => F::R32Uint,
            "r32sint" => F::R32Sint,
            "r32float" => F::R32Float,
            "rg32uint" => F::Rg32Uint,
            "rg32sint" => F::Rg32Sint,
            "rg32float" => F::Rg32Float,
            "rgba32uint" => F::Rgba32Uint,
            "rgba32sint" => F::Rgba32Sint,
            "rgba32float" => F::Rgba32Float,
            "rgb10a2uint" => F::Rgb10a2Uint,
            "rgb10a2unorm" => F::Rgb10a2Unorm,
            "rg11b10ufloat" => F::Rg11b10Ufloat,
            _ => return None,
        })
    }

    fn binding_type(layout: &Json) -> Result<wgpu::BindingType, SetError> {
        if let Some(b) = layout.get("buffer") {
            let ty = match text(b, "type", "uniform") {
                "uniform" => wgpu::BufferBindingType::Uniform,
                "storage" => wgpu::BufferBindingType::Storage { read_only: false },
                "read-only-storage" => wgpu::BufferBindingType::Storage { read_only: true },
                _ => return invalid("buffer.type"),
            };
            return Ok(wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: b.get("hasDynamicOffset") == Some(&Json::Bool(true)),
                min_binding_size: NonZeroU64::new(uint(b, "minBindingSize")? as u64),
            });
        }
        if let Some(s) = layout.get("sampler") {
            return Ok(wgpu::BindingType::Sampler(
                match text(s, "type", "filtering") {
                    "filtering" => wgpu::SamplerBindingType::Filtering,
                    "non-filtering" => wgpu::SamplerBindingType::NonFiltering,
                    "comparison" => wgpu::SamplerBindingType::Comparison,
                    _ => return invalid("sampler.type"),
                },
            ));
        }
        if let Some(t) = layout.get("texture") {
            let sample_type = match text(t, "sampleType", "float") {
                "float" => wgpu::TextureSampleType::Float { filterable: true },
                "unfilterable-float" => wgpu::TextureSampleType::Float { filterable: false },
                "depth" => wgpu::TextureSampleType::Depth,
                "sint" => wgpu::TextureSampleType::Sint,
                "uint" => wgpu::TextureSampleType::Uint,
                _ => return invalid("texture.sampleType"),
            };
            return Ok(wgpu::BindingType::Texture {
                sample_type,
                view_dimension: view(t)?,
                multisampled: t.get("multisampled") == Some(&Json::Bool(true)),
            });
        }
        if let Some(t) = layout.get("storageTexture") {
            let access = match text(t, "access", "write-only") {
                "write-only" => wgpu::StorageTextureAccess::WriteOnly,
                "read-only" => wgpu::StorageTextureAccess::ReadOnly,
                "read-write" => wgpu::StorageTextureAccess::ReadWrite,
                _ => return invalid("storageTexture.access"),
            };
            let Some(format) = storage_format(text(t, "format", "")) else {
                return invalid("storageTexture.format");
            };
            return Ok(wgpu::BindingType::StorageTexture {
                access,
                format,
                view_dimension: view(t)?,
            });
        }
        if layout.get("externalTexture").is_some() {
            return Ok(wgpu::BindingType::ExternalTexture);
        }
        invalid("layout")
    }

    /// Whether `wgsl` is the WGSL the reflection was written with; None when the reflection is not JSON.
    pub(super) fn describes(reflection: &str, wgsl: &str) -> Option<bool> {
        use sha2::{Digest, Sha256};
        let root = crate::json::parse(reflection)?;
        Some(
            match root
                .get("header")
                .and_then(|h| h.get("wgslSha256"))
                .and_then(Json::as_str)
            {
                Some(hash) => hash == hex::encode(Sha256::digest(wgsl.as_bytes())),
                None => true,
            },
        )
    }

    /// The bind groups of a set's reflection file. Blobs are for other paths and are not read here.
    pub(super) fn groups(reflection: &str) -> Result<Vec<SetGroup>, SetError> {
        let Some(root) = crate::json::parse(reflection) else {
            return invalid("JSON");
        };
        match root.get("version").and_then(Json::as_f64) {
            Some(v) if v == super::SET_VERSION => {}
            Some(v) => return Err(SetError::Version(v)),
            None => return invalid("version"),
        }
        let mut out = Vec::new();
        for g in root
            .get("groups")
            .and_then(Json::as_arr)
            .unwrap_or_default()
        {
            let mut entries = Vec::new();
            for e in g.get("entries").and_then(Json::as_arr).unwrap_or_default() {
                let bits = uint(e, "visibility")?;
                let Some(visibility) =
                    wgpu::wgt::ShaderStagesWebGPU::from_bits(bits).map(wgpu::ShaderStages::from)
                else {
                    return invalid("visibility");
                };
                entries.push(SetEntry {
                    name: text(e, "name", "").to_string(),
                    binding: uint(e, "binding")?,
                    visibility,
                    ty: binding_type(e.get("layout").unwrap_or(&Json::Null))?,
                });
            }
            out.push(SetGroup {
                name: text(g, "name", "").to_string(),
                index: uint(g, "group")?,
                entries,
            });
        }
        Ok(out)
    }
}

/// A set key names a file under the sets' folder: relative, `/`-separated, no `.` or `..` segment, no drive.
#[cfg_attr(not(feature = "webgpu"), allow(dead_code))]
fn is_set_key(key: &str) -> bool {
    !key.is_empty()
        && !key.contains(['\\', '\0'])
        && key
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
        && !key.split('/').next().is_some_and(|s| s.contains(':'))
        && std::path::Path::new(key)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// The WGSL and the reflection of a set: from the payload when the app has one, else from the dev build's
/// output. An error is the DOMException's name and message.
#[cfg(feature = "webgpu")]
fn read_set(key: &str) -> Result<(String, String), (&'static str, String)> {
    let not_found = |message: String| ("NotFoundError", message);
    if let Some(loaded) = crate::payload::get() {
        let read = |ext: &str| {
            let file = format!("{key}.{ext}");
            let bytes = loaded.payload.shader(&file).ok_or_else(|| {
                not_found(format!(
                    "the app has no compiled shader {file}: rebuild it with sk build"
                ))
            })?;
            String::from_utf8(bytes.to_vec())
                .map_err(|_| not_found(format!("the shader {file} is not UTF-8")))
        };
        return Ok((read("wgsl")?, read("json")?));
    }
    let read = |ext: &str| {
        let path = crate::slot::path("shaders").join(format!("{key}.{ext}"));
        std::fs::read_to_string(&path).map_err(|e| {
            not_found(format!(
                "the compiled shader {} cannot be read ({e}): import the .slang file so sk compiles it",
                path.display()
            ))
        })
    };
    // sk dev rewrites both files when the shader changes, and may be doing so now.
    let mut attempt = 0;
    loop {
        let json = read("json")?;
        let wgsl = read("wgsl")?;
        attempt += 1;
        match set::describes(&json, &wgsl) {
            Some(true) => return Ok((wgsl, json)),
            None if attempt == 20 => return Ok((wgsl, json)),
            Some(false) if attempt == 20 => {
                return Err((
                    "InvalidStateError",
                    format!(
                        "the compiled shader {key} is not the WGSL its reflection describes: save the .slang file \
                         so sk dev compiles it again"
                    ),
                ));
            }
            _ => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    }
}

#[cfg(feature = "webgpu")]
std_fn!(fn load_shader(g, args) {
    use sk_runtime::redjs_webgpu::shader_set;

    let device = args.arg(0).0;
    let shader = args.arg(1).0;
    if kind(g, shader) < 8 {
        return type_error(g, "loadShader(device, shader) takes the default import of a .slang file");
    }
    let key = string(g, get(g, shader, "key"), "shader.key")?;
    if !is_set_key(&key) {
        return type_error(g, "loadShader(device, shader) takes the default import of a .slang file");
    }
    let (wgsl, json) = match read_set(&key) {
        Ok(files) => files,
        Err((name, message)) => return Ok(domexception::throw(g, name, &message)),
    };
    let groups = match set::groups(&json) {
        Ok(groups) => groups,
        Err(set::SetError::Version(v)) => {
            let message = format!(
                "the shader {key} was compiled by an sk that writes shader sets of format {v}, and this host \
                 reads format {SET_VERSION}: rebuild the app with the sk that matches this host"
            );
            return Ok(domexception::throw(g, "NotSupportedError", &message));
        }
        Err(set::SetError::Invalid(what)) => {
            let message = format!("the reflection of the shader {key} is damaged ({what}): rebuild the app");
            return Ok(domexception::throw(g, "DataError", &message));
        }
    };
    Ok(shader_set::load(g, device, shader_set::SetSource { label: key, wgsl, groups }))
});

#[cfg(not(feature = "webgpu"))]
std_fn!(fn load_shader(g, _args) {
    Ok(domexception::throw(
        g,
        "NotSupportedError",
        "skathi:gpu loadShader needs WebGPU, and this host was built without it",
    ))
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        static_fn(g, module, "loadShader", 2, load_shader);
        define(g, std, "gpu", module, 0);
    }
}

#[cfg(all(test, feature = "webgpu"))]
mod tests;
