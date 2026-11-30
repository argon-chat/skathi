//! macOS: the callout devices of IOKit's IOSerialBSDClient services, USB data from the devices
//! above them, and IOKit's matching notifications on the watch thread's run loop.

use std::ffi::{c_char, c_void, CStr};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFDictionary, CFNumber, CFRetained, CFRunLoop, CFString, CFType,
};
use objc2_io_kit::{
    io_iterator_t, io_object_t, kIOFirstMatchNotification, kIOServicePlane,
    kIOTerminatedNotification, IOIteratorNext, IONotificationPort, IONotificationPortRef,
    IOObjectConformsTo, IOObjectRelease, IORegistryEntryCreateCFProperty,
    IORegistryEntryGetParentEntry, IOServiceAddMatchingNotification, IOServiceGetMatchingServices,
    IOServiceMatching,
};

use crate::list::{Stop, Woke};
use crate::{PortInfo, Usb};

fn matching() -> Option<CFRetained<CFDictionary>> {
    // SAFETY: a C string; the dictionary made is a CFMutableDictionary, which is a CFDictionary.
    let m = unsafe { IOServiceMatching(c"IOSerialBSDClient".as_ptr()) }?;
    Some(unsafe { CFRetained::cast_unchecked::<CFDictionary>(m) })
}

/// IOKit takes a plane or notification name as a pointer to a fixed-size name.
fn name(s: &CStr) -> *mut [c_char; 128] {
    s.as_ptr() as *mut [c_char; 128]
}

fn own(service: io_object_t, key: &str) -> Option<CFRetained<CFType>> {
    let key = CFString::from_str(key);
    // SAFETY: a live registry entry and a string key.
    unsafe { IORegistryEntryCreateCFProperty(service, Some(&key), None, 0) }
}

fn first(entry: io_object_t, keys: &[&str]) -> Option<CFRetained<CFType>> {
    keys.iter().find_map(|key| own(entry, key))
}

fn string(v: Option<CFRetained<CFType>>) -> Option<String> {
    let s = v?.downcast::<CFString>().ok()?.to_string();
    (!s.is_empty()).then_some(s)
}

fn number(v: Option<CFRetained<CFType>>) -> Option<i64> {
    v?.downcast::<CFNumber>().ok()?.as_i64()
}

fn conforms(entry: io_object_t, class: &CStr) -> bool {
    // SAFETY: a live object and a class name.
    unsafe { IOObjectConformsTo(entry, name(class)) }
}

/// Registry entries held for as long as this lives.
struct Held(Vec<io_object_t>);

impl Drop for Held {
    fn drop(&mut self) {
        for e in self.0.drain(..) {
            IOObjectRelease(e);
        }
    }
}

/// Deeper than any USB tree goes.
const MAX_DEPTH: usize = 64;

fn usb_of_service(service: io_object_t) -> Option<Usb> {
    let mut held = Held(Vec::new());
    let mut entry = service;
    let mut interface = None;
    let mut device = None;
    for _ in 0..MAX_DEPTH {
        let mut parent: io_object_t = 0;
        // SAFETY: a live entry, a plane name and an out pointer; the parent is released by `held`.
        let r = unsafe { IORegistryEntryGetParentEntry(entry, name(kIOServicePlane), &mut parent) };
        if r != 0 || parent == 0 {
            break;
        }
        held.0.push(parent);
        entry = parent;
        if conforms(entry, c"IOUSBHostDevice") || conforms(entry, c"IOUSBDevice") {
            device = Some(entry);
            break;
        }
        if interface.is_none() && conforms(entry, c"IOUSBHostInterface") {
            interface = Some(entry);
        }
    }
    let device = device?;
    Some(Usb {
        vendor_id: u16::try_from(number(own(device, "idVendor"))?).ok()?,
        product_id: u16::try_from(number(own(device, "idProduct"))?).ok()?,
        serial_number: string(first(
            device,
            &["USB Serial Number", "kUSBSerialNumberString"],
        )),
        manufacturer: string(first(device, &["USB Vendor Name", "kUSBVendorString"])),
        product: string(first(device, &["USB Product Name", "kUSBProductString"])),
        interface: interface
            .and_then(|i| number(own(i, "bInterfaceNumber")))
            .and_then(|n| u8::try_from(n).ok()),
    })
}

