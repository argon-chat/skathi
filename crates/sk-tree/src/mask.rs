//! CSS `mask`: the painter gpui calls ([`gpui::VnMask`]) to draw a mask's layers over the element's
//! border box. An SVG layer is rasterised as an alpha mask at the device size it is drawn at, so an
//! icon stays sharp at any scale; a raster image and a gradient paint as a background layer would.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    point, px, size, App, Bounds, Corners, Hsla, ImageSource, Pixels, Resource, SharedString,
    Window,
};
use sk_css::{MaskBox, MaskCompositing, MaskStack, PaintLayer, TileLength};

use crate::bgimage::{head, is_svg, load, tiles, Load};

/// Gives the element its `mask`, if it has one. `leaf`: it paints nothing but its own background.
pub(crate) fn apply(
    style: &mut gpui::StyleRefinement,
    id: u32,
    extras: &sk_css::Extras,
    leaf: bool,
) {
    let meshes = style.vn_mask_meshes.clone().unwrap_or_default();
    let Some(mut stack) = extras.resolve_mask_stack(&meshes) else {
        return;
    };
    if !meshes.is_empty() {
        simplify(&mut stack);
    }
    let simple = stack.groups.iter().all(|l| {
        l.origin == MaskBox::Border
            && l.clip == MaskBox::Border
            && l.composite == MaskCompositing::Add
            && l.luminance == stack.luminance
    });
    let tint_leaf = simple
        && leaf
        && !stack.luminance
        && stack
            .layers
            .iter()
            .all(|l| matches!(l, PaintLayer::Image { .. }));
    let in_composite = meshes.is_empty() && !simple
        || (!tint_leaf
            && stack
                .layers
                .iter()
                .all(|l| matches!(l, PaintLayer::Gradient(_))));
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    format!("{stack:?}").hash(&mut hasher);
    let key = hasher.finish();
    let stack = Rc::new(stack);
    style.vn_mask = Some(gpui::VnMask {
        luminance: stack.luminance,
        tint_leaf,
        no_clip: stack.groups.iter().any(|g| g.clip == MaskBox::NoClip),
        key,
        paint: Some(Rc::new(move |boxes, tint, window, cx| {
            if in_composite {
                // A simple mask is not cut by the element's `border-radius`.
                let boxes = if simple {
                    boxes.map(|(bounds, _)| (bounds, Corners::default()))
                } else {
                    boxes
                };
                let layers = brushes(id, &stack, boxes, window, cx);
                window.vn_mask_layers(layers);
            } else {
                paint(id, &stack, simple, boxes, tint, window, cx)
            }
        })),
    });
}

/// Mesh gradients are drawn, not evaluated in the compositing shader, so the layers of a mask with
/// one add up in one mode, inside their boxes.
fn simplify(stack: &mut MaskStack) {
    let mut advise = false;
    for group in &mut stack.groups {
        if group.composite != MaskCompositing::Add
            || group.clip == MaskBox::NoClip
            || group.luminance != stack.luminance
        {
            advise = true;
            group.composite = MaskCompositing::Add;
            group.luminance = stack.luminance;
            if group.clip == MaskBox::NoClip {
                group.clip = MaskBox::Border;
            }
        }
    }
    if advise {
        crate::render::warn_compat(
            "mask-mesh-gradient",
            "a mask with a `mesh-gradient()` layer adds its layers up in one `mask-mode`, inside \
             the box. `mask-composite` other than `add`, different modes and `mask-clip: no-clip` \
             are not applied to it. Put the mesh in a mask of its own on a wrapping element",
        );
    }
}

fn mask_box(boxes: gpui::VnMaskBoxes, at: MaskBox) -> (Bounds<Pixels>, Corners<Pixels>) {
    match at {
        MaskBox::Border | MaskBox::NoClip => boxes[0],
        MaskBox::Padding => boxes[1],
        MaskBox::Content => boxes[2],
    }
}

fn mask_frame(image: &gpui::RenderImage, window: &Window, cx: &App) -> usize {
    if image.frame_count() > 1 && !cx.reduce_motion() {
        window.request_animation_frame();
        image.mask_frame()
    } else {
        0
    }
}

