use super::*;
use crate::embed::{self, IsolatePartition, PartitionClaim, PartitionKind, PartitionUsage};

pub(super) struct HeldPartition {
    pub data: IsolatePartition,
    #[cfg_attr(not(feature = "storages"), allow(dead_code))]
    pub claim: PartitionClaim,
}

impl HeldPartition {
    pub fn open(
        id: Option<&str>,
        isolate: u64,
        level: &str,
        disk: bool,
    ) -> Result<Option<Self>, String> {
        let Some(claim) = PartitionClaim::acquire(id, isolate, level, disk)? else {
            return Ok(None);
        };
        let data = claim.open()?;
        Ok(Some(Self { data, claim }))
    }
}

fn brand() -> redjs::capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS
        .get_or_init(|| unsafe { make_host_class::<IsolatePartition>("IsolatePartition") as usize })
        as _
}

unsafe fn receiver(g: G, args: &HostArgs) -> Js<IsolatePartition> {
    unsafe {
        match host_data::<IsolatePartition>(g, brand(), args.this().0) {
            Some(part) => Ok(part.clone()),
            None => type_error(g, "Call this method on an isolate partition"),
        }
    }
}

std_fn!(pub(super) fn open(g, args) {
    let id = string(g, args.arg(0).0, "partition")?;
    let part = match embed::isolate_partition(&id) {
        Ok(part) => part,
        Err(why) => return type_error(g, &why),
    };
    let jar = cookies::object(g, part.cookies.clone());
    let local = host_create(g, local_brand(), prototype(g, "IsolateLocal"), part.local().clone());
    let obj = host_create(g, brand(), prototype(g, "IsolatePartition"), part);
    define(g, obj, "local", local, 1 | 4);
    define(g, obj, "cookies", jar, 1 | 4);
    Ok(obj)
});

unsafe fn run<R: Send + 'static>(
    g: G,
    work: impl FnOnce() -> Result<R, String> + Send + 'static,
    answer: impl FnOnce(G, R) -> Js<u64> + Send + 'static,
) -> u64 {
    let (promise, job) = unsafe {
        tasks::task(
            g,
            "Isolate partition",
            None,
            move || work().map_err(|why| failure::Failure::argument("Error", why)),
            answer,
        )
    };
    embed::pool_run(Box::new(move || job(true)));
    promise
}

std_fn!(pub(super) fn list(g, _args) {
    Ok(run(g, embed::isolate_partitions, |g, ids| {
        let arr = new_array(g);
        for (i, id) in ids.iter().enumerate() {
            set_i(g, arr, i as u32, js_string(g, id));
        }
        Ok(arr)
    }))
});

fn fields(usage: PartitionUsage) -> [(&'static str, u64); 4] {
    [
        ("cookies", usage.cookies),
        ("local", usage.local),
        ("indexedDB", usage.indexed_db),
        ("cache", usage.cache),
    ]
}

#[cfg(sk_devtools)]
pub(super) fn describe(
    out: &mut Vec<(String, crate::json::Json)>,
    part: Option<&IsolatePartition>,
) {
    use crate::json::Json;
    let id = part.map(|p| Json::s(p.id())).unwrap_or(Json::Null);
    let usage = part.and_then(|p| p.usage().ok()).map(|usage| {
        Json::obj(
            fields(usage)
                .into_iter()
                .map(|(k, n)| (k, Json::n(n as f64)))
                .collect(),
        )
    });
    out.push(("partition".into(), id));
    out.push(("usage".into(), usage.unwrap_or(Json::Null)));
}

std_fn!(fn usage(g, args) {
    let part = receiver(g, &args)?;
    Ok(run(g, move || part.usage(), |g, usage| {
        let obj = new_object(g, UNDEF);
        for (key, bytes) in fields(usage) {
            define(g, obj, key, enc_f64(bytes as f64), 0);
        }
        Ok(obj)
    }))
});

unsafe fn kinds(g: G, value: u64) -> Result<Option<Vec<PartitionKind>>, u64> {
    if value == UNDEF {
        return Ok(None);
    }
    unsafe {
        binding::sequence(g, value, "Partition kinds")?
            .into_iter()
            .map(
                |v| match binding::text(g, v.v, "Partition kind")?.as_str() {
                    "cookies" => Ok(PartitionKind::Cookies),
                    "local" => Ok(PartitionKind::Local),
                    "indexedDB" => Ok(PartitionKind::IndexedDB),
                    "cache" => Ok(PartitionKind::Cache),
                    _ => Err(error_value(
                        g,
                        1,
                        "Use cookies, local, indexedDB or cache as a partition kind",
                    )),
                },
            )
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }
}

std_fn!(fn clear(g, args) {
    let part = receiver(g, &args)?;
    let kinds = match kinds(g, args.arg(0).0) {
        Ok(kinds) => kinds,
        Err(e) => return Ok(host::rejected_with(g, e)),
    };
    Ok(run(g, move || part.clear(kinds.as_deref()), |_, ()| Ok(UNDEF)))
});

std_fn!(fn delete(g, args) {
    let part = receiver(g, &args)?;
    Ok(run(g, move || part.delete(), |_, ()| Ok(UNDEF)))
});

pub(super) unsafe fn install(g: G) -> u64 {
    unsafe {
        class(
            g,
            &ClassSpec {
                name: "IsolatePartition",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("usage", 0, usage),
                    ("clear", 0, clear),
                    ("delete", 0, delete),
                ],
                getters: &[],
                accessors: &[],
            },
        )
        .ctor
    }
}

