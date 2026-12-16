use std::mem::size_of;
use std::sync::Mutex;

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired,
    PowerSetRequest,
};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessInformation, ProcessPowerThrottling, SetProcessInformation,
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, REASON_CONTEXT, REASON_CONTEXT_0,
};

use super::{HoldError, Level};

pub(super) struct Request {
    handle: HANDLE,
    _reason: Vec<u16>,
    level: Level,
}

// SAFETY: a power request handle is a kernel object handle, usable from any thread.
unsafe impl Send for Request {}

struct Override {
    previous: PROCESS_POWER_THROTTLING_STATE,
    applied: PROCESS_POWER_THROTTLING_STATE,
}

static THROTTLING: Mutex<(usize, Option<Override>)> = Mutex::new((0, None));

fn set_policy(policy: &PROCESS_POWER_THROTTLING_STATE) -> bool {
    // SAFETY: the current process handle is valid and the buffer matches the information class.
    unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::from_ref(policy).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .is_ok()
    }
}

fn managed() -> PROCESS_POWER_THROTTLING_STATE {
    PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    }
}

fn read_policy() -> Option<PROCESS_POWER_THROTTLING_STATE> {
    let mut previous = managed();
    // SAFETY: the buffer matches the class and is writable for the duration of the call.
    unsafe {
        GetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            std::ptr::from_mut(&mut previous).cast(),
            size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
    }
    .ok()
    .map(|_| previous)
}

fn opt_out() {
    let mut state = THROTTLING.lock().unwrap_or_else(|p| p.into_inner());
    state.0 += 1;
    if state.0 != 1 {
        return;
    }
    let snapshot = read_policy();
    let previous = snapshot.unwrap_or_else(managed);
    let mut policy = previous;
    let speed = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
    for mask in snapshot
        .map(|_| speed | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION)
        .into_iter()
        .chain([speed])
    {
        policy.ControlMask = previous.ControlMask | mask;
        policy.StateMask = previous.StateMask & !mask;
        if set_policy(&policy) {
            state.1 = Some(Override {
                previous,
                applied: policy,
            });
            break;
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // SAFETY: each set request is cleared once before closing its handle.
        unsafe {
            if self.level == Level::Display {
                let _ = PowerClearRequest(self.handle, PowerRequestDisplayRequired);
            }
            let _ = PowerClearRequest(self.handle, PowerRequestSystemRequired);
            let _ = CloseHandle(self.handle);
        }
        let mut state = THROTTLING.lock().unwrap_or_else(|p| p.into_inner());
        state.0 -= 1;
        if state.0 == 0 {
            if let Some(saved) = state.1.take() {
                if read_policy().is_none_or(|current| current == saved.applied) {
                    set_policy(&saved.previous);
                }
            }
        }
    }
}

pub(super) fn request(level: Level, reason: &str) -> Result<Request, HoldError> {
    let mut reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
    let ctx = REASON_CONTEXT {
        Version: POWER_REQUEST_CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(reason.as_mut_ptr()),
        },
    };
    // SAFETY: the UTF-16 allocation stays with the handle. Closing a failed request clears its sets.
    let handle = unsafe {
        let handle = PowerCreateRequest(&ctx).map_err(|_| HoldError::Refused)?;
        if PowerSetRequest(handle, PowerRequestSystemRequired).is_err()
            || (level == Level::Display
                && PowerSetRequest(handle, PowerRequestDisplayRequired).is_err())
        {
            let _ = CloseHandle(handle);
            return Err(HoldError::Refused);
        }
        handle
    };
    opt_out();
    Ok(Request {
        handle,
        _reason: reason,
        level,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn overlapping_holds_restore_the_previous_policy_in_either_order() {
        use super::{read_policy, request, Level, THROTTLING};
        let _lock = crate::power::TEST_LOCK.lock().unwrap();
        sk_runtime::testing::on_js_thread(|| {
            for (first, last) in [
                (Level::System, Level::Display),
                (Level::Display, Level::System),
            ] {
                let saved = read_policy().unwrap();
                let a = request(first, "Sync").unwrap();
                let b = request(last, "Presentation").unwrap();
                let applied = THROTTLING.lock().unwrap().1.as_ref().unwrap().applied;
                drop(a);
                assert_eq!(THROTTLING.lock().unwrap().0, 1);
                assert_eq!(read_policy().unwrap(), applied);
                drop(b);
                assert_eq!(read_policy().unwrap(), saved);
            }
        });
    }

    #[test]
    #[ignore = "powercfg requires elevation"]
    fn powercfg_lists_the_live_request() {
        use crate::power::{hold, Level, Owner};
        let reason = format!("SkathiExport{}", std::process::id());
        let listed = || {
            let output = std::process::Command::new("powercfg")
                .arg("/requests")
                .output()
                .unwrap();
            assert!(output.status.success());
            let bytes: Vec<_> = output.stdout.into_iter().filter(|&b| b != 0).collect();
            String::from_utf8_lossy(&bytes).matches(&reason).count()
        };
        let request = hold(Level::Display, &reason, Owner::Page).unwrap();
        assert!(listed() >= 2);
        drop(request);
        assert_eq!(listed(), 0);
    }
}