fn brushes(
    id: u32,
    stack: &MaskStack,
    boxes: gpui::VnMaskBoxes,
    window: &mut Window,
    cx: &mut App,
) -> Vec<gpui::VnMaskLayer> {
    let reference = |b| mask_box(boxes, b);
    let mut out = Vec::with_capacity(stack.layers.len());
    for group in &stack.groups {
        let area = reference(group.origin).0;
        let mut layer = gpui::VnMaskLayer {
            bounds: area,
            clip: (group.clip != MaskBox::NoClip).then(|| reference(group.clip)),
            background: gpui::transparent_black().into(),
            image: None,
            composite: match group.composite {
                MaskCompositing::Subtract => 1,
                MaskCompositing::Intersect => 2,
                MaskCompositing::Exclude => 3,
                MaskCompositing::DestinationOut => 4,
                _ => 0,
            },
            luminance: group.luminance,
            more: false,
        };
        let parts = &stack.layers[group.start..group.end];
        for (i, part) in parts.iter().enumerate() {
            match part {
                PaintLayer::Gradient(bg) => layer.background = *bg,
                PaintLayer::Mesh(..) => {}
                PaintLayer::Image {
                    url,
                    size: mask_size,
                    position,
                    repeat,
                } => {
                    if let Some(src) = crate::img::background_source(id, url) {
                        match load(&src, window, cx) {
                            Load::Pending => (),
                            Load::Failed => failed(url),
                            Load::Ready(image) => {
                                let svg = is_svg(&src, url);
                                let natural = Image::Raster(image.clone(), svg).natural();
                                let w = f32::from(area.size.width);
                                let h = f32::from(area.size.height);
                                let (tw, th) =
                                    crate::bgimage::tile_size((w, h), natural, *mask_size);
                                let offset = |p, free: f32| {
                                    px(match p {
                                        TileLength::Pixels(v) => v,
                                        TileLength::Fraction(f) => f * free,
                                    })
                                };
                                if tw > 0. && th > 0. {
                                    layer.bounds = Bounds::new(
                                        area.origin
                                            + point(
                                                offset(position.0, w - tw),
                                                offset(position.1, h - th),
                                            ),
                                        size(px(tw), px(th)),
                                    );
                                    let frame = mask_frame(&image, window, cx);
                                    layer.image = Some((image, frame, *repeat, svg));
                                }
                            }
                        }
                    }
                }
            }
            if i + 1 < parts.len() {
                layer.more = true;
                out.push(layer.clone());
            }
        }
        layer.more = false;
        out.push(layer);
    }
    out
}

fn paint(
    id: u32,
    stack: &MaskStack,
    simple: bool,
    boxes: gpui::VnMaskBoxes,
    tint: Option<Hsla>,
    window: &mut Window,
    cx: &mut App,
) {
    for group in &stack.groups {
        let area = mask_box(boxes, group.origin).0;
        let (clip, radii) = mask_box(boxes, group.clip);
        let mut mask = gpui::ContentMask::rect(clip);
        // A simple mask is not cut by the element's `border-radius`.
        if !simple {
            mask.corner_radii = radii;
        }
        paint_group(
            id,
            stack,
            &stack.layers[group.start..group.end],
            (area, mask),
            tint,
            window,
            cx,
        );
    }
}

fn paint_group(
    id: u32,
    stack: &MaskStack,
    layers: &[PaintLayer],
    (area, mask): (Bounds<Pixels>, gpui::ContentMask<Pixels>),
    tint: Option<Hsla>,
    window: &mut Window,
    cx: &mut App,
) {
    let empty = |b: Bounds<Pixels>| b.size.width <= px(0.) || b.size.height <= px(0.);
    if empty(area) || empty(mask.bounds) {
        return;
    }
    let painted = mask.bounds;
    window.with_content_mask(Some(mask), |window| {
        for layer in layers {
            match layer {
                PaintLayer::Gradient(background) | PaintLayer::Mesh(background, _) => {
                    let painted = (painted, Corners::default());
                    crate::bgimage::paint_gradient(layer, *background, painted, area, window)
                }
                PaintLayer::Image {
                    url,
                    size: mask_size,
                    position,
                    repeat,
                } => {
                    let Some(source) = crate::img::background_source(id, url) else {
                        continue;
                    };
                    let svg = !stack.luminance && is_svg(&source, url);
                    let image = if svg {
                        match svg_mask(&source, window, cx) {
                            Load::Pending => continue,
                            Load::Failed => {
                                failed(url);
                                continue;
                            }
                            Load::Ready(mask) => Image::Svg(mask),
                        }
                    } else {
                        match load(&source, window, cx) {
                            Load::Pending => continue,
                            Load::Failed => {
                                failed(url);
                                continue;
                            }
                            Load::Ready(image) => Image::Raster(image, is_svg(&source, url)),
                        }
                    };
                    let natural = image.natural();
                    let frame = (
                        f32::from(area.origin.x),
                        f32::from(area.origin.y),
                        f32::from(area.size.width),
                        f32::from(area.size.height),
                    );
                    let Ok(tiles) = tiles(frame, natural, *mask_size, *position, *repeat) else {
                        crate::render::warn_compat(
                            "mask-image-too-many-tiles",
                            "mask-image: a layer would need too many tiles to cover its box, so \
                             it is left out and the element is hidden there. Give it a larger \
                             mask-size, or `no-repeat`",
                        );
                        continue;
                    };
                    for (x, y, w, h) in tiles {
                        let tile = Bounds {
                            origin: point(px(x), px(y)),
                            size: size(px(w), px(h)),
                        };
                        image.paint(area, tile, tint, window, cx);
                    }
                }
            }
        }
    });
}

fn failed(url: &str) {
    crate::render::warn_compat(
        &format!("mask-image-failed:{}", head(url)),
        &format!(
            "mask-image: url({}) could not be loaded — the layer counts as transparent, as in a \
             browser, so the element is hidden where it would show. The URL takes the same forms \
             and is resolved the same way as an `<img src>`'s",
            head(url)
        ),
    );
}

