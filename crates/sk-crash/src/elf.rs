//! Unwind with ELF's `.eh_frame`, Mini's frame tables or the frame pointer kept by JIT code.

use std::ffi::{c_int, c_void};
use std::sync::OnceLock;

use gimli::{
    BaseAddresses, CfaRule, EhFrame, EhFrameHdr, NativeEndian, Register, RegisterRule,
    UnwindContext, UnwindContextStorage, UnwindSection, UnwindTableRow,
};

use super::{reg, Module, Registers};

const RULES: usize = 40;

struct OnStack;

impl UnwindContextStorage<usize> for OnStack {
    type Rules = [(Register, RegisterRule<usize>); RULES];
    type Stack = [UnwindTableRow<usize, Self>; 4];
}

#[derive(Clone, Copy)]
struct Loaded {
    base: usize,
    name: *const libc::c_char,
    /// `.eh_frame_hdr`.
    index: Option<(usize, usize)>,
    /// The end of the mapped segment `.eh_frame_hdr` is in, `.eh_frame` with it.
    end: usize,
    build_id: Option<[u8; 16]>,
}

// The loader's program headers omit both appended images and passive script libraries.
static IMAGES: OnceLock<Box<[NativeImage]>> = OnceLock::new();

pub struct NativeImage {
    module: Module,
    len: usize,
    frame: Box<dyn Fn(usize) -> (Option<usize>, usize) + Send + Sync>,
}

impl NativeImage {
    /// `frame` gives the return address slot's SP offset (None for FP) and bytes above it.
    /// It must run without locks or allocation on the crash reporter.
    pub fn new(
        bytes: &'static [u8],
        name: &str,
        identity: Option<[u8; 16]>,
        frame: impl Fn(usize) -> (Option<usize>, usize) + Send + Sync + 'static,
    ) -> Self {
        let mut module = Module::new(bytes.as_ptr().addr());
        for ch in name.chars() {
            module.push_name(ch);
        }
        if let Some(id) = identity {
            module.set_uuid(id, 0);
        }
        Self {
            module,
            len: bytes.len(),
            frame: Box::new(frame),
        }
    }
}

pub fn set_native_images(mut images: Vec<NativeImage>) {
    images.sort_unstable_by_key(|image| image.module.base);
    let _ = IMAGES.set(images.into_boxed_slice());
}

enum Mapping {
    Native(&'static NativeImage),
    Elf(Loaded),
}

fn find(pc: usize) -> Option<Mapping> {
    if let Some(images) = IMAGES.get()
        && let Some(image) = images[..images.partition_point(|i| i.module.base <= pc)].last()
        && pc - image.module.base < image.len
    {
        return Some(Mapping::Native(image));
    }
    struct Search {
        pc: usize,
        found: Option<Loaded>,
    }
    unsafe extern "C" fn visit(
        info: *mut libc::dl_phdr_info,
        _: libc::size_t,
        search: *mut c_void,
    ) -> c_int {
        // SAFETY: the loader passes a valid record; what it describes is mapped.
        unsafe {
            let search = &mut *search.cast::<Search>();
            let info = &*info;
            let base = info.dlpi_addr as usize;
            let headers = std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize);
            let holds = |h: &libc::Elf64_Phdr, at: usize| {
                let start = base + h.p_vaddr as usize;
                h.p_type == libc::PT_LOAD && at >= start && at - start < h.p_memsz as usize
            };
            if !headers.iter().any(|h| holds(h, search.pc)) {
                return 0;
            }
            let index = headers
                .iter()
                .find(|h| h.p_type == libc::PT_GNU_EH_FRAME)
                .map(|h| (base + h.p_vaddr as usize, h.p_memsz as usize));
            let end = index
                .and_then(|(at, _)| headers.iter().find(|h| holds(h, at)))
                .map_or(0, |h| base + (h.p_vaddr + h.p_memsz) as usize);
            let build_id = headers
                .iter()
                .filter(|h| h.p_type == libc::PT_NOTE)
                .find_map(|h| gnu_build_id(base + h.p_vaddr as usize, h.p_memsz as usize));
            search.found = Some(Loaded {
                base,
                name: info.dlpi_name,
                index,
                end,
                build_id,
            });
        }
        1
    }
    let mut search = Search { pc, found: None };
    // SAFETY: `visit` has the callback's signature and gets the pointer passed here.
    unsafe { libc::dl_iterate_phdr(Some(visit), (&raw mut search).cast()) };
    search.found.map(Mapping::Elf)
}

