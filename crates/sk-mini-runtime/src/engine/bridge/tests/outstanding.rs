use super::*;
use redjs::webapi::{audio, pcm};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn call(m: &mut Vm, receiver: V, method: &str, args: &[V]) -> V {
    let f = m.get(receiver, method);
    let result = m.call(f, receiver, args);
    assert!(!m.failed(), "{method}: {:?}", m.err);
    result
}

thread_local! {
    static CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[skathi_macros::aot_fn]
unsafe fn observe(_g: G, _frame: G) -> u64 {
    CALLS.set(CALLS.get() + 1);
    enc(U)
}

fn observer(m: &mut Vm) -> V {
    m.alloc(Cell::host(observe as *const () as usize, 0, U, 1))
}

struct WeakTarget {
    group: G,
    handle: G,
}

impl WeakTarget {
    fn new(m: &mut Vm, value: V) -> Self {
        let group = m.red_ctx();
        // SAFETY: value belongs to the calling thread's live context.
        let handle = unsafe { lifetime::JSWeakCreate(group, enc(value) as G) };
        Self { group, handle }
    }

    fn get(&self) -> G {
        // SAFETY: this test owns the weak handle until Drop, including past VM shutdown.
        unsafe { lifetime::JSWeakGetObject(self.handle) }
    }
}

impl Drop for WeakTarget {
    fn drop(&mut self) {
        // SAFETY: releasing a weak handle does not dereference its old group.
        unsafe { lifetime::JSWeakRelease(self.group, self.handle) };
    }
}

const TIMEOUT: Duration = Duration::from_secs(5);

fn wait_for<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(result) = ready() {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for native work"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn settle(m: &mut Vm, promise: V) -> Result<V, V> {
    m.scoped_roots(&[promise], |m| {
        wait_for(|| {
            m.red_pump();
            m.promise_state(promise)
        })
    })
}

fn fetch(m: &mut Vm, controller: V) -> (V, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = m.string(format!("http://{}/pending", listener.local_addr().unwrap()));
    let signal = m.get(controller, "signal");
    let init = m.object(None);
    m.define_data(init, "signal", signal, 0);
    let promise = call(m, m.global, "fetch", &[url, init]);
    let handler = observer(m);
    m.promise_then(promise, handler, handler);
    assert_eq!(m.promise_state(promise), None);
    let mut socket = wait_for(|| match listener.accept() {
        Ok((socket, _)) => Some(socket),
        Err(e) if e.kind() == ErrorKind::WouldBlock => None,
        Err(e) => panic!("accept: {e}"),
    });
    socket.set_nonblocking(false).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut headers = BufReader::new(&mut socket).lines();
    let request = headers.next().unwrap().unwrap();
    assert!(request.starts_with("GET /pending "));
    assert!(headers.any(|line| line.unwrap().is_empty()));
    (promise, socket)
}

fn queue_response(g: G, socket: &mut TcpStream) {
    socket
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .unwrap();
    wait_for(|| redjs::web::is_prompted(g).then_some(()));
}

fn usage(m: &mut Vm) -> ffi::RjsHeapUsage {
    let g = m.red_ctx();
    let mut usage = ffi::RjsHeapUsage::default();
    let mut stats = ffi::RjsHeapStats::default();
    // SAFETY: the owner holds both output records for the duration of the calls.
    unsafe {
        lifetime::rjs_heap_usage(g, &mut usage);
        lifetime::rjs_heap_stats(g, &mut stats);
    }
    assert_eq!(usage.extra_memory, stats.extra_memory);
    assert_eq!(usage.size, stats.heap_size);
    assert_eq!(usage.capacity, stats.heap_capacity);
    usage
}

#[test]
fn pressure_is_not_a_live_allocation_and_shared_responses_keep_one_charge() {
    let mut m = empty_vm();
    m.collect(true);
    let before = usage(&mut m);
    let pressure = m.gc.allocated;
    // SAFETY: the notification only adds pressure to this VM.
    unsafe { lifetime::rjs_report_extra_memory(m.red_ctx(), 1 << 20) };
    assert_eq!(m.gc.allocated - pressure, 1 << 20);
    assert_eq!(usage(&mut m).size, before.size);
    for _ in 0..32 {
        let body = m.string("x".repeat(8192));
        let ctor = m.get(m.global, "Response");
        let response = m.dispatch(ctor, U, &[body], ctor);
        assert!(!m.failed());
        let alias = call(&mut m, response, "clone", &[]);
        for full in [false, true] {
            m.scoped_roots(&[alias], |m| m.collect(full));
            let live = usage(&mut m);
            assert_eq!(live.array_buffers, before.array_buffers);
            assert_eq!(live.extra_memory, before.extra_memory + 8192);
        }
        m.collect(true);
        assert_eq!(usage(&mut m).extra_memory, before.extra_memory);
    }
}

#[test]
fn unread_body_charge_survives_gc_until_abort_or_shutdown() {
    use redjs::webapi::isolate::ByteBudget;
    const SIZE: usize = 96 * 1024;
    for abort in [false, true] {
        let mut m = empty_vm();
        let counter = m.bridge.resources.clone().unwrap();
        let controller = m.construct_host("AbortController", &[]).unwrap();
        let (promise, mut socket) = fetch(&mut m, controller);
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            SIZE * 2
        )
        .unwrap();
        socket.write_all(&vec![1; SIZE]).unwrap();
        wait_for(|| (counter.held_bytes() == SIZE).then_some(()));
        let response = settle(&mut m, promise).unwrap();
        assert_eq!(CALLS.take(), 1);
        m.scoped_roots(&[controller, response], |m| {
            for full in [false, true] {
                m.red_pump();
                m.collect(full);
                let live = usage(m);
                assert_eq!(live.extra_memory - live.array_buffers, SIZE as u64);
            }
            if abort {
                call(m, controller, "abort", &[]);
                wait_for(|| (counter.held_bytes() == 0).then_some(()));
                assert_eq!(usage(m).extra_memory, 0);
            }
        });
        drop(m);
        wait_for(|| (counter.held_bytes() == 0).then_some(()));
    }
}

