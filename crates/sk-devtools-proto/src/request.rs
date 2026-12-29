use crate::{
    allocations, components, console, debug, effects, heap, indexeddb, issues, memory, network,
    reply, trace,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    #[serde(
        default,
        deserialize_with = "optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub token: Option<String>,
    #[serde(
        default,
        deserialize_with = "optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub window: Option<f64>,
    #[serde(flatten)]
    pub command: Command,
}

// Wrong-typed arguments follow the missing-argument path, including its command-specific errors.
fn optional<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Paths {
    List(#[serde(deserialize_with = "strings")] Vec<String>),
    Text(String),
    Other(Value),
}

fn strings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Ok(Vec::<Value>::deserialize(d)?
        .into_iter()
        .filter_map(|v| match v {
            Value::String(s) => Some(s),
            _ => None,
        })
        .collect())
}

pub type DialogPaths = Paths;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Button {
    Label(String),
    Index(f64),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Schedule {
    Pump,
    Read,
    Listener,
    IsolatePool,
}

pub struct Metadata {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub schedule: Schedule,
    pub args: &'static [Argument],
    pub cli: bool,
}

impl Metadata {
    pub fn needs_frame(&self) -> bool {
        self.schedule == Schedule::Pump
    }
    pub fn off_pump(&self) -> bool {
        self.schedule == Schedule::Listener
    }
    pub fn isolate_pool(&self) -> bool {
        self.schedule == Schedule::IsolatePool
    }
}

pub struct Argument {
    pub name: &'static str,
    pub kind: &'static str,
    pub description: &'static str,
    pub required: bool,
}

macro_rules! kind {
    (String) => {
        "string"
    };
    (f64) => {
        "number"
    };
    (bool) => {
        "boolean"
    };
    (Paths) => {
        "array"
    };
    (DialogPaths) => {
        "string"
    };
    (Button) => {
        "string"
    };
}

pub trait Call: Into<Command> {
    type Data: Serialize + serde::de::DeserializeOwned;
}

macro_rules! commands {
    (@description) => { "" };
    (@description $desc:expr) => { $desc };
    ($($variant:ident($name:literal $(| $alias:literal)*, $schedule:ident, $cli:literal) -> $data:ty {
        $($field:ident: $ty:ident => $key:literal $(, $desc:expr, $required:literal)?;)*
    })*) => {
        $(
            #[derive(Default, Debug, Serialize, Deserialize)]
            pub struct $variant {
                $(
                    #[serde(rename = $key, default, deserialize_with = "optional", skip_serializing_if = "Option::is_none")]
                    pub $field: Option<$ty>,
                )*
            }
            impl Call for $variant { type Data = $data; }
            impl From<$variant> for Command {
                fn from(args: $variant) -> Self { Self::$variant(args) }
            }
        )*

        #[derive(Debug, Serialize, Deserialize)]
        #[serde(tag = "cmd")]
        pub enum Command {
            $(#[serde(rename = $name $(, alias = $alias)*)]
              $variant($variant),)*
        }

        impl Command {
            pub fn metadata(&self) -> &'static Metadata {
                match self { $(Self::$variant(_) => &COMMANDS[Id::$variant as usize],)* }
            }
        }

        enum Id { $($variant,)* }
        pub static COMMANDS: &[Metadata] = &[
            $(Metadata {
                name: $name,
                aliases: &[$($alias),*],
                schedule: Schedule::$schedule,
                cli: $cli,
                args: &[$(Argument {
                    name: $key, kind: kind!($ty),
                    description: commands!(@description $($desc)?),
                    required: false $(|| $required)?,
                },)*],
            },)*
        ];
    }
}

