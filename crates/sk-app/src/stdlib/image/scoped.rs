mod thumbnail;

use super::*;
use crate::permissions::{self, Scope};
use std::sync::{atomic::AtomicUsize, mpsc, Mutex};

pub(super) const SIDE: u32 = 4096;
const PER_ISOLATE: usize = 4;
static JOBS: AtomicUsize = AtomicUsize::new(0);

pub(super) fn scope(g: *mut c_void) -> Option<Arc<Scope>> {
    permissions::of(support::tasks::owner(g))
}

pub(in crate::stdlib) struct Charge {
    scope: Arc<Scope>,
    bytes: usize,
}

impl Charge {
    pub(super) fn new(scope: &Arc<Scope>, bytes: usize) -> Result<Self, Failure> {
        if !scope.alive() || !scope.try_reserve(bytes) {
            return Err(Failure::Quota);
        }
        Ok(Self {
            scope: scope.clone(),
            bytes,
        })
    }

    fn keep(&mut self, bytes: usize) -> Result<(), Failure> {
        let released = self.bytes.checked_sub(bytes).ok_or(Failure::Quota)?;
        self.scope.release(released);
        self.bytes = bytes;
        Ok(())
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.scope.release(self.bytes);
    }
}

pub(super) struct Ticket(Arc<Scope>);

impl Ticket {
    pub(super) fn take(g: *mut c_void) -> Result<Option<Self>, Failure> {
        let Some(scope) = scope(g) else {
            return Ok(None);
        };
        if !scope.alive() || !permissions::take_place(&scope.image_jobs, PER_ISOLATE, &JOBS, 64) {
            return Err(Failure::Jobs);
        }
        Ok(Some(Self(scope)))
    }

    pub(super) fn scope(&self) -> &Arc<Scope> {
        &self.0
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        permissions::give_place(&self.0.image_jobs, &JOBS);
    }
}

type Job = Box<dyn FnOnce(bool) + Send>;

pub(super) fn schedule(scope: Arc<Scope>, job: Job) {
    static QUEUE: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for n in 0..2 {
            let rx = rx.clone();
            let _ = std::thread::Builder::new()
                .name(format!("sk-image-{n}"))
                .spawn(move || loop {
                    let next = rx.lock().unwrap().recv();
                    let Ok(job) = next else { break };
                    job(true);
                });
        }
        tx
    });
    let job: Job = Box::new(move |started| {
        if scope.alive() {
            job(started);
        }
    });
    if let Err(e) = QUEUE.send(job) {
        (e.0)(false);
    }
}

pub(super) struct Input {
    pub bytes: Vec<u8>,
    held: Option<Charge>,
}

impl Input {
    pub(super) fn new(g: *mut c_void, data: &[u8]) -> Result<Self, Failure> {
        let held = scope(g).map(|s| Charge::new(&s, data.len())).transpose()?;
        Ok(Self {
            bytes: data.to_vec(),
            held,
        })
    }

    pub(super) fn append(&mut self, data: &[u8]) -> Result<(), Failure> {
        let len = self.bytes.len() + data.len();
        if let Some(held) = &mut self.held
            && len > self.bytes.capacity()
        {
            let mut next = Charge::new(&held.scope, len.max(self.bytes.capacity() * 2))
                .or_else(|_| Charge::new(&held.scope, len))?;
            self.bytes.reserve_exact(next.bytes - self.bytes.len());
            next.keep(self.bytes.capacity())?;
            *held = next;
        }
        self.bytes.extend_from_slice(data);
        Ok(())
    }
}

fn pixels(w: u32, h: u32) -> Result<usize, Failure> {
    if w.max(h) > SIDE {
        return Err(Failure::Range(format!(
            "Images in an isolate must be at most {SIDE} pixels per side"
        )));
    }
    Ok(w as usize * h as usize * 4)
}

pub(super) type Held<T> = (T, Option<Charge>);

fn retain(p: Pixels, mut charge: Charge) -> Result<Held<Pixels>, Failure> {
    charge.keep(p.rgba.capacity())?;
    Ok((p, Some(charge)))
}

