//! Lottie (Bodymovin) animation playback for gpui, the crate behind `<lottie src="anim.json" autoplay loop />`.
//!
//! Split as in `sk-elements`: [`LottieState`] survives a frame (prepared animation, transport,
//! rendered-frame cache; the host keeps one per node), [`LottieOptions`] is recomputed per frame
//! (content box, display scale, `object-fit`, `grayscale`), and [`lottie`] builds the element.
//!
//! [`Animation`] is the same load without the transport or any gpui type: whole frames,
//! straight-alpha bytes, `Send`. The sticker engine (`crates/sk-sticker`) draws with it on a worker thread.
//!
//! ```ignore
//! let mut state = LottieState::load(&bytes)?;
//! let advance = state.advance(dt);
//! for event in advance.events() { /* dispatch to JS */ }
//! let element = lottie(&mut state, &options, window, cx);
//! ```
//!
//! ThorVG (C++, `sk-thorvg-sys`) rasterises. Prop names, transport semantics and event names mirror
//! lottie-web.

pub mod animation;
pub mod element;
pub mod state;
mod thorvg;
pub mod transport;

pub use animation::Animation;
pub use element::{lottie, LottieFit, LottieOptions};
pub use state::{
    raster_size_for, Advance, Direction, LoopMode, LottieError, LottieEvent, LottieMeta,
    LottieState, PlayMode,
};
pub use transport::Transport;

/// True if any state in `states` still needs the frame pump running.
pub fn any_playing<'a>(states: impl IntoIterator<Item = &'a LottieState>) -> bool {
    states.into_iter().any(LottieState::needs_frame)
}