impl Command {
    pub fn schedule(&self) -> Schedule {
        match self {
            Self::Effects(args) if matches!(args.op.as_deref(), Some("set" | "reset")) => {
                Schedule::Pump
            }
            Self::Dialog(args) if args.op.as_deref().is_some_and(|op| op != "list") => {
                Schedule::Pump
            }
            Self::Power(args) if args.scheme.is_some() || args.pressure.is_some() => Schedule::Pump,
            Self::Storage(args) if args.op.as_deref().is_some_and(|op| op != "list") => {
                Schedule::Pump
            }
            Self::NetCache(args) if args.op.as_deref() == Some("clear") => Schedule::Pump,
            Self::Components(args) if matches!(args.op.as_deref(), Some("edit" | "store-edit")) => {
                Schedule::Pump
            }
            Self::Trace(args)
                if matches!(
                    args.op.as_deref(),
                    Some("start" | "stop" | "mark" | "recording-start" | "recording-stop")
                ) =>
            {
                Schedule::Pump
            }
            Self::Heap(args) if matches!(args.op.as_deref(), Some("take" | "clear")) => {
                Schedule::Read
            }
            Self::Permissions(args) if args.op.as_deref().unwrap_or("list") != "list" => {
                Schedule::Pump
            }
            _ => self.metadata().schedule,
        }
    }
}

const SELECTOR: &str =
    "a CSS selector, matched by the same sk-css cascade matcher the app styles with";
