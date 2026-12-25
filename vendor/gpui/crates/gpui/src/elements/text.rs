use crate::support::ResultExt;
use crate::{
    ActiveTooltip, AnyView, App, Bounds, DispatchPhase, Element, ElementId, GlobalElementId,
    HighlightStyle, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size, TextOverflow,
    TextRun, TextStyle, TextWrap, TooltipId, TruncateFrom, WhiteSpace, Window, WrappedLine,
    WrappedLineLayout, line_baseline, point, px, register_tooltip_mouse_handlers,
    set_tooltip_on_window, taffy::LeafBaseline, text_system::inline_layout::InlineLayout,
};
use anyhow::Context as _;
use itertools::Itertools;
use smallvec::SmallVec;
use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    mem,
    ops::{Deref, DerefMut, Range},
    rc::Rc,
    sync::Arc,
};
use unicode_segmentation::UnicodeSegmentation as _;

/// An [`Element`] that renders text.
///
/// In general, [`Text`] objects should be created via the [`text`] macro:
/// ```rust
/// # use gpui::*;
/// # fn render() -> impl IntoElement {
/// div().child(text!("hello"))
/// # }
/// ```
/// ## IDs and Accessibility
///
/// [`Text`] elements have an ID. This ID is primarily used to produce nodes in
/// the accessibility tree, which allows the text to be visible to screen
/// readers and other assistive technologies.
///
/// This ID is stable across frames. If the same text, with the same ID, is
/// present in two consecutive frames, no updates are reported to the screen
/// reader. If the text changes, but the ID stays the same, then the screen
/// reader will be notified that a text node's content has changed. **However**,
/// if the ID changes, then the screen reader will be notified that a node has
/// been removed, and a new node has been added.
///
/// When using the [`text`] macro, each invocation of the macro will get a
/// unique ID, derived from its position in the source code (filename, line, and
/// column). For example:
/// ```rust
/// # use gpui::*;
/// let x = text!("hello");
/// let y = text!("hello");
/// // not equal, because different `text!` invocations produced them
/// assert_ne!(x.id(), y.id());
///
/// fn make_text(s: &str) -> Text { text!(s) }
/// let x = make_text("hello");
/// let y = make_text("hello");
/// // equal, because the same `text!` invocation produced them
/// assert_eq!(x.id(), y.id());
/// ```
/// When the contents of an invocation of [`text`] do not change, this
/// distinction is less relevant (with the caveat that you still need to take
/// care to ensure that duplicate IDs do not appear).
///
/// However, when a [`text`] invocation's argument *does* change, you should
/// consider whether this change should be reported as a node "updating its
/// contents", or an old node being destroyed and a new node being created.
#[derive(Debug, Clone)]
pub struct Text {
    id: Option<ElementId>,
    text: SharedString,
}

impl Text {
    /// Create a new [`Text`] element with a specific ID.
    ///
    /// If you want a unique ID to be assigned automatically, use the [`text`]
    /// macro. The docs for [`Text`] have more detail about choosing IDs.
    #[inline]
    pub const fn new(id: ElementId, text: SharedString) -> Self {
        Self { id: Some(id), text }
    }

    /// Create a new [`Text`] element that is inaccessible to screen readers.
    ///
    /// In order for text to be accessible to screen readers, it must have an ID
    /// provided. If you want text to be accessible, either use [`text`] to have
    /// an ID automatically assigned, or use [`Text::new`] to manually assign an
    /// ID.
    ///
    /// This function is intended for use inside custom UI components, where
    /// accessible properties may be set on parent containers.
    #[inline]
    pub const fn new_inaccessible(text: SharedString) -> Self {
        Self { id: None, text }
    }

    /// The ID of this [`Text`] element.
    #[inline]
    pub const fn id(&self) -> Option<&ElementId> {
        self.id.as_ref()
    }

    /// Produce a new [`Text`] with the given `id`.
    pub fn with_id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// The text that this [`Text`] element will display.
    #[inline]
    pub const fn text(&self) -> &SharedString {
        &self.text
    }
}

impl Deref for Text {
    type Target = SharedString;
    fn deref(&self) -> &Self::Target {
        &self.text
    }
}

impl DerefMut for Text {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.text
    }
}

/// Trivial hash function for the location information produced by the [`text`]
/// macro. Not covered by semver guarantees. Performance is not particularly
/// significant because it's only used on small strings in const contexts.
#[doc(hidden)]
pub const fn __hash_text_macro_location_unstable_do_not_use(s: &'static str) -> u64 {
    const BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;

    let bytes = s.as_bytes();
    let mut hash = BASIS;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(PRIME);
        i += 1;
    }
    hash
}

/// Create a new [`Text`] element.
///
/// ```rust
/// # use gpui::*;
/// let a = text!("hello");
/// let b = text!(id = "farewell-message", "hello");
///
/// ```
///
/// Text created with this macro is *accessible*. The macro generates an ID
/// based on the source location. See the docs for [`Text`] for a more in-depth
/// explanation of the significance of the ID of a [`Text`] element.
#[macro_export]
macro_rules! text {
    (id = $id:expr, $text:expr) => {{ $crate::Text::new($id.into(), $text.into()) }};
    ($text:expr) => {{
        const ID: &'static str = concat!(file!(), "/", line!(), ":", column!());
        const HASH: u64 = $crate::__hash_text_macro_location_unstable_do_not_use(ID);
        $crate::Text::new($crate::ElementId::Integer(HASH), $text.into())
    }};
}

impl Element for Text {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        self.id.clone()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<accesskit::Role> {
        if self.id.is_some() {
            Some(accesskit::Role::Label)
        } else {
            None
        }
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_value(self.text.to_string());
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        <SharedString as Element>::request_layout(&mut self.text, id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        <SharedString as Element>::prepaint(
            &mut self.text,
            id,
            inspector_id,
            bounds,
            request_layout,
            window,
            cx,
        )
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        <SharedString as Element>::paint(
            &mut self.text,
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }
}

impl Element for &'static str {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = TextLayout::default();
        let layout_id = state.layout(SharedString::new_static(self), None, window, cx);
        (layout_id, state)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        text_layout.prepaint(bounds, self)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        text_layout: &mut TextLayout,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        text_layout.paint(self, window, cx)
    }
}

impl IntoElement for String {
    type Element = SharedString;

    fn into_element(self) -> Self::Element {
        self.into()
    }
}

impl IntoElement for Cow<'static, str> {
    type Element = SharedString;

    fn into_element(self) -> Self::Element {
        self.into()
    }
}

impl Element for SharedString {
    type RequestLayoutState = TextLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = TextLayout::default();
        let layout_id = state.layout(self.clone(), None, window, cx);
        (layout_id, state)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        text_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        text_layout.prepaint(bounds, self.as_ref())
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        text_layout: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        text_layout.paint(self.as_ref(), window, cx)
    }
}

/// Renders text with runs of different styles.
///
/// Callers are responsible for setting the correct style for each run.
/// For text with a uniform style, you can usually avoid calling this constructor
/// and just pass text directly.
pub struct StyledText {
    text: SharedString,
    runs: Option<Vec<TextRun>>,
    delayed_highlights: Option<Vec<(Range<usize>, HighlightStyle)>>,
    delayed_font_family_overrides: Option<Vec<(Range<usize>, SharedString)>>,
    layout: TextLayout,
}

impl StyledText {
    /// Construct a new styled text element from the given string.
    pub fn new(text: impl Into<SharedString>) -> Self {
        StyledText {
            text: text.into(),
            runs: None,
            delayed_highlights: None,
            delayed_font_family_overrides: None,
            layout: TextLayout::default(),
        }
    }

    /// Get the layout for this element. This can be used to map indices to pixels and vice versa.
    pub fn layout(&self) -> &TextLayout {
        &self.layout
    }

    /// Set the styling attributes for the given text, as well as
    /// as any ranges of text that have had their style customized.
    pub fn with_default_highlights(
        self,
        default_style: &TextStyle,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        debug_assert!(
            self.delayed_highlights.is_none(),
            "Can't use `with_default_highlights` and `with_highlights`"
        );
        let runs = Self::compute_runs(&self.text, default_style, highlights);
        self.with_runs(runs)
    }

