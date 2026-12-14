use super::*;

fn invalid(error: impl std::fmt::Display) -> Failure {
    Failure::Encoding(error.to_string())
}

fn reduce(
    scope: &Arc<Scope>,
    (w, h): (u32, u32),
    side: u32,
    orientation: Orientation,
    mut read: impl FnMut(u32, &mut [u8]) -> Result<(), Failure>,
) -> Result<Held<Pixels>, Failure> {
    let (width, height) = fitted(w, h, side);
    let bytes = pixels(width, height)?;
    let output = Charge::new(scope, bytes)?;
    let mut rgba = Vec::with_capacity(bytes);
    {
        let _scratch = Charge::new(
            scope,
            w as usize * 4 + width as usize * size_of::<[u64; 5]>(),
        )?;
        let mut row = vec![0; w as usize * 4];
        let mut sums = vec![[0u64; 5]; width as usize];
        for y in 0..h {
            read(y, &mut row)?;
            for (x, p) in row.chunks_exact(4).enumerate() {
                let s = &mut sums[x * width as usize / w as usize];
                let a = u64::from(p[3]);
                for i in 0..3 {
                    s[i] += u64::from(p[i]) * a;
                }
                s[3] += a;
                s[4] += 1;
            }
            if (y + 1) * height / h != y * height / h {
                for s in &mut sums {
                    let [r, g, b, a, count] = std::mem::take(s);
                    rgba.extend([r, g, b].map(|v| ((v + a / 2) / a.max(1)) as u8));
                    rgba.push(((a + count / 2) / count) as u8);
                }
            }
        }
    }
    let _rotated = (orientation.to_exif() >= 5)
        .then(|| Charge::new(scope, bytes))
        .transpose()?;
    let image = image::RgbaImage::from_raw(width, height, rgba).ok_or(Failure::Quota)?;
    retain(Pixels::upright(image.into(), orientation), output)
}

pub(super) fn png(
    scope: &Arc<Scope>,
    data: &[u8],
    side: u32,
) -> Result<Option<Held<Pixels>>, Failure> {
    let mut decoder = png::Decoder::new(Cursor::new(data));
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(invalid)?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    pixels(w, h)?;
    if info.interlaced || info.animation_control.is_some() || w.max(h) <= side {
        return Ok(None);
    }
    let orientation = info
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let channels = reader.output_color_type().0.samples();
    let image = reduce(scope, (w, h), side, orientation, |_, out| {
        let row = reader
            .next_row()
            .map_err(invalid)?
            .ok_or_else(|| invalid("Missing PNG scanline"))?;
        for (src, dst) in row
            .data()
            .chunks_exact(channels)
            .zip(out.chunks_exact_mut(4))
        {
            dst.copy_from_slice(&match src {
                &[g] => [g, g, g, 255],
                &[g, a] => [g, g, g, a],
                &[r, g, b] => [r, g, b, 255],
                &[r, g, b, a] => [r, g, b, a],
                _ => return Err(invalid("Invalid PNG color type")),
            });
        }
        Ok(())
    })?;
    reader.finish().map_err(invalid)?;
    Ok(Some(image))
}

pub(super) fn gif(
    scope: &Arc<Scope>,
    data: &[u8],
    side: u32,
) -> Result<Option<Held<Pixels>>, Failure> {
    let mut options = gif::DecodeOptions::new();
    options.check_frame_consistency(true);
    let mut reader = options.read_info(data).map_err(invalid)?;
    let (w, h) = (u32::from(reader.width()), u32::from(reader.height()));
    pixels(w, h)?;
    if w.max(h) <= side {
        return Ok(None);
    }
    let info = reader
        .next_frame_info()
        .map_err(invalid)?
        .ok_or_else(|| no_frame(0, 0))?;
    let (left, top, width, height, transparent) = (
        info.left as usize,
        info.top as usize,
        info.width as usize,
        info.height as usize,
        info.transparent,
    );
    let _held = Charge::new(scope, width * height)?;
    let mut indices = vec![0; width * height];
    reader.read_into_buffer(&mut indices).map_err(invalid)?;
    let colors = reader.palette().map_err(invalid)?;
    reduce(scope, (w, h), side, Orientation::NoTransforms, |y, out| {
        out.fill(0);
        let y = y as usize;
        if (top..top + height).contains(&y) {
            let start = (y - top) * width;
            for (dst, &index) in out
                .chunks_exact_mut(4)
                .skip(left)
                .zip(&indices[start..start + width])
            {
                if Some(index) != transparent {
                    let offset = usize::from(index) * 3;
                    let rgb = colors
                        .get(offset..offset + 3)
                        .ok_or_else(|| invalid("Invalid GIF palette index"))?;
                    dst[..3].copy_from_slice(rgb);
                    dst[3] = 255;
                }
            }
        }
        Ok(())
    })
    .map(Some)
}
