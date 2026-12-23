mod archive;
pub mod heap;
mod journal;
mod model;
mod panels;
pub mod recording;
pub use archive::*;
pub use journal::*;
pub use model::*;
pub use panels::*;

use async_channel::{Receiver, Sender};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};

#[derive(Debug)]
pub enum Event {
    Connected(Target),
    Reply {
        request: Value,
        result: Result<Value, Failure>,
    },
    Push(Value),
    Offline {
        disabled: bool,
        reason: String,
    },
}

/// The app at the other end, as its `ping` describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub version: u64,
    pub features: Vec<String>,
    /// Why its JavaScript cannot be debugged.
    pub no_debugger: Option<String>,
    pub pid: u64,
    /// When the process started; absent for an older app.
    pub started: Option<u64>,
}
impl Target {
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

pub struct Client {
    tx: Sender<Option<Value>>,
    slot: PathBuf,
}

/// Waits for `reconnect`, or for another handshake than the one that was `tried`: an app that starts
/// again may write it at any moment. `false` when the client is gone.
async fn wait(file: &Path, tried: Option<&[u8]>, rx: &Receiver<Option<Value>>) -> bool {
    loop {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Ok(Some(_))) => {}
            Ok(Ok(None)) => return true,
            Ok(Err(_)) => return false,
            Err(_) => {
                let now = std::fs::read(file).ok();
                if now.is_some() && now.as_deref() != tried {
                    return true;
                }
            }
        }
    }
}

impl Client {
    /// A client without a target: requests go nowhere and no event arrives.
    pub fn detached() -> (Self, Receiver<Event>) {
        (
            Self {
                tx: async_channel::unbounded().0,
                slot: PathBuf::new(),
            },
            async_channel::bounded(1).1,
        )
    }
    pub fn connect(slot: PathBuf) -> (Self, Receiver<Event>) {
        let (tx, rx) = async_channel::unbounded();
        let (events, out) = async_channel::bounded(256);
        let file = slot.join("devtools.json");
        std::thread::Builder::new()
            .name("sk-inspector-target".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                loop {
                    let mut connected = false;
                    let mut tried = None;
                    let handshake = std::fs::read(&file).map(|text| &*tried.insert(text));
                    match runtime.block_on(session(handshake, &rx, &events, &mut connected)) {
                        Ok(true) => continue,
                        Ok(false) => break,
                        Err(error) => {
                            // The host shuts sockets just before unlinking the handshake.
                            if connected {
                                std::thread::sleep(Duration::from_millis(80))
                            }
                            let disabled = connected && !file.exists();
                            if events
                                .send_blocking(Event::Offline {
                                    disabled,
                                    reason: error.to_string(),
                                })
                                .is_err()
                            {
                                break;
                            }
                            if !runtime.block_on(wait(&file, tried.as_deref(), &rx)) {
                                break;
                            }
                        }
                    }
                }
            })
            .expect("inspector target thread");
        (Self { tx, slot }, out)
    }
    /// The directory the inspected app keeps its handshake in.
    pub fn slot(&self) -> &Path {
        &self.slot
    }
    pub fn request(&self, request: Value) {
        let _ = self.tx.try_send(Some(request));
    }
    pub fn reconnect(&self) {
        let _ = self.tx.try_send(None);
    }
    /// `debug`: also what the debugger does, which an app without that feature refuses.
    pub fn subscribe(&self, depth: usize, since: u64, debug: bool) {
        let mut streams = vec![
            "tree",
            "logs",
            "net",
            "perf",
            "pick",
            "windows",
            "status",
            "issues",
            "components",
        ];
        streams.extend(debug.then_some("debug"));
        self.request(json!({"sub":streams,"depth":depth,"since":since}));
    }
    pub fn snapshot(&self, depth: usize, window: Option<u64>) {
        for cmd in ["windows", "logs", "tree", "net", "perf"] {
            self.request(json!({"cmd":cmd,"depth":depth,"since":0,"window":window}));
        }
    }
}

async fn session(
    handshake: io::Result<&Vec<u8>>,
    rx: &Receiver<Option<Value>>,
    events: &Sender<Event>,
    connected: &mut bool,
) -> io::Result<bool> {
    let handshake: Value = serde_json::from_slice(handshake?)?;
    let port = handshake["port"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| io::Error::other("Missing target port"))?;
    let token = handshake["token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::other("Missing target token"))?;
    let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    socket.set_nodelay(true)?;
    let (reader, mut writer) = socket.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut pending = BTreeMap::new();
    let mut id = 1u64;
    let ping = json!({"cmd":"ping", "id":id, "token":token});
    writer.write_all(format!("{ping}\n").as_bytes()).await?;
    let line = tokio::time::timeout(Duration::from_secs(10), lines.next_line())
        .await
        .map_err(|_| io::Error::other("Target did not answer ping"))??;
    let ping: Value =
        serde_json::from_str(&line.ok_or_else(|| io::Error::other("Target closed during ping"))?)?;
    let data = reply(ping).map_err(io::Error::other)?;
    let version = data["proto"].as_u64().unwrap_or(1).max(1);
    *connected = true;
    let target = Target {
        version,
        features: serde_json::from_value(data["features"].clone()).unwrap_or_default(),
        no_debugger: data["noDebugger"].as_str().map(str::to_owned),
        pid: data["pid"].as_u64().unwrap_or_default(),
        started: data["started"].as_u64(),
    };
    if events.send(Event::Connected(target)).await.is_err() {
        return Ok(false);
    }
    loop {
        let line = tokio::select! {
            line = lines.next_line() => line?,
            command = rx.recv(), if version >= 2 || pending.is_empty() => {
                let Ok(command) = command else { return Ok(false) };
                let Some(mut req) = command else { return Ok(true) };
                id += 1;
                pending.insert(id, req.clone());
                req["token"] = token.into();
                if version >= 2 { req["id"] = id.into() }
                writer.write_all(format!("{req}\n").as_bytes()).await?;
                continue;
            }
        };
        let line = line.ok_or_else(|| io::Error::other("Target disconnected"))?;
        let value: Value = serde_json::from_str(&line)?;
        let event = if value.get("event").is_some() {
            Event::Push(value)
        } else {
            let key = if version == 1 {
                pending.keys().next().copied()
            } else {
                value["id"].as_u64()
            };
            let Some(request) = key.and_then(|k| pending.remove(&k)) else {
                continue;
            };
            Event::Reply {
                request,
                result: reply(value),
            }
        };
        if events.send(event).await.is_err() {
            return Ok(false);
        }
    }
}

/// A reply with `ok: false`. `unavailable` marks a state the app or build cannot serve, not a fault.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Failure {
    pub message: String,
    pub unavailable: bool,
    /// The app is paused in the debugger.
    pub paused: bool,
    /// With `paused`: the request led to that pause, and its result comes after it.
    pub pending: bool,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Failure {}
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
}

/// What a reply of the app says.
pub fn reply(mut value: Value) -> Result<Value, Failure> {
    if value["ok"] == true {
        Ok(value["data"].take())
    } else {
        Err(Failure {
            message: value["error"]
                .as_str()
                .unwrap_or("The target request failed")
                .into(),
            unavailable: value["unavailable"] == true,
            paused: value["paused"].is_number(),
            pending: value["pending"] == true,
        })
    }
}

#[cfg(test)]
mod tests;
