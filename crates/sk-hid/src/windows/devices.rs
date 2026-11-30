//! Windows: every top-level collection is a device of its own; they are put back together by
//! the USB interface above them, and their reports read from what the HID parser kept.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_IDW, CM_Get_Parent, CM_Register_Notification, CM_Unregister_Notification,
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW,
    SetupDiGetDeviceInterfaceDetailW, CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
    CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CR_SUCCESS, DIGCF_DEVICEINTERFACE, DIGCF_PRESENT,
    HCMNOTIFICATION, HDEVINFO, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
    SP_DEVINFO_DATA,
};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetManufacturerString, HidD_GetPreparsedData,
    HidD_GetProductString, HidD_GetSerialNumberString, HidP_Feature, HidP_GetButtonCaps,
    HidP_GetCaps, HidP_GetLinkCollectionNodes, HidP_GetValueCaps, HidP_Input, HidP_Output,
    GUID_DEVINTERFACE_HID, HIDD_ATTRIBUTES, HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_LINK_COLLECTION_NODE,
    HIDP_REPORT_TYPE, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::Threading::{SetEvent, WaitForMultipleObjects, INFINITE};

use super::{event, kdr, last, wide};
use crate::descriptor::Kind;
use crate::info::{blocked, Collection};
use crate::list::{Stop, Woke};
use crate::DeviceInfo;

/// What the HID parser kept of one top-level collection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Caps {
    pub usage_page: u16,
    pub usage: u16,
    pub numbered: bool,
    pub reports: Vec<(Kind, u8, usize)>,
    pub input_pages: Vec<u16>,
    /// The usage of every collection in it, its own first.
    pub usages: Vec<(u16, u16)>,
    /// The length of each kind's reports as the system reads and writes them, id byte included.
    pub lengths: [usize; 3],
}

impl Caps {
    pub(crate) fn collection(&self) -> Collection {
        Collection::from_top(&crate::descriptor::Top {
            usage_page: self.usage_page,
            usage: self.usage,
            reports: self.reports.clone(),
            input_pages: self.input_pages.clone(),
            usages: self.usages.clone(),
        })
    }

    pub(crate) fn blocked(&self) -> bool {
        blocked(&self.usages, &self.input_pages)
    }
}

/// One collection's device as the system lists it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Found {
    /// The collection's own instance id.
    pub instance: String,
    /// The instance id of the device above it: the USB interface, or the device itself.
    pub parent: String,
    pub path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    pub serial_number: Option<String>,
    pub caps: Caps,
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
    (r == CR_SUCCESS).then(|| utf16(&buf)).flatten()
}

fn parent(devinst: u32) -> Option<u32> {
    let mut up = 0u32;
    // SAFETY: an out pointer.
    (unsafe { CM_Get_Parent(&mut up, devinst, 0) } == CR_SUCCESS).then_some(up)
}

/// `MI_02` in `USB\VID_1209&PID_0001&MI_02\…`; a device that is not composite has interface 0.
pub(crate) fn interface_of(parent: &str) -> Option<u8> {
    let hardware = parent.split('\\').nth(1)?;
    for part in hardware.split('&') {
        if let Some(mi) = part.to_ascii_uppercase().strip_prefix("MI_") {
            return u8::from_str_radix(mi, 16).ok();
        }
    }
    Some(0)
}

