//! `skathi:gpu`'s native half: `loadShader(device, shader)` reads the set an imported `.slang`
//! compiled to, from the payload or, in dev, fresh from `<dist>/shaders`, and makes its module and layouts.

use std::ffi::c_void;

use sk_runtime::redjs::trim;
use sk_runtime::redjs::webapi::domexception;
use sk_runtime::redjs::webapi::util::*;

use super::support::*;

/// The reflection format this host reads; `sk` writes it as `SET_VERSION` in packages/cli/effects/gpu-shader.ts.
#[cfg(feature = "webgpu")]
const SET_VERSION: f64 = 1.0;

#[cfg(feature = "webgpu")]
mod set {
    use std::collections::HashMap;
    use std::num::{NonZeroU32, NonZeroU64};
    use std::sync::Arc;

    use sk_runtime::redjs_webgpu::shader_set::{
        vertex_format, Backend, Blob, BlobHeader, BlobKey, Blobs, EntryInterface, Fact, Io,
        SetEntry, SetGroup, SetPass, Stage, VertexBufferKey,
    };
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
        if layout.get("accelerationStructure").is_some() {
            return Ok(wgpu::BindingType::AccelerationStructure {
                vertex_return: false,
            });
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

    /// The revision of a set: the `sourceSha256` its reflection was written with.
    pub(super) fn revision(reflection: &str) -> Option<String> {
        let root = crate::json::parse(reflection)?;
        Some(
            root.get("header")?
                .get("sourceSha256")?
                .as_str()?
                .to_string(),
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
                let count = match e.get("count") {
                    None => None,
                    Some(_) => Some(
                        NonZeroU32::new(uint(e, "count")?)
                            .ok_or(SetError::Invalid("count".into()))?,
                    ),
                };
                entries.push(SetEntry {
                    name: text(e, "name", "").to_string(),
                    binding: uint(e, "binding")?,
                    visibility,
                    ty: binding_type(e.get("layout").unwrap_or(&Json::Null))?,
                    count,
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

    /// The device features the set needs.
    pub(super) fn features(reflection: &str) -> Result<Vec<String>, SetError> {
        let Some(root) = crate::json::parse(reflection) else {
            return invalid("JSON");
        };
        match root.get("features") {
            None => Ok(Vec::new()),
            Some(list) => strings(list).ok_or(SetError::Invalid("features".into())),
        }
    }

    /// The set's pass struct, by the entry points the build wrote for it.
    pub(super) fn pass(reflection: &str) -> Result<Option<SetPass>, SetError> {
        let Some(root) = crate::json::parse(reflection) else {
            return invalid("JSON");
        };
        let Some(pass) = root.get("pass") else {
            return Ok(None);
        };
        let name = |key: &'static str| identifier(pass.get(key).unwrap_or(&Json::Null)).ok_or(key);
        let parsed = match pass.get("kind").and_then(Json::as_str) {
            Some("fullscreen") => name("vertex").and_then(|vertex| {
                Ok(SetPass::Fullscreen {
                    vertex,
                    fragment: name("fragment")?,
                })
            }),
            Some("compute") => name("entryPoint").and_then(|entry_point| {
                let size = pass
                    .get("workgroupSize")
                    .and_then(Json::as_arr)
                    .filter(|s| s.len() == 3)
                    .and_then(|s| {
                        let dim = |v: &Json| {
                            v.as_f64()
                                .filter(|n| *n >= 1.0 && n.fract() == 0.0 && *n <= u32::MAX as f64)
                                .map(|n| n as u32)
                        };
                        Some([dim(&s[0])?, dim(&s[1])?, dim(&s[2])?])
                    })
                    .ok_or("workgroupSize")?;
                Ok(SetPass::Kernel {
                    entry_point,
                    workgroup_size: size,
                })
            }),
            _ => Err("pass.kind"),
        };
        parsed.map(Some).or_else(invalid)
    }

    fn opt_uint(o: &Json, key: &str) -> Option<u32> {
        uint(o, key).ok()
    }

    /// An entry point's name as WGSL and the blob formats spell one; anything else (a NUL that
    /// would end it early in a driver, say) is not a set's.
    fn identifier(v: &Json) -> Option<String> {
        let name = v.as_str()?;
        let mut chars = name.chars();
        let first = chars.next()?;
        ((first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .then(|| name.to_string())
    }

    fn strings(v: &Json) -> Option<Vec<String>> {
        v.as_arr()?
            .iter()
            .map(|s| s.as_str().map(str::to_string))
            .collect()
    }

    fn fact(v: &Json) -> Fact {
        match v {
            Json::Bool(b) => Fact::Flag(*b),
            Json::Str(s) => Fact::Text(s.clone()),
            Json::Arr(_) => strings(v).map_or_else(|| Fact::Text(v.to_json()), Fact::List),
            other => Fact::Text(other.to_json()),
        }
    }

    fn header(h: &Json) -> Option<BlobHeader> {
        let Some(Json::Obj(by_backend)) = h.get("facts") else {
            return None;
        };
        let facts = by_backend
            .iter()
            .map(|(name, facts)| {
                let Json::Obj(facts) = facts else { return None };
                let facts = facts.iter().map(|(k, v)| (k.clone(), fact(v))).collect();
                Some((Backend::from_name(name)?, facts))
            })
            .collect::<Option<_>>()?;
        Some(BlobHeader {
            naga: h.get("naga")?.as_str()?.to_string(),
            binding_scheme: opt_uint(h, "bindingScheme")?,
            capabilities: strings(h.get("capabilities")?)?,
            facts,
        })
    }

    fn io(v: &Json) -> Option<Io> {
        let ty = v.get("type")?.as_str()?.to_string();
        if v.get("location").is_some() {
            return Some(Io::Location {
                location: opt_uint(v, "location")?,
                ty,
                interpolate: v
                    .get("interpolate")
                    .and_then(Json::as_str)
                    .map(str::to_string),
                blend_src: opt_uint(v, "blendSrc"),
            });
        }
        Some(Io::Builtin {
            name: v.get("builtin")?.as_str()?.to_string(),
            ty,
        })
    }

    fn entry_interface(e: &Json) -> Option<EntryInterface> {
        let stage = match e.get("stage")?.as_str()? {
            "vertex" => Stage::Vertex,
            "fragment" => Stage::Fragment,
            "compute" => Stage::Compute,
            _ => return None,
        };
        let interface = e.get("interface")?;
        let list = |key| {
            interface
                .get(key)?
                .as_arr()?
                .iter()
                .map(io)
                .collect::<Option<Vec<_>>>()
        };
        let workgroup_size = match e.get("workgroupSize") {
            None => None,
            Some(size) => {
                let size = size.as_arr()?;
                let dim = |i: usize| {
                    let n = size.get(i)?.as_f64()?;
                    (n >= 0.0 && n.fract() == 0.0 && n <= u32::MAX as f64).then_some(n as u32)
                };
                Some([dim(0)?, dim(1)?, dim(2)?])
            }
        };
        let bindings = e.get("bindings").and_then(Json::as_arr).and_then(|b| {
            b.iter()
                .map(|b| Some((opt_uint(b, "group")?, opt_uint(b, "binding")?)))
                .collect()
        });
        Some(EntryInterface {
            name: identifier(e.get("name")?)?,
            stage,
            inputs: list("inputs")?,
            outputs: list("outputs")?,
            workgroup_size,
            workgroup_storage: opt_uint(interface, "workgroupStorage").map(u64::from),
            bindings,
        })
    }

    fn vertex_buffer(b: &Json) -> Option<Option<VertexBufferKey>> {
        if *b == Json::Null {
            return Some(None);
        }
        let mut attributes = b
            .get("attributes")?
            .as_arr()?
            .iter()
            .map(|a| {
                Some(wgpu::VertexAttribute {
                    format: vertex_format(a.get("format")?.as_str()?)?,
                    offset: u64::from(opt_uint(a, "offset")?),
                    shader_location: opt_uint(a, "shaderLocation")?,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        attributes.sort_by_key(|a| a.shader_location);
        Some(Some(VertexBufferKey {
            array_stride: u64::from(opt_uint(b, "arrayStride")?),
            step_mode: match text(b, "stepMode", "vertex") {
                "vertex" => wgpu::VertexStepMode::Vertex,
                "instance" => wgpu::VertexStepMode::Instance,
                _ => return None,
            },
            attributes,
        }))
    }

    fn blob_key(p: &Json) -> Option<BlobKey> {
        if let Some(inputs) = p.get("fragmentInputs") {
            if *inputs == Json::Null {
                return Some(BlobKey::FragmentInputs(None));
            }
            let mut read = inputs
                .as_arr()?
                .iter()
                .map(|l| {
                    l.as_f64()
                        .filter(|n| *n >= 0.0 && n.fract() == 0.0)
                        .map(|n| n as u32)
                })
                .collect::<Option<Vec<_>>>()?;
            read.sort_unstable();
            return Some(BlobKey::FragmentInputs(Some(read)));
        }
        if let Some(m) = p.get("multisampled") {
            return Some(BlobKey::Multisampled(m.as_bool()?));
        }
        if let Some(buffers) = p.get("buffers") {
            return Some(BlobKey::MetalVertex {
                buffers: buffers
                    .as_arr()?
                    .iter()
                    .map(vertex_buffer)
                    .collect::<Option<_>>()?,
                points: p.get("points")?.as_bool()?,
            });
        }
        match p {
            Json::Obj(fields) if fields.is_empty() => Some(BlobKey::Any),
            _ => None,
        }
    }

    /// A blob and the SHA-256 its bytes must have.
    fn blob(b: &Json) -> Option<(Blob, String)> {
        let file = b.get("file")?.as_str()?.to_string();
        if !super::is_set_key(&file) {
            return None;
        }
        let shader_model = match b.get("shaderModel") {
            None => None,
            Some(m) => {
                let (major, minor) = m.as_str()?.split_once('.')?;
                Some((major.parse().ok()?, minor.parse().ok()?))
            }
        };
        let blob = Blob {
            entry_point: identifier(b.get("entryPoint")?)?,
            backend: Backend::from_name(b.get("backend")?.as_str()?)?,
            key: blob_key(b.get("pipeline")?)?,
            function: identifier(b.get("function")?)?,
            file,
            shader_model,
        };
        Some((blob, b.get("sha256")?.as_str()?.to_string()))
    }

    /// The blobs a set's reflection lists, read with `read` by file name when a pipeline first runs one.
    /// `None` when it lists none, or describes them in a way this host does not read: the set then runs
    /// from its WGSL.
    pub(super) fn blobs(
        reflection: &str,
        read: impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static,
    ) -> Option<Blobs> {
        use sha2::{Digest, Sha256};
        let root = crate::json::parse(reflection)?;
        let listed = root.get("blobs")?.as_arr()?;
        if listed.is_empty() {
            return None;
        }
        let header = header(root.get("header")?)?;
        let entry_points = root
            .get("entryPoints")?
            .as_arr()?
            .iter()
            .map(entry_interface)
            .collect::<Option<Vec<_>>>()?;
        let (blobs, sums): (Vec<_>, HashMap<_, _>) = listed
            .iter()
            .map(|b| blob(b).map(|(blob, sum)| (blob.clone(), (blob.file, sum))))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .unzip();
        // sk dev may be writing a blob of a newer build: only the listed bytes run.
        let read = Arc::new(move |b: &Blob| {
            let bytes = read(&b.file)?;
            (hex::encode(Sha256::digest(&bytes)) == *sums.get(&b.file)?).then_some(bytes)
        });
        Some(Blobs {
            header,
            entry_points,
            blobs,
            read,
        })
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
/// output, which must be of `revision` when the import names one. An error is the DOMException's name and message.
#[cfg(feature = "webgpu")]
fn read_set(key: &str, revision: Option<&str>) -> Result<(String, String), (&'static str, String)> {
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
    // sk dev rewrites both files when the shader changes, and may be doing so now; the JS that imported it
    // reloads after the files are written, so until then it may be older than they are.
    let mut attempt = 0;
    loop {
        let json = read("json")?;
        let wgsl = read("wgsl")?;
        attempt += 1;
        let current = revision.is_none_or(|r| set::revision(&json).as_deref() == Some(r));
        match set::describes(&json, &wgsl) {
            Some(true) if current => return Ok((wgsl, json)),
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
            Some(true) if attempt == 20 => {
                return Err((
                    "InvalidStateError",
                    format!(
                        "the JS that imported {key} is older than its compiled shader: it runs again with the \
                         new import once sk dev reloads it"
                    ),
                ));
            }
            _ => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    }
}

/// Reads a set's blob by its file name, from where [`read_set`] reads the set.
#[cfg(feature = "webgpu")]
fn blob_reader() -> Box<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync> {
    if let Some(loaded) = crate::payload::get() {
        return Box::new(move |file| loaded.payload.shader(file).map(<[u8]>::to_vec));
    }
    let dir = crate::slot::path("shaders");
    Box::new(move |file| std::fs::read(dir.join(file)).ok())
}

/// `SK_GPU_PASSTHROUGH=0` runs every shader set from its WGSL, blobs or not.
#[cfg(feature = "webgpu")]
fn passthrough_enabled() -> bool {
    std::env::var("SK_GPU_PASSTHROUGH").ok().as_deref() != Some("0")
}

#[cfg(all(feature = "webgpu", feature = "storages"))]
fn pipeline_cache_dir(
    data_root: Option<&std::path::Path>,
    app_name: Option<&str>,
) -> Option<std::path::PathBuf> {
    let root = match data_root {
        Some(root) => root.to_path_buf(),
        None => {
            sk_storage::folders::user_folder("LOCALAPPDATA", &sk_storage::app_folder_name(app_name))
                .ok()?
        }
    };
    Some(root.join("cache").join("shaders").join("pipelines"))
}

/// Sets the per-app Vulkan pipeline cache before creating any WebGPU device.
#[cfg(all(feature = "webgpu", feature = "storages"))]
pub(crate) fn apply_pipeline_cache(data_root: Option<&std::path::Path>, app_name: Option<&str>) {
    use sk_runtime::redjs_webgpu::{pipeline_cache, shader_set};

    shader_set::set_log(log_blobs);
    let off = std::env::var("SK_GPU_PIPELINE_CACHE").ok().as_deref() == Some("0");
    let dir = pipeline_cache_dir(data_root, app_name);
    pipeline_cache::set_dir(dir.filter(|_| !off));
}

#[cfg(feature = "webgpu")]
fn log_blobs(level: &'static str, line: &str) {
    sk_tree::log::record(level, line);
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
    let revision = get(g, shader, "revision");
    let revision = if kind(g, revision) == 5 { Some(string(g, revision, "shader.revision")?) } else { None };
    let (wgsl, json) = match read_set(&key, revision.as_deref()) {
        Ok(files) => files,
        Err((name, message)) => return Ok(domexception::throw(g, name, &message)),
    };
    let parsed = set::groups(&json).and_then(|groups| Ok((groups, set::pass(&json)?, set::features(&json)?)));
    let (groups, pass, features) = match parsed {
        Ok(parsed) => parsed,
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
    let blobs = if passthrough_enabled() {
        shader_set::set_log(log_blobs);
        set::blobs(&json, blob_reader())
    } else {
        None
    };
    let loaded=shader_set::load(g, device, shader_set::SetSource { label: key, wgsl, groups, blobs, pass, features });
    #[cfg(sk_devtools)]
    if crate::devtools::enabled() && kind(g,loaded)>=8{
        crate::devtools::loaded(g,device,shader,loaded);
    }
    Ok(loaded)
});

#[cfg(not(feature = "webgpu"))]
std_fn!(fn load_shader(g, _args) {
    Ok(domexception::throw(
        g,
        "NotSupportedError",
        "skathi:gpu loadShader needs WebGPU, and this host was built without it",
    ))
});

std_fn!(fn removed(g, _args) {
    let why = trim::message("WebGPU", &trim::WEB_GPU);
    Ok(domexception::throw(g, "NotSupportedError", &why))
});

pub(super) unsafe fn install(g: *mut c_void, std: u64) {
    unsafe {
        let module = new_object(g, UNDEF);
        trim::with::<{ trim::WEB_GPU.id }, _>(
            || static_fn(g, module, "loadShader", 2, load_shader),
            || {
                static_fn(g, module, "loadShader", 2, removed);
                let why = trim::message("WebGPU", &trim::WEB_GPU);
                define(g, module, "removed", js_string(g, &why), 0);
            },
        );
        define(g, std, "gpu", module, 0);
    }
}

#[cfg(all(test, feature = "webgpu"))]
mod tests;
