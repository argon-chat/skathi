#![cfg(feature = "thorvg")]

use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;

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

#[cfg(unix)]
fn thread_cpu() -> Duration {
    use rustix::time::{clock_gettime, ClockId};
    clock_gettime(ClockId::ThreadCPUTime).try_into().unwrap()
}

#[cfg(windows)]
fn thread_cpu() -> Duration {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the thread pseudo-handle is valid and all four outputs are writable.
    assert_ne!(
        unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut start,
                &mut end,
                &mut kernel,
                &mut user,
            )
        },
        0
    );
    let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
    Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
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
        let nested = format!("{}{}", "(function(){".repeat(5000), "})".repeat(5000));
        // This rejects during parsing, before the VM runs. Loading also decodes the 70 KB document.
        assert!(matches!(
            Animation::load_with(Backend::ThorVg, &document(&nested)),
            Err(LottieError::ExpressionTimeout)
        ));
        assert_eq!(alpha(&mut other, 0), dim);
        for code in [
            "var a=new Array(24000).fill(0); for (var k in a) break;",
            "try { while (true) {} } catch (e) { var $bm_rt = 100; }",
            "var $bm_rt = { get 0() { for (;;) {} } };",
            "var c=[1,2,3,4,5,6,7,8];for(var d=0;d<12;d++){var n=[c,c,c,c,c,c,c,c];n.toString=[].sort;n.valueOf=[].indexOf;c=n;} var $bm_rt=String(c).length;",
            "var a=new Array(1000).fill(1.25);for(;;)a.toLocaleString();",
            "var a=new Uint8Array(1000);for(;;)a.join();",
            "var a={length:1000};for(;;)Array.from(a).concat([1]);",
            "var s='a,'.repeat(500);for(;;)s.split(',').join(',');",
            "var b=[];for(var i=0;i<1000;i++)b.push(i+0.5);var a=[];for(i=0;i<1000;i++)a.push(b);a.sort();var $bm_rt=50;",
            "var s='a'.repeat(120000),t='a'.repeat(60000)+'b';var $bm_rt=s.split(t).length;",
            "var a=[];a[0]=a;var $bm_rt=String(a).length;",
            "var a=[];a[0]=a;var $bm_rt=a.flat(Infinity).length;",
            "function f(o){return f(o,o,o,o,o,o,o,o,o,o,o,o,o,o,o,o,o,o,o,o)} var $bm_rt=f({});",
            "var $bm_rt = temporalWiggle(1e9, 1, 1, 0.5, 1);",
            "Math.sin = null; while (true) {}",
            "var $bm_rt = Array.prototype.indexOf.call({length: 10000000}, 1);",
            "function f(n){return n?f(n-1)+f(n-1):0} var $bm_rt=f(45);",
            "function f(n){return f(n+1)+1} var $bm_rt=f(0);",
            "var s='a'.repeat(120000), t='a'.repeat(60000)+'b'; var $bm_rt=s.indexOf(t)<0?50:0;",
            "var s='a'.repeat(120000), t='a'.repeat(60000)+'b'; var $bm_rt=s.lastIndexOf(t)<0?50:0;",
            "var s='a'.repeat(120000), t='a'.repeat(60000)+'b'; for(var i=0;i<64;i++)s.indexOf(t);",
            "var a=new Uint8Array(250000);for(var i=0;i<128;i++)a.reverse();var $bm_rt=50;",
            "var $bm_rt='x'.repeat(1e6).length;",
            "var $bm_rt=new Uint8Array(1000000).length;",
            "var a=new Uint8Array(100000);a.sort();var $bm_rt=50;",
            "var $bm_rt=new Array(1000).fill('x'.repeat(1000)).join('').length;",
            "var a=[];a[70000]=50;var $bm_rt=a.indexOf(50);",
            "var $bm_rt=new ArrayBuffer(1000000).byteLength;",
            "var a=[];for(;;)a.push({});",
            "var a=[];for(;;)a.push('a'.repeat(2048));",
            "var a=[];for(;;)a.push(new Array(500).fill(1));",
        ] {
            let runaway = document(code);
            #[cfg(any(unix, windows))]
            let start = thread_cpu();
            assert!(
                matches!(
                    Animation::load_with(Backend::ThorVg, &runaway),
                    Err(LottieError::ExpressionTimeout)
                ),
                "{code}"
            );
            #[cfg(any(unix, windows))]
            {
                let elapsed = thread_cpu() - start;
                // GetThreadTimes charges whole scheduler ticks on Windows.
                let bound = Duration::from_millis(if cfg!(windows) { 64 } else { 16 });
                assert!(
                    elapsed <= bound,
                    "{code} used {elapsed:?} of CPU"
                );
            }
            assert!(alpha(&mut other, 60) > dim);
            assert_eq!(alpha(&mut other, 0), dim);
        }

        let mut gradient: serde_json::Value =
            serde_json::from_slice(include_bytes!("fixtures/rectangle.json")).unwrap();
        gradient["layers"][0]["shapes"][0]["it"][1] = serde_json::json!({
            "ty":"gf", "t":1, "o":{"a":0,"k":100},
            "s":{"a":0,"k":[0,0]}, "e":{"a":0,"k":[100,0]},
            "g":{"p":2, "k":{"a":0,"k":[0,1,0,0,1,0,0,1]}, "x":"var $bm_rt = thisProperty;"}
        });
        let mut fill =
            Animation::load_with(Backend::ThorVg, &serde_json::to_vec(&gradient).unwrap()).unwrap();
        assert!(alpha(&mut fill, 0) > 0);
        assert!(alpha(&mut fill, 1) > 0);

        let cheap = document("for (var i=0;i<1000;i++) {} var $bm_rt=50;");
        let mut single = Animation::load_with(Backend::ThorVg, &cheap).unwrap();
        assert_eq!(alpha(&mut single, 1), 127);
        let mut many: serde_json::Value = serde_json::from_slice(&cheap).unwrap();
        let layer = many["layers"][0].clone();
        many["layers"] = (1..=1000)
            .map(|id| {
                let mut layer = layer.clone();
                layer["ind"] = id.into();
                layer
            })
            .collect::<Vec<_>>()
            .into();
        assert!(matches!(
            Animation::load_with(Backend::ThorVg, &serde_json::to_vec(&many).unwrap()),
            Err(LottieError::ExpressionTimeout)
        ));
        assert_eq!(alpha(&mut single, 2), 127);

        let dense = document(
            "var a=new Array(65535).fill(50);a.push(50,50);var $bm_rt=a.indexOf(50)==0?50:0;a=null;",
        );
        let mut array = Animation::load_with(Backend::ThorVg, &dense).unwrap();
        assert_eq!(alpha(&mut array, 0), 127);
        assert_eq!(alpha(&mut array, 1), 127);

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
    if let Err(error) = wait.recv_timeout(Duration::from_secs(30)) {
        if error == mpsc::RecvTimeoutError::Timeout {
            eprintln!("the expression watchdog did not return");
            std::process::exit(1);
        }
        panic!("expression worker failed");
    }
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

