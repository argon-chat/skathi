use super::{err, json, ws, REPLY_TIMEOUT};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{mpsc, Arc, Condvar, Mutex};

#[derive(Clone)]
pub(super) enum Destination {
    Http(mpsc::Sender<String>),
    Line(Arc<Output>, Tag),
}

#[derive(Clone)]
pub(super) enum Tag {
    Id(String),
    Ordered(u64),
}

impl Destination {
    pub fn send(&self, text: String) {
        match self {
            Self::Http(tx) => {
                let _ = tx.send(text);
            }
            Self::Line(out, tag) => {
                let mut q = out.queue.lock().unwrap();
                q.reply(tag, text);
                out.changed.notify_all();
            }
        }
    }
}

#[derive(Default)]
struct Queue {
    ready: VecDeque<String>,
    waiting: BTreeMap<u64, String>,
    next: u64,
    events: VecDeque<String>,
    outstanding: usize,
    eof: bool,
    failed: bool,
}

impl Queue {
    fn reply(&mut self, tag: &Tag, mut text: String) {
        match tag {
            Tag::Id(id) => {
                text.insert_str(1, &format!("\"id\":{id},"));
                self.ready.push_back(text);
            }
            Tag::Ordered(n) => {
                self.waiting.insert(*n, text);
                while let Some(text) = self.waiting.remove(&self.next) {
                    self.ready.push_back(text);
                    self.next += 1;
                }
            }
        }
    }

    fn event(&mut self, text: String) {
        if self.events.len() >= ws::MAX_QUEUED {
            self.events.clear();
            self.events.push_back(r#"{"event":"resync"}"#.into());
        } else {
            self.events.push_back(text);
        }
    }
}

#[derive(Default)]
pub(super) struct Output {
    queue: Mutex<Queue>,
    changed: Condvar,
}

impl Output {
    #[cfg(test)]
    pub(super) fn take_event(&self) -> serde_json::Value {
        serde_json::from_str(&self.queue.lock().unwrap().events.pop_front().unwrap()).unwrap()
    }

    pub fn event(&self, text: String) {
        self.queue.lock().unwrap().event(text);
        self.changed.notify_all();
    }

    fn write(&self, stream: &mut TcpStream) -> std::io::Result<()> {
        let mut q = self.queue.lock().unwrap();
        loop {
            let line = if let Some(text) = q.ready.pop_front() {
                q.outstanding -= 1;
                self.changed.notify_all();
                text
            } else if q.eof && q.outstanding == 0 {
                break;
            } else if let Some(event) = q.events.pop_front() {
                event
            } else {
                let (next, timeout) = self.changed.wait_timeout(q, REPLY_TIMEOUT).unwrap();
                q = next;
                if timeout.timed_out() && q.outstanding != 0 && q.ready.is_empty() {
                    break;
                }
                continue;
            };
            drop(q);
            stream.write_all(line.as_bytes())?;
            stream.write_all(b"\n")?;
            q = self.queue.lock().unwrap();
        }
        Ok(())
    }
}

pub(super) fn serve(mut reader: BufReader<TcpStream>, mut stream: TcpStream, mut line: String) {
    let output = Arc::new(Output::default());
    let writer = output.clone();
    let _ = stream.set_write_timeout(Some(REPLY_TIMEOUT));
    let _ = stream.set_nodelay(true);
    if std::thread::Builder::new()
        .name("sk-devtools-tx".into())
        .spawn(move || {
            let _ = writer.write(&mut stream);
            writer.queue.lock().unwrap().failed = true;
            writer.changed.notify_all();
            let _ = stream.shutdown(Shutdown::Both);
        })
        .is_err()
    {
        return;
    }
    let connection = Arc::new(());
    let mut next = 0;
    let mut subscription = None;
    loop {
        if !line.trim().is_empty() {
            {
                let mut q = output
                    .changed
                    .wait_while(output.queue.lock().unwrap(), |q| {
                        !q.failed && q.outstanding >= 128
                    })
                    .unwrap();
                if q.failed {
                    break;
                }
                q.outstanding += 1;
            }
            let req = json::parse(&line);
            let tag = match req.as_ref().and_then(|r| r.get("id")) {
                Some(id) => Tag::Id(id.to_json()),
                None => {
                    next += 1;
                    Tag::Ordered(next - 1)
                }
            };
            let reply = Destination::Line(output.clone(), tag);
            let generation = super::ACCEPT_GEN.load(std::sync::atomic::Ordering::SeqCst);
            match super::authenticate(req) {
                Err(message) => reply.send(err(message)),
                Ok(req) if req.get("sub").is_some() => {
                    let result = ws::subscribe(
                        &mut subscription,
                        reader.get_ref(),
                        &output,
                        &req,
                        generation,
                    );
                    reply.send(result.map_or_else(err, super::ok));
                }
                Ok(req) => super::dispatch(req, generation, Arc::downgrade(&connection), reply),
            }
        }
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
    }
    if let Some(id) = subscription {
        ws::drop_sub(id);
    }
    drop(connection);
    super::signal_reads();
    output.queue.lock().unwrap().eof = true;
    output.changed.notify_all();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_bypass_the_ordered_lane() {
        let mut q = Queue::default();
        q.reply(&Tag::Ordered(1), "second".into());
        q.reply(&Tag::Id("17".into()), r#"{"ok":true}"#.into());
        q.reply(&Tag::Id(r#""x""#.into()), r#"{"ok":false}"#.into());
        q.reply(&Tag::Ordered(0), "first".into());
        assert_eq!(
            q.ready,
            [
                r#"{"id":17,"ok":true}"#,
                r#"{"id":"x","ok":false}"#,
                "first",
                "second"
            ]
        );
    }

    #[test]
    fn resync_replaces_only_events() {
        let mut q = Queue::default();
        q.reply(&Tag::Ordered(0), "reply".into());
        for _ in 0..=ws::MAX_QUEUED {
            q.event("event".into());
        }
        assert_eq!(q.events, [r#"{"event":"resync"}"#]);
        assert_eq!(q.ready, ["reply"]);
    }
}
