use super::binding::{error, keys_of, prop, sequence, text};
use super::*;
use redjs::glue;

pub(super) struct Support {
    pub unavailable: Option<&'static str>,
    pub jit: bool,
    pub wasm: bool,
    pub memory: &'static str,
    pub task_time: bool,
}
pub(super) fn support(level: &str) -> Support {
    let unavailable = unavailable(level);
    let available = unavailable.is_none();
    let features = unsafe { glue::rjs_source_features() };
    Support {
        unavailable,
        jit: available && level != "process" && !cfg!(feature = "no-jit") && features & 1 != 0,
        wasm: available && !cfg!(feature = "no-wasm") && features & 2 != 0,
        memory: if !available {
            "none"
        } else if level == "process" {
            sk_isolate::process::memory_mode()
        } else {
            "soft"
        },
        task_time: available,
    }
}

pub(super) fn backend(
    level: &str,
    id: u64,
    app: redjs::context::ContextId,
    budget: Arc<Budget>,
    grants: &Grants,
) -> Result<Arc<dyn Backend>, &'static str> {
    match level {
        "vm" => Ok(vm::Vm::new(id, app, budget, grants.task_time)),
        "process" => Ok(process::Process::reserve(id, app, budget)?),
        _ => unreachable!("validated available isolation level"),
    }
}

fn unavailable(level: &str) -> Option<&'static str> {
    if !redjs::module_loader::source_available() {
        return Some("This host was built without an interpreter and cannot run plugin source. Build it without no-interpreter to use isolates.");
    }
    match level {
        "vm" => None,
        "realm" => Some("This host does not provide realm isolation."),
        "process" if !crate::isolator::enabled() => Some(if cfg!(feature = "c_api") {
            "Process isolates need a host executable that routes its helper mode. Start the app from a Skathi host executable, or from a Rust main that calls skathi::isolator::run_helper_if_requested() first."
        } else {
            "Call skathi::isolator::run_helper_if_requested() first in main to enable process isolates."
        }),
        "process" if !sk_isolate::process::available() => {
            Some("Process isolates are unavailable under the macOS App Sandbox.")
        }
        "process" => None,
        _ => Some("Unknown isolation level."),
    }
}

pub(super) struct Options {
    pub level: String,
    pub grants: Grants,
    pub expose: HashMap<(String, String), Root>,
    pub resolver: Option<Root>,
}

pub(super) unsafe fn options(g: G, id: u64, v: u64) -> Result<Options, u64> {
    unsafe {
        let c = Context::from_raw(g);
        let get = |key| prop(&c, v, key);
        let name = match get("name")? {
            UNDEF => format!("isolate-{id}"),
            v => text(g, v, "Isolate name")?,
        };
        let fail = |code, msg: &str| error(g, id, &name, code, msg);
        let level = text(g, get("level")?, "Isolate level")?;
        if let Some(why) = unavailable(&level) {
            return Err(fail("unsupported", why));
        }
        for key in ["net", "fs"] {
            if get(key)? != UNDEF {
                return Err(fail(
                    "unsupported",
                    &format!("This host does not support the {key} option"),
                ));
            }
        }
        let mut modules = Vec::new();
        let mut functions = BTreeMap::new();
        for v in sequence(g, get("modules")?, "modules")? {
            let key = text(g, v.v, "Module specifier")?;
            if let Some(std) = key.strip_prefix("skathi:") {
                if matches!(std, "fs" | "network") {
                    return Err(fail(
                        "unsupported",
                        &format!("The {key} grant is unavailable"),
                    ));
                }
                if !super::super::ISOLATE_MODULES.contains(&std) {
                    return Err(fail("denied", &format!("An isolate cannot import {key}")));
                }
            } else if let Some(native) = key.strip_prefix("native:") {
                let names = crate::embed::isolate_exports(native)
                    .ok_or_else(|| fail("unsupported", &format!("The host has no module {key}")))?;
                functions.insert(key.clone(), names);
            } else {
                return Err(fail("denied", &format!("Unknown module grant {key}")));
            }
            if !modules.contains(&key) {
                modules.push(key);
            }
        }
        let mut expose = HashMap::new();
        let obj = get("expose")?;
        if obj != UNDEF {
            for ns in keys_of(g, obj)? {
                let target = prop(&c, obj, &ns)?;
                let key = format!("host:{ns}");
                let names = keys_of(g, target)?;
                for name in &names {
                    let f = prop(&c, target, name)?;
                    if kind(g, f) != KIND_FUNCTION {
                        return Err(error_value(
                            g,
                            1,
                            &format!("{key}.{name} must be a function"),
                        ));
                    }
                    expose.insert((key.clone(), name.clone()), Root::new(g, f));
                }
                functions.insert(key, names);
            }
        }
        let resolver = match get("resolve")? {
            UNDEF => None,
            f if kind(g, f) == KIND_FUNCTION => Some(Root::new(g, f)),
            _ => return Err(error_value(g, 1, "resolve must be a function")),
        };
        let limits = get("limits")?;
        let limit = |name| -> Result<Option<u64>, u64> {
            if limits == UNDEF {
                return Ok(None);
            }
            let v = prop(&c, limits, name)?;
            if v == UNDEF {
                return Ok(None);
            }
            let Some(n) = Value(v)
                .as_number()
                .filter(|n| n.fract() == 0. && (1.0..=9_007_199_254_740_991.0).contains(n))
            else {
                return Err(error_value(
                    g,
                    2,
                    &format!("{name} must be a positive safe integer"),
                ));
            };
            Ok(Some(n as u64))
        };
        let wasm = match get("wasm")? {
            UNDEF => !cfg!(feature = "no-wasm") && glue::rjs_source_features() & 2 != 0,
            TRUE => {
                if cfg!(feature = "no-wasm") || glue::rjs_source_features() & 2 == 0 {
                    return Err(fail("unsupported", "The host has no WebAssembly"));
                }
                true
            }
            FALSE => false,
            _ => return Err(error_value(g, 1, "wasm must be a boolean")),
        };
        let grants = Grants {
            jit: match get("jit")? {
                UNDEF => false,
                _ if level != "process" => {
                    return Err(fail(
                        "unsupported",
                        "Only process isolates support the jit option",
                    ))
                }
                TRUE if cfg!(feature = "no-jit") => {
                    return Err(fail("unsupported", "This host was built without a JIT"))
                }
                TRUE => true,
                FALSE => false,
                _ => return Err(error_value(g, 1, "jit must be a boolean")),
            },
            memory: limit("memory")?,
            task_time: limit("taskTime")?.map(Duration::from_millis),
            wasm,
            resolve: resolver.is_some(),
            name,
            modules,
            functions,
        };
        Ok(Options {
            level,
            grants,
            resolver,
            expose,
        })
    }
}