    /// Set the styling attributes for the given text, as well as
    /// as any ranges of text that have had their style customized.
    pub fn with_highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        debug_assert!(
            self.runs.is_none(),
            "Can't use `with_highlights` and `with_default_highlights`"
        );
        self.delayed_highlights = Some(
            highlights
                .into_iter()
                .inspect(|(run, _)| {
                    debug_assert!(self.text.is_char_boundary(run.start));
                    debug_assert!(self.text.is_char_boundary(run.end));
                })
                .collect::<Vec<_>>(),
        );
        self
    }

    fn compute_runs(
        text: &str,
        default_style: &TextStyle,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Vec<TextRun> {
        let mut runs = Vec::new();
        let mut ix = 0;
        for (range, highlight) in highlights {
            if ix < range.start {
                debug_assert!(text.is_char_boundary(range.start));
                runs.push(default_style.clone().to_run(range.start - ix));
            }
            debug_assert!(text.is_char_boundary(range.end));
            runs.push(
                default_style
                    .clone()
                    .highlight(highlight)
                    .to_run(range.len()),
            );
            ix = range.end;
        }
        if ix < text.len() {
            runs.push(default_style.to_run(text.len() - ix));
        }
        runs
    }

    /// Override the font family for specific byte ranges of the text.
    ///
    /// This is resolved lazily at layout time, so the overrides are applied
    /// on top of the inherited text style from the parent element.
    /// Can be combined with [`with_highlights`](Self::with_highlights).
    ///
    /// The overrides must be sorted by range start and non-overlapping.
    /// Each override range must fall on character boundaries.
    pub fn with_font_family_overrides(
        mut self,
        overrides: impl IntoIterator<Item = (Range<usize>, SharedString)>,
    ) -> Self {
        self.delayed_font_family_overrides = Some(
            overrides
                .into_iter()
                .inspect(|(range, _)| {
                    debug_assert!(self.text.is_char_boundary(range.start));
                    debug_assert!(self.text.is_char_boundary(range.end));
                })
                .collect(),
        );
        self
    }

    fn apply_font_family_overrides(
        runs: &mut [TextRun],
        overrides: &[(Range<usize>, SharedString)],
    ) {
        let mut byte_offset = 0;
        let mut override_idx = 0;
        for run in runs.iter_mut() {
            let run_end = byte_offset + run.len;
            while override_idx < overrides.len() && overrides[override_idx].0.end <= byte_offset {
                override_idx += 1;
            }
            if override_idx < overrides.len() {
                let (ref range, ref family) = overrides[override_idx];
                if byte_offset >= range.start && run_end <= range.end {
                    run.font.family = family.clone();
                }
            }
            byte_offset = run_end;
        }
    }

    /// Set the text runs for this piece of text.
    pub fn with_runs(mut self, runs: Vec<TextRun>) -> Self {
        let mut text = &*self.text;
        for run in &runs {
            text = text.get(run.len..).unwrap_or_else(|| {
                #[cfg(debug_assertions)]
                panic!("invalid text run. Text: '{text}', run: {run:?}");
                #[cfg(not(debug_assertions))]
                panic!("invalid text run");
            });
        }
        assert!(text.is_empty(), "invalid text run");
        self.runs = Some(runs);
        self
    }
}

impl Element for StyledText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let font_family_overrides = self.delayed_font_family_overrides.take();
        let mut runs = self.runs.take().or_else(|| {
            self.delayed_highlights.take().map(|delayed_highlights| {
                Self::compute_runs(&self.text, &window.text_style(), delayed_highlights)
            })
        });

        if let Some(ref overrides) = font_family_overrides {
            let runs =
                runs.get_or_insert_with(|| vec![window.text_style().to_run(self.text.len())]);
            Self::apply_font_family_overrides(runs, overrides);
        }

        let layout_id = self.layout.layout(self.text.clone(), runs, window, cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
        self.layout.prepaint(bounds, &self.text)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.layout.paint(&self.text, window, cx)
    }
}

/// The Layout for TextElement. This can be used to map indices to pixels and vice versa.
#[derive(Default, Clone)]
pub struct TextLayout(Rc<RefCell<Option<TextLayoutInner>>>);

/// vue-native fork: a text on a single line, see [`TextLayout::vn_line`].
#[derive(Clone, Debug)]
pub struct VnTextLine {
    /// The places of its characters, from its start.
    pub chars: Vec<crate::VnCharBox>,
    /// Its width.
    pub width: Pixels,
    /// The ascent and descent of its fonts.
    pub font_height: Pixels,
}

/// vue-native fork: where a text on a single line of a [`crate::Paragraph`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VnTextPlace {
    /// The address of the paragraph's lines, which no other paragraph of the frame has.
    paragraph: usize,
    /// Its line, counted from the top.
    pub line: usize,
    /// Where it starts, from the paragraph's left edge.
    pub left: Pixels,
    /// How far from there it is painted.
    pub shift: Pixels,
    /// Where the content of the line starts and ends.
    pub ends: [Pixels; 2],
    /// The width of the paragraph.
    pub space: Pixels,
}

impl VnTextPlace {
    /// Whether two texts of one frame are on the same line.
    pub fn shares_line(&self, other: &Self) -> bool {
        self.paragraph == other.paragraph && self.line == other.line
    }
}

#[derive(Clone, Copy)]
enum TextPaintPass {
    All,
    Background,
    Foreground,
}

/// The min-content size of `white-space: normal` text (CSS Sizing 3 §5.1):
/// as wide as its widest stretch between two wrap opportunities, so it breaks
/// at every one of them, and as tall as it is wrapped at that width. What a
/// flex item's automatic minimum size and a `width: min-content` box read:
/// without it, text could not shrink below its one-line width, and a row
/// narrower than that overflowed instead of wrapping. Under `overflow-wrap:
/// anywhere` a break inside a word counts too (vue-native fork, `rules`).
fn min_content_size(
    text: &SharedString,
    font_size: Pixels,
    runs: &[TextRun],
    line_height: Pixels,
    rules: TextWrap,
    window: &Window,
) -> Option<Size<Pixels>> {
    let text_system = window.text_system();
    let unwrapped = text_system
        .shape_text_with(text.clone(), font_size, runs, None, None, rules)
        .log_err()?;
    let hyphen_width = soft_hyphen_width(text, font_size, runs, rules, window);
    let widest = unwrapped
        .iter()
        .map(|line| {
            line.layout
                .unwrapped_layout
                .min_content_width(&line.text, rules, hyphen_width)
        })
        .fold(Pixels::ZERO, |a, b| a.max(b))
        .ceil();
    let wrapped = text_system
        .shape_text_with(text.clone(), font_size, runs, Some(widest), None, rules)
        .log_err()?;
    let mut size: Size<Pixels> = Size::default();
    for line in &wrapped {
        let line_size = line.size(line_height);
        size.height += line_size.height;
        size.width = size.width.max(line_size.width).ceil();
    }
    Some(size)
}

/// vue-native fork: the width of the hyphen a soft-hyphen break shows, in the
/// first run's font, as the line layout measures it for fitting. Zero when
/// no break can show one.
fn soft_hyphen_width(
    text: &str,
    font_size: Pixels,
    runs: &[TextRun],
    rules: TextWrap,
    window: &Window,
) -> Pixels {
    if rules.hyphens != crate::Hyphens::Manual || !text.contains('\u{AD}') {
        return Pixels::ZERO;
    }
    let Some(run) = runs.first() else {
        return Pixels::ZERO;
    };
    let text_system = window.text_system();
    let font_id = text_system.resolve_font(&run.font);
    text_system
        .advance(font_id, font_size, '-')
        .map_or(Pixels::ZERO, |size| size.width)
}

/// vue-native fork: where the text's first and last lines sit, when every run is at the text's
/// size and none holds an inline box, so those lines' boxes are the uniform one.
fn baselines(
    text: &SharedString,
    runs: &[TextRun],
    font_size: Pixels,
    line_height: Pixels,
    rules: TextWrap,
    text_system: &crate::WindowTextSystem,
) -> Option<LeafBaseline> {
    let first = runs.first()?;
    if runs.iter().any(|run| run.has_own_layout(font_size)) {
        return None;
    }
    let line_box = rules.line_box;
    // A fallback font can move a baseline: read it from the first or last line laid out whole.
    // One that wraps away from the fallback font's text is placed as if it held it.
    if (line_box.normal.is_some() || rules.font_size_adjust.is_some())
        && let Ok(lines) =
            text_system.shape_text_with(text.clone(), font_size, runs, None, None, rules)
        && let (Some(first), Some(last)) = (lines.first(), lines.last())
        && [first, last]
            .iter()
            .any(|line| line.layout.unwrapped_layout.has_mixed_runs())
    {
        let whole = |line: &WrappedLine| line.layout.line_boxes(line_height).first().copied();
        let (first, last) = (whole(first)?, whole(last)?);
        return Some(LeafBaseline {
            first: first.baseline,
            below_last: last.height - last.baseline,
        });
    }
    let font_id = text_system.resolve_font(&first.font);
    let (ascent, descent) = text_system.line_extent(font_id, font_size, line_box.metrics);
    let first = line_baseline(line_height, ascent, descent, line_box.leading);
    Some(LeafBaseline {
        first,
        below_last: line_height - first,
    })
}

/// The part of a text one line of a [`crate::Paragraph`] holds, in window coordinates.
struct PlacedText {
    /// The bytes of the text it shows; none for a hyphen.
    range: Range<usize>,
    origin: Point<Pixels>,
    bounds: Bounds<Pixels>,
    /// As wide as `bounds` and as tall as the line.
    row: Bounds<Pixels>,
    /// How far all of these are from the places the paragraph's layout has.
    shift: Pixels,
    /// [`PlacedLines::line`], once something asked for it.
    line: OnceCell<WrappedLine>,
}

/// A text a [`crate::Paragraph`] laid out: number `ix` of those of `layout`.
struct PlacedLines {
    text: SharedString,
    runs: Vec<TextRun>,
    layout: Rc<InlineLayout>,
    ix: usize,
    pieces: Vec<PlacedText>,
}

impl PlacedLines {
    /// What piece `at` is painted from.
    fn line(&self, at: usize) -> &WrappedLine {
        let piece = &self.pieces[at];
        piece.line.get_or_init(|| {
            let shown = &self.text[piece.range.clone()];
            let (text, range) = if shown.is_empty() {
                let end = piece.range.end;
                ("-".into(), end.saturating_sub(1)..end)
            } else if shown.len() == self.text.len() {
                (self.text.clone(), piece.range.clone())
            } else {
                (SharedString::new(shown), piece.range.clone())
            };
            WrappedLine {
                layout: self.layout.line(self.ix, at),
                decoration_runs: crate::text_system::decoration_runs(&self.runs, range),
                text,
            }
        })
    }

