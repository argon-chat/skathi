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
    local: IsolateLocal,
}

/// Opens the app's handle to a partition, even while no isolate holds it.
pub fn isolate_partition(id: &str) -> Result<IsolatePartition, String> {
    #[cfg(feature = "storages")]
    {
        let data = sk_storage::partition::Roots::installed(super::data_dir())?.handle(id)?;
        Ok(IsolatePartition {
            id: id.into(),
            cookies: IsolateCookies(data.cookies()),
            local: IsolateLocal {
                gate: gate(id),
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
    pub fn local(&self) -> &IsolateLocal {
        &self.local
    }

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
        #[cfg(feature = "storages")]
        {
            let wants = |kind| kinds.is_none_or(|k| k.contains(&kind));
            let (local, idb, cache) = (
                wants(PartitionKind::Local),
                cfg!(feature = "indexeddb") && wants(PartitionKind::IndexedDB),
                wants(PartitionKind::Cache),
            );
            if local || idb || cache {
                self.local
                    .run(StorageOp::ClearSelected { local, idb, cache })
                    .map_err(|why| {
                        if wants(PartitionKind::Cookies) {
                            format!("{why}. Cookies were left unchanged")
                        } else {
                            why
                        }
                    })?;
            }
            if wants(PartitionKind::Cookies) {
                self.data
                    .clear_cookies()
                    .map_err(|e| format!("cookies: {e}"))?;
            }
            Ok(())
        }
        #[cfg(not(feature = "storages"))]
        {
            let _ = kinds;
            Err(UNSUPPORTED.into())
        }
    }

    pub fn delete(&self) -> Result<(), String> {
        #[cfg(feature = "storages")]
        let _guard = self.local.gate.lock().unwrap();
        let holders = HOLDERS.lock().unwrap();
        if holders.contains_key(&self.id) {
            return Err("Terminate all isolates using the partition before deleting it".into());
        }
        drop(holders);
        #[cfg(feature = "storages")]
        return self.data.delete();
        #[cfg(not(feature = "storages"))]
        Err(UNSUPPORTED.into())
    }
}

#[derive(Clone)]
pub struct IsolateLocal {
    #[cfg(feature = "storages")]
    gate: std::sync::Arc<Mutex<()>>,
    #[cfg(feature = "storages")]
    id: String,
    #[cfg(feature = "storages")]
    data: sk_storage::partition::Partition,
}

#[cfg(feature = "storages")]
use sk_storage::file::JsonString;
#[cfg(not(feature = "storages"))]
type JsonString = Vec<u16>;

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum StorageOp {
    ClearSelected {
        local: bool,
        idb: bool,
        cache: bool,
    },
    #[cfg(feature = "indexeddb")]
    DatabaseUsage,
    #[cfg(feature = "indexeddb")]
    ClearDatabases,
    CacheUsage,
    ClearCache,
    Get(JsonString),
    Set(JsonString, JsonString),
    Delete(JsonString),
    Keys,
    Clear,
    Usage,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum StorageReply {
    Value(Option<JsonString>),
    Deleted(bool),
    Keys(Vec<JsonString>),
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
    pub gate: std::sync::Arc<Mutex<()>>,
    pub folders: Folders,
    local: std::sync::OnceLock<Result<sk_storage::partition::Local, String>>,
    cache: Mutex<Option<std::sync::Arc<sk_runtime::redjs::webapi::http::cache::Cache>>>,
    #[cfg(feature = "indexeddb")]
    idb: Mutex<Option<sk_runtime::redjs::webapi::indexeddb::Partition>>,
}

#[cfg(feature = "storages")]
impl Disk {
    pub fn new(folders: Folders, gate: std::sync::Arc<Mutex<()>>) -> Self {
        Self {
            gate,
            folders,
            local: Default::default(),
            cache: Mutex::default(),
            #[cfg(feature = "indexeddb")]
            idb: Mutex::default(),
        }
    }

    fn encrypted(&self) -> Option<bool> {
        sk_storage::partition::encryption(&self.folders.0, self.folders.2)
    }
    pub fn local(&self) -> Result<&sk_storage::partition::Local, String> {
        self.local
            .get_or_init(|| {
                sk_storage::partition::Local::open(self.folders.0.clone(), self.encrypted())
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
            self.encrypted(),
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
            self.encrypted(),
        )?;
        Ok(slot.insert(cache).clone())
    }

    pub(crate) fn close_helper(&self) -> Result<(), String> {
        if let Some(Ok(local)) = self.local.get() {
            local.area.close();
        }
        self.flush()
    }

    pub fn flush(&self) -> Result<(), String> {
        if let Some(cache) = self.cache.lock().unwrap().as_ref() {
            cache.flush();
        }
        if let Some(Ok(local)) = self.local.get() {
            local.flush()?;
        }
        Ok(())
    }

    pub fn run(&self, op: StorageOp, quotas: Quotas) -> Result<StorageReply, String> {
        if let StorageOp::ClearSelected { local, idb, cache } = op {
            let mut failed = Vec::new();
            let mut clear = |kind: &str, op| {
                if let Err(why) = self.run(op, quotas) {
                    failed.push(format!("{kind}: {why}"))
                }
            };
            #[cfg(feature = "indexeddb")]
            if idb {
                clear("indexedDB", StorageOp::ClearDatabases);
            }
            #[cfg(not(feature = "indexeddb"))]
            let _ = idb;
            if cache {
                clear("cache", StorageOp::ClearCache);
            }
            if local {
                clear("local", StorageOp::Clear);
            }
            return if failed.is_empty() {
                Ok(StorageReply::Done)
            } else {
                Err(failed.join(", "))
            };
        }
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
                sk_storage::http_cache::partition(dir, u64::MAX, self.encrypted())?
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
            StorageOp::CacheUsage | StorageOp::ClearCache | StorageOp::ClearSelected { .. } => {
                unreachable!()
            }
            #[cfg(feature = "indexeddb")]
            StorageOp::DatabaseUsage | StorageOp::ClearDatabases => unreachable!(),
            StorageOp::Get(k) => StorageReply::Value(area.get_utf16(&k.0).map(JsonString)),
            StorageOp::Keys => {
                StorageReply::Keys(area.keys_utf16().into_iter().map(JsonString).collect())
            }
            StorageOp::Usage => StorageReply::Bytes(area.usage() as u64),
            StorageOp::Set(k, v) => {
                area.set_utf16(
                    &k.0,
                    v.0,
                    quotas
                        .local
                        .unwrap_or(sk_runtime::redjs::webapi::storage::MAX_AREA_BYTES),
                )?;
                StorageReply::Done
            }
            StorageOp::Delete(k) => StorageReply::Deleted(area.delete_utf16(&k.0)?),
            StorageOp::Clear => {
                area.clear()?;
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
            let _guard = self.gate.lock().unwrap();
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
                    disk = Some(d.clone());
                }
                quotas.local = quotas.local.or(holder.quotas.local);
                quotas.idb = quotas.idb.or(holder.quotas.idb);
                quotas.cache = quotas.cache.or(holder.quotas.cache);
            }
            drop(holders);
            if let Some(disk) = disk {
                return disk.run(op, quotas);
            }
            let disk = Disk::new(self.data.folders(), self.gate.clone());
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
        Ok(self
            .get_utf16(key.encode_utf16().collect())?
            .map(|v| String::from_utf16_lossy(&v)))
    }
    /// Look up a key by its exact UTF-16 spelling.
    pub fn get_utf16(&self, key: Vec<u16>) -> Result<Option<Vec<u16>>, String> {
        match self.run(StorageOp::Get(key.into()))? {
            StorageReply::Value(v) => Ok(v.map(Into::into)),
            _ => Err(INVALID.into()),
        }
    }
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.set_utf16(key.encode_utf16().collect(), value.encode_utf16().collect())
    }
    /// Store the exact UTF-16 units of both key and value.
    pub fn set_utf16(&self, key: Vec<u16>, value: Vec<u16>) -> Result<(), String> {
        match self.run(StorageOp::Set(key.into(), value.into()))? {
            StorageReply::Done => Ok(()),
            _ => Err(INVALID.into()),
        }
    }
    pub fn delete(&self, key: &str) -> Result<bool, String> {
        self.delete_utf16(key.encode_utf16().collect())
    }
    /// Delete a key by its exact UTF-16 spelling.
    pub fn delete_utf16(&self, key: Vec<u16>) -> Result<bool, String> {
        match self.run(StorageOp::Delete(key.into()))? {
            StorageReply::Deleted(v) => Ok(v),
            _ => Err(INVALID.into()),
        }
    }
    pub fn keys(&self) -> Result<Vec<String>, String> {
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .keys_utf16()?
            .iter()
            .map(|k| String::from_utf16_lossy(k))
            .filter(|key| seen.insert(key.clone()))
            .collect())
    }
    /// List every key in insertion order, including lone surrogates.
    pub fn keys_utf16(&self) -> Result<Vec<Vec<u16>>, String> {
        match self.run(StorageOp::Keys)? {
            StorageReply::Keys(v) => Ok(v.into_iter().map(Into::into).collect()),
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

#[cfg(feature = "storages")]
fn gate(id: &str) -> std::sync::Arc<Mutex<()>> {
    static GATES: Mutex<BTreeMap<String, std::sync::Weak<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut gates = GATES.lock().unwrap();
    if let Some(gate) = gates.get(id).and_then(|g| g.upgrade()) {
        return gate;
    }
    gates.retain(|_, g| g.strong_count() > 0);
    let gate = std::sync::Arc::new(Mutex::new(()));
    gates.insert(id.into(), std::sync::Arc::downgrade(&gate));
    gate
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
        let folders = data.data.folders();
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
            .unwrap_or_else(|| std::sync::Arc::new(Disk::new(folders, data.local.gate.clone())));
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

#[cfg(feature = "storages")]
impl PartitionClaim {
    pub(crate) fn finish_vm(isolate: u64, disk: &Disk) -> Result<(), String> {
        let _guard = disk.gate.lock().unwrap();
        let (cache, idb, last) = {
            let mut holders = HOLDERS.lock().unwrap();
            let Some(live) = holders.values_mut().find(|h| h.contains_key(&isolate)) else {
                return Ok(());
            };
            let holder = live.get_mut(&isolate).unwrap();
            holder.quotas = Quotas::default();
            holder.disk.take();
            (
                live.values().any(|h| h.quotas.cache.is_some()),
                live.values().any(|h| h.quotas.idb.is_some()),
                !live.values().any(|h| h.disk.is_some()),
            )
        };
        let result = disk.flush();
        if last && let Some(Ok(local)) = disk.local.get() {
            local.stop();
        }
        if !cache {
            disk.cache.lock().unwrap().take();
        }
        #[cfg(feature = "indexeddb")]
        if !idb {
            disk.idb.lock().unwrap().take();
        }
        #[cfg(not(feature = "indexeddb"))]
        let _ = idb;
        result
    }
}

impl Drop for PartitionClaim {
    fn drop(&mut self) {
        let mut holders = HOLDERS.lock().unwrap();
        if let Some(live) = holders.get_mut(&self.id) {
            let removed = live.remove(&self.isolate);
            if live.is_empty() {
                holders.remove(&self.id);
            }
            drop(holders);
            #[cfg(feature = "storages")]
            if let Some(disk) = removed.and_then(|h| h.disk) {
                super::pool_run(Box::new(move || drop(disk)));
            }
            #[cfg(not(feature = "storages"))]
            drop(removed);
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