const INDEX: &str = "which match to use when the selector matches several (0-based)";
const NODE: &str = "a node id from sk_tree/sk_query, when you already have one";
const SINCE: &str = "first sequence number to return (the `next` from the last call)";
const X: &str = "window x, when no selector is given";
const Y: &str = "window y, when no selector is given";
commands! {
    Ping("ping" | "hello", Read, true) -> reply::Ping {
    }
    Query("query", Read, true) -> reply::Query {
        selector: String => "selector", SELECTOR, true;
        quiet: bool => "quiet";
        ids: bool => "ids";
    }
    Text("text", Read, true) -> reply::Text {
        selector: String => "selector", SELECTOR, true;
        index: f64 => "index", INDEX, false;
    }
    Tree("tree", Read, true) -> Option<reply::Tree> {
        selector: String => "selector", "subtree root (default: the mounted root, or what `window` paints)", false;
        node: f64 => "node", "subtree root as a node id, when you already have one", false;
        depth: f64 => "depth", "levels to descend (default 6)", false;
    }
    Styles("styles", Read, true) -> reply::Styles {
        css: bool => "css";
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        node: f64 => "node", NODE, false;
    }
    Rules("rules", Read, true) -> reply::Rules {
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        node: f64 => "node", NODE, false;
    }
    Highlight("highlight", Pump, true) -> reply::Highlight {
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        node: f64 => "node", NODE, false;
        ttl_ms: f64 => "ttlMs", "expire after this many ms (default: until cleared)", false;
        label: String => "label", "chip text (default: tag.class · WxH)", false;
        clear: bool => "clear", "remove the outline", false;
    }
    Pick("pick", Pump, true) -> reply::PickReply {
        op: String => "op", "\"start\", \"status\" or \"stop\"; absent preserves stateless pointer polling", false;
    }
    Click("click", Pump, true) -> reply::Click {
        selector: String => "selector", SELECTOR, true;
        index: f64 => "index", INDEX, false;
        button: f64 => "button", "0 left, 1 middle, 2 right", false;
    }
    Focus("focus", Pump, true) -> reply::Focus {
        selector: String => "selector", SELECTOR, true;
        index: f64 => "index", INDEX, false;
    }
    Type("type", Pump, true) -> reply::Input {
        selector: String => "selector", SELECTOR, true;
        text: String => "text", "the text to type", true;
        index: f64 => "index", INDEX, false;
    }
    Ime("ime", Pump, true) -> reply::Ime {
        selector: String => "selector", SELECTOR, true;
        text: String => "text", "the pre-edit, or the committed text; \"\" cancels the composition", true;
        commit: bool => "commit", "commit the composition with `text`", false;
        index: f64 => "index", INDEX, false;
    }
    Key("key", Pump, true) -> reply::Key {
        key: String => "key", "key name, optionally Mod+Key", true;
        code: String => "code", "physical KeyboardEvent.code (default: US layout)", false;
        action: String => "action", "press (default), down or up", false;
        repeat: bool => "repeat", "send a repeated keydown for a held key", false;
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
    }
    DragFiles("drag-files", Pump, true) -> reply::Drag {
        kind: String => "kind", "enter, over, leave or drop (default)", false;
        paths: Paths => "paths", "absolute paths to files and directories", false;
        selector: String => "selector", SELECTOR, false;
        x: f64 => "x", "client X in pixels", false;
        y: f64 => "y", "client Y in pixels", false;
        index: f64 => "index", INDEX, false;
        text: String => "text", "text/plain item", false;
        url: String => "url", "text/uri-list item", false;
        allowed: f64 => "allowed", "source actions bitmask: copy=1, move=2, link=4", false;
        ctrl: bool => "ctrl", "Control pressed", false;
        shift: bool => "shift", "Shift pressed", false;
        alt: bool => "alt", "Alt pressed", false;
        meta: bool => "meta", "Meta pressed", false;
    }
    DragDocument("drag-document", Pump, true) -> reply::Drag {
        kind: String => "kind", "arm, enter, over, leave, drop or cancel", false;
        paths: Paths => "paths";
        selector: String => "selector", SELECTOR, false;
        x: f64 => "x";
        y: f64 => "y";
        index: f64 => "index";
        text: String => "text";
        url: String => "url";
        allowed: f64 => "allowed";
        ctrl: bool => "ctrl";
        shift: bool => "shift";
        alt: bool => "alt";
        meta: bool => "meta";
    }
    Mouse("mouse", Pump, true) -> Option<reply::Mouse> {
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        x: f64 => "x", X, false;
        y: f64 => "y", Y, false;
        kind: String => "kind", "move (default) | down | up | click", false;
        button: f64 => "button", "0 left, 1 middle, 2 right", false;
        held: bool => "held", "the move is a drag: the button is down during it (a text selection follows it)", false;
        clicks: f64 => "clicks", "the press's click count: 2 selects a word, 3 a paragraph", false;
        shift: bool => "shift", "Shift is held (Shift+click extends a text selection)", false;
    }
    Pen("pen", Pump, true) -> reply::Pen {
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        x: f64 => "x", X, false;
        y: f64 => "y", Y, false;
        kind: String => "kind", "hover (default) | down | move | up | leave", false;
        pressure: f64 => "pressure", "tip pressure 0..1 while touching (default 0.5)", false;
        tilt_x: f64 => "tiltX", "tilt toward +x, degrees", false;
        tilt_y: f64 => "tiltY", "tilt toward +y, degrees", false;
        twist: f64 => "twist", "rotation about the pen's axis, degrees", false;
        eraser: bool => "eraser", "the eraser end", false;
        barrel: bool => "barrel", "the barrel button is held", false;
        from_x: f64 => "fromX", "where the readings of a move start", false;
        from_y: f64 => "fromY", "where the readings of a move start", false;
        from_pressure: f64 => "fromPressure", "the pressure the readings ramp from (default: --pressure)", false;
        steps: f64 => "steps", "how many readings the move carries", false;
        interval: f64 => "interval", "milliseconds between the readings (default 4)", false;
    }
    Touch("touch", Pump, true) -> reply::Touch {
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        x: f64 => "x", X, false;
        y: f64 => "y", Y, false;
        kind: String => "kind", "start | move (default) | end | cancel", false;
        id: f64 => "id", "which contact (default 1); contacts down at once need different ids", false;
        pressure: f64 => "pressure", "contact pressure 0..1, as a digitizer that reports it", false;
        width: f64 => "width", "contact width, CSS px", false;
        height: f64 => "height", "contact height, CSS px", false;
        time: f64 => "time", "when the contact moved, in ms on the caller's own clock: fling speed comes from these times instead of when each command arrived (default: on arrival)", false;
    }
    Scroll("scroll", Pump, true) -> reply::Scroll {
        selector: String => "selector", SELECTOR, true;
        dy: f64 => "dy", "vertical delta, positive = down", false;
        dx: f64 => "dx", "horizontal delta", false;
        index: f64 => "index", INDEX, false;
    }
    Wheel("wheel", Pump, true) -> reply::Wheel {
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        x: f64 => "x", X, false;
        y: f64 => "y", Y, false;
        dy: f64 => "dy", "vertical delta, DOM signs: positive scrolls DOWN", false;
        dx: f64 => "dx", "horizontal delta", false;
        lines: bool => "lines", "the deltas count lines, as a notched mouse wheel reports them; a touchpad reports pixels", false;
        phase: String => "phase", "start | move | end | cancel of the fingers' part of a touchpad gesture; momentum moves after its end (default: move, as a wheel reports)", false;
        ctrl: bool => "ctrl", "Ctrl is held (a ctrl+wheel zooms in most apps)", false;
        shift: bool => "shift", "Shift is held", false;
        alt: bool => "alt", "Alt is held", false;
    }
    Pinch("pinch", Pump, true) -> reply::Pinch {
        kind: String => "kind", "gesture (default), start, change, end or cancel", false;
        selector: String => "selector", SELECTOR, false;
        index: f64 => "index", INDEX, false;
        x: f64 => "x", "window x", false;
        y: f64 => "y", "window y", false;
        scale: f64 => "scale", "scale multiplier for a change, greater than zero", false;
        ctrl: bool => "ctrl", "physical Control", false;
        shift: bool => "shift", "physical Shift", false;
        alt: bool => "alt", "physical Alt/Option", false;
        meta: bool => "meta", "physical Meta/Command", false;
    }
    StyleSet("style-set", Pump, true) -> reply::StyleEdit {
        node: f64 => "node", NODE, true;
        property: String => "property", "CSS property name", true;
        value: String => "value", "inline CSS value, empty to remove", true;
    }
    StyleToggle("style-toggle", Pump, true) -> reply::StyleEdit {
        node: f64 => "node", NODE, true;
        rule: f64 => "rule", "source order from rules", true;
        index: f64 => "index", "zero-based declaration index", true;
    }
    Complete("complete", Read, true) -> reply::Completion {
        text: String => "text", "console input", true;
        cursor: f64 => "cursor", "UTF-16 cursor offset", true;
        node: f64 => "node", NODE, false;
    }
    Eval("eval", Pump, true) -> reply::Eval {
        source: String => "source", "main, worker:<id> or isolate:<id>", false;
        js: String => "js", "JavaScript source", true;
        node: f64 => "node", NODE, false;
        settle: bool => "await", "answer when the promise the source makes settles, with what it settles to; isolates always do. `$0` is the node only until the source first waits", false;
    }
    Sources("sources", Read, true) -> Vec<String> {}
    Debug("debug", Read, true) -> debug::Reply {
        op: String => "op", "\"status\" (default), \"enable\", \"detach\", \"break\", \"unbreak\", \"exceptions\", \"pause\", \"wait\", \"resume\", \"step\", \"stack\", \"select\", \"scopes\", \"properties\", \"eval\", \"set\", \"stop\", \"scripts\", \"source\" or \"symbols\"", false;
        context: String => "context", "what runs the JavaScript: \"main\", the window (default), \"worker:<id>\" or \"isolate:<id>\", as the `contexts` of the state list them. For everything about a pause; breakpoints and op=exceptions hold in all of them, and op=wait without it takes the first that pauses", false;
        session: String => "session", "whose breakpoints these are: a name keeps them for five minutes after its last command; without one they last as long as the connection", false;
        url: String => "url", "for op=break, source and step to a place: the script's URL, or the path of a module of a dev build, such as src/App.vue; it may still have to load", false;
        script: f64 => "script", "instead of `url`: a script's number, from op=scripts or a place", false;
        line: f64 => "line", "a line of the source file, from 1, or of the code the app runs where that has no source map; for op=source: the first line to return", false;
        column: f64 => "column", "from 1; without it, the first place in the line that can stop", false;
        generated: bool => "generated", "for op=break, source and step to a place: `line` is one of the code the app runs, also where that has a source map", false;
        condition: String => "condition", "for op=break: stop only where this expression is true", false;
        log: String => "log", "for op=break: print these expressions, separated by commas, to the console and never stop", false;
        node: f64 => "node", "for op=break: stop before script changes this element; an id from query, tree or pick", false;
        selector: String => "selector", "for op=break: the element, by a CSS selector that matches one", false;
        wait: bool => "wait", "for op=break with `selector`: if no element matches, wait for one", false;
        on: String => "on", "for op=break at an element: \"children\" (its child nodes and their text), \"attributes\" or \"removal\"", false;
        folder: String => "folder", "for op=symbols: the absolute path of the .sk/symbols folder that `sk build` or `sk publish` wrote with this very build. An app that still is beside it finds it by itself", false;
        breakpoint: f64 => "breakpoint", "for op=unbreak: its number; without one, every breakpoint of the session", false;
        mode: String => "mode", "for op=exceptions: \"none\", \"uncaught\" or \"all\"", false;
        statements: bool => "statements", "for op=enable: false does not stop at `debugger` statements, and hot code stays fast", false;
        kind: String => "kind", "for op=step: \"over\" (default), \"into\", \"out\" or \"to\" the place in `url` or `script` and `line`", false;
        pause: f64 => "pause", "the pause this is about: an error if the app has gone on since", false;
        frame: f64 => "frame", "for op=select, scopes, eval and set: a frame's number, from op=stack (default: the selected one)", false;
        scope: f64 => "scope", "for op=scopes and set: one scope's number", false;
        object: String => "object", "for op=properties: the `object` of a value", false;
        expression: String => "expression", "for op=eval: the code to run in the frame; for op=set: what the new value is", false;
        name: String => "name", "for op=set: the variable", false;
        offset: f64 => "offset", "for op=stack: the first frame to return", false;
        limit: f64 => "limit", "how many frames, variables, properties or lines to return", false;
        timeout_ms: f64 => "timeoutMs", "for op=wait: how long to wait for a pause", false;
        lease_ms: f64 => "leaseMs";
    }
    Logs("logs", Read, true) -> reply::Logs {
        since: f64 => "since", SINCE, false;
    }
    Stack("stack", Listener, true) -> console::Stack {
        text: String => "text", "a stack as `Error.stack` or a log entry's `stack` gives it", true;
    }
    Screenshot("screenshot", Pump, true) -> reply::Screenshot {
        path: String => "path", "output PNG path (default: <dist>/screenshots/<n>.png)", false;
        backend: String => "backend", "\"auto\" (default), \"render_to_image\" or \"print_window\"", false;
    }
    Windows("windows", Read, true) -> reply::Windows {
        inspector_pid: f64 => "inspectorPid";
        native: bool => "native", "include native window diagnostics", false;
    }
    Perf("perf", Read, true) -> reply::Perf {
    }
    Mem("mem", Read, true) -> memory::Memory {
        gc: bool => "gc", "run two full JSC collections first and report before/after (changes state)", false;
        code: bool => "code", "like gc, after deleting all compiled code that is not running (bytecode, JIT): what is left is data", false;
        regions: bool => "regions", "also walk the process heap (it is locked meanwhile — tens of ms on a big heap) so the address walk can tell the heap's reservations apart, and list the biggest unattributed ones", false;
    }
    Trace("trace", Read, true) -> trace::Trace {
        op: String => "op", "recording-start | recording-stop | recording-status | frames | frame | spans; legacy start | stop | peek (default) | mark", false;
        frame_id: f64 => "frameId", "for op=frame: a captured frame id", false;
        offset: f64 => "offset", "paged result offset, starting at zero", false;
        limit: f64 => "limit", "page size: frames <=240, frame spans <=1000, range spans <=50000", false;
        from_ms: f64 => "fromMs", "for op=spans: the range start, in ms since the recording started", false;
        to_ms: f64 => "toMs", "for op=spans: the range end, in ms since the recording started", false;
        min_ms: f64 => "minMs", "for op=spans: leave out spans shorter than this", false;
        frames: bool => "frames", "legacy stop/peek: include every stored aggregate frame", false;
        label: String => "label", "legacy mark: the label", false;
        cap: f64 => "cap", "recording-start: 16..10000 frames (default 1200); legacy start default 20000", false;
        lease_ms: f64 => "leaseMs";
    }
    Net("net", Read, true) -> network::Net {
        since: f64 => "since", SINCE, false;
    }
    NetDetail("net_detail" | "net-detail", Read, true) -> network::Detail {
        seq: f64 => "seq", "the row's `seq`, from sk_net", true;
    }
    NetCache("net_cache" | "net-cache", Read, true) -> network::CacheReply {
        op: String => "op", "\"stats\" (default) or \"clear\"", false;
    }
    NetFrames("net_frames" | "net-frames", Listener, true) -> network::Frames {
        seq: f64 => "seq", "the `seq` of any of the socket's rows, from sk_net", true;
        since: f64 => "since", "first message number to return (the `next` from the last call)", false;
    }
    NetConditions("net_conditions" | "net-conditions", Listener, true) -> network::Conditions {
        preset: String => "preset", "none, offline, slow-3g or fast-3g; replaces the four below, keeps the blocked URLs", false;
        offline: bool => "offline", "every request and connection fails and navigator.onLine is false", false;
        latency: f64 => "latency", "ms before each request", false;
        download: f64 => "download", "kbit/s for everything the app receives, 0 for no limit", false;
        upload: f64 => "upload", "kbit/s for everything the app sends, 0 for no limit", false;
        block: String => "block", "URL patterns to fail, separated by spaces; `*` is any text and a pattern matches anywhere in the URL; empty blocks nothing", false;
        reset: bool => "reset", "undo all of it", false;
    }
    NetHar("net_har" | "net-har", Listener, true) -> network::Har {
        path: String => "path", "absolute path of the .har file to write", true;
        sensitive: bool => "sensitive", "include the values of cookies and of headers and URL parameters that carry credentials", false;
    }
    Storage("storage", Read, true) -> reply::Storage {
        area: String => "area", "\"local\" (default) or \"session\"", false;
        op: String => "op", "\"list\" (default), \"set\", \"remove\" or \"clear\"", false;
        key: String => "key", "the entry to set or remove, using the spelling from list", false;
        value: String => "value", "the value, for op=set. Use \\ud800 for a lone surrogate and \\\\ud800 for literal text", false;
    }
    IndexedEdit("idb-edit", Pump, true) -> bool {
        op: String => "op", "\"set\" or \"remove\" a record, \"clear\" an object store or \"delete\" a database", true;
        database: String => "database", "database name", true;
        store: String => "store", "object store name; not for op=delete", false;
        key: String => "key", "the record's primary key as JSON; {\"date\": ms} and {\"binary\": \"hex\"} for the kinds JSON lacks", false;
        value: String => "value", "for op=set: the new value as JSON", false;
    }
    ClearData("clear-data", Pump, true) -> reply::ClearData {
        storage: bool => "storage", "localStorage and sessionStorage", false;
        indexeddb: bool => "indexeddb", "every IndexedDB database; one the app has open is emptied and stays", false;
        caches: bool => "caches", "the HTTP cache", false;
        permissions: bool => "permissions", "the answers given to the app's permission prompts", false;
    }
    IndexedDb("indexeddb", Listener, true) -> indexeddb::Reply {
        op: String => "op", "\"list\" (default), \"schema\" or \"records\"", false;
        database: String => "database", "database name", false;
        store: String => "store", "object store name", false;
        index: String => "index", "optional index name; absent walks primary keys", false;
        after: String => "after", "opaque hexadecimal nextCursor from the preceding page", false;
        limit: f64 => "limit", "records per page, 1..100 (default 50)", false;
        search: String => "search", "key and bounded preview search, up to 256 characters; excludes Blob bodies", false;
    }
    Allocations("allocations", Listener, true) -> allocations::Allocations {
        op: String => "op", "\"status\" (default), \"start\", \"stop\" or \"snapshot\"", false;
        sample_every: f64 => "sampleEvery", "pointer-hash sample interval, 1..4096; observed counts are not extrapolated", false;
        max_events: f64 => "maxEvents", "event buffer capacity, 1024..65536", false;
        category: String => "category", "category substring filter", false;
        site: String => "site", "explicit site substring filter", false;
        min_size: f64 => "minSize", "minimum allocation size in bytes", false;
        max_size: f64 => "maxSize", "maximum allocation size in bytes", false;
        limit: f64 => "limit", "maximum grouped rows, 1..2000 (default 300)", false;
        lease_ms: f64 => "leaseMs";
    }
    Heap("heap", Listener, true) -> heap::Heap {
        op: String => "op", "\"list\" (default), \"take\", \"summary\", \"objects\", \"retainers\", \"read\", \"drop\" or \"clear\"", false;
        source: String => "source", "for op=take: main (default), worker:<id> or isolate:<id>", false;
        snapshot: f64 => "snapshot", "the id of a snapshot, from take or list (default: the newest)", false;
        base: f64 => "base", "for op=summary and objects: an earlier snapshot to compare with", false;
        detached: bool => "detached", "for op=summary and objects: only elements that are in no window, by tag", false;
        name: String => "name", "for op=objects: the constructor, or the tag with detached", false;
        node: f64 => "node", "for op=retainers: a node id from objects", false;
        limit: f64 => "limit", "rows, 1..1000 (default 50)", false;
        offset: f64 => "offset", "for op=read: where the chunk starts", false;
    }
    Dialog("dialog", Read, true) -> reply::Dialog {
        op: String => "op", "\"list\" (default), \"answer\", \"choose\" or \"cancel\"", false;
        id: f64 => "id", "the dialog to answer, choose in or cancel (from `list`)", false;
        paths: DialogPaths => "paths", "for op=answer: absolute paths, separated by `|` (the wire also takes an array)", false;
        button: Button => "button", "for op=choose: the button's label (\"Allow\", \"Block\") or its index", false;
    }
    Isolates("isolates", IsolatePool, true) -> reply::Isolates {
    }
    Permissions("permissions", IsolatePool, true) -> reply::PermissionReply {
        op: String => "op", "\"list\" (default) or \"reset\"", false;
        name: String => "name", "for op=reset: the permission, e.g. \"microphone\" (default: every one with a prompt)", false;
    }
    Power("power", Read, true) -> reply::Power {
        scheme: String => "scheme", "\"balanced\", \"saving\", \"performance\" or \"system\"", false;
        pressure: String => "pressure", "\"nominal\", \"fair\", \"serious\", \"critical\" or \"system\"", false;
    }
    Components("components", Read, true) -> components::Reply {
        op: String => "op", "\"tree\" (default), \"detail\", \"edit\", \"stores\", \"store-edit\" or \"owner\"", false;
        component: f64 => "component", "a component id from the tree", false;
        store: String => "store", "a Pinia store id, for op=store-edit", false;
        section: String => "section", "the section of the value to edit: props, setup, data or state", false;
        path: String => "path", "for an edit: the keys from the section down to the value, joined by dots", false;
        value: String => "value", "for an edit: the new value as a JSON literal", false;
        node: f64 => "node", "for op=owner: the element whose component to find", false;
    }
    Issues("issues", Read, true) -> issues::Issues {
    }
    DomEdit("dom-edit", Pump, true) -> reply::DomEdit {
        op: String => "op", "attr, remove-attr, rename-attr, text, class, delete, duplicate, html, restore, scroll-into-view, outer-html or selector", true;
        node: f64 => "node", NODE, true;
        name: String => "name", "the attribute", false;
        to: String => "to", "for rename-attr: the new attribute name", false;
        value: String => "value", "the attribute value, text, class list or HTML", false;
        parent: f64 => "parent", "for restore: where the node goes back", false;
        anchor: f64 => "anchor", "for restore: the sibling it goes back before (0: last)", false;
        drop: String => "drop", "for restore: comma-separated node ids to take out", false;
    }
    ForceState("force-state", Pump, true) -> reply::Forced {
        node: f64 => "node", NODE, true;
        states: String => "states", "comma-separated: hover, active, focus, focus-visible, focus-within, checked, disabled; empty clears", true;
    }
    Emulate("emulate", Pump, true) -> reply::Emulation {
        width: f64 => "width", "resize the window's content to this width, CSS px", false;
        height: f64 => "height", "and height", false;
        dpr: f64 => "dpr", "render the window at this device pixel ratio, 0.25 to 5; 0 goes back to the display's", false;
        cpu: f64 => "cpu", "slow the app's main-thread work by this factor: 1 (off), 2, 4 or 6", false;
        frame: f64 => "frame", "move CSS animations and transitions on by this many ms in every frame, however long it takes: 1 to 1000; 0 follows the clock", false;
        feature: String => "feature", "a media feature to override until the connection closes: prefers-color-scheme, prefers-reduced-motion or any `media` takes", false;
        value: String => "value", "its keyword, or system", false;
        reset: bool => "reset", "undo every emulation", false;
    }
    Rendering("rendering", Pump, true) -> reply::Rendering {
        paint: bool => "paint", "flash the regions that differ from the frame before", false;
        shifts: bool => "shifts", "flash the elements layout moved within their parent", false;
        layers: bool => "layers", "outline isolated layers, backdrop readers and shader effects", false;
        hits: bool => "hits", "outline the hit-test boxes of elements with pointer listeners", false;
        meter: bool => "meter", "a frame rate and frame time meter in a corner of the window", false;
        reset: bool => "reset", "remove every overlay", false;
    }
    Media("media", Pump, true) -> reply::Media {
        feature: String => "feature", "Media feature name", false;
        value: String => "value", "Feature keyword or system", false;
    }
    Shaders("shaders", Pump, false) -> serde_json::Value {
        op: String => "op";
        binding: f64 => "binding";
        field: String => "field";
        value: String => "value";
    }
    Effects("effects", Read, true) -> effects::Effects {
        op: String => "op", "\"list\" (default), \"painted\", \"node\", \"set\" or \"reset\"", false;
        node: f64 => "node", NODE, false;
        value: String => "value", "for op=set: the `--shading` value, e.g. frost(0.6, 14px) or none", false;
    }
    Raise("raise", Pump, true) -> reply::Raise {
    }
    CaptureHeartbeat("capture-heartbeat", Listener, false) -> reply::Heartbeat {
    }
    Awake("awake", Pump, true) -> reply::Awake {
        on: bool => "on", "true: the app draws every frame and stays a visible page even when covered or minimised, until false or until this connection closes; absent reports the holds", false;
    }
    MousePressure("mouse_pressure", Pump, false) -> reply::MousePressure {
        selector: String => "selector";
        index: f64 => "index";
        x: f64 => "x";
        y: f64 => "y";
        stage: f64 => "stage";
        pressure: f64 => "pressure";
    }
}

impl From<DragDocument> for DragFiles {
    fn from(a: DragDocument) -> Self {
        Self {
            kind: a.kind,
            paths: a.paths,
            selector: a.selector,
            x: a.x,
            y: a.y,
            index: a.index,
            text: a.text,
            url: a.url,
            allowed: a.allowed,
            ctrl: a.ctrl,
            shift: a.shift,
            alt: a.alt,
            meta: a.meta,
        }
    }
}
