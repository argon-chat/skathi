#[cfg(not(target_os = "macos"))]
fn main() {}

// AppKit runs on the process's first thread only, which the test harness does not give a test.
#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        cell::Cell,
        ptr,
        rc::Rc,
        time::{Duration, Instant},
    };

    use gpui::{
        AnyWindowHandle, AppContext, Application, AsyncApp, Bounds, EmptyView, WindowBounds,
        WindowOptions, point, px, size,
    };
    use gpui_platform_macos::MacPlatform;
    use objc2::{msg_send, rc::Retained, runtime::AnyObject};
    use objc2_app_kit::{NSView, NSWindowAnimationBehavior};
    use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSPoint, NSString};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut AnyObject;
    }
    const ON_SCREEN_ONLY: u32 = 1;

    pub(super) fn run() {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            eprintln!("the swaps did not end");
            std::process::exit(1);
        });
        let finished = Rc::new(Cell::new(false));
        let done = finished.clone();
        Application::new_inaccessible(Rc::new(MacPlatform::new(false))).run(move |cx| {
            cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
            let open = cx.open_window(
                WindowOptions {
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(100.), px(100.)),
                        size(px(600.), px(400.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| EmptyView),
            );
            cx.spawn(async move |cx| {
                let window = open.await.unwrap();
                let view = window
                    .update(cx, |_, window, _| native_view(window))
                    .unwrap();
                pause(cx, 500).await;
                let screen = view.window().unwrap().screen().unwrap().frame().size;
                for past_the_edge in [
                    NSPoint::new(screen.width - 100., 200.),
                    NSPoint::new(-500., 200.),
                    NSPoint::new(200., -300.),
                ] {
                    for floating in [true, false] {
                        view.window().unwrap().setFrameOrigin(past_the_edge);
                        pause(cx, 100).await;
                        swap(window.into(), &view, floating, cx).await;
                    }
                }
                let native = view.window().unwrap();
                let frame = native.frame();
                native.orderOut(None);
                native.orderFront(None);
                assert_ne!(native.frame(), frame, "only a swap keeps the frame");
                done.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        assert!(finished.get());
        println!("ok");
    }

    async fn swap(window: AnyWindowHandle, view: &NSView, floating: bool, cx: &mut AsyncApp) {
        let old = view.window().unwrap();
        old.setAnimationBehavior(NSWindowAnimationBehavior::DocumentWindow);
        let frame = old.frame();
        let shown = on_screen();
        assert_eq!(shown.len(), 1);

        window
            .update(cx, |_, window, _| {
                window.vn_set_always_on_top(floating);
                window.vn_set_all_workspaces(floating);
            })
            .unwrap();
        let new = view.window().unwrap();
        assert!(!ptr::eq(&*old, &*new));
        assert_eq!(new.frame(), frame);

        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(150) {
            for bounds in on_screen() {
                assert_eq!(bounds, shown[0], "a window moves or animates");
            }
            pause(cx, 2).await;
        }
        assert_eq!(on_screen(), shown);
        assert_eq!(new.frame(), frame);

        for window in [&old, &new] {
            assert_eq!(
                window.animationBehavior(),
                NSWindowAnimationBehavior::DocumentWindow
            );
        }
    }

    /// What the window server shows of this process's windows: left, top, width and height.
    fn on_screen() -> Vec<[f64; 4]> {
        // SAFETY: the function returns an array of dictionaries that the caller owns.
        let windows = unsafe {
            Retained::from_raw(
                CGWindowListCopyWindowInfo(ON_SCREEN_ONLY, 0)
                    .cast::<NSArray<NSDictionary<NSString, AnyObject>>>(),
            )
        }
        .unwrap();
        let number = |of: &NSDictionary<NSString, AnyObject>, key: &str| {
            let value = of.objectForKey(&NSString::from_str(key)).unwrap();
            value.downcast::<NSNumber>().unwrap().as_f64()
        };
        windows
            .iter()
            .filter(|window| number(window, "kCGWindowOwnerPID") == f64::from(std::process::id()))
            .map(|window| {
                // SAFETY: the bounds are a dictionary of numbers with string keys.
                let bounds: Retained<NSDictionary<NSString, AnyObject>> = unsafe {
                    msg_send![&*window, objectForKey: &*NSString::from_str("kCGWindowBounds")]
                };
                ["X", "Y", "Width", "Height"].map(|key| number(&bounds, key))
            })
            .collect()
    }

    fn pause(cx: &AsyncApp, milliseconds: u64) -> gpui::Task<()> {
        cx.background_executor()
            .timer(Duration::from_millis(milliseconds))
    }

    fn native_view(window: &gpui::Window) -> Retained<NSView> {
        let RawWindowHandle::AppKit(raw) = HasWindowHandle::window_handle(window).unwrap().as_raw()
        else {
            unreachable!()
        };
        // SAFETY: the view of a live window.
        unsafe { Retained::retain(raw.ns_view.as_ptr().cast()) }.unwrap()
    }
}
