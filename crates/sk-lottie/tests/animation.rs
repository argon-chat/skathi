//! [`Animation`]: the sticker engine's transport-free Lottie. Whole frames,
//! straight alpha, any size, any thread.

use serde_json::json;
use sk_lottie::{Animation, Backend, LottieError, LottieState};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn bytes(name: &str) -> Vec<u8> {
    let path = format!("{FIXTURES}/{name}");
    std::fs::read(&path).unwrap_or_else(|error| panic!("read {path}: {error}"))
}

fn load(backend: Backend, name: &str) -> Animation {
    Animation::load_with(backend, &bytes(name))
        .unwrap_or_else(|error| panic!("load {name} on {backend}: {error}"))
}

fn backends() -> Vec<Backend> {
    [Backend::ThorVg, Backend::Rasterlottie]
        .into_iter()
        .filter(|b| b.is_available())
        .collect()
}

#[test]
fn file_assets_are_refused_before_rendering() {
    let template: serde_json::Value = serde_json::from_slice(&bytes("rectangle.json")).unwrap();
    for (field, value) in [
        (
            "assets",
            json!([{ "w": 8, "h": 8, "e": 0, "u": "images/", "p": "photo.png" }]),
        ),
        (
            "assets",
            json!([{ "id": "sound", "e": 0, "u": "audio/", "p": "sound.ogg" }]),
        ),
        (
            "assets",
            json!([{ "w": 8, "h": 8, "e": 1, "p": "../photo.png" }]),
        ),
        (
            "fonts",
            json!({ "list": [{ "fPath": "fonts/sample.ttf" }] }),
        ),
        (
            "slots",
            json!({ "photo": { "p": { "e": 0, "w": 8, "p": "photo.png" } } }),
        ),
    ] {
        let mut document = template.clone();
        document[field] = value;
        let json = serde_json::to_vec(&document).unwrap();
        for backend in backends() {
            assert!(
                matches!(Animation::load_with(backend, &json),
                Err(LottieError::Unsupported(issues)) if issues.iter().any(|issue| issue.contains("data:"))),
                "{field} on {backend}"
            );
        }
    }
}

#[test]
fn an_unsupported_embedded_image_leaves_the_other_layers_visible() {
    let template: serde_json::Value = serde_json::from_slice(&bytes("rectangle.json")).unwrap();
    for backend in backends() {
        let mut baseline = load(backend, "rectangle.json");
        let expected = baseline.render(0, 100, 50).unwrap().to_vec();
        assert!(expected.chunks_exact(4).any(|p| p[3] != 0));
        let mut cases = vec![
            (
                "image/png",
                "data:image/png;base64,dGhpcyBpcyBub3QgYSBwbmc=",
            ),
            ("image/svg+xml", "data:image/svg+xml,%3Csvg%2F%3E"),
        ];
        if backend == Backend::ThorVg {
            cases.extend([
                (
                    "image/gif",
                    "data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACwAAAAAAQABAAACAkQBADs=",
                ),
                ("IMAGE/PNG", "data:IMAGE/PNG;base64,iVBORw0KGgoAAAAN"),
                ("image/png", "data:image/png;base64, iVBORw0KGgoAAAAN"),
            ]);
        }
        for (mime, source) in cases {
            let mut document = template.clone();
            document["assets"] = json!([{ "id": "photo", "w": 8, "h": 8, "e": 1, "p": source }]);
            let mut layer = document["layers"][0].clone();
            layer["ty"] = json!(2);
            layer["ind"] = json!(2);
            layer["refId"] = json!("photo");
            layer.as_object_mut().unwrap().remove("shapes");
            document["layers"].as_array_mut().unwrap().insert(0, layer);
            let mut animation =
                Animation::load_with(backend, &serde_json::to_vec(&document).unwrap()).unwrap();
            assert!(
                animation.advisories().iter().any(|a| a.contains(mime)),
                "{backend}"
            );
            assert_eq!(
                animation.render(0, 100, 50).unwrap(),
                expected.as_slice(),
                "{backend}"
            );
        }
    }
}