pub(super) fn resize(
    scope: Option<&Arc<Scope>>,
    bytes: &[u8],
    w: u32,
    h: u32,
    width: u32,
    height: u32,
    filter: sk_resample::Filter,
) -> Result<Held<Pixels>, Failure> {
    let mut held = scope
        .map(|s| {
            pixels(w, h)?;
            pixels(width, height)?;
            Charge::new(s, sk_resample::resize_bytes(w, h, width, height, filter))
        })
        .transpose()?;
    let rgba = sk_resample::resize(bytes, w, h, width, height, false, filter);
    if let Some(charge) = &mut held {
        charge.keep(rgba.capacity())?;
    }
    Ok((
        Pixels {
            width,
            height,
            rgba,
        },
        held,
    ))
}

struct Output {
    data: Input,
    position: usize,
    full: bool,
}

impl std::io::Seek for Output {
    fn seek(&mut self, from: std::io::SeekFrom) -> std::io::Result<u64> {
        let mut cursor = Cursor::new(&self.data.bytes);
        cursor.set_position(self.position as u64);
        let pos = cursor.seek(from)?;
        if pos > self.data.bytes.len() as u64 {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        self.position = pos as usize;
        Ok(pos)
    }
}

impl std::io::Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = bytes.len().min(self.data.bytes.len() - self.position);
        self.data.bytes[self.position..self.position + n].copy_from_slice(&bytes[..n]);
        self.data.append(&bytes[n..]).map_err(|_| {
            self.full = true;
            std::io::ErrorKind::OutOfMemory
        })?;
        self.position += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(super) fn encoded(
    scope: Option<&Arc<Scope>>,
    bytes: &[u8],
    w: u32,
    h: u32,
    mime: &'static str,
    quality: Option<f64>,
) -> Result<Held<Vec<u8>>, Failure> {
    let Some(scope) = scope else {
        return encode(bytes, w, h, mime, quality).map(|v| (v, None));
    };
    let size = pixels(w, h)?;
    let mut out = Output {
        data: Input {
            bytes: Vec::new(),
            held: Some(Charge::new(scope, 0)?),
        },
        full: false,
        position: 0,
    };
    let result = match mime {
        "image/jpeg" => {
            let _rgb = Charge::new(scope, size / 4 * 3)?;
            let mut rgb = Vec::with_capacity(size / 4 * 3);
            for p in bytes.chunks_exact(4) {
                let a = u32::from(p[3]);
                rgb.extend([p[0], p[1], p[2]].map(|v| ((u32::from(v) * a + 127) / 255) as u8));
            }
            let q = (quality.unwrap_or(0.92) * 100.0).round().clamp(1.0, 100.0) as u8;
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, q).write_image(
                &rgb,
                w,
                h,
                ExtendedColorType::Rgb8,
            )
        }
        _ => {
            let Some(Raster(format)) = codec_of(mime) else {
                return Err(Failure::Encoding(format!("Unsupported encoder {mime}")));
            };
            let scratch = match format {
                ImageFormat::Gif => size + size / 4,
                ImageFormat::WebP | ImageFormat::Tga => size,
                ImageFormat::Qoi => size + size / 4 + 22,
                ImageFormat::Farbfeld => size * 2,
                ImageFormat::Hdr => size * 3 + 5 * w as usize,
                ImageFormat::Ico if w > ICO_SIDE || h > ICO_SIDE => {
                    return Err(Failure::Encoding(format!(
                        "the image is {w}x{h}; image/x-icon holds images of up to {ICO_SIDE} pixels a side, so resize it first"
                    )));
                }
                _ => 0,
            };
            let _working = Charge::new(scope, scratch)?;
            let converted: Vec<u8>;
            let (data, color) = match format {
                ImageFormat::Farbfeld => {
                    converted = bytes
                        .iter()
                        .flat_map(|&c| (c as u16 * 257).to_ne_bytes())
                        .collect();
                    (converted.as_slice(), ExtendedColorType::Rgba16)
                }
                ImageFormat::Hdr => {
                    let mut rgb = Vec::with_capacity(size * 3);
                    rgb.extend(
                        bytes
                            .chunks_exact(4)
                            .flat_map(|p| &p[..3])
                            .flat_map(|&c| (c as f32 / 255.0).to_ne_bytes()),
                    );
                    converted = rgb;
                    (converted.as_slice(), ExtendedColorType::Rgb32F)
                }
                _ => (bytes, ExtendedColorType::Rgba8),
            };
            image::write_buffer_with_format(&mut out, data, w, h, color, format)
        }
    };
    if out.full {
        return Err(Failure::Quota);
    }
    result?;
    Ok((out.data.bytes, out.data.held))
}

