//! Windows: the ports SERIALCOMM lists, named and traced to their USB device through SetupAPI
//! (the Ports and Modem classes), and a watch on COM port and modem interfaces coming and going.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_DevNode_PropertyW, CM_Get_Device_IDW, CM_Get_Parent, CM_Register_Notification,
    CM_Unregister_Notification, SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo,
    SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDevRegKey,
    CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CR_SUCCESS, DICS_FLAG_GLOBAL, DIGCF_PRESENT, DIREG_DEV,
    DIREG_DRV, GUID_DEVCLASS_MODEM, GUID_DEVCLASS_PORTS, HCMNOTIFICATION, HDEVINFO,
    SPDRP_FRIENDLYNAME, SP_DEVINFO_DATA,
};
use windows_sys::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPROPTYPE, DEVPROP_TYPE_STRING,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegNotifyChangeKeyValue, RegOpenKeyExW, RegQueryValueExW, HKEY,
    HKEY_LOCAL_MACHINE, KEY_NOTIFY, KEY_READ, REG_NOTIFY_CHANGE_LAST_SET, REG_NOTIFY_CHANGE_NAME,
    REG_SZ,
};
use windows_sys::Win32::System::Threading::{SetEvent, WaitForMultipleObjects, INFINITE};

use super::{event, serialcomm, wide};
use crate::list::{Stop, Woke};
use crate::{PortInfo, Usb};

/// The interface classes a COM port driver or a modem driver registers.
const GUID_DEVINTERFACE_COMPORT: GUID = GUID::from_u128(0x86e0d1e0_8089_11d0_9ce4_08003e301f73);
const GUID_DEVINTERFACE_MODEM: GUID = GUID::from_u128(0x2c7089aa_2e0e_11d1_b114_00c04fc2aae4);

/// What SetupAPI knows of a port, by its name.
struct Found {
    port: String,
    name: Option<String>,
    usb: Option<Usb>,
}

