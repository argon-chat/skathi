use crate::json;
use manifest::{MAX_IMAGE_BYTES, MAX_MANIFEST_BYTES};
#[cfg(not(test))]
use sk_mini_runtime::aot::entry::Instance;
use sk_mini_runtime::aot::Image;
use std::io::Read;
use std::path::Path;

#[cfg_attr(windows, path = "native_aot/container.rs")]
#[cfg_attr(target_os = "macos", path = "native_aot/container/macho.rs")]
#[cfg_attr(target_os = "linux", path = "native_aot/container/linux.rs")]
mod container;
pub(crate) mod isolator;
#[path = "native_aot/kernels.rs"]
pub(crate) mod kernels;
#[cfg(all(test, windows))]
#[path = "native_aot/container/macho.rs"]
mod macho;
#[path = "native_aot/manifest.rs"]
pub(crate) mod manifest;
#[path = "native_aot/scripts.rs"]
pub(crate) mod scripts;

#[cfg(test)]
mod tree;

#[cfg(not(test))]
pub(crate) static SOURCE: std::sync::OnceLock<manifest::Source> = std::sync::OnceLock::new();

#[cfg(not(test))]
thread_local! {
    // The main VM owns callbacks whose thread-local trampoline pool can be destroyed first on macOS.
    static APP: std::cell::OnceCell<std::mem::ManuallyDrop<std::cell::RefCell<(Instance<'static>,u32)>>> = const { std::cell::OnceCell::new() };
}

#[cfg(not(test))]
pub(crate) fn boot() -> Result<(), String> {
    APP.with(|app| {
        let mut data = app
            .get()
            .ok_or("Missing mini application image.")?
            .try_borrow_mut()
            .map_err(|_| "Recursive mini application boot.")?;
        let (instance, module) = &mut *data;
        for name in ["__SK_WINDOW__", "document", "Element"] {
            instance.import_global(name)?;
        }
        instance.import_host_globals()?;
        // SAFETY: this is the packaged module, already checked during startup.
        unsafe { instance.evaluate(*module) }
    })
}

#[cfg(not(test))]
pub(crate) fn after_wave() {
    APP.with(|app| {
        if let Some(slot) = app.get()
            && let Ok(mut state) = slot.try_borrow_mut()
        {
            state.0.after_wave();
        }
    });
}

#[cfg(all(sk_devtools, not(test)))]
pub(crate) fn collect_for_inspector() {
    // The FFI collection request would only run at the end of the frame, after the report.
    APP.with(|app| {
        let slot = app.get().expect("running mini application");
        slot.borrow_mut().0.collect(true)
    });
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    if bytes.len() as u64 > max {
        return Err(format!(
            "{} exceeds the size limit of {max} bytes.",
            path.display()
        ));
    }
    Ok(bytes)
}

fn check_image<'a>(
    bytes: &'a [u8],
    text: &str,
    scripts: Option<&str>,
) -> Result<(Image<'a>, manifest::Plan), String> {
    if text.len() as u64 > MAX_MANIFEST_BYTES || bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("The AOT image or manifest exceeds the size limit.".into());
    }
    let metadata = json::parse(text).ok_or("Invalid native AOT manifest JSON.")?;
    manifest::check_scripts(&metadata, scripts)?;
    let (plan, id) = manifest::validate_image(
        &metadata,
        &manifest::preludes(),
        &manifest::digest_hex(bytes),
    )?;
    if manifest::positive_integer(&metadata, "imageBytes", MAX_IMAGE_BYTES as f64)
        != Some(bytes.len() as f64)
    {
        return Err("The AOT image size differs from the manifest.".into());
    }
    let image = Image::parse(bytes)?;
    if image.identity() != &id {
        return Err("The AOT image identity differs from the manifest.".into());
    }
    image.check_application(plan.entry, plan.closed)?;
    Ok((image, plan))
}

