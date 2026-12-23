use super::*;
use crate::heap::HeapOp;
use crate::performance::PerfOp;
use crate::recording::RecOp;
use gpui::{MouseUpEvent, PlatformInput};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::mpsc;

pub struct Call {
    pub request: Value,
    pub reply: mpsc::Sender<Result<Value, String>>,
}

pub fn listen(slot: PathBuf) -> io::Result<async_channel::Receiver<Call>> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    let token = format!("{:032x}", u128::from_be_bytes(bytes));
    std::fs::create_dir_all(&slot)?;
    let document = json!({"pid":std::process::id(),"role":"inspector","port":port,"token":token});
    std::fs::write(slot.join("devtools.json"), format!("{document}\n"))?;
    let (tx, rx) = async_channel::bounded(64);
    std::thread::Builder::new()
        .name("sk-inspector-control".into())
        .spawn(move || {
            for socket in listener.incoming().flatten() {
                let tx = tx.clone();
                let token = token.clone();
                std::thread::spawn(move || {
                    let _ = serve(socket, &token, tx);
                });
            }
        })?;
    Ok(rx)
}

fn serve(socket: TcpStream, token: &str, tx: async_channel::Sender<Call>) -> io::Result<()> {
    use std::io::Read;
    let mut io = BufReader::new(socket);
    loop {
        let mut line = String::new();
        if (&mut io).take(1 << 20).read_line(&mut line)? == 0 || !line.ends_with('\n') {
            return Ok(());
        }
        let request: Value = serde_json::from_str(&line)?;
        let id = request.get("id").cloned();
        if request["token"] != token {
            let mut error = json!({"ok":false,"error":"Bad or missing token"});
            if let Some(id) = id {
                error["id"] = id;
            }
            writeln!(io.get_mut(), "{error}")?;
            return Ok(());
        }
        let (reply, rx) = mpsc::channel();
        if tx.send_blocking(Call { request, reply }).is_err() {
            return Ok(());
        }
        let mut result = match rx.recv() {
            Ok(Ok(data)) => json!({"ok":true,"data":data}),
            Ok(Err(error)) => json!({"ok":false,"error":error}),
            Err(_) => return Ok(()),
        };
        if let Some(id) = id {
            result["id"] = id
        }
        writeln!(io.get_mut(), "{result}")?;
    }
}