fn each_service(mut f: impl FnMut(io_object_t)) -> io::Result<()> {
    let mut iterator: io_iterator_t = 0;
    // SAFETY: the lookup consumes the dictionary and writes the iterator, released below.
    let r = unsafe { IOServiceGetMatchingServices(0, matching(), &mut iterator) };
    if r != 0 {
        return Err(io::Error::other(format!("IOKit answered {r:#x}")));
    }
    loop {
        let service = IOIteratorNext(iterator);
        if service == 0 {
            break;
        }
        f(service);
        IOObjectRelease(service);
    }
    IOObjectRelease(iterator);
    Ok(())
}

pub(crate) fn ports() -> io::Result<Vec<PortInfo>> {
    let mut out = Vec::new();
    each_service(|service| {
        let Some(path) = string(own(service, "IOCalloutDevice")) else {
            return;
        };
        let usb = usb_of_service(service);
        let name = usb
            .as_ref()
            .and_then(|u| u.product.clone())
            .or_else(|| string(own(service, "IOTTYDevice")))
            .unwrap_or_else(|| path.trim_start_matches("/dev/").to_string());
        out.push(PortInfo {
            path,
            name,
            usb,
            aliases: Vec::new(),
        });
    })?;
    Ok(out)
}

/// USB data of the device behind the callout node `real`.
pub(super) fn usb_of(real: &str, _device: u64) -> Option<Usb> {
    let mut found = None;
    let _ = each_service(|service| {
        if found.is_none() && string(own(service, "IOCalloutDevice")).as_deref() == Some(real) {
            found = usb_of_service(service);
        }
    });
    found
}

pub(super) fn aliases_of(_real: &str) -> Vec<String> {
    Vec::new()
}

/// Empties a notification's iterator, which IOKit needs to send the next one.
fn drain(iterator: io_iterator_t) {
    loop {
        let service = IOIteratorNext(iterator);
        if service == 0 {
            break;
        }
        IOObjectRelease(service);
    }
}

unsafe extern "C-unwind" fn on_match(refcon: *mut c_void, iterator: io_iterator_t) {
    drain(iterator);
    // SAFETY: `refcon` is the source's flag, which outlives its notifications.
    unsafe { (*(refcon as *const AtomicBool)).store(true, Ordering::Release) };
}

/// The run loop is turned this long at a time, so a stop is seen without a signal to the loop.
const TURN: Duration = Duration::from_millis(250);

pub(crate) struct Source {
    stop: Arc<Stop>,
    port: IONotificationPortRef,
    iterators: Vec<io_iterator_t>,
    changed: Box<AtomicBool>,
}

impl Source {
    pub(crate) fn new(stop: Arc<Stop>) -> io::Result<Source> {
        let port = IONotificationPort::create(0);
        if port.is_null() {
            return Err(io::Error::other("IOKit made no notification port"));
        }
        let mut source = Source {
            stop,
            port,
            iterators: Vec::new(),
            changed: Box::new(AtomicBool::new(false)),
        };
        // SAFETY: the port is alive; the run loop retains the source it is given.
        let run_loop_source = unsafe { IONotificationPort::run_loop_source(port) }
            .ok_or_else(|| io::Error::other("IOKit gave no run loop source"))?;
        let run_loop =
            CFRunLoop::current().ok_or_else(|| io::Error::other("this thread has no run loop"))?;
        // SAFETY: a static the framework defines.
        run_loop.add_source(Some(&run_loop_source), unsafe { kCFRunLoopDefaultMode });
        let flag = &*source.changed as *const AtomicBool as *mut c_void;
        for kind in [kIOFirstMatchNotification, kIOTerminatedNotification] {
            let mut iterator: io_iterator_t = 0;
            // SAFETY: the call consumes the dictionary; `flag` lives as long as the port.
            let r = unsafe {
                IOServiceAddMatchingNotification(
                    port,
                    name(kind),
                    matching(),
                    Some(on_match),
                    flag,
                    &mut iterator,
                )
            };
            if r != 0 {
                return Err(io::Error::other(format!("IOKit answered {r:#x}")));
            }
            drain(iterator);
            source.iterators.push(iterator);
        }
        Ok(source)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        for it in self.iterators.drain(..) {
            IOObjectRelease(it);
        }
        // SAFETY: made in `new`; no callback runs once this thread's loop has stopped turning.
        unsafe { IONotificationPort::destroy(self.port) };
    }
}

impl crate::list::Source for Source {
    fn wait(&mut self, timeout: Option<Duration>) -> Woke {
        let turn = timeout.map_or(TURN, |t| t.min(TURN));
        // SAFETY: a static the framework defines.
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, turn.as_secs_f64(), true);
        if self.stop.is_set() {
            Woke::Stop
        } else if self.changed.swap(false, Ordering::AcqRel) {
            Woke::Changed
        } else {
            Woke::Quiet
        }
    }
}
