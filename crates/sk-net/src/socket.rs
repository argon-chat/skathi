use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::sync::Notify;

use crate::connect::keep_alive;
use crate::{connect, runtime, Allow, Code, ConnectOptions, Error, Result, Stream};

pub type Reply<T> = Box<dyn FnOnce(Result<T>) + Send>;
/// Called once the socket is let go of: `Ok` after [`Socket::close`] or once both directions
/// closed cleanly, the error that broke the connection otherwise.
pub type Ended = Box<dyn FnOnce(Result<()>) + Send>;

/// Bytes read ahead of the app per connection; past it the host stops reading and TCP holds the
/// sender back.
pub const READ_AHEAD: usize = 256 << 10;
/// The most one read answers.
pub const CHUNK: usize = 64 << 10;

pub struct Opened {
    pub socket: Socket,
    pub local: SocketAddr,
    pub remote: SocketAddr,
}

/// A connection being made; [`Connecting::cancel`] answers it with [`Code::Canceled`].
pub struct Connecting {
    cancel: Arc<Notify>,
}

impl Connecting {
    pub fn cancel(&self) {
        self.cancel.notify_one();
    }
}

/// Connects on the `sk-net` thread and answers through `reply`; `ended` is kept by the socket that
/// comes of it and dropped if none does.
pub fn open(
    options: ConnectOptions,
    allow: Allow,
    ended: Ended,
    reply: Reply<Opened>,
) -> io::Result<Connecting> {
    let handle = runtime::handle()?;
    let cancel = Arc::new(Notify::new());
    let canceled = cancel.clone();
    let rt = handle.clone();
    handle.spawn(async move {
        let answer = Answer(Some(reply));
        let outcome = tokio::select! {
            r = connect(options, allow) => r,
            () = canceled.notified() => Err(Error::new(Code::Canceled, "the connection was cancelled")),
        };
        answer.send(outcome.and_then(|stream| Socket::start(stream, ended, &rt)));
    });
    Ok(Connecting { cancel })
}

/// Answers a connection whose task stopped before it could, as on a panic, with `Canceled`.
struct Answer(Option<Reply<Opened>>);

impl Answer {
    fn send(mut self, outcome: Result<Opened>) {
        if let Some(reply) = self.0.take() {
            reply(outcome);
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if let Some(reply) = self.0.take() {
            reply(Err(Error::new(
                Code::Canceled,
                "the connection's task stopped",
            )));
        }
    }
}

/// Owns the connection in its task: whichever way the task stops, the socket is ended before the
/// handle is closed, so `with_sock` never sees a number the system gave to another file.
struct Guard {
    shared: Arc<Shared>,
    halves: Option<(ReadHalf<Stream>, WriteHalf<Stream>)>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.shared.finish(
            Err(Error::new(Code::Other, "the socket's task stopped")),
            false,
        );
        drop(self.halves.take());
        self.shared.released();
    }
}

enum Op {
    Write(Vec<u8>),
    Shutdown,
}

#[derive(Default)]
struct State {
    buffer: VecDeque<Vec<u8>>,
    buffered: usize,
    eof: bool,
    discarding: bool,
    reading: Option<Reply<Vec<u8>>>,
    writes: VecDeque<(Op, Reply<()>)>,
    writing: Option<Reply<()>>,
    shutdown_asked: bool,
    shut: bool,
    closed_by_app: bool,
    /// Set once; the socket is let go of after it.
    end: Option<Result<()>>,
    released: bool,
    ended: Option<Ended>,
    closing: Vec<Reply<()>>,
}

impl State {
    /// Whole read chunks from the front, up to [`CHUNK`] bytes.
    fn take_chunk(&mut self) -> Vec<u8> {
        let mut out = self.buffer.pop_front().unwrap_or_default();
        while let Some(next) = self.buffer.front() {
            if out.len() + next.len() > CHUNK {
                break;
            }
            out.extend_from_slice(next);
            self.buffer.pop_front();
        }
        self.buffered -= out.len();
        out
    }

    fn end_error(&self) -> Error {
        match &self.end {
            Some(Err(e)) => e.clone(),
            _ if self.closed_by_app => Error::canceled(),
            _ => Error::new(Code::Pipe, "the connection is closed"),
        }
    }
}

