//! Frame pointers: Apple's ABI keeps them in every frame, and the engine's generated code does too.

#![allow(
    deprecated,
    reason = "libc points at another crate for the loader's functions"
)]

use super::{reg, Module, Registers};

unsafe extern "C" {
    fn mach_vm_read_overwrite(
        task: libc::mach_port_t,
        address: u64,
        size: u64,
        data: u64,
        read: *mut u64,
    ) -> i32;
    static mach_task_self_: libc::mach_port_t;
}

/// A pointer without its authentication code.
fn plain(p: usize) -> usize {
    p & 0x0000_7fff_ffff_ffff
}

fn frame_at(p: usize) -> Option<[usize; 2]> {
    let mut words = [0usize; 2];
    let mut read = 0;
    // SAFETY: the kernel checks the source; the destination is two words of this frame.
    let code = unsafe {
        mach_vm_read_overwrite(
            mach_task_self_,
            p as u64,
            16,
            words.as_mut_ptr() as u64,
            &mut read,
        )
    };
    (code == 0 && read == 16).then_some(words)
}

pub fn walk(registers: &Registers, limit: usize, emit: &mut dyn FnMut(usize, bool)) {
    let r = &registers.0;
    let mut frame = r[reg::FRAME];
    emit(plain(r[reg::PC]), true);
    #[cfg(target_arch = "aarch64")]
    {
        // The caller of a function that made no frame yet; in any other it is a stale address.
        let link = plain(r[reg::LINK]);
        let saved = frame_at(frame).map(|[_, ret]| plain(ret));
        if link != 0 && saved != Some(link) && module_at(link).is_some() {
            emit(link, false);
        }
    }
    for _ in 1..limit {
        if frame == 0 || !frame.is_multiple_of(8) {
            return;
        }
        let Some([next, ret]) = frame_at(frame) else {
            return;
        };
        if ret == 0 {
            return;
        }
        emit(plain(ret), true);
        if next <= frame {
            return;
        }
        frame = next;
    }
}

pub fn module_at(pc: usize) -> Option<Module> {
    // SAFETY: the loader's own list; headers of loaded images are readable.
    unsafe {
        for i in 0..libc::_dyld_image_count() {
            let header = libc::_dyld_get_image_header(i).cast::<libc::mach_header_64>();
            if header.is_null() || (*header).magic != libc::MH_MAGIC_64 || pc < header as usize {
                continue;
            }
            let mut size = 0;
            let mut id = None;
            let mut command = header.add(1).cast::<u8>();
            for _ in 0..(*header).ncmds {
                let load = &*command.cast::<libc::load_command>();
                if load.cmd == libc::LC_SEGMENT_64 {
                    let segment = &*command.cast::<libc::segment_command_64>();
                    if segment.segname.starts_with(&b"__TEXT\0".map(|b| b as _)) {
                        size = segment.vmsize as usize;
                    }
                } else if load.cmd == LC_UUID {
                    id = Some(*command.add(8).cast::<[u8; 16]>());
                }
                command = command.add(load.cmdsize as usize);
            }
            if pc - header as usize >= size {
                continue;
            }
            let mut module = Module::new(header as usize);
            super::push_file_name(&mut module, libc::_dyld_get_image_name(i));
            if let Some(uuid) = id {
                module.set_uuid(uuid, 0);
            }
            return Some(module);
        }
    }
    None
}

const LC_UUID: u32 = 0x1b;
