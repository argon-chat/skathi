//! Watches: expressions whose values are asked for at every stop, in the selected call. A running app is
//! never asked, since an expression can call anything.

use super::*;

/// A watch that takes longer would leave the paused app without an answer to anything else.
const LONGEST: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub struct Watch {
    pub id: u64,
    pub text: String,
    /// In the pause on screen: what it came to, or why there is no value.
    pub value: Option<Result<proto::Value, String>>,
}

/// What a context has not answered: the watches with the calls they are for.
#[derive(Default)]
pub struct Asked {
    round: u64,
    left: HashSet<(u64, u64)>,
}

#[derive(Default)]
pub struct Watches {
    pub list: Vec<Watch>,
    last_id: u64,
    /// The field is open: for a watch, or with `Some(None)` for a new one.
    pub editing: Option<Option<u64>>,
    /// By context: one that is no longer on screen may still be busy.
    pub asked: HashMap<String, Asked>,
}
impl Watches {
    pub fn load(&mut self, saved: &Value) {
        *self = Self::default();
        for text in array(saved).iter().filter_map(Value::as_str) {
            self.add(text.into());
        }
    }
    pub fn saved(&self) -> Value {
        self.list.iter().map(|w| &*w.text).collect()
    }
    fn add(&mut self, text: String) -> u64 {
        let watch = self.new(text);
        let id = watch.id;
        self.list.push(watch);
        id
    }
    fn new(&mut self, text: String) -> Watch {
        self.last_id += 1;
        Watch {
            id: self.last_id,
            text,
            value: None,
        }
    }
    /// The values belong to a pause.
    pub fn pause_over(&mut self) {
        for watch in &mut self.list {
            watch.value = None
        }
    }
}

impl Inspector {
    /// Opens the field, after it kept what was typed for another watch.
    pub fn edit_watch(&mut self, id: Option<u64>, w: &mut Window, cx: &mut Context<Self>) {
        self.save_watch(cx);
        let watches = &mut self.sources.watches;
        let text = watches.list.iter().find(|w| Some(w.id) == id);
        let text = text.map(|w| w.text.clone()).unwrap_or_default();
        watches.editing = Some(id);
        self.sources.folded.remove("watches");
        self.write_watch(&text, w, cx);
        self.watch_field.update(cx, |f, cx| f.select_all_text(cx))
    }
    pub fn write_watch(&mut self, text: &str, w: &mut Window, cx: &mut Context<Self>) {
        self.writes += 1;
        let writes = self.writes;
        self.watch_field.update(cx, |f, cx| {
            f.sync_value(text, writes, cx);
            f.focus(w, cx)
        });
    }
    /// An empty text removes the watch, or adds none.
    pub fn save_watch(&mut self, cx: &mut Context<Self>) {
        let watches = &mut self.sources.watches;
        let Some(id) = watches.editing.take() else {
            return;
        };
        let text = self.watch_field.read(cx).text().trim().to_owned();
        let at = watches.list.iter().position(|w| Some(w.id) == id);
        let new = match at {
            None if text.is_empty() => return,
            None => watches.add(text),
            Some(i) if text.is_empty() => {
                watches.list.remove(i);
                return self.save_app();
            }
            Some(i) if watches.list[i].text == text => return,
            Some(i) => {
                watches.list[i] = watches.new(text);
                watches.list[i].id
            }
        };
        self.save_app();
        self.ask_watches(Some(new), cx)
    }
    /// Asks for the values in the selected call, of one watch or of all.
    pub fn ask_watches(&mut self, only: Option<u64>, cx: &mut Context<Self>) {
        let Some(frame) = self.selected_frame().map(|f| f.frame) else {
            return;
        };
        let watches = &mut self.sources.watches;
        let which = |w: &&Watch| only.is_none_or(|id| id == w.id);
        let asked: Vec<_> = watches.list.iter().filter(which).collect();
        let asked: Vec<_> = asked.iter().map(|w| (w.id, w.text.clone())).collect();
        if asked.is_empty() {
            return;
        }
        let context = self.sources.context.clone();
        let waits = watches.asked.entry(context.clone()).or_default();
        let ids = asked.iter().map(|(id, _)| (*id, u64::from(frame)));
        waits.left.extend(ids);
        waits.round += 1;
        let round = waits.round;
        for (id, text) in asked {
            self.debug_pause(
                "eval",
                json!({"expression": text, "frame": frame, "watch": id}),
            )
        }
        cx.spawn(async move |v, cx| loop {
            cx.background_executor().timer(LONGEST).await;
            let more = v.update(cx, |v, _| {
                let asked = v.sources.watches.asked.get(&context);
                asked.is_some_and(|asked| asked.round == round) && v.stop_watches(&context)
            });
            if !matches!(more, Ok(true)) {
                break;
            }
        })
        .detach();
    }
    /// Ends the watch a context is still busy with. Whether there was one.
    pub fn stop_watches(&self, context: &str) -> bool {
        let asked = self.sources.watches.asked.get(context);
        let busy = asked.is_some_and(|asked| !asked.left.is_empty());
        if busy {
            self.debug("stop", json!({"context": context}))
        }
        busy
    }
    pub fn watch_reply(&mut self, req: &Value, result: Result<Value, Failure>) {
        let context = req["context"].as_str().unwrap_or(MAIN);
        let here = context == self.sources.context
            && req["pause"].as_u64() == self.paused().map(|p| p.pause)
            && req["frame"].as_u64() == self.selected_frame().map(|f| f.frame.into());
        let id = req["watch"].as_u64().unwrap_or_default();
        let watches = &mut self.sources.watches;
        if let Some(asked) = watches.asked.get_mut(context) {
            asked
                .left
                .remove(&(id, req["frame"].as_u64().unwrap_or_default()));
        }
        if !here {
            return;
        }
        let Some(watch) = watches.list.iter_mut().find(|w| w.id == id) else {
            return;
        };
        let read = result.map(serde_json::from_value::<proto::Evaluated>);
        watch.value = Some(match read {
            Ok(Ok(found)) if found.threw && !found.result.text.is_empty() => Err(found.result.text),
            Ok(Ok(found)) if found.threw => Err("It threw a value".into()),
            Ok(Ok(found)) => Ok(found.result),
            Ok(Err(e)) => Err(e.to_string()),
            Err(e) => Err(sentence(&e.message)),
        });
        self.load_values()
    }
}