#[test]
fn abort_wins_over_a_queued_response_and_releases_the_fetch() {
    let mut m = empty_vm();
    let g = m.red_ctx();
    let controller = m.construct_host("AbortController", &[]).unwrap();
    let (promise, mut socket) = fetch(&mut m, controller);
    let weak = WeakTarget::new(&mut m, promise);
    m.scoped_roots(&[controller], |m| m.collect(true));
    assert_eq!(weak.get(), enc(promise) as G);
    queue_response(g, &mut socket);
    assert_eq!(CALLS.get(), 0);
    call(&mut m, controller, "abort", &[num(42.)]);
    assert_eq!(settle(&mut m, promise), Err(num(42.)));
    m.red_pump();
    assert_eq!(CALLS.take(), 1);
    m.collect(true);
    assert!(weak.get().is_null());
}

#[test]
fn shutdown_drops_pending_requests_and_queued_responses() {
    for queued in [false, true] {
        let mut m = empty_vm();
        let controller = m.construct_host("AbortController", &[]).unwrap();
        let (promise, mut socket) = fetch(&mut m, controller);
        let weak = WeakTarget::new(&mut m, promise);
        m.collect(true);
        assert_eq!(weak.get(), enc(promise) as G);
        if queued {
            queue_response(m.red_ctx(), &mut socket);
        }
        drop(m);
        assert!(weak.get().is_null());
        let mut next = empty_vm();
        let controller = next.construct_host("AbortController", &[]).unwrap();
        let (replacement, mut peer) = fetch(&mut next, controller);
        assert_eq!(promise, replacement);
        match socket.read(&mut [0]) {
            Ok(0) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                ) =>
            {
                ()
            }
            result => panic!("request survived shutdown: {result:?}"),
        }
        next.red_pump();
        assert_eq!(next.promise_state(replacement), None);
        assert_eq!(CALLS.get(), 0);
        queue_response(next.red_ctx(), &mut peer);
        settle(&mut next, replacement).unwrap();
        assert_eq!(CALLS.take(), 1);
        assert!(weak.get().is_null());
    }
}

fn graph(m: &mut Vm) -> (V, V, pcm::PcmSink) {
    let context = m
        .construct_host(
            "OfflineAudioContext",
            &[1., 512., 48000.].map(|n| enc(num(n))),
        )
        .unwrap();
    let stream = call(m, context, "createRedStreamSource", &[]);
    let id = m.get(stream, "streamId");
    let sink = pcm::sink(m.number(id) as u64).unwrap();
    let gain = call(m, context, "createGain", &[]);
    let destination = m.get(context, "destination");
    call(m, stream, "connect", &[gain]);
    call(m, gain, "connect", &[destination]);
    m.define_data(context, "source", stream, 0);
    (context, gain, sink)
}

#[test]
fn idle_graph_unregisters_its_pcm_sink_without_another_pump() {
    let mut m = empty_vm();
    let (_, _, sink) = graph(&mut m);
    assert!(!audio::busy(m.red_ctx()));
    assert!(sink.occupied_seconds().is_some());
    drop(m);
    assert!(pcm::sink(sink.id()).is_none());
    assert!(sink.occupied_seconds().is_none());
}

#[test]
fn rendering_graph_releases_pcm_on_completion_and_shutdown() {
    for finish in [true, false] {
        let mut m = empty_vm();
        let g = m.red_ctx();
        let (context, gain, sink) = graph(&mut m);
        let handler = observer(&mut m);
        let event = m.string("statechange".into());
        call(&mut m, context, "addEventListener", &[event, handler]);
        let promise = call(&mut m, context, "startRendering", &[]);
        let weak = WeakTarget::new(&mut m, gain);
        m.collect(true);
        assert!(audio::busy(g));
        assert!(sink.occupied_seconds().is_some());
        assert_eq!(weak.get(), enc(gain) as G);
        assert_eq!(CALLS.get(), 0);
        if finish {
            let buffer = settle(&mut m, promise).unwrap();
            assert_eq!(m.get(buffer, "length"), num(512.));
            assert_eq!(CALLS.take(), 2);
            m.collect(true);
            m.red_pump();
            assert!(pcm::sink(sink.id()).is_none());
            assert!(weak.get().is_null());
        } else {
            m.promise_call("queueMicrotask", U, &[handler], false);
        }
        drop(m);
        assert_eq!(CALLS.get(), 0);
        assert!(weak.get().is_null());
        assert!(!audio::busy(g));
        assert!(pcm::sink(sink.id()).is_none());
        assert!(sink.occupied_seconds().is_none());
    }
}
