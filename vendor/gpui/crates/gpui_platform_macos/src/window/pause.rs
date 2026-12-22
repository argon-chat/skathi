//! A debugger's pause loop, and the bar it shows over every window.

use std::sync::OnceLock;

use core_foundation_sys::runloop::{
    CFRunLoopAddSource, CFRunLoopGetMain, CFRunLoopSourceContext, CFRunLoopSourceCreate,
    CFRunLoopSourceRef, CFRunLoopSourceSignal, CFRunLoopWakeUp, kCFRunLoopCommonModes,
};
use gpui::pause::{PauseCommands, PauseEnd, PauseError, PauseMailbox, Suspension, request_end};
use objc2::{
    ClassType, DefinedClass, MainThreadOnly, define_class,
    runtime::{NSObjectProtocol, ProtocolObject},
};
use objc2_app_kit::{
    NSAppearanceCustomization, NSAppearanceNameAqua, NSApplication, NSEvent, NSEventMask, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSMenu,
    NSMenuDidBeginTrackingNotification, NSMenuDidEndTrackingNotification, NSRectFill,
    NSStringDrawing, NSViewLayerContentsPlacement,
};
use objc2_foundation::{
    NSDate, NSDefaultRunLoopMode, NSDictionary, NSNotification, NSNotificationCenter,
};

use super::*;
use crate::{AppleDispatcher, MacPlatform, main_thread_marker};

const BAR_HEIGHT: f64 = 32.;

thread_local! {
    static PLATFORM: Cell<*const MacPlatform> = const { Cell::new(ptr::null()) };
    static MAILBOX: RefCell<Option<Rc<PauseMailbox>>> = const { RefCell::new(None) };
    static BARS: RefCell<Vec<Bar>> = const { RefCell::new(Vec::new()) };
    static QUIT_HELD: Cell<bool> = const { Cell::new(false) };
    /// The menu that opened during the pause and runs a loop of its own.
    static MENU: RefCell<Option<Retained<NSMenu>>> = const { RefCell::new(None) };
}

/// Makes a paused app call its command callback. Works from any thread, and does nothing while the
/// app runs.
#[derive(Clone)]
pub struct PauseWaker(CFRunLoopSourceRef);

// SAFETY: a run loop source may be signalled from any thread, and this one is never released.
unsafe impl Send for PauseWaker {}
unsafe impl Sync for PauseWaker {}

impl PauseWaker {
    /// See [`PauseWaker`].
    pub fn wake(&self) {
        // SAFETY: the source is alive, as above.
        unsafe {
            CFRunLoopSourceSignal(self.0);
            CFRunLoopWakeUp(CFRunLoopGetMain());
        }
    }
}

/// `platform` runs the app's AppKit loop until this is called with a null pointer.
pub(crate) fn register(platform: *const MacPlatform) {
    PLATFORM.set(platform);
}

/// The waker of the app this thread runs.
pub fn waker() -> Option<PauseWaker> {
    // A source of its own: the main queue does not drain inside one of its own blocks, which is
    // where a pause in a task starts.
    static WAKER: OnceLock<PauseWaker> = OnceLock::new();
    extern "C" fn answer(_: *const c_void) {
        if let Some(mailbox) = MAILBOX.with_borrow(Clone::clone) {
            mailbox.answer();
        }
    }
    (!PLATFORM.get().is_null()).then(|| {
        WAKER
            .get_or_init(|| {
                let mut context = CFRunLoopSourceContext {
                    version: 0,
                    info: ptr::null_mut(),
                    retain: None,
                    release: None,
                    copyDescription: None,
                    equal: None,
                    hash: None,
                    schedule: None,
                    cancel: None,
                    perform: answer,
                };
                // SAFETY: Core Foundation copies the context, and the source is never released.
                unsafe {
                    let source = CFRunLoopSourceCreate(ptr::null(), 0, &mut context);
                    CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
                    PauseWaker(source)
                }
            })
            .clone()
    })
}

