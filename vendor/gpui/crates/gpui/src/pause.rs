//! A debugger's pause of the app's thread. The platform runs a native loop inside the call that
//! paused, so the windows stay alive while gpui's own work waits for the resume.

use std::{
    cell::{Cell, RefCell},
    marker::PhantomData,
    rc::Rc,
};

use crate::AsyncApp;

/// Why a pause ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseEnd {
    /// The bar's Resume button, or a command.
    Resume,
    /// The bar's Step button, or a command.
    Step,
    /// No debugger is left to end the pause.
    Disconnect,
    /// A window was asked to close; its close handler runs after the resume.
    Close,
    /// The app was asked to quit, which it does after the resume.
    Quit,
}

/// Why the app could not be paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseError {
    /// This platform, or a headless app, has no pause loop.
    Unsupported,
    /// Only the thread that runs the app can be paused.
    WrongThread,
    /// The app is paused already.
    AlreadyPaused,
}

impl std::fmt::Display for PauseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "this app cannot be paused on this platform",
            Self::WrongThread => "only the thread that runs the app can be paused",
            Self::AlreadyPaused => "the app is paused already",
        })
    }
}

impl std::error::Error for PauseError {}

/// Answers the commands that wait, and ends the pause by returning why.
pub type PauseCommands = Box<dyn FnMut() -> Option<PauseEnd>>;

thread_local! {
    static SUSPENDED: Cell<bool> = const { Cell::new(false) };
    static END: Cell<Option<PauseEnd>> = const { Cell::new(None) };
    static WAKE: Cell<Option<fn()>> = const { Cell::new(None) };
    static QUITTING: Cell<bool> = const { Cell::new(false) };
    static CLOSES_HELD: Cell<usize> = const { Cell::new(0) };
}

/// Whether a pause holds this thread's foreground work.
#[inline]
pub fn suspended() -> bool {
    SUSPENDED.get()
}

/// Ends the running pause, or does nothing without one. A quit outranks every other end.
pub fn request_end(end: PauseEnd) {
    if !suspended() {
        return;
    }
    if end == PauseEnd::Quit {
        QUITTING.set(true);
    }
    if end == PauseEnd::Quit || END.get().is_none() {
        END.set(Some(end));
    }
    if let Some(wake) = WAKE.get() {
        wake();
    }
}

/// The suspended state, for as long as a platform's pause loop runs.
pub struct Suspension(PhantomData<Rc<()>>);

impl Suspension {
    /// Suspends foreground work. `wake` makes the platform's loop look at [`Self::ended`] again.
    /// A close or quit that still waits for an earlier resume has ended this pause already.
    pub fn begin(wake: fn()) -> Result<Self, PauseError> {
        if SUSPENDED.replace(true) {
            return Err(PauseError::AlreadyPaused);
        }
        WAKE.set(Some(wake));
        END.set(if QUITTING.get() {
            Some(PauseEnd::Quit)
        } else {
            (CLOSES_HELD.get() > 0).then_some(PauseEnd::Close)
        });
        Ok(Self(PhantomData))
    }

    /// What ended the pause, once something has.
    pub fn ended(&self) -> Option<PauseEnd> {
        END.get()
    }
}

impl Drop for Suspension {
    fn drop(&mut self) {
        WAKE.set(None);
        SUSPENDED.set(false);
    }
}

/// The command callback, which a nested native loop can ask for while it is on the stack.
pub struct PauseMailbox {
    commands: RefCell<PauseCommands>,
    asked_again: Cell<bool>,
}

impl PauseMailbox {
    /// A mailbox for one pause.
    pub fn new(commands: PauseCommands) -> Self {
        Self {
            commands: RefCell::new(commands),
            asked_again: Cell::new(false),
        }
    }

    /// Lets the callback answer what waits. Once the pause has ended, that is left to the running app,
    /// though the native loop can still be on its way out.
    pub fn answer(&self) {
        let Ok(mut commands) = self.commands.try_borrow_mut() else {
            self.asked_again.set(true);
            return;
        };
        while !(suspended() && END.get().is_some()) {
            self.asked_again.set(false);
            if let Some(end) = commands() {
                request_end(end);
                return;
            }
            if !self.asked_again.get() {
                return;
            }
        }
    }
}

