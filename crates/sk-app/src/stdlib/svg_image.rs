use gpui::Resource;
use sk_runtime::redjs::{context::ContextId, webapi::fsutil::DocumentSource};

pub(super) fn web(
    _: ContextId,
    source: Option<&DocumentSource>,
    href: &str,
) -> Result<Vec<u8>, String> {
    let Some(DocumentSource::Content(key)) = source else {
        return Err(String::new());
    };
    let key = sk_payload::content_key(key).ok_or_else(String::new)?;
    if crate::payload::get().is_none() && sk_tree::dev_asset_by_key(&key).is_none() {
        return Err(String::new());
    }
    read(Some(&Resource::Embedded(key.into())), href)
}

pub(crate) fn read(source: Option<&Resource>, href: &str) -> Result<Vec<u8>, String> {
    resolve(source, href, |key| {
        const LIMIT: usize = 2 * 1024 * 1024;
        if crate::payload::get().is_some() {
            return crate::payload::lookup(key)
                .filter(|bytes| bytes.len() <= LIMIT)
                .map(<[u8]>::to_vec);
        }
        gpui::read_local_image(&sk_tree::dev_asset_by_key(key)?, LIMIT as u64).ok()
    })
    .ok_or_else(String::new)
}

fn resolve<T>(
    source: Option<&Resource>,
    href: &str,
    asset: impl FnOnce(&str) -> Option<T>,
) -> Option<T> {
    let Some(Resource::Embedded(document)) = source else {
        return None;
    };
    let key = sk_payload::svg_asset_key(document, href)?;
    asset(&key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_project_documents_resolve_project_keys() {
        let project = Resource::Embedded("icons/menu/icon.svg".into());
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
                assert!(resolve::<()>(source, href, |_| panic!("unexpected read")).is_none());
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
                assert!(resolve::<()>(source, href, |_| panic!("unexpected read")).is_none());
            }
        }
        assert_eq!(
            resolve(Some(&project), "../photo%20one.png", |k| Some(k.to_owned())).as_deref(),
            Some("icons/photo one.png")
        );
        assert_eq!(
            resolve(Some(&project), "/icons/photo.png", |k| Some(k.to_owned())).as_deref(),
            Some("icons/photo.png")
        );
    }
}
