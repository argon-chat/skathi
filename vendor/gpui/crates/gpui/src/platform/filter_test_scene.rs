//! The scene every renderer's CSS filter test draws, and what each cell of it must show.

use crate::VnFilterFunction::{self, *};
use crate::hdr_test_scene::{SDR_WHITE, decode_signed};
use crate::*;
use anyhow::{Context as _, Result, ensure};

const CELL: f32 = 32.;
/// The scene is this high, and [`Page::width`] wide.
pub const HEIGHT: u32 = CELL as u32;

/// `list`'s colour functions one by one, each clamped to `light` as browsers clamp to 1.
pub(crate) fn reference(list: &[VnFilterFunction], color: [f32; 3], light: f32) -> [f32; 3] {
    list.iter().fold(color, |[r, g, b], function| {
        let mix = |keep: f32, [wr, wg, wb]: [f32; 3]| {
            let luma = wr * r + wg * g + wb * b;
            [r, g, b].map(|channel| luma + (channel - luma) * keep)
        };
        match *function {
            Brightness(k) => [r * k, g * k, b * k],
            Grayscale(amount) => mix(1. - amount, [0.2126, 0.7152, 0.0722]),
            Saturate(factor) => mix(factor, [0.213, 0.715, 0.072]),
            Blur(_) | DropShadow(_) => [r, g, b],
        }
        .map(|channel| channel.clamp(0., light))
    })
}

/// A scene of 32-pixel cells, with the encoded colour of each one's middle.
#[allow(missing_docs)]
pub struct Page {
    pub scene: Scene,
    cells: Vec<(&'static str, [f32; 3])>,
    light: f32,
}

impl Page {
    #[allow(missing_docs)]
    pub fn width(&self) -> u32 {
        self.cells.len() as u32 * HEIGHT
    }

    fn cell(&mut self, name: &'static str, shows: [f32; 3]) -> Bounds<ScaledPixels> {
        self.cells.push((name, shows));
        Bounds::new(
            point(
                ScaledPixels((self.cells.len() - 1) as f32 * CELL),
                ScaledPixels(0.),
            ),
            size(ScaledPixels(CELL), ScaledPixels(CELL)),
        )
    }

    fn quad(&mut self, bounds: Bounds<ScaledPixels>, [r, g, b]: [f32; 3], a: f32) {
        self.scene.insert_primitive(Quad {
            bounds,
            background: Rgba { r, g, b, a }.into(),
            content_mask: ContentMask::rect(bounds),
            ..Default::default()
        });
    }

    fn push(
        &mut self,
        bounds: Bounds<ScaledPixels>,
        filter: &[VnFilterFunction],
        opacity: Option<f32>,
    ) {
        let filter =
            VnFilterLayers::new(filter, 0, false, self.light).and_then(|layers| layers.outer);
        self.scene.vn_push_isolation(VnIsolation {
            geometry: std::sync::Arc::new(VnClipGeometry::rect(bounds)),
            color_filter: filter,
            text_paint: None,
            content_mask: ContentMask::rect(bounds),
            capture: None,
            opacity: opacity.map(|value| VnOpacity { group_id: 0, value }),
        });
    }

    /// `color` at `alpha` over white, filtered.
    fn layer(
        &mut self,
        name: &'static str,
        list: &[VnFilterFunction],
        color: [f32; 3],
        alpha: f32,
    ) {
        let shows =
            reference(list, color, self.light).map(|channel| channel * alpha + (1. - alpha));
        let bounds = self.cell(name, shows);
        self.quad(bounds, [1.; 3], 1.);
        self.push(bounds, list, None);
        self.quad(bounds, color, alpha);
        self.scene.vn_pop_isolation();
    }

    /// `color` behind a `backdrop-filter: brightness(2)` in the layer of a matrix that turns red
    /// into blue and halves alpha.
    fn backdrop_in_matrix(&mut self, name: &'static str, color: [f32; 3]) {
        let [r, g, b] =
            reference(&[Brightness(2.)], color, self.light).map(|channel| channel.min(1.));
        let mut shows = [b, g, r];
        for (channel, below) in shows.iter_mut().zip(color) {
            *channel = (*channel + below) * 0.5;
        }
        let bounds = self.cell(name, shows);
        self.quad(bounds, color, 1.);
        let matrix = VnColorMatrix {
            group_id: 0,
            values: [
                0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 0., 0., 0., 0., 0.5, 0.,
            ],
            linear_rgb: false,
        };
        self.scene.vn_push_isolation(VnIsolation {
            geometry: std::sync::Arc::new(VnClipGeometry::rect(bounds)),
            color_filter: Some(std::sync::Arc::new(matrix.into())),
            text_paint: None,
            content_mask: ContentMask::rect(bounds),
            capture: None,
            opacity: None,
        });
        let filter = VnBackdropFilter {
            behind_group: true,
            ..VnBackdropFilter::new(&[Brightness(2.)], &[])
        };
        let mut rect = BackdropBlurRect {
            bounds,
            content_mask: ContentMask::rect(bounds),
            ..Default::default()
        };
        self.scene.vn_set_backdrop_filter(&mut rect, &filter);
        self.scene.insert_primitive(rect);
        self.scene.vn_pop_isolation();
    }

