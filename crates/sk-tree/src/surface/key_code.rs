use std::fmt;

use keycode::KeyMappingCode;

macro_rules! key_codes {
    ($($name:ident)*) => {
        /// A physical key, named as the DOM's `KeyboardEvent.code` names it, whatever the layout.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum KeyCode {
            /// The system reported no known position.
            Unidentified,
            $($name,)*
        }

        impl KeyCode {
            /// The DOM's `code` string.
            pub const fn as_str(self) -> &'static str {
                match self {
                    Self::Unidentified => "Unidentified",
                    $(Self::$name => stringify!($name),)*
                }
            }

            pub(super) fn of(code: Option<KeyMappingCode>) -> Self {
                match code {
                    None => Self::Unidentified,
                    $(Some(KeyMappingCode::$name) => Self::$name,)*
                }
            }
        }
    };
}

key_codes! {
    KeyA KeyB KeyC KeyD KeyE KeyF KeyG KeyH KeyI KeyJ KeyK KeyL KeyM KeyN KeyO KeyP KeyQ KeyR KeyS
    KeyT KeyU KeyV KeyW KeyX KeyY KeyZ
    Digit0 Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9
    Backquote Minus Equal BracketLeft BracketRight Backslash Semicolon Quote Comma Period Slash
    IntlBackslash IntlHash IntlRo IntlYen
    Enter Escape Backspace Tab Space CapsLock ContextMenu
    ShiftLeft ShiftRight ControlLeft ControlRight AltLeft AltRight MetaLeft MetaRight
    ArrowUp ArrowDown ArrowLeft ArrowRight Home End PageUp PageDown Insert Delete
    F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24
    PrintScreen ScrollLock Pause NumLock
    Numpad0 Numpad1 Numpad2 Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8 Numpad9
    NumpadAdd NumpadSubtract NumpadMultiply NumpadDivide NumpadDecimal NumpadComma NumpadEnter
    NumpadEqual NumpadBackspace NumpadClear NumpadClearEntry NumpadParenLeft NumpadParenRight
    NumpadMemoryAdd NumpadMemoryClear NumpadMemoryRecall NumpadMemoryStore NumpadMemorySubtract
    Convert NonConvert KanaMode Lang1 Lang2 Lang3 Lang4 Lang5
    Fn FnLock Hyper Super Turbo Resume Suspend
    Abort Again Copy Cut Find Help Open Paste Props Select Undo
    AudioVolumeDown AudioVolumeMute AudioVolumeUp BrightnessDown BrightnessUp
    MediaFastForward MediaPlay MediaPlayPause MediaRecord MediaRewind MediaSelect
    MediaStop MediaTrackNext MediaTrackPrevious
    BrowserBack BrowserFavorites BrowserForward BrowserHome BrowserRefresh BrowserSearch BrowserStop
    LaunchApp1 LaunchApp2 LaunchAssistant LaunchControlPanel LaunchMail LaunchScreenSaver
    MailForward MailReply MailSend
    DisplayToggleIntExt Eject KeyboardLayoutSelect Power SelectTask ShowAllWindows Sleep WakeUp
    ZoomToggle
}

impl fmt::Display for KeyCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
