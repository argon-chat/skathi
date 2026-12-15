use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use ashpd::desktop::inhibit::{InhibitFlags, InhibitProxy};
use ashpd::zbus::{
    self, fdo,
    wire::{OwnedFd, OwnedObjectPath, OwnedVariant, Variant},
    Connection, Proxy,
};
use futures_lite::{future::block_on, StreamExt};

use super::{HoldError, Level};

pub(super) fn system_bus() -> zbus::Result<Connection> {
    static BUS: Mutex<Option<Connection>> = Mutex::new(None);
    let mut slot = BUS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(bus) = slot.as_ref() {
        return Ok(bus.clone());
    }
    let bus = block_on(
        zbus::connection::Builder::system()
            .method_timeout(Duration::from_secs(3))
            .build(),
    )?;
    *slot = Some(bus.clone());
    Ok(bus)
}

fn bus_error(error: zbus::Error) -> HoldError {
    match error {
        zbus::Error::FDO(e)
            if matches!(
                *e,
                fdo::Error::ServiceUnknown(_)
                    | fdo::Error::NameHasNoOwner(_)
                    | fdo::Error::UnknownMethod(_)
                    | fdo::Error::UnknownObject(_)
                    | fdo::Error::UnknownInterface(_)
                    | fdo::Error::NotSupported(_)
            ) =>
        {
            HoldError::Unsupported
        }
        zbus::Error::Connection(..) | zbus::Error::Address(_) | zbus::Error::InterfaceNotFound => {
            HoldError::Unsupported
        }
        _ => HoldError::Refused,
    }
}

fn portal_error(error: ashpd::Error) -> HoldError {
    match error {
        ashpd::Error::PortalNotFound(_) => HoldError::Unsupported,
        ashpd::Error::Zbus(e) | ashpd::Error::Portal(ashpd::PortalError::ZBus(e)) => bus_error(e),
        _ => HoldError::Refused,
    }
}

type Request = Proxy<'static>;

async fn request_proxy(bus: &Connection, path: String) -> Result<Request, HoldError> {
    Proxy::new(
        bus,
        "org.freedesktop.portal.Desktop",
        path,
        "org.freedesktop.portal.Request",
    )
    .await
    .map_err(bus_error)
}

pub(super) enum Inhibitor {
    Portal(Option<Request>),
    Logind { _fd: OwnedFd },
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        if let Self::Portal(request) = self {
            if let Some(request) = request.take() {
                // A stalled bus must not block release on the UI thread.
                static CLOSE: OnceLock<std::sync::mpsc::Sender<Request>> = OnceLock::new();
                let sender = CLOSE.get_or_init(|| {
                    let (tx, rx) = std::sync::mpsc::channel::<Request>();
                    std::thread::spawn(move || {
                        for request in rx {
                            let _ = block_on(request.call_noreply("Close", &()));
                        }
                    });
                    tx
                });
                let _ = sender.send(request);
            }
        }
    }
}

async fn portal(
    proxy: &InhibitProxy,
    flags: InhibitFlags,
    reason: &str,
) -> Result<Inhibitor, HoldError> {
    // A portal can suppress Response when policy denies every flag. Keep the handle
    // before waiting so a timeout can still close the request.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = format!("skathi_power_{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let bus = proxy.connection();
    let sender = bus
        .unique_name()
        .ok_or(HoldError::Unsupported)?
        .trim_start_matches(':')
        .replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = request_proxy(bus, path.clone()).await?;
    let mut responses = request
        .receive_signal("Response")
        .await
        .map_err(bus_error)?;
    let inhibitor = Inhibitor::Portal(Some(request));
    let options = HashMap::from([
        ("handle_token", Variant::from(token.as_str())),
        ("reason", Variant::from(reason)),
    ]);
    let handle: OwnedObjectPath = proxy
        .call("Inhibit", &("", flags.bits(), options))
        .await
        .map_err(bus_error)?;
    if handle.as_str() != path {
        let actual = request_proxy(bus, handle.as_str().to_owned()).await?;
        drop(Inhibitor::Portal(Some(actual)));
        return Err(HoldError::Refused);
    }
    let response = responses.next().await.ok_or(HoldError::Refused)?;
    let (status, _): (u32, HashMap<String, OwnedVariant>) =
        response.body().deserialize().map_err(bus_error)?;
    if status != 0 {
        return Err(HoldError::Refused);
    }
    Ok(inhibitor)
}

