use crate::{
    AtlasKey, Bounds, ContentMask, CornerShape, CornerShapes, Corners, DecorationStyle,
    DevicePixels, Hsla, ImageId, MonochromeSprite, PlatformAtlas, PolychromeSprite, Quad,
    RenderImageParams, RenderSvgParams, ScaledPixels, Scene, Shadow, SpriteAnimationId,
    TransformationMatrix, Underline, linear_color_stop, linear_gradient, point, radians, rgb, rgba,
    size,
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

fn corner_gradients() -> impl Iterator<Item = (u8, u32, u32, u32, u32)> {
    (0..4).flat_map(|corner| {
        let x = crate::corner_shape_fixture::SIZE.0 + 8 + u32::from(corner) * 72;
        [(corner, x, 8, 64, 32), (corner, x, 48, 32, 64)]
    })
}

pub(super) fn corners() -> Scene {
    let shapes = crate::corner_shape_fixture::scene();
    let mut scene = Scene::default();
    scene.replay(0..shapes.paint_operations.len(), &shapes);
    let ramp = linear_gradient(
        0.,
        linear_color_stop(rgb(0x000000), 0.),
        linear_color_stop(rgb(0xffffff), 1.),
    );
    for (corner, x, y, w, h) in corner_gradients() {
        // Align the quarter points with pixel centres in both aspect ratios.
        let bounds = rect(x as f32 + 0.5, y as f32 + 0.5, w as f32, h as f32);
        scene.insert_primitive(Quad {
            bounds,
            content_mask: ContentMask {
                bounds,
                ..Default::default()
            },
            background: ramp.to_corner(corner),
            ..Default::default()
        });
    }
    scene.finish();
    scene
}

pub(super) fn check_corner_gradients(
    label: &str,
    width: u32,
    reference: &[u8],
    candidate: &[u8],
) -> Result<()> {
    // Clockwise from top right. CSS puts the two corners beside the target on the 50% line.
    let probes = [(3, 1), (3, 3), (1, 3), (1, 1)];
    for (corner, x, y, w, h) in corner_gradients() {
        for (i, (dx, dy)) in probes.into_iter().enumerate() {
            let expected = [191, 128, 64, 128][(i + 4 - usize::from(corner)) % 4];
            let (x, y) = (x + dx * w / 4, y + dy * h / 4);
            let offset = ((y * width + x) * 4) as usize;
            for (name, image) in [("reference", reference), ("candidate", candidate)] {
                let pixel = &image[offset..offset + 4];
                // Dithering shifts RGB by up to 2/255 and alpha by 3/255 before blending.
                anyhow::ensure!(
                    pixel[..3].iter().all(|v| v.abs_diff(expected) <= 5) && pixel[3] >= 252,
                    "{label} {name}: {w}x{h} gradient to corner {corner} at ({x}, {y}) \
                     expected grey {expected}, got {pixel:?}"
                );
            }
        }
    }
    Ok(())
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
    assert_eq!(scene.quads.len(), 10_000);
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

pub fn underlines() -> Scene {
    let mut scene = Scene::default();
    let styles = [
        DecorationStyle::Solid,
        DecorationStyle::Wavy,
        DecorationStyle::Dashed,
        DecorationStyle::Dotted,
        DecorationStyle::Double,
    ];
    for i in 0..1_000 {
        let x = (i % 20) as f32 * 80.;
        let y = (i / 20) as f32 * 24.;
        let style = styles[i % styles.len()];
        let thickness = (1 + (i / 5) % 4) as f32;
        let height = if matches!(style, DecorationStyle::Wavy | DecorationStyle::Double) {
            3. * thickness
        } else {
            thickness
        };
        let inset = if i % 3 == 0 { 10. } else { 0. };
        scene.insert_primitive(Underline {
            order: 0,
            pad: 0,
            bounds: rect(x + 4., y + 12. - (height * 0.5).floor(), 72., height),
            content_mask: ContentMask {
                bounds: rect(x + inset, y, 80. - 2. * inset, 24.),
                corner_radii: Corners::all(ScaledPixels(inset)),
                ..Default::default()
            },
            color: rgba(if i % 2 == 0 { 0xf78846ff } else { 0x4275caba }).into(),
            thickness: ScaledPixels(thickness),
            style,
            transformation: if i % 7 == 0 {
                rotated(x + 40., y + 12.)
            } else {
                TransformationMatrix::unit()
            },
        });
    }
    scene.finish();
    assert_eq!(scene.underlines.len(), 1_000);
    scene
}

fn sprite_geometry(
    i: usize,
) -> (
    Bounds<ScaledPixels>,
    ContentMask<ScaledPixels>,
    TransformationMatrix,
) {
    let x = (i % 50) as f32 * 32.;
    let y = (i / 50) as f32 * 30.;
    let side = 12. * [1., 1.5, 2.][i % 3];
    let bounds = rect(x + 4., y + 3., side, side);
    let mask = ContentMask {
        bounds: rect(x + if i % 5 == 0 { 8. } else { 0. }, y, 24., 30.),
        corner_radii: Corners::all(ScaledPixels(if i % 4 == 0 { 10. } else { 0. })),
        ..Default::default()
    };
    let transform = match i % 4 {
        0 => rotated(x + 16., y + 15.),
        1 => TransformationMatrix::unit().translate(point(ScaledPixels(0.25), ScaledPixels(0.5))),
        _ => TransformationMatrix::unit(),
    };
    (bounds, mask, transform)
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
        let (bounds, content_mask, transformation) = sprite_geometry(i);
        let mode = (i / 3) % 3;
        scene.insert_primitive(MonochromeSprite {
            order: 0,
            raw_coverage: (mode == 2).into(),
            tile,
            bounds,
            content_mask,
            color: rgba(if i % 2 == 0 { 0x537dbecc } else { 0xf6e3c9ff }).into(),
            transformation,
            animation: SpriteAnimationId::NONE,
            pad: u32::from(mode == 1),
        });
    }
    scene.finish();
    assert_eq!(scene.monochrome_sprites.len(), 2_000);
    Ok(scene)
}

pub fn polychrome_sprites(atlas: &dyn PlatformAtlas) -> Result<Scene> {
    let tile_size = size(DevicePixels(12), DevicePixels(12));
    let key = AtlasKey::Image(RenderImageParams {
        image_id: ImageId(0x4d52_0585),
        frame_index: 0,
    });
    let tile = atlas
        .get_or_insert_with(key, &mut || {
            let bgra = (0..144)
                .flat_map(|i| {
                    let (x, y) = (i % 12, i / 12);
                    let alpha = [0, 96, 192, 255][(x / 3 + y / 3) % 4];
                    [20 * x as u8, 20 * y as u8, 235 - 18 * x as u8, alpha]
                })
                .collect();
            Ok(Some((tile_size, Cow::Owned(bgra))))
        })?
        .context("allocating the polychrome shader fixture tile")?;
    let mut scene = Scene::default();
    for i in 0..2_000 {
        let (bounds, content_mask, transformation) = sprite_geometry(i);
        let mode = (i / 12 % 5) as u32;
        scene.insert_primitive(PolychromeSprite {
            order: 0,
            pad: PolychromeSprite::sampling_word(None, mode, false),
            tile,
            grayscale: (i % 7 == 0).into(),
            opacity: if i % 2 == 0 { 1. } else { 0.65 },
            bounds,
            content_mask,
            corner_radii: Corners::all(ScaledPixels((i % 5) as f32)),
            transformation,
            tint: if i % 11 == 0 {
                rgba(0xa245bf80).into()
            } else {
                Hsla::transparent_black()
            },
            corner_shapes: CornerShapes::default(),
        });
    }
    scene.finish();
    assert_eq!(scene.polychrome_sprites.len(), 2_000);
    Ok(scene)
}
