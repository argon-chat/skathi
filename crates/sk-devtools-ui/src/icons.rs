use gpui::{
    canvas, div, px, AssetSource, Div, ParentElement, Result, SharedString, Styled,
    TransformationMatrix,
};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:ident = $slug:literal : $body:literal,)*) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        #[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
        pub enum Icon { $($name,)* }
        impl Icon {
            fn slug(self) -> &'static str {
                match self { $(Self::$name => $slug,)* }
            }
            fn body(slug: &str) -> Option<&'static str> {
                match slug { $($slug => Some($body),)* _ => None }
            }
        }
    };
}

icons! {
    Logo = "logo": r#"<path d="m18 16 4-4-4-4"/><path d="m6 8-4 4 4 4"/><path d="m14.5 4-5 16"/>"#,
    Inspect = "inspect": r#"<path d="M12.03 12.68a.5.5 0 0 1 .65-.65l9 3.5a.5.5 0 0 1-.03.94l-3.44 1.07a1 1 0 0 0-.66.66l-1.07 3.44a.5.5 0 0 1-.94.03z"/><path d="M5 3a2 2 0 0 0-2 2"/><path d="M19 3a2 2 0 0 1 2 2"/><path d="M5 21a2 2 0 0 1-2-2"/><path d="M9 3h1"/><path d="M9 21h2"/><path d="M14 3h1"/><path d="M3 9v1"/><path d="M21 9v2"/><path d="M3 14v1"/>"#,
    Search = "search": r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4.2-4.2"/>"#,
    Terminal = "terminal": r#"<path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2"/>"#,
    Command = "command": r#"<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>"#,
    Settings = "settings": r#"<path d="M9.67 4.14a2.34 2.34 0 0 1 4.66 0 2.34 2.34 0 0 0 3.32 1.91 2.34 2.34 0 0 1 2.33 4.03 2.34 2.34 0 0 0 0 3.84 2.34 2.34 0 0 1-2.33 4.03 2.34 2.34 0 0 0-3.32 1.91 2.34 2.34 0 0 1-4.66 0 2.34 2.34 0 0 0-3.32-1.91 2.34 2.34 0 0 1-2.33-4.03 2.34 2.34 0 0 0 0-3.84 2.34 2.34 0 0 1 2.33-4.03 2.34 2.34 0 0 0 3.32-1.91"/><circle cx="12" cy="12" r="3"/>"#,
    ChevronDown = "chevron-down":r#"<path d="m6 9 6 6 6-6"/>"#,
    ChevronRight = "chevron-right": r#"<path d="m9 18 6-6-6-6"/>"#,
    ChevronLeft = "chevron-left": r#"<path d="m15 18-6-6 6-6"/>"#,
    Minimize = "minimize": r#"<path d="M5 12h14"/>"#,
    Maximize = "maximize": r#"<rect x="5" y="5" width="14" height="14" rx="1.5"/>"#,
    Close = "close":r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#,
    Record = "record": r#"<circle cx="12" cy="12" r="6" fill="currentColor" stroke="none"/>"#,
    Circle = "circle": r#"<circle cx="12" cy="12" r="5.25"/>"#,
    Stop = "stop": r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor" stroke="none"/>"#,
    Refresh = "refresh": r#"<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>"#,
    Reset = "reset": r#"<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>"#,
    Ban = "ban": r#"<circle cx="12" cy="12" r="9"/><path d="m5.6 5.6 12.8 12.8"/>"#,
    Trash = "trash": r#"<path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/><path d="M10 11v6"/><path d="M14 11v6"/>"#,
    Copy = "copy": r#"<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2"/>"#,
    Duplicate = "duplicate": r#"<path d="M15 12v6"/><path d="M12 15h6"/><rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2"/>"#,
    Braces = "braces": r#"<path d="M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5a2 2 0 0 0 2 2h1"/><path d="M16 21h1a2 2 0 0 0 2-2v-5a2 2 0 0 1 2-2 2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1"/>"#,
    Locate = "locate": r#"<path d="M2 12h3"/><path d="M19 12h3"/><path d="M12 2v3"/><path d="M12 19v3"/><circle cx="12" cy="12" r="7"/>"#,
    Play = "play": r#"<path d="M7 4.5v15a1 1 0 0 0 1.5.86l12.5-7.5a1 1 0 0 0 0-1.72L8.5 3.64A1 1 0 0 0 7 4.5z" fill="currentColor" stroke="none"/>"#,
    Pause = "pause": r#"<path d="M9 5v14"/><path d="M15 5v14"/>"#,
    StepOver = "step-over": r#"<path d="M4 13a8 8 0 0 1 15-3"/><path d="M20 4v6h-6"/><circle cx="12" cy="18" r="2" fill="currentColor" stroke="none"/>"#,
    StepInto = "step-into": r#"<path d="M12 3v10"/><path d="m7 9 5 5 5-5"/><circle cx="12" cy="19" r="2" fill="currentColor" stroke="none"/>"#,
    StepOut = "step-out": r#"<path d="M12 14V4"/><path d="m7 8 5-5 5 5"/><circle cx="12" cy="19" r="2" fill="currentColor" stroke="none"/>"#,
    Prompt = "prompt": r#"<path d="m9 6 6 6-6 6"/>"#,
    Result = "result": r#"<path d="m15 6-6 6 6 6"/><circle cx="19" cy="12" r="1" fill="currentColor"/>"#,
    Filter = "filter": r#"<path d="M3 5h18"/><path d="M6 12h12"/><path d="M10 19h4"/>"#,
    Plus = "plus": r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#,
    Flag = "flag": r#"<path d="M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z"/><path d="M4 22v-7"/>"#,
    ZoomIn = "zoom-in": r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4.2-4.2"/><path d="M11 8v6"/><path d="M8 11h6"/>"#,
    ZoomOut = "zoom-out": r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-4.2-4.2"/><path d="M8 11h6"/>"#,
    Fit = "fit": r#"<path d="M8 3H5a2 2 0 0 0-2 2v3"/><path d="M21 8V5a2 2 0 0 0-2-2h-3"/><path d="M3 16v3a2 2 0 0 0 2 2h3"/><path d="M16 21h3a2 2 0 0 0 2-2v-3"/>"#,
    Pencil = "pencil": r#"<path d="M21.17 6.81a1 1 0 0 0-3.99-3.99L3.84 16.17a2 2 0 0 0-.5.83l-1.32 4.35a.5.5 0 0 0 .62.62l4.35-1.32a2 2 0 0 0 .83-.5z"/>"#,
    Window = "window": r#"<rect x="2" y="4" width="20" height="16" rx="2"/><path d="M2 9h20"/><path d="M6 6.5h.01"/><path d="M9 6.5h.01"/>"#,
    Database = "database": r#"<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14a9 3 0 0 0 18 0V5"/><path d="M3 12a9 3 0 0 0 18 0"/>"#,
    Drive = "drive": r#"<path d="M22 12H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/><path d="M6 16h.01"/><path d="M10 16h.01"/>"#,
    Clock = "clock": r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#,
    Layers = "layers": r#"<path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/>"#,
    Shield = "shield": r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#,
    Battery = "battery": r#"<rect width="16" height="10" x="2" y="7" rx="2"/><path d="M22 11v2"/><path d="m11 9-2 3h3l-2 3"/>"#,
    Monitor = "monitor": r#"<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>"#,
    Message = "message": r#"<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>"#,
    Sparkles = "sparkles": r#"<path d="M9.94 15.5A2 2 0 0 0 8.5 14.06l-6.14-1.58a.5.5 0 0 1 0-.96L8.5 9.94A2 2 0 0 0 9.94 8.5l1.58-6.14a.5.5 0 0 1 .96 0l1.58 6.14a2 2 0 0 0 1.44 1.44l6.14 1.58a.5.5 0 0 1 0 .96l-6.14 1.58a2 2 0 0 0-1.44 1.44l-1.58 6.14a.5.5 0 0 1-.96 0z"/>"#,
    Cube = "cube": r#"<path d="M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z"/><path d="m3.3 7 8.7 5 8.7-5"/><path d="M12 22V12"/>"#,
    Camera = "camera": r#"<path d="M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3z"/><circle cx="12" cy="13" r="3"/>"#,
    Warning = "warning": r#"<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>"#,
    Error = "error": r#"<circle cx="12" cy="12" r="9"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>"#,
    Info = "info": r#"<circle cx="12" cy="12" r="9"/><path d="M12 16v-4"/><path d="M12 8h.01"/>"#,
    Check = "check": r#"<path d="M20 6 9 17l-5-5"/>"#,
    ArrowUp = "arrow-up": r#"<path d="m6 11 6-6 6 6"/><path d="M12 19V5"/>"#,
    ArrowDown = "arrow-down": r#"<path d="M12 5v14"/><path d="m18 13-6 6-6-6"/>"#,
    Globe = "globe": r#"<circle cx="12" cy="12" r="9"/><path d="M12 3a13 13 0 0 0 0 18 13 13 0 0 0 0-18"/><path d="M3 12h18"/>"#,
    Activity = "activity": r#"<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>"#,
    Memory = "memory": r#"<path d="M6 19v-3"/><path d="M10 19v-3"/><path d="M14 19v-3"/><path d="M18 19v-3"/><path d="M8 11V9"/><path d="M16 11V9"/><path d="M12 11V9"/><path d="M2 15h20"/><path d="M2 7a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v1.1a2 2 0 0 0 0 3.84V17a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-5.1a2 2 0 0 0 0-3.84z"/>"#,
    File = "file": r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"#,
    Folder = "folder": r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z"/>"#,
    Save = "save": r#"<path d="M12 3v12"/><path d="m7 10 5 5 5-5"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/>"#,
    Inbox = "inbox": r#"<path d="M22 12h-6l-2 3h-4l-2-3H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/>"#,
    Gc = "gc": r#"<path d="m16 22-1-4"/><path d="M19 13.99a1 1 0 0 0 1-1V12a2 2 0 0 0-2-2h-3a1 1 0 0 1-1-1V4a2 2 0 0 0-4 0v5a1 1 0 0 1-1 1H6a2 2 0 0 0-2 2v.99a1 1 0 0 0 1 1"/><path d="M5 14h14l1.5 8h-17z"/><path d="m8 22 1-4"/>"#,
}

pub fn icon(icon: Icon) -> Div {
    let path = SharedString::from(format!("icons/{}.svg", icon.slug()));
    div().size(px(16.)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, _, w, cx| {
                // gpui's svg element ignores inherited text color; buttons recolor icons on hover.
                let color = w.text_style().color;
                let _ = w.paint_svg(bounds, path, None, TransformationMatrix::unit(), color, cx);
            },
        )
        .size_full(),
    )
}

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let body = path
            .strip_prefix("icons/")
            .and_then(|p| p.strip_suffix(".svg"))
            .and_then(Icon::body);
        Ok(body.map(|body| {
            Cow::Owned(format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"##
            ).replace("currentColor", "#000").into_bytes())
        }))
    }
    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(vec![])
    }
}
