//! The images of the node graph, and `<picture-probe>` for the specs.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use sk_app::embed::element::{
    at, rgb, Canvas, Change, ElementContext, Image, ImageFilter, NativeElement, Rect, TextZoom,
    View,
};
use skathi_macros::data;

/// The nodes that show what they make.
pub const PICTURED: [&str; 2] = ["Noise", "Gradient"];

const SIDE: u32 = 96;

fn image(pixel: impl Fn(f32, f32) -> [u8; 3]) -> Image {
    let part = |v: u32| v as f32 / SIDE as f32;
    let pixels = (0..SIDE * SIDE).flat_map(|i| {
        let [r, g, b] = pixel(part(i % SIDE), part(i / SIDE));
        [r, g, b, 255]
    });
    Image::new(SIDE, SIDE, pixels.collect()).expect("four bytes for each pixel")
}

/// A number from 0 to 1 for every whole place.
fn random(x: i32, y: i32) -> f32 {
    let mixed =
        (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_mul(1_274_126_177);
    (mixed as u32 >> 16) as f32 / 65_535.
}

fn noise(x: f32, y: f32) -> f32 {
    let (left, top) = (x.floor(), y.floor());
    let ease = |v: f32| v * v * (3. - 2. * v);
    let (u, v) = (ease(x - left), ease(y - top));
    let corner = |dx: i32, dy: i32| random(left as i32 + dx, top as i32 + dy);
    let row = |dy: i32| corner(0, dy) * (1. - u) + corner(1, dy) * u;
    row(0) * (1. - v) + row(1) * v
}

/// The images of [`PICTURED`].
pub fn thumbnails() -> [Image; 2] {
    let clouds = image(|x, y| {
        let octaves = [(4., 0.55), (8., 0.3), (16., 0.15)];
        let sum: f32 = octaves.iter().map(|(f, a)| noise(x * f, y * f) * a).sum();
        [(sum * 255.) as u8; 3]
    });
    let gradient = image(|x, y| {
        let mix = |from: f32, to: f32, by: f32| (from + (to - from) * by) as u8;
        [mix(40., 255., x), mix(110., 180., y), mix(255., 90., x)]
    });
    [clouds, gradient]
}

#[data(crate = sk_app::embed)]
#[derive(serde::Serialize, Clone, PartialEq)]
pub struct Counted {
    /// How often it painted.
    paints: u32,
    /// The bytes of images on the GPU.
    images: f64,
}

/// `<picture-probe>`: text at the `scale` it is given, followed as `step` and `rest` say, and an
/// image that `image` makes on another thread, changes, drops or releases. With `still` it asks for
/// no frame of its own.
#[derive(Default)]
pub struct Probe {
    image: Option<Image>,
    /// Where the load asked for last leaves its image. One given up has a place nobody looks at.
    loaded: Arc<Mutex<Option<Image>>>,
    made: u64,
    asked: String,
    paints: u32,
    said: Option<Counted>,
    still: bool,
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
/// The side of an image that takes many frames to reach the GPU.
const LARGE: u32 = 4096;

impl Probe {
    pub fn new(cx: &mut ElementContext) -> Self {
        let mut own = Self::default();
        own.read(cx);
        own
    }

    fn read(&mut self, cx: &mut ElementContext) {
        self.still = cx.attribute("still").is_some();
        if !self.still {
            cx.animate();
        }
        let mut number = |name: &str| cx.attribute(name).and_then(|v| v.parse::<f32>().ok());
        let scale = number("scale").unwrap_or(1.);
        if let (Some(step), Some(rest)) = (number("step"), number("rest")) {
            let rest = Duration::from_secs_f32(rest / 1000.);
            cx.set_text_zoom(TextZoom::new(step, rest));
        }
        cx.set_view("text", View::new(scale, at(10.3, 60.4)));
        let asked = cx.attribute("image").unwrap_or_default();
        if asked == self.asked {
            return;
        }
        match (asked.as_str(), &self.image) {
            ("load" | "large", _) => {
                self.loaded = Arc::default();
                let (loaded, handle) = (self.loaded.clone(), cx.handle());
                let side = if asked == "large" { LARGE } else { 2 };
                std::thread::spawn(move || {
                    let pixels = RED.repeat((side * side) as usize);
                    let image = Image::new(side, side, pixels).expect("four bytes a pixel");
                    *loaded.lock().unwrap() = Some(image);
                    handle.wake();
                });
            }
            ("change", Some(image)) => {
                let image = image.clone();
                std::thread::spawn(move || image.update_rect([1, 0], [1, 1], &BLUE));
            }
            ("release", Some(image)) => image.release(),
            ("drop", _) => {
                self.loaded = Arc::default();
                self.image = None;
                cx.repaint();
            }
            _ => {}
        }
        self.asked = asked;
    }
}

impl NativeElement for Probe {
    fn paint(&mut self, canvas: &mut Canvas) {
        self.paints += 1;
        canvas.set_fill(rgb(0x000000));
        let size = canvas.size();
        canvas.fill_rect(Rect::new(0., 0., size.width, size.height));
        canvas.world("text", |c| {
            c.set_fill(rgb(0xffffff));
            for line in 0..8 {
                let text = "The five boxing wizards jump quickly, lined up 0123456789";
                c.fill_text(text, at(0., 10. + line as f32 * 17.3));
            }
        });
        if let Some(image) = &self.image {
            canvas.part("image", self.made, |c| {
                c.set_image_filter(ImageFilter::Nearest);
                c.draw_image(image, Rect::new(10., 10., 40., 40.));
            });
        }
    }

    fn update(&mut self, change: Change, cx: &mut ElementContext) {
        match change {
            Change::Attributes(_) => self.read(cx),
            Change::Woken => {
                let loaded = self.loaded.lock().unwrap().take();
                if loaded.is_some() {
                    self.image = loaded;
                    self.made += 1;
                    cx.repaint();
                }
            }
            Change::Frame(_) => {
                let counted = Counted {
                    paints: self.paints,
                    images: cx.image_memory() as f64,
                };
                if self.said.as_ref() != Some(&counted) {
                    cx.emit("counted", &counted);
                    self.said = Some(counted);
                }
                if !self.still {
                    cx.animate();
                }
            }
            _ => {}
        }
    }
}
