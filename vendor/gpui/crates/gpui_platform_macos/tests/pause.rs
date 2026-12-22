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
        cell::{Cell, RefCell},
        rc::Rc,
        sync::mpsc::{self, RecvTimeoutError},
        time::Duration,
    };

    use gpui::{
        AnyWindowHandle, AppContext, Application, AsyncApp, Bounds, EmptyView, FileDropEvent,
        PlatformInput, WindowBounds, WindowOptions, point, px, size,
    };
    use gpui_platform_macos::{
        MacPlatform,
        pause::{self, PauseWaker},
    };
    use objc2::{
        MainThreadMarker, class, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, NSObjectProtocol, Sel},
        sel,
    };
    use objc2_app_kit::{
        NSApplication, NSApplicationTerminateReply, NSDragOperation, NSEvent, NSEventModifierFlags,
        NSEventType, NSMenu, NSMenuDidBeginTrackingNotification, NSView, NSWindow,
    };
    use objc2_core_services::{
        kAELogOut, kAEQuitApplication, kAEQuitReason, kCoreEventClass, typeEnumerated,
    };
    use objc2_foundation::{
        NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSPoint,
        NSRect, NSRunLoop, NSSize, NSString,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use gpui::pause::PauseEnd;

    /// The app ends with its quit, so the end of a session is asked for in a process of its own.
    const SESSION_END: &str = "session-end";

    pub(super) fn run() {
        let session_end = std::env::args().any(|arg| arg == SESSION_END);
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            eprintln!("a pause did not end");
            std::process::exit(1);
        });
        let application = Application::new_inaccessible(Rc::new(MacPlatform::new(false)));
        let finished = Rc::new(Cell::new(false));
        let done = finished.clone();
        application.run(move |cx| {
            cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
            let open = cx.open_window(
                WindowOptions {
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(100.), px(100.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| EmptyView),
            );
            cx.spawn(async move |cx| {
                let window = open.await.unwrap();
                let test = Test {
                    view: window
                        .update(cx, |_, window, _| {
                            window.set_draws_while_occluded(true);
                            native_view(window)
                        })
                        .unwrap(),
                    window: window.into(),
                };
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if !session_end {
                    test.holds_tasks_and_notices(cx).await;
                    test.asks_once_to_close(cx).await;
                    test.ends_the_press(cx).await;
                    test.ends_a_file_drag(cx).await;
                    test.holds_a_resize(cx).await;
                    test.steps_and_answers_commands(cx).await;
                    test.leaves_an_open_menu(cx).await;
                }
                done.set(true);
                // Last, because the app ends with it.
                cx.update(|_| {
                    let mut asked = false;
                    let end = pause::run(Box::new(move || {
                        if !std::mem::replace(&mut asked, true) {
                            if session_end {
                                ask_to_end_the_session();
                            } else {
                                // SAFETY: what the menu's Quit item sends.
                                let _: () =
                                    unsafe { msg_send![&app(), terminate: None::<&AnyObject>] };
                            }
                        }
                        None
                    }));
                    assert_eq!(end, Ok(PauseEnd::Quit));
                    assert_eq!(pause::run(Box::new(|| None)), Ok(PauseEnd::Quit));
                });
            })
            .detach();
        });
        assert!(finished.get());
        assert!(pause::waker().is_none());
        if !session_end {
            let test = std::env::current_exe().unwrap();
            let ended = std::process::Command::new(test).arg(SESSION_END).status();
            assert!(ended.unwrap().success());
            println!("ok");
        }
    }

    /// Calls the app's delegate as AppKit does for a logout. No Apple event is sent: the one the
    /// delegate looks at is made here and returned in place of the current one.
    fn ask_to_end_the_session() {
        extern "C-unwind" fn current(_: &AnyObject, _: Sel) -> *mut NSAppleEventDescriptor {
            let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
                kCoreEventClass,
                kAEQuitApplication,
                None,
                -1,
                0,
            );
            let reason = NSAppleEventDescriptor::descriptorWithEnumCode(kAELogOut);
            event.setAttributeDescriptor_forKeyword(&reason, kAEQuitReason);
            Retained::autorelease_return(event)
        }
        let method = AnyClass::instance_method(
            <NSAppleEventManager as objc2::ClassType>::class(),
            sel!(currentAppleEvent),
        )
        .unwrap();
        // SAFETY: `current` has the signature of the method it stands in for.
        let original = unsafe {
            method.set_implementation(std::mem::transmute::<
                extern "C-unwind" fn(&AnyObject, Sel) -> *mut NSAppleEventDescriptor,
                objc2::runtime::Imp,
            >(current))
        };
        let app = app();
        let delegate = app.delegate().unwrap();
        // SAFETY: a method of AppKit's delegate protocol, which GPUI's delegate has.
        let reply: NSApplicationTerminateReply =
            unsafe { msg_send![&*delegate, applicationShouldTerminate: &*app] };
        // SAFETY: the method's own implementation.
        unsafe { method.set_implementation(original) };
        assert_eq!(reply, NSApplicationTerminateReply::TerminateCancel);
    }

    fn app() -> Retained<NSApplication> {
        NSApplication::sharedApplication(MainThreadMarker::new().unwrap())
    }

    fn native_view(window: &gpui::Window) -> Retained<NSView> {
        let RawWindowHandle::AppKit(raw) = HasWindowHandle::window_handle(window).unwrap().as_raw()
        else {
            unreachable!()
        };
        // SAFETY: the view of a live window.
        unsafe { Retained::retain(raw.ns_view.as_ptr().cast()) }.unwrap()
    }

    /// Runs `once` when the pause has started.
    fn pause(once: impl FnOnce(PauseWaker) -> Option<PauseEnd> + 'static) -> PauseEnd {
        let mut once = Some(once);
        pause::run(Box::new(move || {
            once.take().and_then(|once| once(pause::waker().unwrap()))
        }))
        .unwrap()
    }

    /// AppKit drops a click that a window event of its own interrupts, so this one is repeated.
    fn pause_until_clicked(once: impl FnOnce() + 'static, click: impl Fn() + 'static) -> PauseEnd {
        let mut once = Some(once);
        let (_ended, end) = mpsc::channel::<()>();
        let waker = pause::waker().unwrap();
        std::thread::spawn(move || {
            while end.recv_timeout(Duration::from_secs(1)) == Err(RecvTimeoutError::Timeout) {
                waker.wake();
            }
        });
        pause::run(Box::new(move || {
            if let Some(once) = once.take() {
                once();
            }
            click();
            None
        }))
        .unwrap()
    }

    async fn until(what: &str, cx: &AsyncApp, done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
        panic!("it did not happen: {what}");
    }

    struct Test {
        window: AnyWindowHandle,
        view: Retained<NSView>,
    }

    impl Test {
        fn native(&self) -> Retained<NSWindow> {
            self.view.window().unwrap()
        }

        fn bar(&self) -> Option<Retained<NSView>> {
            let content = self.native().contentView()?;
            content
                .subviews()
                .iter()
                .find(|view| view.class().name() == c"GPUIPauseBar")
        }

        fn post_mouse(&self, kind: NSEventType, at: NSPoint) {
            let window = self.native().windowNumber();
            // SAFETY: the arguments of a mouse event.
            let event: Retained<NSEvent> = unsafe {
                msg_send![
                    class!(NSEvent),
                    mouseEventWithType: kind,
                    location: at,
                    modifierFlags: NSEventModifierFlags::empty(),
                    timestamp: 0f64,
                    windowNumber: window,
                    context: None::<&AnyObject>,
                    eventNumber: 0isize,
                    clickCount: 1isize,
                    pressure: 1f32
                ]
            };
            app().postEvent_atStart(&event, false);
        }

        fn click_bar(&self, title: &str) {
            let button = self
                .bar()
                .unwrap()
                .subviews()
                .iter()
                .find(|view| {
                    view.isKindOfClass(class!(NSButton)) && {
                        // SAFETY: a button.
                        let name: Retained<objc2_foundation::NSString> =
                            unsafe { msg_send![&**view, title] };
                        name.to_string() == title
                    }
                })
                .unwrap();
            let bounds = button.bounds();
            let middle = NSPoint::new(bounds.size.width / 2., bounds.size.height / 2.);
            let at = button.convertPoint_toView(middle, None);
            self.post_mouse(NSEventType::LeftMouseDown, at);
            self.post_mouse(NSEventType::LeftMouseUp, at);
        }

        async fn holds_tasks_and_notices(&self, cx: &mut AsyncApp) {
            let heard = Rc::new(Cell::new(0));
            let notices = heard.clone();
            let _subscription = cx
                .update(|cx| cx.on_keyboard_layout_change(move |_| notices.set(notices.get() + 1)));
            let ran = Rc::new(Cell::new(0));
            let pauses = Rc::new(Cell::new(0));
            let (this, window) = (self.view.clone(), self.window);
            let executor = cx.foreground_executor().clone();
            let pause_here: Rc<dyn Fn()> = Rc::new({
                let (heard, ran, pauses) = (heard.clone(), ran.clone(), pauses.clone());
                move || {
                    let before = (heard.get(), ran.get());
                    let spawn = {
                        let (ran, executor) = (ran.clone(), executor.clone());
                        move || {
                            let ran = ran.clone();
                            executor
                                .spawn(async move { ran.set(ran.get() + 1) })
                                .detach();
                        }
                    };
                    spawn();
                    let test = Rc::new(Test {
                        window,
                        view: this.clone(),
                    });
                    let bar = test.clone();
                    let once = move || {
                        spawn();
                        let delegate = app().delegate().unwrap();
                        // SAFETY: the selector of GPUI's delegate for this notification.
                        let _: () = unsafe {
                            msg_send![&*delegate, onKeyboardLayoutChange: None::<&AnyObject>]
                        };
                        let content = NSPoint::new(60., 60.);
                        test.post_mouse(NSEventType::LeftMouseDown, content);
                        test.post_mouse(NSEventType::LeftMouseUp, content);
                    };
                    let end = pause_until_clicked(once, move || bar.click_bar("Resume"));
                    assert_eq!(end, PauseEnd::Resume);
                    assert_eq!((heard.get(), ran.get()), before);
                    pauses.set(pauses.get() + 1);
                }
            });
            let reached = |n: usize| {
                let state = (pauses.clone(), ran.clone(), heard.clone());
                move || (state.0.get(), state.1.get(), state.2.get()) == (n, 2 * n, n)
            };

            cx.update(|_| pause_here());
            until("a pause in a task", cx, reached(1)).await;

            let in_input = pause_here.clone();
            self.tap(cx, move |event| {
                if let PlatformInput::MouseDown(_) = event {
                    in_input();
                }
            });
            self.post_mouse(NSEventType::LeftMouseDown, NSPoint::new(60., 60.));
            until("a pause in an input listener", cx, reached(2)).await;
            self.tap(cx, |_| {});

            self.window
                .update(cx, |_, window, _| {
                    window.on_next_frame(move |_, _| pause_here())
                })
                .unwrap();
            let view = self.view.clone();
            // SAFETY: a frame of GPUI's view, which a locked screen's display link does not ask for.
            let draw = block2::RcBlock::new(move || unsafe {
                let _: () = msg_send![&view, displayLayer: None::<&AnyObject>];
            });
            // SAFETY: the run loop copies the block and runs it on this thread.
            unsafe { NSRunLoop::mainRunLoop().performBlock(&draw) };
            until("a pause in a frame", cx, reached(3)).await;
            assert!(self.bar().is_none());
        }

        fn tap(&self, cx: &mut AsyncApp, heard: impl Fn(&PlatformInput) + 'static) {
            self.window
                .update(cx, |_, window, _| {
                    window.set_vn_input_tap(Some(Rc::new(move |event, _, _| {
                        if let Some(event) = event {
                            heard(event);
                        }
                    })));
                })
                .unwrap();
        }

        async fn asks_once_to_close(&self, cx: &mut AsyncApp) {
            let asked = Rc::new(Cell::new(0));
            let handler = asked.clone();
            self.window
                .update(cx, |_, window, cx| {
                    window.on_window_should_close(cx, move |_, _| {
                        handler.set(handler.get() + 1);
                        false
                    })
                })
                .unwrap();
            cx.update(|_| {
                let native = self.native();
                let end = pause(move |_| {
                    native.performClose(None);
                    native.performClose(None);
                    None
                });
                assert_eq!(end, PauseEnd::Close);
                assert_eq!(asked.get(), 0);
            });
            until("the close handler", cx, || asked.get() > 0).await;
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            assert_eq!(asked.get(), 1);
        }

        async fn ends_the_press(&self, cx: &mut AsyncApp) {
            let heard = Rc::new(RefCell::new(Vec::new()));
            let events = heard.clone();
            self.tap(cx, move |event| match event {
                PlatformInput::MouseDown(_) => {
                    assert_eq!(pause(|_| Some(PauseEnd::Resume)), PauseEnd::Resume);
                    events.borrow_mut().push(("down", 1));
                }
                PlatformInput::MouseUp(up) => events.borrow_mut().push(("up", up.click_count)),
                _ => {}
            });
            self.post_mouse(NSEventType::LeftMouseDown, NSPoint::new(60., 60.));
            until("the end of the press", cx, || heard.borrow().len() == 2).await;
            assert_eq!(*heard.borrow(), [("down", 1), ("up", 0)]);
            self.tap(cx, |_| {});
        }

        async fn ends_a_file_drag(&self, cx: &mut AsyncApp) {
            let heard = Rc::new(Cell::new(0));
            let ended = heard.clone();
            let native = self.native();
            let end_drag = move || {
                // SAFETY: GPUI's window class answers this method of a dragging source.
                let _: () = unsafe {
                    msg_send![
                        &native,
                        draggingSession: std::ptr::null_mut::<AnyObject>(),
                        endedAtPoint: NSPoint::new(0., 0.),
                        operation: NSDragOperation::None
                    ]
                };
            };
            let in_listener = end_drag.clone();
            self.tap(cx, move |event| match event {
                PlatformInput::MouseDown(_) => {
                    let end_drag = in_listener.clone();
                    pause(move |_| {
                        end_drag();
                        Some(PauseEnd::Resume)
                    });
                }
                PlatformInput::FileDrop(FileDropEvent::Ended) => ended.set(ended.get() + 1),
                _ => {}
            });
            cx.update(|_| {
                pause(move |_| {
                    end_drag();
                    Some(PauseEnd::Resume)
                });
                assert_eq!(heard.get(), 0);
            });
            until("the end of a drag", cx, || heard.get() == 1).await;
            self.post_mouse(NSEventType::LeftMouseDown, NSPoint::new(60., 60.));
            until("the end of a drag in a listener", cx, || heard.get() == 2).await;
            self.tap(cx, |_| {});
        }

        async fn leaves_an_open_menu(&self, cx: &mut AsyncApp) {
            let opened = Rc::new(Cell::new(false));
            let seen = opened.clone();
            let tracking = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
                seen.set(true);
                let waker = pause::waker().unwrap();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(100));
                    waker.wake();
                });
            });
            // SAFETY: AppKit posts it on this thread, where the block runs at once.
            let observer = unsafe {
                NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                    Some(NSMenuDidBeginTrackingNotification),
                    None,
                    None,
                    &tracking,
                )
            };
            let show = block2::RcBlock::new(|| {
                let menu = NSMenu::new(MainThreadMarker::new().unwrap());
                // SAFETY: an item without an action.
                unsafe {
                    menu.addItemWithTitle_action_keyEquivalent(
                        &NSString::from_str("Item"),
                        None,
                        &NSString::new(),
                    )
                };
                menu.popUpMenuPositioningItem_atLocation_inView(
                    None,
                    NSPoint::new(100., 100.),
                    None,
                );
            });
            cx.update(|_| {
                // SAFETY: the run loop copies the block and runs it on this thread.
                unsafe { NSRunLoop::mainRunLoop().performBlock(&show) };
                let open = opened.clone();
                let end = pause::run(Box::new(move || open.get().then_some(PauseEnd::Resume)));
                assert_eq!(end, Ok(PauseEnd::Resume));
            });
            assert!(opened.get());
            let observer: &AnyObject = (*observer).as_ref();
            // SAFETY: the observer from above.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer) };
        }

        async fn holds_a_resize(&self, cx: &mut AsyncApp) {
            let resized = Rc::new(Cell::new(0));
            let observed = resized.clone();
            let _subscription = self
                .window
                .update(cx, |root, window, cx| {
                    let root = root.downcast::<EmptyView>().unwrap();
                    root.update(cx, |_, cx| {
                        cx.observe_window_bounds(window, move |_, _, _| {
                            observed.set(observed.get() + 1)
                        })
                    })
                })
                .unwrap();
            let before = self.drawable_size();
            let test = Test {
                window: self.window,
                view: self.view.clone(),
            };
            cx.update(|_| {
                let end = pause(move |_| {
                    let native = test.native();
                    let frame = native.frame();
                    let size = NSSize::new(frame.size.width + 120., frame.size.height + 60.);
                    native.setFrame_display(NSRect::new(frame.origin, size), true);
                    let (bar, content) = (test.bar().unwrap(), native.contentView().unwrap());
                    assert_eq!(bar.frame().size.width, content.bounds().size.width);
                    assert_eq!(test.drawable_size(), before);
                    Some(PauseEnd::Resume)
                });
                assert_eq!(end, PauseEnd::Resume);
                assert_eq!(resized.get(), 0);
            });
            until("the resize", cx, || {
                resized.get() > 0 && self.drawable_size().width > before.width
            })
            .await;
        }

        fn drawable_size(&self) -> NSSize {
            let layer = self.view.layer().unwrap();
            // SAFETY: GPUI's view is backed by a CAMetalLayer.
            unsafe { msg_send![&layer, drawableSize] }
        }

        async fn steps_and_answers_commands(&self, cx: &mut AsyncApp) {
            cx.update(|_| {
                let mut asked = 0;
                let end = pause::run(Box::new(move || {
                    asked += 1;
                    if asked == 1 {
                        let waker = pause::waker().unwrap();
                        std::thread::spawn(move || waker.wake());
                    }
                    (asked == 2).then_some(PauseEnd::Step)
                }));
                assert_eq!(end, Ok(PauseEnd::Step));
                assert!(self.bar().is_some());
            });
            until("the bar's end", cx, || self.bar().is_none()).await;
        }
    }
}
