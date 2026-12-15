use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use super::{HoldError, Level, Owner};

type Key = (Level, String);
type Request = Box<dyn Send>;

struct Group {
    _request: Request,
    owners: BTreeMap<u64, (Owner, SystemTime)>,
}

#[derive(Default)]
struct Registry {
    next: u64,
    groups: BTreeMap<Key, Group>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);

/// An independent share of a power request, released on drop.
#[must_use]
pub struct Hold {
    key: Key,
    id: u64,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(group) = registry.groups.get_mut(&self.key) {
            group.owners.remove(&self.id);
            if group.owners.is_empty() {
                let last = registry.groups.remove(&self.key);
                drop(registry);
                drop(last);
            }
        }
    }
}

fn acquire(
    key: Key,
    owner: Owner,
    start: impl FnOnce() -> Result<Request, HoldError>,
) -> Result<Hold, HoldError> {
    // A portal round trip must not block releases on the UI thread.
    static ACQUIRE: Mutex<()> = Mutex::new(());
    let _guard = ACQUIRE.lock().unwrap_or_else(|p| p.into_inner());
    let mut registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
    if !registry.groups.contains_key(&key) {
        drop(registry);
        let request = start()?;
        registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
        registry.groups.insert(
            key.clone(),
            Group {
                _request: request,
                owners: BTreeMap::new(),
            },
        );
    }
    registry.next += 1;
    let id = registry.next;
    registry
        .groups
        .get_mut(&key)
        .unwrap()
        .owners
        .insert(id, (owner, SystemTime::now()));
    Ok(Hold { key, id })
}

/// Requests idle sleep prevention on the calling thread. May wait for a desktop service.
pub fn hold(level: Level, reason: &str, owner: Owner) -> Result<Hold, HoldError> {
    acquire((level, reason.to_owned()), owner, || {
        #[cfg(target_os = "linux")]
        use super::linux as platform;
        #[cfg(target_os = "macos")]
        use super::mac as platform;
        #[cfg(target_os = "windows")]
        use super::win as platform;
        Ok(Box::new(platform::request(level, reason)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn only_the_last_owner_releases_the_request() {
        let request = Arc::new(());
        let key = (Level::System, "shared export".to_owned());
        let page = acquire(key.clone(), Owner::Page, || Ok(Box::new(request.clone()))).unwrap();
        let worker = std::thread::spawn(move || {
            acquire(key, Owner::Worker(7), || panic!("duplicate request")).unwrap()
        })
        .join()
        .unwrap();
        drop(page);
        assert_eq!(Arc::strong_count(&request), 2);
        drop(worker);
        assert_eq!(Arc::strong_count(&request), 1);
    }
}
