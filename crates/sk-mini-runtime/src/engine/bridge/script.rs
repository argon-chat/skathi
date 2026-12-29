use super::{vm, G};
use crate::aot::{entry::Instance, Image};
use redjs::webapi::worker::{ScriptImage, ScriptKind, ScriptRuntime};
use std::cell::Cell;

thread_local! {
    pub(super) static STARTING: Cell<Option<ScriptKind>> = const { Cell::new(None) };
}

struct Script {
    instance: Instance<'static>,
    kind: ScriptKind,
    entry: u32,
}

/// Create a worker or audio worklet on the thread that will run it.
///
/// # Safety
/// The embedder must authenticate the image and keep its executable sections mapped.
pub unsafe fn script_runtime(
    kind: ScriptKind,
    image: ScriptImage,
) -> Result<Box<dyn ScriptRuntime>, String> {
    let parsed = Image::parse(image.bytes)?;
    if parsed.identity() != &image.identity {
        return Err("Script image identity differs from its manifest.".into());
    }
    parsed.check_application(image.entry, false)?;
    STARTING.set(Some(kind));
    let instance = Instance::new(&parsed);
    STARTING.set(None);
    let mut instance = instance?;
    if kind == ScriptKind::Worker {
        instance.enable_worker_termination()?;
    }
    Ok(Box::new(Script {
        instance,
        kind,
        entry: image.entry,
    }))
}

// SAFETY: redjs owns this box on one thread until it has detached the context.
unsafe impl ScriptRuntime for Script {
    fn context(&mut self) -> G {
        unsafe { self.instance.context() }
    }

    fn evaluate(&mut self) -> Result<(), String> {
        self.instance.import_host_globals()?;
        if self.kind == ScriptKind::Worker {
            for name in [
                "postMessage",
                "close",
                "importScripts",
                "addEventListener",
                "removeEventListener",
                "dispatchEvent",
            ] {
                self.instance.import_global(name)?;
            }
            let global = self
                .instance
                .global("__SK_AOT_HOST__")
                .ok_or("Missing worker global.")?;
            // SAFETY: the image roots its global until the worker has detached.
            unsafe { vm(self.context()).bridge.worker_global = Some(global.bits) };
        }
        // SAFETY: the factory has checked the entry and the embedder owns the mapping.
        unsafe { self.instance.evaluate(self.entry) }
    }

    fn after_wave(&mut self) {
        self.instance.after_wave();
    }
}