    /// Rows of `color` and black, a pixel each, behind a `backdrop-filter` of `list` at `opacity`.
    fn backdrop(
        &mut self,
        name: &'static str,
        list: &[VnFilterFunction],
        color: [f32; 3],
        opacity: f32,
    ) {
        let light = self.light;
        let blur = list.iter().position(|function| matches!(function, Blur(_)));
        let mut shows = match blur {
            Some(at) => {
                let [full, none] =
                    [1., 0.].map(|share| reference(&list[..at], color.map(|c| c * share), light));
                let mean = std::array::from_fn(|channel| (full[channel] + none[channel]) * 0.5);
                reference(&list[at + 1..], mean, light)
            }
            None => reference(list, color, light),
        };
        for (channel, below) in shows.iter_mut().zip(color) {
            *channel = *channel * opacity + below * (1. - opacity);
        }
        let bounds = self.cell(name, shows);
        self.quad(bounds, color, 1.);
        if blur.is_some() {
            for row in 0..CELL as usize / 2 {
                let mut line = bounds;
                line.origin.y.0 = row as f32 * 2. + 1.;
                line.size.height.0 = 1.;
                self.quad(line, [0.; 3], 1.);
            }
        }
        let filter = VnBackdropFilter::new(list, &[]);
        let mut rect = BackdropBlurRect {
            bounds,
            content_mask: ContentMask::rect(bounds),
            blur_radius: ScaledPixels(f32::from(filter.blur)),
            opacity,
            ..Default::default()
        };
        self.scene.vn_set_backdrop_filter(&mut rect, &filter);
        self.scene.insert_primitive(rect);
    }

    /// Checks 8-bit pixels of an SDR frame.
    pub fn check_sdr(&self, image: &image::RgbaImage) -> Result<()> {
        self.check(1.5 / 255., |x, y| {
            let [r, g, b, _] = image.get_pixel(x, y).0;
            [r, g, b].map(|channel| f32::from(channel) / 255.)
        })
    }

    /// Checks scRGB pixels, with SDR white at [`SDR_WHITE`].
    pub fn check_hdr(&self, output: &[[f32; 4]]) -> Result<()> {
        let width = self.width();
        self.check(0.004, |x, y| {
            let [r, g, b, _] = output[(y * width + x) as usize];
            [r, g, b].map(|channel| vn_srgb_encode(channel / SDR_WHITE))
        })
    }

