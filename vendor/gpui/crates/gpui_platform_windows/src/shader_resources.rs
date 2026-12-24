#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) enum ShaderModule {
    Quad,
    Shadow,
    BlurDownsample,
    BlurUpsample,
    BlurRect,
    /// vue-native fork: the first blur level of a snapshot whose colours are
    /// filtered ahead of the blur (`backdrop_filter_*`).
    BackdropFilter,
    Underline,
    PathTile,
    /// vue-native fork: a `mesh-gradient()`; the D3D12 renderer's only.
    VnMesh,
    VnDrawing,
    MonochromeSprite,
    SubpixelSprite,
    PolychromeSprite,
    /// An isolated layer's composite through its clip shape.
    VnLayer,
    /// vue-native fork: an underlay source drawn under a backdrop snapshot
    /// (`vn_underlay_*`); the D3D12 renderer's only, D3D11 composites none.
    VnUnderlay,
    /// vue-native fork: a backdrop snapshot as linear light (`backdrop_linear_*`),
    /// for `gpui::BackdropEncoding::Linear`; the D3D12 renderer's only.
    BackdropLinear,
    /// A built-in `--shading` effect sharing the renderer's effect vertex stage.
    Effect(EffectShader),
}

/// The built-in effects, in `gpui::effect_id` order. That numbering is the
/// contract between this table, `gpui::effect_id` and the CSS registry in
/// `crates/sk-effects` — all three have to agree.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
#[repr(u32)]
pub(crate) enum EffectShader {
    Frost = gpui::effect_id::FROST,
    Noise = gpui::effect_id::NOISE,
    Glow = gpui::effect_id::GLOW,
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
