//! The desktop's font choices: which installed fonts draw a generic family, in the order fontconfig
//! prefers them for a language. The library is opened at run time, as a system without a desktop
//! may lack it.

use gpui::{FontLanguage, FontStyle, GenericFamily};
use libloading::Library;
use std::{
    ffi::{CStr, CString, OsStr, c_char, c_int, c_uint, c_void},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr::null_mut,
    sync::OnceLock,
};

type Config = c_void;
type Pattern = c_void;
type CharSet = c_void;

#[repr(C)]
struct FontSet {
    count: c_int,
    capacity: c_int,
    fonts: *mut *mut Pattern,
}

const MATCH: c_uint = 0;
const MATCH_PATTERN: c_uint = 0;

struct Fontconfig {
    config: *mut Config,
    pattern_create: unsafe extern "C" fn() -> *mut Pattern,
    pattern_destroy: unsafe extern "C" fn(*mut Pattern),
    pattern_add_string: unsafe extern "C" fn(*mut Pattern, *const c_char, *const c_char) -> c_int,
    pattern_add_integer: unsafe extern "C" fn(*mut Pattern, *const c_char, c_int) -> c_int,
    pattern_get_string:
        unsafe extern "C" fn(*mut Pattern, *const c_char, c_int, *mut *mut c_char) -> c_uint,
    pattern_get_integer:
        unsafe extern "C" fn(*mut Pattern, *const c_char, c_int, *mut c_int) -> c_uint,
    pattern_get_char_set:
        unsafe extern "C" fn(*mut Pattern, *const c_char, c_int, *mut *mut CharSet) -> c_uint,
    char_set_has_char: unsafe extern "C" fn(*const CharSet, c_uint) -> c_int,
    config_substitute: unsafe extern "C" fn(*mut Config, *mut Pattern, c_uint) -> c_int,
    default_substitute: unsafe extern "C" fn(*mut Pattern),
    font_sort: unsafe extern "C" fn(
        *mut Config,
        *mut Pattern,
        c_int,
        *mut *mut CharSet,
        *mut c_uint,
    ) -> *mut FontSet,
    font_set_destroy: unsafe extern "C" fn(*mut FontSet),
}

// SAFETY: fontconfig's functions may be called from any thread, and the configuration is not
// changed once loaded.
unsafe impl Send for Fontconfig {}
// SAFETY: as above.
unsafe impl Sync for Fontconfig {}

/// Reads the configuration and the font caches on a thread, ahead of the first [`SortedFonts`].
pub(crate) fn preload() {
    let loading = std::thread::Builder::new()
        .name("fontconfig".into())
        .spawn(|| {
            Fontconfig::get();
        });
    if let Err(error) = loading {
        log::warn!("fontconfig loads with the first text: {error}");
    }
}

impl Fontconfig {
    fn get() -> Option<&'static Self> {
        static LOADED: OnceLock<Option<Fontconfig>> = OnceLock::new();
        LOADED
            .get_or_init(|| {
                let loaded = Self::load();
                if let Err(error) = &loaded {
                    log::warn!("fontconfig is not available: {error}");
                }
                loaded.ok().filter(|loaded| !loaded.config.is_null())
            })
            .as_ref()
    }

    fn load() -> Result<Self, libloading::Error> {
        // SAFETY: the signatures are those of fontconfig.h, whose ABI `.so.1` names; the library is
        // never unloaded.
        unsafe {
            let library: &'static Library =
                Box::leak(Box::new(Library::new("libfontconfig.so.1")?));
            let init: unsafe extern "C" fn() -> *mut Config =
                *library.get(b"FcInitLoadConfigAndFonts\0")?;
            Ok(Self {
                pattern_create: *library.get(b"FcPatternCreate\0")?,
                pattern_destroy: *library.get(b"FcPatternDestroy\0")?,
                pattern_add_string: *library.get(b"FcPatternAddString\0")?,
                pattern_add_integer: *library.get(b"FcPatternAddInteger\0")?,
                pattern_get_string: *library.get(b"FcPatternGetString\0")?,
                pattern_get_integer: *library.get(b"FcPatternGetInteger\0")?,
                pattern_get_char_set: *library.get(b"FcPatternGetCharSet\0")?,
                char_set_has_char: *library.get(b"FcCharSetHasChar\0")?,
                config_substitute: *library.get(b"FcConfigSubstitute\0")?,
                default_substitute: *library.get(b"FcDefaultSubstitute\0")?,
                font_sort: *library.get(b"FcFontSort\0")?,
                font_set_destroy: *library.get(b"FcFontSetDestroy\0")?,
                config: init(),
            })
        }
    }
}

/// The installed fonts for a generic family, the preferred first, without those that add no
/// character to the ones before them.
pub(crate) struct SortedFonts {
    fontconfig: &'static Fontconfig,
    set: *mut FontSet,
}

