use std::collections::HashMap;
use std::{
    borrow::Cow,
    cell::RefCell,
    ffi::{c_uint, c_void},
    mem::ManuallyDrop,
    sync::{Arc, OnceLock},
};

thread_local! {
    /// The analysis `raster_bounds` built for a glyph. An atlas miss asks for
    /// the glyph's bounds and then rasterizes it on the same thread; reusing
    /// the analysis halves the DirectWrite work for every new glyph.
    static LAST_ANALYSIS: RefCell<Option<(RenderGlyphParams, IDWriteGlyphRunAnalysis)>> =
        const { RefCell::new(None) };
}

use anyhow::{Context, Result};
use gpui_util::{ResultExt, collections::FxHashMap, maybe};
use parking_lot::{RwLock, RwLockUpgradableReadGuard};
use smallvec::SmallVec;
use windows::{
    Win32::{
        Foundation::*,
        Globalization::GetUserDefaultLocaleName,
        Graphics::{DirectWrite::*, Gdi::LOGFONTW},
        System::SystemServices::LOCALE_NAME_MAX_LENGTH,
        UI::WindowsAndMessaging::*,
    },
    core::*,
};
use windows_numerics::Vector2;

use gpui::*;

pub(crate) struct FontRenderingParams {
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    #[cfg(feature = "d3d11")]
    subpixel_enhanced_contrast: f32,
    #[cfg(feature = "d3d11")]
    is_bgr: bool,
}

#[cfg(feature = "d3d11")]
impl From<&FontRenderingParams> for gpui_renderer_d3d11::FontRenderingParams {
    fn from(params: &FontRenderingParams) -> Self {
        let FontRenderingParams {
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
            is_bgr,
        } = *params;
        Self {
            gamma_ratios,
            grayscale_enhanced_contrast,
            subpixel_enhanced_contrast,
            is_bgr,
        }
    }
}

/// Returns the process-wide snapshot of DirectWrite's default rendering parameters.
pub(crate) fn system_font_rendering_params() -> &'static FontRenderingParams {
    static PARAMS: OnceLock<FontRenderingParams> = OnceLock::new();
    PARAMS.get_or_init(|| unsafe {
        let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
        let params: IDWriteRenderingParams1 =
            factory.CreateRenderingParams().unwrap().cast().unwrap();
        FontRenderingParams {
            gamma_ratios: gpui::get_gamma_correction_ratios(params.GetGamma()),
            grayscale_enhanced_contrast: params.GetGrayscaleEnhancedContrast(),
            #[cfg(feature = "d3d11")]
            subpixel_enhanced_contrast: params.GetEnhancedContrast(),
            #[cfg(feature = "d3d11")]
            is_bgr: params.GetPixelGeometry() == DWRITE_PIXEL_GEOMETRY_BGR,
        }
    })
}

#[derive(Clone, Debug)]
struct FontInfo {
    font_family_h: HSTRING,
    font_face: IDWriteFontFace3,
    features: IDWriteTypography,
    fallbacks: Option<IDWriteFontFallback>,
    font_collection: IDWriteFontCollection1,
    /// The face's own variation-axis coordinates — `wght`, `wdth`, `ital`,
    /// `slnt` and, when the font has one, `opsz`. DirectWrite reports these for
    /// a STATIC face too (synthesized from its weight/width/slope), so this is
    /// non-empty for essentially every face, and it is the exact description of
    /// "the font that was selected" in axis matching's own vocabulary.
    axis_values: Vec<DWRITE_FONT_AXIS_VALUE>,
    /// The resource the face came from, kept so a differently-instanced face
    /// can be built from it once the used font size is known. `None` for a face
    /// too old to be an `IDWriteFontFace5`.
    font_resource: Option<IDWriteFontResource>,
    /// Does the font declare an `opsz` (optical size) axis? Only such a font
    /// needs — or notices — the treatment in [`DirectWriteState::axes_for`].
    has_optical_size: bool,
    /// vue-native fork: the face is a variable font instanced at the coordinates asked for, which
    /// only its axis values name to DirectWrite.
    instanced: bool,
    /// vue-native fork: set for a font of a composed family
    /// ([`gpui::FamilyComposer`]). Such a font is never shaped itself: a run
    /// of it is split into runs of its members first
    /// ([`DirectWriteState::split_composed_runs`]). Everything else about the
    /// font — metrics, the fields above — is the face that stands for the
    /// family, CSS's "first available font".
    composite: Option<Arc<Composite>>,
}

/// vue-native fork: the members of a composed family's font, as resolved for
/// its weight and style.
type Composite = FontList;

pub(crate) struct DirectWriteTextSystem {
    components: DirectWriteComponents,
    state: RwLock<DirectWriteState>,
}

struct DirectWriteComponents {
    locale: HSTRING,
    factory: IDWriteFactory5,
    in_memory_loader: IDWriteInMemoryFontFileLoader,
    builder: IDWriteFontSetBuilder1,
    text_renderer: TextRendererWrapper,
    system_ui_font_name: SharedString,
    system_subpixel_rendering: bool,
}

impl Drop for DirectWriteComponents {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .factory
                .UnregisterFontFileLoader(&self.in_memory_loader);
        }
    }
}

struct DirectWriteState {
    system_font_collection: IDWriteFontCollection1,
    custom_font_collection: IDWriteFontCollection1,
    fonts: Vec<FontInfo>,
    font_to_font_id: HashMap<Font, FontId>,
    font_info_cache: HashMap<usize, FontId>,
    /// Faces instanced at an `opsz` other than the font's default, keyed by
    /// `(FontId, font size bits)`. Filled by `layout_line`, which is the only
    /// place that knows the used size, and read again by the rasteriser so a
    /// glyph is DRAWN from the same optical size it was MEASURED at.
    optical_faces: HashMap<(FontId, u32), IDWriteFontFace5>,
    layout_line_scratch: Vec<u16>,
    /// vue-native fork: the composed families, by lowercase family name.
    composed: HashMap<String, FamilyComposer>,
    tab_intervals: FxHashMap<(FontId, Pixels), Pixels>,
    glyph_utf16_starts_scratch: Vec<usize>,
    run_order_scratch: Vec<(f32, usize)>,
    index_converter: StringIndexConverter,
}

impl DirectWriteTextSystem {
    pub(crate) fn new() -> Result<Self> {
        let factory: IDWriteFactory5 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        // The `IDWriteInMemoryFontFileLoader` here is supported starting from
        // Windows 10 Creators Update, which consequently requires the entire
        // `DirectWriteTextSystem` to run on `win10 1703`+.
        let in_memory_loader = unsafe { factory.CreateInMemoryFontFileLoader()? };
        unsafe { factory.RegisterFontFileLoader(&in_memory_loader)? };
        let builder = unsafe { factory.CreateFontSetBuilder()? };
        let mut locale = [0u16; LOCALE_NAME_MAX_LENGTH as usize];
        unsafe { GetUserDefaultLocaleName(&mut locale) };
        let locale = HSTRING::from_wide(&locale);
        let text_renderer = TextRendererWrapper::new(locale.clone());

        let system_subpixel_rendering = get_system_subpixel_rendering();
        if gpui::text_experiment().log {
            log::info!("SK_TEXT_EXPERIMENT: system ClearType {system_subpixel_rendering}");
        }
        let system_ui_font_name = get_system_ui_font_name();
        let components = DirectWriteComponents {
            locale,
            factory,
            in_memory_loader,
            builder,
            text_renderer,
            system_ui_font_name,
            system_subpixel_rendering,
        };

        let system_font_collection = unsafe {
            let mut result = None;
            components
                .factory
                // vue-native: no update check. It re-scans the installed fonts, tens of ms at
                // startup; a font missing from the cached collection is asked for again with the
                // check (`select_and_cache_font`).
                .GetSystemFontCollection(false, &mut result, false)?;
            result.context("Failed to get system font collection")?
        };
        let custom_font_set = unsafe { components.builder.CreateFontSet()? };
        let custom_font_collection = unsafe {
            components
                .factory
                .CreateFontCollectionFromFontSet(&custom_font_set)?
        };

        Ok(Self {
            components,
            state: RwLock::new(DirectWriteState {
                system_font_collection,
                custom_font_collection,
                fonts: Vec::new(),
                font_to_font_id: HashMap::default(),
                font_info_cache: HashMap::default(),
                optical_faces: HashMap::default(),
                layout_line_scratch: Vec::new(),
                composed: HashMap::default(),
                tab_intervals: FxHashMap::default(),
                glyph_utf16_starts_scratch: Vec::new(),
                run_order_scratch: Vec::new(),
                index_converter: StringIndexConverter::default(),
            }),
        })
    }
}

