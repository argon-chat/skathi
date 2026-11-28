//! `copy`, `cut` and `paste` ClipboardEvents. A cancelled `keydown` cancels the clipboard event too,
//! as in a browser. A focused text field fires them from the widget's actions; anywhere else the
//! root's key listener fires them at the focused node (or `document.body`), and an uncancelled
//! `copy` copies the document selection.
//!
//! `clipboardData` is a real `DataTransfer`: read-only text/files/`image.png` for `paste`, and for a
//! cancelled `copy`/`cut` what `setData` put there. Types other than `text/plain` ride along with
//! the text as gpui clipboard metadata ([`encode_types`]), so they reach a `paste` in a Skathi app
//! only; HTML, RTF and other apps' formats are not read.

use gpui::{
    App, ClipboardEntry, ClipboardItem, ImageFormat, InteractiveElement, KeyDownEvent, Keystroke,
    Window,
};
use sk_runtime::redjs::api::Value;
use sk_runtime::redjs::webapi::uievents::{self, DragDataMode};
use sk_runtime::JsRuntime;

use crate::render::warn_compat;
use crate::tree::{self, Tree};
use crate::windows;
use crate::EventPayload;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verb {
    Copy,
    Cut,
    Paste,
}

impl Verb {
    pub(crate) fn code(self) -> u32 {
        match self {
            Verb::Copy => tree::EV_COPY,
            Verb::Cut => tree::EV_CUT,
            Verb::Paste => tree::EV_PASTE,
        }
    }

    pub(crate) fn of_command(c: sk_elements::ClipboardCommand) -> Verb {
        match c {
            sk_elements::ClipboardCommand::Copy => Verb::Copy,
            sk_elements::ClipboardCommand::Cut => Verb::Cut,
            sk_elements::ClipboardCommand::Paste => Verb::Paste,
        }
    }

    /// Keystrokes that ARE a clipboard command outside a text field: the primary modifier with C / X / V,
    /// and on Windows and Linux Ctrl+Insert, Shift+Delete and Shift+Insert. Any other modifier makes it
    /// a different shortcut.
    pub(crate) fn of_keystroke(k: &Keystroke) -> Option<Verb> {
        let m = &k.modifiers;
        let mac = cfg!(target_os = "macos");
        let primary = if mac { m.platform } else { m.control };
        let other = if mac { m.control } else { m.platform };
        let only_primary = primary && !other && !m.shift && !m.alt && !m.function;
        let only_ctrl = m.control && !m.platform && !m.shift && !m.alt && !m.function;
        let only_shift = m.shift && !m.control && !m.platform && !m.alt && !m.function;
        match k.key.as_str() {
            "c" if only_primary => Some(Verb::Copy),
            "x" if only_primary => Some(Verb::Cut),
            "v" if only_primary => Some(Verb::Paste),
            "insert" if !mac && only_ctrl => Some(Verb::Copy),
            "delete" if !mac && only_shift => Some(Verb::Cut),
            "insert" if !mac && only_shift => Some(Verb::Paste),
            _ => None,
        }
    }
}

pub(crate) fn listened(t: &Tree, target: u32, verb: Verb) -> bool {
    let bit = 1u128 << verb.code();
    let mut cur = target;
    while let Some(n) = t.node(cur) {
        if n.listeners & bit != 0 {
            return true;
        }
        if n.parent == 0 {
            return false;
        }
        cur = n.parent;
    }
    false
}

pub(crate) fn fire(target: u32, verb: Verb, window: &mut Window, cx: &mut App) -> bool {
    if !tree::read_tree(|t| listened(t, target, verb)) {
        return true;
    }
    let clip = if verb == Verb::Paste {
        cx.read_from_clipboard()
    } else {
        None
    };
    let mut write = None;
    let proceed = crate::render::js_wave_app(window, cx, || {
        let (proceed, w) = exchange(target, verb, clip.as_ref());
        write = w;
        proceed
    });
    if let Some(item) = write {
        cx.write_to_clipboard(item);
    }
    proceed
}

