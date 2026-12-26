//! A kept drawing beside the same primitives painted by the page.

use crate::{
    AtlasKey, BorderStyle, Bounds, ContentMask, CornerShape, CornerShapes, Corners,
    DecorationStyle, DevicePixels, Edges, ImageId, PlatformAtlas, PolychromeSprite, Primitive,
    Quad, RenderImage, RenderImageParams, ScaledPixels, Scene, Shadow, Size, TransformationMatrix,
    Underline, VN_IMAGE_SIDE, VnDrawing, VnGlyphAtlas, VnImage, VnImagePages, VnPaintedDrawing,
    VnPartPaint, VnRecorded, VnScope, VnStroke, VnWidth, linear_color_stop, linear_gradient,
    linear_gradient_stops, point, px, radians, rgb, rgba, size,
    window::{SHADOW_INSET, SHADOW_UNDER_BOX},
};
use anyhow::{Context as _, Result};
use parking_lot::Mutex;
use std::{borrow::Cow, sync::Arc};

const WIDTH: f32 = 480.;
const HEIGHT: f32 = 320.;

pub fn frame() -> Size<DevicePixels> {
    size(DevicePixels(WIDTH as i32), DevicePixels(HEIGHT as i32))
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
    Bounds::new(
        point(ScaledPixels(x), ScaledPixels(y)),
        size(ScaledPixels(width), ScaledPixels(height)),
    )
}

fn all(shape: CornerShape) -> Corners<CornerShape> {
    Corners {
        top_left: shape,
        top_right: shape,
        bottom_right: shape,
        bottom_left: shape,
    }
}

fn everything() -> ContentMask<ScaledPixels> {
    ContentMask::rect(rect(0., 0., WIDTH, HEIGHT))
}

fn picture(atlas: &dyn PlatformAtlas) -> Result<(Arc<RenderImage>, crate::AtlasTile)> {
    let side = 24;
    let pixels = image::RgbaImage::from_fn(side, side, |x, y| {
        image::Rgba([x as u8 * 10, y as u8 * 10, 200, 255 - (x + y) as u8 * 4])
    });
    let mut image = RenderImage::new([image::Frame::new(pixels)]);
    image.id = ImageId(0x4d52_0785);
    let key = AtlasKey::Image(RenderImageParams {
        image_id: image.id,
        frame_index: 0,
    });
    let tile = atlas
        .get_or_insert_with(key, &mut || {
            let bytes = image.as_bytes(0).context("the fixture's image")?;
            Ok(Some((image.size(0), Cow::Owned(bytes.to_vec()))))
        })?
        .context("allocating the drawing fixture's image")?;
    Ok((Arc::new(image), tile))
}

