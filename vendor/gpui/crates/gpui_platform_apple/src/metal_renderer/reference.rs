use super::{Library, MTLDevice, NSString, ProtocolObject};
use anyhow::{Context as _, Result};
use cbindgen::Config;
use std::path::Path;

pub(super) fn library(device: &ProtocolObject<dyn MTLDevice>) -> Result<Library> {
    let mut config = Config {
        include_guard: Some("SCENE_H".into()),
        language: cbindgen::Language::C,
        no_includes: true,
        ..Default::default()
    };
    config.export.include.extend([
        "Bounds".into(),
        "Corners".into(),
        "CornerShapes".into(),
        "Edges".into(),
        "Size".into(),
        "Pixels".into(),
        "Hsla".into(),
        "ContentMask".into(),
        "Uniforms".into(),
        "AtlasTile".into(),
        "PathTileInputIndex".into(),
        "PathTile".into(),
        "PathCurve".into(),
        "PathPaint".into(),
        "ShadowInputIndex".into(),
        "Shadow".into(),
        "QuadInputIndex".into(),
        "Underline".into(),
        "UnderlineInputIndex".into(),
        "Quad".into(),
        "BorderStyle".into(),
        "SpriteInputIndex".into(),
        "MonochromeSprite".into(),
        "PolychromeSprite".into(),
        "SurfaceInputIndex".into(),
        "SurfaceBounds".into(),
        "TransformationMatrix".into(),
        "BackdropBlurRect".into(),
        "EffectQuad".into(),
        "BackdropInputIndex".into(),
        "BackdropTextureIndex".into(),
        "VnUnderlay".into(),
        "VnLayer".into(),
        "VnTextBackground".into(),
        "VnLayerInputIndex".into(),
    ]);
    config.enumeration.prefix_with_name = true;

    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let gpui = here.join("../gpui/src");
    let mut builder = cbindgen::Builder::new().with_config(config);
    for file in [
        "scene.rs",
        "geometry.rs",
        "color.rs",
        "window.rs",
        "platform.rs",
        "corner_shape.rs",
    ] {
        builder = builder.with_src(gpui.join(file));
    }
    let mut source = Vec::new();
    builder
        .with_src(here.join("src/metal_renderer.rs"))
        .generate()?
        .write(&mut source);
    source.push(b'\n');
    source.extend_from_slice(include_bytes!("reference/shaders.metal"));
    device
        .newLibraryWithSource_options_error(
            &NSString::from_str(std::str::from_utf8(&source)?),
            Some(&objc2_metal::MTLCompileOptions::new()),
        )
        .context("building reference Metal library")
}