enum Image {
    Svg(Arc<SvgMask>),
    /// An image, and whether gpui rasterised it from an SVG at twice its size.
    Raster(Arc<gpui::RenderImage>, bool),
}

impl Image {
    fn natural(&self) -> Option<(f32, f32)> {
        let (w, h) = match self {
            Image::Svg(svg) => svg.natural,
            Image::Raster(image, svg) => {
                let raw = image.natural_size(0);
                let scale = if *svg {
                    gpui::SMOOTH_SVG_SCALE_FACTOR
                } else {
                    1.0
                };
                (raw.width.0 as f32 / scale, raw.height.0 as f32 / scale)
            }
        };
        (w > 0.0 && h > 0.0).then_some((w, h))
    }

    fn paint(
        &self,
        area: Bounds<Pixels>,
        tile: Bounds<Pixels>,
        tint: Option<Hsla>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Image::Svg(svg) => {
                // `preserveAspectRatio`'s default: the picture fits the tile, centred.
                let (nw, nh) = svg.natural;
                let scale = (f32::from(tile.size.width) / nw).min(f32::from(tile.size.height) / nh);
                let fitted = size(px(nw * scale), px(nh * scale));
                let at = tile.origin
                    + point(
                        (tile.size.width - fitted.width) / 2.,
                        (tile.size.height - fitted.height) / 2.,
                    );
                let color = tint.unwrap_or_else(gpui::white);
                let _ = window.paint_svg_from(
                    Bounds {
                        origin: at,
                        size: fitted,
                    },
                    svg.key.clone(),
                    &svg.bytes,
                    svg.source.as_ref(),
                    gpui::TransformationMatrix::unit(),
                    color,
                    cx,
                );
            }
            Image::Raster(image, _) => {
                let frame = mask_frame(image, window, cx);
                let paint = |window: &mut Window| {
                    window.paint_image(area, tile, Corners::default(), image.clone(), frame, false)
                };
                let _ = match tint {
                    Some(tint) => window.with_image_tint(tint, paint),
                    None => paint(window),
                };
            }
        }
    }
}

/// An SVG mask image: its bytes, the atlas key its rasters go under, and its natural size.
pub(crate) struct SvgMask {
    source: Option<Resource>,
    bytes: Vec<u8>,
    key: SharedString,
    natural: (f32, f32),
}

impl SvgMask {
    fn parse(
        bytes: Vec<u8>,
        source: Option<Resource>,
        assets: &dyn gpui::AssetSource,
    ) -> Option<Arc<SvgMask>> {
        let options = gpui::svg_asset_options(assets, source.as_ref());
        let tree = usvg::Tree::from_data(&bytes, &options).ok()?;
        drop(options);
        let natural = (tree.size().width(), tree.size().height());
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        source.hash(&mut hasher);
        let key = format!("sk-mask:{:x}", hasher.finish()).into();
        Some(Arc::new(SvgMask {
            source,
            bytes,
            key,
            natural,
        }))
    }
}

thread_local! {
    /// The SVGs that came in memory (`data:`, `blob:`), by gpui image id.
    static INLINE: RefCell<HashMap<u64, Option<Arc<SvgMask>>>> = RefCell::new(HashMap::new());
}

fn svg_mask(source: &ImageSource, window: &mut Window, cx: &mut App) -> Load<Arc<SvgMask>> {
    let mask = match source {
        ImageSource::Resource(resource) => match window.use_asset::<SvgMaskLoader>(resource, cx) {
            None => return Load::Pending,
            Some(mask) => mask,
        },
        ImageSource::Image(image) => INLINE.with(|m| {
            let mut m = m.borrow_mut();
            // An animation swapping data: URLs must not grow this without bound.
            if m.len() >= 64 && !m.contains_key(&image.id) {
                m.clear();
            }
            m.entry(image.id)
                .or_insert_with(|| {
                    SvgMask::parse(image.bytes.clone(), None, cx.asset_source().as_ref())
                })
                .clone()
        }),
        _ => None,
    };
    match mask {
        Some(mask) => Load::Ready(mask),
        None => Load::Failed,
    }
}

enum SvgMaskLoader {}

impl gpui::Asset for SvgMaskLoader {
    type Source = Resource;
    type Output = Option<Arc<SvgMask>>;

    fn load(
        source: Self::Source,
        cx: &mut App,
    ) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let client = cx.resource_loader();
        let assets = cx.asset_source().clone();
        async move {
            let bytes = match &source {
                Resource::Path(path) => std::fs::read(path.as_ref()).ok()?,
                Resource::Uri(uri) => crate::fonts::http_bytes(client, uri.as_ref()).await.ok()?,
                Resource::Embedded(key) => assets.load(&key).ok().flatten()?.to_vec(),
            };
            SvgMask::parse(bytes, Some(source), assets.as_ref())
        }
    }
}
