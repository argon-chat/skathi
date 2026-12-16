use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::SystemTime;

use super::{HoldError, Level, Owner};

type Key = (Level, String);
type Request = (Box<dyn Send>, &'static str);

#[derive(Clone, Debug)]
pub struct HoldInfo {
    pub level: Level,
    pub reason: String,
    pub owner: Owner,
    pub since: SystemTime,
    pub backend: &'static str,
}

#[derive(Default)]
struct Group {
    ready: Arc<OnceLock<Result<(), HoldError>>>,
    request: Option<Request>,
    owners: BTreeMap<u64, (Owner, SystemTime)>,
}

#[derive(Default)]
struct Registry {
    next: u64,
    groups: BTreeMap<Key, Group>,
    remote: BTreeMap<u64, HoldInfo>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);

/// A helper's observation never contributes a share of a host OS request.
#[must_use]
pub struct RemoteHold(u64);

impl Drop for RemoteHold {
    fn drop(&mut self) {
        REGISTRY
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remote
            .remove(&self.0);
    }
}

pub fn report(info: HoldInfo) -> RemoteHold {
    let mut registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
    registry.next += 1;
    let id = registry.next;
    registry.remote.insert(id, info);
    RemoteHold(id)
}

pub fn holds() -> Vec<HoldInfo> {
    let registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
    let mut result = registry.remote.values().cloned().collect::<Vec<_>>();
    for ((level, reason), group) in &registry.groups {
        let Some((_, backend)) = &group.request else {
            continue;
        };
        result.extend(group.owners.values().map(|&(owner, since)| HoldInfo {
            level: *level,
            reason: reason.clone(),
            owner,
            since,
            backend,
        }));
    }
    result
}

/// An independent share of a power request, released on drop.
#[must_use]
pub struct Hold {
    key: Key,
    id: u64,
}

impl Hold {
    pub fn details(&self) -> (u64, Level, &str, &'static str) {
        let registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
        let backend = registry.groups[&self.key].request.as_ref().unwrap().1;
        (self.id, self.key.0, &self.key.1, backend)
    }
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

impl Registry {
    fn reserve(&mut self, key: Key, owner: Owner) -> Hold {
        self.next += 1;
        let id = self.next;
        self.groups
            .entry(key.clone())
            .or_default()
            .owners
            .insert(id, (owner, SystemTime::now()));
        Hold { key, id }
    }
}

/// Shares a live request without starting or waiting for a desktop service.
pub fn try_share(level: Level, reason: &str, owner: Owner) -> Option<Hold> {
    let key = (level, reason.to_owned());
    let mut registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
    registry.groups.get(&key)?.request.as_ref()?;
    Some(registry.reserve(key, owner))
}

fn acquire(
    key: Key,
    owner: Owner,
    start: impl FnOnce() -> Result<Request, HoldError>,
) -> Result<Hold, HoldError> {
    let (hold, ready) = {
        let mut registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
        let hold = registry.reserve(key, owner);
        let ready = registry.groups[&hold.key].ready.clone();
        (hold, ready)
    };
    // The reservation keeps this group alive while only callers for its key wait.
    (*ready.get_or_init(|| {
        let request = start()?;
        let mut registry = REGISTRY.lock().unwrap_or_else(|p| p.into_inner());
        registry.groups.get_mut(&hold.key).unwrap().request = Some(request);
        Ok(())
    }))?;
    Ok(hold)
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
        let request = platform::request(level, reason)?;
        #[cfg(target_os = "windows")]
        let backend = "PowerRequest";
        #[cfg(target_os = "macos")]
        let backend = "NSProcessInfo";
        #[cfg(target_os = "linux")]
        let backend = match &request {
            platform::Inhibitor::Portal(_) => "portal",
            platform::Inhibitor::Logind { .. } => "logind",
            platform::Inhibitor::Wayland { .. } => "wayland",
        };
        Ok((Box::new(request), backend))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn slow_acquisition_does_not_block_a_live_group() {
        let _lock = crate::power::TEST_LOCK.lock().unwrap();
        let key = (Level::System, "live export".to_owned());
        let _live = acquire(key.clone(), Owner::Page, || Ok((Box::new(()), "test"))).unwrap();
        let (started, wait) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let slow = std::thread::spawn(move || {
            acquire((Level::Display, "slow export".into()), Owner::Page, || {
                started.send(()).unwrap();
                gate.recv().unwrap();
                Ok((Box::new(()), "test"))
            })
        });
        wait.recv().unwrap();
        let (send, received) = mpsc::channel();
        let fast = std::thread::spawn(move || {
            send.send(acquire(key, Owner::Worker(3), || {
                panic!("duplicate request")
            }))
            .unwrap();
        });
        let result = received.recv_timeout(std::time::Duration::from_secs(2));
        resume.send(()).unwrap();
        drop(slow.join().unwrap().unwrap());
        fast.join().unwrap();
        drop(result.unwrap().unwrap());
    }

    #[test]
    fn only_the_last_owner_releases_the_request() {
        let _lock = crate::power::TEST_LOCK.lock().unwrap();
        let request = Arc::new(());
        let key = (Level::System, "shared export".to_owned());
        let page = acquire(key.clone(), Owner::Page, || {
            Ok((Box::new(request.clone()), "test"))
        })
        .unwrap();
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
