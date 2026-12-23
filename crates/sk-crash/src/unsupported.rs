use std::path::Path;

use super::report::Module;

pub struct NativePath;
pub struct Registers;
pub struct Sink;

impl Sink {
    pub fn create_new(_: &NativePath) -> Option<Sink> {
        None
    }
    pub fn replace(_: &NativePath) -> Option<Sink> {
        None
    }
    pub fn append(_: &NativePath) -> Option<Sink> {
        None
    }
    pub fn write(&mut self, _: &[u8]) {}
}

pub fn native_path(_: &Path) -> NativePath {
    NativePath
}
pub fn make_folder(_: &NativePath) {}
pub fn modified(_: &NativePath) -> u64 {
    0
}
pub fn install() {}
pub fn wake_to_prepare() -> bool {
    false
}
pub fn capture() -> Registers {
    Registers
}
pub fn thread_id() -> u64 {
    0
}
pub fn walk(_: &Registers, _: usize, _: &mut dyn FnMut(usize, bool)) {}
pub fn module_at(_: usize) -> Option<Module> {
    None
}
pub fn to_stderr(_: &str) {}
