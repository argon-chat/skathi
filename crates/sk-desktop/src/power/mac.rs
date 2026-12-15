use std::ffi::c_void;
use std::sync::Mutex;

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

use super::{HoldError, Level};

pub(super) struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: NSProcessInfo accepts its opaque activity token on any thread.
unsafe impl Send for Activity {}

pub(super) fn request(level: Level, reason: &str) -> Result<Activity, HoldError> {
    autoreleasepool(|_| {
        let mut options = NSActivityOptions::UserInitiated;
        if level == Level::Display {
            options |= NSActivityOptions::IdleDisplaySleepDisabled;
        }
        Ok(Activity(
            NSProcessInfo::processInfo()
                .beginActivityWithOptions_reason(options, &NSString::from_str(reason)),
        ))
    })
}

impl Drop for Activity {
    fn drop(&mut self) {
        autoreleasepool(|_| {
            // SAFETY: this token came from beginActivity and ends exactly once.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
        });
    }
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: *const c_void,
        level: u32,
        name: *const c_void,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

const ASSERTION_LEVEL_ON: u32 = 255;

static HELD: Mutex<Option<u32>> = Mutex::new(None);

pub fn hold_screen(on: bool) -> bool {
    let mut held = HELD.lock().unwrap_or_else(|p| p.into_inner());
    if on == held.is_some() {
        return true;
    }
    if let Some(id) = held.take() {
        // SAFETY: `id` is the assertion created below, released once.
        unsafe { IOPMAssertionRelease(id) };
        return true;
    }
    // NSString is toll-free bridged with CFString.
    let kind = NSString::from_str("PreventUserIdleDisplaySleep");
    let name = NSString::from_str("Screen Wake Lock");
    let mut id = 0u32;
    // SAFETY: both strings outlive the call, which copies what it keeps.
    let r = unsafe {
        IOPMAssertionCreateWithName(
            Retained::as_ptr(&kind).cast(),
            ASSERTION_LEVEL_ON,
            Retained::as_ptr(&name).cast(),
            &mut id,
        )
    };
    if r != 0 {
        return false;
    }
    *held = Some(id);
    true
}

#[cfg(test)]
mod tests {
    use crate::power::{hold, Level, Owner};
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSDictionary, NSNumber};

    type Assertions = NSDictionary<NSNumber, NSArray>;
    unsafe extern "C" {
        fn IOPMCopyAssertionsByProcess(assertions: *mut *mut Assertions) -> i32;
    }

    fn listed(reason: &str) -> bool {
        let mut map = std::ptr::null_mut();
        // SAFETY: Copy returns a retained CFDictionary, toll-free bridged to NSDictionary.
        let assertions = unsafe {
            assert_eq!(IOPMCopyAssertionsByProcess(&mut map), 0);
            Retained::from_raw(map).unwrap()
        };
        let pid = NSNumber::numberWithInt(std::process::id() as i32);
        assertions
            .objectForKey(&pid)
            .is_some_and(|list| list.description().to_string().contains(reason))
    }

    #[test]
    fn activity_ends_with_the_hold() {
        let reason = "SkathiBackgroundExport";
        let request = hold(Level::System, reason, Owner::Page).unwrap();
        let check = |expected| {
            for _ in 0..50 {
                if listed(reason) == expected {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert_eq!(listed(reason), expected);
        };
        check(true);
        drop(request);
        check(false);
    }

    #[test]
    fn the_assertion_is_taken_once_and_dropped() {
        assert!(super::hold_screen(true));
        assert!(super::hold_screen(true));
        assert!(super::HELD.lock().unwrap().is_some());
        assert!(super::hold_screen(false));
        assert!(super::HELD.lock().unwrap().is_none());
    }
}
