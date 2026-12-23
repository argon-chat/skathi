---
title: "Surface input: keys and pointer for native code"
label: Surface input
description: Hear the keys, pointer and wheel of an sk-surface element in Rust, ahead of the page and with the system's timestamps, for a game, a remote desktop or an editor viewport.
section: Embedding
order: 6.2
since: "0.15"
---

A game, a remote desktop or an editor's viewport that draws into [`<sk-surface>`](/elements/sk-surface/) also needs what the user does there. `SurfaceHandle::on_input` hands the element's input to Rust directly, without a trip through JavaScript:

```rust
use skathi::{InputEvent, KeyCode};

let surface = host.surface("game");
let watch = surface.on_input(move |input| match &input.event {
    InputEvent::Key { down, code: KeyCode::KeyW, repeat: false, .. } => {
        queue.push(input.time_ns, Command::Forward(*down));
    }
    InputEvent::PointerDelta { dx, dy } => queue.push(input.time_ns, Command::Look(*dx, *dy)),
    _ => {}
});
```

It listens until the returned `InputWatch` is dropped. Keep it for as long as the program wants input; the callback itself may drop it.

The callback runs on the UI thread, in the order the window received the events, and before the page hears the same event. It must not block, because the whole UI waits for it: put the event in a queue for your own thread and return, and do the picking there. Several registrations on one surface each hear every event, in the order they were made.

The page still gets everything. Its listeners, shortcuts and accessibility work as they do without a callback, and `preventDefault()` in the page withholds nothing from Rust.

## Events

`InputEvent` may gain variants, so a `match` needs a `_` arm.

| Event           | When                                                                                      | Carries                                      |
| --------------- | ----------------------------------------------------------------------------------------- | -------------------------------------------- |
| `Key`           | a key goes down, repeats or comes up while the surface has the keyboard                   | `down`, `code`, `key`, `repeat`, `modifiers` |
| `PointerMove`   | the pointer moves over the element, or anywhere while the element has captured it         | `position`, `modifiers`                      |
| `PointerButton` | a button goes down on the element, or one that went down there comes up, wherever that is | `down`, `button`, `position`, `modifiers`    |
| `PointerDelta`  | the mouse moves while the pointer is locked to the element                                | `dx`, `dy`                                   |
| `Wheel`         | the wheel or a touchpad scrolls over the element, or anywhere while the pointer is locked | `dx`, `dy`, `unit`, `modifiers`              |
| `Focus`         | the surface gains or loses the keyboard                                                   | `gained`, `scope`                            |
| `PointerLock`   | the pointer is locked to the element or let go                                            | `granted`                                    |

- **`code` is the key's place on the keyboard**, `key` what it means in the current layout, as in the DOM's `KeyboardEvent`. Bind movement keys to `code`: `KeyCode::KeyW` is the same key on every layout. A key without a known place is `KeyCode::Unidentified`.
- **`button`** is numbered as in the DOM: 0 primary, 1 middle, 2 secondary, 3 back, 4 forward.
- **`position`** is in physical pixels from the top left corner of the element's content box, the same pixels as `info().width` and `height`. CSS transforms and scrolling are taken out of it: the same spot of the picture has the same position wherever the element is and however it is turned.
- **A finger** is the primary button: it presses where it lands and releases where it lifts, so a tap is a press and a release. Its moves in between are `PointerMove`, until it starts to scroll the page: that releases the button, and the rest of the gesture is not reported.
- **`dx` and `dy` of `Wheel`** are positive to the right and down. `WheelUnit::Line` counts lines, which a mouse wheel sends; `WheelUnit::Pixel` counts physical pixels, which a touchpad sends.
- **`scope`** says what changed: `FocusScope::Element` when focus moved inside the window, `FocusScope::Window` when the window was activated or deactivated.

A callback made while the surface already has focus or the pointer lock is told so first. It then gets a press for every key and button that is down at that moment, so its presses and releases balance too.

