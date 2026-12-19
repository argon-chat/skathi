//! `mem` off Windows: the breakdown in `mem.rs` reads the process through
//! kernel32 and ntdll (working set, heap walk, thread stacks, the address
//! space), which have no port yet. The command answers rather than failing to
//! exist, so a tool that asks learns why the numbers are missing.

use gpui::{App, Window};

use sk_devtools_proto::memory as wire;

pub(crate) fn report(
    _gc: bool,
    _code: bool,
    _regions: bool,
    _window: &mut Window,
    _cx: &mut App,
) -> wire::Unsupported {
    wire::Unsupported {
        supported: false,
        reason:
            "the memory breakdown reads Windows process counters; it has no port to this OS yet"
                .into(),
    }
}