pub(crate) fn exchange(
    target: u32,
    verb: Verb,
    clip: Option<&ClipboardItem>,
) -> (bool, Option<ClipboardItem>) {
    let data = JsRuntime::try_with(|rt| new_data(rt, verb, clip)).flatten();
    if verb == Verb::Paste {
        warn_compat(
            "clipboard-paste-types",
            "a `paste` event's clipboardData holds what this host reads off the system clipboard: \
             text/plain, the files of a file copy, a bitmap as image.png, and the other types a \
             Skathi app's copy handler set. HTML (text/html), rich text and other apps' formats are \
             not read, so getData(\"text/html\") is \"\" where a browser would return markup copied \
             from another app",
        );
    }
    let proceed = crate::dispatch_event_with(target, verb.code(), &EventPayload::default(), data);
    let write = data.and_then(|dt| JsRuntime::with(|rt| finish(rt, dt, verb, proceed)));
    (proceed, write)
}

fn new_data(rt: &JsRuntime, verb: Verb, clip: Option<&ClipboardItem>) -> Option<Value> {
    let ctx = rt.ctx();
    let ctor = ctx.global_get("DataTransfer").ok().filter(Value::is_cell)?;
    let dt = ctx.construct(ctor, &[]).ok()?;
    ctx.protect(dt);
    if verb == Verb::Paste {
        if let Some(item) = clip {
            fill(rt, dt, item);
        }
        // SAFETY: `dt` is a live DataTransfer of this runtime, on its thread.
        unsafe { uievents::set_drag_data_mode(rt.raw(), dt.0, DragDataMode::ReadOnly) };
    }
    Some(dt)
}

/// Calls `obj[name](...args)`, ignoring a throw (the item is then missing, as in a browser).
fn call(rt: &JsRuntime, obj: Value, name: &str, args: &[Value]) -> Option<Value> {
    let ctx = rt.ctx();
    let f = ctx.get(obj, &ctx.atom(name)).ok()?;
    ctx.call(f, obj, args).ok()
}

fn fill(rt: &JsRuntime, dt: Value, item: &ClipboardItem) {
    let ctx = rt.ctx();
    for entry in item.entries() {
        if let ClipboardEntry::String(s) = entry {
            call(
                rt,
                dt,
                "setData",
                &[ctx.string("text/plain"), ctx.string(&s.text)],
            );
            for (ty, data) in s
                .metadata
                .as_deref()
                .and_then(decode_types)
                .unwrap_or_default()
            {
                call(rt, dt, "setData", &[ctx.string(&ty), ctx.string(&data)]);
            }
            break;
        }
    }
    let Ok(items) = ctx.get(dt, &ctx.atom("items")) else {
        return;
    };
    for entry in item.entries() {
        match entry {
            ClipboardEntry::Image(image) => {
                let Some(png) = as_png(&image.format, &image.bytes) else {
                    warn_compat(
                        "clipboard-paste-image",
                        &format!(
                            "a pasted {:?} image could not be offered as image.png and is not in \
                             clipboardData.files",
                            image.format
                        ),
                    );
                    continue;
                };
                if let Some(file) = png_file(rt, &png) {
                    call(rt, items, "add", &[file]);
                }
            }
            ClipboardEntry::ExternalPaths(paths) => {
                for path in paths.paths() {
                    // SAFETY: the runtime's own context, on its thread.
                    match unsafe { sk_runtime::redjs::webapi::file::file_from_path(rt.raw(), path, "") } {
                        Ok(file) => {
                            call(rt, items, "add", &[Value(file)]);
                        }
                        Err(_) => warn_compat(
                            "clipboard-paste-folder",
                            "a copied folder (or a path that can no longer be read) is left out of a \
                             paste's clipboardData.files; the files beside it are there",
                        ),
                    }
                }
            }
            ClipboardEntry::String(_) => {}
        }
    }
}

/// `new File([bytes], "image.png", { type: "image/png" })`: what Chromium names a pasted bitmap.
fn png_file(rt: &JsRuntime, png: &[u8]) -> Option<Value> {
    let ctx = rt.ctx();
    let ctor = ctx.global_get("File").ok().filter(Value::is_cell)?;
    // SAFETY: the runtime's own context, on its thread.
    let bytes = Value(unsafe { sk_runtime::redjs::webapi::util::make_u8(rt.raw(), png) });
    let parts = ctx.array(1).ok()?;
    ctx.set_index(parts, 0, bytes).ok()?;
    let opts = ctx.object();
    ctx.set(opts, &ctx.atom("type"), ctx.string("image/png"))
        .ok()?;
    ctx.construct(ctor, &[parts, ctx.string("image.png"), opts])
        .ok()
}

