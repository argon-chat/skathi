//! Reads and writes recording files. A file may come from anyone, so every size, time and link in
//! it is checked before a view uses it.

use sk_devtools_proto::recording::{Header, Recording, FORMAT, VERSION};
use std::{
    collections::HashMap,
    fmt,
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

/// Bytes of JSON; an app keeps 32 MB of spans at most.
const MAX_BYTES: u64 = 128 << 20;
const MAX_TEXT: usize = 1024;
const MAX_LIST: usize = 256;
/// About 115 days: past it, adding a ruler step to an `f64` time could stop making progress.
const MAX_MS: f64 = 1e10;
const MAX_VALUE: f64 = 1e15;
/// The recorder opens at most 128 spans in each other and may measure one more inside.
const MAX_DEPTH: f64 = 128.;

#[derive(Debug)]
pub enum ReadError {
    Io(io::Error),
    TooLarge,
    Foreign,
    Newer(u32),
    Damaged(String),
}
impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "The file cannot be read: {e}."),
            Self::TooLarge => write!(
                f,
                "The file is too large for a recording: it holds more than {} MB.",
                MAX_BYTES >> 20
            ),
            Self::Foreign => f.write_str("The file is not a Skathi performance recording."),
            Self::Newer(version) => write!(
                f,
                "A newer Skathi saved this recording (file format {version}, this inspector reads up to {VERSION}). \
                 Open it in the inspector of that version or a later one."
            ),
            Self::Damaged(why) => write!(f, "The recording is damaged: {why}."),
        }
    }
}
impl std::error::Error for ReadError {}