fn animation_charge(
    scope: &Arc<Scope>,
    animation: &Animation<'_>,
    format: ImageFormat,
) -> Result<Charge, Failure> {
    let (w, h) = animation.size;
    // The APNG decoder retains the previous and current canvases while yielding a frame.
    let canvases = if format == ImageFormat::Png { 3 } else { 2 };
    Charge::new(scope, pixels(w, h)? * canvases)
}

fn raster_charge(scope: &Arc<Scope>, data: &[u8], format: ImageFormat) -> Result<Charge, Failure> {
    let decoder = raster_decoder(data, format)?;
    let (w, h) = decoder.dimensions();
    let rgba = pixels(w, h)?;
    let raw = usize::try_from(decoder.total_bytes()).map_err(|_| Failure::Quota)?;
    let conversion = if decoder.color_type() == image::ColorType::Rgba8 {
        0
    } else {
        rgba
    };
    Charge::new(scope, raw + conversion)
}

pub(super) fn frame(
    scope: Option<&Arc<Scope>>,
    data: &[u8],
    codec: Codec,
    index: usize,
    side: Option<u32>,
) -> Result<Held<Pixels>, Failure> {
    let Some(scope) = scope else {
        return decode(data, codec, index, side).map(|p| (p, None));
    };
    let Raster(format) = codec else {
        if index != 0 {
            return Err(no_frame(index, 1));
        }
        return svg_frame(scope, data, side);
    };
    if let (0, Some(side)) = (index, side) {
        let small = match format {
            ImageFormat::Png => thumbnail::png(scope, data, side),
            ImageFormat::Gif => thumbnail::gif(scope, data, side),
            _ => Ok(None),
        };
        match small {
            Ok(Some(frame)) => return Ok(frame),
            Err(Failure::Quota) => return Err(Failure::Quota),
            // The full decoder accepts some files the scanline decoders reject.
            Ok(None) | Err(_) => {}
        }
    }
    let Some(animation) = animation(data, format)? else {
        if index != 0 {
            return Err(no_frame(index, 1));
        }
        let input = (format == ImageFormat::Jpeg)
            .then(|| Charge::new(scope, data.len()))
            .transpose()?;
        let mut decoder = raster_decoder(data, format)?;
        let (w, h) = decoder.dimensions();
        pixels(w, h)?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let raw = usize::try_from(decoder.total_bytes()).map_err(|_| Failure::Quota)?;
        let mut source = Charge::new(scope, raw)?;
        let temporary = (format == ImageFormat::Tiff)
            .then(|| Charge::new(scope, raw))
            .transpose()?;
        let mut frame = image::DynamicImage::from_decoder(decoder)?;
        drop(temporary);
        drop(input);
        let (width, height) = side.map_or((w, h), |s| fitted(w, h, s));
        let rgba = pixels(width, height)?;
        if (width, height) != (w, h) {
            // Shrink in the decoder's native colour space before expanding to RGBA.
            let small = Charge::new(scope, rgba * frame.color().bytes_per_pixel() as usize / 4)?;
            frame = frame.thumbnail_exact(width, height);
            source = small;
        }
        if orientation.to_exif() >= 5 {
            let rotated = Charge::new(scope, source.bytes)?;
            frame.apply_orientation(orientation);
            source = rotated;
        } else {
            frame.apply_orientation(orientation);
        }
        let output = if frame.color() == image::ColorType::Rgba8 {
            source
        } else {
            Charge::new(scope, rgba)?
        };
        return retain(Pixels::upright(frame, Orientation::NoTransforms), output);
    };
    let charge = animation_charge(scope, &animation, format)?;
    let frame = match walk(animation, Some(index))? {
        Walk::Count(count) => return Err(no_frame(index, count)),
        Walk::Frame(frame) => frame,
    };
    let (p, held) = retain(frame, charge)?;
    if let Some(side) = side {
        let (w, h) = fitted(p.width, p.height, side);
        if (w, h) != (p.width, p.height) {
            return resize(
                Some(scope),
                &p.rgba,
                p.width,
                p.height,
                w,
                h,
                Default::default(),
            );
        }
    }
    Ok((p, held))
}

