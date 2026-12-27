//! [`Animation`]: a Lottie with no transport and no gpui object, for the sticker engine
//! (`crates/sk-sticker`): load once, draw whole frame `n` at any size.
//!
//! * Whole frames: frame `n` is source frame `in_point + n` for `n` in `0..frame_count()`.
//! * Straight-alpha BGRA, as gpui's polychrome pipeline blends (`LiveTile::write_bgra`).
//! * Filled: the whole animation is stretched to a target of its aspect ratio.
//! * `Send`: loaded on one worker, drawn on another; ThorVG's calls are serialised by its engine lock.

use crate::state::{prepare, LottieError, LottieMeta, Prepared};
use crate::thorvg::ThorVg;

pub struct Animation {
    renderer: ThorVg,
    meta: LottieMeta,
    advisories: Vec<String>,
    frame_count: u32,
    json_bytes: usize,
}

impl Animation {
    pub fn load(bytes: &[u8]) -> Result<Self, LottieError> {
        let Prepared {
            renderer,
            meta,
            advisories,
            json_bytes,
        } = prepare(bytes)?;
        let frame_count = whole_frames(meta.total_frames);
        Ok(Self {
            renderer,
            meta,
            advisories,
            frame_count,
            json_bytes,
        })
    }

    pub fn meta(&self) -> &LottieMeta {
        &self.meta
    }

    pub fn advisories(&self) -> &[String] {
        &self.advisories
    }

    /// A terminal rendering failure. Subsequent frames return `None`.
    pub fn error(&self) -> Option<&LottieError> {
        self.renderer.error.as_ref()
    }

    /// Whole frames in one loop, at least 1: the source frames from `in_point` up to `out_point`.
    pub fn frame_count(&self) -> u32 {
        self.frame_count
    }

    /// Draws whole frame `n` (wrapped by [`Self::frame_count`]) filling `width × height`: straight-alpha
    /// BGRA, rows packed, borrowed until the next call. `None` on zero size or failure. See [`Self::error`].
    pub fn render(&mut self, n: u32, width: u32, height: u32) -> Option<&[u8]> {
        let frame = self.meta.in_point + (n % self.frame_count) as f32;
        self.renderer.render_straight(frame, width, height)
    }

    /// Draws absolute, fractional source `frame` filling `width × height`, as [`Self::render`].
    pub fn render_at(&mut self, frame: f32, width: u32, height: u32) -> Option<&[u8]> {
        self.renderer.render_straight(frame, width, height)
    }

    /// An estimate of the bytes held, for the engine's budget: three times the document's JSON plus the raster buffer.
    pub fn estimated_bytes(&self) -> usize {
        self.json_bytes * 3 + self.renderer.target_bytes()
    }
}

/// Whole frames in `total` (`out_point - in_point`), at least 1. A total a
/// hair under an integer (float noise in `op`) counts as that integer.
fn whole_frames(total: f32) -> u32 {
    if !total.is_finite() || total <= 0.0 {
        return 1;
    }
    ((total - 1e-3).ceil() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_frames_count_from_in_to_out_exclusive() {
        assert_eq!(whole_frames(180.0), 180);
        assert_eq!(whole_frames(179.9999), 180, "float noise in op");
        assert_eq!(whole_frames(60.5), 61, "frame 60 starts before op");
        assert_eq!(whole_frames(0.0), 1);
        assert_eq!(whole_frames(f32::NAN), 1);
    }
}
