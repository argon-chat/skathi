use super::{Data, OutputCallbackInfo, StreamInner};
use std::io::{BufWriter, Write};
use std::time::{Instant, SystemTime};

pub(super) struct Probe {
    origin: Instant,
    epoch: u128,
    rows: Vec<(u64, u64, u32, bool)>,
}

impl Probe {
    pub(super) fn new() -> Self {
        Self {
            origin: Instant::now(),
            epoch: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            rows: Vec::with_capacity(65_536),
        }
    }

    pub(super) fn render(
        &mut self,
        callback: &mut dyn FnMut(&mut Data, &OutputCallbackInfo),
        data: &mut Data,
        info: &OutputCallbackInfo,
        frames: u32,
    ) {
        let start = Instant::now();
        callback(data, info);
        let elapsed = start.elapsed().as_nanos() as u64;
        let active = data
            .as_slice::<f32>()
            .unwrap()
            .iter()
            .any(|x| x.abs() > 0.0001);
        // Keep the real device clock and queue, but never play the benchmark through the speakers.
        data.bytes_mut().fill(0);
        if self.rows.len() < self.rows.capacity() {
            self.rows.push((
                (start - self.origin).as_nanos() as u64,
                elapsed,
                frames,
                active,
            ));
        }
    }

    pub(super) fn finish(self, stream: &StreamInner) {
        assert!(
            self.rows.len() < self.rows.capacity(),
            "Audio trace overflow"
        );
        let file = std::fs::File::create_new(std::env::var_os("SK_BENCH_AUDIO").unwrap()).unwrap();
        let mut out = BufWriter::new(file);
        writeln!(
            out,
            "{} {} {} {}",
            stream.config.sample_rate,
            stream.period_frames,
            stream.max_frames_in_buffer,
            stream.config.channels
        )
        .unwrap();
        for (start, elapsed, frames, active) in self.rows {
            writeln!(
                out,
                "{} {elapsed} {frames} {}",
                self.epoch + u128::from(start),
                u8::from(active)
            )
            .unwrap();
        }
        out.flush().unwrap();
    }
}
