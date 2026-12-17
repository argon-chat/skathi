#![cfg(feature = "thorvg")]

use std::sync::mpsc;
use std::time::{Duration, Instant};

use sk_lottie::{Animation, Backend, LottieError, LottieState};

fn document(code: &str) -> Vec<u8> {
    let mut doc: serde_json::Value =
        serde_json::from_slice(include_bytes!("fixtures/rectangle.json")).unwrap();
    doc["layers"][0]["ks"]["o"]["x"] = code.into();
    serde_json::to_vec(&doc).unwrap()
}

fn alpha(animation: &mut Animation, frame: u32) -> u8 {
    let Some(pixels) = animation.render(frame, 100, 50) else {
        panic!("frame {frame}: {:?}", animation.error());
    };
    pixels[(25 * 100 + 50) * 4 + 3]
}

static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

// Keep this in its own test binary so a broken halt hook cannot strand other tests on ENGINE.
#[test]
fn a_runaway_expression_only_stops_its_own_animation() {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let good = document("var $bm_rt = 20 + 60 * Math.sin(time);");
        let mut other = Animation::load_with(Backend::ThorVg, &good).unwrap();
        let dim = alpha(&mut other, 0);
        for code in [
            "try { while (true) {} } catch (e) { var $bm_rt = 100; }",
            "var $bm_rt = { get 0() { for (;;) {} } };",
            "var $bm_rt = temporalWiggle(1e9, 1, 1, 0.5, 1);",
            "Math.sin = null; while (true) {}",
        ] {
            let runaway = document(code);
            let start = Instant::now();
            assert!(
                matches!(
                    Animation::load_with(Backend::ThorVg, &runaway),
                    Err(LottieError::ExpressionTimeout)
                ),
                "{code}"
            );
            // Allow for scheduler jitter and debug-build parsing around the VM budget.
            let elapsed = start.elapsed();
            assert!(
                elapsed < Duration::from_millis(100),
                "{code} took {elapsed:?}"
            );
            assert!(alpha(&mut other, 60) > dim);
            assert_eq!(alpha(&mut other, 0), dim);
        }

        let later = document("if (time >= 0.5) { for (;;) {} } var $bm_rt = 50;");
        let mut bad = Animation::load_with(Backend::ThorVg, &later).unwrap();
        assert!(alpha(&mut bad, 0) > dim);
        assert!(bad.render_at(60.0, 100, 50).is_none());
        assert!(matches!(bad.error(), Some(LottieError::ExpressionTimeout)));
        assert!(bad.render(0, 100, 50).is_none());
        assert!(alpha(&mut other, 60) > dim);

        let mut state = LottieState::load_with(Backend::ThorVg, &later).unwrap();
        state.seek_frame(60.0);
        assert!(state.render_frame((100.0, 50.0), 1.0).is_none());
        assert!(matches!(
            state.error(),
            Some(LottieError::ExpressionTimeout)
        ));
        state.play();
        assert!(!state.needs_frame());

        std::thread::spawn(move || {
            assert!(matches!(bad.error(), Some(LottieError::ExpressionTimeout)));
            assert!(other.error().is_none());
            for _ in 0..120 {
                assert_eq!(alpha(&mut other, 0), dim);
                assert!(alpha(&mut other, 60) > dim);
            }
            assert!(other.error().is_none());
        })
        .join()
        .unwrap();
        done.send(()).unwrap();
    });
    wait.recv_timeout(Duration::from_secs(3)).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_preempted_expression_keeps_rendering() {
    use rustix::thread::{sched_getcpu, sched_setaffinity, CpuSet};
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut cpus = CpuSet::new();
    cpus.set(sched_getcpu());
    sched_setaffinity(None, &cpus).unwrap();

    let data =
        document("var n = 0; for (var i = 0; i < 500; ++i) n += i; var $bm_rt = n > 0 ? 50 : 0;");
    let mut animation = Animation::load_with(Backend::ThorVg, &data).unwrap();
    let first = alpha(&mut animation, 0);
    assert!(first > 0);
    let start = std::sync::Barrier::new(5);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                start.wait();
                let until = Instant::now() + Duration::from_millis(300);
                while Instant::now() < until {
                    std::hint::spin_loop();
                }
            });
        }
        start.wait();
        for frame in 1..=120 {
            assert_eq!(alpha(&mut animation, frame % 60), first);
        }
    });
}
