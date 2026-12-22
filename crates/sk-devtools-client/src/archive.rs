use crate::recording::{unpack, ReadError};
use sk_devtools_proto::har::{self, Archive};
use std::{fs::File, path::Path};

/// Bytes of JSON.
const MAX_BYTES: u64 = 64 << 20;

/// Opens an HTTP Archive, plain or gzip.
pub fn read_archive(path: &Path) -> Result<Archive, String> {
    let too_large = || {
        let most = MAX_BYTES >> 20;
        format!("it is larger than {most} MB, the most the inspector opens")
    };
    let file = File::open(path).map_err(|e| e.to_string())?;
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
        return Err(too_large());
    }
    let bytes = unpack(file, MAX_BYTES).map_err(|e| match e {
        ReadError::TooLarge => too_large(),
        ReadError::Io(e) => e.to_string(),
        ReadError::Damaged(why) => why,
        e => e.to_string(),
    })?;
    let json = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let har = serde_json::from_slice(json).map_err(|e| format!("it is not JSON: {e}"))?;
    har::import(&har)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn an_archive_is_read_up_to_a_size() {
        let path = std::env::temp_dir().join(format!("sk-archive-{}.har", std::process::id()));
        let har = br#"{"log":{"entries":[{"request":{"url":"https://a.test/"}}]}}"#;
        std::fs::write(&path, [&b"\xef\xbb\xbf"[..], har].concat()).unwrap();
        assert_eq!(read_archive(&path).unwrap().rows.len(), 1);

        let pack = |blocks: &[&[u8]]| {
            let file = File::create(&path).unwrap();
            let mut gzip = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            blocks.iter().for_each(|b| gzip.write_all(b).unwrap());
            gzip.finish().unwrap();
        };
        pack(&[har]);
        assert_eq!(read_archive(&path).unwrap().rows.len(), 1);
        let block = vec![b' '; 1 << 20];
        pack(&vec![&block[..]; 65]);
        assert!(std::fs::metadata(&path).unwrap().len() < 1 << 20);
        assert!(read_archive(&path).is_err());

        File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
        let started = std::time::Instant::now();
        assert!(read_archive(&path).is_err());
        assert!(started.elapsed().as_millis() < 100);
        std::fs::remove_file(&path).unwrap();
    }
}
