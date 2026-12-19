use super::binding::{error, keys_of, prop, sequence, text};
use super::*;
use redjs::glue;

pub(super) struct Support {
    pub unavailable: Option<&'static str>,
    pub jit: bool,
    pub wasm: bool,
    pub memory: &'static str,
    pub task_time: bool,
    pub shared: bool,
}
pub(super) fn support(level: &str) -> Support {
    let unavailable = unavailable(level);
    let available = unavailable.is_none();
    let features = unsafe { glue::rjs_source_features() };
    Support {
        unavailable,
        jit: available && level != "process" && !cfg!(feature = "no-jit") && features & 1 != 0,
        wasm: available && level == "process" && !cfg!(feature = "no-wasm") && features & 2 != 0,
        memory: if !available || level == "realm" {
            "none"
        } else if level == "process" {
            sk_isolate::process::memory_mode()
        } else {
            "soft"
        },
        task_time: available,
        shared: available && level != "process",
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
        "realm" => Ok(realm::Realm::new(id, app, budget, grants.task_time)),
        "process" => Ok(process::Process::reserve(id, app, budget)?),
        _ => unreachable!("validated available isolation level"),
    }
}

fn unavailable(level: &str) -> Option<&'static str> {
    if !redjs::module_loader::source_available() {
        return Some("This host was built without an interpreter and cannot run source loaded at run time. Build it without no-interpreter to use isolates.");
    }
    match level {
        "vm" => None,
        "realm" if native_image() => Some("The app runs from a native image, whose VM runs no other source beside it. Use the \"vm\" level, which gives the isolate a VM of its own."),
        "realm" => None,
        "process" if !crate::isolator::enabled() => Some(if cfg!(feature = "c_api") {
            "Call skathi_run_isolate_helper_if_requested() first in main to enable process isolates."
        } else {
            "Call skathi::isolator::run_helper_if_requested() first in main to enable process isolates."
        }),
        "process" => sk_isolate::process::unavailable(),
        _ => Some("Unknown isolation level."),
    }
}

fn native_image() -> bool {
    #[cfg(feature = "native-aot")]
    return redjs::aot::is_active();
    #[cfg(not(feature = "native-aot"))]
    false
}

