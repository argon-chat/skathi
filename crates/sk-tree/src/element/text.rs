//! How the text of a picture follows its zoom.

use std::time::Duration;

use gpui::VnTextZoom;

use super::ElementContext;

/// How the text of a picture follows a scale that changes ([`ElementContext::set_text_zoom`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct TextZoom {
    /// While the scale changes, letters are made at sizes this ratio apart, and scaled to the sizes
    /// between them. Up to 1.05 they are not scaled but shown as made, on whole pixels, which keeps
    /// them sharp. 1 makes them anew at every scale. Less than 1 is taken as 1, more than 4 as 4.
    pub step: f32,
    /// How long a view holds still before its picture is put on whole pixels and its letters are
    /// made at its very scale. [`Duration::MAX`] for never.
    pub rest: Duration,
}

impl TextZoom {
    pub const fn new(step: f32, rest: Duration) -> Self {
        Self { step, rest }
    }

    /// As sharp in motion as at rest. Until the view rests, a letter is up to a hundredth larger or
    /// smaller than its place, and up to a fortieth where a frame has no time to make it anew.
    pub const SHARP: Self = Self {
        step: 1.02,
        rest: Duration::from_millis(200),
    };

    /// Every frame is drawn as a view at rest. Lines and edges go from pixel to pixel in a slow
    /// zoom, and letters are made for each frame, as many as it has time for.
    pub const EXACT: Self = Self {
        step: 1.,
        rest: Duration::ZERO,
    };
}

impl Default for TextZoom {
    fn default() -> Self {
        let VnTextZoom { step, rest } = VnTextZoom::default();
        Self { step, rest }
    }
}

/// The video memory of the letters of all pictures in a window, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextMemory {
    /// What the letters shown take.
    pub used: u64,
    /// The size of the texture they are in, with letters kept for later.
    pub size: u64,
    /// What the texture may grow to.
    pub budget: u64,
}

impl ElementContext<'_> {
    /// How text follows a changing scale from now on, in every world.
    pub fn set_text_zoom(&mut self, zoom: TextZoom) {
        let TextZoom { step, rest } = zoom;
        self.kept
            .drawing
            .lock()
            .set_text_zoom(VnTextZoom { step, rest });
    }

    /// Zero before the element was first shown.
    pub fn text_memory(&self) -> TextMemory {
        let [used, size, budget] = self.kept.drawing.lock().text_usage();
        TextMemory { used, size, budget }
    }
}