fn utf16(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    let s = String::from_utf16_lossy(&units[..end]);
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn device_id(devinst: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    // SAFETY: the buffer is passed with its length.
    let r = unsafe { CM_Get_Device_IDW(devinst, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if r != CR_SUCCESS {
        return None;
    }
    utf16(&buf)
}

fn parent(devinst: u32) -> Option<u32> {
    let mut up = 0u32;
    // SAFETY: an out pointer.
    (unsafe { CM_Get_Parent(&mut up, devinst, 0) } == CR_SUCCESS).then_some(up)
}

/// The product string the device itself reports.
fn bus_description(devinst: u32) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut size = (buf.len() * 2) as u32;
    let mut kind: DEVPROPTYPE = 0;
    // SAFETY: the buffer is passed with its size in bytes.
    let r = unsafe {
        CM_Get_DevNode_PropertyW(
            devinst,
            &DEVPKEY_Device_BusReportedDeviceDesc,
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut size,
            0,
        )
    };
    if r != CR_SUCCESS || kind != DEVPROP_TYPE_STRING {
        return None;
    }
    utf16(&buf[..(size as usize / 2).min(buf.len())])
}

fn registry_text(key: HKEY, value: &str) -> Option<String> {
    let name = wide(value);
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let mut kind = 0u32;
    // SAFETY: the buffer is passed with its size in bytes.
    let r = unsafe {
        RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if r != 0 || kind != REG_SZ {
        return None;
    }
    utf16(&buf[..(size as usize / 2).min(buf.len())])
}

/// The port name a device's key holds: `PortName` for a port, `AttachedTo` for some modems.
fn port_name(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<String> {
    for (which, value) in [
        (DIREG_DEV, "PortName"),
        (DIREG_DRV, "AttachedTo"),
        (DIREG_DRV, "PortName"),
    ] {
        // SAFETY: a live set and one of its devices.
        let key = unsafe { SetupDiOpenDevRegKey(set, data, DICS_FLAG_GLOBAL, 0, which, KEY_READ) };
        if key.is_null() || std::ptr::eq(key, INVALID_HANDLE_VALUE) {
            continue;
        }
        let name = registry_text(key, value);
        // SAFETY: opened above.
        unsafe { RegCloseKey(key) };
        if name.is_some() {
            return name;
        }
    }
    None
}

fn friendly_name(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u16; 256];
    let mut kind = 0u32;
    // SAFETY: the buffer is passed with its size in bytes.
    let ok = unsafe {
        SetupDiGetDeviceRegistryPropertyW(
            set,
            data,
            SPDRP_FRIENDLYNAME,
            &mut kind,
            buf.as_mut_ptr().cast(),
            (buf.len() * 2) as u32,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    utf16(&buf)
}

fn found() -> Vec<Found> {
    let mut out = Vec::new();
    for class in [GUID_DEVCLASS_PORTS, GUID_DEVCLASS_MODEM] {
        // SAFETY: a class GUID and no enumerator or window.
        let set = unsafe {
            SetupDiGetClassDevsW(
                &class,
                std::ptr::null(),
                std::ptr::null_mut(),
                DIGCF_PRESENT,
            )
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            continue;
        }
        for index in 0.. {
            // SAFETY: SP_DEVINFO_DATA is plain data; cbSize is set before the call.
            let mut data: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            data.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            // SAFETY: a live set and a sized out struct.
            if unsafe { SetupDiEnumDeviceInfo(set, index, &mut data) } == 0 {
                break;
            }
            let Some(port) = port_name(set, &data) else {
                continue;
            };
            let up = parent(data.DevInst);
            let usb = device_id(data.DevInst).and_then(|id| {
                let mut usb = usb_from_ids(&id, up.and_then(device_id).as_deref())?;
                usb.product =
                    bus_description(data.DevInst).or_else(|| up.and_then(bus_description));
                Some(usb)
            });
            out.push(Found {
                port,
                name: friendly_name(set, &data),
                usb,
            });
        }
        // SAFETY: made above.
        unsafe { SetupDiDestroyDeviceInfoList(set) };
    }
    out
}

pub(crate) fn ports() -> io::Result<Vec<PortInfo>> {
    // SERIALCOMM first: a port in it is then also in SetupAPI's set, with its USB data.
    let names = serialcomm()?;
    let mut found = found();
    Ok(names
        .into_iter()
        .map(|path| {
            let i = found
                .iter()
                .position(|f| f.port.eq_ignore_ascii_case(&path));
            let f = i.map(|i| found.swap_remove(i));
            PortInfo {
                name: f
                    .as_ref()
                    .and_then(|f| f.name.clone())
                    .unwrap_or_else(|| path.clone()),
                usb: f.and_then(|f| f.usb),
                path,
                aliases: Vec::new(),
            }
        })
        .collect())
}

/// USB data of the device behind the port named `real`.
pub(super) fn usb_of(real: &str) -> Option<Usb> {
    found()
        .into_iter()
        .find(|f| f.port.eq_ignore_ascii_case(real))?
        .usb
}

fn hex4(s: &str) -> Option<u16> {
    let hex = s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit());
    hex.then(|| u16::from_str_radix(s, 16).ok()).flatten()
}

/// `VID_0403`, `PID_6001` and `MI_00` among the parts of a hardware id.
fn ids<'a>(parts: impl Iterator<Item = &'a str>) -> (Option<u16>, Option<u16>, Option<u8>) {
    let (mut vid, mut pid, mut mi) = (None, None, None);
    for part in parts {
        let upper = part.to_ascii_uppercase();
        if let Some(v) = upper.strip_prefix("VID_") {
            vid = hex4(v);
        } else if let Some(p) = upper.strip_prefix("PID_") {
            pid = hex4(p);
        } else if let Some(m) = upper.strip_prefix("MI_") {
            mi = u8::from_str_radix(m, 16).ok();
        }
    }
    (vid, pid, mi)
}

/// A serial number Windows did not make up: one it makes for a device without one has `&` in it.
fn real_serial(s: &str) -> Option<String> {
    (!s.is_empty() && !s.contains('&')).then(|| s.to_string())
}

/// USB ids from a port's device instance id and its parent's: `USB\VID_0403&PID_6001\A50285BI`;
/// an interface of a composite device, `USB\VID_1209&PID_0001&MI_00\…`, whose serial number is in
/// the parent's id; or FTDI's own `FTDIBUS\VID_0403+PID_6001+A50285BIA\0000`, whose serial number
/// ends in the letter of the chip's port.
pub(crate) fn usb_from_ids(instance: &str, parent: Option<&str>) -> Option<Usb> {
    let mut parts = instance.split('\\');
    let bus = parts.next()?.to_ascii_uppercase();
    let hardware = parts.next()?;
    let unique = parts.next().unwrap_or("");
    let usb = |vendor_id, product_id, serial_number, interface| Usb {
        vendor_id,
        product_id,
        serial_number,
        interface,
        ..Default::default()
    };
    if bus == "FTDIBUS" {
        let mut fields = hardware.splitn(3, '+');
        let (vid, pid, _) = ids(fields.by_ref().take(2));
        let tagged = fields.next().unwrap_or("");
        let (serial, port) = match tagged.chars().last() {
            Some(c @ 'A'..='H') if tagged.len() > 1 => {
                (&tagged[..tagged.len() - 1], Some(c as u8 - b'A'))
            }
            _ => (tagged, None),
        };
        return Some(usb(vid?, pid?, real_serial(serial), port));
    }
    if bus != "USB" {
        return None;
    }
    let (vid, pid, mi) = ids(hardware.split('&'));
    let (vid, pid) = (vid?, pid?);
    match mi {
        None => Some(usb(vid, pid, real_serial(unique), Some(0))),
        Some(interface) => {
            let serial = parent.and_then(|p| {
                let mut parts = p.split('\\');
                let bus = parts.next()?;
                let (pv, pp, pmi) = ids(parts.next()?.split('&'));
                let same = bus.eq_ignore_ascii_case("USB")
                    && pv == Some(vid)
                    && pp == Some(pid)
                    && pmi.is_none();
                same.then(|| real_serial(parts.next().unwrap_or("")))
                    .flatten()
            });
            Some(usb(vid, pid, serial, Some(interface)))
        }
    }
}

unsafe extern "system" fn on_interface(
    _notify: HCMNOTIFICATION,
    context: *const core::ffi::c_void,
    _action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // SAFETY: the event outlives the registrations, which end before it is closed.
    unsafe { SetEvent(context as HANDLE) };
    0
}

/// A watch on SERIALCOMM, or on DEVICEMAP until SERIALCOMM is made.
struct Registry {
    key: HKEY,
    serialcomm: bool,
    changed: HANDLE,
}

impl Registry {
    fn new() -> io::Result<Registry> {
        let mut registry = Registry {
            key: std::ptr::null_mut(),
            serialcomm: false,
            changed: event(false)?,
        };
        registry.arm();
        Ok(registry)
    }

    fn open(path: &str) -> Option<HKEY> {
        let path = wide(path);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: a valid string and out pointer; the key is closed in `close`.
        let r = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                path.as_ptr(),
                0,
                KEY_NOTIFY | KEY_READ,
                &mut key,
            )
        };
        (r == 0).then_some(key)
    }

    fn close(&mut self) {
        if !self.key.is_null() {
            // SAFETY: opened in `arm`; closing it ends its notice.
            unsafe { RegCloseKey(self.key) };
            self.key = std::ptr::null_mut();
        }
    }

    /// Asks for one notice; called again after each, since a notice ends with its signal.
    fn arm(&mut self) {
        if !self.serialcomm {
            if let Some(key) = Self::open(r"HARDWARE\DEVICEMAP\SERIALCOMM") {
                self.close();
                self.key = key;
                self.serialcomm = true;
            } else if self.key.is_null() {
                match Self::open(r"HARDWARE\DEVICEMAP") {
                    Some(key) => self.key = key,
                    None => return,
                }
            }
        }
        let filter = if self.serialcomm {
            REG_NOTIFY_CHANGE_LAST_SET
        } else {
            REG_NOTIFY_CHANGE_NAME
        };
        // SAFETY: an open key and event; the notice belongs to this thread, which waits on it.
        let r = unsafe { RegNotifyChangeKeyValue(self.key, 0, filter, self.changed, 1) };
        if r != 0 && self.serialcomm {
            // SERIALCOMM was deleted: watch for it to come back.
            self.close();
            self.serialcomm = false;
            self.arm();
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.close();
        // SAFETY: owned here; the key and its notice are gone.
        unsafe { CloseHandle(self.changed) };
    }
}

pub(crate) struct Source {
    stop: Arc<Stop>,
    changed: HANDLE,
    notices: Vec<HCMNOTIFICATION>,
    registry: Option<Registry>,
}

// SAFETY: the handles are used from the watch thread alone.
unsafe impl Send for Source {}

impl Source {
    pub(crate) fn new(stop: Arc<Stop>) -> io::Result<Source> {
        let mut source = Source {
            stop,
            changed: event(false)?,
            notices: Vec::new(),
            registry: Registry::new().ok(),
        };
        for class in [GUID_DEVINTERFACE_COMPORT, GUID_DEVINTERFACE_MODEM] {
            // SAFETY: an all-zero filter is valid; the fields set make it an interface filter.
            let mut filter: CM_NOTIFY_FILTER = unsafe { std::mem::zeroed() };
            filter.cbSize = size_of::<CM_NOTIFY_FILTER>() as u32;
            filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
            filter.u.DeviceInterface.ClassGuid = class;
            let mut notify: HCMNOTIFICATION = std::ptr::null_mut();
            // SAFETY: the event stays open until every registration has ended in Drop.
            let r = unsafe {
                CM_Register_Notification(
                    &filter,
                    source.changed as _,
                    Some(on_interface),
                    &mut notify,
                )
            };
            if r == CR_SUCCESS {
                source.notices.push(notify);
            }
        }
        if source.notices.is_empty() && source.registry.is_none() {
            return Err(io::Error::other(
                "Windows takes no notices of COM ports here",
            ));
        }
        Ok(source)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: unregistering waits for a callback in progress; none comes after it.
        unsafe {
            for n in self.notices.drain(..) {
                CM_Unregister_Notification(n);
            }
            CloseHandle(self.changed);
        }
    }
}

impl crate::list::Source for Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke {
        let mut handles = vec![self.stop.waker.0, self.changed];
        handles.extend(self.registry.as_ref().map(|r| r.changed));
        let ms = timeout.map_or(INFINITE, |t| {
            t.as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(INFINITE - 1)) as u32
        });
        // SAFETY: all are open events.
        let woke = unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, ms) };
        if self.stop.is_set() {
            Woke::Stop
        } else if woke == WAIT_OBJECT_0 + 1 {
            Woke::Changed
        } else if woke == WAIT_OBJECT_0 + 2 {
            if let Some(r) = &mut self.registry {
                r.arm();
            }
            Woke::Changed
        } else if woke == WAIT_TIMEOUT || woke == WAIT_OBJECT_0 {
            Woke::Quiet
        } else {
            std::thread::sleep(Duration::from_millis(100));
            Woke::Quiet
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids_of(u: Option<Usb>) -> Option<(u16, u16, Option<String>, Option<u8>)> {
        u.map(|u| (u.vendor_id, u.product_id, u.serial_number, u.interface))
    }

    #[test]
    fn usb_ids_come_from_instance_ids() {
        assert_eq!(
            ids_of(usb_from_ids(
                r"USB\VID_1209&PID_0001&MI_00\6&2C1B3F4A&0&0000",
                Some(r"USB\VID_1209&PID_0001\SKPROBE01"),
            )),
            Some((0x1209, 0x0001, Some("SKPROBE01".into()), Some(0)))
        );
        assert_eq!(
            ids_of(usb_from_ids(
                r"USB\VID_1209&PID_0001&MI_02\6&2C1B3F4A&0&0002",
                None
            )),
            Some((0x1209, 0x0001, None, Some(2)))
        );
        assert_eq!(
            ids_of(usb_from_ids(
                r"USB\VID_0403&PID_6001\A50285BI",
                Some(r"USB\ROOT_HUB30\4&1&0")
            )),
            Some((0x0403, 0x6001, Some("A50285BI".into()), Some(0)))
        );
        assert_eq!(
            ids_of(usb_from_ids(
                r"FTDIBUS\VID_0403+PID_6001+A50285BIA\0000",
                None
            )),
            Some((0x0403, 0x6001, Some("A50285BI".into()), Some(0)))
        );
        assert_eq!(
            ids_of(usb_from_ids(
                r"FTDIBUS\VID_0403+PID_6010+FT4XYZ12B\0000",
                None
            )),
            Some((0x0403, 0x6010, Some("FT4XYZ12".into()), Some(1)))
        );
        assert_eq!(
            ids_of(usb_from_ids(r"FTDIBUS\VID_0403+PID_6001+AB+12C\0000", None)),
            Some((0x0403, 0x6001, Some("AB+12".into()), Some(2)))
        );
        assert_eq!(
            ids_of(usb_from_ids(
                r"FTDIBUS\VID_0403+PID_6001+A502851\0000",
                None
            )),
            Some((0x0403, 0x6001, Some("A502851".into()), None))
        );
    }

    #[test]
    fn a_made_up_serial_number_and_a_parent_of_another_device_give_none() {
        assert_eq!(
            ids_of(usb_from_ids(r"USB\VID_1A86&PID_7523\5&1D3B7A9&0&3", None)),
            Some((0x1a86, 0x7523, None, Some(0)))
        );
        assert_eq!(
            ids_of(usb_from_ids(
                r"USB\VID_1209&PID_0001&MI_00\6&2C1B3F4A&0&0000",
                Some(r"USB\VID_1209&PID_0002\SKPROBE01"),
            ))
            .and_then(|u| u.2),
            None
        );
    }

    #[test]
    fn a_port_with_no_usb_ids_has_no_usb_data() {
        for id in [
            r"ACPI\PNP0501\1",
            r"ROOT\PORTS\0000",
            r"BTHENUM\{00001101-0000-1000-8000-00805F9B34FB}_LOCALMFG&0002\7&1&0&000000000000_00000000",
            r"MODEMWAVE\VID_1209&PID_0001\1",
            "USB",
        ] {
            assert_eq!(usb_from_ids(id, None), None, "{id}");
        }
    }
}