fn on_usb(parent: &str) -> bool {
    parent
        .get(..4)
        .is_some_and(|p| p.eq_ignore_ascii_case(r"USB\"))
}

/// The collections under one USB interface, as one device; collections of other buses are left
/// out.
pub(crate) fn merge(mut found: Vec<Found>) -> Vec<DeviceInfo> {
    found.retain(|f| on_usb(&f.parent));
    found.sort_by(|a, b| {
        let key = |f: &Found| {
            (
                f.parent.to_ascii_uppercase(),
                f.instance.to_ascii_uppercase(),
            )
        };
        key(a).cmp(&key(b))
    });
    let mut out: Vec<DeviceInfo> = Vec::new();
    for f in found {
        let c = &f.caps;
        let mut collection = c.collection();
        collection.path = Some(f.path.clone());
        let shut = c.blocked();
        let same = out
            .last()
            .is_some_and(|d| d.id.eq_ignore_ascii_case(&f.parent));
        if !same {
            out.push(DeviceInfo {
                id: f.parent.clone(),
                vendor_id: f.vendor_id,
                product_id: f.product_id,
                product: None,
                manufacturer: None,
                serial_number: None,
                interface: interface_of(&f.parent),
                collections: Vec::new(),
                numbered: false,
                blocked: Vec::new(),
                node: String::new(),
            });
        }
        let Some(d) = out.last_mut() else { continue };
        d.product = d.product.take().or(f.product);
        d.manufacturer = d.manufacturer.take().or(f.manufacturer);
        d.serial_number = d.serial_number.take().or(f.serial_number);
        d.numbered |= c.numbered;
        if shut {
            d.blocked.push(collection);
        } else {
            d.collections.push(collection);
        }
    }
    out
}

pub(crate) struct Preparsed(PHIDP_PREPARSED_DATA);

impl Preparsed {
    pub(crate) fn of(file: HANDLE) -> io::Result<Preparsed> {
        let mut pp: PHIDP_PREPARSED_DATA = 0;
        // SAFETY: an open handle and an out pointer.
        if !unsafe { HidD_GetPreparsedData(file, &mut pp) } {
            return Err(last());
        }
        Ok(Preparsed(pp))
    }
}

impl Drop for Preparsed {
    fn drop(&mut self) {
        // SAFETY: given by HidD_GetPreparsedData and freed once.
        unsafe { HidD_FreePreparsedData(self.0) };
    }
}

/// A caps call that fails would leave usages out of what the blocklist sees.
fn unread() -> io::Error {
    io::Error::other("the system could not read the collection's caps")
}

fn button_caps(
    kind: HIDP_REPORT_TYPE,
    n: u16,
    pp: &Preparsed,
) -> io::Result<Vec<HIDP_BUTTON_CAPS>> {
    let mut caps = vec![HIDP_BUTTON_CAPS::default(); usize::from(n)];
    let mut len = n;
    if n == 0 {
        return Ok(caps);
    }
    // SAFETY: the array holds `len` entries.
    if unsafe { HidP_GetButtonCaps(kind, caps.as_mut_ptr(), &mut len, pp.0) } != HIDP_STATUS_SUCCESS
    {
        return Err(unread());
    }
    caps.truncate(usize::from(len));
    Ok(caps)
}

fn value_caps(kind: HIDP_REPORT_TYPE, n: u16, pp: &Preparsed) -> io::Result<Vec<HIDP_VALUE_CAPS>> {
    let mut caps = vec![HIDP_VALUE_CAPS::default(); usize::from(n)];
    let mut len = n;
    if n == 0 {
        return Ok(caps);
    }
    // SAFETY: the array holds `len` entries.
    if unsafe { HidP_GetValueCaps(kind, caps.as_mut_ptr(), &mut len, pp.0) } != HIDP_STATUS_SUCCESS
    {
        return Err(unread());
    }
    caps.truncate(usize::from(len));
    Ok(caps)
}

/// The usage of every collection the parser knows of in this one, its own first.
fn link_usages(n: u16, pp: &Preparsed) -> io::Result<Vec<(u16, u16)>> {
    let mut nodes = vec![HIDP_LINK_COLLECTION_NODE::default(); usize::from(n)];
    let mut len = u32::from(n);
    if n == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: the array holds `len` entries.
    if unsafe { HidP_GetLinkCollectionNodes(nodes.as_mut_ptr(), &mut len, pp.0) }
        != HIDP_STATUS_SUCCESS
    {
        return Err(unread());
    }
    nodes.truncate(len as usize);
    Ok(nodes
        .iter()
        .map(|n| (n.LinkUsagePage, n.LinkUsage))
        .collect())
}

/// The preparsed data as bytes, if it is laid out as [`kdr`] expects.
fn preparsed_bytes(pp: &Preparsed, expect: &kdr::Expect) -> Option<Vec<u8>> {
    let start = pp.0 as *const u8;
    // SAFETY: the preparsed data begins with this header, which HidP_GetCaps has just read.
    let head = unsafe { std::slice::from_raw_parts(start, kdr::HEADER) };
    let size = kdr::size(head, expect)?;
    // SAFETY: the size is counted from what HidP_GetCaps reports, not from the header, and only
    // once the header agrees with it on every count it repeats: a cap for each button and value
    // cap, and a node for each link collection, as the system lays the data out.
    Some(unsafe { std::slice::from_raw_parts(start, size) }.to_vec())
}

pub(crate) fn caps(file: HANDLE) -> io::Result<Caps> {
    let pp = Preparsed::of(file)?;
    let mut c = HIDP_CAPS::default();
    // SAFETY: valid preparsed data and an out pointer.
    if unsafe { HidP_GetCaps(pp.0, &mut c) } != HIDP_STATUS_SUCCESS {
        return Err(unread());
    }
    let mut out = Caps {
        usage_page: c.UsagePage,
        usage: c.Usage,
        lengths: [
            usize::from(c.InputReportByteLength),
            usize::from(c.OutputReportByteLength),
            usize::from(c.FeatureReportByteLength),
        ],
        ..Caps::default()
    };
    out.usages = link_usages(c.NumberLinkCollectionNodes, &pp)?;
    if out.usages.first() != Some(&(c.UsagePage, c.Usage)) {
        out.usages.insert(0, (c.UsagePage, c.Usage));
    }
    let expect = kdr::Expect {
        usage_page: c.UsagePage,
        usage: c.Usage,
        lengths: out.lengths,
        caps: [
            usize::from(c.NumberInputButtonCaps) + usize::from(c.NumberInputValueCaps),
            usize::from(c.NumberOutputButtonCaps) + usize::from(c.NumberOutputValueCaps),
            usize::from(c.NumberFeatureButtonCaps) + usize::from(c.NumberFeatureValueCaps),
        ],
        links: usize::from(c.NumberLinkCollectionNodes),
    };
    let ends = preparsed_bytes(&pp, &expect).and_then(|b| kdr::lengths(&b, &expect));
    let kinds = [
        (
            Kind::Input,
            HidP_Input,
            c.NumberInputButtonCaps,
            c.NumberInputValueCaps,
        ),
        (
            Kind::Output,
            HidP_Output,
            c.NumberOutputButtonCaps,
            c.NumberOutputValueCaps,
        ),
        (
            Kind::Feature,
            HidP_Feature,
            c.NumberFeatureButtonCaps,
            c.NumberFeatureValueCaps,
        ),
    ];
    let mut ids_of = Vec::new();
    for (kind, which, nb, nv) in kinds {
        let buttons = button_caps(which, nb, &pp)?;
        let values = value_caps(which, nv, &pp)?;
        let ids: BTreeSet<u8> = buttons
            .iter()
            .map(|b| b.ReportID)
            .chain(values.iter().map(|v| v.ReportID))
            .collect();
        out.numbered |= ids.iter().any(|&id| id != 0);
        ids_of.push((kind, ids));
        if kind == Kind::Input {
            let pages = buttons
                .iter()
                .map(|b| b.UsagePage)
                .chain(values.iter().map(|v| v.UsagePage));
            for page in pages {
                if !out.input_pages.contains(&page) {
                    out.input_pages.push(page);
                }
            }
        }
    }
    out.reports = report_lengths(&ids_of, ends, out.lengths);
    Ok(out)
}

/// Each report with its length: where its last field ends when the preparsed data names the same
/// reports the caps do, or else the collection's length for every report of a kind.
fn report_lengths(
    ids_of: &[(Kind, BTreeSet<u8>)],
    ends: Option<BTreeMap<(Kind, u8), usize>>,
    lengths: [usize; 3],
) -> Vec<(Kind, u8, usize)> {
    let all: Vec<(Kind, u8)> = ids_of
        .iter()
        .flat_map(|(kind, ids)| ids.iter().map(move |&id| (*kind, id)))
        .collect();
    let ends = ends.filter(|e| e.keys().copied().eq(all.iter().copied()));
    all.into_iter()
        .map(|(kind, id)| {
            let len = match &ends {
                Some(e) => e[&(kind, id)],
                None => lengths[kind as usize].saturating_sub(1),
            };
            (kind, id, len)
        })
        .collect()
}

pub(crate) struct File(pub(crate) HANDLE);

impl File {
    pub(crate) fn open(path: &str, access: u32, flags: u32) -> io::Result<File> {
        let path = wide(path);
        // SAFETY: a valid wide string; the handle is closed on drop.
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                flags,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(last());
        }
        Ok(File(h))
    }
}

impl Drop for File {
    fn drop(&mut self) {
        // SAFETY: owned here.
        unsafe { CloseHandle(self.0) };
    }
}

pub(crate) fn attributes(file: HANDLE) -> io::Result<(u16, u16)> {
    let mut a = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..HIDD_ATTRIBUTES::default()
    };
    // SAFETY: an open handle and a sized out struct.
    if !unsafe { HidD_GetAttributes(file, &mut a) } {
        return Err(last());
    }
    Ok((a.VendorID, a.ProductID))
}