/// The picture at `zoom`, whose edges fall on whole pixels at 1 and at 1.5.
fn painted(atlas: &dyn PlatformAtlas, zoom: f32) -> Result<Vec<VnRecorded>> {
    let r = |x: f32, y: f32, w: f32, h: f32| rect(x * zoom, y * zoom, w * zoom, h * zoom);
    let z = |v: f32| ScaledPixels(v * zoom);
    let clip = |x, y, w, h, radius| ContentMask {
        bounds: r(x, y, w, h),
        corner_radii: Corners::all(z(radius)),
        ..Default::default()
    };
    let quad = |bounds, background| Quad {
        bounds,
        content_mask: everything(),
        background,
        ..Default::default()
    };
    let two = linear_gradient(
        135.,
        linear_color_stop(rgb(0x2255cc), 0.1),
        linear_color_stop(rgb(0xddaa33), 0.9),
    );
    let three = linear_gradient_stops(
        40.,
        &[
            linear_color_stop(rgb(0x152e75), 0.),
            linear_color_stop(rgba(0x28cad6a0), 0.42),
            linear_color_stop(rgb(0xe28b48), 1.),
        ],
    );
    let shadow = |x: f32, y: f32, inset, radius: f32, bevel| Shadow {
        order: 0,
        bounds: r(x - 24., y - 24., 88., 78.),
        blur_radius: z(4.),
        content_mask: everything(),
        color: rgba(0x001030b0).into(),
        corner_radii: Corners::all(z(radius)),
        shape_bounds: r(x + 2., y + 4., 40., 30.),
        shape_corner_radii: Corners::all(z(radius)),
        inset,
        pad: 0,
        transformation: TransformationMatrix::unit(),
        element_bounds: r(x, y, 40., 30.),
        corner_shapes: match bevel {
            true => CornerShapes::new(&all(CornerShape::BEVEL)),
            false => CornerShapes::default(),
        },
    };
    let line = |y: f32, style, thickness: f32| {
        let rows = match style {
            DecorationStyle::Wavy | DecorationStyle::Double => 3.,
            _ => 1.,
        };
        Underline {
            order: 0,
            pad: 0,
            bounds: r(240., y, 90., thickness * rows),
            content_mask: everything(),
            color: rgb(0xcc2233).into(),
            thickness: z(thickness),
            style,
            transformation: TransformationMatrix::unit(),
        }
    };
    let bordered = Quad {
        border_widths: Edges::all(z(2.)),
        border_color: rgb(0xe0e8ff).into(),
        corner_radii: Corners::all(z(8.)),
        ..quad(r(20., 20., 60., 40.), rgb(0x334466).into())
    };
    let mut items: Vec<Primitive> = vec![
        shadow(20., 20., SHADOW_UNDER_BOX, 8., false).into(),
        bordered.into(),
        shadow(100., 20., SHADOW_UNDER_BOX, 0., false).into(),
        shadow(160., 20., SHADOW_INSET, 6., false).into(),
        shadow(20., 90., SHADOW_UNDER_BOX, 12., true).into(),
        // Over the shadows before it and under what follows.
        quad(r(110., 30., 40., 40.), rgba(0xffffff60).into()).into(),
        Quad {
            corner_radii: Corners::all(z(6.)),
            ..quad(r(90., 90., 50., 30.), two)
        }
        .into(),
        Quad {
            corner_radii: Corners {
                top_left: z(0.),
                top_right: z(12.),
                bottom_right: z(4.),
                bottom_left: z(8.),
            },
            border_widths: Edges {
                top: z(2.),
                right: z(4.),
                bottom: z(6.),
                left: z(0.),
            },
            border_color: rgba(0xf8c850df).into(),
            ..quad(r(150., 90., 60., 40.), three)
        }
        .into(),
        Quad {
            border_widths: Edges::all(z(2.)),
            border_color: rgb(0x409857).into(),
            border_style: BorderStyle::Dashed,
            corner_radii: Corners::all(z(10.)),
            ..quad(r(20., 150., 60., 40.), rgba(0x40985720).into())
        }
        .into(),
        Quad {
            corner_radii: Corners::all(z(10.)),
            corner_shapes: CornerShapes::new(&all(CornerShape::SQUIRCLE)),
            border_widths: Edges::all(z(2.)),
            border_color: rgb(0x9050c0).into(),
            ..quad(r(90., 150., 40., 40.), rgb(0xd8c8f0).into())
        }
        .into(),
        Quad {
            content_mask: clip(150., 150., 30., 40., 10.),
            ..quad(r(140., 140., 60., 60.), rgb(0xd04040).into())
        }
        .into(),
        line(20., DecorationStyle::Solid, 2.).into(),
        line(30., DecorationStyle::Wavy, 2.).into(),
        line(50., DecorationStyle::Dashed, 2.).into(),
        line(60., DecorationStyle::Dotted, 2.).into(),
        line(70., DecorationStyle::Double, 2.).into(),
    ];
    let mut recorded: Vec<_> = items.drain(..).map(VnRecorded::Primitive).collect();
    let (image, tile) = picture(atlas)?;
    for (i, radius) in [0., 8.].into_iter().enumerate() {
        recorded.push(VnRecorded::Image {
            sprite: PolychromeSprite {
                order: 0,
                pad: PolychromeSprite::sampling_word(None, 0, false),
                tile,
                grayscale: false.into(),
                opacity: 1.,
                bounds: r(220. + i as f32 * 40., 100., 24., 24.),
                content_mask: everything(),
                corner_radii: Corners::all(z(radius)),
                transformation: TransformationMatrix::unit(),
                tint: crate::Hsla::transparent_black(),
                corner_shapes: CornerShapes::default(),
            },
            tile: tile.bounds,
            image: image.clone(),
            frame: 0,
        });
    }
    Ok(recorded)
}

fn page_around(scene: &mut Scene, between: impl FnOnce(&mut Scene)) {
    let quad = |bounds, color| Quad {
        bounds,
        content_mask: everything(),
        background: rgb(color).into(),
        ..Default::default()
    };
    scene.insert_primitive(quad(rect(0., 0., WIDTH, HEIGHT), 0xf4f4f0));
    scene.insert_primitive(quad(rect(0., 60., WIDTH, 30.), 0xc0d8c0));
    between(scene);
    // Above the picture, across its boxes, lines and images.
    scene.insert_primitive(quad(rect(0., 104., WIDTH, 8.), 0x202020));
    scene.finish();
}

