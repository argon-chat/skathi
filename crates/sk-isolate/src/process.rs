use std::{fs::File, io, path::Path};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

pub struct Spawned {
    pub child: Child,
    pub input: File,
    pub output: File,
}

pub fn spawn(memory: Option<u64>) -> io::Result<Spawned> {
    launch(&std::env::current_exe()?, memory)
}

pub const FLAG: &str = "--sk-isolate";
