//! Images a program makes of pixels and draws in its elements.

use std::sync::Arc;

use gpui::{size, Bounds, Pixels, Size, VnImage, Window, VN_IMAGE_SIDE};

use super::{Canvas, ElementContext, Rect};

/// An image of RGBA pixels for [`Canvas::draw_image`]. A clone is the same image.
///
/// It can be made, changed and dropped on any thread, and drawn in several elements. A change is
/// shown with the next frame, records nothing again and copies only what changed to the GPU. At most
/// 4 MB of all images are copied in a frame: a larger one appears, or changes, a few frames later.
///
/// The pixels stay in memory beside those on the GPU, which may lose them. Both are given back when
/// the last clone is dropped and no picture shows the image any more, or by [`Self::release`].
#[derive(Clone, Debug)]
pub struct Image(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    image: Arc<VnImage>,
    /// After the image: the frame it asks for must find the image gone.
    _wake: WakeOnDrop,
}

/// Asks for the frame that gives the video memory back.
#[derive(Debug)]
struct WakeOnDrop;

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        sk_runtime::frames::wake();
    }
}

/// Why an image was not made or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageError {
    /// A side of 0 pixels, or of more than [`Image::MAX_SIDE`].
    Size { width: u32, height: u32 },
    /// Not four bytes for each pixel.
    Length { expected: usize, given: usize },
    /// The rectangle is not within the image.
    Outside,
    /// [`Image::release`] was called, on this clone or another.
    Released,
}

impl std::fmt::Display for ImageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Size { width, height } => write!(
                f,
                "an image of {width} by {height} pixels: a side has 1 to {} of them",
                Image::MAX_SIDE
            ),
            Self::Length { expected, given } => write!(
                f,
                "{given} bytes of pixels where {expected} are needed, four for each pixel"
            ),
            Self::Outside => write!(f, "the rectangle to change is not within the image"),
            Self::Released => write!(f, "the image was released: make a new one"),
        }
    }
}

impl std::error::Error for ImageError {}

/// How pixels are drawn at a size that is not their own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageFilter {
    /// Blended with their neighbours.
    #[default]
    Smooth,
    /// Enlarged to squares. An image made smaller is blended all the same.
    Nearest,
}

fn check_length(width: u32, height: u32, given: usize) -> Result<(), ImageError> {
    let expected = width as usize * height as usize * 4;
    match given == expected {
        true => Ok(()),
        false => Err(ImageError::Length { expected, given }),
    }
}

/// Asks for the frame that shows a change, unless the image `has` no pixels any more.
fn woken(has: bool) -> Result<(), ImageError> {
    if !has {
        return Err(ImageError::Released);
    }
    sk_runtime::frames::wake();
    Ok(())
}

impl Image {
    pub const MAX_SIDE: u32 = VN_IMAGE_SIDE;

    /// `pixels` are rows from the top, four bytes a pixel: red, green, blue and an alpha the
    /// colours are not multiplied by, as in a web page's `ImageData`.
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self, ImageError> {
        let sides = 1..=Self::MAX_SIDE;
        if !sides.contains(&width) || !sides.contains(&height) {
            return Err(ImageError::Size { width, height });
        }
        check_length(width, height, pixels.len())?;
        Ok(Self(Arc::new(Shared {
            image: VnImage::new([width, height], pixels),
            _wake: WakeOnDrop,
        })))
    }

    pub fn size(&self) -> Size<u32> {
        let [width, height] = self.0.image.size();
        size(width, height)
    }

    /// Replaces all pixels. The size stays.
    pub fn update(&self, pixels: Vec<u8>) -> Result<(), ImageError> {
        let [width, height] = self.0.image.size();
        check_length(width, height, pixels.len())?;
        woken(self.0.image.replace(pixels))
    }

    /// Replaces the pixels of the rectangle that starts at `x`, `y`.
    pub fn update_rect(
        &self,
        [x, y]: [u32; 2],
        [width, height]: [u32; 2],
        pixels: &[u8],
    ) -> Result<(), ImageError> {
        let own = self.0.image.size();
        let within = |at: u32, side: u32, of: u32| at.checked_add(side).is_some_and(|v| v <= of);
        if !within(x, width, own[0]) || !within(y, height, own[1]) {
            return Err(ImageError::Outside);
        }
        check_length(width, height, pixels.len())?;
        if pixels.is_empty() {
            return Ok(());
        }
        woken(self.0.image.write([x, y, width, height], pixels))
    }

