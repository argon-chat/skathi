use super::*;

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub surface: Hsla,
    pub bar: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub focus: Hsla,
    pub selection: Hsla,
    pub error: Hsla,
    pub warn: Hsla,
    pub tag: Hsla,
    pub value: Hsla,
    pub ui: &'static str,
    #[cfg(windows)]
    pub icons: &'static str,
    pub mono: &'static str,
    pub row: Pixels,
}
impl Theme {
    pub fn new(dark: bool, contrast: bool, cx: &App) -> Self {
        let ui = if cfg!(windows) {
            "Segoe UI"
        } else if cfg!(target_os = "macos") {
            ".SystemUIFont"
        } else {
            "sans-serif"
        };
        let mono = if cfg!(windows) {
            if cx
                .text_system()
                .all_font_names()
                .iter()
                .any(|s| s == "Cascadia Mono")
            {
                "Cascadia Mono"
            } else {
                "Consolas"
            }
        } else if cfg!(target_os = "macos") {
            "SF Mono"
        } else {
            "monospace"
        };
        let color = |light, dark_color| Hsla::from(rgb(if dark { dark_color } else { light }));
        let text = if contrast {
            color(0, 0xffffff)
        } else {
            color(0x242830, 0xdce1ea)
        };
        let line = cx.text_system().normal_line_height(&font(ui), px(13.));
        Self {
            dark,
            ui,
            mono,
            #[cfg(windows)]
            icons: if cx
                .text_system()
                .all_font_names()
                .iter()
                .any(|n| n == "Segoe Fluent Icons")
            {
                "Segoe Fluent Icons"
            } else {
                "Segoe MDL2 Assets"
            },
            row: px((f32::from(line).ceil() + 4.).max(22.)),
            surface: color(0xffffff, 0x191c22),
            bar: color(0xf4f6f9, 0x22262e),
            border: if contrast {
                text
            } else {
                color(0xdce0e6, 0x373d47)
            },
            text,
            muted: if contrast {
                text
            } else {
                color(0x626c79, 0xa0aaba)
            },
            accent: color(0x075ccb, 0x89baff),
            focus: color(0x006be8, 0x96c8ff),
            selection: color(0xdcecff, 0x253f62),
            error: color(0xb42129, 0xff9494),
            warn: color(0x855300, 0xffc46e),
            tag: color(0x813691, 0xd5a3f7),
            value: color(0x006955, 0x7ed7bc),
        }
    }
}
