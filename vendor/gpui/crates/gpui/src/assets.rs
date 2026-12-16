use crate::{DevicePixels, Pixels, Result, SharedString, Size, size};
use smallvec::SmallVec;

use image::{Delay, Frame};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub(crate) struct MaskCoverage {
    frame: usize,
    pub size: (u32, u32),
    pub records: Vec<[f32; 4]>,
}

#[derive(Default)]
struct MaskCache {
    frames: OnceLock<(Instant, Vec<Duration>)>,
    coverage: [parking_lot::Mutex<Option<MaskCoverage>>; 2],
}
use std::{
    borrow::Cow,
    fmt,
    hash::Hash,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

/// A source of assets for this app to use.
pub trait AssetSource: 'static + Send + Sync {
    /// Returns the cache key for an image in a project SVG, without reading its contents.
    fn svg_image_key(&self, source: Option<&crate::Resource>, href: &str) -> Option<String> {
        matches!(source, Some(crate::Resource::Embedded(_))).then(|| href.to_owned())
    }

    /// Reads an SVG image by the key returned by `svg_image_key`.
    fn read_svg_image(
        &self,
        _source: Option<&crate::Resource>,
        _href: &str,
    ) -> std::result::Result<Vec<u8>, String> {
        Err("External SVG images are disabled here. Embed the image as a data: URL.".into())
    }

    /// Load the given asset from the source path.
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>>;

    /// List the assets at the given path.
    fn list(&self, path: &str) -> Result<Vec<SharedString>>;
}

