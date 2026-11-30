//! What sysfs says of a device's interfaces: the driver bound to each, a HID interface's report
//! descriptor, and the disks a mass-storage interface has.

use std::fs;
use std::path::{Path, PathBuf};

/// The interface directories of `d`, by number.
fn interfaces(d: &nusb::DeviceInfo) -> Vec<(u8, PathBuf)> {
    let Ok(entries) = fs::read_dir(d.sysfs_path()) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(':'))
        .filter_map(|e| {
            let n = fs::read_to_string(e.path().join("bInterfaceNumber")).ok()?;
            Some((u8::from_str_radix(n.trim(), 16).ok()?, e.path()))
        })
        .collect()
}

fn dir_of(d: &nusb::DeviceInfo, n: u8) -> Option<PathBuf> {
    interfaces(d)
        .into_iter()
        .find(|(m, _)| *m == n)
        .map(|(_, p)| p)
}

fn driver_in(dir: &Path) -> Option<String> {
    let link = fs::read_link(dir.join("driver")).ok()?;
    Some(link.file_name()?.to_string_lossy().into_owned())
}

pub(crate) fn drivers(d: &nusb::DeviceInfo, numbers: &[u8]) -> Vec<Option<String>> {
    let found = interfaces(d);
    numbers
        .iter()
        .map(|n| {
            found
                .iter()
                .find(|(m, _)| m == n)
                .and_then(|(_, p)| driver_in(p))
        })
        .collect()
}

pub(crate) fn driver(d: &nusb::DeviceInfo, n: u8) -> Option<String> {
    driver_in(&dir_of(d, n)?)
}

/// The report descriptor the kernel's HID driver read, while it is bound.
pub(crate) fn report_descriptor(d: &nusb::DeviceInfo, n: u8) -> Option<Vec<u8>> {
    let dir = dir_of(d, n)?;
    fs::read_dir(dir).ok()?.flatten().find_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        // 0003:1209:0001.0005
        (name.len() > 10 && name.matches(':').count() == 2)
            .then(|| fs::read(e.path().join("report_descriptor")).ok())
            .flatten()
    })
}

/// The block devices under `dir`, real directories only: sysfs links lead back up.
fn disks(dir: &Path, depth: u32, out: &mut Vec<String>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if !e.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if e.file_name() == "block" {
            if let Ok(names) = fs::read_dir(e.path()) {
                out.extend(
                    names
                        .flatten()
                        .map(|n| n.file_name().to_string_lossy().into_owned()),
                );
            }
        } else {
            disks(&e.path(), depth - 1, out);
        }
    }
}

/// `disk` and its partitions, as /sys/class/block names them.
fn with_partitions(disk: &str) -> Vec<String> {
    let mut out = vec![disk.to_string()];
    if let Ok(entries) = fs::read_dir(Path::new("/sys/class/block").join(disk)) {
        out.extend(
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with(disk) && name.len() > disk.len()),
        );
    }
    out
}

fn has_holders(block: &str) -> bool {
    fs::read_dir(Path::new("/sys/class/block").join(block).join("holders"))
        .is_ok_and(|mut d| d.next().is_some())
}

/// Why a disk of the interface may not be taken from its driver: mounted, held by
/// device-mapper, md or swap anywhere on the system, or not checkable at all.
pub(crate) fn disk_in_use(d: &nusb::DeviceInfo, n: u8) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = dir_of(d, n)?;
    let mut found = Vec::new();
    disks(&dir, 8, &mut found);
    for disk in found {
        for block in with_partitions(&disk) {
            if has_holders(&block) {
                return Some(format!(
                    "/dev/{block} is held by device-mapper, md or another driver"
                ));
            }
            let node = format!("/dev/{block}");
            match fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_EXCL | libc::O_CLOEXEC)
                .open(&node)
            {
                Ok(_) => {}
                Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                    return Some(format!("{node} is mounted or in use"));
                }
                Err(e) => return Some(format!("{node} could not be checked ({e})")),
            }
        }
    }
    None
}