    fn check(&self, off: f32, pixel: impl Fn(u32, u32) -> [f32; 3]) -> Result<()> {
        for (index, (name, want)) in self.cells.iter().enumerate() {
            let got = pixel(index as u32 * HEIGHT + HEIGHT / 2, HEIGHT / 2);
            for (got, want) in got.into_iter().zip(want) {
                ensure!(
                    (got - want).abs() <= off * want.max(1.),
                    "{name}: {got} instead of {want}"
                );
            }
        }
        Ok(())
    }
}

/// `hdr` paints some colours above SDR white, which no filter may clip.
pub fn page(atlas: &dyn PlatformAtlas, hdr: bool) -> Result<Page> {
    let (gain, light) = if hdr {
        (1.25, VN_LIGHT_CEILING)
    } else {
        (1., 1.)
    };
    let mut page = Page {
        scene: Scene::default(),
        cells: Vec::new(),
        light,
    };
    let red = [gain, 0., 0.];
    let warm = [0.9 * gain, 0.6 * gain, 0.2 * gain];
    let blue = [0x33, 0x66, 0x99].map(|channel| channel as f32 / 255.);

    page.layer(
        "brightness then grayscale",
        &[Brightness(2.), Grayscale(1.)],
        red,
        1.,
    );
    page.layer(
        "grayscale then brightness",
        &[Grayscale(1.), Brightness(2.)],
        red,
        1.,
    );
    page.layer("brightness(0)", &[Brightness(0.)], warm, 1.);
    page.layer("brightness above 1", &[Brightness(1.5)], blue, 1.);
    page.layer("partial grayscale", &[Grayscale(0.4)], warm, 1.);
    page.layer(
        "translucent",
        &[Brightness(2.), Grayscale(0.5)],
        warm,
        128. / 255.,
    );

    let bounds = page.cell(
        "a filter in a filter",
        reference(&[Brightness(2.), Grayscale(1.)], red, light),
    );
    page.push(bounds, &[Grayscale(1.)], None);
    page.push(bounds, &[Brightness(2.)], None);
    page.quad(bounds, red, 1.);
    page.scene.vn_pop_isolation();
    page.scene.vn_pop_isolation();

    let faded = reference(&[Brightness(2.)], warm, light).map(|channel| channel * 0.5 + 0.5);
    let bounds = page.cell("a fade in a filter", faded);
    page.quad(bounds, [1.; 3], 1.);
    page.push(bounds, &[Brightness(2.)], None);
    page.push(bounds, &[], Some(0.5));
    page.quad(bounds, warm, 1.);
    page.scene.vn_pop_isolation();
    page.scene.vn_pop_isolation();

    let tile_size = size(DevicePixels(8), DevicePixels(8));
    let image = atlas
        .get_or_insert_with(
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(0x4d52_7110),
                frame_index: 0,
            }),
            &mut || {
                let texels = [0x99, 0x66, 0x33, 0xff].repeat(64);
                Ok(Some((tile_size, std::borrow::Cow::Owned(texels))))
            },
        )?
        .context("the image tile was not allocated")?;
    let list = [Brightness(3.), Grayscale(0.5)];
    let bounds = page.cell("an image", reference(&list, blue, light));
    page.push(bounds, &list, None);
    page.scene.insert_primitive(PolychromeSprite {
        order: 0,
        pad: 0,
        tile: image,
        grayscale: false.into(),
        opacity: 1.,
        bounds,
        content_mask: ContentMask::rect(bounds),
        corner_radii: Corners::default(),
        transformation: TransformationMatrix::unit(),
        tint: Hsla::transparent_black(),
        corner_shapes: CornerShapes::default(),
    });
    page.scene.vn_pop_isolation();

    let glyph = atlas
        .get_or_insert_with(
            AtlasKey::Svg(RenderSvgParams {
                path: "filter-test-glyph".into(),
                size: tile_size,
            }),
            &mut || Ok(Some((tile_size, std::borrow::Cow::Owned(vec![255; 64])))),
        )?
        .context("the glyph tile was not allocated")?;
    let list = [Grayscale(1.), Brightness(0.5)];
    let bounds = page.cell("text", reference(&list, blue, light));
    page.push(bounds, &list, None);
    page.scene.insert_primitive(MonochromeSprite {
        order: 0,
        raw_coverage: false.into(),
        tile: glyph,
        bounds,
        content_mask: ContentMask::rect(bounds),
        color: rgb(0x336699).into(),
        transformation: TransformationMatrix::unit(),
        animation: SpriteAnimationId::NONE,
        pad: 0,
    });
    page.scene.vn_pop_isolation();

    page.backdrop_in_matrix("backdrop: inside a color matrix", warm);

    let blur = Blur(px(8.));
    page.backdrop(
        "backdrop: brightness then grayscale",
        &[Brightness(2.), Grayscale(1.)],
        red,
        1.,
    );
    page.backdrop(
        "backdrop: grayscale then brightness",
        &[Grayscale(1.), Brightness(2.)],
        red,
        1.,
    );
    page.backdrop("backdrop: brightness(0)", &[Brightness(0.)], warm, 1.);
    page.backdrop("backdrop: half opaque", &[Brightness(2.)], warm, 0.5);
    page.backdrop(
        "backdrop: brightness then blur",
        &[Brightness(2.), blur],
        warm,
        1.,
    );
    page.backdrop(
        "backdrop: blur then brightness",
        &[blur, Brightness(2.)],
        warm,
        1.,
    );
    page.backdrop(
        "backdrop: brightness, blur and saturate",
        &[Brightness(3.), Grayscale(0.5), blur, Saturate(0.5)],
        warm,
        1.,
    );
    page.scene.finish();
    Ok(page)
}

/// An encoded EDR frame as [`Page::check_hdr`] reads it.
pub fn encoded_to_output(pixels: &mut [[f32; 4]]) {
    for channel in pixels.iter_mut().flat_map(|pixel| &mut pixel[..3]) {
        *channel = decode_signed(*channel) * SDR_WHITE;
    }
}