    /// Whether the text is glyphs alone, which reach no further than their font's box.
    fn only_glyphs(&self) -> bool {
        self.runs.iter().all(|run| {
            run.background_color.is_none()
                && run.underline.is_none()
                && run.strikethrough.is_none()
                && run.text_shadow.is_empty()
        })
    }

    /// Whether the glyphs of piece `at` are all above or below `clip`.
    fn is_outside(&self, at: usize, clip: Bounds<Pixels>, window: &Window) -> bool {
        let top = self.pieces[at].origin.y;
        top >= clip.bottom()
            || self.layout.runs(self.ix, at).iter().all(|run| {
                let glyph = window
                    .text_system()
                    .bounding_box(run.font_id, run.font_size);
                top + glyph.size.height <= clip.top()
            })
    }

    /// `text` as one line, when the whole of it is on one that is not justified.
    fn only_line(&self, text: &str) -> Option<VnTextLine> {
        let [piece] = self.pieces.as_slice() else {
            return None;
        };
        let (line, _) = self.layout.only_line(self.ix)?;
        if self.text.as_ref() != text
            || piece.range != (0..text.len())
            || self.layout.lines[line].justified
        {
            return None;
        }
        let line = self.line(0);
        Some(VnTextLine {
            chars: line.vn_chars()?,
            width: piece.bounds.size.width,
            font_height: line.vn_font_height(),
        })
    }
}

/// A stretch of a text on one line, for [`TextLayout::vn_range_boxes`].
#[derive(Clone)]
struct RangePiece<'a> {
    /// The bytes it shows, the spaces that hang left out.
    range: Range<usize>,
    /// Where `text` starts in the whole text.
    first: usize,
    /// What `layout` shapes.
    text: &'a str,
    layout: &'a crate::LineLayout,
    /// Where the start of `layout` would be painted.
    left: Pixels,
    top: Pixels,
    height: Pixels,
    line_break: bool,
}

impl RangePiece<'_> {
    /// Where byte `at` of `text` starts. The characters of a ligature have equal parts of it.
    fn x(&self, at: usize) -> Pixels {
        if at >= self.text.len() {
            return self.layout.width;
        }
        let mut before: Option<(usize, Pixels)> = None;
        let mut after = (self.text.len(), self.layout.width);
        for glyph in self.layout.runs.iter().flat_map(|run| &run.glyphs) {
            if glyph.index > at {
                after = (glyph.index, glyph.position.x);
                break;
            }
            if before.is_none_or(|(index, _)| glyph.index > index) {
                before = Some((glyph.index, glyph.position.x));
            }
        }
        let (start, x) = before.unwrap_or((at, after.1));
        let characters = |end: usize| {
            let text = self.text.get(start..end).unwrap_or_default();
            text.graphemes(true).count() as f32
        };
        x + (after.1 - x) * (characters(at) / characters(after.0).max(1.))
    }

    fn boxed(&self, range: &Range<usize>) -> Bounds<Pixels> {
        let x = |at: usize| {
            let at = at.clamp(self.range.start, self.range.end);
            self.left + self.x(at - self.first)
        };
        let (a, b) = (x(range.start), x(range.end));
        Bounds::from_corners(
            point(a.min(b), self.top),
            point(a.max(b), self.top + self.height),
        )
    }
}

/// `range` of `text` without the spaces at its end that `hang` past the line's.
fn shown_range(text: &str, range: Range<usize>, hang: impl Fn(usize) -> bool) -> Range<usize> {
    let mut end = range.end;
    while end > range.start && text.as_bytes()[end - 1] == b' ' && hang(end - 1) {
        end -= 1;
    }
    range.start..end
}

/// Where a row of `width` starts in `bounds`.
fn align_row(align: crate::TextAlign, bounds: Bounds<Pixels>, width: Pixels) -> Pixels {
    let spare = bounds.size.width - width;
    bounds.origin.x
        + match align {
            crate::TextAlign::Center => spare / 2.,
            crate::TextAlign::Right => spare,
            _ => Pixels::ZERO,
        }
}

struct TextLayoutInner {
    len: usize,
    /// The text's pieces, when a paragraph laid it out; `lines` is empty then.
    placed: Option<PlacedLines>,
    lines: SmallVec<[WrappedLine; 1]>,
    line_height: Pixels,
    wrap_width: Option<Pixels>,
    truncate_width: Option<Pixels>,
    indent: Pixels,
    align: crate::TextAlign,
    size: Option<Size<Pixels>>,
    bounds: Option<Bounds<Pixels>>,
    /// vue-native fork: for the frame it was set in.
    motion: Option<Rc<crate::VnTextMotion>>,
}

/// What a text element's size depends on, and where its measurement is stored for
/// painting.
pub(crate) struct TextMeasure {
    rules: TextWrap,
    text: SharedString,
    runs: Vec<TextRun>,
    text_style: TextStyle,
    font_size: Pixels,
    line_height: Pixels,
    scale_factor: f32,
    font_generation: usize,
    element_state: TextLayout,
    min_content: Cell<Option<Size<Pixels>>>,
}

impl TextMeasure {
    /// Takes over the lines `previous` measured, so a text element that hasn't changed
    /// since the last frame can paint without being measured again.
    fn reuse_measurement(&mut self, previous: &mut TextMeasure, fonts: &crate::TextSystem) -> bool {
        if self.text != previous.text
            || self.rules != previous.rules
            || self.font_size != previous.font_size
            || self.line_height != previous.line_height
            || self.scale_factor != previous.scale_factor
            || self.runs != previous.runs
            || self.text_style != previous.text_style
            || (self.font_generation != previous.font_generation
                && fonts.changed_since(
                    previous.font_generation,
                    self.runs
                        .iter()
                        .map(|run| &run.font)
                        .chain([&self.text_style.font()]),
                ))
        {
            return false;
        }
        self.min_content.set(previous.min_content.get());
        // Whoever holds the previous frame's layout, such as an element reading it in an
        // event handler, keeps it; otherwise it is moved rather than copied.
        let measured = if Rc::strong_count(&previous.element_state.0) == 1 {
            previous.element_state.0.borrow_mut().take()
        } else {
            previous
                .element_state
                .0
                .borrow()
                .as_ref()
                .map(TextLayoutInner::clone_measurement)
        };
        let Some(mut measured) = measured else {
            return false;
        };
        measured.bounds = None;
        measured.motion = None;
        *self.element_state.0.borrow_mut() = Some(measured);
        true
    }

