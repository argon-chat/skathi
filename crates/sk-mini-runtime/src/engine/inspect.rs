use super::*;

impl Vm {
    #[cfg(test)]
    pub(crate) fn replace_budget(&mut self, remaining: usize) -> usize {
        std::mem::replace(&mut self.budget, remaining)
    }

    pub fn settle_web(&mut self) {
        let start = std::time::Instant::now();
        let mut checked = None;
        loop {
            self.red_pump();
            self.complete();
            if !self.red_pending()
                && (self.gc.allocated != 0
                    || self.gc.promoted != 0
                    || self.gc.marking
                    || checked != Some(self.gc.resumes))
            {
                self.collect(true);
                checked = Some(self.gc.resumes);
            }
            if !self.red_pending()
                && !self
                    .heap
                    .iter()
                    .any(|c| matches!(c, Some(Cell::Continue(..))))
            {
                break;
            }
            if self.simulated {
                self.now += 2.;
                redjs::web::test_time(Some(self.now));
            }
            if start.elapsed().as_secs() > 15 {
                panic!("Web API timeout")
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    pub fn stats(&mut self) -> Json {
        serde_json::json!({
            "peak":bridge::output::peak(),"live":self.heap.len()-self.free.len(),
            "timers":redjs::web::timer_count(self.red_ctx()),"collections":self.bridge.gc_count,
            "callbacks":self.bridge.calls,"buffers":self.bridge.buffers.byte_usage(),
            "hostObjects":self.bridge.classes.len(),"gcMicros":self.gc.total.as_micros(),
            "maxPauseMicros":self.gc.longest.as_micros(),"reclaimed":self.gc.reclaimed,
            "threshold":self.gc.threshold,"slots":self.heap.len(),"peakSlots":self.gc.peak_slots,
            "minorCollections":self.gc.minors,"fullCollections":self.gc.majors,
            "audioMajors":self.gc.audio_majors,
            "safepointCollections":self.gc.safepoints,"maxGcDepth":self.gc.max_depth,
            "scannedRoots":self.gc.scanned,"possibleRoots":self.gc.possible,
            "promoted":self.gc.promoted,"oldScans":self.gc.old_scans,
            "minorMicros":self.gc.minor_time.as_micros(),"fullMicros":self.gc.full_time.as_micros(),
            "p99PauseMicros":self.gc.percentile99(),
            "markSlices":self.gc.mark_slices,"marking":self.gc.marking,
            "incrementalCollections":self.gc.incremental,"rescanWrites":self.gc.rescans,
            "promotedBytes":self.gc.promoted_bytes,
            "staticStrings":self.atoms.len(),"staticBytes":self.atoms.byte_len(),
            "typedBytes":self.bridge.buffers.typed_bytes()
        })
    }
}
