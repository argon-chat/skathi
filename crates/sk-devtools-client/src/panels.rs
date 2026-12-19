use super::*;
use sk_devtools_proto::network::{Entry, Row};

pub fn source(row: &Row) -> &str {
    row.extra
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("main")
}
pub fn name(row: &Row) -> &str {
    row.url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&row.url)
}
pub fn bytes(row: &Row) -> f64 {
    row.received
        .or_else(|| row.extra.get("size").and_then(Value::as_f64))
        .unwrap_or_default()
}
#[derive(Default)]
pub struct Network {
    pub kind: String,
    pub search: String,
    pub sort: Option<usize>,
    pub descending: bool,
}
impl Network {
    pub fn sort(&mut self, i: usize) {
        self.descending = self.sort == Some(i) && !self.descending;
        self.sort = Some(i)
    }
    pub fn rows<'a>(&self, model: &'a Model, target: &str) -> Vec<&'a Row> {
        let mut rows: Vec<_> = model
            .requests
            .iter()
            .filter_map(|e| match e {
                Entry::Row(r)
                    if (target.is_empty() || source(r) == target)
                        && (self.search.is_empty()
                            || r.url.to_lowercase().contains(&self.search))
                        && match self.kind.as_str() {
                            "" | "All" => true,
                            "Errors" => r.error.is_some() || r.status.is_some_and(|s| s >= 400.),
                            "Fetch/XHR" => matches!(r.kind.as_str(), "fetch" | "xhr"),
                            "Images" => {
                                r.kind == "img"
                                    || r.r#type.as_deref().is_some_and(|s| s.starts_with("image/"))
                            }
                            "WS" => r.kind == "ws",
                            k => k == r.kind,
                        } =>
                {
                    Some(r.as_ref())
                }
                _ => None,
            })
            .collect();
        if let Some(i) = self.sort {
            rows.sort_by(|a, b| {
                let order = match i {
                    0 => name(a).cmp(name(b)),
                    1 => a
                        .status
                        .partial_cmp(&b.status)
                        .unwrap_or(std::cmp::Ordering::Equal),
                    2 => a.method.cmp(&b.method),
                    3 => a.kind.cmp(&b.kind),
                    4 => bytes(a).total_cmp(&bytes(b)),
                    5 => a.ms.partial_cmp(&b.ms).unwrap_or(std::cmp::Ordering::Equal),
                    _ => a.at.partial_cmp(&b.at).unwrap_or(std::cmp::Ordering::Equal),
                };
                if self.descending {
                    order.reverse()
                } else {
                    order
                }
            })
        }
        rows
    }
}

pub fn previews(text: &str) -> Vec<(std::ops::Range<usize>, Value)> {
    let mut at = 0;
    let mut out = vec![];
    for _ in 0..64 {
        let Some(i) = text[at..].find(['{', '[']) else {
            break;
        };
        at += i;
        let mut stream = serde_json::Deserializer::from_str(&text[at..]).into_iter::<Value>();
        if let Some(Ok(v)) = stream.next() {
            let end = at + stream.byte_offset();
            out.push((at..end, v));
            at = end
        } else {
            at += 1
        }
    }
    out
}

pub fn series(model: &Model, key: &str) -> Vec<f64> {
    model
        .perf
        .iter()
        .filter_map(|v| v[key].as_f64())
        .map(|n| {
            if key.ends_with("Bytes") {
                n / 1048576.
            } else {
                n
            }
        })
        .collect()
}
#[derive(Debug)]
pub struct Span<'a> {
    pub label: &'a str,
    pub depth: usize,
    pub left: f32,
    pub width: f32,
    pub ms: f64,
}
pub fn flame(detail: &Value) -> Vec<Span<'_>> {
    let start = detail["frame"]["startMs"].as_f64().unwrap_or_default();
    let duration = detail["frame"]["durationMs"]
        .as_f64()
        .unwrap_or_default()
        .max(0.001);
    detail["spans"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let left = ((s["startMs"].as_f64()? - start) / duration).clamp(0., 1.);
            let ms = s["durationMs"].as_f64()?;
            Some(Span {
                label: s["name"].as_str()?,
                depth: s["depth"].as_f64()? as usize,
                left: left as f32,
                width: (ms / duration).clamp(0., 1. - left) as f32,
                ms,
            })
        })
        .collect()
}

pub fn storage(area: &str, key: &str, value: Option<&str>) -> Value {
    json!({"cmd":"storage","area":area,"op":if value.is_some(){"set"}else{"remove"},"key":key,"value":value})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn network_sort_and_filter() {
        let mut m = Model::default();
        m.ingest("net",json!({"entries":[{"seq":1,"kind":"fetch","url":"/b","status":404},{"seq":2,"kind":"xhr","url":"/a","status":200,"source":"worker:1"}]})).unwrap();
        let mut n = Network::default();
        n.sort(1);
        assert_eq!(n.rows(&m, "")[0].url, "/a");
        n.sort(1);
        assert_eq!(n.rows(&m, "")[0].url, "/b");
        n.kind = "Errors".into();
        assert_eq!(n.rows(&m, "").len(), 1);
        assert!(n.rows(&m, "worker:1").is_empty());
    }
    #[test]
    fn nested_previews() {
        let p = previews(r#"[info] ok {"items":[{},3]} then [true]"#);
        assert_eq!(p[0].1["items"][1], 3);
        assert_eq!(p[1].1[0], true);
    }
    #[test]
    fn performance_and_flame() {
        let mut m = Model::default();
        for n in 0..125 {
            m.ingest("perf", json!({"residentBytes":n*1048576}))
                .unwrap();
        }
        assert_eq!(series(&m, "residentBytes")[0], 5.);
        let d = json!({"frame":{"startMs":10,"durationMs":20},"spans":[{"name":"paint","startMs":15,"durationMs":10,"depth":1.0}]});
        let s = &flame(&d)[0];
        assert_eq!((s.left, s.width, s.depth), (0.25, 0.5, 1));
    }
    #[test]
    fn storage_empty_value_is_not_deletion() {
        assert_eq!(storage("local", "key", Some(""))["op"], "set");
        assert_eq!(storage("session", "key", None)["op"], "remove")
    }
    #[test]
    fn source_routing() {
        let mut m = Model::default();
        m.ingest("logs",json!({"entries":[{"seq":0,"kind":"log","at":1,"text":"a"},{"seq":1,"kind":"log","at":2,"text":"b","source":"worker:1"}]})).unwrap();
        assert_eq!(m.logs[0].source, "main");
        assert_eq!(m.logs[1].source, "worker:1")
    }
}