    /// Measures the text. The size only depends on the measure's inputs and the space
    /// given, never on what was measured before.
    ///
    /// The final measurement's lines (`final_layout`, made after any sizing probes) are
    /// kept for painting, since Taffy may serve that measurement from its cache instead
    /// of measuring again, and a probe's lines would be painted in bounds that weren't
    /// computed from them.
    fn measure(
        &self,
        known_dimensions: Size<Option<Pixels>>,
        available_space: Size<crate::AvailableSpace>,
        final_layout: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Size<Pixels> {
        let Self {
            text,
            runs,
            text_style,
            font_size,
            line_height,
            element_state,
            ..
        } = self;
        let font_size = *font_size;
        let line_height = *line_height;
        let width = known_dimensions.width.or(match available_space.width {
            crate::AvailableSpace::Definite(x) => Some(x),
            _ => None,
        });
        let wrap_width = if text_style.white_space == WhiteSpace::Normal {
            width
        } else {
            None
        };
        let mut rules = self.rules;
        rules.indent = text_style
            .vn_text_indent
            .to_pixels(width.unwrap_or_default().into(), window.rem_size());
        let (truncate_width, truncation_affix, truncate_from) =
            if let Some(text_overflow) = text_style.text_overflow.clone() {
                let width = known_dimensions.width.or(match available_space.width {
                    crate::AvailableSpace::Definite(x) => match text_style.line_clamp {
                        Some(max_lines) => Some(x * max_lines),
                        None => Some(x),
                    },
                    _ => None,
                });

                match text_overflow {
                    TextOverflow::Clip => (None, "".into(), TruncateFrom::End),
                    TextOverflow::Truncate(s) => (width, s, TruncateFrom::End),
                    TextOverflow::TruncateStart(s) => (width, s, TruncateFrom::Start),
                    TextOverflow::TruncateMiddle(s) => (width, s, TruncateFrom::Middle),
                }
            } else {
                (None, "".into(), TruncateFrom::End)
            };

        if text_style.white_space == WhiteSpace::Normal
            && matches!(text_style.text_overflow, None | Some(TextOverflow::Clip))
            && known_dimensions.width.is_none()
            && available_space.width == crate::AvailableSpace::MinContent
        {
            if let Some(size) = self.min_content.get() {
                return size;
            }
            if let Some(size) =
                min_content_size(text, font_size, runs, line_height, self.rules, window)
            {
                self.min_content.set(Some(size));
                return size;
            }
        }
        if let Some(layout) = element_state.0.borrow_mut().as_mut()
            && layout.indent == rules.indent
            && let Some(size) = layout.size
        {
            if wrap_width == layout.wrap_width && truncate_width == layout.truncate_width {
                return size;
            }
            if matches!(text_style.text_overflow, None | Some(TextOverflow::Clip))
                && text_style.line_clamp.is_none()
                && let [line] = layout.lines.as_mut_slice()
                && line.layout.wrap_boundaries.is_empty()
                && line.layout.overflow_width == Pixels::ZERO
            {
                let shaped = &line.layout.unwrapped_layout;
                // Glyph positions can extend beyond the advance width with negative spacing.
                if layout.wrap_width.is_none_or(|old| old >= shaped.width)
                    && wrap_width.is_none_or(|width| {
                        width >= shaped.width
                            && shaped
                                .runs
                                .iter()
                                .all(|run| run.glyphs.iter().all(|glyph| glyph.position.x <= width))
                    })
                {
                    if final_layout {
                        Arc::make_mut(&mut line.layout).wrap_width = wrap_width;
                        layout.wrap_width = wrap_width;
                    }
                    return size;
                }
            }
        }

        let (text, runs) = if let Some(truncate_width) = truncate_width {
            // Taking a wrapper from the pool locks it twice and moves its
            // character width cache around, so only do it when truncating.
            let mut line_wrapper = cx.text_system().line_wrapper(
                text_style.font(),
                font_size,
                text_style.letter_spacing,
            );
            if let Some(max_lines) = text_style.line_clamp
                && let Some(wrap_width) = wrap_width
            {
                line_wrapper.truncate_wrapped_line(
                    text.clone(),
                    wrap_width,
                    max_lines,
                    &truncation_affix,
                    &runs,
                    truncate_from,
                )
            } else if let Some(unclipped) = window
                .text_system()
                .shape_text_with(text.clone(), font_size, runs, None, None, self.rules)
                .log_err()
                && unclipped
                    .iter()
                    .all(|line| line.size(line_height).width <= truncate_width)
            {
                // The truncation decision below sums per-character advances,
                // which overestimates the shaped width (no kerning), truncating
                // text that fits exactly in its measured width. Skip truncation
                // whenever the honestly-shaped text fits; the shaping result
                // comes from the line layout cache when the same text was
                // already measured untruncated this frame.
                (text.clone(), Cow::Borrowed(runs.as_slice()))
            } else {
                line_wrapper.truncate_line(
                    text.clone(),
                    truncate_width,
                    &truncation_affix,
                    &runs,
                    truncate_from,
                )
            }
        } else {
            (text.clone(), Cow::Borrowed(runs.as_slice()))
        };
        let text_system = window.text_system();
        let clamp = text_style
            .line_clamp
            .filter(|_| matches!(text_style.text_overflow, None | Some(TextOverflow::Clip)));
        let shaped = match (wrap_width, clamp) {
            (Some(width), Some(max_lines)) => {
                text_system.shape_clamped_text(text, font_size, &runs, width, max_lines, rules)
            }
            _ => text_system.shape_text_with(
                text,
                font_size,
                &runs,
                wrap_width,
                text_style.line_clamp,
                rules,
            ),
        };
        // Text that fails to shape is measured as empty.
        let lines = shaped.log_err().unwrap_or_default();
        let len = (lines.iter().map(|line| line.text.len() + 1).sum::<usize>()).saturating_sub(1);

        let mut size: Size<Pixels> = Size::default();
        for line in &lines {
            let line_size = line.size(line_height);
            size.height += line_size.height;
            size.width = size.width.max(line_size.width).ceil();
        }
        if final_layout || element_state.0.borrow().is_none() {
            element_state.0.borrow_mut().replace(TextLayoutInner {
                placed: None,
                lines,
                len,
                line_height,
                wrap_width,
                truncate_width,
                indent: rules.indent,
                align: text_style.text_align,
                size: Some(size),
                bounds: None,
                motion: None,
            });
        }
        size
    }
}

impl TextLayoutInner {
    fn clone_measurement(&self) -> Self {
        Self {
            len: self.len,
            placed: None,
            lines: self
                .lines
                .iter()
                .map(|line| WrappedLine {
                    layout: line.layout.clone(),
                    text: line.text.clone(),
                    decoration_runs: line.decoration_runs.clone(),
                })
                .collect(),
            line_height: self.line_height,
            wrap_width: self.wrap_width,
            truncate_width: self.truncate_width,
            indent: self.indent,
            align: self.align,
            size: self.size,
            bounds: None,
            motion: None,
        }
    }
}

impl TextLayout {
    fn layout(
        &self,
        text: SharedString,
        runs: Option<Vec<TextRun>>,
        window: &mut Window,
        cx: &mut App,
    ) -> LayoutId {
        if window.in_paragraph() {
            return window.request_inline_text(self.clone(), text, runs, cx);
        }
        let measure = self.measurement(text, runs, window);
        let text_system = window.text_system().clone();
        window.request_keyed_measure_with_baseline(
            &crate::Style::default(),
            |key: &TextMeasure| {
                baselines(
                    &key.text,
                    &key.runs,
                    key.font_size,
                    key.line_height,
                    key.rules,
                    &text_system,
                )
            },
            measure,
            |key, previous| key.reuse_measurement(previous, &text_system),
            TextMeasure::measure,
        )
    }

    fn measurement(
        &self,
        text: SharedString,
        runs: Option<Vec<TextRun>>,
        window: &Window,
    ) -> TextMeasure {
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.pixel_snap(
            text_style
                .line_height
                .to_pixels(font_size.into(), window.rem_size()),
        );
        // vue-native fork: CSS `font-size-adjust` and the fallback fonts of `line-height: normal`.
        let font_size = window.text_system().adjusted_font_size(
            &text_style.font(),
            font_size,
            text_style.font_size_adjust,
        );
        let mut rules = text_style.wrap();
        rules.font_size_adjust = text_style.font_size_adjust.aspect();
        if text_style.line_height_was_normal {
            rules.line_box.normal = Some(line_height);
        }

        let runs = if let Some(runs) = runs {
            runs
        } else {
            vec![text_style.to_run(text.len())]
        };
        TextMeasure {
            rules,
            text,
            runs,
            text_style,
            font_size,
            line_height,
            scale_factor: window.scale_factor(),
            font_generation: window.text_system().font_generation(),
            element_state: self.clone(),
            min_content: Cell::new(None),
        }
    }

    fn prepaint(&self, bounds: Bounds<Pixels>, text: &str) {
        let mut element_state = self.0.borrow_mut();
        let element_state = element_state
            .as_mut()
            .with_context(|| format!("measurement has not been performed on {text}"))
            .unwrap();
        element_state.bounds = Some(bounds);
    }

    /// Takes the text's pieces from the paragraph that laid it out at `origin`.
    pub(crate) fn place_in_paragraph(
        &self,
        (layout, ix): (&Rc<InlineLayout>, usize),
        origin: Point<Pixels>,
        text: SharedString,
        runs: Vec<TextRun>,
        line_height: Pixels,
    ) {
        let fragments = layout.texts.get(ix).into_iter().flatten();
        let pieces = fragments
            .map(|fragment| PlacedText {
                range: fragment.range.clone(),
                origin: fragment.origin + origin,
                bounds: fragment.bounds + origin,
                row: fragment.row + origin,
                shift: px(0.),
                line: OnceCell::new(),
            })
            .collect();
        *self.0.borrow_mut() = Some(TextLayoutInner {
            len: text.len(),
            placed: Some(PlacedLines {
                text,
                runs,
                layout: layout.clone(),
                ix,
                pieces,
            }),
            lines: SmallVec::new(),
            line_height,
            wrap_width: None,
            truncate_width: None,
            indent: px(0.),
            align: crate::TextAlign::Left,
            size: None,
            bounds: None,
            motion: None,
        });
    }

    /// What the text covers of each line of the [`crate::Paragraph`] that laid it out, as tall as the
    /// line; nothing outside a paragraph.
    pub fn paragraph_rows(&self) -> Vec<Bounds<Pixels>> {
        let state = self.0.borrow();
        state
            .as_ref()
            .and_then(|state| state.placed.as_ref())
            .map(|placed| placed.pieces.iter().map(|piece| piece.row).collect())
            .unwrap_or_default()
    }

    /// The boxes of the text's lines in the window, each as tall as its font.
    pub fn fragment_boxes(&self, align: crate::TextAlign) -> Vec<Bounds<Pixels>> {
        let state = self.0.borrow();
        let Some(state) = state.as_ref() else {
            return Vec::new();
        };
        if let Some(placed) = &state.placed {
            return placed.pieces.iter().map(|piece| piece.bounds).collect();
        }
        let Some(bounds) = state.bounds else {
            return Vec::new();
        };
        let mut boxes = Vec::new();
        let mut y = bounds.origin.y;
        for line in &state.lines {
            let layout = &line.layout;
            let source = &layout.unwrapped_layout;
            let mut start = Pixels::ZERO;
            for (i, row) in layout.line_boxes(state.line_height).iter().enumerate() {
                let end = layout.wrap_boundaries.get(i).map_or(source.width, |b| {
                    source.runs[b.run_ix].glyphs[b.glyph_ix].position.x
                });
                let x = bounds.left() + line.vn_row_start(i, align, bounds.size.width);
                let width = end - start - line.vn_hanging(i).1;
                boxes.push(Bounds::new(
                    crate::point(x, y + row.top),
                    crate::size(width, row.height),
                ));
                start = end;
            }
            y += line.size(state.line_height).height;
        }
        boxes
    }