## Every press ends

A key or button that went down always comes up. When the element or its window loses focus, the pointer lock is released, or the element is removed, hidden with `display: none`, moved to another window or given another `name`, the callback first gets a release for everything still down, then `PointerLock { granted: false }` and `Focus { gained: false }` if it had them. When the user lets go of the key later, it is not reported again, so counting downs and ups always balances.

When only the pointer lock is released and the element keeps focus, the releases and `PointerLock { granted: false }` are sent, and keys pressed from then on arrive as before.

## Time

`time_ns` is when the system says the event happened, on the clock of `skathi::monotonic_ns()`. [Frame events](/embedding/native-frames/#the-clock) use the same clock, so the time from a key press to the frame that shows it is a subtraction. It never decreases from one event to the next.

Its resolution is the system's: a tick of 10 to 16 ms on Windows (finer for a pen), a millisecond on Wayland, and finer on macOS. An event without a time of its own, such as a change of focus, has the time Skathi noticed it.

## The frame on screen

A renderer is usually a frame or two ahead of the screen. To find out what the user clicked, look at the frame they saw, not at the latest one. `shown_frame` is its id, the same number `present` returned:

```rust
// The renderer, with each frame:
let frame = surface.present_d3d12(texture, state, Some((fence, value)))?.frame;
history.push(frame, camera.clone()); // the last 16 or so

// Your thread, with an event from the queue:
if let Some(camera) = input.shown_frame.and_then(|frame| history.get(frame)) {
    select(pick(camera, position));
}
```

It is `None` while no frame of the surface has been shown, and after `clear()` until the next one is. When a surface is in several windows, it is the frame in the window that got the event.

It is the newest frame that was on screen at `time_ns`, so it is as exact as that time and the system's word on when frames were shown:

- An event close to a frame change can name the frame next to the right one. On Windows the time of a mouse or key event is only good to 10 to 16 ms, about one frame at 60 Hz.
- The system confirms a frame a few refreshes after it was shown. For the newest ones Skathi goes by how long the last confirmed frame took, so it can be a frame off, or a few on a slow machine with an uneven frame rate. Such a frame may also be reported later as `Dropped` by [`on_frame`](/embedding/native-frames/#knowing-when-a-frame-is-on-screen).
- In the first few refreshes after the first `on_input`, a frame that was already on its way may not be named yet.
- On Linux the time a frame is shown is always an estimate.

Skathi follows a surface's frames only while something listens with `on_input` or `on_frame`.

## What is merged

Skathi passes on every event it gets from the system, one call each, and doesn't gather them into frames. Buttons, keys and the wheel are never merged. Pointer moves can be: Windows and macOS keep only the latest position while the UI thread is busy, and a move that ends at the same spot is not reported. `PointerDelta` is one per report of the mouse, so nothing of the motion is lost.

## Mouse look

Lock the pointer from the page with [`requestPointerLock()`](/web-platform/pointer-lock/) on the element, in a click handler:

```ts
surface.addEventListener("click", () => surface.requestPointerLock());
```

While it is locked, `PointerMove` stops and every report of the mouse arrives as a `PointerDelta`. The motion is not gathered into frames and does not stop at the edge of the screen. It is what the device measured, without the system's pointer acceleration; where the system has only the cursor's motion, as with a tablet or a remote session, it is that, in physical pixels.

Escape, a loss of focus or `document.exitPointerLock()` ends the lock, and the callback hears `PointerLock { granted: false }`. Wayland windows have no pointer lock.

## Focus

A press on `<sk-surface>` focuses it, and it then gets the keys. [The element's page](/elements/sk-surface/#input-and-focus) shows how to put it in the Tab order or keep presses from moving focus.

Text input and input methods are not part of `on_input`: a `Key` tells which key was pressed, not what text was typed. Use an `<input>` in the page for text.
