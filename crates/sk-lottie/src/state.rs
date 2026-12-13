//! The persistent playback state behind one `<lottie>` node: the prepared animation, the transport
//! and the rendered-frame cache. Free of `Window` so transport and events are testable without one.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use serde_json::Value;

use crate::backend::{self, Backend, Rasteriser};
use crate::normalize::{self, Normalization};
use crate::transport::Transport;

#[derive(Debug)]
pub enum LottieError {
    Decompress(std::io::Error),
    Json(serde_json::Error),
    Parse(String),
    ExpressionTimeout,
    Unsupported(Vec<String>),
}

impl LottieError {
    pub fn advisories(&self) -> &[String] {
        match self {
            Self::Unsupported(issues) => issues,
            _ => &[],
        }
    }
}

impl std::fmt::Display for LottieError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decompress(error) => write!(f, "gzip decode failed: {error}"),
            Self::Json(error) => write!(f, "not valid JSON: {error}"),
            Self::Parse(detail) => write!(f, "not a valid Lottie animation: {detail}"),
            Self::ExpressionTimeout => f.write_str(
                "a Lottie expression exceeded its time limit. Simplify the expression or export keyframes instead.",
            ),
            Self::Unsupported(issues) => {
                write!(f, "animation uses {} unsupported feature(s)", issues.len())?;
                if let Some(first) = issues.first() {
                    write!(f, "; first: {first}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for LottieError {}

#[derive(Debug, Clone, PartialEq)]
pub struct LottieMeta {
    pub version: String,
    pub frame_rate: f32,
    pub in_point: f32,
    pub out_point: f32,
    pub total_frames: f32,
    pub duration: Duration,
    pub width: u32,
    pub height: u32,
    pub telegram_sticker: bool,
}

/// How playback behaves at the end of the active segment; mirrors lottie-web's `loop`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoopMode {
    None,
    #[default]
    Loop,
    /// `loop: <n>`: wrap `n` times then complete, so the animation plays `n + 1` times, as in lottie-web.
    Count(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    #[default]
    Forward,
    Reverse,
}

impl Direction {
    pub(crate) fn sign(self) -> f32 {
        match self {
            Self::Forward => 1.0,
            Self::Reverse => -1.0,
        }
    }

    pub(crate) fn flipped(self) -> Self {
        match self {
            Self::Forward => Self::Reverse,
            Self::Reverse => Self::Forward,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayMode {
    #[default]
    Normal,
    Bounce,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LottieEvent {
    EnterFrame { frame: f32, elapsed: f32 },
    LoopComplete { count: u32 },
    Complete,
}

/// The outcome of one [`LottieState::advance`] tick. Flat and `Copy`: it runs for every animating node every frame and must not allocate.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Advance {
    /// The playhead moved, so the cached frame is stale and the host must repaint.
    pub needs_repaint: bool,
    pub entered_frame: Option<f32>,
    pub loops_completed: u32,
    pub completed: bool,
    pub loop_count: u32,
    pub elapsed_frames: f32,
}

impl Advance {
    pub fn events(&self) -> impl Iterator<Item = LottieEvent> + '_ {
        let enter = self.entered_frame.map(|frame| LottieEvent::EnterFrame {
            frame,
            elapsed: self.elapsed_frames,
        });
        let first_loop = self.loop_count - self.loops_completed;
        let loops = (0..self.loops_completed).map(move |index| LottieEvent::LoopComplete {
            count: first_loop + index + 1,
        });
        let complete = self.completed.then_some(LottieEvent::Complete);
        enter.into_iter().chain(loops).chain(complete)
    }
}

struct CachedFrame {
    /// `f32::to_bits` of the frame the raster was produced at (a paused playhead does not move, so bit equality is exact).
    frame_bits: u32,
    width: u32,
    height: u32,
    image: Arc<RenderImage>,
}

pub struct LottieState {
    renderer: Rasteriser,
    advisories: Vec<String>,
    transport: Transport,

    cached: Option<CachedFrame>,
    /// Held one extra frame before `Window::drop_image`: the scene being presented may still reference it.
    previous: Option<Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
}

impl LottieState {
    /// Parses `bytes` (plain Lottie JSON or a gzipped `.tgs`, sniffed by the `1f 8b` magic) and
    /// prepares it for rendering. What [`crate::normalize`] cannot fix comes back as [`LottieError::Unsupported`].
    pub fn load(bytes: &[u8]) -> Result<Self, LottieError> {
        Self::load_with(Backend::preferred(), bytes)
    }

    /// [`Self::load`] with the rasteriser named; a backend that was not compiled in is an error, not a silent downgrade.
    pub fn load_with(backend: Backend, bytes: &[u8]) -> Result<Self, LottieError> {
        let Prepared {
            renderer,
            meta,
            advisories,
            ..
        } = prepare(backend, bytes)?;

        Ok(Self {
            renderer,
            advisories,
            transport: Transport::new(meta),
            cached: None,
            previous: None,
            retired: Vec::new(),
        })
    }

    pub fn meta(&self) -> &LottieMeta {
        self.transport.meta()
    }

    pub fn transport(&self) -> &Transport {
        &self.transport
    }

    pub fn backend(&self) -> Backend {
        self.renderer.backend()
    }

    pub fn advisories(&self) -> &[String] {
        &self.advisories
    }

    /// A terminal rendering failure that stopped playback.
    pub fn error(&self) -> Option<&LottieError> {
        self.renderer.error()
    }

    pub fn play(&mut self) {
        if self.error().is_none() {
            self.transport.play()
        }
    }

    pub fn pause(&mut self) {
        self.transport.pause()
    }

    pub fn stop(&mut self) {
        self.transport.stop()
    }

    pub fn seek_frame(&mut self, frame: f32) {
        self.transport.seek_frame(frame)
    }

    pub fn seek_progress(&mut self, progress: f32) {
        self.transport.seek_progress(progress)
    }

    pub fn frame(&self) -> f32 {
        self.transport.frame()
    }

    pub fn progress(&self) -> f32 {
        self.transport.progress()
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.transport.set_speed(speed)
    }

    pub fn speed(&self) -> f32 {
        self.transport.speed()
    }

    pub fn set_direction(&mut self, direction: Direction) {
        self.transport.set_direction(direction)
    }

    pub fn direction(&self) -> Direction {
        self.transport.direction()
    }

    pub fn set_loop_mode(&mut self, loop_mode: LoopMode) {
        self.transport.set_loop_mode(loop_mode)
    }

    pub fn loop_mode(&self) -> LoopMode {
        self.transport.loop_mode()
    }

    pub fn set_play_mode(&mut self, play_mode: PlayMode) {
        self.transport.set_play_mode(play_mode)
    }

    pub fn set_segment(&mut self, segment: Option<(f32, f32)>) {
        self.transport.set_segment(segment)
    }

    pub fn active_segment(&self) -> (f32, f32) {
        self.transport.active_segment()
    }

    pub fn needs_frame(&self) -> bool {
        self.transport.needs_frame()
    }

    pub fn is_finished(&self) -> bool {
        self.transport.is_finished()
    }

    pub fn is_playing(&self) -> bool {
        self.transport.is_playing()
    }

    pub fn advance(&mut self, dt: Duration) -> Advance {
        self.transport.advance(dt)
    }

    /// Rasterises the current frame for a CSS box of `size` logical pixels on a display of `scale`,
    /// at physical size, scaled by `min(width_px / w, height_px / h)`. Memoised on `(frame, width_px,
    /// height_px)`. `None` for a zero-area box or rendering failure. See [`Self::error`].
    pub fn render_frame(&mut self, size: (f32, f32), scale: f32) -> Option<Arc<RenderImage>> {
        let width_px = (size.0 * scale).round().max(0.0) as u32;
        let height_px = (size.1 * scale).round().max(0.0) as u32;
        if self.error().is_some() || width_px == 0 || height_px == 0 {
            return None;
        }

        let frame = self.transport.frame();
        let frame_bits = frame.to_bits();
        if let Some(cached) = &self.cached {
            if cached.frame_bits == frame_bits
                && cached.width == width_px
                && cached.height == height_px
            {
                return Some(cached.image.clone());
            }
        }

        let meta = self.transport.meta();
        let intrinsic = (meta.width.max(1), meta.height.max(1));
        let raster_scale =
            (width_px as f32 / intrinsic.0 as f32).min(height_px as f32 / intrinsic.1 as f32);
        let (raster_width, raster_height) = backend::raster_size(intrinsic, raster_scale);
        let raster = self
            .renderer
            .render(frame, raster_scale, raster_width, raster_height);
        if self.error().is_some() {
            self.pause();
        }
        let raster = raster?;

        let buffer = RgbaImage::from_raw(raster.width, raster.height, raster.bgra)?;
        let image = Arc::new(RenderImage::new(vec![Frame::new(buffer)]).dynamic());

        if let Some(previous) = self.previous.take() {
            if !self
                .cached
                .as_ref()
                .is_some_and(|current| current.image.id == previous.id)
            {
                self.retired.push(previous);
            }
        }
        self.previous = self.cached.take().map(|cached| cached.image);
        self.cached = Some(CachedFrame {
            frame_bits,
            width: width_px,
            height: height_px,
            image: image.clone(),
        });
        Some(image)
    }

    /// Rasters no longer painted whose atlas tiles the caller must release with `Window::drop_image`;
    /// drain every frame, or a 60fps animation leaks one texture per frame.
    #[must_use = "the atlas tiles leak unless these are passed to Window::drop_image"]
    pub fn take_retired(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.retired)
    }

    #[must_use = "the atlas tiles leak unless these are passed to Window::drop_image"]
    pub fn take_all_images(&mut self) -> Vec<Arc<RenderImage>> {
        let mut images = std::mem::take(&mut self.retired);
        images.extend(self.previous.take());
        images.extend(self.cached.take().map(|cached| cached.image));
        images
    }
}

/// The raster [`LottieState::render_frame`] draws for a box of `size` logical px on a `scale`
/// display, sized as both backends size it; a host that draws elsewhere asks this for the same pixels.
pub fn raster_size_for(meta: &LottieMeta, size: (f32, f32), scale: f32) -> Option<(u32, u32)> {
    let width_px = (size.0 * scale).round().max(0.0) as u32;
    let height_px = (size.1 * scale).round().max(0.0) as u32;
    if width_px == 0 || height_px == 0 {
        return None;
    }
    let intrinsic = (meta.width.max(1), meta.height.max(1));
    let raster_scale =
        (width_px as f32 / intrinsic.0 as f32).min(height_px as f32 / intrinsic.1 as f32);
    Some(backend::raster_size(intrinsic, raster_scale))
}

/// A loaded document, before any transport: what [`LottieState`] and [`crate::Animation`] are built from.
pub(crate) struct Prepared {
    pub renderer: Rasteriser,
    pub meta: LottieMeta,
    pub advisories: Vec<String>,
    pub json_bytes: usize,
}

pub(crate) fn prepare(backend: Backend, bytes: &[u8]) -> Result<Prepared, LottieError> {
    let json = if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read as _;
        let mut text = String::new();
        flate2::read::GzDecoder::new(bytes)
            .read_to_string(&mut text)
            .map_err(LottieError::Decompress)?;
        text
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };

    let mut document: Value = serde_json::from_str(&json).map_err(LottieError::Json)?;
    let json_bytes = json.len();
    drop(json);
    let telegram_sticker = document.get("tgs").is_some();
    let normalization = normalize::normalize(&mut document);
    let mut advisories = advisories_for(normalization);
    prepare_assets(&mut document, backend, &mut advisories)?;

    let meta = read_meta(&document, telegram_sticker)?;
    let renderer = Rasteriser::load(backend, document, &meta)?;
    Ok(Prepared {
        renderer,
        meta,
        advisories,
        json_bytes,
    })
}

fn prepare_assets(
    document: &mut Value,
    backend: Backend,
    advisories: &mut Vec<String>,
) -> Result<(), LottieError> {
    let mut skipped = HashSet::new();
    let mut formats = BTreeSet::new();
    if let Some(assets) = document.get_mut("assets").and_then(Value::as_array_mut) {
        for asset in assets.iter_mut() {
            if let Some(id) = prepare_asset(asset, backend, true, &mut formats)? {
                skipped.insert(id.to_owned());
            }
        }
        // Rasterlottie rejects image layers with a missing source. Null layers retain parenting and timing.
        if backend == Backend::Rasterlottie && !skipped.is_empty() {
            for precomp in assets {
                skip_image_layers(precomp, &skipped);
            }
            skip_image_layers(document, &skipped);
        }
    }
    if let Some(slots) = document.get_mut("slots").and_then(Value::as_object_mut) {
        for asset in slots.values_mut().filter_map(|slot| slot.get_mut("p")) {
            prepare_asset(asset, backend, false, &mut formats)?;
        }
    }
    if let Some(fonts) = document
        .pointer_mut("/fonts/list")
        .and_then(Value::as_array_mut)
    {
        for font in fonts.iter_mut().filter_map(Value::as_object_mut) {
            match font.get("fPath") {
                None => {}
                Some(path) if path.as_str() == Some("") => {
                    font.remove("fPath");
                }
                Some(path) if path.as_str().is_some_and(|p| p.starts_with("data:font/")) => {}
                Some(_) => return Err(external_asset()),
            }
        }
    }
    advisories.extend(formats.into_iter().map(|format| format!("Skipped an unsupported embedded image ({format}). Use a base64-encoded PNG or JPEG with a matching media type.")));
    Ok(())
}

fn skip_image_layers(composition: &mut Value, skipped: &HashSet<String>) {
    if let Some(layers) = composition.get_mut("layers").and_then(Value::as_array_mut) {
        for layer in layers {
            if layer["ty"].as_i64() == Some(2)
                && layer["refId"]
                    .as_str()
                    .is_some_and(|id| skipped.contains(id))
            {
                layer["ty"] = Value::from(3);
                layer.as_object_mut().unwrap().remove("refId");
            }
        }
    }
}

fn external_asset() -> LottieError {
    LottieError::Unsupported(vec![
        "The animation references an external asset. Embed its images, fonts and audio as data: URLs."
            .into(),
    ])
}

/// Returns the id of an image whose source was omitted.
fn prepare_asset<'a>(
    asset: &'a mut Value,
    backend: Backend,
    allow_audio: bool,
    formats: &mut BTreeSet<String>,
) -> Result<Option<&'a str>, LottieError> {
    let Some(source) = asset.get("p") else {
        return Ok(None);
    };
    let source = source.as_str().ok_or_else(external_asset)?;
    let (scheme, data) = source.split_once(':').ok_or_else(external_asset)?;
    if !scheme.eq_ignore_ascii_case("data") {
        return Err(external_asset());
    }
    if source.starts_with("data:audio/")
        && allow_audio
        && ["w", "h"]
            .into_iter()
            .all(|key| asset.get(key).is_none_or(|size| size.as_f64() == Some(0.0)))
    {
        asset["e"] = Value::from(1);
        return Ok(None);
    }

    let mime = data.split([';', ',']).next().unwrap_or_default();
    if supported_image(source, mime, backend) {
        // ThorVG interprets even a data URL as a filename if the embedded flag is absent.
        asset["e"] = Value::from(1);
    } else {
        let format = if mime.len() <= 64
            && !mime.is_empty()
            && mime
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/.+-".contains(&b))
        {
            mime
        } else {
            "unknown format"
        };
        formats.insert(format.to_owned());
        asset.as_object_mut().unwrap().remove("p");
        return Ok(asset["id"].as_str());
    }
    Ok(None)
}

fn supported_image(source: &str, mime: &str, backend: Backend) -> bool {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use image::ImageFormat;

    let Some((header, data)) = source.split_once(',') else {
        return false;
    };
    if !header.starts_with("data:")
        || !header
            .split(';')
            .skip(1)
            .any(|parameter| parameter == "base64")
    {
        return false;
    }
    let data = match backend {
        Backend::ThorVg => {
            if !matches!(mime, "image/png" | "image/jpeg" | "image/jpg")
                || !source.starts_with("data:image/")
            {
                return false;
            }
            data
        }
        Backend::Rasterlottie => data.trim(),
    };

    // ThorVG probes other document loaders if the specified image decoder fails.
    let mut signature = [0; 12];
    let Some(prefix) = data.as_bytes().get(..16) else {
        return false;
    };
    if STANDARD.decode_slice(prefix, &mut signature).is_err() {
        return false;
    }
    let declared = if mime.eq_ignore_ascii_case("image/jpg") {
        Some(ImageFormat::Jpeg)
    } else {
        ImageFormat::from_mime_type(mime.to_ascii_lowercase())
    };
    matches!(
        declared,
        Some(
            ImageFormat::Png
                | ImageFormat::Jpeg
                | ImageFormat::Gif
                | ImageFormat::Bmp
                | ImageFormat::WebP
        )
    ) && image::guess_format(&signature).ok() == declared
}

/// Reads [`LottieMeta`] straight out of the Bodymovin document, not from a backend: the engines
/// disagree on the timeline (ThorVG's frame count is 0-based and its duration already divided by
/// the frame rate) and `meta()` must not depend on which is compiled in.
fn read_meta(document: &Value, telegram_sticker: bool) -> Result<LottieMeta, LottieError> {
    fn number(document: &Value, key: &str) -> Result<f32, LottieError> {
        document
            .get(key)
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .ok_or_else(|| {
                LottieError::Parse(format!("missing or non-numeric required field {key:?}"))
            })
    }

    let frame_rate = number(document, "fr")?;
    let in_point = number(document, "ip")?;
    let out_point = number(document, "op")?;
    let width = number(document, "w")?.max(0.0) as u32;
    let height = number(document, "h")?.max(0.0) as u32;
    let total_frames = out_point - in_point;

    Ok(LottieMeta {
        version: document
            .get("v")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        frame_rate,
        in_point,
        out_point,
        total_frames,
        duration: Duration::from_secs_f32(if frame_rate > 0.0 {
            (total_frames / frame_rate).max(0.0)
        } else {
            0.0
        }),
        width,
        height,
        telegram_sticker,
    })
}

fn advisories_for(normalization: Normalization) -> Vec<String> {
    let mut advisories = Vec::new();
    // Worded without naming a backend: `rasterlottie` needs the pass, ThorVG reads both idioms natively.
    if normalization.terminator_keyframes > 0 {
        advisories.push(format!(
            "filled {} Bodymovin terminator keyframe(s) ({{\"t\": n}} with no \"s\") \
             with the value the previous keyframe implies",
            normalization.terminator_keyframes
        ));
    }
    if normalization.solid_layers > 0 {
        advisories.push(format!(
            "rewrote {} solid layer(s) into the equivalent filled rectangles",
            normalization.solid_layers
        ));
    }
    advisories
}
