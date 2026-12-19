use super::wire::{Storage, StorageEntry};
use sk_runtime::{
    redjs::webapi::storage::{self, StorageAction, StorageString},
    JsRuntime,
};

pub(super) fn command(
    area: &str,
    local: bool,
    op: &str,
    key: Option<&str>,
    value: Option<&str>,
) -> Option<Result<Storage, String>> {
    let area = area.to_owned();
    let (action, reply) = match op {
        "list" => (StorageAction::List, None),
        "set" | "remove" => {
            let Some(name) = key else {
                return Some(Err(format!("storage {op} needs a `key`")));
            };
            let k = read(name);
            let key = show(&k);
            if op == "set" {
                let v = read(value.unwrap_or_default());
                let value = show(&v);
                (
                    StorageAction::Set(k, v),
                    Some(Storage::Set {
                        area: area.clone(),
                        key,
                        value,
                    }),
                )
            } else {
                (
                    StorageAction::Remove(k),
                    Some(Storage::Removed {
                        area: area.clone(),
                        key,
                        removed: true,
                    }),
                )
            }
        }
        "clear" => (
            StorageAction::Clear,
            Some(Storage::Cleared {
                area: area.clone(),
                cleared: true,
                length: 0,
            }),
        ),
        _ => {
            return Some(Err(format!(
                "unknown storage op {op:?} — use \"list\", \"set\", \"remove\" or \"clear\""
            )))
        }
    };
    let entries = JsRuntime::with(|rt| {
        if local {
            sk_storage::inspect_local(rt.ctx(), action)
        } else {
            storage::inspect_area(rt.ctx(), false, action)
        }
    })?;
    Some(entries.map_err(String::from).map(|entries| {
        reply.unwrap_or_else(|| Storage::List {
            area,
            length: entries.len(),
            entries: entries
                .iter()
                .map(|(k, v)| StorageEntry {
                    key: show(k),
                    value: show(v),
                })
                .collect(),
        })
    }))
}

// Only runs of backslashes before a surrogate escape need doubling on the UTF-8 wire.
fn surrogate(s: &str) -> Option<u16> {
    let hex = s.strip_prefix('u')?.get(..4)?;
    u16::from_str_radix(hex, 16)
        .ok()
        .filter(|n| (0xd800..=0xdfff).contains(n))
}

fn read(mut s: &str) -> StorageString {
    let mut units = Vec::new();
    while let Some((head, tail)) = s.split_once('\\') {
        units.extend(head.encode_utf16());
        s = tail.trim_start_matches('\\');
        let n = 1 + tail.len() - s.len();
        if let Some(unit) = surrogate(s) {
            units.extend(std::iter::repeat_n(92, n / 2));
            if n % 2 == 1 {
                units.push(unit);
                s = &s[5..];
            }
        } else {
            units.extend(std::iter::repeat_n(92, n));
        }
    }
    units.extend(s.encode_utf16());
    units.into()
}

fn show(value: &StorageString) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    let mut slashes = 0;
    let units = value.units();
    let mut offset = 0;
    for ch in char::decode_utf16(units.iter().copied()) {
        offset += ch.as_ref().map_or(1, |c| c.len_utf16());
        match ch {
            Ok('\\') => slashes += 1,
            Ok(c) => {
                if c == 'u'
                    && slashes > 0
                    && units.get(offset..offset + 4).is_some_and(|hex| {
                        let escape = format!("u{}", String::from_utf16_lossy(hex));
                        surrogate(&escape).is_some()
                    })
                {
                    slashes *= 2;
                }
                text.extend(std::iter::repeat_n('\\', slashes));
                slashes = 0;
                text.push(c);
            }
            Err(e) => {
                text.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                slashes = 0;
                write!(text, "u{:04x}", e.unpaired_surrogate()).unwrap();
            }
        }
    }
    text.extend(std::iter::repeat_n('\\', slashes));
    text
}

#[test]
fn surrogate_keys_round_trip() {
    for s in [
        r"k\ud800",
        r"k\\ud800",
        r"k\\\ud800",
        "k�",
        "k😀",
        r"k\\test",
    ] {
        assert_eq!(show(&read(s)), s);
    }
}
pub(super) fn scoped(
    area: &str,
    global: &str,
    op: &str,
    key: Option<&str>,
    value: Option<&str>,
) -> Result<Storage, String> {
    use super::native::Scope;
    use crate::js::{Result as JsResult, Value};
    use redjs::webapi::util;
    JsRuntime::with(|rt| {
        let js = Scope::new(rt.ctx());
        let storage = js.get(js.c.global(), global);
        if js.c.kind(storage) < 8 {
            return Err(format!(
                "This host has no {global}. Enable storage and retry."
            ));
        }
        let string = |s: &str| {
            // SAFETY: the UTF-16 source is copied into the current context.
            js.keep(Value(unsafe {
                util::js_string16(js.c.raw(), &read(s).units())
            }))
        };
        let display = |v: Value| {
            // SAFETY: v is rooted in this scope and the result owns its units.
            show(
                &unsafe { util::read_string16(js.c.raw(), v.0) }
                    .unwrap_or_default()
                    .into(),
            )
        };
        let area = area.to_owned();
        let length = || js.get(storage, "length").as_number().unwrap_or_default() as usize;
        (|| -> JsResult<Storage> {
            Ok(match op {
                "list" => {
                    let mut entries = vec![];
                    for i in 0..length() {
                        let k = js.call(storage, "key", &[Value::number(i as f64)])?;
                        entries.push(StorageEntry {
                            key: display(k),
                            value: display(js.call(storage, "getItem", &[k])?),
                        });
                    }
                    Storage::List {
                        area,
                        length: entries.len(),
                        entries,
                    }
                }
                "clear" => {
                    js.call(storage, "clear", &[])?;
                    Storage::Cleared {
                        area,
                        cleared: true,
                        length: length(),
                    }
                }
                "set" => {
                    let k = string(key.unwrap_or_default());
                    js.call(storage, "setItem", &[k, string(value.unwrap_or_default())])?;
                    Storage::Set {
                        area,
                        key: display(k),
                        value: display(js.call(storage, "getItem", &[k])?),
                    }
                }
                _ => {
                    let k = string(key.unwrap_or_default());
                    js.call(storage, "removeItem", &[k])?;
                    Storage::Removed {
                        area,
                        key: display(k),
                        removed: true,
                    }
                }
            })
        })()
        .map_err(|e| js.error(e))
    })
}