impl AssetSource for () {
    fn load(&self, _path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(None)
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

/// A unique identifier for the image cache
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ImageId(pub usize);

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
#[expect(missing_docs)]
pub struct RenderImageParams {
    pub image_id: ImageId,
    pub frame_index: usize,
}

/// A cached and processed image, in BGRA format
pub struct RenderImage {
    /// The ID associated with this image
    pub id: ImageId,
    /// The scale factor of this image on render.
    pub(crate) scale_factor: f32,
    data: SmallVec<[Frame; 1]>,
    mask: OnceLock<Box<MaskCache>>,
    /// vue-native: one frame of a moving picture (a video, an animation). The
    /// host's [`crate::ImageResampler`] is not asked about it: its next frame
    /// is a new image, and a placeholder whose atlas tile the GPU fills has no
    /// pixels worth reading.
    dynamic: bool,
    gpu_size: Option<Size<DevicePixels>>,
    /// vue-native: the size the picture has, when its pixels are a smaller
    /// copy of it ([`Self::with_natural_size`]). Layout and `object-fit` read
    /// this, so an image an embedder swapped for the copy it is drawn from
    /// lays out and fits exactly as the full decode did.
    natural: Option<Size<DevicePixels>>,
}

impl PartialEq for RenderImage {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for RenderImage {}

impl RenderImage {
    /// Create a new image from the given data.
    pub fn new(data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        static NEXT_ID: AtomicUsize = AtomicUsize::new(0);

        Self {
            id: ImageId(NEXT_ID.fetch_add(1, SeqCst)),
            scale_factor: 1.0,
            data: data.into(),
            mask: OnceLock::new(),
            dynamic: false,
            gpu_size: None,
            natural: None,
        }
    }

    /// An atlas-backed GPU picture with no placeholder CPU pixel allocation.
    /// The host must upload its GPU tile before painting. Missing tiles are
    /// skipped, rather than falling back to an invented CPU image.
    pub fn from_gpu(size: Size<DevicePixels>) -> Self {
        let mut image = Self::new(SmallVec::new());
        image.gpu_size = Some(size);
        image.dynamic = true;
        image
    }

    /// vue-native: marks this single-frame image as a smaller copy of a picture
    /// of `natural` pixels. [`Self::size`] and [`Self::as_bytes`] stay the copy's;
    /// [`Self::natural_size`] (layout, `object-fit`) answers `natural`, so the copy
    /// can stand in for the full decode in the asset cache
    /// ([`crate::ImageSource::replace_cached`]).
    pub fn with_natural_size(mut self, natural: Size<DevicePixels>) -> Self {
        self.natural = Some(natural);
        self
    }

    /// vue-native: the picture's own size in pixels: the one
    /// [`Self::with_natural_size`] recorded, else the pixels' size.
    pub fn natural_size(&self, frame_index: usize) -> Size<DevicePixels> {
        self.natural.unwrap_or_else(|| self.size(frame_index))
    }

    /// vue-native: are these pixels a smaller copy of the picture
    /// ([`Self::with_natural_size`])?
    pub fn is_reduced(&self) -> bool {
        self.natural.is_some()
    }

    /// vue-native: marks this image as one frame of a moving picture, which
    /// [`crate::Window::paint_image`] draws as it is (see `dynamic`).
    pub fn dynamic(mut self) -> Self {
        self.dynamic = true;
        self
    }

    /// vue-native: whether [`Self::dynamic`] marked this image.
    pub fn is_dynamic(&self) -> bool {
        self.dynamic
    }

    /// vue-native: the next frame of the same picture, `data` under THIS image's
    /// id. One id is one atlas key, so
    /// [`crate::Window::write_image_tile`] writes these pixels into the tile
    /// this image already has, and a scene that samples that tile shows them on
    /// its next present. Keeps [`Self::dynamic`] and the scale factor.
    pub fn successor(&self, data: impl Into<SmallVec<[Frame; 1]>>) -> Self {
        Self {
            id: self.id,
            scale_factor: self.scale_factor,
            data: data.into(),
            mask: OnceLock::new(),
            dynamic: self.dynamic,
            gpu_size: None,
            natural: None,
        }
    }

    /// Frame of an animated CSS mask, starting when first painted.
    pub fn mask_frame(&self) -> usize {
        self.mask_frame_at(Instant::now())
    }

    fn mask_frame_at(&self, now: Instant) -> usize {
        if self.data.len() < 2 {
            return 0;
        }
        let (start, ends) = self
            .mask
            .get_or_init(Default::default)
            .frames
            .get_or_init(|| {
                let mut end = Duration::ZERO;
                (
                    now,
                    self.data
                        .iter()
                        .map(|f| {
                            end += Duration::from(f.delay()).max(Duration::from_millis(1));
                            end
                        })
                        .collect(),
                )
            });
        let t = now.saturating_duration_since(*start).as_nanos() % ends.last().unwrap().as_nanos();
        ends.partition_point(|end| end.as_nanos() <= t)
    }

    pub(crate) fn with_mask_coverage(
        &self,
        frame: usize,
        lum: bool,
        drawn: (f32, f32),
        f: impl FnOnce(&MaskCoverage),
    ) {
        let Some(src) = self.data.get(frame).map(Frame::buffer) else {
            return;
        };
        let axis = |n: u32, d: f32| n.min((d.ceil() as u32).clamp(1, 2048));
        let size = (axis(src.width(), drawn.0), axis(src.height(), drawn.1));
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let mut slot = self.mask.get_or_init(Default::default).coverage[lum as usize].lock();
        if let Some(hit) = slot
            .as_ref()
            .filter(|hit| hit.size == size && hit.frame == frame)
        {
            f(hit);
            return;
        }
        // RenderImage stores straight BGRA. Filter coverage, including alpha, before packing.
        let mut gray = image::GrayImage::from_fn(src.width(), src.height(), |x, y| {
            let [b, g, r, a] = src.get_pixel(x, y).0;
            image::Luma([if lum {
                ((0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) * a as f32 / 255.)
                    .round() as u8
            } else {
                a
            }])
        });
        if size != src.dimensions() {
            gray = image::imageops::resize(
                &gray,
                size.0,
                size.1,
                image::imageops::FilterType::Triangle,
            );
        }
        let records = gray
            .as_raw()
            .chunks(16)
            .map(|block| {
                let mut packed = [0u32; 4];
                for (j, &alpha) in block.iter().enumerate() {
                    packed[j / 4] |= u32::from(alpha) << (8 * (j % 4));
                }
                packed.map(f32::from_bits)
            })
            .collect();
        f(slot.insert(MaskCoverage {
            frame,
            size,
            records,
        }));
    }

    /// Convert this image into a byte slice.
    pub fn as_bytes(&self, frame_index: usize) -> Option<&[u8]> {
        self.data
            .get(frame_index)
            .map(|frame| frame.buffer().as_raw().as_slice())
    }

    /// Get the size of this image, in pixels.
    pub fn size(&self, frame_index: usize) -> Size<DevicePixels> {
        if frame_index == 0 {
            if let Some(size) = self.gpu_size {
                return size;
            }
        }
        self.data
            .get(frame_index)
            .map(|frame| {
                let (width, height) = frame.buffer().dimensions();
                size(width.into(), height.into())
            })
            .unwrap_or_default()
    }

    /// Get the size of this image, in pixels for display, adjusted for the scale factor.
    pub(crate) fn render_size(&self, frame_index: usize) -> Size<Pixels> {
        self.natural_size(frame_index)
            .map(|v| (v.0 as f32 / self.scale_factor).into())
    }

    /// Get the delay of this frame from the previous
    pub fn delay(&self, frame_index: usize) -> Delay {
        self.data
            .get(frame_index)
            .map(|frame| frame.delay())
            .unwrap_or(Delay::from_numer_denom_ms(100, 1))
    }

    /// Get the number of frames for this image.
    pub fn frame_count(&self) -> usize {
        if self.gpu_size.is_some() {
            return 1;
        }
        self.data.len()
    }
}

impl fmt::Debug for RenderImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageData")
            .field("id", &self.id)
            .field("size", &self.data.first().map(|f| f.buffer().dimensions()))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallvec::SmallVec;

    #[test]
    fn mask_frames_filter_straight_alpha_and_reuse_coverage() {
        let frame = |alpha| {
            Frame::from_parts(
                image::RgbaImage::from_fn(2, 2, |x, y| {
                    image::Rgba([255, 255, 255, if x == y { alpha } else { 0 }])
                }),
                0,
                0,
                Delay::from_numer_denom_ms(25, 1),
            )
        };
        let im = RenderImage::new(vec![frame(128), frame(255)]);
        let now = Instant::now();
        for (ms, i) in [(0, 0), (24, 0), (25, 1), (50, 0)] {
            assert_eq!(im.mask_frame_at(now + Duration::from_millis(ms)), i);
        }
        let sample = |frame, lum, d| {
            let mut out = None;
            im.with_mask_coverage(frame, lum, (d, d), |c| {
                out = Some((c.records[0][0].to_bits() & 255, c.records.as_ptr()))
            });
            out.unwrap()
        };
        let first = sample(0, true, 2.);
        assert_eq!(first.0, 128);
        assert_eq!(sample(0, false, 2.).0, 128);
        assert_eq!(sample(0, true, 2.), first);
        assert_eq!(sample(0, true, 1.).0, 64);
        assert_eq!(sample(1, true, 1.).0, 128);
    }

    #[test]
    fn gpu_image_keeps_intrinsics_without_a_cpu_placeholder() {
        let dimensions = size(DevicePixels(16384), DevicePixels(16384));
        let gpu = RenderImage::from_gpu(dimensions);
        assert_eq!(gpu.size(0), dimensions);
        assert_eq!(gpu.natural_size(0), dimensions);
        assert_eq!(gpu.frame_count(), 1);
        assert_eq!(gpu.as_bytes(0), None);
        assert_eq!(gpu.size(1), Size::default());
        assert!(gpu.is_dynamic());
    }

    #[test]
    fn empty_render_image_does_not_panic() {
        let image = RenderImage::new(SmallVec::new());
        assert_eq!(image.frame_count(), 0);
        assert_eq!(image.size(0), Size::default());
        assert_eq!(image.as_bytes(0), None);
        assert_eq!(image.render_size(0), Size::default());
        assert_eq!(image.delay(0), Delay::from_numer_denom_ms(100, 1));
        let _ = format!("{image:?}");
    }

    #[test]
    fn a_frame_of_a_moving_picture_is_marked_dynamic() {
        let still = RenderImage::new(SmallVec::new());
        assert!(!still.is_dynamic());
        let frame = RenderImage::new(SmallVec::new()).dynamic();
        assert!(frame.is_dynamic());
        assert_ne!(still.id, frame.id);
    }

    #[test]
    fn a_reduced_copy_lays_out_at_the_natural_size() {
        let pixels = image::RgbaImage::new(4, 2);
        let copy = RenderImage::new(SmallVec::from_const([Frame::new(pixels)]))
            .with_natural_size(size(DevicePixels(400), DevicePixels(200)));
        assert!(copy.is_reduced());
        assert_eq!(copy.size(0), size(DevicePixels(4), DevicePixels(2)));
        assert_eq!(
            copy.natural_size(0),
            size(DevicePixels(400), DevicePixels(200))
        );
        assert_eq!(
            copy.render_size(0),
            size(Pixels::from(400.), Pixels::from(200.))
        );
        let full = RenderImage::new(SmallVec::from_const([Frame::new(image::RgbaImage::new(
            3, 3,
        ))]));
        assert!(!full.is_reduced());
        assert_eq!(full.natural_size(0), full.size(0));
    }
}