impl PlatformTextSystem for DirectWriteTextSystem {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        self.state.write().add_fonts(&self.components, fonts)
    }

    fn set_composed_families(&self, families: Vec<(SharedString, FamilyComposer)>) {
        self.state.write().set_composed_families(families);
    }

    fn all_font_names(&self) -> Vec<String> {
        self.state.read().all_font_names(&self.components)
    }

    fn font_id(&self, font: &Font) -> Result<FontId> {
        let lock = self.state.upgradable_read();
        if let Some(font_id) = lock.font_to_font_id.get(font) {
            Ok(*font_id)
        } else {
            RwLockUpgradableReadGuard::upgrade(lock)
                .select_and_cache_font(&self.components, font)
                .with_context(|| format!("Failed to select font: {:?}", font))
        }
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.state.read().font_metrics(font_id)
    }

    fn line_metrics(&self, font_id: FontId) -> Option<(f32, f32)> {
        self.state.read().line_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.state.read().get_typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> anyhow::Result<Size<f32>> {
        self.state.read().get_advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.state.read().glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(
        &self,
        params: &RenderGlyphParams,
    ) -> anyhow::Result<Bounds<DevicePixels>> {
        self.state.read().raster_bounds(&self.components, params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> anyhow::Result<(Size<DevicePixels>, Vec<u8>)> {
        self.state
            .read()
            .rasterize_glyph(&self.components, params, raster_bounds)
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        self.state
            .write()
            .layout_line(&self.components, text, font_size, runs)
            .log_err()
            .unwrap_or(LineLayout {
                font_size,
                ..Default::default()
            })
    }

    fn recommended_rendering_mode(
        &self,
        _font_id: FontId,
        _font_size: Pixels,
    ) -> TextRenderingMode {
        if self.components.system_subpixel_rendering {
            TextRenderingMode::Subpixel
        } else {
            TextRenderingMode::Grayscale
        }
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        if crate::skathi_raster::enabled() {
            crate::skathi_raster::dilation_for_color(color)
        } else {
            0
        }
    }

    fn linear_glyph_coverage(&self) -> bool {
        crate::skathi_raster::enabled()
    }
}

impl DirectWriteState {
    fn select_and_cache_font(
        &mut self,
        components: &DirectWriteComponents,
        font: &Font,
    ) -> Option<FontId> {
        if let Some(composer) = self.composed.get(&font.family.to_lowercase()).cloned() {
            let font_id = self.select_composed_font(components, font, &composer)?;
            self.font_to_font_id.insert(font.clone(), font_id);
            return Some(font_id);
        }
        if font
            .fallbacks
            .as_ref()
            .is_some_and(|fallbacks| !fallbacks.fallback_list().is_empty())
        {
            let font_id = self.select_listed_font(components, font)?;
            self.font_to_font_id.insert(font.clone(), font_id);
            return Some(font_id);
        }
        let select_font = |this: &mut DirectWriteState, font: &Font| -> Option<FontId> {
            let info = [&this.custom_font_collection, &this.system_font_collection]
                .into_iter()
                .find_map(|font_collection| unsafe {
                    DirectWriteState::make_font_from_font_collection(
                        font,
                        font_collection,
                        &components.factory,
                        &this.system_font_collection,
                        &components.system_ui_font_name,
                    )
                })?;

            let font_id = FontId(this.fonts.len());
            let font_face_key = info.font_face.cast::<IUnknown>().unwrap().as_raw().addr();
            this.fonts.push(info);
            this.font_info_cache.insert(font_face_key, font_id);
            Some(font_id)
        };

        let mut font_id = select_font(self, font);
        if font_id.is_none() {
            // try updating system fonts and reselect
            let mut collection = None;
            let font_collection_updated = unsafe {
                components
                    .factory
                    .GetSystemFontCollection(false, &mut collection, true)
            }
            .log_err()
            .is_some();
            if font_collection_updated && let Some(collection) = collection {
                self.system_font_collection = collection;
            }
            font_id = select_font(self, font);
        };
        let font_id = font_id?;
        self.font_to_font_id.insert(font.clone(), font_id);
        Some(font_id)
    }

    /// vue-native fork: a font for exactly `face`, a face DirectWrite drew a
    /// run with that no font of ours is. Not filed under a [`Font`]: it is
    /// reached by the face (`font_info_cache`), and only glyphs of runs
    /// shaped with it are ever drawn with it.
    fn font_for_face(
        &mut self,
        components: &DirectWriteComponents,
        face: &IDWriteFontFace3,
        locale: &HSTRING,
    ) -> Option<FontId> {
        let family = unsafe { face.GetFamilyNames() }
            .log_err()
            .and_then(|names| get_name(names, locale).log_err())
            .unwrap_or_default();
        let features =
            unsafe { Self::generate_font_features(&components.factory, &FontFeatures::default()) }
                .log_err()?;
        let (axis_values, font_resource, has_optical_size) = unsafe { read_variations(face) };
        let font_id = FontId(self.fonts.len());
        self.fonts.push(FontInfo {
            font_family_h: HSTRING::from(family),
            font_face: face.clone(),
            features,
            fallbacks: None,
            // Its runs are never laid out again; DirectWrite found the face
            // in one of the two.
            font_collection: self.custom_font_collection.clone(),
            axis_values,
            font_resource,
            has_optical_size,
            instanced: false,
            composite: None,
        });
        Some(font_id)
    }

    /// `font`'s id, resolved now if it has not been yet.
    fn resolve_font(&mut self, components: &DirectWriteComponents, font: &Font) -> Option<FontId> {
        match self.font_to_font_id.get(font) {
            Some(&font_id) => Some(font_id),
            None => self.select_and_cache_font(components, font),
        }
    }

    /// vue-native fork: replaces the composed families. Every font that was
    /// of one (or is now) resolves again; the fonts of the members, each a
    /// family of one file, stay as they are.
    fn set_composed_families(&mut self, families: Vec<(SharedString, FamilyComposer)>) {
        self.composed = families
            .into_iter()
            .map(|(family, composer)| (family.to_lowercase(), composer))
            .collect();
        let fonts = &self.fonts;
        let composed = &self.composed;
        self.font_to_font_id.retain(|font, font_id| {
            fonts[font_id.0].composite.is_none()
                && !composed.contains_key(&font.family.to_lowercase())
        });
    }

    /// vue-native fork: the font of a composed family for `font`'s weight and
    /// style. Its members are the faces the composer names, each resolved as
    /// the family it is registered under, with `font`'s weight, style and
    /// features. The face that stands for the family (its metrics, CSS's first
    /// available font) is the first member that covers U+0020, else the next
    /// family of `font.fallbacks`, else the first member. `None` when there is
    /// none of those.
    fn select_composed_font(
        &mut self,
        components: &DirectWriteComponents,
        font: &Font,
        composer: &FamilyComposer,
    ) -> Option<FontId> {
        let mut faces = Vec::new();
        let mut ids = Vec::new();
        for face in composer(font) {
            // A member is a family of one file; one named as the family
            // itself would resolve to this very font.
            if face.family.eq_ignore_ascii_case(&font.family) {
                continue;
            }
            let member = face.member(font);
            if let Some(font_id) = self.resolve_font(components, &member) {
                faces.push(face);
                ids.push(font_id);
            }
        }
        let next = self.resolve_next_family(components, font);
        let spacer = faces
            .iter()
            .position(|face| face.covers(' '))
            .map(|i| ids[i]);
        let stands_for = spacer.or(next).or_else(|| ids.first().copied())?;
        let rest = next.unwrap_or(stands_for);
        let mut info = self.fonts[stands_for.0].clone();
        info.composite = Some(Arc::new(Composite {
            faces,
            ids,
            rest,
            primary: stands_for,
        }));
        let font_id = FontId(self.fonts.len());
        self.fonts.push(info);
        Some(font_id)
    }

    /// vue-native fork: the font of an installed family followed by `font.fallbacks`, as CSS's
    /// `font-family` list draws it: each character with the first family that has a glyph for
    /// it, and one no family has with this family, by DirectWrite's own fallback. A family of the
    /// list may be composed. When this family does not resolve, the rest of the list stands
    /// for it.
    fn select_listed_font(
        &mut self,
        components: &DirectWriteComponents,
        font: &Font,
    ) -> Option<FontId> {
        let own = Font {
            fallbacks: None,
            ..font.clone()
        };
        let own = self.resolve_font(components, &own);
        let next = self.resolve_next_family(components, font);
        let (Some(own), Some(next)) = (own, next) else {
            return own.or(next);
        };
        let mut info = self.fonts[own.0].clone();
        info.composite = Some(Arc::new(Composite {
            faces: vec![ComposedFace {
                family: font.family.clone(),
                ranges: Arc::from([]),
                descriptors: Default::default(),
            }],
            ids: vec![own],
            rest: next,
            primary: own,
        }));
        let font_id = FontId(self.fonts.len());
        self.fonts.push(info);
        Some(font_id)
    }

    /// vue-native fork: the first family of `font.fallbacks`, with the others as its own.
    fn resolve_next_family(
        &mut self,
        components: &DirectWriteComponents,
        font: &Font,
    ) -> Option<FontId> {
        let (first, rest) = font.fallbacks.as_ref()?.fallback_list().split_first()?;
        let next = Font {
            family: first.clone().into(),
            features: font.features.clone(),
            fallbacks: (!rest.is_empty()).then(|| FontFallbacks::from_fonts(rest.to_vec())),
            ..font.clone()
        };
        self.resolve_font(components, &next)
    }

    /// vue-native fork: whether `font_id`'s face has a glyph for `c`.
    fn has_glyph(&self, font_id: FontId, c: char) -> bool {
        unsafe { self.fonts[font_id.0].font_face.HasCharacter(c as u32) }.as_bool()
    }

    /// vue-native fork: `runs` with every run of a composed or listed font replaced by runs of
    /// its members ([`gpui::split_font_runs`]).
    fn split_composed_runs(&self, text: &str, runs: &[FontRun]) -> Vec<FontRun> {
        split_font_runs(
            text,
            runs,
            |font_id| self.fonts[font_id.0].composite.as_deref(),
            |font_id, c| self.has_glyph(font_id, c),
        )
    }

    fn add_fonts(
        &mut self,
        components: &DirectWriteComponents,
        fonts: Vec<Cow<'static, [u8]>>,
    ) -> Result<()> {
        for font_data in fonts {
            match font_data {
                Cow::Borrowed(data) => unsafe {
                    let font_file = components
                        .in_memory_loader
                        .CreateInMemoryFontFileReference(
                            &components.factory,
                            data.as_ptr().cast(),
                            data.len() as _,
                            None,
                        )?;
                    components.builder.AddFontFile(&font_file)?;
                },
                Cow::Owned(data) => unsafe {
                    let font_file = components
                        .in_memory_loader
                        .CreateInMemoryFontFileReference(
                            &components.factory,
                            data.as_ptr().cast(),
                            data.len() as _,
                            None,
                        )?;
                    components.builder.AddFontFile(&font_file)?;
                },
            }
        }
        let set = unsafe { components.builder.CreateFontSet()? };
        let collection = unsafe { components.factory.CreateFontCollectionFromFontSet(&set)? };
        self.custom_font_collection = collection;

        Ok(())
    }

    fn generate_font_fallbacks(
        fallbacks: &FontFallbacks,
        factory: &IDWriteFactory5,
        system_font_collection: &IDWriteFontCollection1,
    ) -> Result<Option<IDWriteFontFallback>> {
        let fallback_list = fallbacks.fallback_list();
        if fallback_list.is_empty() {
            return Ok(None);
        }
        unsafe {
            let builder = factory.CreateFontFallbackBuilder()?;
            let font_set = &system_font_collection.GetFontSet()?;
            let mut unicode_ranges = Vec::new();
            for family_name in fallback_list {
                let family_name = HSTRING::from(family_name);
                let Some(fonts) = font_set
                    .GetMatchingFonts(
                        &family_name,
                        DWRITE_FONT_WEIGHT_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        DWRITE_FONT_STYLE_NORMAL,
                    )
                    .log_err()
                else {
                    continue;
                };
                let Ok(font_face) = fonts.GetFontFaceReference(0) else {
                    continue;
                };
                let font = font_face.CreateFontFace()?;
                let mut count = 0;
                font.GetUnicodeRanges(None, &mut count).ok();
                if count == 0 {
                    continue;
                }
                unicode_ranges.clear();
                unicode_ranges.resize_with(count as usize, DWRITE_UNICODE_RANGE::default);
                let Some(_) = font
                    .GetUnicodeRanges(Some(&mut unicode_ranges), &mut count)
                    .log_err()
                else {
                    continue;
                };
                builder.AddMapping(
                    &unicode_ranges,
                    &[family_name.as_ptr()],
                    None,
                    None,
                    None,
                    1.0,
                )?;
            }
            let system_fallbacks = factory.GetSystemFontFallback()?;
            builder.AddMappings(&system_fallbacks)?;
            Ok(Some(builder.CreateFontFallback()?))
        }
    }

    unsafe fn generate_font_features(
        factory: &IDWriteFactory5,
        font_features: &FontFeatures,
    ) -> Result<IDWriteTypography> {
        let direct_write_features = unsafe { factory.CreateTypography()? };
        apply_font_features(&direct_write_features, font_features)?;
        Ok(direct_write_features)
    }

    unsafe fn make_font_from_font_collection(
        request @ &Font {
            ref family,
            ref features,
            ref fallbacks,
            weight,
            style,
            width,
            ..
        }: &Font,
        collection: &IDWriteFontCollection1,
        factory: &IDWriteFactory5,
        system_font_collection: &IDWriteFontCollection1,
        system_ui_font_name: &SharedString,
    ) -> Option<FontInfo> {
        const SYSTEM_UI_FONT_NAME: &str = ".SystemUIFont";
        let family = if family == SYSTEM_UI_FONT_NAME {
            system_ui_font_name
        } else {
            gpui::font_name_with_fallbacks_shared(&family, &system_ui_font_name)
        };
        let fontset = unsafe { collection.GetFontSet().log_err()? };
        let font_family_h = HSTRING::from(family.as_str());
        let font = unsafe {
            fontset
                .GetMatchingFonts(
                    &font_family_h,
                    font_weight_to_dwrite(weight),
                    font_width_to_dwrite(width),
                    font_style_to_dwrite(style),
                )
                .log_err()?
        };
        let total_number = unsafe { font.GetFontCount() };
        for index in 0..total_number {
            let res = maybe!({
                let font_face_ref = unsafe { font.GetFontFaceReference(index).log_err()? };
                let font_face = unsafe { font_face_ref.CreateFontFace().log_err()? };
                let direct_write_features =
                    unsafe { Self::generate_font_features(factory, features).log_err()? };
                let fallbacks = fallbacks.as_ref().and_then(|fallbacks| {
                    Self::generate_font_fallbacks(fallbacks, factory, system_font_collection)
                        .log_err()
                        .flatten()
                });
                // `CreateFontFace()` produces the face at its DEFAULT axis
                // coordinates, so a variable font is shaped at whatever `opsz`
                // its designer chose (14 for Inter) whatever size the text is,
                // while CSS's `font-optical-sizing: auto` says the used font
                // size. Reading the coordinates here is what makes the
                // correction possible later, when the size is known.
                let (axis_values, font_resource, has_optical_size) =
                    unsafe { read_variations(&font_face) };
                let (font_face, axis_values, instanced) =
                    unsafe { at_axes(font_face, axis_values, font_resource.as_ref(), request) };
                let font_info = FontInfo {
                    font_family_h: font_family_h.clone(),
                    font_face,
                    features: direct_write_features,
                    fallbacks,
                    font_collection: collection.clone(),
                    axis_values,
                    font_resource,
                    has_optical_size,
                    instanced,
                    composite: None,
                };
                Some(font_info)
            });
            if res.is_some() {
                return res;
            }
        }
        None
    }

    /// The axis coordinates `font_id` should be shaped at for text of
    /// `font_size` — the face's own, with `opsz` moved to the used size when
    /// the font has that axis.
    ///
    /// This is the whole of the optical-size fix, and the reason it is stated as
    /// a FULL axis set rather than as `opsz` alone. Setting axis values on a
    /// text format switches DirectWrite into axis matching, which is
    /// all-or-nothing: the weight, stretch and style handed to
    /// `CreateTextFormat` stop being consulted, and so does a later
    /// `IDWriteTextLayout::SetFontWeight` on a range. Naming the selected
    /// face's OWN `wght`/`wdth`/`ital`/`slnt` alongside the corrected `opsz`
    /// asks axis matching for exactly the font that was already chosen — which
    /// is why the bold heading stays bold instead of shaping at the family's
    /// default weight.
    fn axes_for(&self, font_id: FontId, font_size: f32) -> Vec<DWRITE_FONT_AXIS_VALUE> {
        let info = &self.fonts[font_id.0];
        axes_at_optical_size(&info.axis_values, info.has_optical_size, font_size)
    }

    /// Builds — once per `(font, size)` — the face DirectWrite will shape with,
    /// so the RASTERISER can draw from the same one.
    ///
    /// Layout instances the face itself, from the axis values on the format;
    /// `with_glyph_run` cannot, because it runs off a shared
    /// reference and knows only a `FontId`. Doing it here, where the used size
    /// is in hand, keeps the two in step — otherwise a glyph would be MEASURED
    /// at `opsz = 31.5` and DRAWN at `opsz = 14`: right advances, wrong
    /// outlines.
    ///
    /// The instance is also filed in `font_info_cache`, because the face that
    /// comes back through `DrawGlyphRun` is this very COM object (DirectWrite
    /// hands out the same instance for the same coordinates) and the reverse
    /// lookup is by pointer.
    fn instance_optical_face(&mut self, font_id: FontId, font_size: f32) {
        let key = (font_id, font_size.to_bits());
        if self.optical_faces.contains_key(&key) {
            return;
        }
        let info = &self.fonts[font_id.0];
        if !info.has_optical_size {
            return;
        }
        let Some(resource) = info.font_resource.clone() else {
            return;
        };
        let simulations = unsafe { info.font_face.GetSimulations() };
        let axes = self.axes_for(font_id, font_size);
        let Some(face) = unsafe { resource.CreateFontFace(simulations, &axes) }.log_err() else {
            return;
        };
        if let Some(unknown) = face.cast::<IUnknown>().log_err() {
            self.font_info_cache
                .insert(unknown.as_raw().addr(), font_id);
        }
        self.optical_faces.insert(key, face);
    }

    fn layout_line(
        &mut self,
        components: &DirectWriteComponents,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
    ) -> Result<LineLayout> {
        let tab_interval = if let Some(first_run) = font_runs.first() {
            let key = (first_run.font_id, font_size);
            let interval = match self.tab_intervals.get(&key).copied() {
                Some(interval) => interval,
                None => {
                    let space = self
                        .glyph_for_char(first_run.font_id, ' ')
                        .context("failed to find the initial font's space glyph")?;
                    let advance = self.get_advance(first_run.font_id, space)?.width;
                    let units_per_em = self.font_metrics(first_run.font_id).units_per_em;
                    let interval = font_size * (4.0 * advance / units_per_em as f32);
                    self.tab_intervals.insert(key, interval);
                    interval
                }
            };
            Some(interval)
        } else {
            None
        };
        if !text.contains(is_line_separator) {
            return self.layout_line_without_separators(
                components,
                text,
                font_size,
                font_runs,
                tab_interval,
            );
        }

        // DirectWrite honors mandatory breaks even without wrapping. Keep each
        // separator at a segment's end so no subsequent text moves to a new baseline.
        let mut layout = LineLayout {
            font_size,
            len: text.len(),
            ..Default::default()
        };
        let mut remaining_runs = font_runs;
        let mut run_offset = 0;
        let mut text_offset = 0;
        let mut segment_runs = SmallVec::<[FontRun; 4]>::new();
        for segment in text.split_inclusive(is_line_separator) {
            segment_runs.clear();
            let mut remaining_bytes = segment.len();
            while remaining_bytes > 0 {
                let Some(run) = remaining_runs.first() else {
                    break;
                };
                let len = remaining_bytes.min(run.len - run_offset);
                if len > 0 {
                    // vue-native fork: `..*run` carries `tracking` and
                    // `word_spacing`. They are applied after this returns
                    // (`apply_spacing_to_layout`, against the WHOLE line's
                    // runs), so a segment only needs them to stay a faithful
                    // slice of its run.
                    segment_runs.push(FontRun { len, ..*run });
                }
                remaining_bytes -= len;
                run_offset += len;
                if run_offset == run.len {
                    remaining_runs = &remaining_runs[1..];
                    run_offset = 0;
                }
            }

            let segment_layout = self.layout_line_without_separators(
                components,
                segment,
                font_size,
                &segment_runs,
                tab_interval,
            )?;
            for mut run in segment_layout.runs {
                run.glyphs.translate(text_offset, layout.width);
                if let Some(last) = layout.runs.last_mut()
                    && last.font_id == run.font_id
                {
                    last.glyphs.append(&mut run.glyphs);
                } else {
                    layout.runs.push(run);
                }
            }
            layout.width += segment_layout.width;
            layout.ascent = layout.ascent.max(segment_layout.ascent);
            layout.descent = layout.descent.max(segment_layout.descent);
            text_offset += segment.len();
        }
        Ok(layout)
    }

    fn layout_line_without_separators(
        &mut self,
        components: &DirectWriteComponents,
        text: &str,
        font_size: Pixels,
        font_runs: &[FontRun],
        tab_interval: Option<Pixels>,
    ) -> Result<LineLayout> {
        // vue-native fork: a composed family's run becomes runs of the faces
        // that draw its characters, before DirectWrite picks any font.
        let composed_runs;
        let font_runs = if font_runs
            .iter()
            .any(|run| self.fonts[run.font_id.0].composite.is_some())
        {
            composed_runs = self.split_composed_runs(text, font_runs);
            &composed_runs[..]
        } else {
            font_runs
        };
        if font_runs.is_empty() {
            return Ok(LineLayout {
                font_size,
                ..Default::default()
            });
        }
        // CSS `font-optical-sizing: auto` — the initial value, and what every
        // browser does — instantiates a variable font's `opsz` axis at the USED
        // font size. Nothing below is entered unless some font on this line
        // actually has that axis or is a weight instance, so a line of Segoe UI
        // or Consolas takes the exact code path it took before, allocating
        // nothing.
        let optical = font_runs.iter().any(|run| {
            let info = &self.fonts[run.font_id.0];
            info.has_optical_size || info.instanced
        });
        if optical {
            for run in font_runs {
                self.instance_optical_face(run.font_id, font_size.as_f32());
            }
        }
        unsafe {
            self.layout_line_scratch.clear();
            self.layout_line_scratch.extend(text.encode_utf16());
            let text_wide = &*self.layout_line_scratch;

            let mut utf8_offset = 0usize;
            let mut utf16_offset = 0u32;
            let text_layout = {
                let first_run = &font_runs[0];
                let font_info = &self.fonts[first_run.font_id.0];
                let collection = &font_info.font_collection;
                let format: IDWriteTextFormat1 = components
                    .factory
                    .CreateTextFormat(
                        &font_info.font_family_h,
                        collection,
                        font_info.font_face.GetWeight(),
                        font_info.font_face.GetStyle(),
                        font_info.font_face.GetStretch(),
                        font_size.as_f32(),
                        &components.locale,
                    )?
                    .cast()?;
                if let Some(ref fallbacks) = font_info.fallbacks {
                    format.SetFontFallback(fallbacks)?;
                }
                // The first run's axes go on the FORMAT, which is what the
                // whole layout inherits; every later run overrides them on its
                // own range below, because axis matching ignores the
                // per-range weight/style once axes are in play.
                if optical {
                    format
                        .cast::<IDWriteTextFormat3>()?
                        .SetFontAxisValues(&self.axes_for(first_run.font_id, font_size.as_f32()))?;
                }
                if let Some(tab_interval) = tab_interval {
                    format.SetIncrementalTabStop(tab_interval.as_f32())?;
                }

                let layout = components.factory.CreateTextLayout(
                    text_wide,
                    &format,
                    f32::INFINITY,
                    f32::INFINITY,
                )?;
                let current_text = &text[utf8_offset..(utf8_offset + first_run.len)];
                utf8_offset += first_run.len;
                let current_text_utf16_length = current_text.encode_utf16().count() as u32;
                let text_range = DWRITE_TEXT_RANGE {
                    startPosition: utf16_offset,
                    length: current_text_utf16_length,
                };
                layout.SetTypography(&font_info.features, text_range)?;
                utf16_offset += current_text_utf16_length;

                layout
            };

            let (ascent, descent) = {
                let mut first_metrics = [DWRITE_LINE_METRICS::default(); 4];
                let mut line_count = 0u32;
                text_layout.GetLineMetrics(Some(&mut first_metrics), &mut line_count)?;
                (
                    px(first_metrics[0].baseline),
                    px(first_metrics[0].height - first_metrics[0].baseline),
                )
            };
            let mut break_ligatures = true;
            // `font_size` is shadowed inside the loop by the ligature-breaking
            // `next_up()` variant; the axis values must use the line's own.
            let line_font_size = font_size.as_f32();
            for run in &font_runs[1..] {
                let font_info = &self.fonts[run.font_id.0];
                let current_text = &text[utf8_offset..(utf8_offset + run.len)];
                utf8_offset += run.len;
                let current_text_utf16_length = current_text.encode_utf16().count() as u32;

                let collection = &font_info.font_collection;
                let text_range = DWRITE_TEXT_RANGE {
                    startPosition: utf16_offset,
                    length: current_text_utf16_length,
                };
                utf16_offset += current_text_utf16_length;
                text_layout.SetFontCollection(collection, text_range)?;
                text_layout.SetFontFamilyName(&font_info.font_family_h, text_range)?;
                let font_size = if break_ligatures {
                    font_size.as_f32().next_up()
                } else {
                    font_size.as_f32()
                };
                text_layout.SetFontSize(font_size, text_range)?;
                text_layout.SetFontStyle(font_info.font_face.GetStyle(), text_range)?;
                text_layout.SetFontWeight(font_info.font_face.GetWeight(), text_range)?;
                text_layout.SetFontStretch(font_info.font_face.GetStretch(), text_range)?;
                text_layout.SetTypography(&font_info.features, text_range)?;
                // …and once axes are in play, the two calls above are INERT:
                // axis matching stops consulting a range's weight and style, so
                // this run would silently shape at the FIRST run's weight. It
                // is exactly the failure a bold `<span>` inside a regular
                // heading shows, and the reason the axis set has to be restated
                // per range rather than only on the format.
                if optical {
                    text_layout
                        .cast::<IDWriteTextLayout4>()?
                        .SetFontAxisValues(
                            // The line's own size, not the ligature-breaking
                            // `next_up()` above: the rasteriser is keyed on the
                            // former, and layout and raster must agree on `opsz`.
                            &self.axes_for(run.font_id, line_font_size),
                            text_range,
                        )?;
                }

                break_ligatures = !break_ligatures;
            }

            self.index_converter.reset(text);
            self.run_order_scratch.clear();
            let mut renderer_context = RendererContext {
                text_system: self,
                components,
                runs: Vec::new(),
                runs_in_visual_order: true,
                layout: &text_layout,
                width: 0.0,
            };
            text_layout.Draw(
                Some((&raw mut renderer_context).cast::<c_void>().cast_const()),
                &components.text_renderer.0,
                0.0,
                0.0,
            )?;
            let width = px(renderer_context.width);
            let runs = renderer_context.finish_runs();

            Ok(LineLayout {
                font_size,
                width,
                ascent,
                descent,
                runs,
                len: text.len(),
            })
        }
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        unsafe {
            let font_info = &self.fonts[font_id.0];
            let mut metrics = std::mem::zeroed();
            font_info.font_face.GetMetrics(&mut metrics);

            FontMetrics {
                units_per_em: metrics.Base.designUnitsPerEm as _,
                ascent: metrics.Base.ascent as _,
                descent: -(metrics.Base.descent as f32),
                line_gap: metrics.Base.lineGap as _,
                underline_position: metrics.Base.underlinePosition as _,
                underline_thickness: metrics.Base.underlineThickness as _,
                cap_height: metrics.Base.capHeight as _,
                x_height: metrics.Base.xHeight as _,
                bounding_box: Bounds {
                    origin: Point {
                        x: metrics.glyphBoxLeft as _,
                        y: metrics.glyphBoxBottom as _,
                    },
                    size: Size {
                        width: (metrics.glyphBoxRight - metrics.glyphBoxLeft) as _,
                        height: (metrics.glyphBoxTop - metrics.glyphBoxBottom) as _,
                    },
                },
            }
        }
    }

    /// DirectWrite's design metrics are OS/2's Windows ascent and descent for a face without
    /// USE_TYPO_METRICS; `hhea`'s, when they differ from those.
    fn line_metrics(&self, font_id: FontId) -> Option<(f32, f32)> {
        let face = &self.fonts[font_id.0].font_face;
        let use_typo = font_table(face, *b"OS/2", |os2| {
            os2.get(62..64)
                .map(|b| u16::from_be_bytes([b[0], b[1]]) & 0x80 != 0)
        })??;
        if use_typo {
            return None;
        }
        let (ascent, descent) = font_table(face, *b"hhea", |hhea| {
            let at = |i: usize| hhea.get(i..i + 2).map(|b| i16::from_be_bytes([b[0], b[1]]));
            Some((at(4)? as f32, at(6)? as f32))
        })??;
        let metrics = self.font_metrics(font_id);
        (ascent != metrics.ascent || descent != metrics.descent).then_some((ascent, descent))
    }

    /// The face the LINE was measured with. `layout_line` instanced it at
    /// `opsz = used size` and filed it in `optical_faces`; without this the
    /// glyph would be drawn from the font's default optical size while being
    /// positioned by advances taken from another one — right spacing, wrong
    /// outlines. Keyed by the logical font size, as layout knows it.
    fn shaping_face(&self, params: &RenderGlyphParams) -> &IDWriteFontFace3 {
        match self
            .optical_faces
            .get(&(params.font_id, params.font_size.as_f32().to_bits()))
        {
            Some(face) => face,
            None => &self.fonts[params.font_id.0].font_face,
        }
    }

    fn with_glyph_run<R>(
        &self,
        params: &RenderGlyphParams,
        f: impl FnOnce(&DWRITE_GLYPH_RUN, Vector2) -> R,
    ) -> R {
        let run_face: &IDWriteFontFace = self.shaping_face(params);
        let glyph_id = [params.glyph_id.0 as u16];
        let advance = [0.0];
        let offset = [DWRITE_GLYPH_OFFSET::default()];
        let glyph_run = DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(unsafe { std::ptr::read(run_face) })),
            fontEmSize: params.font_size.as_f32() * params.scale_factor,
            glyphCount: 1,
            glyphIndices: glyph_id.as_ptr(),
            glyphAdvances: advance.as_ptr(),
            glyphOffsets: offset.as_ptr(),
            isSideways: BOOL(0),
            bidiLevel: 0,
        };
        let offset = gpui::subpixel_variant_offset(params.subpixel_variant);
        let baseline_origin = Vector2::new(offset.x, offset.y);
        f(&glyph_run, baseline_origin)
    }

    fn rendering_mode(
        &self,
        params: &RenderGlyphParams,
    ) -> Result<(DWRITE_RENDERING_MODE1, DWRITE_GRID_FIT_MODE)> {
        let shaping_face = self.shaping_face(params);
        let mut rendering_mode = DWRITE_RENDERING_MODE1::default();
        let mut grid_fit_mode = DWRITE_GRID_FIT_MODE::default();
        unsafe {
            shaping_face.GetRecommendedRenderingMode(
                params.font_size.as_f32() * params.scale_factor,
                96.0,
                96.0,
                None,
                false,
                DWRITE_OUTLINE_THRESHOLD_ANTIALIASED,
                DWRITE_MEASURING_MODE_NATURAL,
                None,
                &mut rendering_mode,
                &mut grid_fit_mode,
            )?;
        }
        if gpui::text_experiment().log {
            log::info!(
                "SK_TEXT_EXPERIMENT: font {} at {} ppem: rendering mode {}, grid fit {}",
                params.font_id.0,
                params.font_size.as_f32() * params.scale_factor,
                rendering_mode.0,
                grid_fit_mode.0
            );
        }
        // We rasterize into bitmaps, which outline rendering can't produce.
        let rendering_mode = match rendering_mode {
            DWRITE_RENDERING_MODE1_OUTLINE => DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC,
            mode => mode,
        };
        Ok((rendering_mode, grid_fit_mode))
    }

    fn glyph_analysis(
        &self,
        components: &DirectWriteComponents,
        params: &RenderGlyphParams,
    ) -> Result<IDWriteGlyphRunAnalysis> {
        let (rendering_mode, grid_fit_mode) = self.rendering_mode(params)?;
        let antialias_mode = if params.subpixel_rendering {
            DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE
        } else {
            DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE
        };
        self.with_glyph_run(params, |glyph_run, origin| unsafe {
            Ok(components.factory.CreateGlyphRunAnalysis(
                glyph_run,
                None,
                rendering_mode,
                DWRITE_MEASURING_MODE_NATURAL,
                grid_fit_mode,
                antialias_mode,
                origin.X,
                origin.Y,
            )?)
        })
    }

    fn color_layers(
        &self,
        components: &DirectWriteComponents,
        params: &RenderGlyphParams,
    ) -> Result<Vec<ColorLayer>> {
        let (rendering_mode, grid_fit_mode) = self.rendering_mode(params)?;
        self.with_glyph_run(params, |glyph_run, origin| {
            // todo: support formats other than COLR
            let color_runs = match unsafe {
                components.factory.TranslateColorGlyphRun(
                    origin,
                    glyph_run,
                    None,
                    DWRITE_GLYPH_IMAGE_FORMATS_COLR,
                    DWRITE_MEASURING_MODE_NATURAL,
                    None,
                    0,
                )
            } {
                Ok(color_runs) => color_runs,
                Err(error) if error.code() == DWRITE_E_NOCOLOR => return Ok(Vec::new()),
                Err(error) => return Err(error.into()),
            };
            let mut layers = Vec::new();
            while unsafe { color_runs.MoveNext() }?.as_bool() {
                let color_run = unsafe { &*color_runs.GetCurrentRun()? };
                let image_format =
                    color_run.glyphImageFormat & !DWRITE_GLYPH_IMAGE_FORMATS_TRUETYPE;
                if image_format != DWRITE_GLYPH_IMAGE_FORMATS_COLR {
                    continue;
                }
                let analysis = unsafe {
                    components.factory.CreateGlyphRunAnalysis(
                        &color_run.Base.glyphRun,
                        None,
                        rendering_mode,
                        DWRITE_MEASURING_MODE_NATURAL,
                        grid_fit_mode,
                        DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                        color_run.Base.baselineOriginX,
                        color_run.Base.baselineOriginY,
                    )?
                };
                let color = color_run.Base.runColor;
                layers.push(ColorLayer {
                    color: Rgba {
                        r: color.r,
                        g: color.g,
                        b: color.b,
                        a: color.a,
                    },
                    analysis,
                });
            }
            Ok(layers)
        })
    }

    fn raster_bounds(
        &self,
        components: &DirectWriteComponents,
        params: &RenderGlyphParams,
    ) -> Result<Bounds<DevicePixels>> {
        if crate::skathi_raster::enabled() && !params.is_emoji {
            return crate::skathi_raster::raster_bounds(self.shaping_face(params), params);
        }
        let color_layers = if params.is_emoji {
            self.color_layers(components, params)
                .context("Failed to measure color glyph layers")
                .log_err()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let analyses: SmallVec<[IDWriteGlyphRunAnalysis; 1]> = if color_layers.is_empty() {
            let glyph_analysis = self.glyph_analysis(components, params)?;
            // vue-native fork: kept for `rasterize_monochrome`, which an atlas
            // miss calls next on this thread with the same params.
            LAST_ANALYSIS.with(|last| {
                *last.borrow_mut() = Some((params.clone(), glyph_analysis.clone()));
            });
            smallvec::smallvec![glyph_analysis]
        } else {
            color_layers
                .into_iter()
                .map(|layer| layer.analysis)
                .collect()
        };
        let texture_type = if params.subpixel_rendering {
            DWRITE_TEXTURE_CLEARTYPE_3x1
        } else {
            DWRITE_TEXTURE_ALIASED_1x1
        };

        let mut union: Option<Bounds<DevicePixels>> = None;
        for analysis in analyses {
            let rect = unsafe { analysis.GetAlphaTextureBounds(texture_type)? };
            let bounds = Bounds::from_corners(
                point(rect.left.into(), rect.top.into()),
                point(rect.right.into(), rect.bottom.into()),
            );
            if !bounds.is_empty() {
                union = Some(union.map_or(bounds, |union| union.union(&bounds)));
            }
        }
        Ok(union.unwrap_or_default())
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        let font_info = &self.fonts[font_id.0];
        let codepoints = ch as u32;
        let mut glyph_indices = 0u16;
        unsafe {
            font_info
                .font_face
                .GetGlyphIndices(&raw const codepoints, 1, &raw mut glyph_indices)
                .log_err()
        }
        .map(|_| GlyphId(glyph_indices as u32))
    }

    fn rasterize_glyph(
        &self,
        components: &DirectWriteComponents,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        if glyph_bounds.size.width.0 == 0 || glyph_bounds.size.height.0 == 0 {
            anyhow::bail!("glyph bounds are empty");
        }
        if crate::skathi_raster::enabled() && !params.is_emoji {
            let face = self.shaping_face(params);
            let mask = crate::skathi_raster::rasterize(face, params, glyph_bounds)?;
            return Ok((glyph_bounds.size, mask));
        }

        let bitmap_data = if params.is_emoji {
            if let Ok(color) = self.rasterize_color(components, params, glyph_bounds) {
                color
            } else {
                let monochrome = self.rasterize_monochrome(components, params, glyph_bounds)?;
                monochrome
                    .into_iter()
                    .flat_map(|pixel| [0, 0, 0, pixel])
                    .collect::<Vec<_>>()
            }
        } else {
            self.rasterize_monochrome(components, params, glyph_bounds)?
        };

        Ok((glyph_bounds.size, bitmap_data))
    }

    fn rasterize_monochrome(
        &self,
        components: &DirectWriteComponents,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<Vec<u8>> {
        let cached = LAST_ANALYSIS.with(|last| {
            let mut last = last.borrow_mut();
            match last.take() {
                Some((cached, analysis)) if cached == *params => Some(analysis),
                other => {
                    *last = other;
                    None
                }
            }
        });
        let glyph_analysis = match cached {
            Some(analysis) => analysis,
            None => self.glyph_analysis(components, params)?,
        };
        if !params.subpixel_rendering {
            let mut bitmap_data =
                vec![0u8; glyph_bounds.size.width.0 as usize * glyph_bounds.size.height.0 as usize];
            unsafe {
                glyph_analysis.CreateAlphaTexture(
                    DWRITE_TEXTURE_ALIASED_1x1,
                    &RECT {
                        left: glyph_bounds.origin.x.0,
                        top: glyph_bounds.origin.y.0,
                        right: glyph_bounds.size.width.0 + glyph_bounds.origin.x.0,
                        bottom: glyph_bounds.size.height.0 + glyph_bounds.origin.y.0,
                    },
                    &mut bitmap_data,
                )?;
            }

            return Ok(bitmap_data);
        }

        let width = glyph_bounds.size.width.0 as usize;
        let height = glyph_bounds.size.height.0 as usize;
        let pixel_count = width * height;

        let mut bitmap_data = vec![0u8; pixel_count * 4];

        unsafe {
            glyph_analysis.CreateAlphaTexture(
                DWRITE_TEXTURE_CLEARTYPE_3x1,
                &RECT {
                    left: glyph_bounds.origin.x.0,
                    top: glyph_bounds.origin.y.0,
                    right: glyph_bounds.size.width.0 + glyph_bounds.origin.x.0,
                    bottom: glyph_bounds.size.height.0 + glyph_bounds.origin.y.0,
                },
                &mut bitmap_data[..pixel_count * 3],
            )?;
        }

        // The output buffer expects RGBA data, so pad the alpha channel with zeros.
        for pixel_ix in (0..pixel_count).rev() {
            let src = pixel_ix * 3;
            let dst = pixel_ix * 4;
            (
                bitmap_data[dst],
                bitmap_data[dst + 1],
                bitmap_data[dst + 2],
                bitmap_data[dst + 3],
            ) = (
                bitmap_data[src],
                bitmap_data[src + 1],
                bitmap_data[src + 2],
                0,
            );
        }

        Ok(bitmap_data)
    }

    fn rasterize_color(
        &self,
        components: &DirectWriteComponents,
        params: &RenderGlyphParams,
        glyph_bounds: Bounds<DevicePixels>,
    ) -> Result<Vec<u8>> {
        let layers = self.color_layers(components, params)?;
        anyhow::ensure!(!layers.is_empty(), "the glyph has no color layers");
        let mut bitmap = ColorGlyphBitmap::new(glyph_bounds.size);
        let rendering_params = system_font_rendering_params();
        let mut coverage = Vec::new();
        for layer in layers {
            let layer_bounds = unsafe {
                layer
                    .analysis
                    .GetAlphaTextureBounds(DWRITE_TEXTURE_ALIASED_1x1)?
            };
            let layer_size = size(
                layer_bounds.right - layer_bounds.left,
                layer_bounds.bottom - layer_bounds.top,
            );
            if layer_size.width <= 0 || layer_size.height <= 0 {
                continue;
            }
            coverage.clear();
            coverage.resize((layer_size.width * layer_size.height) as usize, 0);
            unsafe {
                layer.analysis.CreateAlphaTexture(
                    DWRITE_TEXTURE_ALIASED_1x1,
                    &layer_bounds,
                    &mut coverage,
                )?
            };
            bitmap.composite(
                layer.color,
                bounds(
                    point(
                        layer_bounds.left - glyph_bounds.origin.x.0,
                        layer_bounds.top - glyph_bounds.origin.y.0,
                    ),
                    layer_size,
                ),
                &coverage,
                rendering_params,
            );
        }
        Ok(bitmap.into_straight_bgra())
    }

    fn get_typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        unsafe {
            let font = &self.fonts[font_id.0].font_face;
            let glyph_indices = [glyph_id.0 as u16];
            let mut metrics = [DWRITE_GLYPH_METRICS::default()];
            font.GetDesignGlyphMetrics(glyph_indices.as_ptr(), 1, metrics.as_mut_ptr(), false)?;

            let metrics = &metrics[0];
            let advance_width = metrics.advanceWidth as i32;
            let advance_height = metrics.advanceHeight as i32;
            let left_side_bearing = metrics.leftSideBearing;
            let right_side_bearing = metrics.rightSideBearing;
            let top_side_bearing = metrics.topSideBearing;
            let bottom_side_bearing = metrics.bottomSideBearing;
            let vertical_origin_y = metrics.verticalOriginY;

            let y_offset = vertical_origin_y + bottom_side_bearing - advance_height;
            let width = advance_width - (left_side_bearing + right_side_bearing);
            let height = advance_height - (top_side_bearing + bottom_side_bearing);

            Ok(Bounds {
                origin: Point {
                    x: left_side_bearing as f32,
                    y: y_offset as f32,
                },
                size: Size {
                    width: width as f32,
                    height: height as f32,
                },
            })
        }
    }

    fn get_advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        unsafe {
            let font = &self.fonts[font_id.0].font_face;
            let glyph_indices = [glyph_id.0 as u16];
            let mut metrics = [DWRITE_GLYPH_METRICS::default()];
            font.GetDesignGlyphMetrics(glyph_indices.as_ptr(), 1, metrics.as_mut_ptr(), false)?;

            let metrics = &metrics[0];

            Ok(Size {
                width: metrics.advanceWidth as f32,
                height: 0.0,
            })
        }
    }

    fn all_font_names(&self, components: &DirectWriteComponents) -> Vec<String> {
        let mut result =
            get_font_names_from_collection(&self.system_font_collection, &components.locale);
        result.extend(get_font_names_from_collection(
            &self.custom_font_collection,
            &components.locale,
        ));
        result
    }
}

struct ColorLayer {
    color: Rgba,
    analysis: IDWriteGlyphRunAnalysis,
}

struct ColorGlyphBitmap {
    width: usize,
    height: usize,
    blue: Vec<f32>,
    green: Vec<f32>,
    red: Vec<f32>,
    alpha: Vec<f32>,
}

impl ColorGlyphBitmap {
    fn new(size: Size<DevicePixels>) -> Self {
        let width = size.width.0.max(0) as usize;
        let height = size.height.0.max(0) as usize;
        let len = width * height;
        Self {
            width,
            height,
            blue: vec![0.0; len],
            green: vec![0.0; len],
            red: vec![0.0; len],
            alpha: vec![0.0; len],
        }
    }

    fn composite(
        &mut self,
        color: Rgba,
        bounds: Bounds<i32>,
        coverage: &[u8],
        rendering_params: &FontRenderingParams,
    ) {
        let FontRenderingParams {
            gamma_ratios,
            grayscale_enhanced_contrast,
            ..
        } = *rendering_params;
        let Rgba {
            r: red,
            g: green,
            b: blue,
            a: color_alpha,
        } = color;
        let brightness = color_brightness([red, green, blue]);
        let contrast = light_on_dark_contrast(grayscale_enhanced_contrast, brightness);

        let width = self.width as i32;
        let height = self.height as i32;
        let left = bounds.origin.x.clamp(0, width);
        let right = (bounds.origin.x + bounds.size.width).clamp(left, width);
        let top = bounds.origin.y.clamp(0, height);
        let bottom = (bounds.origin.y + bounds.size.height).clamp(top, height);
        let len = (right - left) as usize;
        let skipped_columns = (left - bounds.origin.x) as usize;
        for y in top..bottom {
            let coverage_start =
                (y - bounds.origin.y) as usize * bounds.size.width as usize + skipped_columns;
            let pixel_start = y as usize * self.width + left as usize;
            let pixels = pixel_start..pixel_start + len;
            // Equal-length slices let the compiler drop the bounds checks in the loop below.
            let (
                Some(coverage_row),
                Some(blue_row),
                Some(green_row),
                Some(red_row),
                Some(alpha_row),
            ) = (
                coverage.get(coverage_start..coverage_start + len),
                self.blue.get_mut(pixels.clone()),
                self.green.get_mut(pixels.clone()),
                self.red.get_mut(pixels.clone()),
                self.alpha.get_mut(pixels),
            )
            else {
                log::error!("color glyph layer coverage is smaller than its bounds");
                return;
            };
            for index in 0..len {
                let corrected = apply_alpha_correction(
                    enhance_contrast(coverage_row[index] as f32 / 255.0, contrast),
                    brightness,
                    gamma_ratios,
                );
                let alpha = (corrected * color_alpha).clamp(0.0, 1.0);
                let remaining = 1.0 - alpha;
                blue_row[index] = blue * alpha + blue_row[index] * remaining;
                green_row[index] = green * alpha + green_row[index] * remaining;
                red_row[index] = red * alpha + red_row[index] * remaining;
                alpha_row[index] = alpha + alpha_row[index] * remaining;
            }
        }
    }

    fn into_straight_bgra(self) -> Vec<u8> {
        let len = self.alpha.len();
        let mut bytes = vec![0u8; len * 4];
        let (blue, green, red, alpha) = (
            &self.blue[..len],
            &self.green[..len],
            &self.red[..len],
            &self.alpha[..len],
        );
        for (index, pixel) in bytes.chunks_exact_mut(4).enumerate() {
            let pixel_alpha = alpha[index].clamp(0.0, 1.0);
            let unpremultiply = if pixel_alpha > 0.0 {
                1.0 / pixel_alpha
            } else {
                0.0
            };
            pixel[0] = to_unorm8(blue[index] * unpremultiply);
            pixel[1] = to_unorm8(green[index] * unpremultiply);
            pixel[2] = to_unorm8(red[index] * unpremultiply);
            pixel[3] = to_unorm8(pixel_alpha);
        }
        bytes
    }
}

fn to_unorm8(value: f32) -> u8 {
    // Not `round()`, since SSE2 has no rounding instruction.
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

// These mirror the functions of the same names in `gpui_renderer_d3d11`'s `shaders.hlsl`.

fn color_brightness([red, green, blue]: [f32; 3]) -> f32 {
    red * 0.30 + green * 0.59 + blue * 0.11
}

fn light_on_dark_contrast(enhanced_contrast: f32, brightness: f32) -> f32 {
    enhanced_contrast * (4.0 * (0.75 - brightness)).clamp(0.0, 1.0)
}

fn enhance_contrast(alpha: f32, contrast: f32) -> f32 {
    alpha * (contrast + 1.0) / (alpha * contrast + 1.0)
}

fn apply_alpha_correction(alpha: f32, brightness: f32, gamma_ratios: [f32; 4]) -> f32 {
    let brightness_adjustment = gamma_ratios[0] * brightness + gamma_ratios[1];
    let correction =
        brightness_adjustment * alpha + (gamma_ratios[2] * brightness + gamma_ratios[3]);
    alpha + alpha * (1.0 - alpha) * correction
}

struct TextRendererWrapper(IDWriteTextRenderer);

impl TextRendererWrapper {
    fn new(locale_str: HSTRING) -> Self {
        let inner = TextRenderer::new(locale_str);
        TextRendererWrapper(inner.into())
    }
}

#[implement(IDWriteTextRenderer)]
struct TextRenderer {
    locale: HSTRING,
}

impl TextRenderer {
    fn new(locale: HSTRING) -> Self {
        TextRenderer { locale }
    }
}

struct RendererContext<'t, 'a, 'b> {
    text_system: &'t mut DirectWriteState,
    components: &'a DirectWriteComponents,
    runs: Vec<ShapedRun>,
    runs_in_visual_order: bool,
    layout: &'b IDWriteTextLayout,
    width: f32,
}

impl RendererContext<'_, '_, '_> {
    fn push_run(&mut self, left: f32, run: ShapedRun) {
        let order = &mut self.text_system.run_order_scratch;
        if order
            .last()
            .is_some_and(|(previous_left, _)| previous_left.total_cmp(&left).is_gt())
        {
            self.runs_in_visual_order = false;
        }
        order.push((left, self.runs.len()));
        self.runs.push(run);
    }

    fn finish_runs(mut self) -> Vec<ShapedRun> {
        if self.runs_in_visual_order {
            return self.runs;
        }

        // A style boundary can split an RTL span into callbacks delivered rightmost first.
        let order = &mut self.text_system.run_order_scratch;
        order.sort_unstable_by(|(left_a, source_a), (left_b, source_b)| {
            left_a
                .total_cmp(left_b)
                .then_with(|| source_a.cmp(source_b))
        });
        // Each entry names the source for that destination. Follow each cycle in place,
        // marking destinations as fixed so later iterations skip them.
        for start in 0..order.len() {
            let mut destination = start;
            loop {
                let source = std::mem::replace(&mut order[destination].1, destination);
                if source == start {
                    break;
                }
                self.runs.swap(destination, source);
                destination = source;
            }
        }
        self.runs
    }
}

