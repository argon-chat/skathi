//! A debugger's pause loop, and the bar it shows over every window.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::{Once, atomic::Ordering},
};

use gpui::{
    pause::{PauseCommands, PauseEnd, PauseError, PauseMailbox, Suspension, request_end},
    support::ResultExt,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

use crate::{
    SafeHwnd, WM_GPUI_DOCUMENT_DRAG, WM_GPUI_PAUSE_WAKE, WM_GPUI_WINDOW_MOVE,
    WM_GPUI_WINDOW_RESIZE, WindowsPlatformInner, WindowsWindowInner, window_from_hwnd,
};

const BAR_HEIGHT: f32 = 32.;
const LABEL: &str = "Paused in debugger";

thread_local! {
    static PLATFORM: RefCell<Weak<WindowsPlatformInner>> = const { RefCell::new(Weak::new()) };
    static MAILBOX: RefCell<Option<Rc<PauseMailbox>>> = const { RefCell::new(None) };
    static BARS: RefCell<Vec<Bar>> = const { RefCell::new(Vec::new()) };
    static PRESSED: Cell<Option<PauseEnd>> = const { Cell::new(None) };
}

/// Makes a paused app call its command callback. Works from any thread, and does nothing while the
/// app runs.
#[derive(Clone)]
pub struct PauseWaker {
    platform_window: SafeHwnd,
    validation_number: usize,
}

impl PauseWaker {
    /// See [`PauseWaker`].
    pub fn wake(&self) {
        // SAFETY: posting to a window that is gone only fails.
        unsafe {
            PostMessageW(
                Some(self.platform_window.as_raw()),
                WM_GPUI_PAUSE_WAKE,
                WPARAM(self.validation_number),
                LPARAM(0),
            )
        }
        .ok();
    }
}

pub(crate) fn register(platform: &Rc<WindowsPlatformInner>) {
    PLATFORM.set(Rc::downgrade(platform));
}

/// The waker of the app this thread runs.
pub fn waker() -> Option<PauseWaker> {
    let platform = PLATFORM.with_borrow(Weak::upgrade)?;
    Some(PauseWaker {
        platform_window: platform.dispatcher.platform_window_handle,
        validation_number: platform.validation_number,
    })
}

/// Pauses the app this thread runs, inside whatever it is doing, until the bar, a command, a close
/// or a quit ends the pause. `commands` runs once at the start and after every
/// [`PauseWaker::wake`].
pub fn run(commands: PauseCommands) -> Result<PauseEnd, PauseError> {
    let platform = PLATFORM
        .with_borrow(Weak::upgrade)
        .ok_or(PauseError::WrongThread)?;
    let suspension = Suspension::begin(leave_native_loops)?;
    let mailbox = Rc::new(PauseMailbox::new(commands));
    MAILBOX.set(Some(mailbox.clone()));
    let mut paused = Paused {
        platform,
        suspension: Some(suspension),
        end: None,
        quit_code: None,
    };
    if paused.ended().is_none() {
        let windows = paused.platform.windows();
        release_input(&paused.platform, &windows);
        show_bars(&windows);
        mailbox.answer();
    }
    let end = loop {
        if let Some(end) = paused.ended() {
            break end;
        }
        // SAFETY: waits on the calling thread's own queue, and dispatches what it takes from it.
        unsafe {
            MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            let mut msg = MSG::default();
            while paused.ended().is_none()
                && PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool()
            {
                if msg.message == WM_QUIT {
                    paused.quit_code = Some(msg.wParam.0 as i32);
                    request_end(PauseEnd::Quit);
                    break;
                }
                _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    };
    // More requests to close may wait in the queue. They belong to the one that ended the pause, and
    // after the resume each would ask the app again.
    let mut msg = MSG::default();
    while end == PauseEnd::Close {
        // SAFETY: takes from the calling thread's own queue, and dispatches what it took.
        unsafe {
            if !PeekMessageW(&mut msg, None, WM_CLOSE, WM_CLOSE, PM_REMOVE).as_bool() {
                break;
            }
            // It comes whatever the filter says.
            if msg.message == WM_QUIT {
                paused.quit_code = Some(msg.wParam.0 as i32);
                request_end(PauseEnd::Quit);
                break;
            }
            DispatchMessageW(&msg);
        }
    }
    let end = paused.ended().unwrap_or(end);
    paused.end = Some(end);
    Ok(end)
}

const INFINITE: u32 = u32::MAX;

/// The system moves a window and shows a menu inside a message, until the button is up or an item
/// is chosen.
fn leave_native_loops() {
    // SAFETY: always safe to call. Without a menu the first call only fails.
    unsafe {
        EndMenu().ok();
        ReleaseCapture().log_err();
    }
}

pub(crate) fn answer_commands() {
    if let Some(mailbox) = MAILBOX.with_borrow(Clone::clone) {
        mailbox.answer();
    }
}

struct Paused {
    platform: Rc<WindowsPlatformInner>,
    suspension: Option<Suspension>,
    end: Option<PauseEnd>,
    quit_code: Option<i32>,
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
        PRESSED.take();
        // The next stop is often in the same call: the bars stay until the app is idle, so they do
        // not flash at every step.
        let window = (self.end == Some(PauseEnd::Step))
            .then(|| self.platform.windows().pop())
            .flatten();
        match window {
            Some(window) => window.executor.spawn(async { drop(BARS.take()) }).detach(),
            None => drop(BARS.take()),
        }
        self.platform.post_held_wake();
        crate::frame_pacing::wake_frames();
        if let Some(code) = self.quit_code {
            // SAFETY: always safe to call.
            unsafe { PostQuitMessage(code) };
        }
    }
}

/// A press the app holds would keep the mouse from the bar, and its release will not arrive.
fn release_input(platform: &WindowsPlatformInner, windows: &[Rc<WindowsWindowInner>]) {
    for window in windows {
        let state = &window.state;
        state.pointer_lock.unlock();
        state
            .callbacks
            .input
            .cancel_buttons(state.mouse_press.capture_lost());
    }
    platform.state.cursor_visible.store(true, Ordering::Relaxed);
    // SAFETY: always safe to call.
    unsafe { ReleaseCapture() }.log_err();
}

/// What a gpui window does with a message during a pause: `None` leaves it to the usual handler.
pub(crate) fn window_message(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    // SAFETY: called by the window's procedure with the message it was given.
    let default = || Some(unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) });
    match msg {
        WM_SIZE | WM_DPICHANGED => {
            BARS.with_borrow(|bars| {
                if let Some(bar) = bars.iter().find(|bar| bar.window == hwnd) {
                    bar.place();
                }
            });
            None
        }
        // The system's frame, its menu and Alt+F4 keep working.
        WM_SYSKEYDOWN
        | WM_SYSKEYUP
        | WM_SYSCHAR
        | WM_NCHITTEST
        | WM_INPUT
        | WM_NCMOUSEMOVE..=WM_NCXBUTTONDBLCLK => default(),
        WM_SETCURSOR if lparam.0 as u32 & 0xffff == HTCLIENT => {
            // SAFETY: a system cursor, which is never destroyed.
            unsafe { SetCursor(LoadCursorW(None, IDC_ARROW).ok()) };
            Some(LRESULT(1))
        }
        WM_SETCURSOR => default(),
        WM_KEYFIRST..=WM_KEYLAST
        | WM_MOUSEFIRST..=WM_MOUSELAST
        | WM_IME_STARTCOMPOSITION
        | WM_IME_COMPOSITION
        | DM_POINTERHITTEST => Some(LRESULT(0)),
        WM_GPUI_DOCUMENT_DRAG | WM_GPUI_WINDOW_MOVE | WM_GPUI_WINDOW_RESIZE => {
            let window = window_from_hwnd(hwnd)?;
            let post = window.clone();
            window
                .executor
                .spawn(async move {
                    if !post.destroyed.get() {
                        // SAFETY: the window is alive.
                        unsafe { PostMessageW(Some(hwnd), msg, wparam, lparam) }.log_err();
                    }
                })
                .detach();
            Some(LRESULT(0))
        }
        _ => None,
    }
}

