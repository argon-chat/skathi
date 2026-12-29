use crate::aot_manifest::{self as manifest, MAX_IMAGE_BYTES, MAX_MANIFEST_BYTES};
use crate::json::{self, Json};
#[cfg(not(test))]
use sk_mini_runtime::aot::entry::Instance;
use sk_mini_runtime::aot::Image;
use std::io::Read;
use std::path::Path;

#[path = "native_aot/container.rs"]
#[allow(dead_code)]
mod container;
pub(crate) mod isolator;
#[path = "native_aot/scripts.rs"]
mod scripts;

#[cfg(test)]
mod tree;

#[cfg(not(test))]
thread_local! {
    static APP: std::cell::OnceCell<std::cell::RefCell<(Instance<'static>,u32)>> = const { std::cell::OnceCell::new() };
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
        // SAFETY: this is the executable's linked module, already checked during startup.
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

fn host_info() -> Json {
    Json::obj(vec![
        ("mode", Json::s("prod")),
        ("crate", Json::s(env!("CARGO_PKG_VERSION"))),
        ("skathi", Json::s(env!("SK_PKG_VERSION"))),
        ("protocol", Json::s(env!("SK_RUNTIME_PROTOCOL"))),
        ("variant", Json::s("mini")),
        ("devtools", Json::Bool(cfg!(sk_devtools))),
        (
            "features",
            Json::arr(vec![
                Json::s("native-aot"),
                Json::s("no-jsc"),
                #[cfg(not(sk_devtools))]
                Json::s("no-devtools"),
                #[cfg(feature = "audio")]
                Json::s("audio"),
                #[cfg(feature = "storages")]
                Json::s("storages"),
                #[cfg(feature = "sqlite")]
                Json::s("sqlite"),
            ]),
        ),
        (
            "stdModules",
            Json::arr(crate::std_modules::carried().map(Json::s).collect()),
        ),
        ("jscPin", Json::s(env!("SK_JSC_PIN"))),
        (
            "payloadFormat",
            Json::n(f64::from(sk_payload::bank::FORMAT)),
        ),
        ("profile", Json::s(env!("SK_MINI_PROFILE"))),
        (
            "icu",
            Json::obj(vec![
                ("linked", Json::s(redjs::icu::LINKED.as_str())),
                ("package", redjs::icu::package().map_or(Json::Null, Json::s)),
            ]),
        ),
        ("aot", manifest::host_identity()),
    ])
}

#[test]
fn host_reports_the_compiled_devtools_switch() {
    let info = host_info();
    let modules = info.get("stdModules").unwrap().as_arr().unwrap();
    assert!(!modules.iter().any(|m| m.as_str() == Some("isolator")));
    assert_eq!(
        modules.iter().any(|m| m.as_str() == Some("sqlite")),
        cfg!(feature = "sqlite")
    );
    let features = info.get("features").unwrap().as_arr().unwrap();
    assert_eq!(
        info.get("devtools").and_then(Json::as_bool),
        Some(cfg!(sk_devtools))
    );
    assert_eq!(cfg!(sk_devtools), !cfg!(feature = "no-devtools"));
    assert_eq!(
        features.iter().any(|f| f.as_str() == Some("no-devtools")),
        !cfg!(sk_devtools)
    );
    assert!(!cfg!(sk_debugger));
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

fn check_image<'a>(bytes: &'a [u8], text: &str) -> Result<(Image<'a>, u32), String> {
    if text.len() as u64 > MAX_MANIFEST_BYTES || bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err("The AOT image or manifest exceeds the size limit.".into());
    }
    let metadata = json::parse(text).ok_or("Invalid native AOT manifest JSON.")?;
    let (plan, id) = manifest::validate_image(
        &metadata,
        &manifest::preludes(),
        &manifest::digest_hex(bytes),
    )?;
    if !plan.includes_preludes {
        return Err("The mini host requires the preludes in the native image.".into());
    }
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
    Ok((image, plan.entry))
}

pub(super) fn run() -> Result<(), String> {
    #[cfg(all(sk_devtools, not(test)))]
    if sk_desktop::args::process().host.devtools {
        crate::startup::run_standalone_exe();
        return Ok(());
    }
    if let Some(bytes) = crate::pe_payload::embedded() {
        let payload = sk_payload::Payload::parse(bytes).map_err(|e| e.to_string())?;
        let text = payload
            .native_manifest()
            .ok_or("Missing native AOT manifest.")?;
        let image = container::in_executable(container::APP_SECTION)
            .ok_or("Missing native AOT image sections.")?;
        let (image, module) = check_image(image, text)?;
        #[cfg(not(test))]
        {
            // Resolve the embedded locale pack before the first ICU call in the VM.
            let loaded = crate::payload::get().ok_or("Missing embedded application payload.")?;
            if let Some(text) = payload.scripts_native_manifest() {
                scripts::prepare_mini(
                    text,
                    loaded
                        .dir
                        .as_deref()
                        .ok_or("Missing native script directory.")?,
                )?;
            }
            let instance = Instance::new(&image)?;
            return APP.with(|app| {
                let slot = app.get_or_init(|| std::cell::RefCell::new((instance, module)));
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
        #[cfg(test)]
        {
            let _ = (image, module);
            return Err("Run a packaged application in the standalone host.".into());
        }
    }
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref() == Some("--sk-host-info".as_ref()) {
        println!("{}", host_info().to_json());
        return Ok(());
    }
    if command.as_deref() == Some("--sk-check-image".as_ref()) {
        let (Some(image), Some(manifest)) = (args.next(), args.next()) else {
            return Err("Use --sk-check-image <app.image> <app.native.json> [<scripts.native.json> <directory>].".into());
        };
        match (args.next(), args.next(), args.next()) {
            (None, None, None) => {}
            (Some(scripts), Some(dir), None) => {
                let bytes = read_limited(Path::new(&scripts), scripts::MAX_MANIFEST_BYTES as u64)?;
                let text =
                    std::str::from_utf8(&bytes).map_err(|_| "The script manifest is not UTF-8.")?;
                scripts::prepare_mini(text, Path::new(&dir))?;
            }
            _ => return Err("Supply both the script manifest and its container directory.".into()),
        }
        let text = read_limited(Path::new(&manifest), MAX_MANIFEST_BYTES)?;
        let text =
            std::str::from_utf8(&text).map_err(|_| "The native AOT manifest is not UTF-8.")?;
        let bytes = read_limited(Path::new(&image), MAX_IMAGE_BYTES)?;
        let (image, _) = check_image(&bytes, text)?;
        let table = sk_mini_runtime::aot::RuntimeTable::default();
        let count = table.missing(&image).len();
        if count != 0 {
            let used = image.required_entries().count();
            let registered = table.registered_entries();
            let total = sk_mini_runtime::aot::ENTRY_COUNT;
            println!("The experimental mini runtime lacks {count} of the {used} ABI entries referenced by the image, including shared stubs. The host provides {registered} of {total} entries overall. Execution can stop on an unsupported operation. Use sk build --aot for the standard runtime.");
        }
        return Ok(());
    }
    Err("This is a bare mini workload. Use sk build --mini to check an app image.".into())
}