#[allow(non_snake_case)]
impl IDWritePixelSnapping_Impl for TextRenderer_Impl {
    fn IsPixelSnappingDisabled(
        &self,
        _clientdrawingcontext: *const ::core::ffi::c_void,
    ) -> windows::core::Result<BOOL> {
        Ok(BOOL(0))
    }

    fn GetCurrentTransform(
        &self,
        _clientdrawingcontext: *const ::core::ffi::c_void,
        transform: *mut DWRITE_MATRIX,
    ) -> windows::core::Result<()> {
        unsafe {
            *transform = DWRITE_MATRIX {
                m11: 1.0,
                m12: 0.0,
                m21: 0.0,
                m22: 1.0,
                dx: 0.0,
                dy: 0.0,
            };
        }
        Ok(())
    }

    fn GetPixelsPerDip(
        &self,
        _clientdrawingcontext: *const ::core::ffi::c_void,
    ) -> windows::core::Result<f32> {
        Ok(1.0)
    }
}

#[allow(non_snake_case)]
impl IDWriteTextRenderer_Impl for TextRenderer_Impl {
    fn DrawGlyphRun(
        &self,
        clientdrawingcontext: *const ::core::ffi::c_void,
        baselineoriginx: f32,
        _baselineoriginy: f32,
        _measuringmode: DWRITE_MEASURING_MODE,
        glyphrun: *const DWRITE_GLYPH_RUN,
        glyphrundescription: *const DWRITE_GLYPH_RUN_DESCRIPTION,
        _clientdrawingeffect: windows::core::Ref<windows::core::IUnknown>,
    ) -> windows::core::Result<()> {
        let glyphrun = unsafe { &*glyphrun };
        let glyph_count = glyphrun.glyphCount as usize;
        let desc = unsafe { &*glyphrundescription };
        let text = match glyph_count {
            0 => Some(unsafe {
                slice_from_nullable(
                    desc.string.as_ptr(),
                    desc.stringLength as usize,
                    "DirectWrite returned a null run string",
                )?
            }),
            _ => None,
        };
        let context = unsafe { &mut *(clientdrawingcontext.cast::<RendererContext>().cast_mut()) };
        let Some(font_face) = glyphrun.fontFace.as_ref() else {
            return Ok(());
        };
        // This `cast()` action here should never fail since we are running on Win10+, and
        // `IDWriteFontFace3` requires Win10
        let Ok(font_face) = &font_face.cast::<IDWriteFontFace3>() else {
            return Err(Error::new(
                DWRITE_E_UNSUPPORTEDOPERATION,
                "Failed to cast font face",
            ));
        };

        let font_face_key = font_face.cast::<IUnknown>().unwrap().as_raw().addr();
        let font_id = context
            .text_system
            .font_info_cache
            .get(&font_face_key)
            .copied()
            // in some circumstances, we might be getting served a FontFace that we did not create ourselves
            // so create a new font from it and cache it accordingly. The usual culprit here seems to be Segoe UI Symbol
            .map_or_else(
                || {
                    let font = font_face_to_font(font_face, &self.locale)
                        .ok_or_else(|| Error::new(DWRITE_E_NOFONT, "Failed to create font"))?;
                    let font_id = match context.text_system.font_to_font_id.get(&font) {
                        Some(&font_id) => font_id,
                        None => context
                            .text_system
                            .select_and_cache_font(context.components, &font)
                            .ok_or_else(|| Error::new(DWRITE_E_NOFONT, "Failed to create font"))?,
                    };
                    // vue-native fork: the family, weight and style name a
                    // face, not THIS face. When a family holds two files of
                    // the same weight and style (one family's `unicode-range`
                    // subsets, registered under one name), they resolve to
                    // the first, and this run's glyph ids were then drawn
                    // with the other file's outlines: letter-shaped garbage
                    // of the right width. A face that is not the one drawn
                    // with is a font of its own.
                    let font_id = if unsafe {
                        same_face(&context.text_system.fonts[font_id.0].font_face, font_face)
                    } {
                        font_id
                    } else {
                        context
                            .text_system
                            .font_for_face(context.components, font_face, &self.locale)
                            .ok_or_else(|| Error::new(DWRITE_E_NOFONT, "Failed to create font"))?
                    };
                    context
                        .text_system
                        .font_info_cache
                        .insert(font_face_key, font_id);
                    windows::core::Result::Ok(font_id)
                },
                Ok,
            )?;

        if let Some(text) = text {
            // Tabs have layout advances but no glyph advances. Keep invisible
            // glyphs so LineLayout can map their byte indices to caret positions.
            let mut glyphs = ShapedGlyphs::default();
            let mut run_left = f32::INFINITY;
            for (offset, &character) in text.iter().enumerate() {
                if character != u16::from(b'\t') {
                    continue;
                }
                let position = desc.textPosition + offset as u32;
                let mut x = 0.0;
                let mut y = 0.0;
                let mut metrics = DWRITE_HIT_TEST_METRICS::default();
                let mut space = 0;
                unsafe {
                    context.layout.HitTestTextPosition(
                        position,
                        false,
                        &mut x,
                        &mut y,
                        &mut metrics,
                    )?;
                    font_face.GetGlyphIndices(&u32::from(b' '), 1, &mut space)?;
                }
                glyphs.push(ShapedGlyph {
                    id: GlyphId(u32::from(space)),
                    position: point(px(metrics.left), px(0.0)),
                    index: context
                        .text_system
                        .index_converter
                        .utf8_ix_for_utf16_ix(position as usize),
                    is_emoji: false,
                });
                context.width = context.width.max(metrics.left + metrics.width);
                run_left = run_left.min(metrics.left);
            }
            if !glyphs.is_empty() {
                context.push_run(run_left, ShapedRun::new(font_id, glyphs));
            }
        } else {
            let color_font = unsafe { font_face.IsColorFont().as_bool() };

            let glyph_ids = unsafe {
                slice_from_nullable(
                    glyphrun.glyphIndices,
                    glyph_count,
                    "DirectWrite returned a null glyph indices array",
                )?
            };
            let glyph_advances = unsafe {
                slice_from_nullable(
                    glyphrun.glyphAdvances,
                    glyph_count,
                    "DirectWrite returned a null glyph advances array",
                )?
            };
            let glyph_offsets = unsafe {
                slice_from_nullable(
                    glyphrun.glyphOffsets,
                    glyph_count,
                    "DirectWrite returned a null glyph offsets array",
                )?
            };
            let cluster_map = unsafe {
                slice_from_nullable(
                    desc.clusterMap,
                    desc.stringLength as usize,
                    "DirectWrite returned a null cluster map",
                )?
            };

            let glyph_utf16_starts = glyph_utf16_start_indices(
                cluster_map,
                glyph_count,
                &mut context.text_system.glyph_utf16_starts_scratch,
            );
            // At odd bidi levels the glyphs extend leftwards from the baseline origin.
            let is_rtl = glyphrun.bidiLevel % 2 == 1;
            let mut advance = 0.0;
            let glyphs = glyph_ids.iter().enumerate().map(|(glyph_idx, glyph_id)| {
                let id = GlyphId(*glyph_id as u32);
                let is_emoji =
                    color_font && is_color_glyph(font_face, id, &context.components.factory);
                let glyph_advance = glyph_advances[glyph_idx];
                let offset = glyph_offsets[glyph_idx];
                let x = if is_rtl {
                    baselineoriginx - advance - glyph_advance - offset.advanceOffset
                } else {
                    baselineoriginx + advance + offset.advanceOffset
                };
                let utf16_idx = desc.textPosition as usize + glyph_utf16_starts[glyph_idx];
                advance += glyph_advance;
                ShapedGlyph {
                    id,
                    position: point(px(x), px(-offset.ascenderOffset)),
                    index: context
                        .text_system
                        .index_converter
                        .utf8_ix_for_utf16_ix(utf16_idx),
                    is_emoji,
                }
            });
            let glyphs = if is_rtl {
                let mut glyphs: Vec<_> = glyphs.collect();
                glyphs.sort_by(|a, b| {
                    a.position
                        .x
                        .partial_cmp(&b.position.x)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                ShapedGlyphs::from_vec(glyphs)
            } else {
                glyphs.collect()
            };
            let (left, right) = if is_rtl {
                (baselineoriginx - advance, baselineoriginx)
            } else {
                (baselineoriginx, baselineoriginx + advance)
            };
            context.width = context.width.max(right);
            context.push_run(left, ShapedRun::new(font_id, glyphs));
        }
        Ok(())
    }

    fn DrawUnderline(
        &self,
        _clientdrawingcontext: *const ::core::ffi::c_void,
        _baselineoriginx: f32,
        _baselineoriginy: f32,
        _underline: *const DWRITE_UNDERLINE,
        _clientdrawingeffect: windows::core::Ref<windows::core::IUnknown>,
    ) -> windows::core::Result<()> {
        Err(windows::core::Error::new(
            E_NOTIMPL,
            "DrawUnderline unimplemented",
        ))
    }

    fn DrawStrikethrough(
        &self,
        _clientdrawingcontext: *const ::core::ffi::c_void,
        _baselineoriginx: f32,
        _baselineoriginy: f32,
        _strikethrough: *const DWRITE_STRIKETHROUGH,
        _clientdrawingeffect: windows::core::Ref<windows::core::IUnknown>,
    ) -> windows::core::Result<()> {
        Err(windows::core::Error::new(
            E_NOTIMPL,
            "DrawStrikethrough unimplemented",
        ))
    }

    fn DrawInlineObject(
        &self,
        _clientdrawingcontext: *const ::core::ffi::c_void,
        _originx: f32,
        _originy: f32,
        _inlineobject: windows::core::Ref<IDWriteInlineObject>,
        _issideways: BOOL,
        _isrighttoleft: BOOL,
        _clientdrawingeffect: windows::core::Ref<windows::core::IUnknown>,
    ) -> windows::core::Result<()> {
        Err(windows::core::Error::new(
            E_NOTIMPL,
            "DrawInlineObject unimplemented",
        ))
    }
}

/// Interprets an optional DirectWrite array pointer as a slice, treating a
/// null pointer with a zero length as an empty slice. A null pointer with a
/// nonzero length fails with `null_error_message`.
///
/// # Safety
///
/// When `ptr` is non-null, the caller must guarantee that it points to a valid
/// array of at least `len` elements that outlives the returned slice.
unsafe fn slice_from_nullable<'a, T>(
    ptr: *const T,
    len: usize,
    null_error_message: &str,
) -> windows::core::Result<&'a [T]> {
    if ptr.is_null() {
        if len != 0 {
            return Err(Error::new(E_INVALIDARG, null_error_message));
        }
        Ok(&[])
    } else {
        Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
    }
}

