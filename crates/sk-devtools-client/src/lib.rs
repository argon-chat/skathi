pub mod heap;
mod model;
mod panels;
pub mod recording;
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
    /// The protocol version and the features the app names.
    Connected(u64, Vec<String>),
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

pub struct Client {
    tx: Sender<Option<Value>>,
}
impl Client {
    /// A client without a target: requests go nowhere and no event arrives.
    pub fn detached() -> (Self, Receiver<Event>) {
        (
            Self {
                tx: async_channel::unbounded().0,
            },
            async_channel::bounded(1).1,
        )
    }
    pub fn connect(slot: PathBuf) -> (Self, Receiver<Event>) {
        let (tx, rx) = async_channel::unbounded();
        let (events, out) = async_channel::bounded(256);
        std::thread::Builder::new()
            .name("sk-inspector-target".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let file = slot.join("devtools.json");
                loop {
                    let mut connected = false;
                    match runtime.block_on(session(&file, &rx, &events, &mut connected)) {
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
                            while let Ok(Some(_)) = rx.recv_blocking() {}
                            if rx.is_closed() {
                                break;
                            }
                        }
                    }
                }
            })
            .expect("inspector target thread");
        (Self { tx }, out)
    }
    pub fn request(&self, request: Value) {
        let _ = self.tx.try_send(Some(request));
    }
    pub fn reconnect(&self) {
        let _ = self.tx.try_send(None);
    }
    pub fn subscribe(&self, depth: usize, since: u64) {
        self.request(json!({"sub":["tree","logs","net","perf","pick","windows","status","issues","components"],"depth":depth,"since":since}));
    }
    pub fn snapshot(&self, depth: usize, window: Option<u64>) {
        for cmd in ["windows", "logs", "tree", "net", "perf"] {
            self.request(json!({"cmd":cmd,"depth":depth,"since":0,"window":window}));
        }
    }
}

async fn session(
    file: &Path,
    rx: &Receiver<Option<Value>>,
    events: &Sender<Event>,
    connected: &mut bool,
) -> io::Result<bool> {
    let handshake: Value = serde_json::from_slice(&std::fs::read(file)?)?;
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
    let features = serde_json::from_value(data["features"].clone()).unwrap_or_default();
    *connected = true;
    if events
        .send(Event::Connected(version, features))
        .await
        .is_err()
    {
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
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub message: String,
    pub unavailable: bool,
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
            unavailable: false,
        }
    }
}

fn reply(mut value: Value) -> Result<Value, Failure> {
    if value["ok"] == true {
        Ok(value["data"].take())
    } else {
        Err(Failure {
            message: value["error"]
                .as_str()
                .unwrap_or("The target request failed")
                .into(),
            unavailable: value["unavailable"] == true,
        })
    }
}

#[cfg(test)]
mod tests;