#[test]
fn an_embedded_image_renders() {
    const PHOTO: &str = concat!("data:image/png;base64,",
        "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAYAAADED76LAAAAEklEQVR4nGP4z8DwHx9mGBkKAMLXf4EvceABAAAAAElFTkSuQmCC");
    let document = json!({
        "v": "5.7.4", "w": 8, "h": 8, "fr": 30, "ip": 0, "op": 2,
        "assets": [{ "id": "photo", "w": 8, "h": 8, "p": PHOTO }],
        "layers": [{
            "ty": 2, "ind": 1, "refId": "photo", "ip": 0, "op": 2, "st": 0, "sr": 1,
            "ks": {
                "o": { "a": 0, "k": 100 }, "r": { "a": 0, "k": 0 },
                "p": { "a": 0, "k": [0, 0] }, "a": { "a": 0, "k": [0, 0] },
                "s": { "a": 0, "k": [100, 100] }
            }
        }]
    });
    for backend in backends() {
        let mut animation =
            Animation::load_with(backend, &serde_json::to_vec(&document).unwrap()).unwrap();
        let frame = animation.render(0, 8, 8).unwrap();
        assert!(
            frame.chunks_exact(4).any(|pixel| pixel == [0, 0, 255, 255]),
            "{backend}"
        );
    }
}

const ALL: &[&str] = &[
    "star.json",
    "rectangle.json",
    "trim-group.json",
    "precomp.json",
    "mask.json",
    "solid-layer.json",
    "position-linear.json",
    "position-hold.json",
    "terminator-keyframe.json",
    "sticker.tgs",
    "spinning-star.tgs",
];

/// `<lottie>` draws on a worker with [`Animation::render_at`] at [`raster_size_for`]: the same size
/// and picture as `render_frame`'s raster, at a fractional playhead, in any box.
#[test]
fn render_at_draws_render_frames_picture_at_a_fractional_playhead() {
    use sk_lottie::raster_size_for;
    for backend in backends() {
        for name in ["star.json", "spinning-star.tgs", "position-linear.json"] {
            let Ok(mut state) = LottieState::load_with(backend, &bytes(name)) else {
                continue;
            };
            let mut animation = load(backend, name);
            for (size, scale, at) in [
                ((128.0, 128.0), 1.0, 7.5),
                ((90.0, 40.0), 1.5, 12.25),
                ((33.0, 77.0), 1.25, 0.0),
            ] {
                let frame = state.meta().in_point + at;
                state.seek_frame(frame);
                let image = state.render_frame(size, scale).expect("a frame");
                let (w, h) = raster_size_for(state.meta(), size, scale).expect("a raster");
                let got = image.size(0);
                assert_eq!(
                    (w, h),
                    (got.width.0 as u32, got.height.0 as u32),
                    "{name} on {backend} at {size:?}×{scale}"
                );
                let premultiplied = image.as_bytes(0).expect("bytes").to_vec();
                let straight = animation.render_at(frame, w, h).expect("a frame").to_vec();
                assert_eq!(straight.len(), premultiplied.len());
                for (s, p) in straight.chunks_exact(4).zip(premultiplied.chunks_exact(4)) {
                    assert!(
                        (s[3] as i32 - p[3] as i32).abs() <= 1,
                        "{name} on {backend}: alpha {s:?} vs {p:?}"
                    );
                    for c in 0..3 {
                        let again = (s[c] as u32 * s[3] as u32 + 127) / 255;
                        assert!(
                            (again as i32 - p[c] as i32).abs() <= 2,
                            "{name} on {backend}: {s:?} vs {p:?}"
                        );
                    }
                }
            }
        }
    }
    assert_eq!(
        raster_size_for(
            load(Backend::preferred(), "star.json").meta(),
            (0.0, 50.0),
            1.0
        ),
        None
    );
}