async fn bounded<T>(
    work: impl Future<Output = Result<T, HoldError>>,
    limit: Duration,
) -> Result<T, HoldError> {
    futures_lite::future::or(work, async {
        async_io::Timer::after(limit).await;
        Err(HoldError::Refused)
    })
    .await
}

async fn logind(bus: &Connection, reason: &str) -> Result<Inhibitor, HoldError> {
    let proxy = Proxy::new(
        bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await
    .map_err(bus_error)?;
    let who = std::env::current_exe().ok().and_then(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    });
    let fd = proxy
        .call(
            "Inhibit",
            &("idle", who.as_deref().unwrap_or("Skathi"), reason, "block"),
        )
        .await
        .map_err(bus_error)?;
    Ok(Inhibitor::Logind { _fd: fd })
}

fn choose<T>(
    level: Level,
    portal: impl FnOnce(InhibitFlags) -> Result<T, HoldError>,
    logind: impl FnOnce() -> Result<T, HoldError>,
) -> Result<T, HoldError> {
    let flags = match level {
        Level::System => InhibitFlags::SUSPEND,
        Level::Display => InhibitFlags::SUSPEND | InhibitFlags::IDLE,
    };
    match portal(flags) {
        Err(HoldError::Unsupported) if level == Level::System => logind(),
        result => result,
    }
}

pub(super) fn request(level: Level, reason: &str) -> Result<Inhibitor, HoldError> {
    choose(
        level,
        |flags| {
            async_io::block_on(bounded(
                async {
                    let proxy = InhibitProxy::new().await.map_err(portal_error)?;
                    portal(&proxy, flags, reason).await
                },
                Duration::from_secs(5),
            ))
        },
        || block_on(logind(&system_bus().map_err(bus_error)?, reason)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use HoldError::{Refused, Unsupported};

    #[test]
    fn a_silent_portal_drops_its_request_without_bypassing_policy() {
        let handle = std::sync::Arc::new(());
        let request = handle.clone();
        let result = choose(
            Level::System,
            |_| {
                async_io::block_on(bounded(
                    async move {
                        let _held = request;
                        std::future::pending::<Result<(), HoldError>>().await
                    },
                    Duration::from_millis(5),
                ))
            },
            || panic!("unexpected logind request"),
        );
        assert_eq!(result, Err(Refused));
        assert_eq!(std::sync::Arc::strong_count(&handle), 1);
    }

    #[test]
    fn only_a_missing_system_portal_falls_back_to_logind() {
        let missing = |_| Err(Unsupported);
        let unexpected = || panic!("unexpected logind request");
        assert_eq!(
            choose(Level::Display, Ok, unexpected),
            Ok(InhibitFlags::SUSPEND | InhibitFlags::IDLE)
        );
        assert_eq!(
            choose(Level::System, Ok, unexpected),
            Ok(InhibitFlags::SUSPEND)
        );
        assert_eq!(
            choose(Level::System, missing, || Ok(InhibitFlags::IDLE)),
            Ok(InhibitFlags::IDLE)
        );
        assert_eq!(
            choose(Level::System, missing, || Err(Unsupported)),
            Err(Unsupported)
        );
        assert_eq!(
            choose(Level::Display, missing, unexpected),
            Err(Unsupported)
        );
        assert_eq!(
            choose(Level::System, |_| Err(Refused), unexpected),
            Err(Refused)
        );
    }
}