fn place(drawing: Arc<VnDrawing>) -> VnPaintedDrawing {
    VnPaintedDrawing {
        order: 0,
        bounds: rect(0., 0., WIDTH, HEIGHT),
        content_mask: everything(),
        transformation: TransformationMatrix::unit(),
        origin: point(ScaledPixels(0.), ScaledPixels(0.)),
        scale: 1.,
        opacity: 1.,
        drawing,
        glyphs: Arc::new(Mutex::new(VnGlyphAtlas::default())),
        images: Arc::new(Mutex::new(VnImagePages::new(4096))),
    }
}

fn kept(atlas: &dyn PlatformAtlas, zoom: f32, paint: &mut VnPartPaint) -> Result<Arc<VnDrawing>> {
    let drawing = Arc::new(VnDrawing::default());
    let mut state = drawing.lock();
    let world = state.add_world().context("a world")?;
    // The view and the part's own place undo each other.
    state.set_view(world, point(zoom, zoom), point(30. * zoom, 0.));
    let part = state.add_part(world);
    state.move_part(part, point(-30., 0.));
    state
        .store_part(part, paint)
        .ok()
        .context("the fixture fits a drawing")?;
    state.set_order(&[part]);
    state.refresh_images(atlas);
    state.refresh_order();
    drop(state);
    Ok(drawing)
}

/// A page and the same page with a drawing in place of its middle, to come out the same.
pub struct Pair {
    pub label: &'static str,
    pub page: Scene,
    pub drawing: Scene,
}

pub fn pairs(atlas: &dyn PlatformAtlas) -> Result<Vec<Pair>> {
    let mut pairs = Vec::new();
    for (label, zoom) in [("drawing", 1.), ("zoomed drawing", 1.5)] {
        let mut page = Scene::default();
        let items = painted(atlas, zoom)?;
        page_around(&mut page, |scene| {
            for item in items {
                match item {
                    VnRecorded::Primitive(primitive) => scene.insert_primitive(primitive),
                    VnRecorded::Image { sprite, .. } => scene.insert_primitive(sprite),
                    _ => {}
                }
            }
        });
        let mut paint = VnPartPaint::default();
        paint.record(&painted(atlas, 1.)?, 1., 1);
        anyhow::ensure!(
            paint.unsupported().is_empty(),
            "{:?} has no form in a drawing",
            paint.unsupported()
        );
        let mut drawing = Scene::default();
        let kept = place(kept(atlas, zoom, &mut paint)?);
        page_around(&mut drawing, |scene| scene.insert_primitive(kept));
        pairs.push(Pair {
            label,
            page,
            drawing,
        });
    }
    pairs.push(turned(atlas)?);
    pairs.push(pictures(atlas)?);
    Ok(pairs)
}