/// The first 16 bytes of the build id note.
///
/// # Safety
/// `at` is a mapped note segment of `size` bytes.
unsafe fn gnu_build_id(mut at: usize, size: usize) -> Option<[u8; 16]> {
    let end = at + size;
    while at + 12 <= end {
        let [name, content, kind] = unsafe { (at as *const [u32; 3]).read_unaligned() };
        let content_at = at + 12 + (name as usize).next_multiple_of(4);
        if content_at + content as usize > end {
            return None;
        }
        // SAFETY: inside the note, by the check above.
        if kind == 3 && name == 4 && unsafe { *((at + 12) as *const [u8; 4]) } == *b"GNU\0" {
            let mut id = [0; 16];
            let length = (content as usize).min(16);
            id[..length]
                .copy_from_slice(unsafe { std::slice::from_raw_parts(content_at as _, length) });
            return Some(id);
        }
        at = content_at + (content as usize).next_multiple_of(4);
    }
    None
}

pub fn module_at(pc: usize) -> Option<Module> {
    let loaded = match find(pc)? {
        Mapping::Native(image) => return Some(image.module),
        Mapping::Elf(loaded) => loaded,
    };
    let mut module = Module::new(loaded.base);
    // SAFETY: the loader's names and this process's own link are NUL-terminated.
    unsafe {
        if loaded.name.is_null() || *loaded.name == 0 {
            // The executable has no name in the loader's list.
            let mut path = [0; 1024];
            let n = libc::readlink(
                c"/proc/self/exe".as_ptr(),
                path.as_mut_ptr().cast(),
                path.len() - 1,
            );
            if n > 0 {
                super::push_file_name(&mut module, path.as_ptr());
            }
        } else {
            super::push_file_name(&mut module, loaded.name);
        }
    }
    if let Some(id) = loaded.build_id {
        module.set_guid(id, 0);
    }
    Some(module)
}

/// Reads memory that may not be there. The kernel lets a process read itself this way.
fn word(at: usize) -> Option<usize> {
    let mut value = 0usize;
    let to = libc::iovec {
        iov_base: (&raw mut value).cast(),
        iov_len: size_of::<usize>(),
    };
    let from = libc::iovec {
        iov_base: at as *mut c_void,
        iov_len: size_of::<usize>(),
    };
    // SAFETY: the destination is a local; the kernel checks the source.
    let n = unsafe { libc::process_vm_readv(libc::getpid(), &to, 1, &from, 1, 0) };
    (n == size_of::<usize>() as isize).then_some(value)
}

enum Step {
    Caller,
    End,
    NoRecord,
}

