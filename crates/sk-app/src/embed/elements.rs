//! The elements an embedding program registers ([`super::Builder::element`]).

use sk_tree::element::{self, Detail, ElementContext, NativeElement};

use super::module::{self, Event, Typed};

type Make = Box<dyn Fn(&mut ElementContext) -> Box<dyn NativeElement> + Send + Sync>;

pub(crate) struct Element {
    pub(crate) tag: String,
    make: Option<Make>,
    pub(crate) events: Vec<Event>,
    problem: Option<String>,
}

impl Element {
    pub(crate) fn new(tag: String) -> Self {
        Self {
            problem: element::tag_problem(&tag),
            tag,
            make: None,
            events: Vec::new(),
        }
    }

    pub(crate) fn make<F>(&mut self, make: F)
    where
        F: Fn(&mut ElementContext) -> Box<dyn NativeElement> + Send + Sync + 'static,
    {
        if self.make.replace(Box::new(make)).is_some() {
            self.fail(format!("<{}> is registered twice", self.tag));
        }
    }

    pub(crate) fn event<T: serde::Serialize + Typed + 'static>(&mut self, name: &str) {
        let word = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if !name.starts_with(|c: char| c.is_ascii_lowercase()) || !name.chars().all(word) {
            self.fail(format!(
                "<{}>: {name:?} is not a usable event name: use letters, digits and hyphens, a \
                 small letter first",
                self.tag
            ));
        } else if self.events.iter().any(|e| e.name == name) {
            self.fail(format!("<{}> declares the event {name:?} twice", self.tag));
        } else {
            self.events.push(Event::of::<T>(name));
        }
    }

    fn fail(&mut self, problem: String) {
        self.problem.get_or_insert(problem);
    }

    pub(crate) fn problem(&self) -> Option<String> {
        self.problem.clone().or_else(|| {
            self.make.is_none().then(|| {
                format!(
                    "Builder::event names <{0}>, which is not registered: add .element({0:?}, …)",
                    self.tag
                )
            })
        })
    }
}

fn encode(detail: &dyn erased_serde::Serialize) -> Option<Detail> {
    let data = module::event_data(detail)?;
    Some(Box::new(move |context| data.to_js(context).ok()))
}

pub(super) fn register(elements: Vec<Element>) -> Result<(), String> {
    if elements.is_empty() {
        return Ok(());
    }
    element::set_event_encoder(encode);
    for own in elements {
        let events = own.events.into_iter().map(|e| element::Declared {
            name: e.name,
            detail: e.detail.0,
            detail_name: e.detail.1,
        });
        if let Some(make) = own.make {
            element::register(&own.tag, events.collect(), make)?;
        }
    }
    Ok(())
}

/// Says when the app was built with another list of elements than this program registers.
pub(crate) fn check_list(window_json: Option<&str>) {
    let config = window_json.and_then(crate::json::parse);
    let listed = config.as_ref().and_then(|c| c.get("elements"));
    let tags = listed
        .and_then(crate::json::Json::as_arr)
        .unwrap_or_default();
    let tags: Vec<String> = tags
        .iter()
        .filter_map(|tag| tag.as_str().map(str::to_owned))
        .collect();
    if let Some(stale) = element::stale_list(&tags) {
        eprintln!("[elements] {stale}");
        sk_tree::log::record("dev", format!("[elements] {stale}"));
    }
}