/// Images of an element: as they are, a part of one, enlarged to squares, shrunk, and clipped
/// between two boxes.
fn pictures(atlas: &dyn PlatformAtlas) -> Result<Pair> {
    let (image, tile) = picture(atlas)?;
    let shown = VnImage::new([24, 24], {
        let mut pixels = image.as_bytes(0).context("the fixture's image")?.to_vec();
        pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        pixels
    });
    let colors = [0xcc2222, 0x22cc22, 0x2222cc, 0xcccc22];
    let bytes = |color: u32| [(color >> 16) as u8, (color >> 8) as u8, color as u8, 255];
    let four = VnImage::new([2, 2], colors.into_iter().flat_map(bytes).collect());
    let checks = |i: u32| bytes(if (i / 64 + i) % 2 == 0 { 0xffffff } else { 0 });
    let checks = VnImage::new([64, 64], (0..64 * 64).flat_map(checks).collect());
    let clear = VnImage::new([2, 1], vec![255, 0, 0, 0, 0, 0, 255, 255]);

    let mut page = Scene::default();
    page_around(&mut page, |scene| {
        let sprite = |x: f32, size: f32, crop: i32| PolychromeSprite {
            order: 0,
            pad: PolychromeSprite::sampling_word(None, 0, false),
            tile: crate::AtlasTile {
                bounds: Bounds {
                    origin: tile.bounds.origin.map(|v| v + DevicePixels(crop)),
                    size: size_of_tile(size),
                },
                ..tile
            },
            grayscale: false.into(),
            opacity: 0.8,
            bounds: rect(x, 20., size, size),
            content_mask: everything(),
            corner_radii: Corners::default(),
            transformation: TransformationMatrix::unit(),
            tint: crate::Hsla::transparent_black(),
            corner_shapes: CornerShapes::default(),
        };
        scene.insert_primitive(sprite(20., 24., 0));
        scene.insert_primitive(sprite(60., 10., 6));
        scene.insert_primitive(quad_at(100., 20., 30., 30., 0x404040, 1.));
        for (i, color) in colors.into_iter().enumerate() {
            let (x, y) = ((i % 2) as f32 * 20., (i / 2) as f32 * 20.);
            scene.insert_primitive(quad_at(110. + x, 30. + y, 20., 20., color, 1.));
        }
        scene.insert_primitive(quad_at(120., 40., 10., 40., 0xffffff, 0.5));
        scene.insert_primitive(quad_at(180., 20., 8., 8., 0x808080, 1.));
        scene.insert_primitive(quad_at(181., 61., 30., 30., 0x808080, 1.));
        scene.insert_primitive(quad_at(200., 20., 20., 10., 0x2222cc, 1.));
        scene.insert_primitive(quad_at(240., 20., 10., 20., 0x0000ff, 1.));
    });

    let mut paint = VnPartPaint::default();
    let at = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let fill = |paint: &mut VnPartPaint, bounds, color: crate::Rgba| {
        paint.fill_box(bounds, Corners::default(), color.into());
    };
    let whole = [0., 0., 24., 24.];
    paint.picture(&shown, whole, at(20., 20., 24., 24.), false, 0.8);
    let part = [6., 6., 10., 10.];
    paint.picture(&shown, part, at(60., 20., 10., 10.), false, 0.8);
    fill(&mut paint, at(100., 20., 30., 30.), rgb(0x404040));
    let two = [0., 0., 2., 2.];
    paint.picture(&four, two, at(110., 30., 40., 40.), true, 1.);
    fill(&mut paint, at(120., 40., 10., 40.), rgba(0xffffff80));
    let all = [0., 0., 64., 64.];
    paint.picture(&checks, all, at(180., 20., 8., 8.), false, 1.);
    // On odd pixels, so that the first of four at its edges is outside. One wrong column is more
    // than a pair may differ by.
    paint.picture(&checks, all, at(181., 61., 30., 30.), false, 1.);
    let scope = |x, y, w, h| VnScope {
        clip: Some(ContentMask::rect(at(x, y, w, h))),
        ..Default::default()
    };
    paint.set_scope(scope(200., 20., 20., 10.));
    paint.picture(&four, [0., 1., 1., 1.], at(190., 10., 40., 40.), false, 1.);
    // The clear pixel is red, and none of that is seen.
    paint.set_scope(scope(240., 20., 10., 20.));
    paint.picture(&clear, [1., 0., 1., 1.], at(230., 10., 40., 40.), false, 1.);

    let kept = place(kept(atlas, 1., &mut paint)?);
    let mut state = kept.drawing.lock();
    state.refresh_pictures(&kept);
    state.refresh_order();
    drop(state);
    let mut drawing = Scene::default();
    page_around(&mut drawing, |scene| scene.insert_primitive(kept));
    Ok(Pair {
        label: "images",
        page,
        drawing,
    })
}

