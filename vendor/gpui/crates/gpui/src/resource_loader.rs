use crate::SharedUri;
use anyhow::Result;
use futures::future::BoxFuture;
use std::time::Duration;

/// Bounds applied by the host while loading a resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceLoadOptions {
    /// Maximum decoded response size in bytes.
    pub max_bytes: u64,
    /// Maximum time allowed without receiving data.
    pub timeout: Duration,
}

/// Fetches resource bytes using the host application's transport.
pub trait ResourceLoader: Send + Sync + 'static {
    /// Loads a URI, enforcing the supplied size and time limits.
    fn load(
        &self,
        uri: SharedUri,
        options: ResourceLoadOptions,
    ) -> BoxFuture<'static, Result<Vec<u8>>>;
}

impl<F> ResourceLoader for F
where
    F: Fn(SharedUri, ResourceLoadOptions) -> BoxFuture<'static, Result<Vec<u8>>>
        + Send
        + Sync
        + 'static,
{
    fn load(
        &self,
        uri: SharedUri,
        options: ResourceLoadOptions,
    ) -> BoxFuture<'static, Result<Vec<u8>>> {
        self(uri, options)
    }
}

pub(crate) struct NullResourceLoader;

impl ResourceLoader for NullResourceLoader {
    fn load(&self, uri: SharedUri, _: ResourceLoadOptions) -> BoxFuture<'static, Result<Vec<u8>>> {
        Box::pin(async move { anyhow::bail!("No resource loader is installed for {uri}") })
    }
}
