use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use ashpd::desktop::inhibit::{InhibitFlags, InhibitOptions, InhibitProxy};
use ashpd::zbus::{self, fdo, wire::OwnedFd, Connection, Proxy};
use futures_lite::future::block_on;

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

type Request = ashpd::desktop::Request<()>;

pub(super) enum Inhibitor {
    Portal(Option<Request>),
    Logind { _fd: OwnedFd },
}

impl Drop for Inhibitor {
    fn drop(&mut self) {
        if let Self::Portal(request) = self {
            if let Some(request) = request.take() {
                // A portal may take seconds to answer Close. Never wait for it on the UI thread.
                static CLOSE: OnceLock<std::sync::mpsc::Sender<Request>> = OnceLock::new();
                let sender = CLOSE.get_or_init(|| {
                    let (tx, rx) = std::sync::mpsc::channel::<Request>();
                    std::thread::spawn(move || {
                        for request in rx {
                            let _ = block_on(request.close());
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
    let request = proxy
        .inhibit(None, flags, InhibitOptions::default().set_reason(reason))
        .await
        .map_err(portal_error)?;
    let result = request.response();
    let inhibitor = Inhibitor::Portal(Some(request));
    result.map_err(portal_error)?;
    Ok(inhibitor)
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
            block_on(async {
                let proxy = InhibitProxy::new().await.map_err(portal_error)?;
                portal(&proxy, flags, reason).await
            })
        },
        || block_on(logind(&system_bus().map_err(bus_error)?, reason)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use HoldError::{Refused, Unsupported};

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