/// The largest image there may be is copied over several frames, not seen before all of it is there.
pub fn check_largest(
    atlas: &dyn PlatformAtlas,
    mut render: impl FnMut(&Scene) -> Result<Vec<u8>>,
) -> Result<()> {
    let side = VN_IMAGE_SIDE;
    let half = side as usize * side as usize / 2;
    let (above, below) = ([204, 34, 34, 255], [34, 34, 204, 255]);
    let mut pixels = above.repeat(half);
    pixels.extend_from_slice(&below.repeat(half));
    let image = VnImage::new([side; 2], pixels);
    let mut paint = VnPartPaint::default();
    let bounds = Bounds::new(point(px(20.), px(20.)), size(px(100.), px(100.)));
    let source = [0., 0., side as f32, side as f32];
    paint.picture(&image, source, bounds, false, 1.);
    let mut kept = place(kept(atlas, 1., &mut paint)?);
    kept.images = Arc::new(Mutex::new(VnImagePages::new(side)));
    let drawing = kept.drawing.clone();
    let mut scene = Scene::default();
    page_around(&mut scene, |scene| scene.insert_primitive(kept));

    let places = [
        (21, 21),
        (118, 21),
        (70, 60),
        (70, 80),
        (21, 118),
        (118, 118),
    ];
    let mut seen_in = |scene: &Scene| -> Result<[[u8; 4]; 6]> {
        let shown = render(scene)?;
        Ok(places.map(|(x, y)| {
            let at = (y * WIDTH as usize + x) * 4;
            [shown[at], shown[at + 1], shown[at + 2], shown[at + 3]]
        }))
    };
    let mut page = Scene::default();
    page_around(&mut page, |_| {});
    let background = seen_in(&page)?;
    for frame in 0..100 {
        // What a window does before it presents.
        drawing.lock().give_up();
        let seen = seen_in(&scene)?;
        if !drawing.lock().is_unfinished() {
            let expected = [above, above, above, below, below, below];
            anyhow::ensure!(seen == expected, "the largest image shows {seen:?}");
            anyhow::ensure!(frame > 0, "the largest image came in one frame");
            return Ok(());
        }
        anyhow::ensure!(
            seen == background,
            "a part of the largest image is seen: {seen:?}"
        );
    }
    anyhow::bail!("the largest image never comes")
}

fn size_of_tile(side: f32) -> Size<DevicePixels> {
    size(DevicePixels(side as i32), DevicePixels(side as i32))
}

/// An element turned by the page, faded and clipped by a round box.
fn turned(atlas: &dyn PlatformAtlas) -> Result<Pair> {
    let center = point(ScaledPixels(120.), ScaledPixels(120.));
    let transformation = TransformationMatrix::unit()
        .translate(center)
        .rotate(radians(0.3))
        .translate(point(-center.x, -center.y));
    let content_mask = ContentMask {
        bounds: rect(40., 40., 160., 170.),
        corner_radii: Corners::all(ScaledPixels(40.)),
        ..Default::default()
    };
    let quads = |opacity: f32| {
        [
            Quad {
                corner_radii: Corners::all(ScaledPixels(10.)),
                ..quad_at(60., 80., 60., 40., 0xf0a020, opacity)
            },
            quad_at(140., 80., 30., 80., 0x2080c0, opacity),
        ]
    };
    let mut page = Scene::default();
    page_around(&mut page, |scene| {
        for mut quad in quads(0.6) {
            quad.content_mask = content_mask;
            quad.transformation = transformation;
            scene.insert_primitive(quad);
        }
    });
    let mut paint = VnPartPaint::default();
    let recorded = quads(1.).map(|quad| VnRecorded::Primitive(quad.into()));
    paint.record(&recorded, 1., 1);
    let kept = VnPaintedDrawing {
        transformation,
        content_mask,
        opacity: 0.6,
        ..place(kept(atlas, 1., &mut paint)?)
    };
    let mut drawing = Scene::default();
    page_around(&mut drawing, |scene| scene.insert_primitive(kept));
    Ok(Pair {
        label: "turned drawing",
        page,
        drawing,
    })
}

fn quad_at(x: f32, y: f32, w: f32, h: f32, color: u32, opacity: f32) -> Quad {
    Quad {
        bounds: rect(x, y, w, h),
        content_mask: everything(),
        background: crate::Hsla::from(rgb(color)).opacity(opacity).into(),
        ..Default::default()
    }
}

/// How many pixels of `a` and `b` differ by more than `limit` in a channel, and the first.
fn different(a: &[u8], b: &[u8], limit: u8) -> (usize, Option<usize>) {
    let mut found = (0, None);
    for (i, (a, b)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
        if a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > limit) {
            found = (found.0 + 1, found.1.or(Some(i)));
        }
    }
    found
}

impl Pair {
    pub fn check(&self, page: &[u8], drawing: &[u8]) -> Result<()> {
        let width = WIDTH as usize;
        let (count, first) = different(page, drawing, 3);
        if count > 0
            && let Some(dir) = std::env::var_os("SK_DRAWING_FIXTURE_DUMP")
        {
            for (name, pixels) in [("page", page), ("drawing", drawing)] {
                let path = std::path::Path::new(&dir).join(format!("{} {name}.png", self.label));
                image::save_buffer(
                    path,
                    pixels,
                    WIDTH as u32,
                    HEIGHT as u32,
                    image::ColorType::Rgba8,
                )?;
            }
        }
        // The drawing evaluates distances in another order, which moves a few edge pixels, and
        // softens the outside of a turned round edge, which the page cuts off.
        let allowed = if self.label.starts_with("turned") {
            64
        } else {
            24
        };
        anyhow::ensure!(
            count <= allowed,
            "{}: {count} pixels differ, the first at {:?}",
            self.label,
            first.map(|i| (i % width, i / width))
        );
        Ok(())
    }
}