fn text(
    file: HANDLE,
    get: unsafe extern "system" fn(HANDLE, *mut core::ffi::c_void, u32) -> bool,
) -> Option<String> {
    let mut buf = [0u16; 128];
    // SAFETY: the buffer is passed with its size in bytes.
    let ok = unsafe { get(file, buf.as_mut_ptr().cast(), (buf.len() * 2) as u32) };
    ok.then(|| utf16(&buf)).flatten()
}

fn found_one(path: String, devinst: u32) -> Option<Found> {
    let instance = device_id(devinst)?;
    let parent = parent(devinst).and_then(device_id)?;
    if !on_usb(&parent) {
        return None;
    }
    // No access asked: enough for the attributes, the strings and the caps of any collection,
    // keyboards and mice included.
    let file = File::open(&path, 0, 0).ok()?;
    let (vendor_id, product_id) = attributes(file.0).ok()?;
    let caps = caps(file.0).ok()?;
    Some(Found {
        instance,
        parent,
        vendor_id,
        product_id,
        product: text(file.0, HidD_GetProductString),
        manufacturer: text(file.0, HidD_GetManufacturerString),
        serial_number: text(file.0, HidD_GetSerialNumberString),
        caps,
        path,
    })
}

pub(crate) fn found() -> io::Result<Vec<Found>> {
    // SAFETY: an interface class GUID and no enumerator or window.
    let set = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVINTERFACE_HID,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        )
    };
    if set == INVALID_HANDLE_VALUE as HDEVINFO {
        return Err(last());
    }
    let mut out = Vec::new();
    for index in 0.. {
        // SAFETY: plain data; cbSize is set before the call.
        let mut iface: SP_DEVICE_INTERFACE_DATA = unsafe { std::mem::zeroed() };
        iface.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        // SAFETY: a live set and a sized out struct.
        let more = unsafe {
            SetupDiEnumDeviceInterfaces(
                set,
                std::ptr::null(),
                &GUID_DEVINTERFACE_HID,
                index,
                &mut iface,
            )
        };
        if more == 0 {
            break;
        }
        // u32 words keep the detail struct aligned.
        let mut words = vec![0u32; 512];
        let detail = words
            .as_mut_ptr()
            .cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
        // SAFETY: plain data; cbSize is set before the call.
        let mut info: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
        // SAFETY: the buffer is 2048 bytes and aligned for the struct, whose cbSize is the
        // struct's own size as the call wants it.
        let ok = unsafe {
            (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            SetupDiGetDeviceInterfaceDetailW(
                set,
                &iface,
                detail,
                (words.len() * 4) as u32,
                std::ptr::null_mut(),
                &mut info,
            )
        };
        if ok == 0 {
            continue;
        }
        // SAFETY: the path starts right after cbSize and is null-terminated within the buffer.
        let path = unsafe {
            let start = std::ptr::addr_of!((*detail).DevicePath).cast::<u16>();
            let max = (words.len() * 4 - 4) / 2;
            utf16(std::slice::from_raw_parts(start, max))
        };
        if let Some(f) = path.and_then(|p| found_one(p, info.DevInst)) {
            out.push(f);
        }
    }
    // SAFETY: made above.
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    Ok(out)
}