fn local_brand() -> redjs::capi::JSClassRef {
    static CLASS: OnceLock<usize> = OnceLock::new();
    *CLASS
        .get_or_init(|| unsafe { make_host_class::<embed::IsolateLocal>("IsolateLocal") as usize })
        as _
}

unsafe fn local(g: G, args: &HostArgs) -> Js<embed::IsolateLocal> {
    unsafe {
        match host_data::<embed::IsolateLocal>(g, local_brand(), args.this().0) {
            Some(area) => Ok(area.clone()),
            None => type_error(g, "Call this method on a partition's local storage"),
        }
    }
}

unsafe fn units(g: G, value: u64, what: &str) -> Js<Vec<u16>> {
    unsafe {
        if kind(g, value) != KIND_STRING {
            return type_error(g, &format!("{what} must be a string"));
        }
        read_string16(g, value).ok_or(crate::stdlib::support::Thrown)
    }
}

std_fn!(fn local_get(g, args) {
    let area = local(g, &args)?;
    let key = units(g, args.arg(0).0, "key")?;
    Ok(run(g, move || area.get_utf16(key), |g, value| {
        Ok(value.map_or(NULL, |v| js_string16(g, &v)))
    }))
});

std_fn!(fn local_set(g, args) {
    let area = local(g, &args)?;
    let key = units(g, args.arg(0).0, "key")?;
    let value = units(g, args.arg(1).0, "value")?;
    Ok(run(g, move || area.set_utf16(key, value), |_, ()| Ok(UNDEF)))
});

std_fn!(fn local_delete(g, args) {
    let area = local(g, &args)?;
    let key = units(g, args.arg(0).0, "key")?;
    Ok(run(g, move || area.delete_utf16(key), |_, removed| Ok(enc_bool(removed))))
});

std_fn!(fn local_keys(g, args) {
    let area = local(g, &args)?;
    Ok(run(g, move || area.keys_utf16(), |g, keys| {
        let arr = new_array(g);
        for (i, key) in keys.iter().enumerate() {
            set_i(g, arr, i as u32, js_string16(g, key));
        }
        Ok(arr)
    }))
});

std_fn!(fn local_clear(g, args) {
    let area = local(g, &args)?;
    Ok(run(g, move || area.clear(), |_, ()| Ok(UNDEF)))
});

pub(super) unsafe fn install_local(g: G) -> u64 {
    unsafe {
        class(
            g,
            &ClassSpec {
                name: "IsolateLocal",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[
                    ("get", 1, local_get),
                    ("set", 2, local_set),
                    ("delete", 1, local_delete),
                    ("keys", 0, local_keys),
                    ("clear", 0, local_clear),
                ],
                getters: &[],
                accessors: &[],
            },
        )
        .ctor
    }
}
