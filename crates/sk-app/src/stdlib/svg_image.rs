use gpui::Resource;
use sk_runtime::redjs::{context::ContextId, webapi::fsutil::DocumentSource};

pub(super) fn web_key(_: ContextId, source: &DocumentSource, href: &str) -> Option<String> {
    let DocumentSource::Content(document) = source else {
        return None;
    };
    let document = sk_payload::content_key(document)?;
    project_key(&document, href)
}

pub(crate) fn key(source: Option<&Resource>, href: &str) -> Option<String> {
    let Some(Resource::Embedded(document)) = source else {
        return None;
    };
    project_key(document, href)
}

fn project_key(document: &str, href: &str) -> Option<String> {
    // An empty document key is the inline template's page base.
    if !document.is_empty()
        && crate::payload::get().is_none()
        && sk_tree::dev_asset_by_key(document).is_none()
    {
        return None;
    }
    sk_payload::svg_asset_key(document, href)
}

pub(crate) fn read(key: &str) -> Result<Vec<u8>, String> {
    const LIMIT: usize = 2 * 1024 * 1024;
    if crate::payload::get().is_some() {
        return crate::payload::lookup(key)
            .filter(|bytes| bytes.len() <= LIMIT)
            .map(<[u8]>::to_vec)
            .ok_or_else(String::new);
    }
    let file = sk_tree::dev_asset_by_key(key).ok_or_else(String::new)?;
    gpui::read_local_image(&file, LIMIT as u64).map_err(|_| String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dev_document_outside_the_asset_manifest_stays_closed() {
        let document = DocumentSource::Content("/outside-manifest/icon.svg".into());
        assert_eq!(web_key(ContextId(0), &document, "photo.png"), None);
        let resource = Resource::Embedded("outside-manifest/icon.svg".into());
        assert_eq!(key(Some(&resource), "photo.png"), None);
    }

    #[test]
    fn only_project_documents_resolve_project_keys() {
        let project = Resource::Embedded("".into());
        let disk = Resource::Path(std::path::Path::new("icon.svg").into());
        let remote = Resource::Uri("https://example.org/icon.svg".into());
        for source in [None, Some(&disk), Some(&remote)] {
            for href in [
                "photo.png",
                "../photo.png",
                "/photo.png",
                "file:///photo.png",
                r"C:\photo.png",
            ] {
                assert!(key(source, href).is_none());
            }
        }
        for source in [Some(&disk), Some(&project)] {
            for href in [
                r"/\server\share\x.png",
                "\\\t\\server\\share\\x.png",
                "file://server/share/x.png",
                "//server/x",
                "%2f%2fserver/share",
                "/%5cserver/share",
                "%09server/share",
                "../../../x",
            ] {
                assert!(key(source, href).is_none());
            }
        }
        assert_eq!(
            key(Some(&project), "icons/photo%20one.png").as_deref(),
            Some("icons/photo one.png")
        );
        assert_eq!(
            key(Some(&project), "/icons/photo.png").as_deref(),
            Some("icons/photo.png")
        );
    }
}