/// Maps UTF-16 offsets to UTF-8 byte offsets in any order, since right-to-left
/// glyph runs visit their clusters in descending text order.
#[derive(Default)]
struct StringIndexConverter {
    /// Empty for ASCII text, where UTF-16 and UTF-8 offsets are equal.
    utf16_to_utf8: Vec<usize>,
    len: usize,
}

impl StringIndexConverter {
    fn reset(&mut self, text: &str) {
        self.len = text.len();
        self.utf16_to_utf8.clear();
        if text.is_ascii() {
            return;
        }
        self.utf16_to_utf8.push(0);
        for (utf8_ix, c) in text.char_indices() {
            self.utf16_to_utf8
                .extend(std::iter::repeat_n(utf8_ix + c.len_utf8(), c.len_utf16()));
        }
    }

    fn utf8_ix_for_utf16_ix(&self, utf16_ix: usize) -> usize {
        if self.utf16_to_utf8.is_empty() {
            return utf16_ix.min(self.len);
        }
        self.utf16_to_utf8
            .get(utf16_ix)
            .copied()
            .unwrap_or(self.len)
    }
}

/// Returns the UTF-16 offset, relative to the run, of the cluster each glyph
/// belongs to. Unlike walking the cluster map forwards, this also handles
/// right-to-left runs, where cluster glyph indices descend.
fn glyph_utf16_start_indices<'a>(
    cluster_map: &[u16],
    glyph_count: usize,
    glyph_utf16_starts: &'a mut Vec<usize>,
) -> &'a [usize] {
    glyph_utf16_starts.clear();
    glyph_utf16_starts.resize(glyph_count, usize::MAX);
    for (utf16_ix, &glyph_ix) in cluster_map.iter().enumerate() {
        if let Some(start) = glyph_utf16_starts.get_mut(glyph_ix as usize) {
            *start = (*start).min(utf16_ix);
        }
    }

    // Glyphs that don't start a cluster belong to the preceding glyph's cluster.
    let mut previous = 0;
    for start in glyph_utf16_starts.iter_mut() {
        if *start == usize::MAX {
            *start = previous;
        } else {
            previous = *start;
        }
    }
    glyph_utf16_starts
}