/// Pauses the app this thread runs, inside whatever it is doing, until the bar, a command, a close
/// or a quit ends the pause. `commands` runs once at the start and after every
/// [`PauseWaker::wake`].
pub fn run(commands: PauseCommands) -> Result<PauseEnd, PauseError> {
    let marker = main_thread_marker().ok_or(PauseError::WrongThread)?;
    waker().ok_or(PauseError::Unsupported)?;
    let suspension = Suspension::begin(leave_native_loops)?;
    let mailbox = Rc::new(PauseMailbox::new(commands));
    MAILBOX.set(Some(mailbox.clone()));
    let mut paused = Paused {
        suspension: Some(suspension),
        windows: Vec::new(),
        menus: observe_menus(),
        end: None,
    };
    let app = NSApplication::sharedApplication(marker);
    if paused.ended().is_none() {
        paused.windows = app
            .windows()
            .iter()
            .filter_map(|window| PausedWindow::new(&window))
            .collect();
        show_bars(&paused.windows, marker);
        mailbox.answer();
    }
    let end = loop {
        if let Some(end) = paused.ended() {
            break end;
        }
        autoreleasepool(|_| {
            let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                NSEventMask::Any,
                Some(&NSDate::distantFuture()),
                // SAFETY: a constant of Foundation's.
                unsafe { NSDefaultRunLoopMode },
                true,
            );
            if let Some(event) = event {
                app.sendEvent(&event);
            }
        });
    };
    paused.end = Some(end);
    Ok(end)
}

/// The pause ends once the event or the menu it is waiting in returns.
fn leave_native_loops() {
    if let Some(menu) = MENU.with_borrow(Clone::clone) {
        menu.cancelTrackingWithoutAnimation();
    }
    crate::platform::post_empty_event();
}

/// Any menu, because a status item's is not the app's main menu.
fn observe_menus() -> [Retained<ProtocolObject<dyn NSObjectProtocol>>; 2] {
    fn menu(notification: NonNull<NSNotification>) -> Option<Retained<NSMenu>> {
        // SAFETY: the notification is alive during the call.
        unsafe { notification.as_ref() }
            .object()?
            .downcast::<NSMenu>()
            .ok()
    }
    let opened = RcBlock::new(|notification| {
        MENU.set(menu(notification));
    });
    let closed = RcBlock::new(|notification| {
        if menu(notification) == MENU.with_borrow(Clone::clone) {
            MENU.take();
        }
    });
    let center = NSNotificationCenter::defaultCenter();
    // SAFETY: AppKit posts both on the main thread, where the blocks run at once.
    unsafe {
        [
            center.addObserverForName_object_queue_usingBlock(
                Some(NSMenuDidBeginTrackingNotification),
                None,
                None,
                &opened,
            ),
            center.addObserverForName_object_queue_usingBlock(
                Some(NSMenuDidEndTrackingNotification),
                None,
                None,
                &closed,
            ),
        ]
    }
}

/// Keeps a quit for the end of the pause, and ends it.
pub(crate) fn hold_quit() {
    QUIT_HELD.set(true);
    request_end(PauseEnd::Quit);
}

struct Paused {
    suspension: Option<Suspension>,
    windows: Vec<PausedWindow>,
    menus: [Retained<ProtocolObject<dyn NSObjectProtocol>>; 2],
    end: Option<PauseEnd>,
}

impl Paused {
    fn ended(&self) -> Option<PauseEnd> {
        self.suspension.as_ref()?.ended()
    }
}

impl Drop for Paused {
    fn drop(&mut self) {
        self.suspension = None;
        MAILBOX.take();
        for observer in &self.menus {
            let observer: &AnyObject = observer.as_ref();
            // SAFETY: an observer the center gave out.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer) };
        }
        MENU.take();
        // The next stop is often in the same call: the bars stay until the app is idle, so they do
        // not flash at every step.
        match self.windows.first() {
            Some(window) if self.end == Some(PauseEnd::Step) => {
                let executor = window.state.lock().foreground_executor.clone();
                executor.spawn(async { drop(BARS.take()) }).detach();
            }
            _ => drop(BARS.take()),
        }
        self.windows.clear();
        AppleDispatcher::resume_foreground();
        if QUIT_HELD.take() {
            // SAFETY: the platform is registered while its loop runs, which is below this call.
            if let Some(platform) = unsafe { PLATFORM.get().as_ref() } {
                platform.defer_quit();
            }
        }
    }
}

