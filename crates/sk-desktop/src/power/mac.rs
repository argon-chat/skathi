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

#[cfg(test)]
mod tests {
    use crate::power::{hold, Level, Owner};
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSDictionary, NSNumber};

    type Assertions = NSDictionary<NSNumber, NSArray>;
    #[link(name = "IOKit", kind = "framework")]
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
}
