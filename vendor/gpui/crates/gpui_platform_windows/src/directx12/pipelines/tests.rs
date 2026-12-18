use super::*;
use std::{collections::BTreeSet, ffi::CString};
use windows::{
    Win32::Graphics::Direct3D::{
        Fxc::{
            D3DCOMPILE_ENABLE_STRICTNESS, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile, D3DReflect,
        },
        ID3DInclude,
    },
    core::{Interface, PCSTR, s},
};

const ALPHA_CORRECTION: &str = include_str!("../reference/alpha_correction.hlsl");
const PRIMITIVES: &str = include_str!("../reference/shaders.hlsl");
const EFFECTS: &str = concat!(
    "#define SK_CONTENT_FRAGMENT\n",
    include_str!("../reference/effects.hlsl")
);
const FROST: &str = include_str!("../../../effects/frost.hlsl");
const NOISE: &str = include_str!("../../../effects/noise.hlsl");
const GLOW: &str = include_str!("../../../effects/glow.hlsl");

pub(super) fn compile_module(module: ShaderModule) -> Result<(Vec<u8>, Vec<u8>)> {
    if let ShaderModule::Effect(effect) = module {
        let fragment = match effect {
            EffectShader::Frost => FROST,
            EffectShader::Noise => NOISE,
            EffectShader::Glow => GLOW,
        };
        return Ok((
            compile(EFFECTS, "effect_vertex", true)?,
            compile(fragment, "effect_fragment", false)?,
        ));
    }
    let prefix = module_name(module);
    Ok((
        compile(PRIMITIVES, &format!("{prefix}_vertex"), true)?,
        compile(PRIMITIVES, &format!("{prefix}_fragment"), false)?,
    ))
}

impl Pipelines {
    pub(in crate::directx12) fn shader_snapshot(&self) -> gpui::RenderShaders {
        self.programs.shaders.clone()
    }

    pub(in crate::directx12) fn select_test_dxbc(&mut self) {
        assert!(self.cache.is_empty());
        self.programs.variant = gpui::RenderShaderVariant::Dxbc;
    }

    pub(in crate::directx12) fn select_test_effect(
        &mut self,
        effect: EffectShader,
        format: DXGI_FORMAT,
        variant: Option<gpui::RenderShaderVariant>,
    ) -> Result<()> {
        let module = ShaderModule::Effect(effect);
        let key = PipelineKey {
            kind: PipelineKind::Primitive(module),
            format,
            samples: 1,
        };
        let mut packed = self.programs.clone();
        let reference;
        let (vs, ps) = if let Some(variant) = variant {
            packed.variant = variant;
            packed.module(module)?
        } else {
            reference = compile_module(module)?;
            (reference.0.as_slice(), reference.1.as_slice())
        };
        let state = create_pipeline(
            &self.device,
            &self.root_signature,
            vs,
            ps,
            format,
            key.samples,
            module_blend(module),
        )?;
        self.cache.retain(|p| p.key != key);
        self.cache.push(CachedPipeline { key, state });
        Ok(())
    }
}