/// Runs a platform notice now, or as a foreground task after the resume.
pub(crate) fn deliver(cx: &AsyncApp, notice: impl FnOnce(&mut AsyncApp) + 'static) {
    if suspended() {
        after_resume(cx, notice);
    } else {
        notice(&mut cx.clone());
    }
}

pub(crate) fn after_resume(cx: &AsyncApp, task: impl FnOnce(&mut AsyncApp) + 'static) {
    let mut cx = cx.clone();
    cx.foreground_executor()
        .clone()
        .spawn(async move {
            // The update that paused can still be on the stack, under a native loop of its own.
            if cx.available().await {
                task(&mut cx);
            }
        })
        .detach();
}

/// Holds a window's close request while the app is paused, and any further one until the first was
/// asked. Returns whether it did.
pub(crate) fn hold_close(
    cx: &AsyncApp,
    held: &Rc<Cell<bool>>,
    ask: impl FnOnce(&mut AsyncApp) + 'static,
) -> bool {
    struct Held(Rc<Cell<bool>>);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.set(false);
            CLOSES_HELD.set(CLOSES_HELD.get() - 1);
        }
    }

    if !suspended() && !held.get() {
        return false;
    }
    request_end(PauseEnd::Close);
    if !held.replace(true) {
        CLOSES_HELD.set(CLOSES_HELD.get() + 1);
        let held = Held(held.clone());
        after_resume(cx, move |cx| {
            drop(held);
            ask(cx);
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DragOffer, EmptyView, FileDropEvent, MouseButton, MouseDownEvent, MouseExitEvent,
        MouseUpEvent, PenAction, PenEvent, PenInput, PlatformInput, RequestFrameOptions,
        TestAppContext, point, px,
    };

    fn suspend() -> Suspension {
        Suspension::begin(|| {}).unwrap()
    }

    #[test]
    fn a_pause_does_not_nest_and_ends_with_its_guard() {
        assert!(!suspended());
        let pause = suspend();
        assert_eq!(
            Suspension::begin(|| {}).err(),
            Some(PauseError::AlreadyPaused)
        );
        assert!(suspended());
        assert_eq!(pause.ended(), None);
        request_end(PauseEnd::Step);
        request_end(PauseEnd::Resume);
        assert_eq!(pause.ended(), Some(PauseEnd::Step));
        drop(pause);
        assert!(!suspended());
        assert_eq!(suspend().ended(), None);
    }

    #[test]
    fn a_quit_outranks_other_ends_and_ends_every_later_pause() {
        let pause = suspend();
        request_end(PauseEnd::Resume);
        request_end(PauseEnd::Quit);
        assert_eq!(pause.ended(), Some(PauseEnd::Quit));
        drop(pause);
        assert_eq!(suspend().ended(), Some(PauseEnd::Quit));
    }

    #[test]
    fn a_command_that_arrives_while_one_is_answered_is_answered_after_it() {
        thread_local!(static BOX: RefCell<Option<Rc<PauseMailbox>>> = const { RefCell::new(None) });
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        let mailbox = Rc::new(PauseMailbox::new(Box::new(move || {
            count.set(count.get() + 1);
            if count.get() == 1 {
                BOX.with_borrow(|mailbox| mailbox.as_ref().unwrap().answer());
                assert_eq!(count.get(), 1);
            }
            None
        })));
        BOX.set(Some(mailbox.clone()));
        mailbox.answer();
        BOX.set(None);
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn a_command_that_arrives_after_the_end_is_not_answered_by_the_pause() {
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        let mailbox = PauseMailbox::new(Box::new(move || {
            count.set(count.get() + 1);
            (count.get() == 2).then_some(PauseEnd::Resume)
        }));
        let _pause = suspend();
        for _ in 0..4 {
            mailbox.answer();
        }
        assert_eq!(calls.get(), 2);
    }

    #[crate::test]
    fn a_frame_turn_leaves_tasks_queued_during_a_pause(cx: &mut TestAppContext) {
        let _ = cx;
        let polls = Cell::new(0);
        let turn = || {
            crate::queue::run_foreground_turn(|| {
                polls.set(polls.get() + 1);
                None
            })
        };
        let pause = suspend();
        turn();
        assert_eq!(polls.get(), 0);
        drop(pause);
        turn();
        assert_eq!(polls.get(), 1);
    }

    #[crate::test]
    fn a_notice_waits_for_the_update_that_paused(cx: &mut TestAppContext) {
        let async_cx = cx.to_async();
        let seen = Rc::new(Cell::new(0));
        let notice = |seen: &Rc<Cell<u32>>| {
            let seen = seen.clone();
            move |cx: &mut AsyncApp| cx.update(|_| seen.set(seen.get() + 1))
        };

        deliver(&async_cx, notice(&seen));
        assert_eq!(seen.get(), 1);

        cx.update(|_| {
            let pause = suspend();
            deliver(&async_cx, notice(&seen));
            deliver(&async_cx, notice(&seen));
            drop(pause);
            assert_eq!(seen.get(), 1);
        });
        cx.run_until_parked();
        assert_eq!(seen.get(), 3);
    }

    #[crate::test]
    fn a_close_asked_for_twice_runs_the_handler_once_after_the_resume(cx: &mut TestAppContext) {
        let asked = Rc::new(Cell::new(0));
        let window = cx.add_window(|_, _| EmptyView);
        let count = asked.clone();
        window
            .update(cx, |_, window, cx| {
                window.on_window_should_close(cx, move |_, _| {
                    count.set(count.get() + 1);
                    false
                })
            })
            .unwrap();
        let mut handler = cx
            .test_window(window.into())
            .0
            .lock()
            .should_close_handler
            .take();
        let close = handler.as_mut().unwrap();

        cx.update(|_| {
            let pause = suspend();
            assert!(!close());
            assert!(!close());
            assert_eq!(pause.ended(), Some(PauseEnd::Close));
            drop(pause);
            assert_eq!(
                suspend().ended(),
                Some(PauseEnd::Close),
                "a pause before the handler ran would trap the close"
            );
            assert_eq!(asked.get(), 0);
        });
        assert!(!close(), "asked again before the held one ran");
        cx.run_until_parked();
        assert_eq!(asked.get(), 1);
        assert_eq!(suspend().ended(), None);

        close();
        assert_eq!(asked.get(), 2);
    }

    #[crate::test]
    fn a_window_that_allows_the_close_is_removed_after_the_resume(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| EmptyView);
        let mut handler = cx
            .test_window(window.into())
            .0
            .lock()
            .should_close_handler
            .take();
        let close = handler.as_mut().unwrap();
        cx.update(|cx| {
            let pause = suspend();
            assert!(!close());
            drop(pause);
            assert_eq!(cx.windows().len(), 1);
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows().len()), 0);
    }

    #[crate::test]
    fn input_is_dropped_but_a_cancelled_press_is_released(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| EmptyView);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let tap = heard.clone();
        window
            .update(cx, |_, window, _| {
                window.set_vn_input_tap(Some(Rc::new(move |event, _, _| match event {
                    Some(PlatformInput::MouseDown(_)) => tap.borrow_mut().push("down"),
                    Some(PlatformInput::MouseUp(_)) => tap.borrow_mut().push("up"),
                    Some(PlatformInput::FileDrop(FileDropEvent::Exited)) => {
                        tap.borrow_mut().push("left the drop")
                    }
                    _ => {}
                })));
            })
            .unwrap();
        let mut test_window = cx.test_window(window.into());
        let logged = crate::support::LOGGED_ERRORS.get();
        let app = cx.app.clone();
        let update = app.borrow_mut();
        let pause = suspend();
        test_window.simulate_input(PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(1.), px(1.)),
            ..Default::default()
        }));
        test_window.simulate_input(PlatformInput::ExternalDrop(
            FileDropEvent::Submit {
                position: point(px(1.), px(1.)),
            },
            DragOffer::default(),
        ));
        test_window.simulate_hover_status_change(false);
        test_window.simulate_input(PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(1.), px(1.)),
            click_count: 0,
            ..Default::default()
        }));
        drop(pause);
        cx.run_until_parked();
        assert!(heard.borrow().is_empty());
        drop(update);
        cx.run_until_parked();
        let mut heard = heard.take();
        heard.sort_unstable();
        assert_eq!(heard, ["left the drop", "up"]);
        assert_eq!(crate::support::LOGGED_ERRORS.get(), logged);
    }

    #[crate::test]
    fn a_pen_and_a_drag_that_end_during_a_pause_end_for_the_app_after_it(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| EmptyView);
        let heard = Rc::new(RefCell::new(Vec::new()));
        let tap = heard.clone();
        window
            .update(cx, |_, window, _| {
                window.set_vn_input_tap(Some(Rc::new(move |event, _, _| {
                    tap.borrow_mut().push(match event {
                        Some(PlatformInput::MouseDown(_)) => "down",
                        Some(PlatformInput::MouseUp(_)) => "up",
                        Some(PlatformInput::MouseExited(_)) => "exited",
                        Some(PlatformInput::FileDrop(FileDropEvent::Ended)) => "drag ended",
                        _ => return,
                    })
                })));
            })
            .unwrap();
        let mut test_window = cx.test_window(window.into());
        let mut pen = |action, in_contact| {
            test_window.simulate_input(PlatformInput::Pen(PenEvent {
                action,
                pen: PenInput {
                    in_contact,
                    ..Default::default()
                },
            }))
        };
        let down = || PenAction::Down(MouseDownEvent::default());
        pen(down(), true);
        let pause = suspend();
        pen(PenAction::Up(MouseUpEvent::default()), false);
        pen(down(), true);
        pen(PenAction::Exited(MouseExitEvent::default()), false);
        for ended in [
            PlatformInput::FileDrop(FileDropEvent::Ended),
            PlatformInput::ExternalDrop(FileDropEvent::Ended, DragOffer::default()),
        ] {
            test_window.simulate_input(ended);
        }
        assert_eq!(*heard.borrow(), ["down"]);
        drop(pause);
        cx.run_until_parked();
        assert_eq!(
            *heard.borrow(),
            ["down", "up", "exited", "drag ended", "drag ended"]
        );
    }

    #[crate::test]
    fn the_cancelled_press_of_a_pen_is_released_as_the_pens(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| EmptyView);
        let mut test_window = cx.test_window(window.into());
        test_window.simulate_input(PlatformInput::Pen(PenEvent {
            action: PenAction::Down(MouseDownEvent::default()),
            pen: PenInput {
                pointer_id: 7,
                in_contact: true,
                ..Default::default()
            },
        }));
        let mut cancel_and_read = |cx: &mut TestAppContext| {
            test_window.simulate_input(PlatformInput::MouseUp(MouseUpEvent {
                click_count: 0,
                ..Default::default()
            }));
            window
                .update(cx, |_, window, _| {
                    window.vn_pen().map(|pen| (pen.pointer_id, pen.in_contact))
                })
                .unwrap()
        };
        assert_eq!(cancel_and_read(cx), Some((7, false)));
        assert_eq!(cancel_and_read(cx), None, "the mouse's own");
    }

    #[crate::test]
    fn a_frame_asked_for_during_a_pause_is_drawn_after_it(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, _| EmptyView);
        cx.run_until_parked();
        let ran = Rc::new(Cell::new(false));
        let done = ran.clone();
        window
            .update(cx, |_, window, _| {
                window.on_next_frame(move |_, _| done.set(true))
            })
            .unwrap();
        let test_window = cx.test_window(window.into());
        let pause = suspend();
        test_window.simulate_frame_request(RequestFrameOptions::default());
        assert!(!ran.get());
        drop(pause);
        test_window.simulate_frame_request(RequestFrameOptions::default());
        assert!(ran.get());
    }
}
