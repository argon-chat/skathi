//! Client sockets for Skathi's `skathi:network`: TCP with the system's resolver, a race between a
//! name's addresses, timeouts, half-close and read-ahead. Every socket of the process lives on one
//! thread, `sk-net`, started on first use. Nothing here knows about JS: the callback API answers
//! through a [`Reply`] from that thread, and the async API runs inside [`spawn`].

mod connect;
mod error;
mod resolve;
mod runtime;
mod socket;
mod target;

pub use connect::{connect, ConnectOptions, Stream};
pub use error::{Code, Error, Result};
pub use runtime::{sleep, spawn, TaskHandle};
pub use socket::{open, Connecting, Ended, Opened, Reply, Socket, CHUNK, READ_AHEAD};
pub use target::{Host, Target};

/// Asked with the destination as given, before its name is resolved; `false` refuses it with
/// [`Code::Forbidden`].
pub type Allow = Box<dyn Fn(&Target) -> bool + Send>;
