use crate::{
    AtlasKey, Bounds, ContentMask, CornerShape, CornerShapes, Corners, DevicePixels,
    MonochromeSprite, PlatformAtlas, Quad, RenderSvgParams, ScaledPixels, Scene, Shadow,
    SpriteAnimationId, TransformationMatrix, point, radians, rgb, rgba, size,
    window::{SHADOW_INSET, SHADOW_OUTSIDE_BOX, SHADOW_UNDER_BOX},
};
use anyhow::{Context as _, Result};
use std::borrow::Cow;

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(x), ScaledPixels(y)),
        size(ScaledPixels(width), ScaledPixels(height)),
    )
}

fn rotated(x: f32, y: f32) -> TransformationMatrix {
    let center = point(ScaledPixels(x), ScaledPixels(y));
    TransformationMatrix::unit()
        .translate(center)
        .rotate(radians(0.13))
        .translate(point(-center.x, -center.y))
}

pub fn solid_quads() -> Scene {
    let mut scene = Scene::default();
    for i in 0..10_000 {
        let bounds = rect((i % 100) as f32 * 16., (i / 100) as f32 * 12., 16., 12.);
        scene.insert_primitive(Quad {
            bounds,
            content_mask: ContentMask {
                bounds,
                ..Default::default()
            },
            background: rgb((i * 197_531) & 0x00ff_ffff).into(),
            ..Default::default()
        });
    }
    scene.finish();
    scene
}

pub fn shadows() -> Scene {
    let mut scene = Scene::default();
    let modes = [SHADOW_OUTSIDE_BOX, SHADOW_INSET, SHADOW_UNDER_BOX];
    let shapes = [
        CornerShape::ROUND,
        CornerShape::SQUIRCLE,
        CornerShape::BEVEL,
        CornerShape::SCOOP,
    ];
    for i in 0..400 {
        let x = (i % 20) as f32 * 80.;
        let y = (i / 20) as f32 * 60.;
        let bounds = rect(x, y, 80., 60.);
        let radii = Corners::all(ScaledPixels((i % 6) as f32 * 3.));
        scene.insert_primitive(Shadow {
            order: 0,
            bounds,
            blur_radius: ScaledPixels([0., 1.5, 4., 9.][(i / 4) % 4]),
            content_mask: ContentMask {
                bounds: rect(x + 4., y + 3., 72., 54.),
                corner_radii: Corners::all(ScaledPixels(if i % 5 == 0 { 14. } else { 0. })),
                ..Default::default()
            },
            color: rgba(0x5ca9efda).into(),
            corner_radii: radii,
            shape_bounds: rect(x + 17., y + 17., 52., 34.),
            shape_corner_radii: radii,
            inset: modes[i % modes.len()],
            pad: 0,
            transformation: if i % 7 == 0 {
                rotated(x + 40., y + 30.)
            } else {
                TransformationMatrix::unit()
            },
            element_bounds: rect(x + 14., y + 13., 52., 34.),
            corner_shapes: CornerShapes::new(&Corners {
                top_left: shapes[i % 4],
                top_right: shapes[(i + 1) % 4],
                bottom_left: shapes[(i + 2) % 4],
                bottom_right: shapes[(i + 3) % 4],
            }),
        });
    }
    scene.finish();
    scene
}

pub fn monochrome_sprites(atlas: &dyn PlatformAtlas) -> Result<Scene> {
    // A fixed antialiased glyph isolates atlas filtering and gamma from the host's font rasterizer.
    let tile_size = size(DevicePixels(12), DevicePixels(12));
    let key = AtlasKey::Svg(RenderSvgParams {
        path: "renderer-fixture-glyph".into(),
        size: tile_size,
    });
    let tile = atlas
        .get_or_insert_with(key, &mut || {
            let coverage = (0..144)
                .map(|i| {
                    let distance = ((i % 12) as f32 - 5.5).hypot((i / 12) as f32 - 5.5);
                    (255. * (1.5 - (distance - 4.5).abs()).clamp(0., 1.)) as u8
                })
                .collect();
            Ok(Some((tile_size, Cow::Owned(coverage))))
        })?
        .context("allocating the monochrome shader fixture tile")?;
    let mut scene = Scene::default();
    for i in 0..2_000 {
        let x = (i % 50) as f32 * 32.;
        let y = (i / 50) as f32 * 30.;
        let side = 12. * [1., 1.5, 2.][i % 3];
        let mode = (i / 3) % 3;
        scene.insert_primitive(MonochromeSprite {
            order: 0,
            raw_coverage: (mode == 2).into(),
            tile,
            bounds: rect(x + 4., y + 3., side, side),
            content_mask: ContentMask {
                bounds: rect(x + if i % 5 == 0 { 8. } else { 0. }, y, 24., 30.),
                corner_radii: Corners::all(ScaledPixels(if i % 4 == 0 { 10. } else { 0. })),
                ..Default::default()
            },
            color: rgba(if i % 2 == 0 { 0x537dbecc } else { 0xf6e3c9ff }).into(),
            transformation: match i % 4 {
                0 => rotated(x + 16., y + 15.),
                1 => TransformationMatrix::unit()
                    .translate(point(ScaledPixels(0.25), ScaledPixels(0.5))),
                _ => TransformationMatrix::unit(),
            },
            animation: SpriteAnimationId::NONE,
            pad: u32::from(mode == 1),
        });
    }
    scene.finish();
    Ok(scene)
}