pub(super) fn run() -> Result<(), String> {
    #[cfg(all(sk_devtools, not(test)))]
    if sk_desktop::args::process().host.devtools {
        crate::startup::run_standalone_exe();
        return Ok(());
    }
    #[cfg(not(test))]
    if crate::payload::embedded_present() {
        if std::env::var("SK_APP_ENGINE").is_ok_and(|value| value.eq_ignore_ascii_case("jit")) {
            return Err("SK_APP_ENGINE=jit cannot run a Mini AOT app. Unset SK_APP_ENGINE or rebuild with sk build --no-aot to use JavaScriptCore.".into());
        }
        let loaded = crate::payload::get().ok_or("Missing application payload.")?;
        let text = loaded
            .payload
            .native_manifest()
            .ok_or("Missing native AOT manifest.")?;
        let dir = loaded
            .image_directory()
            .ok_or("Missing native image directory.")?;
        let bytes = container::application(&dir)?;
        let scripts = loaded.payload.scripts_native_manifest();
        let (image, plan) = check_image(bytes, text, scripts)?;
        #[cfg(target_os = "linux")]
        let mut images = {
            // SAFETY: the checked image occupies dedicated pages of the retained ELF mapping.
            unsafe { image.enable_execution()? };
            vec![sk_crash::NativeImage::new(
                bytes,
                "app.image",
                None,
                move |pc| image.unwind_frame(pc),
            )]
        };
        if let Some(expected) = &plan.kernel_sha256 {
            kernels::prepare(expected, bytes)?;
        }
        sk_crash::script_starts_after(plan.source.line_offset);
        SOURCE
            .set(plan.source)
            .map_err(|_| "The app image is already loaded.")?;
        if let Some(text) = scripts {
            scripts::prepare(
                text,
                &dir,
                #[cfg(target_os = "linux")]
                &mut images,
            )?;
        }
        #[cfg(target_os = "linux")]
        sk_crash::set_native_images(images);
        let instance = Instance::new(&image)?;
        return APP.with(|app| {
            let slot = app.get_or_init(|| {
                std::mem::ManuallyDrop::new(std::cell::RefCell::new((instance, plan.entry)))
            });
            // SAFETY: APP holds the instance in place on the UI thread through shutdown.
            unsafe {
                let g = slot.borrow_mut().0.context();
                sk_runtime::JsRuntime::from_raw(g).scope(|rt| {
                    rt.install_page_bindings();
                    crate::startup::run_standalone_exe();
                });
            }
            Ok(())
        });
    }
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref() == Some("--sk-compile-kernels".as_ref()) {
        return kernels::answer_query();
    }
    #[cfg(not(test))]
    if command.as_deref() == Some("--sk-host-info".as_ref()) {
        println!("{}", crate::payload::host_info_json());
        return Ok(());
    }
    if command.as_deref() == Some("--sk-check-image".as_ref()) {
        let (Some(image), Some(manifest)) = (args.next(), args.next()) else {
            return Err("Use --sk-check-image <app.image> <app.native.json> [<scripts.native.json> <directory>].".into());
        };
        let scripts = match (args.next(), args.next(), args.next()) {
            (None, None, None) => None,
            (Some(scripts), Some(dir), None) => {
                let bytes = read_limited(Path::new(&scripts), scripts::MAX_MANIFEST_BYTES as u64)?;
                let text =
                    String::from_utf8(bytes).map_err(|_| "The script manifest is not UTF-8.")?;
                Some((text, dir))
            }
            _ => return Err("Supply both the script manifest and its container directory.".into()),
        };
        let text = read_limited(Path::new(&manifest), MAX_MANIFEST_BYTES)?;
        let text =
            std::str::from_utf8(&text).map_err(|_| "The native AOT manifest is not UTF-8.")?;
        let bytes = read_limited(Path::new(&image), MAX_IMAGE_BYTES)?;
        let (image, _) = check_image(&bytes, text, scripts.as_ref().map(|(s, _)| s.as_str()))?;
        if let Some((text, dir)) = scripts {
            scripts::verify(&text, Path::new(&dir))?;
        }
        let table = sk_mini_runtime::aot::RuntimeTable::default();
        let count = table.missing(&image).len();
        if count != 0 {
            let used = image.required_entries().count();
            let registered = table.registered_entries();
            let total = sk_mini_runtime::aot::ENTRY_COUNT;
            println!(
                "The experimental mini runtime lacks {count} of the {used} ABI entries referenced by the image, including shared stubs. The host provides {registered} of {total} entries overall. Execution can stop on an unsupported operation. Use sk build --no-aot to run the app with JavaScriptCore."
            );
        }
        return Ok(());
    }
    Err("This is a bare mini workload. Use sk build --aot to package an app.".into())
}