struct Bar {
    window: HWND,
    bar: HWND,
}

impl Bar {
    fn show(window: HWND) -> Option<Self> {
        static CLASS: Once = Once::new();
        CLASS.call_once(|| {
            // SAFETY: `bar_procedure` has the signature of a window procedure.
            unsafe {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(bar_procedure),
                    lpszClassName: w!("GpuiPauseBar"),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    ..Default::default()
                })
            };
        });
        // Layered, because the window's own surface is a composition visual that covers an ordinary
        // child window.
        // SAFETY: `window` belongs to this thread, and so does the child it gets.
        let bar = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_NOPARENTNOTIFY,
                w!("GpuiPauseBar"),
                w!("Paused in debugger"),
                WS_CHILD,
                0,
                0,
                0,
                0,
                Some(window),
                None,
                None,
                None,
            )
        }
        .log_err()?;
        let bar = Self { window, bar };
        // SAFETY: the bar was created above.
        unsafe { SetLayeredWindowAttributes(bar.bar, COLORREF(0), 255, LWA_ALPHA) }.log_err();
        bar.place();
        Some(bar)
    }

    fn place(&self) {
        let mut client = RECT::default();
        // SAFETY: both windows belong to this thread; a destroyed one only fails the calls.
        unsafe {
            if GetClientRect(self.window, &mut client).is_err() {
                return;
            }
            SetWindowPos(
                self.bar,
                Some(HWND_TOP),
                0,
                0,
                client.right,
                (BAR_HEIGHT * scale(self.window)) as i32,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .log_err();
        }
        repaint(self.bar);
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        // SAFETY: a bar whose window is gone went with it, and the call only fails.
        unsafe { DestroyWindow(self.bar) }.ok();
    }
}