pub(crate) fn devices() -> io::Result<Vec<DeviceInfo>> {
    Ok(merge(found()?))
}

unsafe extern "system" fn on_interface(
    _notify: HCMNOTIFICATION,
    context: *const core::ffi::c_void,
    _action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // SAFETY: the event outlives the registration, which ends before it is closed.
    unsafe { SetEvent(context as HANDLE) };
    0
}

pub(crate) struct Source {
    stop: Arc<Stop>,
    changed: HANDLE,
    notice: HCMNOTIFICATION,
}

// SAFETY: the handles are used from the watch thread alone.
unsafe impl Send for Source {}

impl Source {
    pub(crate) fn new(stop: Arc<Stop>) -> io::Result<Source> {
        let changed = event(false)?;
        // SAFETY: an all-zero filter is valid; the fields set make it an interface filter.
        let mut filter: CM_NOTIFY_FILTER = unsafe { std::mem::zeroed() };
        filter.cbSize = size_of::<CM_NOTIFY_FILTER>() as u32;
        filter.FilterType = CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE;
        filter.u.DeviceInterface.ClassGuid = GUID_DEVINTERFACE_HID;
        let mut notice: HCMNOTIFICATION = std::ptr::null_mut();
        // SAFETY: the event stays open until the registration has ended in Drop.
        let r = unsafe {
            CM_Register_Notification(&filter, changed as _, Some(on_interface), &mut notice)
        };
        if r != CR_SUCCESS {
            // SAFETY: made above and not shared.
            unsafe { CloseHandle(changed) };
            return Err(io::Error::other(
                "Windows takes no notices of HID devices here",
            ));
        }
        Ok(Source {
            stop,
            changed,
            notice,
        })
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: unregistering waits for a callback in progress; none comes after it.
        unsafe {
            CM_Unregister_Notification(self.notice);
            CloseHandle(self.changed);
        }
    }
}

