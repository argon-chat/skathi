use redjs::webapi::audio::{
    set_output_backend, OutputBackend, OutputOpen, OutputRequest, OutputStream, Renderer,
};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, Once, Weak};
use std::time::Instant;

const FRAMES: usize = 128;
const CHANNELS: usize = 2;

struct Sink {
    renderer: Renderer,
    rate: u32,
    remainder: f64,
    last: Instant,
}

impl Sink {
    fn render(&mut self, ms: f64) -> f32 {
        let frames = ms * self.rate as f64 / 1000. + self.remainder;
        self.remainder = frames.fract();
        let mut left = frames as usize;
        let mut samples = [0.0f32; FRAMES * CHANNELS];
        let mut peak = 0.0f32;
        while left > 0 {
            let count = left.min(FRAMES);
            let block = &mut samples[..count * CHANNELS];
            self.renderer.render(block, CHANNELS, count);
            for sample in block {
                assert!(sample.is_finite(), "Web Audio produced a non-finite sample");
                peak = peak.max(sample.abs());
            }
            left -= count;
        }
        peak
    }
}

struct Stream(Arc<Mutex<Option<Sink>>>);
impl OutputStream for Stream {
    fn poll(&mut self) -> Result<(), String> {
        Ok(())
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.0.lock().unwrap().take();
    }
}

thread_local! {
    static OUTPUTS: RefCell<Vec<Weak<Mutex<Option<Sink>>>>> = const { RefCell::new(Vec::new()) };
    static PEAK: Cell<f32> = const { Cell::new(0.) };
}

struct Silent;
impl OutputBackend for Silent {
    fn object_model(&self) -> &'static str {
        "silent"
    }

    fn open(&self, request: &OutputRequest, renderer: Renderer) -> Result<OutputOpen, String> {
        let rate = request.sample_rate.unwrap_or(48_000);
        let sink = Arc::new(Mutex::new(Some(Sink {
            renderer,
            rate,
            remainder: 0.,
            last: Instant::now(),
        })));
        OUTPUTS.with_borrow_mut(|out| {
            out.retain(|p| p.strong_count() != 0);
            out.push(Arc::downgrade(&sink));
        });
        Ok(OutputOpen {
            stream: Box::new(Stream(sink)),
            sample_rate: rate,
            channels: CHANNELS as u32,
            channel_mask: 0,
            max_block_frames: FRAMES as u32,
            max_objects: 0,
            label: "In-memory stereo".into(),
        })
    }
}

pub(crate) fn install() {
    static INIT: Once = Once::new();
    if std::env::var_os("SK_AUDIO_SILENT").is_some()
        || std::env::args().any(|a| a == "--check" || a == "--inspect")
    {
        INIT.call_once(|| {
            assert!(
                set_output_backend(Arc::new(Silent)),
                "Another audio output backend is installed"
            )
        });
        PEAK.set(0.);
    }
}

pub(crate) fn advance(ms: f64) {
    if !ms.is_finite() || ms <= 0. {
        return;
    }
    render_outputs(|_| ms);
}

pub(crate) fn advance_realtime() {
    render_outputs(|sink| {
        let now = Instant::now();
        let elapsed = now.duration_since(sink.last);
        sink.last = now;
        elapsed.as_secs_f64() * 1000.
    });
}

fn render_outputs(elapsed: impl Fn(&mut Sink) -> f64) {
    OUTPUTS.with_borrow_mut(|out| {
        out.retain(|p| {
            let Some(stream) = p.upgrade() else {
                return false;
            };
            let mut sink = stream.lock().unwrap();
            let Some(sink) = sink.as_mut() else {
                return false;
            };
            let ms = elapsed(sink);
            PEAK.set(PEAK.get().max(sink.render(ms)));
            true
        });
    });
}

pub(crate) fn peak() -> f64 {
    PEAK.replace(0.) as f64
}
