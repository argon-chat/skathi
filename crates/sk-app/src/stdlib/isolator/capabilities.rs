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
        jit: available && !cfg!(feature = "no-jit") && features & 1 != 0,
        wasm: available && !cfg!(feature = "no-wasm") && features & 2 != 0,
        memory: if available { "soft" } else { "none" },
        task_time: available,
    }
}

pub(super) fn backend(
    level: &str,
    id: u64,
    app: redjs::context::ContextId,
    budget: Arc<Budget>,
    grants: &Grants,
) -> Arc<dyn Backend> {
    match level {
        "vm" => vm::Vm::new(id, app, budget, grants.task_time),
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
        "process" => Some("This host does not provide process isolation."),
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
        let list = |bag: u64, key: &str| -> Result<Option<Vec<String>>, u64> {
            if bag == UNDEF {
                return Ok(None);
            }
            if kind(g, bag) != KIND_OBJECT {
                return Err(error_value(g, 1, "An isolate grant must be an object"));
            }
            let value = prop(&c, bag, key)?;
            if value == UNDEF {
                return Ok(None);
            }
            sequence(g, value, key)?
                .into_iter()
                .map(|root| text(g, root.v, key))
                .collect::<Result<_, _>>()
                .map(Some)
        };
        let net = get("net")?;
        let fetch = list(net, "fetch")?;
        let websocket = list(net, "websocket")?;
        let network = if fetch.is_none() && websocket.is_none() {
            None
        } else {
            Some(
                isolate::network::NetworkPolicy::new(fetch.as_deref(), websocket.as_deref())
                    .map_err(|why| fail("denied", &why))?,
            )
        };
        let net = NetGrant {
            fetch: fetch.unwrap_or_default(),
            websocket: websocket.unwrap_or_default(),
            tcp: list(net, "tcp")?.unwrap_or_default(),
        };
        let mut permissions = crate::permissions::Permissions::default();
        if !cfg!(feature = "sockets") && !net.tcp.is_empty() {
            return Err(fail(
                "unsupported",
                "Build the host with the sockets feature to grant TCP access",
            ));
        }
        for entry in &net.tcp {
            let rule = crate::permissions::AddressRule::parse(entry).ok_or_else(|| {
                fail(
                    "denied",
                    &format!("Invalid TCP grant {entry:?}. Use a host:port rule."),
                )
            })?;
            if !rule.covered_by(&crate::permissions::current().tcp) {
                return Err(fail(
                    "denied",
                    &format!("TCP grant {entry:?} exceeds the app's network permissions"),
                ));
            }
            permissions.tcp.push(rule);
        }
        let fs = get("fs")?;
        let read = list(fs, "read")?.unwrap_or_default();
        let write = list(fs, "write")?.unwrap_or_default();
        if !cfg!(feature = "fs") && (!read.is_empty() || !write.is_empty()) {
            return Err(fail(
                "unsupported",
                "Build the host with the fs feature to grant filesystem access",
            ));
        }
        if get("jit")? != UNDEF {
            return Err(fail(
                "unsupported",
                "Moderate uses the host's JIT configuration. Omit the jit option.",
            ));
        }
        let mut modules = Vec::new();
        let mut functions = BTreeMap::new();
        for v in sequence(g, get("modules")?, "modules")? {
            let key = text(g, v.v, "Module specifier")?;
            if let Some(std) = key.strip_prefix("skathi:") {
                if std == "network" {
                    if !cfg!(feature = "sockets") {
                        return Err(fail(
                            "unsupported",
                            "Build the host with the sockets feature to grant skathi:network",
                        ));
                    }
                    if permissions.tcp.is_empty() {
                        return Err(fail(
                            "denied",
                            "Grant at least one net.tcp destination to import skathi:network",
                        ));
                    }
                } else if std == "fs" {
                    if !cfg!(feature = "fs") {
                        return Err(fail(
                            "unsupported",
                            "Build the host with the fs feature to grant skathi:fs",
                        ));
                    }
                    if read.is_empty() && write.is_empty() {
                        return Err(fail(
                            "denied",
                            "Grant at least one fs.read or fs.write path to import skathi:fs",
                        ));
                    }
                } else if !super::super::ISOLATE_MODULES.contains(&std) {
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
            permissions,
            fs: FsGrant {
                read,
                write,
                ..FsGrant::default()
            },
            network,
            net,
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