#[cfg(windows)]
#[test]
fn a_preempted_expression_keeps_rendering() {
    use std::thread;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentThread, GetProcessAffinityMask, SetThreadAffinityMask,
        SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut allowed, mut system) = (0, 0);
    // SAFETY: the process pseudo-handle is valid and both outputs are writable.
    assert_ne!(
        unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) },
        0
    );
    let cpu = allowed & allowed.wrapping_neg();
    let pin = || {
        // SAFETY: the mask contains one CPU available to the calling thread.
        assert_ne!(unsafe { SetThreadAffinityMask(GetCurrentThread(), cpu) }, 0);
    };
    let mut anim = Animation::load_with(
        Backend::ThorVg,
        &document("var n=0; for(var i=0;i<4000;i++) n+=i; var $bm_rt=n>0?50:0;"),
    )
    .unwrap();
    let first = alpha(&mut anim, 0);
    assert!(first > 0);
    let start = std::sync::Barrier::new(2);
    thread::scope(|scope| {
        let start = &start;
        let (wake, ready) = mpsc::sync_channel::<()>(0);
        let (done, wait) = mpsc::sync_channel::<()>(0);
        scope.spawn(move || {
            pin();
            // SAFETY: the priority change applies only to this short-lived thread.
            assert_ne!(
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) },
                0
            );
            while ready.recv().is_ok() {
                let stop = Instant::now() + Duration::from_micros(200);
                while Instant::now() < stop {
                    std::hint::spin_loop();
                }
                done.send(()).unwrap();
            }
        });
        scope.spawn(move || {
            start.wait();
            let end = Instant::now() + Duration::from_millis(1200);
            while Instant::now() < end {
                wake.send(()).unwrap();
                wait.recv().unwrap();
                let next = Instant::now() + Duration::from_micros(10);
                while Instant::now() < next {
                    std::hint::spin_loop();
                }
            }
        });
        start.wait();
        // Each transfer must survive the first frame even if the new worker starts under load.
        for _ in 0..3 {
            anim = scope
                .spawn(move || {
                    pin();
                    assert_eq!(alpha(&mut anim, 1), first);
                    for frame in 2..=30 {
                        assert_eq!(alpha(&mut anim, frame), first);
                    }
                    anim
                })
                .join()
                .unwrap();
        }
    });
}