    /// Gives its memory back at once, whoever still holds or shows it: nothing is drawn in its
    /// place from now on, and it cannot be changed any more.
    pub fn release(&self) {
        self.0.image.release();
        sk_runtime::frames::wake();
    }
}

/// An image to draw: which part of it, where.
pub(super) struct Drawn {
    image: Arc<VnImage>,
    /// Origin and size in its pixels.
    source: [f32; 4],
    bounds: Bounds<Pixels>,
    filter: ImageFilter,
    alpha: f32,
}

impl Drawn {
    pub fn is_finite(&self) -> bool {
        let rect = Rect::from(self.bounds);
        [rect.x, rect.y, rect.width, rect.height]
            .iter()
            .all(|v| v.is_finite())
    }

    pub fn paint(&self, out: &mut gpui::VnPartPaint, alpha: f32) {
        let nearest = self.filter == ImageFilter::Nearest;
        let alpha = self.alpha * alpha;
        out.picture(&self.image, self.source, self.bounds, nearest, alpha);
    }
}

impl Canvas<'_> {
    /// How images are drawn from here on.
    pub fn set_image_filter(&mut self, filter: ImageFilter) {
        self.state.filter = filter;
    }

    /// Draws the whole image into `rect`.
    pub fn draw_image(&mut self, image: &Image, rect: Rect) {
        let size = image.size();
        let source = Rect::new(0., 0., size.width as f32, size.height as f32);
        self.draw_image_part(image, source, rect);
    }

    /// Draws the part `source` of the image, in its pixels, into `rect`. What of `source` lies
    /// outside the image is left out.
    pub fn draw_image_part(&mut self, image: &Image, source: Rect, rect: Rect) {
        let given = [source.x, source.y, source.width, source.height];
        if !given.iter().all(|v| v.is_finite()) {
            return self.say_not_finite();
        }
        let size = image.size();
        let Some((source, rect)) = within(source, rect, size.width as f32, size.height as f32)
        else {
            return;
        };
        let bounds = self.state.rect(rect);
        self.emit(super::canvas::Op::Image(Drawn {
            image: image.0.image.clone(),
            source: [source.x, source.y, source.width, source.height],
            bounds,
            filter: self.state.filter,
            alpha: self.state.alpha,
        }));
    }
}

/// `source` cut to an image of this size, and `rect` cut by as much.
fn within(source: Rect, rect: Rect, width: f32, height: f32) -> Option<(Rect, Rect)> {
    let cut = |at: f32, side: f32, most: f32, to: f32, to_side: f32| {
        let (from, end) = (at.max(0.), (at + side).min(most));
        let k = to_side / side;
        (end > from && to_side > 0.)
            .then(|| (from, end - from, to + (from - at) * k, (end - from) * k))
    };
    let (x, w, to_x, to_w) = cut(source.x, source.width, width, rect.x, rect.width)?;
    let (y, h, to_y, to_h) = cut(source.y, source.height, height, rect.y, rect.height)?;
    Some((Rect::new(x, y, w, h), Rect::new(to_x, to_y, to_w, to_h)))
}

impl ElementContext<'_> {
    /// The video memory of the images of all elements in the window, in bytes: their pixels, those
    /// of smaller copies, and room for further ones.
    pub fn image_memory(&self) -> u64 {
        self.window.vn_image_bytes()
    }
}

thread_local! {
    static SEEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether an image was changed or dropped since the last call. The main window asks.
pub(super) fn changed(window: &Window) -> bool {
    let changes = gpui::vn_image_changes();
    crate::windows::is_primary(crate::windows::key(window)) && SEEN.replace(changes) != changes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_past_the_image_takes_its_share_of_the_place() {
        let cut = within(
            Rect::new(-10., 5., 40., 10.),
            Rect::new(0., 0., 80., 20.),
            20.,
            20.,
        );
        let (source, rect) = cut.unwrap();
        assert_eq!(source, Rect::new(0., 5., 20., 10.));
        assert_eq!(rect, Rect::new(20., 0., 40., 20.));
        let outside = Rect::new(30., 0., 10., 10.);
        assert!(within(outside, rect, 20., 20.).is_none());
    }

    #[test]
    fn a_rectangle_that_ends_past_every_number_is_refused() {
        let image = Image::new(4, 4, vec![0; 64]).unwrap();
        let far = image.update_rect([u32::MAX, 0], [2, 1], &[0; 8]);
        assert_eq!(far, Err(ImageError::Outside));
        assert!(Image::new(u32::MAX, u32::MAX, Vec::new()).is_err());
    }
}
