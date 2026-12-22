//! The families behind CSS's generic ones. DirectWrite has no generic families: it is asked which
//! family draws a language's characters, and a run of a generic family leaves the characters its own
//! family lacks to DirectWrite's fallback, which goes by script and locale.

use gpui::{CjkLanguage, FontLanguage, GenericFamily, SharedString};
use windows::{
    Win32::{Foundation::E_INVALIDARG, Graphics::DirectWrite::*},
    core::*,
};

use crate::direct_write::get_name;

/// One text in one language, as DirectWrite's analysis reads it.
#[implement(IDWriteTextAnalysisSource)]
struct Analyzed {
    text: Vec<u16>,
    locale: HSTRING,
}

impl IDWriteTextAnalysisSource_Impl for Analyzed_Impl {
    fn GetTextAtPosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> Result<()> {
        if text.is_null() || length.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let rest = self.text.get(position as usize..).unwrap_or_default();
        // SAFETY: both are checked above, and DirectWrite only reads the text, while `self` lives.
        unsafe {
            *text = if rest.is_empty() {
                std::ptr::null_mut()
            } else {
                rest.as_ptr().cast_mut()
            };
            *length = rest.len() as u32;
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> Result<()> {
        if text.is_null() || length.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let before = self.text.get(..position as usize).unwrap_or_default();
        // SAFETY: as in `GetTextAtPosition`.
        unsafe {
            *text = if before.is_empty() {
                std::ptr::null_mut()
            } else {
                before.as_ptr().cast_mut()
            };
            *length = before.len() as u32;
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(&self, position: u32, length: *mut u32, locale: *mut *mut u16) -> Result<()> {
        if length.is_null() || locale.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: both are checked above; an `HSTRING` is nul-terminated and lives with `self`.
        unsafe {
            *length = (self.text.len() as u32).saturating_sub(position);
            *locale = PCWSTR(self.locale.as_ptr()).0.cast_mut();
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        length: *mut u32,
        substitution: OutRef<IDWriteNumberSubstitution>,
    ) -> Result<()> {
        if length.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: checked above.
        unsafe { *length = (self.text.len() as u32).saturating_sub(position) };
        substitution.write(None)
    }
}

/// The installed family `generic` is drawn with in `language`. A language that shares its
/// ideographs with others is drawn wholly with a font made for it, as browsers draw it; every other
/// one has its characters in the family of the Latin text or in DirectWrite's fallback.
pub(crate) fn generic_family(
    generic: GenericFamily,
    language: FontLanguage,
    factory: &IDWriteFactory5,
    collection: &IDWriteFontCollection1,
    user_locale: &HSTRING,
    system_ui: &SharedString,
) -> SharedString {
    let installed = |family: &str| {
        let mut index = 0;
        let mut exists = BOOL(0);
        // SAFETY: the out-pointers are live locals.
        unsafe { collection.FindFamilyName(&HSTRING::from(family), &mut index, &mut exists) }
            .is_ok()
            && exists.as_bool()
    };
    let latin = match generic {
        GenericFamily::SystemUi => return system_ui.clone(),
        GenericFamily::SansSerif => "Arial",
        GenericFamily::Serif => "Times New Roman",
        GenericFamily::Monospace => "Consolas",
    };
    let latin = if installed(latin) {
        latin.into()
    } else {
        system_ui.clone()
    };
    let Some(cjk) = language.cjk() else {
        return latin;
    };
    // DirectWrite's fallback takes no account of serifs or widths.
    let own: &[&str] = match (generic, cjk) {
        (GenericFamily::Serif, CjkLanguage::Japanese) => &["Yu Mincho", "MS PMincho"],
        (GenericFamily::Serif, CjkLanguage::Korean) => &["Batang"],
        (GenericFamily::Serif, CjkLanguage::SimplifiedChinese) => &["SimSun"],
        (GenericFamily::Serif, CjkLanguage::TraditionalChinese) => &["PMingLiU"],
        (GenericFamily::Monospace, CjkLanguage::Japanese) => &["MS Gothic"],
        (GenericFamily::Monospace, CjkLanguage::Korean) => &["GulimChe"],
        (GenericFamily::Monospace, CjkLanguage::SimplifiedChinese) => &["NSimSun"],
        (GenericFamily::Monospace, CjkLanguage::TraditionalChinese) => &["MingLiU"],
        _ => &[],
    };
    if let Some(family) = own.iter().find(|family| installed(family)) {
        return SharedString::from(*family);
    }
    system_fallback(factory, collection, &latin, language, cjk.sample())
        .and_then(|font| {
            // SAFETY: `font` is a valid font of `collection`.
            let names = unsafe { font.GetFontFamily().ok()?.GetFamilyNames().ok()? };
            get_name(names, user_locale).ok()
        })
        .map_or(latin, SharedString::from)
}

/// The font the system's fallback draws `character` with, in `language` and beside `base`; `None`
/// when no installed font has it.
fn system_fallback(
    factory: &IDWriteFactory5,
    collection: &IDWriteFontCollection1,
    base: &str,
    language: FontLanguage,
    character: char,
) -> Option<IDWriteFont> {
    let text: Vec<u16> = character.encode_utf16(&mut [0; 2]).to_vec();
    let length = text.len() as u32;
    let source: IDWriteTextAnalysisSource = Analyzed {
        text,
        locale: language.tag().into(),
    }
    .into();
    let mut mapped = 0;
    let mut font = None;
    let mut scale = 1.0;
    // SAFETY: the out-pointers are live locals, and `source` outlives the call.
    unsafe {
        factory
            .GetSystemFontFallback()
            .ok()?
            .MapCharacters(
                &source,
                0,
                length,
                collection,
                &HSTRING::from(base),
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                &mut mapped,
                &mut font,
                &mut scale,
            )
            .ok()?;
    }
    font
}