pub fn write(path: &Path, recording: &Recording) -> io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = Path::new(&part);
    let result = (|| {
        let file = File::create(part)?;
        let mut gzip = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        {
            let mut out = io::BufWriter::new(&mut gzip);
            serde_json::to_writer(&mut out, recording)?;
            out.flush()?;
        }
        gzip.finish()?.sync_all()?;
        std::fs::rename(part, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}

pub fn read(path: &Path) -> Result<Recording, ReadError> {
    parse(File::open(path).map_err(ReadError::Io)?)
}

/// The bytes of a file, unpacked when it is gzip, or an error once they are more than `most`.
pub(crate) fn unpack(mut source: impl Read, most: u64) -> Result<Vec<u8>, ReadError> {
    let mut magic = Vec::new();
    source
        .by_ref()
        .take(2)
        .read_to_end(&mut magic)
        .map_err(ReadError::Io)?;
    let gzip = magic == [0x1f, 0x8b];
    let source = io::Cursor::new(magic).chain(source);
    let mut out = Vec::new();
    if gzip {
        flate2::read::GzDecoder::new(source)
            .take(most + 1)
            .read_to_end(&mut out)
            .map_err(|e| ReadError::Damaged(format!("the compressed data is broken ({e})")))?;
    } else {
        source
            .take(most + 1)
            .read_to_end(&mut out)
            .map_err(ReadError::Io)?;
    }
    if out.len() as u64 > most {
        return Err(ReadError::TooLarge);
    }
    Ok(out)
}

pub fn parse(source: impl Read) -> Result<Recording, ReadError> {
    let json = unpack(source, MAX_BYTES)?;
    let broken = |e: serde_json::Error| ReadError::Damaged(e.to_string());
    let header: Header = serde_json::from_slice(&json).map_err(|e| match e.classify() {
        // A cut-off recording still names its format at the start.
        serde_json::error::Category::Eof
            if json
                .windows(FORMAT.len())
                .take(256)
                .any(|w| w == FORMAT.as_bytes()) =>
        {
            ReadError::Damaged("the end of the file is missing".into())
        }
        _ => ReadError::Foreign,
    })?;
    if header.format != FORMAT {
        return Err(ReadError::Foreign);
    }
    if header.version > VERSION {
        return Err(ReadError::Newer(header.version));
    }
    let mut recording: Recording = serde_json::from_slice(&json).map_err(broken)?;
    check(&mut recording).map_err(ReadError::Damaged)?;
    Ok(recording)
}

fn clip(text: &mut String) {
    if let Some((at, _)) = text.char_indices().nth(MAX_TEXT) {
        text.truncate(at)
    }
}

fn check(r: &mut Recording) -> Result<(), String> {
    let time = |v: f64| (0. ..=MAX_MS).contains(&v);
    let id = |v: f64| (0. ..=9_007_199_254_740_991.).contains(&v) && v.fract() == 0.;
    if r.frames.is_empty() {
        return Err("it has no frames".into());
    }
    if let Some(app) = &mut r.app {
        clip(app)
    }
    let mut last = (-1., 0.);
    for f in &mut r.frames {
        if !id(f.id) || f.id <= last.0 || f.start_ms < last.1 {
            return Err("its frames are out of order".into());
        }
        if ![f.start_ms, f.duration_ms, f.cpu_ms]
            .into_iter()
            .chain(f.categories.iter().flat_map(|c| [c.self_ms, c.total_ms]))
            .all(time)
        {
            return Err(format!("frame {} has an impossible time", f.id));
        }
        last = (f.id, f.start_ms);
        f.marks.truncate(MAX_LIST);
        f.marks.iter_mut().for_each(clip);
        f.categories.truncate(MAX_LIST);
        f.categories.iter_mut().for_each(|c| clip(&mut c.category));
    }
    let mut depths = HashMap::with_capacity(r.spans.len());
    for s in &mut r.spans {
        if !id(s.id) || !id(s.depth) || s.depth > MAX_DEPTH {
            return Err("a span has an impossible id or depth".into());
        }
        if ![s.start_ms, s.duration_ms, s.self_ms].into_iter().all(time) {
            return Err(format!("span {} has an impossible time", s.id));
        }
        clip(&mut s.name);
        clip(&mut s.category);
        if let Some(site) = &mut s.callsite {
            clip(&mut site.url)
        }
        depths.insert(s.id as u64, s.depth);
    }
    // Views walk from a span to its ancestors, which must end.
    for s in &r.spans {
        if let Some(parent) = s.parent_id
            && (!id(parent) || depths.get(&(parent as u64)).is_some_and(|d| *d >= s.depth))
        {
            return Err(format!("span {} is nested in itself", s.id));
        }
    }
    for s in &r.samples {
        if !time(s.at_ms)
            || [
                s.avg_ms,
                s.fps,
                s.work_p50_ms,
                s.js_heap_bytes,
                s.resident_bytes,
                s.gpu_bytes,
                s.budget_ms,
            ]
            .into_iter()
            .flatten()
            .any(|v| !(0. ..=MAX_VALUE).contains(&v))
        {
            return Err("a monitor sample has an impossible value".into());
        }
    }
    r.samples.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn sample() -> Value {
        let span = |id: u32, parent: Option<u32>, depth: u32| {
            json!({"frameId":7,"id":id,"parentId":parent,"category":"js","name":"tick","startMs":1.0,
                   "durationMs":2.0,"selfMs":1.0,"depth":depth,"count":1})
        };
        json!({
            "format":FORMAT, "version":VERSION, "app":"Hello",
            "status":{"recording":false,"sessionId":1,"startEpochMs":1.0,"frameCount":1,"droppedFrames":0,
                "droppedSpans":0,"limits":{"frames":1200,"spansPerFrame":2048,"totalSpans":50000},
                "timing":"","coverage":{"javascript":"","microtasks":""}},
            "frames":[{"id":7,"startMs":0.5,"durationMs":16.0,"cpuMs":4.0,"spanCount":2,"droppedSpans":0,
                "marks":["Open"],"categories":[],"hints":[]}],
            "spans":[span(1,None,0), span(2,Some(1),1)],
            "samples":[{"atMs":250.0,"fps":60.0},{"atMs":10.0,"avgMs":5.0}],
            "addedLater":{"kept":true},
        })
    }
    fn load(v: &Value) -> Result<Recording, ReadError> {
        parse(v.to_string().as_bytes())
    }

    #[test]
    fn a_written_file_reads_back_with_every_part() {
        let dir = std::env::temp_dir().join(format!("sk-recording-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("run.json.gz");
        write(&path, &load(&sample()).unwrap()).unwrap();
        let r = read(&path).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(r.app.as_deref(), Some("Hello"));
        assert_eq!(r.frames[0].marks, ["Open"]);
        assert_eq!(r.spans[1].parent_id, Some(1.));
        assert_eq!(r.spans[1].frame_id, Some(7.));
        assert_eq!((r.samples[0].at_ms, r.samples[1].fps), (10., Some(60.)));
    }

    #[test]
    fn foreign_newer_and_cut_files_are_told_apart() {
        assert!(matches!(parse(&b""[..]), Err(ReadError::Foreign)));
        assert!(matches!(parse(&b"\x89PNG"[..]), Err(ReadError::Foreign)));
        assert!(matches!(
            load(&json!({"format":"other","version":1})),
            Err(ReadError::Foreign)
        ));
        // A newer file may have another shape: only its header is read.
        assert!(matches!(
            load(&json!({"format":FORMAT,"version":VERSION + 1,"frames":"moved"})),
            Err(ReadError::Newer(_))
        ));
        let text = sample().to_string();
        assert!(matches!(
            parse(&text.as_bytes()[..text.len() - 40]),
            Err(ReadError::Damaged(_))
        ));
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gzip.write_all(text.as_bytes()).unwrap();
        let bytes = gzip.finish().unwrap();
        assert!(parse(&bytes[..]).is_ok());
        assert!(matches!(
            parse(&bytes[..bytes.len() / 2]),
            Err(ReadError::Damaged(_))
        ));
    }

    #[test]
    fn a_small_file_cannot_unpack_without_limit() {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let block = vec![b' '; 1 << 20];
        for _ in 0..=(MAX_BYTES >> 20) {
            gzip.write_all(&block).unwrap();
        }
        let bytes = gzip.finish().unwrap();
        assert!(bytes.len() < 2 << 20);
        assert!(matches!(parse(&bytes[..]), Err(ReadError::TooLarge)));
    }

    #[test]
    fn hostile_values_are_refused() {
        let edits: [(&str, Value); 10] = [
            ("/frames", json!([])),
            ("/frames/0/startMs", json!(-1)),
            ("/frames/0/durationMs", json!(1e300)),
            ("/frames/0/id", json!(1.5)),
            ("/spans/0/parentId", json!(2)),
            ("/spans/0/parentId", json!(1)),
            ("/spans/1/depth", json!(MAX_DEPTH + 1.)),
            ("/spans/1/depth", json!(0.5)),
            ("/spans/1/startMs", json!(1e11)),
            ("/samples/0/fps", json!(-4)),
        ];
        for (at, value) in edits {
            let mut file = sample();
            *file.pointer_mut(at).unwrap() = value;
            assert!(matches!(load(&file), Err(ReadError::Damaged(_))), "{at}");
        }
        let mut file = sample();
        file["spans"][0]["name"] = "x".repeat(1 << 16).into();
        assert_eq!(load(&file).unwrap().spans[0].name.len(), MAX_TEXT);
    }
}