pub(super) struct Options {
    pub partition: Option<partition::HeldPartition>,
    pub level: String,
    pub grants: Grants,
    pub expose: HashMap<(String, String), Root>,
    pub resolver: Option<Root>,
    pub pools: shared::Claim,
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
        let bag = get("net")?;
        let mut net = NetGrant {
            fetch: list(bag, "fetch")?,
            websocket: list(bag, "websocket")?,
            tcp: list(bag, "tcp")?.unwrap_or_default(),
            ..NetGrant::default()
        };
        if bag != UNDEF {
            let pins = prop(&c, bag, "pins")?;
            if pins != UNDEF {
                if kind(g, pins) != KIND_OBJECT {
                    return Err(error_value(
                        g,
                        1,
                        "net.pins must map origins to certificate fingerprints",
                    ));
                }
                let pins = Root::new(g, pins);
                for name in keys_of(g, pins.v)? {
                    let value = prop(&c, pins.v, &name)?;
                    let fingerprints = if kind(g, value) == KIND_STRING {
                        vec![text(g, value, "certificate fingerprint")?]
                    } else {
                        sequence(g, value, "net.pins entry")?
                            .into_iter()
                            .map(|v| text(g, v.v, "certificate fingerprint"))
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    net.pins.push((name, fingerprints));
                }
            }
            let mode = prop(&c, bag, "cookies")?;
            if mode != UNDEF {
                net.cookies = match text(g, mode, "net.cookies")?.as_str() {
                    "none" => false,
                    "own" => true,
                    _ => return Err(fail("denied", "Set net.cookies to \"none\" or \"own\"")),
                };
            }
        }
        if net.cookies
            && net.fetch.as_ref().is_none_or(Vec::is_empty)
            && net.websocket.as_ref().is_none_or(Vec::is_empty)
        {
            return Err(fail(
                "denied",
                "Add at least one URLPattern to net.fetch or net.websocket to use net.cookies \"own\"",
            ));
        }
        let quota =
            |bag: u64, key: &str, default: usize, max: usize| -> Result<Option<usize>, u64> {
                if bag == UNDEF {
                    return Ok(None);
                }
                if kind(g, bag) != KIND_OBJECT {
                    return Err(fail("denied", "Use an object for storage grants"));
                }
                let value = prop(&c, bag, key)?;
                match value {
                    UNDEF => Ok(None),
                    TRUE => Ok(Some(default)),
                    _ => {
                        if kind(g, value) == KIND_OBJECT {
                            if let Some(n) = Value(prop(&c, value, "quota")?)
                                .as_number()
                                .filter(|n| n.fract() == 0. && (1.0..=max as f64).contains(n))
                            {
                                return Ok(Some(n as usize));
                            }
                        }
                        Err(fail(
                            "denied",
                            &format!(
                                "Set {key} to true or an object with a quota from 1 to {max} bytes"
                            ),
                        ))
                    }
                }
            };
        let storage = get("storage")?;
        let local = quota(storage, "local", 5 << 20, 16 << 20)?;
        let session = quota(storage, "session", 5 << 20, 16 << 20)?;
        let idb = quota(storage, "indexedDB", 64 << 20, 9_007_199_254_740_991)?;
        if idb.is_some() && !cfg!(feature = "indexeddb") {
            return Err(fail(
                "unsupported",
                "Build the host with the indexeddb feature to grant IndexedDB",
            ));
        }
        let cache = quota(bag, "cache", 32 << 20, 9_007_199_254_740_991)?;
        if cache.is_some() && net.fetch.as_ref().is_none_or(Vec::is_empty) {
            return Err(fail(
                "denied",
                "Add at least one URLPattern to net.fetch to grant net.cache",
            ));
        }
        let disk = local.is_some() || idb.is_some() || cache.is_some();
        if (disk || session.is_some()) && !cfg!(feature = "storages") {
            return Err(fail(
                "unsupported",
                "Build the host with the storages feature to grant storage",
            ));
        }
        let key = match get("partition")? {
            UNDEF => None,
            _ if !cfg!(feature = "storages") => {
                return Err(fail(
                    "unsupported",
                    "Build the host with the storages feature to use isolate partitions",
                ))
            }
            value => Some(text(g, value, "partition")?),
        };
        let partition = partition::HeldPartition::open(key.as_deref(), id, &level, disk)
            .map_err(|why| fail("denied", &why))?;
        #[cfg(feature = "storages")]
        let storage = {
            let quotas = crate::embed::Quotas { local, idb, cache };
            let disk = if disk {
                let p = partition.as_ref().unwrap();
                Some(
                    p.claim
                        .configure(&p.data, quotas)
                        .map_err(|why| fail("denied", &why))?,
                )
            } else {
                None
            };
            StorageGrants {
                session,
                quotas,
                folders: disk.as_ref().map(|d| d.folders.clone()),
                disk,
            }
        };
        let jar = net.cookies.then(|| {
            let jar = match &partition {
                Some(p) => p.data.cookies.0.clone(),
                None => Arc::new(redjs::webapi::cookies::CookieJar::new(None)),
            };
            jar as Arc<dyn isolate::network::NetworkCookies>
        });
        net.compile(jar).map_err(|why| fail("denied", &why))?;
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
        }
        let fs = get("fs")?;
        let read = list(fs, "read")?.unwrap_or_default();
        let write = list(fs, "write")?.unwrap_or_default();
        if !cfg!(feature = "fs-policy") && (!read.is_empty() || !write.is_empty()) {
            return Err(fail(
                "unsupported",
                "Build the host with fs or sqlite to grant filesystem access",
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
                    if net.tcp.is_empty() {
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
        let (pools, shared) = shared::options(
            g,
            id,
            get("shared")?,
            limit("shared")?,
            &level,
            &|code: &str, msg: &str| error(g, id, &name, code, msg),
        )?;
        let wasm = match get("wasm")? {
            UNDEF => support(&level).wasm,
            TRUE if level != "process" => return Err(fail(
                "unsupported",
                "WebAssembly loops require a helper that can be stopped. Use a process isolate.",
            )),
            TRUE if !support(&level).wasm => {
                return Err(fail("unsupported", "The host has no WebAssembly"))
            }
            TRUE => true,
            FALSE => false,
            _ => return Err(error_value(g, 1, "wasm must be a boolean")),
        };
        let grants = Grants {
            #[cfg(sk_devtools)]
            inspect_network:crate::devtools::enabled(),
            #[cfg(feature = "storages")]
            storage,
            fs: FsGrant {
                read,
                write,
                ..FsGrant::default()
            },
            net,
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
            memory: match limit("memory")? {
                Some(_) if level == "realm" => {
                    return Err(fail(
                        "unsupported",
                        "A realm shares the app's heap and cannot have a memory limit; use the \"vm\" level for one",
                    ))
                }
                memory => memory,
            },
            start_time: match limit("startTime")? {
                Some(_) if level != "process" => return Err(fail("unsupported", "Only process isolates have a helper startup deadline")),
                value => value.map(Duration::from_millis),
            },
            task_time: limit("taskTime")?.map(Duration::from_millis),
            shared,
            wasm,
            resolve: resolver.is_some(),
            name,
            modules,
            functions,
        };
        // Every getter has run: none of them may have closed or regranted a pool since.
        if let Err(why) = pools.check() {
            return Err(error(g, id, &grants.name, "denied", &why));
        }
        Ok(Options {
            partition,
            level,
            grants,
            resolver,
            expose,
            pools,
        })
    }
}

#[cfg(all(test, not(feature = "storages")))]
#[test]
fn named_partition_needs_storage_even_without_cookie_access() {
    sk_runtime::testing::on_js_thread(|| {
        sk_runtime::JsRuntime::with(|rt| unsafe {
            let c = rt.ctx();
            let ns = Root::new(c.raw(), new_object(c.raw(), UNDEF));
            binding::install(c.raw(), ns.v);
            let input = c.eval("({level:'vm',partition:'example'})").unwrap();
            let err = options(c.raw(), 1, input.0).err().unwrap();
            let code = c.get(Value(err), &c.atom("code")).unwrap();
            assert_eq!(c.read_string(code).unwrap(), "unsupported");
        })
    });
}
