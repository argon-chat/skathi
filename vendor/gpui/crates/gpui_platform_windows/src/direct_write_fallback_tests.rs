use super::DirectWriteTextSystem;
use anyhow::Result;
use gpui::{
    ComposedFace, FamilyComposer, Font, FontFallbacks, FontId, FontLanguage, GenericFamily,
    GlyphId, TextRun, TextSystem, WindowTextSystem, px,
};
use std::sync::Arc;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
};

const GENERIC: [GenericFamily; 4] = [
    GenericFamily::SansSerif,
    GenericFamily::Serif,
    GenericFamily::Monospace,
    GenericFamily::SystemUi,
];

const SCRIPTS: [(&str, char); 14] = [
    ("en", 'a'),
    ("el", '\u{03B1}'),
    ("ru", '\u{0434}'),
    ("hy", '\u{0561}'),
    ("ar", '\u{0639}'),
    ("he", '\u{05E9}'),
    ("th", '\u{0E01}'),
    ("hi", '\u{0915}'),
    ("ta", '\u{0B95}'),
    ("ka", '\u{10D0}'),
    ("ja", '\u{3042}'),
    ("ko", '\u{D55C}'),
    ("zh-CN", '\u{8FD9}'),
    ("zh-TW", '\u{9019}'),
];

fn generic(family: GenericFamily, language: &str) -> Font {
    Font {
        language: FontLanguage::parse(language),
        ..font(family.name())
    }
}

/// Whether any installed family has a glyph for `c`.
fn installed(platform: &DirectWriteTextSystem, c: char) -> bool {
    let state = platform.state.read();
    let collection = &state.system_font_collection;
    (0..unsafe { collection.GetFontFamilyCount() }).any(|i| unsafe {
        collection
            .GetFontFamily(i)
            .and_then(|family| {
                family.GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )
            })
            .and_then(|font| font.HasCharacter(c as u32))
            .is_ok_and(|has| has.as_bool())
    })
}

fn font(family: &str) -> Font {
    Font {
        family: family.to_string().into(),
        ..Default::default()
    }
}

fn listed(family: &str, fallbacks: &[&str]) -> Font {
    Font {
        fallbacks: Some(FontFallbacks::from_fonts(
            fallbacks.iter().map(|f| f.to_string()).collect(),
        )),
        ..font(family)
    }
}

/// "VN Han": SimSun for the CJK Unified Ideographs. "VN Wide": Consolas for every code point,
/// as a web face without `unicode-range` is.
fn text_systems() -> Result<(Arc<TextSystem>, WindowTextSystem)> {
    text_systems_on(DirectWriteTextSystem::new()?)
}

fn text_systems_on(platform: DirectWriteTextSystem) -> Result<(Arc<TextSystem>, WindowTextSystem)> {
    let platform = Arc::new(platform);
    let text_system = Arc::new(TextSystem::new(platform));
    let han: FamilyComposer = Arc::new(|_: &Font| {
        vec![ComposedFace {
            family: "SimSun".into(),
            ranges: Arc::from([(0x4E00, 0x9FFF)]),
            descriptors: Default::default(),
        }]
    });
    let wide: FamilyComposer = Arc::new(|_: &Font| {
        vec![ComposedFace {
            family: "Consolas".into(),
            ranges: Arc::from([]),
            descriptors: Default::default(),
        }]
    });
    text_system.set_composed_families(vec![("VN Han".into(), han), ("VN Wide".into(), wide)]);
    let window = WindowTextSystem::new(text_system.clone());
    Ok((text_system, window))
}

/// The font and glyph each character of `text` was drawn with.
fn drawn_with(window: &WindowTextSystem, text: &str, font: &Font) -> Vec<(char, FontId, GlyphId)> {
    let runs = [TextRun {
        len: text.len(),
        font: font.clone(),
        ..Default::default()
    }];
    let shaped = window.shape_line(text.to_string().into(), px(16.0), &runs, None);
    shaped
        .runs
        .iter()
        .flat_map(|run| {
            run.glyphs.iter().map(|glyph| {
                (
                    text[glyph.index..].chars().next().unwrap(),
                    run.font_id,
                    glyph.id,
                )
            })
        })
        .collect()
}

fn fonts_of(drawn: &[(char, FontId, GlyphId)]) -> Vec<(char, FontId)> {
    drawn.iter().map(|&(c, font_id, _)| (c, font_id)).collect()
}

#[test]
fn a_web_family_after_an_installed_one_draws_what_that_one_lacks() -> Result<()> {
    let (text_system, window) = text_systems()?;
    let segoe = text_system.resolve_font(&font("Segoe UI"));
    let simsun = text_system.resolve_font(&font("SimSun"));
    let drawn = drawn_with(&window, "a\u{8BBE}", &listed("Segoe UI", &["VN Han"]));
    assert_eq!(fonts_of(&drawn), vec![('a', segoe), ('\u{8BBE}', simsun)]);
    Ok(())
}