impl crate::list::Source for Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke {
        let handles = [self.stop.waker.0, self.changed];
        let ms = timeout.map_or(INFINITE, |t| {
            t.as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(INFINITE - 1)) as u32
        });
        // SAFETY: both are open events.
        let woke = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, ms) };
        if self.stop.is_set() {
            Woke::Stop
        } else if woke == WAIT_OBJECT_0 + 1 {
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
    use crate::Report;

    fn found(parent: &str, instance: &str, page: u16, usage: u16, input: &[(u8, usize)]) -> Found {
        Found {
            instance: instance.into(),
            parent: parent.into(),
            path: format!(r"\\?\{instance}"),
            vendor_id: 0x1209,
            product_id: 0x0001,
            caps: Caps {
                usage_page: page,
                usage,
                numbered: input.iter().any(|r| r.0 != 0),
                reports: input
                    .iter()
                    .map(|&(id, len)| (Kind::Input, id, len))
                    .collect(),
                input_pages: vec![page],
                usages: vec![(page, usage)],
                lengths: [64, 0, 0],
            },
            ..Found::default()
        }
    }

    #[test]
    fn without_the_preparsed_layout_every_report_takes_its_collections_length() {
        let ids = [
            (Kind::Input, BTreeSet::from([1, 2])),
            (Kind::Output, BTreeSet::from([1])),
            (Kind::Feature, BTreeSet::new()),
        ];
        let ends = BTreeMap::from([
            ((Kind::Input, 1), 63),
            ((Kind::Input, 2), 4),
            ((Kind::Output, 1), 63),
        ]);
        assert_eq!(
            report_lengths(&ids, Some(ends.clone()), [64, 64, 0]),
            [
                (Kind::Input, 1, 63),
                (Kind::Input, 2, 4),
                (Kind::Output, 1, 63)
            ]
        );
        let fallback = [
            (Kind::Input, 1, 63),
            (Kind::Input, 2, 63),
            (Kind::Output, 1, 63),
        ];
        assert_eq!(report_lengths(&ids, None, [64, 64, 0]), fallback);
        let mut other = ends;
        other.remove(&(Kind::Input, 2));
        assert_eq!(report_lengths(&ids, Some(other), [64, 64, 0]), fallback);
    }

    #[test]
    fn collections_under_one_usb_interface_are_one_device_and_other_buses_are_left_out() {
        let iface = r"USB\VID_1209&PID_0001&MI_02\6&2C1B3F4A&0&0002";
        let other = r"USB\VID_046D&PID_C52B\5&1D3B7A9&0&3";
        let mut kbd = found(
            iface,
            r"HID\VID_1209&PID_0001&MI_02&COL02\7&1&0&0001",
            0x0001,
            0x06,
            &[(5, 8)],
        );
        kbd.product = Some("probe".into());
        let devices = merge(vec![
            kbd,
            found(
                other,
                r"HID\VID_046D&PID_C52B\7&2&0&0000",
                0xff00,
                0x01,
                &[(0, 7)],
            ),
            found(
                iface,
                r"HID\VID_1209&PID_0001&MI_02&COL01\7&1&0&0000",
                0xff00,
                0x01,
                &[(1, 63), (2, 4)],
            ),
            found(
                r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}\8&1",
                r"HID\{00001124}\9&1",
                0xff00,
                0x01,
                &[(1, 7)],
            ),
            found(
                r"ACPI\PNP0C50\1",
                r"HID\VEN_ELAN&DEV_0001\2",
                0x000d,
                0x01,
                &[(1, 7)],
            ),
        ]);
        assert_eq!(devices.len(), 2);
        let probe = devices.iter().find(|d| d.id == iface).unwrap();
        assert_eq!(probe.interface, Some(2));
        assert!(probe.numbered);
        assert_eq!(probe.product.as_deref(), Some("probe"));
        assert_eq!(probe.collections.len(), 1);
        assert_eq!(
            probe.collections[0].input,
            [Report { id: 1, len: 63 }, Report { id: 2, len: 4 }]
        );
        assert_eq!(probe.blocked.len(), 1);
        let unnumbered = devices.iter().find(|d| d.id == other).unwrap();
        assert_eq!(unnumbered.interface, Some(0));
        assert!(!unnumbered.numbered);
    }
}
