use anyhow::{Context, Result};

use windows::{
    Win32::Graphics::Direct3D::{
        Fxc::{
            D3DCOMPILE_DEBUG, D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCOMPILE_SKIP_OPTIMIZATION,
            D3DCompile,
        },
        ID3DBlob,
    },
    core::PCSTR,
};

#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) enum ShaderModule {
    Quad,
    Shadow,
    BlurDownsample,
    BlurUpsample,
    BlurRect,
    Underline,
    PathTile,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    /// vue-native fork: an isolated layer's composite through its clip
    /// shape (`vn_layer_*` in shaders.hlsl).
    VnLayer,
    /// vue-native fork: an underlay source drawn under a backdrop snapshot
    /// (`vn_underlay_*`); the D3D12 renderer's only, D3D11 composites none.
    VnUnderlay,
    /// vue-native fork: a backdrop snapshot as linear light (`backdrop_linear_*`),
    /// for `gpui::BackdropEncoding::Linear`; the D3D12 renderer's only.
    BackdropLinear,
    /// A `--shading` effect. Its two halves come from two different files:
    /// the shared engine vertex stage from `src/effects.hlsl`, the
    /// per-effect fragment stage from the checked-in slangc output under
    /// `effects/`.
    Effect(EffectShader),
}

/// The built-in effects, in `gpui::effect_id` order. That numbering is the
/// contract between this table, `gpui::effect_id` and the CSS registry in
/// `crates/sk-effects` — all three have to agree.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) enum EffectShader {
    Frost,
    Noise,
    Glow,
}

impl EffectShader {
    pub(crate) const ALL: [EffectShader; gpui::effect_id::COUNT as usize] =
        [EffectShader::Frost, EffectShader::Noise, EffectShader::Glow];

    /// Whether this effect samples the render-target snapshot, which
    /// decides its blend state (replace vs source-over) and whether the
    /// renderer has to break the pass for it.
    ///
    /// Duplicated from the `sk-effects` registry rather than shared,
    /// because gpui sits below it in the dependency graph. The two are
    /// tied together by `crates/sk-effects/generated/effects.json`, whose
    /// `backdrop` field comes from slangc's reflection of the `[VnBackdrop]`
    /// / `[VnBackdropRadius]` attributes on the effect struct. An APP effect
    /// reads that field at runtime instead — see `gpui::AppEffect`.
    pub fn needs_backdrop(self) -> bool {
        matches!(self, EffectShader::Frost)
    }
}

const _: () = {
    assert!(EffectShader::ALL.len() == gpui::effect_id::COUNT as usize);
    assert!(gpui::effect_id::FROST == 0);
    assert!(gpui::effect_id::NOISE == 1);
    assert!(gpui::effect_id::GLOW == 2);
};

/// The flags every runtime compile passes to `D3DCompile`.
pub fn compile_flags() -> u32 {
    if cfg!(debug_assertions) {
        D3DCOMPILE_DEBUG | D3DCOMPILE_SKIP_OPTIMIZATION
    } else {
        D3DCOMPILE_OPTIMIZATION_LEVEL3
    }
}

fn compile_error(result: windows::core::Result<()>, error_blob: Option<ID3DBlob>) -> anyhow::Error {
    let Some(error_blob) = error_blob else {
        return anyhow::anyhow!("{result:?}");
    };
    // SAFETY: fxc's error blob is a NUL-terminated string it owns until the blob drops.
    let message = unsafe {
        std::ffi::CStr::from_ptr(error_blob.GetBufferPointer() as *const i8)
            .to_string_lossy()
            .into_owned()
    };
    anyhow::anyhow!("{}", message.trim())
}

/// Compiles HLSL source at runtime; `name` is what fxc's messages call it.
///
/// `entry` and `target` must be NUL-terminated. Optimisation follows the
/// build profile: a debug build keeps the shader debuggable (and matches
/// what the built-in hot-reload path does), a release build optimises.
///
/// `#line` directives in the generated HLSL name the author's `.slang`, so
/// an fxc diagnostic here points at their source, not at Slang's output.
///
/// `shader_cache` keys its entries on these arguments and `compile_flags()`.
/// Anything else that changes fxc's output (defines, an include handler,
/// the secondary flags) must join its `EntryKey` or bump its
/// `FORMAT_VERSION`, or the cache serves bytecode compiled without it.
pub fn compile_hlsl_source(
    source: &str,
    name: &str,
    entry: &str,
    target: &str,
) -> Result<ID3DBlob> {
    let name = std::ffi::CString::new(name).context("shader name contains NUL")?;
    let mut compile_blob = None;
    let mut error_blob = None;
    // SAFETY: every pointer outlives the call; entry and target are NUL-terminated.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            PCSTR::from_raw(name.as_ptr().cast()),
            None,
            None,
            PCSTR::from_raw(entry.as_ptr()),
            PCSTR::from_raw(target.as_ptr()),
            compile_flags(),
            0,
            &mut compile_blob,
            Some(&mut error_blob),
        )
    };
    if result.is_err() {
        return Err(compile_error(result, error_blob));
    }
    compile_blob.context("D3DCompile returned no bytecode")
}