fn step(r: &mut [usize; reg::COUNT], inside: usize) -> Step {
    let loaded = match find(inside) {
        Some(Mapping::Native(image)) => {
            let (offset, above) = (image.frame)(inside + 1);
            return frame_step(r, offset, above);
        }
        Some(Mapping::Elf(loaded)) => loaded,
        None => return Step::NoRecord,
    };
    let Some((index_at, index_size)) = loaded.index else {
        return Step::NoRecord;
    };
    // SAFETY: a mapped, read-only section.
    let index = unsafe { std::slice::from_raw_parts(index_at as *const u8, index_size) };
    let bases = BaseAddresses::default().set_eh_frame_hdr(index_at as u64);
    let Ok(header) = EhFrameHdr::new(index, NativeEndian).parse(&bases, 8) else {
        return Step::NoRecord;
    };
    let Ok(frames_at) = header.eh_frame_ptr().direct() else {
        return Step::NoRecord;
    };
    let frames_at = frames_at as usize;
    if frames_at < loaded.base || frames_at >= loaded.end {
        return Step::NoRecord;
    }
    // SAFETY: from `.eh_frame` to the end of the mapped segment it is in.
    let frames =
        unsafe { std::slice::from_raw_parts(frames_at as *const u8, loaded.end - frames_at) };
    let section = EhFrame::new(frames, NativeEndian);
    let bases = bases.set_eh_frame(frames_at as u64);
    let mut context = UnwindContext::<usize, OnStack>::new_in();
    let fde = header.table().and_then(|table| {
        table
            .fde_for_address(&section, &bases, inside as u64, EhFrame::cie_from_offset)
            .ok()
    });
    let Some(fde) = fde else {
        return Step::NoRecord;
    };
    let Ok(row) = fde.unwind_info_for_address(&section, &bases, &mut context, inside as u64) else {
        return Step::NoRecord;
    };
    let CfaRule::RegisterAndOffset { register, offset } = *row.cfa() else {
        return Step::NoRecord;
    };
    let Some(base) = r.get(register.0 as usize) else {
        return Step::NoRecord;
    };
    let cfa = base.wrapping_add_signed(offset as isize);
    let ret = fde.cie().return_address_register().0 as usize;
    let mut next = *r;
    // On x64 every caller's address is on the stack; the outermost function has no rule for it.
    let mut returns = cfg!(target_arch = "aarch64");
    for (register, rule) in row.registers() {
        let n = register.0 as usize;
        if n >= reg::COUNT {
            continue;
        }
        returns |= n == ret;
        let value = match rule {
            RegisterRule::Offset(o) => word(cfa.wrapping_add_signed(*o as isize)),
            RegisterRule::ValOffset(o) => Some(cfa.wrapping_add_signed(*o as isize)),
            RegisterRule::Register(from) => r.get(from.0 as usize).copied(),
            RegisterRule::Undefined | RegisterRule::SameValue => continue,
            _ => None,
        };
        let Some(value) = value else {
            return Step::NoRecord;
        };
        next[n] = value;
    }
    if !returns {
        return Step::End;
    }
    next[reg::PC] = plain(next[ret]);
    next[reg::STACK] = cfa;
    *r = next;
    Step::Caller
}

fn frame_step(r: &mut [usize; reg::COUNT], offset: Option<usize>, above: usize) -> Step {
    let (slot, fp) = if let Some(offset) = offset {
        (r[reg::STACK].checked_add(offset), r[reg::FRAME])
    } else {
        let frame = r[reg::FRAME];
        let Some(next) = word(frame) else {
            return Step::End;
        };
        (frame.checked_add(8), next)
    };
    let Some(slot) = slot else { return Step::End };
    let Some(ret) = word(slot) else {
        return Step::End;
    };
    let Some(sp) = slot.checked_add(8).and_then(|sp| sp.checked_add(above)) else {
        return Step::End;
    };
    r[reg::PC] = plain(ret);
    r[reg::STACK] = sp;
    r[reg::FRAME] = fp;
    Step::Caller
}

/// A return address without its authentication code.
fn plain(p: usize) -> usize {
    if cfg!(target_arch = "aarch64") {
        p & 0x0000_ffff_ffff_ffff
    } else {
        p
    }
}

pub fn walk(registers: &Registers, limit: usize, emit: &mut dyn FnMut(usize, bool)) {
    let mut r = registers.0;
    for depth in 0..limit {
        let pc = r[reg::PC];
        if pc == 0 {
            return;
        }
        emit(pc, true);
        let before = r[reg::STACK];
        // A return address can be past the end of a function that ends in a call.
        match step(&mut r, pc - usize::from(depth > 0)) {
            Step::End => return,
            Step::Caller => {}
            Step::NoRecord => {
                if let Step::End = frame_step(&mut r, None, 0) {
                    return;
                }
            }
        }
        // Only the first frame of a call that made none can leave the stack where it was.
        if r[reg::STACK] < before || (depth > 0 && r[reg::STACK] == before) {
            return;
        }
    }
}
