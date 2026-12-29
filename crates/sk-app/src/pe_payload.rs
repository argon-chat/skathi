use std::sync::OnceLock;
pub(crate) fn embedded() -> Option<&'static [u8]> {
    use windows::core::{w, PCWSTR};
    use windows::Win32::System::LibraryLoader::{
        FindResourceW, LoadResource, LockResource, SizeofResource,
    };
    // RT_RCDATA is MAKEINTRESOURCE(10). (windows-rs files the constant under an
    // unrelated feature, so it is spelled out rather than pulled in.)
    const RT_RCDATA: PCWSTR = PCWSTR(10 as _);
    static BYTES: OnceLock<Option<&'static [u8]>> = OnceLock::new();
    *BYTES.get_or_init(|| unsafe {
        let res = FindResourceW(None, w!("SKPAYLOAD"), RT_RCDATA);
        if res.is_invalid() {
            return None;
        }
        let global = LoadResource(None, res).ok()?;
        let ptr = LockResource(global) as *const u8;
        let len = SizeofResource(None, res) as usize;
        if ptr.is_null() || len == 0 {
            return None;
        }
        // SAFETY: a resource of the main module is mapped for the life of the
        // process and never written; the module is never unloaded.
        Some(std::slice::from_raw_parts(ptr, len))
    })
}