#[test]
fn a_face_without_the_glyph_leaves_the_character_to_the_next_family() -> Result<()> {
    let (text_system, window) = text_systems()?;
    let consolas = text_system.resolve_font(&font("Consolas"));
    let simsun = text_system.resolve_font(&font("SimSun"));
    // Consolas's range is everything, but it has no glyph for U+8BBE.
    let drawn = drawn_with(&window, "a\u{8BBE}", &listed("VN Wide", &["SimSun"]));
    assert_eq!(
        fonts_of(&drawn),
        vec![('a', consolas), ('\u{8BBE}', simsun)]
    );
    Ok(())
}

#[test]
fn a_character_no_family_has_is_the_first_familys_missing_glyph() -> Result<()> {
    let (text_system, window) = text_systems()?;
    let segoe = text_system.resolve_font(&font("Segoe UI"));
    // Plane 16's private use: no face of the list, nor any DirectWrite falls back to, has it.
    let drawn = drawn_with(
        &window,
        "a\u{10FFFD}",
        &listed("Segoe UI", &["Consolas", "VN Han"]),
    );
    assert_eq!(drawn[0].1, segoe);
    assert_eq!(drawn[1], ('\u{10FFFD}', segoe, GlyphId(0)));
    Ok(())
}

#[test]
fn a_generic_family_draws_every_script_an_installed_font_has() -> Result<()> {
    let platform = DirectWriteTextSystem::new()?;
    let scripts = SCRIPTS.map(|(language, c)| (language, c, installed(&platform, c)));
    let (_, window) = text_systems()?;
    for family in GENERIC {
        for (language, c, installed) in scripts {
            if !installed {
                continue;
            }
            // Alone, and behind a family without the character.
            for language in [language, ""] {
                let alone = generic(family, language);
                let listed = Font {
                    fallbacks: Some(FontFallbacks::from_fonts(vec![family.name().into()])),
                    ..generic(family, language)
                };
                let listed = Font {
                    family: "VN Han".into(),
                    ..listed
                };
                for font in [alone, listed] {
                    let drawn = drawn_with(&window, &format!("a{c}"), &font);
                    assert!(
                        drawn.iter().all(|&(_, _, glyph)| glyph != GlyphId(0)),
                        "{font:?} {c}: {drawn:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn the_generic_families_are_different_fonts() -> Result<()> {
    let (_, window) = text_systems()?;
    let advances = |family| {
        ["i", "m"].map(|text| {
            let runs = [TextRun {
                len: 1,
                font: generic(family, ""),
                ..Default::default()
            }];
            window.shape_line(text.into(), px(16.0), &runs, None).width
        })
    };
    let [sans, serif, mono, _] = GENERIC.map(advances);
    assert_eq!(mono[0], mono[1]);
    assert!(sans[0] < sans[1] && serif[0] < serif[1]);
    assert_ne!(sans, serif);
    Ok(())
}

#[test]
fn ideographs_in_a_language_without_them_are_drawn_for_the_user() -> Result<()> {
    for user in ["ja-JP", "ko-KR", "zh-CN", "zh-TW"] {
        let language = FontLanguage::parse(user);
        let mut platform = DirectWriteTextSystem::new()?;
        if !installed(&platform, language.cjk().unwrap().sample()) {
            continue;
        }
        platform.components.locale = user.into();
        platform.components.user_language = language;
        let (_, window) = text_systems_on(platform)?;
        let drawn = |language: &str, text: &str| {
            fonts_of(&drawn_with(
                &window,
                text,
                &generic(GenericFamily::SystemUi, language),
            ))
        };
        for text in ["\u{76F4}", "a\u{76F4}\u{3002} b\u{76F4}"] {
            assert_eq!(drawn("en", text), drawn(user, text), "{user} {text}");
        }
        assert_eq!(
            drawn("ja", "\u{76F4}"),
            drawn("ja-JP", "\u{76F4}"),
            "{user}"
        );
    }
    Ok(())
}

#[test]
fn ideographs_are_drawn_with_a_font_of_the_texts_language() -> Result<()> {
    let platform = DirectWriteTextSystem::new()?;
    let (text_system, window) = text_systems()?;
    let han = '\u{5B57}';
    for language in ["ja", "ko", "zh-CN", "zh-TW", "zh-HK"] {
        let sample = FontLanguage::parse(language).cjk().unwrap().sample();
        if !installed(&platform, sample) {
            continue;
        }
        for family in GENERIC {
            let font = generic(family, language);
            let drawn = drawn_with(&window, &han.to_string(), &font);
            assert!(
                text_system.has_glyph(drawn[0].1, sample),
                "{font:?}: {drawn:?}"
            );
            if family != GenericFamily::SystemUi {
                assert_eq!(drawn_with(&window, "a", &font)[0].1, drawn[0].1, "{font:?}");
            }
        }
    }
    Ok(())
}