struct Shared {
    state: Mutex<State>,
    room: Notify,
    work: Notify,
    stop: Notify,
    #[cfg(unix)]
    raw: std::os::fd::RawFd,
    #[cfg(windows)]
    raw: std::os::windows::io::RawSocket,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ends the socket once: what waits is answered, and the task drops the connection.
    fn finish(&self, outcome: Result<()>, by_app: bool) {
        let mut s = self.lock();
        if s.end.is_some() {
            return;
        }
        if by_app {
            s.closed_by_app = true;
            s.buffer.clear();
            s.buffered = 0;
        }
        s.end = Some(outcome);
        let error = s.end_error();
        let reading = s.reading.take();
        let mut writes: Vec<Reply<()>> = s.writing.take().into_iter().collect();
        writes.extend(s.writes.drain(..).map(|(_, r)| r));
        drop(s);
        if let Some(r) = reading {
            r(Err(error.clone()));
        }
        for r in writes {
            r(Err(error.clone()));
        }
        self.stop.notify_one();
    }

    fn released(&self) {
        let mut s = self.lock();
        s.released = true;
        let outcome = s.end.clone().unwrap_or(Ok(()));
        let ended = s.ended.take();
        let closing = std::mem::take(&mut s.closing);
        drop(s);
        if let Some(e) = ended {
            e(outcome);
        }
        for r in closing {
            r(Ok(()));
        }
    }

    fn deliver(&self, data: Vec<u8>) {
        let mut s = self.lock();
        if s.discarding || s.end.is_some() {
            return;
        }
        s.buffered += data.len();
        s.buffer.push_back(data);
        let Some(reply) = s.reading.take() else {
            return;
        };
        let chunk = s.take_chunk();
        drop(s);
        self.room.notify_one();
        reply(Ok(chunk));
    }

    fn at_eof(&self) {
        let mut s = self.lock();
        s.eof = true;
        let reply = if s.buffer.is_empty() {
            s.reading.take()
        } else {
            None
        };
        let both = s.shut;
        drop(s);
        if let Some(r) = reply {
            r(Ok(Vec::new()));
        }
        if both {
            self.finish(Ok(()), false);
        }
    }

    /// `f` with the live socket, or the error that ended it.
    fn with_sock<R>(&self, f: impl FnOnce(socket2::SockRef<'_>) -> Result<R>) -> Result<R> {
        let s = self.lock();
        if s.end.is_some() {
            return Err(s.end_error());
        }
        // SAFETY: the connection is dropped only after `finish` has set `end`, which waits for
        // the lock held here, so the handle is the open socket's for the whole call.
        #[cfg(unix)]
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(self.raw) };
        #[cfg(windows)]
        let borrowed = unsafe { std::os::windows::io::BorrowedSocket::borrow_raw(self.raw) };
        f(socket2::SockRef::from(&borrowed))
    }
}

async fn reader(shared: Arc<Shared>, half: &mut ReadHalf<Stream>) {
    let mut buf = vec![0u8; CHUNK];
    loop {
        let room = loop {
            let room = {
                let s = shared.lock();
                if s.end.is_some() {
                    return;
                }
                if s.discarding {
                    CHUNK
                } else {
                    READ_AHEAD - s.buffered
                }
            };
            if room > 0 {
                break room.min(CHUNK);
            }
            shared.room.notified().await;
        };
        match half.read(&mut buf[..room]).await {
            Ok(0) => return shared.at_eof(),
            Ok(n) => shared.deliver(buf[..n].to_vec()),
            Err(e) => return shared.finish(Err(Error::io(&e, "reading")), false),
        }
    }
}

async fn writer(shared: Arc<Shared>, half: &mut WriteHalf<Stream>) {
    loop {
        let op = loop {
            {
                let mut s = shared.lock();
                if s.end.is_some() {
                    return;
                }
                if let Some((op, reply)) = s.writes.pop_front() {
                    s.writing = Some(reply);
                    break op;
                }
            }
            shared.work.notified().await;
        };
        let shutting = matches!(op, Op::Shutdown);
        let r = match op {
            Op::Write(data) => half.write_all(&data).await,
            Op::Shutdown if shared.lock().shut => Ok(()),
            Op::Shutdown => half.shutdown().await,
        };
        let mut s = shared.lock();
        let Some(reply) = s.writing.take() else {
            return;
        };
        match r {
            Ok(()) => {
                let both = shutting && {
                    s.shut = true;
                    s.eof
                };
                drop(s);
                reply(Ok(()));
                if both {
                    return shared.finish(Ok(()), false);
                }
            }
            Err(e) => {
                drop(s);
                let error = Error::io(
                    &e,
                    if shutting {
                        "closing the sending side"
                    } else {
                        "writing"
                    },
                );
                reply(Err(error.clone()));
                return shared.finish(Err(error), false);
            }
        }
    }
}