    /// vue-native fork: the boxes in the window of the text in `range`, bytes of what the element
    /// shows: one for each line it covers a part of, as tall as the font and without the spaces that
    /// hang past the line's end. Where it covers no text, as at a caret, the boxes have no width.
    pub fn vn_range_boxes(
        &self,
        range: Range<usize>,
        align: crate::TextAlign,
    ) -> Vec<Bounds<Pixels>> {
        let state = self.0.borrow();
        let Some(state) = state.as_ref() else {
            return Vec::new();
        };
        let mut pieces: SmallVec<[RangePiece; 4]> = SmallVec::new();
        if let Some(placed) = &state.placed {
            for (at, piece) in placed.pieces.iter().enumerate() {
                let line = placed.line(at);
                let layout = &line.layout.unwrapped_layout;
                let width = piece.bounds.size.width;
                let range = shown_range(&placed.text, piece.range.clone(), |at| {
                    layout.x_for_index(at - piece.range.start) >= width
                });
                // Nothing but spaces that hang, or a hyphen.
                if range.is_empty() {
                    continue;
                }
                pieces.push(RangePiece {
                    range,
                    first: piece.range.start,
                    text: &line.text,
                    layout,
                    left: piece.bounds.origin.x,
                    top: piece.bounds.origin.y,
                    height: piece.bounds.size.height,
                    line_break: false,
                });
            }
        } else if let Some(bounds) = state.bounds {
            let mut top = bounds.origin.y;
            let mut start = 0;
            for (ix, line) in state.lines.iter().enumerate() {
                line.vn_rows(
                    |row| {
                        let baseline = top + row.line_box.top + row.line_box.baseline;
                        let layout = &line.layout.unwrapped_layout;
                        let origin = align_row(align, bounds, row.width);
                        pieces.push(RangePiece {
                            range: start + row.range.start..start + row.range.end,
                            first: start,
                            text: &line.text,
                            layout,
                            left: origin - row.x,
                            top: baseline - layout.ascent,
                            height: layout.ascent + layout.descent,
                            line_break: false,
                        });
                    },
                    state.line_height,
                );
                let end = start + line.text.len();
                if ix + 1 < state.lines.len()
                    && let Some(last) = pieces.last()
                {
                    let line_break = RangePiece {
                        range: end..end + 1,
                        line_break: true,
                        ..*last
                    };
                    pieces.push(line_break);
                }
                start = end + 1;
                top += line.size(state.line_height).height;
            }
        }
        let covered = |piece: &&RangePiece| {
            range.start.max(piece.range.start) < range.end.min(piece.range.end)
        };
        let touched = |piece: &&RangePiece| {
            !piece.line_break
                && range.start.max(piece.range.start) <= range.end.min(piece.range.end)
        };
        let boxes = |pieces: &mut dyn Iterator<Item = &RangePiece>| {
            pieces.map(|piece| piece.boxed(&range)).collect::<Vec<_>>()
        };
        match pieces.iter().any(|piece| covered(&piece)) {
            true => boxes(&mut pieces.iter().filter(covered)),
            false => boxes(&mut pieces.iter().filter(touched)),
        }
    }

    fn paint(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.paint_lines(TextPaintPass::All, window, cx)
            .with_context(|| format!("failed to paint {text}"))
            .unwrap();
    }

    /// Paints the backgrounds of the text runs without the glyphs, so that callers can paint
    /// content, such as highlights, between the backgrounds and the text. Follow it with
    /// [`Self::paint_foreground`] to paint the glyphs.
    pub fn paint_background(&self, window: &mut Window, cx: &mut App) -> anyhow::Result<()> {
        self.paint_lines(TextPaintPass::Background, window, cx)
    }

    /// Paints the glyphs and decorations of the text without the run backgrounds.
    pub fn paint_foreground(&self, window: &mut Window, cx: &mut App) -> anyhow::Result<()> {
        self.paint_lines(TextPaintPass::Foreground, window, cx)
    }

    fn paint_lines(
        &self,
        pass: TextPaintPass,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .context("measurement has not been performed")?;
        let bounds = element_state
            .bounds
            .context("prepaint has not been performed")?;

        let line_height = element_state.line_height;
        if let Some(placed) = &element_state.placed {
            let motion = element_state.motion.as_deref();
            let clip = (motion.is_none() && placed.only_glyphs())
                .then(|| window.content_mask_in_element_space().bounds);
            for (at, piece) in placed.pieces.iter().enumerate() {
                if clip.is_some_and(|clip| placed.is_outside(at, clip, window)) {
                    continue;
                }
                let line = placed.line(at);
                let align = crate::TextAlign::Left;
                if let Some(motion) = motion {
                    if matches!(pass, TextPaintPass::All | TextPaintPass::Background) {
                        line.vn_paint_moved_background(piece.row, motion, window)
                            .log_err();
                    }
                    if matches!(pass, TextPaintPass::All | TextPaintPass::Foreground) {
                        let width = piece.bounds.size.width;
                        line.vn_paint_moved(
                            piece.origin,
                            line_height,
                            align,
                            width,
                            motion,
                            window,
                        )
                        .log_err();
                    }
                    continue;
                }
                if matches!(pass, TextPaintPass::All | TextPaintPass::Background) {
                    line.layout
                        .unwrapped_layout
                        .paint_background(
                            piece.row.origin,
                            piece.row.size.height,
                            align,
                            None,
                            &line.decoration_runs,
                            window,
                            cx,
                        )
                        .log_err();
                }
                if matches!(pass, TextPaintPass::All | TextPaintPass::Foreground) {
                    line.paint(piece.origin, line_height, align, None, window, cx)
                        .log_err();
                }
            }
            return Ok(());
        }
        let mut line_origin = bounds.origin;
        let text_align = window.vn_text_style_unresolved().text_align;
        for line in &element_state.lines {
            if matches!(pass, TextPaintPass::All | TextPaintPass::Background) {
                line.paint_background(
                    line_origin,
                    line_height,
                    text_align,
                    Some(bounds),
                    window,
                    cx,
                )
                .log_err();
            }
            if matches!(pass, TextPaintPass::All | TextPaintPass::Foreground)
                && let Some(motion) = &element_state.motion
            {
                line.vn_paint_moved(
                    line_origin,
                    line_height,
                    text_align,
                    bounds.size.width,
                    motion,
                    window,
                )
                .log_err();
            } else if matches!(pass, TextPaintPass::All | TextPaintPass::Foreground) {
                line.paint(
                    line_origin,
                    line_height,
                    text_align,
                    Some(bounds),
                    window,
                    cx,
                )
                .log_err();
            }
            line_origin.y += line.size(line_height).height;
        }
        Ok(())
    }

    /// vue-native fork: `text` as this element holds it on a single line, `None` when it wraps,
    /// is cut or is not measured yet.
    pub fn vn_line(&self, text: &str) -> Option<VnTextLine> {
        let state = self.0.borrow();
        let state = state.as_ref()?;
        if let Some(placed) = &state.placed {
            return placed.only_line(text);
        }
        let [line] = state.lines.as_slice() else {
            return None;
        };
        if line.text.as_ref() != text {
            return None;
        }
        Some(VnTextLine {
            chars: line.vn_chars()?,
            width: line.layout.unwrapped_layout.width,
            font_height: line.vn_font_height(),
        })
    }

    /// vue-native fork: where the first line starts in the window, in the prepaint and the paint of
    /// the element.
    pub fn vn_line_start(&self, window: &Window) -> Option<Pixels> {
        let state = self.0.borrow();
        let state = state.as_ref()?;
        let bounds = state.bounds?;
        let align = window.vn_text_style_unresolved().text_align;
        Some(bounds.origin.x + state.lines.first()?.vn_start(align, bounds.size.width))
    }

    /// vue-native fork: where the text is, when a [`crate::Paragraph`] has placed it on one line.
    pub fn vn_place(&self) -> Option<VnTextPlace> {
        let state = self.0.borrow();
        let placed = state.as_ref()?.placed.as_ref()?;
        let (at, _) = placed.layout.only_line(placed.ix)?;
        let line = &placed.layout.lines[at];
        let left = placed.layout.texts[placed.ix].first()?.bounds.left();
        Some(VnTextPlace {
            paragraph: Rc::as_ptr(&placed.layout) as usize,
            line: at,
            left,
            shift: placed.pieces.first()?.shift,
            ends: [line.left, line.right],
            space: placed.layout.size.width,
        })
    }

    /// Whether a paragraph placed the text.
    pub fn vn_in_paragraph(&self) -> bool {
        self.0
            .borrow()
            .as_ref()
            .is_some_and(|state| state.placed.is_some())
    }

    /// Moves what a line of the paragraph around the text shows of it.
    pub(crate) fn shift_piece(&self, at: usize, by: Pixels) {
        let mut state = self.0.borrow_mut();
        let placed = state.as_mut().and_then(|state| state.placed.as_mut());
        if let Some(piece) = placed.and_then(|placed| placed.pieces.get_mut(at)) {
            piece.shift += by;
            for x in [
                &mut piece.origin.x,
                &mut piece.bounds.origin.x,
                &mut piece.row.origin.x,
            ] {
                *x += by;
            }
        }
    }