/// `base` with its optical size moved to `font_size` — the arithmetic behind
/// [`DirectWriteState::axes_for`], on its own so it can be tested without a
/// device.
///
/// Every other axis is carried through UNCHANGED, and that is the whole point:
/// setting axis values on a text format switches DirectWrite into axis
/// matching, which is all-or-nothing — the weight, stretch and style handed to
/// `CreateTextFormat` stop being consulted, and so does a later
/// `IDWriteTextLayout::SetFontWeight` on a range. Naming the selected face's
/// own `wght` alongside the corrected `opsz` asks axis matching for exactly the
/// font that was already chosen, which is why a bold heading stays bold.
fn axes_at_optical_size(
    base: &[DWRITE_FONT_AXIS_VALUE],
    has_optical_size: bool,
    font_size: f32,
) -> Vec<DWRITE_FONT_AXIS_VALUE> {
    let mut axes = base.to_vec();
    if !has_optical_size {
        return axes;
    }
    match axes
        .iter_mut()
        .find(|axis| axis.axisTag == DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE)
    {
        Some(axis) => axis.value = font_size,
        None => axes.push(DWRITE_FONT_AXIS_VALUE {
            axisTag: DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE,
            value: font_size,
        }),
    }
    axes
}

/// Reads a selected face's variation state: its own axis coordinates, the
/// resource it can be re-instanced from, and whether it has an `opsz` axis.
///
/// A face DirectWrite reports no axis values for — anything older than
/// `IDWriteFontFace5` — comes back empty, and every path below treats that as
/// "leave this font exactly as it was".
unsafe fn read_variations(
    font_face: &IDWriteFontFace3,
) -> (
    Vec<DWRITE_FONT_AXIS_VALUE>,
    Option<IDWriteFontResource>,
    bool,
) {
    let Ok(face) = font_face.cast::<IDWriteFontFace5>() else {
        return (Vec::new(), None, false);
    };
    unsafe {
        let count = face.GetFontAxisValueCount();
        let mut values = vec![DWRITE_FONT_AXIS_VALUE::default(); count as usize];
        if count == 0 || face.GetFontAxisValues(&mut values).log_err().is_none() {
            return (Vec::new(), None, false);
        }
        let resource = face.GetFontResource().log_err();
        // A STATIC face reports axis values too (synthesized from its weight,
        // width and slope), so the presence of coordinates says nothing. What
        // decides is whether the RESOURCE declares an `opsz` axis: only then
        // does moving it change anything, and only then is a font one CSS's
        // `font-optical-sizing: auto` has an opinion about.
        let has_optical_size = resource.as_ref().is_some_and(|resource| {
            let axes = resource.GetFontAxisCount();
            let mut ranges = vec![DWRITE_FONT_AXIS_RANGE::default(); axes as usize];
            resource.GetFontAxisRanges(&mut ranges).log_err().is_some()
                && ranges.iter().any(|range| {
                    range.axisTag == DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE
                        && range.minValue < range.maxValue
                })
        });
        (values, resource, has_optical_size)
    }
}

/// `face` instanced at the coordinates `font` asks of its resource's axes
/// ([`Font::variation_coordinates`]), with its axis values and whether it is a new instance. A
/// font set holds a variable font's named instances only, so anything between two of them
/// matched the nearer one.
unsafe fn at_axes(
    face: IDWriteFontFace3,
    values: Vec<DWRITE_FONT_AXIS_VALUE>,
    resource: Option<&IDWriteFontResource>,
    font: &Font,
) -> (IDWriteFontFace3, Vec<DWRITE_FONT_AXIS_VALUE>, bool) {
    let Some(resource) = resource else {
        return (face, values, false);
    };
    let axes = unsafe {
        let mut ranges =
            vec![DWRITE_FONT_AXIS_RANGE::default(); resource.GetFontAxisCount() as usize];
        if resource.GetFontAxisRanges(&mut ranges).log_err().is_none() {
            return (face, values, false);
        }
        let mut defaults = vec![DWRITE_FONT_AXIS_VALUE::default(); ranges.len()];
        let defaults_read = resource.GetDefaultFontAxisValues(&mut defaults).is_ok();
        ranges
            .iter()
            .filter(|range| range.minValue < range.maxValue)
            .map(|range| VariationAxis {
                tag: range.axisTag.0.swap_bytes(),
                min: range.minValue,
                default: defaults
                    .iter()
                    .find(|value| defaults_read && value.axisTag == range.axisTag)
                    .map_or(range.minValue, |value| value.value),
                max: range.maxValue,
            })
            .collect::<Vec<_>>()
    };
    let mut instanced = values.clone();
    let mut changed = false;
    for (tag, value) in font.variation_coordinates(&axes) {
        let tag = DWRITE_FONT_AXIS_TAG(tag.swap_bytes());
        match instanced.iter_mut().find(|axis| axis.axisTag == tag) {
            Some(axis) if (axis.value - value).abs() < 0.01 => {}
            Some(axis) => {
                axis.value = value;
                changed = true;
            }
            None => {
                instanced.push(DWRITE_FONT_AXIS_VALUE {
                    axisTag: tag,
                    value,
                });
                changed = true;
            }
        }
    }
    // A font that varies in weight or slant through an axis is not emboldened or obliqued again
    // by DirectWrite as well.
    let mut simulations = unsafe { face.GetSimulations() };
    if axes.iter().any(|axis| axis.tag == WGHT) {
        simulations.0 &= !DWRITE_FONT_SIMULATIONS_BOLD.0;
    }
    if axes.iter().any(|axis| axis.tag == ITAL || axis.tag == SLNT) {
        simulations.0 &= !DWRITE_FONT_SIMULATIONS_OBLIQUE.0;
    }
    if !changed && simulations == unsafe { face.GetSimulations() } {
        return (face, values, false);
    }
    match unsafe { resource.CreateFontFace(simulations, &instanced) }
        .and_then(|instance| instance.cast::<IDWriteFontFace3>())
        .log_err()
    {
        Some(instance) => (instance, instanced, true),
        None => (face, values, false),
    }
}

/// The DirectWrite stretch class nearest a CSS width percentage.
fn font_width_to_dwrite(width: FontWidth) -> DWRITE_FONT_STRETCH {
    const CLASSES: [f32; 9] = [50., 62.5, 75., 87.5, 100., 112.5, 125., 150., 200.];
    let nearest = CLASSES
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - width.0).abs().total_cmp(&(*b - width.0).abs()))
        .map_or(4, |(index, _)| index);
    DWRITE_FONT_STRETCH(nearest as i32 + 1)
}

