//! The driver Windows binds to each interface: a composite device has a child node per function,
//! named by the interface it starts at.

use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Child, CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_IDW, CM_Get_Sibling,
    CM_Locate_DevNodeW, CM_DRP_SERVICE, CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
};

fn utf16(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    let s = String::from_utf16_lossy(&units[..end]);
    (!s.trim().is_empty()).then(|| s.trim().to_string())
}

fn service(devinst: u32) -> Option<String> {
    let mut buf = [0u16; 128];
    let mut len = std::mem::size_of_val(&buf) as u32;
    // SAFETY: the buffer is passed with its length in bytes.
    let r = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            devinst,
            CM_DRP_SERVICE,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
            0,
        )
    };
    (r == CR_SUCCESS).then(|| utf16(&buf)).flatten()
}

fn device_id(devinst: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer is passed with its length.
    let r = unsafe { CM_Get_Device_IDW(devinst, buf.as_mut_ptr(), buf.len() as u32, 0) };
    (r == CR_SUCCESS).then(|| utf16(&buf)).flatten()
}

/// `MI_02` in `USB\VID_1209&PID_0001&MI_02\…`.
fn interface_of(id: &str) -> Option<u8> {
    let hardware = id.split('\\').nth(1)?;
    hardware.split('&').find_map(|part| {
        let mi = part.to_ascii_uppercase();
        u8::from_str_radix(mi.strip_prefix("MI_")?, 16).ok()
    })
}

fn children(devinst: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut child = 0u32;
    // SAFETY: out pointers.
    if unsafe { CM_Get_Child(&mut child, devinst, 0) } != CR_SUCCESS {
        return out;
    }
    loop {
        out.push(child);
        let mut next = 0u32;
        // SAFETY: an out pointer.
        if unsafe { CM_Get_Sibling(&mut next, child, 0) } != CR_SUCCESS {
            return out;
        }
        child = next;
    }
}

/// The driver of each interface number of `d`.
pub(crate) fn drivers(d: &nusb::DeviceInfo, numbers: &[u8]) -> Vec<Option<String>> {
    let own = d.driver().map(str::to_string);
    if !own
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("usbccgp"))
    {
        return numbers.iter().map(|_| own.clone()).collect();
    }
    let id: Vec<u16> = d.instance_id().encode_wide().chain([0]).collect();
    let mut devinst = 0u32;
    // SAFETY: a NUL-terminated id and an out pointer.
    if unsafe { CM_Locate_DevNodeW(&mut devinst, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) }
        != CR_SUCCESS
    {
        return numbers.iter().map(|_| None).collect();
    }
    let functions: Vec<(u8, Option<String>)> = children(devinst)
        .into_iter()
        .filter_map(|c| Some((interface_of(&device_id(c)?)?, service(c))))
        .collect();
    numbers
        .iter()
        .map(|&n| {
            // An interface without a node of its own belongs to the function that starts below it.
            functions
                .iter()
                .filter(|(first, _)| *first <= n)
                .max_by_key(|(first, _)| *first)
                .and_then(|(_, driver)| driver.clone())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_composite_childs_id_names_its_first_interface() {
        assert_eq!(
            interface_of(r"USB\VID_1209&PID_0001&MI_03\7&2A5C&0&0003"),
            Some(3)
        );
        assert_eq!(interface_of(r"USB\VID_1209&PID_0001\SKPROBE01"), None);
    }
}