    /// vue-native fork: paints this frame's glyphs where `motion` puts them.
    pub fn vn_set_motion(&self, motion: Option<Rc<crate::VnTextMotion>>) {
        if let Some(state) = self.0.borrow_mut().as_mut() {
            state.motion = motion;
        }
    }

    /// vue-native fork: `text` on a line of its own in the current text style.
    pub fn vn_shape(text: SharedString, window: &Window) -> Option<WrappedLine> {
        let TextMeasure {
            text,
            runs,
            font_size,
            rules,
            ..
        } = Self::default().measurement(text, None, window);
        let lines = window
            .text_system()
            .shape_text_with(text, font_size, &runs, None, None, rules)
            .log_err()?;
        lines.into_iter().next()
    }

    /// Get the byte index into the input of the pixel position.
    pub fn index_for_position(&self, position: Point<Pixels>) -> Result<usize, usize> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .expect("measurement has not been performed");
        let bounds = element_state
            .bounds
            .expect("prepaint has not been performed");
        if let Some(placed) = &element_state.placed {
            return placed_index(placed, element_state.line_height, position);
        }

        if position.y < bounds.top() {
            return Err(0);
        }

        let line_height = element_state.line_height;
        let mut line_origin = bounds.origin;
        let mut line_start_ix = 0;
        for line in &element_state.lines {
            let line_bottom = line_origin.y + line.size(line_height).height;
            if position.y > line_bottom {
                line_origin.y = line_bottom;
                line_start_ix += line.len() + 1;
            } else {
                let mut position_within_line = position - line_origin;
                position_within_line.x -= line.vn_start_at(
                    position_within_line.y,
                    line_height,
                    element_state.align,
                    bounds.size.width,
                );
                match line.index_for_position(position_within_line, line_height) {
                    Ok(index_within_line) => return Ok(line_start_ix + index_within_line),
                    Err(index_within_line) => return Err(line_start_ix + index_within_line),
                }
            }
        }

        Err(line_start_ix.saturating_sub(1))
    }

    /// Get the pixel position for the given byte index.
    pub fn position_for_index(&self, index: usize) -> Option<Point<Pixels>> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .expect("measurement has not been performed");
        let bounds = element_state
            .bounds
            .expect("prepaint has not been performed");
        let line_height = element_state.line_height;
        if let Some(placed) = &element_state.placed {
            let pieces = &placed.pieces;
            let ix = pieces
                .iter()
                .position(|piece| piece.range.contains(&index))
                .or_else(|| pieces.iter().rposition(|piece| piece.range.end <= index))
                .unwrap_or(0);
            let piece = pieces.get(ix)?;
            let at = index.clamp(piece.range.start, piece.range.end) - piece.range.start;
            return Some(point(
                piece.origin.x + placed.line(ix).position_for_index(at, line_height)?.x,
                piece.origin.y,
            ));
        }

        let mut line_origin = bounds.origin;
        let mut line_start_ix = 0;

        for line in &element_state.lines {
            let line_end_ix = line_start_ix + line.len();
            if index < line_start_ix {
                break;
            } else if index > line_end_ix {
                line_origin.y += line.size(line_height).height;
                line_start_ix = line_end_ix + 1;
                continue;
            } else {
                let ix_within_line = index - line_start_ix;
                let mut position = line.position_for_index(ix_within_line, line_height)?;
                // Half a pixel in, where rounding cannot put it on the line above.
                position.x += line.vn_start_at(
                    position.y + px(0.5),
                    line_height,
                    element_state.align,
                    bounds.size.width,
                );
                return Some(line_origin + position);
            }
        }

        None
    }

    /// Retrieve the layout for the line containing the given byte index.
    pub fn line_layout_for_index(&self, index: usize) -> Option<Arc<WrappedLineLayout>> {
        let element_state = self.0.borrow();
        let element_state = element_state
            .as_ref()
            .expect("measurement has not been performed");
        if let Some(placed) = &element_state.placed {
            let pieces = &placed.pieces;
            let ix = pieces
                .iter()
                .position(|piece| piece.range.contains(&index))
                .or(pieces.len().checked_sub(1))?;
            return Some(placed.line(ix).layout.clone());
        }
        let mut line_start_ix = 0;

        for line in &element_state.lines {
            let line_end_ix = line_start_ix + line.len();
            if index < line_start_ix {
                break;
            } else if index > line_end_ix {
                line_start_ix = line_end_ix + 1;
                continue;
            } else {
                return Some(line.layout.clone());
            }
        }

        None
    }

    /// Retrieve all line layouts in source order.
    pub fn line_layouts(&self) -> SmallVec<[Arc<WrappedLineLayout>; 1]> {
        self.0
            .borrow()
            .as_ref()
            .expect("measurement has not been performed")
            .lines
            .iter()
            .map(|line| line.layout.clone())
            .collect()
    }

    /// The bounds of this layout.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().as_ref().unwrap().bounds.unwrap()
    }

    /// The line height for this layout.
    pub fn line_height(&self) -> Pixels {
        self.0.borrow().as_ref().unwrap().line_height
    }

    /// The UTF-8 length of the underlying text.
    pub fn len(&self) -> usize {
        self.0.borrow().as_ref().unwrap().len
    }

    /// The text for this layout.
    pub fn text(&self) -> String {
        let state = self.0.borrow();
        let state = state.as_ref().unwrap();
        if let Some(placed) = &state.placed {
            return placed.text.to_string();
        }
        state.lines.iter().map(|s| &s.text).join("\n")
    }

    /// The text for this layout (with soft-wraps as newlines)
    pub fn wrapped_text(&self) -> String {
        let mut accumulator = String::new();
        let state = self.0.borrow();
        let state = state.as_ref().unwrap();
        if let Some(placed) = &state.placed {
            return placed
                .pieces
                .iter()
                .filter(|piece| !piece.range.is_empty())
                .map(|piece| placed.text[piece.range.clone()].trim_end_matches('\n'))
                .join("\n");
        }

        for wrapped in state.lines.iter() {
            let mut seen = 0;
            for boundary in wrapped.layout.wrap_boundaries.iter() {
                let index = wrapped.layout.unwrapped_layout.runs[boundary.run_ix].glyphs
                    [boundary.glyph_ix]
                    .index;

                accumulator.push_str(&wrapped.text[seen..index]);
                accumulator.push('\n');
                seen = index;
            }
            accumulator.push_str(&wrapped.text[seen..]);
            accumulator.push('\n');
        }
        // Remove trailing newline
        accumulator.pop();
        accumulator
    }
}

/// The byte at `position`, or the nearest one: on the nearest line, then the nearest piece of it.
fn placed_index(
    placed: &PlacedLines,
    line_height: Pixels,
    position: Point<Pixels>,
) -> Result<usize, usize> {
    let distance = |low: Pixels, high: Pixels, at: Pixels| (low - at).max(at - high).max(px(0.));
    let nearest = placed
        .pieces
        .iter()
        .enumerate()
        .filter(|(_, piece)| !piece.range.is_empty())
        .min_by_key(|(_, piece)| {
            let row = piece.row;
            (
                distance(row.top(), row.bottom(), position.y),
                distance(row.left(), row.right(), position.x),
            )
        });
    let Some((ix, piece)) = nearest else {
        return Err(0);
    };
    let within = point(position.x - piece.origin.x, line_height / 2.);
    match placed.line(ix).index_for_position(within, line_height) {
        Ok(index) if piece.row.contains(&position) => Ok(piece.range.start + index),
        Ok(index) | Err(index) => Err(piece.range.start + index),
    }
}

/// A text element that can be interacted with.
pub struct InteractiveText {
    element_id: ElementId,
    text: StyledText,
    click_listener:
        Option<Box<dyn Fn(&[Range<usize>], InteractiveTextClickEvent, &mut Window, &mut App)>>,
    hover_listener: Option<Box<dyn Fn(Option<usize>, MouseMoveEvent, &mut Window, &mut App)>>,
    tooltip_builder: Option<Rc<dyn Fn(usize, &mut Window, &mut App) -> Option<AnyView>>>,
    tooltip_id: Option<TooltipId>,
    clickable_ranges: Vec<Range<usize>>,
}

struct InteractiveTextClickEvent {
    mouse_down_index: usize,
    mouse_up_index: usize,
}

#[doc(hidden)]
#[derive(Default)]
pub struct InteractiveTextState {
    mouse_down_index: Rc<Cell<Option<usize>>>,
    hovered_index: Rc<Cell<Option<usize>>>,
    active_tooltip: Rc<RefCell<Option<ActiveTooltip>>>,
    long_press_tooltip_active: Rc<Cell<bool>>,
}

/// InteractiveTest is a wrapper around StyledText that adds mouse interactions.
impl InteractiveText {
    /// Creates a new InteractiveText from the given text.
    pub fn new(id: impl Into<ElementId>, text: StyledText) -> Self {
        Self {
            element_id: id.into(),
            text,
            click_listener: None,
            hover_listener: None,
            tooltip_builder: None,
            tooltip_id: None,
            clickable_ranges: Vec::new(),
        }
    }

    /// on_click is called when the user clicks on one of the given ranges, passing the index of
    /// the clicked range.
    pub fn on_click(
        mut self,
        ranges: Vec<Range<usize>>,
        listener: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.click_listener = Some(Box::new(move |ranges, event, window, cx| {
            for (range_ix, range) in ranges.iter().enumerate() {
                if range.contains(&event.mouse_down_index) && range.contains(&event.mouse_up_index)
                {
                    listener(range_ix, window, cx);
                }
            }
        }));
        self.clickable_ranges = ranges;
        self
    }

