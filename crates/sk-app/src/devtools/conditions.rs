//! Network throttling and blocked URLs, held for the connection that asked and undone when it closes.

use sk_devtools_proto::network::{Conditions, PRESETS};
use sk_devtools_proto::request::NetConditions;
use sk_runtime::redjs::webapi::http;
use std::sync::{Mutex, Weak};
use std::time::Duration;

struct Held {
    owner: Option<Weak<()>>,
    now: Option<Conditions>,
}

static HELD: Mutex<Held> = Mutex::new(Held {
    owner: None,
    now: None,
});

fn change(mut now: Conditions, args: &NetConditions) -> Result<Conditions, String> {
    if args.reset == Some(true) {
        now = Conditions::default();
    }
    if let Some(id) = args.preset.as_deref() {
        let blocked = std::mem::take(&mut now.blocked);
        now = match (id, PRESETS.iter().find(|p| p.id == id)) {
            (_, Some(p)) => Conditions {
                latency: p.latency,
                download: Some(p.download),
                upload: Some(p.upload),
                ..Default::default()
            },
            ("offline", _) => Conditions {
                offline: true,
                ..Default::default()
            },
            ("none", _) => Conditions::default(),
            _ => {
                return Err(format!(
                    "unknown preset {id:?}: use none, offline, slow-3g or fast-3g"
                ))
            }
        };
        now.blocked = blocked;
    }
    if let Some(offline) = args.offline {
        now.offline = offline;
    }
    if let Some(ms) = args.latency {
        if !(0. ..=60_000.).contains(&ms) {
            return Err("latency takes 0 to 60000 ms".into());
        }
        now.latency = ms;
    }
    for (asked, rate) in [
        (args.download, &mut now.download),
        (args.upload, &mut now.upload),
    ] {
        if let Some(kbit) = asked {
            if !(0. ..=1e9).contains(&kbit) {
                return Err("download and upload take kbit/s, 0 for no limit".into());
            }
            *rate = Some(kbit).filter(|n| *n > 0.);
        }
    }
    if let Some(patterns) = &args.block {
        now.blocked = patterns.split_whitespace().map(str::to_owned).collect();
    }
    now.preset = if now.offline {
        "offline"
    } else if now.latency == 0. && now.download.is_none() && now.upload.is_none() {
        "none"
    } else {
        PRESETS
            .iter()
            .find(|p| {
                (p.latency, Some(p.download), Some(p.upload))
                    == (now.latency, now.download, now.upload)
            })
            .map_or("custom", |p| p.id)
    }
    .into();
    Ok(now)
}

fn apply(now: &Conditions) {
    let rate = |kbit: Option<f64>| kbit.map(|n| (n * 125.).max(1.) as u64);
    http::set_conditions(Some(http::Conditions {
        offline: now.offline,
        latency: Duration::from_secs_f64(now.latency / 1000.),
        download: rate(now.download),
        upload: rate(now.upload),
        blocked: now.blocked.clone(),
    }));
}

pub(super) fn command(args: &NetConditions, connection: &Weak<()>) -> Result<Conditions, String> {
    let mut held = HELD.lock().unwrap();
    let old = held.now.clone().unwrap_or_default();
    let now = change(old.clone(), args)?;
    if (Conditions {
        preset: old.preset.clone(),
        ..now.clone()
    }) != old
    {
        if held.owner.as_ref().is_none_or(|o| o.strong_count() == 0) {
            held.owner = Some(connection.clone());
        }
        apply(&now);
        held.now = Some(now.clone());
    }
    Ok(now)
}

/// Undoes the conditions once the connection that set them is gone.
pub(super) fn release() {
    let mut held = HELD.lock().unwrap();
    if held.owner.as_ref().is_some_and(|o| o.strong_count() == 0) {
        held.owner = None;
        held.now = None;
        http::set_conditions(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_keeps_the_blocked_urls_and_a_changed_one_is_custom() {
        let args = |f: fn(&mut NetConditions)| {
            let mut args = NetConditions::default();
            f(&mut args);
            args
        };
        let now = change(
            Conditions::default(),
            &args(|a| a.block = Some("*/ads/*  tracker.test".into())),
        )
        .unwrap();
        assert_eq!((now.preset.as_str(), now.blocked.len()), ("none", 2));
        let now = change(now, &args(|a| a.preset = Some("slow-3g".into()))).unwrap();
        assert_eq!((now.preset.as_str(), now.blocked.len()), ("slow-3g", 2));
        let now = change(now, &args(|a| a.upload = Some(0.))).unwrap();
        assert_eq!((now.preset.as_str(), now.upload), ("custom", None));
        let now = change(now, &args(|a| a.offline = Some(true))).unwrap();
        assert_eq!(now.preset, "offline");
        assert!(change(now.clone(), &args(|a| a.latency = Some(-1.))).is_err());
        assert!(change(now.clone(), &args(|a| a.preset = Some("2g".into()))).is_err());
        let now = change(now, &args(|a| a.reset = Some(true))).unwrap();
        assert!(now.blocked.is_empty() && now.preset == "none");
    }
}
