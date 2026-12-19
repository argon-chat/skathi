use super::*;

#[derive(Clone, Copy)]
pub struct Theme {
    pub dark: bool,
    pub surface: Hsla,
    pub bar: Hsla,
    pub raised: Hsla,
    pub sunken: Hsla,
    pub hover: Hsla,
    pub pressed: Hsla,
    pub border: Hsla,
    pub strong: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub focus: Hsla,
    pub selection: Hsla,
    pub selected: Hsla,
    pub error: Hsla,
    pub warn: Hsla,
    pub success: Hsla,
    pub tag: Hsla,
    pub attr: Hsla,
    pub value: Hsla,
    pub property: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub keyword: Hsla,
    pub series: [Hsla; 6],
    pub ui: &'static str,
    #[cfg(windows)]
    pub icons: &'static str,
    pub mono: &'static str,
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
        let has = |name: &str| cx.text_system().all_font_names().iter().any(|s| s == name);
        let mono = if cfg!(windows) {
            if has("Consolas") {
                "Consolas"
            } else {
                "Cascadia Mono"
            }
        } else if cfg!(target_os = "macos") {
            "SF Mono"
        } else {
            "monospace"
        };
        let color = |light, dark_color| Hsla::from(rgb(if dark { dark_color } else { light }));
        let ink = |a: f32| {
            if dark {
                gpui::hsla(0., 0., 1., a)
            } else {
                gpui::hsla(0.6, 0.2, 0.1, a)
            }
        };
        let text = if contrast {
            color(0, 0xffffff)
        } else {
            color(0x1f2328, 0xe4e6eb)
        };
        let muted = if contrast {
            text
        } else {
            color(0x59606b, 0xa1a7b2)
        };
        Self {
            dark,
            ui,
            mono,
            #[cfg(windows)]
            icons: if has("Segoe Fluent Icons") {
                "Segoe Fluent Icons"
            } else {
                "Segoe MDL2 Assets"
            },
            surface: color(0xffffff, 0x1d1f24),
            bar: color(0xf3f4f6, 0x25282e),
            raised: color(0xffffff, 0x2c2f36),
            sunken: color(0xf8f9fa, 0x191b1f),
            hover: ink(if dark { 0.07 } else { 0.055 }),
            pressed: ink(if dark { 0.12 } else { 0.1 }),
            border: if contrast {
                text
            } else {
                color(0xe2e4e9, 0x363a42)
            },
            strong: if contrast {
                text
            } else {
                color(0xc9cdd4, 0x4a4f59)
            },
            text,
            muted,
            subtle: if contrast {
                text
            } else {
                color(0x868d98, 0x737a86)
            },
            accent: color(0x1a6fe0, 0x7cacff),
            on_accent: color(0xffffff, 0x0d1626),
            focus: color(0x1a6fe0, 0x8db8ff),
            selection: color(0xe8f0fd, 0x263247),
            selected: color(0xcfe0fc, 0x2c4772),
            error: color(0xcf2c24, 0xff8a80),
            warn: color(0x9a5b00, 0xf3c262),
            success: color(0x1b7f3b, 0x6fd39a),
            tag: color(0x8a1f8a, 0x6cb8f0),
            attr: color(0x9b4a00, 0x9fc3e6),
            value: color(0x1a1aa6, 0xf39c6b),
            property: color(0xb8231f, 0x5ed4c5),
            string: color(0xc41a16, 0xf39c6b),
            number: color(0x1c00cf, 0xb59cff),
            keyword: color(0x0d22aa, 0x8fa8ff),
            series: [
                color(0x2f6fdf, 0x6ea2ff),
                color(0x16a085, 0x4fd1b5),
                color(0x8e44ad, 0xc58bf2),
                color(0xd9822b, 0xf2b25c),
                color(0xc0392b, 0xff8a80),
                color(0x5d6d7e, 0x9aa5b4),
            ],
        }
    }
}