pub(super) fn tracks(
    scope: Option<&Arc<Scope>>,
    data: &[u8],
    codec: Codec,
) -> Result<(usize, bool), Failure> {
    match (scope, codec) {
        (Some(scope), Raster(format)) => {
            if let Some(animation) = animation(data, format)? {
                let _canvas = animation_charge(scope, &animation, format)?;
                return match walk(animation, None)? {
                    Walk::Count(0) => Err(Failure::Encoding("the animation has no frames".into())),
                    Walk::Count(n) => Ok((n, n > 1)),
                    Walk::Frame(_) => unreachable!(),
                };
            }
            let _input = (format == ImageFormat::Jpeg)
                .then(|| Charge::new(scope, data.len()))
                .transpose()?;
            let (w, h) = raster_decoder(data, format)?.dimensions();
            pixels(w, h)?;
            return Ok((1, false));
        }
        (Some(_), Svg) => {
            let (w, h) = svg_size(data)?;
            pixels(w, h)?;
            return Ok((1, false));
        }
        _ => probe(data, codec),
    }
}

pub(super) fn info(
    scope: Option<&Arc<Scope>>,
    data: &[u8],
    codec: Codec,
) -> Result<ImageInfo, Failure> {
    let info = image_info(data, codec)?;
    if scope.is_some() {
        pixels(info.width, info.height)?;
    }
    Ok(info)
}

