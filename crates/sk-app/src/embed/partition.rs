use super::IsolateCookies;
use std::collections::BTreeMap;
use std::sync::Mutex;

#[cfg(not(feature = "storages"))]
const UNSUPPORTED: &str = "Build the host with the storages feature to use isolate partitions";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PartitionKind {
    Cookies,
    Local,
    IndexedDB,
    Cache,
}

#[derive(Default)]
pub struct PartitionUsage {
    pub cookies: u64,
    pub local: u64,
    pub indexed_db: u64,
    pub cache: u64,
}

#[derive(Clone)]
pub struct IsolatePartition {
    id: String,
    #[cfg(feature = "storages")]
    data: sk_storage::partition::Partition,
    pub cookies: IsolateCookies,
}

/// Opens the app's handle to a partition, even while no isolate holds it.
pub fn isolate_partition(id: &str) -> Result<IsolatePartition, String> {
    #[cfg(feature = "storages")]
    {
        let data = sk_storage::partition::Roots::installed(super::data_dir())?.open(id)?;
        Ok(IsolatePartition {
            id: id.into(),
            cookies: IsolateCookies(data.cookies()),
            data,
        })
    }
    #[cfg(not(feature = "storages"))]
    {
        let _ = id;
        Err(UNSUPPORTED.into())
    }
}

/// IDs of partitions with data on disk.
pub fn isolate_partitions() -> Result<Vec<String>, String> {
    #[cfg(feature = "storages")]
    return sk_storage::partition::Roots::installed(super::data_dir())?.list();
    #[cfg(not(feature = "storages"))]
    Err(UNSUPPORTED.into())
}

impl IsolatePartition {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn usage(&self) -> Result<PartitionUsage, String> {
        #[cfg(feature = "storages")]
        return Ok(PartitionUsage {
            cookies: self.data.cookie_bytes()?,
            ..PartitionUsage::default()
        });
        #[cfg(not(feature = "storages"))]
        Err(UNSUPPORTED.into())
    }

    /// Pass None to clear all kinds, including data in live isolates.
    pub fn clear(&self, kinds: Option<&[PartitionKind]>) -> Result<(), String> {
        if kinds.is_none_or(|k| k.contains(&PartitionKind::Cookies)) {
            #[cfg(feature = "storages")]
            self.data.clear_cookies()?;
            #[cfg(not(feature = "storages"))]
            return Err(UNSUPPORTED.into());
        }
        Ok(())
    }

    pub fn delete(&self) -> Result<(), String> {
        let holders = HOLDERS.lock().unwrap();
        if holders.contains_key(&self.id) {
            return Err("Terminate all isolates using the partition before deleting it".into());
        }
        #[cfg(feature = "storages")]
        return self.data.delete();
        #[cfg(not(feature = "storages"))]
        Err(UNSUPPORTED.into())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    CookiesOnly,
    App,
    Helper,
}

static HOLDERS: Mutex<BTreeMap<String, BTreeMap<u64, Access>>> = Mutex::new(BTreeMap::new());

pub(crate) struct PartitionClaim {
    id: String,
    isolate: u64,
}

impl PartitionClaim {
    pub(crate) fn open(&self) -> Result<IsolatePartition, String> {
        isolate_partition(&self.id)
    }

    pub(crate) fn acquire(
        id: Option<&str>,
        isolate: u64,
        level: &str,
        disk: bool,
    ) -> Result<Option<Self>, &'static str> {
        let Some(id) = id else {
            return if disk {
                Err("Set a partition to grant disk storage or cache")
            } else {
                Ok(None)
            };
        };
        let access = if !disk {
            Access::CookiesOnly
        } else if level == "process" {
            Access::Helper
        } else {
            Access::App
        };
        let mut holders = HOLDERS.lock().unwrap();
        let live = holders.entry(id.into()).or_default();
        if access != Access::CookiesOnly
            && live
                .values()
                .any(|&a| a == Access::Helper || (a == Access::App && access == Access::Helper))
        {
            return Err("Another process holds this partition's storage. Terminate its isolates before opening it here.");
        }
        live.insert(isolate, access);
        Ok(Some(Self {
            id: id.into(),
            isolate,
        }))
    }
}

impl Drop for PartitionClaim {
    fn drop(&mut self) {
        let mut holders = HOLDERS.lock().unwrap();
        let id = &self.id;
        if let Some(live) = holders.get_mut(id) {
            live.remove(&self.isolate);
            if live.is_empty() {
                holders.remove(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_disk_grants_claim_a_process_and_release_on_exit() {
        let acquire =
            |isolate, level, disk| PartitionClaim::acquire(Some("claims"), isolate, level, disk);
        assert!(PartitionClaim::acquire(None, 1, "vm", true).is_err());
        assert!(PartitionClaim::acquire(None, 2, "process", true).is_err());
        let cookies = acquire(3, "process", false).unwrap();
        let a = acquire(4, "vm", true).unwrap();
        let b = acquire(5, "vm", true).unwrap();
        assert!(acquire(6, "process", true).is_err());
        drop(a);
        assert!(acquire(6, "process", true).is_err());
        drop(b);
        let helper = acquire(6, "process", true).unwrap();
        assert!(acquire(7, "vm", true).is_err());
        assert!(acquire(8, "process", true).is_err());
        assert!(acquire(9, "process", false).is_ok());
        drop(helper);
        assert!(acquire(8, "process", true).is_ok());
        drop(cookies);
        assert!(!HOLDERS.lock().unwrap().contains_key("claims"));
    }
}
