//! A Performance recording as a file: one JSON document, optionally gzipped.

use crate::trace::{RecordedFrame, Span, Status};
use serde::{de, Deserialize, Deserializer, Serialize};
use std::marker::PhantomData;

pub const FORMAT: &str = "skathi-recording";
/// Raised only when an older reader would misread the file; added fields keep it.
pub const VERSION: u32 = 1;

pub const MAX_FRAMES: usize = 20_000;
pub const MAX_SPANS: usize = 500_000;
pub const MAX_SAMPLES: usize = 100_000;

/// The fields every version keeps, to be read before the rest.
#[derive(Debug, Deserialize)]
pub struct Header {
    pub format: String,
    pub version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recording {
    pub format: String,
    pub version: u32,
    /// The title of the recorded app's window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    pub status: Status,
    #[serde(deserialize_with = "bounded::<_, _, MAX_FRAMES>")]
    pub frames: Vec<RecordedFrame>,
    #[serde(deserialize_with = "bounded::<_, _, MAX_SPANS>")]
    pub spans: Vec<Span>,
    #[serde(default, deserialize_with = "bounded::<_, _, MAX_SAMPLES>")]
    pub samples: Vec<Sample>,
}

/// One reading of the Performance monitor; the names are those of the `perf` stream.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sample {
    /// Since the recording started.
    pub at_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avg_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_p50_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub js_heap_bytes: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resident_bytes: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_bytes: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_ms: Option<f64>,
}

impl Sample {
    pub fn get(&self, key: &str) -> Option<f64> {
        match key {
            "avgMs" => self.avg_ms,
            "fps" => self.fps,
            "workP50Ms" => self.work_p50_ms,
            "jsHeapBytes" => self.js_heap_bytes,
            "residentBytes" => self.resident_bytes,
            "gpuBytes" => self.gpu_bytes,
            "budgetMs" => self.budget_ms,
            _ => None,
        }
    }
}

fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    struct List<T, const N: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const N: usize> de::Visitor<'de> for List<T, N> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            write!(f, "a list of at most {N} items")
        }
        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(item) = seq.next_element()? {
                if out.len() == N {
                    return Err(de::Error::invalid_length(N + 1, &self));
                }
                out.push(item);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(List::<T, N>(PhantomData))
}
