//! The displays, for `window.getScreenDetails()`: each one's rectangle and work area in the
//! coordinates of `appWindow.getBounds()`, its pixel ratio, name and kind.

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// Stable while the display is connected: the GDI device name, or the CoreGraphics display id.
    pub key: String,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
    pub avail_left: f64,
    pub avail_top: f64,
    pub avail_width: f64,
    pub avail_height: f64,
    pub scale: f64,
    pub label: String,
    pub primary: bool,
    pub internal: bool,
    pub hdr_capable: Option<bool>,
}

#[cfg(target_os = "windows")]
pub use win::{current, list};

#[cfg(target_os = "macos")]
pub use mac::list;

#[cfg(target_os = "windows")]
mod win {
    use std::collections::HashMap;

    use windows::Win32::Devices::Display::{
        DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
        DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
    };
    use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
        MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    use super::Screen;

    const MONITORINFOF_PRIMARY: u32 = 1;

    fn wide(s: &[u16]) -> String {
        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        String::from_utf16_lossy(&s[..end])
    }

    fn info(m: HMONITOR) -> Option<MONITORINFOEXW> {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a MONITORINFOEXW with its size set, which GetMonitorInfoW accepts as a MONITORINFO.
        unsafe { GetMonitorInfoW(m, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }
            .as_bool()
            .then_some(info)
    }

    #[derive(Default)]
    struct Target {
        label: String,
        internal: bool,
        hdr_capable: Option<bool>,
    }

    fn targets() -> HashMap<String, Target> {
        let mut out = HashMap::new();
        let (mut np, mut nm) = (0u32, 0u32);
        // SAFETY: the buffers are sized by GetDisplayConfigBufferSizes and the counts updated in place.
        unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS
            {
                return out;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
            if QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut np,
                paths.as_mut_ptr(),
                &mut nm,
                modes.as_mut_ptr(),
                None,
            ) != ERROR_SUCCESS
            {
                return out;
            }
            paths.truncate(np as usize);
            for p in &paths {
                let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                source.header.size = std::mem::size_of_val(&source) as u32;
                source.header.adapterId = p.sourceInfo.adapterId;
                source.header.id = p.sourceInfo.id;
                if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                    continue;
                }
                let adapter = p.targetInfo.adapterId;
                let mut info = Target {
                    hdr_capable: sk_windows::display::hdr(
                        adapter.LowPart,
                        adapter.HighPart,
                        p.targetInfo.id,
                    )
                    .map(|h| h.capable),
                    ..Default::default()
                };
                let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                target.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                target.header.size = std::mem::size_of_val(&target) as u32;
                target.header.adapterId = p.targetInfo.adapterId;
                target.header.id = p.targetInfo.id;
                if DisplayConfigGetDeviceInfo(&mut target.header) == 0 {
                    let tech = target.outputTechnology;
                    info.internal = tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                        || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                        || tech == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED;
                    info.label = wide(&target.monitorFriendlyDeviceName);
                }
                out.entry(wide(&source.viewGdiDeviceName)).or_insert(info);
            }
        }
        out
    }

    /// Every display, in physical pixels divided by `scale` (the window's), as `getBounds()` is.
    pub fn list(scale: f64) -> Vec<Screen> {
        unsafe extern "system" fn each(
            m: HMONITOR,
            _: HDC,
            _: *mut RECT,
            data: LPARAM,
        ) -> windows::core::BOOL {
            // SAFETY: `data` is the Vec passed to EnumDisplayMonitors below, alive for the call.
            unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) }.push(m);
            true.into()
        }
        let mut monitors: Vec<HMONITOR> = Vec::new();
        // SAFETY: the callback only pushes into `monitors`, which outlives the call.
        let _ = unsafe {
            EnumDisplayMonitors(
                None,
                None,
                Some(each),
                LPARAM(&mut monitors as *mut Vec<HMONITOR> as isize),
            )
        };
        let mut targets = targets();
        let scale = if scale > 0.0 { scale } else { 1.0 };
        let mut out: Vec<Screen> = monitors
            .into_iter()
            .filter_map(|m| {
                let i = info(m)?;
                let (r, w) = (i.monitorInfo.rcMonitor, i.monitorInfo.rcWork);
                let (mut dx, mut dy) = (0u32, 0u32);
                // SAFETY: plain query on a live monitor handle.
                let dpi = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }
                    .map_or(96, |_| dx.max(1));
                let key = wide(&i.szDevice);
                let target = targets.remove(&key).unwrap_or_default();
                let px = |v: i32| f64::from(v) / scale;
                Some(Screen {
                    left: px(r.left),
                    top: px(r.top),
                    width: px(r.right - r.left),
                    height: px(r.bottom - r.top),
                    avail_left: px(w.left),
                    avail_top: px(w.top),
                    avail_width: px(w.right - w.left),
                    avail_height: px(w.bottom - w.top),
                    scale: f64::from(dpi) / 96.0,
                    label: target.label,
                    primary: i.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    internal: target.internal,
                    hdr_capable: target.hdr_capable,
                    key,
                })
            })
            .collect();
        out.sort_by(|a, b| a.left.total_cmp(&b.left).then(a.top.total_cmp(&b.top)));
        out
    }

    /// The key of the display the window is on (the one it overlaps most).
    pub fn current(hwnd: isize) -> Option<String> {
        // SAFETY: MonitorFromWindow accepts any handle and falls back to the nearest monitor.
        let m = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
        info(m).map(|i| wide(&i.szDevice))
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::{NSNumber, NSString};

    use super::Screen;

    unsafe extern "C" {
        fn CGDisplayIsBuiltin(display: u32) -> i32;
    }

    /// Every display in points, top-left origin at the primary display's corner, as gpui's window bounds.
    pub fn list() -> Vec<Screen> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Vec::new();
        };
        let screens = NSScreen::screens(mtm);
        let Some(first) = screens.iter().next() else {
            return Vec::new();
        };
        let base = first.frame().size.height;
        let key = NSString::from_str("NSScreenNumber");
        let mut out: Vec<Screen> = screens
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (f, v) = (s.frame(), s.visibleFrame());
                let id = s
                    .deviceDescription()
                    .objectForKey(&key)
                    .and_then(|n| n.downcast::<NSNumber>().ok())
                    .map_or(0, |n| n.unsignedIntValue());
                Screen {
                    key: id.to_string(),
                    left: f.origin.x,
                    top: base - f.origin.y - f.size.height,
                    width: f.size.width,
                    height: f.size.height,
                    avail_left: v.origin.x,
                    avail_top: base - v.origin.y - v.size.height,
                    avail_width: v.size.width,
                    avail_height: v.size.height,
                    scale: s.backingScaleFactor(),
                    label: s.localizedName().to_string(),
                    primary: i == 0,
                    hdr_capable: Some(
                        s.maximumPotentialExtendedDynamicRangeColorComponentValue() > 1.0,
                    ),
                    // SAFETY: a plain CoreGraphics query; an unknown id answers false.
                    internal: id != 0 && unsafe { CGDisplayIsBuiltin(id) } != 0,
                }
            })
            .collect();
        out.sort_by(|a, b| a.left.total_cmp(&b.left).then(a.top.total_cmp(&b.top)));
        out
    }
}