/// At once, because the window validates its bar along with itself whenever it is asked to paint.
fn repaint(bar: HWND) {
    // SAFETY: the bar belongs to this thread.
    unsafe {
        _ = RedrawWindow(Some(bar), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

fn show_bars(windows: &[Rc<WindowsWindowInner>]) {
    // Destroying a bar sends messages, which can come back here.
    let mut bars = BARS.take();
    bars.retain(|bar| unsafe { IsWindow(Some(bar.bar)) }.as_bool());
    for window in windows {
        let hwnd = window.hwnd;
        // SAFETY: a query about a window of this thread.
        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        if visible && !window.is_popup && !bars.iter().any(|bar| bar.window == hwnd) {
            bars.extend(Bar::show(hwnd));
        }
    }
    BARS.set(bars);
}

fn scale(hwnd: HWND) -> f32 {
    // SAFETY: a query; an unknown window gives 0.
    crate::util::dpi_scale_factor(unsafe { GetDpiForWindow(hwnd) }.max(96) as f32)
}

fn buttons(width: i32, scale: f32) -> [(PauseEnd, &'static str, RECT); 2] {
    let px = |v: f32| (v * scale).round() as i32;
    let button = |right: i32, w: f32| RECT {
        left: right - px(w),
        top: px(5.),
        right,
        bottom: px(BAR_HEIGHT - 5.),
    };
    let step = button(width - px(8.), 56.);
    let resume = button(step.left - px(6.), 76.);
    [
        (PauseEnd::Resume, "Resume", resume),
        (PauseEnd::Step, "Step", step),
    ]
}

fn button_at(bar: HWND, lparam: LPARAM) -> Option<PauseEnd> {
    let (x, y) = (lparam.0 as i16 as i32, (lparam.0 >> 16) as i16 as i32);
    let mut client = RECT::default();
    // SAFETY: the bar is handling a message.
    unsafe { GetClientRect(bar, &mut client) }.ok()?;
    buttons(client.right, scale(bar))
        .into_iter()
        .find(|(_, _, r)| (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y))
        .map(|(end, ..)| end)
}

unsafe extern "system" fn bar_procedure(
    bar: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // SAFETY: the bar is handling WM_PAINT.
            unsafe { paint_bar(bar) };
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let button = button_at(bar, lparam);
            PRESSED.set(button);
            // SAFETY: both windows belong to this thread.
            unsafe {
                if button.is_some() {
                    SetCapture(bar);
                    repaint(bar);
                } else if let Ok(window) = GetParent(bar) {
                    let mut at = POINT {
                        x: lparam.0 as i16 as i32,
                        y: (lparam.0 >> 16) as i16 as i32,
                    };
                    _ = ClientToScreen(bar, &mut at);
                    let at = (at.x as u16 as u32) | ((at.y as u16 as u32) << 16);
                    SendMessageW(
                        window,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(at as isize)),
                    );
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(end) = PRESSED.take() {
                // SAFETY: always safe to call.
                unsafe { ReleaseCapture() }.log_err();
                repaint(bar);
                if button_at(bar, lparam) == Some(end) {
                    request_end(end);
                }
            }
            LRESULT(0)
        }
        // SAFETY: the arguments of this procedure.
        _ => unsafe { DefWindowProcW(bar, msg, wparam, lparam) },
    }
}

unsafe fn paint_bar(bar: HWND) {
    const BACKGROUND: COLORREF = COLORREF(0x008a_e6fd);
    const BUTTON: COLORREF = COLORREF(0x00ff_ffff);
    const PRESSED_BUTTON: COLORREF = COLORREF(0x004d_d3fc);
    const TEXT: COLORREF = COLORREF(0x000f_1a45);

    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(bar, &mut paint);
        let mut client = RECT::default();
        _ = GetClientRect(bar, &mut client);
        let scale = scale(bar);
        let fill = |rect: &RECT, color| {
            let brush = CreateSolidBrush(color);
            FillRect(dc, rect, brush);
            _ = DeleteObject(brush.into());
        };
        fill(&client, BACKGROUND);

        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            metrics.cbSize,
            Some((&raw mut metrics).cast()),
            0,
            (scale * 96.) as u32,
        )
        .log_err();
        let font = CreateFontIndirectW(&metrics.lfMessageFont);
        let previous = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, TEXT);
        let text = |text: &str, mut rect: RECT, align| {
            let mut text: Vec<u16> = text.encode_utf16().collect();
            let format = align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
            DrawTextW(dc, &mut text, &mut rect, format);
        };

        let buttons = buttons(client.right, scale);
        let label = RECT {
            left: (12. * scale) as i32,
            right: buttons[0].2.left - (8. * scale) as i32,
            ..client
        };
        if label.right > label.left {
            text(LABEL, label, DT_LEFT);
        }
        for (end, name, rect) in buttons {
            let pressed = PRESSED.get() == Some(end);
            fill(&rect, if pressed { PRESSED_BUTTON } else { BUTTON });
            text(name, rect, DT_CENTER);
        }

        SelectObject(dc, previous);
        _ = DeleteObject(font.into());
        _ = EndPaint(bar, &paint);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::AtomicBool,
            mpsc::{self, RecvTimeoutError},
        },
        time::Duration,
    };

    use gpui::{
        AnyWindowHandle, AppContext, Application, AsyncApp, Bounds, DragOffer, DropOperation,
        EmptyView, FileDropEvent, PlatformInput, WindowBounds, WindowOptions, point, px, size,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::{
        System::Threading::GetCurrentThreadId, UI::Input::Pointer::POINTER_FLAG_INCONTACT,
    };

    use super::*;
    use crate::{
        WM_GPUI_KEYBOARD_LAYOUT_CHANGED, WindowsPlatform, pen::PenReading,
        window::WindowsDragDropHandler,
    };

    fn with_window(
        test: impl AsyncFnOnce(AnyWindowHandle, Rc<WindowsWindowInner>, &mut AsyncApp) + 'static,
    ) {
        let app = Application::new_inaccessible(Rc::new(WindowsPlatform::new(false).unwrap()));
        let finished = Rc::new(Cell::new(false));
        let done = finished.clone();
        app.run(move |cx| {
            let open = cx.open_window(
                WindowOptions {
                    show: false,
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(-30000.), px(-30000.)),
                        size(px(400.), px(300.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|_| EmptyView),
            );
            cx.spawn(async move |cx| {
                let window = open.await.unwrap();
                let hwnd = window
                    .update(cx, |_, window, _| {
                        match HasWindowHandle::window_handle(window).unwrap().as_raw() {
                            RawWindowHandle::Win32(raw) => HWND(raw.hwnd.get() as _),
                            _ => unreachable!(),
                        }
                    })
                    .unwrap();
                // SAFETY: a live window of this thread, shown off screen and without the focus.
                unsafe { _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
                test(window.into(), window_from_hwnd(hwnd).unwrap(), cx).await;
                done.set(true);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
        assert!(finished.get());
    }

    /// Pauses, and gives up after ten seconds.
    fn pause(mut commands: impl FnMut() -> Option<PauseEnd> + 'static) -> PauseEnd {
        let late = Arc::new(AtomicBool::new(false));
        let (_ended, end) = mpsc::channel::<()>();
        std::thread::spawn({
            let (late, waker) = (late.clone(), waker().unwrap());
            move || {
                if end.recv_timeout(Duration::from_secs(10)) == Err(RecvTimeoutError::Timeout) {
                    late.store(true, Ordering::Relaxed);
                    waker.wake();
                }
            }
        });
        run(Box::new(move || {
            commands().or(late.load(Ordering::Relaxed).then_some(PauseEnd::Disconnect))
        }))
        .unwrap()
    }

    fn post(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) {
        // SAFETY: posts to a window of this thread.
        unsafe { PostMessageW(Some(hwnd), msg, WPARAM(wparam), LPARAM(lparam)) }.unwrap();
    }

    fn bar(hwnd: HWND) -> Option<HWND> {
        // SAFETY: a query about a window of this thread.
        unsafe { FindWindowExW(Some(hwnd), None, w!("GpuiPauseBar"), None) }.ok()
    }

    fn click(bar: HWND, end: PauseEnd) {
        let mut client = RECT::default();
        // SAFETY: as above.
        unsafe { GetClientRect(bar, &mut client) }.unwrap();
        let (_, _, button) = buttons(client.right, scale(bar))
            .into_iter()
            .find(|(button, ..)| *button == end)
            .unwrap();
        let at = ((button.top + 1) << 16 | (button.left + 1)) as isize;
        post(bar, WM_LBUTTONDOWN, 1, at);
        post(bar, WM_LBUTTONUP, 0, at);
    }

    async fn until(cx: &AsyncApp, done: impl Fn() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
        panic!("it did not happen");
    }

    #[test]
    fn a_pause_in_a_task_an_input_listener_or_a_frame_holds_tasks_and_notices() {
        with_window(async |window, inner, cx| {
            let hwnd = inner.hwnd;
            let platform_window = inner.platform_window_handle;
            let number = inner.validation_number;
            let heard = Rc::new(Cell::new(0));
            let notices = heard.clone();
            let _subscription = cx
                .update(|cx| cx.on_keyboard_layout_change(move |_| notices.set(notices.get() + 1)));
            let ran = Rc::new(Cell::new(0));
            let pauses = Rc::new(Cell::new(0));
            let executor = cx.foreground_executor().clone();
            let pause_here: Rc<dyn Fn()> = Rc::new({
                let (heard, ran, pauses) = (heard.clone(), ran.clone(), pauses.clone());
                move || {
                    let before = (heard.get(), ran.get());
                    let (heard_now, ran_now) = (heard.clone(), ran.clone());
                    let task = ran.clone();
                    executor
                        .spawn(async move { task.set(task.get() + 1) })
                        .detach();
                    post(platform_window, WM_GPUI_KEYBOARD_LAYOUT_CHANGED, number, 0);
                    post(hwnd, WM_MOUSEMOVE, 0, 0x0040_0040);
                    post(hwnd, WM_KEYDOWN, 0x41, 0);
                    post(hwnd, WM_PAINT, 0, 0);
                    let (ran, executor) = (ran.clone(), executor.clone());
                    let mut clicked = false;
                    let end = pause(move || {
                        if !std::mem::replace(&mut clicked, true) {
                            let task = ran.clone();
                            executor
                                .spawn(async move { task.set(task.get() + 1) })
                                .detach();
                            click(bar(hwnd).unwrap(), PauseEnd::Resume);
                        }
                        None
                    });
                    assert_eq!(end, PauseEnd::Resume);
                    assert_eq!((heard_now.get(), ran_now.get()), before);
                    pauses.set(pauses.get() + 1);
                }
            });

            cx.update(|_| pause_here());
            until(cx, || (pauses.get(), ran.get(), heard.get()) == (1, 2, 1)).await;

            let in_input = pause_here.clone();
            window
                .update(cx, |_, window, _| {
                    window.set_vn_input_tap(Some(Rc::new(move |event, _, _| {
                        if let Some(PlatformInput::MouseDown(_)) = event {
                            in_input();
                        }
                    })));
                })
                .unwrap();
            post(hwnd, WM_LBUTTONDOWN, 1, 0x0040_0040);
            until(cx, || (pauses.get(), ran.get(), heard.get()) == (2, 4, 2)).await;

            window
                .update(cx, |_, window, _| {
                    window.on_next_frame(move |_, _| pause_here())
                })
                .unwrap();
            until(cx, || (pauses.get(), ran.get(), heard.get()) == (3, 6, 3)).await;
            assert!(bar(hwnd).is_none());
        });
    }

    #[test]
    fn a_close_asked_for_twice_runs_the_handler_once_after_the_resume() {
        with_window(async |window, inner, cx| {
            let hwnd = inner.hwnd;
            let asked = Rc::new(Cell::new(0));
            let handler = asked.clone();
            window
                .update(cx, |_, window, cx| {
                    window.on_window_should_close(cx, move |_, _| {
                        handler.set(handler.get() + 1);
                        false
                    })
                })
                .unwrap();
            cx.update(|_| {
                post(hwnd, WM_CLOSE, 0, 0);
                post(hwnd, WM_CLOSE, 0, 0);
                assert_eq!(pause(|| None), PauseEnd::Close);
                assert_eq!(asked.get(), 0);
            });
            until(cx, || asked.get() > 0).await;
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
            assert_eq!(asked.get(), 1);
        });
    }

    #[test]
    fn a_pause_releases_the_mouse_and_ends_the_press() {
        with_window(async |window, inner, cx| {
            let hwnd = inner.hwnd;
            let heard = Rc::new(RefCell::new(Vec::new()));
            let tap = heard.clone();
            window
                .update(cx, |_, window, _| {
                    window.set_vn_input_tap(Some(Rc::new(move |event, _, _| match event {
                        Some(PlatformInput::MouseDown(_)) => {
                            // SAFETY: queries about this thread.
                            assert_eq!(unsafe { GetCapture() }, hwnd);
                            let end = pause(|| {
                                assert!(unsafe { GetCapture() }.is_invalid());
                                Some(PauseEnd::Step)
                            });
                            assert_eq!(end, PauseEnd::Step);
                            tap.borrow_mut().push(("down", 1));
                        }
                        Some(PlatformInput::MouseUp(up)) => {
                            tap.borrow_mut().push(("up", up.click_count))
                        }
                        _ => {}
                    })));
                })
                .unwrap();
            post(hwnd, WM_LBUTTONDOWN, 1, 0x0040_0040);
            until(cx, || heard.borrow().len() == 2).await;
            assert_eq!(*heard.borrow(), [("down", 1), ("up", 0)]);
            until(cx, || bar(hwnd).is_none()).await;
        });
    }

    #[test]
    fn a_resize_reaches_the_bar_at_once_and_the_app_after_the_resume() {
        with_window(async |_, inner, cx| {
            let hwnd = inner.hwnd;
            let before = inner.state.logical_size.get();
            cx.update(|_| {
                let window = inner.clone();
                let end = pause(move || {
                    let (mut client, mut shown) = (RECT::default(), RECT::default());
                    // SAFETY: windows of this thread.
                    unsafe {
                        SetWindowPos(
                            hwnd,
                            None,
                            0,
                            0,
                            900,
                            700,
                            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                        )
                        .unwrap();
                        GetClientRect(hwnd, &mut client).unwrap();
                        GetClientRect(bar(hwnd).unwrap(), &mut shown).unwrap();
                    }
                    assert_eq!(shown.right, client.right);
                    assert_eq!(window.state.logical_size.get(), before);
                    Some(PauseEnd::Resume)
                });
                assert_eq!(end, PauseEnd::Resume);
            });
            until(cx, || {
                inner.state.logical_size.get() != before && !inner.size_held.get()
            })
            .await;
        });
    }

    #[test]
    fn a_resize_before_a_minimize_reaches_the_renderer_on_restore() {
        with_window(async |_, inner, cx| {
            let hwnd = inner.hwnd;
            let before = inner.state.renderer.borrow().size();
            cx.update(|_| {
                let end = pause(move || {
                    // SAFETY: a window of this thread, which stays off screen and inactive.
                    unsafe {
                        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                        SetWindowPos(hwnd, None, 0, 0, 900, 700, flags).unwrap();
                        _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                    }
                    Some(PauseEnd::Resume)
                });
                assert_eq!(end, PauseEnd::Resume);
            });
            until(cx, || !inner.size_held.get()).await;
            assert_eq!(inner.state.renderer.borrow().size(), before);
            let mut client = RECT::default();
            // SAFETY: as above.
            unsafe {
                _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                GetClientRect(hwnd, &mut client).unwrap();
            }
            let size = inner.state.renderer.borrow().size();
            assert_ne!(size, before);
            assert_eq!(size, [client.right, client.bottom]);
        });
    }

    #[test]
    fn a_pen_lifted_during_a_pause_comes_up_for_the_app_after_it() {
        with_window(async |window, inner, cx| {
            let heard = Rc::new(RefCell::new(Vec::new()));
            let pause_on_down = Rc::new(Cell::new(true));
            let pen = {
                let inner = inner.clone();
                move |msg, contact| {
                    let pointer_flags = if contact { POINTER_FLAG_INCONTACT.0 } else { 0 };
                    let reading = PenReading {
                        pointer_flags,
                        ..Default::default()
                    };
                    inner.deliver_pen(inner.hwnd, msg, 7, &[reading]);
                }
            };
            let lift = {
                let pen = pen.clone();
                move || {
                    pen(WM_POINTERUP, false);
                    pen(WM_POINTERDOWN, true);
                    pen(WM_POINTERUP, false);
                    pen(WM_POINTERLEAVE, false);
                    Some(PauseEnd::Resume)
                }
            };
            window
                .update(cx, |_, window, _| {
                    let (heard, pause_on_down, lift) =
                        (heard.clone(), pause_on_down.clone(), lift.clone());
                    window.set_vn_input_tap(Some(Rc::new(move |event, window, _| {
                        let id = window.vn_pen().map(|pen| pen.pointer_id);
                        match event {
                            Some(PlatformInput::MouseDown(_)) => {
                                heard.borrow_mut().push(("down", 1, id));
                                if pause_on_down.get() {
                                    pause(lift.clone());
                                }
                            }
                            Some(PlatformInput::MouseUp(up)) => {
                                heard.borrow_mut().push(("up", up.click_count, id))
                            }
                            Some(PlatformInput::MouseExited(_)) => {
                                heard.borrow_mut().push(("exited", 0, id))
                            }
                            _ => {}
                        }
                    })));
                })
                .unwrap();
            let all = [
                ("down", 1, Some(7)),
                ("up", 0, Some(7)),
                ("exited", 0, Some(7)),
            ];

            pen(WM_POINTERDOWN, true);
            assert_eq!(*heard.borrow(), all[..1]);
            until(cx, || heard.borrow().len() == 3).await;
            assert_eq!(*heard.borrow(), all);

            pause_on_down.set(false);
            heard.borrow_mut().clear();
            pen(WM_POINTERDOWN, true);
            cx.update(|_| pause(lift));
            until(cx, || heard.borrow().len() == 3).await;
            assert_eq!(*heard.borrow(), all);
        });
    }

    #[test]
    fn a_drop_during_a_pause_is_refused_and_leaves_the_app() {
        with_window(async |window, inner, cx| {
            let heard = Rc::new(RefCell::new(Vec::new()));
            let pauses = Rc::new(Cell::new(0));
            let handler = Rc::new(WindowsDragDropHandler(inner, Default::default()));
            let offer = || DragOffer {
                allowed: 1,
                ..Default::default()
            };
            let position = point(px(1.), px(1.));
            let drop_it = {
                let handler = handler.clone();
                move || {
                    let done = handler.dispatch(FileDropEvent::Submit { position }, offer());
                    assert_eq!(done, DropOperation::None);
                    Some(PauseEnd::Resume)
                }
            };
            window
                .update(cx, |_, window, _| {
                    let (heard, pauses, drop_it) = (heard.clone(), pauses.clone(), drop_it.clone());
                    window.set_vn_input_tap(Some(Rc::new(move |event, _, _| match event {
                        Some(PlatformInput::FileDrop(FileDropEvent::Pending { .. })) => {
                            pause(drop_it.clone());
                            pauses.set(pauses.get() + 1);
                        }
                        Some(PlatformInput::FileDrop(FileDropEvent::Exited)) => {
                            heard.borrow_mut().push("left")
                        }
                        Some(PlatformInput::FileDrop(FileDropEvent::Submit { .. })) => {
                            heard.borrow_mut().push("dropped")
                        }
                        _ => {}
                    })));
                })
                .unwrap();

            cx.update(|_| pause(drop_it));
            until(cx, || heard.borrow().len() == 1).await;
            handler.dispatch(FileDropEvent::Pending { position }, offer());
            assert_eq!(pauses.get(), 1);
            until(cx, || heard.borrow().len() == 2).await;
            assert_eq!(*heard.borrow(), ["left", "left"]);
        });
    }

    #[test]
    fn a_command_ends_a_pause_under_an_open_menu() {
        /// Opens a menu as a tray icon does, inside the pause's own loop.
        unsafe extern "system" fn open_menu(hwnd: HWND, _: u32, timer: usize, _: u32) {
            // SAFETY: a window of this thread, and a menu that is gone after the call.
            unsafe {
                KillTimer(Some(hwnd), timer).unwrap();
                let menu = CreatePopupMenu().unwrap();
                AppendMenuW(menu, MF_STRING, 1, w!("Item")).unwrap();
                _ = TrackPopupMenu(menu, TPM_NOANIMATION, 0, 0, None, hwnd, None);
                DestroyMenu(menu).unwrap();
            }
        }
        fn menu_open() -> bool {
            let mut info = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: a sized struct.
            unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut info) }.unwrap();
            info.flags.contains(GUI_INMENUMODE)
        }

        with_window(async |_, inner, cx| {
            cx.update(|_| {
                // SAFETY: a window of this thread.
                unsafe { SetTimer(Some(inner.hwnd), 77, 10, Some(open_menu)) };
                let waker = waker().unwrap();
                let (_ended, end) = mpsc::channel::<()>();
                std::thread::spawn(move || {
                    while end.recv_timeout(Duration::from_millis(20))
                        == Err(RecvTimeoutError::Timeout)
                    {
                        waker.wake();
                    }
                });
                let end = pause(|| menu_open().then_some(PauseEnd::Resume));
                assert_eq!(end, PauseEnd::Resume);
                assert!(!menu_open());
            });
        });
    }

    #[test]
    fn a_command_from_another_thread_ends_the_pause() {
        with_window(async |_, _, cx| {
            cx.update(|_| {
                let waker = waker().unwrap();
                let mut asked = 0;
                let end = pause(move || {
                    asked += 1;
                    if asked == 1 {
                        let waker = waker.clone();
                        std::thread::spawn(move || waker.wake());
                    }
                    (asked == 2).then_some(PauseEnd::Resume)
                });
                assert_eq!(end, PauseEnd::Resume);
            });
        });
    }

    #[test]
    fn a_quit_ends_the_pause_and_then_the_app() {
        let app = Application::new_inaccessible(Rc::new(WindowsPlatform::new(false).unwrap()));
        let ends = Rc::new(RefCell::new(Vec::new()));
        let result = ends.clone();
        app.run(move |cx| {
            cx.spawn(async move |cx| {
                cx.update(|cx| {
                    // SAFETY: always safe to call.
                    unsafe { PostQuitMessage(0) };
                    ends.borrow_mut().push(pause(|| None));
                    ends.borrow_mut().push(pause(|| None));
                    _ = cx;
                });
            })
            .detach();
        });
        assert_eq!(*result.borrow(), [PauseEnd::Quit, PauseEnd::Quit]);
    }
}
