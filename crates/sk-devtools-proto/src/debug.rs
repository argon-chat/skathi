//! `debug`: breakpoints, stepping and inspection of the app's JavaScript.
//!
//! Lines and columns count from 1. In a module of a dev build they are those of the file it was
//! written in, elsewhere those of the code the app runs. What belongs to a pause carries its number,
//! so that a request that comes late gets an error and not other data.

use serde::{Deserialize, Serialize};

/// The feature an app lists, and the stream it takes, where its JavaScript can be debugged.
pub const FEATURE: &str = "debug";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub script: u32,
    pub url: String,
    /// The module a dev build loaded from there, whose `url` changes with every load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// The source file that `line` and `column` are in, an absolute path. Without it they are in the
    /// code the app runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    /// With `file`: where that is in the code the app runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated: Option<Position>,
    /// `file` was edited since: the line is one of the version the app runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
    /// Why the code of an app has no `file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmapped: Option<String>,
    /// The context whose `script` this is, unless that is `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Breakpoint {
    pub breakpoint: u32,
    /// Whose it is: a named session, or `connection` for one that lasts as long as its connection.
    pub session: String,
    /// What was asked for; `places` has where that is. The line moves with an edit of the file.
    pub url: String,
    pub line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// The expression it prints to the console instead of stopping.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
    /// Empty until a script with this URL has loaded, or with a `note`. A line of a template can be
    /// in several.
    pub places: Vec<Place>,
    /// Why it cannot stop in the script that has loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What its condition or its expression threw last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Stops before script changes an element, while the tree is still as it was. Only the window has some.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DomBreakpoint {
    /// Counted together with those in the code.
    pub breakpoint: u32,
    pub session: String,
    pub node: u32,
    /// The tag, id and classes the element had when this was set.
    pub label: String,
    /// `children`, `attributes` or `removal`.
    pub on: String,
    /// Finds the element again, also in the next run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    /// No element matches `selector` yet, and `node` is 0.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
    /// Why it does not stop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Value {
    /// `undefined`, `null`, `boolean`, `number`, `string`, `symbol`, `bigint`, `function` or `object`.
    #[serde(rename = "type")]
    pub kind: String,
    /// A primitive as text, at most 200 characters; a function's name; an error's message.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub class: String,
    /// The length of a string, an array or a typed array.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<f64>,
    /// Asks for its properties, as long as the pause lasts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paused {
    pub pause: u64,
    /// `breakpoint`, `dom`, `exception`, `debugger-statement`, `pause` or `step`.
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub breakpoint: Option<u32>,
    /// What is about to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dom: Option<DomBreakpoint>,
    /// Which attribute of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exception: Option<Value>,
    pub function: String,
    pub place: Option<Place>,
    /// The line it stopped in, or the part of a long one around the column.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
}

/// The result of a command that a pause interrupted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Finished {
    pub pause: u64,
    pub command: String,
    pub reply: serde_json::Value,
}

/// Something that runs JavaScript: `main`, the window's, `worker:<id>` or `isolate:<id>`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub context: String,
    /// The name the app gave it, or its file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// The pause it is at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<u64>,
    /// Why it cannot be debugged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// Sessions, breakpoints and what to stop for are the app's; `attached`, `requested`, `paused`,
/// `refused` and `finished` are those of one context.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub context: String,
    /// The debugger is on: the engine keeps its code ready to stop.
    pub attached: bool,
    /// A pause was asked for and waits for script to run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub requested: bool,
    pub paused: Option<Paused>,
    /// The program that the app is embedded in refused the last pause: which one, as a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// `none`, `uncaught` or `all`: the strictest any session asked for.
    pub exceptions: String,
    pub breakpoints: Vec<Breakpoint>,
    #[serde(default, rename = "domBreakpoints")]
    pub dom_breakpoints: Vec<DomBreakpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished: Option<Finished>,
    #[serde(default)]
    pub contexts: Vec<Context>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub frame: u32,
    pub function: String,
    pub place: Option<Place>,
    /// Code of the runtime or of a package, not of the app.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
}

/// A function that is suspended at an `await` for the one before it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Awaiting {
    pub function: String,
    pub place: Option<Place>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stack {
    pub pause: u64,
    /// The frame that `eval`, `scopes` and `set` use unless they name one.
    pub selected: u32,
    pub frames: Vec<Frame>,
    pub total: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting: Vec<Awaiting>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub name: String,
    /// Absent before its declaration has run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scope {
    pub scope: u32,
    /// `closure`, `block`, `catch`, `with`, `function-name`, `module`, `script` or `global`.
    pub kind: String,
    /// Of the frame's own function, not of one around it.
    pub local: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub function: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    /// `with` and `global`: the object whose properties are the variables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scopes {
    pub pause: u64,
    pub frame: u32,
    pub this: Value,
    pub scopes: Vec<Scope>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Property {
    pub name: String,
    /// Absent for an accessor and for what the engine computes when script reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub getter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setter: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub symbol: bool,
    /// A slot of the object, such as the target of a Proxy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Properties {
    pub object: String,
    pub properties: Vec<Property>,
    pub total: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prototype: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evaluated {
    pub pause: u64,
    pub frame: u32,
    pub result: Value,
    /// `result` is what the code threw.
    pub threw: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Script {
    pub script: u32,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    pub lines: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub internal: bool,
    /// The source files of the app that a packaged script was made of, if its map was found.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scripts {
    pub scripts: Vec<Script>,
    /// The app's source files that a packaged app's workers were made of, if their maps were found.
    #[serde(default, rename = "workerFiles", skip_serializing_if = "Vec::is_empty")]
    pub worker_files: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    pub script: u32,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// The source file `text` is from, as it was when the app loaded it. Without it, `text` is the
    /// code the app runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unmapped: Option<String>,
    /// The number of the first line of `text`.
    pub line: u32,
    /// How many lines there are.
    pub lines: u32,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stopped {
    /// An evaluation of a paused app ended. One that hangs in a condition or a logpoint ends too, and
    /// this is false.
    pub stopped: bool,
}

/// By `op`: `break` answers with a [`Breakpoint`], or a [`DomBreakpoint`] for an element; `stack`, `scopes`, `properties`, `eval`, `set`,
/// `scripts`, `source` and `stop` with what they name; every other one with the [`State`] after it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Reply {
    Breakpoint(Breakpoint),
    DomBreakpoint(DomBreakpoint),
    Stack(Stack),
    Scopes(Scopes),
    Properties(Properties),
    Evaluated(Evaluated),
    Source(Source),
    Scripts(Scripts),
    Stopped(Stopped),
    State(State),
}

/// The `debug` stream. It starts with a [`Event::State`] for each context that can be debugged, and
/// so does a new subscription after a `resync`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Event {
    State(State),
    Paused {
        context: String,
        #[serde(flatten)]
        paused: Paused,
    },
    Resumed {
        context: String,
        pause: u64,
    },
    /// One that was set, found a place, or whose expression threw.
    Breakpoint {
        #[serde(flatten)]
        breakpoint: Breakpoint,
    },
    Finished {
        context: String,
        #[serde(flatten)]
        finished: Finished,
    },
    /// One began or ended.
    Contexts {
        contexts: Vec<Context>,
    },
}
