use std::path::Path;
use std::sync::Arc;

use gpui::Resource;
use sk_runtime::redjs::{context::ContextId, webapi::fsutil::DocumentSource};
use url::Url;

use crate::permissions::Scope;

pub(super) fn web(
    id: ContextId,
    source: Option<&DocumentSource>,
    href: &str,
) -> Result<Vec<u8>, String> {
    let source = source.map(|source| match source {
        DocumentSource::File(path) => Resource::Path(path.as_path().into()),
        DocumentSource::Content(key) if crate::payload::get().is_some() => {
            Resource::Embedded(key.clone().into())
        }
        DocumentSource::Content(key) => Resource::from(
            sk_tree::dev_asset_file(key)
                .unwrap_or_else(|| crate::permissions::current().app_dir.join(key)),
        ),
    });
    read(crate::permissions::of(id), source.as_ref(), href)
}

pub(crate) fn read(
    scope: Option<Arc<Scope>>,
    source: Option<&Resource>,
    href: &str,
) -> Result<Vec<u8>, String> {
    let read_file = |path: &Path| super::fs::read_svg_image(scope.clone(), path);
    resolve(
        source,
        href,
        &crate::permissions::current().app_dir,
        read_file,
        |key| {
            if scope.is_some() {
                return Err("Embed the image as a data: URL in this isolate.".into());
            }
            crate::payload::lookup(key)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| format!("Include {key:?} in the app's packaged assets."))
        },
    )
}

#[cfg(feature = "tray")]
pub(crate) fn tray(source: Option<&Resource>, href: &str) -> Result<Vec<u8>, String> {
    resolve(
        source,
        href,
        Path::new(""),
        |_| Err("Use a packaged tray icon or embed its image as a data: URL.".into()),
        |key| {
            crate::payload::lookup(key)
                .filter(|bytes| bytes.len() <= 2 * 1024 * 1024)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| {
                    format!(
                        "Include {key:?} in the app's packaged assets and keep it within 2 MiB."
                    )
                })
        },
    )
}

pub(super) fn resolve(
    source: Option<&Resource>,
    href: &str,
    app_dir: &Path,
    file: impl FnOnce(&Path) -> Result<Vec<u8>, String>,
    asset: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, String> {
    let href = href.trim();
    let invalid = || "Use a local image path, a packaged asset or a data: URL.".to_string();
    if matches!(source, Some(Resource::Uri(_))) {
        return Err("Remote SVG subresources are disabled. Embed the image as a data: URL.".into());
    }
    if href.is_empty()
        || href.starts_with(['#', '?'])
        || href.starts_with("//")
        || href.starts_with(r"\\")
    {
        return Err(invalid());
    }
    let path = Path::new(href);
    if matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(_))
    ) && path.is_absolute()
    {
        return file(path);
    }
    if let Ok(url) = Url::parse(href) {
        if url.scheme() != "file" || url.host_str().is_some_and(|host| host != "localhost") {
            return Err(invalid());
        }
        return file(&url.to_file_path().map_err(|_| invalid())?);
    }
    if let Some(Resource::Embedded(key)) = source {
        let parent = key.rsplit_once('/').map_or("", |(parent, _)| parent);
        let joined = if href.starts_with('/') {
            href.to_owned()
        } else {
            format!("{parent}/{href}")
        };
        let key = sk_payload::content_key(&joined).ok_or_else(invalid)?;
        return asset(&key);
    }
    if path.is_absolute() {
        return file(path);
    }
    let document;
    let dir = match source {
        Some(Resource::Path(path)) => {
            document = std::path::absolute(path.as_path()).map_err(|_| invalid())?;
            document.parent().ok_or_else(invalid)?
        }
        _ => app_dir,
    };
    let base = Url::from_directory_path(dir).map_err(|_| invalid())?;
    let path = base
        .join(href)
        .ok()
        .and_then(|url| url.to_file_path().ok())
        .ok_or_else(invalid)?;
    file(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_images_resolve_against_the_document_without_a_disk_fallback() {
        let source = Resource::Embedded("icons/menu/icon.svg".into());
        let read = |href| {
            resolve(
                Some(&source),
                href,
                Path::new(""),
                |_| panic!("unexpected disk read"),
                |key| Ok(key.as_bytes().to_vec()),
            )
        };
        assert_eq!(read("../photo%20one.png").unwrap(), b"icons/photo one.png");
        assert_eq!(read("/shared/photo.png").unwrap(), b"shared/photo.png");
        assert!(read("../../../photo.png").is_err());
        assert!(read("https://localhost/photo.png").is_err());
    }

    #[test]
    fn relative_document_paths_resolve_siblings_from_the_working_directory() {
        let source = Resource::from(std::path::PathBuf::from("icons/menu.svg"));
        let expected = std::env::current_dir().unwrap().join("icons/photo.png");
        resolve(
            Some(&source),
            "photo.png",
            Path::new("unused"),
            |path| {
                assert_eq!(path, expected);
                Ok(Vec::new())
            },
            |_| panic!("unexpected package lookup"),
        )
        .unwrap();
    }

    #[test]
    fn remote_svg_urls_never_supply_a_local_base() {
        let source = Resource::Uri("https://example.org/icons/menu.svg".into());
        for href in [
            "photo.png",
            "/photo.png",
            "//example.org/photo.png",
            "https://example.org/photo.png",
            "file:///image.png",
            r"C:\icons\photo.png",
        ] {
            assert!(resolve(
                Some(&source),
                href,
                Path::new(""),
                |_| panic!("unexpected disk read"),
                |_| panic!("unexpected asset read")
            )
            .is_err());
        }
    }
}
