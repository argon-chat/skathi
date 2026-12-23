//! Custom URL protocols through Launch Services. An app declares its schemes in its bundle's Info.plist;
//! the user's default among the apps that declare one is what can change at run time.

use std::path::{Path, PathBuf};

use objc2_app_kit::NSWorkspace;
use objc2_foundation::{ns_string, NSArray, NSBundle, NSDictionary, NSString, NSURL};

// NSString and NSURL are toll-free bridged to CFString and CFURL.
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSRegisterURL(url: &NSURL, update: u8) -> i32;
    // NSWorkspace's replacement answers later, and reports success when nothing changed as well.
    fn LSSetDefaultHandlerForURLScheme(scheme: &NSString, bundle_id: &NSString) -> i32;
}

struct App {
    path: PathBuf,
    id: String,
}

impl App {
    fn of(bundle: &NSBundle) -> Option<App> {
        let path = PathBuf::from(bundle.bundlePath().to_string());
        if !path.extension().is_some_and(|e| e == "app") {
            return None;
        }
        Some(App {
            path: canonical(&path),
            id: bundle.bundleIdentifier()?.to_string(),
        })
    }

    fn this() -> Option<App> {
        App::of(&NSBundle::mainBundle())
    }

    /// Launch Services compares bundle identifiers without case.
    fn is(&self, other: &App) -> bool {
        self.id.eq_ignore_ascii_case(&other.id)
    }
}

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

fn link(scheme: &str) -> Option<objc2::rc::Retained<NSURL>> {
    NSURL::URLWithString(&NSString::from_str(&format!("{scheme}:")))
}

/// The apps that can open the scheme, as macOS orders them.
fn candidates(scheme: &str) -> Vec<App> {
    let Some(link) = link(scheme) else {
        return Vec::new();
    };
    NSWorkspace::sharedWorkspace()
        .URLsForApplicationsToOpenURL(&link)
        .iter()
        .filter_map(|url| App::of(&*NSBundle::bundleWithURL(&url)?))
        .collect()
}

fn declares(bundle: &NSBundle, scheme: &str) -> bool {
    let types = bundle
        .objectForInfoDictionaryKey(ns_string!("CFBundleURLTypes"))
        .and_then(|types| types.downcast::<NSArray>().ok());
    types.is_some_and(|types| {
        types
            .iter()
            .filter_map(|kind| kind.downcast::<NSDictionary>().ok())
            .filter_map(|kind| {
                kind.objectForKey(ns_string!("CFBundleURLSchemes"))?
                    .downcast::<NSArray>()
                    .ok()
            })
            .flat_map(|schemes| schemes.to_vec())
            .filter_map(|declared| declared.downcast::<NSString>().ok())
            .any(|declared| declared.to_string().eq_ignore_ascii_case(scheme))
    })
}

fn set_default(scheme: &str, app: &App) -> Result<(), String> {
    // SAFETY: both arguments are live strings, which the function does not keep.
    let status = unsafe {
        LSSetDefaultHandlerForURLScheme(&NSString::from_str(scheme), &NSString::from_str(&app.id))
    };
    match status {
        0 => Ok(()),
        error => Err(format!(
            "macOS refused to change the default app (error {error})"
        )),
    }
}

/// Makes this bundle the user's default for a scheme it declares. `Ok(false)`: macOS took the request, and
/// links do not open this bundle yet.
pub fn register(scheme: &str) -> Result<bool, String> {
    let bundle = NSBundle::mainBundle();
    let Some(this) = App::this() else {
        return Err(format!(
            "macOS opens links only with an app bundle, and this process does not run from one. Add \"{scheme}\" \
             to \"protocols\" in sk.config.json and start the .app that sk build writes; a bundle of your own \
             lists it in CFBundleURLTypes in its Info.plist"
        ));
    };
    if !declares(&bundle, scheme) {
        return Err(format!(
            "this app does not declare \"{scheme}\", and macOS takes schemes only from the bundle. Add it to \
             \"protocols\" in sk.config.json and build the app again; a bundle of your own lists it in \
             CFBundleURLTypes in its Info.plist"
        ));
    }
    let known = || candidates(scheme).iter().any(|app| app.is(&this));
    if !known() {
        // SAFETY: the bundle's URL is live, and the function does not keep it.
        let status = unsafe { LSRegisterURL(&bundle.bundleURL(), 1) };
        // Launch Services registers an app in a temporary folder and never offers it.
        if status != 0 || !known() {
            return Err(format!(
                "macOS does not open links with the app at {}. Move it to the Applications folder and start it \
                 from there",
                this.path.display()
            ));
        }
    }
    set_default(scheme, &this)?;
    Ok(is_registered(scheme))
}

/// Hands the scheme to another app that declares it. The declaration itself cannot be withdrawn, so without
/// such an app links keep opening this one.
pub fn unregister(scheme: &str) -> bool {
    let Some(this) = App::this().filter(|_| is_registered(scheme)) else {
        return false;
    };
    candidates(scheme)
        .iter()
        .find(|app| !app.is(&this))
        .is_some_and(|other| set_default(scheme, other).is_ok() && !is_registered(scheme))
}

pub fn is_registered(scheme: &str) -> bool {
    let (Some(this), Some(link)) = (App::this(), link(scheme)) else {
        return false;
    };
    NSWorkspace::sharedWorkspace()
        .URLForApplicationToOpenURL(&link)
        .and_then(|url| url.path())
        .is_some_and(|path| canonical(Path::new(&path.to_string())) == this.path)
}
