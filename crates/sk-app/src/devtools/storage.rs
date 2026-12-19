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
