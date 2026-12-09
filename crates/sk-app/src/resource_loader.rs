use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Result as AnyResult};
use futures::channel::oneshot;
use futures::future::BoxFuture;

use gpui::{ResourceLoadOptions, ResourceLoader, SharedUri};
use sk_runtime::redjs::webapi::{cookies::Credentials, http as net};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct RedjsResourceLoader;

impl RedjsResourceLoader {
    pub fn new() -> Self {
        RedjsResourceLoader
    }
}

struct AbortOnDrop(Option<Arc<net::Cancel>>);

impl AbortOnDrop {
    fn done(&mut self) {
        self.0 = None;
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.abort();
        }
    }
}

/// The HTTP cache's cap in MB: `SK_HTTP_CACHE` (`0` or `off` turns it off, a number is the cap), else
/// `sk.config.json`'s `"httpCache": { "maxMB": N }` (`0` or `false` turns it off), else 256.
#[cfg_attr(not(feature = "storages"), allow(dead_code))]
pub fn cache_mb(window_json: Option<&str>) -> u64 {
    if let Ok(v) = std::env::var("SK_HTTP_CACHE") {
        let v = v.trim();
        if v == "0" || v.eq_ignore_ascii_case("off") {
            return 0;
        }
        if let Ok(n) = v.parse::<u64>() {
            return n;
        }
        log::warn!("SK_HTTP_CACHE={v:?} is neither 0/off nor a size in MB; ignored");
    }
    config_mb(window_json).unwrap_or(DEFAULT_CACHE_MB)
}

#[cfg_attr(not(feature = "storages"), allow(dead_code))]
fn config_mb(window_json: Option<&str>) -> Option<u64> {
    window_json
        .and_then(crate::json::parse)
        .and_then(|w| match w.get("httpCache")? {
            crate::json::Json::Bool(false) => Some(0),
            o => o
                .get("maxMB")
                .and_then(crate::json::Json::as_f64)
                .filter(|n| *n >= 0.0)
                .map(|n| n as u64),
        })
}

/// The HTTP cache's cap when neither the environment nor the config names one. A fixed cap is easier
/// for an app to reason about than Chromium's free-disk sizing.
#[cfg_attr(not(feature = "storages"), allow(dead_code))]
const DEFAULT_CACHE_MB: u64 = 256;

impl ResourceLoader for RedjsResourceLoader {
    fn load(
        &self,
        uri: SharedUri,
        options: ResourceLoadOptions,
    ) -> BoxFuture<'static, AnyResult<Vec<u8>>> {
        let request = net::Request {
            method: "GET".into(),
            url: uri.to_string(),
            headers: Vec::new(),
            body: None,
            redirect: net::Redirect::Follow,
            credentials: Credentials::Omit,
            connect_timeout: CONNECT_TIMEOUT,
            io_timeout: options.timeout,
            observer: None,
            cache: net::cache::CacheMode::Default,
        };
        let cancel = net::Cancel::new();
        let (tx, rx) = oneshot::channel();
        #[cfg(sk_devtools)]
        let row = crate::devtools::LoaderRow::start(&request.method, &request.url);
        let started = net::start(
            request,
            (*cancel).clone(),
            Box::new(move |result| {
                #[cfg(sk_devtools)]
                row.finish(&result);
                let _ = tx.send(result);
            }),
        );
        let mut guard = AbortOnDrop(Some(cancel));
        Box::pin(async move {
            started.map_err(|e| anyhow!("{}", e.message))?;
            let result = rx.await.map_err(|_| anyhow!("the request was dropped"))?;
            guard.done();
            let response = result.map_err(|e| anyhow!("{}", e.message))?;
            resource_bytes(response.status, response.body, options.max_bytes)
        })
    }
}

fn resource_bytes(status: u16, body: Vec<u8>, max_bytes: u64) -> AnyResult<Vec<u8>> {
    if !(200..300).contains(&status) {
        let detail = String::from_utf8_lossy(&body[..body.len().min(1024)]);
        anyhow::bail!(
            "HTTP {status}: {}",
            detail.lines().next().unwrap_or_default()
        );
    }
    anyhow::ensure!(
        body.len() as u64 <= max_bytes,
        "resource exceeds the limit of {max_bytes} bytes"
    );
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::{config_mb, resource_bytes};

    #[test]
    fn resource_response_checks_status_and_size() {
        assert_eq!(resource_bytes(200, vec![1; 16], 16).unwrap(), vec![1; 16]);
        assert!(resource_bytes(200, vec![1; 17], 16)
            .unwrap_err()
            .to_string()
            .contains("exceeds the limit"));
        assert_eq!(
            resource_bytes(404, b"not found\nmore details".to_vec(), 16)
                .unwrap_err()
                .to_string(),
            "HTTP 404: not found"
        );
    }

    #[test]
    fn the_config_names_a_cap_turns_the_cache_off_or_says_nothing() {
        let w = |s: &str| config_mb(Some(s));
        assert_eq!(w(r#"{"httpCache":{"maxMB":3}}"#), Some(3));
        assert_eq!(w(r#"{"httpCache":{"maxMB":0}}"#), Some(0));
        assert_eq!(w(r#"{"httpCache":false}"#), Some(0));
        assert_eq!(w(r#"{"httpCache":{"maxMB":-1}}"#), None);
        assert_eq!(w(r#"{"httpCache":true}"#), None);
        assert_eq!(w(r#"{"title":"x"}"#), None);
        assert_eq!(config_mb(None), None);
    }
}