/// An open connection; dropping it closes it.
pub struct Socket {
    shared: Arc<Shared>,
}

impl Socket {
    fn start(stream: Stream, ended: Ended, rt: &tokio::runtime::Handle) -> Result<Opened> {
        let local = stream
            .local_addr()
            .map_err(|e| Error::io(&e, "reading the local address"))?;
        let remote = stream
            .peer_addr()
            .map_err(|e| Error::io(&e, "reading the remote address"))?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                ended: Some(ended),
                ..Default::default()
            }),
            room: Notify::new(),
            work: Notify::new(),
            stop: Notify::new(),
            raw: stream.raw(),
        });
        let guard = Guard {
            shared: shared.clone(),
            halves: Some(tokio::io::split(stream)),
        };
        let task = shared.clone();
        rt.spawn(async move {
            // First in the task, so dropped after the reads and writes that borrow from it.
            let mut guard = guard;
            let Some((r, w)) = guard.halves.as_mut() else {
                return;
            };
            tokio::select! {
                _ = async { tokio::join!(reader(task.clone(), r), writer(task.clone(), w)) } => {}
                () = task.stop.notified() => {}
            }
        });
        Ok(Opened {
            socket: Socket { shared },
            local,
            remote,
        })
    }

    /// The bytes read ahead, up to [`CHUNK`], or the next to come; empty once the peer closed its
    /// side. One read at a time.
    pub fn read(&self, reply: Reply<Vec<u8>>) {
        let mut s = self.shared.lock();
        let outcome = if !s.buffer.is_empty() {
            let chunk = s.take_chunk();
            drop(s);
            self.shared.room.notify_one();
            return reply(Ok(chunk));
        } else if s.closed_by_app {
            Err(Error::canceled())
        } else if s.eof || s.discarding {
            Ok(Vec::new())
        } else if let Some(Err(e)) = &s.end {
            Err(e.clone())
        } else if s.reading.is_some() {
            Err(Error::new(Code::Invalid, "a read is already waiting"))
        } else {
            s.reading = Some(reply);
            return;
        };
        drop(s);
        reply(outcome);
    }

    /// Settles once the system has taken every byte. Writes go out in order.
    pub fn write(&self, data: Vec<u8>, reply: Reply<()>) {
        self.queue(Op::Write(data), reply);
    }

    /// Sends FIN after the writes before it; reading goes on.
    pub fn shutdown(&self, reply: Reply<()>) {
        self.queue(Op::Shutdown, reply);
    }

    fn queue(&self, op: Op, reply: Reply<()>) {
        let mut s = self.shared.lock();
        let refused = if s.end.is_some() {
            Some(if matches!(op, Op::Shutdown) && s.shut {
                Ok(())
            } else {
                Err(s.end_error())
            })
        } else if s.shutdown_asked && matches!(op, Op::Write(_)) {
            Some(Err(Error::new(Code::Pipe, "the sending side is closed")))
        } else {
            None
        };
        if let Some(r) = refused {
            drop(s);
            return reply(r);
        }
        s.shutdown_asked |= matches!(op, Op::Shutdown);
        s.writes.push_back((op, reply));
        drop(s);
        self.shared.work.notify_one();
    }

    /// Discards what came and what comes; writing goes on.
    pub fn stop_reading(&self) {
        let mut s = self.shared.lock();
        s.discarding = true;
        s.buffer.clear();
        s.buffered = 0;
        let reading = s.reading.take();
        drop(s);
        self.shared.room.notify_one();
        if let Some(r) = reading {
            r(Ok(Vec::new()));
        }
    }

    /// Closes at once: unsent bytes are dropped and what waits fails with [`Code::Canceled`].
    /// `reply` settles once the socket is let go of.
    pub fn close(&self, reply: Reply<()>) {
        let mut s = self.shared.lock();
        if s.released {
            drop(s);
            return reply(Ok(()));
        }
        s.closing.push(reply);
        drop(s);
        self.shared.finish(Ok(()), true);
    }

    pub fn set_no_delay(&self, on: bool) -> Result<()> {
        self.shared.with_sock(|sock| {
            sock.set_tcp_nodelay(on)
                .map_err(|e| Error::io(&e, "setting TCP_NODELAY"))
        })
    }

    /// Idle time before the first probe; `None` turns keep-alive off.
    pub fn set_keep_alive(&self, idle: Option<Duration>) -> Result<()> {
        self.shared.with_sock(|sock| keep_alive(sock, idle))
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.shared.finish(Ok(()), true);
    }
}
