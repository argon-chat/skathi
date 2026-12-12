use super::PAGE;
use redjs::module_loader::{Fetch, ModuleLoader};
use std::cell::Cell;
use std::rc::Rc;

thread_local! {
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn enabled() -> bool {
    ENABLED.get()
}

pub(crate) fn create() -> Rc<dyn ModuleLoader> {
    ENABLED.set(true);
    Rc::new(Loader)
}

struct Loader;

impl ModuleLoader for Loader {
    fn resolve(&self, key: &str, from: &str) -> Result<String, String> {
        if PAGE.with_borrow(|p| p.as_ref().is_some_and(|p| p.modules.contains(key))) {
            return Ok(key.to_owned());
        }
        if key == "sk://app.prod.js" && (from.is_empty() || from == key) {
            return Ok(key.to_owned());
        }
        // The dev compiler has already resolved native:, skathi: and app imports to versioned keys.
        if cfg!(all(feature = "c_api_dev", not(feature = "c_api")))
            && !from.starts_with("managed:")
            && key.starts_with("sk://dev/")
        {
            return Ok(key.to_owned());
        }
        Err(format!("Module {key} has not been supplied for {from}"))
    }

    fn fetch(&self, key: &str, _: &str, request: Fetch) {
        request.reject(&format!("No in-memory source for {key}"));
    }
}