fn svg_frame(scope: &Arc<Scope>, data: &[u8], side: Option<u32>) -> Result<Held<Pixels>, Failure> {
    use resvg::tiny_skia;
    const MAX_REFERENCE: usize = 2 << 20;
    let refs = Mutex::new(Vec::new());
    let resolver = usvg::ImageHrefResolver::default_data_resolver();
    let failed = std::sync::atomic::AtomicBool::new(false);
    let mut options = gpui::svg_options(|href| {
        #[cfg(feature = "fs")]
        if scope.alive() && scope.fs_roots(false).next().is_some() {
            let mut charge = Charge::new(scope, MAX_REFERENCE).map_err(|_| {
                failed.store(true, std::sync::atomic::Ordering::Release);
                String::new()
            })?;
            if let Some(bytes) = super::super::fs::image_reference(scope, href, MAX_REFERENCE) {
                charge.keep(bytes.capacity()).map_err(|_| String::new())?;
                refs.lock().unwrap().push(charge);
                return Ok(bytes);
            }
        }
        let _ = href;
        Err(String::new())
    });
    options.image_href_resolver.resolve_data = Box::new(|mime, bytes, opts| {
        if bytes.len() > MAX_REFERENCE {
            return None;
        }
        if let Ok(format) = image::guess_format(&bytes) {
            match raster_charge(scope, &bytes, format) {
                Ok(charge) => refs.lock().unwrap().push(charge),
                Err(_) => {
                    failed.store(true, std::sync::atomic::Ordering::Release);
                    return None;
                }
            }
        }
        resolver(mime, bytes, opts)
    });
    let tree = usvg::Tree::from_data(data, &options)
        .map_err(|_| Failure::Encoding("Invalid SVG".into()))?;
    if failed.load(std::sync::atomic::Ordering::Acquire) {
        return Err(Failure::Quota);
    }
    let (w, h) = svg_dimensions(tree.size())?;
    pixels(w, h)?;
    let (width, height) = side.map_or((w, h), |s| fitted(w, h, s));
    let charge = Charge::new(scope, pixels(width, height)?)?;
    let mut out = tiny_skia::Pixmap::new(width, height).ok_or(Failure::Quota)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(
            width as f32 / tree.size().width(),
            height as f32 / tree.size().height(),
        ),
        &mut out.as_mut(),
    );
    let mut rgba = out.take();
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    retain(
        Pixels {
            width,
            height,
            rgba,
        },
        charge,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[derive(Default)]
    struct Plugin {
        limit: usize,
        ended: AtomicBool,
        bytes: AtomicUsize,
    }

    impl permissions::Owner for Plugin {
        fn alive(&self) -> bool {
            !self.ended.load(Ordering::Acquire)
        }
        fn reserve(&self, bytes: usize) -> bool {
            self.bytes
                .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                    n.checked_add(bytes).filter(|n| *n <= self.limit)
                })
                .is_ok()
        }
        fn release(&self, bytes: usize) {
            self.bytes.fetch_sub(bytes, Ordering::AcqRel);
        }
    }

    fn plugin() -> (Arc<Plugin>, Arc<Scope>) {
        let p = Arc::new(Plugin {
            limit: 1 << 20,
            ..Default::default()
        });
        let scope = Scope::new(Default::default(), vec![], vec![], p.clone());
        (p, scope)
    }

    #[test]
    fn thumbnails_accept_trailing_png_damage_and_clipped_gif_frames() {
        let (_, scope) = plugin();
        for mime in ["image/png", "image/gif"] {
            let mut file = encode(&[255; 8 * 8 * 4], 8, 8, mime, None).unwrap();
            if mime == "image/png" {
                file.truncate(file.len() - 4);
            } else {
                file[6..8].copy_from_slice(&7u16.to_le_bytes());
            }
            let codec = codec_of(mime).unwrap();
            let (full, _) = frame(Some(&scope), &file, codec, 0, None).unwrap();
            let (small, _) = frame(Some(&scope), &file, codec, 0, Some(4)).unwrap();
            assert_eq!(
                (small.width, small.height),
                fitted(full.width, full.height, 4)
            );
            assert!(small.rgba.iter().all(|&b| b == 255));
        }
    }

    #[test]
    fn png_and_gif_thumbnails_fit_without_a_full_rgba_frame() {
        let (p, scope) = plugin();
        let mut rgba = [255, 0, 0, 255].repeat(640 * 480);
        rgba[640 * 240 * 4..].fill(0);
        for mime in ["image/png", "image/gif"] {
            let file = encode(&rgba, 640, 480, mime, None).unwrap();
            let _input = Charge::new(&scope, file.len()).unwrap();
            let codec = codec_of(mime).unwrap();
            assert!(matches!(
                frame(Some(&scope), &file, codec, 0, None),
                Err(Failure::Quota)
            ));
            let (small, _held) = frame(Some(&scope), &file, codec, 0, Some(160)).unwrap();
            assert_eq!((small.width, small.height), (160, 120));
            let (top, bottom) = small.rgba.split_at(160 * 60 * 4);
            assert!(top.chunks_exact(4).all(|px| px == [255, 0, 0, 255]));
            assert!(bottom.chunks_exact(4).all(|px| px[3] == 0));
        }
        assert_eq!(p.bytes.load(Ordering::Acquire), 0);
    }

    #[cfg(sk_devtools)]
    #[test]
    #[ignore = "large codec fixtures, run in a separate test process"]
    fn isolate_codec_peaks() {
        let p = Arc::new(Plugin {
            limit: sk_isolate::BYTE_LIMIT,
            ..Default::default()
        });
        let scope = Scope::new(Default::default(), vec![], vec![], p.clone());
        let mut failed = Vec::new();
        for &mime in ENCODABLE {
            let (w, h) = if mime == "image/x-icon" {
                (256, 256)
            } else {
                (1920, 1080)
            };
            let rgba = vec![255; pixels(w, h).unwrap()];
            let original = Charge::new(&scope, rgba.len()).unwrap();
            let result = encoded(Some(&scope), &rgba, w, h, mime, None);
            println!(
                "{mime} encode {w}x{h}: {:?}",
                result.as_ref().map(|(v, _)| v.len())
            );
            if result.is_err() {
                failed.push(mime);
            }
            drop(result);
            drop(original);
            assert_eq!(p.bytes.load(Ordering::Acquire), 0);
        }
        for mime in [
            "image/jpeg",
            "image/png",
            "image/gif",
            "image/qoi",
            "image/webp",
            "image/x-tga",
            "image/bmp",
            "image/tiff",
            "image/x-portable-anymap",
            "image/vnd.radiance",
            "image/x-farbfeld",
            "image/vnd-ms.dds",
            "image/x-icon",
        ] {
            let codec = codec_of(mime).unwrap();
            let n = if mime == "image/x-icon" { 256 } else { 4096 };
            let file = if mime == "image/vnd-ms.dds" {
                let mut dds = vec![0; 128 + 4096 * 4096 / 2];
                dds[..4].copy_from_slice(b"DDS ");
                for (offset, value) in [
                    (4, 124u32),
                    (8, 0x81007),
                    (12, n),
                    (16, n),
                    (20, n * n / 2),
                    (76, 32),
                    (80, 4),
                    (108, 0x1000),
                ] {
                    dds[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
                }
                dds[84..88].copy_from_slice(b"DXT1");
                dds
            } else {
                encode(&vec![255; (n * n * 4) as usize], n, n, mime, None).unwrap()
            };
            let Raster(format) = codec else {
                unreachable!()
            };
            let base = crate::heapcount::reset_peak();
            let decoder = raster_decoder(&file, format).unwrap();
            let raw = decoder.total_bytes();
            let full = image::DynamicImage::from_decoder(decoder).unwrap();
            let peak = crate::heapcount::snapshot().unwrap().2 - base;
            println!("{mime} native decode peak {peak} raw {raw}");
            drop(full);
            let base = crate::heapcount::reset_peak();
            let input = Charge::new(&scope, file.len());
            let result = input
                .as_ref()
                .ok()
                .map(|_| frame(Some(&scope), &file, codec, 0, Some(300)));
            let shape = result
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .map(|(px, _)| (px.width, px.height));
            let thumbnail_peak = crate::heapcount::snapshot().unwrap().2 - base;
            println!(
                "{mime} input {} thumbnail {shape:?} peak {thumbnail_peak}",
                file.len()
            );
            if shape.is_some() {
                assert!(
                    thumbnail_peak as usize + file.len() <= sk_isolate::BYTE_LIMIT,
                    "{mime}"
                );
            }
            if matches!(mime, "image/png" | "image/gif")
                || peak as usize + file.len() <= sk_isolate::BYTE_LIMIT
            {
                assert_eq!(shape, Some((n.min(300), n.min(300))), "{mime}");
            } else {
                assert!(
                    matches!(input, Err(Failure::Quota))
                        || matches!(result, Some(Err(Failure::Quota))),
                    "{mime}"
                );
            }
            drop(result);
            drop(input);
            assert_eq!(p.bytes.load(Ordering::Acquire), 0);
        }
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="4096"/>"#;
        let (image, _charge) = frame(Some(&scope), svg, Svg, 0, Some(300)).unwrap();
        assert_eq!((image.width, image.height), (300, 300));
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn a_buffer_keeps_its_charge_until_its_last_reader_leaves() {
        let (p, scope) = plugin();
        let data = vec![0; 64 * 64 * 4];
        let (out, charge) = encoded(Some(&scope), &data, 64, 64, "image/png", None).unwrap();
        let retained = out.capacity();
        let region = Region::charged(out, charge);
        let reader = region.clone();
        drop(region);
        assert_eq!(p.bytes.load(Ordering::Acquire), retained);
        assert!(matches!(
            resize(Some(&scope), &[], 512, 512, 256, 256, Default::default()),
            Err(Failure::Quota)
        ));
        assert_eq!(p.bytes.load(Ordering::Acquire), retained);
        drop(reader);
        assert_eq!(p.bytes.load(Ordering::Acquire), 0);
    }

    #[test]
    fn saturated_isolate_workers_leave_the_app_free_and_skip_cancelled_jobs() {
        let (p, scope) = plugin();
        let wait = Duration::from_secs(8);
        let (ready, started) = mpsc::channel();
        let mut blockers = Vec::new();
        for _ in 0..2 {
            let (resume, paused) = mpsc::channel::<()>();
            blockers.push(resume);
            let ready = ready.clone();
            schedule(
                scope.clone(),
                Box::new(move |_| {
                    ready.send(()).unwrap();
                    let _ = paused.recv_timeout(wait);
                }),
            );
        }
        for _ in &blockers {
            started.recv_timeout(wait).unwrap();
        }
        let (tx, rx) = mpsc::channel();
        schedule(
            scope,
            Box::new(move |_| {
                let _ = tx.send(());
            }),
        );
        let (app, done) = mpsc::channel();
        crate::embed::pool_run(Box::new(move || app.send(()).unwrap()));
        done.recv_timeout(wait).unwrap();
        p.ended.store(true, Ordering::Release);
        drop(blockers);
        assert!(matches!(
            rx.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
}