/// A clipboard image as PNG bytes: PNG as is, any other raster re-encoded (Windows hands a screenshot
/// over as a DIB). `None` for SVG or anything undecodable.
pub(crate) fn as_png(format: &ImageFormat, bytes: &[u8]) -> Option<Vec<u8>> {
    let from = match format {
        ImageFormat::Png => return Some(bytes.to_vec()),
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::Webp => image::ImageFormat::WebP,
        ImageFormat::Gif => image::ImageFormat::Gif,
        ImageFormat::Bmp => image::ImageFormat::Bmp,
        ImageFormat::Tiff => image::ImageFormat::Tiff,
        ImageFormat::Ico => image::ImageFormat::Ico,
        _ => return None,
    };
    let decoded = image::load_from_memory_with_format(bytes, from).ok()?;
    let mut out = Vec::new();
    decoded
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some(out)
}

fn finish(rt: &JsRuntime, dt: Value, verb: Verb, proceed: bool) -> Option<ClipboardItem> {
    let write = if verb != Verb::Paste && !proceed {
        written(rt, dt)
    } else {
        None
    };
    // SAFETY: `dt` is a live DataTransfer of this runtime, on its thread.
    unsafe { uievents::set_drag_data_mode(rt.raw(), dt.0, DragDataMode::Disabled) };
    rt.ctx().unprotect(dt);
    write
}

fn written(rt: &JsRuntime, dt: Value) -> Option<ClipboardItem> {
    let ctx = rt.ctx();
    let types = ctx.get(dt, &ctx.atom("types")).ok()?;
    let n = ctx.array_length(types).unwrap_or(0);
    let mut list = Vec::with_capacity(n as usize);
    for i in 0..n {
        if let Some(s) = ctx
            .get_index(types, i)
            .ok()
            .and_then(|v| ctx.read_string(v).ok())
        {
            list.push(s);
        }
    }
    let data =
        |ty: &str| call(rt, dt, "getData", &[ctx.string(ty)]).and_then(|v| ctx.read_string(v).ok());
    let mut text = None;
    let mut others = Vec::new();
    for ty in &list {
        match ty.as_str() {
            "Files" => warn_compat(
                "clipboard-write-files",
                "a cancelled copy/cut added files to clipboardData; files are not written to the \
                 system clipboard here, only text/plain and the other string types",
            ),
            "text/plain" => text = data(ty),
            _ => others.extend(data(ty).map(|d| (ty.clone(), d))),
        }
    }
    if others.is_empty() {
        return text.map(ClipboardItem::new_string);
    }
    warn_compat(
        "clipboard-write-types",
        "a cancelled copy/cut set types other than text/plain on clipboardData; they reach a paste \
         in a Skathi app, while other apps see only the text/plain",
    );
    Some(ClipboardItem::new_string_with_metadata(
        text.unwrap_or_default(),
        encode_types(&others),
    ))
}

const TYPES_HEADER: &str = "skathi-data-transfer/1\n";

/// The non-`text/plain` types of a copy as clipboard metadata: a header, then `<len>:<type><len>:<data>`
/// per type with UTF-8 byte lengths.
pub(crate) fn encode_types(types: &[(String, String)]) -> String {
    let mut out = String::from(TYPES_HEADER);
    for (ty, data) in types {
        for part in [ty, data] {
            out.push_str(&part.len().to_string());
            out.push(':');
            out.push_str(part);
        }
    }
    out
}

/// [`encode_types`] read back; `None` for metadata another program wrote.
pub(crate) fn decode_types(metadata: &str) -> Option<Vec<(String, String)>> {
    let mut rest = metadata.strip_prefix(TYPES_HEADER)?;
    let mut take = || -> Option<String> {
        let (len, tail) = rest.split_once(':')?;
        let len: usize = len.parse().ok()?;
        let part = tail.get(..len)?.to_owned();
        rest = &tail[len..];
        Some(part)
    };
    let mut out = Vec::new();
    loop {
        let Some(ty) = take() else { break };
        out.push((ty, take()?));
    }
    rest.is_empty().then_some(out)
}

