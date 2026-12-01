//! A `ClipboardItem`'s representations on the general pasteboard, one pasteboard item holding every
//! type: `text/plain` as `public.utf8-plain-text`, `text/html` as `public.html`, `image/png` as
//! `public.png` with the bytes as given.

use objc2_app_kit::{
    NSPasteboard, NSPasteboardType, NSPasteboardTypeHTML, NSPasteboardTypePNG,
    NSPasteboardTypeString,
};
use objc2_foundation::NSData;

pub(crate) const TYPES: &[&str] = &["text/plain", "text/html", "image/png"];

fn pasteboard_type(mime: &str) -> Option<&'static NSPasteboardType> {
    unsafe {
        match mime {
            "text/plain" => Some(NSPasteboardTypeString),
            "text/html" => Some(NSPasteboardTypeHTML),
            "image/png" => Some(NSPasteboardTypePNG),
            _ => None,
        }
    }
}

pub(crate) fn write(items: &[(String, Vec<u8>)]) -> Result<(), String> {
    write_to(&NSPasteboard::generalPasteboard(), items)
}

pub(crate) fn read() -> Result<Vec<(String, Vec<u8>)>, String> {
    Ok(read_from(&NSPasteboard::generalPasteboard()))
}

fn write_to(pasteboard: &NSPasteboard, items: &[(String, Vec<u8>)]) -> Result<(), String> {
    let mut data = Vec::with_capacity(items.len());
    for (ty, bytes) in items {
        let Some(kind) = pasteboard_type(ty) else {
            return Err(format!("{ty} is not a type this clipboard writes"));
        };
        data.push((kind, NSData::with_bytes(bytes)));
    }
    pasteboard.clearContents();
    for (kind, bytes) in data {
        if !pasteboard.setData_forType(Some(&bytes), kind) {
            return Err(format!("the pasteboard refused {kind}"));
        }
    }
    Ok(())
}

fn read_from(pasteboard: &NSPasteboard) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for mime in ["image/png", "text/html", "text/plain"] {
        let Some(kind) = pasteboard_type(mime) else {
            continue;
        };
        if let Some(bytes) = pasteboard.dataForType(kind).map(|d| d.to_vec()) {
            if !bytes.is_empty() {
                out.push((mime.to_string(), bytes));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a logged-in macOS session; uses only its own unique pasteboard"]
    fn one_write_holds_every_type_and_replaces_the_last() {
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        let png = b"\x89PNG\r\n\x1a\nnot-decoded".to_vec();
        let item = |ty: &str, bytes: &[u8]| (ty.to_string(), bytes.to_vec());
        write_to(
            &pasteboard,
            &[
                item("text/plain", b"frame 12"),
                item("image/png", &png),
                item("text/html", b"<b>frame</b>"),
            ],
        )
        .unwrap();
        assert_eq!(
            read_from(&pasteboard),
            vec![
                item("image/png", &png),
                item("text/html", b"<b>frame</b>"),
                item("text/plain", b"frame 12"),
            ]
        );
        write_to(&pasteboard, &[item("text/plain", b"next")]).unwrap();
        assert_eq!(read_from(&pasteboard), vec![item("text/plain", b"next")]);
        assert!(write_to(&pasteboard, &[item("image/svg+xml", b"<svg/>")]).is_err());
        assert_eq!(read_from(&pasteboard), vec![item("text/plain", b"next")]);
    }
}