/// A bent wire, and one so long that most of it is outside the frame.
const WIRES: [[(f32, f32); 4]; 2] = [
    [(40., 60.), (200., 20.), (20., 220.), (200., 160.)],
    [(-2000., 240.), (-500., 240.), (940., 280.), (2440., 280.)],
];

/// Strokes no page primitive draws: wires, a hairline and a joined pair of lines.
pub fn strokes(atlas: &dyn PlatformAtlas) -> Result<Scene> {
    let mut paint = VnPartPaint::default();
    let stroke = |width, before, after| VnStroke {
        width,
        color: crate::Hsla::from(rgb(0x000000)).opacity(0.5),
        before,
        after,
    };
    for wire in WIRES {
        let wire = wire.map(|(x, y)| point(x, y));
        paint.wire(wire, &stroke(VnWidth::World(9.), None, None));
    }
    paint.line(
        point(240., 40.),
        point(300., 40.),
        &stroke(VnWidth::World(8.), None, Some(point(0., 1.))),
    );
    paint.line(
        point(300., 40.),
        point(300., 120.),
        &stroke(VnWidth::World(8.), Some(point(1., 0.)), None),
    );
    paint.line(
        point(240., 200.),
        point(420., 200.),
        &stroke(VnWidth::Screen(1.), None, None),
    );
    paint.set_scope(VnScope {
        clip: Some(ContentMask::rect(Bounds::new(
            point(px(340.), px(20.)),
            size(px(40.), px(120.)),
        ))),
        ..Default::default()
    });
    paint.line(
        point(320., 80.),
        point(420., 80.),
        &stroke(VnWidth::World(10.), None, None),
    );
    let kept = place(kept(atlas, 1., &mut paint)?);
    let mut scene = Scene::default();
    scene.insert_primitive(Quad {
        bounds: rect(0., 0., WIDTH, HEIGHT),
        content_mask: everything(),
        background: rgb(0xffffff).into(),
        ..Default::default()
    });
    scene.insert_primitive(kept);
    scene.finish();
    Ok(scene)
}

/// Pieces and joints of a translucent stroke meet without a gap and without a darker overlap.
pub fn check_strokes(pixels: &[u8]) -> Result<()> {
    let grey = |x: f32, y: f32| pixels[((y as usize * WIDTH as usize + x as usize) * 4) + 1];
    let darkest = pixels.chunks_exact(4).map(|p| p[1]).min();
    anyhow::ensure!(
        darkest >= Some(126),
        "a stroke painted over itself: {darkest:?}"
    );
    let cubic = |[a, b, c, d]: [(f32, f32); 4], t: f32| {
        let u = 1. - t;
        let at = |a: f32, b: f32, c: f32, d: f32| {
            u * u * u * a + 3. * u * u * t * b + 3. * u * t * t * c + t * t * t * d
        };
        (at(a.0, b.0, c.0, d.0), at(a.1, b.1, c.1, d.1))
    };
    for wire in WIRES {
        for (x, y) in (60..9940).map(|i| cubic(wire, i as f32 / 10_000.)) {
            anyhow::ensure!(
                !(0. ..WIDTH).contains(&x) || grey(x, y) <= 129,
                "a wire has a gap at ({x}, {y}): {}",
                grey(x, y)
            );
        }
    }
    let probes = [
        ("the first line", 250., 38., 127),
        ("the outside of the joint", 301., 38., 127),
        ("beside the joint", 294., 46., 255),
        ("the second line", 300., 100., 127),
        ("inside the clip", 350., 80., 127),
        ("left of the clip", 330., 80., 255),
        ("right of the clip", 390., 80., 255),
    ];
    for (what, x, y, expected) in probes {
        anyhow::ensure!(
            grey(x, y).abs_diff(expected) <= 2,
            "{what} at ({x}, {y}) is {}, not {expected}",
            grey(x, y)
        );
    }
    Ok(())
}
