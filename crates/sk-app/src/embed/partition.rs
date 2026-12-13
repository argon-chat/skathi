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
    pub local: IsolateLocal,
}

/// Opens the app's handle to a partition, even while no isolate holds it.
pub fn isolate_partition(id: &str) -> Result<IsolatePartition, String> {
    #[cfg(feature = "storages")]
    {
        let data = sk_storage::partition::Roots::installed(super::data_dir())?.open(id)?;
        Ok(IsolatePartition {
            id: id.into(),
            cookies: IsolateCookies(data.cookies()),
            local: IsolateLocal {
                id: id.into(),
                data: data.clone(),
            },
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
            local: self.local.bytes(StorageOp::Usage)?,
            #[cfg(feature = "indexeddb")]
            indexed_db: self.local.bytes(StorageOp::DatabaseUsage)?,
            cache: self.local.bytes(StorageOp::CacheUsage)?,
            #[cfg(not(feature = "indexeddb"))]
            indexed_db: 0,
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
        #[cfg(all(feature = "storages", feature = "indexeddb"))]
        if kinds.is_none_or(|k| k.contains(&PartitionKind::IndexedDB)) {
            self.local.run(StorageOp::ClearDatabases)?;
        }
        #[cfg(feature = "storages")]
        if kinds.is_none_or(|k| k.contains(&PartitionKind::Cache)) {
            self.local.run(StorageOp::ClearCache)?;
        }
        if kinds.is_none_or(|k| k.contains(&PartitionKind::Local)) {
            self.local.clear()?;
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

#[derive(Clone)]
pub struct IsolateLocal {
    #[cfg(feature = "storages")]
    id: String,
    #[cfg(feature = "storages")]
    data: sk_storage::partition::Partition,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum StorageOp {
    #[cfg(feature = "indexeddb")]
    DatabaseUsage,
    #[cfg(feature = "indexeddb")]
    ClearDatabases,
    CacheUsage,
    ClearCache,
    Get(String),
    Set(String, String),
    Delete(String),
    Keys,
    Clear,
    Usage,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum StorageReply {
    Value(Option<String>),
    Deleted(bool),
    Keys(Vec<String>),
    Done,
    Bytes(u64),
}

#[cfg(feature = "storages")]
pub(crate) type Folders = (std::path::PathBuf, std::path::PathBuf, Option<bool>);

#[cfg(feature = "storages")]
#[derive(Default, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub(crate) struct Quotas {
    pub local: Option<usize>,
    pub idb: Option<usize>,
    pub cache: Option<usize>,
}

#[cfg(feature = "storages")]
pub(crate) trait RemoteStorage: Send + Sync {
    fn run(&self, op: StorageOp) -> Result<StorageReply, String>;
}

#[cfg(feature = "storages")]
pub(crate) struct Disk {
    pub folders: Folders,
    local: std::sync::OnceLock<Result<sk_storage::partition::Local, String>>,
    cache: Mutex<Option<std::sync::Arc<sk_runtime::redjs::webapi::http::cache::Cache>>>,
    #[cfg(feature = "indexeddb")]
    idb: Mutex<Option<sk_runtime::redjs::webapi::indexeddb::Partition>>,
}

#[cfg(feature = "storages")]
impl Disk {
    pub fn new(folders: Folders) -> Self {
        Self {
            folders,
            local: Default::default(),
            cache: Mutex::default(),
            #[cfg(feature = "indexeddb")]
            idb: Mutex::default(),
        }
    }

    pub fn local(&self) -> Result<&sk_storage::partition::Local, String> {
        self.local
            .get_or_init(|| {
                sk_storage::partition::Local::open(self.folders.0.clone(), self.folders.2)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    #[cfg(feature = "indexeddb")]
    pub fn databases<T>(
        &self,
        quota: Option<usize>,
        f: impl FnOnce(&sk_runtime::redjs::webapi::indexeddb::Partition) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut slot = self.idb.lock().unwrap();
        if let Some(db) = slot.as_ref() {
            return f(db);
        }
        let db = sk_storage::idb::partition(
            &self.folders.0,
            self.folders.2,
            quota.unwrap_or(64 << 20) as u64,
        )?;
        if quota.is_some() {
            f(slot.insert(db))
        } else {
            f(&db)
        }
    }

    pub fn cache(
        &self,
        quota: usize,
    ) -> Result<std::sync::Arc<sk_runtime::redjs::webapi::http::cache::Cache>, String> {
        let mut slot = self.cache.lock().unwrap();
        if let Some(cache) = slot.as_ref() {
            return Ok(cache.clone());
        }
        let cache = sk_storage::http_cache::partition(
            self.folders.1.join("http"),
            quota as u64,
            self.folders.2,
        )?;
        Ok(slot.insert(cache).clone())
    }

    pub fn pump(&self) {
        if let Some(Ok(local)) = self.local.get() {
            local.pump();
        }
    }
    pub fn flush(&self) {
        if let Some(Ok(local)) = self.local.get() {
            let _ = local.flush();
        }
        if let Some(cache) = self.cache.lock().unwrap().as_ref() {
            cache.flush();
        }
    }

    pub fn run(&self, op: StorageOp, quotas: Quotas) -> Result<StorageReply, String> {
        #[cfg(feature = "indexeddb")]
        if matches!(op, StorageOp::DatabaseUsage | StorageOp::ClearDatabases) {
            let clear = matches!(op, StorageOp::ClearDatabases);
            if quotas.idb.is_none()
                && !self
                    .folders
                    .0
                    .join("idb")
                    .try_exists()
                    .map_err(|e| e.to_string())?
            {
                return Ok(if clear {
                    StorageReply::Done
                } else {
                    StorageReply::Bytes(0)
                });
            }
            return self.databases(quotas.idb, |db| {
                if clear {
                    db.clear().map(|_| StorageReply::Done)
                } else {
                    db.usage().map(StorageReply::Bytes)
                }
            });
        }
        if matches!(op, StorageOp::CacheUsage | StorageOp::ClearCache) {
            let dir = self.folders.1.join("http");
            let clear = matches!(op, StorageOp::ClearCache);
            let cache = if let Some(quota) = quotas.cache {
                self.cache(quota)?
            } else if dir.try_exists().map_err(|e| e.to_string())? {
                sk_storage::http_cache::partition(dir, u64::MAX, self.folders.2)?
            } else {
                return Ok(if clear {
                    StorageReply::Done
                } else {
                    StorageReply::Bytes(0)
                });
            };
            return if clear {
                cache.clear().map(|_| StorageReply::Done)
            } else {
                Ok(StorageReply::Bytes(cache.usage()))
            };
        }
        let local = self.local()?;
        let area = &local.area;
        Ok(match op {
            StorageOp::CacheUsage | StorageOp::ClearCache => unreachable!(),
            #[cfg(feature = "indexeddb")]
            StorageOp::DatabaseUsage | StorageOp::ClearDatabases => unreachable!(),
            StorageOp::Get(k) => StorageReply::Value(area.get(&k)),
            StorageOp::Keys => StorageReply::Keys(area.keys()),
            StorageOp::Usage => StorageReply::Bytes(area.usage() as u64),
            StorageOp::Set(k, v) => {
                area.set(&k, v, quotas.local.unwrap_or(64 << 20))?;
                StorageReply::Done
            }
            StorageOp::Delete(k) => StorageReply::Deleted(area.delete(&k)),
            StorageOp::Clear => {
                area.clear();
                local.flush()?;
                StorageReply::Done
            }
        })
    }
}

const INVALID: &str = "The partition returned an invalid answer";

impl IsolateLocal {
    fn run(&self, op: StorageOp) -> Result<StorageReply, String> {
        #[cfg(feature = "storages")]
        {
            let holders = HOLDERS.lock().unwrap();
            let live = holders.get(&self.id);
            let mut quotas = Quotas::default();
            let mut disk = None;
            for holder in live.into_iter().flat_map(|live| live.values()) {
                if holder.access == Access::Helper {
                    let remote = holder
                        .remote
                        .clone()
                        .ok_or("The partition helper is starting")?;
                    drop(holders);
                    return remote.run(op);
                }
                if let Some(d) = &holder.disk {
                    disk = Some(d.as_ref());
                }
                quotas.local = quotas.local.or(holder.quotas.local);
                quotas.idb = quotas.idb.or(holder.quotas.idb);
                quotas.cache = quotas.cache.or(holder.quotas.cache);
            }
            if let Some(disk) = disk {
                return disk.run(op, quotas);
            }
            let disk = Disk::new(self.data.folders());
            let result = disk.run(op, quotas)?;
            if let Some(Ok(local)) = disk.local.get() {
                local.flush()?;
            }
            Ok(result)
        }
        #[cfg(not(feature = "storages"))]
        {
            let _ = op;
            Err(UNSUPPORTED.into())
        }
    }

    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        match self.run(StorageOp::Get(key.into()))? {
            StorageReply::Value(v) => Ok(v),
            _ => Err(INVALID.into()),
        }
    }
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        match self.run(StorageOp::Set(key.into(), value.into()))? {
            StorageReply::Done => Ok(()),
            _ => Err(INVALID.into()),
        }
    }
    pub fn delete(&self, key: &str) -> Result<bool, String> {
        match self.run(StorageOp::Delete(key.into()))? {
            StorageReply::Deleted(v) => Ok(v),
            _ => Err(INVALID.into()),
        }
    }
    pub fn keys(&self) -> Result<Vec<String>, String> {
        match self.run(StorageOp::Keys)? {
            StorageReply::Keys(v) => Ok(v),
            _ => Err(INVALID.into()),
        }
    }
    pub fn clear(&self) -> Result<(), String> {
        match self.run(StorageOp::Clear)? {
            StorageReply::Done => Ok(()),
            _ => Err(INVALID.into()),
        }
    }
    #[cfg(feature = "storages")]
    fn bytes(&self, op: StorageOp) -> Result<u64, String> {
        match self.run(op)? {
            StorageReply::Bytes(v) => Ok(v),
            _ => Err(INVALID.into()),
        }
    }
}

struct Holder {
    access: Access,
    #[cfg(feature = "storages")]
    quotas: Quotas,
    #[cfg(feature = "storages")]
    disk: Option<std::sync::Arc<Disk>>,
    #[cfg(feature = "storages")]
    remote: Option<std::sync::Arc<dyn RemoteStorage>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Access {
    CookiesOnly,
    App,
    Helper,
}

static HOLDERS: Mutex<BTreeMap<String, BTreeMap<u64, Holder>>> = Mutex::new(BTreeMap::new());

pub(crate) struct PartitionClaim {
    id: String,
    isolate: u64,
}

impl PartitionClaim {
    #[cfg(feature = "storages")]
    pub(crate) fn configure(
        &self,
        data: &IsolatePartition,
        quotas: Quotas,
    ) -> Result<std::sync::Arc<Disk>, String> {
        let mut holders = HOLDERS.lock().unwrap();
        let live = holders.get_mut(&self.id).unwrap();
        for other in live.values() {
            if [
                quotas.local.zip(other.quotas.local),
                quotas.idb.zip(other.quotas.idb),
                quotas.cache.zip(other.quotas.cache),
            ]
            .into_iter()
            .flatten()
            .any(|(a, b)| a != b)
            {
                return Err("Use the same quota as the other isolates sharing this storage".into());
            }
        }
        let disk = live
            .values()
            .find_map(|h| h.disk.clone())
            .unwrap_or_else(|| std::sync::Arc::new(Disk::new(data.data.folders())));
        let holder = live.get_mut(&self.isolate).unwrap();
        holder.quotas = quotas;
        holder.disk = Some(disk.clone());
        Ok(disk)
    }

    #[cfg(feature = "storages")]
    pub(crate) fn attach(isolate: u64, remote: std::sync::Arc<dyn RemoteStorage>) {
        let mut holders = HOLDERS.lock().unwrap();
        if let Some(holder) = holders.values_mut().find_map(|live| live.get_mut(&isolate)) {
            holder.remote = Some(remote);
        }
    }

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
            && live.values().any(|a| {
                a.access == Access::Helper || (a.access == Access::App && access == Access::Helper)
            })
        {
            return Err("Another process holds this partition's storage. Terminate its isolates before opening it here.");
        }
        live.insert(
            isolate,
            Holder {
                access,
                #[cfg(feature = "storages")]
                quotas: Quotas::default(),
                #[cfg(feature = "storages")]
                disk: None,
                #[cfg(feature = "storages")]
                remote: None,
            },
        );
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
            #[cfg(feature = "storages")]
            if let Some(holder) = live.remove(&self.isolate) {
                if let Some(disk) = holder.disk {
                    if !live.values().any(|h| h.quotas.cache.is_some()) {
                        disk.cache.lock().unwrap().take();
                    }
                    if !live.values().any(|h| h.quotas.local.is_some()) {
                        if let Some(Ok(local)) = disk.local.get() {
                            let _ = local.flush();
                        }
                    }
                    #[cfg(feature = "indexeddb")]
                    if !live.values().any(|h| h.quotas.idb.is_some()) {
                        disk.idb.lock().unwrap().take();
                    }
                }
            }
            #[cfg(not(feature = "storages"))]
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
