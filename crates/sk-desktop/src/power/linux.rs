use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use ashpd::desktop::inhibit::{InhibitFlags, InhibitProxy};
use ashpd::zbus::{
    self, fdo,
    wire::{OwnedFd, OwnedObjectPath, OwnedVariant, Variant},
    Connection, MatchRule, MessageStream, Proxy,
};
use futures_lite::StreamExt;

use super::{wayland, HoldError, Level};

const LIMIT: Duration = Duration::from_secs(5);

async fn cached(
    cache: &Mutex<Option<Connection>>,
    connect: impl Future<Output = zbus::Result<Connection>>,
) -> zbus::Result<Connection> {
    let lock = || cache.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(bus) = lock().as_ref().filter(|bus| !bus.is_closed()) {
        return Ok(bus.clone());
    }
    let bus = bounded(connect, LIMIT)
        .await
        .ok_or_else(|| zbus::Error::Failure("System bus connection timed out".into()))??;
    let mut slot = lock();
    if let Some(existing) = slot.as_ref().filter(|bus| !bus.is_closed()) {
        return Ok(existing.clone());
    }
    *slot = Some(bus.clone());
    Ok(bus)
}

pub(super) async fn system_bus() -> zbus::Result<Connection> {
    static BUS: Mutex<Option<Connection>> = Mutex::new(None);
    cached(
        &BUS,
        zbus::connection::Builder::system()
            .method_timeout(Duration::from_secs(3))
            .build(),
    )
    .await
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
    Wayland { _display: wayland::Display },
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
                            let _ = async_io::block_on(bounded(
                                request.call_noreply("Close", &()),
                                LIMIT,
                            ));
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
    connection: Option<&Connection>,
    flags: InhibitFlags,
    reason: &str,
) -> Result<Option<Inhibitor>, HoldError> {
    // A portal can suppress Response when policy denies every flag. Keep the handle
    // before waiting so a timeout can still close the request.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let token = format!("skathi_power_{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let proxy = match connection {
        Some(bus) => InhibitProxy::with_connection(bus.clone()).await,
        None => InhibitProxy::new().await,
    }
    .map_err(portal_error)?;
    let bus = proxy.connection();
    let sender = bus
        .unique_name()
        .ok_or(HoldError::Unsupported)?
        .trim_start_matches(':')
        .replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let request = request_proxy(bus, path.clone()).await?;
    // A portal may signal a different handle before returning it from Inhibit.
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.portal.Request")
        .member("Response")
        .build()
        .map_err(bus_error)?;
    let mut responses = MessageStream::for_match_rule(rule, bus, None)
        .await
        .map_err(bus_error)?;
    let mut inhibitor = Inhibitor::Portal(Some(request));
    let options = HashMap::from([
        ("handle_token", Variant::from(token.as_str())),
        ("reason", Variant::from(reason)),
    ]);
    let reply = proxy
        .call_method("Inhibit", &("", flags.bits(), options))
        .await
        .map_err(bus_error)?;
    let handle: OwnedObjectPath = reply.body().deserialize().map_err(bus_error)?;
    if handle.as_str() != path {
        let actual = request_proxy(bus, handle.as_str().to_owned()).await?;
        if let Inhibitor::Portal(request) = &mut inhibitor {
            *request = Some(actual);
        }
    }
    while let Some(response) = responses.next().await {
        let response = response.map_err(bus_error)?;
        let header = response.header();
        if header.sender() != reply.header().sender()
            || header.path().map(|p| p.as_str()) != Some(handle.as_str())
        {
            continue;
        }
        let (status, _): (u32, HashMap<String, OwnedVariant>) =
            response.body().deserialize().map_err(bus_error)?;
        return Ok((status == 0).then_some(inhibitor));
    }
    Err(HoldError::Refused)
}

async fn bounded<T>(work: impl Future<Output = T>, limit: Duration) -> Option<T> {
    futures_lite::future::or(async { Some(work.await) }, async {
        async_io::Timer::after(limit).await;
        None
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

async fn acquire(
    level: Level,
    reason: &str,
    session: Option<&Connection>,
    system: impl Future<Output = Result<Connection, HoldError>>,
    windows: &wayland::Windows,
    limit: Duration,
) -> Result<Inhibitor, HoldError> {
    let flags = match level {
        Level::System => InhibitFlags::SUSPEND,
        Level::Display => InhibitFlags::SUSPEND | InhibitFlags::IDLE,
    };
    match bounded(portal(session, flags, reason), limit)
        .await
        .ok_or(HoldError::Refused)?
    {
        Err(HoldError::Unsupported) if level == Level::System => {
            bounded(async { logind(&system.await?, reason).await }, limit)
                .await
                .ok_or(HoldError::Refused)?
        }
        Err(HoldError::Unsupported) => Ok(Inhibitor::Wayland {
            _display: windows.inhibit()?,
        }),
        Ok(None) if level == Level::Display => Ok(Inhibitor::Wayland {
            _display: windows.inhibit().map_err(|_| HoldError::Refused)?,
        }),
        Ok(None) => Err(HoldError::Refused),
        Ok(Some(hold)) => Ok(hold),
        Err(error) => Err(error),
    }
}

async fn idle_bus() -> Result<Connection, HoldError> {
    // Cage starts its kiosk client directly. Sway advertises its IPC socket.
    // Neither session uses logind's idle inhibitors.
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() };
    if std::env::var_os("SWAYSOCK").is_some()
        || std::fs::read_to_string(format!("/proc/{parent}/comm")).is_ok_and(|s| s.trim() == "cage")
    {
        return Err(HoldError::Unsupported);
    }
    system_bus().await.map_err(bus_error)
}

pub(super) fn request(level: Level, reason: &str) -> Result<Inhibitor, HoldError> {
    #[cfg(test)]
    let session = SCREEN_BUS.lock().unwrap().clone();
    #[cfg(not(test))]
    let session: Option<Connection> = None;
    async_io::block_on(acquire(
        level,
        reason,
        session.as_ref(),
        idle_bus(),
        &wayland::WINDOWS,
        LIMIT,
    ))
}

#[cfg(test)]
static SCREEN_BUS: Mutex<Option<Connection>> = Mutex::new(None);
#[cfg(test)]
pub(crate) use tests::screen_test;

#[cfg(test)]
mod tests;
