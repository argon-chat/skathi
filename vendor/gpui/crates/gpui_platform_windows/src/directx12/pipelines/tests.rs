use super::*;
use std::collections::BTreeSet;
use windows::{
    Win32::Graphics::Direct3D::{
        Fxc::{
            D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile, D3DReflect,
        },
        ID3DInclude,
    },
    core::{Interface, s},
};

impl Pipelines {
    pub(in crate::directx12) fn shader_snapshot(&self) -> gpui::RenderShaders {
        self.programs.shaders.clone()
    }

    pub(in crate::directx12) fn select_test_variant(&mut self, variant: gpui::RenderShaderVariant) {
        assert!(self.cache.is_empty());
        self.programs.variant = variant;
        self.programs.app_variant = variant;
    }
}

pub(in crate::directx12) fn compile_test_fragment(source: &str) -> Result<Vec<u8>> {
    let mut bytecode = None;
    let mut diagnostic = None;
    // SAFETY: the source and both output slots remain valid through compilation.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("app-effect-test"),
            None,
            None::<&ID3DInclude>,
            s!("effect_fragment"),
            s!("ps_5_1"),
            D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut bytecode,
            Some(&mut diagnostic),
        )
    };
    if let Err(error) = result {
        bail!(
            "Compiling test app effect: {error}; {}",
            diagnostic.as_ref().map(blob_message).unwrap_or_default()
        );
    }
    let bytecode = bytecode.context("D3DCompile returned no bytecode")?;
    Ok(bytes(&bytecode).to_vec())
}

#[test]
fn shader_binding_slots_match_serialized_root_signature() -> Result<()> {
    let signature = serialize_root_signature()?;
    let data = bytes(&signature);
    let mut raw = std::ptr::null_mut();
    // SAFETY: The blob outlives the deserializer, which owns the description and
    // its slices. Each union access below follows a check of ParameterType.
    unsafe {
        D3D12CreateRootSignatureDeserializer(
            data.as_ptr().cast(),
            data.len(),
            &ID3D12RootSignatureDeserializer::IID,
            &mut raw,
        )?;
        let decoder = ID3D12RootSignatureDeserializer::from_raw(raw);
        let desc = decoder
            .GetRootSignatureDesc()
            .as_ref()
            .context("missing root signature description")?;
        assert_eq!(desc.NumParameters, ROOT_EFFECT_COLORS + 1);
        assert_eq!(desc.NumStaticSamplers, 3);
        let params = std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize);
        for (root, register) in [
            (ROOT_GLOBALS, slot::CONSTANT_GLOBALS),
            (ROOT_INSTANCES, slot::SRV_INSTANCES),
            (ROOT_CLIP_SEGMENTS, slot::SRV_SEGMENTS),
            (ROOT_TEXT_BACKGROUNDS, slot::SRV_TEXT_BACKGROUNDS),
            (ROOT_PATH_CURVES, slot::SRV_PATH_CURVES),
            (ROOT_PATH_PAINTS, slot::SRV_PATH_PAINTS),
            (ROOT_EFFECT_COLORS, slot::SRV_COLORS),
        ] {
            let param = &params[root as usize];
            let kind = if root == ROOT_GLOBALS {
                D3D12_ROOT_PARAMETER_TYPE_CBV
            } else {
                D3D12_ROOT_PARAMETER_TYPE_SRV
            };
            assert_eq!(param.ParameterType, kind);
            assert_eq!(param.Anonymous.Descriptor.RegisterSpace, 0);
            assert_eq!(param.Anonymous.Descriptor.ShaderRegister, register);
        }
        let batch = &params[ROOT_BATCH as usize];
        assert_eq!(
            batch.ParameterType,
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS
        );
        assert_eq!(batch.Anonymous.Constants.RegisterSpace, 0);
        assert_eq!(
            batch.Anonymous.Constants.ShaderRegister,
            slot::CONSTANT_BATCH
        );

        let textures: [u32; TABLE_TEXTURES] = [
            slot::SRV_TEXTURE,
            slot::SRV_MASK,
            slot::SRV_CONTENT,
            slot::SRV_HISTORY,
            slot::SRV_PAGE,
        ];
        let effects: [u32; gpui::EFFECT_TEXTURE_SLOTS] =
            std::array::from_fn(|i| slot::SRV_EFFECT_TEXTURES + i as u32);
        for (root, expected) in [
            (ROOT_TEXTURES, &textures[..]),
            (ROOT_EFFECT_TEXTURES, &effects[..]),
        ] {
            let param = &params[root as usize];
            assert_eq!(
                param.ParameterType,
                D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE
            );
            let table = param.Anonymous.DescriptorTable;
            assert_ne!(table.NumDescriptorRanges, 0);
            let ranges = std::slice::from_raw_parts(
                table.pDescriptorRanges,
                table.NumDescriptorRanges as usize,
            );
            let mut actual = Vec::new();
            for range in ranges {
                assert_eq!(range.RangeType, D3D12_DESCRIPTOR_RANGE_TYPE_SRV);
                assert_eq!(range.RegisterSpace, 0);
                assert_eq!(
                    range.OffsetInDescriptorsFromTableStart as usize,
                    actual.len()
                );
                actual.extend((0..range.NumDescriptors).map(|i| range.BaseShaderRegister + i));
            }
            assert_eq!(actual, expected);
        }
        let samplers =
            std::slice::from_raw_parts(desc.pStaticSamplers, desc.NumStaticSamplers as usize);
        for (register, address) in [
            (slot::SAMPLER_ATLAS, D3D12_TEXTURE_ADDRESS_MODE_WRAP),
            (slot::SAMPLER_CLAMP, D3D12_TEXTURE_ADDRESS_MODE_CLAMP),
            (slot::SAMPLER_REPEAT, D3D12_TEXTURE_ADDRESS_MODE_WRAP),
        ] {
            let sampler = samplers
                .iter()
                .find(|s| s.ShaderRegister == register)
                .context("missing static sampler")?;
            assert_eq!(sampler.RegisterSpace, 0);
            assert_eq!(
                (sampler.AddressU, sampler.AddressV, sampler.AddressW),
                (address, address, address)
            );
        }
    }
    Ok(())
}

