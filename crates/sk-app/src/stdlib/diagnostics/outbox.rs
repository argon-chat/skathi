//! Entries waiting to be sent, one file each: `<created ms>-<random>.<category>.entry`, a JSON head
//! line (URL, headers, options) and the body. A sender claims one by renaming it to
//! `….sending-<ms>`, so two processes sharing the folder never send it twice; a claim older than
//! [`STALE_CLAIM`] belonged to a process that died and is put back.

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

const SUFFIX: &str = ".entry";
const CLAIM: &str = ".sending-";
const STALE_CLAIM: Duration = Duration::from_secs(10 * 60);
pub(super) const MAX_CATEGORY: usize = 32;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub entries: usize,
    pub bytes: u64,
    pub age: Duration,
}

pub(super) const LIMITS: Limits = Limits {
    entries: 50,
    bytes: 20 * 1024 * 1024,
    age: Duration::from_secs(30 * 24 * 3600),
};

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Entry {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub category: String,
    pub rewrite_sent_at: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Pending {
    pub name: String,
    pub created: u64,
    pub category: String,
    size: u64,
}

pub(super) struct Claimed {
    path: PathBuf,
    original: PathBuf,
}

pub(super) fn valid_category(category: &str) -> bool {
    !category.is_empty()
        && category.len() <= MAX_CATEGORY
        && category
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// `(created, category)` of an entry's file name.
fn parse(name: &str) -> Option<(u64, &str)> {
    let stem = name.strip_suffix(SUFFIX)?;
    let (id, category) = stem.split_once('.')?;
    let created = id.split_once('-')?.0.parse().ok()?;
    valid_category(category).then_some((created, category))
}

pub(super) struct Store {
    dir: PathBuf,
    limits: Limits,
}

impl Store {
    pub fn new(dir: PathBuf, limits: Limits) -> Store {
        Store { dir, limits }
    }

    /// Writes `entry` whole or not at all, then drops the oldest past the limits.
    pub fn write(&self, entry: &Entry, now_ms: u64) -> io::Result<String> {
        fs::create_dir_all(&self.dir)?;
        let name = format!(
            "{now_ms:013}-{}.{}{SUFFIX}",
            uuid::Uuid::new_v4().simple(),
            entry.category
        );
        let head = serde_json::json!({
            "url": entry.url,
            "headers": entry.headers,
            "rewriteSentAt": entry.rewrite_sent_at,
        });
        let temp = self.dir.join(format!("{name}.tmp"));
        let written = (|| {
            let mut file = fs::File::create(&temp)?;
            file.write_all(head.to_string().as_bytes())?;
            file.write_all(b"\n")?;
            file.write_all(&entry.body)?;
            file.sync_all()
        })();
        if let Err(e) = written.and_then(|()| fs::rename(&temp, self.dir.join(&name))) {
            let _ = fs::remove_file(&temp);
            return Err(e);
        }
        self.prune(now_ms);
        Ok(name)
    }

    /// Oldest first. Puts back stale claims and removes expired entries and abandoned temp files.
    pub fn pending(&self, now_ms: u64) -> Vec<Pending> {
        let Ok(dir) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for item in dir.flatten() {
            let file_name = item.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let mut path = item.path();
            let restored;
            let name = match name.rsplit_once(CLAIM) {
                Some((stem, at)) => {
                    let claimed = at.parse::<u64>().unwrap_or(0);
                    if now_ms.saturating_sub(claimed) <= STALE_CLAIM.as_millis() as u64 {
                        continue;
                    }
                    restored = format!("{stem}{SUFFIX}");
                    let back = self.dir.join(&restored);
                    if fs::rename(&path, &back).is_err() {
                        continue;
                    }
                    path = back;
                    restored.as_str()
                }
                None => name,
            };
            if name.ends_with(".tmp") {
                let old = item
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > STALE_CLAIM);
                if old {
                    let _ = fs::remove_file(&path);
                }
                continue;
            }
            let Some((created, category)) = parse(name) else {
                continue;
            };
            if now_ms.saturating_sub(created) > self.limits.age.as_millis() as u64 {
                let _ = fs::remove_file(&path);
                continue;
            }
            let size = item.metadata().map_or(0, |m| m.len());
            out.push(Pending {
                name: name.to_string(),
                created,
                category: category.to_string(),
                size,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    fn prune(&self, now_ms: u64) {
        let pending = self.pending(now_ms);
        let mut count = pending.len();
        let mut bytes: u64 = pending.iter().map(|p| p.size).sum();
        for p in &pending {
            if count <= self.limits.entries && bytes <= self.limits.bytes {
                break;
            }
            if fs::remove_file(self.dir.join(&p.name)).is_ok() {
                count -= 1;
                bytes = bytes.saturating_sub(p.size);
            }
        }
    }

    /// `None` when another sender took it first.
    pub fn claim(&self, name: &str, now_ms: u64) -> Option<Claimed> {
        let original = self.dir.join(name);
        let stem = name.strip_suffix(SUFFIX)?;
        let path = self.dir.join(format!("{stem}{CLAIM}{now_ms}"));
        fs::rename(&original, &path).ok()?;
        Some(Claimed { path, original })
    }

    pub fn clear(&self) {
        for p in self.pending(u64::MAX / 2) {
            let _ = fs::remove_file(self.dir.join(p.name));
        }
    }
}

impl Claimed {
    pub fn read(&self, category: &str) -> io::Result<Entry> {
        let bytes = fs::read(&self.path)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "an outbox entry is damaged");
        let split = bytes.iter().position(|&b| b == b'\n').ok_or_else(bad)?;
        let head: serde_json::Value = serde_json::from_slice(&bytes[..split]).map_err(|_| bad())?;
        let url = head["url"].as_str().ok_or_else(bad)?.to_string();
        let headers = head["headers"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|pair| {
                        Some((
                            pair.get(0)?.as_str()?.to_string(),
                            pair.get(1)?.as_str()?.to_string(),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Entry {
            url,
            headers,
            body: bytes[split + 1..].to_vec(),
            category: category.to_string(),
            rewrite_sent_at: head["rewriteSentAt"].as_bool().unwrap_or(false),
        })
    }

    /// Back in the queue, to be tried again.
    pub fn release(self) {
        let _ = fs::rename(&self.path, &self.original);
    }

    pub fn finish(self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// The body with the `sent_at` of its first line set to `now`, when that line is a JSON object
/// that has one.
pub(super) fn rewrite_sent_at(body: &[u8], now: &str) -> Option<Vec<u8>> {
    let end = body.iter().position(|&b| b == b'\n').unwrap_or(body.len());
    let mut head: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&body[..end]).ok()?;
    let slot = head.get_mut("sent_at")?;
    *slot = serde_json::Value::String(now.to_string());
    let mut out = serde_json::to_vec(&head).ok()?;
    out.extend_from_slice(&body[end..]);
    Some(out)
}

#[derive(Debug, PartialEq)]
pub(super) enum Outcome {
    /// Answered: delivered, or refused for good.
    Done,
    /// Try again later; the server named when.
    Retry(Option<Duration>),
}

/// `status` 0 is a request that got no response.
pub(super) fn outcome(status: u16, retry_after: Option<&str>, now_ms: u64) -> Outcome {
    match status {
        0 | 408 | 429 | 500..=599 => Outcome::Retry(
            retry_after
                .and_then(|v| delay(v, now_ms))
                .map(|d| d.min(MAX_RETRY_AFTER)),
        ),
        _ => Outcome::Done,
    }
}

/// `Retry-After` as seconds or an IMF-fixdate.
fn delay(value: &str, now_ms: u64) -> Option<Duration> {
    let value = value.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let at = imf_fixdate(value)?;
    Some(Duration::from_millis(at.saturating_sub(now_ms)))
}

/// `Sun, 06 Nov 1994 08:49:37 GMT` in milliseconds since the epoch.
fn imf_fixdate(value: &str) -> Option<u64> {
    let mut parts = value.split_ascii_whitespace();
    let (_, day, month, year, clock, zone) = (
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
        parts.next()?,
    );
    if zone != "GMT" {
        return None;
    }
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS.iter().position(|m| *m == month)? as i64 + 1;
    let (day, year): (i64, i64) = (day.parse().ok()?, year.parse().ok()?);
    let mut clock = clock.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, s) = (clock.next()??, clock.next()??, clock.next()??);
    let secs = days_from_civil(year, month, day) * 86_400 + h * 3600 + m * 60 + s;
    u64::try_from(secs).ok().map(|s| s * 1000)
}

// Howard Hinnant's days_from_civil.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `2024-05-01T12:00:00.000Z`.
pub(super) fn rfc3339(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60,
        ms % 1000
    )
}

/// 1 s after the first failure, doubling to 5 min.
pub(super) fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.saturating_sub(1).min(9)).min(Duration::from_secs(300))
}

#[cfg(test)]
mod tests;
