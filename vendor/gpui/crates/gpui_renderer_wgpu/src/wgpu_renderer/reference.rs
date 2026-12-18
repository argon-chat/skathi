/// Shader variant for backends with storage buffer support.
pub(super) const STORAGE_BUFFER_SHADERS: &str = concat!(
    include_str!("reference/shaders.wgsl"),
    include_str!("reference/shaders_storage.wgsl"),
    include_str!("reference/shaders_decode.wgsl"),
);

/// Shader variant for adapters without storage buffers (WebGL2 and some OpenGL ES drivers).
pub(super) const WEBGL_SHADERS: &str = concat!(
    include_str!("reference/shaders.wgsl"),
    include_str!("reference/shaders_webgl.wgsl"),
    include_str!("reference/shaders_decode.wgsl"),
);

/// Subpixel text rendering requires dual-source blending, so it gets its own variants.
pub(super) const SUBPIXEL_STORAGE_BUFFER_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("reference/shaders.wgsl"),
    include_str!("reference/shaders_storage.wgsl"),
    include_str!("reference/shaders_decode.wgsl"),
    include_str!("reference/shaders_subpixel.wgsl"),
);

/// The backdrop blur composite. Storage buffers only: the backdrop primitives
/// are skipped on the WebGL2 transport.
pub(super) const BACKDROP_SHADERS: &str = concat!(
    include_str!("reference/shaders.wgsl"),
    include_str!("reference/shaders_storage.wgsl"),
    include_str!("reference/shaders_decode.wgsl"),
    include_str!("reference/shaders_backdrop.wgsl"),
);

/// The isolated layers' composite. Storage buffers only: on WebGL2 every group
/// draws inline.
pub(super) const VN_LAYER_SHADERS: &str = concat!(
    include_str!("reference/shaders.wgsl"),
    include_str!("reference/shaders_storage.wgsl"),
    include_str!("reference/shaders_decode.wgsl"),
    include_str!("reference/shaders_vn_layer.wgsl"),
);

/// The blur pyramid passes, standalone: their bindings sit in group 0.
pub(super) const BLUR_SHADERS: &str = include_str!("reference/shaders_blur.wgsl");

/// The vertex stage of every `--shading` effect and the `<iframe>` punch's
/// fragment stage, standalone: its group 0 is the DirectX-layout globals the
/// generated fragment stages read.
pub(super) const EFFECT_VERTEX_SHADER: &str = include_str!("reference/shaders_effects.wgsl");

pub(super) const HDR_OUTPUT_SHADER: &str = include_str!("reference/hdr_output.wgsl");

pub(super) const SUBPIXEL_WEBGL_SHADERS: &str = concat!(
    "enable dual_source_blending;\n",
    include_str!("reference/shaders.wgsl"),
    include_str!("reference/shaders_webgl.wgsl"),
    include_str!("reference/shaders_decode.wgsl"),
    include_str!("reference/shaders_subpixel.wgsl"),
);
