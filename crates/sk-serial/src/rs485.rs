//! RS-485 as Linux's `struct serial_rs485` has it, and what a driver took of what was asked.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use crate::settings::Rs485;
use crate::{Code, Error};

/// <linux/serial.h>
pub(crate) const ENABLED: u32 = 1 << 0;
pub(crate) const RTS_ON_SEND: u32 = 1 << 1;
pub(crate) const RTS_AFTER_SEND: u32 = 1 << 2;
pub(crate) const RX_DURING_TX: u32 = 1 << 4;
pub(crate) const TERMINATE_BUS: u32 = 1 << 5;
const MODE_RS422: u32 = 1 << 9;

/// `struct serial_rs485`: 32 bytes, the rest of it padding or addressing this crate leaves alone.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Raw {
    pub flags: u32,
    pub delay_rts_before_send: u32,
    pub delay_rts_after_send: u32,
    pub rest: [u32; 5],
}

const _: () = assert!(size_of::<Raw>() == 32);

const OURS: u32 = ENABLED | RTS_ON_SEND | RTS_AFTER_SEND | RX_DURING_TX | TERMINATE_BUS;

/// `now` changed to ask for `want`, or for RS-485 off with `None`; what else `now` holds stays.
pub(crate) fn wanted(now: &Raw, want: Option<&Rs485>) -> Raw {
    let Some(r) = want else {
        return Raw {
            flags: now.flags & !ENABLED,
            ..*now
        };
    };
    let mut flags = (now.flags & !(OURS | MODE_RS422)) | ENABLED;
    flags |= if r.rts_on_send {
        RTS_ON_SEND
    } else {
        RTS_AFTER_SEND
    };
    if r.receive_own {
        flags |= RX_DURING_TX;
    }
    if r.termination {
        flags |= TERMINATE_BUS;
    }
    Raw {
        flags,
        delay_rts_before_send: r.delay_before_send,
        delay_rts_after_send: r.delay_after_send,
        rest: now.rest,
    }
}

/// What the port has, as the app would have asked for it; `None` when RS-485 is off, or in
/// RS-422 mode, where the driver does not switch RTS around frames.
pub(crate) fn found(raw: &Raw) -> Option<Rs485> {
    let on = |bits: u32| raw.flags & bits != 0;
    (on(ENABLED) && !on(MODE_RS422)).then(|| Rs485 {
        rts_on_send: on(RTS_ON_SEND) || !on(RTS_AFTER_SEND),
        delay_before_send: raw.delay_rts_before_send,
        delay_after_send: raw.delay_rts_after_send,
        receive_own: on(RX_DURING_TX),
        termination: on(TERMINATE_BUS),
    })
}

/// The option of `want` the driver did not take, as the app names it; `None` when it took all.
pub(crate) fn refused(want: &Raw, got: &Raw) -> Option<&'static str> {
    let differs = |bits: u32| (want.flags ^ got.flags) & bits != 0;
    if differs(ENABLED) {
        return Some("rs485");
    }
    if want.flags & ENABLED == 0 {
        return None;
    }
    if differs(RTS_ON_SEND | RTS_AFTER_SEND) {
        return Some("rs485.rtsOnSend");
    }
    if differs(RX_DURING_TX) {
        return Some("rs485.receiveOwn");
    }
    if differs(TERMINATE_BUS) {
        return Some("rs485.termination");
    }
    if want.delay_rts_before_send != got.delay_rts_before_send {
        return Some("rs485.delayBeforeSend");
    }
    if want.delay_rts_after_send != got.delay_rts_after_send {
        return Some("rs485.delayAfterSend");
    }
    None
}

const ADVICE: &str = "a USB RS-485 adapter switches direction itself and needs no rs485";

/// A port, or a platform, without direction control of its own.
pub(crate) fn unsupported() -> Error {
    let what = if cfg!(target_os = "linux") {
        "this port's driver has no RS-485 direction control"
    } else {
        "only Linux drives RS-485 direction from the serial driver"
    };
    Error::new(Code::NotSupported, format!("{what}; {ADVICE}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_become_the_flags_and_delays_the_kernel_takes() {
        let addressed = 1 << 6;
        let before = Raw {
            flags: addressed | MODE_RS422,
            rest: [7, 0, 0, 0, 0],
            ..Default::default()
        };
        let on = wanted(&before, Some(&Rs485::default()));
        assert_eq!(on.flags, addressed | ENABLED | RTS_ON_SEND);
        assert_eq!(found(&on), Some(Rs485::default()));
        assert_eq!(found(&before), None);
        let rs422 = Raw {
            flags: ENABLED | RTS_ON_SEND | MODE_RS422,
            ..Default::default()
        };
        assert_eq!(found(&rs422), None);
        assert_eq!(on.rest, before.rest);

        let all = wanted(
            &before,
            Some(&Rs485 {
                rts_on_send: false,
                delay_before_send: 3,
                delay_after_send: 100,
                receive_own: true,
                termination: true,
            }),
        );
        assert_eq!(
            all.flags & OURS,
            ENABLED | RTS_AFTER_SEND | RX_DURING_TX | TERMINATE_BUS
        );
        assert_eq!(
            (all.delay_rts_before_send, all.delay_rts_after_send),
            (3, 100)
        );

        let off = wanted(&all, None);
        assert_eq!(off.flags & ENABLED, 0);
        assert_eq!(off.delay_rts_after_send, 100);
    }

    #[test]
    fn what_the_driver_dropped_is_named() {
        let want = wanted(
            &Raw::default(),
            Some(&Rs485 {
                rts_on_send: false,
                delay_before_send: 5,
                receive_own: true,
                termination: true,
                ..Rs485::default()
            }),
        );
        assert_eq!(refused(&want, &want), None);
        let without = |bits: u32| Raw {
            flags: want.flags & !bits,
            ..want
        };
        assert_eq!(
            refused(&want, &without(TERMINATE_BUS)),
            Some("rs485.termination")
        );
        assert_eq!(
            refused(&want, &without(RX_DURING_TX)),
            Some("rs485.receiveOwn")
        );
        let sanitized = Raw {
            flags: (want.flags & !RTS_AFTER_SEND) | RTS_ON_SEND,
            ..want
        };
        assert_eq!(refused(&want, &sanitized), Some("rs485.rtsOnSend"));
        assert_eq!(refused(&want, &without(ENABLED)), Some("rs485"));
        let no_delay = Raw {
            delay_rts_before_send: 0,
            ..want
        };
        assert_eq!(refused(&want, &no_delay), Some("rs485.delayBeforeSend"));

        let off = wanted(&want, None);
        assert_eq!(refused(&off, &Raw { flags: 0, ..off }), None);
        assert_eq!(refused(&off, &want), Some("rs485"));
    }
}