fn font_style_to_dwrite(style: FontStyle) -> DWRITE_FONT_STYLE {
    match style {
        FontStyle::Normal => DWRITE_FONT_STYLE_NORMAL,
        FontStyle::Italic => DWRITE_FONT_STYLE_ITALIC,
        FontStyle::Oblique => DWRITE_FONT_STYLE_OBLIQUE,
    }
}

fn font_style_from_dwrite(value: DWRITE_FONT_STYLE) -> FontStyle {
    match value.0 {
        0 => FontStyle::Normal,
        1 => FontStyle::Italic,
        2 => FontStyle::Oblique,
        _ => unreachable!(),
    }
}

fn font_weight_to_dwrite(weight: FontWeight) -> DWRITE_FONT_WEIGHT {
    DWRITE_FONT_WEIGHT(weight.0 as i32)
}

fn font_weight_from_dwrite(value: DWRITE_FONT_WEIGHT) -> FontWeight {
    FontWeight(value.0 as f32)
}

fn get_font_names_from_collection(
    collection: &IDWriteFontCollection1,
    locale: &HSTRING,
) -> Vec<String> {
    unsafe {
        let mut result = Vec::new();
        let family_count = collection.GetFontFamilyCount();
        for index in 0..family_count {
            let Some(font_family) = collection.GetFontFamily(index).log_err() else {
                continue;
            };
            let Some(localized_family_name) = font_family.GetFamilyNames().log_err() else {
                continue;
            };
            let Some(family_name) = get_name(localized_family_name, locale).log_err() else {
                continue;
            };
            result.push(family_name);
        }

        result
    }
}

/// vue-native fork: are `a` and `b` the same face of the same file (glyph ids
/// of one mean the same glyphs in the other)? The same object, or equal face
/// references: file, index in it, and simulations.
unsafe fn same_face(a: &IDWriteFontFace3, b: &IDWriteFontFace3) -> bool {
    if a.as_raw() == b.as_raw() {
        return true;
    }
    match unsafe { (a.GetFontFaceReference(), b.GetFontFaceReference()) } {
        (Ok(a), Ok(b)) => unsafe { a.Equals(&b) }.as_bool(),
        _ => false,
    }
}

fn font_face_to_font(font_face: &IDWriteFontFace3, locale: &HSTRING) -> Option<Font> {
    let localized_family_name = unsafe { font_face.GetFamilyNames().log_err() }?;
    let family_name = get_name(localized_family_name, locale).log_err()?;
    let weight = unsafe { font_face.GetWeight() };
    let style = unsafe { font_face.GetStyle() };
    Some(Font {
        family: family_name.into(),
        features: FontFeatures::default(),
        weight: font_weight_from_dwrite(weight),
        style: font_style_from_dwrite(style),
        fallbacks: None,
        ..Default::default()
    })
}

// https://learn.microsoft.com/en-us/windows/win32/api/dwrite/ne-dwrite-dwrite_font_feature_tag
fn apply_font_features(
    direct_write_features: &IDWriteTypography,
    features: &FontFeatures,
) -> Result<()> {
    let tag_values = features.tag_value_list();

    // `SetTypography` REPLACES the default feature set for the range it covers,
    // which is why `liga`, `clig` and `calt` are re-added below even though
    // nothing asked for them. `kern` belongs in that list for exactly the same
    // reason and was missing, so an app that wrote ANY `font-feature-settings`
    // lost kerning as a side effect.
    //
    // An EMPTY typography replaces them too — the vue-native fork used to keep
    // an early return here on the belief that it did not, and zed#62338 removed
    // it. Measured on Windows 11 (IDWriteTextLayout, 48px, none / empty / these
    // four): Calibri 580.69 / 601.88 / 580.69 px and 4 / 0 / 4 ligature
    // clusters, Segoe UI 633.14 / 652.52 / 633.14 px (kerning gone), while
    // Arabic (Segoe UI) and Devanagari (Nirmala UI) are identical in all
    // three — the script-required features are not part of what this replaces.
    // So these four are exactly DirectWrite's defaults, and every run gets them.
    let mut feature_liga = make_direct_write_feature("liga", 1);
    let mut feature_clig = make_direct_write_feature("clig", 1);
    let mut feature_calt = make_direct_write_feature("calt", 1);
    let mut feature_kern = make_direct_write_feature("kern", 1);

    for (tag, value) in tag_values {
        if tag.as_str() == "liga" && *value == 0 {
            feature_liga.parameter = 0;
            continue;
        }
        if tag.as_str() == "clig" && *value == 0 {
            feature_clig.parameter = 0;
            continue;
        }
        if tag.as_str() == "calt" && *value == 0 {
            feature_calt.parameter = 0;
            continue;
        }
        if tag.as_str() == "kern" && *value == 0 {
            feature_kern.parameter = 0;
            continue;
        }

        unsafe {
            direct_write_features.AddFontFeature(make_direct_write_feature(tag, *value))?;
        }
    }
    unsafe {
        direct_write_features.AddFontFeature(feature_liga)?;
        direct_write_features.AddFontFeature(feature_clig)?;
        direct_write_features.AddFontFeature(feature_calt)?;
        direct_write_features.AddFontFeature(feature_kern)?;
    }

    Ok(())
}

#[inline]
const fn make_direct_write_feature(feature_name: &str, parameter: u32) -> DWRITE_FONT_FEATURE {
    let tag = make_direct_write_tag(feature_name);
    DWRITE_FONT_FEATURE {
        nameTag: tag,
        parameter,
    }
}