impl Inspector {
    pub fn control(
        &mut self,
        req: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let pid = std::process::id();
        let timing = (self.hooks.timing)();
        let cmd = req["cmd"].as_str().unwrap_or_default();
        match cmd {
            "ping" => Ok(json!({"root":1,"pid":pid,"entryError":null})),
            "perf" => Ok(json!({"inspectorMs":timing})),
            "windows" => {
                let bounds = w.bounds();
                let viewport = w.viewport_size();
                Ok(json!({"pid":pid,"inspectors":[],"windows":[{
                    "id":w.window_handle().window_id().as_u64(),"kind":"main","title":TITLE,"root":1,
                    "focused":w.is_window_active(),"hovered":w.is_window_hovered(),"scale":w.scale_factor(),
                    "viewport":{"w":f32::from(viewport.width),"h":f32::from(viewport.height)},
                    "screen":{"x":f32::from(bounds.origin.x),"y":f32::from(bounds.origin.y),"w":f32::from(bounds.size.width),"h":f32::from(bounds.size.height)}
                }]}))
            }
            "screenshot" => {
                let path = req["path"].as_str().map(PathBuf::from).unwrap_or_else(|| {
                    self.slot
                        .join("screenshots")
                        .join(format!("{}.png", self.frames))
                });
                if path.extension().is_none_or(|s| s != "png") {
                    return Err("Use a .png screenshot path".into());
                }
                let image = w.render_to_image().map_err(|e| e.to_string())?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?
                }
                image.save(&path).map_err(|e| e.to_string())?;
                Ok(
                    json!({"path":path,"width":image.width(),"height":image.height(),"backend":"render_to_image","hwnd":"","clientX":0,"clientY":0,"scale":w.scale_factor()}),
                )
            }
            "raise" | "select-window" => {
                if self.offline.is_some() {
                    self.client.reconnect()
                }
                if let Some(id) = req["window"].as_u64() {
                    self.switch(id)
                }
                let raise =
                    cmd == "raise" && !std::env::var("SK_WINDOW_FOCUS").is_ok_and(|v| v == "never");
                if raise {
                    #[cfg(target_os = "linux")]
                    if let Some(token) = req["activationToken"].as_str() {
                        w.activate_window_with_token(token)
                    } else {
                        w.activate_window()
                    }
                    #[cfg(not(target_os = "linux"))]
                    w.activate_window();
                }
                cx.notify();
                Ok(json!({"raised":raise,"window":self.window}))
            }
            "ui-state" => Ok(self.state(w, cx)),
            "ui-action" => {
                let action = req["action"].as_str().unwrap_or_default();
                let coord = |name: &str| {
                    req[name]
                        .as_f64()
                        .map(|n| px(n as f32))
                        .ok_or_else(|| format!("Pass {name}"))
                };
                match action {
                    "locate" => {
                        let text = req["text"].as_str().ok_or("Pass text")?;
                        let b = self
                            .texts
                            .borrow()
                            .bounds_of(text)
                            .ok_or_else(|| format!("No text {text} on screen"))?;
                        return Ok(json!({
                            "x":f32::from(b.origin.x),"y":f32::from(b.origin.y),
                            "w":f32::from(b.size.width),"h":f32::from(b.size.height),
                        }));
                    }
                    "mouse" => {
                        let position = point(coord("x")?, coord("y")?);
                        let button = if req["button"] == "right" {
                            MouseButton::Right
                        } else {
                            MouseButton::Left
                        };
                        let click_count = req["clicks"].as_u64().unwrap_or(1) as usize;
                        let event = match req["op"].as_str().unwrap_or_default() {
                            "down" => PlatformInput::MouseDown(MouseDownEvent {
                                button,
                                position,
                                click_count,
                                ..Default::default()
                            }),
                            "up" => PlatformInput::MouseUp(MouseUpEvent {
                                button,
                                position,
                                click_count,
                                ..Default::default()
                            }),
                            "move" => PlatformInput::MouseMove(MouseMoveEvent {
                                position,
                                pressed_button: (req["pressed"] == true).then_some(button),
                                ..Default::default()
                            }),
                            op => return Err(format!("Unknown mouse op {op}")),
                        };
                        w.defer(cx, move |w, cx| {
                            w.dispatch_event(event, cx);
                        });
                    }
                    "scroll" => {
                        let area = req["area"].as_str().ok_or("Pass an area")?;
                        let handle = self
                            .scrolls
                            .find(area)
                            .ok_or_else(|| format!("No scroll area {area}"))?;
                        handle.set_offset(point(px(0.), -coord("y")?));
                    }
                    "hit-test" => {
                        let area = w.window_control_area_at(point(coord("x")?, coord("y")?));
                        return Ok(json!({"area": area.map(|a| format!("{a:?}"))}));
                    }
                    "perf" => self.act(
                        Action::Perf(match req["op"].as_str().unwrap_or_default() {
                            "monitor" => PerfOp::Live(true),
                            "timeline" => PerfOp::Live(false),
                            "zoom-in" => PerfOp::ZoomIn,
                            "zoom-out" => PerfOp::ZoomOut,
                            "fit" => PerfOp::Fit,
                            "tab" => PerfOp::Tab(index(
                                &["Summary", "Bottom-up", "Call tree"],
                                &req["tab"],
                            )?),
                            op => return Err(format!("Unknown perf op {op}")),
                        }),
                        w,
                        cx,
                    ),
                    "recording" => {
                        let path = || req["path"].as_str().map(PathBuf::from).ok_or("Pass a path");
                        self.act(
                            Action::Rec(match req["op"].as_str().unwrap_or_default() {
                                "save" => RecOp::SaveTo(path()?),
                                "open" => RecOp::Load(path()?),
                                "close" => RecOp::Close,
                                op => return Err(format!("Unknown recording op {op}")),
                            }),
                            w,
                            cx,
                        )
                    }
                    "heap" => {
                        let at = |name: &str| req[name].as_u64().map(|n| n as usize);
                        let named = || req["name"].as_str().map(str::to_owned).ok_or("Pass a name");
                        self.act(
                            Action::Heap(match req["op"].as_str().unwrap_or_default() {
                                "open" => HeapOp::Show(true),
                                "overview" => HeapOp::Show(false),
                                "source" => HeapOp::Source(named()?),
                                "take" => HeapOp::Take,
                                "select" => {
                                    HeapOp::Current(at("snapshot").ok_or("Pass a snapshot")?)
                                }
                                "base" => HeapOp::Base(at("snapshot")),
                                "detached" => HeapOp::Detached(req["on"] != false),
                                "engine" => HeapOp::Engine,
                                "sort" => HeapOp::Sort(at("column").ok_or("Pass a column")?),
                                "expand" => HeapOp::Expand(named()?),
                                "object" => HeapOp::Object(at("node").ok_or("Pass a node")? as u32),
                                "delete" => HeapOp::Delete,
                                op => return Err(format!("Unknown heap op {op}")),
                            }),
                            w,
                            cx,
                        )
                    }
                    "section" => {
                        self.act(Action::Section(index(SECTIONS, &req["section"])?), w, cx)
                    }
                    "source" => self.act(
                        Action::Source(req["source"].as_str().ok_or("Pass a source")?.into()),
                        w,
                        cx,
                    ),
                    "sort" => self.act(Action::Sort(index(COLUMNS, &req["column"])?), w, cx),
                    "filter" => self.act(Action::Filter(text(&req["filter"])), w, cx),
                    "network-tab" => self.act(Action::NetTab(index(NET_TABS, &req["tab"])?), w, cx),
                    "log" => {
                        let seq = req["seq"].as_u64().ok_or("Pass a line's seq")?;
                        let op = match req["op"].as_str().unwrap_or_default() {
                            "group" => LogOp::Group(seq),
                            "stack" => LogOp::Stack(seq),
                            "rows" => LogOp::Rows(seq),
                            "show" => {
                                let i = req["frame"].as_u64().unwrap_or_default() as usize;
                                LogOp::Show(self.frame_place(seq, i).ok_or("No such frame")?)
                            }
                            "sort" => LogOp::Sort(
                                seq,
                                req["column"].as_u64().ok_or("Pass a column")? as usize,
                            ),
                            op => return Err(format!("Unknown log op {op}")),
                        };
                        self.act(Action::Log(op), w, cx)
                    }
                    "har" => {
                        let path = || {
                            let path = req["path"].as_str().ok_or("Pass a path")?;
                            Ok::<_, String>(PathBuf::from(path))
                        };
                        let op = match req["op"].as_str().unwrap_or_default() {
                            "export" => NetOp::Save {
                                path: path()?,
                                sensitive: req["sensitive"] == true,
                            },
                            "import" => NetOp::Load(path()?),
                            "close" => NetOp::Live,
                            op => return Err(format!("Unknown har op {op}")),
                        };
                        self.act(Action::Net(op), w, cx)
                    }
                    "block" => self.act(
                        Action::Net(if req["on"] == false {
                            NetOp::Unblock(text(&req["pattern"]))
                        } else {
                            NetOp::Block(text(&req["pattern"]))
                        }),
                        w,
                        cx,
                    ),
                    "message" => self.act(
                        Action::Net(NetOp::Frame(req["n"].as_u64().ok_or("Pass a number")?)),
                        w,
                        cx,
                    ),
                    "object" => self.act(Action::Object(text(&req["path"])), w, cx),
                    "tool" => {
                        let command = &req["request"];
                        if tools::owner(command).is_none() {
                            return Err("Use a panel command".into());
                        }
                        self.act(Action::Send(command.clone()), w, cx)
                    }
                    "clear-choice" => {
                        let key = SITE_DATA
                            .iter()
                            .map(|(key, ..)| *key)
                            .find(|key| req["choice"] == *key)
                            .ok_or("Pass a choice")?;
                        self.act(Action::ClearChoice(key), w, cx)
                    }
                    "accept" => self.act(Action::Accept, w, cx),
                    "panel" => self.act(Action::Panel(index(PANELS, &req["panel"])?), w, cx),
                    "settings-end" => {
                        self.scrolls.get("settings").scroll_to_bottom();
                        cx.notify();
                    }
                    "select-node" => self.act(
                        Action::Select(
                            req["node"]
                                .as_u64()
                                .and_then(|n| n.try_into().ok())
                                .ok_or("Pass a node id")?,
                        ),
                        w,
                        cx,
                    ),
                    "side" => self.act(Action::Side(index(SIDES, &req["side"])?), w, cx),
                    "style-toggle" => {
                        let rule = req["rule"]
                            .as_u64()
                            .and_then(|n| n.try_into().ok())
                            .ok_or("Pass rule order")?;
                        let index = req["index"]
                            .as_u64()
                            .and_then(|n| n.try_into().ok())
                            .ok_or("Pass declaration index")?;
                        self.act(Action::Toggle(rule, index), w, cx)
                    }
                    "type" => self.type_text(req["text"].as_str().ok_or("Pass text")?, w, cx)?,
                    "key" | "keystroke" => {
                        let key = req["key"]
                            .as_str()
                            .ok_or("Pass a key")?
                            .to_lowercase()
                            .replace("cmd+", "ctrl+");
                        if action == "keystroke" || !self.key(&key, w, cx) {
                            let key = gpui::Keystroke::parse_with_os(
                                &key.replace("ctrl+", "secondary+").replace('+', "-"),
                                cx.platform_info().os,
                            )
                            .map_err(|_| format!("Invalid key {key}"))?;
                            w.defer(cx, move |w, cx| {
                                w.dispatch_keystroke(key, cx);
                            });
                        }
                    }
                    "component" => self.act(
                        Action::Comp(crate::components::CompOp::Select(
                            req["id"].as_u64().ok_or("Pass a component id")?,
                        )),
                        w,
                        cx,
                    ),
                    "component-view" => match req["store"].as_str() {
                        Some(store) => self.act(
                            Action::Comp(crate::components::CompOp::Store(store.into())),
                            w,
                            cx,
                        ),
                        None => self.act(
                            Action::Comp(crate::components::CompOp::View(req["pinia"] == true)),
                            w,
                            cx,
                        ),
                    },
                    "component-edit" => self.act(
                        Action::Comp(crate::components::CompOp::Edit {
                            section: text(&req["section"]),
                            path: serde_json::from_value(req["path"].clone())
                                .map_err(|_| "Pass the path as a list of keys")?,
                            value: req["value"]
                                .as_str()
                                .ok_or("Pass the value as a JSON literal")?
                                .into(),
                        }),
                        w,
                        cx,
                    ),
                    "value-open" => self.act(
                        Action::Comp(crate::components::CompOp::Open(text(&req["path"]))),
                        w,
                        cx,
                    ),
                    "force" => {
                        let state = crate::editing::FORCEABLE
                            .into_iter()
                            .find(|s| req["state"] == *s)
                            .ok_or("Pass a state to force")?;
                        self.act(Action::Editing(crate::editing::EditOp::Force(state)), w, cx)
                    }
                    "bar" => self.act(
                        Action::Editing(crate::editing::EditOp::Bar(req["cls"] == true)),
                        w,
                        cx,
                    ),
                    "class" => self.act(
                        Action::Editing(crate::editing::EditOp::Class(text(&req["class"]))),
                        w,
                        cx,
                    ),
                    "context" => {
                        let label = req["item"].as_str().ok_or("Pass a context menu item")?;
                        let i = self
                            .context_items()
                            .iter()
                            .position(|item| item.label == label)
                            .ok_or_else(|| format!("No context menu item {label}"))?;
                        self.act(Action::Menu(Menu::Context), w, cx);
                        self.act(Action::Choose(i), w, cx)
                    }
                    "sources" => {
                        let op = self.source_action(&req)?;
                        self.act(Action::Debug(op), w, cx)
                    }
                    "issues-group" => self.act(
                        Action::Issue(crate::issues::IssueOp::Group(req["byFile"] == true)),
                        w,
                        cx,
                    ),
                    "issue" => self.act(
                        Action::Issue(crate::issues::IssueOp::Open(text(&req["id"]))),
                        w,
                        cx,
                    ),
                    "issue-reveal" => self.act(
                        Action::Issue(crate::issues::IssueOp::Reveal(
                            req["node"]
                                .as_u64()
                                .and_then(|n| n.try_into().ok())
                                .ok_or("Pass a node id")?,
                            req["property"].as_str().map(str::to_owned),
                        )),
                        w,
                        cx,
                    ),
                    "palette" => self.act(
                        command(req["name"].as_str().unwrap_or_default())
                            .ok_or("Unknown palette action")?,
                        w,
                        cx,
                    ),
                    _ => return Err(format!("Unknown UI action {action}")),
                }
                cx.notify();
                Ok(self.state(w, cx))
            }
            _ => Err(format!("Unknown inspector command {cmd}")),
        }
    }
}

fn index(list: &[&str], value: &Value) -> Result<usize, String> {
    list.iter()
        .position(|name| value.as_str().is_some_and(|s| name.eq_ignore_ascii_case(s)))
        .ok_or_else(|| format!("Unknown choice {value}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn control_checks_token_and_echoes_each_id() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, rx) = async_channel::bounded(2);
        let worker = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            serve(socket, "secret", tx).unwrap();
        });
        let mut io = BufReader::new(TcpStream::connect(address).unwrap());
        io.get_ref()
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        for (id, token) in [(42, "secret"), (52, "secret"), (63, "wrong")] {
            writeln!(
                io.get_mut(),
                "{}",
                json!({"id":id,"cmd":"ping","token":token})
            )
            .unwrap();
            if token == "secret" {
                let call = rx.recv_blocking().unwrap();
                assert_eq!(call.request["id"], id);
                call.reply.send(Ok(json!({"root":1}))).unwrap();
            }
            let mut line = String::new();
            io.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(reply["id"], id);
            assert_eq!(reply["ok"], token == "secret");
        }
        worker.join().unwrap();
        assert!(rx.is_empty());
    }
}
