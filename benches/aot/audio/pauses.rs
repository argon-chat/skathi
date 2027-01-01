use super::Collector;
use std::io::{BufWriter, Write};
use std::time::{Duration, Instant, SystemTime};

pub(super) struct Pauses {
    origin: Instant,
    epoch: u128,
    rows: Vec<(u64, u64, [u64; 6])>,
}

impl Default for Pauses {
    fn default() -> Self {
        Self {
            origin: Instant::now(),
            epoch: SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            rows: Vec::with_capacity(16_384),
        }
    }
}

impl Collector {
    pub(super) fn record_pause(&mut self, elapsed: Duration) {
        let end = self.trace.origin.elapsed().as_nanos() as u64;
        let phases = [
            self.root_time,
            self.mark_time,
            self.remark_time,
            self.weak_time,
            self.sweep_time,
            self.cleanup_time,
        ];
        self.trace.rows.push((
            end,
            elapsed.as_nanos() as u64,
            phases.map(|d| d.as_nanos() as u64),
        ));
    }
    pub(in crate::engine) fn flush_pauses(&self) {
        let Some(path) = std::env::var_os("SK_BENCH_GC") else {
            return;
        };
        let mut out = BufWriter::new(std::fs::File::create(path).unwrap());
        let mut previous = [0; 6];
        for &(end, elapsed, phases) in &self.trace.rows {
            write!(out, "{} {elapsed}", self.trace.epoch + u128::from(end)).unwrap();
            for (now, before) in phases.into_iter().zip(previous) {
                write!(out, " {}", now - before).unwrap();
            }
            writeln!(out).unwrap();
            previous = phases;
        }
        out.flush().unwrap();
    }
}