#[inline]
const fn make_open_type_tag(tag_name: &str) -> u32 {
    let bytes = tag_name.as_bytes();
    debug_assert!(bytes.len() == 4);
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[inline]
const fn make_direct_write_tag(tag_name: &str) -> DWRITE_FONT_FEATURE_TAG {
    DWRITE_FONT_FEATURE_TAG(make_open_type_tag(tag_name))
}

#[inline]
fn get_name(string: IDWriteLocalizedStrings, locale: &HSTRING) -> Result<String> {
    let mut locale_name_index = 0u32;
    let mut exists = BOOL(0);
    unsafe { string.FindLocaleName(locale, &mut locale_name_index, &mut exists as _)? };
    if !exists.as_bool() {
        unsafe {
            string.FindLocaleName(
                DEFAULT_LOCALE_NAME,
                &mut locale_name_index as _,
                &mut exists as _,
            )?
        };
    }
    if !exists.as_bool() {
        // vue-native fork: a name in neither locale (a font named only in zh-TW on a zh-CN
        // system) is still a name; without it the font is missing from the list.
        anyhow::ensure!(
            unsafe { string.GetCount() } > 0,
            "No localised string for {locale}"
        );
        locale_name_index = 0;
    }

    let name_length = unsafe { string.GetStringLength(locale_name_index) }? as usize;
    let mut name_vec = vec![0u16; name_length + 1];
    unsafe {
        string.GetString(locale_name_index, &mut name_vec)?;
    }

    Ok(String::from_utf16_lossy(&name_vec[..name_length]))
}

fn get_system_subpixel_rendering() -> bool {
    let mut value = c_uint::default();
    let result = unsafe {
        SystemParametersInfoW(
            SPI_GETFONTSMOOTHINGTYPE,
            0,
            Some((&mut value) as *mut c_uint as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
    };
    if result.log_err().is_some() {
        value == FE_FONTSMOOTHINGCLEARTYPE
    } else {
        true
    }
}

fn get_system_ui_font_name() -> SharedString {
    unsafe {
        let mut info: LOGFONTW = std::mem::zeroed();
        let font_family = if SystemParametersInfoW(
            SPI_GETICONTITLELOGFONT,
            std::mem::size_of::<LOGFONTW>() as u32,
            Some(&mut info as *mut _ as _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .log_err()
        .is_none()
        {
            // https://learn.microsoft.com/en-us/windows/win32/uxguide/vis-fonts
            // Segoe UI is the Windows font intended for user interface text strings.
            "Segoe UI".into()
        } else {
            let font_name = String::from_utf16_lossy(&info.lfFaceName);
            font_name.trim_matches(char::from(0)).to_owned().into()
        };
        log::info!("Use {} as UI font.", font_family);
        font_family
    }
}

// One would think that with newer DirectWrite method: IDWriteFontFace4::GetGlyphImageFormats
// but that doesn't seem to work for some glyphs, say ❤
fn is_color_glyph(
    font_face: &IDWriteFontFace3,
    glyph_id: GlyphId,
    factory: &IDWriteFactory5,
) -> bool {
    let glyph_run = DWRITE_GLYPH_RUN {
        fontFace: ManuallyDrop::new(Some(unsafe { std::ptr::read(&****font_face) })),
        fontEmSize: 14.0,
        glyphCount: 1,
        glyphIndices: &(glyph_id.0 as u16),
        glyphAdvances: &0.0,
        glyphOffsets: &DWRITE_GLYPH_OFFSET {
            advanceOffset: 0.0,
            ascenderOffset: 0.0,
        },
        isSideways: BOOL(0),
        bidiLevel: 0,
    };
    unsafe {
        factory.TranslateColorGlyphRun(
            Vector2::default(),
            &glyph_run as _,
            None,
            DWRITE_GLYPH_IMAGE_FORMATS_COLR
                | DWRITE_GLYPH_IMAGE_FORMATS_SVG
                | DWRITE_GLYPH_IMAGE_FORMATS_PNG
                | DWRITE_GLYPH_IMAGE_FORMATS_JPEG
                | DWRITE_GLYPH_IMAGE_FORMATS_PREMULTIPLIED_B8G8R8A8,
            DWRITE_MEASURING_MODE_NATURAL,
            None,
            0,
        )
    }
    .is_ok()
}

const DEFAULT_LOCALE_NAME: PCWSTR = windows::core::w!("en-US");

fn is_line_separator(character: char) -> bool {
    matches!(character, '\u{2028}' | '\u{2029}')
}

/// Reads the face's OpenType table `tag` with `read`; `None` when the face has none.
fn font_table<T>(
    face: &IDWriteFontFace3,
    tag: [u8; 4],
    read: impl FnOnce(&[u8]) -> T,
) -> Option<T> {
    let mut data = std::ptr::null_mut();
    let mut size = 0u32;
    let mut context = std::ptr::null_mut();
    let mut exists = BOOL(0);
    // SAFETY: the table stays valid until `ReleaseFontTable`, which runs after `read` is done with it.
    unsafe {
        face.TryGetFontTable(
            u32::from_le_bytes(tag),
            &mut data,
            &mut size,
            &mut context,
            &mut exists,
        )
        .ok()?;
        if !exists.as_bool() || data.is_null() {
            return None;
        }
        let value = read(std::slice::from_raw_parts(data as *const u8, size as usize));
        face.ReleaseFontTable(context);
        Some(value)
    }
}

#[cfg(test)]
#[path = "direct_write_fallback_tests.rs"]
mod fallback_tests;

#[cfg(test)]
#[path = "direct_write_variable_tests.rs"]
mod variable_tests;

#[cfg(test)]
mod tests {
    use super::DirectWriteTextSystem;
    use crate::direct_write::{StringIndexConverter, glyph_utf16_start_indices};
    use anyhow::Result;
    use gpui::{
        Font, FontRun, FontWeight, InlineBox, LineLayout, PlatformTextSystem, RenderGlyphParams,
        TextRun, TextSystem, WindowTextSystem, point, px,
    };
    use std::sync::Arc;
    use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_STRETCH_NORMAL, DWRITE_TEXT_METRICS};

    #[test]
    fn tab_intervals_are_cached_by_font_and_size() -> Result<()> {
        let fonts = DirectWriteTextSystem::new()?;
        let mut entry_count = 0;
        for family in ["Consolas", "Segoe UI"] {
            let font_id = fonts.font_id(&Font {
                family: family.into(),
                ..Default::default()
            })?;
            for font_size in [px(12.0), px(24.0)] {
                fonts.layout_line(
                    "abc",
                    font_size,
                    &[FontRun {
                        font_id,
                        len: 3,
                        tracking: gpui::px(0.),
                        word_spacing: gpui::px(0.),
                    }],
                );
                entry_count += 1;
                let interval = {
                    let state = fonts.state.read();
                    assert_eq!(state.tab_intervals.len(), entry_count);
                    state.tab_intervals.get(&(font_id, font_size)).copied()
                };
                assert!(interval.is_some());
                for text in ["def", "\t", "a\tb"] {
                    let layout = fonts.layout_line(
                        text,
                        font_size,
                        &[FontRun {
                            font_id,
                            len: text.len(),
                            tracking: gpui::px(0.),
                            word_spacing: gpui::px(0.),
                        }],
                    );
                    let state = fonts.state.read();
                    assert_eq!(state.tab_intervals.len(), entry_count);
                    assert_eq!(
                        state.tab_intervals.get(&(font_id, font_size)).copied(),
                        interval
                    );
                    if text == "\t" {
                        assert_eq!(Some(layout.width), interval);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn tabs_preserve_native_advances_and_cursor() -> Result<()> {
        let platform_text_system = Arc::new(DirectWriteTextSystem::new()?);
        let text_system =
            WindowTextSystem::new(Arc::new(TextSystem::new(platform_text_system.clone())));
        for family in ["Consolas", "Segoe UI"] {
            let font = Font {
                family: family.into(),
                ..Default::default()
            };
            let font_id = platform_text_system.font_id(&font)?;
            for font_size in [px(12.0), px(16.0)] {
                let format = {
                    let state = platform_text_system.state.read();
                    let font = &state.fonts[font_id.0];
                    unsafe {
                        platform_text_system.components.factory.CreateTextFormat(
                            &font.font_family_h,
                            &font.font_collection,
                            font.font_face.GetWeight(),
                            font.font_face.GetStyle(),
                            DWRITE_FONT_STRETCH_NORMAL,
                            font_size.as_f32(),
                            &platform_text_system.components.locale,
                        )?
                    }
                };
                let tab_interval = text_system
                    .shape_line(
                        "    ".into(),
                        font_size,
                        &[TextRun {
                            len: 4,
                            font: font.clone(),
                            ..Default::default()
                        }],
                        None,
                    )
                    .width;
                unsafe {
                    format.SetIncrementalTabStop(tab_interval.as_f32())?;
                }
                for text in [
                    "ab",
                    "\t",
                    "\t\t",
                    "\t\tab",
                    "a\tb",
                    "abcd\te",
                    "ab\t",
                    "ab\t\t",
                    "a\tb\tc",
                    "é\t𐐀\tz",
                    "a \tb  ",
                ] {
                    let mut native_metrics = DWRITE_TEXT_METRICS::default();
                    unsafe {
                        let layout = platform_text_system.components.factory.CreateTextLayout(
                            &text.encode_utf16().collect::<Vec<_>>(),
                            &format,
                            f32::INFINITY,
                            f32::INFINITY,
                        )?;
                        layout.GetMetrics(&mut native_metrics)?;
                    }
                    for split_runs in [false, true] {
                        let runs = if split_runs {
                            text.chars()
                                .map(|character| TextRun {
                                    len: character.len_utf8(),
                                    font: font.clone(),
                                    ..Default::default()
                                })
                                .collect::<Vec<_>>()
                        } else {
                            vec![TextRun {
                                len: text.len(),
                                font: font.clone(),
                                ..Default::default()
                            }]
                        };
                        let mut shaped =
                            text_system.shape_line(text.into(), font_size, &runs, None);
                        *shaped = Arc::new(
                            platform_text_system.layout_line(
                                text,
                                font_size,
                                &runs
                                    .iter()
                                    .map(|run| FontRun {
                                        len: run.len,
                                        font_id,
                                        tracking: px(0.),
                                        word_spacing: px(0.),
                                    })
                                    .collect::<Vec<_>>(),
                            ),
                        );
                        let mut cursor = shaped.cursor();
                        let mut expected_x = px(0.0);
                        for (index, character) in text.char_indices() {
                            let end = index + character.len_utf8();
                            let expected_end = if character == '\t' {
                                tab_interval * ((expected_x / tab_interval).floor() + 1.0)
                            } else {
                                let character_run = TextRun {
                                    len: character.len_utf8(),
                                    font: font.clone(),
                                    ..Default::default()
                                };
                                expected_x
                                    + text_system
                                        .shape_line(
                                            character.to_string().into(),
                                            font_size,
                                            &[character_run],
                                            None,
                                        )
                                        .width
                            };
                            assert!(
                                (shaped.x_for_index(index) - expected_x).abs() < px(0.001),
                                "{family}, {font_size:?}, {text:?}, {split_runs}, index={index}: \
                                 expected {expected_x:?}, got {:?}",
                                shaped.x_for_index(index)
                            );
                            assert_eq!(
                                shaped.index_for_x(expected_x + px(0.01)),
                                Some(index),
                                "{family}, {text:?}, index={index}"
                            );
                            let piece = cursor.take_until(end);
                            assert_eq!(piece.text.as_ref(), character.to_string());
                            assert!(
                                (piece.width - (expected_end - expected_x)).abs() < px(0.001),
                                "{family}, {text:?}, index={index}: piece={:?} expected={:?} shaped={:?}",
                                piece.width,
                                expected_end - expected_x,
                                shaped.width
                            );
                            expected_x = expected_end;
                        }
                        assert!((shaped.width - expected_x).abs() < px(0.001));
                        assert!(
                            (shaped.width - px(native_metrics.widthIncludingTrailingWhitespace))
                                .abs()
                                < px(0.001)
                        );
                        assert_eq!(shaped.x_for_index(text.len()), shaped.width);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn tab_stops_use_the_initial_font() -> Result<()> {
        let platform_text_system = Arc::new(DirectWriteTextSystem::new()?);
        let text_system =
            WindowTextSystem::new(Arc::new(TextSystem::new(platform_text_system.clone())));
        for (initial_family, other_family) in [("Consolas", "Segoe UI"), ("Segoe UI", "Consolas")] {
            let initial_font = Font {
                family: initial_family.into(),
                ..Default::default()
            };
            let other_font = Font {
                family: other_family.into(),
                ..Default::default()
            };
            for font_size in [px(12.0), px(24.0)] {
                let tab_interval = text_system
                    .shape_line(
                        "    ".into(),
                        font_size,
                        &[TextRun {
                            len: 4,
                            font: initial_font.clone(),
                            ..Default::default()
                        }],
                        None,
                    )
                    .width;
                let letter_width = text_system
                    .shape_line(
                        "b".into(),
                        font_size,
                        &[TextRun {
                            len: 1,
                            font: other_font.clone(),
                            ..Default::default()
                        }],
                        None,
                    )
                    .width;
                for text in ["\t\tb\t", "\t\u{2028}\tb\t", "\t\u{2029}\tb\t"] {
                    let shaped = platform_text_system.layout_line(
                        text,
                        font_size,
                        &[
                            FontRun {
                                len: 1,
                                font_id: platform_text_system.font_id(&initial_font)?,
                                tracking: px(0.),
                                word_spacing: px(0.),
                            },
                            FontRun {
                                len: text.len() - 1,
                                font_id: platform_text_system.font_id(&other_font)?,
                                tracking: px(0.),
                                word_spacing: px(0.),
                            },
                        ],
                    );
                    let second_tab = text.len() - 3;
                    assert!((shaped.x_for_index(second_tab) - tab_interval).abs() < px(0.001));
                    assert!(
                        (shaped.x_for_index(second_tab + 1) - tab_interval * 2.0).abs() < px(0.001)
                    );
                    assert!(
                        (shaped.x_for_index(second_tab + 2) - (tab_interval * 2.0 + letter_width))
                            .abs()
                            < px(0.001)
                    );
                    assert!((shaped.width - tab_interval * 3.0).abs() < px(0.001));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn unicode_line_separators_preserve_shaped_line_cursor() -> Result<()> {
        check_unicode_separator_cursor('\u{2028}')
    }

    #[test]
    fn unicode_paragraph_separators_preserve_shaped_line_cursor() -> Result<()> {
        check_unicode_separator_cursor('\u{2029}')
    }

    fn check_unicode_separator_cursor(separator: char) -> Result<()> {
        let platform_text_system = Arc::new(DirectWriteTextSystem::new()?);
        let font = Font {
            family: "Segoe UI".into(),
            ..Default::default()
        };
        platform_text_system.font_id(&font)?;
        let text_system = WindowTextSystem::new(Arc::new(TextSystem::new(platform_text_system)));

        let separated_letters = ["a", "b", "c", "d", "e", "f"].join(&separator.to_string());
        for text in [
            separated_letters,
            format!("{separator}ab{separator}{separator}cd{separator}"),
            format!("{separator}{separator}{separator}{separator}{separator}"),
            format!("é{separator}𐐀{separator}z"),
        ] {
            for multiple_fonts in [false, true] {
                let mut runs = vec![TextRun {
                    len: text.len(),
                    font: font.clone(),
                    ..Default::default()
                }];
                if multiple_fonts {
                    let first_len = text.chars().next().map_or(0, char::len_utf8);
                    runs[0].len = first_len;
                    let mut bold_font = font.clone();
                    bold_font.weight = FontWeight::BOLD;
                    runs.push(TextRun {
                        len: text.len() - first_len,
                        font: bold_font,
                        ..Default::default()
                    });
                }
                let shaped = text_system.shape_line(text.clone().into(), px(14.0), &runs, None);
                let mut reference_runs = runs.clone();
                let mut offset = 0;
                for run in &mut reference_runs {
                    let end = offset + run.len;
                    run.len = text[offset..end]
                        .chars()
                        .filter(|character| *character != separator)
                        .map(char::len_utf8)
                        .sum();
                    offset = end;
                }
                let reference_text: String = text
                    .chars()
                    .filter(|character| *character != separator)
                    .collect();
                let reference =
                    text_system.shape_line(reference_text.into(), px(14.0), &reference_runs, None);
                assert!(
                    (shaped.width - reference.width).abs() < px(0.001),
                    "{text:?}, multiple_fonts={multiple_fonts}"
                );

                let visible_glyphs: Vec<_> = shaped
                    .runs
                    .iter()
                    .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)))
                    .filter(|(_, glyph)| !text[glyph.index..].starts_with(separator))
                    .collect();
                let reference_glyphs: Vec<_> = reference
                    .runs
                    .iter()
                    .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)))
                    .collect();
                assert_eq!(visible_glyphs.len(), reference_glyphs.len(), "{text:?}");
                for ((actual_font, actual), (expected_font, expected)) in
                    visible_glyphs.into_iter().zip(reference_glyphs)
                {
                    assert_eq!(actual_font, expected_font, "{text:?}");
                    assert_eq!(actual.id, expected.id, "{text:?}");
                    assert!((actual.position.x - expected.position.x).abs() < px(0.001));
                    assert!((actual.position.y - expected.position.y).abs() < px(0.001));
                    let reference_index: usize = text[..actual.index]
                        .chars()
                        .filter(|character| *character != separator)
                        .map(char::len_utf8)
                        .sum();
                    assert_eq!(reference_index, expected.index, "{text:?}");
                }

                let mut cursor = shaped.cursor();
                for (index, character) in text.char_indices() {
                    let piece = cursor.take_until(index + character.len_utf8());
                    assert_eq!(piece.text.as_ref(), character.to_string());
                    assert_eq!(piece.len(), character.len_utf8());
                    if character == separator {
                        assert_eq!(piece.width, px(0.0));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn reused_glyph_analysis_rasterizes_like_a_fresh_one() -> Result<()> {
        let text_system = DirectWriteTextSystem::new()?;
        let font_id = text_system.font_id(&Font {
            family: "Segoe UI".into(),
            ..Default::default()
        })?;
        let glyph_id = text_system
            .glyph_for_char(font_id, 'g')
            .expect("Segoe UI has a g");
        for subpixel_rendering in [false, true] {
            let params = RenderGlyphParams {
                font_id,
                glyph_id,
                font_size: px(15.0),
                subpixel_variant: point(1u8, 0u8),
                scale_factor: 1.5,
                is_emoji: false,
                subpixel_rendering,
                dilation: 0,
            };
            let raster_bounds = text_system.glyph_raster_bounds(&params)?;
            let reused = text_system.rasterize_glyph(&params, raster_bounds)?;
            super::LAST_ANALYSIS
                .with(|last| assert!(last.borrow().is_none(), "rasterizing consumes the analysis"));
            let fresh = text_system.rasterize_glyph(&params, raster_bounds)?;
            assert_eq!(reused, fresh);
            assert!(fresh.1.iter().any(|value| *value != 0));
        }
        Ok(())
    }

    fn separator_text_system() -> Result<(Font, WindowTextSystem)> {
        let platform_text_system = Arc::new(DirectWriteTextSystem::new()?);
        let font = Font {
            family: "Segoe UI".into(),
            ..Default::default()
        };
        platform_text_system.font_id(&font)?;
        let text_system = WindowTextSystem::new(Arc::new(TextSystem::new(platform_text_system)));
        Ok((font, text_system))
    }

    #[test]
    fn runs_at_their_own_size_shape_as_lines_at_that_size_would() -> Result<()> {
        let (font, text_system) = separator_text_system()?;
        let run = |len, font_size: Option<f32>, inline_box| TextRun {
            len,
            font: font.clone(),
            font_size: font_size.map(px),
            inline_box,
            ..Default::default()
        };
        let small = text_system.layout_line("Hello ", px(14.), &[run(6, None, None)], None);
        let large = text_system.layout_line("World", px(28.), &[run(5, None, None)], None);
        let mixed = text_system.layout_line(
            "Hello World",
            px(14.),
            &[run(6, None, None), run(5, Some(28.), None)],
            None,
        );
        assert!(
            (mixed.width.as_f32() - (small.width.as_f32() + large.width.as_f32())).abs() < 0.01
        );
        assert_eq!(mixed.ascent, large.ascent);
        assert_eq!(mixed.descent, large.descent);
        let xs = |layout: &LineLayout, from: usize| -> Vec<f32> {
            layout
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter())
                .filter(|glyph| glyph.index >= from)
                .map(|glyph| glyph.position.x.as_f32())
                .collect()
        };
        let shifted: Vec<f32> = xs(&large, 0)
            .into_iter()
            .map(|x| x + small.width.as_f32())
            .collect();
        let placed = xs(&mixed, 6);
        assert_eq!(placed.len(), shifted.len());
        assert!(
            placed
                .iter()
                .zip(&shifted)
                .all(|(a, b)| (a - b).abs() < 0.01)
        );
        assert!(mixed.runs.iter().all(|run| run.font_size
            == if run.glyphs[0].index < 6 {
                px(14.)
            } else {
                px(28.)
            }));

        let inline_box = InlineBox {
            width: px(30.),
            ascent: px(40.),
            descent: px(2.),
        };
        let a = text_system.layout_line("a", px(14.), &[run(1, None, None)], None);
        let boxed = text_system.layout_line(
            "a\u{FFFC}b",
            px(14.),
            &[
                run(1, None, None),
                run(3, None, Some(inline_box)),
                run(1, None, None),
            ],
            None,
        );
        let b_x = xs(&boxed, 4)[0];
        assert!((b_x - (a.width.as_f32() + 30.)).abs() < 0.01);
        assert_eq!(boxed.ascent, px(40.));
        Ok(())
    }

    /// vue-native fork: the case that used to render BLANK — four or more
    /// separators in one hard line overflowed `GetLineMetrics`' four-entry
    /// buffer, `layout_line` failed, and the caller fell back to an empty
    /// layout — now with letter-spacing on the run, which the segment split
    /// has to carry through (`tracking` is applied afterwards, over the whole
    /// line). Every letter still gets its glyph, in order, and the tracked
    /// line is wider than the untracked one by at least one gap per letter.
    #[test]
    fn many_separators_with_letter_spacing_still_shape_every_letter() -> Result<()> {
        let (font, text_system) = separator_text_system()?;
        let text = ["a", "b", "c", "d", "e", "f"].join("\u{2028}");
        let shape = |tracking| {
            let runs = [TextRun {
                len: text.len(),
                font: font.clone(),
                tracking,
                ..Default::default()
            }];
            text_system.shape_line(text.clone().into(), px(14.0), &runs, None)
        };
        let plain = shape(px(0.));
        let tracked = shape(px(3.));
        for line in [&plain, &tracked] {
            let letters: Vec<_> = line
                .runs
                .iter()
                .flat_map(|run| run.glyphs.iter())
                .filter(|glyph| !text[glyph.index..].starts_with('\u{2028}'))
                .collect();
            assert_eq!(letters.len(), 6, "every letter shaped: {:?}", line.width);
            assert!(
                letters
                    .windows(2)
                    .all(|pair| pair[1].position.x > pair[0].position.x),
                "one baseline, left to right"
            );
        }
        assert!(plain.width > px(0.));
        assert!(tracked.width >= plain.width + px(3. * 6.) - px(0.001));
        Ok(())
    }

    /// CSS's `font-optical-sizing: auto` instantiates a variable font's `opsz`
    /// at the USED font size; `CreateFontFace()` gives the face its designer's
    /// default (14 for Inter), which is why our hero subtitle shaped 0.9%
    /// wider than the browser's and wrapped a line early.
    ///
    /// The regression this pins is the OTHER half. Setting axis values switches
    /// the format into axis matching, and axis matching ignores the weight the
    /// format was created with — so an `opsz`-only list shapes every heading at
    /// the family's default weight. The fix is to restate the selected face's
    /// own axes and change only `opsz`.
    #[test]
    fn the_optical_size_axis_moves_and_the_others_do_not() {
        use super::axes_at_optical_size;
        use windows::Win32::Graphics::DirectWrite::{
            DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_VALUE,
        };

        let axis = |tag, value| DWRITE_FONT_AXIS_VALUE {
            axisTag: tag,
            value,
        };
        let inter_bold = [
            axis(DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE, 14.0),
            axis(DWRITE_FONT_AXIS_TAG_WEIGHT, 700.0),
        ];

        let axes = axes_at_optical_size(&inter_bold, true, 31.5);
        assert_eq!(axes.len(), 2, "no axis is added or dropped");
        assert_eq!(axes[0].value, 31.5, "opsz becomes the used size");
        assert_eq!(
            axes[1].value, 700.0,
            "…and the weight survives, or bold is not bold"
        );

        // A font with no optical size is left exactly as it was: a static
        // family reports synthesized axis values, and rewriting them would be
        // asking axis matching a question about a font that has no answer.
        let unchanged = axes_at_optical_size(&inter_bold, false, 31.5);
        assert_eq!(unchanged[0].value, 14.0);
        assert_eq!(unchanged[1].value, 700.0);

        // A variable font whose face reports no `opsz` coordinate but whose
        // resource declares the axis still gets one.
        let weight_only = [axis(DWRITE_FONT_AXIS_TAG_WEIGHT, 400.0)];
        let axes = axes_at_optical_size(&weight_only, true, 15.75);
        assert_eq!(axes.len(), 2);
        assert_eq!(axes[1].axisTag, DWRITE_FONT_AXIS_TAG_OPTICAL_SIZE);
        assert_eq!(axes[1].value, 15.75);
    }

    #[test]
    fn test_cluster_map() {
        let mut scratch = Vec::new();
        assert_eq!(glyph_utf16_start_indices(&[0], 1, &mut scratch), [0]);
        assert_eq!(
            glyph_utf16_start_indices(&[0, 1, 2], 3, &mut scratch),
            [0, 1, 2]
        );
        // 👨‍👩‍👧‍👦👩‍💻
        let cluster_map = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 4, 4, 4];
        assert_eq!(
            glyph_utf16_start_indices(&cluster_map, 5, &mut scratch),
            [0, 0, 0, 0, 11]
        );
        // 👩‍💻
        let allocation = scratch.as_ptr();
        assert_eq!(
            glyph_utf16_start_indices(&[0, 0, 0, 0, 0], 1, &mut scratch),
            [0]
        );
        assert_eq!(scratch.as_ptr(), allocation);
    }

    #[test]
    fn splitting_an_rtl_run_preserves_visual_order() -> Result<()> {
        let system = DirectWriteTextSystem::new()?;
        let font_id = system.font_id(&Font {
            family: "Segoe UI".into(),
            ..Default::default()
        })?;
        let text = "aאבb";
        for lengths in [&[text.len()][..], &["aא".len(), "בb".len()]] {
            let runs: Vec<_> = lengths
                .iter()
                .map(|&len| FontRun {
                    len,
                    font_id,
                    tracking: gpui::px(0.),
                    word_spacing: gpui::px(0.),
                })
                .collect();
            let layout = system.layout_line(text, px(16.), &runs);
            let glyphs: Vec<_> = layout.runs.iter().flat_map(|run| &run.glyphs).collect();
            assert_eq!(
                glyphs.iter().map(|glyph| glyph.index).collect::<Vec<_>>(),
                [0, 3, 1, 5],
                "font run lengths: {lengths:?}"
            );
            let x = (glyphs[2].position.x + glyphs[3].position.x) * 0.5;
            assert_eq!(layout.index_for_x(x), Some(1));
        }
        Ok(())
    }

    #[test]
    fn current_arabic_combining_mark_offset() -> Result<()> {
        let system = DirectWriteTextSystem::new()?;
        let font_id = system.font_id(&Font {
            family: "Times New Roman".into(),
            ..Default::default()
        })?;
        let shape = |text: &str| {
            system.layout_line(
                text,
                px(16.),
                &[FontRun {
                    font_id,
                    len: text.len(),
                    tracking: gpui::px(0.),
                    word_spacing: gpui::px(0.),
                }],
            )
        };
        let base = shape("\u{0621}");
        let base_id = base
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .next()
            .ok_or_else(|| anyhow::anyhow!("missing hamza glyph"))?
            .id;
        let cluster = shape("\u{0621}\u{0654}");
        let mut glyphs = cluster.runs.iter().flat_map(|run| &run.glyphs);
        let (Some(first), Some(second), None) = (glyphs.next(), glyphs.next(), glyphs.next())
        else {
            anyhow::bail!("expected a base glyph and a combining mark");
        };
        let (base, mark) = if first.id == base_id {
            (first, second)
        } else {
            (second, first)
        };
        assert_eq!(base.id, base_id);
        assert_ne!(mark.id, base_id);
        let offset = mark.position.x - base.position.x;
        // This records the current, incorrect placement. Once fixed, expect
        // 1.0625 DIPs, the offset DirectWrite's ComputeGlyphOrigins reports.
        assert!(
            (offset - px(4.375)).abs() < px(0.1),
            "mark offset: {offset:?}"
        );
        Ok(())
    }

    #[test]
    fn rtl_runs_are_laid_out_in_visual_order() -> Result<()> {
        let platform_text_system = DirectWriteTextSystem::new()?;
        let font_id = platform_text_system.font_id(&Font {
            family: "Segoe UI".into(),
            ..Default::default()
        })?;
        let font_size = px(16.0);
        let tab_interval = platform_text_system
            .layout_line(
                "    ",
                font_size,
                &[FontRun {
                    font_id,
                    len: 4,
                    tracking: gpui::px(0.),
                    word_spacing: gpui::px(0.),
                }],
            )
            .width;
        // Each case lists the logical character positions in left-to-right visual
        // order. Lines have a left-to-right base direction.
        for (text, visual_char_order) in [
            ("abc", vec![0, 1, 2]),
            ("שלום", vec![3, 2, 1, 0]),
            ("ab שלום cd", vec![0, 1, 2, 6, 5, 4, 3, 7, 8, 9]),
            ("שלום abc", vec![3, 2, 1, 0, 4, 5, 6, 7]),
            ("aאבb", vec![0, 2, 1, 3]),
            ("a\tאב\tb", vec![0, 1, 3, 2, 4, 5]),
        ] {
            let layout = platform_text_system.layout_line(
                text,
                font_size,
                &[FontRun {
                    len: text.len(),
                    font_id,
                    tracking: gpui::px(0.),
                    word_spacing: gpui::px(0.),
                }],
            );
            let glyphs = layout.runs.iter().flat_map(|run| &run.glyphs);
            let positions = glyphs.clone().map(|glyph| glyph.position.x);
            assert!(
                positions.clone().is_sorted(),
                "{text:?}: glyph x positions are not ascending: {:?}",
                positions.collect::<Vec<_>>()
            );

            let char_starts = text.char_indices().map(|(ix, _)| ix).collect::<Vec<_>>();
            let mut visual_indices = glyphs
                .map(|glyph| char_starts.binary_search(&glyph.index).unwrap())
                .collect::<Vec<_>>();
            visual_indices.dedup();
            assert_eq!(visual_indices, visual_char_order, "{text:?}");

            let mut native_metrics = DWRITE_TEXT_METRICS::default();
            unsafe {
                let state = platform_text_system.state.read();
                let font = &state.fonts[font_id.0];
                let format = platform_text_system.components.factory.CreateTextFormat(
                    &font.font_family_h,
                    &font.font_collection,
                    font.font_face.GetWeight(),
                    font.font_face.GetStyle(),
                    DWRITE_FONT_STRETCH_NORMAL,
                    font_size.as_f32(),
                    &platform_text_system.components.locale,
                )?;
                format.SetIncrementalTabStop(tab_interval.as_f32())?;
                platform_text_system
                    .components
                    .factory
                    .CreateTextLayout(
                        &text.encode_utf16().collect::<Vec<_>>(),
                        &format,
                        f32::INFINITY,
                        f32::INFINITY,
                    )?
                    .GetMetrics(&mut native_metrics)?;
            }
            assert!(
                (layout.width - px(native_metrics.widthIncludingTrailingWhitespace)).abs()
                    < px(0.001),
                "{text:?}: width {:?} != native {}",
                layout.width,
                native_metrics.widthIncludingTrailingWhitespace
            );
        }
        Ok(())
    }

    #[test]
    fn test_cluster_map_handles_rtl_clusters() {
        let mut scratch = Vec::new();
        assert_eq!(
            glyph_utf16_start_indices(&[4, 3, 2, 1, 0], 5, &mut scratch),
            [4, 3, 2, 1, 0]
        );
        assert_eq!(
            glyph_utf16_start_indices(&[2, 2, 0], 3, &mut scratch),
            [2, 2, 0]
        );
    }

    #[test]
    fn test_string_index_converter_handles_descending_utf16_indices() {
        let text = "a😀ب";
        let mut converter = StringIndexConverter::default();
        converter.reset(text);
        assert_eq!(converter.utf8_ix_for_utf16_ix(4), text.len());
        assert_eq!(converter.utf8_ix_for_utf16_ix(3), "a😀".len());
        assert_eq!(converter.utf8_ix_for_utf16_ix(2), "a😀".len());
        assert_eq!(converter.utf8_ix_for_utf16_ix(1), "a".len());
        assert_eq!(converter.utf8_ix_for_utf16_ix(99), text.len());

        let capacity = converter.utf16_to_utf8.capacity();
        converter.reset("abc");
        assert_eq!(converter.utf8_ix_for_utf16_ix(2), 2);
        assert_eq!(converter.utf8_ix_for_utf16_ix(1), 1);
        assert_eq!(converter.utf8_ix_for_utf16_ix(99), 3);
        converter.reset("é");
        assert_eq!(converter.utf8_ix_for_utf16_ix(1), 2);
        assert_eq!(converter.utf16_to_utf8.capacity(), capacity);
    }
}

/// vue-native fork: composed families (`gpui::FamilyComposer`), with system
/// families standing in for a web family's `unicode-range` subsets.
#[cfg(test)]
mod composed_tests {
    use super::DirectWriteTextSystem;
    use anyhow::Result;
    use gpui::{
        ComposedFace, FamilyComposer, Font, FontFallbacks, FontId, FontWeight, PlatformTextSystem,
        TextRun, TextSystem, WindowTextSystem, px,
    };
    use std::sync::Arc;

    fn face(family: &str, ranges: &[(u32, u32)]) -> ComposedFace {
        ComposedFace {
            family: family.to_string().into(),
            ranges: ranges.into(),
            descriptors: Default::default(),
        }
    }

    fn font(family: &str) -> Font {
        Font {
            family: family.to_string().into(),
            ..Default::default()
        }
    }

    /// "VN Composed": Cyrillic in Consolas, Latin-1 in Segoe UI. "VN Digits":
    /// digits only, in Consolas — no face covers the space, as a Private Use
    /// Area family's does not.
    fn composed() -> Result<(Arc<TextSystem>, WindowTextSystem)> {
        let platform = Arc::new(DirectWriteTextSystem::new()?);
        let text_system = Arc::new(TextSystem::new(platform));
        let composed: FamilyComposer = Arc::new(|font: &Font| {
            // A composer answers per weight: bold text has no Cyrillic face.
            let mut faces = vec![face("Segoe UI", &[(0x0000, 0x00FF)])];
            if font.weight < FontWeight::BOLD {
                faces.insert(0, face("Consolas", &[(0x0400, 0x045F)]));
            }
            faces
        });
        let digits: FamilyComposer = Arc::new(|_: &Font| vec![face("Consolas", &[(0x30, 0x39)])]);
        text_system.set_composed_families(vec![
            ("VN Composed".into(), composed),
            ("vn digits".into(), digits),
        ]);
        let window = WindowTextSystem::new(text_system.clone());
        Ok((text_system, window))
    }

    /// The font each character of `text` was drawn with.
    fn drawn_with(window: &WindowTextSystem, text: &str, font: &Font) -> Vec<(char, FontId)> {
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
                run.glyphs
                    .iter()
                    .map(|glyph| (text[glyph.index..].chars().next().unwrap(), run.font_id))
            })
            .collect()
    }

    #[test]
    fn each_character_is_drawn_with_the_face_that_covers_it() -> Result<()> {
        let (text_system, window) = composed()?;
        let segoe = text_system.resolve_font(&font("Segoe UI"));
        let consolas = text_system.resolve_font(&font("Consolas"));
        let drawn = drawn_with(&window, "Ab Жж 1–", &font("vn composed"));
        let expect: Vec<(char, FontId)> = "Ab Жж 1–"
            .chars()
            .map(|c| match c {
                'Ж' | 'ж' => (c, consolas),
                // U+2013 is no face's: the family's own face (Segoe UI) and
                // DirectWrite's fallback from there.
                _ => (c, segoe),
            })
            .collect();
        assert_eq!(drawn, expect);

        // The family's metrics are the face that covers the space.
        let composed = text_system.resolve_font(&font("VN Composed"));
        assert_ne!(composed, segoe, "a font of its own");
        assert_eq!(
            text_system.ascent(composed, px(16.0)),
            text_system.ascent(segoe, px(16.0))
        );

        // Bold: the composer names no Cyrillic face, so Segoe UI's own glyphs.
        let bold = Font {
            weight: FontWeight::BOLD,
            ..font("VN Composed")
        };
        let segoe_bold = text_system.resolve_font(&Font {
            weight: FontWeight::BOLD,
            ..font("Segoe UI")
        });
        assert!(
            drawn_with(&window, "aЖ", &bold)
                .iter()
                .all(|&(_, id)| id == segoe_bold)
        );
        Ok(())
    }

    /// The Argon client's `"Alcarin Tengwar", Inter, …`: a family that covers
    /// a few characters and not the space leads the list. Its faces draw
    /// those; everything else — and the line's metrics — is the next family's.
    #[test]
    fn a_family_without_the_space_leaves_the_rest_to_its_fallbacks() -> Result<()> {
        let (text_system, window) = composed()?;
        let segoe = text_system.resolve_font(&font("Segoe UI"));
        let consolas = text_system.resolve_font(&font("Consolas"));
        let stack = Font {
            fallbacks: Some(FontFallbacks::from_fonts(vec!["VN Composed".into()])),
            ..font("VN Digits")
        };
        let drawn = drawn_with(&window, "a1Ж", &stack);
        assert_eq!(drawn, vec![('a', segoe), ('1', consolas), ('Ж', consolas)]);
        let id = text_system.resolve_font(&stack);
        assert_eq!(
            text_system.ascent(id, px(16.0)),
            text_system.ascent(segoe, px(16.0))
        );
        // Without fallbacks, its own face stands for it.
        let alone = drawn_with(&window, "1a", &font("VN Digits"));
        assert_eq!(alone[0], ('1', consolas));
        Ok(())
    }

    #[test]
    fn text_splits_by_the_first_face_that_covers_each_character() {
        use gpui::split_by_face;
        let faces = [
            face("cyrillic", &[(0x0301, 0x0301), (0x0400, 0x045F)]),
            face("latin", &[(0x0000, 0x00FF), (0x2000, 0x206F)]),
        ];
        // "EXOBIO Жук 1–0": Latin and the space, Cyrillic, then the en dash
        // (U+2013) with the digits.
        let text = "EXOBIO Жук 1–0";
        let pieces = split_by_face(text, &faces);
        assert_eq!(
            pieces,
            vec![
                (7, Some(1)),
                ("Жук".len(), Some(0)),
                (" 1–0".len(), Some(1))
            ]
        );
        assert_eq!(pieces.iter().map(|p| p.0).sum::<usize>(), text.len());
        // A character no face covers is a piece of its own.
        assert_eq!(
            split_by_face("a\u{E010}b", &faces),
            vec![(1, Some(1)), (3, None), (1, Some(1))]
        );
        // The earlier face wins where two overlap; an empty range is everything.
        let overlap = [face("pua", &[(0xE000, 0xE0FF)]), face("all", &[])];
        assert_eq!(
            split_by_face("\u{E000}x", &overlap),
            vec![(3, Some(0)), (1, Some(1))]
        );
        // A combining mark stays with its base ("é" as e + U+0301, in the
        // latin face though U+0301 is the cyrillic one's) — unless it has none.
        assert_eq!(split_by_face("e\u{0301}x", &faces), vec![(4, Some(1))]);
        assert_eq!(split_by_face("\u{0301}", &faces), vec![(2, Some(0))]);
    }

    /// Consolas has no USE_TYPO_METRICS and Windows ascent and descent (1884 / 514) that are not
    /// its `hhea` ones (1521 / -527); Segoe UI's agree.
    #[test]
    fn line_metrics_are_hhea_where_directwrite_reports_the_windows_metrics() -> Result<()> {
        let platform = DirectWriteTextSystem::new()?;
        let consolas = platform.font_id(&font("Consolas"))?;
        assert_eq!(platform.font_metrics(consolas).ascent, 1884.);
        assert_eq!(platform.line_metrics(consolas), Some((1521., -527.)));
        let segoe = platform.font_id(&font("Segoe UI"))?;
        assert_eq!(platform.line_metrics(segoe), None);
        Ok(())
    }

    #[test]
    fn faces_are_the_same_only_for_the_same_file() -> Result<()> {
        let platform = DirectWriteTextSystem::new()?;
        let a = platform.font_id(&font("Segoe UI"))?;
        let b = platform.font_id(&font("Consolas"))?;
        let state = platform.state.read();
        let (fa, fb) = (&state.fonts[a.0].font_face, &state.fonts[b.0].font_face);
        assert!(unsafe { super::same_face(fa, fa) });
        assert!(!unsafe { super::same_face(fa, fb) });
        Ok(())
    }
}