pub(crate) fn bind_root<E: InteractiveElement>(e: E, root: u32) -> E {
    e.capture_key_down(|_, window, _| windows::here(window, |w| w.key_prevented = false))
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            let Some(verb) = Verb::of_keystroke(&ev.keystroke) else {
                return;
            };
            if windows::here(window, |w| std::mem::take(&mut w.key_prevented)) {
                return;
            }
            let focused = windows::focused_node(windows::key(window));
            let target = if focused != 0 && tree::read_tree(|t| t.node(focused).is_some()) {
                focused
            } else {
                root
            };
            if !fire(target, verb, window, cx) {
                return;
            }
            if verb == Verb::Copy {
                if let Some(text) = crate::selection::text_for_copy(focused) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(s: &str) -> Keystroke {
        // `parse` wants a `&'static str` since zed#65970; a test may leak.
        Keystroke::parse(s.to_owned().leak()).unwrap()
    }

    #[test]
    fn the_clipboard_keys_and_nothing_else() {
        let p = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        assert_eq!(
            Verb::of_keystroke(&stroke(&format!("{p}-c"))),
            Some(Verb::Copy)
        );
        assert_eq!(
            Verb::of_keystroke(&stroke(&format!("{p}-x"))),
            Some(Verb::Cut)
        );
        assert_eq!(
            Verb::of_keystroke(&stroke(&format!("{p}-v"))),
            Some(Verb::Paste)
        );
        for other in [
            "c",
            "v",
            "shift-c",
            &format!("shift-{p}-v"),
            &format!("alt-{p}-c"),
            "ctrl-shift-insert",
            "delete",
            "insert",
        ] {
            assert_eq!(Verb::of_keystroke(&stroke(other)), None, "{other}");
        }
        if !cfg!(target_os = "macos") {
            assert_eq!(Verb::of_keystroke(&stroke("ctrl-insert")), Some(Verb::Copy));
            assert_eq!(Verb::of_keystroke(&stroke("shift-delete")), Some(Verb::Cut));
            assert_eq!(
                Verb::of_keystroke(&stroke("shift-insert")),
                Some(Verb::Paste)
            );
        }
    }

    #[test]
    fn a_listener_anywhere_up_the_path_counts_and_the_root_stands_for_document() {
        let (root, mid, leaf, other) = tree::with_tree(|t| {
            let root = t.create_root();
            let div = t.intern("div");
            let kid = |t: &mut Tree, parent: u32| {
                let id = t.create_element(div);
                t.insert(id, parent, 0);
                id
            };
            let mid = kid(t, root);
            let leaf = kid(t, mid);
            let other = kid(t, root);
            (root, mid, leaf, other)
        });
        let listened_at = |id: u32, verb: Verb| tree::read_tree(|t| listened(t, id, verb));
        assert!(!listened_at(leaf, Verb::Paste));
        tree::with_tree(|t| t.set_listener(mid, tree::EV_PASTE, true));
        assert!(listened_at(leaf, Verb::Paste), "an ancestor's @paste");
        assert!(!listened_at(leaf, Verb::Copy), "per event");
        assert!(!listened_at(other, Verb::Paste), "not a sibling's");
        tree::with_tree(|t| t.set_listener(root, tree::EV_COPY, true));
        assert!(listened_at(other, Verb::Copy));
        assert!(listened_at(leaf, Verb::Copy));
    }

    #[test]
    fn a_bitmap_is_offered_as_png() {
        let mut img = image::RgbaImage::new(2, 1);
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(1, 0, image::Rgba([0, 0, 255, 255]));
        let mut bmp = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)
            .unwrap();
        let png = as_png(&ImageFormat::Bmp, &bmp).expect("converted");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(back.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(back.get_pixel(1, 0).0, [0, 0, 255, 255]);
        assert_eq!(
            as_png(&ImageFormat::Png, b"as is").as_deref(),
            Some(&b"as is"[..])
        );
        assert_eq!(as_png(&ImageFormat::Svg, b"<svg/>"), None);
        assert_eq!(as_png(&ImageFormat::Bmp, b"not a bmp"), None);
    }

    #[test]
    fn copied_types_survive_the_metadata_round_trip_and_foreign_metadata_is_ignored() {
        let types = vec![
            (
                "application/x-argon-composer".to_string(),
                r#"{"t":"a:b","e":[1]}"#.to_string(),
            ),
            ("text/html".to_string(), "<b>ж🙂</b>".to_string()),
            ("x/empty".to_string(), String::new()),
        ];
        assert_eq!(decode_types(&encode_types(&types)), Some(types));
        assert_eq!(decode_types(r#"{"zed":true}"#), None);
        assert_eq!(decode_types(&format!("{TYPES_HEADER}5:abc")), None);
    }

    fn eval(src: &str) -> String {
        JsRuntime::with(|rt| {
            let v = rt
                .ctx()
                .eval(src)
                .unwrap_or_else(|e| panic!("{src}: {e:?}"));
            rt.ctx().to_rust_string(v).unwrap()
        })
    }

    #[test]
    fn clipboard_data_crosses_in_the_right_mode_and_comes_back() {
        sk_runtime::testing::on_js_thread(move || {
            let node = tree::with_tree(|t| t.create_root());
            let f = JsRuntime::with(|rt| {
                let f = rt
                    .ctx()
                    .eval(
                        "globalThis.seen = []; (function (node, code, a, b, c, d, key, data) {
                           globalThis.kept = data;
                           const r = { code, isDT: data instanceof DataTransfer, types: [...data.types],
                                       text: data.getData('text/plain'), files: data.files.length,
                                       name: data.files.length ? data.files[0].name : '',
                                       type: data.files.length ? data.files[0].type : '' };
                           try { data.setData('text/plain', 'from js'); r.wrote = data.getData('text/plain'); }
                           catch (e) { r.wrote = 'threw'; }
                           if (code !== 39) data.setData('text/html', '<b>x</b>');
                           seen.push(r);
                           return globalThis.cancel !== true;
                         })",
                    )
                    .unwrap();
                rt.ctx().protect(f);
                f.0
            });
            tree::set_dispatcher(f);
            let last = || eval("JSON.stringify(seen[seen.length - 1])");

            let mut png = Vec::new();
            image::DynamicImage::ImageRgba8(image::RgbaImage::new(1, 1))
                .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                .unwrap();
            let item = ClipboardItem {
                entries: vec![
                    ClipboardEntry::Image(gpui::Image::from_bytes(ImageFormat::Png, png)),
                    ClipboardEntry::String(gpui::ClipboardString::new("hello".into())),
                ],
            };
            let (proceed, write) = exchange(node, Verb::Paste, Some(&item));
            assert!(proceed);
            assert!(write.is_none(), "a paste writes nothing");
            assert_eq!(
                last(),
                r#"{"code":39,"isDT":true,"types":["text/plain","Files"],"text":"hello","files":1,"name":"image.png","type":"image/png","wrote":"hello"}"#,
                "read-only: setData is a no-op"
            );
            assert_eq!(
                eval("kept.getData('text/plain') + '|' + kept.files.length"),
                "|0",
                "disabled after the event"
            );

            let (proceed, write) = exchange(node, Verb::Copy, None);
            assert!(proceed);
            assert!(write.is_none());
            assert_eq!(
                last(),
                r#"{"code":40,"isDT":true,"types":[],"text":"","files":0,"name":"","type":"","wrote":"from js"}"#
            );

            eval("globalThis.cancel = true; ''");
            let (proceed, write) = exchange(node, Verb::Cut, None);
            assert!(!proceed);
            let write = write.expect("a cancelled cut writes");
            assert_eq!(write.text().as_deref(), Some("from js"));
            let carried = write.metadata().and_then(|m| decode_types(m));
            assert_eq!(
                carried,
                Some(vec![("text/html".to_string(), "<b>x</b>".to_string())])
            );

            eval("globalThis.cancel = false; ''");
            let (_, _) = exchange(node, Verb::Paste, Some(&write));
            assert_eq!(
                eval("JSON.stringify([seen[seen.length - 1].types, globalThis.kept.types.length])"),
                r#"[["text/plain","text/html"],0]"#,
                "a Skathi copy's own types are read back"
            );
            assert_eq!(
                eval("kept.types.length + ''"),
                "0",
                "disabled after the event"
            );
        });
    }
}