struct PausedWindow {
    window: Retained<NSWindow>,
    view: Retained<NSView>,
    state: Rc<Mutex<MacWindowState>>,
    placement: NSViewLayerContentsPlacement,
}

impl PausedWindow {
    fn new(window: &NSWindow) -> Option<Self> {
        let object: &AnyObject = window;
        // SAFETY: only a window of GPUI's class has its state.
        let state = unsafe {
            is_gpui_window(ptr::from_ref(object).cast_mut())
                .then(|| hosted(object))
                .flatten()?
        };
        let mut lock = live_state(&state)?;
        // SAFETY: a live window's view is alive.
        let view = unsafe { Retained::retain(lock.native_view.as_ptr().cast::<NSView>()) }?;
        release_pointer_lock(&mut lock);
        lock.last_left_mouse_down_event = None;
        lock.synthetic_drag_counter += 1;
        lock.cursor_visible.store(true, Ordering::Relaxed);
        let pressed: Vec<MouseButton> = lock.press_click_counts.drain().map(|(b, _)| b).collect();
        let executor = lock.foreground_executor.clone();
        drop(lock);
        if !pressed.is_empty() {
            executor
                .spawn(cancel_presses(Rc::downgrade(&state), pressed))
                .detach();
        }
        // The last frame keeps its size when the window gets another one.
        let placement = view.layerContentsPlacement();
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);
        Some(Self {
            window: window.retain(),
            view,
            state,
            placement,
        })
    }
}

impl Drop for PausedWindow {
    fn drop(&mut self) {
        self.view.setLayerContentsPlacement(self.placement);
    }
}

/// The release of a button the app holds may never arrive.
async fn cancel_presses(state: Weak<Mutex<MacWindowState>>, pressed: Vec<MouseButton>) {
    let Some(state) = state.upgrade() else {
        return;
    };
    let Some(mut lock) = live_state(&state) else {
        return;
    };
    let Some(mut callback) = lock.event_callback.take() else {
        return;
    };
    let at = lock.native_window().mouseLocationOutsideOfEventStream();
    let position = convert_mouse_position(at, lock.content_size().height);
    drop(lock);
    for button in pressed {
        callback(PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            click_count: 0,
            ..Default::default()
        }));
    }
    state.lock().event_callback = Some(callback);
}

/// Gives the app what a pause inside its input listener kept from it.
pub(super) fn input_after_resume(
    state: &Rc<Mutex<MacWindowState>>,
    lock: &MacWindowState,
    event: PlatformInput,
) {
    let state = state.clone();
    lock.foreground_executor
        .spawn(async move {
            let callback = state.lock().event_callback.take();
            if let Some(mut callback) = callback {
                callback(event);
                state.lock().event_callback = Some(callback);
            }
        })
        .detach();
}

/// During a pause the drawable keeps its size, and with it the last frame.
pub(super) fn hold_resize(state: &Rc<Mutex<MacWindowState>>, lock: &mut MacWindowState) {
    if mem::replace(&mut lock.resize_held, true) {
        return;
    }
    let state = state.clone();
    lock.foreground_executor
        .spawn(async move {
            let Some(mut lock) = live_state(&state) else {
                return;
            };
            lock.resize_held = false;
            lock.force_next_frame = true;
            drop(lock);
            update_window_scale_factor(&state);
            state.lock().wake_frame_source();
        })
        .detach();
}

struct Bar {
    window: Retained<NSWindow>,
    view: Retained<PauseBar>,
}

impl Drop for Bar {
    fn drop(&mut self) {
        self.view.removeFromSuperview();
    }
}

fn show_bars(windows: &[PausedWindow], marker: MainThreadMarker) {
    let mut bars = BARS.take();
    for PausedWindow { window, state, .. } in windows {
        // Popups and other panels that never take the focus have no room for one.
        let shows = window.isVisible()
            && !window
                .styleMask()
                .contains(NSWindowStyleMask::NonactivatingPanel);
        if shows && !bars.iter().any(|bar| bar.window == *window) {
            let buttons = player_chrome::buttons_rect(&state.lock());
            bars.extend(Bar::show(window, buttons, marker));
        }
    }
    BARS.set(bars);
}