    /// on_hover is called when the mouse moves over a character within the text, passing the
    /// index of the hovered character, or None if the mouse leaves the text.
    pub fn on_hover(
        mut self,
        listener: impl Fn(Option<usize>, MouseMoveEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.hover_listener = Some(Box::new(listener));
        self
    }

    /// tooltip lets you specify a tooltip for a given character index in the string.
    pub fn tooltip(
        mut self,
        builder: impl Fn(usize, &mut Window, &mut App) -> Option<AnyView> + 'static,
    ) -> Self {
        self.tooltip_builder = Some(Rc::new(builder));
        self
    }
}

impl Element for InteractiveText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.element_id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn a11y_role(&self) -> Option<accesskit::Role> {
        Some(accesskit::Role::Label)
    }

    fn write_a11y_info(&self, node: &mut accesskit::Node) {
        node.set_value(self.text.text.to_string());
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        window.with_optional_element_state::<InteractiveTextState, _>(
            global_id,
            |interactive_state, window| {
                let mut interactive_state = interactive_state
                    .map(|interactive_state| interactive_state.unwrap_or_default());

                if let Some(interactive_state) = interactive_state.as_mut() {
                    if self.tooltip_builder.is_some() {
                        self.tooltip_id =
                            set_tooltip_on_window(&interactive_state.active_tooltip, window);
                    } else {
                        // If there is no longer a tooltip builder, remove the active tooltip.
                        interactive_state.long_press_tooltip_active.set(false);
                        interactive_state.active_tooltip.take();
                    }
                }

                self.text
                    .prepaint(None, inspector_id, bounds, state, window, cx);
                let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                (hitbox, interactive_state)
            },
        )
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let current_view = window.current_view();
        let text_layout = self.text.layout().clone();
        window.with_element_state::<InteractiveTextState, _>(
            global_id.unwrap(),
            |interactive_state, window| {
                let interactive_state = interactive_state.unwrap_or_default();
                if let Some(click_listener) = self.click_listener.take() {
                    let mouse_position = window.mouse_position();
                    if let Ok(ix) = text_layout.index_for_position(mouse_position)
                        && self
                            .clickable_ranges
                            .iter()
                            .any(|range| range.contains(&ix))
                    {
                        window.set_cursor_style(crate::CursorStyle::PointingHand, hitbox)
                    }

                    {
                        let text_layout = text_layout.clone();
                        let mouse_down = interactive_state.mouse_down_index.clone();
                        let hitbox = hitbox.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, _| {
                            if phase == DispatchPhase::Bubble
                                && hitbox.is_hovered(window)
                                && let Ok(mouse_down_index) =
                                    text_layout.index_for_position(event.position)
                            {
                                mouse_down.set(Some(mouse_down_index));
                                window.refresh();
                            }
                        });
                    }
                    let text_layout = text_layout.clone();
                    let mouse_down = interactive_state.mouse_down_index.clone();
                    let hitbox = hitbox.clone();
                    let clickable_ranges = mem::take(&mut self.clickable_ranges);
                    let mut click_start = None;
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let pressed = mouse_down.take();
                            if pressed.is_some() {
                                window.refresh();
                            }
                            click_start = pressed.filter(|_| hitbox.is_hovered(window));
                        } else if phase == DispatchPhase::Bubble
                            && let Some(mouse_down_index) = click_start.take()
                            && let Ok(mouse_up_index) =
                                text_layout.index_for_position(event.position)
                        {
                            click_listener(
                                &clickable_ranges,
                                InteractiveTextClickEvent {
                                    mouse_down_index,
                                    mouse_up_index,
                                },
                                window,
                                cx,
                            );
                        }
                    });
                }

                window.on_mouse_event({
                    let hover_listener = self.hover_listener.take();
                    let hitbox = hitbox.clone();
                    let text_layout = text_layout.clone();
                    let hovered_index = interactive_state.hovered_index.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && hitbox.is_hovered(window) {
                            let current = hovered_index.get();
                            let updated = text_layout.index_for_position(event.position).ok();
                            if current != updated {
                                hovered_index.set(updated);
                                if let Some(hover_listener) = hover_listener.as_ref() {
                                    hover_listener(updated, event.clone(), window, cx);
                                }
                                cx.notify(current_view);
                            }
                        }
                    }
                });

                if let Some(tooltip_builder) = self.tooltip_builder.clone() {
                    let active_tooltip = interactive_state.active_tooltip.clone();
                    let build_tooltip = Rc::new({
                        let tooltip_is_hoverable = false;
                        let text_layout = text_layout.clone();
                        move |window: &mut Window, cx: &mut App| {
                            text_layout
                                .index_for_position(window.mouse_position())
                                .ok()
                                .and_then(|position| tooltip_builder(position, window, cx))
                                .map(|view| (view, tooltip_is_hoverable))
                        }
                    });

                    // Use bounds instead of testing hitbox since this is called during prepaint.
                    let check_is_hovered_during_prepaint = Rc::new({
                        let source_bounds = hitbox.bounds;
                        let text_layout = text_layout.clone();
                        let pending_mouse_down = interactive_state.mouse_down_index.clone();
                        move |window: &Window| {
                            text_layout
                                .index_for_position(window.mouse_position())
                                .is_ok()
                                && source_bounds.contains(&window.mouse_position())
                                && pending_mouse_down.get().is_none()
                        }
                    });

                    let check_is_hovered = Rc::new({
                        let hitbox = hitbox.clone();
                        let text_layout = text_layout.clone();
                        let pending_mouse_down = interactive_state.mouse_down_index.clone();
                        move |window: &Window| {
                            text_layout
                                .index_for_position(window.mouse_position())
                                .is_ok()
                                && hitbox.is_hovered(window)
                                && pending_mouse_down.get().is_none()
                        }
                    });

                    register_tooltip_mouse_handlers(
                        &active_tooltip,
                        self.tooltip_id,
                        build_tooltip,
                        check_is_hovered,
                        check_is_hovered_during_prepaint,
                        interactive_state.long_press_tooltip_active.clone(),
                        None,
                        window,
                    );
                }

                self.text
                    .paint(None, inspector_id, bounds, &mut (), &mut (), window, cx);

                ((), interactive_state)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[crate::test]
    fn percentage_indent_tracks_the_available_width(cx: &mut crate::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            for mode in [WhiteSpace::Normal, WhiteSpace::Nowrap] {
                let layout = TextLayout::default();
                let mut measure = layout.measurement("abc".into(), None, window);
                measure.text_style.white_space = mode;
                measure.text_style.vn_text_indent = crate::relative(0.25);
                for width in [200., 400., 200.] {
                    let space = Size {
                        width: crate::AvailableSpace::Definite(crate::px(width)),
                        height: crate::AvailableSpace::MaxContent,
                    };
                    measure.measure(Size::default(), space, true, window, cx);
                    let line = layout.line_layout_for_index(0).unwrap();
                    assert_eq!(
                        line.unwrapped_layout.runs[0].glyphs[0].position.x,
                        crate::px(width * 0.25)
                    );
                }
            }
        });
    }

    #[crate::test]
    fn a_line_clamp_marks_the_text_it_cuts(cx: &mut crate::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let width_of = |text: &str, window: &mut Window, cx: &mut App| {
                let space = Size {
                    width: crate::AvailableSpace::MaxContent,
                    height: crate::AvailableSpace::MaxContent,
                };
                TextLayout::default()
                    .measurement(SharedString::new(text), None, window)
                    .measure(Size::default(), space, true, window, cx)
                    .width
            };
            let width = width_of("aaaa bbbb", window, cx) + px(1.);
            let shown = |text: &str, max_lines, window: &mut Window, cx: &mut App| {
                let layout = TextLayout::default();
                let mut measure = layout.measurement(SharedString::new(text), None, window);
                measure.text_style.line_clamp = Some(max_lines);
                let space = Size {
                    width: crate::AvailableSpace::Definite(width),
                    height: crate::AvailableSpace::MaxContent,
                };
                let size = measure.measure(Size::default(), space, true, window, cx);
                assert!(size.width <= width.ceil(), "{text:?} is {size:?}");
                let rows = (size.height / measure.line_height).round() as usize;
                let state = layout.0.borrow();
                let lines = state.as_ref().unwrap().lines.iter();
                (
                    lines
                        .map(|line| line.text.to_string())
                        .collect::<Vec<_>>()
                        .join("|"),
                    rows,
                )
            };
            for (text, max_lines, want, rows) in [
                ("aaaa bbbb", 1, "aaaa bbbb", 1),
                ("aaaa bbbb cccc", 2, "aaaa bbbb cccc", 2),
                ("aaaa\nbbbb", 2, "aaaa|bbbb", 2),
                ("aaaa\nbbbb", 1, "aaaa\u{2026}", 1),
                ("aaaa bbbb cccc\ndddd", 2, "aaaa bbbb cccc\u{2026}", 2),
                ("aaaa\n\nbbbb", 1, "aaaa\u{2026}", 1),
                ("aaaa\n", 1, "aaaa", 1),
                ("aaaa\n\n", 1, "aaaa\u{2026}", 1),
                ("aaaa\n\n\n", 2, "aaaa|\u{2026}", 2),
            ] {
                assert_eq!(shown(text, max_lines, window, cx), (want.to_string(), rows));
            }
            let (cut, rows) = shown("aaaa bbbb cccc bbbb dddd", 2, window, cx);
            let start = cut.strip_suffix('\u{2026}').expect("a mark");
            assert!(start.starts_with("aaaa bbbb cccc b"), "{cut}");
            assert!("aaaa bbbb cccc bbbb".starts_with(start), "{cut}");
            assert_eq!(rows, 2);
        });
    }

    #[crate::test]
    fn text_measurement_depends_only_on_its_inputs(cx: &mut crate::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let text = SharedString::from("Several words that wrap in a narrow parent");
            let narrow = Size {
                width: crate::AvailableSpace::Definite(crate::px(60.)),
                height: crate::AvailableSpace::MaxContent,
            };
            let wide = Size {
                width: crate::AvailableSpace::Definite(crate::px(2000.)),
                ..narrow
            };
            let unconstrained = Size {
                width: crate::AvailableSpace::MaxContent,
                ..narrow
            };
            // The height of the lines a layout would paint.
            let painted_height = |layout: &TextLayout| {
                layout.0.borrow().as_ref().map(|measured| {
                    measured
                        .lines
                        .iter()
                        .map(|line| line.size(measured.line_height).height)
                        .sum::<Pixels>()
                })
            };
            let fresh_size =
                |space: Size<crate::AvailableSpace>, window: &mut Window, cx: &mut App| {
                    TextLayout::default()
                        .measurement(text.clone(), None, window)
                        .measure(Size::default(), space, false, window, cx)
                };

            let layout = TextLayout::default();
            let mut measure = layout.measurement(text.clone(), None, window);
            let narrow_size = measure.measure(Size::default(), narrow, true, window, cx);
            let min_space = Size {
                width: crate::AvailableSpace::MinContent,
                ..narrow
            };
            let min_size = measure.measure(Size::default(), min_space, false, window, cx);
            assert_eq!(measure.min_content.get(), Some(min_size));
            assert_eq!(painted_height(&layout), Some(narrow_size.height));
            // An unconstrained probe measures the unwrapped text, rather than answering
            // with the size of whatever was measured before it.
            let unconstrained_size =
                measure.measure(Size::default(), unconstrained, false, window, cx);
            assert_eq!(unconstrained_size, fresh_size(unconstrained, window, cx));
            assert!(unconstrained_size.width > narrow_size.width);
            assert!(unconstrained_size.height < narrow_size.height);

            // Probes don't replace the lines kept for painting; the final measurement does.
            assert_eq!(painted_height(&layout), Some(narrow_size.height));
            let wide_size = measure.measure(Size::default(), wide, false, window, cx);
            assert!(wide_size.height < narrow_size.height);
            assert_eq!(painted_height(&layout), Some(narrow_size.height));
            measure.measure(Size::default(), wide, true, window, cx);
            assert_eq!(painted_height(&layout), Some(wide_size.height));

            // A measure with the same inputs takes over the lines, and measures the same
            // as one measuring from scratch.
            let next_layout = TextLayout::default();
            let mut next = next_layout.measurement(text.clone(), None, window);
            assert!(next.reuse_measurement(&mut measure, window.text_system()));
            assert_eq!(next.min_content.get(), Some(min_size));
            assert_eq!(painted_height(&next_layout), Some(wide_size.height));
            for space in [narrow, wide, unconstrained] {
                assert_eq!(
                    next.measure(Size::default(), space, false, window, cx),
                    fresh_size(space, window, cx)
                );
            }

            let previous_line = next_layout.line_layout_for_index(0).unwrap();
            let resized = Size {
                width: crate::AvailableSpace::Definite(crate::px(1000.)),
                ..wide
            };
            assert_eq!(
                next.measure(Size::default(), resized, true, window, cx),
                wide_size
            );
            let line = next_layout.line_layout_for_index(0).unwrap();
            assert_eq!(previous_line.wrap_width, Some(crate::px(2000.)));
            assert_eq!(line.wrap_width, Some(crate::px(1000.)));
            assert!(Arc::ptr_eq(
                &previous_line.unwrapped_layout,
                &line.unwrapped_layout
            ));
            assert_eq!(
                next.measure(Size::default(), narrow, true, window, cx),
                narrow_size
            );
            assert_eq!(painted_height(&next_layout), Some(narrow_size.height));

            let mut changed = TextLayout::default().measurement("Other text".into(), None, window);
            assert!(!changed.reuse_measurement(&mut next, window.text_system()));
            assert!(changed.min_content.get().is_none());
        });
    }

    #[crate::test]
    fn a_font_load_measures_only_the_text_that_names_it_again(cx: &mut crate::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            let measured = |families: &[&str], window: &mut Window, cx: &mut App| {
                let mut measure = TextLayout::default().measurement("abc".into(), None, window);
                let (first, rest) = families.split_first().unwrap();
                measure.text_style.font_family = first.to_string().into();
                measure.text_style.font_fallbacks = Some(crate::FontFallbacks::from_fonts(
                    rest.iter().map(|family| family.to_string()).collect(),
                ));
                measure.runs = vec![measure.text_style.to_run(3)];
                measure.measure(
                    Size::default(),
                    Size::new(
                        crate::AvailableSpace::MaxContent,
                        crate::AvailableSpace::MaxContent,
                    ),
                    true,
                    window,
                    cx,
                );
                measure
            };
            let families: [&[&str]; 3] = [&["Later"], &["Arial", "later"], &["Arial"]];
            let load = |window: &mut Window, family: &str| {
                let family = SharedString::from(family.to_owned());
                window
                    .text_system()
                    .update_composed_families(Vec::new(), &[family]);
            };
            for (list, reused) in families.into_iter().zip([false, false, true]) {
                let mut before = measured(list, window, cx);
                load(window, "Other");
                let mut after = measured(list, window, cx);
                assert!(after.reuse_measurement(&mut before, window.text_system()));
                load(window, "Later");
                let mut later = measured(list, window, cx);
                assert_eq!(
                    later.reuse_measurement(&mut after, window.text_system()),
                    reused,
                    "{list:?}"
                );
            }
            let mut before = measured(&["Arial"], window, cx);
            window.text_system().add_fonts(Vec::new()).unwrap();
            let mut after = measured(&["Arial"], window, cx);
            assert!(!after.reuse_measurement(&mut before, window.text_system()));
        });
    }

    #[test]
    fn test_into_element_for() {
        use crate::{ParentElement as _, SharedString, div};
        use std::borrow::Cow;

        let _ = div().child("static str");
        let _ = div().child("String".to_string());
        let _ = div().child(Cow::Borrowed("Cow"));
        let _ = div().child(SharedString::from("SharedString"));
    }

    #[test]
    fn text_macro_id() {
        // one call to `text!` = one id
        fn make_text_stable_id(happy: bool) -> Text {
            text!(if happy { "happy" } else { "sad" })
        }

        // two calls to `text!` = two ids
        fn make_text_unstable_id(happy: bool) -> Text {
            if happy { text!("happy") } else { text!("sad") }
        }

        assert_eq!(make_text_stable_id(false).id, make_text_stable_id(true).id);
        assert_ne!(
            make_text_unstable_id(false).id,
            make_text_unstable_id(true).id
        );
    }

    /// vue-native fork: text reports its first baseline, so a baseline-aligned row lines up
    /// texts of different sizes by their baselines rather than by their bottom edges.
    struct BaselineRow {
        bounds: std::rc::Rc<std::cell::RefCell<Vec<Bounds<Pixels>>>>,
    }

    impl crate::Render for BaselineRow {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut crate::Context<Self>,
        ) -> impl crate::IntoElement {
            use crate::{ParentElement as _, Styled as _, canvas, div, px};
            let item = |size: f32, line: f32| {
                let bounds = self.bounds.clone();
                div()
                    .relative()
                    .text_size(px(size))
                    .line_height(px(line))
                    .child("Ag")
                    .child(
                        canvas(move |b, _, _| bounds.borrow_mut().push(b), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
            };
            div()
                .flex()
                .items_baseline()
                .child(item(30., 40.))
                .child(item(12., 40.))
        }
    }

    #[crate::test]
    fn texts_of_two_sizes_share_a_baseline(cx: &mut crate::TestAppContext) {
        use crate::{AppContext as _, px};
        let bounds = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let window = cx.add_window({
            let bounds = bounds.clone();
            move |_, _| BaselineRow { bounds }
        });
        cx.update_window(crate::AnyWindowHandle::from(window), |_, window, cx| {
            window.draw(cx).clear(cx)
        })
        .unwrap();
        let cx_text = cx.update(|cx| cx.text_system().clone());
        let baseline = |size: f32| {
            let font = cx_text.resolve_font(&crate::font(".SystemUIFont"));
            let (ascent, descent) = (
                cx_text.ascent(font, px(size)).abs(),
                cx_text.descent(font, px(size)).abs(),
            );
            (px(40.) - ascent - descent) / 2. + ascent
        };
        let b = bounds.borrow();
        let (big, small) = (b[0], b[1]);
        let apart = (big.origin.y + baseline(30.)) - (small.origin.y + baseline(12.));
        assert!(apart.abs() <= px(0.5), "baselines {apart:?} apart");
        assert!(small.origin.y > big.origin.y, "the small text sits lower");
    }
}
