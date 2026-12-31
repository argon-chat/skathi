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
                    || self.gc_in_progress()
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
        let [p50, p95, p99] = self.gc.percentiles();
        let buffers = self.bridge.buffers.retained();
        let resources = self.bridge.resource_bytes();
        let mut stats = serde_json::json!({
            "peak":bridge::output::peak(),"live":self.heap.len()-self.free.len()-self.gc.quarantined(),
            "timers":redjs::web::timer_count(self.red_ctx()),"collections":self.bridge.gc_count,
            "callbacks":self.bridge.calls,"buffers":buffers.total(),
            "hostObjects":self.bridge.classes.len(),"gcMicros":self.gc.total.as_micros(),
            "maxPauseMicros":self.gc.longest.as_micros(),"reclaimed":self.gc.reclaimed,
            "threshold":self.gc.threshold,"slots":self.heap.len(),"peakSlots":self.gc.peak_slots,
            "minorCollections":self.gc.minors,"fullCollections":self.gc.majors,
            "audioMajors":self.gc.audio_majors,
            "safepointCollections":self.gc.safepoints,"maxGcDepth":self.gc.max_depth,
            "scannedRoots":self.gc.scanned,"possibleRoots":self.gc.possible,
            "promoted":self.gc.promoted,"oldScans":self.gc.old_scans,
            "minorMicros":self.gc.minor_time.as_micros(),"fullMicros":self.gc.full_time.as_micros(),
            "p50PauseMicros":p50,"p95PauseMicros":p95,"p99PauseMicros":p99,
            "markSlices":self.gc.mark_slices,"marking":self.gc.marking,
            "incrementalCollections":self.gc.incremental,"rescanWrites":self.gc.rescans,
            "promotedBytes":self.gc.promoted_bytes,
            "staticStrings":self.atoms.len(),"staticBytes":self.atoms.byte_len(),
            "typedBytes":self.bridge.buffers.typed_bytes()
        });
        stats["localBufferBytes"] = buffers.local.into();
        stats["externalBufferBytes"] = buffers.external.into();
        stats["leasedBytes"] = buffers.leased.into();
        stats["resourceBytes"] = resources.into();
        stats["extraMemory"] = buffers.total().saturating_add(resources).into();
        stats["allocatedSinceGc"] = self.gc.allocated.into();
        stats["cleanupSlices"] = self.gc.cleanup_slices.into();
        stats["shadedWrites"] = self.gc.shaded.into();
        stats["pauses"] = self.gc.pauses.into();
        stats["forcedCompletions"] = self.gc.forced.into();
        let debt = self.gc.allocated.saturating_sub(self.gc.threshold);
        stats["debtBytes"] = debt.into();
        stats["peakDebtBytes"] = self.gc.peak_debt.max(debt).into();
        #[cfg(feature = "gc-profile")]
        self.survival_stats(&mut stats);
        for (key, elapsed) in [
            ("rootMicros", self.gc.root_time),
            ("markMicros", self.gc.mark_time),
            ("remarkMicros", self.gc.remark_time),
            ("weakMicros", self.gc.weak_time),
            ("sweepMicros", self.gc.sweep_time),
            ("cleanupMicros", self.gc.cleanup_time),
        ] {
            stats[key] = (elapsed.as_micros() as u64).into();
        }
        stats
    }
}
