#![cfg(feature = "mini")]

use redjs::webapi::worker::{self, ScriptImage, ScriptKind};
use sk_mini_runtime::aot::{entry::Instance, Image};
use std::time::{Duration, Instant};
use std::{env, fs, process::Command};

fn compile(name: &str, source: &str) -> ScriptImage {
    let dir = env::temp_dir().join(format!("sk-script-{}-{name}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let output = Command::new("bun")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/cli"))
        .env("SCRIPT_NAME", name)
        .env("SCRIPT_SOURCE", source)
        .env("SCRIPT_DIR", &dir)
        .args([
            "-e",
            r#"
          import { compileNative } from "./aot/native";
          const file = process.env.SCRIPT_NAME;
          await compileNative({
            source: process.env.SCRIPT_SOURCE,
            compiler: process.env.SK_AOT_COMPILER,
            work: process.env.SCRIPT_DIR,
            script: file === "app" ? undefined : { file, label: file }
          });
        "#,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let bytes = fs::read(dir.join("app.image")).unwrap().leak();
    let entry = fs::read_to_string(dir.join("app.image.entries"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let identity = fs::read(dir.join("app.image.identity"))
        .unwrap()
        .try_into()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    ScriptImage {
        bytes,
        identity,
        entry,
    }
}

#[test]
#[ignore = "requires bun and the SDK's sk-aot in SK_AOT_COMPILER"]
fn worker_and_worklets_run_their_own_images() {
    let echo = compile(
        "echo.js",
        r#"
        self.onmessage = event => {
            const values = event.data.values;
            const bytes = new Uint8Array(event.data.buffer);
            self.postMessage({ sum: values[0] + values[1], name: self.name, byte: bytes[0] });
        };
    "#,
    );
    let spin = compile(
        "spin.js",
        r#"
        self.onmessage = () => {
            self.postMessage("started");
            try { while (true) {} } catch { while (true) {} }
        };
    "#,
    );
    let tone = compile(
        "tone.js",
        r#"
        registerProcessor("tone", class extends AudioWorkletProcessor {
            process(inputs, outputs) {
                outputs[0][0].fill(0.25);
                if (currentFrame >= 128 && !this.sent) {
                    this.sent = true;
                    this.port.postMessage({ frames: outputs[0][0].length, level: outputs[0][0][0], time: currentTime });
                }
                return true;
            }
        });
    "#,
    );
    let second = compile(
        "second.js",
        r#"
        registerProcessor("second", class extends AudioWorkletProcessor {
            constructor() {
                super();
                this.port.onmessage = e => this.port.postMessage(e.data + 1);
            }
            process() { return true; }
        });
    "#,
    );
    assert!(worker::set_script_images(move |request| {
        match (request.kind, request.path) {
            (ScriptKind::Worker, "echo.js") => Some(echo),
            (ScriptKind::Worker, "spin.js") => Some(spin),
            (ScriptKind::Worklet, "tone.js") => Some(tone),
            (ScriptKind::Worklet, "second.js") => Some(second),
            _ => None,
        }
    }));
    assert!(worker::set_script_runtime(|kind, image| {
        // SAFETY: the provider only returns the test compiler's process-lifetime images.
        unsafe { sk_mini_runtime::script_runtime(kind, image) }
    }));
    let app = compile(
        "app",
        r#"
        const w = new Worker("echo.js", { name: "mini" });
        w.onmessage = e => {
            globalThis.answer = e.data.sum === 42 && e.data.name === "mini" && e.data.byte === 7;
            w.terminate();
        };
        w.onerror = () => { globalThis.workerFailed = true; };
        const bytes = new Uint8Array([7, 11]);
        const buffer = bytes.buffer;
        w.postMessage({ values: [17, 25], buffer }, [buffer]);
        globalThis.transferred = buffer.detached && buffer.byteLength === 0 && bytes.length === 0;
        const wrong = new Worker("tone.js");
        wrong.onerror = () => { globalThis.wrongWorker = true; };
        function restart(count) {
            const spinner = new Worker("spin.js");
            spinner.onmessage = e => {
                if (e.data !== "started") return;
                spinner.terminate();
                if (count === 1) globalThis.stopped = true;
                else restart(count - 1);
            };
            spinner.postMessage(0);
        }
        restart(3);
        const context = new AudioContext();
        globalThis.context = context;
        context.audioWorklet.addModule("echo.js").catch(() => { globalThis.wrongModule = true; });
        context.audioWorklet.addModule("tone.js").then(() => {
            globalThis.toneLoaded = true;
            return context.audioWorklet.addModule("second.js");
        }).then(() => {
            globalThis.secondLoaded = true;
            const source = new AudioWorkletNode(context, "tone", { numberOfInputs: 0 });
            source.port.onmessage = e => {
                globalThis.rendered = e.data.frames === 128 && e.data.level === 0.25 && e.data.time > 0;
            };
            source.connect(context.destination);
            const second = new AudioWorkletNode(context, "second");
            second.port.onmessage = e => { globalThis.echoed = e.data === 42; };
            second.port.postMessage(41);
            globalThis.nodes = [source, second];
        }).catch(e => { globalThis.error = String(e); });
    "#,
    );
    let image = Image::parse(app.bytes).unwrap();
    let mut instance = Box::new(Instance::new(&image).unwrap());
    // SAFETY: the boxed owner stays in place until all calls and the pump have returned.
    let g = unsafe { instance.context() };
    instance.import_host_globals().unwrap();
    unsafe { instance.evaluate(app.entry) }.unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut status = Vec::new();
    while Instant::now() < deadline {
        unsafe { redjs::web::pump(g, 15, std::ptr::null_mut()) };
        instance.after_wave();
        if let Some(error) = instance.global("error") {
            panic!("worklet load failed: {:?}", instance.text(&error));
        }
        status = [
            "answer",
            "toneLoaded",
            "secondLoaded",
            "rendered",
            "echoed",
            "stopped",
            "transferred",
            "wrongWorker",
            "wrongModule",
        ]
        .map(|name| (name, instance.global(name).and_then(|v| v.as_bool())))
        .to_vec();
        if status.iter().all(|(_, v)| *v == Some(true)) && worker::live_workers().is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "worker and worklet results: {status:?}, worker error: {:?}, live: {:?}",
        instance.global("workerFailed"),
        worker::live_workers()
    );
}