/// The same frame through `<lottie>`'s premultiplied path and `Animation`'s straight one: only the alpha convention differs.
#[test]
fn straight_bytes_premultiply_to_the_lottie_elements_frame() {
    for backend in backends() {
        let mut translucent = 0usize;
        for name in ALL {
            let Ok(mut state) = LottieState::load_with(backend, &bytes(name)) else {
                continue; // rasterlottie refuses some features; covered in playback.rs
            };
            let mut animation = load(backend, name);
            for n in [0u32, 7, 30] {
                let n = n % animation.frame_count();
                state.seek_frame(state.meta().in_point + n as f32);
                let image = state.render_frame((128.0, 128.0), 1.0).expect("a frame");
                let size = image.size(0);
                let (w, h) = (size.width.0 as u32, size.height.0 as u32);
                let premultiplied = image.as_bytes(0).expect("bytes").to_vec();
                let straight = animation.render(n, w, h).expect("a frame").to_vec();
                assert_eq!(
                    straight.len(),
                    (w * h * 4) as usize,
                    "{name} on {backend}: rows packed"
                );
                for (i, (s, p)) in straight
                    .chunks_exact(4)
                    .zip(premultiplied.chunks_exact(4))
                    .enumerate()
                {
                    let a = s[3] as u32;
                    assert!(
                        (s[3] as i32 - p[3] as i32).abs() <= 1,
                        "{name} on {backend}, frame {n}, pixel {i}: alpha {} vs {}",
                        s[3],
                        p[3]
                    );
                    if a > 0 && a < 255 {
                        translucent += 1;
                    }
                    for c in 0..3 {
                        let again = (s[c] as u32 * a + 127) / 255;
                        assert!(
                            (again as i32 - p[c] as i32).abs() <= 2,
                            "{name} on {backend}, frame {n}, pixel {i}, channel {c}: straight {s:?} premultiplied {p:?}"
                        );
                    }
                }
            }
        }
        assert!(
            translucent > 1000,
            "{backend}: too few antialiased edge pixels compared ({translucent})"
        );
    }
}

#[test]
fn frames_are_whole_and_wrap_at_the_loop() {
    for backend in backends() {
        let mut a = load(backend, "spinning-star.tgs");
        assert_eq!(a.frame_count(), 120);
        let first = a.render(5, 48, 48).unwrap().to_vec();
        let wrapped = a.render(5 + 120, 48, 48).unwrap().to_vec();
        assert_eq!(first, wrapped, "{backend}: frame 125 is frame 5");
        let other = a.render(40, 48, 48).unwrap().to_vec();
        assert_ne!(first, other, "{backend}: the star spins");
    }
}

#[test]
fn a_size_change_and_back_draws_the_same_frame() {
    for backend in backends() {
        let mut a = load(backend, "spinning-star.tgs");
        let small = a.render(10, 48, 48).unwrap().to_vec();
        let big = a.render(10, 100, 100).unwrap().to_vec();
        assert_eq!(big.len(), 100 * 100 * 4);
        assert_eq!(a.render(10, 48, 48).unwrap(), &small[..], "{backend}");
        assert!(a.render(10, 0, 48).is_none(), "{backend}: zero-sized");
    }
}

#[test]
fn an_animation_is_drawn_the_same_on_another_thread() {
    fn send<T: Send>() {}
    send::<Animation>();
    for backend in backends() {
        let mut here = load(backend, "spinning-star.tgs");
        let expected = here.render(33, 64, 64).unwrap().to_vec();
        let there = load(backend, "spinning-star.tgs");
        let drawn = std::thread::spawn(move || {
            let mut there = there;
            there.render(33, 64, 64).unwrap().to_vec()
        })
        .join()
        .unwrap();
        assert_eq!(drawn, expected, "{backend}");
    }
}

#[test]
fn the_estimate_counts_the_document_and_the_raster() {
    let mut a = load(Backend::preferred(), "sticker.tgs");
    let before = a.estimated_bytes();
    assert!(before > 0);
    a.render(0, 100, 100).unwrap();
    assert!(a.estimated_bytes() >= before + 100 * 100 * 4);
}

#[cfg(feature = "thorvg")]
#[test]
fn expression_budget_stops_one_animation_and_releases_the_engine() {
    use std::time::Duration;
    let (done, wait) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let mut good = load(Backend::ThorVg, "rectangle.json");
        assert!(good.render(0, 32, 16).is_some());
        let mut doc: serde_json::Value = serde_json::from_slice(&bytes("rectangle.json")).unwrap();
        doc["layers"][0]["ks"]["o"]["x"] = json!("while (true) {}");
        let started = std::time::Instant::now();
        let bad = Animation::load_with(Backend::ThorVg, &serde_json::to_vec(&doc).unwrap());
        assert!(matches!(bad, Err(LottieError::ExpressionTimeout)));
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(good.render(10, 32, 16).is_some());
        doc["layers"][0]["ks"]["o"]["x"] = json!("if(time > 0) { while(true){} } $bm_rt = 100;");
        let mut later =
            Animation::load_with(Backend::ThorVg, &serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(later.render(30, 32, 16).is_none());
        assert!(matches!(
            later.error(),
            Some(LottieError::ExpressionTimeout)
        ));
        assert!(good.render(60, 32, 16).is_some());
        done.send(()).unwrap();
    });
    wait.recv_timeout(Duration::from_secs(2)).unwrap();
    worker.join().unwrap();
}