pub(super) fn compile(source: &str, entry: &str, vertex: bool) -> Result<Vec<u8>> {
    let source = source.replace("#include \"alpha_correction.hlsl\"", ALPHA_CORRECTION);
    let entry = CString::new(entry).context("Shader entry contains a NUL byte")?;
    let mut bytecode = None;
    let mut diagnostic = None;
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("gpui-d3d12"),
            None,
            None::<&ID3DInclude>,
            PCSTR(entry.as_ptr().cast()),
            if vertex { s!("vs_5_1") } else { s!("ps_5_1") },
            D3DCOMPILE_ENABLE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut bytecode,
            Some(&mut diagnostic),
        )
    };
    if let Err(error) = result {
        bail!(
            "Compiling D3D12 shader {}: {error}; {}",
            entry.to_string_lossy(),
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
        ShaderModule::Underline,
        ShaderModule::PathTile,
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

fn contract(vertex: &[u8], fragment: &[u8]) -> Result<BTreeSet<String>> {
    let mut fields = BTreeSet::new();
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
            fields.insert(format!(
                "binding {:?} {}:{} count={}",
                resource.Type, resource.Space, resource.BindPoint, resource.BindCount
            ));
        }
        let count = if is_vertex {
            description.InputParameters
        } else {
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
            let name = unsafe { parameter.SemanticName.to_string() }?.to_ascii_uppercase();
            parameter.SemanticName = PCSTR::null();
            fields.insert(format!("signature input={is_vertex} {name}: {parameter:?}"));
        }
        for index in 0..description.ConstantBuffers {
            let buffer = unsafe { reflection.GetConstantBufferByIndex(index) }
                .context("shader constant buffer missing")?;
            let mut desc = D3D12_SHADER_BUFFER_DESC::default();
            unsafe { buffer.GetDesc(&mut desc) }?;
            fields.insert(format!("buffer {:?} size={}", desc.Type, desc.Size));
        }
    }
    Ok(fields)
}

#[test]
fn packed_sm51_stages_match_the_reference_pipeline_interfaces() -> Result<()> {
    let programs = Programs {
        shaders: gpui::RenderShaders::for_d3d12(),
        variant: gpui::RenderShaderVariant::Dxbc,
    };
    for module in modules() {
        let (expected_vertex, expected_fragment) =
            compile_module(module).with_context(|| format!("reference D3D12 shader {module:?}"))?;
        let (vertex, fragment) = programs.module(module)?;
        assert_eq!(
            contract(vertex, fragment)?,
            contract(&expected_vertex, &expected_fragment)?,
            "packed {module:?}"
        );
    }
    let hdr = include_str!("../reference/hdr_output.hlsl");
    for (source, vs, ps) in [
        (hdr, "hdr_output_vertex", "hdr_output_fragment"),
        (EFFECTS, "effect_vertex", "punch_fragment"),
        (EFFECTS, "effect_vertex", "content_fragment"),
    ] {
        assert_eq!(
            contract(programs.stage(vs)?, programs.stage(ps)?)?,
            contract(&compile(source, vs, true)?, &compile(source, ps, false)?)?,
            "packed {ps}"
        );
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
    let reference = WARM_MODULES
        .iter()
        .map(|&(module, _)| compile_module(module))
        .collect::<Result<Vec<_>>>()?;
    let variants = [
        ("reference", None),
        ("dxbc", Some(Dxbc)),
        ("dxil", Some(Dxil)),
    ];
    let count = if Programs::supports_dxil(&device.device) {
        3
    } else {
        2
    };
    let mut samples: [Vec<f64>; 3] = Default::default();
    // Prime the driver cache, then rotate the first format across rounds.
    for round in 0..=30 {
        for offset in 0..count {
            let i = (round + offset) % count;
            let (_, variant) = variants[i];
            if let Some(variant) = variant {
                programs.variant = variant;
            }
            let mut states = Vec::with_capacity(WARM_MODULES.len());
            let start = Instant::now();
            for ((module, sample_count), (vs, ps)) in WARM_MODULES.into_iter().zip(&reference) {
                let (vertex, fragment) = if variant.is_some() {
                    programs.module(module)?
                } else {
                    (vs.as_slice(), ps.as_slice())
                };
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
    for ((label, _), times) in variants.into_iter().zip(samples).take(count) {
        gpui::shader_fixture::report(
            &format!("D3D12 {label} {} pipelines", WARM_MODULES.len()),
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
        pipelines.programs.variant = variant;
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
    for variant in [Dxbc, Dxil] {
        let mut effect = fixture.effects()[0].clone();
        let programs = Programs {
            shaders: gpui::RenderShaders::for_d3d12(),
            variant,
        };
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