fn modules() -> impl Iterator<Item = ShaderModule> {
    [
        ShaderModule::Quad,
        ShaderModule::Shadow,
        ShaderModule::BlurDownsample,
        ShaderModule::BlurUpsample,
        ShaderModule::BlurRect,
        ShaderModule::BackdropFilter,
        ShaderModule::Underline,
        ShaderModule::PathTile,
        ShaderModule::VnMesh,
        ShaderModule::VnDrawing,
        ShaderModule::MonochromeSprite,
        ShaderModule::SubpixelSprite,
        ShaderModule::PolychromeSprite,
        ShaderModule::VnLayer,
        ShaderModule::VnUnderlay,
        ShaderModule::BackdropLinear,
    ]
    .into_iter()
    .chain(EffectShader::ALL.into_iter().map(ShaderModule::Effect))
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Binding {
    Constants(u32, usize),
    Structured(u32, usize),
    Texture(u32),
    Sampler(u32),
}

const GLOBALS: Binding = Binding::Constants(
    slot::CONSTANT_GLOBALS,
    size_of::<crate::directx12::renderer::GlobalParams>(),
);
const BATCH: Binding = Binding::Constants(slot::CONSTANT_BATCH, size_of::<[u32; 4]>());

fn check_interface(
    (vertex, fragment): (&[u8], &[u8]),
    stride: Option<usize>,
    dual_source: bool,
    extra: &[Binding],
) -> Result<()> {
    use windows::Win32::Graphics::Direct3D::*;

    let mut expected = BTreeSet::from_iter(extra.iter().copied());
    if let Some(stride) = stride {
        expected.extend([
            GLOBALS,
            BATCH,
            Binding::Structured(slot::SRV_INSTANCES, stride),
        ]);
    }
    let mut actual = BTreeSet::new();
    for (bytecode, is_vertex) in [(vertex, true), (fragment, false)] {
        let mut raw = std::ptr::null_mut();
        // SAFETY: the blob is live through reflection, which returns an owned interface.
        unsafe {
            D3DReflect(
                bytecode.as_ptr().cast(),
                bytecode.len(),
                &ID3D12ShaderReflection::IID,
                &mut raw,
            )
        }?;
        let reflection = unsafe { ID3D12ShaderReflection::from_raw(raw) };
        let mut description = D3D12_SHADER_DESC::default();
        unsafe { reflection.GetDesc(&mut description) }?;
        ensure!(
            description.Version == (u32::from(is_vertex) << 16) | 0x51,
            "expected a shader model 5.1 stage, got {:#x}",
            description.Version
        );
        // A texture can move between stages. Only the pipeline's external interface is fixed.
        for index in 0..description.BoundResources {
            let mut resource = D3D12_SHADER_INPUT_BIND_DESC::default();
            unsafe { reflection.GetResourceBindingDesc(index, &mut resource) }?;
            ensure!(
                resource.Space == 0 && resource.BindCount == 1,
                "unexpected resource {resource:?}"
            );
            let register = resource.BindPoint;
            let size = || -> Result<usize> {
                // SAFETY: the name and buffer both belong to the live reflection object.
                let buffer = unsafe { reflection.GetConstantBufferByName(resource.Name) }
                    .context("shader buffer missing")?;
                let mut desc = D3D12_SHADER_BUFFER_DESC::default();
                unsafe { buffer.GetDesc(&mut desc) }?;
                Ok(desc.Size as usize)
            };
            actual.insert(match resource.Type {
                D3D_SIT_CBUFFER => Binding::Constants(register, size()?),
                D3D_SIT_STRUCTURED => Binding::Structured(register, size()?),
                D3D_SIT_TEXTURE => Binding::Texture(register),
                D3D_SIT_SAMPLER => Binding::Sampler(register),
                kind => bail!("unexpected resource kind {kind:?}"),
            });
        }
        let count = if is_vertex {
            ensure!(
                description.InputParameters == 1 + u32::from(stride.is_some()),
                "unexpected vertex input count"
            );
            description.InputParameters
        } else {
            ensure!(
                description.OutputParameters == 1 + u32::from(dual_source),
                "unexpected fragment output count"
            );
            description.OutputParameters
        };
        for index in 0..count {
            let mut parameter = D3D12_SIGNATURE_PARAMETER_DESC::default();
            unsafe {
                if is_vertex {
                    reflection.GetInputParameterDesc(index, &mut parameter)
                } else {
                    reflection.GetOutputParameterDesc(index, &mut parameter)
                }
            }?;
            let (semantic, number, component, mask) = if is_vertex {
                let name = if index == 0 {
                    "SV_VertexID"
                } else {
                    "SV_InstanceID"
                };
                (name, 0, D3D_REGISTER_COMPONENT_UINT32, 1)
            } else {
                ("SV_Target", index, D3D_REGISTER_COMPONENT_FLOAT32, 15)
            };
            let name = unsafe { parameter.SemanticName.to_string() }?;
            ensure!(
                name.eq_ignore_ascii_case(semantic)
                    && parameter.SemanticIndex == number
                    && parameter.Register == index
                    && parameter.ComponentType == component
                    && parameter.Mask == mask,
                "expected {semantic}{number} at register {index}, got {name} {parameter:?}"
            );
        }
    }
    ensure!(actual == expected, "expected {expected:?}, got {actual:?}");
    Ok(())
}

#[test]
fn packed_sm51_stages_match_the_renderer_interface() -> Result<()> {
    use Binding::{Sampler, Structured, Texture};
    use ShaderModule::*;

    let programs = Programs::for_adapter(false, false);
    let source = Texture(slot::SRV_TEXTURE);
    let clamp = Sampler(slot::SAMPLER_CLAMP);
    let segments = Structured(slot::SRV_SEGMENTS, size_of::<[f32; 4]>());
    let atlas = [source, Sampler(slot::SAMPLER_ATLAS)];
    for module in modules() {
        let (stride, extra): (_, &[Binding]) = match module {
            Quad => (Some(size_of::<gpui::Quad>()), &[]),
            Shadow => (Some(size_of::<gpui::Shadow>()), &[]),
            Underline => (Some(size_of::<gpui::Underline>()), &[]),
            MonochromeSprite => (Some(size_of::<gpui::MonochromeSprite>()), &atlas),
            PolychromeSprite => (Some(size_of::<gpui::PolychromeSprite>()), &atlas),
            SubpixelSprite => (Some(size_of::<gpui::SubpixelSprite>()), &atlas),
            BlurDownsample | BlurUpsample => (None, &[GLOBALS, source, clamp]),
            BackdropLinear => (None, &[source]),
            BlurRect => (
                Some(size_of::<gpui::BackdropBlurRect>()),
                &[source, clamp, Texture(slot::SRV_PAGE), segments],
            ),
            BackdropFilter => (
                Some(size_of::<gpui::BackdropBlurRect>()),
                &[source, clamp, segments],
            ),
            PathTile => (
                Some(size_of::<gpui::PathTile>()),
                &[
                    Structured(slot::SRV_PATH_CURVES, size_of::<gpui::PathCurve>()),
                    Structured(slot::SRV_PATH_PAINTS, size_of::<gpui::PathPaint>()),
                ],
            ),
            VnDrawing => (
                Some(16),
                &[
                    source,
                    clamp,
                    Texture(slot::SRV_MASK),
                    Texture(slot::SRV_CONTENT),
                    Texture(slot::SRV_HISTORY),
                    Texture(slot::SRV_PAGE),
                    Structured(slot::SRV_SEGMENTS, size_of::<gpui::VnDrawView>()),
                    Structured(slot::SRV_TEXT_BACKGROUNDS, size_of::<gpui::VnDrawGlyph>()),
                    Structured(slot::SRV_PATH_CURVES, size_of::<gpui::VnDrawChunk>()),
                    Structured(slot::SRV_PATH_PAINTS, size_of::<gpui::VnDrawPart>()),
                ],
            ),
            VnMesh => (
                Some(size_of::<gpui::VnMesh>()),
                &[Structured(
                    slot::SRV_PATH_CURVES,
                    size_of::<gpui::VnMeshPoint>(),
                )],
            ),
            VnLayer => (
                Some(size_of::<gpui::VnLayer>()),
                &[
                    source,
                    clamp,
                    Texture(slot::SRV_MASK),
                    segments,
                    Structured(
                        slot::SRV_TEXT_BACKGROUNDS,
                        size_of::<gpui::VnTextBackground>(),
                    ),
                ],
            ),
            VnUnderlay => (Some(size_of::<gpui::VnUnderlay>()), &[source, clamp]),
            Effect(_) => (
                Some(size_of::<gpui::EffectQuad>()),
                &[
                    source,
                    clamp,
                    Texture(slot::SRV_MASK),
                    Texture(slot::SRV_CONTENT),
                    Texture(slot::SRV_PAGE),
                ],
            ),
        };
        check_interface(
            programs.module(module)?,
            stride,
            matches!(module_blend(module), Blend::Subpixel),
            extra,
        )
        .with_context(|| format!("packed {module:?}"))?;
    }
    check_interface(
        programs.program("hdr_output")?,
        None,
        false,
        &[BATCH, source],
    )
    .context("packed HDR output")?;
    for (entry, extra) in [
        ("punch_fragment", &[][..]),
        ("content_fragment", &[clamp, Texture(slot::SRV_CONTENT)][..]),
    ] {
        check_interface(
            (programs.stage("effect_vertex")?, programs.stage(entry)?),
            Some(size_of::<gpui::EffectQuad>()),
            false,
            extra,
        )
        .with_context(|| format!("packed {entry}"))?;
    }
    Ok(())
}

#[test]
#[ignore = "startup benchmark, run separately in release on a D3D12 device"]
fn native_renderer_startup_cost() -> Result<()> {
    use gpui::RenderShaderVariant::{Dxbc, Dxil};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    if gpui::RenderShaders::current().set().is_none() {
        let start = Instant::now();
        let _shaders = gpui::RenderShaders::for_d3d12();
        eprintln!(
            "D3D12 load set: {:.4} ms",
            start.elapsed().as_secs_f64() * 1e3
        );
    }
    let device = super::super::device::Device::new()?;
    let root = create_root_signature(&device.device)?;
    let mut programs = Programs::new(&device);
    let variants: &[_] = if Programs::supports_dxil(&device.device) {
        &[Dxbc, Dxil]
    } else {
        &[Dxbc]
    };
    let mut samples = [Vec::new(), Vec::new()];
    // Prime the driver cache, then rotate the first format across rounds.
    for round in 0..=30 {
        for offset in 0..variants.len() {
            let i = (round + offset) % variants.len();
            programs.variant = variants[i];
            let mut states = Vec::with_capacity(WARM_MODULES.len());
            let start = Instant::now();
            for (module, sample_count) in WARM_MODULES {
                let (vertex, fragment) = programs.module(module)?;
                states.push(create_pipeline(
                    &device.device,
                    &root,
                    vertex,
                    fragment,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    sample_count,
                    module_blend(module),
                )?);
            }
            if round > 0 {
                samples[i].push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
    }
    for (variant, times) in variants.iter().zip(samples) {
        gpui::shader_fixture::report(
            &format!("D3D12 {variant:?} {} pipelines", WARM_MODULES.len()),
            times,
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 adapter"]
fn native_all_packed_programs_link_on_supported_shader_models() -> Result<()> {
    use gpui::RenderShaderVariant::{Dxbc, Dxil};
    let device = super::super::device::Device::new()?;
    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    for variant in [Dxbc, Dxil] {
        let mut pipelines = Pipelines::new(&device)?;
        if variant == Dxil && !pipelines.supports_dxil() {
            continue;
        }
        pipelines.select_test_variant(variant);
        for module in modules() {
            pipelines
                .pipeline(module, format, 1)
                .with_context(|| format!("{variant:?} {module:?}"))?;
        }
        for id in [gpui::effect_id::PUNCH, gpui::effect_id::CONTENT] {
            pipelines.effect(id, format, 1)?.context("missing effect")?;
        }
        pipelines.vn_plus_lighter(format)?;
        pipelines.hdr_output(HISTORY_FORMAT)?;
        gpui::reload_app_effects(history_fixture("noise_fragment")?);
        pipelines
            .effect(gpui::effect_id::COUNT, format, 1)?
            .context("missing app effect")?;
        pipelines
            .history(gpui::effect_id::COUNT)?
            .context("missing app history")?;
        pipelines
            .effect(gpui::effect_id::COUNT, HISTORY_FORMAT, 1)?
            .context("missing app effect in the second format")?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 adapter and reloads the process renderer set"]
fn native_renderer_reload_replaces_cached_and_pending_pipelines() -> Result<()> {
    let device = super::super::device::Device::new()?;
    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    let mut cached = Pipelines::new(&device)?;
    cached.pipeline(ShaderModule::Quad, format, 1)?;
    let mut pending = Pipelines::new(&device)?;
    pending.prewarm(format);
    // Reload identical bytes from a distinct allocation so concurrent test images stay valid.
    let replacement = gpui::shader_fixture::shader_set("d3d12")?;
    let vertex = replacement
        .module(cached.programs.variant, "effect_vertex")
        .context("missing effect_vertex")?
        .as_ptr();
    assert_ne!(cached.programs.stage("effect_vertex")?.as_ptr(), vertex);
    gpui::reload_render_shaders(replacement)?;
    for pipelines in [&mut cached, &mut pending] {
        let prior = pipelines.warmed.clone();
        pipelines.refresh_shaders();
        assert!(pipelines.cache.is_empty());
        assert!(!Arc::ptr_eq(&prior, &pipelines.warmed));
        assert_eq!(pipelines.programs.stage("effect_vertex")?.as_ptr(), vertex);
        pipelines.pipeline(ShaderModule::Quad, format, 1)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_on_demand_pipelines_cache_only_the_requested_primitive() -> Result<()> {
    let device = super::super::device::Device::new()?;
    let mut pipelines = Pipelines::new(&device)?;
    pipelines.prewarm_builtins = false;
    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    pipelines.prewarm(format);
    assert_eq!(pipelines.app_warm.lock().formats.as_slice(), &[format]);
    let first = pipelines.pipeline(ShaderModule::Quad, format, 1)?;
    let again = pipelines.pipeline(ShaderModule::Quad, format, 1)?;
    assert_eq!(first.as_raw(), again.as_raw());
    assert_eq!(pipelines.cache.len(), 1);
    assert!(
        pipelines
            .warmed
            .lock()
            .iter()
            .all(|pipeline| { !matches!(pipeline.key.kind, PipelineKind::Primitive(_)) })
    );
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_prewarmed_pipelines_serve_their_first_use() -> Result<()> {
    let device = super::super::device::Device::new()?;
    let mut pipelines = Pipelines::new(&device)?;
    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    pipelines.prewarm(format);
    let deadline = Instant::now() + std::time::Duration::from_secs(60);
    let primitives = |pipelines: &Pipelines| {
        let warmed = pipelines.warmed.lock();
        let primitive =
            |cached: &&CachedPipeline| matches!(cached.key.kind, PipelineKind::Primitive(_));
        warmed.iter().filter(primitive).count()
    };
    while primitives(&pipelines) < WARM_MODULES.len() {
        ensure!(Instant::now() < deadline, "pipeline warmup did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for (module, samples) in WARM_MODULES {
        let warmed = pipelines
            .warmed
            .lock()
            .iter()
            .find(|cached| {
                cached.key.kind == PipelineKind::Primitive(module) && cached.key.samples == samples
            })
            .map(|cached| cached.state.as_raw())
            .context("warmed pipeline missing")?;
        let served = pipelines.pipeline(module, format, samples)?;
        assert_eq!(
            served.as_raw(),
            warmed,
            "{module:?} must come from the warmup"
        );
    }
    assert_eq!(pipelines.cache.len(), WARM_MODULES.len());
    Ok(())
}

fn effect_files(name: &str, entry: &str) -> Result<[(String, Vec<u8>); 2]> {
    use gpui::RenderShaderVariant::{Dxbc, Dxil};
    let shaders = gpui::RenderShaders::for_d3d12();
    let set = shaders.set().context("missing D3D12 set")?;
    let file = |variant, extension| -> Result<_> {
        let code = set.module(variant, entry).context("missing fragment")?;
        Ok((format!("{name}.{extension}"), code.to_vec()))
    };
    Ok([file(Dxbc, "dxbc")?, file(Dxil, "dxil")?])
}

fn history_fixture(entry: &str) -> Result<gpui::AppEffects> {
    gpui::AppEffects::new(
        "test",
        r#"{"schema": 18, "effects": [
            {"name": "tint", "backdrop": false, "history": true, "dxbc": "tint.dxbc", "dxil": "tint.dxil"}
        ]}"#,
        effect_files("tint", entry)?,
    )
    .map_err(anyhow::Error::msg)
}

#[test]
fn app_fragments_share_only_the_device_shader_model() -> Result<()> {
    use gpui::RenderShaderVariant::{Dxbc, Dxil};
    let fixture = history_fixture("noise_fragment")?;
    for (software, supports_dxil, builtin, variant) in [
        (false, false, Dxbc, Dxbc),
        (true, false, Dxbc, Dxbc),
        (false, true, Dxil, Dxil),
        (true, true, Dxbc, Dxil),
    ] {
        let mut effect = fixture.effects()[0].clone();
        let programs = Programs::for_adapter(software, supports_dxil);
        assert_eq!(programs.variant, builtin);
        assert_eq!(
            programs.app_vertex()?,
            programs.stage_for(variant, "effect_vertex")?
        );
        let made = AtomicU64::default();
        let fragment = programs.app_fragment(&effect, &made)?;
        let blob = if variant == Dxbc {
            &mut effect.dxbc
        } else {
            &mut effect.dxil
        };
        assert!(Arc::ptr_eq(&fragment.bytecode, blob.get("fixture")?.1));
        *blob = gpui::AppEffectSource::Unlisted;
        assert!(programs.app_fragment(&effect, &made).is_err());
    }
    Ok(())
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_app_effects_are_warmed_before_their_first_frame_and_after_a_reload() -> Result<()> {
    let warmed = |pipelines: &Pipelines, kind: fn(u64) -> PipelineKind, format| {
        let deadline = Instant::now() + std::time::Duration::from_secs(60);
        loop {
            let live = pipelines
                .app_warmup
                .is_idle()
                .then(|| {
                    pipelines
                        .app_warm
                        .lock()
                        .fragments
                        .last()?
                        .upgrade()
                        .map(|f| f.id)
                })
                .flatten();
            let found = live.and_then(|id| {
                pipelines
                    .warmed
                    .lock()
                    .iter()
                    .find(|cached| cached.key.kind == kind(id) && cached.key.format == format)
                    .map(|cached| cached.state.as_raw())
            });
            if let Some(found) = found {
                return Ok(found);
            }
            ensure!(
                Instant::now() < deadline,
                "app effect warmup did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let _prewarm = Prewarm::set(gpui::AppEffectsPrewarm::All);
    let device = super::super::device::Device::new()?;
    let mut pipelines = Pipelines::new(&device)?;
    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    let index = EffectShader::ALL.len() as u32;
    gpui::reload_app_effects(history_fixture("noise_fragment")?);
    pipelines.prewarm(format);
    let first = warmed(&pipelines, PipelineKind::AppEffect, format)?;
    let history = warmed(&pipelines, PipelineKind::AppHistory, HISTORY_FORMAT)?;
    let (served, _) = pipelines
        .effect(index, format, 1)?
        .context("app effect missing")?;
    assert_eq!(
        served.as_raw(),
        first,
        "the first draw must take the warmed pipeline"
    );
    let served = pipelines.history(index)?.context("history missing")?;
    assert_eq!(served.as_raw(), history);

    gpui::reload_app_effects(history_fixture("glow_fragment")?);
    pipelines.warm_app_effects();
    let reloaded = warmed(&pipelines, PipelineKind::AppEffect, format)?;
    assert_ne!(reloaded, first);
    let (served, _) = pipelines
        .effect(index, format, 1)?
        .context("app effect missing")?;
    assert_eq!(served.as_raw(), reloaded, "a reload must be warmed again");

    let hdr = DXGI_FORMAT_R16G16B16A16_FLOAT;
    pipelines.prewarm(hdr);
    let hdr_warmed = warmed(&pipelines, PipelineKind::AppEffect, hdr)?;
    let (served, _) = pipelines
        .effect(index, hdr, 1)?
        .context("app effect missing")?;
    assert_eq!(
        served.as_raw(),
        hdr_warmed,
        "a new format warms the synced effects"
    );
    assert_eq!(pipelines.app_fragments_loaded_on_frame, 0);
    Ok(())
}

/// The prewarm setting is process-wide; back to the default when a test ends.
struct Prewarm;

impl Prewarm {
    fn set(prewarm: gpui::AppEffectsPrewarm) -> Self {
        gpui::set_app_effects_prewarm(prewarm);
        Self
    }
}

impl Drop for Prewarm {
    fn drop(&mut self) {
        gpui::set_app_effects_prewarm(gpui::AppEffectsPrewarm::Off);
    }
}

#[test]
#[ignore = "requires a native D3D12 hardware adapter; run explicitly on Windows"]
fn native_app_effects_are_warmed_only_as_the_prewarm_setting_says() -> Result<()> {
    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    let index = EffectShader::ALL.len() as u32;
    for (prewarm, warmed, first_draw, both_drawn) in [
        (gpui::AppEffectsPrewarm::Off, 0, 1, 2),
        (
            gpui::AppEffectsPrewarm::Only(vec!["other".into(), "missing".into()]),
            1,
            0,
            1,
        ),
        (gpui::AppEffectsPrewarm::All, 2, 0, 0),
    ] {
        let _prewarm = Prewarm::set(prewarm);
        gpui::reload_app_effects(
            gpui::AppEffects::new(
                "test",
                r#"{"schema": 18, "effects": [
                    {"name": "tint", "backdrop": false, "dxbc": "tint.dxbc", "dxil": "tint.dxil"},
                    {"name": "other", "backdrop": false, "dxbc": "other.dxbc", "dxil": "other.dxil"}
                ]}"#,
                effect_files("tint", "noise_fragment")?
                    .into_iter()
                    .chain(effect_files("other", "glow_fragment")?),
            )
            .map_err(anyhow::Error::msg)?,
        );
        let device = super::super::device::Device::new()?;
        let mut pipelines = Pipelines::new(&device)?;
        pipelines.prewarm_builtins = false;
        pipelines.prewarm(format);
        let deadline = Instant::now() + std::time::Duration::from_secs(60);
        while !pipelines.app_warmup.is_idle() {
            ensure!(
                Instant::now() < deadline,
                "app effect warmup did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(pipelines.app_warm.lock().fragments.len(), warmed);
        let (first, _) = pipelines
            .effect(index + 1, format, 1)?
            .context("other missing")?;
        assert_eq!(pipelines.app_fragments_loaded_on_frame, first_draw);
        let (again, _) = pipelines
            .effect(index + 1, format, 1)?
            .context("other missing on its second draw")?;
        assert_eq!(first.as_raw(), again.as_raw());
        assert_eq!(pipelines.app_fragments_loaded_on_frame, first_draw);
        pipelines
            .effect(index, format, 1)?
            .context("app effect missing")?;
        assert_eq!(pipelines.app_fragments_loaded_on_frame, both_drawn);
        pipelines.prewarm(DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert_eq!(
            pipelines.app_warm.lock().fragments.len(),
            warmed,
            "an effect built on its frame is not warmed for another format"
        );
    }
    Ok(())
}
