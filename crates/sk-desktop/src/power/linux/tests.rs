use super::*;
use async_io::block_on;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{channel, Sender};
use zbus::connection::Builder;

const DESKTOP: &str = "/org/freedesktop/portal/desktop";

async fn pair() -> (Connection, Connection) {
    let (a, b) = UnixStream::pair().unwrap();
    // zbus assigns the portal caller's unique name on the authentication server side.
    let server = Builder::unix_stream(a).p2p();
    let client = Builder::unix_stream(b)
        .server(zbus::Guid::generate())
        .p2p()
        .unique_name(":1.2");
    let (server, client) = futures_lite::future::zip(server.build(), client.build()).await;
    let server = server.unwrap();
    server.object_server();
    (server, client.unwrap())
}

struct Handle(Sender<()>);

#[zbus::interface(name = "org.freedesktop.portal.Request")]
impl Handle {
    fn close(&self) {
        let _ = self.0.send(());
    }
}

struct Portal {
    status: Option<u32>,
    alternate: bool,
    closed: Sender<()>,
    called: Sender<(u32, String)>,
}

#[zbus::interface(name = "org.freedesktop.portal.Inhibit")]
impl Portal {
    async fn inhibit(
        &self,
        _window: &str,
        flags: u32,
        options: HashMap<String, OwnedVariant>,
        #[zbus(connection)] bus: &Connection,
    ) -> OwnedObjectPath {
        let token = <&str>::try_from(&options["handle_token"]).unwrap();
        let reason = <&str>::try_from(&options["reason"]).unwrap();
        self.called.send((flags, reason.to_owned())).unwrap();
        let token = if self.alternate { "alternate" } else { token };
        let path = format!("{DESKTOP}/request/1_2/{token}");
        bus.object_server()
            .at(path.as_str(), Handle(self.closed.clone()))
            .await
            .unwrap();
        if let Some(status) = self.status {
            bus.emit_signal(
                None::<()>,
                path.as_str(),
                "org.freedesktop.portal.Request",
                "Response",
                &(status, HashMap::<String, OwnedVariant>::new()),
            )
            .await
            .unwrap();
        }
        OwnedObjectPath::try_from(path).unwrap()
    }
}

struct Logind(Sender<(String, String, String)>);

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Logind {
    fn inhibit(&self, what: &str, _who: &str, reason: &str, mode: &str) -> OwnedFd {
        self.0
            .send((what.into(), reason.into(), mode.into()))
            .unwrap();
        std::os::fd::OwnedFd::from(std::fs::File::open("/dev/null").unwrap()).into()
    }
}

pub(crate) fn screen_test(run: impl FnOnce() -> String) -> String {
    let (server, client) = block_on(pair());
    let (closed, close) = channel();
    let (called, call) = channel();
    block_on(server.object_server().at(
        DESKTOP,
        Portal {
            status: Some(0),
            alternate: false,
            closed,
            called,
        },
    ))
    .unwrap();
    *SCREEN_BUS.lock().unwrap() = Some(client);
    let output = run();
    SCREEN_BUS.lock().unwrap().take();
    let (flags, reason) = call
        .try_recv()
        .unwrap_or_else(|e| panic!("screen acquisition: {output} ({e})"));
    assert_eq!(flags, (InhibitFlags::SUSPEND | InhibitFlags::IDLE).bits());
    assert_eq!(reason, "Screen Wake Lock");
    assert!(call.try_recv().is_err());
    close.recv_timeout(LIMIT).unwrap();
    output
}

fn check_portal(level: Level, alternate: bool, status: Option<u32>) {
    let windows = wayland::Windows::default();
    let fallback = level == Level::Display && status.is_some_and(|s| s != 0);
    let _window = windows.register(Box::new(move || {
        assert!(fallback, "unexpected Wayland fallback");
        Some(Box::new(()))
    }));
    let (server, client) = block_on(pair());
    let (closed, close) = channel();
    let (called, call) = channel();
    block_on(server.object_server().at(
        DESKTOP,
        Portal {
            status,
            alternate,
            closed,
            called,
        },
    ))
    .unwrap();
    let limit = if status.is_none() {
        Duration::from_millis(500)
    } else {
        LIMIT
    };
    let result = block_on(bounded(
        acquire(
            level,
            "export",
            Some(&client),
            async { panic!("unexpected fallback") },
            &windows,
            limit,
        ),
        limit + Duration::from_secs(2),
    ))
    .unwrap();
    let flags = match level {
        Level::System => InhibitFlags::SUSPEND,
        Level::Display => InhibitFlags::SUSPEND | InhibitFlags::IDLE,
    };
    assert_eq!(
        call.try_recv().unwrap(),
        (flags.bits(), "export".to_owned())
    );
    if status == Some(0) {
        assert!(matches!(result, Ok(Inhibitor::Portal(_))));
        assert!(close.try_recv().is_err());
    } else if fallback {
        assert!(matches!(result, Ok(Inhibitor::Wayland { .. })));
    } else {
        assert!(matches!(result, Err(HoldError::Refused)));
    }
    drop(result);
    close.recv_timeout(LIMIT).unwrap();
}