// SAFETY: the set is owned and only read, which fontconfig allows from any thread.
unsafe impl Send for SortedFonts {}
// SAFETY: as above.
unsafe impl Sync for SortedFonts {}

impl Drop for SortedFonts {
    fn drop(&mut self) {
        // SAFETY: `set` came from `FcFontSort` and is destroyed once.
        unsafe { (self.fontconfig.font_set_destroy)(self.set) }
    }
}

impl SortedFonts {
    /// `None` without fontconfig.
    pub(crate) fn new(
        family: GenericFamily,
        language: FontLanguage,
        weight: u16,
        style: FontStyle,
    ) -> Option<Self> {
        let fontconfig = Fontconfig::get()?;
        let family = match family {
            GenericFamily::SansSerif => c"sans-serif",
            GenericFamily::Serif => c"serif",
            GenericFamily::Monospace => c"monospace",
            GenericFamily::SystemUi => c"system-ui",
        };
        let weight = match weight {
            0..=149 => 0,
            150..=249 => 40,
            250..=349 => 50,
            350..=449 => 80,
            450..=549 => 100,
            550..=649 => 180,
            650..=749 => 200,
            750..=849 => 205,
            _ => 210,
        };
        let slant = match style {
            FontStyle::Normal => 0,
            FontStyle::Italic => 100,
            FontStyle::Oblique => 110,
        };
        let language = CString::new(match language.cjk() {
            // fontconfig knows Chinese by region.
            Some(gpui::CjkLanguage::SimplifiedChinese) => "zh-cn".to_owned(),
            Some(gpui::CjkLanguage::TraditionalChinese) if language.tag().ends_with("HK") => {
                "zh-hk".to_owned()
            }
            Some(gpui::CjkLanguage::TraditionalChinese) => "zh-tw".to_owned(),
            _ => language.tag().to_lowercase(),
        })
        .ok()?;
        // SAFETY: the pattern is live from its creation to its destruction, fontconfig copies the
        // strings, and the out-pointers are live locals.
        let set = unsafe {
            let pattern = (fontconfig.pattern_create)();
            if pattern.is_null() {
                return None;
            }
            (fontconfig.pattern_add_string)(pattern, c"family".as_ptr(), family.as_ptr());
            if !language.is_empty() {
                (fontconfig.pattern_add_string)(pattern, c"lang".as_ptr(), language.as_ptr());
            }
            (fontconfig.pattern_add_integer)(pattern, c"weight".as_ptr(), weight);
            (fontconfig.pattern_add_integer)(pattern, c"slant".as_ptr(), slant);
            (fontconfig.config_substitute)(fontconfig.config, pattern, MATCH_PATTERN);
            (fontconfig.default_substitute)(pattern);
            let mut result = MATCH;
            let set =
                (fontconfig.font_sort)(fontconfig.config, pattern, 1, null_mut(), &mut result);
            (fontconfig.pattern_destroy)(pattern);
            set
        };
        (!set.is_null()).then_some(Self { fontconfig, set })
    }

    fn patterns(&self) -> &[*mut Pattern] {
        // SAFETY: `set` is live, and `fonts` holds `count` patterns unless it is null.
        unsafe {
            let set = &*self.set;
            if set.fonts.is_null() {
                &[]
            } else {
                std::slice::from_raw_parts(set.fonts, set.count.max(0) as usize)
            }
        }
    }

    /// The file and the face in it of each font, of those with a glyph for `character` when given.
    pub(crate) fn faces(&self, character: Option<char>) -> impl Iterator<Item = (&Path, u32)> {
        self.patterns().iter().filter_map(move |&pattern| {
            if character.is_some_and(|character| !self.has(pattern, character)) {
                return None;
            }
            let mut file = null_mut();
            let mut index = 0;
            // SAFETY: the pattern and its strings live as long as the set.
            let file = unsafe {
                if (self.fontconfig.pattern_get_string)(pattern, c"file".as_ptr(), 0, &mut file)
                    != MATCH
                {
                    return None;
                }
                (self.fontconfig.pattern_get_integer)(pattern, c"index".as_ptr(), 0, &mut index);
                CStr::from_ptr(file)
            };
            // The upper half of an index is a variable font's named instance.
            Some((
                Path::new(OsStr::from_bytes(file.to_bytes())),
                index as u32 & 0xFFFF,
            ))
        })
    }

    fn has(&self, pattern: *mut Pattern, character: char) -> bool {
        let mut characters = null_mut();
        // SAFETY: the pattern and its character set live as long as the set.
        unsafe {
            (self.fontconfig.pattern_get_char_set)(pattern, c"charset".as_ptr(), 0, &mut characters)
                == MATCH
                && (self.fontconfig.char_set_has_char)(characters, character as c_uint) != 0
        }
    }
}