impl Bar {
    fn show(
        window: &Retained<NSWindow>,
        window_buttons: Option<Bounds<Pixels>>,
        marker: MainThreadMarker,
    ) -> Option<Self> {
        let content = window.contentView()?;
        let bounds = content.bounds();
        let label_x = window_buttons
            .filter(|buttons| buttons.bottom() > px(0.) && buttons.top() < px(BAR_HEIGHT as f32))
            .map_or(12., |buttons| f64::from(buttons.right()) + 12.);
        let y = if content.isFlipped() {
            0.
        } else {
            bounds.size.height - BAR_HEIGHT
        };
        let frame = NSRect::new(
            NSPoint::new(0., y),
            NSSize::new(bounds.size.width, BAR_HEIGHT),
        );
        let view = PauseBar::alloc(marker).set_ivars(label_x);
        // SAFETY: the designated initializer of NSView.
        let view: Retained<PauseBar> = unsafe { msg_send![super(view), initWithFrame: frame] };
        let to_top = if content.isFlipped() {
            NSAutoresizingMaskOptions::ViewMaxYMargin
        } else {
            NSAutoresizingMaskOptions::ViewMinYMargin
        };
        view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | to_top);
        // SAFETY: a constant of AppKit's.
        view.setAppearance(
            NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua }).as_deref(),
        );
        let mut right = bounds.size.width - 8.;
        for (title, action) in [("Step", sel!(step:)), ("Resume", sel!(resume:))] {
            // SAFETY: the bar answers both actions, and outlives the buttons in it.
            let button: Retained<PauseButton> = unsafe {
                msg_send![
                    PauseButton::class(),
                    buttonWithTitle: &*NSString::from_str(title),
                    target: &*view,
                    action: action
                ]
            };
            button.sizeToFit();
            let size = button.frame().size;
            right -= size.width;
            button.setFrameOrigin(NSPoint::new(right, (BAR_HEIGHT - size.height) / 2.));
            button.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
            view.addSubview(&button);
            right -= 4.;
        }
        content.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Above, None);
        Some(Self {
            window: window.clone(),
            view,
        })
    }
}

define_class!(
    // SAFETY: NSView has no subclassing requirements this breaks, and the class is not `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIPauseBar"]
    /// Where its label starts, clear of the window's own buttons.
    #[ivars = f64]
    struct PauseBar;

    impl PauseBar {
        #[unsafe(method(resume:))]
        fn resume(&self, _: Option<&AnyObject>) {
            request_end(PauseEnd::Resume);
        }

        #[unsafe(method(step:))]
        fn step(&self, _: Option<&AnyObject>) {
            request_end(PauseEnd::Step);
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if let Some(window) = self.window()
                && window.isMovable()
            {
                window.performWindowDragWithEvent(event);
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _: NSRect) {
            let bounds = self.bounds();
            NSColor::colorWithSRGBRed_green_blue_alpha(0.99, 0.9, 0.54, 1.).setFill();
            NSRectFill(bounds);
            let font = NSFont::systemFontOfSize(13.);
            let color = NSColor::colorWithSRGBRed_green_blue_alpha(0.27, 0.1, 0.06, 1.);
            let label = NSString::from_str("Paused in debugger");
            // SAFETY: AppKit's keys, each with an object of the class it stands for.
            unsafe {
                let attributes = NSDictionary::<NSString, AnyObject>::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[&font, &color],
                );
                let height = label.sizeWithAttributes(Some(&attributes)).height;
                let at = NSPoint::new(*self.ivars(), (bounds.size.height - height) / 2.);
                label.drawAtPoint_withAttributes(at, Some(&attributes));
            }
        }
    }
);

define_class!(
    // SAFETY: NSButton has no subclassing requirements this breaks, and the class is not `Drop`.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[name = "GPUIPauseButton"]
    struct PauseButton;

    impl PauseButton {
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _: Option<&NSEvent>) -> bool {
            true
        }
    }
);