#[test]
fn portal_uses_the_returned_handle_for_response_and_close() {
    check_portal(Level::System, false, Some(0));
    check_portal(Level::Display, true, Some(0));
}

#[test]
fn nonzero_response_only_allows_a_wayland_display_fallback() {
    check_portal(Level::System, false, Some(2));
    check_portal(Level::Display, false, Some(2));
}

#[test]
fn silent_portal_times_out_and_closes_without_fallback() {
    check_portal(Level::System, false, None);
    check_portal(Level::Display, false, None);
}

#[test]
fn missing_portal_falls_back_to_logind_only_for_system() {
    block_on(async {
        let (server, client) = pair().await;
        let (called, call) = channel();
        server
            .object_server()
            .at("/org/freedesktop/login1", Logind(called))
            .await
            .unwrap();
        let request = |level| {
            acquire(
                level,
                "export",
                Some(&client),
                async { Ok(client.clone()) },
                &wayland::WINDOWS,
                LIMIT,
            )
        };
        assert!(matches!(
            request(Level::Display).await,
            Err(HoldError::Unsupported)
        ));
        assert!(call.try_recv().is_err());
        let hold = request(Level::System).await.unwrap();
        assert!(matches!(hold, Inhibitor::Logind { .. }));
        assert_eq!(
            call.try_recv().unwrap(),
            ("idle".into(), "export".into(), "block".into())
        );
    });
}

#[test]
fn missing_portal_inhibits_each_wayland_window_until_the_last_display_hold_ends() {
    use std::sync::Arc;

    block_on(async {
        let (_server, client) = pair().await;
        let windows = wayland::Windows::default();
        let request = |level, reason| {
            acquire(
                level,
                reason,
                Some(&client),
                async { Err(HoldError::Unsupported) },
                &windows,
                LIMIT,
            )
        };
        let open = || {
            let surface = Arc::new(());
            let weak = Arc::downgrade(&surface);
            let registration = windows.register(Box::new(move || Some(Box::new(weak.upgrade()?))));
            (surface, registration)
        };
        let (main, _window) = open();
        let (popup, registration) = open();
        assert!(matches!(
            request(Level::System, "export").await,
            Err(HoldError::Unsupported)
        ));
        assert_eq!(Arc::strong_count(&main), 1);
        let first = request(Level::Display, "slides").await.unwrap();
        assert_eq!(Arc::strong_count(&main), 2);
        assert_eq!(Arc::strong_count(&popup), 2);
        let second = request(Level::Display, "video").await.unwrap();
        assert_eq!(Arc::strong_count(&main), 2);
        drop(registration);
        assert_eq!(Arc::strong_count(&popup), 1);
        let (late, _late_window) = open();
        assert_eq!(Arc::strong_count(&late), 2);
        drop(first);
        assert_eq!(Arc::strong_count(&main), 2);
        drop(second);
        assert_eq!(Arc::strong_count(&main), 1);
        assert_eq!(Arc::strong_count(&late), 1);
    });
}

#[test]
fn missing_services_are_unsupported_and_a_stalled_system_bus_is_bounded() {
    block_on(async {
        let (_server, client) = pair().await;
        let result = acquire(
            Level::System,
            "export",
            Some(&client),
            async { Ok(client.clone()) },
            &wayland::WINDOWS,
            LIMIT,
        )
        .await;
        assert!(matches!(result, Err(HoldError::Unsupported)));
        let stalled = acquire(
            Level::System,
            "export",
            Some(&client),
            std::future::pending(),
            &wayland::WINDOWS,
            Duration::from_millis(500),
        );
        assert!(matches!(
            bounded(stalled, LIMIT).await,
            Some(Err(HoldError::Refused))
        ));
    });
}

#[test]
fn closed_bus_is_replaced() {
    block_on(async {
        let (_server, client) = pair().await;
        let cache = Mutex::new(Some(client.clone()));
        client.close().await.unwrap();
        let (_replacement, fresh) = pair().await;
        let bus = cached(&cache, async { Ok(fresh) }).await.unwrap();
        assert!(!bus.is_closed());
        assert!(
            !cached(&cache, async { panic!("live connection replaced") })
                .await
                .unwrap()
                .is_closed()
        );
    });
}
