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
fn disks(dir: &Path, depth: u32, out: &mut Vec<String>) -> std::io::Result<()> {
    if depth == 0 {
        return Ok(());
    }
    for e in fs::read_dir(dir)? {
        let e = e?;
        if !e.file_type()?.is_dir() {
            continue;
        }
        if e.file_name() == "block" {
            for n in fs::read_dir(e.path())? {
                out.push(n?.file_name().to_string_lossy().into_owned());
            }
        } else {
            disks(&e.path(), depth - 1, out)?;
        }
    }
    Ok(())
}

/// `disk` and its partitions, as /sys/class/block names them.
fn with_partitions(disk: &str) -> std::io::Result<Vec<String>> {
    let mut out = vec![disk.to_string()];
    for e in fs::read_dir(Path::new("/sys/class/block").join(disk))? {
        let name = e?.file_name().to_string_lossy().into_owned();
        if name.starts_with(disk) && name.len() > disk.len() {
            out.push(name);
        }
    }
    Ok(out)
}

fn has_holders(block: &str) -> bool {
    fs::read_dir(Path::new("/sys/class/block").join(block).join("holders"))
        .is_ok_and(|mut d| d.next().is_some())
}

/// The disks of the interface, each opened with `O_EXCL` so that nothing mounts or claims it or
/// a partition of it while they are held; or why they cannot be: mounted, held by device-mapper,
/// md or swap anywhere on the system, or not checkable at all.
pub(crate) fn hold_disks(d: &nusb::DeviceInfo, n: u8) -> Result<Vec<fs::File>, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let unreadable = |e: std::io::Error| format!("its disks could not be looked up ({e})");
    let dir = dir_of(d, n).ok_or("its disks could not be looked up")?;
    let mut found = Vec::new();
    disks(&dir, 8, &mut found).map_err(unreadable)?;
    let mut held = Vec::new();
    for disk in found {
        for block in with_partitions(&disk).map_err(unreadable)? {
            if has_holders(&block) {
                return Err(format!(
                    "/dev/{block} is held by device-mapper, md or another driver"
                ));
            }
        }
        // The kernel refuses O_EXCL on a whole disk while any partition of it is claimed, and
        // a partition while the whole disk is.
        let node = format!("/dev/{disk}");
        match fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_EXCL | libc::O_CLOEXEC)
            .open(&node)
        {
            Ok(f) => held.push(f),
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => {
                return Err(format!("{node} or a partition of it is mounted or in use"));
            }
            Err(e) => return Err(format!("{node} could not be checked ({e})")),
        }
    }
    Ok(held)
}
