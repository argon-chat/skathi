//! sk-css: lightningcss parses stylesheets, parcel_selectors matches them against the retained
//! tree, and the cascade folds matched rules into per-state `gpui::StyleRefinement`s that the
//! renderer installs into gpui's state ladder (base / focus / focus-visible / hover / active).
//! - The cascade runs once per tree mutation, never inside gpui's per-frame style computation;
//!   interaction states never round-trip through JS.
//! - `:disabled` / `:checked` are not ladder states: the element property is the state, so they
//!   fold into the base bucket.
//! - Selectors the matcher cannot run (`:has()`, unflattened nesting, `:nth-child(.. of S)`) panic
//!   inside parcel_selectors, so they are probed and rejected at compile time with a diagnostic.

pub mod anchor;
mod animator;
mod calc_size;
pub mod catalog;
pub mod container;
#[cfg(test)]
mod container_tests;
mod corner_shape;
pub mod diagnostics;
mod dynamic_range;
mod element;
#[cfg(test)]
mod em_tests;
mod filter;
mod font_axes;
mod functions;
pub mod haptics;
mod has;
mod keyframes;
mod layers;
mod mapper;
mod media;
mod path_data;
pub mod perf;
mod prefix;
mod registered;
mod rgb_space;
mod share;
mod siblings;
mod state_groups;
pub use siblings::SiblingValues;
pub mod snap;
mod spring;
mod text_box;
pub mod timeline;
mod token;
mod transition;
mod vars;
pub mod view_transition;

use std::rc::Rc;

use gpui::{Refineable, StyleRefinement};
use lightningcss::declaration::DeclarationBlock;
use lightningcss::rules::CssRule;
use lightningcss::selector::{PseudoClass, Selector};
use lightningcss::stylesheet::{ParserOptions, StyleSheet};
use parcel_selectors::context::{MatchingContext, MatchingMode, QuirksMode};
use parcel_selectors::matching::matches_selector;
use parcel_selectors::parser::Component;

pub use animator::{
    script_keyframes, strip_transitioned, AnimEvent, AnimEventKind, Animator, Attachment,
    BoxMotion, Moved, Sampled, ScriptClock, ScriptFrame, ScriptKeyframeNotes, ScriptSample,
    ScriptTiming, ScrollKey, Tween,
};
pub use corner_shape::to_css as corner_shape_css;
pub use dynamic_range::{DynamicRangeLimit, CONSTRAINED_HEADROOM};
pub use element::{Interaction, MatchDom, PEER_PARENT};
pub use font_axes::{
    font_style_css, font_variations, font_variations_css, font_width_css, font_width_percent,
};
#[doc(hidden)]
pub use keyframes::AnimationDeclarations;
pub use keyframes::{
    AnimationPatch, AnimationSpec, Direction as AnimationDirection, FillMode, Keyframe, Keyframes,
    PlayState,
};
pub fn css_string(value: &str) -> String {
    let mut out = String::new();
    cssparser::serialize_string(value, &mut out).unwrap();
    out
}

pub use filter::filter_css;
pub use mapper::css_above_white;
pub use mapper::mesh_gradient_css;
pub use mapper::COLOR_SCHEME;

/// The inherited sampling keyword for a native surface.
pub fn image_rendering(vars: &Vars) -> &'static str {
    if vars
        .get(mapper::IMAGE_RENDERING)
        .is_some_and(|v| v.eq_ignore_ascii_case("pixelated"))
    {
        "pixelated"
    } else {
        "auto"
    }
}
pub use mapper::{
    accepts_declaration, font_aspect, noting_viewport_units, parse_inline, parse_inline_full,
    parse_inline_style, parse_inline_with_transitions, rem_basis, set_font_aspect_source,
    set_font_metric_source, set_font_source, set_normal_line_height_source, set_rem_basis,
    set_underline_thickness_source, set_viewport_basis, set_web_font_families, take_font_misses,
    uses_viewport_units, viewport_basis, BackgroundLayer, BackgroundSize, BackgroundUrl,
    CurrentColorTargets, Decls, Extras, FontCandidate, FontRelativeMetrics, InlineMotion,
    InlinePriority, InlineStyle, LineBasis, ListMarker, MaskBox, MaskClips, MaskCompositing,
    MaskImages, MaskLayer, MaskPatch, MaskStack, ObjectFit, OverscrollBehavior, PaintLayer,
    RadiusInherit, ScrollbarGutter, ScrollbarWidth, SvgPaint, TextFill, TextTransform, TileLength,
    TouchAction, UserSelect, VerticalAlign, WhiteSpaceMode, WindowControl, WindowDrag,
    INITIAL_REM_BASIS, INITIAL_VIEWPORT_BASIS,
};
pub use mapper::{
    box_shadow_css, parse_color, parse_color_in, rotate_css, scale_css, set_composed_font_families,
    text_shadow_css, transform_css, translate_css,
};
pub use mapper::{svg_length_text, svg_user_length};
pub use media::{
    match_media, match_media_with_demand, ComputePressure, Contrast, DisplayMode, Env, PowerScheme,
};
#[doc(hidden)]
pub use registered::{CustomAnimationContext, Registration};
pub use rgb_space::{convert_rgb, from_linear, to_linear, RgbSpace};
pub use spring::{Spring, SpringShape};
pub use text_box::{FieldSizing, LayoutValue, TextBoxEdge, TextBoxMetrics, TextBoxTrim};
pub use token::Token;
pub use transition::{
    covered, parse_easing, spec_for, uses_text_transition, Delay, Easing, LayoutTransition,
    StepPosition, TransitionProperty, TransitionSpec, ANIMATABLE_COUNT,
};
pub use vars::{VarChanges, Vars};

/// These are exactly the states gpui's own interactivity ladder can pick live, in gpui's
/// application order (later wins — see `Interactivity::compute_style_internal`).
const STATE_FOCUS: u8 = 1;
const STATE_FOCUS_VISIBLE: u8 = 2;
const STATE_HOVER: u8 = 4;
const STATE_ACTIVE: u8 = 8;
const STATE_FOCUS_WITHIN: u8 = 16;

const STATE_RUNGS: usize = 5;

/// Selects the gpui style bucket for a compound naming one or more interaction states.
fn rung_of(states: u8) -> Option<usize> {
    match states {
        0 => None,
        s if s & STATE_ACTIVE != 0 => Some(0),
        s if s & STATE_HOVER != 0 => Some(1),
        s if s & STATE_FOCUS_VISIBLE != 0 => Some(2),
        s if s & STATE_FOCUS != 0 => Some(3),
        _ => Some(4),
    }
}

const STATE_INTERACTIONS: [(u8, Interaction); 5] = [
    (STATE_HOVER, Interaction::Hover),
    (STATE_ACTIVE, Interaction::Active),
    (STATE_FOCUS, Interaction::Focus),
    (STATE_FOCUS_VISIBLE, Interaction::FocusVisible),
    (STATE_FOCUS_WITHIN, Interaction::FocusWithin),
];

/// The states that hold whenever a rung's own state does.
fn rung_implies(rung: usize) -> u8 {
    match rung {
        0 => STATE_ACTIVE,
        1 => STATE_HOVER,
        2 => STATE_FOCUS_VISIBLE | STATE_FOCUS | STATE_FOCUS_WITHIN,
        3 => STATE_FOCUS | STATE_FOCUS_WITHIN,
        _ => STATE_FOCUS_WITHIN,
    }
}

/// A folded state bucket: one of the element's own rungs, or one of its group (ancestor) rungs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Own(usize),
    Group(usize),
}

impl Slot {
    /// The order the renderer applies the buckets in, weakest first: hover (own and group) is
    /// folded into the element's style at build, the group focus buckets after it, then gpui's
    /// focus rungs, group active and active.
    fn position(self) -> u8 {
        match self {
            Slot::Group(1) => 0,
            Slot::Own(1) => 1,
            Slot::Group(4) => 2,
            Slot::Group(3) => 3,
            Slot::Group(2) => 4,
            Slot::Own(4) => 5,
            Slot::Own(3) => 6,
            Slot::Own(2) => 7,
            Slot::Group(_) => 8,
            Slot::Own(_) => 9,
        }
    }
}

/// The states a rule's declarations wait for: on the element itself, and on a group ancestor.
#[derive(Clone, Copy, Default)]
struct Need {
    own: u8,
    anchor: Option<(u64, u8)>,
}

impl Need {
    /// What is left once `slot` applies (anchored at `slot_anchor` for a group slot).
    fn beyond(self, slot: Slot, slot_anchor: Option<u64>) -> Need {
        let (own, on_ancestors) = match slot {
            // The hover path and focus-within run up through every ancestor.
            Slot::Own(rung) => (
                rung_implies(rung),
                match rung {
                    0 => 0,
                    1 => STATE_HOVER,
                    _ => STATE_FOCUS_WITHIN,
                },
            ),
            Slot::Group(_) => (0, 0),
        };
        let anchor = self.anchor.and_then(|(key, states)| {
            let held = match slot {
                Slot::Group(rung) if slot_anchor == Some(key) => rung_implies(rung),
                _ => on_ancestors,
            };
            let rest = states & !held;
            (rest != 0).then_some((key, rest))
        });
        Need {
            own: self.own & !own,
            anchor,
        }
    }

    fn is_empty(self) -> bool {
        self.own == 0 && self.anchor.is_none()
    }

    /// Whether every state holds now; each one read is added to `watch`, so the element is folded
    /// again when it changes.
    fn holds<D: MatchDom>(self, node: &D, watch: &mut Vec<(u64, Interaction)>) -> bool {
        let mut note = |key: u64, state: Interaction| {
            if !watch.contains(&(key, state)) {
                watch.push((key, state));
            }
        };
        let mut all = true;
        for (bit, state) in STATE_INTERACTIONS {
            if self.own & bit != 0 {
                note(node.key(), state);
                all &= node.generated_interaction(state);
            }
        }
        if let Some((key, states)) = self.anchor {
            let anchor = std::iter::successors(node.parent(), |n| n.parent())
                .take(1024)
                .find(|n| n.key() == key);
            for (bit, state) in STATE_INTERACTIONS {
                if states & bit != 0 {
                    note(key, state);
                    all &= anchor.is_some_and(|n| n.generated_interaction(state));
                }
            }
        }
        all
    }
}

/// Folds a later rule into a bucket the renderer applies after the rule's own, so that it still
/// wins there. A bucket whose state does not imply the rule's takes it only while the rule's
/// states hold, and only when it changes something the bucket sets. Returns whether it was folded.
fn fold_over<D: MatchDom>(
    need: Need,
    node: &D,
    bucket: &mut StyleRefinement,
    watch: &mut Vec<(u64, Interaction)>,
    live: &mut bool,
    apply: impl FnOnce(&mut StyleRefinement),
) -> bool {
    if need.is_empty() {
        apply(bucket);
        return true;
    }
    if !D::CASCADE_STATE {
        return false;
    }
    let mut over = bucket.clone();
    apply(&mut over);
    let mut kept = over.clone();
    kept.refine(bucket);
    if kept == over {
        return false;
    }
    *live = true;
    if need.holds(node, watch) {
        *bucket = over;
        return true;
    }
    false
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ComputedStates {
    pub effective_zoom: Option<f32>,
    pub base: Rc<StyleRefinement>,
    pub hover: Option<Rc<StyleRefinement>>,
    pub active: Option<Rc<StyleRefinement>>,
    /// `:focus` — gpui's `.focus()` rung. A node that has one MUST be given a tracked focus handle
    /// by the renderer, or gpui has nothing to key it on.
    pub focus: Option<Rc<StyleRefinement>>,
    pub focus_visible: Option<Rc<StyleRefinement>>,
    pub focus_within: Option<Rc<StyleRefinement>>,
    pub group_hover: Option<(u64, Rc<StyleRefinement>)>,
    pub group_active: Option<(u64, Rc<StyleRefinement>)>,
    /// `:focus`, `:focus-visible` and `:focus-within` on an ancestor compound, folded at render.
    pub group_focus: Option<Rc<GroupFocus>>,
    /// An interaction refinement contains more than paint-only background, color or opacity.
    pub state_may_change_geometry: bool,
    pub transitions: Rc<Vec<TransitionSpec>>,
    pub starting_style: Option<Rc<ComputedStates>>,
    pub sibling_values: SiblingValues,
    pub animations: Rc<Vec<AnimationSpec>>,
    pub extras: Extras,
    pub before: Option<Rc<PseudoBox>>,
    pub after: Option<Rc<PseudoBox>>,
    pub generated_dependencies: Option<Rc<Vec<(u64, Interaction)>>>,
    /// Interaction changes that can replace this element's custom declarations.
    pub custom_state_dependencies: Option<Rc<Vec<(u64, Interaction)>>>,
    #[doc(hidden)]
    pub variable_input_rules: Option<Rc<Vec<u32>>>,
    /// A sizing comparison read the containing block's percentage basis.
    pub percentage_sizing: bool,
    /// A matched declaration was compiled against the viewport or read it during the cascade.
    pub viewport_units: bool,
    pub placeholder: Option<Rc<StyleRefinement>>,
    /// Only `background-color` reaches the widget: gpui's selection is a quad behind the glyphs.
    pub selection: Option<Rc<StyleRefinement>>,
    pub marker: Option<Rc<StyleRefinement>>,
    pub details_content: Option<Rc<StyleRefinement>>,
    pub file_selector_button: Option<Rc<StyleRefinement>>,
    pub editor_parts: Option<Rc<Vec<EditorPartStyle>>>,
    pub range_track: Option<Rc<ControlPseudo>>,
    pub range_thumb: Option<Rc<ControlPseudo>>,
    pub color_swatch: Option<Rc<ControlPseudo>>,
    pub color_swatch_wrapper: Option<Rc<ControlPseudo>>,
    pub date_parts: Option<Rc<[Option<Rc<ControlPseudo>>; DatePart::COUNT]>>,
    pub inner_spin_button: Option<Rc<ControlPseudo>>,
    /// Children read this one, so the restyle pass must walk in document order.
    pub vars: Rc<Vars>,
    #[doc(hidden)]
    pub custom_animation: Option<Rc<CustomAnimationContext>>,
    /// The effective color, including inheritance, used to resolve currentColor.
    pub color: Option<gpui::Hsla>,
    pub font_size: f32,
    pub computed_font: gpui::Font,
    pub line_basis: LineBasis,
    #[doc(hidden)]
    pub keyframe_parent: Option<Rc<KeyframeParent>>,
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct KeyframeParent {
    size: f32,
    line: LineBasis,
    font: gpui::Font,
}

thread_local! {
    static KEYFRAME_PARENT: std::cell::RefCell<Option<Rc<KeyframeParent>>> = const { std::cell::RefCell::new(None) };
}

fn parent_relative_property(name: &str) -> bool {
    matches!(name, "font-size" | "line-height" | "font")
}

fn with_keyframe_basis<R>(name: &str, f: impl FnOnce() -> R) -> R {
    if parent_relative_property(name) {
        if let Some(parent) = KEYFRAME_PARENT.with(|slot| slot.borrow().clone()) {
            let _line = mapper::LineScope::enter(parent.line, parent.size);
            return mapper::with_font_face(&parent.font, || {
                mapper::with_font_basis(parent.size, f)
            });
        }
    }
    f()
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupFocus {
    pub focus: Option<(u64, Rc<StyleRefinement>)>,
    pub focus_visible: Option<(u64, Rc<StyleRefinement>)>,
    pub focus_within: Option<(u64, Rc<StyleRefinement>)>,
}

impl GroupFocus {
    fn of(
        focus: Option<(u64, StyleRefinement)>,
        focus_visible: Option<(u64, StyleRefinement)>,
        focus_within: Option<(u64, StyleRefinement)>,
    ) -> Option<Rc<Self>> {
        let wrap = |b: Option<(u64, StyleRefinement)>| b.map(|(key, r)| (key, Rc::new(r)));
        (focus.is_some() || focus_visible.is_some() || focus_within.is_some()).then(|| {
            Rc::new(GroupFocus {
                focus: wrap(focus),
                focus_visible: wrap(focus_visible),
                focus_within: wrap(focus_within),
            })
        })
    }

    pub fn anchors(&self) -> impl Iterator<Item = u64> + '_ {
        [&self.focus, &self.focus_visible, &self.focus_within]
            .into_iter()
            .flatten()
            .map(|(key, _)| *key)
    }

    /// Folds the buckets whose anchor is in the state, weakest first as on the element's own ladder.
    pub fn fold(&self, into: &mut StyleRefinement, holds: impl Fn(u64, Interaction) -> bool) {
        use gpui::Refineable as _;
        for (key, state, style) in self.rungs() {
            if holds(key, state) {
                into.refine(style);
            }
        }
    }

    pub fn rungs(&self) -> impl Iterator<Item = (u64, Interaction, &Rc<StyleRefinement>)> {
        [
            (&self.focus_within, Interaction::FocusWithin),
            (&self.focus, Interaction::Focus),
            (&self.focus_visible, Interaction::FocusVisible),
        ]
        .into_iter()
        .filter_map(|(bucket, state)| bucket.as_ref().map(|(key, style)| (*key, state, style)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePart {
    Indicator,
    Edit,
    Fields,
    Text,
    Year,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
    AmPm,
    Millisecond,
}
impl DatePart {
    const COUNT: usize = Self::Millisecond as usize + 1;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PseudoElement {
    Before,
    After,
    /// Not a generated box: it styles the placeholder STRING the native text-input widget paints,
    /// so it folds into its own refinement and the renderer reads `text.color` off it.
    Placeholder,
    Selection,
    FileSelectorButton,
    Marker,
    DetailsContent,
    RangeTrack,
    RangeThumb,
    ColorSwatch,
    ColorSwatchWrapper,
    InnerSpinButton,
    Date(DatePart),
    /// `<sk-editor>`'s `::mark(name)`, `::line(name)`, `::decoration(name)`, `::gutter`,
    /// `::gutter(name)` and `::line-number`: styles for the runs, lines and gutter the editor
    /// paints, keyed by name (empty for the bare forms).
    EditorPart(EditorPartKind, &'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditorPartKind {
    Mark,
    Line,
    Decoration,
    Gutter,
    LineNumber,
}

/// One `::mark()` / `::line()` / `::decoration()` rule set, folded.
#[derive(Clone, Debug, PartialEq)]
pub struct EditorPartStyle {
    pub kind: EditorPartKind,
    pub name: &'static str,
    pub style: Rc<StyleRefinement>,
}

/// Part names live as long as the stylesheets that name them, which is the process in practice.
fn intern_part(name: &str) -> &'static str {
    thread_local! {
        static NAMES: std::cell::RefCell<std::collections::HashSet<&'static str>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    NAMES.with(|n| {
        let mut n = n.borrow_mut();
        if let Some(&s) = n.get(name) {
            return s;
        }
        let s: &'static str = Box::leak(name.to_owned().into_boxed_str());
        n.insert(s);
        s
    })
}

impl PseudoElement {
    fn control_index(self) -> Option<usize> {
        match self {
            Self::RangeTrack => Some(0),
            Self::RangeThumb => Some(1),
            Self::ColorSwatch => Some(2),
            Self::ColorSwatchWrapper => Some(3),
            Self::InnerSpinButton => Some(4),
            Self::Date(part) => Some(5 + part as usize),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ControlPseudo {
    pub base: Rc<StyleRefinement>,
    pub extras: Extras,
    pub states: [Option<(Rc<StyleRefinement>, Extras)>; STATE_RUNGS],
}

impl ControlPseudo {
    pub fn resolve(
        &self,
        active: bool,
        hover: bool,
        focus_visible: bool,
        focus: bool,
        focus_within: bool,
    ) -> (&StyleRefinement, &Extras) {
        for (index, on) in [active, hover, focus_visible, focus, focus_within]
            .into_iter()
            .enumerate()
        {
            if on {
                if let Some((style, extras)) = &self.states[index] {
                    return (style, extras);
                }
            }
        }
        (&self.base, &self.extras)
    }
}

struct ControlFold {
    slots: Vec<(StyleRefinement, Extras)>,
    states: [bool; STATE_RUNGS],
}

impl Default for ControlFold {
    fn default() -> Self {
        Self {
            slots: (0..=STATE_RUNGS).map(|_| Default::default()).collect(),
            states: [false; STATE_RUNGS],
        }
    }
}

impl ControlFold {
    fn finish(self) -> Rc<ControlPseudo> {
        let mut slots = self.slots.into_iter();
        let (base, extras) = slots.next().expect("base control style");
        let states = std::array::from_fn(|index| {
            let (style, extras) = slots.next().expect("control state");
            self.states[index].then(|| (Rc::new(style), extras))
        });
        Rc::new(ControlPseudo {
            base: Rc::new(base),
            extras,
            states,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PseudoBox {
    pub content: Rc<str>,
    pub style: Rc<StyleRefinement>,
    pub extras: Extras,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InheritedRadii {
    lengths: [Option<gpui::AbsoluteLength>; 4],
    relative: [Option<Option<gpui::VnCornerRadius>>; 4],
    shapes: [Option<gpui::CornerShape>; 4],
}

impl InheritedRadii {
    pub fn of(style: &StyleRefinement) -> Self {
        let (c, v, s) = (
            &style.corner_radii,
            &style.vn_corner_radii,
            &style.vn_corner_shapes,
        );
        Self {
            lengths: [c.top_left, c.top_right, c.bottom_right, c.bottom_left],
            relative: [v.top_left, v.top_right, v.bottom_right, v.bottom_left],
            shapes: [s.top_left, s.top_right, s.bottom_right, s.bottom_left],
        }
    }

    fn fill(&self, style: &mut StyleRefinement, corners: u8) {
        let (c, v, s) = (
            &mut style.corner_radii,
            &mut style.vn_corner_radii,
            &mut style.vn_corner_shapes,
        );
        let slots = [
            (&mut c.top_left, &mut v.top_left, &mut s.top_left),
            (&mut c.top_right, &mut v.top_right, &mut s.top_right),
            (
                &mut c.bottom_right,
                &mut v.bottom_right,
                &mut s.bottom_right,
            ),
            (&mut c.bottom_left, &mut v.bottom_left, &mut s.bottom_left),
        ];
        for (i, (length, relative, shape)) in slots.into_iter().enumerate() {
            if corners & (1 << i) != 0 {
                *length = Some(self.lengths[i].unwrap_or(gpui::px(0.).into()));
                *relative = Some(self.relative[i].flatten());
            }
            if corners & corner_shape::inherit_bit(i) != 0 {
                *shape = Some(self.shapes[i].unwrap_or_default());
            }
        }
    }
}

/// `radius_inherit` is shared by every rung but filled into the base style only, so `.x:hover {
/// border-radius: 8px }` must not cancel `.x { border-radius: inherit }` outside the hover.
fn keep_base_radius_inherit(
    extras: &mut Extras,
    before: RadiusInherit,
    diagnostics: &mut Vec<String>,
) {
    if extras.radius_inherit.inherit & !before.inherit != 0 {
        mapper::once(
            diagnostics,
            "`border-radius: inherit` in a :hover/:focus/:active (or group-) rule is not \
             applied (v1): the parent's radius is inherited into the element's base style \
             only. Declare the inherit without the state"
                .to_string(),
        );
    }
    extras.radius_inherit = before;
}

type SvgBase = (
    Option<SvgPaint>,
    Option<SvgPaint>,
    Option<Rc<Vec<(&'static str, Rc<str>)>>>,
);

fn svg_base(extras: &Extras) -> SvgBase {
    (extras.fill, extras.stroke, extras.svg_presentation.clone())
}

/// `Extras` have no state ladder, so a state rule's SVG paint would be drawn all the time
/// (`.btn:hover svg { fill: red }` a red icon at rest).
fn keep_base_svg_paint(extras: &mut Extras, before: SvgBase, diagnostics: &mut Vec<String>) {
    let (fill, stroke, presentation) = before;
    if extras.fill != fill || extras.stroke != stroke || extras.svg_presentation != presentation {
        mapper::once(
            diagnostics,
            "`fill`, `stroke` and the other SVG presentation properties in a \
             :hover/:focus/:active (or group-) rule are not applied (v1): they are drawn into \
             the <svg>'s rasterised document from the base state only. Toggle a class instead"
                .to_string(),
        );
    }
    extras.fill = fill;
    extras.stroke = stroke;
    extras.svg_presentation = presentation;
}

pub fn inherits_box_paint(states: &ComputedStates) -> bool {
    let inherits = |s: &StyleRefinement| {
        let b = &s.vn_inherit_border;
        s.vn_inherit_background == Some(true)
            || s.vn_inherit_outline == Some(true)
            || [b.top, b.right, b.bottom, b.left].contains(&Some(true))
    };
    inherits(&states.base)
        || states.group_focus.as_ref().is_some_and(|group| {
            [&group.focus, &group.focus_visible, &group.focus_within]
                .into_iter()
                .flatten()
                .any(|(_, v)| inherits(v))
        })
        || [
            states.hover.as_deref(),
            states.focus.as_deref(),
            states.focus_within.as_deref(),
            states.focus_visible.as_deref(),
            states.active.as_deref(),
            states.group_hover.as_ref().map(|v| v.1.as_ref()),
            states.group_active.as_ref().map(|v| v.1.as_ref()),
        ]
        .into_iter()
        .flatten()
        .any(inherits)
}

fn inherit_paint(
    style: &mut Rc<StyleRefinement>,
    parent: Option<&StyleRefinement>,
    current: Option<gpui::Hsla>,
) {
    let sides = &style.vn_inherit_border;
    let inherit = [sides.top, sides.right, sides.bottom, sides.left];
    if !inherit.contains(&Some(true))
        && style.vn_inherit_background != Some(true)
        && style.vn_inherit_outline != Some(true)
    {
        return;
    }
    let current = current.unwrap_or_else(gpui::black);
    let r = Rc::make_mut(style);
    if r.vn_inherit_background == Some(true) {
        r.background = parent
            .and_then(|p| p.background.clone())
            .or_else(|| Some(gpui::Fill::Color(gpui::transparent_black().into())));
    }
    if r.vn_inherit_outline == Some(true) {
        if let Some(ring) = &mut r.vn_outline {
            ring.color = parent
                .and_then(|p| p.vn_outline)
                .map_or(current, |o| o.color);
        }
    }
    let uniform = parent.and_then(|p| p.border_color).unwrap_or(current);
    let colors = parent.map(|p| &p.vn_border_colors);
    let b = &mut r.vn_border_colors;
    for (flag, (slot, color)) in inherit.into_iter().zip([
        (&mut b.top, colors.and_then(|b| b.top)),
        (&mut b.right, colors.and_then(|b| b.right)),
        (&mut b.bottom, colors.and_then(|b| b.bottom)),
        (&mut b.left, colors.and_then(|b| b.left)),
    ]) {
        if flag == Some(true) {
            *slot = Some(Some(color.flatten().unwrap_or(uniform)));
        }
    }
    if inherit[0] == Some(true) {
        r.border_color = b.top.flatten();
    }
}

/// Fill explicit color inheritance after a cached rule fold, including generated boxes.
pub fn resolve_inherited_paint(
    states: &mut ComputedStates,
    parent: Option<&StyleRefinement>,
    current: Option<gpui::Hsla>,
) {
    inherit_paint(&mut states.base, parent, current);
    for style in [
        &mut states.hover,
        &mut states.active,
        &mut states.focus,
        &mut states.focus_visible,
        &mut states.focus_within,
    ]
    .into_iter()
    .flatten()
    {
        inherit_paint(style, parent, current);
    }
    for (_, style) in [&mut states.group_hover, &mut states.group_active]
        .into_iter()
        .flatten()
    {
        inherit_paint(style, parent, current);
    }
    if let Some(group) = &mut states.group_focus {
        let group = Rc::make_mut(group);
        for (_, style) in [
            &mut group.focus,
            &mut group.focus_visible,
            &mut group.focus_within,
        ]
        .into_iter()
        .flatten()
        {
            inherit_paint(style, parent, current);
        }
    }
    for slot in [&mut states.before, &mut states.after]
        .into_iter()
        .flatten()
    {
        let mut style = slot.style.clone();
        inherit_paint(&mut style, Some(&states.base), states.color);
        if !Rc::ptr_eq(&style, &slot.style) {
            Rc::make_mut(slot).style = style;
        }
    }
}

pub fn resolve_inherited_radii(
    states: &mut ComputedStates,
    parent: InheritedRadii,
) -> InheritedRadii {
    let corners = states.extras.radius_inherit.inherit;
    if corners != 0 {
        parent.fill(Rc::make_mut(&mut states.base), corners);
    }
    let own = InheritedRadii::of(&states.base);
    for slot in [&mut states.before, &mut states.after]
        .into_iter()
        .flatten()
    {
        let corners = slot.extras.radius_inherit.inherit;
        if corners != 0 {
            own.fill(Rc::make_mut(&mut Rc::make_mut(slot).style), corners);
        }
    }
    own
}

impl ComputedStates {
    /// Resolves animation lengths against the target's computed text style.
    pub fn with_text_basis<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<Rc<KeyframeParent>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                KEYFRAME_PARENT.set(self.0.take());
            }
        }
        let _parent = Restore(KEYFRAME_PARENT.replace(self.keyframe_parent.clone()));
        let _line = mapper::LineScope::enter(self.line_basis, self.font_size);
        mapper::with_font_face(&self.computed_font, || {
            mapper::with_font_basis(self.font_size, f)
        })
    }

    /// True when the renderer has to give this node a focus handle for gpui to have anything to
    /// hang the focus rungs on.
    pub fn needs_focus_handle(&self) -> bool {
        self.focus.is_some()
            || self.focus_visible.is_some()
            || (2..STATE_RUNGS).any(|rung| self.control_state(rung))
    }

    pub fn control_state(&self, rung: usize) -> bool {
        [
            &self.range_track,
            &self.range_thumb,
            &self.color_swatch,
            &self.color_swatch_wrapper,
        ]
        .into_iter()
        .flatten()
        .chain(
            self.date_parts
                .iter()
                .flat_map(|parts| parts.iter().flatten()),
        )
        .any(|part| part.states[rung].is_some())
    }

    /// The state buckets in the order they paint, each with the element whose state it waits for;
    /// `own` is this element.
    pub fn rungs(
        &self,
        own: u64,
    ) -> impl Iterator<Item = (u64, Interaction, &Rc<StyleRefinement>)> {
        use Interaction::*;
        fn group(
            bucket: &Option<(u64, Rc<StyleRefinement>)>,
        ) -> (u64, Option<&Rc<StyleRefinement>>) {
            bucket
                .as_ref()
                .map_or((0, None), |(key, style)| (*key, Some(style)))
        }
        let own = |bucket| (own, bucket);
        [
            (Hover, group(&self.group_hover)),
            (Hover, own(self.hover.as_ref())),
        ]
        .into_iter()
        .filter_map(|(state, (key, style))| Some((key, state, style?)))
        .chain(self.group_focus.iter().flat_map(|g| g.rungs()))
        .chain(
            [
                (FocusWithin, own(self.focus_within.as_ref())),
                (Focus, own(self.focus.as_ref())),
                (FocusVisible, own(self.focus_visible.as_ref())),
                (Active, group(&self.group_active)),
                (Active, own(self.active.as_ref())),
            ]
            .into_iter()
            .filter_map(|(state, (key, style))| Some((key, state, style?))),
        )
    }

    /// The refinement with the pointer over the element and/or its `.group` ancestor. It must fold
    /// in gpui's order (group-hover, then hover) so both paths end on the same value.
    pub fn hovered(&self, own: bool, group: bool) -> Option<StyleRefinement> {
        use gpui::Refineable as _;
        if !own && !group {
            return None;
        }
        let mut out = (*self.base).clone();
        if group {
            if let Some((_, style)) = &self.group_hover {
                out.refine(style);
            }
        }
        if own {
            if let Some(style) = &self.hover {
                out.refine(style);
            }
        }
        Some(out)
    }
}

#[derive(Clone)]
struct RuleEntry {
    has_important: bool,
    index: u32,
    layer: u16,
    selector: Selector<'static>,
    live: bool,
    single_peer: bool,
    control_origin: Option<Box<Selector<'static>>>,
    normal: Option<Rc<StyleRefinement>>,
    important: Option<Rc<StyleRefinement>>,
    normal_transitions: Option<Rc<Vec<TransitionSpec>>>,
    important_transitions: Option<Rc<Vec<TransitionSpec>>>,
    normal_transition_declarations: Option<Rc<transition::Collector>>,
    important_transition_declarations: Option<Rc<transition::Collector>>,
    normal_animations: Option<Rc<Vec<AnimationSpec>>>,
    important_animations: Option<Rc<Vec<AnimationSpec>>>,
    normal_animation_patch: Option<keyframes::AnimationPatch>,
    important_animation_patch: Option<keyframes::AnimationPatch>,
    normal_extras: Extras,
    important_extras: Extras,
    has_extras: [bool; 2],
    /// A declaration belongs to anchor positioning.
    anchors: bool,
    normal_custom: Option<Rc<Decls>>,
    important_custom: Option<Rc<Decls>>,
    normal_dynamic: Option<Rc<Decls>>,
    important_dynamic: Option<Rc<Decls>>,
    normal_font: Option<mapper::FontDecls>,
    important_font: Option<mapper::FontDecls>,
    specificity: u32,
    order: u32,
    starting: bool,
    states: u8,
    ancestor: Option<AncestorState>,
    /// `::before` / `::after`. A rule that carries one styles a GENERATED box, not the element it
    /// matched, so it is folded separately.
    pseudo: Option<PseudoElement>,
    /// Rewritten from a view transition pseudo-element: it matches the stand-ins only.
    vt: bool,
    condition: Option<u32>,
    /// Index into [`Engine::container_queries`]: the `@container` rules around this one.
    container: Option<u32>,
    /// A declaration reads a container query unit, so the result depends on the container's size.
    cq: bool,
    viewport: bool,
    diagnostics: Option<Rc<Vec<String>>>,
    /// Author-written declarations; captured only under `set_capture_rule_text` since a Tailwind
    /// sheet is tens of thousands of strings.
    decls: Option<Rc<Vec<(String, String, bool)>>>,
}

fn cascade<'a>(rules: &'a [&'a RuleEntry], important: bool) -> impl Iterator<Item = &'a RuleEntry> {
    let reverse = important
        && rules
            .first()
            .zip(rules.last())
            .is_some_and(|(a, b)| a.layer != b.layer);
    let (ordered, layered) = rules.split_at(if reverse { 0 } else { rules.len() });
    ordered
        .iter()
        .chain(layered.chunk_by(|a, b| a.layer == b.layer).rev().flatten())
        .copied()
}

impl RuleEntry {
    fn sort_key(&self, ranks: &[u16]) -> (u16, u32, u32, u32) {
        (
            layers::priority(ranks, self.layer),
            self.specificity,
            self.order,
            self.index,
        )
    }
    fn has_variable_inputs(&self) -> bool {
        self.normal_custom.is_some()
            || self.important_custom.is_some()
            || self.normal_dynamic.is_some()
            || self.important_dynamic.is_some()
            || [
                &self.normal_transition_declarations,
                &self.important_transition_declarations,
            ]
            .into_iter()
            .flatten()
            .any(|c| !c.deferred.is_empty())
            || [
                &self.normal_animation_patch,
                &self.important_animation_patch,
            ]
            .into_iter()
            .flatten()
            .filter_map(|patch| patch.declarations.as_deref())
            .any(|declarations| !declarations.deferred.is_empty())
    }

    fn has_extras(c: &mapper::Converted) -> [bool; 2] {
        let empty = Extras::default();
        [c.normal_extras != empty, c.important_extras != empty]
    }

    fn anchors(c: &mapper::Converted) -> bool {
        [&c.normal_extras, &c.important_extras]
            .iter()
            .any(|x| x.anchor.is_some() || x.align_self.is_some() || x.justify_self.is_some())
            || [&c.normal_dynamic, &c.important_dynamic]
                .into_iter()
                .flatten()
                .any(|decls| decls.iter().any(|(name, v)| anchor::declares(name, v)))
    }

    fn set_declarations(&mut self, c: &mapper::Converted) {
        self.has_extras = Self::has_extras(c);
        self.anchors = Self::anchors(c);
        self.normal = c.normal.clone();
        self.important = c.important.clone();
        self.normal_transitions = c.normal_transitions.clone();
        self.important_transitions = c.important_transitions.clone();
        self.normal_transition_declarations = c.normal_transition_declarations.clone();
        self.important_transition_declarations = c.important_transition_declarations.clone();
        self.normal_animations = c.normal_animations.clone();
        self.important_animations = c.important_animations.clone();
        self.normal_animation_patch = c.normal_animation_patch.clone();
        self.important_animation_patch = c.important_animation_patch.clone();
        self.normal_extras = c.normal_extras.clone();
        self.important_extras = c.important_extras.clone();
        self.normal_custom = c.normal_custom.clone();
        self.important_custom = c.important_custom.clone();
        self.normal_dynamic = c.normal_dynamic.clone();
        self.important_dynamic = c.important_dynamic.clone();
        self.normal_font = c.normal_font.clone();
        self.important_font = c.important_font.clone();
    }

    fn half(&self, important: bool) -> Half<'_> {
        if important {
            Half {
                refinement: self.important.as_ref(),
                font: self.important_font.as_ref(),
                dynamic: self.important_dynamic.as_deref().map(Vec::as_slice),
                extras: &self.important_extras,
            }
        } else {
            Half {
                refinement: self.normal.as_ref(),
                font: self.normal_font.as_ref(),
                dynamic: self.normal_dynamic.as_deref().map(Vec::as_slice),
                extras: &self.normal_extras,
            }
        }
    }
}

fn refine_font(parent: &gpui::Font, refinement: &gpui::TextStyleRefinement) -> gpui::Font {
    gpui::Font {
        family: refinement
            .font_family
            .clone()
            .unwrap_or_else(|| parent.family.clone()),
        features: refinement
            .font_features
            .clone()
            .unwrap_or_else(|| parent.features.clone()),
        fallbacks: refinement
            .font_fallbacks
            .clone()
            .or_else(|| parent.fallbacks.clone()),
        weight: refinement.font_weight.unwrap_or(parent.weight),
        style: refinement.font_style.unwrap_or(parent.style),
        width: refinement.font_width.unwrap_or(parent.width),
        oblique_angle: refinement
            .font_oblique_angle
            .unwrap_or(parent.oblique_angle),
        variations: refinement
            .font_variations
            .clone()
            .unwrap_or_else(|| parent.variations.clone()),
        language: refinement.font_language.unwrap_or(parent.language),
    }
}

#[derive(Clone, Copy)]
struct Half<'a> {
    refinement: Option<&'a Rc<StyleRefinement>>,
    font: Option<&'a mapper::FontDecls>,
    dynamic: Option<&'a [(String, String)]>,
    extras: &'a Extras,
}

impl<'a> Half<'a> {
    fn of_inline(inline: &'a InlineStyle) -> Self {
        Half {
            refinement: inline.refinement.as_ref(),
            font: inline.font.as_ref(),
            dynamic: (!inline.dynamic.is_empty()).then_some(inline.dynamic.as_slice()),
            extras: &inline.extras,
        }
    }

    fn of_inline_at(inline: &'a InlineStyle, important: bool) -> Option<(Self, &'a Extras)> {
        let split = inline.priority.as_ref().filter(|halves| {
            let important = &halves[1];
            important.refinement.is_some()
                || important.font.is_some()
                || important.dynamic.is_some()
                || important.extras != Extras::default()
        });
        match split {
            Some(halves) => {
                let half = &halves[important as usize];
                Some((
                    Half {
                        refinement: half.refinement.as_ref(),
                        font: half.font.as_ref(),
                        dynamic: half.dynamic.as_deref().map(Vec::as_slice),
                        extras: &half.extras,
                    },
                    &half.extras,
                ))
            }
            None if important => None,
            None => Some((Half::of_inline(inline), &inline.extras)),
        }
    }

    fn is_empty(&self) -> bool {
        self.refinement.is_none() && self.font.is_none() && self.dynamic.is_none()
    }

    fn seed_grid_lines(&self, bucket: &mut StyleRefinement, base: &StyleRefinement) {
        if base.grid_location.is_some()
            && bucket.grid_location.is_none()
            && (self.extras.grid_lines != 0
                || self
                    .dynamic
                    .is_some_and(|ds| ds.iter().any(|(name, _)| mapper::grid_lines(name) != 0)))
        {
            bucket.grid_location.clone_from(&base.grid_location);
        }
    }

    fn font_relative(&self) -> bool {
        self.font.is_some() || self.dynamic.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &self,
        vars: &Vars,
        env: &Env,
        basis: f32,
        parent: f32,
        font: &gpui::Font,
        parent_font: &gpui::Font,
        line: LineBasis,
        bucket: &mut StyleRefinement,
        extras: &mut Extras,
        diagnostics: &mut Vec<String>,
    ) {
        let outline = bucket.vn_outline;
        if let Some(r) = self.refinement {
            let previous = if r.grid_location.is_some() && self.extras.grid_lines != 0 {
                bucket.grid_location.take()
            } else {
                None
            };
            bucket.refine(r);
            if let (Some(previous), Some(lines)) = (previous, &mut bucket.grid_location) {
                mapper::complete_grid_lines(self.extras.grid_lines, lines, &previous);
            }
        }
        self.extras
            .outline
            .merge_over(outline, &mut bucket.vn_outline);
        if let Some(list) = self.font {
            for p in list.iter() {
                let sizes = mapper::sets_font_size(p);
                let at = if sizes { parent } else { basis };
                let parent_relative =
                    sizes || matches!(p, lightningcss::properties::Property::LineHeight(_));
                let _line = (!parent_relative).then(|| mapper::LineScope::enter(line, basis));
                let face = if parent_relative { parent_font } else { font };
                mapper::with_own_font_size(basis, || {
                    mapper::with_font_face(face, || {
                        mapper::apply_at(p, at, bucket, extras, diagnostics)
                    })
                });
            }
        }
        if let Some(list) = self.dynamic {
            for (name, raw) in list {
                let sizes = matches!(name.as_str(), "font-size" | "font");
                let at = if sizes { parent } else { basis };
                let parent_relative = parent_relative_property(name);
                let _line = (!parent_relative).then(|| mapper::LineScope::enter(line, basis));
                let face = if parent_relative { parent_font } else { font };
                mapper::with_own_font_size(basis, || {
                    mapper::with_font_face(face, || {
                        mapper::with_font_basis(at, || {
                            mapper::apply_dynamic(name, raw, vars, env, bucket, extras, diagnostics)
                        })
                    })
                });
            }
        }
    }

    fn font_descriptor(
        &self,
        vars: &Vars,
        env: &Env,
        size: f32,
        parent_font: &gpui::Font,
        into: &mut gpui::TextStyleRefinement,
    ) {
        let mut acc = StyleRefinement::default();
        acc.text = std::mem::take(into);
        if let Some(refinement) = self.refinement {
            acc.text.refine(&refinement.text);
        }
        let mut extras = Extras::default();
        let mut quiet = Vec::new();
        let descriptor_property = |name: &str| {
            matches!(
                name,
                "font"
                    | "font-family"
                    | "font-weight"
                    | "font-style"
                    | "font-stretch"
                    | "font-width"
                    | "font-feature-settings"
                    | "font-variant-numeric"
                    | "font-variation-settings"
                    | "font-size-adjust"
                    | "line-height"
                    | "line-metrics"
            )
        };
        if let Some(properties) = self.font {
            for property in properties
                .iter()
                .filter(|p| descriptor_property(p.property_id().name()))
            {
                mapper::with_font_face(parent_font, || {
                    mapper::with_own_font_size(size, || {
                        mapper::apply_at(property, size, &mut acc, &mut extras, &mut quiet)
                    })
                });
            }
        }
        if let Some(properties) = self.dynamic {
            for (name, raw) in properties
                .iter()
                .filter(|(name, _)| descriptor_property(name))
            {
                mapper::with_font_face(parent_font, || {
                    mapper::with_own_font_size(size, || {
                        mapper::with_font_basis(size, || {
                            mapper::apply_dynamic(
                                name,
                                raw,
                                vars,
                                env,
                                &mut acc,
                                &mut extras,
                                &mut quiet,
                            )
                        })
                    })
                });
            }
        }
        *into = acc.text;
    }

    fn font_size(&self, vars: &Vars, env: &Env, parent: f32) -> Option<f32> {
        let mut size = self
            .refinement
            .and_then(|r| r.text.font_size)
            .map(mapper::font_size_px);
        let sets = self
            .font
            .is_some_and(|l| l.iter().any(mapper::sets_font_size))
            || self
                .dynamic
                .is_some_and(|l| l.iter().any(|(n, _)| n == "font-size" || n == "font"));
        if sets {
            let mut scratch = StyleRefinement::default();
            let mut extras = Extras::default();
            let mut quiet = Vec::new();
            if let Some(list) = self.font {
                for p in list.iter().filter(|p| mapper::sets_font_size(p)) {
                    mapper::apply_at(p, parent, &mut scratch, &mut extras, &mut quiet);
                }
            }
            if let Some(list) = self.dynamic {
                for (name, raw) in list.iter().filter(|(n, _)| n == "font-size" || n == "font") {
                    mapper::with_font_basis(parent, || {
                        mapper::apply_dynamic(
                            name,
                            raw,
                            vars,
                            env,
                            &mut scratch,
                            &mut extras,
                            &mut quiet,
                        )
                    });
                }
            }
            if let Some(l) = scratch.text.font_size {
                size = Some(mapper::font_size_px(l));
            }
        }
        size
    }
}

/// `:where()` gives specificity 0 and the sheet is collected first, and no `@layer` is modelled, so
/// every author rule beats these.
pub(crate) const UA_SHEET: &str = concat!(
    include_str!("ua/base.css"),
    include_str!("ua/forms.css"),
    include_str!("ua/context_menu.css"),
    include_str!("ua/kbd.css"),
    include_str!("ua/view_transition.css"),
);

/// An element's used color scheme from its computed `color-scheme` (inherited in `vars`): `None`
/// under `normal`, else whether it is dark, the environment's preference winning when both are
/// listed.
pub fn color_scheme(vars: &Vars, env: &Env) -> Option<bool> {
    let (mut light, mut dark) = (false, false);
    for word in vars.get(mapper::COLOR_SCHEME)?.split_ascii_whitespace() {
        light |= word.eq_ignore_ascii_case("light");
        dark |= word.eq_ignore_ascii_case("dark");
    }
    (light || dark).then_some(dark && (env.dark || !light))
}

/// Whether `light-dark()` takes its dark half: `normal` is light, as in a browser.
pub fn used_dark(vars: &Vars, env: &Env) -> bool {
    color_scheme(vars, env).unwrap_or(false)
}

pub fn follows_color_preference(vars: &Vars) -> bool {
    let Some(value) = vars.get(mapper::COLOR_SCHEME) else {
        return false;
    };
    let mut words = value.split_ascii_whitespace();
    words.clone().any(|w| w.eq_ignore_ascii_case("light"))
        && words.any(|w| w.eq_ignore_ascii_case("dark"))
}

thread_local! {
    /// The element's own `color`, handed to a second cascade pass by a first one in which a
    /// colour function read `currentColor` before `color` was known.
    static OWN_COLOR_GUESS: std::cell::Cell<Option<gpui::Hsla>> = const { std::cell::Cell::new(None) };
}

pub struct Engine {
    rules: Vec<RuleEntry>,
    index: RuleIndex,
    conditions: Vec<media::Cond>,
    condition_text: Vec<String>,
    pressure_conditions: bool,
    sibling_combinators: bool,
    group_states: bool,
    generated_states: bool,
    state_custom: bool,
    keyframes: std::collections::HashMap<Box<str>, Vec<KeyframesBlock>>,
    haptic_patterns:
        std::collections::HashMap<String, Vec<(Option<u32>, Rc<haptics::Pattern>, u16)>>,
    position_tries:
        std::collections::HashMap<anchor::Name, Vec<(Option<u32>, anchor::TryRule, u16)>>,
    properties: Vec<(Option<u32>, Rc<Registration>)>,
    reset_blocks: Vec<std::ops::Range<u32>>,
    active: std::cell::RefCell<Option<(Env, Rc<registered::Registry>)>>,
    viewport_blocks: Vec<ViewportBlock>,
    viewport_unkept: bool,
    functions: Rc<functions::Table>,
    /// Compile and viewport rebase counter: the matched-properties cache keys on it, since rule
    /// indices mean nothing across sheets and a rebase rewrites declarations in place.
    generation: u64,
    root_line: std::cell::RefCell<Option<mapper::RootLine>>,
    share: bool,
    rollback: Option<Box<layers::Rollback>>,
    layers: layers::Layers,
    collecting_ua: bool,
    uses_sibling_functions: bool,
    container_queries: Vec<container::Query>,
    /// The `@container` rules being collected into, innermost last.
    collecting_container: Option<u32>,
    /// The sheet has a `@container` rule or a container query unit.
    uses_containers: bool,
    pub diagnostics: Vec<String>,
}

fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

self_cell::self_cell! {
    struct ViewportDeclarations {
        owner: String,
        #[not_covariant]
        dependent: DeclarationBlock,
    }
}

struct ViewportBlock {
    declarations: ViewportDeclarations,
    rules: std::ops::Range<u32>,
}

struct KeyframesBlock {
    layer: u16,
    condition: Option<u32>,
    block: Rc<keyframes::Keyframes>,
}

#[derive(Default)]
struct RuleIndex {
    by_id: std::collections::HashMap<Box<str>, Vec<u32>>,
    by_class: std::collections::HashMap<Box<str>, Vec<u32>>,
    by_tag: std::collections::HashMap<Box<str>, Vec<u32>>,
    root: Vec<u32>,
    by_parent_id: std::collections::HashMap<Box<str>, Vec<u32>>,
    by_parent_class: std::collections::HashMap<Box<str>, Vec<u32>>,
    by_parent_tag: std::collections::HashMap<Box<str>, Vec<u32>>,
    by_ancestor_class: KeyMap,
    ancestor_hits: std::cell::RefCell<Vec<u32>>,
    any: Vec<u32>,
    enabled: bool,
}

const BUCKET_ANY: usize = 0;
const BUCKET_TAG: usize = 1;
const BUCKET_CLASS: usize = 2;
const BUCKET_ID: usize = 3;
const BUCKET_ROOT: usize = 4;
const BUCKET_PARENT: usize = 5;

enum Key {
    Id(Box<str>),
    Class(Box<str>),
    Tag(Box<str>),
}

enum Bucket {
    Subject(Key),
    Root,
    Parent(Key),
    AncestorClass(Box<str>),
    Any,
}

macro_rules! compound_key {
    ($iter:expr_2021) => {{
        let mut id: Option<Box<str>> = None;
        let mut class: Option<Box<str>> = None;
        let mut tag: Option<Box<str>> = None;
        let mut root = false;
        for component in &mut $iter {
            match component {
                Component::ID(i) if id.is_none() => id = Some(i.0.as_ref().into()),
                Component::Class(c) if class.is_none() => class = Some(c.0.as_ref().into()),
                // `is_html_element_in_html_document()` is false for us, so the matcher compares
                // against `name` as written, never `lower_name`.
                Component::LocalName(ln) if tag.is_none() => tag = Some(ln.name.0.as_ref().into()),
                Component::Root => root = true,
                _ => {}
            }
        }
        let key = id
            .map(Key::Id)
            .or(class.map(Key::Class))
            .or(tag.map(Key::Tag));
        (key, root)
    }};
}

fn bucket_of(sel: &Selector<'_>) -> Bucket {
    use parcel_selectors::parser::Combinator;
    let mut iter = sel.iter();
    let (mut key, mut root) = compound_key!(iter);
    let mut next = iter.next_sequence();
    if next == Some(Combinator::PseudoElement) {
        (key, root) = compound_key!(iter);
        next = iter.next_sequence();
    }
    match (key, root) {
        (Some(Key::Tag(_)), true) => return Bucket::Root,
        (Some(key), _) => return Bucket::Subject(key),
        (None, true) => return Bucket::Root,
        (None, false) => {}
    }
    loop {
        match next {
            Some(Combinator::NextSibling | Combinator::LaterSibling) => {
                let _ = compound_key!(iter);
                next = iter.next_sequence();
            }
            Some(Combinator::Descendant) => {
                return match compound_key!(iter) {
                    (Some(Key::Class(k)), _) => Bucket::AncestorClass(k),
                    _ => Bucket::Any,
                };
            }
            Some(Combinator::Child) => {
                return match compound_key!(iter) {
                    (Some(key), _) => Bucket::Parent(key),
                    (None, _) => Bucket::Any,
                };
            }
            _ => return Bucket::Any,
        }
    }
}

type KeyMap = std::collections::HashMap<Box<str>, Vec<u32>>;

fn offer_keyed<D: MatchDom>(
    node: &D,
    maps: [&KeyMap; 3],
    buckets: [usize; 3],
    f: &mut dyn FnMut(u32, usize),
) {
    let [by_tag, by_class, by_id] = maps;
    if !by_tag.is_empty() {
        if let Some(v) = by_tag.get(node.tag_name()) {
            for &i in v {
                f(i, buckets[0]);
            }
        }
        if node.is_root() {
            for name in ["html", "body"] {
                if let Some(v) = by_tag.get(name) {
                    for &i in v {
                        f(i, buckets[0]);
                    }
                }
            }
        }
    }
    if !by_class.is_empty() {
        node.each_class(&mut |c| {
            if let Some(v) = by_class.get(c) {
                for &i in v {
                    f(i, buckets[1]);
                }
            }
        });
    }
    if !by_id.is_empty() {
        if let Some(id) = node.attr("id") {
            if let Some(v) = by_id.get(id) {
                for &i in v {
                    f(i, buckets[2]);
                }
            }
        }
    }
}

fn has_sibling_combinator(sel: &Selector<'_>) -> bool {
    let mut iter = sel.iter();
    loop {
        for component in &mut iter {
            let nested = match component {
                Component::Negation(list)
                | Component::Where(list)
                | Component::Is(list)
                | Component::Any(_, list) => list,
                _ => continue,
            };
            if list_has_sibling_combinator(nested) {
                return true;
            }
        }
        match iter.next_sequence() {
            Some(parcel_selectors::parser::Combinator::NextSibling)
            | Some(parcel_selectors::parser::Combinator::LaterSibling) => return true,
            Some(_) => continue,
            None => return false,
        }
    }
}

fn list_has_sibling_combinator(list: &[Selector<'_>]) -> bool {
    list.iter().any(has_sibling_combinator)
}

impl RuleIndex {
    fn file(&mut self, sel: &Selector<'_>, rule: u32) {
        match bucket_of(sel) {
            Bucket::Subject(Key::Id(k)) => self.by_id.entry(k).or_default().push(rule),
            Bucket::Subject(Key::Class(k)) => self.by_class.entry(k).or_default().push(rule),
            Bucket::Subject(Key::Tag(k)) => self.by_tag.entry(k).or_default().push(rule),
            Bucket::Root => self.root.push(rule),
            Bucket::Parent(Key::Id(k)) => self.by_parent_id.entry(k).or_default().push(rule),
            Bucket::Parent(Key::Class(k)) => self.by_parent_class.entry(k).or_default().push(rule),
            Bucket::Parent(Key::Tag(k)) => self.by_parent_tag.entry(k).or_default().push(rule),
            Bucket::AncestorClass(k) => self.by_ancestor_class.entry(k).or_default().push(rule),
            Bucket::Any => self.any.push(rule),
        }
    }

    fn shrink(&mut self) {
        for map in [
            &mut self.by_id,
            &mut self.by_class,
            &mut self.by_tag,
            &mut self.by_parent_id,
            &mut self.by_parent_class,
            &mut self.by_parent_tag,
            &mut self.by_ancestor_class,
        ] {
            map.values_mut().for_each(Vec::shrink_to_fit);
            map.shrink_to_fit();
        }
        self.root.shrink_to_fit();
        self.any.shrink_to_fit();
    }
}

/// Is the `SK_PERF` probe on? sk-css cannot see sk-tree's copy of the flag and the three `Instant`s
/// per element are only free when nobody is looking.
fn perf_on() -> bool {
    static ON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    match ON.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let on = std::env::var("SK_PERF")
                .map(|v| {
                    let v = v.trim().to_ascii_lowercase();
                    !(v.is_empty() || v == "0" || v == "false" || v == "off")
                })
                .unwrap_or(false);
            ON.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
            on
        }
    }
}

fn rule_index_enabled() -> bool {
    static ON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    match ON.load(std::sync::atomic::Ordering::Relaxed) {
        1 => false,
        2 => true,
        _ => {
            let off = std::env::var("SK_CSS_NO_RULE_INDEX")
                .map(|v| {
                    let v = v.trim().to_ascii_lowercase();
                    !(v.is_empty() || v == "0" || v == "false" || v == "off")
                })
                .unwrap_or(false);
            ON.store(
                if off { 1 } else { 2 },
                std::sync::atomic::Ordering::Relaxed,
            );
            !off
        }
    }
}

struct ParsedSheet<'i> {
    sheet: Option<StyleSheet<'i>>,
    diagnostics: Vec<String>,
}

thread_local! {
    static UA_PARSED: std::cell::OnceCell<Option<&'static StyleSheet<'static>>> =
        const { std::cell::OnceCell::new() };
    static REPARSED: std::cell::RefCell<std::collections::HashMap<String, Option<&'static Selector<'static>>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn parse_author_sheet(src: &str) -> ParsedSheet<'_> {
    // Without it, ONE stray `}` anywhere — the Argon client ships one after a `@keyframes` — failed
    // the whole sheet, and the app painted unstyled.
    let warnings = std::sync::Arc::new(std::sync::RwLock::new(Vec::new()));
    let options = ParserOptions {
        error_recovery: true,
        warnings: Some(warnings.clone()),
        ..ParserOptions::default()
    };
    let mut diagnostics = Vec::new();
    let sheet = match StyleSheet::parse(src, options) {
        Ok(s) => Some(s),
        Err(e) => {
            diagnostics.push(format!("stylesheet parse error: {e}"));
            None
        }
    };
    if sheet.is_some() {
        if let Ok(skipped) = warnings.read() {
            // These rules are kept as tokens for the engine's own parsers.
            let skipped: Vec<_> = skipped
                .iter()
                .filter(|e| {
                    let text = e.to_string();
                    if ["'mark'", "'line'", "'decoration'"].iter().any(|n| {
                        text.strip_prefix(n).is_some_and(|r| {
                            r.starts_with(" is not recognized as a valid pseudo-element")
                        })
                    }) {
                        return false;
                    }
                    let name = text
                        .strip_prefix("Unknown at rule: @")
                        .and_then(|v| v.split_whitespace().next());
                    !name.is_some_and(|n| {
                        n.eq_ignore_ascii_case("function")
                            || n.eq_ignore_ascii_case("haptic-pattern")
                    })
                })
                .collect();
            const SHOWN: usize = 20;
            for e in skipped.iter().take(SHOWN) {
                diagnostics.push(format!("stylesheet: {e} — skipped, as a browser skips it"));
            }
            if skipped.len() > SHOWN {
                diagnostics.push(format!(
                    "stylesheet: {} more invalid rules or declarations skipped",
                    skipped.len() - SHOWN
                ));
            }
        }
    }
    ParsedSheet { sheet, diagnostics }
}

pub struct MediaChange<'a> {
    engine: &'a Engine,
    flipped: Vec<bool>,
    pub keyframes: bool,
}

impl MediaChange<'_> {
    pub fn is_empty(&self) -> bool {
        self.flipped.is_empty()
    }

    pub fn affects<D: MatchDom>(&self, node: D) -> bool {
        if self.is_empty() {
            return false;
        }
        let mut hit = false;
        self.engine.candidates(&node, &mut |i, _| {
            let rule = &self.engine.rules[i as usize];
            if hit || !rule.condition.is_some_and(|c| self.flipped[c as usize]) {
                return;
            }
            // A live selector needs its dependency watchers installed even
            // when the state it observes does not currently match.
            if rule.live {
                hit = true;
                return;
            }
            let mode = if rule.pseudo.is_some() && rule.control_origin.is_none() {
                MatchingMode::ForStatelessPseudoElement
            } else {
                MatchingMode::Normal
            };
            let mut ctx = MatchingContext::new(mode, None, None, QuirksMode::NoQuirks);
            hit = matches_selector(
                rule.control_origin.as_deref().unwrap_or(&rule.selector),
                0,
                None,
                &element::El(node, false),
                &mut ctx,
                &mut |_, _| {},
            );
        });
        hit
    }
}

impl Engine {
    /// Returns None when the environment can change the cascade outside individual rules.
    pub fn media_change(&self, before: &Env, after: &Env) -> Option<MediaChange<'_>> {
        if before.viewport_width != after.viewport_width
            || before.viewport_height != after.viewport_height
            || vars::titlebar_values_changed(before, after)
            || before.safe_area_insets != after.safe_area_insets
            || self.functions.media_changed(before, after)
        {
            return None;
        }
        let mut changed: Vec<_> = self
            .conditions
            .iter()
            .map(|c| c.eval(before) != c.eval(after))
            .collect();
        if !changed.contains(&true) {
            changed.clear();
            return Some(MediaChange {
                engine: self,
                flipped: changed,
                keyframes: false,
            });
        }
        let flipped = |c: Option<u32>| c.is_some_and(|i| changed[i as usize]);
        if self.layers.conditional.as_ref().is_some_and(|order| {
            let previous = order.ranks(before).to_vec();
            previous != &*order.ranks(after)
        }) || self.properties.iter().any(|(c, _)| flipped(*c))
            || self.position_tries.values().flatten().any(|b| flipped(b.0))
        {
            return None;
        }
        let keyframes = self
            .keyframes
            .values()
            .flatten()
            .any(|b| flipped(b.condition));
        Some(MediaChange {
            engine: self,
            flipped: changed,
            keyframes,
        })
    }

    /// Whether a window resize leaves the computed sheet and its active media conditions unchanged.
    /// Container queries are left to the host: it restyles what a moved container answered, and
    /// the styles [`container::noting_viewport_fallback`] saw read the viewport.
    pub fn resize_preserves_styles(&self, before: &Env, after: &Env) -> bool {
        self.resize_preserves_conditions(before, after)
            && !uses_viewport_units()
            && !self.viewport_unkept
            && self.viewport_blocks.is_empty()
    }

    /// Updates a rebasable sheet for a resize. The host must invalidate inline styles and viewport readers.
    pub fn rebase_for_resize(&mut self, before: &Env, after: &Env) -> bool {
        if !self.resize_preserves_conditions(before, after) || self.viewport_unkept {
            return false;
        }
        if set_viewport_basis(after.viewport_width, after.viewport_height)
            && !self.viewport_blocks.is_empty()
        {
            self.rebase_viewport();
        }
        true
    }

    fn resize_preserves_conditions(&self, before: &Env, after: &Env) -> bool {
        let resized = Env {
            viewport_width: after.viewport_width,
            viewport_height: after.viewport_height,
            titlebar_area: after.titlebar_area,
            ..*before
        };
        resized == *after
            && !vars::titlebar_values_changed(before, after)
            && self.functions.is_empty()
            && self
                .conditions
                .iter()
                .all(|cond| cond.eval(before) == cond.eval(after))
    }

    pub fn uses_compute_pressure(&self) -> bool {
        self.pressure_conditions || self.functions.uses_compute_pressure()
    }

    pub fn compile(css: &str) -> Engine {
        Engine::compile_sheets(&[css])
    }

    fn empty() -> Engine {
        Engine {
            rules: Vec::new(),
            index: RuleIndex {
                enabled: rule_index_enabled(),
                ..RuleIndex::default()
            },
            conditions: Vec::new(),
            condition_text: Vec::new(),
            pressure_conditions: false,
            sibling_combinators: false,
            group_states: false,
            generated_states: false,
            state_custom: false,
            keyframes: std::collections::HashMap::new(),
            haptic_patterns: Default::default(),
            position_tries: Default::default(),
            properties: Vec::new(),
            reset_blocks: Vec::new(),
            active: Default::default(),
            viewport_blocks: Vec::new(),
            viewport_unkept: false,
            functions: Rc::default(),
            generation: next_generation(),
            root_line: Default::default(),
            share: share::enabled(),
            rollback: None,
            layers: Default::default(),
            collecting_ua: false,
            uses_sibling_functions: false,
            container_queries: Vec::new(),
            collecting_container: None,
            uses_containers: false,
            diagnostics: Vec::new(),
        }
    }

    pub fn compile_sheets(sheets: &[&str]) -> Engine {
        Self::compile_registered(sheets, &[])
    }

    pub fn compile_registered(sheets: &[&str], properties: &[Registration]) -> Engine {
        let mut engine = Self::empty();
        // The flag describes THIS sheet: a resize only recompiles when the sheet currently
        // installed actually resolves a viewport unit.
        mapper::reset_viewport_units_seen();
        let mut order = 0u32;
        let sources: Vec<_> = sheets
            .iter()
            .map(|css| {
                engine.uses_sibling_functions |= siblings::contains_function(css);
                match media::repair_lists(css, &mut engine.diagnostics) {
                    std::borrow::Cow::Borrowed(css) => timeline::complete_ranges(css),
                    std::borrow::Cow::Owned(css) => {
                        timeline::complete_ranges(&css).into_owned().into()
                    }
                }
            })
            .collect();
        let parsed: Vec<_> = sources.iter().map(|css| parse_author_sheet(css)).collect();
        engine.rollback = layers::Rollback::from_sheets(&parsed);
        engine.collect_ua(&mut order);
        for parsed in parsed {
            engine.diagnostics.extend(parsed.diagnostics);
            if let Some(sheet) = &parsed.sheet {
                engine.collect(&sheet.rules.0, None, &mut order);
            }
        }
        if !engine.layers.names.is_empty() {
            let rank = engine.layers.finish(&engine.conditions);
            for rule in &mut engine.rules {
                rule.layer = rank(rule.layer);
            }
            for list in engine.keyframes.values_mut() {
                for b in list {
                    b.layer = rank(b.layer);
                }
            }
            for list in engine.haptic_patterns.values_mut() {
                for b in list {
                    b.2 = rank(b.2);
                }
            }
            for b in engine.position_tries.values_mut().flatten() {
                b.2 = rank(b.2);
            }
            for (_, reg) in &mut engine.properties {
                Rc::make_mut(reg).layer = rank(reg.layer);
            }
            Rc::get_mut(&mut engine.functions)
                .unwrap()
                .order_layers(rank, engine.layers.conditional.clone());
        }
        for mut property in properties.iter().cloned() {
            if let Some(raw) = property.viewport_initial.as_deref() {
                property.initial = registered::compute(&property.syntax, raw);
                engine.viewport_unkept = true;
            }
            engine.properties.push((None, Rc::new(property)));
        }
        engine.skip_resets();
        engine.shrink();
        engine
    }

    fn registry(&self, env: &Env) -> Option<Rc<registered::Registry>> {
        if self.properties.is_empty() {
            return None;
        }
        let mut active = self.active.borrow_mut();
        if let Some((previous, registry)) = &mut *active {
            if previous == env
                || (self.layers.conditional.is_none()
                    && self.properties.iter().all(|(c, _)| c.is_none()))
            {
                *previous = *env;
                return Some(registry.clone());
            }
        }
        let order = self.layers.ranks(env);
        let ranks = order.as_deref().unwrap_or_default();
        let mut registry = registered::Registry::new();
        for (condition, property) in &self.properties {
            if condition.is_none_or(|i| self.conditions[i as usize].eval(env)) {
                if registry.get(&property.name).is_none_or(|old| {
                    layers::priority(ranks, old.layer) <= layers::priority(ranks, property.layer)
                }) {
                    registry.insert(property.name.clone(), property.clone());
                }
            }
        }
        let registry = Rc::new(registry);
        *active = Some((*env, registry.clone()));
        Some(registry)
    }

    fn skip_resets(&mut self) {
        if self.reset_blocks.is_empty() || self.layers.conditional.is_some() {
            return;
        }
        let mut defaults = std::collections::HashMap::new();
        for (condition, reg) in &self.properties {
            defaults.insert(
                &reg.name,
                if !reg.inherits && condition.is_none() {
                    Some(reg)
                } else {
                    None
                },
            );
        }
        for range in std::mem::take(&mut self.reset_blocks) {
            let (earlier, rest) = self.rules.split_at_mut(range.start as usize);
            let rules = &mut rest[..range.len()];
            if rules.first().is_none_or(|r| r.layer != 1) {
                continue;
            }
            let Some(list) = rules.first().and_then(|r| r.normal_custom.as_ref()) else {
                continue;
            };
            if earlier.iter().any(|r| {
                r.specificity == 0
                    && r.normal_custom
                        .iter()
                        .chain(&r.important_custom)
                        .any(|declarations| {
                            declarations
                                .iter()
                                .any(|(name, _)| list.iter().any(|(key, _)| key == name))
                        })
            }) {
                continue;
            }
            if list.iter().all(|(name, value)| {
                name.starts_with("--tw-")
                    && defaults.get(name).copied().flatten().is_some_and(|reg| {
                        if vars::is_wide_initial(value) {
                            true
                        } else {
                            registered::compute(&reg.syntax, value)
                                .is_some_and(|v| Some(v) == reg.initial)
                        }
                    })
            }) {
                for rule in rules {
                    rule.normal_custom = None;
                }
            }
        }
    }

    fn shrink(&mut self) {
        self.rules.shrink_to_fit();
        self.index.shrink();
        self.conditions.shrink_to_fit();
        self.condition_text.shrink_to_fit();
        self.viewport_blocks.shrink_to_fit();
    }

    fn collect_ua(&mut self, order: &mut u32) {
        let parsed = UA_PARSED.with(|ua| {
            *ua.get_or_init(
                || match StyleSheet::parse(UA_SHEET, ParserOptions::default()) {
                    Ok(sheet) => Some(&*Box::leak(Box::new(sheet))),
                    Err(_) => None,
                },
            )
        });
        self.collecting_ua = true;
        match parsed {
            Some(sheet) => self.collect(&sheet.rules.0, None, order),
            None => self
                .diagnostics
                .push("Skathi's UA defaults did not parse".into()),
        }
        self.collecting_ua = false;
    }

    pub fn uses_sibling_combinators(&self) -> bool {
        self.sibling_combinators
    }

    pub fn classes_keyed_on_the_parent(&self) -> impl Iterator<Item = &str> {
        self.index
            .by_parent_class
            .keys()
            .chain(self.index.by_ancestor_class.keys())
            .map(|k| &**k)
    }

    pub fn uses_group_states(&self) -> bool {
        self.group_states
    }

    /// Whether these inherited names can change this node's resolved declarations.
    pub fn reads_changed_vars(&self, state: &ComputedStates, changes: &VarChanges) -> bool {
        if changes.is_empty() {
            return false;
        }
        changes.contains(COLOR_SCHEME)
            || changes.contains(mapper::IMAGE_RENDERING)
            || state
                .variable_input_rules
                .iter()
                .flat_map(|list| list.iter())
                .any(|&i| changes.affects_rule(i, &self.rules[i as usize]))
            || !state.animations.is_empty()
            || state
                .starting_style
                .as_deref()
                .is_some_and(|start| self.reads_changed_vars(start, changes))
    }

    /// Updates a non-consuming descendant's map while respecting `@property` inheritance.
    pub fn inherit_changed_vars(
        &self,
        changes: &Rc<VarChanges>,
        own: &Rc<Vars>,
        old_parent: &Rc<Vars>,
        new_parent: &Rc<Vars>,
        env: &Env,
    ) -> (Rc<Vars>, Rc<VarChanges>) {
        let filtered = self.registry(env).and_then(|registry| {
            changes.filter(|name| registry.get(name).is_none_or(|reg| reg.inherits))
        });
        let all = filtered.is_none();
        let inherited = filtered.map(Rc::new).unwrap_or_else(|| changes.clone());
        (
            inherited.inherit(own, old_parent, new_parent, all),
            inherited,
        )
    }

    pub fn tracks_state_dependencies(&self) -> bool {
        self.group_states || self.generated_states
    }

    /// Whether a style can depend on a query container: the sheet has `@container` or a `cq*`
    /// unit. Inline styles with a `cq*` unit are the caller's to notice.
    pub fn uses_containers(&self) -> bool {
        self.uses_containers
    }

    /// Whether a style query can change its result for descendants of a changed variable scope.
    pub fn container_reads_changed_vars(&self, changes: &VarChanges) -> bool {
        !changes.is_empty()
            && (self.functions.uses_containers()
                || self
                    .container_queries
                    .iter()
                    .any(|q| q.reads_changes(changes)))
    }

    /// The last block of that name whose condition holds in `env` (CSS duplicate-name rule). `Rc`
    /// because a running animation keeps the block it started with.
    pub fn keyframes(&self, name: &str, env: &Env) -> Option<Rc<keyframes::Keyframes>> {
        let order = self.layers.ranks(env);
        self.keyframes
            .get(name)?
            .iter()
            .filter(|e| {
                e.condition
                    .is_none_or(|i| self.conditions[i as usize].eval(env))
            })
            .max_by_key(|e| layers::priority(order.as_deref().unwrap_or_default(), e.layer))
            .map(|e| e.block.clone())
    }

    fn resolve_position_options(
        &self,
        x: &mut Extras,
        vars: &Vars,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) {
        if x.anchor.is_some() {
            anchor::resolve_options(x, &mut |name| {
                self.position_try(name, vars, env, diagnostics)
            });
        }
    }

    fn position_try(
        &self,
        name: &str,
        vars: &Vars,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> Option<Rc<anchor::Patch>> {
        let order = self.layers.ranks(env);
        self.position_tries
            .get(name)?
            .iter()
            .filter(|(condition, _, _)| {
                condition.is_none_or(|c| self.conditions[c as usize].eval(env))
            })
            .max_by_key(|e| layers::priority(order.as_deref().unwrap_or_default(), e.2))
            .map(|(_, rule, _)| rule.patch(vars, env, diagnostics))
    }

    pub fn haptic_pattern(&self, name: &str, env: &Env) -> Option<Rc<haptics::Pattern>> {
        let order = self.layers.ranks(env);
        self.haptic_patterns
            .get(name)?
            .iter()
            .filter(|(condition, _, _)| {
                condition.is_none_or(|c| self.conditions[c as usize].eval(env))
            })
            .max_by_key(|e| layers::priority(order.as_deref().unwrap_or_default(), e.2))
            .map(|(_, pattern, _)| pattern.clone())
    }

    pub fn keyframes_for(
        &self,
        name: &str,
        vars: &Vars,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> Option<Rc<keyframes::Keyframes>> {
        self.keyframes_for_siblings(name, vars, SiblingValues::default(), env, diagnostics)
    }

    pub fn keyframes_for_siblings(
        &self,
        name: &str,
        vars: &Vars,
        siblings: SiblingValues,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> Option<Rc<keyframes::Keyframes>> {
        let _siblings =
            siblings::Scope::enter(siblings.index.unwrap_or(1), siblings.count.unwrap_or(1));
        let block = self.keyframes(name, env)?;
        if !block.dynamic {
            return Some(block);
        }
        let _functions = functions::Scope::enter(&self.functions, None);
        let steps = block
            .steps
            .iter()
            .map(|step| {
                let mut style = (*step.style).clone();
                let mut extras = Extras {
                    outline: step.outline,
                    ..Default::default()
                };
                let mut filter_url = step.filter_url;
                if let Some(list) = &step.dynamic {
                    for (property, raw) in list.iter() {
                        with_keyframe_basis(property, || {
                            mapper::apply_dynamic(
                                property,
                                raw,
                                vars,
                                env,
                                &mut style,
                                &mut extras,
                                diagnostics,
                            );
                        });
                    }
                }
                if let Some(url) = &extras.filter_url {
                    filter_url = url.is_some();
                }
                keyframes::Keyframe {
                    outline: extras.outline,
                    filter_url,
                    offset: step.offset,
                    order: step.order,
                    range: step.range,
                    easing: step.easing,
                    style: Rc::new(style),
                    dynamic: None,
                    custom: step.custom.clone(),
                }
            })
            .collect();
        Some(Rc::new(keyframes::Keyframes {
            steps,
            dynamic: false,
        }))
    }

    /// Runs `f` with this sheet's `@function`s callable, for values compiled outside the cascade.
    pub fn with_functions<R>(&self, f: impl FnOnce() -> R) -> R {
        let _functions = functions::Scope::enter(&self.functions, None);
        f()
    }

    pub fn has_keyframes(&self) -> bool {
        !self.keyframes.is_empty()
    }

    fn candidates<D: MatchDom>(&self, node: &D, f: &mut dyn FnMut(u32, usize)) {
        let vt = node.is_view_transition_pseudo();
        let f = &mut |i: u32, bucket: usize| {
            if self.rules[i as usize].vt == vt {
                f(i, bucket)
            }
        };
        if !self.index.enabled {
            for i in 0..self.rules.len() as u32 {
                f(i, BUCKET_ANY);
            }
            return;
        }
        let ix = &self.index;
        for &i in &ix.any {
            f(i, BUCKET_ANY);
        }
        offer_keyed(
            node,
            [&ix.by_tag, &ix.by_class, &ix.by_id],
            [BUCKET_TAG, BUCKET_CLASS, BUCKET_ID],
            f,
        );
        // The root answers to `html` and `body` too (`MatchDom::has_tag`); without these a `body {
        // }` rule would never be a candidate.
        if node.is_root() {
            for &i in &ix.root {
                f(i, BUCKET_ROOT);
            }
        }
        if !ix.by_ancestor_class.is_empty() {
            let mut seen = ix.ancestor_hits.take();
            for parent in std::iter::successors(node.parent(), MatchDom::parent) {
                parent.each_class(&mut |class| {
                    if let Some(rules) = ix.by_ancestor_class.get(class) {
                        if !seen.contains(&rules[0]) {
                            seen.push(rules[0]);
                            for &i in rules {
                                f(i, BUCKET_PARENT);
                            }
                        }
                    }
                });
            }
            seen.clear();
            ix.ancestor_hits.replace(seen);
        }
        if !(ix.by_parent_tag.is_empty()
            && ix.by_parent_class.is_empty()
            && ix.by_parent_id.is_empty())
        {
            if let Some(parent) = node.parent() {
                offer_keyed(
                    &parent,
                    [&ix.by_parent_tag, &ix.by_parent_class, &ix.by_parent_id],
                    [BUCKET_PARENT; 3],
                    f,
                );
            }
        }
    }

    fn collect(&mut self, rules: &[CssRule<'_>], condition: Option<u32>, order: &mut u32) {
        self.collect_scope(rules, condition, order, false, None);
    }

    fn collect_scope<'i>(
        &mut self,
        rules: &[CssRule<'i>],
        condition: Option<u32>,
        order: &mut u32,
        starting: bool,
        parent: Option<&lightningcss::rules::style::StyleRule<'i>>,
    ) {
        for rule in rules {
            let layer = self.layers.rank(self.collecting_ua);
            let nested;
            let style = match rule {
                CssRule::LayerStatement(statement) => {
                    for name in &statement.names {
                        self.layers
                            .register(Some(name), condition, &mut self.diagnostics);
                    }
                    continue;
                }
                CssRule::LayerBlock(block) => {
                    let outer = self.layers.current;
                    self.layers.current =
                        self.layers
                            .register(block.name.as_ref(), condition, &mut self.diagnostics);
                    self.collect_scope(&block.rules.0, condition, order, starting, parent);
                    self.layers.current = outer;
                    continue;
                }
                CssRule::Style(style) => {
                    if let Some(parent) = parent {
                        let mut bound = style.clone();
                        if let Err(message) =
                            state_groups::bind_parents(&mut bound.selectors.0, &parent.selectors.0)
                        {
                            self.diagnostics.push(message.into());
                            continue;
                        }
                        nested = bound;
                        &nested
                    } else {
                        style
                    }
                }
                CssRule::NestedDeclarations(rule) if parent.is_some() => {
                    let parent = parent.expect("nested declarations have a parent selector");
                    nested = lightningcss::rules::style::StyleRule {
                        selectors: parent.selectors.clone(),
                        vendor_prefix: parent.vendor_prefix,
                        declarations: rule.declarations.clone(),
                        rules: lightningcss::rules::CssRuleList(Vec::new()),
                        loc: rule.loc,
                    };
                    &nested
                }
                CssRule::StartingStyle(rule) => {
                    self.collect_scope(&rule.rules.0, condition, order, true, parent);
                    continue;
                }
                CssRule::Media(m) => {
                    let text = media::list_text(&m.query);
                    match media::parse_list_reporting(&m.query, |reason| {
                        mapper::once(
                            &mut self.diagnostics,
                            format!(
                                "@media {text} uses {reason}. That query never matches ({})",
                                media::SUPPORTED
                            ),
                        );
                    }) {
                        Ok(cond) => {
                            if cond.has_unknown() {
                                mapper::once(&mut self.diagnostics,format!(
                                    "@media {text} contains an unknown feature. Use a supported feature ({})",
                                    media::SUPPORTED
                                ));
                            }
                            let idx = self.push_condition(cond, condition, &text);
                            self.collect_scope(&m.rules.0, Some(idx), order, starting, parent);
                        }
                        Err(reason) => mapper::once(
                            &mut self.diagnostics,
                            format!(
                                "@media {} uses {reason} — the whole block was dropped ({})",
                                media::list_text(&m.query),
                                media::SUPPORTED
                            ),
                        ),
                    }
                    continue;
                }
                CssRule::Property(property) => {
                    use lightningcss::traits::ToCss;
                    let initial = match &property.initial_value {
                        Some(value) => {
                            if !value
                                .to_css_string(Default::default())
                                .is_ok_and(|css| registered::independent(&css))
                            {
                                continue;
                            }
                            let (computed, viewport) =
                                mapper::noting_viewport_units(|| registered::serialize(value));
                            self.viewport_unkept |= viewport;
                            let Some(computed) = computed else { continue };
                            Some(computed)
                        }
                        None if property.syntax
                            == lightningcss::values::syntax::SyntaxString::Universal =>
                        {
                            None
                        }
                        None => continue,
                    };
                    self.properties.push((
                        condition,
                        Rc::new(Registration {
                            layer,
                            name: property.name.0.to_string(),
                            inherits: property.inherits,
                            syntax: property.syntax.clone(),
                            initial,
                            viewport_initial: None,
                        }),
                    ));
                    continue;
                }
                CssRule::Keyframes(kf) => {
                    self.collect_keyframes(kf, condition);
                    continue;
                }
                CssRule::Supports(sup) => {
                    if supports_condition(&sup.condition) {
                        self.collect_scope(&sup.rules.0, condition, order, starting, parent);
                    }
                    continue;
                }
                CssRule::Container(c) => {
                    let outer = self.collecting_container;
                    let around = outer
                        .map(|i| self.container_queries[i as usize].clone())
                        .unwrap_or_default();
                    match around.nest(c) {
                        Ok(query) => {
                            self.uses_containers = true;
                            self.container_queries.push(query);
                            self.collecting_container =
                                Some((self.container_queries.len() - 1) as u32);
                            self.collect_scope(&c.rules.0, condition, order, starting, parent);
                            self.collecting_container = outer;
                        }
                        Err(reason) => mapper::once(
                            &mut self.diagnostics,
                            format!(
                                "@container {} uses {reason} — the whole block was dropped ({})",
                                container::prelude_text(c),
                                container::SUPPORTED
                            ),
                        ),
                    }
                    continue;
                }
                CssRule::Unknown(u) if u.name.eq_ignore_ascii_case("haptic-pattern") => {
                    use lightningcss::traits::ToCss as _;
                    let css = rule.to_css_string(Default::default()).unwrap_or_default();
                    match haptics::pattern_rule(&css) {
                        Ok((name, pat)) => self
                            .haptic_patterns
                            .entry(name)
                            .or_default()
                            .push((condition, pat, layer)),
                        Err(message) => mapper::once(&mut self.diagnostics, message),
                    }
                    continue;
                }
                CssRule::PositionTry(_) => {
                    use lightningcss::traits::ToCss as _;
                    let css = rule.to_css_string(Default::default()).unwrap_or_default();
                    let (parsed, viewport) = noting_viewport_units(|| {
                        anchor::TryRule::parse(&css, &mut self.diagnostics)
                    });
                    self.viewport_unkept |= viewport;
                    if let Some((name, rule)) = parsed {
                        self.position_tries
                            .entry(name)
                            .or_default()
                            .push((condition, rule, layer));
                    }
                    continue;
                }
                CssRule::Unknown(u) if u.name.eq_ignore_ascii_case("function") => {
                    use lightningcss::traits::ToCss as _;
                    let text = rule
                        .to_css_string(lightningcss::printer::PrinterOptions::default())
                        .unwrap_or_default();
                    let cond = condition.map(|c| self.conditions[c as usize].clone());
                    let table = Rc::get_mut(&mut self.functions)
                        .expect("functions are collected before the engine is shared");
                    table.add(&text, layer, cond, &mut self.diagnostics);
                    self.uses_containers |= table.uses_containers();
                    continue;
                }
                other => {
                    at_rule_ignored(other, &mut self.diagnostics);
                    continue;
                }
            };
            let ((converted, viewport), cq) = container::noting_units(|| {
                mapper::noting_viewport_units(|| mapper::convert_block(&style.declarations))
            });
            self.uses_containers |= cq;
            let first_rule = self.rules.len() as u32;
            let decls =
                capture_rule_text().then(|| Rc::new(mapper::decl_pairs(&style.declarations)));
            let declares_transition =
                converted.normal_transitions.is_some() || converted.important_transitions.is_some();
            let declares_extras = {
                let mut e = converted.normal_extras.clone();
                e.refine(&converted.important_extras);
                e
            };
            for sel in &style.selectors.0 {
                use lightningcss::traits::IntoOwned as _;
                let vt = sel_text(sel).contains("::view-transition");
                let owned: Selector<'static> = if vt {
                    match view_transition::rewrite(&sel_text(sel), self.collecting_ua)
                        .and_then(|text| reparse_selector(&text))
                    {
                        Some(s) => s.clone(),
                        None => {
                            mapper::once(
                                &mut self.diagnostics,
                                format!(
                                    "a view transition pseudo-element selector that cannot be \
                                     compiled was dropped: `{}`",
                                    sel_text(sel)
                                ),
                            );
                            continue;
                        }
                    }
                } else if has::present(&sel_text(sel)) {
                    match has::rewrite(&sel_text(sel)).and_then(|text| reparse_selector(&text)) {
                        Some(s) => s.clone(),
                        None => {
                            mapper::once(
                                &mut self.diagnostics,
                                format!(
                                    "`:has()` with an argument that cannot be compiled — rules                                      using it were dropped (first seen in `{}`)",
                                    sel_text(sel)
                                ),
                            );
                            continue;
                        }
                    }
                } else {
                    sel.clone().into_owned()
                };
                let owned = state_groups::forgive(owned, None);
                // UA rules lose to every author rule; a split group keeps the specificity it had whole.
                let specificity = if self.collecting_ua {
                    0
                } else {
                    owned.specificity()
                };
                let owned = state_groups::forgive(owned, Some(&mut self.diagnostics));
                let variants: Vec<Selector<'static>> = match state_groups::expand(&sel_text(&owned))
                {
                    Some(texts) => texts
                        .iter()
                        .filter_map(|t| reparse_selector(t))
                        .cloned()
                        .collect(),
                    None => vec![owned],
                };
                for owned in variants {
                    let owned = state_groups::unwrap(owned);
                    let sel = &owned;
                    let live = state_groups::live(sel);
                    let single_peer = live && state_groups::single_peer(sel);
                    let Some((states, ancestor)) = classify_states(sel, &mut self.diagnostics)
                    else {
                        continue;
                    };
                    let pseudo = rule_pseudo(sel).and_then(pseudo_box);
                    let control_origin = if pseudo.is_some_and(|p| {
                        p.control_index().is_some() || matches!(p, PseudoElement::EditorPart(..))
                    }) {
                        let Some(origin) = control_origin_selector(sel) else {
                            continue;
                        };
                        Some(Box::new(origin))
                    } else {
                        None
                    };
                    if !audit_selector(sel, &mut self.diagnostics) {
                        continue;
                    }
                    if !probe_runnable(sel) {
                        self.diagnostics.push(format!(
                            "selector rejected (matcher cannot run it — :has()/nesting?): {}",
                            sel_text(sel)
                        ));
                        continue;
                    }
                    let generated =
                        matches!(pseudo, Some(PseudoElement::Before | PseudoElement::After))
                            && (states | ancestor.map_or(0, |a| a.states))
                                & !(STATE_HOVER | STATE_FOCUS_VISIBLE)
                                == 0;
                    if pseudo.is_some()
                        && !generated
                        && ((states != 0 && pseudo.is_some_and(|p| p.control_index().is_none()))
                            || ancestor.is_some())
                    {
                        self.diagnostics.push(format!(
                        "a state-qualified pseudo-element rule is dropped (v1) — the generated                          box is not in the pointer-state ladder. Drive it from an ATTRIBUTE on                          the originating element instead (`[data-state=open]::after`), which does                          match: {}",
                        sel_text(sel)
                    ));
                        continue;
                    }
                    // Advisories ride with the rule and are said when it matches: a Tailwind sheet
                    // carries a `focus:z-10` whether or not anything is focusable.
                    let mut rule_diagnostics: Vec<String> = converted
                        .diagnostics
                        .as_deref()
                        .cloned()
                        .unwrap_or_default();
                    if pseudo.is_some_and(|p| p.control_index().is_some())
                        && states.count_ones() > 1
                        && (converted.normal.is_some()
                            || converted.important.is_some()
                            || converted.normal_dynamic.is_some()
                            || converted.important_dynamic.is_some()
                            || converted.normal_font.is_some()
                            || converted.important_font.is_some())
                    {
                        rule_diagnostics.push(format!(
                        "Paint and layout declarations use the strongest state in gpui's state ladder (active, hover, focus-visible, focus, focus-within). Custom properties require every named state to match: {}",
                        sel_text(sel)
                    ));
                    }
                    if !generated
                        && (states != 0 || ancestor.is_some())
                        && !pseudo.is_some_and(|p| p.control_index().is_some())
                    {
                        // Only fields the author wrote count: some `Extras` are derived
                        // (`background_key_color`), and guarding on "any extra" flagged every
                        // `hover:bg-*` utility.
                        let names = extras_names(&declares_extras);
                        if !names.is_empty() {
                            rule_diagnostics.push(format!(
                            "{names} on a state selector applies unconditionally (v1) — these                              values are read from the base state only, not from gpui's state                              ladder: {}",
                            sel_text(sel)
                        ));
                        }
                        if declares_transition {
                            // State refinements are installed into gpui's own state ladder and never
                            // pass through our animator, so a `transition` declared on a state rule
                            // cannot run.
                            rule_diagnostics.push(format!(
                            "transition declared on a state selector is ignored (v1) — move it                              to the base rule: {}",
                            sel_text(sel)
                        ));
                        }
                    }
                    self.sibling_combinators |= has_sibling_combinator(sel);
                    self.group_states |= ancestor.is_some();
                    self.generated_states |= generated && (states != 0 || ancestor.is_some());
                    self.state_custom |= pseudo.is_none()
                        && (live || states != 0 || ancestor.is_some())
                        && (converted.normal_custom.is_some()
                            || converted.important_custom.is_some());
                    self.index.file(sel, self.rules.len() as u32);
                    self.rules.push(RuleEntry {
                        has_important: !style.declarations.important_declarations.is_empty(),
                        layer,
                        index: self.rules.len() as u32,
                        selector: owned,
                        live,
                        single_peer,
                        control_origin,
                        normal: converted.normal.clone(),
                        important: converted.important.clone(),
                        normal_transitions: converted.normal_transitions.clone(),
                        important_transitions: converted.important_transitions.clone(),
                        normal_transition_declarations: converted
                            .normal_transition_declarations
                            .clone(),
                        important_transition_declarations: converted
                            .important_transition_declarations
                            .clone(),
                        normal_animations: converted.normal_animations.clone(),
                        important_animations: converted.important_animations.clone(),
                        normal_animation_patch: converted.normal_animation_patch.clone(),
                        important_animation_patch: converted.important_animation_patch.clone(),
                        has_extras: RuleEntry::has_extras(&converted),
                        anchors: RuleEntry::anchors(&converted),
                        normal_extras: converted.normal_extras.clone(),
                        important_extras: converted.important_extras.clone(),
                        normal_custom: converted.normal_custom.clone(),
                        important_custom: converted.important_custom.clone(),
                        normal_dynamic: converted.normal_dynamic.clone(),
                        important_dynamic: converted.important_dynamic.clone(),
                        normal_font: converted.normal_font.clone(),
                        important_font: converted.important_font.clone(),
                        specificity,
                        order: *order,
                        starting,
                        states,
                        ancestor,
                        pseudo,
                        vt,
                        condition,
                        container: self.collecting_container,
                        cq,
                        viewport,
                        diagnostics: (!rule_diagnostics.is_empty())
                            .then(|| Rc::new(std::mem::take(&mut rule_diagnostics))),
                        decls: decls.clone(),
                    });
                    *order += 1;
                }
            }
            let rules = first_rule..self.rules.len() as u32;
            if converted.normal_custom.is_some() && style.selectors.0.len() == 4 {
                let mut selectors = style
                    .selectors
                    .0
                    .iter()
                    .map(|s| sel_text(s).trim_start_matches(':').to_owned())
                    .collect::<Vec<_>>();
                selectors.sort_unstable();
                if selectors == ["*", "after", "backdrop", "before"] {
                    self.reset_blocks.push(rules.clone());
                }
            }
            if let Some(rollback) = &mut self.rollback {
                rollback.record(rules.clone(), &style.declarations);
            }
            if viewport && !rules.is_empty() {
                use lightningcss::traits::ToCss as _;
                let declarations = style
                    .declarations
                    .to_css_string(lightningcss::printer::PrinterOptions::default())
                    .ok()
                    .and_then(|css| {
                        ViewportDeclarations::try_new(css, |css| {
                            DeclarationBlock::parse_string(
                                css,
                                ParserOptions {
                                    error_recovery: true,
                                    ..Default::default()
                                },
                            )
                            .map_err(|_| ())
                        })
                        .ok()
                    });
                if let Some(declarations) = declarations {
                    self.viewport_blocks.push(ViewportBlock {
                        declarations,
                        rules,
                    });
                } else {
                    self.viewport_unkept = true;
                }
            }
            for nested in &style.rules.0 {
                if matches!(
                    nested,
                    CssRule::StartingStyle(_)
                        | CssRule::NestedDeclarations(_)
                        | CssRule::Style(_)
                        | CssRule::Media(_)
                        | CssRule::Supports(_)
                        | CssRule::Container(_)
                        | CssRule::LayerBlock(_)
                ) {
                    self.collect_scope(
                        std::slice::from_ref(nested),
                        condition,
                        order,
                        starting,
                        Some(style),
                    );
                }
            }
        }
    }

    #[doc(hidden)]
    pub fn into_parts_for_measuring(self) -> Vec<(&'static str, usize, Box<dyn std::any::Any>)> {
        fn part<T: 'static>(
            name: &'static str,
            v: Vec<T>,
        ) -> (&'static str, usize, Box<dyn std::any::Any>) {
            (name, v.len() * std::mem::size_of::<T>(), Box::new(v))
        }
        let table = self.rules.capacity() * std::mem::size_of::<RuleEntry>();
        let n = self.rules.len();
        let mut selectors = Vec::with_capacity(n);
        let mut refinements = Vec::with_capacity(n);
        let mut transitions = Vec::with_capacity(n);
        let mut animations = Vec::with_capacity(n);
        let mut extras = Vec::with_capacity(n);
        let mut custom = Vec::with_capacity(n);
        let mut dynamic = Vec::with_capacity(n);
        let mut font = Vec::with_capacity(n);
        let mut diagnostics = Vec::with_capacity(n);
        let mut decls = Vec::with_capacity(n);
        for r in self.rules {
            font.push((r.normal_font, r.important_font));
            selectors.push(r.selector);
            refinements.push((r.normal, r.important));
            transitions.push((r.normal_transitions, r.important_transitions));
            animations.push((
                r.normal_animations,
                r.important_animations,
                r.normal_animation_patch,
                r.important_animation_patch,
            ));
            extras.push((r.normal_extras, r.important_extras));
            custom.push((r.normal_custom, r.important_custom));
            dynamic.push((r.normal_dynamic, r.important_dynamic));
            diagnostics.push(r.diagnostics);
            decls.push(r.decls);
        }
        vec![
            (
                "rule table (every field inline, before the parts below moved out)",
                table,
                Box::new(()),
            ),
            part("selectors", selectors),
            part("style refinements (normal, !important)", refinements),
            part("extras (normal, !important)", extras),
            part("transitions", transitions),
            part("animations", animations),
            part("custom properties", custom),
            part("var()-composed declarations", dynamic),
            part("font-relative declarations", font),
            part("per-rule advisories", diagnostics),
            part("author text (devtools capture)", decls),
            ("rule index", 0, Box::new(self.index)),
            (
                "@media conditions and their text",
                0,
                Box::new((self.conditions, self.condition_text)),
            ),
            ("@keyframes", 0, Box::new(self.keyframes)),
            ("viewport blocks", 0, Box::new(self.viewport_blocks)),
            ("sheet advisories", 0, Box::new(self.diagnostics)),
        ]
    }

    pub fn rebase_viewport(&mut self) -> bool {
        if self.viewport_unkept {
            return false;
        }
        self.generation = next_generation();
        for block in &self.viewport_blocks {
            let converted = block
                .declarations
                .with_dependent(|_, declarations| mapper::convert_block(declarations));
            for i in block.rules.clone() {
                self.rules[i as usize].set_declarations(&converted);
            }
        }
        true
    }

    fn push_condition(&mut self, cond: media::Cond, parent: Option<u32>, text: &str) -> u32 {
        let cond = match parent {
            Some(p) => self.conditions[p as usize].clone().and(cond),
            None => cond,
        };
        let text = match parent {
            Some(p) => format!("{} and {text}", self.condition_text[p as usize]),
            None => text.to_string(),
        };
        if let Some(i) = self.conditions.iter().position(|c| *c == cond) {
            return i as u32;
        }
        self.pressure_conditions |= cond.uses_compute_pressure();
        self.conditions.push(cond);
        self.condition_text.push(text);
        (self.conditions.len() - 1) as u32
    }

    pub fn compute<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&StyleRefinement>,
        env: &Env,
    ) -> ComputedStates {
        self.compute_with(node, inline, None, env)
    }

    pub fn compute_with<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&StyleRefinement>,
        inline_transitions: Option<&Rc<Vec<TransitionSpec>>>,
        env: &Env,
    ) -> ComputedStates {
        if inline.is_none() && inline_transitions.is_none() {
            return self.compute_node(
                node,
                None,
                &Rc::new(Vars::default()),
                None,
                env,
                &mut Vec::new(),
            );
        }
        self.compute_full(node, inline, inline_transitions, Extras::default(), env)
    }

    pub fn compute_full<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&StyleRefinement>,
        inline_transitions: Option<&Rc<Vec<TransitionSpec>>>,
        inline_extras: Extras,
        env: &Env,
    ) -> ComputedStates {
        let style = InlineStyle {
            refinement: inline.map(|r| Rc::new(r.clone())),
            transitions: inline_transitions.cloned(),
            extras: inline_extras,
            ..Default::default()
        };
        let mut diagnostics = Vec::new();
        self.compute_node(
            node,
            Some(&style),
            &Rc::new(Vars::default()),
            None,
            env,
            &mut diagnostics,
        )
    }

    /// Custom properties inherit, so the caller must walk the tree in document order and thread
    /// each node's `vars` into its children. `diagnostics` are per element; the caller dedupes.
    pub fn compute_node<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&InlineStyle>,
        parent_vars: &Rc<Vars>,
        parent_color: Option<gpui::Hsla>,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> ComputedStates {
        self.compute_node_at(
            node,
            inline,
            parent_vars,
            parent_color,
            mapper::rem_basis(),
            env,
            diagnostics,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_node_at<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&InlineStyle>,
        parent_vars: &Rc<Vars>,
        parent_color: Option<gpui::Hsla>,
        parent_font_size: f32,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> ComputedStates {
        self.compute_node_with_font(
            node,
            inline,
            parent_vars,
            parent_color,
            parent_font_size,
            &gpui::Font::default(),
            env,
            diagnostics,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_node_with_font<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&InlineStyle>,
        parent_vars: &Rc<Vars>,
        parent_color: Option<gpui::Hsla>,
        parent_font_size: f32,
        parent_font: &gpui::Font,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> ComputedStates {
        self.compute_node_with_text(
            node,
            inline,
            parent_vars,
            parent_color,
            parent_font_size,
            parent_font,
            LineBasis::default(),
            env,
            diagnostics,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn compute_node_with_text<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&InlineStyle>,
        parent_vars: &Rc<Vars>,
        parent_color: Option<gpui::Hsla>,
        parent_font_size: f32,
        parent_font: &gpui::Font,
        parent_line: LineBasis,
        env: &Env,
        diagnostics: &mut Vec<String>,
    ) -> ComputedStates {
        self.compute_node_mode(
            node,
            inline,
            parent_vars,
            parent_color,
            parent_font_size,
            parent_font,
            parent_line,
            env,
            diagnostics,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_node_mode<D: MatchDom>(
        &self,
        node: D,
        inline: Option<&InlineStyle>,
        parent_vars: &Rc<Vars>,
        parent_color: Option<gpui::Hsla>,
        parent_font_size: f32,
        parent_font: &gpui::Font,
        parent_line: LineBasis,
        env: &Env,
        diagnostics: &mut Vec<String>,
        starting: bool,
    ) -> ComputedStates {
        let guessed = OWN_COLOR_GUESS.with(std::cell::Cell::take);
        let _viewport = mapper::ViewportUnitScope::enter();
        let percent_basis = container::PercentBasis::enter(node.key().try_into().ok());
        let _functions = functions::Scope::enter(&self.functions, Some(parent_vars));
        let probe = perf_on();
        let t0 = probe.then(std::time::Instant::now);
        let el = element::El(node, false);
        let mut matched: Vec<&RuleEntry> = Vec::new();
        let mut generated_dependencies = Vec::new();
        let deps = std::cell::RefCell::new(element::Watches::default());
        let mut custom_dependencies = Vec::new();
        let mut inactive_custom = Vec::new();
        let mut tested = 0u64;
        let mut by_bucket = [0u32; 6];
        self.candidates(&node, &mut |i, bucket| {
            let rule = &self.rules[i as usize];
            match rule.pseudo {
                Some(PseudoElement::Marker) if !node.has_tag("li") => return,
                Some(PseudoElement::DetailsContent) if !node.has_tag("details") => return,
                _ => {}
            }
            if let Some(c) = rule.condition {
                if !self.conditions[c as usize].eval(env) {
                    return;
                }
            }
            tested += 1;
            by_bucket[bucket] += 1;
            let mode = if rule.pseudo.is_some() && rule.control_origin.is_none() {
                MatchingMode::ForStatelessPseudoElement
            } else {
                MatchingMode::Normal
            };
            let mut ctx: MatchingContext<'_, '_, element::Impl> =
                MatchingContext::new(mode, None, None, QuirksMode::NoQuirks);
            let selector = rule.control_origin.as_deref().unwrap_or(&rule.selector);
            let hit = if rule.live {
                let obs = element::Observer {
                    deps: &deps,
                    peer_subject: rule.single_peer.then(|| node.key()),
                };
                let hit = matches_selector(
                    selector,
                    0,
                    None,
                    &element::El(node, obs),
                    &mut ctx,
                    &mut |_, _| {},
                );
                if rule.single_peer {
                    deps.borrow_mut().finish(node, hit);
                }
                hit
            } else {
                matches_selector(selector, 0, None, &el, &mut ctx, &mut |_, _| {})
            };
            if hit
                && rule
                    .container
                    .is_none_or(|q| self.container_queries[q as usize].eval(parent_vars))
            {
                let stateful = rule.states != 0 || rule.ancestor.is_some();
                let generated = matches!(
                    rule.pseudo,
                    Some(PseudoElement::Before | PseudoElement::After)
                );
                let custom = D::CASCADE_STATE
                    && rule.pseudo.is_none()
                    && (rule.normal_custom.is_some()
                        || rule.important_custom.is_some()
                        || rule.anchors);
                if stateful && (generated || custom) {
                    let watchers = if generated {
                        &mut generated_dependencies
                    } else {
                        &mut custom_dependencies
                    };
                    let mut watch = |key, states| {
                        for (bit, interaction) in [
                            (STATE_HOVER, Interaction::Hover),
                            (STATE_ACTIVE, Interaction::Active),
                            (STATE_FOCUS, Interaction::Focus),
                            (STATE_FOCUS_VISIBLE, Interaction::FocusVisible),
                            (STATE_FOCUS_WITHIN, Interaction::FocusWithin),
                        ] {
                            if states & bit != 0 && !watchers.contains(&(key, interaction)) {
                                watchers.push((key, interaction));
                            }
                        }
                    };
                    watch(node.key(), rule.states);
                    if let Some(a) = rule.ancestor {
                        matching_group_ancestors(&node, &rule.selector, a.offset)
                            .for_each(|key| watch(key, a.states));
                    }
                    let mut live = MatchingContext::new(mode, None, None, QuirksMode::NoQuirks);
                    if !matches_selector(
                        &rule.selector,
                        0,
                        None,
                        &element::El(node, true),
                        &mut live,
                        &mut |_, _| {},
                    ) {
                        if generated {
                            return;
                        }
                        inactive_custom.push(i);
                    }
                }
                matched.push(rule);
            }
        });
        let live_deps = deps.into_inner().into_vec();
        if custom_dependencies.is_empty() {
            custom_dependencies = live_deps;
        } else {
            custom_dependencies.extend(live_deps);
        }
        let has_starting = !starting && matched.iter().any(|rule| rule.starting);
        if has_starting {
            matched.retain(|rule| !rule.starting);
        }
        let index_of = |r: &RuleEntry| r.index;
        let order = self.layers.ranks(env);
        let ranks = order.as_deref().unwrap_or_default();
        matched.sort_by_key(|r| r.sort_key(ranks));
        let reverted;
        if let Some(rollback) = &self.rollback {
            reverted = rollback.apply(&matched, ranks);
            for (i, rule) in &reverted {
                matched[*i] = rule;
            }
        }
        let disabled = node.disabled_declarations();
        let mut edits = Vec::new();
        if !disabled.is_empty() {
            for (i, rule) in matched.iter().enumerate() {
                if !disabled.iter().any(|&(order, _)| order == rule.order) {
                    continue;
                }
                let Some(decls) = &rule.decls else { continue };
                let mut body = String::new();
                for (j, (name, value, important)) in decls.iter().enumerate() {
                    if disabled.contains(&(rule.order, j)) {
                        continue;
                    }
                    body.push_str(name);
                    body.push(':');
                    body.push_str(value);
                    if *important {
                        body.push_str(" !important");
                    }
                    body.push(';');
                }
                if let Ok(block) = lightningcss::declaration::DeclarationBlock::parse_string(
                    &body,
                    Default::default(),
                ) {
                    let mut edited = (*rule).clone();
                    edited.has_important = !block.important_declarations.is_empty();
                    edited.set_declarations(&mapper::convert_block(&block));
                    edits.push((i, edited));
                }
            }
            for (i, rule) in &edits {
                matched[*i] = rule;
            }
        }
        let t1 = probe.then(std::time::Instant::now);

        let uses_siblings = (inline.is_some()
            || self.has_keyframes()
            || matched.iter().any(|r| r.has_variable_inputs()))
            && (self.uses_sibling_functions
                || inline.is_some_and(InlineStyle::might_use_siblings)
                || parent_vars.uses_siblings());
        let sibling_scope = uses_siblings.then(|| {
            let (index, count) = node.sibling_values();
            siblings::Scope::enter(index, count)
        });
        let root = node.is_root();
        let share_key = (self.share
            && edits.is_empty()
            && !uses_siblings
            && !starting
            && !has_starting
            && generated_dependencies.is_empty()
            && custom_dependencies.is_empty()
            && inline.is_none()
            && !self.functions.uses_containers()
            && !matched.iter().any(|r| r.ancestor.is_some() || r.cq))
        .then(|| {
            let rules = matched.iter().map(|r| index_of(r)).collect();
            share::Key::new(
                self.generation,
                root,
                rules,
                parent_vars,
                parent_color,
                parent_font_size,
                parent_font,
                parent_line,
                env,
            )
        });
        if let Some(key) = &share_key {
            let hit = share::lookup(key);
            if probe {
                perf::note_share(hit.is_some());
            }
            if let Some(states) = hit {
                if let (Some(t0), Some(t1)) = (t0, t1) {
                    let ms = t1.saturating_duration_since(t0).as_secs_f32() * 1000.0;
                    perf::note_node(tested, ms, 0.0, 0.0);
                    perf::note_split(by_bucket, matched.len());
                }
                return states;
            }
        }
        let parent_current = parent_color.unwrap_or_else(gpui::black);
        let current_color =
            mapper::CurrentColorScope::enter(parent_color, guessed.unwrap_or(parent_current));

        // Duplicates stay (`vars::resolve` is last-wins in push order). Borrowed because Tailwind's
        // universal block is ~40 declarations per element.
        let priorities = if inline
            .is_some_and(|s| s.priority.is_some() || s.important_motion.is_some())
            || matched.iter().any(|r| r.has_important)
        {
            &[false, true][..]
        } else {
            &[false][..]
        };
        let mut own_custom: Vec<&(String, String)> = Vec::new();
        let mut state_custom: [Vec<&(String, String)>; STATE_RUNGS] = Default::default();
        for &important_pass in priorities {
            for r in cascade(&matched, important_pass) {
                let declared = if important_pass {
                    &r.important_custom
                } else {
                    &r.normal_custom
                };
                if let Some(list) = declared {
                    if D::CASCADE_STATE && r.pseudo.is_none() {
                        if !inactive_custom.contains(&index_of(r)) {
                            own_custom.extend(list.iter());
                        }
                    } else {
                        match rung_of(r.states) {
                            None => own_custom.extend(list.iter()),
                            Some(rung) => state_custom[rung].extend(list.iter()),
                        }
                    }
                }
            }
            if let Some(inline) = inline {
                if let Some(priority) = &inline.priority {
                    if let Some(custom) = &priority[important_pass as usize].custom {
                        own_custom.extend(custom.iter());
                    }
                } else if !important_pass {
                    own_custom.extend(inline.custom.iter());
                }
            }
        }
        let _parent_line = mapper::LineScope::enter(parent_line, parent_font_size);
        let registrations = self.registry(env);
        let mut dependent = Vec::new();
        let resolve_vars = |decls: &[_],
                            size,
                            diagnostics: &mut Vec<String>,
                            reads: &mut Vec<_>| {
            if let Some(registry) = &registrations {
                mapper::with_font_basis(size, || {
                    vars::resolve_registered(parent_vars, decls, reads, registry, env, diagnostics)
                })
            } else {
                vars::resolve_from(
                    parent_vars,
                    decls,
                    env,
                    diagnostics,
                    parent_vars,
                    &[],
                    reads,
                )
            }
        };
        let ((mut vars, schemed), line_vars) = if registrations.is_some() {
            mapper::noting_line_units(|| {
                mapper::noting_light_dark(|| {
                    resolve_vars(&own_custom, parent_font_size, diagnostics, &mut dependent)
                })
            })
        } else {
            (
                (
                    resolve_vars(&own_custom, parent_font_size, diagnostics, &mut dependent),
                    false,
                ),
                false,
            )
        };
        let _color_scheme = mapper::ColorSchemeScope::enter(used_dark(&vars, env));
        let resolve_state = |rung: usize, size, diagnostics: &mut Vec<String>| {
            let mut combined = own_custom.clone();
            combined.extend(state_custom[rung].iter().copied());
            Some(resolve_vars(&combined, size, diagnostics, &mut Vec::new()))
        };
        let mut state_lines = [false; STATE_RUNGS];
        let mut state_vars: [Option<Rc<Vars>>; STATE_RUNGS] = std::array::from_fn(|i| {
            if state_custom[i].is_empty() {
                return None;
            }
            let (values, used) =
                mapper::noting_line_units(|| resolve_state(i, parent_font_size, diagnostics));
            state_lines[i] = used;
            values
        });

        let mut font_size: Option<f32> = None;
        let mut rung_font: [Option<f32>; STATE_RUNGS] = [None; STATE_RUNGS];
        for &important_pass in priorities {
            for r in cascade(&matched, important_pass) {
                if r.pseudo.is_some() || r.ancestor.is_some() {
                    continue;
                }
                let rung = rung_of(r.states);
                let scope = rung.and_then(|i| state_vars[i].as_ref()).unwrap_or(&vars);
                if let Some(size) = mapper::with_font_face(parent_font, || {
                    r.half(important_pass)
                        .font_size(scope, env, parent_font_size)
                }) {
                    match rung {
                        None => font_size = Some(size),
                        Some(i) => rung_font[i] = Some(size),
                    }
                }
            }
            let inline_half = inline.and_then(|i| Half::of_inline_at(i, important_pass));
            if let Some(size) = mapper::with_font_face(parent_font, || {
                inline_half.and_then(|(half, _)| half.font_size(&vars, env, parent_font_size))
            }) {
                font_size = Some(size);
            }
        }
        let font_size = font_size.unwrap_or(parent_font_size);
        if registrations.is_some() {
            if (schemed || font_size != parent_font_size) && !own_custom.is_empty() {
                vars = resolve_vars(&own_custom, font_size, diagnostics, &mut dependent);
            }
            for (i, state) in state_vars.iter_mut().enumerate() {
                let size = rung_font[i].unwrap_or(font_size);
                if state.is_some() && size != parent_font_size {
                    *state = resolve_state(i, size, diagnostics);
                }
            }
        }
        let mut descriptor = gpui::TextStyleRefinement::default();
        let mut rung_descriptors: [gpui::TextStyleRefinement; STATE_RUNGS] = Default::default();
        let mut fold_descriptor = |half: Half<'_>, rung: Option<usize>| {
            if rung.is_none() {
                half.font_descriptor(&vars, env, font_size, parent_font, &mut descriptor);
            }
            // A percentage uses this state's font size. Later base rules can also override a state's leading.
            for (i, target) in rung_descriptors.iter_mut().enumerate() {
                if let Some(index) = rung {
                    if index != i {
                        continue;
                    }
                } else if rung_font[i].is_none()
                    && state_vars[i].is_none()
                    && target.line_height.is_none()
                    && target.line_metrics.is_none()
                    && target.font_size_adjust.is_none()
                {
                    continue;
                }
                let size = rung_font[i].unwrap_or(font_size);
                let scope = state_vars[i].as_ref().unwrap_or(&vars);
                half.font_descriptor(scope, env, size, parent_font, target);
            }
        };
        for &important in priorities {
            for rule in cascade(&matched, important)
                .filter(|rule| rule.pseudo.is_none() && rule.ancestor.is_none())
            {
                fold_descriptor(rule.half(important), rung_of(rule.states));
            }
            if let Some((half, _)) = inline.and_then(|i| Half::of_inline_at(i, important)) {
                fold_descriptor(half, None);
            }
        }
        let computed_font = refine_font(parent_font, &descriptor);
        let rung_faces: [gpui::Font; STATE_RUNGS] =
            std::array::from_fn(|index| refine_font(&computed_font, &rung_descriptors[index]));
        let mut line_basis = parent_line.refine(&descriptor);
        if root {
            line_basis = line_basis.at_root(font_size, &computed_font, &self.root_line);
        }
        let rung_lines: [LineBasis; STATE_RUNGS] = std::array::from_fn(|i| {
            let line = line_basis.refine(&rung_descriptors[i]);
            if root
                && (line != line_basis || rung_font[i].is_some() || rung_faces[i] != computed_font)
            {
                line.at_root(
                    rung_font[i].unwrap_or(font_size),
                    &rung_faces[i],
                    &self.root_line,
                )
            } else {
                line
            }
        });
        if line_vars {
            let _line = mapper::LineScope::enter(line_basis, font_size);
            vars = mapper::with_font_face(&computed_font, || {
                resolve_vars(&own_custom, font_size, diagnostics, &mut dependent)
            });
        }
        if line_vars || state_lines.contains(&true) {
            for (i, state) in state_vars.iter_mut().enumerate() {
                if state_lines[i]
                    || (line_vars
                        && (rung_lines[i] != line_basis
                            || rung_font[i].is_some()
                            || rung_faces[i] != computed_font))
                {
                    let size = rung_font[i].unwrap_or(font_size);
                    let _line = mapper::LineScope::enter(rung_lines[i], size);
                    *state = mapper::with_font_face(&rung_faces[i], || {
                        resolve_state(i, size, diagnostics)
                    });
                }
            }
        }
        let t2 = probe.then(std::time::Instant::now);

        for r in &matched {
            if let Some(list) = &r.diagnostics {
                for d in list.iter() {
                    mapper::once(diagnostics, d.clone());
                }
            }
        }

        let mut base = StyleRefinement::default();
        let mut hover = StyleRefinement::default();
        let mut active = StyleRefinement::default();
        let mut focus = StyleRefinement::default();
        let mut focus_visible = StyleRefinement::default();
        let mut focus_within = StyleRefinement::default();
        let (mut any_hover, mut any_active) = (false, false);
        let (mut any_focus, mut any_focus_visible, mut any_focus_within) = (false, false, false);
        // `.group:hover .this` — one group per state, because gpui carries one `group_hover` / one
        // `group_active` per element.
        let mut group = GroupFold::default();
        let mut transitions: Option<Rc<Vec<TransitionSpec>>> = None;
        let mut animations: Option<Rc<Vec<AnimationSpec>>> = None;
        let mut animation_patch = keyframes::AnimationPatch::default();
        let mut extras = Extras::default();
        // Kept out of `base`: a `::after { content: "" }` must not give the originating element an
        // empty content string.
        let mut before: Option<(StyleRefinement, Extras)> = None;
        let mut after: Option<(StyleRefinement, Extras)> = None;
        let mut placeholder: Option<(StyleRefinement, Extras)> = None;
        let mut selection: Option<(StyleRefinement, Extras)> = None;
        let mut parts: [Option<Box<(StyleRefinement, Extras)>>; 2] = Default::default();
        let mut file_button: Option<(StyleRefinement, Extras)> = None;
        let mut controls: [Option<ControlFold>; 5 + DatePart::COUNT] = Default::default();
        let mut editor_parts: Vec<(EditorPartKind, &'static str, (StyleRefinement, Extras))> =
            Vec::new();
        let mut rung_outline = [mapper::OutlinePatch::default(); STATE_RUNGS];
        let mut held_decoration: Option<mapper::DecorationPatch> = None;
        macro_rules! over_state_buckets {
            ($half:expr_2021) => {{
                let rungs = [
                    (any_active, &mut active),
                    (any_hover, &mut hover),
                    (any_focus_visible, &mut focus_visible),
                    (any_focus, &mut focus),
                    (any_focus_within, &mut focus_within),
                ];
                for (index, (seen, bucket)) in rungs.into_iter().enumerate() {
                    if !seen {
                        continue;
                    }
                    let (mut scratch, mut quiet) = (extras.clone(), Vec::new());
                    rung_outline[index].refine(&$half.extras.outline);
                    $half.seed_grid_lines(bucket, &base);
                    $half.apply(
                        state_vars[index].as_ref().unwrap_or(&vars),
                        env,
                        rung_font[index].unwrap_or(font_size),
                        parent_font_size,
                        &rung_faces[index],
                        parent_font,
                        rung_lines[index],
                        bucket,
                        &mut scratch,
                        &mut quiet,
                    );
                }
                for (_, bucket) in group.buckets_mut() {
                    let (mut scratch, mut quiet) = (extras.clone(), Vec::new());
                    $half.seed_grid_lines(bucket, &base);
                    $half.apply(
                        &vars,
                        env,
                        font_size,
                        parent_font_size,
                        &computed_font,
                        parent_font,
                        line_basis,
                        bucket,
                        &mut scratch,
                        &mut quiet,
                    );
                }
            }};
        }
        // Whether the fold read live interaction state, which makes it unshareable.
        let mut live_fold = false;
        // A state rule also wins, against the earlier rules there, in the buckets applied after its
        // own when their states hold together.
        macro_rules! over_later_buckets {
            ($half:expr_2021, $home:expr_2021, $need:expr_2021) => {{
                let (half, home, need): (Half<'_>, Slot, Need) = ($half, $home, $need);
                let rungs = [
                    (any_active, &mut active),
                    (any_hover, &mut hover),
                    (any_focus_visible, &mut focus_visible),
                    (any_focus, &mut focus),
                    (any_focus_within, &mut focus_within),
                ];
                for (index, (seen, bucket)) in rungs.into_iter().enumerate() {
                    let slot = Slot::Own(index);
                    if !seen || slot.position() <= home.position() {
                        continue;
                    }
                    let folded = fold_over(
                        need.beyond(slot, None),
                        &node,
                        bucket,
                        &mut custom_dependencies,
                        &mut live_fold,
                        |into| {
                            let (mut scratch, mut quiet) = (extras.clone(), Vec::new());
                            half.apply(
                                state_vars[index].as_ref().unwrap_or(&vars),
                                env,
                                rung_font[index].unwrap_or(font_size),
                                parent_font_size,
                                &rung_faces[index],
                                parent_font,
                                rung_lines[index],
                                into,
                                &mut scratch,
                                &mut quiet,
                            );
                        },
                    );
                    if folded {
                        rung_outline[index].refine(&half.extras.outline);
                    }
                }
                for (rung, (key, bucket)) in group.rungs_mut() {
                    let slot = Slot::Group(rung);
                    if slot.position() <= home.position() {
                        continue;
                    }
                    fold_over(
                        need.beyond(slot, Some(*key)),
                        &node,
                        bucket,
                        &mut custom_dependencies,
                        &mut live_fold,
                        |into| {
                            let (mut scratch, mut quiet) = (extras.clone(), Vec::new());
                            half.apply(
                                &vars,
                                env,
                                font_size,
                                parent_font_size,
                                &computed_font,
                                parent_font,
                                line_basis,
                                into,
                                &mut scratch,
                                &mut quiet,
                            );
                        },
                    );
                }
            }};
        }
        for &important_pass in priorities {
            for r in cascade(&matched, important_pass) {
                if let Some(decoration) = held_decoration.take() {
                    extras.decoration = decoration;
                }
                if let Some(which) = r.pseudo {
                    if let Some(index) = which.control_index() {
                        let fold = controls[index].get_or_insert_with(ControlFold::default);
                        let rung = rung_of(r.states);
                        if let Some(rung) = rung {
                            fold.states[rung] = true;
                        }
                        for slot_index in 0..=STATE_RUNGS {
                            if rung.is_some_and(|rung| slot_index != rung + 1) {
                                continue;
                            }
                            let vars = if slot_index == 0 {
                                &vars
                            } else {
                                state_vars[slot_index - 1].as_ref().unwrap_or(&vars)
                            };
                            let slot = &mut fold.slots[slot_index];
                            slot.1.refine(if important_pass {
                                &r.important_extras
                            } else {
                                &r.normal_extras
                            });
                            r.half(important_pass).apply(
                                vars,
                                env,
                                font_size,
                                font_size,
                                &computed_font,
                                &computed_font,
                                line_basis,
                                &mut slot.0,
                                &mut slot.1,
                                diagnostics,
                            );
                        }
                        continue;
                    }
                    if let PseudoElement::EditorPart(kind, name) = which {
                        let at = match editor_parts.iter().position(|p| p.0 == kind && p.1 == name)
                        {
                            Some(at) => at,
                            None => {
                                editor_parts.push((kind, name, Default::default()));
                                editor_parts.len() - 1
                            }
                        };
                        let slot = &mut editor_parts[at].2;
                        slot.1.refine(if important_pass {
                            &r.important_extras
                        } else {
                            &r.normal_extras
                        });
                        r.half(important_pass).apply(
                            &vars,
                            env,
                            font_size,
                            font_size,
                            &computed_font,
                            &computed_font,
                            line_basis,
                            &mut slot.0,
                            &mut slot.1,
                            diagnostics,
                        );
                        continue;
                    }
                    let slot = match which {
                        PseudoElement::Marker | PseudoElement::DetailsContent => {
                            let index = usize::from(which == PseudoElement::DetailsContent);
                            &mut **parts[index].get_or_insert_with(Default::default)
                        }
                        PseudoElement::Before => before.get_or_insert_with(Default::default),
                        PseudoElement::After => after.get_or_insert_with(Default::default),
                        PseudoElement::Placeholder => {
                            placeholder.get_or_insert_with(Default::default)
                        }
                        PseudoElement::Selection => selection.get_or_insert_with(Default::default),
                        PseudoElement::FileSelectorButton => {
                            file_button.get_or_insert_with(Default::default)
                        }
                        _ => unreachable!("control pseudo-elements handled above"),
                    };
                    slot.1.refine(if important_pass {
                        &r.important_extras
                    } else {
                        &r.normal_extras
                    });
                    r.half(important_pass).apply(
                        &vars,
                        env,
                        font_size,
                        font_size,
                        &computed_font,
                        &computed_font,
                        line_basis,
                        &mut slot.0,
                        &mut slot.1,
                        diagnostics,
                    );
                    continue;
                }
                // `border-radius: inherit` is filled into the base after the cascade, so only a
                // base rule may say which corners inherit.
                let state_rule = r.states != 0 || r.ancestor.is_some();
                // Nor may a state rule's `text-decoration-*` reach the base decoration, which is
                // the only one the folded values are applied to.
                if state_rule {
                    held_decoration = Some(extras.decoration);
                }
                let radius_inherit = extras.radius_inherit;
                let svg_before = state_rule.then(|| svg_base(&extras));
                let anchor_before =
                    (r.anchors && inactive_custom.contains(&index_of(r))).then(|| {
                        (
                            extras.anchor.clone(),
                            extras.align_self,
                            extras.justify_self,
                        )
                    });
                if r.has_extras[usize::from(important_pass)] {
                    extras.refine(if important_pass {
                        &r.important_extras
                    } else {
                        &r.normal_extras
                    });
                }
                if state_rule {
                    keep_base_radius_inherit(&mut extras, radius_inherit, diagnostics);
                }
                if let Some(before) = svg_before {
                    keep_base_svg_paint(&mut extras, before, diagnostics);
                }
                let keep_anchor = |extras: &mut Extras| {
                    if let Some(before) = &anchor_before {
                        (extras.anchor, extras.align_self, extras.justify_self) = before.clone();
                    }
                };
                keep_anchor(&mut extras);
                let half = r.half(important_pass);
                if half.is_empty() {
                    continue;
                }
                if let Some(a) = r.ancestor {
                    let Some(key) = nearest_group_ancestor(&node, &r.selector, a.offset) else {
                        continue;
                    };
                    let need = Need {
                        own: r.states,
                        anchor: Some((key, a.states)),
                    };
                    let home = Slot::Group(rung_of(a.states).unwrap_or(4));
                    let rest = need.beyond(home, Some(key));
                    if D::CASCADE_STATE && !rest.is_empty() {
                        live_fold = true;
                        if !rest.holds(&node, &mut custom_dependencies) {
                            continue;
                        }
                    }
                    let Some(bucket) = group.bucket(a.states, key) else {
                        continue;
                    };
                    half.seed_grid_lines(bucket, &base);
                    let svg_before = svg_base(&extras);
                    half.apply(
                        &vars,
                        env,
                        font_size,
                        parent_font_size,
                        &computed_font,
                        parent_font,
                        line_basis,
                        bucket,
                        &mut extras,
                        diagnostics,
                    );
                    if half.font_relative() {
                        keep_base_radius_inherit(&mut extras, radius_inherit, diagnostics);
                    }
                    keep_base_svg_paint(&mut extras, svg_before, diagnostics);
                    keep_anchor(&mut extras);
                    over_later_buckets!(half, home, need);
                    continue;
                }
                let rung = rung_of(r.states);
                let need = Need {
                    own: r.states,
                    anchor: None,
                };
                if let Some(index) = rung {
                    let rest = need.beyond(Slot::Own(index), None);
                    if D::CASCADE_STATE && !rest.is_empty() {
                        live_fold = true;
                        if !rest.holds(&node, &mut custom_dependencies) {
                            continue;
                        }
                    }
                }
                let bucket = if let Some(index) = rung {
                    let (seen, bucket) = match index {
                        0 => (&mut any_active, &mut active),
                        1 => (&mut any_hover, &mut hover),
                        2 => (&mut any_focus_visible, &mut focus_visible),
                        3 => (&mut any_focus, &mut focus),
                        _ => (&mut any_focus_within, &mut focus_within),
                    };
                    *seen = true;
                    half.seed_grid_lines(bucket, &base);
                    bucket
                } else {
                    &mut base
                };
                // Static previews have a map for each rung. A live element has already cascaded
                // the custom declarations from every matching state into its computed map.
                if let Some(index) = rung {
                    rung_outline[index].refine(&half.extras.outline);
                }
                let scope = rung.and_then(|i| state_vars[i].as_ref()).unwrap_or(&vars);
                let basis = rung.and_then(|i| rung_font[i]).unwrap_or(font_size);
                let radius_inherit = extras.radius_inherit;
                let svg_before = rung.is_some().then(|| svg_base(&extras));
                half.apply(
                    scope,
                    env,
                    basis,
                    parent_font_size,
                    rung.map_or(&computed_font, |index| &rung_faces[index]),
                    parent_font,
                    rung.map_or(line_basis, |i| rung_lines[i]),
                    bucket,
                    &mut extras,
                    diagnostics,
                );
                if rung.is_some() && half.font_relative() {
                    keep_base_radius_inherit(&mut extras, radius_inherit, diagnostics);
                }
                if let Some(before) = svg_before {
                    keep_base_svg_paint(&mut extras, before, diagnostics);
                }
                keep_anchor(&mut extras);
                match rung {
                    None => over_state_buckets!(half),
                    Some(index) => over_later_buckets!(half, Slot::Own(index), need),
                }
            }
            if let Some(decoration) = held_decoration.take() {
                extras.decoration = decoration;
            }
            if let Some((half, inline_extras)) =
                inline.and_then(|i| Half::of_inline_at(i, important_pass))
            {
                half.apply(
                    &vars,
                    env,
                    font_size,
                    parent_font_size,
                    &computed_font,
                    parent_font,
                    line_basis,
                    &mut base,
                    &mut extras,
                    diagnostics,
                );
                extras.refine(inline_extras);
                over_state_buckets!(half);
            }
        }
        let mut transition_components = transition::Collector::default();
        for &important in priorities {
            for rule in cascade(&matched, important) {
                if rule.pseudo.is_some() || rule.states != 0 || rule.ancestor.is_some() {
                    continue;
                }
                let declarations = if important {
                    &rule.important_transition_declarations
                } else {
                    &rule.normal_transition_declarations
                };
                if let Some(declarations) = declarations {
                    transition_components.merge_resolved(declarations, &vars, env, diagnostics);
                }
                let patch = if important {
                    &rule.important_animation_patch
                } else {
                    &rule.normal_animation_patch
                };
                if let Some(patch) = patch {
                    patch.apply_over_resolved(
                        &mut animation_patch,
                        &vars,
                        env,
                        font_size,
                        diagnostics,
                    );
                }
            }
            if let Some(inline) = inline {
                if inline.normal_motion.is_some() || inline.important_motion.is_some() {
                    let motion = if important {
                        &inline.important_motion
                    } else {
                        &inline.normal_motion
                    };
                    if let Some(motion) = motion {
                        if let Some(declarations) = &motion.transitions {
                            transition_components.merge_resolved(
                                declarations,
                                &vars,
                                env,
                                diagnostics,
                            );
                        }
                        if let Some(patch) = &motion.animations {
                            patch.apply_over_resolved(
                                &mut animation_patch,
                                &vars,
                                env,
                                font_size,
                                diagnostics,
                            );
                        }
                    }
                } else if !important {
                    if let Some(list) = &inline.transitions {
                        transition_components.merge(&transition::Collector::from_specs(list));
                    }
                    if let Some(list) = &inline.animations {
                        animations = Some(list.clone());
                        if let Some(patch) =
                            keyframes::AnimationCollector::from_specs(list).finish().1
                        {
                            patch.apply_over_resolved(
                                &mut animation_patch,
                                &vars,
                                env,
                                font_size,
                                diagnostics,
                            );
                        }
                    }
                    if let Some(patch) = &inline.animation_patch {
                        patch.apply_over_resolved(
                            &mut animation_patch,
                            &vars,
                            env,
                            font_size,
                            diagnostics,
                        );
                    }
                }
            }
        }
        if let Some(list) = transition_components.finish() {
            transitions = Some(Rc::new(list));
        }

        let base_font_relative = matched
            .iter()
            .filter(|r| r.pseudo.is_none() && r.ancestor.is_none() && r.states == 0)
            .any(|r| r.half(false).font_relative() || r.half(true).font_relative())
            || inline.is_some_and(|i| Half::of_inline(i).font_relative());
        if base_font_relative {
            let rungs = [
                &mut active,
                &mut hover,
                &mut focus_visible,
                &mut focus,
                &mut focus_within,
            ];
            let seen = [
                &mut any_active,
                &mut any_hover,
                &mut any_focus_visible,
                &mut any_focus,
                &mut any_focus_within,
            ];
            for (i, (bucket, seen)) in rungs.into_iter().zip(seen).enumerate() {
                let size = rung_font[i].unwrap_or(font_size);
                let scope = state_vars[i].as_ref().unwrap_or(&vars);
                if state_vars[i].is_some() {
                    *seen = true;
                } else if size == font_size
                    && rung_faces[i] == computed_font
                    && rung_lines[i] == line_basis
                {
                    continue;
                }
                let mut again = StyleRefinement::default();
                let mut scratch = Extras::default();
                let mut quiet = Vec::new();
                for &important_pass in priorities {
                    for r in cascade(&matched, important_pass)
                        .filter(|r| r.pseudo.is_none() && r.ancestor.is_none() && r.states == 0)
                    {
                        r.half(important_pass).apply(
                            scope,
                            env,
                            size,
                            parent_font_size,
                            &rung_faces[i],
                            parent_font,
                            rung_lines[i],
                            &mut again,
                            &mut scratch,
                            &mut quiet,
                        );
                    }
                    if let Some((half, _)) =
                        inline.and_then(|inline| Half::of_inline_at(inline, important_pass))
                    {
                        half.apply(
                            scope,
                            env,
                            size,
                            parent_font_size,
                            &rung_faces[i],
                            parent_font,
                            rung_lines[i],
                            &mut again,
                            &mut scratch,
                            &mut quiet,
                        );
                    }
                }
                again.refine(bucket);
                *bucket = again;
            }
        }
        if group.conflict {
            diagnostics.push(
                "this element is styled by rules on the same state of TWO different ancestors \
                 (`group-hover:`, `.menu:focus .item`) — an element follows one ancestor per \
                 state, so only the first (most specific) one applies. Give the outer group its \
                 own named variant (`group//name` + `group-hover/name:`) on a different element"
                    .to_string(),
            );
        }
        if let (Some(t0), Some(t1), Some(t2)) = (t0, t1, t2) {
            let ms = |a: std::time::Instant, b: std::time::Instant| {
                b.saturating_duration_since(a).as_secs_f32() * 1000.0
            };
            perf::note_node(
                tested,
                ms(t0, t1),
                ms(t1, t2),
                ms(t2, std::time::Instant::now()),
            );
            perf::note_split(by_bucket, matched.len());
        }
        if let Some(ring) = base.vn_outline {
            let rungs = [
                &mut active,
                &mut hover,
                &mut focus_visible,
                &mut focus,
                &mut focus_within,
            ];
            for (index, bucket) in rungs.into_iter().enumerate() {
                if let Some(own) = bucket.vn_outline.as_mut() {
                    rung_outline[index].inherit_from(ring, own);
                }
            }
        }
        // Every rung gets the same value: `color` itself is not in gpui's state ladder, so a
        // `:hover` rule cannot change what `currentColor` means.
        let effective_color = base.text.color.or(parent_color);
        let own_current = effective_color.unwrap_or_else(gpui::black);
        if current_color.read() && guessed.is_none() && own_current != parent_current {
            drop(current_color);
            OWN_COLOR_GUESS.with(|g| g.set(Some(own_current)));
            return self.compute_node_mode(
                node,
                inline,
                parent_vars,
                parent_color,
                parent_font_size,
                parent_font,
                parent_line,
                env,
                diagnostics,
                starting,
            );
        }
        if extras.current_color != mapper::CurrentColorTargets::default()
            || [
                &base,
                &hover,
                &active,
                &focus,
                &focus_visible,
                &focus_within,
            ]
            .iter()
            .any(|refinement| mapper::border_needs_current_color(refinement))
        {
            let value = effective_color.unwrap_or_else(gpui::black);
            let targets = extras.current_color;
            for refinement in [
                Some(&mut base),
                any_hover.then_some(&mut hover),
                any_active.then_some(&mut active),
                any_focus.then_some(&mut focus),
                any_focus_visible.then_some(&mut focus_visible),
                any_focus_within.then_some(&mut focus_within),
            ]
            .into_iter()
            .flatten()
            {
                mapper::apply_current_color(refinement, targets, value);
            }
        }
        for (_, refinement) in group.buckets_mut() {
            if mapper::border_needs_current_color(refinement) {
                let color = refinement
                    .text
                    .color
                    .or(effective_color)
                    .unwrap_or_else(gpui::black);
                mapper::apply_current_color(refinement, CurrentColorTargets::default(), color);
            }
        }
        for (refinement, own) in [&mut before, &mut after].into_iter().flatten() {
            if own.current_color != CurrentColorTargets::default()
                || mapper::border_needs_current_color(refinement)
            {
                let color = refinement
                    .text
                    .color
                    .or(effective_color)
                    .unwrap_or_else(gpui::black);
                mapper::apply_current_color(refinement, own.current_color, color);
            }
        }
        if let Some(offset) = extras.underline_offset {
            for refinement in [
                Some(&mut base),
                any_hover.then_some(&mut hover),
                any_active.then_some(&mut active),
                any_focus.then_some(&mut focus),
                any_focus_visible.then_some(&mut focus_visible),
                any_focus_within.then_some(&mut focus_within),
            ]
            .into_iter()
            .flatten()
            {
                if let Some(underline) = refinement.text.underline.as_mut() {
                    underline.offset = gpui::px(offset);
                }
            }
        }
        extras.decoration.apply(&mut base.text);
        for (refinement, own) in [
            &mut before,
            &mut after,
            &mut placeholder,
            &mut selection,
            &mut file_button,
        ]
        .into_iter()
        .flatten()
        {
            own.decoration.apply(&mut refinement.text);
        }
        for (_, _, (refinement, own)) in &mut editor_parts {
            own.decoration.apply(&mut refinement.text);
        }
        mapper::compute_overflow(&mut base, &mut extras);
        mapper::apply_size_containment(&mut base, &extras);
        let in_own_font = |f: &mut dyn FnMut()| {
            let _line = mapper::LineScope::enter(line_basis, font_size);
            mapper::with_font_face(&computed_font, || mapper::with_font_basis(font_size, f))
        };
        let drop_static_insets = |style: &mut StyleRefinement, extras: &Extras| {
            if extras.anchor.is_none() {
                return mapper::drop_static_insets(style, extras);
            }
            in_own_font(&mut || mapper::drop_static_insets(style, extras));
        };
        drop_static_insets(&mut base, &extras);
        if extras.anchor.is_some() && base.position != Some(gpui::Position::Absolute) {
            in_own_font(&mut || {
                [
                    &mut hover,
                    &mut active,
                    &mut focus,
                    &mut focus_visible,
                    &mut focus_within,
                ]
                .into_iter()
                .chain(group.rungs_mut().map(|(_, slot)| &mut slot.1))
                .for_each(|rung| anchor::settle(rung, &extras));
            });
        }
        self.resolve_position_options(&mut extras, &vars, env, diagnostics);
        let mut pseudo_box = |(mut style, mut extras): (StyleRefinement, Extras)| {
            let content = extras.content.clone()?;
            mapper::compute_overflow(&mut style, &mut extras);
            drop_static_insets(&mut style, &extras);
            self.resolve_position_options(&mut extras, &vars, env, diagnostics);
            Some(Rc::new(PseudoBox {
                content,
                style: Rc::new(style),
                extras,
            }))
        };

        let state_may_change_geometry = [
            any_hover.then_some(&hover),
            any_active.then_some(&active),
            any_focus.then_some(&focus),
            any_focus_visible.then_some(&focus_visible),
            any_focus_within.then_some(&focus_within),
            group.hover.as_ref().map(|(_, r)| r),
            group.active.as_ref().map(|(_, r)| r),
            group.focus.as_ref().map(|(_, r)| r),
            group.focus_visible.as_ref().map(|(_, r)| r),
            group.focus_within.as_ref().map(|(_, r)| r),
        ]
        .into_iter()
        .flatten()
        .any(|r| {
            *r != StyleRefinement {
                background: r.background.clone(),
                background_layers: r.background_layers.clone(),
                vn_background_meshes: r.vn_background_meshes.clone(),
                vn_mask_meshes: r.vn_mask_meshes.clone(),
                border_color: r.border_color,
                vn_border_colors: r.vn_border_colors.clone(),
                vn_inherit_background: r.vn_inherit_background,
                vn_inherit_border: r.vn_inherit_border.clone(),
                opacity: r.opacity,
                text: gpui::TextStyleRefinement {
                    color: r.text.color,
                    ..Default::default()
                },
                ..Default::default()
            }
        });
        let mut states = ComputedStates {
            base: Rc::new(base),
            generated_dependencies: (!generated_dependencies.is_empty())
                .then(|| Rc::new(generated_dependencies)),
            custom_state_dependencies: (!custom_dependencies.is_empty())
                .then(|| Rc::new(custom_dependencies)),
            variable_input_rules: if !D::CASCADE_STATE
                || (!self.state_custom && registrations.is_none())
            {
                None
            } else {
                let rules: Vec<_> = matched
                    .iter()
                    .filter(|r| r.has_variable_inputs())
                    .map(|r| index_of(r))
                    .collect();
                (!rules.is_empty()).then(|| Rc::new(rules))
            },
            percentage_sizing: percent_basis.read(),
            viewport_units: matched.iter().any(|rule| rule.viewport),
            hover: any_hover.then(|| Rc::new(hover)),
            active: any_active.then(|| Rc::new(active)),
            focus: any_focus.then(|| Rc::new(focus)),
            focus_visible: any_focus_visible.then(|| Rc::new(focus_visible)),
            focus_within: any_focus_within.then(|| Rc::new(focus_within)),
            group_hover: group.hover.map(|(key, r)| (key, Rc::new(r))),
            group_active: group.active.map(|(key, r)| (key, Rc::new(r))),
            group_focus: GroupFocus::of(group.focus, group.focus_visible, group.focus_within),
            state_may_change_geometry,
            transitions: transitions.unwrap_or_default(),
            starting_style: None,
            sibling_values: SiblingValues::default(),
            animations: {
                if let Some(list) = animation_patch.computed_list() {
                    Rc::new(list)
                } else {
                    let list = animations.unwrap_or_default();
                    if animation_patch.is_empty() || list.is_empty() {
                        list
                    } else {
                        let mut patched = (*list).clone();
                        for spec in patched.iter_mut() {
                            animation_patch.apply(spec);
                        }
                        Rc::new(patched)
                    }
                }
            },
            extras,
            before: before.and_then(&mut pseudo_box),
            after: after.and_then(&mut pseudo_box),
            placeholder: placeholder.map(|p| Rc::new(p.0)),
            selection: selection.map(|p| Rc::new(p.0)),
            marker: parts[0].take().map(|p| Rc::new(p.0)),
            details_content: parts[1].take().map(|p| Rc::new(p.0)),
            file_selector_button: file_button.map(|p| Rc::new(p.0)),
            editor_parts: (!editor_parts.is_empty()).then(|| {
                Rc::new(
                    editor_parts
                        .into_iter()
                        .map(|(kind, name, (style, _))| EditorPartStyle {
                            kind,
                            name,
                            style: Rc::new(style),
                        })
                        .collect(),
                )
            }),
            range_track: controls[0].take().map(ControlFold::finish),
            range_thumb: controls[1].take().map(ControlFold::finish),
            color_swatch: controls[2].take().map(ControlFold::finish),
            color_swatch_wrapper: controls[3].take().map(ControlFold::finish),
            date_parts: controls[5..].iter().any(Option::is_some).then(|| {
                Rc::new(std::array::from_fn(|i| {
                    controls[i + 5].take().map(ControlFold::finish)
                }))
            }),
            inner_spin_button: controls[4].take().map(ControlFold::finish),
            vars,
            custom_animation: None,
            effective_zoom: None,
            color: effective_color,
            font_size,
            computed_font,
            line_basis,
            keyframe_parent: None,
        };
        if has_starting
            && !states.transitions.is_empty()
            && states.base.display != Some(gpui::Display::None)
        {
            states.starting_style = Some(Rc::new(self.compute_node_mode(
                node,
                inline,
                parent_vars,
                parent_color,
                parent_font_size,
                parent_font,
                parent_line,
                env,
                diagnostics,
                true,
            )));
        }
        if sibling_scope.is_some() {
            for animation in states.animations.iter() {
                if let Some(block) = self.keyframes(&animation.name, env).filter(|b| b.dynamic) {
                    for (_, raw) in block
                        .steps
                        .iter()
                        .filter_map(|step| step.dynamic.as_deref())
                        .flatten()
                    {
                        if let Ok(value) = vars::substitute_with(raw, &states.vars, env) {
                            let _ = siblings::resolve(&value);
                        }
                    }
                }
            }
            states.sibling_values = siblings::Scope::read();
            if let Some(start) = &states.starting_style {
                states.sibling_values.index =
                    states.sibling_values.index.or(start.sibling_values.index);
                states.sibling_values.count =
                    states.sibling_values.count.or(start.sibling_values.count);
            }
        }
        let mut animated = Vec::new();
        for animation in states.animations.iter() {
            if let Some(frames) = self.keyframes(&animation.name, env) {
                if frames.dynamic
                    && states.keyframe_parent.is_none()
                    && frames
                        .steps
                        .iter()
                        .filter_map(|s| s.dynamic.as_deref())
                        .flatten()
                        .any(|(name, _)| parent_relative_property(name))
                {
                    states.keyframe_parent = Some(Rc::new(KeyframeParent {
                        size: parent_font_size,
                        line: parent_line,
                        font: parent_font.clone(),
                    }));
                }
                for (name, _) in frames
                    .steps
                    .iter()
                    .filter_map(|s| s.custom.as_deref())
                    .flatten()
                {
                    if !animated.contains(name) {
                        animated.push(name.clone());
                    }
                }
            }
        }
        let custom_transition = states.transitions.iter().any(|spec| {
            let named = match &spec.property {
                TransitionProperty::Other(name) if name.starts_with("--") => Some(&**name),
                TransitionProperty::All => None,
                _ => return false,
            };
            if spec.allow_discrete {
                return true;
            }
            let Some(registry) = &registrations else {
                return false;
            };
            if let Some(name) = named {
                let Some(reg) = registry.get(name) else {
                    return false;
                };
                if reg.inherits {
                    return true;
                }
            } else if registry.values().any(|reg| reg.inherits) {
                return true;
            }
            let relevant =
                |name: &str| named.map_or_else(|| registry.contains_key(name), |n| n == name);
            let reads = |raw: &str| vars::references(raw, |key| key.is_none_or(relevant));
            own_custom
                .iter()
                .any(|(name, raw)| relevant(name) || reads(raw))
                || matched.iter().any(|rule| {
                    rule.normal_custom
                        .iter()
                        .chain(&rule.important_custom)
                        .any(|list| list.iter().any(|(name, _)| relevant(name)))
                        || rule
                            .normal_dynamic
                            .iter()
                            .chain(&rule.important_dynamic)
                            .any(|list| list.iter().any(|(_, raw)| reads(raw)))
                })
                || inline.is_some_and(|i| i.dynamic.iter().any(|(_, raw)| reads(raw)))
        });
        if !animated.is_empty() || custom_transition {
            states.custom_animation = Some(Rc::new(CustomAnimationContext::new(
                self.functions.clone(),
                parent_vars.clone(),
                animated,
                &dependent,
                &states,
                &matched,
                inline,
                *env,
                parent_font_size,
                parent_line,
                parent_font,
            )));
        }
        states.viewport_units |= uses_viewport_units()
            || states
                .animations
                .iter()
                .any(|a| self.keyframes(&a.name, env).is_some_and(|k| k.dynamic))
            || states
                .starting_style
                .as_ref()
                .is_some_and(|s| s.viewport_units);
        // A `cq*` unit can arrive through `var()`, past the `r.cq` refusal of the key: a style that
        // read the viewport for want of a container must cascade per element, so each is noted.
        if let Some(key) = share_key.filter(|_| {
            !states.percentage_sizing && !live_fold && !container::viewport_fallback_read()
        }) {
            share::insert(key, &states);
        }
        states
    }
}

impl Engine {
    fn collect_keyframes(
        &mut self,
        rule: &lightningcss::rules::keyframes::KeyframesRule<'_>,
        condition: Option<u32>,
    ) {
        use lightningcss::rules::keyframes::{KeyframeSelector, KeyframesName};
        let name: Box<str> = match &rule.name {
            KeyframesName::Ident(i) => i.0.as_ref().into(),
            KeyframesName::Custom(c) => c.as_ref().into(),
        };
        let mut steps: Vec<keyframes::Keyframe> = Vec::new();
        for frame in &rule.keyframes {
            let (converted, viewport) =
                mapper::noting_viewport_units(|| mapper::convert_block(&frame.declarations));
            self.viewport_unkept |= viewport;
            if let Some(list) = &converted.diagnostics {
                for d in list.iter() {
                    mapper::once(&mut self.diagnostics, d.clone());
                }
            }
            let mut style = StyleRefinement::default();
            let mut any = false;
            if let Some(r) = &converted.normal {
                style.refine(r);
                any = true;
            }
            if let Some(r) = &converted.important {
                style.refine(r);
                any = true;
            }
            let easing = converted
                .normal_animation_patch
                .or(converted.important_animation_patch)
                .and_then(|p| p.easing);
            let mut deferred = Vec::new();
            for (relative, dynamic) in [
                (converted.normal_font, converted.normal_dynamic),
                (converted.important_font, converted.important_dynamic),
            ] {
                if let Some(properties) = relative {
                    deferred.extend(properties.iter().filter_map(|p| {
                        Some((p.property_id().name().to_owned(), mapper::value_text(p)?))
                    }));
                }
                if let Some(list) = dynamic {
                    deferred.extend(list.iter().cloned());
                }
            }
            let dynamic = (!deferred.is_empty()).then(|| Rc::new(deferred));
            let mut outline = converted.normal_extras.outline;
            outline.refine(&converted.important_extras.outline);
            let filter_url = (converted.important_extras.filter_url.as_ref())
                .or(converted.normal_extras.filter_url.as_ref())
                .is_some_and(Option::is_some);
            let custom = converted.normal_custom;
            if !any && easing.is_none() && dynamic.is_none() && custom.is_none() {
                continue;
            }
            let style = Rc::new(style);
            for selector in &frame.selectors {
                let mut range = None;
                let offset = match selector {
                    KeyframeSelector::From => 0.0,
                    KeyframeSelector::To => 1.0,
                    KeyframeSelector::Percentage(p) => p.0,
                    KeyframeSelector::TimelineRangePercentage(_) => {
                        use lightningcss::traits::ToCss as _;
                        range = selector
                            .to_css_string(Default::default())
                            .ok()
                            .and_then(|text| timeline::RangeOffset::from_css(&text));
                        if range.is_none() {
                            continue;
                        }
                        0.0
                    }
                };
                steps.push(keyframes::Keyframe {
                    order: steps.len(),
                    outline,
                    filter_url,
                    offset: offset.clamp(0.0, 1.0),
                    range,
                    easing,
                    style: style.clone(),
                    dynamic: dynamic.clone(),
                    custom: custom.clone(),
                });
            }
        }
        steps.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        let dynamic = steps.iter().any(|s| s.dynamic.is_some());
        // Appended, not replaced: "a later block with the same name wins" is still the rule, but
        // only among the blocks that are DECLARED — and a media-scoped one is declared per window.
        self.keyframes
            .entry(name)
            .or_default()
            .push(KeyframesBlock {
                layer: self.layers.rank(self.collecting_ua),
                condition,
                block: Rc::new(keyframes::Keyframes { steps, dynamic }),
            });
    }
}

fn at_rule_ignored(rule: &CssRule<'_>, diagnostics: &mut Vec<String>) {
    let msg = match rule {
        CssRule::FontFace(_) => return,
        other => format!("at-rule ignored (v1): {other:?}")
            .chars()
            .take(120)
            .collect(),
    };
    mapper::once(diagnostics, msg);
}

/// `CSS.supports(conditionText)`: a `@supports` condition, or a bare declaration as browsers also take.
pub fn supports_condition_text(text: &str) -> bool {
    use lightningcss::rules::supports::SupportsCondition;
    use lightningcss::traits::Parse;
    match SupportsCondition::parse_string(text) {
        Ok(c) => supports_condition(&c),
        Err(_) => SupportsCondition::parse_string(&format!("({text})"))
            .is_ok_and(|c| supports_condition(&c)),
    }
}

fn supports_condition(condition: &lightningcss::rules::supports::SupportsCondition<'_>) -> bool {
    use lightningcss::rules::supports::SupportsCondition as C;
    use lightningcss::vendor_prefix::VendorPrefix;
    match condition {
        C::Not(inner) => !supports_condition(inner),
        C::And(list) => list.iter().all(supports_condition),
        C::Or(list) => list.iter().any(supports_condition),
        // `(-webkit-x: v) or (x: v)` arrives as one declaration carrying both prefixes.
        C::Declaration { property_id, value } => {
            let name = property_id.name();
            let prefix = property_id.prefix();
            [
                (VendorPrefix::None, ""),
                (VendorPrefix::WebKit, "-webkit-"),
                (VendorPrefix::Moz, "-moz-"),
                (VendorPrefix::Ms, "-ms-"),
                (VendorPrefix::O, "-o-"),
            ]
            .into_iter()
            .filter(|(p, _)| prefix.contains(*p) || (*p == VendorPrefix::None && prefix.is_empty()))
            .any(|(_, spelling)| catalog::supports(&format!("{spelling}{name}"), value))
        }
        C::Selector(text) => {
            if text.contains(['{', '}']) {
                return false;
            }
            let src = format!("{text}{{color:red}}");
            let Ok(sheet) = StyleSheet::parse(&src, ParserOptions::default()) else {
                return false;
            };
            let mut probe = Vec::new();
            sheet.rules.0.iter().all(|rule| match rule {
                CssRule::Style(style) => style.selectors.0.iter().all(|sel| {
                    // Two calls, not one rebinding: `Selector` is invariant in its lifetime.
                    fn runs(sel: &Selector<'_>, probe: &mut Vec<String>) -> bool {
                        classify_states(sel, probe).is_some()
                            && audit_selector(sel, probe)
                            && probe_runnable(sel)
                    }
                    if has::present(&sel_text(sel)) {
                        match has::rewrite(&sel_text(sel)).and_then(|t| reparse_selector(&t)) {
                            Some(s) => runs(s, &mut probe),
                            None => false,
                        }
                    } else {
                        runs(sel, &mut probe)
                    }
                }),
                _ => false,
            })
        }
        C::Unknown(_) => false,
    }
}

/// `:disabled` / `:checked` / `:enabled` are absent on purpose: the element property is the state,
/// so the matcher answers them for real.
fn ladder_state(pc: &PseudoClass<'_>) -> u8 {
    match pc {
        PseudoClass::Hover => STATE_HOVER,
        PseudoClass::Active => STATE_ACTIVE,
        PseudoClass::Focus => STATE_FOCUS,
        PseudoClass::FocusVisible => STATE_FOCUS_VISIBLE,
        PseudoClass::FocusWithin => STATE_FOCUS_WITHIN,
        _ => 0,
    }
}

/// The states of a one-argument `:is()` / `:where()` whose argument is one compound, which are the
/// element's own; `None` for any other list.
fn lifted_group_states(list: &[Selector<'_>]) -> Option<u8> {
    let [only] = list else {
        return None;
    };
    let mut iter = only.iter();
    let mut states = 0;
    for c in &mut iter {
        match c {
            Component::NonTSPseudoClass(pc) => states |= ladder_state(pc),
            Component::Is(l) | Component::Where(l) | Component::Any(_, l) => {
                states |= lifted_group_states(l)?
            }
            _ => {}
        }
    }
    iter.next_sequence().is_none().then_some(states)
}

fn component_states(c: &Component<'_, element::Impl>) -> u8 {
    match c {
        Component::NonTSPseudoClass(pc) => ladder_state(pc),
        Component::Is(l) | Component::Where(l) | Component::Any(_, l) => {
            lifted_group_states(l).unwrap_or(0)
        }
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AncestorState {
    offset: usize,
    states: u8,
}

/// The nearest ancestor is exact, not an approximation: the rule applies while any matching
/// ancestor is hovered, and gpui's `GroupHitboxes` returns the innermost group of that name.
fn nearest_group_ancestor<D: MatchDom>(
    node: &D,
    selector: &Selector<'static>,
    offset: usize,
) -> Option<u64> {
    matching_group_ancestors(node, selector, offset).next()
}

fn matching_group_ancestors<'a, D: MatchDom + 'a>(
    node: &D,
    selector: &'a Selector<'static>,
    offset: usize,
) -> impl Iterator<Item = u64> + 'a + use<'a, D> {
    let ancestors = std::iter::successors(node.parent(), |n| n.parent());
    // A corrupt parent chain must not hang the cascade (same bound the tree's own ancestor walk
    // uses).
    ancestors.take(1024).filter_map(move |anc| {
        let el = element::El(anc, false);
        let mut ctx: MatchingContext<'_, '_, element::Impl> =
            MatchingContext::new(MatchingMode::Normal, None, None, QuirksMode::NoQuirks);
        matches_selector(selector, offset, None, &el, &mut ctx, &mut |_, _| {}).then(|| anc.key())
    })
}

#[derive(Default)]
struct GroupFold {
    hover: Option<(u64, StyleRefinement)>,
    active: Option<(u64, StyleRefinement)>,
    focus: Option<(u64, StyleRefinement)>,
    focus_visible: Option<(u64, StyleRefinement)>,
    focus_within: Option<(u64, StyleRefinement)>,
    conflict: bool,
}

impl GroupFold {
    fn buckets_mut(&mut self) -> impl Iterator<Item = &mut (u64, StyleRefinement)> {
        [
            &mut self.hover,
            &mut self.active,
            &mut self.focus,
            &mut self.focus_visible,
            &mut self.focus_within,
        ]
        .into_iter()
        .flatten()
    }

    /// Each filled bucket with its rung.
    fn rungs_mut(&mut self) -> impl Iterator<Item = (usize, &mut (u64, StyleRefinement))> {
        [
            (0, &mut self.active),
            (1, &mut self.hover),
            (2, &mut self.focus_visible),
            (3, &mut self.focus),
            (4, &mut self.focus_within),
        ]
        .into_iter()
        .filter_map(|(rung, slot)| slot.as_mut().map(|slot| (rung, slot)))
    }

    fn bucket(&mut self, states: u8, key: u64) -> Option<&mut StyleRefinement> {
        let conflict = &mut self.conflict;
        let slot = match rung_of(states) {
            Some(0) => &mut self.active,
            Some(1) => &mut self.hover,
            Some(2) => &mut self.focus_visible,
            Some(3) => &mut self.focus,
            _ => &mut self.focus_within,
        };
        match slot.as_ref().map(|(owner, _)| *owner) {
            Some(owner) if owner != key => {
                *conflict = true;
                return None;
            }
            Some(_) => {}
            None => *slot = Some((key, StyleRefinement::default())),
        }
        slot.as_mut().map(|(_, r)| r)
    }
}

pub(crate) fn classify_states(
    sel: &Selector<'_>,
    diagnostics: &mut Vec<String>,
) -> Option<(u8, Option<AncestorState>)> {
    if state_groups::live(sel) {
        return Some((0, None));
    }
    let mut states = 0u8;
    let mut ancestor: Option<AncestorState> = None;
    let mut iter = sel.iter();
    let mut compound_start = 0usize;
    let mut compound_len = 0usize;
    for component in &mut iter {
        compound_len += 1;
        states |= component_states(component);
    }
    // Past the first compound, a state pseudo is an ancestor-state rule, except across a
    // pseudo-element boundary: in `.nav:hover::after` the `:hover` is in the next sequence but on
    // the same element.
    let mut same_element = true;
    while let Some(combinator) = iter.next_sequence() {
        compound_start += compound_len + 1;
        compound_len = 0;
        same_element &= matches!(
            combinator,
            parcel_selectors::parser::Combinator::PseudoElement
                | parcel_selectors::parser::Combinator::SlotAssignment
                | parcel_selectors::parser::Combinator::Part
        );
        let mut here = 0u8;
        for component in &mut iter {
            compound_len += 1;
            here |= component_states(component);
        }
        if here == 0 {
            continue;
        }
        if same_element {
            states |= here;
            continue;
        }
        if ancestor.is_some() {
            mapper::once(
                diagnostics,
                format!(
                    "two ancestor-state compounds in one selector — only the INNERMOST is \
                     honoured, because gpui gives an element one group to watch: {}",
                    sel_text(sel)
                ),
            );
            continue;
        }
        ancestor = Some(AncestorState {
            offset: compound_start,
            states: here,
        });
    }
    Some((states, ancestor))
}

// Selector::from(components) does not set parcel's pseudo-element flag.
fn rule_pseudo<'a, 'i>(
    sel: &'a Selector<'i>,
) -> Option<&'a lightningcss::selector::PseudoElement<'i>> {
    sel.iter().find_map(|part| match part {
        Component::PseudoElement(pseudo) => Some(pseudo),
        _ => None,
    })
}

/// `::before` / `::after` give the generated box; any other pseudo-element styles part of a box and
/// is `None`. Returns `false` when the rule must be dropped, so no rule compiles into an entry that
/// never matches without saying so.
fn pseudo_box(
    pe: &<element::Impl as parcel_selectors::parser::SelectorImpl<'_>>::PseudoElement,
) -> Option<PseudoElement> {
    use lightningcss::selector::PseudoElement as PE;
    match pe {
        PE::Before => Some(PseudoElement::Before),
        PE::After => Some(PseudoElement::After),
        PE::Placeholder(_) => Some(PseudoElement::Placeholder),
        PE::Selection(_) => Some(PseudoElement::Selection),
        PE::Marker => Some(PseudoElement::Marker),
        PE::DetailsContent => Some(PseudoElement::DetailsContent),
        PE::FileSelectorButton(_) => Some(PseudoElement::FileSelectorButton),
        PE::CustomFunction { name, arguments } => {
            let kind = match name.as_ref() {
                "mark" => EditorPartKind::Mark,
                "line" => EditorPartKind::Line,
                "decoration" => EditorPartKind::Decoration,
                "gutter" => EditorPartKind::Gutter,
                _ => return None,
            };
            use lightningcss::properties::custom::{Token, TokenOrValue};
            let mut idents = arguments
                .0
                .iter()
                .filter(|t| !matches!(t, TokenOrValue::Token(Token::WhiteSpace(_))));
            match (idents.next(), idents.next()) {
                (Some(TokenOrValue::Token(Token::Ident(name))), None) => {
                    Some(PseudoElement::EditorPart(kind, intern_part(name.as_ref())))
                }
                _ => None,
            }
        }
        PE::Custom { name } => match name.as_ref() {
            "-webkit-slider-runnable-track" | "-moz-range-track" => Some(PseudoElement::RangeTrack),
            "-webkit-calendar-picker-indicator" => Some(PseudoElement::Date(DatePart::Indicator)),
            "-webkit-datetime-edit" => Some(PseudoElement::Date(DatePart::Edit)),
            "-webkit-datetime-edit-fields-wrapper" => Some(PseudoElement::Date(DatePart::Fields)),
            "-webkit-datetime-edit-text" => Some(PseudoElement::Date(DatePart::Text)),
            "-webkit-datetime-edit-year-field" => Some(PseudoElement::Date(DatePart::Year)),
            "-webkit-datetime-edit-month-field" => Some(PseudoElement::Date(DatePart::Month)),
            "-webkit-datetime-edit-week-field" => Some(PseudoElement::Date(DatePart::Week)),
            "-webkit-datetime-edit-day-field" => Some(PseudoElement::Date(DatePart::Day)),
            "-webkit-datetime-edit-hour-field" => Some(PseudoElement::Date(DatePart::Hour)),
            "-webkit-datetime-edit-minute-field" => Some(PseudoElement::Date(DatePart::Minute)),
            "-webkit-datetime-edit-second-field" => Some(PseudoElement::Date(DatePart::Second)),
            "-webkit-datetime-edit-ampm-field" => Some(PseudoElement::Date(DatePart::AmPm)),
            "-webkit-datetime-edit-millisecond-field" => {
                Some(PseudoElement::Date(DatePart::Millisecond))
            }
            "-webkit-inner-spin-button" => Some(PseudoElement::InnerSpinButton),
            "-webkit-slider-thumb" | "-moz-range-thumb" => Some(PseudoElement::RangeThumb),
            "-webkit-color-swatch" | "-moz-color-swatch" => Some(PseudoElement::ColorSwatch),
            "-webkit-color-swatch-wrapper" => Some(PseudoElement::ColorSwatchWrapper),
            "gutter" => Some(PseudoElement::EditorPart(EditorPartKind::Gutter, "")),
            "line-number" => Some(PseudoElement::EditorPart(EditorPartKind::LineNumber, "")),
            _ => None,
        },
        _ => None,
    }
}

/// The vendor part is a CSS target, not a DOM descendant. LightningCSS calls it unknown and parcel
/// stores it in the input's compound, so the stateless pseudo mode cannot consume it.
fn control_origin_selector(sel: &Selector<'_>) -> Option<Selector<'static>> {
    use lightningcss::selector::PseudoElement as PE;
    use lightningcss::traits::IntoOwned as _;
    let mut text = sel_text(sel);
    match rule_pseudo(sel)? {
        PE::Custom { name } => {
            let marker = format!("::{name}");
            let start = text.rfind(&marker)?;
            text.replace_range(start..start + marker.len(), "");
        }
        PE::CustomFunction { name, .. } => {
            let start = text.rfind(&format!("::{name}("))?;
            let end = start + text[start..].find(')')? + 1;
            text.replace_range(start..end, "");
        }
        _ => return None,
    }
    if text.trim().is_empty() || text.ends_with(char::is_whitespace) {
        text.push('*');
    }
    let source = format!("{text}{{color:red}}");
    let parsed = StyleSheet::parse(&source, ParserOptions::default()).ok()?;
    let CssRule::Style(style) = parsed.rules.0.first()? else {
        return None;
    };
    Some(style.selectors.0.first()?.clone().into_owned())
}

fn never_matches_anywhere(
    pe: &<element::Impl as parcel_selectors::parser::SelectorImpl<'_>>::PseudoElement,
) -> bool {
    use lightningcss::selector::PseudoElement as PE;
    match pe {
        PE::Backdrop(_) => true,
        PE::WebKitScrollbar(_) => false,
        PE::Custom { name } => {
            let name = name.as_ref();
            name.starts_with("-webkit-") || name.starts_with("-moz-") || name.starts_with("-ms-")
        }
        _ => false,
    }
}

fn is_webkit_scrollbar(
    pe: &<element::Impl as parcel_selectors::parser::SelectorImpl<'_>>::PseudoElement,
) -> bool {
    use lightningcss::selector::PseudoElement as PE;
    matches!(pe, PE::WebKitScrollbar(_))
}

pub(crate) fn audit_selector(sel: &Selector<'_>, diagnostics: &mut Vec<String>) -> bool {
    audit_components(
        sel,
        sel.iter_raw_match_order(),
        false,
        state_groups::live(sel),
        diagnostics,
    )
}

fn audit_live_selector(sel: &Selector<'_>, diagnostics: &mut Vec<String>) -> bool {
    audit_components(sel, sel.iter_raw_match_order(), false, true, diagnostics)
}

fn audit_components<'a, 'i>(
    sel: &Selector<'i>,
    components: impl Iterator<Item = &'a Component<'i, element::Impl>>,
    nested: bool,
    live: bool,
    diagnostics: &mut Vec<String>,
) -> bool
where
    'i: 'a,
{
    let mut ok = true;
    for c in components {
        let reason: Option<String> = match c {
            Component::NonTSPseudoClass(pc) => {
                if nested && !live && ladder_state(pc) != 0 {
                    // Outside a functional pseudo an interaction state is a ladder bucket; inside
                    // one the matcher has to answer it with a bare yes/no and always says "yes",
                    // which silently inverts `:not(:hover)`.
                    Some(format!("`:{}` inside :not()/:is()/:where()", pseudo_name(pc)))
                } else if ladder_state(pc) == 0 && !matches_from_props(pc) {
                    let name = pseudo_name(pc);
                    if name.starts_with("-moz-") || name.starts_with("-webkit-") {
                        None
                    } else {
                        Some(format!("the pseudo-class `:{name}`"))
                    }
                } else {
                    None
                }
            }
            Component::PseudoElement(pe) if !nested && pseudo_box(pe).is_some() => None,
            Component::PseudoElement(pe) if !nested && never_matches_anywhere(pe) => None,
            Component::PseudoElement(pe) if !nested && is_webkit_scrollbar(pe) => Some(
                "a `::-webkit-scrollbar*` pseudo-element — Skathi draws overlay scrollbars                  but does not expose them as styleable boxes; use the standard                  `scrollbar-width: auto | thin | none` and `scrollbar-color: <thumb> <track>`,                  which both reach the painter"
                    .into(),
            ),
            Component::PseudoElement(_) => Some(
                "a pseudo-element other than `::before` / `::after` / `::placeholder` (nothing here paints part of a box separately from the box)"
                    .into(),
            ),
            // Preflight writes `html, :host { }`; `:host` matches nothing in a browser either, so
            // dropping it is exact.
            Component::Slotted(_) | Component::Part(_) | Component::Host(_) => None,
            Component::Scope => None,
            Component::Nesting => Some("an unflattened `&` nesting selector".into()),
            Component::Namespace(..) | Component::DefaultNamespace(_) => {
                Some("a namespaced selector (`@namespace` is not implemented)".into())
            }
            Component::AttributeOther(attr) if attr.namespace.is_some() => {
                Some("a namespaced attribute selector (`[ns|attr]`)".into())
            }
            // These two do not merely fail to match — parcel's matcher hits an `unreachable!()` /
            // `todo!()` on them and takes the process with it.
            Component::Has(_) => Some("`:has()` (the matcher has no implementation)".into()),
            Component::NthOf(_) => {
                Some("`:nth-child(… of S)` (the matcher has no implementation)".into())
            }
            Component::Negation(list)
            | Component::Where(list)
            | Component::Is(list)
            | Component::Any(_, list) => {
                let lifted =
                    !matches!(c, Component::Negation(_)) && lifted_group_states(list).is_some();
                for inner in list.iter() {
                    if !audit_components(inner, inner.iter_raw_match_order(), nested || !lifted, live, diagnostics) {
                        ok = false;
                    }
                }
                None
            }
            _ => None,
        };
        if let Some(what) = reason {
            ok = false;
            if !diagnostics.iter().any(|d| d.starts_with(&what)) {
                diagnostics.push(format!(
                    "{what} — rules using it can never match and were dropped \
                     (first seen in `{}`)",
                    sel_text(sel)
                ));
            }
        }
    }
    ok
}

fn matches_from_props(pc: &PseudoClass<'_>) -> bool {
    match pc {
        PseudoClass::Required
        | PseudoClass::Optional
        | PseudoClass::ReadOnly(_)
        | PseudoClass::ReadWrite(_)
        | PseudoClass::Default
        | PseudoClass::Open
        | PseudoClass::PopoverOpen
        | PseudoClass::Autofill(_)
        | PseudoClass::Visited
        | PseudoClass::Target
        | PseudoClass::Lang { .. }
        | PseudoClass::Dir { .. }
        | PseudoClass::Disabled
        | PseudoClass::Enabled
        | PseudoClass::Valid
        | PseudoClass::Invalid
        | PseudoClass::UserValid
        | PseudoClass::UserInvalid
        | PseudoClass::InRange
        | PseudoClass::OutOfRange
        | PseudoClass::PlaceholderShown(_)
        | PseudoClass::Checked
        | PseudoClass::Indeterminate
        | PseudoClass::Fullscreen(_)
        | PseudoClass::ActiveViewTransition
        | PseudoClass::ActiveViewTransitionType { .. } => true,
        PseudoClass::Custom { name } => crate::has::is_marker(name.as_ref()),
        _ => false,
    }
}

fn pseudo_name(pc: &PseudoClass<'_>) -> String {
    let name = match pc {
        PseudoClass::Lang { .. } => "lang()",
        PseudoClass::Dir { .. } => "dir()",
        PseudoClass::Hover => "hover",
        PseudoClass::Active => "active",
        PseudoClass::Focus => "focus",
        PseudoClass::FocusVisible => "focus-visible",
        PseudoClass::FocusWithin => "focus-within",
        PseudoClass::Current => "current",
        PseudoClass::Past => "past",
        PseudoClass::Future => "future",
        PseudoClass::Playing => "playing",
        PseudoClass::Paused => "paused",
        PseudoClass::Seeking => "seeking",
        PseudoClass::Buffering => "buffering",
        PseudoClass::Stalled => "stalled",
        PseudoClass::Muted => "muted",
        PseudoClass::VolumeLocked => "volume-locked",
        PseudoClass::Fullscreen(_) => "fullscreen",
        PseudoClass::Open => "open",
        PseudoClass::Closed => "closed",
        PseudoClass::Modal => "modal",
        PseudoClass::PictureInPicture => "picture-in-picture",
        PseudoClass::PopoverOpen => "popover-open",
        PseudoClass::Defined => "defined",
        PseudoClass::AnyLink(_) => "any-link",
        PseudoClass::Link => "link",
        PseudoClass::LocalLink => "local-link",
        PseudoClass::Target => "target",
        PseudoClass::TargetCurrent => "target-current",
        PseudoClass::TargetBefore => "target-before",
        PseudoClass::TargetAfter => "target-after",
        PseudoClass::TargetWithin => "target-within",
        PseudoClass::Visited => "visited",
        PseudoClass::Enabled => "enabled",
        PseudoClass::Disabled => "disabled",
        PseudoClass::ReadOnly(_) => "read-only",
        PseudoClass::ReadWrite(_) => "read-write",
        PseudoClass::PlaceholderShown(_) => "placeholder-shown",
        PseudoClass::Default => "default",
        PseudoClass::Checked => "checked",
        PseudoClass::Indeterminate => "indeterminate",
        PseudoClass::Blank => "blank",
        PseudoClass::Valid => "valid",
        PseudoClass::Invalid => "invalid",
        PseudoClass::InRange => "in-range",
        PseudoClass::OutOfRange => "out-of-range",
        PseudoClass::Required => "required",
        PseudoClass::Optional => "optional",
        PseudoClass::UserValid => "user-valid",
        PseudoClass::UserInvalid => "user-invalid",
        PseudoClass::Autofill(_) => "autofill",
        PseudoClass::ActiveViewTransition => "active-view-transition",
        PseudoClass::ActiveViewTransitionType { .. } => "active-view-transition-type()",
        PseudoClass::State { .. } => "state()",
        PseudoClass::Local { .. } => "local()",
        PseudoClass::Global { .. } => "global()",
        PseudoClass::WebKitScrollbar(_) => "-webkit-scrollbar-*",
        PseudoClass::Custom { name } => return name.as_ref().to_string(),
        PseudoClass::CustomFunction { name, .. } => return format!("{}()", name.as_ref()),
    };
    name.to_string()
}

pub(crate) fn probe_runnable(sel: &Selector<'_>) -> bool {
    #[derive(Clone, Copy)]
    struct Probe;
    impl MatchDom for Probe {
        fn key(&self) -> u64 {
            0
        }
        fn parent(&self) -> Option<Self> {
            None
        }
        fn prev_sibling(&self) -> Option<Self> {
            None
        }
        fn next_sibling(&self) -> Option<Self> {
            None
        }
        fn has_tag(&self, _: &str) -> bool {
            false
        }
        fn tag_eq(&self, _: &Self) -> bool {
            true
        }
        fn has_class(&self, _: &str) -> bool {
            false
        }
        fn tag_name(&self) -> &str {
            ""
        }
        fn each_class(&self, _: &mut dyn FnMut(&str)) {}
        fn has_scope(&self, _: &str) -> bool {
            false
        }
        fn attr(&self, _: &str) -> Option<&str> {
            None
        }
        fn is_empty(&self) -> bool {
            true
        }
        fn is_root(&self) -> bool {
            true
        }
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let el = element::El(Probe, false);
        let mut ctx: MatchingContext<'_, '_, element::Impl> =
            MatchingContext::new(MatchingMode::Normal, None, None, QuirksMode::NoQuirks);
        matches_selector(sel, 0, None, &el, &mut ctx, &mut |_, _| {});
    }))
    .is_ok()
}

fn extras_names(e: &Extras) -> String {
    let mut names: Vec<&str> = Vec::new();
    if e.object_fit.is_some() {
        names.push("`object-fit`");
    }
    if e.window_drag.is_some() {
        names.push("`window-drag`");
    }
    if e.window_control.is_some() {
        names.push("`--window-control`");
    }
    names.join(" / ")
}

/// Leaks, but once per distinct text: recompiles rewrite to the same text and get the same selector
/// back.
fn reparse_selector(text: &str) -> Option<&'static Selector<'static>> {
    if text.contains(['{', '}']) {
        return None;
    }
    if let Some(hit) = REPARSED.with(|r| r.borrow().get(text).copied()) {
        return hit;
    }
    let parsed = (|| {
        let source: &'static str = Box::leak(format!("{text}{{color:red}}").into_boxed_str());
        let sheet: &'static StyleSheet<'static> = Box::leak(Box::new(
            StyleSheet::parse(source, ParserOptions::default()).ok()?,
        ));
        match sheet.rules.0.first() {
            Some(CssRule::Style(style)) => style.selectors.0.first(),
            _ => None,
        }
    })();
    REPARSED.with(|r| r.borrow_mut().insert(text.to_string(), parsed));
    parsed
}

fn sel_text(sel: &Selector<'_>) -> String {
    use lightningcss::traits::ToCss;
    let text = sel
        .to_css_string(lightningcss::printer::PrinterOptions::default())
        .unwrap_or_else(|_| "<selector>".into());
    state_groups::quote_empty_languages(text)
}

static CAPTURE_RULE_TEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns rule-text capture on (or off) for every sheet compiled AFTER this call — the sheet already
/// installed keeps whatever it was compiled with.
pub fn set_capture_rule_text(on: bool) {
    CAPTURE_RULE_TEXT.store(on, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
thread_local! {
    static AUDIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn capture_rule_text() -> bool {
    #[cfg(test)]
    if AUDIT.get() {
        return true;
    }
    CAPTURE_RULE_TEXT.load(std::sync::atomic::Ordering::Relaxed)
}

#[derive(Debug, Clone)]
pub struct MatchedRule {
    pub layer: Option<String>,
    pub layer_rank: u16,
    pub selector: String,
    pub specificity: u32,
    pub order: u32,
    pub media: Option<String>,
    pub state: &'static str,
    pub ancestor_state: bool,
    pub pseudo: Option<&'static str>,
    pub declarations: Vec<(String, String, bool)>,
    pub diagnostics: Vec<String>,
}

fn state_name(states: u8) -> &'static str {
    match states {
        0 => "base",
        s if s & STATE_ACTIVE != 0 => "active",
        s if s & STATE_HOVER != 0 => "hover",
        s if s & STATE_FOCUS_VISIBLE != 0 => "focus-visible",
        s if s & STATE_FOCUS != 0 => "focus",
        _ => "focus-within",
    }
}

impl Engine {
    pub fn matched_rules<D: MatchDom>(&self, node: D, env: &Env) -> Vec<MatchedRule> {
        let mut matched: Vec<&RuleEntry> = Vec::new();
        self.candidates(&node, &mut |i, _| {
            let rule = &self.rules[i as usize];
            if let Some(c) = rule.condition {
                if !self.conditions[c as usize].eval(env) {
                    return;
                }
            }
            let mode = if rule.pseudo.is_some() && rule.control_origin.is_none() {
                MatchingMode::ForStatelessPseudoElement
            } else {
                MatchingMode::Normal
            };
            let mut ctx: MatchingContext<'_, '_, element::Impl> =
                MatchingContext::new(mode, None, None, QuirksMode::NoQuirks);
            if matches_selector(
                rule.control_origin.as_deref().unwrap_or(&rule.selector),
                0,
                None,
                &element::El(node, rule.live),
                &mut ctx,
                &mut |_, _| {},
            ) && rule
                .container
                .is_none_or(|q| self.container_queries[q as usize].eval(&Rc::new(Vars::default())))
            {
                matched.push(rule);
            }
        });
        let order = self.layers.ranks(env);
        let ranks = order.as_deref().unwrap_or_default();
        matched.sort_by_key(|r| r.sort_key(ranks));
        matched
            .into_iter()
            .map(|r| MatchedRule {
                layer_rank: layers::priority(ranks, r.layer),
                layer: self
                    .layers
                    .names
                    .get((r.layer as usize).wrapping_sub(1))
                    .cloned(),
                selector: sel_text(&r.selector),
                specificity: r.specificity,
                order: r.order,
                media: r.condition.map(|c| self.condition_text[c as usize].clone()),
                state: state_name(r.ancestor.map_or(r.states, |a| a.states)),
                ancestor_state: r.ancestor.is_some(),
                pseudo: r.pseudo.map(|p| match p {
                    PseudoElement::Before => "::before",
                    PseudoElement::After => "::after",
                    PseudoElement::Placeholder => "::placeholder",
                    PseudoElement::Selection => "::selection",
                    PseudoElement::Marker => "::marker",
                    PseudoElement::DetailsContent => "::details-content",
                    PseudoElement::FileSelectorButton => "::file-selector-button",
                    PseudoElement::RangeTrack => "::-webkit-slider-runnable-track",
                    PseudoElement::RangeThumb => "::-webkit-slider-thumb",
                    PseudoElement::Date(DatePart::Indicator) => {
                        "::-webkit-calendar-picker-indicator"
                    }
                    PseudoElement::Date(DatePart::Edit) => "::-webkit-datetime-edit",
                    PseudoElement::Date(DatePart::Fields) => {
                        "::-webkit-datetime-edit-fields-wrapper"
                    }
                    PseudoElement::Date(DatePart::Text) => "::-webkit-datetime-edit-text",
                    PseudoElement::Date(DatePart::Year) => "::-webkit-datetime-edit-year-field",
                    PseudoElement::Date(DatePart::Month) => "::-webkit-datetime-edit-month-field",
                    PseudoElement::Date(DatePart::Week) => "::-webkit-datetime-edit-week-field",
                    PseudoElement::Date(DatePart::Day) => "::-webkit-datetime-edit-day-field",
                    PseudoElement::Date(DatePart::Hour) => "::-webkit-datetime-edit-hour-field",
                    PseudoElement::Date(DatePart::Minute) => "::-webkit-datetime-edit-minute-field",
                    PseudoElement::Date(DatePart::Second) => "::-webkit-datetime-edit-second-field",
                    PseudoElement::Date(DatePart::AmPm) => "::-webkit-datetime-edit-ampm-field",
                    PseudoElement::Date(DatePart::Millisecond) => {
                        "::-webkit-datetime-edit-millisecond-field"
                    }
                    PseudoElement::InnerSpinButton => "::-webkit-inner-spin-button",
                    PseudoElement::ColorSwatch => "::-webkit-color-swatch",
                    PseudoElement::ColorSwatchWrapper => "::-webkit-color-swatch-wrapper",
                    PseudoElement::EditorPart(EditorPartKind::Mark, _) => "::mark()",
                    PseudoElement::EditorPart(EditorPartKind::Line, _) => "::line()",
                    PseudoElement::EditorPart(EditorPartKind::Decoration, _) => "::decoration()",
                    PseudoElement::EditorPart(EditorPartKind::Gutter, "") => "::gutter",
                    PseudoElement::EditorPart(EditorPartKind::Gutter, _) => "::gutter()",
                    PseudoElement::EditorPart(EditorPartKind::LineNumber, _) => "::line-number",
                }),
                declarations: r.decls.as_deref().cloned().unwrap_or_default(),
                diagnostics: r.diagnostics.as_deref().cloned().unwrap_or_default(),
            })
            .collect()
    }
}

#[derive(Debug, Default)]
pub struct QueryResult {
    pub matched: Vec<usize>,
    pub warnings: Vec<String>,
}

/// An unsupported selector is `Err(advisory)`, not a silent empty match. Takes candidates because
/// `MatchDom` has no child accessor; a scoped `querySelector` uses `query_all_in`.
pub fn query_all<D: MatchDom>(selector: &str, candidates: &[D]) -> Result<QueryResult, String> {
    query_all_in(selector, candidates, None)
}

/// `scope` is the `:scope` root; without it `:scope > div` would ask about the document root.
/// `None` matches the document element, as in the cascade.
pub fn query_all_in<D: MatchDom>(
    selector: &str,
    candidates: &[D],
    scope: Option<D>,
) -> Result<QueryResult, String> {
    let sel = selector.trim();
    if sel.is_empty() {
        return Err("empty selector".into());
    }
    // The selector is spliced into a one-rule stylesheet to reach exactly the parser the cascade
    // uses; `{`/`}` would let it declare rules of its own.
    if sel.contains(['{', '}']) {
        return Err("a selector cannot contain `{` or `}`".into());
    }
    let src = format!("{sel}{{color:red}}");
    let sheet = StyleSheet::parse(&src, ParserOptions::default())
        .map_err(|e| format!("selector parse error: {e}"))?;
    let mut diagnostics: Vec<String> = Vec::new();
    let mut selectors: Vec<Selector<'_>> = Vec::new();
    for rule in &sheet.rules.0 {
        let CssRule::Style(style) = rule else {
            return Err(format!("`{sel}` is not a selector"));
        };
        for s in &style.selectors.0 {
            let owned = state_groups::forgive(s.clone(), None);
            let owned = state_groups::forgive(owned, Some(&mut diagnostics));
            let s = &owned;
            if !probe_runnable(s) {
                return Err(format!(
                    "selector rejected (matcher cannot run it — :has()/nesting?): {}",
                    sel_text(s)
                ));
            }
            if D::LIVE_STATE {
                if !audit_live_selector(s, &mut diagnostics) {
                    return Err(join_diagnostics(&diagnostics));
                }
                selectors.push(owned);
                continue;
            }
            let (states, ancestor) = match classify_states(s, &mut diagnostics) {
                Some(pair) => pair,
                None => return Err(join_diagnostics(&diagnostics)),
            };
            if !audit_selector(s, &mut diagnostics) {
                return Err(join_diagnostics(&diagnostics));
            }
            if states != 0 || ancestor.is_some() {
                diagnostics.push(format!(
                    "`{}` names an interaction state, and this element view has no live state: \
                     `:hover`/`:active`/`:focus`/`:focus-visible`/`:focus-within` match as \
                     \"would match when in that state\", so the query is NOT filtered by it",
                    sel_text(s)
                ));
            }
            selectors.push(owned);
        }
    }
    if selectors.is_empty() {
        return Err(format!("`{sel}` matched no selector"));
    }
    let scope_element = scope.map(|s| {
        use parcel_selectors::Element as _;
        element::El(s, false).opaque()
    });
    let mut matched = Vec::new();
    for (i, candidate) in candidates.iter().enumerate() {
        let el = element::El(*candidate, false);
        let hit = selectors.iter().any(|s| {
            let mut ctx: MatchingContext<'_, '_, element::Impl> =
                MatchingContext::new(MatchingMode::Normal, None, None, QuirksMode::NoQuirks);
            ctx.scope_element = scope_element;
            matches_selector(s, 0, None, &el, &mut ctx, &mut |_, _| {})
        });
        if hit {
            matched.push(i);
        }
    }
    Ok(QueryResult {
        matched,
        warnings: diagnostics,
    })
}

fn join_diagnostics(diagnostics: &[String]) -> String {
    if diagnostics.is_empty() {
        "selector rejected".to_string()
    } else {
        diagnostics.join("; ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[derive(Clone, Copy)]
    pub(super) struct Node {
        tag: &'static str,
        class: &'static str,
        attrs: &'static [(&'static str, &'static str)],
    }

    impl MatchDom for Node {
        fn key(&self) -> u64 {
            0
        }
        fn parent(&self) -> Option<Self> {
            None
        }
        fn prev_sibling(&self) -> Option<Self> {
            None
        }
        fn next_sibling(&self) -> Option<Self> {
            None
        }
        fn has_tag(&self, name: &str) -> bool {
            self.tag == name
        }
        fn tag_eq(&self, other: &Self) -> bool {
            self.tag == other.tag
        }
        fn has_class(&self, name: &str) -> bool {
            self.class.split_whitespace().any(|c| c == name)
        }
        fn tag_name(&self) -> &str {
            self.tag
        }
        fn each_class(&self, f: &mut dyn FnMut(&str)) {
            for c in self.class.split_whitespace() {
                f(c);
            }
        }
        fn has_scope(&self, _: &str) -> bool {
            false
        }
        fn attr(&self, name: &str) -> Option<&str> {
            self.attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
        }
        fn is_empty(&self) -> bool {
            true
        }
        fn is_root(&self) -> bool {
            true
        }
    }

    pub(super) fn box_node() -> Node {
        Node {
            tag: "div",
            class: "box",
            attrs: &[],
        }
    }

    #[test]
    fn starting_style_uses_the_normal_cascade_order_and_parent_after_change_values() {
        let engine = Engine::compile(
            ".box { opacity: .8; transition: opacity 1s; --base: .4 } \
             @starting-style { .box { opacity: var(--base) } } \
             .box { @starting-style { opacity: var(--inherited) } }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let parent =
            Engine::compile(".box { --inherited: .2 } @starting-style { .box { --inherited: 0 } }")
                .compute(box_node(), None, &Env::default());
        let computed = engine.compute_node(
            box_node(),
            None,
            &parent.vars,
            parent.color,
            &Env::default(),
            &mut vec![],
        );
        assert_eq!(computed.base.opacity, Some(0.8));
        assert_eq!(computed.starting_style.unwrap().base.opacity, Some(0.2));

        let later = Engine::compile(
            ".box { transition: opacity 1s; @starting-style { opacity: 0 } opacity: .8 }",
        )
        .compute(box_node(), None, &Env::default());
        assert_eq!(later.starting_style.unwrap().base.opacity, Some(0.8));
    }

    #[test]
    fn sibling_functions_feed_integer_time_angle_and_pseudo_element_values() {
        let engine = Engine::compile(
            ".box { z-index: calc(sibling-index() * 2); \
               transition: opacity 1s calc(sibling-index() * 40ms); \
               rotate: calc(360deg / sibling-count() * sibling-index()); \
               animation: spin 1s linear; animation-delay: calc(sibling-index() * 40ms) } \
             .box::before { content: 'marker'; width: calc(sibling-index() * 10px) }",
        );
        let mut diagnostics = vec![];
        let cs = engine.compute_node(
            box_node(),
            None,
            &Rc::default(),
            None,
            &Env::default(),
            &mut diagnostics,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(cs.extras.z(), Some(2));
        assert_eq!(cs.transitions[0].delay.wait(), Duration::from_millis(40));
        assert_eq!(cs.animations[0].delay.wait(), Duration::from_millis(40));
        assert!((cs.base.vn_rotate.unwrap().rotate.to_degrees() - 360.0).abs() < 0.01);
        assert_eq!(
            cs.before.unwrap().style.size.width,
            Some(gpui::px(10.).into())
        );
        assert_eq!(
            cs.sibling_values,
            SiblingValues {
                index: Some(1),
                count: Some(1)
            }
        );
        assert!(!catalog::supports("z-index", "sibling-index(2)"));
        assert!(!Engine::compile(r".box\:focus { width: var(--size) }").uses_sibling_functions);
        let escaped = Engine::compile(r".box { z-index: sibl\69ng-index() }");
        assert!(escaped.uses_sibling_functions);
        assert_eq!(
            escaped
                .compute(box_node(), None, &Env::default())
                .extras
                .z(),
            Some(1)
        );
    }

    #[test]
    fn haptic_bindings_cascade_in_order_and_resolve_theme_tokens() {
        use haptics::{Cue, Effect, Trigger};
        let engine = Engine::compile(".box { --tap: tick .4; haptic: press var(--tap), activate success; haptic-intensity: .5 } .box { haptic-effect: hint, error !important; haptic-target: pen; haptic-min-interval: 30ms }");
        let cs = engine.compute(box_node(), None, &Env::default());
        let h = cs.extras.haptics.as_ref().unwrap();
        let press = h.binding(Trigger::Press).unwrap();
        assert_eq!(press.effect, &Effect::Cue(Cue::Hint));
        assert_eq!(press.intensity, 0.5);
        assert_eq!(press.interval.as_millis(), 30);
        assert_eq!(
            h.binding(Trigger::Activate).unwrap().effect,
            &Effect::Cue(Cue::Error)
        );
        let e = Engine::compile(".box { --tap: tick .3; haptic-intensity: .8; haptic: press var(--tap); haptic-effect: align }");
        let cs = e.compute(box_node(), None, &Env::default());
        let press = cs
            .extras
            .haptics
            .as_ref()
            .unwrap()
            .binding(Trigger::Press)
            .unwrap();
        assert_eq!(
            (press.effect, press.intensity),
            (&Effect::Cue(Cue::Align), 0.3)
        );
    }

    #[test]
    fn haptic_pattern_time_and_fallback_survive_stylesheet_parsing() {
        let e = Engine::compile("@haptic-pattern --Tap { fallback: tick; 70ms { intensity:.65; sharpness:.9; } 0ms { intensity:.3; } }");
        assert!(e.diagnostics.is_empty(), "{:?}", e.diagnostics);
        let pat = e.haptic_pattern("--Tap", &Env::default()).unwrap();
        assert_eq!(pat.fallback, haptics::Cue::Tick);
        assert_eq!(pat.pulses[0].intensity, 0.3);
        assert_eq!(pat.pulses[1].at.as_millis(), 70);
        assert_eq!(pat.pulses[1].sharpness, Some(0.9));
        let scaled: Vec<_> = pat
            .scaled_pulses(0.5)
            .map(|(t, v)| (t.as_millis(), v))
            .collect();
        assert_eq!(scaled, [(0, 0.15), (70, 0.325)]);
        assert_eq!(pat.scaled_pulses(0.).count(), 0);
        assert!(e.haptic_pattern("--tap", &Env::default()).is_none());
        assert!(
            !Engine::compile("@haptic-pattern --x { 0ms {intensity:2} }")
                .diagnostics
                .is_empty()
        );
        assert!(!accepts_declaration("haptic", "step tick 2"));
        assert!(!accepts_declaration("haptic-min-interval", "-1ms"));
    }

    #[test]
    fn surface_image_rendering_inherits_and_resolves_tokens_on_the_declaring_element() {
        let sheet =
            Engine::compile(".box { --sampling: pixelated; image-rendering: var(--sampling) }");
        let parent = sheet.compute(box_node(), None, &Env::default());
        let sheet = Engine::compile(".box { --sampling: auto }");
        let mut diagnostics = vec![];
        let child = sheet.compute_node(
            box_node(),
            None,
            &parent.vars,
            None,
            &Env::default(),
            &mut diagnostics,
        );
        assert_eq!(image_rendering(&child.vars), "pixelated");
        for (css, expected) in [
            ("auto", "auto"),
            ("pixelated", "pixelated"),
            ("initial", "auto"),
            ("inherit", "pixelated"),
        ] {
            let inline = parse_inline_style(&format!("image-rendering: {css}"), &mut diagnostics);
            let cs = sheet.compute_node(
                box_node(),
                Some(&inline),
                &parent.vars,
                None,
                &Env::default(),
                &mut diagnostics,
            );
            assert_eq!(image_rendering(&cs.vars), expected);
        }
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn recompiling_the_same_text_retains_nothing_new() {
        let css = ".box { height: 10vh } .box:has(> .c) { opacity: 0.5 } \
                   @supports selector(:has(a)) { .box { width: 1px } }";
        let counts = || (REPARSED.with(|r| r.borrow().len()), has::registry_len());
        let first = Engine::compile(css);
        let after_first = counts();
        assert!(after_first.1 >= 1, "the :has() argument was filed");
        for _ in 0..5 {
            let again = Engine::compile(css);
            assert_eq!(again.rules.len(), first.rules.len());
        }
        assert_eq!(counts(), after_first);
    }

    #[test]
    fn compile_sheets_is_one_ordered_cascade_of_separate_parses() {
        let engine = Engine::compile_sheets(&[".box { opacity: 0.1 }", ".box { opacity: 0.5 }"]);
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            Some(0.5)
        );
        let engine = Engine::compile_sheets(&[".box { opacity: 0.1 } }", ".box { opacity: 0.6 }"]);
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            Some(0.6)
        );
    }

    fn node_with(attrs: &'static [(&'static str, &'static str)]) -> Node {
        Node {
            tag: "div",
            class: "box",
            attrs,
        }
    }

    fn transitions(css: &str) -> Vec<TransitionSpec> {
        let engine = Engine::compile(css);
        (*engine
            .compute(box_node(), None, &Env::default())
            .transitions)
            .clone()
    }

    #[test]
    fn a_syntax_error_skips_one_rule_not_the_sheet() {
        let css = "@keyframes pulse { 0% { opacity: 0 } 100% { opacity: 1 } }\n\
                   }\n\
                   .eaten { opacity: 0 }\n\
                   .box { transition: opacity 200ms linear }";
        let engine = Engine::compile(css);
        assert!(
            engine.keyframes.contains_key("pulse"),
            "the @keyframes before the stray brace survives"
        );
        assert_eq!(
            transitions(css).len(),
            1,
            "parsing resumed: the rule after the damage applies"
        );
    }

    #[test]
    fn cascade_carries_a_rules_transition() {
        let t = transitions(".box { transition: opacity 200ms linear }");
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].property, TransitionProperty::Opacity);
        assert_eq!(t[0].duration, Duration::from_millis(200));
    }

    #[test]
    fn variable_transitions_follow_each_element_and_the_longhand_cascade() {
        let sheet = Engine::compile(
            ".box { transition: opacity var(--ms, 20ms) ease; transition-delay: 7ms }",
        );
        for (style, expected) in [
            ("--ms: 150ms", 150),
            ("--ms: 480ms", 480),
            ("color: red", 20),
        ] {
            let mut diags = Vec::new();
            let inline = parse_inline_style(style, &mut diags);
            let cs = sheet.compute_node(
                box_node(),
                Some(&inline),
                &Rc::default(),
                None,
                &Env::default(),
                &mut diags,
            );
            assert!(diags.is_empty(), "{diags:?}");
            assert_eq!(cs.transitions[0].property, TransitionProperty::Opacity);
            assert_eq!(cs.transitions[0].duration, Duration::from_millis(expected));
            assert_eq!(cs.transitions[0].delay, Duration::from_millis(7).into());
        }
        let t = transitions(".box { --ms: 150ms; transition-duration: 3s; transition: opacity var(--ms); transition-duration: 90ms !important }");
        assert_eq!(t[0].duration, Duration::from_millis(90));
        let t = transitions(".box { transition: opacity 1s; transition-duration: var(--missing) }");
        assert!(t.iter().all(|t| t.duration.is_zero()));
        let inline = parse_inline_style("transition: width var(--ms); --ms: 63ms", &mut Vec::new());
        let cs = sheet.compute_node(
            box_node(),
            Some(&inline),
            &Rc::default(),
            None,
            &Env::default(),
            &mut Vec::new(),
        );
        assert_eq!(cs.transitions[0].property, TransitionProperty::Width);
        assert_eq!(cs.transitions[0].duration, Duration::from_millis(63));
    }

    #[test]
    fn later_rules_replace_the_whole_list() {
        let t = transitions(
            ".box { transition: opacity 1s, color 1s } \
             div { transition: width 300ms ease-in }",
        );
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].property, TransitionProperty::Opacity);

        let t = transitions(
            ".box { transition: opacity 1s, color 1s } \
             .box { transition: width 300ms ease-in }",
        );
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].property, TransitionProperty::Width);
        assert_eq!(t[0].easing, Easing::EaseIn);
    }

    #[test]
    fn transition_none_in_a_later_rule_clears() {
        let t = transitions(
            ".box { transition: opacity 1s } \
             .box { transition: none }",
        );
        assert!(t.is_empty());
    }

    #[test]
    fn important_transitions_win_over_normal_ones() {
        let t = transitions(
            ".box { transition: opacity 1s !important } \
             div.box { transition: width 2s }",
        );
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].property, TransitionProperty::Opacity);
    }

    #[test]
    fn state_rule_transitions_are_rejected() {
        let engine = Engine::compile(".box:hover { transition: opacity 1s; opacity: 0.5 }");
        let states = engine.compute(box_node(), None, &Env::default());
        assert!(states.transitions.is_empty());
        assert!(states.hover.is_some());
    }

    #[test]
    fn inline_transitions_override_the_sheet() {
        let engine = Engine::compile(".box { transition: opacity 1s }");
        let mut diagnostics = Vec::new();
        let (inline, inline_transitions) =
            parse_inline_with_transitions("transition: width 50ms linear", &mut diagnostics);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let states = engine.compute_with(
            box_node(),
            Some(&inline),
            Some(&Rc::new(inline_transitions)),
            &Env::default(),
        );
        assert_eq!(states.transitions.len(), 1);
        assert_eq!(states.transitions[0].property, TransitionProperty::Width);
        assert_eq!(states.transitions[0].duration, Duration::from_millis(50));
    }

    #[test]
    fn transition_declarations_do_not_leak_into_the_refinement_diagnostics() {
        let engine = Engine::compile(
            ".box { transition: opacity 1s; transition-delay: 20ms; opacity: 0.5 }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let states = engine.compute(box_node(), None, &Env::default());
        assert_eq!(states.base.opacity, Some(0.5));
        assert_eq!(
            states.transitions[0].delay,
            Duration::from_millis(20).into()
        );
    }

    #[test]
    fn tailwinds_transition_colors_plus_duration_300_preserves_properties_and_easing() {
        let t = transitions(
            ".box { /* .transition-colors */ \
               transition-property: color, background-color, border-color, \
                                    text-decoration-color, fill, stroke; \
               transition-timing-function: cubic-bezier(0.4, 0, 0.2, 1); \
               transition-duration: 150ms } \
             .box { /* .duration-300 */ transition-duration: 300ms }",
        );
        assert_eq!(
            t.iter()
                .map(|transition| transition.property.clone())
                .collect::<Vec<_>>(),
            vec![
                TransitionProperty::Color,
                TransitionProperty::BackgroundColor,
                TransitionProperty::BorderColor,
                TransitionProperty::TextDecorationColor,
                TransitionProperty::Fill,
                TransitionProperty::Stroke,
            ]
        );
        assert!(t.iter().all(
            |transition| transition.duration == Duration::from_millis(300)
                && transition.easing == Easing::CubicBezier(0.4, 0.0, 0.2, 1.0)
        ));
        assert!(spec_for(&t, &TransitionProperty::BackgroundColor).is_some());
        assert!(
            spec_for(&t, &TransitionProperty::Width).is_none(),
            "the color-only utility must not start animating layout"
        );
    }

    fn states_of(css: &str) -> ComputedStates {
        Engine::compile(css).compute(box_node(), None, &Env::default())
    }

    #[test]
    fn focus_rules_land_on_their_own_rung_not_in_base() {
        let s = states_of(".box { opacity: 0.2 } .box:focus { opacity: 0.9 }");
        assert_eq!(s.base.opacity, Some(0.2));
        assert_eq!(s.focus.as_ref().and_then(|f| f.opacity), Some(0.9));
        assert!(s.focus_visible.is_none());
        assert!(s.hover.is_none() && s.active.is_none());
        assert!(s.needs_focus_handle());
    }

    #[test]
    fn states_inside_is_and_where_land_on_their_rungs() {
        let s = states_of(
            ":where(.box, .other):where(:hover) { opacity: 0.3 } \
             .box:is(:focus-visible, :active) { opacity: 0.6 }",
        );
        assert!(s.base.opacity.is_none());
        assert_eq!(s.hover.as_ref().and_then(|r| r.opacity), Some(0.3));
        assert_eq!(s.focus_visible.as_ref().and_then(|r| r.opacity), Some(0.6));
        assert_eq!(s.active.as_ref().and_then(|r| r.opacity), Some(0.6));
    }

    #[test]
    fn css_wide_keywords_drop_what_earlier_rules_set() {
        let button = || Node {
            tag: "button",
            class: "",
            attrs: &[],
        };
        let s = Engine::compile("button { all: unset }").compute(button(), None, &Env::default());
        assert!(s.base.background.is_none() && s.base.padding.left.is_none());
        assert!(s.base.border_widths.left.is_none() && s.base.text.color.is_none());
        let s = Engine::compile(
            ".b { padding: 4px; color: red } button { padding: initial; color: inherit }",
        )
        .compute(button(), None, &Env::default());
        assert!(s.base.padding.left.is_none() && s.base.text.color.is_none());
        assert!(
            s.base.background.is_some(),
            "only the named properties reset"
        );
    }

    #[test]
    fn a_ua_state_rule_loses_to_a_plain_author_rule() {
        let button = Node {
            tag: "button",
            class: "",
            attrs: &[],
        };
        let s = Engine::compile("button { background-color: rgb(255 0 0) }").compute(
            button,
            None,
            &Env::default(),
        );
        let red = s.base.background.clone();
        assert!(red.is_some());
        assert!(s
            .hover
            .as_ref()
            .is_none_or(|h| h.background.is_none() || h.background == red));
    }

    #[test]
    fn a_css_wide_font_family_undoes_the_ua_system_font() {
        let button = Node {
            tag: "button",
            class: "",
            attrs: &[],
        };
        let ua = Engine::compile("").compute(button, None, &Env::default());
        assert!(ua.base.text.font_family.is_some());
        for keyword in ["inherit", "unset", "initial", "INHERIT"] {
            let s = Engine::compile(&format!("button {{ font-family: {keyword} }}")).compute(
                button,
                None,
                &Env::default(),
            );
            assert_eq!(s.base.text.font_family, None, "{keyword}");
            assert_eq!(s.base.text.font_fallbacks, None, "{keyword}");
        }
    }

    #[test]
    fn a_later_font_overrides_a_css_wide_family_in_the_same_rule() {
        let button = Node {
            tag: "button",
            class: "",
            attrs: &[],
        };
        let text = |css: &str| {
            Engine::compile(css)
                .compute(button, None, &Env::default())
                .base
                .text
                .clone()
        };
        for (css, same_as) in [
            (
                "button { font-family: inherit; font: 15px Rubik }",
                "button { font: 15px Rubik }",
            ),
            (
                "button { font: inherit; font: 15px Rubik }",
                "button { font: 15px Rubik }",
            ),
            (
                "button { font-family: unset; font-family: Rubik }",
                "button { font-family: Rubik }",
            ),
        ] {
            let (t, want) = (text(css), text(same_as));
            assert!(want.font_family.is_some());
            assert_eq!(t.font_family, want.font_family, "{css}");
            assert_eq!(t.font_size, want.font_size, "{css}");
        }
        let t = text("button { font: inherit; font-family: Rubik }");
        assert_eq!(
            t.font_family,
            text("button { font-family: Rubik }").font_family
        );
        assert_eq!(t.font_size, None);
        let t = text("button { font: 15px Rubik; font-family: inherit }");
        assert_eq!(t.font_family, None);
        let t = text("button { font: italic 700 15px/2 Rubik }");
        assert_eq!(
            t.font_family,
            text("button { font-family: Rubik }").font_family
        );
        assert_eq!(t.font_size, Some(gpui::px(15.0).into()));
        assert_eq!(t.font_weight, Some(gpui::FontWeight(700.0)));
        assert_eq!(t.font_style, Some(gpui::FontStyle::Italic));
        assert_eq!(t.line_height, Some(gpui::relative(2.0)));
    }

    #[test]
    fn the_font_shorthand_and_its_longhands_follow_declaration_order() {
        let compute = |css: &str| {
            Engine::compile(css).compute_node_at(
                box_node(),
                None,
                &Rc::default(),
                None,
                16.0,
                &Env::default(),
                &mut Vec::new(),
            )
        };
        let text = |css: &str| compute(css).base.text.clone();

        let t = text(".box { font: inherit; font-family: Rubik; font: italic 700 15px/2 Arial }");
        assert_eq!(t.font_size, Some(gpui::px(15.0).into()));
        assert_eq!(t.font_weight, Some(gpui::FontWeight(700.0)));
        assert_eq!(t.font_style, Some(gpui::FontStyle::Italic));
        assert_eq!(t.line_height, Some(gpui::relative(2.0)));
        let t = text(".box { font: inherit; font-size: 20px }");
        assert_eq!(t.font_size, Some(gpui::px(20.0).into()));
        assert_eq!(t.font_weight, None);

        let t = text(".box { font-size-adjust: .5; font-feature-settings: \"smcp\"; font-variation-settings: \"wdth\" 80; font: 15px Rubik }");
        assert_eq!(t.font_size_adjust, Some(gpui::FontSizeAdjust::None));
        assert_eq!(t.font_features, Some(gpui::FontFeatures::default()));
        assert!(t.font_variations == Some(gpui::FontVariations::default()));
        let t = text(".box { font: 15px Rubik; font-size-adjust: .5 }");
        assert_ne!(t.font_size_adjust, Some(gpui::FontSizeAdjust::None));

        assert_eq!(
            text(".box { font: 10px/200% Rubik; font-size: 20px }").line_height,
            text(".box { font-size: 20px; line-height: 40px }").line_height
        );

        let c =
            compute(".box { padding: 1em; font: condensed 15px Arial; font-stretch: expanded }");
        assert_eq!(c.computed_font.width, gpui::FontWidth(125.0));

        let c = compute(".box { --f: 24px Rubik; font: var(--f); width: 1em }");
        assert_eq!(c.font_size, 24.0);
        let c = compute(".box { font-size: 20px; --f: 2em Rubik; font: var(--f) }");
        assert_eq!(c.base.text.font_size, Some(gpui::px(32.0).into()));
    }

    #[test]
    fn a_css_wide_family_reaches_the_computed_font_and_inline_styles() {
        let parent = gpui::Font::default();
        let compute = |css: &str, style: &str| {
            let mut diags = Vec::new();
            let inline = parse_inline_style(style, &mut diags);
            Engine::compile(css)
                .compute_node(
                    box_node(),
                    Some(&inline),
                    &Rc::default(),
                    None,
                    &Env::default(),
                    &mut diags,
                )
                .computed_font
                .family
        };
        let rubik = compute(".box { font-family: Rubik }", "");
        assert_ne!(rubik, parent.family);
        assert_eq!(
            compute(
                ".box { font-family: Rubik } .box { font-family: inherit }",
                ""
            ),
            parent.family
        );
        assert_eq!(
            compute("", "font-family: inherit; font-family: Rubik"),
            rubik
        );
        assert_eq!(
            compute(
                ".box { font-family: Rubik }",
                "font-family: Rubik; font-family: inherit"
            ),
            parent.family
        );
    }

    #[test]
    fn focus_visible_is_its_own_rung() {
        let s = states_of(".box:focus-visible { opacity: 0.7 }");
        assert_eq!(s.focus_visible.as_ref().and_then(|f| f.opacity), Some(0.7));
        assert!(s.focus.is_none());
        assert!(s.needs_focus_handle());
        assert!(!states_of(".box { opacity: 0.5 }").needs_focus_handle());
    }

    #[test]
    fn tailwinds_focus_variant_compiles_onto_the_focus_rung() {
        let engine = Engine::compile(r".focus\:opacity-100:focus { opacity: 1 }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let node = Node {
            tag: "div",
            class: "focus:opacity-100",
            attrs: &[],
        };
        let s = engine.compute(node, None, &Env::default());
        assert_eq!(s.focus.as_ref().and_then(|f| f.opacity), Some(1.0));
    }

    #[test]
    fn several_states_in_one_compound_pick_the_strongest_rung() {
        let engine = Engine::compile(".box:hover:focus { opacity: 0.4 }");
        let s = engine.compute(box_node(), None, &Env::default());
        assert_eq!(s.hover.as_ref().and_then(|f| f.opacity), Some(0.4));
        assert!(s.focus.is_none());
    }

    fn group_doc() -> Doc<'static> {
        Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "card group", 0, vec![]),
                ("div", "row", 1, vec![]),
                ("span", "icon", 2, vec![]),
                ("div", "card group", 0, vec![]),
                ("span", "icon", 4, vec![]),
            ],
        }
    }

    #[test]
    fn group_hover_folds_onto_its_ancestor_and_not_onto_the_element() {
        let engine = Engine::compile(
            ".group:hover .icon { color: rgb(255 0 0) } .icon { color: rgb(0 0 0) }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        assert!(engine.uses_group_states());
        let d = group_doc();
        let states = cascade(&engine, &d, &Env::default());
        let icon = &states[2];
        assert_eq!(icon.base.text.color, Some(gpui::rgb(0x000000).into()));
        assert!(icon.hover.is_none());
        let (anchor, style) = icon.group_hover.as_ref().expect("a group-hover bucket");
        assert_eq!(*anchor, 1);
        assert_eq!(style.text.color, Some(gpui::rgb(0xff0000).into()));
    }

    #[test]
    fn group_hover_picks_the_nearest_matching_ancestor() {
        let engine = Engine::compile(".group:hover .icon { opacity: 0.5 }");
        let d = group_doc();
        let states = cascade(&engine, &d, &Env::default());
        assert_eq!(states[2].group_hover.as_ref().map(|(k, _)| *k), Some(1));
        assert_eq!(states[4].group_hover.as_ref().map(|(k, _)| *k), Some(4));
    }

    #[test]
    fn group_active_has_its_own_bucket() {
        let engine = Engine::compile(".group:active .icon { opacity: 0.5 }");
        let d = group_doc();
        let states = cascade(&engine, &d, &Env::default());
        assert!(states[2].group_hover.is_none());
        assert_eq!(states[2].group_active.as_ref().map(|(k, _)| *k), Some(1));
    }

    #[test]
    fn focus_states_on_an_ancestor_fold_into_their_own_buckets() {
        let engine = Engine::compile(
            ".group:focus .icon { opacity: 0.5 } .group:focus-visible .icon { opacity: 0.6 } \
             .row:focus-within > .icon { opacity: 0.7 }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = group_doc();
        let states = cascade(&engine, &d, &Env::default());
        let icon = &states[2];
        assert!(icon.focus.is_none() && icon.focus_within.is_none());
        let group = icon.group_focus.as_ref().expect("ancestor focus buckets");
        assert_eq!(
            group.focus.as_ref().map(|(k, s)| (*k, s.opacity)),
            Some((1, Some(0.5)))
        );
        assert_eq!(
            group.focus_visible.as_ref().map(|(k, s)| (*k, s.opacity)),
            Some((1, Some(0.6)))
        );
        assert_eq!(
            group.focus_within.as_ref().map(|(k, s)| (*k, s.opacity)),
            Some((2, Some(0.7)))
        );
        let mut folded = StyleRefinement::default();
        group.fold(&mut folded, |key, state| {
            key == 1 && matches!(state, Interaction::Focus)
        });
        assert_eq!(folded.opacity, Some(0.5));
    }

    #[test]
    fn group_hover_does_not_reach_outside_the_group() {
        let engine = Engine::compile(".group:hover .icon { opacity: 0.5 }");
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        assert!(states.iter().all(|s| s.group_hover.is_none()));
    }

    #[test]
    fn a_state_before_a_pseudo_element_is_not_an_ancestor_state() {
        let engine = Engine::compile(r#".nav:hover::after { content: "x" }"#);
        assert!(!engine.uses_group_states(), "{:?}", engine.diagnostics);
    }

    #[test]
    fn viewport_units_resolve_against_the_published_viewport() {
        assert!(set_viewport_basis(1000.0, 800.0));
        let engine = Engine::compile(
            ".box { width: 90vw; max-height: 85vh; min-width: 50vmin; padding-top: 10vmax }",
        );
        assert!(uses_viewport_units());
        let s = engine.compute(box_node(), None, &Env::default());
        assert_eq!(s.base.size.width, Some(gpui::px(900.0).into()));
        assert_eq!(s.base.max_size.height, Some(gpui::px(680.0).into()));
        assert_eq!(s.base.min_size.width, Some(gpui::px(400.0).into()));
        assert_eq!(s.base.padding.top, Some(gpui::px(100.0).into()));
        assert!(!set_viewport_basis(1000.0, 800.0));
        assert!(set_viewport_basis(1280.0, 720.0));
        set_viewport_basis(INITIAL_VIEWPORT_BASIS.0, INITIAL_VIEWPORT_BASIS.1);
    }

    #[test]
    fn a_sheet_without_viewport_units_does_not_ask_for_a_recompile() {
        Engine::compile(".box { width: 10px }");
        assert!(!uses_viewport_units());
    }

    #[test]
    fn calc_over_viewport_units_resolves_too() {
        assert!(set_viewport_basis(1000.0, 800.0));
        let engine = Engine::compile(".box { height: calc(85vh - 80px) }");
        let s = engine.compute(box_node(), None, &Env::default());
        assert_eq!(s.base.size.height, Some(gpui::px(600.0).into()));
        set_viewport_basis(INITIAL_VIEWPORT_BASIS.0, INITIAL_VIEWPORT_BASIS.1);
    }

    #[test]
    fn a_resize_rebases_the_viewport_rules_in_place() {
        assert!(set_viewport_basis(1000.0, 800.0));
        let css = ".box, .other { width: 90vw; color: red } .plain { width: 10px } \
                   .box { max-height: calc(85vh - 80px); transition: max-height 1s } \
                   .other { padding-top: 10vmin }";
        let mut engine = Engine::compile(css);
        assert!(uses_viewport_units());
        assert!(set_viewport_basis(1200.0, 600.0));
        assert!(engine.rebase_viewport());
        let fresh = Engine::compile(css);
        for class in ["box", "other", "plain"] {
            let node = Node {
                tag: "div",
                class,
                attrs: &[],
            };
            assert_eq!(
                engine.compute(node, None, &Env::default()),
                fresh.compute(node, None, &Env::default()),
                ".{class}"
            );
        }
        let s = engine.compute(box_node(), None, &Env::default());
        assert_eq!(s.base.size.width, Some(gpui::px(1080.0).into()));
        assert_eq!(s.base.max_size.height, Some(gpui::px(430.0).into()));
        assert_eq!(
            s.transitions.len(),
            1,
            "the rebased rule keeps its transition"
        );
        set_viewport_basis(INITIAL_VIEWPORT_BASIS.0, INITIAL_VIEWPORT_BASIS.1);
    }

    #[test]
    fn a_viewport_unit_in_keyframes_asks_for_a_recompile() {
        let mut engine =
            Engine::compile("@keyframes grow { from { height: 50vh } to { height: 10px } }");
        assert!(uses_viewport_units());
        assert!(!engine.rebase_viewport());
        let mut plain = Engine::compile(".box { width: 10px }");
        assert!(
            plain.rebase_viewport(),
            "nothing to re-resolve is not a failure"
        );
    }

    fn engine_digest(engine: &Engine) -> Vec<String> {
        let mut out = Vec::new();
        for r in &engine.rules {
            out.push(format!(
                "{} | {} {} {} {:?} {:?} {:?} | {:?} | {:?} | {:?} {:?} | {:?} {:?} | {:?} {:?} | {:?} | {:?} | \
                 {:?} {:?} | {:?} {:?} | {:?} | {:?}",
                if r.layer == 0 || r.layer == u16::MAX {
                    sel_text(&r.selector)
                } else {
                    format!("@{} {}", r.layer, sel_text(&r.selector))
                },
                r.specificity,
                r.order,
                r.states,
                r.ancestor,
                r.pseudo,
                r.condition,
                r.normal,
                r.important,
                r.normal_transitions,
                r.important_transitions,
                r.normal_animations,
                r.important_animations,
                r.normal_animation_patch,
                r.important_animation_patch,
                r.normal_extras,
                r.important_extras,
                r.normal_custom,
                r.important_custom,
                r.normal_dynamic,
                r.important_dynamic,
                r.diagnostics,
                r.decls,
            ));
        }
        let mut buckets: Vec<String> = [
            ("id", &engine.index.by_id),
            ("class", &engine.index.by_class),
            ("tag", &engine.index.by_tag),
            ("parent id", &engine.index.by_parent_id),
            ("parent class", &engine.index.by_parent_class),
            ("parent tag", &engine.index.by_parent_tag),
        ]
        .into_iter()
        .flat_map(|(kind, map)| {
            map.iter()
                .map(move |(k, v)| format!("index {kind} {k}: {v:?}"))
        })
        .collect();
        buckets.sort();
        out.extend(buckets);
        out.push(format!("index root: {:?}", engine.index.root));
        out.push(format!(
            "index any: {:?} enabled {}",
            engine.index.any, engine.index.enabled
        ));
        for (c, t) in engine.conditions.iter().zip(&engine.condition_text) {
            out.push(format!("media {t}: {c:?}"));
        }
        let mut names: Vec<&Box<str>> = engine.keyframes.keys().collect();
        names.sort();
        for name in names {
            for b in &engine.keyframes[name] {
                let steps: Vec<String> = b
                    .block
                    .steps
                    .iter()
                    .map(|k| {
                        format!(
                            "{:?} {:?} {:?} {:?}",
                            k.offset, k.easing, k.style, k.dynamic
                        )
                    })
                    .collect();
                out.push(format!(
                    "keyframes {name} {:?} {} {steps:?}",
                    b.condition, b.block.dynamic
                ));
            }
        }
        for b in &engine.viewport_blocks {
            out.push(format!(
                "viewport {:?} {}",
                b.rules,
                b.declarations.borrow_owner()
            ));
        }
        out.push(format!(
            "flags {} {} {}",
            engine.sibling_combinators, engine.group_states, engine.viewport_unkept
        ));
        out.extend(engine.diagnostics.iter().map(|d| format!("advisory {d}")));
        out
    }

    #[test]
    #[ignore = "needs SK_SHEET=<css file> and SK_ENGINE_DIGEST=<file>"]
    fn engine_digest_matches_the_recorded_one() {
        use std::hash::{Hash as _, Hasher as _};
        let (Ok(sheet), Ok(file)) = (std::env::var("SK_SHEET"), std::env::var("SK_ENGINE_DIGEST"))
        else {
            return;
        };
        let css = std::fs::read_to_string(&sheet).expect("SK_SHEET is readable");
        set_viewport_basis(INITIAL_VIEWPORT_BASIS.0, INITIAL_VIEWPORT_BASIS.1);
        let lines = engine_digest(&Engine::compile(&css));
        let hashed: Vec<String> = lines
            .iter()
            .map(|l| {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                l.hash(&mut h);
                format!("{:016x}", h.finish())
            })
            .collect();
        match std::fs::read_to_string(&file) {
            Err(_) => {
                std::fs::write(&file, hashed.join("\n")).expect("SK_ENGINE_DIGEST is writable");
                eprintln!("recorded {} lines to {file}", hashed.len());
            }
            Ok(recorded) => {
                let recorded: Vec<&str> = recorded.lines().collect();
                for (i, (a, b)) in recorded.iter().zip(&hashed).enumerate() {
                    assert_eq!(
                        *a,
                        b.as_str(),
                        "line {i} differs; it now reads: {}",
                        lines[i]
                    );
                }
                assert_eq!(recorded.len(), hashed.len(), "line count");
                eprintln!("{} lines, all equal to {file}", hashed.len());
            }
        }
    }

    #[test]
    #[ignore = "needs SK_SHEET=<css file>"]
    fn rebase_matches_a_fresh_compile_on_a_real_sheet() {
        let Ok(path) = std::env::var("SK_SHEET") else {
            return;
        };
        let css = std::fs::read_to_string(&path).expect("SK_SHEET is readable");
        set_viewport_basis(1000.0, 800.0);
        let mut engine = Engine::compile(&css);
        set_viewport_basis(1371.0, 655.0);
        assert!(engine.rebase_viewport());
        let fresh = Engine::compile(&css);
        assert_eq!(engine.rules.len(), fresh.rules.len());
        let touched: usize = engine.viewport_blocks.iter().map(|b| b.rules.len()).sum();
        for (i, (a, b)) in engine.rules.iter().zip(&fresh.rules).enumerate() {
            let same = a.normal == b.normal
                && a.important == b.important
                && a.normal_transitions == b.normal_transitions
                && a.important_transitions == b.important_transitions
                && a.normal_transition_declarations == b.normal_transition_declarations
                && a.important_transition_declarations == b.important_transition_declarations
                && a.normal_animations == b.normal_animations
                && a.important_animations == b.important_animations
                && a.normal_animation_patch == b.normal_animation_patch
                && a.important_animation_patch == b.important_animation_patch
                && a.normal_extras == b.normal_extras
                && a.important_extras == b.important_extras
                && a.normal_custom == b.normal_custom
                && a.important_custom == b.important_custom
                && a.normal_dynamic == b.normal_dynamic
                && a.important_dynamic == b.important_dynamic
                && a.normal_font == b.normal_font
                && a.important_font == b.important_font;
            assert!(
                same,
                "rule {i} ({}) differs after the rebase",
                sel_text(&a.selector)
            );
        }
        eprintln!(
            "{} rules, {} viewport blocks filling {touched} of them: all equal to a fresh compile",
            engine.rules.len(),
            engine.viewport_blocks.len()
        );
        set_viewport_basis(INITIAL_VIEWPORT_BASIS.0, INITIAL_VIEWPORT_BASIS.1);
    }

    #[test]
    fn inline_level_display_is_recorded_for_the_renderer() {
        let engine = Engine::compile(
            ".a { display: inline-flex } .b { display: flex } .c { display: inline }",
        );
        let a = engine.compute(
            Node {
                tag: "div",
                class: "a",
                attrs: &[],
            },
            None,
            &Env::default(),
        );
        let b = engine.compute(
            Node {
                tag: "div",
                class: "b",
                attrs: &[],
            },
            None,
            &Env::default(),
        );
        let c = engine.compute(
            Node {
                tag: "div",
                class: "c",
                attrs: &[],
            },
            None,
            &Env::default(),
        );
        assert_eq!(a.base.vn_outer_display, Some(gpui::VnOuterDisplay::Inline));
        assert_eq!(a.base.display, Some(gpui::Display::Flex));
        assert_eq!(b.base.vn_outer_display, Some(gpui::VnOuterDisplay::Block));
        assert_eq!(
            c.base.vn_outer_display,
            Some(gpui::VnOuterDisplay::InlineFlow)
        );
    }

    #[test]
    fn disabled_matches_the_property_and_folds_into_base() {
        let engine = Engine::compile(".box { opacity: 1 } .box:disabled { opacity: 0.4 }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);

        let off = engine.compute(node_with(&[("disabled", "")]), None, &Env::default());
        assert_eq!(off.base.opacity, Some(0.4));
        assert!(off.focus.is_none() && off.hover.is_none() && off.active.is_none());

        let on = engine.compute(box_node(), None, &Env::default());
        assert_eq!(on.base.opacity, Some(1.0));
    }

    #[test]
    fn disabled_false_is_not_disabled() {
        let engine = Engine::compile(".box:disabled { opacity: 0.4 }");
        let s = engine.compute(node_with(&[("disabled", "false")]), None, &Env::default());
        assert_eq!(s.base.opacity, None);
        let s = engine.compute(node_with(&[("disabled", "true")]), None, &Env::default());
        assert_eq!(s.base.opacity, Some(0.4));
    }

    #[test]
    fn enabled_is_the_complement_and_checked_reads_its_own_property() {
        let engine = Engine::compile(".box:enabled { opacity: 1 } .box:checked { opacity: 0.5 }");
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            Some(1.0)
        );
        assert_eq!(
            engine
                .compute(node_with(&[("disabled", "")]), None, &Env::default())
                .base
                .opacity,
            None
        );
        assert_eq!(
            engine
                .compute(node_with(&[("checked", "true")]), None, &Env::default())
                .base
                .opacity,
            Some(0.5)
        );
    }

    #[test]
    fn checked_and_indeterminate_follow_a_controls_state_not_its_attribute() {
        let checked = Engine::compile(":checked { opacity: 0.5 }");
        let indeterminate = Engine::compile(":indeterminate { opacity: 0.5 }");
        let style = |tag: &'static str, attrs: &'static [(&'static str, &'static str)]| {
            let node = Node {
                tag,
                class: "",
                attrs,
            };
            let hit = |e: &Engine| {
                e.compute(node, None, &Env::default())
                    .base
                    .opacity
                    .is_some()
            };
            (hit(&checked), hit(&indeterminate))
        };
        assert_eq!(
            style("input", &[("type", "checkbox"), ("checked", "")]),
            (false, false)
        );
        assert_eq!(
            style("input", &[("type", "Radio"), (":checked", "")]),
            (true, false)
        );
        assert_eq!(
            style("input", &[("type", "text"), (":checked", "")]),
            (false, false)
        );
        assert_eq!(
            style("input", &[("type", "checkbox"), (":indeterminate", "")]),
            (false, true)
        );
        assert_eq!(
            style("input", &[("type", "radio"), (":indeterminate", "")]),
            (false, false)
        );
        assert_eq!(style("option", &[(":checked", "")]), (true, false));
        assert_eq!(style("option", &[("selected", "")]), (false, false));
    }

    fn attr_matches(selector: &str, attrs: &'static [(&'static str, &'static str)]) -> bool {
        let engine = Engine::compile(&format!("{selector} {{ opacity: 0.5 }}"));
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        engine
            .compute(node_with(attrs), None, &Env::default())
            .base
            .opacity
            .is_some()
    }

    #[test]
    fn lang_matches_whole_subtags_and_extended_ranges() {
        let german = &[("lang", "de-Latn-DE-1996")];
        for selector in [
            ":lang(DE)",
            ":lang(de-DE)",
            r#":lang(fr, "de-*-de")"#,
            r#":lang("*-Latn")"#,
            r":lang(\*-de)",
            ":is(:lang(de), .other):not(:lang(de-AT))",
        ] {
            assert!(attr_matches(selector, german), "{selector}");
        }
        assert!(!attr_matches("[lang|=de-DE]", german));
        assert!(!attr_matches(":lang(de-DE)", &[("lang", "de-x-DE")]));
        assert!(!attr_matches(":lang(hy)", &[("lang", "hye")]));
        assert!(!attr_matches(":lang(hy)", &[("lang", "hy_AM")]));
        assert!(!attr_matches(":lang(hy)", &[("lang", "hy-")]));
        assert!(!attr_matches(r#":lang("*")"#, &[]));
        assert!(attr_matches(r#":lang("*")"#, &[("lang", "und")]));
        assert!(attr_matches(r#":lang("")"#, &[]));
    }

    #[test]
    fn attribute_presence_and_exact_value() {
        assert!(attr_matches("[disabled]", &[("disabled", "")]));
        assert!(!attr_matches("[disabled]", &[]));
        assert!(attr_matches(
            r#"[data-state="open"]"#,
            &[("data-state", "open")]
        ));
        assert!(!attr_matches(
            r#"[data-state="open"]"#,
            &[("data-state", "closed")]
        ));
        assert!(!attr_matches(r#"[data-state="open"]"#, &[]));
        assert!(attr_matches(
            r#"[aria-expanded="true"]"#,
            &[("aria-expanded", "true")]
        ));
    }

    #[test]
    fn hidden_is_display_none_below_every_author_rule() {
        use gpui::Display::{Flex, Grid, None as Gone};
        let display = |css: &str, attrs: &'static [(&'static str, &'static str)]| {
            let engine = Engine::compile(css);
            assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
            engine
                .compute(node_with(attrs), None, &Env::default())
                .base
                .display
        };
        assert_eq!(display("", &[("hidden", "")]), Some(Gone));
        assert_eq!(
            display("", &[("hidden", "until-found")]),
            Some(Gone),
            "treated as hidden"
        );
        assert_eq!(display("", &[]), None, "no attribute, no rule");
        assert_eq!(
            display("div { display: flex }", &[("hidden", "")]),
            Some(Flex),
            "a type selector"
        );
        assert_eq!(
            display("* { display: grid }", &[("hidden", "")]),
            Some(Grid),
            "even `*`"
        );
        assert_eq!(
            display(
                ".box[hidden] { display: none } .box { display: flex }",
                &[("hidden", "")]
            ),
            Some(Gone),
            "the author's own [hidden] rule is an ordinary rule"
        );
    }

    #[test]
    fn buttons_centre_their_text_below_every_author_rule() {
        use gpui::TextAlign::{Center, Left};
        let align =
            |css: &str, tag: &'static str, attrs: &'static [(&'static str, &'static str)]| {
                let node = Node {
                    tag,
                    class: "box",
                    attrs,
                };
                Engine::compile(css)
                    .compute(node, None, &Env::default())
                    .base
                    .text
                    .text_align
            };
        assert_eq!(align("", "button", &[]), Some(Center));
        assert_eq!(align("", "input", &[("type", "submit")]), Some(Center));
        assert_eq!(align("", "input", &[("type", "text")]), None);
        assert_eq!(align("", "div", &[]), None);
        assert_eq!(
            align("* { text-align: left }", "button", &[]),
            Some(Left),
            "even `*`"
        );
    }

    #[test]
    fn attribute_substring_operators() {
        let a: &'static [(&'static str, &'static str)] = &[("data-x", "alpha-beta gamma")];
        assert!(attr_matches(r#"[data-x^="alpha"]"#, a));
        assert!(!attr_matches(r#"[data-x^="beta"]"#, a));
        assert!(attr_matches(r#"[data-x$="gamma"]"#, a));
        assert!(!attr_matches(r#"[data-x$="alpha"]"#, a));
        assert!(attr_matches(r#"[data-x*="beta"]"#, a));
        assert!(!attr_matches(r#"[data-x*="delta"]"#, a));
        assert!(attr_matches(r#"[data-x~="gamma"]"#, a));
        assert!(!attr_matches(r#"[data-x~="alpha"]"#, a));
        assert!(attr_matches(r#"[lang|="en"]"#, &[("lang", "en-GB")]));
        assert!(!attr_matches(r#"[lang|="en"]"#, &[("lang", "eng")]));
        assert!(attr_matches(
            r#"[data-state="OPEN" i]"#,
            &[("data-state", "open")]
        ));
        assert!(!attr_matches(
            r#"[data-state="OPEN"]"#,
            &[("data-state", "open")]
        ));
    }

    #[test]
    fn tailwinds_data_variant_works() {
        let engine = Engine::compile(
            r#".data-\[state\=open\]\:opacity-100[data-state="open"] { opacity: 1 }"#,
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let on = Node {
            tag: "div",
            class: "data-[state=open]:opacity-100",
            attrs: &[("data-state", "open")],
        };
        let off = Node {
            attrs: &[("data-state", "closed")],
            ..on
        };
        assert_eq!(
            engine.compute(on, None, &Env::default()).base.opacity,
            Some(1.0)
        );
        assert_eq!(
            engine.compute(off, None, &Env::default()).base.opacity,
            None
        );
    }

    #[test]
    fn id_selectors_read_the_id_attribute() {
        assert!(attr_matches("#main", &[("id", "main")]));
        assert!(!attr_matches("#main", &[("id", "other")]));
        assert!(!attr_matches("#main", &[]));
    }

    #[test]
    fn scope_hashes_still_take_the_scope_path() {
        assert!(!attr_matches("[data-v-abc123]", &[("data-v-abc123", "")]));
    }

    fn env_at(width: f32, dark: bool, reduce_motion: bool) -> Env {
        Env {
            viewport_width: width,
            viewport_height: 800.0,
            dark,
            reduce_motion,
            ..Env::default()
        }
    }

    #[test]
    fn media_rules_apply_only_when_their_condition_holds() {
        let engine = Engine::compile(
            ".box { opacity: 0.1 } @media (min-width: 640px) { .box { opacity: 0.9 } }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let narrow = engine.compute(box_node(), None, &env_at(500.0, false, false));
        let wide = engine.compute(box_node(), None, &env_at(700.0, false, false));
        assert_eq!(narrow.base.opacity, Some(0.1));
        assert_eq!(wide.base.opacity, Some(0.9));
        assert_ne!(narrow, wide);
    }

    #[test]
    fn dark_and_reduced_motion_conditions_reach_the_cascade() {
        let engine = Engine::compile(
            ".box { opacity: 0.1 } \
             @media (prefers-color-scheme: dark) { .box { opacity: 0.8 } } \
             @media (prefers-reduced-motion: reduce) { .box { opacity: 0.3 } }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let base = engine.compute(box_node(), None, &env_at(800.0, false, false));
        let dark = engine.compute(box_node(), None, &env_at(800.0, true, false));
        let calm = engine.compute(box_node(), None, &env_at(800.0, false, true));
        assert_eq!(base.base.opacity, Some(0.1));
        assert_eq!(dark.base.opacity, Some(0.8));
        assert_eq!(calm.base.opacity, Some(0.3));
    }

    #[test]
    fn media_state_rules_still_reach_their_rung() {
        let engine = Engine::compile("@media (min-width: 640px) { .box:focus { opacity: 0.9 } }");
        assert!(engine
            .compute(box_node(), None, &env_at(500.0, false, false))
            .focus
            .is_none());
        assert_eq!(
            engine
                .compute(box_node(), None, &env_at(700.0, false, false))
                .focus
                .as_ref()
                .and_then(|f| f.opacity),
            Some(0.9)
        );
    }

    #[test]
    fn nested_media_blocks_and_the_document_order_tiebreak() {
        let engine = Engine::compile(
            "@media (min-width: 640px) { \
                @media (prefers-color-scheme: dark) { .box { opacity: 0.7 } } \
             } \
             .box { opacity: 0.2 }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        assert_eq!(
            engine
                .compute(box_node(), None, &env_at(700.0, false, false))
                .base
                .opacity,
            Some(0.2)
        );
        assert_eq!(
            engine
                .compute(box_node(), None, &env_at(500.0, true, false))
                .base
                .opacity,
            Some(0.2)
        );
        assert_eq!(
            engine
                .compute(box_node(), None, &env_at(700.0, true, false))
                .base
                .opacity,
            Some(0.2)
        );
    }

    #[test]
    fn contrast_more_does_not_match_by_default() {
        let engine = Engine::compile("@media (prefers-contrast: more) { .box { opacity: 0.9 } }");
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            None
        );
    }

    #[test]
    fn print_only_rules_parse_and_simply_never_apply() {
        let engine = Engine::compile("@media print { .box { opacity: 0.9 } }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            None
        );
    }

    fn audited(selector: &str) -> Engine {
        Engine::compile(&format!("{selector} {{ opacity: 0.5 }}"))
    }

    #[test]
    fn unanswerable_pseudo_classes_are_dropped() {
        for selector in [
            ".box:visited",
            ".box:required",
            ".box:target",
            ".box:modal",
            ".box::first-line",
        ] {
            let engine = audited(selector);
            assert_eq!(
                engine
                    .compute(box_node(), None, &Env::default())
                    .base
                    .opacity,
                None,
                "{selector} must not compile into a never-matching rule"
            );
        }
    }

    #[test]
    fn structural_and_answerable_selectors_pass_the_audit() {
        for selector in [
            ".box",
            "div.box",
            ".box:nth-child(1)",
            ".box:first-child",
            ".box:only-child",
            ":root",
            ":root:lang(hy)",
            ".box:lang(en)",
            ".box:empty",
            ".box:not(.other)",
            ".box:is(.box, .other)",
            ".box:where(.box)",
            ".box:disabled, .box:enabled",
            "[data-state]",
            "#main",
        ] {
            let engine = audited(selector);
            assert!(
                engine.diagnostics.is_empty(),
                "{selector} should be accepted: {:?}",
                engine.diagnostics
            );
        }
    }

    #[test]
    fn negated_hover_uses_the_live_state() {
        assert_eq!(
            audited(".box:not(:hover)")
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            Some(0.5)
        );
    }

    /// `:nth-child(… of S)` makes parcel's matcher `unreachable!()` — a process abort, not a failed
    /// match.
    #[test]
    fn selectors_that_would_crash_the_matcher_are_rejected() {
        let engine = audited(".box:nth-child(1 of .other)");
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            None
        );
    }

    #[test]
    fn inline_object_fit_beats_the_sheet() {
        let engine = Engine::compile("div.box { object-fit: cover }");
        let mut diags = Vec::new();
        let (r, t, x) = parse_inline_full("object-fit: contain", &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        let computed = engine.compute_full(
            box_node(),
            Some(&r),
            (!t.is_empty()).then(|| Rc::new(t)).as_ref(),
            x,
            &Env::default(),
        );
        assert_eq!(computed.extras.object_fit, Some(ObjectFit::Contain));
    }

    fn base_with_inline(css: &str, style: &str) -> Rc<StyleRefinement> {
        let engine = Engine::compile(css);
        let mut diags = Vec::new();
        let inline = mapper::parse_inline_style(style, &mut diags);
        assert!(diags.is_empty(), "{diags:?}");
        engine
            .compute_node(
                box_node(),
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &Env::default(),
                &mut diags,
            )
            .base
    }

    #[test]
    fn outline_longhands_from_several_rules_fold_into_one_ring() {
        let rules = [
            ".box { outline-style: solid }",
            ".box { outline-width: 2px }",
            ".box { outline-offset: 4px }",
            ".box { outline-color: #ff0000 }",
        ];
        let reversed: Vec<&str> = rules.iter().rev().copied().collect();
        for sheet in [rules.join("\n"), reversed.join("\n")] {
            let (base, d) = computed_with_env(&sheet, &Env::default());
            assert!(d.is_empty(), "{d:?}");
            let ring = base.vn_outline.expect("an outline");
            assert_eq!(ring.width, gpui::px(2.0), "{sheet}");
            assert_eq!(ring.offset, gpui::px(4.0), "{sheet}");
            assert!(
                (ring.color.a - 1.0).abs() < 1e-3 && ring.color.s > 0.9,
                "{sheet}: {ring:?}"
            );
        }
        let (base, _) = computed_with_env(
            ".box { outline: 2px solid #ff0000 } .box { outline: none }",
            &Env::default(),
        );
        assert_eq!(base.vn_outline.expect("an outline").width, gpui::px(0.0));
    }

    #[test]
    fn a_state_rules_outline_longhand_keeps_the_base_ring() {
        let engine = Engine::compile(
            ".box { outline: 2px dashed #ff0000 } .box:focus { outline-offset: 4px } .box:hover { outline-color: #0000ff }",
        );
        let states = engine.compute(box_node(), None, &Env::default());
        let base = states.base.vn_outline.expect("a base outline");
        let focus = states
            .focus
            .as_ref()
            .and_then(|r| r.vn_outline)
            .expect("a focus outline");
        assert_eq!(focus.offset, gpui::px(4.0));
        assert_eq!(
            (focus.width, focus.style, focus.color),
            (base.width, base.style, base.color)
        );
        let hover = states
            .hover
            .as_ref()
            .and_then(|r| r.vn_outline)
            .expect("a hover outline");
        assert_eq!(
            (hover.width, hover.style),
            (gpui::px(2.0), gpui::BorderStyle::Dashed)
        );
        assert_ne!(hover.color, base.color);
        let engine =
            Engine::compile(".box { outline: 2px solid #ff0000 } .box:focus { outline: none }");
        let states = engine.compute(box_node(), None, &Env::default());
        assert_eq!(
            states
                .focus
                .as_ref()
                .and_then(|r| r.vn_outline)
                .expect("a focus outline")
                .width,
            gpui::px(0.0)
        );
    }

    #[test]
    fn decoration_thickness_uses_the_computed_font_and_em() {
        set_underline_thickness_source(|_, size| size * 0.075);
        for (value, expected) in [
            ("", 3.),
            ("text-decoration-thickness:auto", 3.),
            ("text-decoration-thickness:from-font", 3.),
            ("text-decoration-thickness:10%", 4.),
        ] {
            let sheet = format!(
                ".box {{ text-decoration-line: underline overline line-through }} \
                 .box {{ {value} }} .box {{ font-size:40px }}"
            );
            let (base, d) = computed_with_env(&sheet, &Env::default());
            assert!(d.is_empty(), "{d:?}");
            assert_eq!(
                base.text.underline.unwrap().thickness,
                gpui::px(expected),
                "{value}"
            );
            assert_eq!(
                base.text.strikethrough.unwrap().thickness,
                gpui::px(expected),
                "{value}"
            );
        }
        set_underline_thickness_source(|_, _| 0.);
    }

    #[test]
    fn decoration_longhands_reach_a_line_from_another_rule() {
        for sheet in [
            ".box { text-decoration-line: underline } .box { text-decoration-color: #ff0000 } .box { text-decoration-thickness: 2px }",
            ".box { text-decoration-thickness: 2px } .box { text-decoration-color: #ff0000 } .box { text-decoration-line: underline }",
        ] {
            let (base, d) = computed_with_env(sheet, &Env::default());
            assert!(d.is_empty(), "{d:?}");
            let underline = base.text.underline.expect("an underline");
            assert_eq!(underline.thickness, gpui::px(2.0), "{sheet}");
            assert!(underline.color.is_some_and(|c| c.s > 0.9), "{sheet}: {underline:?}");
        }
        let (base, _) = computed_with_env(
            ".box { text-decoration-color: #ff0000 } .box { text-decoration: underline }",
            &Env::default(),
        );
        assert_eq!(base.text.underline.expect("an underline").color, None);
        let (base, _) = computed_with_env(
            ".box { text-decoration-thickness: 2px } .box { text-decoration-line: none }",
            &Env::default(),
        );
        assert_eq!(
            base.text
                .underline
                .expect("the cancelling underline")
                .thickness,
            gpui::px(0.0)
        );
        let engine = Engine::compile(".box { text-decoration-line: underline } .box:hover { text-decoration-color: #ff0000 }");
        let states = engine.compute(box_node(), None, &Env::default());
        assert_eq!(
            states.base.text.underline.expect("an underline").color,
            None
        );
    }

    #[test]
    fn a_has_argument_with_an_interaction_state_is_refused() {
        for sheet in [
            ".box:has(input:focus-visible) { opacity: 0.5 }",
            ".box:has(.row:hover .icon) { opacity: 0.5 }",
        ] {
            let engine = Engine::compile(sheet);
            assert_eq!(
                engine
                    .compute(box_node(), None, &Env::default())
                    .base
                    .opacity,
                None,
                "{sheet}"
            );
        }
        let engine = Engine::compile(".box:has(input[disabled]) { opacity: 0.5 }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
    }

    #[test]
    #[ignore]
    fn vars_timing() {
        let engine = Engine::compile(
            r#"@property --a{syntax:"<percentage>";inherits:false;initial-value:2%}.box{--a:30%;--b:var(--a)}"#,
        );
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..20000 {
                std::hint::black_box(engine.compute(box_node(), None, &Env::default()).vars);
            }
            eprintln!("variables {:?}", start.elapsed());
        }
    }

    #[test]
    #[ignore]
    fn resolve_timing() {
        let engine = Engine::compile(
            ".box { --a: .4; opacity: var(--a); font-size: 18px }
             div.box {color:red} .box:hover {opacity:.8}",
        );
        for _ in 0..5 {
            let start = std::time::Instant::now();
            for _ in 0..20000 {
                std::hint::black_box(engine.compute(box_node(), None, &Env::default()));
            }
            eprintln!("resolve {:?}", start.elapsed());
        }
    }

    #[test]
    fn layer_order_and_nested_blocks() {
        let old = mapper::rem_basis();
        mapper::set_rem_basis(32.);
        let sheet = Engine::compile("@media (min-width:40rem){.box{opacity:.7}}");
        let value = sheet
            .compute(
                box_node(),
                None,
                &Env {
                    viewport_width: 640.,
                    ..Default::default()
                },
            )
            .base
            .opacity;
        mapper::set_rem_basis(old);
        assert_eq!(value, Some(0.7));
        let env = Env::default();
        for css in [
            "@layer a,b; @layer b{div{opacity:.7}} @layer a{.box.box{opacity:.1}}",
            "@layer a{.box{opacity:.1}} @layer b{div{opacity:.7}} @layer a.late{.box{opacity:.2}}",
            "@layer a.b; @layer a{div{opacity:.7} @layer b{.box{opacity:.1}}}",
            "@layer{.box{opacity:.1}} @layer{div{opacity:.7}}",
            "div{opacity:.7} @layer a{.box{opacity:.1}}",
            "@media print{@layer a{}} @layer b{@media screen{div{opacity:.1}}} @layer a{.box{opacity:.7}}",
            "@layer a{div{opacity:.7}} @layer b{div{opacity:.3} .box{opacity:revert-layer}}",
        ] {
            assert_eq!(
                Engine::compile(css).compute(box_node(),None,&env).base.opacity,
                Some(0.7),"{css}"
            );
        }
        let engine = Engine::compile_sheets(&[
            "@layer base,utilities;",
            "@layer utilities{.text-3xl{font-size:1.875rem}}",
            "@layer base{input,select,textarea{font-size:max(1rem,1em)}}",
        ]);
        assert_eq!(
            engine
                .compute(
                    Node {
                        tag: "input",
                        class: "text-3xl",
                        attrs: &[]
                    },
                    None,
                    &env
                )
                .font_size,
            30.
        );
    }

    #[test]
    fn media_lists_recover_individual_queries() {
        let env = Env::default();
        for bad in [
            "tv",
            "(hover: sometimes)",
            "screen and ???",
            "(unknown-feature)",
        ] {
            for query in [format!("{bad}, screen"), format!("screen, {bad}")] {
                let css = format!("@layer a {{ @media {query} {{ div {{ opacity: .7 }} }} }}");
                let engine = Engine::compile(&css);
                assert!(!engine.diagnostics.is_empty(), "{bad}");
                assert_eq!(
                    engine.compute(box_node(), None, &env).base.opacity,
                    Some(0.7),
                    "{query}"
                );
                assert_eq!(match_media(&query, &env), Ok(true));
            }
            assert_eq!(match_media(&format!("{bad}, print"), &env), Ok(false));
        }
    }

    #[test]
    fn layer_positions_follow_global_conditions() {
        let engine = Engine::compile(
            "@media (width > 640px){@layer a.nested;}
             @layer b{div{opacity:.7}} @layer a{.box{opacity:.1}}",
        );
        for (width, expected) in [(400., 0.1), (800., 0.7), (801., 0.7), (400., 0.1)] {
            let env = env_at(width, false, false);
            assert_eq!(
                engine.compute(box_node(), None, &env).base.opacity,
                Some(expected)
            );
        }
    }

    #[test]
    fn layer_rollback_reaches_the_previous_base_from_a_state() {
        let engine = Engine::compile(
            "@layer a{div{opacity:.7}}
             @layer b{.box{opacity:.3} .box:hover{opacity:revert-layer}}",
        );
        let state = engine.compute(box_node(), None, &Env::default());
        assert_eq!(state.base.opacity, Some(0.3));
        assert_eq!(state.hover.unwrap().opacity, Some(0.7));
        let important = Engine::compile(
            "@layer a{div{opacity:.7}}
             @layer b{div{opacity:.3;opacity:revert-layer!important}}
             @layer c{div{opacity:.2!important}}",
        );
        assert_eq!(
            important
                .compute(box_node(), None, &Env::default())
                .base
                .opacity,
            Some(0.7)
        );
        let plain = Engine::compile("/* revert-layer */div{--x:'revert-layer'}");
        assert!(plain.rollback.is_none());
    }

    #[test]
    fn important_layers_reverse_across_the_cascade() {
        let css = "@layer a,b;
        @layer a{
            div{--x:.6!important;opacity:var(--x)!important;font-size:23px!important;
                transition:opacity 1s!important;animation:turn 2s!important}
            div:hover{opacity:.4!important}
        }
        @layer b{
            .box{--x:.2!important;opacity:.1!important;font-size:14px!important;
                 transition:width 1s!important;animation:spin 3s!important}
            .box:hover{opacity:.3!important}
        }
        .box{opacity:.9!important}";
        let state = Engine::compile(css).compute(box_node(), None, &Env::default());
        assert_eq!(state.base.opacity, Some(0.6));
        assert_eq!(state.font_size, 23.);
        assert_eq!(state.hover.unwrap().opacity, Some(0.4));
        assert_eq!(state.transitions[0].property, TransitionProperty::Opacity);
        assert_eq!(&*state.animations[0].name, "turn");
        assert_eq!(
            base_with_inline(css, "opacity:.8!important").opacity,
            Some(0.8)
        );
    }

    #[test]
    fn layer_rank_changes_the_engine_digest() {
        let a = Engine::compile("@layer a,b; @layer a{div{opacity:.2}}");
        let b = Engine::compile("@layer b,a; @layer a{div{opacity:.2}}");
        assert_ne!(engine_digest(&a), engine_digest(&b));
    }

    #[test]
    fn important_layers_choose_font_metrics_and_part_styles() {
        let _metrics = test_font_metrics();
        let engine = Engine::compile(
            "@layer a {
                div{font-family:'SK Metric Wide'!important;font-size:10px;width:1ch!important}
                div:hover{font-size:20px}
                div::before{content:'a';opacity:.7!important}
                input::-moz-range-thumb{width:17px!important}
                input::mark(bold){font-weight:700!important}
            }
            @layer b {
                div{font-family:'SK Metric Narrow'!important;width:2ch!important}
                div::before{opacity:.2!important}
                input::-moz-range-thumb{width:35px!important}
                input::mark(bold){font-weight:400!important}
            }",
        );
        let states = cascade(&engine, &doc(), &Env::default());
        let div = &states[0];
        assert_eq!(div.base.size.width, Some(gpui::px(8.).into()));
        assert_eq!(
            div.hover.as_ref().unwrap().size.width,
            Some(gpui::px(16.).into())
        );
        assert_eq!(div.before.as_ref().unwrap().style.opacity, Some(0.7));
        let input = &states[3];
        let thumb = input.range_thumb.as_ref().unwrap();
        assert_eq!(thumb.base.size.width, Some(gpui::px(17.).into()));
        let parts = input.editor_parts.as_ref().unwrap();
        assert_eq!(
            parts[0].style.text.font_weight,
            Some(gpui::FontWeight::BOLD)
        );
    }

    #[test]
    fn names_prefer_the_stronger_layer() {
        let env = Env::default();
        let engine = Engine::compile(
            r#"@layer a,b;
        @layer b{@property --x{syntax:"<percentage>";inherits:false;initial-value:30%}
        @keyframes turn{to{opacity:.7}} @function --alpha(){result:.5}
        @haptic-pattern --Tap{fallback:tick;0ms{intensity:.3}}}
        @layer a{@property --x{syntax:"<percentage>";inherits:false;initial-value:10%}
        @keyframes turn{to{opacity:.2}} @function --alpha(){result:.1}
        @haptic-pattern --Tap{fallback:tick;0ms{intensity:.8}}}
        .box{opacity:--alpha()}"#,
        );
        let state = engine.compute(box_node(), None, &env);
        assert_eq!(
            state.vars.get("--x").and_then(registered::percentage),
            Some(0.3)
        );
        assert_eq!(state.base.opacity, Some(0.5));
        assert_eq!(
            engine.haptic_pattern("--Tap", &env).unwrap().pulses[0].intensity,
            0.3
        );
        assert_eq!(
            engine
                .keyframes("turn", &env)
                .unwrap()
                .steps
                .last()
                .unwrap()
                .style
                .opacity,
            Some(0.7)
        );
    }

    #[test]
    fn a_sheets_important_beats_a_normal_inline_declaration() {
        let sheet = ".box { opacity: 0.5 !important; font-size: 20px !important }";
        let base = base_with_inline(sheet, "opacity: 0.9; font-size: 10px");
        assert_eq!(base.opacity, Some(0.5));
        assert_eq!(base.text.font_size, Some(gpui::px(20.0).into()));
        assert_eq!(
            base_with_inline(".box { opacity: 0.5 }", "opacity: 0.9").opacity,
            Some(0.9)
        );
        let base = base_with_inline(sheet, "opacity: 0.9 !important; font-size: 10px");
        assert_eq!(base.opacity, Some(0.9));
        assert_eq!(base.text.font_size, Some(gpui::px(20.0).into()));
    }

    #[test]
    fn contain_paint_clips_and_the_other_containments_are_hints() {
        let computed = |css: &str| {
            let engine = Engine::compile(css);
            assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
            let mut diags = Vec::new();
            let states = engine.compute_node(
                box_node(),
                None,
                &Rc::new(Vars::default()),
                None,
                &Env::default(),
                &mut diags,
            );
            (states.extras.overflow_names(&states.base), diags)
        };
        for value in ["paint", "content", "layout paint style"] {
            let (overflow, d) = computed(&format!(".box {{ contain: {value} }}"));
            assert_eq!(overflow, ["clip", "clip"], "{value}");
            assert!(d.is_empty(), "{d:?}");
        }
        let (overflow, _) = computed(".box { contain: paint; overflow-y: auto }");
        assert_eq!(overflow, ["hidden", "auto"]);
        let (overflow, _) = computed(".box { contain: paint } .box { contain: none }");
        assert_eq!(overflow, ["visible", "visible"]);
        let (overflow, d) =
            computed(".box { contain: layout style; will-change: transform, opacity }");
        assert_eq!((overflow, d.len()), (["visible", "visible"], 0));

        let (overflow, d) = computed(".box { contain: strict; width: 10px; height: 10px }");
        assert_eq!((overflow, d.len()), (["clip", "clip"], 0));
        for value in ["inline-size", "size"] {
            let (_, d) = computed(&format!(".box {{ contain: {value}; width: 10px }}"));
            assert!(d.is_empty(), "{d:?}");
        }
    }

    fn hovered_opacity(css: &str, style: Option<&str>) -> Option<f32> {
        use gpui::Refineable as _;
        let engine = Engine::compile(css);
        let mut diags = Vec::new();
        let inline = style.map(|style| mapper::parse_inline_style(style, &mut diags));
        let states = engine.compute_node(
            box_node(),
            inline.as_ref(),
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut diags,
        );
        let mut painted = (*states.base).clone();
        if let Some(hover) = &states.hover {
            painted.refine(hover);
        }
        painted.opacity
    }

    #[test]
    fn a_state_rule_loses_to_a_stateless_one_that_outranks_it() {
        assert_eq!(
            hovered_opacity(".box { opacity: 0.9 } .box:hover { opacity: 0.5 }", None),
            Some(0.5)
        );
        let stronger = "div.box.box { opacity: 0.9 } .box:hover { opacity: 0.5 }";
        assert_eq!(hovered_opacity(stronger, None), Some(0.9));
        let later = ".box:hover { opacity: 0.5 } .box.box { opacity: 0.9 }";
        assert_eq!(hovered_opacity(later, None), Some(0.9));
        let important = ".box { opacity: 0.9 !important } .box.box:hover { opacity: 0.5 }";
        assert_eq!(hovered_opacity(important, None), Some(0.9));
        let both = ".box { opacity: 0.9 !important } .box:hover { opacity: 0.5 !important }";
        assert_eq!(hovered_opacity(both, None), Some(0.5));
        assert_eq!(
            hovered_opacity(".box:hover { opacity: 0.5 }", Some("opacity: 0.9")),
            Some(0.9)
        );
        let over_inline = ".box:hover { opacity: 0.5 !important }";
        assert_eq!(
            hovered_opacity(over_inline, Some("opacity: 0.9")),
            Some(0.5)
        );
        let engine =
            Engine::compile(".box:hover { opacity: 0.5; width: 10px } .box.box { opacity: 0.9 }");
        let hover = engine
            .compute(box_node(), None, &Env::default())
            .hover
            .expect("a hover rung");
        assert_eq!(hover.size.width, Some(gpui::px(10.0).into()));
    }

    #[test]
    fn object_fit_on_a_state_selector_applies_unconditionally() {
        let engine = Engine::compile(".box:hover { object-fit: cover }");
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .extras
                .object_fit,
            Some(ObjectFit::Cover)
        );
    }

    fn drag_of(css: &str) -> Option<WindowDrag> {
        Engine::compile(css)
            .compute(box_node(), None, &Env::default())
            .extras
            .window_drag
    }

    #[test]
    fn every_window_drag_spelling_parses_without_an_advisory() {
        for (css, want) in [
            ("window-drag: move", WindowDrag::Move),
            ("window-drag: none", WindowDrag::None),
            ("app-region: drag", WindowDrag::Move),
            ("app-region: no-drag", WindowDrag::None),
            ("-webkit-app-region: drag", WindowDrag::Move),
            ("-webkit-app-region: no-drag", WindowDrag::None),
        ] {
            let engine = Engine::compile(&format!(".box {{ {css} }}"));
            assert!(
                engine.diagnostics.is_empty(),
                "{css}: {:?}",
                engine.diagnostics
            );
            assert_eq!(
                engine
                    .compute(box_node(), None, &Env::default())
                    .extras
                    .window_drag,
                Some(want),
                "{css}"
            );
        }
    }

    #[test]
    fn window_drag_folds_by_specificity_and_importance() {
        assert_eq!(
            drag_of(".box { window-drag: move } div.box { app-region: no-drag }"),
            Some(WindowDrag::None)
        );
        assert_eq!(
            drag_of("div.box { window-drag: none } .box { window-drag: move !important }"),
            Some(WindowDrag::Move)
        );
    }

    #[test]
    fn window_control_does_not_fold_into_the_custom_property_map() {
        let mut diags = Vec::new();
        let engine = Engine::compile(".box { --window-control: close; --tw-shadow: 0 0 0 red }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let computed = engine.compute_node(
            box_node(),
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut diags,
        );
        assert_eq!(computed.extras.window_control, Some(WindowControl::Close));
        assert_eq!(computed.vars.get(mapper::WINDOW_CONTROL), None);
        assert!(
            computed.vars.get("--tw-shadow").is_some(),
            "{:?}",
            computed.vars
        );
    }

    fn computed_with_env(css: &str, env: &Env) -> (Rc<StyleRefinement>, Vec<String>) {
        let engine = Engine::compile(css);
        let mut diags = engine.diagnostics.clone();
        let states = engine.compute_node(
            box_node(),
            None,
            &Rc::new(Vars::default()),
            None,
            env,
            &mut diags,
        );
        (states.base, diags)
    }

    #[test]
    fn insets_move_a_positioned_box_only() {
        let left = |css: &str| computed_with_env(css, &Env::default()).0.inset.left;
        assert_eq!(left(".box { left: 18px }"), None);
        assert_eq!(
            left("div { position: absolute; left: 18px } .box { position: static }"),
            None
        );
        assert_eq!(
            left(".box { position: relative; left: 18px }"),
            Some(gpui::px(18.0).into())
        );
    }

    #[test]
    fn inherit_on_a_property_that_does_not_inherit_is_reported() {
        let diags = |css: &str| computed_with_env(css, &Env::default()).1;
        assert_eq!(diags(".box { flex-direction: inherit }").len(), 1);
        assert!(diags(".box { color: inherit; border-radius: inherit }").is_empty());
    }

    #[test]
    fn drawer_pseudo_inset_initial_and_variable_fallback_reset_to_auto() {
        let engine = Engine::compile(
            ".box::after { content: \"\"; position: absolute; inset: 12px } \
             [data-vaul-drawer][data-vaul-drawer-direction=bottom]::after { \
                 top: 100%; bottom: initial; left: 0; right: 0; height: 200% } \
             .box { position: fixed; bottom: 16px; bottom: var(--missing-edge, initial) }",
        );
        let mut diagnostics = engine.diagnostics.clone();
        let states = engine.compute_node(
            Node {
                tag: "div",
                class: "box",
                attrs: &[
                    ("data-vaul-drawer", ""),
                    ("data-vaul-drawer-direction", "bottom"),
                ],
            },
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut diagnostics,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(states.base.inset.bottom, Some(gpui::Length::Auto));
        let after = states.after.expect("the drawer extension is generated");
        assert_eq!(after.style.inset.top, Some(gpui::relative(1.0).into()));
        assert_eq!(after.style.inset.bottom, Some(gpui::Length::Auto));
        assert_eq!(after.style.inset.left, Some(gpui::px(0.0).into()));
        assert_eq!(after.style.inset.right, Some(gpui::px(0.0).into()));
    }

    fn titlebar_env(x: f32, y: f32, w: f32, h: f32) -> Env {
        Env {
            titlebar_area: Some([x, y, w, h]),
            ..Env::default()
        }
    }

    #[test]
    fn env_titlebar_area_resolves_from_the_window_state() {
        let (base, diags) = computed_with_env(
            ".box { height: env(titlebar-area-height, 32px); width: env(titlebar-area-width) }",
            &titlebar_env(0.0, 0.0, 940.0, 36.0),
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.size.height, Some(gpui::px(36.0).into()));
        assert_eq!(base.size.width, Some(gpui::px(940.0).into()));

        let (base, _) = computed_with_env(
            ".box { height: env(titlebar-area-height) }",
            &titlebar_env(0.0, 0.0, 940.0, 48.0),
        );
        assert_eq!(base.size.height, Some(gpui::px(48.0).into()));
    }

    #[test]
    fn env_titlebar_area_x_is_a_real_offset_not_always_zero() {
        let (base, diags) = computed_with_env(
            ".box { margin-left: env(titlebar-area-x) }",
            &titlebar_env(78.0, 0.0, 862.0, 28.0),
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.margin.left, Some(gpui::px(78.0).into()));
    }

    #[test]
    fn env_titlebar_area_is_undefined_when_the_overlay_is_hidden() {
        let hidden = Env {
            titlebar_area: None,
            ..Env::default()
        };
        let (base, diags) = computed_with_env(
            ".box { height: env(titlebar-area-height, 40px); padding-left: env(titlebar-area-x, 3px) }",
            &hidden,
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.size.height, Some(gpui::px(40.0).into()));
        assert_eq!(base.padding.left, Some(gpui::px(3.0).into()));

        let (base, diags) =
            computed_with_env(".box { height: env(titlebar-area-height) }", &hidden);
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.size.height, None);
    }

    #[test]
    fn env_safe_area_insets_resolve_to_zero() {
        let (base, diags) = computed_with_env(
            ".box { padding-left: env(safe-area-inset-left); \
             padding-bottom: env(safe-area-inset-bottom) }",
            &Env::default(),
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.padding.left, Some(gpui::px(0.0).into()));
        assert_eq!(base.padding.bottom, Some(gpui::px(0.0).into()));
    }

    #[test]
    fn drawer_background_transform_resolves_safe_area_calc() {
        let (style, diagnostics) = computed_with_env(
            ".box { transform: scale(0.96) translate3d(0, calc(env(safe-area-inset-top) + 14px), 0); \
             transition: transform .5s cubic-bezier(.32,.72,0,1) }",
            &Env::default(),
        );
        let transform = style
            .vn_transform
            .expect("the background transform is retained");
        assert_eq!(transform.translate.1, gpui::TransformLength::Pixels(13.44));
        assert!((transform.scale.0 - 0.96).abs() < 1e-6);
        assert!((transform.scale.1 - 0.96).abs() < 1e-6);
        let bounds = gpui::Bounds::new(
            gpui::point(gpui::px(20.0), gpui::px(30.0)),
            gpui::size(gpui::px(200.0), gpui::px(100.0)),
        );
        let matrix = transform.to_matrix(bounds, 1.0);
        let centre = matrix.apply(bounds.center());
        assert!((f32::from(centre.x) - 120.0).abs() < 0.001);
        assert!((f32::from(centre.y) - 93.44).abs() < 0.001);
        let corner = matrix.apply(bounds.origin);
        assert!((f32::from(corner.x) - 24.0).abs() < 0.001);
        assert!((f32::from(corner.y) - 45.44).abs() < 0.001);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn an_unknown_env_uses_its_fallback_and_otherwise_drops_the_declaration() {
        let (base, diags) = computed_with_env(
            ".box { height: env(keyboard-inset-height, 12px) }",
            &Env::default(),
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.size.height, Some(gpui::px(12.0).into()));

        let (base, _) = computed_with_env(
            ".box { height: env(keyboard-inset-height) }",
            &Env::default(),
        );
        assert_eq!(base.size.height, None);
    }

    #[test]
    fn env_and_var_nest_in_each_others_fallbacks_and_in_custom_properties() {
        let (base, diags) = computed_with_env(
            ".box { --bar: env(titlebar-area-height); height: var(--bar); \
             padding-top: var(--nope, env(titlebar-area-height)); \
             margin-top: env(nope, var(--bar)) }",
            &titlebar_env(0.0, 0.0, 800.0, 40.0),
        );
        assert!(diags.is_empty(), "{diags:?}");
        assert_eq!(base.size.height, Some(gpui::px(40.0).into()));
        assert_eq!(base.padding.top, Some(gpui::px(40.0).into()));
        assert_eq!(base.margin.top, Some(gpui::px(40.0).into()));
    }

    mod tailwind;
    struct Doc<'a> {
        nodes: Vec<(
            &'static str,
            &'a str,
            usize,
            Vec<(&'static str, &'static str)>,
        )>,
    }

    #[derive(Clone, Copy)]
    struct DocRef<'d> {
        doc: &'d Doc<'d>,
        i: usize,
    }

    impl<'d> DocRef<'d> {
        fn siblings(&self) -> Vec<usize> {
            let parent = self.doc.nodes[self.i].2;
            (0..self.doc.nodes.len())
                .filter(|&j| j != 0 && self.doc.nodes[j].2 == parent)
                .collect()
        }
    }

    impl<'d> MatchDom for DocRef<'d> {
        fn key(&self) -> u64 {
            self.i as u64
        }
        fn parent(&self) -> Option<Self> {
            let p = self.doc.nodes[self.i].2;
            (p != 0).then(|| DocRef {
                doc: self.doc,
                i: p,
            })
        }
        fn prev_sibling(&self) -> Option<Self> {
            let sibs = self.siblings();
            let pos = sibs.iter().position(|&j| j == self.i)?;
            (pos > 0).then(|| DocRef {
                doc: self.doc,
                i: sibs[pos - 1],
            })
        }
        fn next_sibling(&self) -> Option<Self> {
            let sibs = self.siblings();
            let pos = sibs.iter().position(|&j| j == self.i)?;
            sibs.get(pos + 1).map(|&j| DocRef {
                doc: self.doc,
                i: j,
            })
        }
        fn has_tag(&self, name: &str) -> bool {
            self.doc.nodes[self.i].0 == name
        }
        fn tag_eq(&self, other: &Self) -> bool {
            self.doc.nodes[self.i].0 == other.doc.nodes[other.i].0
        }
        fn has_class(&self, name: &str) -> bool {
            self.doc.nodes[self.i]
                .1
                .split_whitespace()
                .any(|c| c == name)
        }
        fn tag_name(&self) -> &str {
            self.doc.nodes[self.i].0
        }
        fn each_class(&self, f: &mut dyn FnMut(&str)) {
            for c in self.doc.nodes[self.i].1.split_whitespace() {
                f(c);
            }
        }
        fn has_scope(&self, _name: &str) -> bool {
            false
        }
        fn attr(&self, name: &str) -> Option<&str> {
            self.doc.nodes[self.i]
                .3
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| *v)
        }
        fn is_empty(&self) -> bool {
            !self.doc.nodes.iter().any(|n| n.2 == self.i)
        }
        fn is_root(&self) -> bool {
            self.doc.nodes[self.i].2 == 0
        }
        fn each_child(&self, f: &mut dyn FnMut(Self)) {
            for j in 1..self.doc.nodes.len() {
                if self.doc.nodes[j].2 == self.i {
                    f(DocRef {
                        doc: self.doc,
                        i: j,
                    });
                }
            }
        }
    }

    fn doc() -> Doc<'static> {
        Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "nav", 0, vec![]),
                ("a", "tab router-link-active", 1, vec![("href", "/")]),
                ("a", "tab", 1, vec![("href", "/list")]),
                ("input", "field", 1, vec![("disabled", "true")]),
            ],
        }
    }

    fn refs<'a>(d: &'a Doc) -> Vec<DocRef<'a>> {
        (1..d.nodes.len()).map(|i| DocRef { doc: d, i }).collect()
    }

    #[test]
    fn the_index_hands_back_exactly_what_matching_every_rule_would() {
        let css = concat!(
            ":root { --x: 1px }\n",
            ".app:root { --y: 1px }\n",
            ".a::before { content: \"a\" }\n",
            ".a:hover::after { content: \"h\" }\n",
            "::before { width: 1px }\n",
            ".p > :not([hidden]) ~ :not([hidden]) { margin-left: 1px }\n",
            ".p > * + * { margin-top: 1px }\n",
            ".p > *:first-child { margin-top: 2px }\n",
            "ul > * { padding: 1px }\n",
            "ul > li + li { padding: 2px }\n",
            "#i > * { color: black }\n",
            "#i b { color: gray }\n",
            ".a * { color: red }\n",
            ".app .p > span { color: green }\n",
            "* + span { color: blue }\n",
            "span ~ .a { color: white }\n",
            ":is(.p, ul) > * { margin: 3px }\n",
            ":not(.p) > span { margin: 4px }\n",
            "[hidden] { display: none }\n",
            "* { box-sizing: border-box }\n",
            ".missing > * { margin: 5px }\n",
        );
        let indexed = Engine::compile(css);
        let mut every = Engine::compile(css);
        every.index.enabled = false;
        let d = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "app", 0, vec![]),
                ("div", "p", 1, vec![]),
                ("span", "", 2, vec![]),
                ("span", "", 2, vec![("hidden", "")]),
                ("span", "a", 2, vec![]),
                ("ul", "", 1, vec![]),
                ("li", "", 6, vec![]),
                ("li", "a", 6, vec![]),
                ("div", "", 1, vec![("id", "i")]),
                ("b", "", 9, vec![]),
                ("p", "a", 1, vec![]),
                ("em", "", 11, vec![]),
            ],
        };
        let env = Env::default();
        let selectors = |e: &Engine, n: DocRef<'_>| {
            let mut v: Vec<(u32, String)> = e
                .matched_rules(n, &env)
                .into_iter()
                .map(|r| (r.order, r.selector))
                .collect();
            v.sort();
            v
        };
        let mut matched_somewhere = 0;
        for n in refs(&d) {
            let want = selectors(&every, n);
            matched_somewhere += want.len();
            assert_eq!(selectors(&indexed, n), want, "node {}", n.i);
        }
        assert!(
            matched_somewhere > 30,
            "the sheet exercises the tree ({matched_somewhere} matches)"
        );
    }

    fn cascade_both(css: &str, d: &Doc, env: &Env) -> (Vec<ComputedStates>, Vec<ComputedStates>) {
        let cached = Engine::compile(css);
        let mut plain = Engine::compile(css);
        plain.share = false;
        assert!(
            cached.share,
            "SK_CSS_NO_SHARE is set in the test environment"
        );
        let run = |e: &Engine| {
            let root_vars = Rc::new(Vars::default());
            let mut out = vec![ComputedStates::default()];
            for i in 1..d.nodes.len() {
                let p = d.nodes[i].2;
                let (vars, color) = if p == 0 {
                    (root_vars.clone(), None)
                } else {
                    (out[p].vars.clone(), out[p].color)
                };
                let mut diags = Vec::new();
                out.push(e.compute_node(DocRef { doc: d, i }, None, &vars, color, env, &mut diags));
            }
            out
        };
        let (with, without) = (run(&cached), run(&plain));
        for i in 1..d.nodes.len() {
            assert_eq!(
                with[i], without[i],
                "node {i} folds the same with the cache as without"
            );
        }
        (with, without)
    }

    fn shared(s: &[ComputedStates], a: usize, b: usize) -> bool {
        Rc::ptr_eq(&s[a].base, &s[b].base)
    }

    #[test]
    fn the_cache_folds_once_for_cousins() {
        let css = ".row { padding: 4px } .label { color: #ff0000; opacity: 0.5 } \
                   .meta { --gap: 3px } .meta > .t { margin-left: var(--gap); border-color: currentColor }";
        let d = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "list", 0, vec![]),
                ("div", "row", 1, vec![]),
                ("span", "label", 2, vec![]),
                ("div", "meta", 2, vec![]),
                ("span", "t", 4, vec![]),
                ("div", "row", 1, vec![]),
                ("span", "label", 6, vec![]),
                ("div", "meta", 6, vec![]),
                ("span", "t", 8, vec![]),
            ],
        };
        let (s, _) = cascade_both(css, &d, &Env::default());
        for (a, b) in [(2, 6), (3, 7), (4, 8), (5, 9)] {
            assert!(shared(&s, a, b), "node {b} takes node {a}'s fold");
        }
        assert_eq!(s[9].base.margin.left, Some(gpui::px(3.0).into()));
    }

    #[test]
    fn the_cache_keeps_apart_what_a_selector_tells_apart() {
        type Nodes = Vec<(
            &'static str,
            &'static str,
            usize,
            Vec<(&'static str, &'static str)>,
        )>;
        let pair =
            |a: Vec<(&'static str, &'static str)>, b: Vec<(&'static str, &'static str)>| -> Nodes {
                vec![
                    ("", "", 0, vec![]),
                    ("div", "list", 0, vec![]),
                    ("div", "i", 1, a),
                    ("div", "i", 1, b),
                ]
            };
        let cases: Vec<(&str, &str, Nodes)> = vec![
            (
                "position",
                ".i:first-child { opacity: 0.5 }",
                pair(vec![], vec![]),
            ),
            (
                "nth-child",
                ".i:nth-child(2n) { opacity: 0.5 }",
                pair(vec![], vec![]),
            ),
            (
                "attribute",
                ".i[data-state=open] { opacity: 0.5 }",
                pair(vec![("data-state", "open")], vec![]),
            ),
            (
                "attribute presence",
                ".i:not([hidden]) { opacity: 0.5 }",
                pair(vec![], vec![("hidden", "")]),
            ),
            ("sibling", ".i + .i { opacity: 0.5 }", pair(vec![], vec![])),
            (
                "later sibling",
                ".i ~ .i { opacity: 0.5 }",
                pair(vec![], vec![]),
            ),
            (
                ":has()",
                ".i:has(.badge) { opacity: 0.5 }",
                vec![
                    ("", "", 0, vec![]),
                    ("div", "list", 0, vec![]),
                    ("div", "i", 1, vec![]),
                    ("div", "i", 1, vec![]),
                    ("b", "badge", 3, vec![]),
                ],
            ),
            (
                ":empty",
                ".i:empty { opacity: 0.5 }",
                vec![
                    ("", "", 0, vec![]),
                    ("div", "list", 0, vec![]),
                    ("div", "i", 1, vec![]),
                    ("div", "i", 1, vec![]),
                    ("b", "", 3, vec![]),
                ],
            ),
        ];
        for (what, rule, nodes) in cases {
            let css = format!(".i {{ opacity: 0.9; padding: 2px }} {rule}");
            let d = Doc { nodes };
            let (s, _) = cascade_both(&css, &d, &Env::default());
            assert!(
                !shared(&s, 2, 3),
                "{what}: the second element folds on its own"
            );
            assert_ne!(
                s[2].base.opacity, s[3].base.opacity,
                "{what}: and the two differ"
            );
        }
    }

    #[test]
    fn the_cache_keeps_apart_what_the_parent_hands_down() {
        let css = ".p1 { --w: 10px; color: #ff0000 } .p2 { --w: 20px; color: #0000ff } \
                   .c { width: var(--w); border-color: currentColor }";
        let d = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "list", 0, vec![]),
                ("div", "p1", 1, vec![]),
                ("div", "c", 2, vec![]),
                ("div", "p2", 1, vec![]),
                ("div", "c", 4, vec![]),
                ("div", "p1", 1, vec![]),
                ("div", "c", 6, vec![]),
            ],
        };
        let (s, _) = cascade_both(css, &d, &Env::default());
        assert!(!shared(&s, 3, 5));
        assert_ne!(s[3].base.size.width, s[5].base.size.width);
        assert_ne!(s[3].base.border_color, s[5].base.border_color);
        assert!(shared(&s, 3, 7), "and the same parent inputs again meet");
    }

    #[test]
    fn the_cache_leaves_out_inline_styles_and_group_rules() {
        let css = ".group:hover .c { opacity: 0.5 } .c { padding: 2px } .d { padding: 3px }";
        let d = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "list", 0, vec![]),
                ("div", "group", 1, vec![]),
                ("div", "c", 2, vec![]),
                ("div", "group", 1, vec![]),
                ("div", "c", 4, vec![]),
            ],
        };
        let (s, _) = cascade_both(css, &d, &Env::default());
        assert!(!shared(&s, 3, 5));
        assert_eq!(s[3].group_hover.as_ref().map(|g| g.0), Some(2));
        assert_eq!(s[5].group_hover.as_ref().map(|g| g.0), Some(4));

        let engine = Engine::compile(css);
        let inline = parse_inline_style("opacity: 0.25", &mut Vec::new());
        let vars = Rc::new(Vars::default());
        let fold = |i: usize| {
            engine.compute_node(
                DocRef { doc: &d, i },
                Some(&inline),
                &vars,
                None,
                &Env::default(),
                &mut Vec::new(),
            )
        };
        let doc_d = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "d", 0, vec![]),
                ("div", "d", 0, vec![]),
            ],
        };
        let (a, b) = (
            engine.compute_node(
                DocRef { doc: &doc_d, i: 1 },
                Some(&inline),
                &vars,
                None,
                &Env::default(),
                &mut Vec::new(),
            ),
            engine.compute_node(
                DocRef { doc: &doc_d, i: 2 },
                Some(&inline),
                &vars,
                None,
                &Env::default(),
                &mut Vec::new(),
            ),
        );
        assert!(
            !Rc::ptr_eq(&a.base, &b.base),
            "an inline style folds on its own"
        );
        assert_eq!(a, b);
        assert_eq!(fold(3).base.opacity, Some(0.25));
    }

    #[test]
    fn the_cache_does_not_outlive_what_the_fold_read() {
        let node = |class| Node {
            tag: "div",
            class,
            attrs: &[],
        };
        let vars = Rc::new(Vars::default());
        let fold = |e: &Engine, class, env: &Env| {
            e.compute_node(node(class), None, &vars, None, env, &mut Vec::new())
        };

        let engine = Engine::compile(".c { height: env(titlebar-area-height, 32px) }");
        let low = fold(&engine, "c", &titlebar_env(0.0, 0.0, 940.0, 36.0));
        let high = fold(&engine, "c", &titlebar_env(0.0, 0.0, 940.0, 48.0));
        assert_eq!(low.base.size.height, Some(gpui::px(36.0).into()));
        assert_eq!(high.base.size.height, Some(gpui::px(48.0).into()));

        assert!(set_viewport_basis(1000.0, 800.0) || viewport_basis() == (1000.0, 800.0));
        let mut engine = Engine::compile(".c { width: 50vw }");
        assert_eq!(
            fold(&engine, "c", &Env::default()).base.size.width,
            Some(gpui::px(500.0).into())
        );
        assert!(set_viewport_basis(1200.0, 600.0));
        assert!(engine.rebase_viewport());
        assert_eq!(
            fold(&engine, "c", &Env::default()).base.size.width,
            Some(gpui::px(600.0).into())
        );
        set_viewport_basis(INITIAL_VIEWPORT_BASIS.0, INITIAL_VIEWPORT_BASIS.1);

        let css = ".c { --w: 2rem; width: var(--w) }";
        let engine = Engine::compile(css);
        let before = fold(&engine, "c", &Env::default());
        let old = rem_basis();
        assert!(set_rem_basis(old + 4.0));
        let after = fold(&engine, "c", &Env::default());
        let mut plain = Engine::compile(css);
        plain.share = false;
        assert_eq!(
            after,
            fold(&plain, "c", &Env::default()),
            "a new rem basis folds again"
        );
        assert_ne!(before.base.size.width, after.base.size.width);
        set_rem_basis(old);
    }

    #[test]
    fn content_none_takes_back_an_earlier_rules_box() {
        let engine = Engine::compile(
            r#".nav::before { content: "|" } .nav::before { content: none }
               .nav::after { content: none } .nav::after { content: "+" }"#,
        );
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        assert!(states[0].before.is_none());
        assert_eq!(
            &*states[0].after.as_ref().expect("an ::after box").content,
            "+"
        );
    }

    #[test]
    fn a_pseudo_element_rule_becomes_its_own_box() {
        let engine = Engine::compile(
            r#".nav::before { content: "|"; width: 2px; background-color: rgb(255 0 0) }"#,
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let nav = &states[0];
        let before = nav.before.as_ref().expect("a ::before box");
        assert_eq!(&*before.content, "|");
        assert_eq!(before.style.size.width, Some(gpui::px(2.0).into()));
        assert!(before.style.background.is_some());
        assert_eq!(nav.base.size.width, None);
        assert_eq!(nav.base.background, None);
        assert!(nav.after.is_none());
    }

    #[test]
    fn a_pseudo_element_without_content_generates_nothing() {
        let engine = Engine::compile(".nav::after { width: 2px }");
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        assert!(states[0].after.is_none(), "no content, no box");
    }

    #[test]
    fn pseudo_boxes_cascade_and_follow_attributes() {
        let engine = Engine::compile(
            r#"a::before { content: "-"; width: 1px }
               a.tab::before { width: 4px }
               a::after { content: "+" }
               a[href="/list"]::after { content: "!" }"#,
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let first = &states[1];
        assert_eq!(
            first.before.as_ref().unwrap().style.size.width,
            Some(gpui::px(4.0).into())
        );
        assert_eq!(&*first.after.as_ref().unwrap().content, "+");
        let second = &states[2];
        assert_eq!(&*second.after.as_ref().unwrap().content, "!");
    }

    #[test]
    fn a_state_qualified_pseudo_element_rule_generates_no_box_at_rest() {
        let engine = Engine::compile(r#".nav:hover::after { content: "x" }"#);
        let d = doc();
        assert!(cascade(&engine, &d, &Env::default())[0].after.is_none());
    }

    #[test]
    fn scoped_generated_boxes_follow_ancestor_hover_after_unwrapping() {
        let engine = Engine::compile(
            r#".card.scoped:hover .poster:where(.scoped)::after {content:""; display:block; height:13px}"#,
        );
        let mut d = doc();
        d.nodes[1].1 = "card scoped";
        d.nodes[2].1 = "poster scoped";
        let r = refs(&d)[1];
        let compute = |hovered| {
            engine.compute(
                CascadeRef(LiveRef {
                    r,
                    hovered,
                    focused: 0,
                    keyboard: false,
                }),
                None,
                &Env::default(),
            )
        };
        let idle = compute(&[]);
        assert!(idle.after.is_none());
        assert!(idle
            .generated_dependencies
            .as_ref()
            .is_some_and(|deps| deps.contains(&(1, Interaction::Hover))));
        assert_eq!(
            compute(&[1]).after.unwrap().style.size.height,
            Some(gpui::px(13.).into())
        );
        assert!(compute(&[]).after.is_none());
    }

    #[test]
    fn generated_boxes_match_live_origin_and_ancestor_states_in_cascade_order() {
        let engine = Engine::compile(
            r#".nav:hover .tab::after { content: "hover"; width: 7px }
            .tab:focus-visible::after { content: "focus" !important }
            .tab::after { width: 2px }"#,
        );
        let d = doc();
        let r = refs(&d)[1];
        let after = |hovered, keyboard| {
            let node = LiveRef {
                r,
                hovered,
                focused: 2,
                keyboard,
            };
            engine.compute(node, None, &Env::default()).after
        };
        assert!(after(&[], false).is_none());
        let hover = after(&[1], false).unwrap();
        assert_eq!(&*hover.content, "hover");
        assert_eq!(hover.style.size.width, Some(gpui::px(7.).into()));
        assert_eq!(&*after(&[1], true).unwrap().content, "focus");
        assert_eq!(&*after(&[], true).unwrap().content, "focus");
    }

    #[test]
    fn date_parts_have_independent_styles() {
        let engine = Engine::compile(
            r#"input::-webkit-calendar-picker-indicator { display:none }
            input::-webkit-datetime-edit { padding:3px }
            input::-webkit-datetime-edit-year-field { color:red }
            input::-webkit-datetime-edit-ampm-field { color:green }"#,
        );
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let parts = states[3].date_parts.as_ref().unwrap();
        let style = |p: DatePart| &parts[p as usize].as_ref().unwrap().base;
        assert_eq!(
            style(DatePart::Indicator).display,
            Some(gpui::Display::None)
        );
        assert_eq!(
            style(DatePart::Edit).padding.left,
            Some(gpui::px(3.).into())
        );
        assert!(style(DatePart::Year).text.color.is_some());
        assert_ne!(
            style(DatePart::AmPm).text.color,
            style(DatePart::Year).text.color
        );
        assert!(parts[DatePart::Day as usize].is_none());
    }

    #[test]
    fn number_fields_can_hide_the_spin_buttons() {
        let engine=Engine::compile("input {appearance:textfield} input::-webkit-inner-spin-button {-webkit-appearance:none}");
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let input = &states[3];
        assert_eq!(input.extras.appearance_textfield, Some(true));
        assert_eq!(
            input
                .inner_spin_button
                .as_ref()
                .unwrap()
                .extras
                .appearance_none,
            Some(true)
        );
    }

    #[test]
    fn control_parts_fold_custom_properties_and_state_styles() {
        let engine = Engine::compile(
            r#"input { --tip: rgb(1 2 3); --fill: 50% }
               input::-webkit-slider-runnable-track {
                 height: 4px; border-radius: 999px;
                 background: linear-gradient(90deg, var(--tip) var(--fill), transparent var(--fill))
               }
               input::-webkit-slider-thumb { width: 11px; height: 11px; background: var(--tip) }
               input:hover::-webkit-slider-thumb { width: 13px }
               input:focus-visible::-webkit-slider-thumb { border: 2px solid red }
               input::-webkit-color-swatch-wrapper { padding: 2px }
               input::-webkit-color-swatch { border: none; border-radius: 6px }"#,
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let input = &states[3];
        let track = input.range_track.as_ref().unwrap();
        assert_eq!(track.base.size.height, Some(gpui::px(4.).into()));
        assert!(!track
            .extras
            .resolve_background_layers(&Default::default())
            .is_empty());
        let thumb = input.range_thumb.as_ref().unwrap();
        assert_eq!(thumb.base.size.width, Some(gpui::px(11.).into()));
        assert!(thumb.base.background.is_some());
        let (hover, _) = thumb.resolve(false, true, false, false, false);
        assert_eq!(hover.size.width, Some(gpui::px(13.).into()));
        assert_eq!(
            hover.size.height, thumb.base.size.height,
            "state retains the base declarations"
        );
        let (focus, _) = thumb.resolve(false, false, true, true, true);
        assert_eq!(focus.border_widths.left, Some(gpui::px(2.).into()));
        assert!(input.color_swatch.is_some());
        assert!(input
            .color_swatch_wrapper
            .as_ref()
            .unwrap()
            .base
            .padding
            .left
            .is_some());
        assert!(
            input.base.size.height.is_none(),
            "parts must not style the input itself"
        );
    }

    #[test]
    fn control_part_important_cascade_reaches_every_state() {
        let engine = Engine::compile(
            "input:hover::-moz-range-thumb { width: 30px } \
             input::-moz-range-thumb { width: 17px !important }",
        );
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let thumb = states[3].range_thumb.as_ref().unwrap();
        assert_eq!(thumb.base.size.width, Some(gpui::px(17.).into()));
        assert_eq!(
            thumb.resolve(false, true, false, false, false).0.size.width,
            thumb.base.size.width
        );
    }

    #[test]
    fn placeholder_folds_into_its_own_refinement() {
        let engine = Engine::compile("input::placeholder { color: rgb(1 2 3) }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let input = &states[3];
        assert!(input.placeholder.as_ref().unwrap().text.color.is_some());
        let ua = cascade(&Engine::compile(""), &d, &Env::default());
        assert_eq!(
            input.base.text.color, ua[3].base.text.color,
            "the input itself is untouched"
        );
    }

    #[test]
    fn editor_parts_fold_per_name_without_touching_the_element() {
        let engine = Engine::compile(
            "input::mark(bold) { font-weight: 700 } \
             input::mark( bold ) { color: rgb(1 2 3) } \
             input::line(h1) { font-size: 2em; padding-left: 4px } \
             input::decoration(kw) { text-decoration: underline } \
             input::mark(a b) { color: red }",
        );
        assert_eq!(engine.diagnostics.len(), 1, "{:?}", engine.diagnostics);
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let input = &states[3];
        let parts = input.editor_parts.as_ref().unwrap();
        assert_eq!(parts.len(), 3);
        let bold = parts
            .iter()
            .find(|p| p.kind == EditorPartKind::Mark && p.name == "bold")
            .unwrap();
        assert!(bold.style.text.font_weight.is_some() && bold.style.text.color.is_some());
        let h1 = parts
            .iter()
            .find(|p| p.kind == EditorPartKind::Line)
            .unwrap();
        assert_eq!(h1.name, "h1");
        assert!(h1.style.text.font_size.is_some() && h1.style.padding.left.is_some());
        let kw = parts
            .iter()
            .find(|p| p.kind == EditorPartKind::Decoration)
            .unwrap();
        assert!(kw.style.text.underline.is_some());
        assert_eq!(input.base.text.font_weight, None);
    }

    #[test]
    fn file_selector_button_folds_into_its_own_refinement() {
        let engine = Engine::compile(
            ".file\\:border-0::file-selector-button { border-width: 0px } \
             input::file-selector-button { background-color: rgb(1 2 3); padding-left: 12px }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = doc();
        let states = cascade(&engine, &d, &Env::default());
        let input = &states[3];
        let button = input
            .file_selector_button
            .as_ref()
            .expect("the rule reaches the input's button");
        assert!(button.background.is_some());
        assert!(button.padding.left.is_some());
        let ua = cascade(&Engine::compile(""), &d, &Env::default());
        assert_eq!(
            input.base.background, ua[3].base.background,
            "the input itself is untouched"
        );
        assert!(
            states[0].file_selector_button.is_none(),
            "only an element a rule matched gets one"
        );
    }

    #[test]
    fn file_selector_button_rules_are_listed_with_their_pseudo() {
        let engine = Engine::compile("input::-webkit-file-upload-button { color: red }");
        assert!(
            engine.diagnostics.is_empty(),
            "the -webkit- spelling is the same pseudo: {:?}",
            engine.diagnostics
        );
        let d = doc();
        let rules = engine.matched_rules(DocRef { doc: &d, i: 4 }, &Env::default());
        let author: Vec<_> = rules.iter().filter(|r| r.specificity > 0).collect();
        assert_eq!(author.len(), 1, "{rules:?}");
        assert_eq!(author[0].pseudo, Some("::file-selector-button"));
    }

    #[test]
    fn lang_uses_the_nearest_attribute_in_rules_and_queries() {
        let d = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("html", "", 0, vec![("lang", "HY-am")]),
                ("p", "", 1, vec![]),
                ("span", "", 2, vec![("lang", "fr")]),
                ("b", "", 3, vec![]),
                ("i", "", 2, vec![("lang", "")]),
                ("b", "", 5, vec![]),
            ],
        };
        let candidates = refs(&d);
        for (selector, expected) in [
            (":root:lang(hy)", vec![0]),
            (":lang(hy)", vec![0, 1]),
            (":root:lang(hy) :lang(en, fr)", vec![2, 3]),
            (r#":lang("")"#, vec![4, 5]),
            (r#":lang("*")"#, vec![0, 1, 2, 3]),
            ("[lang|=HY]", vec![0]),
        ] {
            let result = query_all(selector, &candidates).unwrap();
            assert!(result.warnings.is_empty(), "{:?}", result.warnings);
            assert_eq!(result.matched, expected, "{selector}");
            let engine = audited(selector);
            assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
            for (index, states) in cascade(&engine, &d, &Env::default()).iter().enumerate() {
                assert_eq!(
                    states.base.opacity.is_some(),
                    expected.contains(&index),
                    "{selector} on {index}"
                );
            }
        }
        for invalid in [":lang()", ":lang(en,)", ":lang(*)"] {
            assert!(query_all(invalid, &candidates).is_err(), "{invalid}");
        }
        for selector in [r#"p:has(:lang(""))"#, r#"p:has(:lang(en, "", de))"#] {
            assert!(supports_condition_text(&format!("selector({selector})")));
            let engine = audited(selector);
            assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
            assert_eq!(
                cascade(&engine, &d, &Env::default())[1].base.opacity,
                Some(0.5)
            );
        }
    }

    #[test]
    fn html_and_body_rules_reach_the_document_root() {
        let engine = Engine::compile(
            "html { --fg: rgb(1 2 3) } \
             body { opacity: 0.5 } \
             :root { flex-grow: 3 } \
             html.dark { --fg: rgb(9 9 9) } \
             .tab { color: var(--fg) }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let mut d = doc();
        d.nodes[1] = ("root", "dark", 0, vec![]);
        let states = cascade(&engine, &d, &Env::default());
        let root = &states[0];
        assert_eq!(root.base.opacity, Some(0.5), "a `body` rule matched");
        assert_eq!(root.base.flex_grow, Some(3.0), "a `:root` rule matched");
        assert_eq!(
            root.vars.get("--fg").as_deref(),
            Some("#090909"),
            "the .dark override won"
        );
        let tab = &states[1];
        assert!(
            tab.base.text.color.is_some(),
            "the palette reached a descendant"
        );
    }

    #[test]
    fn a_class_on_the_root_is_matched_by_the_compound_form_not_the_descendant_one() {
        let opacity = |css: &str| {
            let engine = Engine::compile(css);
            assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
            let mut d = doc();
            d.nodes[1] = ("root", "suspended", 0, vec![]);
            cascade(&engine, &d, &Env::default())[0].base.opacity
        };
        let base = "body:not(.oled) { opacity: 0.1 !important } ";
        assert_eq!(
            opacity(&format!(
                "{base}html.suspended body:not(.oled) {{ opacity: 0.5 !important }}"
            )),
            Some(0.1)
        );
        assert_eq!(
            opacity(&format!(
                "{base}html.suspended body:not(.oled), body.suspended:not(.oled) {{ opacity: 0.5 !important }}"
            )),
            Some(0.5)
        );
    }

    #[test]
    fn query_all_uses_the_real_matcher() {
        let d = doc();
        let c = refs(&d);
        assert_eq!(query_all(".tab", &c).unwrap().matched, vec![1, 2]);
        assert_eq!(
            query_all(".tab.router-link-active", &c).unwrap().matched,
            vec![1]
        );
        assert_eq!(query_all(".nav a", &c).unwrap().matched, vec![1, 2]);
        assert_eq!(query_all("input:disabled", &c).unwrap().matched, vec![3]);
        assert_eq!(query_all("[href=\"/list\"]", &c).unwrap().matched, vec![2]);
        assert_eq!(
            query_all("input, .router-link-active", &c).unwrap().matched,
            vec![1, 3]
        );
        assert!(query_all(".nope", &c).unwrap().matched.is_empty());
    }

    #[test]
    fn query_all_refuses_unsupported_selectors_like_the_cascade_does() {
        let d = doc();
        let c = refs(&d);
        assert!(query_all(".nav:has(.tab)", &c).is_err());
        assert!(query_all("a::first-line", &c).is_err());
        assert!(query_all("a::before", &c).is_ok());
        assert!(query_all("a:visited", &c).unwrap().matched.is_empty());
        assert!(query_all(".a { color: red } .b", &c).is_err());
    }

    fn nested_doc() -> Doc<'static> {
        Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "page", 0, vec![]),
                ("div", "nav", 1, vec![]),
                ("a", "tab", 2, vec![]),
                ("div", "inner", 2, vec![]),
                ("a", "tab", 4, vec![]),
            ],
        }
    }

    #[test]
    fn selector_expansion_is_bounded_in_the_matcher_and_checker() {
        use crate::diagnostics::{inspect, Block, Node};
        let css = format!(".box{{{}opacity:.4{}}}", "& & {".repeat(20), "}".repeat(20));
        let engine = Engine::compile(&css);
        assert!(!engine.diagnostics.is_empty());
        let mut nodes = vec![Node::Declaration {
            name: "opacity".into(),
            value: ".4".into(),
            important: false,
            start: 30,
            end: 31,
        }];
        for i in (0..=20).rev() {
            nodes = vec![Node::Rule {
                selector: if i == 0 { ".box" } else { "& &" }.into(),
                nodes,
                start: i,
                end: i + 1,
            }];
        }
        let warnings = inspect(&Block {
            nodes,
            tag: None,
            tailwind: false,
        });
        assert!(warnings.iter().any(|d| d.code == "SK4003" && d.start > 1));
    }

    #[test]
    fn nesting_preserves_selector_positions_specificity_and_declaration_order() {
        let doc = nested_doc();
        for (css, index) in [
            (".tab { & + .inner { opacity:.4 } }", 4),
            (".tab { .inner & { opacity:.4 } }", 5),
            ("a { &.tab { opacity:.4 } }", 3),
            (".page { .nav { > .inner { & > a { opacity:.4 } } } }", 5),
            (".page, #other { .tab { opacity:.4 } } .page .nav .tab { opacity:.8 }", 3),
            (".tab { opacity:.2; & { opacity:.8 } opacity:.4 }", 3),
            (".nav { @layer base { opacity:.4 } }", 2),
            (".nav { @media (width >= 0px) { @supports (display:flex) { > a { opacity:.4 } } } }", 3),
        ] {
            let engine = Engine::compile(css);
            let states = cascade(&engine, &doc, &Env::default());
            assert_eq!(states[index-1].base.opacity, Some(0.4), "{css} {:?}", engine.diagnostics);
        }
        let engine = Engine::compile(".tab { &:hover { opacity:.4 } }");
        assert_eq!(
            cascade(&engine, &doc, &Env::default())[2]
                .hover
                .as_ref()
                .unwrap()
                .opacity,
            Some(0.4)
        );
    }

    #[test]
    fn scope_anchors_a_query_at_the_element_it_was_called_on() {
        let d = nested_doc();
        let all = refs(&d);
        let nav = all[1];
        let under_nav: Vec<DocRef<'_>> = all[2..].to_vec();

        let r = query_all_in(":scope > .tab", &under_nav, Some(nav)).unwrap();
        assert_eq!(r.matched, vec![0], "only the .tab that is a child of .nav");

        let r = query_all_in(":scope .tab", &under_nav, Some(nav)).unwrap();
        assert_eq!(r.matched, vec![0, 2]);

        let r = query_all(":scope > .tab", &under_nav).unwrap();
        assert!(r.matched.is_empty(), "unscoped, `:scope` is the root");
    }

    #[test]
    fn scope_with_no_scoping_root_is_the_document_element() {
        let d = nested_doc();
        let all = refs(&d);
        let nav = all[1];
        assert_eq!(
            query_all_in(":scope", &[nav], Some(nav)).unwrap().matched,
            vec![0]
        );
        assert!(query_all_in(":scope", &[all[2]], Some(nav))
            .unwrap()
            .matched
            .is_empty());
        assert_eq!(query_all(":scope", &all).unwrap().matched, vec![0]);
    }

    #[test]
    fn a_scope_rule_in_a_sheet_styles_the_root() {
        let engine = Engine::compile(":scope { background-color: rgb(1 2 3) }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = themed_doc();
        let states = cascade(&engine, &d, &Env::default());
        assert!(states[0].base.background.is_some(), "the root is styled");
        assert!(
            states[1].base.background.is_none(),
            "and nothing below it is"
        );
    }

    fn themed_doc() -> Doc<'static> {
        Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("root", "", 0, vec![]),
                ("div", "page", 1, vec![]),
                ("button", "btn", 2, vec![]),
            ],
        }
    }

    fn cascade(engine: &Engine, doc: &Doc, env: &Env) -> Vec<ComputedStates> {
        let mut out: Vec<ComputedStates> = Vec::new();
        let mut diagnostics = Vec::new();
        for i in 1..doc.nodes.len() {
            let parent = doc.nodes[i].2;
            let parent_vars = if parent == 0 {
                Rc::new(Vars::default())
            } else {
                out[parent - 1].vars.clone()
            };
            out.push(engine.compute_node(
                DocRef { doc, i },
                None,
                &parent_vars,
                None,
                env,
                &mut diagnostics,
            ));
        }
        out
    }

    #[test]
    fn custom_properties_inherit_down_the_tree_and_substitute() {
        let engine = Engine::compile(":root { --fg: rgb(10 20 30) } .btn { color: var(--fg) }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = themed_doc();
        let states = cascade(&engine, &d, &Env::default());
        assert_eq!(states[0].vars.get("--fg"), Some("#0a141e"));
        assert!(Rc::ptr_eq(&states[0].vars, &states[2].vars));
        assert!(states[2].base.text.color.is_some());
    }

    #[test]
    fn an_svg_paint_resolves_through_var() {
        let engine = Engine::compile(
            ".page { --surface: #06080b } .btn { fill: var(--surface); stroke: rgba(219, 232, 255, 0.17) } \
             button { filter: drop-shadow(0 18px 30px rgba(0, 0, 0, 0.45)) } .page .btn { stroke-width: 1 }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let states = cascade(&engine, &themed_doc(), &Env::default());
        let fill = states[2].extras.fill.expect("fill computed");
        assert_eq!(fill.as_attr(), "rgb(6,8,11)");
        assert_eq!(
            states[2].extras.stroke.expect("stroke computed").as_attr(),
            "rgba(219,232,255,0.169)"
        );
        let filter = states[2].base.vn_filter.as_deref();
        assert_eq!(
            filter_css(filter.expect("drop-shadow computed"), gpui::black()),
            "drop-shadow(rgba(0, 0, 0, 0.451) 0px 18px 30px)"
        );
        let engine = Engine::compile(
            ".btn { filter: drop-shadow(0 1px 2px #000) } .page .btn { filter: none }",
        );
        let states = cascade(&engine, &themed_doc(), &Env::default());
        assert_eq!(states[2].base.vn_filter, Some(Vec::new()));
    }

    #[test]
    fn a_state_rule_does_not_paint_an_svg_at_rest() {
        let engine = Engine::compile(
            ".btn { fill: #f00 } .btn:hover { fill: #00f; stroke-width: 3 } \
             .page:hover .btn { stroke: var(--x, #0f0) }",
        );
        let d = themed_doc();
        let mut diagnostics = Vec::new();
        let vars = Rc::new(Vars::default());
        let btn = engine.compute_node(
            DocRef { doc: &d, i: 3 },
            None,
            &vars,
            None,
            &Env::default(),
            &mut diagnostics,
        );
        assert_eq!(
            btn.extras.fill.map(|p| p.as_attr().into_owned()).as_deref(),
            Some("rgb(255,0,0)")
        );
        assert_eq!(btn.extras.svg_presentation, None);
        assert_eq!(btn.extras.stroke, None);
    }

    #[test]
    fn shading_substitutes_whole_and_partial_color_lists() {
        crate::mapper::effect::tests::with_user_effects();
        let (style, diagnostics) = computed_with_env(
            ".box { --pair: #f00 #0f0; --accent: blue; --shading: grain(.4, var(--pair) rgb(0 0 255 / 50%) var(--accent), 12px, var(--pair)) }",
            &Env::default());
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let effect = style.vn_effect.as_ref().unwrap();
        assert_eq!(&effect.params[..4], &[0.4, 4., 12., 2.]);
        let colors = &effect.palette.as_ref().unwrap().stops;
        assert_eq!(colors[3], [0., 0., 1., 1.]);
        assert_eq!(colors[..2], colors[4..]);
    }

    #[test]
    fn shading_resolves_var_and_env_arguments_before_checking_the_signature() {
        let env = titlebar_env(0., 0., 800., 16.);
        let (style, diagnostics) = computed_with_env(
            ".box { --shading: frost(var(--strength), env(titlebar-area-height, 8px), var(--tint)); \
                    --strength: var(--amount, 40%); --tint: #ff0000 }",
            &env,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let effect = style.vn_effect.as_ref().unwrap();
        assert_eq!(effect.id, gpui::effect_id::FROST);
        assert_eq!(&effect.params[..2], &[0.4, 16.]);
        assert_eq!(&effect.params[4..8], &[1., 0., 0., 1.]);

        let (style, diagnostics) = computed_with_env(
            ".box { --strength: 4px; --shading: frost(var(--strength, 0.4)) }",
            &env,
        );
        assert_eq!(style.vn_effect, Some(gpui::EffectSpec::NONE));
        assert!(
            diagnostics.iter().any(|d| d.contains("must be <number>")),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn inline_shading_reads_a_whole_effect_with_nested_fallbacks() {
        let style = base_with_inline(
            ".box { --panel: glow(env(unknown-inset, var(--radius, 8px)), var(--amount)) }",
            "--shading: var(--panel); --amount: 0.7",
        );
        let effect = style.vn_effect.as_ref().unwrap();
        assert_eq!(effect.id, gpui::effect_id::GLOW);
        assert_eq!(&effect.params[..2], &[8., 0.7]);
    }

    #[test]
    fn a_later_literal_shading_overrides_a_variable_in_the_same_rule() {
        let (style, diagnostics) = computed_with_env(
            ".box { --shading: var(--panel, frost(0.5)); --shading: none }",
            &Env::default(),
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(style.vn_effect, Some(gpui::EffectSpec::NONE));
    }

    #[test]
    fn a_literal_shading_in_a_stronger_rule_beats_a_variable_in_a_weaker_one() {
        for css in [
            "div { --shading: var(--panel, frost(0.5)) } .box { --shading: glow(8px, 0.7) }",
            ".box { --shading: glow(8px, 0.7) } div { --shading: var(--panel, frost(0.5)) }",
        ] {
            let (style, _) = computed_with_env(css, &Env::default());
            assert_eq!(
                style.vn_effect.as_ref().unwrap().id,
                gpui::effect_id::GLOW,
                "{css}"
            );
        }
    }

    #[test]
    fn unresolved_hover_shading_cancels_the_base_effect() {
        let states = states_of(
            ".box { --shading: frost(.4) } .box:hover { --shading: frost(var(--missing)) }",
        );
        let mut live = (*states.base).clone();
        assert!(live.vn_effect.as_ref().unwrap().is_some());
        live.refine(states.hover.as_ref().unwrap());
        assert!(!live.vn_effect.as_ref().unwrap().is_some());
    }

    #[test]
    fn missing_shading_variables_invalidate_the_winning_declaration() {
        for value in ["var(--missing)", "frost(0.5, var(--missing))"] {
            let (style, diagnostics) = computed_with_env(
                &format!("div {{ --shading: frost(0.3) }} .box {{ --shading: {value} }}"),
                &Env::default(),
            );
            assert_eq!(style.vn_effect, Some(gpui::EffectSpec::NONE), "{value}");
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
        }
    }

    #[test]
    fn shading_follows_changes_to_an_inherited_color_and_returns_to_its_fallback() {
        let engine = Engine::compile(
            ".green { --rim: #00ff00 } \
             .btn { --shading: glow(var(--rim, #fff), 12px, 0.8) }",
        );
        let mut doc = themed_doc();
        for (class, color) in [
            ("page", [1., 1., 1., 1.]),
            ("page green", [0., 1., 0., 1.]),
            ("page", [1., 1., 1., 1.]),
        ] {
            doc.nodes[2].1 = class;
            let states = cascade(&engine, &doc, &Env::default());
            assert_eq!(
                &states[2].base.vn_effect.as_ref().unwrap().params[4..8],
                &color
            );
            assert_eq!(states[2].vars.get("--shading"), None);
        }
    }

    #[test]
    fn shading_keyframes_animate_a_palette_against_the_underlying_style() {
        crate::mapper::effect::tests::with_user_effects();
        let engine = Engine::compile(
            r#"
            @keyframes fade { to { --shading: grain(1, var(--pair), 8px, #fff #000); } }
            .box {
                --pair: #00f #fff;
                --shading: grain(0, #f00 #000, 4px, #f00);
                animation: fade 2s linear;
            }
            "#,
        );
        let env = Env::default();
        let states = engine.compute(box_node(), None, &env);
        let now = Instant::now();
        let mut animator = Animator::new();
        animator.on_computed_animations(1, &states, now, &|name| {
            engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
        });
        let overlay = animator
            .overlay(1, &states.base, now + Duration::from_secs(1))
            .unwrap();
        let spec = overlay.vn_effect.unwrap();
        assert_eq!(&spec.params[..4], &[0.5, 2., 6., 2.]);
        let palette = spec.palette.unwrap();
        assert_eq!(palette.stops[0], [0.5, 0., 0.5, 1.]);
        assert_eq!(palette.stops[4], [1.; 4]);
    }

    #[test]
    fn registered_percentage_keyframes_animate_a_shading_argument() {
        let engine = Engine::compile(
            r#"
            @property --strength { syntax: "<percentage>"; inherits: false; initial-value: 0%; }
            @keyframes fade { to { --strength: 100%; } }
            .box { --shading: frost(var(--strength)); animation: fade 2s linear; }
            "#,
        );
        let env = Env::default();
        let states = engine.compute(box_node(), None, &env);
        assert_eq!(states.base.vn_effect.as_ref().unwrap().params[0], 0.);
        let now = Instant::now();
        let mut animator = Animator::new();
        animator.on_computed_animations(1, &states, now, &|name| {
            engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
        });
        let overlay = animator
            .overlay(1, &states.base, now + Duration::from_secs(1))
            .unwrap();
        assert_eq!(overlay.vn_effect.as_ref().unwrap().params[0], 0.5);
    }

    #[test]
    fn a_class_on_an_ancestor_can_redefine_an_inherited_token() {
        let engine = Engine::compile(
            ":root { --bg: #ffffff } .dark { --bg: #000000 } .btn { background-color: var(--bg) }",
        );
        let light = themed_doc();
        let mut dark = themed_doc();
        dark.nodes[2].1 = "page dark";

        let l = cascade(&engine, &light, &Env::default());
        let k = cascade(&engine, &dark, &Env::default());
        assert_eq!(l[2].vars.get("--bg"), Some("#fff"));
        assert_eq!(k[2].vars.get("--bg"), Some("#000"));
        assert_ne!(l[2].base.background, k[2].base.background);
        assert_eq!(k[0].vars.get("--bg"), Some("#fff"));
    }

    #[test]
    fn light_dark_follows_each_elements_used_color_scheme() {
        let engine = Engine::compile(
            ":root { color-scheme: light dark; --edge: light-dark(rgb(1 1 1), rgb(2 2 2)) } \
             .page { color: light-dark(rgb(255 0 0), rgb(0 0 255)); \
                     background-color: var(--edge) } \
             .btn { color-scheme: only light; background-color: var(--edge); \
                    border: 1px solid light-dark(rgb(255 0 0), rgb(0 0 255)) }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = themed_doc();
        let light = cascade(&engine, &d, &env_at(800.0, false, false));
        let dark = cascade(&engine, &d, &env_at(800.0, true, false));
        let red = Some(gpui::Hsla::from(gpui::rgb(0xff0000)));
        let blue = Some(gpui::Hsla::from(gpui::rgb(0x0000ff)));
        assert_eq!(light[1].base.text.color, red);
        assert_eq!(dark[1].base.text.color, blue);
        assert_ne!(light[1].base.background, dark[1].base.background);
        assert_eq!(
            dark[2].base.background, light[2].base.background,
            "a var holding light-dark() resolves where it is used"
        );
        assert_eq!(dark[2].base.border_color, red);

        let unscheme = Engine::compile(".btn { color: light-dark(rgb(255 0 0), rgb(0 0 255)) }");
        assert_eq!(
            cascade(&unscheme, &d, &env_at(800.0, true, false))[2]
                .base
                .text
                .color,
            red,
            "`color-scheme: normal` is light"
        );
    }

    #[test]
    fn media_scoped_redefinitions_reach_the_var_map() {
        let engine = Engine::compile(
            ":root { --bg: #ffffff } \
             @media (prefers-color-scheme: dark) { :root { --bg: #000000 } } \
             .btn { background-color: var(--bg) }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = themed_doc();
        let light = cascade(&engine, &d, &env_at(800.0, false, false));
        let dark = cascade(&engine, &d, &env_at(800.0, true, false));
        assert_eq!(light[0].vars.get("--bg"), Some("#fff"));
        assert_eq!(dark[0].vars.get("--bg"), Some("#000"));
        assert_ne!(light[2].base.background, dark[2].base.background);
    }

    #[test]
    fn custom_property_declarations_obey_the_cascade() {
        let engine = Engine::compile(
            ".btn { --v: a } button.btn { --v: b } .btn { --v: c } \
             .page { --w: 1 } .page { --w: 2 !important } .page { --w: 3 }",
        );
        let d = themed_doc();
        let states = cascade(&engine, &d, &Env::default());
        assert_eq!(states[2].vars.get("--v"), Some("b"));
        assert_eq!(states[1].vars.get("--w"), Some("2"));
    }

    #[test]
    fn an_unresolvable_var_drops_one_declaration_silently() {
        let engine = Engine::compile(".btn { opacity: 0.5; color: var(--nope) }");
        let d = themed_doc();
        let mut diagnostics = Vec::new();
        let s = engine.compute_node(
            DocRef { doc: &d, i: 3 },
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut diagnostics,
        );
        assert_eq!(
            s.base.opacity,
            Some(0.5),
            "the sibling declaration survives"
        );
        let without = Engine::compile(".btn { opacity: 0.5 }").compute_node(
            DocRef { doc: &d, i: 3 },
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut Vec::new(),
        );
        assert_eq!(s.base.text.color, without.base.text.color);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn a_fallback_rescues_an_unset_variable() {
        let engine = Engine::compile(".btn { opacity: var(--nope, 0.25) }");
        let d = themed_doc();
        let s = cascade(&engine, &d, &Env::default());
        assert_eq!(s[2].base.opacity, Some(0.25));
    }

    #[test]
    fn a_reference_cycle_invalidates_the_users() {
        let engine =
            Engine::compile(":root { --a: var(--b); --b: var(--a) } .btn { opacity: var(--a, 1) }");
        let d = themed_doc();
        let mut diagnostics = Vec::new();
        let mut vars = Rc::new(Vars::default());
        let mut opacity = None;
        for i in 1..d.nodes.len() {
            let s = engine.compute_node(
                DocRef { doc: &d, i },
                None,
                &vars,
                None,
                &Env::default(),
                &mut diagnostics,
            );
            vars = s.vars.clone();
            opacity = s.base.opacity;
        }
        assert_eq!(opacity, Some(1.0));
    }

    #[test]
    fn scoped_rules_carry_custom_properties_through_the_normal_matcher() {
        let engine = Engine::compile(".page[data-v-abc] { --v: 1 } .page { --v: 2 }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = themed_doc();
        let s = cascade(&engine, &d, &Env::default());
        assert_eq!(
            s[1].vars.get("--v"),
            Some("2"),
            "the unscoped rule is the only match"
        );
    }

    #[test]
    fn tailwinds_shadow_compound_renders() {
        let engine = Engine::compile(
            ".btn { --tw-shadow: 0 1px 2px 0 rgb(0 0 0 / 0.05); \
                    box-shadow: var(--tw-ring-offset-shadow, 0 0 #0000), \
                                var(--tw-ring-shadow, 0 0 #0000), var(--tw-shadow) }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let d = themed_doc();
        let s = cascade(&engine, &d, &Env::default());
        let shadows = s[2].base.box_shadow.as_ref().expect("box-shadow");
        assert_eq!(shadows.len(), 3, "{shadows:?}");
        assert_eq!(shadows[2].blur_radius, gpui::px(1.0));
    }

    #[test]
    fn the_shadcn_token_shape_resolves_to_a_colour() {
        let engine = Engine::compile(
            ":root { --primary: 240 5.9% 10% } .btn { background-color: hsl(var(--primary)) }",
        );
        let d = themed_doc();
        let s = cascade(&engine, &d, &Env::default());
        assert!(
            matches!(s[2].base.background, Some(gpui::Fill::Color(_))),
            "{:?}",
            s[2].base.background
        );
    }

    #[test]
    fn query_all_ignores_interaction_states_without_a_live_view() {
        let d = doc();
        let c = refs(&d);
        let r = query_all(".tab:hover", &c).unwrap();
        assert_eq!(r.matched, vec![1, 2]);
    }

    #[derive(Clone, Copy)]
    struct LiveRef<'d> {
        r: DocRef<'d>,
        hovered: &'d [usize],
        focused: usize,
        keyboard: bool,
    }

    impl<'d> LiveRef<'d> {
        fn wrap(&self, r: DocRef<'d>) -> Self {
            LiveRef { r, ..*self }
        }
    }

    impl<'d> MatchDom for LiveRef<'d> {
        const LIVE_STATE: bool = true;
        fn interaction(&self, state: Interaction) -> Option<bool> {
            let i = self.r.i;
            let within = || {
                let mut at = self.focused;
                while at != 0 {
                    if at == i {
                        return true;
                    }
                    at = self.r.doc.nodes[at].2;
                }
                false
            };
            Some(match state {
                Interaction::Hover => self.hovered.contains(&i),
                Interaction::Active => false,
                Interaction::Focus => self.focused == i,
                Interaction::FocusVisible => self.focused == i && self.keyboard,
                Interaction::FocusWithin => within(),
                Interaction::Checked | Interaction::Disabled => false,
            })
        }
        fn key(&self) -> u64 {
            self.r.key()
        }
        fn parent(&self) -> Option<Self> {
            self.r.parent().map(|r| self.wrap(r))
        }
        fn prev_sibling(&self) -> Option<Self> {
            self.r.prev_sibling().map(|r| self.wrap(r))
        }
        fn next_sibling(&self) -> Option<Self> {
            self.r.next_sibling().map(|r| self.wrap(r))
        }
        fn has_tag(&self, name: &str) -> bool {
            self.r.has_tag(name)
        }
        fn tag_eq(&self, other: &Self) -> bool {
            self.r.tag_eq(&other.r)
        }
        fn has_class(&self, name: &str) -> bool {
            self.r.has_class(name)
        }
        fn tag_name(&self) -> &str {
            self.r.tag_name()
        }
        fn each_class(&self, f: &mut dyn FnMut(&str)) {
            self.r.each_class(f)
        }
        fn has_scope(&self, name: &str) -> bool {
            self.r.has_scope(name)
        }
        fn attr(&self, name: &str) -> Option<&str> {
            self.r.attr(name)
        }
        fn is_empty(&self) -> bool {
            self.r.is_empty()
        }
        fn is_root(&self) -> bool {
            self.r.is_root()
        }
    }

    #[test]
    #[ignore]
    fn variant_resolve_timing() {
        let mut sheet = String::from(
            r".group:hover .group-hover\:x { opacity:.8 }
               :is(:where(.group):hover .group-hover\:x) { color: red }
               .peer:checked ~ .peer-checked\:x { background: blue }
               .not-hover\:x:not(:hover) { padding: 2px }
               :where(.stack *) { margin-top: 4px }",
        );
        for i in 0..64 {
            sheet.push_str(&format!(":where(.stack-{i} *) {{ padding: {i}px }}"));
        }
        let engine = Engine::compile(&sheet);
        let mut d = doc();
        d.nodes[1].1 = "group stack";
        d.nodes[2] = (
            "input",
            "peer",
            1,
            vec![("type", "checkbox"), (":checked", "")],
        );
        d.nodes[3].1 = "group-hover:x peer-checked:x not-hover:x";
        let target = LiveRef {
            r: DocRef { doc: &d, i: 3 },
            hovered: &[1],
            focused: 0,
            keyboard: false,
        };
        for _ in 0..7 {
            let start = std::time::Instant::now();
            for _ in 0..20000 {
                std::hint::black_box(engine.compute(target, None, &Env::default()));
            }
            eprintln!("variant resolve {:?}", start.elapsed());
        }
    }

    #[test]
    fn interaction_custom_properties_reach_base_descendants_and_svg() {
        let sheet = Engine::compile(
            ".a { --c: red; color: red; background-color: var(--c) } \
             .a:hover { --c: blue; color: blue } .child { color: var(--c) } \
             .end { stop-color: var(--c) } .same:hover { background-color: var(--c) }",
        );
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "a same", 0, vec![]),
                ("div", "child", 1, vec![]),
                ("stop", "", 1, vec![]),
                ("stop", "end", 1, vec![]),
            ],
        };
        let inline = parse_inline_style("stop-color: var(--c)", &mut Vec::new());
        for (hovered, name) in [(&[][..], "red"), (&[1][..], "blue"), (&[][..], "red")] {
            let expected = parse_color(name).unwrap();
            let color = gpui::Hsla::from(gpui::rgb(if hovered.is_empty() {
                0xff0000
            } else {
                0x0000ff
            }));
            let mut states: Vec<ComputedStates> = Vec::new();
            for r in refs(&doc) {
                let parent = states.first().map(|s| s.vars.clone()).unwrap_or_default();
                states.push(sheet.compute_node(
                    LiveRef {
                        r,
                        hovered,
                        focused: 0,
                        keyboard: false,
                    },
                    (r.i == 3).then_some(&inline),
                    &parent,
                    None,
                    &Env::default(),
                    &mut Vec::new(),
                ));
            }
            for state in &states {
                assert_eq!(state.vars.get("--c").and_then(parse_color), Some(expected));
            }
            assert_eq!(states[0].base.background, Some(color.into()));
            assert_eq!(states[1].base.text.color, Some(color));
            for stop in &states[2..] {
                let paint = stop
                    .extras
                    .svg_presentation
                    .as_ref()
                    .unwrap()
                    .iter()
                    .find(|(property, _)| *property == "stop-color")
                    .unwrap();
                assert_eq!(parse_color(&paint.1), Some(expected));
            }
            if !hovered.is_empty() {
                let rung = states[0].hover.as_ref().unwrap();
                assert_eq!(rung.background, Some(color.into()));
                assert_eq!(rung.text.color, Some(color));
            }
        }
    }

    #[test]
    fn interaction_custom_declarations_keep_the_normal_cascade_order() {
        let doc = themed_doc();
        for (sheet, inline, expected) in [
            (
                ".btn:hover { --x: .5 } .btn { --x: .3 !important }",
                "",
                0.3,
            ),
            (".btn:hover { --x: .5 }", "--x: .7", 0.7),
            (".btn:hover { --x: .5 !important }", "--x: .7", 0.5),
            (
                ".btn:hover { --x: .5 !important }",
                "--x: .7 !important",
                0.7,
            ),
            (".btn:hover { --x: .5 } .btn:focus { --x: .8 }", "", 0.8),
        ] {
            let engine = Engine::compile(&format!("{sheet} .btn {{ opacity: var(--x) }}"));
            let inline = parse_inline_style(inline, &mut Vec::new());
            let target = LiveRef {
                r: DocRef { doc: &doc, i: 3 },
                hovered: &[3],
                focused: 3,
                keyboard: true,
            };
            let state = engine.compute_node(
                target,
                Some(&inline),
                &Rc::default(),
                None,
                &Env::default(),
                &mut Vec::new(),
            );
            assert_eq!(state.base.opacity, Some(expected), "{sheet}");
        }
    }

    #[test]
    fn a_custom_declaration_requires_every_interaction_in_its_compound() {
        let doc = themed_doc();
        let engine =
            Engine::compile(".btn { --x: .2; opacity: var(--x) } .btn:hover:focus { --x: .8 }");
        for (hovered, focused, expected) in
            [(&[3][..], 0, 0.2), (&[][..], 3, 0.2), (&[3][..], 3, 0.8)]
        {
            let target = LiveRef {
                r: DocRef { doc: &doc, i: 3 },
                hovered,
                focused,
                keyboard: true,
            };
            let mut diagnostics = Vec::new();
            let state = engine.compute_node(
                target,
                None,
                &Rc::default(),
                None,
                &Env::default(),
                &mut diagnostics,
            );
            assert_eq!(state.base.opacity, Some(expected));
            assert!(
                engine
                    .diagnostics
                    .iter()
                    .chain(&diagnostics)
                    .all(|message| !message.contains("strongest")),
                "{diagnostics:?}"
            );
        }
    }

    /// The tree's view during a cascade: every state rule matches, and live state is read apart.
    #[derive(Clone, Copy)]
    struct CascadeRef<'d>(LiveRef<'d>);

    impl<'d> MatchDom for CascadeRef<'d> {
        const CASCADE_STATE: bool = true;
        fn generated_interaction(&self, state: Interaction) -> bool {
            self.0.interaction(state).unwrap_or(false)
        }
        fn key(&self) -> u64 {
            self.0.key()
        }
        fn parent(&self) -> Option<Self> {
            self.0.parent().map(CascadeRef)
        }
        fn prev_sibling(&self) -> Option<Self> {
            self.0.prev_sibling().map(CascadeRef)
        }
        fn next_sibling(&self) -> Option<Self> {
            self.0.next_sibling().map(CascadeRef)
        }
        fn has_tag(&self, name: &str) -> bool {
            self.0.has_tag(name)
        }
        fn tag_eq(&self, other: &Self) -> bool {
            self.0.tag_eq(&other.0)
        }
        fn has_class(&self, name: &str) -> bool {
            self.0.has_class(name)
        }
        fn tag_name(&self) -> &str {
            self.0.tag_name()
        }
        fn each_class(&self, f: &mut dyn FnMut(&str)) {
            self.0.each_class(f)
        }
        fn has_scope(&self, name: &str) -> bool {
            self.0.has_scope(name)
        }
        fn attr(&self, name: &str) -> Option<&str> {
            self.0.attr(name)
        }
        fn is_empty(&self) -> bool {
            self.0.is_empty()
        }
        fn is_root(&self) -> bool {
            self.0.is_root()
        }
    }

    fn live_state(sheet: &str, hovered: &[usize], focused: usize) -> ComputedStates {
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("label", "", 0, vec![("id", "l")]),
                ("input", "btn", 1, vec![("id", "i"), ("type", "number")]),
            ],
        };
        let engine = Engine::compile(sheet);
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        engine.compute_node(
            CascadeRef(LiveRef {
                r: DocRef { doc: &doc, i: 2 },
                hovered,
                focused,
                keyboard: true,
            }),
            None,
            &Rc::default(),
            None,
            &Env::default(),
            &mut Vec::new(),
        )
    }

    fn ring_width(rung: &Option<Rc<StyleRefinement>>) -> Option<f32> {
        rung.as_ref()
            .and_then(|r| r.vn_outline)
            .map(|o| f32::from(o.width))
    }

    #[test]
    fn state_geometry_includes_group_dimensions_and_preserves_paint_only_hover() {
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "group", 0, vec![]),
                ("div", "row", 1, vec![]),
            ],
        };
        let states = |rule: &str| {
            Engine::compile(rule).compute_node(
                DocRef { doc: &doc, i: 2 },
                None,
                &Rc::default(),
                None,
                &Env::default(),
                &mut Vec::new(),
            )
        };
        for state in ["hover", "active", "focus", "focus-visible", "focus-within"] {
            let sheet = format!(
                ".row {{ height: 24px; flex-shrink: 0 }} .group:{state} .row {{ height: 14% }}"
            );
            assert!(states(&sheet).state_may_change_geometry, "{state}");
        }
        assert!(!states(".row:hover { background: #ffffff14 }").state_may_change_geometry);
    }

    #[test]
    fn a_more_specific_focus_rule_beats_a_focus_visible_rule() {
        let s = live_state(
            ":focus { outline: none } \
             :focus-visible { outline: 2px solid #818cf8; outline-offset: 1px } \
             #l input:focus { outline: none }",
            &[],
            2,
        );
        assert_eq!(ring_width(&s.focus_visible), Some(0.0));
        assert!(
            s.custom_state_dependencies.is_none(),
            "focus-visible implies focus"
        );

        let s = live_state(
            ":focus { outline: none } :focus-visible { outline: 2px solid #818cf8 }",
            &[],
            2,
        );
        assert_eq!(ring_width(&s.focus_visible), Some(2.0));

        let s = live_state(
            ".btn { outline: 2px solid #00f } :focus-visible { outline-color: #f00 } \
             #i:focus { outline: none }",
            &[],
            2,
        );
        assert_eq!(
            ring_width(&s.focus_visible),
            Some(0.0),
            "the shorthand resets the ring"
        );
    }

    #[test]
    fn a_hover_rule_beats_a_less_specific_active_rule_while_hovered() {
        let sheet = ".btn:active { opacity: .2 } .btn.btn:hover { opacity: .9 }";
        let active = |s: &ComputedStates| s.active.as_ref().and_then(|r| r.opacity);
        let s = live_state(sheet, &[2], 0);
        assert_eq!(active(&s), Some(0.9));
        assert_eq!(s.hover.as_ref().and_then(|r| r.opacity), Some(0.9));
        assert!(s
            .custom_state_dependencies
            .as_ref()
            .is_some_and(|d| d.contains(&(2, Interaction::Hover))));
        let s = live_state(sheet, &[], 0);
        assert_eq!(active(&s), Some(0.2), "pressed without hover");
        assert!(s
            .custom_state_dependencies
            .as_ref()
            .is_some_and(|d| d.contains(&(2, Interaction::Hover))));

        let s = live_state(
            ".btn.btn:active { opacity: .2 } .btn:hover { opacity: .9 }",
            &[2],
            0,
        );
        assert_eq!(active(&s), Some(0.2));
        assert!(
            s.custom_state_dependencies.is_none(),
            "no conflict to watch"
        );
    }

    #[test]
    fn important_state_declarations_win_across_rungs() {
        let fv = |s: &ComputedStates| s.focus_visible.as_ref().and_then(|r| r.opacity);
        assert_eq!(
            fv(&live_state(
                ".btn:focus { opacity: .2 !important } #i:focus-visible { opacity: .9 }",
                &[],
                2
            )),
            Some(0.2)
        );
        assert_eq!(
            fv(&live_state(
                "#i:focus { opacity: .2 } .btn:focus-visible { opacity: .9 !important }",
                &[],
                2
            )),
            Some(0.9)
        );
        let s = live_state(
            ".btn:hover { opacity: .5 !important } #i { opacity: .1 }",
            &[2],
            0,
        );
        assert_eq!(s.hover.as_ref().and_then(|r| r.opacity), Some(0.5));
    }

    #[test]
    fn a_state_rule_of_a_box_in_flow_takes_its_fallback() {
        let sheet = ".btn { width: 10px } .btn:hover { width: anchor-size(width, 30px) }";
        let hover = live_state(sheet, &[2], 0).hover.unwrap();
        assert_eq!(hover.size.width, Some(gpui::px(30.).into()));
    }

    #[test]
    fn a_state_rule_moves_an_anchored_box_only_in_its_state() {
        let sheet = ".btn { --to: --b; position: absolute; position-area: bottom; top: anchor(--a bottom) }
            .btn:hover { justify-self: end; align-self: anchor-center; top: anchor(var(--to) bottom) }";
        let read = |hovered: &[usize]| {
            let x = live_state(sheet, hovered, 0).extras;
            let mut names = Vec::new();
            let value = x.anchor.as_ref().and_then(|a| a.value(anchor::Field::Top));
            value
                .unwrap()
                .each_name(&mut |name| names.push(name.to_string()));
            (names, x.justify_self.is_some(), x.align_self.is_some())
        };
        assert_eq!(read(&[]), (vec!["--a".to_string()], false, false));
        assert_eq!(read(&[2]), (vec!["--b".to_string()], true, true));
    }

    #[test]
    fn a_more_specific_base_rule_beats_a_state_rule() {
        let s = live_state(".btn:hover { opacity: .5 } #i { opacity: .1 }", &[2], 0);
        assert_eq!(s.base.opacity, Some(0.1));
        assert_eq!(s.hover.as_ref().and_then(|r| r.opacity), Some(0.1));
    }

    #[test]
    fn a_rule_naming_several_states_waits_for_all_of_them() {
        let sheet = ".btn:hover:focus { opacity: .8 } .btn:focus { opacity: .3 }";
        let opacity = |rung: &Option<Rc<StyleRefinement>>| rung.as_ref().and_then(|r| r.opacity);
        let both = live_state(sheet, &[2], 2);
        assert_eq!(opacity(&both.focus), Some(0.8));
        let hovered = live_state(sheet, &[2], 0);
        assert_eq!(opacity(&hovered.hover), None);
        assert_eq!(opacity(&hovered.focus), Some(0.3));
        let focused = live_state(sheet, &[], 2);
        assert_eq!(opacity(&focused.focus), Some(0.3));
        for s in [&both, &hovered, &focused] {
            let watched = s
                .custom_state_dependencies
                .as_deref()
                .cloned()
                .unwrap_or_default();
            assert!(watched.contains(&(2, Interaction::Focus)), "{watched:?}");
        }
    }

    #[test]
    fn a_live_view_filters_a_query_by_the_interaction_state() {
        fn live<'d>(
            d: &'d Doc,
            hovered: &'d [usize],
            focused: usize,
            keyboard: bool,
        ) -> Vec<LiveRef<'d>> {
            refs(d)
                .into_iter()
                .map(|r| LiveRef {
                    r,
                    hovered,
                    focused,
                    keyboard,
                })
                .collect()
        }
        fn q(s: &str, c: &[LiveRef<'_>]) -> Result<(Vec<usize>, Vec<String>), String> {
            query_all(s, c).map(|r| (r.matched, r.warnings))
        }
        let d = doc();
        let c = live(&d, &[1, 2], 3, false);
        assert_eq!(q(".tab:hover", &c).unwrap(), (vec![1], vec![]));
        assert_eq!(q(":hover", &c).unwrap().0, vec![0, 1]);
        assert_eq!(q(":focus", &c).unwrap().0, vec![2]);
        assert!(q(":focus-visible", &c).unwrap().0.is_empty());
        assert_eq!(q(":focus-within", &c).unwrap().0, vec![0, 2]);
        assert!(q(":active", &c).unwrap().0.is_empty());
        assert_eq!(q(".tab:not(:hover)", &c).unwrap().0, vec![2]);
        assert_eq!(q(".tab:hover + .tab", &c).unwrap().0, vec![2]);
        assert_eq!(q(".nav:focus-within .tab:focus", &c).unwrap().0, vec![2]);
        assert!(q(".tab:hover:focus", &c).unwrap().0.is_empty());
        let k = live(&d, &[], 3, true);
        assert_eq!(q(":focus-visible", &k).unwrap().0, vec![2]);
        assert!(q(":hover", &k).unwrap().0.is_empty());
    }

    #[test]
    fn has_matches_a_descendant_for_real() {
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "card", 0, vec![]),
                ("span", "badge", 1, vec![]),
                ("div", "card", 0, vec![]),
            ],
        };
        let engine = Engine::compile(".card:has(.badge) { opacity: 0.5 }");
        assert!(
            engine.diagnostics.is_empty(),
            "no advisory: it renders now — {:?}",
            engine.diagnostics
        );
        let opacity = |i: usize| {
            let mut d = Vec::new();
            engine
                .compute_node(
                    DocRef { doc: &doc, i },
                    None,
                    &Rc::new(Vars::default()),
                    None,
                    &Env::default(),
                    &mut d,
                )
                .base
                .opacity
        };
        assert_eq!(opacity(1), Some(0.5), "the card that HAS a badge");
        assert_eq!(opacity(3), None, "the card that does not");
        assert_eq!(opacity(2), None, "the badge itself is not the subject");
    }

    #[test]
    fn has_with_plus_only_looks_at_the_next_sibling() {
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("label", "label", 0, vec![]),
                ("span", "hint", 0, vec![]),
                ("input", "bad", 0, vec![]),
            ],
        };
        let next = Engine::compile(
            ".label:has(+ .bad) { opacity: 0.5 } .hint:has(+ .bad) { opacity: 0.5 }",
        );
        let later = Engine::compile(".label:has(~ .bad) { opacity: 0.5 }");
        let opacity = |engine: &Engine, i: usize| {
            let mut d = Vec::new();
            engine
                .compute_node(
                    DocRef { doc: &doc, i },
                    None,
                    &Rc::new(Vars::default()),
                    None,
                    &Env::default(),
                    &mut d,
                )
                .base
                .opacity
        };
        assert_eq!(opacity(&next, 1), None, "a hint sits between them");
        assert_eq!(opacity(&next, 2), Some(0.5), "the hint is right before it");
        assert_eq!(opacity(&later, 1), Some(0.5));
    }

    #[test]
    fn has_with_a_child_combinator_does_not_reach_a_grandchild() {
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "card", 0, vec![]),
                ("div", "wrap", 1, vec![]),
                ("span", "badge", 2, vec![]),
            ],
        };
        let direct = Engine::compile(".card:has(> .badge) { opacity: 0.5 }");
        let nested = Engine::compile(".card:has(.badge) { opacity: 0.5 }");
        let opacity = |engine: &Engine| {
            let mut d = Vec::new();
            engine
                .compute_node(
                    DocRef { doc: &doc, i: 1 },
                    None,
                    &Rc::new(Vars::default()),
                    None,
                    &Env::default(),
                    &mut d,
                )
                .base
                .opacity
        };
        assert_eq!(opacity(&direct), None, "the badge is a GRANDchild");
        assert_eq!(opacity(&nested), Some(0.5), "…but it is a descendant");
    }

    #[test]
    fn focus_within_folds_into_its_own_rung() {
        let engine = Engine::compile(".box:focus-within { opacity: 0.5 }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let states = engine.compute(box_node(), None, &Env::default());
        assert_eq!(states.base.opacity, None, "not in the base state");
        assert_eq!(
            states.focus_within.as_ref().and_then(|f| f.opacity),
            Some(0.5)
        );
    }

    #[test]
    fn supports_conditions_are_evaluated_rather_than_dropped() {
        let applies = |css: &str| {
            let engine = Engine::compile(css);
            assert!(
                engine.diagnostics.is_empty(),
                "{css}: {:?}",
                engine.diagnostics
            );
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .opacity
        };
        assert_eq!(
            applies("@supports (display: flex) { .box { opacity: 0.5 } }"),
            Some(0.5),
            "a property sk-css maps"
        );
        assert_eq!(
            applies(
                "@supports (display: grid-lanes) and (fit-tolerance: 5%) { .box { opacity: 0.5 } }"
            ),
            Some(0.5)
        );
        assert_eq!(
            applies("@supports (grid-lanes-direction: across) { .box { opacity: 0.5 } }"),
            None
        );
        assert_eq!(
            applies("@supports (shape-outside: none) { .box { opacity: 0.5 } }"),
            None,
            "a property it does not"
        );
        assert_eq!(
            applies("@supports not (shape-outside: none) { .box { opacity: 0.5 } }"),
            Some(0.5)
        );
        assert_eq!(
            applies(
                "@supports (display: flex) and (shape-outside: none) \
                 { .box { opacity: 0.5 } }"
            ),
            None
        );
        assert_eq!(
            applies(
                "@supports (display: flex) or (shape-outside: none) \
                 { .box { opacity: 0.5 } }"
            ),
            Some(0.5)
        );
        assert_eq!(
            applies("@supports selector(:has(a)) { .box { opacity: 0.5 } }"),
            Some(0.5)
        );
        assert_eq!(
            applies("@supports selector(::first-line) { .box { opacity: 0.5 } }"),
            None
        );
    }

    #[test]
    fn current_color_above_white_keeps_its_light_into_a_mix() {
        let engine = Engine::compile(
            ".mix { color: color(srgb 1.5 1.5 1.5); \
                    border-color: color-mix(in srgb, currentColor 50%, #000000) }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let doc = Doc {
            nodes: vec![("", "", 0, vec![]), ("div", "mix", 0, vec![])],
        };
        let mut d = Vec::new();
        let states = engine.compute_node(
            DocRef { doc: &doc, i: 1 },
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut d,
        );
        assert!(d.is_empty(), "{d:?}");
        let border = gpui::Rgba::from(states.base.border_color.expect("resolved"));
        assert!(
            (border.r - 0.75).abs() < 1e-3,
            "half of 1.5, not of 1: {border:?}"
        );
    }

    #[test]
    fn current_color_inside_a_colour_function_is_the_computed_color() {
        let engine = Engine::compile(
            ".mix { border-color: color-mix(in srgb, currentColor 50%, #0000ff) } \
             .mix { color: #ff0000 } \
             .rel { color: rgb(from currentColor r g b / 50%); \
                    background-color: color-mix(in srgb, currentColor, transparent) } \
             .var { --c: currentColor; box-shadow: 0 0 1px color-mix(in srgb, var(--c), #00ff00), 0 0 0 8px color-mix(in oklab, currentcolor 50%, transparent) } \
             .scroll { overflow: auto; scrollbar-color: color-mix(in srgb, currentColor, white) red }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "mix", 0, vec![]),
                ("div", "rel", 0, vec![]),
                ("div", "var", 0, vec![]),
                ("div", "scroll", 0, vec![]),
            ],
        };
        let green: gpui::Hsla = gpui::rgb(0x00ff00).into();
        let compute = |i: usize| {
            let mut d = Vec::new();
            let states = engine.compute_node(
                DocRef { doc: &doc, i },
                None,
                &Rc::new(Vars::default()),
                Some(green),
                &Env::default(),
                &mut d,
            );
            assert!(d.is_empty(), "{d:?}");
            states
        };
        let rgba = |c: Option<gpui::Hsla>| {
            let c = gpui::Rgba::from(c.expect("resolved"));
            [c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8)
        };

        let shadow = compute(3);
        let half = shadow.base.box_shadow.as_ref().unwrap()[1].resolved_color(|| green);
        assert_eq!(rgba(Some(half)), [0, 255, 0, 128]);
        let mix = compute(1);
        assert_eq!(
            rgba(mix.base.border_color),
            [128, 0, 128, 255],
            "its own red, declared later"
        );

        let rel = compute(2);
        assert_eq!(
            rgba(rel.color),
            [0, 255, 0, 128],
            "`color` reads the parent's"
        );
        let background = match rel.base.background {
            Some(gpui::Fill::Color(bg)) => bg.as_solid(),
            _ => None,
        };
        assert_eq!(rgba(background), [0, 255, 0, 64], "the rest read its own");

        let shadow = compute(3).base.box_shadow.clone().expect("mapped");
        assert_eq!(rgba(Some(shadow[0].color)), [0, 255, 0, 255]);

        let (thumb, _) = compute(4).extras.scrollbar_color.expect("mapped");
        assert_eq!(rgba(Some(thumb)), [128, 255, 128, 255]);
    }

    #[test]
    fn current_color_resolves_against_the_computed_color() {
        let engine = Engine::compile(
            ".parent { color: #ff0000 } .child { border-color: currentColor } \
             .own { color: #0000ff; border-color: currentColor }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "parent", 0, vec![]),
                ("div", "child", 0, vec![]),
                ("div", "own", 0, vec![]),
            ],
        };
        let compute = |i: usize, parent_color: Option<gpui::Hsla>| {
            let mut d = Vec::new();
            let states = engine.compute_node(
                DocRef { doc: &doc, i },
                None,
                &Rc::new(Vars::default()),
                parent_color,
                &Env::default(),
                &mut d,
            );
            assert!(d.is_empty(), "{d:?}");
            states
        };
        let red = compute(1, None).color.expect("declared");
        let inherited = compute(2, Some(red));
        assert_eq!(inherited.base.border_color, Some(red));
        assert_eq!(
            inherited.color,
            Some(red),
            "and it passes the same colour on"
        );
        let own = compute(3, Some(red));
        assert_ne!(own.base.border_color, Some(red));
        assert_eq!(own.base.border_color, own.color);

        // A `::before` icon filled with the text colour.
        let engine = Engine::compile(".icon::before { content: \"\"; background: currentColor }");
        let doc = Doc {
            nodes: vec![("", "", 0, vec![]), ("i", "icon", 0, vec![])],
        };
        let mut d = Vec::new();
        let states = engine.compute_node(
            DocRef { doc: &doc, i: 1 },
            None,
            &Rc::new(Vars::default()),
            Some(red),
            &Env::default(),
            &mut d,
        );
        let before = states.before.as_ref().expect("a ::before box");
        assert_eq!(before.style.background, Some(gpui::Fill::Color(red.into())));
    }

    #[test]
    fn inherited_colors_respect_later_longhands_and_cached_parent_values() {
        let engine = Engine::compile(".nav { border-color:red green blue pink; background:cyan; outline:1px solid purple }
         .tab { color:yellow; background-color:inherit; border-color:inherit; outline: 2px solid; outline-color:inherit }
         .router-link-active { border-left-color: black }
         .tab::after { content:''; background-color:inherit }
         .field { background-color:inherit; background:red; outline-color:inherit; outline:1px solid blue }");
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let mut styles = cascade(&engine, &doc(), &Env::default());
        let parent = styles[0].base.clone();
        for child in &mut styles[1..] {
            resolve_inherited_paint(child, Some(&parent), None);
        }
        let first = &styles[1];
        assert_eq!(first.base.background, parent.background);
        assert!(first.base.background.is_some());
        assert_eq!(
            first.after.as_ref().unwrap().style.background,
            parent.background
        );
        assert_eq!(
            first.base.vn_outline.unwrap().color,
            parent.vn_outline.unwrap().color
        );
        assert_eq!(first.base.vn_outline.unwrap().width, gpui::px(2.));
        assert_eq!(first.base.vn_border_colors.left, Some(Some(gpui::black())));
        assert_eq!(
            first.base.vn_border_colors.bottom,
            parent.vn_border_colors.bottom
        );
        assert_eq!(styles[2].base.vn_border_colors, parent.vn_border_colors);
        assert_ne!(styles[3].base.background, parent.background);
        assert_ne!(
            styles[3].base.vn_outline.unwrap().color,
            parent.vn_outline.unwrap().color
        );
    }

    #[test]
    fn border_radius_inherit_takes_the_parents_radius() {
        use gpui::{AbsoluteLength, DefiniteLength, VnCornerRadius};
        let engine = Engine::compile(
            ".card { border-radius: 16px } \
             .bg { border-radius: inherit } \
             .zone { border-bottom-left-radius: inherit; border-bottom-right-radius: inherit } \
             .body { border-bottom-left-radius: inherit; border-bottom-right-radius: inherit } \
             .pct { border-radius: 50% 4px } \
             .late { border-radius: inherit } .late.flat { border-radius: 2px } \
             .hov { border-radius: inherit } .hov:hover { border-radius: 8px } \
             .ring { border-radius: 10px } .ring::after { content: ''; border-radius: inherit }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let doc = Doc {
            nodes: vec![
                ("", "", 0, vec![]),
                ("div", "card", 0, vec![]),
                ("div", "bg", 1, vec![]),
                ("div", "zone", 1, vec![]),
                ("div", "body", 3, vec![]),
                ("div", "pct", 0, vec![]),
                ("div", "bg", 5, vec![]),
                ("div", "late flat", 1, vec![]),
                ("div", "hov", 1, vec![]),
                ("div", "ring", 0, vec![]),
            ],
        };
        let mut handed: Vec<InheritedRadii> = vec![InheritedRadii::default(); doc.nodes.len()];
        let mut computed = Vec::new();
        for i in 1..doc.nodes.len() {
            let mut d = Vec::new();
            let mut states = engine.compute_node(
                DocRef { doc: &doc, i },
                None,
                &Rc::new(Vars::default()),
                None,
                &Env::default(),
                &mut d,
            );
            assert!(d.is_empty(), "{d:?}");
            let parent = doc.nodes[i].2;
            let parent = if parent == 0 {
                InheritedRadii::default()
            } else {
                handed[parent]
            };
            handed[i] = resolve_inherited_radii(&mut states, parent);
            computed.push(states);
        }
        let px = |v: f32| Some(AbsoluteLength::Pixels(gpui::px(v)));
        let at = |i: usize| &computed[i - 1];

        let bg = &at(2).base;
        assert_eq!(
            [bg.corner_radii.top_left, bg.corner_radii.bottom_right],
            [px(16.), px(16.)]
        );
        assert_eq!(
            bg.vn_corner_radii.top_left,
            Some(None),
            "a length, not a percentage"
        );
        let zone = &at(3).base;
        assert_eq!(zone.corner_radii.bottom_left, px(16.));
        assert_eq!(
            zone.corner_radii.top_left, None,
            "an undeclared corner stays undeclared"
        );
        let body = &at(4).base;
        assert_eq!(
            [
                body.corner_radii.bottom_left,
                body.corner_radii.bottom_right
            ],
            [px(16.), px(16.)]
        );
        let from_pct = &at(6).base;
        assert_eq!(
            from_pct.vn_corner_radii.top_left,
            Some(Some(VnCornerRadius {
                x: DefiniteLength::Fraction(0.5),
                y: DefiniteLength::Fraction(0.5),
            }))
        );
        assert_eq!(from_pct.corner_radii.top_right, px(4.));
        assert_eq!(from_pct.vn_corner_radii.top_right, Some(None));
        assert_eq!(at(7).base.corner_radii.top_left, px(2.));
        let hov = at(8);
        assert_eq!(hov.base.corner_radii.top_left, px(16.));
        assert_eq!(hov.hover.as_ref().unwrap().corner_radii.top_left, px(8.));
        let ring = at(9).after.as_ref().expect("an ::after box");
        assert_eq!(ring.style.corner_radii.bottom_right, px(10.));
        let mut orphan = engine.compute_node(
            DocRef { doc: &doc, i: 2 },
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut Vec::new(),
        );
        resolve_inherited_radii(&mut orphan, InheritedRadii::default());
        assert_eq!(orphan.base.corner_radii.top_left, px(0.));
    }

    #[test]
    fn border_radius_inherit_on_a_state_rule_is_ignored() {
        let engine = Engine::compile(".x:hover { border-radius: inherit }");
        let doc = Doc {
            nodes: vec![("", "", 0, vec![]), ("div", "x", 0, vec![])],
        };
        let mut d = Vec::new();
        let states = engine.compute_node(
            DocRef { doc: &doc, i: 1 },
            None,
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut d,
        );
        assert_eq!(states.extras.radius_inherit, RadiusInherit::default());
    }

    use crate::animator::{AnimEventKind, Animator};
    use std::time::Instant;

    fn animated(css: &str) -> ComputedStates {
        Engine::compile(css).compute(box_node(), None, &Env::default())
    }

    fn opacity(r: &StyleRefinement) -> f32 {
        r.opacity.expect("opacity was not animated")
    }

    const SPIN: &str = "@keyframes spin { from { opacity: 0 } to { opacity: 1 } } \
                        .box { animation: spin 1000ms linear }";

    #[test]
    fn display_resets_and_lane_values_keep_source_order() {
        use gpui::Display::{Flex, GridLanes, None as Hidden};
        for keyword in ["initial", "unset", "revert", "inherit"] {
            for value in [keyword.to_string(), format!("var(--missing, {keyword})")] {
                let state = animated(&format!(".box {{display:inline-flex;display:{value}}}"));
                if matches!(keyword, "initial" | "unset") {
                    assert_eq!(state.base.display, None, "{value}");
                    assert_eq!(state.base.vn_outer_display, None, "{value}");
                } else {
                    assert_eq!(state.base.display, Some(Flex), "{value}");
                    assert_eq!(
                        state.base.vn_outer_display,
                        Some(gpui::VnOuterDisplay::Inline),
                        "{value}"
                    );
                }
            }
        }
        for (first, last, expected) in [
            ("none", "grid-lanes", GridLanes),
            ("grid-lanes", "none", Hidden),
        ] {
            for a in [first.to_string(), format!("var(--missing, {first})")] {
                for b in [last.to_string(), format!("var(--missing, {last})")] {
                    let state = animated(&format!(".box {{display:{a};display:{b}}}"));
                    assert_eq!(state.base.display, Some(expected), "{a} then {b}");
                }
            }
        }
    }

    #[test]
    fn dynamic_positions_and_decoration_color_respect_later_declarations() {
        let state = animated(
            ".box { --n:3; order:calc(var(--n) * -1); order:5; \
             grid-column-start:calc(var(--n) * -1); grid-column:2 / 4; \
             z-index:var(--n); z-index:calc(10 * -1); \
             text-decoration-line:underline; -webkit-text-decoration-color:var(--c, blue); \
             text-decoration-color:red }",
        );
        assert_eq!(state.base.vn_order, Some(5));
        assert_eq!(state.extras.z(), Some(-10));
        use gpui::GridPlacement::Line;
        assert_eq!(
            state.base.grid_location.as_ref().unwrap().column,
            Line(2)..Line(4)
        );
        let red = animated(".box {text-decoration:underline red}");
        assert_eq!(state.base.text.underline, red.base.text.underline);
    }

    #[test]
    fn separate_grid_declarations_only_replace_their_own_lines() {
        use gpui::GridPlacement::{Auto, Line, Span};
        let state = animated(
            ".box {grid-area: 1 / 2 / 3 / 4; --end: 2} \
             .box:hover {opacity:0.5} \
             .box {grid-column-end:calc(var(--end) * -1)} \
             .box {grid-row-start:auto} \
             .box:hover {grid-column-start:span 2}",
        );
        let base = state.base.grid_location.as_ref().unwrap();
        assert_eq!(base.column, Line(2)..Line(-2));
        assert_eq!(base.row, Auto..Line(3));
        let hover = state
            .hover
            .as_ref()
            .unwrap()
            .grid_location
            .as_ref()
            .unwrap();
        assert_eq!(hover.column, Span(2)..Line(-2));
        assert_eq!(hover.row, base.row);
    }

    #[test]
    fn background_gradients_cascade_in_declaration_order() {
        let layers = |decl: &str| {
            animated(&format!(
                ".box{{--img:linear-gradient(black,white);{decl}}}"
            ))
            .extras
            .resolve_background_layers(&Default::default())
        };
        let var = "background-image:var(--img)";
        for literal in [
            "background-image:linear-gradient(in oklch,red,blue)",
            "background-image:linear-gradient(red,blue)",
            "background:linear-gradient(red,blue)",
        ] {
            assert_ne!(layers(literal), layers(var));
            assert_eq!(layers(&format!("{var};{literal}")), layers(literal));
            assert_eq!(layers(&format!("{literal};{var}")), layers(var));
        }
    }

    #[test]
    fn background_reset_clears_the_fill_and_gradient() {
        let cs=animated(".box{background:red;background-image:linear-gradient(in srgb,red,blue);background:initial}");
        assert!(cs.base.background.is_none());
        assert!(cs
            .extras
            .resolve_background_layers(&Default::default())
            .is_empty());
    }

    #[test]
    fn em_in_a_range_is_the_font_size_of_the_element() {
        let animations = |css: &str| {
            Engine::compile(&format!(
                ".box {{ font-size: 20px; animation: fade; {css} }}"
            ))
            .compute(box_node(), None, &Env::default())
            .animations
        };
        assert_eq!(
            animations("animation-timeline: view(1em); animation-range: 2em 50%"),
            animations("animation-timeline: view(20px); animation-range: 40px 50%"),
        );
        for earlier in ["20% 80%", "1em 80%"] {
            assert_eq!(
                animations(&format!(
                    "animation-range: {earlier}; animation-range: 1em garbage"
                )),
                animations(&format!("animation-range: {earlier}")),
                "an invalid value leaves the one before it"
            );
        }
    }

    #[test]
    fn an_animation_runs_from_the_sheets_keyframes() {
        let engine = Engine::compile(SPIN);
        let cs = engine.compute(box_node(), None, &Env::default());
        assert_eq!(cs.animations.len(), 1);
        assert_eq!(&*cs.animations[0].name, "spin");
        assert_eq!(cs.animations[0].duration, Duration::from_millis(1000));

        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));

        let base = StyleRefinement::default();
        let at = |ms: u64| {
            a.overlay(1, &base, now + Duration::from_millis(ms))
                .unwrap()
        };
        assert!((opacity(&at(0)) - 0.0).abs() < 1e-6);
        assert!((opacity(&at(500)) - 0.5).abs() < 1e-3);
        assert!((opacity(&at(999)) - 1.0).abs() < 1e-2);
    }

    #[test]
    fn backdrop_filter_keyframes_start_from_the_unfiltered_backdrop() {
        let engine = Engine::compile(
            "@keyframes glass { to { backdrop-filter: saturate(180%) blur(12px) } }
             .box { animation: glass 1s linear }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        let half = a
            .overlay(1, &cs.base, now + Duration::from_millis(500))
            .unwrap();
        assert_eq!(
            filter_css(&half.vn_backdrop_filter.unwrap(), gpui::black()),
            "saturate(1.4) blur(6px)"
        );
    }

    #[test]
    fn keyframes_fade_an_effect_in_from_the_unset_value() {
        let engine = Engine::compile(
            "@keyframes appear { to { --shading: glow(10px, 0.5) } } \
             .box { animation: appear 1000ms linear }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        let r = a
            .overlay(
                1,
                &StyleRefinement::default(),
                now + Duration::from_millis(250),
            )
            .unwrap();
        assert_eq!(r.vn_effect.map(|e| e.id), Some(gpui::effect_id::GLOW));
        let fade = r
            .vn_effect_fade
            .expect("the implicit from-keyframe is no effect");
        assert!(!fade.from.is_some());
        assert!((fade.progress - 0.25).abs() < 1e-3);
    }

    #[test]
    fn corner_shape_keyframes_move_the_half_corner() {
        let engine = Engine::compile(
            "@keyframes morph { from { corner-shape: bevel } to { corner-shape: square } } \
             .box { animation: morph 1000ms linear }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        let half = a
            .overlay(
                1,
                &StyleRefinement::default(),
                now + Duration::from_millis(500),
            )
            .unwrap();
        let mid = gpui::CornerShape::BEVEL.interpolate(gpui::CornerShape::SQUARE, 0.5);
        assert_eq!(half.vn_corner_shapes.top_left, Some(mid));
        assert_eq!(half.vn_corner_shapes.bottom_left, Some(mid));
    }

    #[test]
    fn a_100_percent_keyframe_holds_under_fill_forwards() {
        let engine = Engine::compile(
            ".box { animation: pulse 80ms linear 1 forwards }              @keyframes pulse { to { opacity: 0.2 } }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));

        let base = StyleRefinement::default();
        let at = |ms: u64| {
            opacity(
                &a.overlay(1, &base, now + Duration::from_millis(ms))
                    .unwrap(),
            )
        };
        assert!((at(0) - 1.0).abs() < 1e-6);
        assert!((at(40) - 0.6).abs() < 1e-3);
        assert!(
            (at(200) - 0.2).abs() < 1e-6,
            "forwards holds the 100 % keyframe"
        );
        assert!((at(5000) - 0.2).abs() < 1e-6, "…and keeps holding it");
    }

    #[test]
    fn fill_mode_decides_what_the_ends_paint() {
        let engine = Engine::compile(SPIN);
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        let base = StyleRefinement::default();
        assert!(a
            .overlay(1, &base, now + Duration::from_millis(2000))
            .is_none());

        let forwards = Engine::compile(
            "@keyframes spin { from { opacity: 0 } to { opacity: 1 } } \
             .box { animation: spin 1000ms linear forwards }",
        );
        let cs = forwards.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        a.on_computed_animations(1, &cs, now, &|name| {
            forwards.keyframes(name, &Env::default())
        });
        let held = a
            .overlay(1, &base, now + Duration::from_millis(2000))
            .unwrap();
        assert!((opacity(&held) - 1.0).abs() < 1e-6);

        // `backwards` freezes the START value during the delay; without it the delay paints nothing
        // at all.
        let backwards = Engine::compile(
            "@keyframes spin { from { opacity: 0.25 } to { opacity: 1 } } \
             .box { animation: spin 1000ms linear 500ms backwards }",
        );
        let cs = backwards.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        a.on_computed_animations(1, &cs, now, &|name| {
            backwards.keyframes(name, &Env::default())
        });
        let during_delay = a
            .overlay(1, &base, now + Duration::from_millis(100))
            .unwrap();
        assert!((opacity(&during_delay) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_missing_keyframe_end_is_the_elements_own_value() {
        let engine = Engine::compile(
            "@keyframes fade { to { opacity: 1 } } .box { animation: fade 1000ms linear }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        let mut base = StyleRefinement::default();
        base.opacity = Some(0.2);
        let half = a
            .overlay(1, &base, now + Duration::from_millis(500))
            .unwrap();
        assert!((opacity(&half) - 0.6).abs() < 1e-2, "{:?}", half.opacity);
    }

    #[test]
    fn infinite_animations_keep_the_pump_awake() {
        let engine = Engine::compile(
            "@keyframes pulse { 0%,100% { opacity: 1 } 50% { opacity: 0.5 } } \
             .box { animation: pulse 2s cubic-bezier(0.4,0,0.6,1) infinite }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        assert!(!cs.animations[0].iterations.is_finite());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        assert!(a.any_animation(now + Duration::from_secs(3600)));
        let base = StyleRefinement::default();
        let mid = a
            .overlay(1, &base, now + Duration::from_millis(1000))
            .unwrap();
        assert!((opacity(&mid) - 0.5).abs() < 1e-3);
        let back = a
            .overlay(1, &base, now + Duration::from_millis(1999))
            .unwrap();
        assert!(opacity(&back) > 0.9, "{:?}", back.opacity);
    }

    #[test]
    fn animation_start_and_end_are_reported() {
        let engine = Engine::compile(
            "@keyframes fade { from { opacity: 0 } to { opacity: 1 } } \
             .box { animation: fade 100ms linear 50ms }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));

        a.tick(now + Duration::from_millis(10));
        assert!(a.take_events().is_empty());

        a.tick(now + Duration::from_millis(60));
        let started = a.take_events();
        assert_eq!(started.len(), 1);
        assert_eq!(started[0].kind, AnimEventKind::AnimationStart);
        assert_eq!(started[0].name, "fade");

        a.tick(now + Duration::from_millis(500));
        let ended = a.take_events();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].kind, AnimEventKind::AnimationEnd);
        // `elapsedTime` excludes the delay: 100 ms of animation, not 150.
        assert!(
            (ended[0].elapsed - 0.1).abs() < 1e-6,
            "{}",
            ended[0].elapsed
        );

        // Once ended, removing the animation is NOT a cancel — the DOM fires exactly one of
        // `animationend` / `animationcancel`.
        let none = animated(".box { color: red }");
        a.on_computed_animations(1, &none, now + Duration::from_millis(600), &|_| None);
        assert!(a.take_events().is_empty());
    }

    #[test]
    fn removing_a_running_animation_cancels_it() {
        let engine = Engine::compile(SPIN);
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        a.tick(now);
        a.take_events();

        let none = animated(".box { color: red }");
        a.on_computed_animations(1, &none, now + Duration::from_millis(300), &|_| None);
        let events = a.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, AnimEventKind::AnimationCancel);
        assert!((events[0].elapsed - 0.3).abs() < 1e-2);
        assert!(a.is_idle());
    }

    #[test]
    fn reduced_motion_suppresses_animations() {
        let engine = Engine::compile(SPIN);
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        a.set_reduce_motion(true);
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| engine.keyframes(name, &Env::default()));
        assert!(a.is_idle());
        assert!(a.overlay(1, &StyleRefinement::default(), now).is_none());
    }

    #[test]
    fn detached_transitions_cancel_once_with_the_active_time() {
        let state = |n| {
            animated(&format!(
                r#"@property --n{{syntax:"<number>";inherits:false;initial-value:0;}}
            .box{{opacity:{n};--n:{n};transition:opacity 1s linear 100ms, --n 1s linear -100ms}}"#
            ))
        };
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed(1, Some(&state(0)), &state(1), now);
        let events = a.take_events();
        assert_eq!(events.len(), 3);
        assert!(events
            .iter()
            .any(|e| e.name == "opacity" && e.kind == AnimEventKind::TransitionRun));
        a.finish_settled(now + Duration::from_millis(150));
        let events = a.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, AnimEventKind::TransitionStart);
        for _ in 0..2 {
            a.retain_attached(|_| false, now + Duration::from_millis(300));
        }
        let events = a.take_events();
        assert_eq!(events.len(), 2);
        for e in events {
            assert_eq!(e.kind, AnimEventKind::TransitionCancel);
            assert_eq!(e.elapsed, if e.name == "opacity" { 0.2 } else { 0.4 });
        }
    }

    #[test]
    fn registered_transitions_replay_initials_functions_and_mixed_transforms() {
        let state = |x, t: &str| {
            animated(&format!(
                r#"
            @property --x{{syntax:"<length>";inherits:false;initial-value:{x}px}}
            @property --t{{syntax:"<transform-function>";inherits:false;initial-value:translateX(1px)}}
            @function --read-x(){{result:var(--x);}}
            .box{{--t:{t};--alias:--read-x();width:var(--alias);transform:var(--t);transition:all 1s linear}}
        "#
            ))
        };
        let old = state(10, "translateX(20px)");
        let new = state(30, "rotate(90deg)");
        let mut a = Animator::new();
        let now = Instant::now();
        let mid = now + Duration::from_millis(500);
        a.on_computed(1, Some(&old), &new, now);
        assert_eq!(a.animated_variable(1, "--x", mid).as_deref(), Some("20px"));
        assert_eq!(
            a.animated_variable(1, "--alias", mid).as_deref(),
            Some("20px")
        );
        let mixed = a.animated_variable(1, "--t", mid).unwrap();
        assert!(mixed.contains("10px") && mixed.contains("45deg"), "{mixed}");
    }

    #[test]
    fn replay_skips_functions_that_read_no_custom_properties() {
        let state = |n| {
            animated(&format!(
                r#"
            @property --n{{syntax:"<number>";inherits:false;initial-value:0}}
            @function --constant(){{result:12px;}}
            .box{{--n:{n};--fixed:--constant();width:var(--fixed);transition:--n 1s linear}}
        "#
            ))
        };
        let (old, new) = (state(0), state(1));
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed(1, Some(&old), &new, now);
        functions::EVALUATIONS.set(0);
        let mid = now + Duration::from_millis(500);
        assert_eq!(
            a.animated_variable(1, "--fixed", mid).as_deref(),
            Some("12px")
        );
        assert_eq!(a.animated_variable(1, "--n", mid).as_deref(), Some("0.5"));
        assert_eq!(functions::EVALUATIONS.get(), 0);
    }

    #[test]
    fn a_registry_only_change_starts_a_track_without_a_consumer() {
        let state = |n| {
            animated(&format!(
                r#"@property --n{{syntax:"<number>";inherits:false;initial-value:{n}}}.box{{transition:all 1s linear}}"#
            ))
        };
        let (old, new) = (state(0), state(1));
        assert!(new.custom_animation.is_none());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed(1, Some(&old), &new, now);
        assert_eq!(
            a.animated_variable(1, "--n", now + Duration::from_millis(500))
                .as_deref(),
            Some("0.5")
        );
    }

    #[test]
    fn unsupported_registered_transforms_transition_discretely() {
        let state = |x: &str| {
            animated(&format!(
                r#"
            @property --t{{syntax:"<transform-function>";inherits:false;initial-value:rotate(0deg)}}
            .box{{--t:{x};transition:--t 1s linear allow-discrete}}
        "#
            ))
        };
        let mut a = Animator::new();
        let now = Instant::now();
        let (old, new) = (state("rotateX(10deg)"), state("rotateY(20deg)"));
        a.on_computed(1, Some(&old), &new, now);
        for (ms, expected) in [(200, old), (700, new)] {
            assert_eq!(
                a.animated_variable(1, "--t", now + Duration::from_millis(ms))
                    .as_deref(),
                expected.vars.get("--t")
            );
        }
    }

    #[test]
    fn zoom_resets_override_the_earlier_declaration() {
        for value in ["initial", "unset", "revert"] {
            let style = animated(&format!(".box{{zoom:inherit;zoom:2;zoom:{value}}}"));
            assert_eq!(style.extras.zoom, Some(1.));
            assert!(!style.extras.inherit_zoom);
        }
    }

    #[test]
    fn deferred_shorthands_preserve_later_literal_widths() {
        let cs=animated(".box{--c:red;border-color:var(--c);border:1px solid blue;border-width:4px;border-left-width:6px;outline-color:var(--c);outline:2px solid green;outline-width:5px}");
        assert_eq!(cs.base.border_widths.top, Some(gpui::px(4.).into()));
        assert_eq!(cs.base.border_widths.left, Some(gpui::px(6.).into()));
        assert_eq!(
            cs.base.vn_outline.as_ref().unwrap().width,
            gpui::px(5.).into()
        );
    }

    #[test]
    fn a_finished_transition_reports_transitionend() {
        let old = animated(".box { opacity: 0; transition: opacity 200ms linear }");
        let new = animated(".box { opacity: 1; transition: opacity 200ms linear }");
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed(1, Some(&old), &new, now);

        a.finish_settled(now + Duration::from_millis(100));
        let events = a.take_events();
        assert_eq!(
            events
                .iter()
                .map(|e| (e.kind, e.name.as_str(), e.elapsed))
                .collect::<Vec<_>>(),
            [
                (AnimEventKind::TransitionRun, "opacity", 0.),
                (AnimEventKind::TransitionStart, "opacity", 0.)
            ]
        );

        a.finish_settled(now + Duration::from_millis(250));
        let events = a.take_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, AnimEventKind::TransitionEnd);
        assert_eq!(events[0].name, "opacity");
        // `elapsedTime` is the DURATION, not the wall clock since the start.
        assert!((events[0].elapsed - 0.2).abs() < 1e-6);
        assert_eq!(events[0].node, 1);
    }

    #[test]
    fn an_unknown_animation_name_is_not_faked() {
        let cs = animated(".box { animation: nope 1s linear }");
        let mut a = Animator::new();
        a.on_computed_animations(1, &cs, Instant::now(), &|_| None);
        assert!(a.is_idle());
    }

    #[test]
    fn animation_longhands_compile() {
        let engine = Engine::compile(
            "@keyframes spin { to { transform: rotate(360deg) } } \
             .box { animation-name: spin; animation-duration: 1s; \
                    animation-iteration-count: infinite; animation-timing-function: linear }",
        );
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let cs = engine.compute(box_node(), None, &Env::default());
        assert_eq!(cs.animations.len(), 1);
        assert!(!cs.animations[0].iterations.is_finite());
        assert_eq!(cs.animations[0].duration, Duration::from_secs(1));
        assert_eq!(cs.animations[0].easing, crate::Easing::Linear);
        let frames = engine.keyframes("spin", &Env::default()).unwrap();
        assert_eq!(frames.steps.len(), 1);
        assert_eq!(frames.steps[0].offset, 1.0);
    }

    #[test]
    fn media_scoped_keyframes_resolve_per_environment() {
        let engine = Engine::compile(
            "@keyframes slide { to { opacity: 0.25 } }              @media (max-width: 420px) { @keyframes slide { to { opacity: 0.75 } } }",
        );
        let wide = Env {
            viewport_width: 1280.0,
            ..Env::default()
        };
        let narrow = Env {
            viewport_width: 380.0,
            ..Env::default()
        };

        let opacity = |env: &Env| {
            engine
                .keyframes("slide", env)
                .map(|k| k.steps.last().unwrap().style.opacity.unwrap())
        };
        assert_eq!(
            opacity(&wide),
            Some(0.25),
            "the unconditional block, in a wide window"
        );
        assert_eq!(
            opacity(&narrow),
            Some(0.75),
            "the @media block, in a window the query holds in — the SAME sheet, the same name"
        );

        let only_narrow =
            Engine::compile("@media (max-width: 420px) { @keyframes pop { to { opacity: 0.5 } } }");
        assert!(
            only_narrow.keyframes("pop", &narrow).is_some(),
            "declared in the narrow window"
        );
        assert!(
            only_narrow.keyframes("pop", &wide).is_none(),
            "not declared in the wide one"
        );

        let twice = Engine::compile(
            "@keyframes dup { to { opacity: 0.1 } } @keyframes dup { to { opacity: 0.9 } }",
        );
        assert_eq!(
            twice
                .keyframes("dup", &wide)
                .map(|k| k.steps.last().unwrap().style.opacity.unwrap()),
            Some(0.9),
            "a later block with the same name wins, as in CSS"
        );
    }

    const TW_ANIMATE: &str = "@keyframes enter { from { \
            opacity: var(--tw-enter-opacity, 1); \
            transform: translate3d(var(--tw-enter-translate-x, 0), var(--tw-enter-translate-y, 0), 0) \
                       scale3d(var(--tw-enter-scale, 1), var(--tw-enter-scale, 1), var(--tw-enter-scale, 1)) } } \
        .box { animation-name: enter; animation-duration: 200ms; animation-timing-function: linear; \
               --tw-enter-opacity: 0; --tw-enter-scale: 0.95 }";

    #[test]
    fn a_var_composed_keyframe_resolves_against_the_animating_element() {
        let engine = Engine::compile(TW_ANIMATE);
        let raw = engine
            .keyframes("enter", &Env::default())
            .expect("@keyframes enter");
        assert_eq!(raw.steps.len(), 1, "the `from` step is kept, unresolved");
        assert!(raw.dynamic, "and it is flagged as needing per-element work");

        let cs = engine.compute(box_node(), None, &Env::default());
        assert_eq!(cs.vars.get("--tw-enter-opacity"), Some("0"));
        let mut diagnostics = Vec::new();
        let frames = engine
            .keyframes_for("enter", &cs.vars, &Env::default(), &mut diagnostics)
            .expect("resolved");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let from = &frames.steps[0].style;
        assert_eq!(
            from.opacity,
            Some(0.0),
            "var(--tw-enter-opacity) substituted"
        );
        let t = from.vn_transform.expect("scale3d reached the refinement");
        assert!((t.scale.0 - 0.95).abs() < 1e-6, "{:?}", t.scale);
        assert!((t.scale.1 - 0.95).abs() < 1e-6, "{:?}", t.scale);

        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| {
            engine.keyframes_for(name, &cs.vars, &Env::default(), &mut Vec::new())
        });
        let base = StyleRefinement::default();
        let at = |ms: u64| {
            a.overlay(1, &base, now + Duration::from_millis(ms))
                .unwrap()
        };
        assert!((opacity(&at(0)) - 0.0).abs() < 1e-6);
        assert!(
            (opacity(&at(100)) - 0.5).abs() < 1e-2,
            "halfway through the fade"
        );
        let half = at(100).vn_transform.expect("the zoom is interpolated too");
        assert!((half.scale.0 - 0.975).abs() < 1e-2, "{:?}", half.scale);
    }

    #[test]
    fn a_class_transform_origin_holds_under_an_inline_or_animated_transform() {
        let corner = (
            gpui::TransformLength::Fraction(0.0),
            gpui::TransformLength::Fraction(0.0),
        );
        let origin = |layers: &[&StyleRefinement]| {
            let mut style = gpui::Style::default();
            for layer in layers {
                style.refine(layer);
            }
            style.transform_origin()
        };

        let engine = Engine::compile(".box { transform-origin: left top }");
        let inline = parse_inline_style("transform: scale(2)", &mut Vec::new());
        let states = engine.compute_node(
            box_node(),
            Some(&inline),
            &Rc::new(Vars::default()),
            None,
            &Env::default(),
            &mut Vec::new(),
        );
        assert!(states.base.vn_transform.is_some());
        assert_eq!(origin(&[&states.base]), corner);

        let engine = Engine::compile(
            "@keyframes grow { from { transform: scale(1) } to { transform: scale(2) } } \
             .box { transform-origin: left top; animation: grow 1s linear }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| {
            engine.keyframes_for(name, &cs.vars, &Env::default(), &mut Vec::new())
        });
        let overlay = a
            .overlay(1, &cs.base, now + Duration::from_millis(500))
            .expect("animating");
        assert!(overlay.vn_transform.is_some());
        assert_eq!(origin(&[&cs.base, &overlay]), corner);

        let engine =
            Engine::compile(".box { transform: rotate(10deg) } .box { transform-origin: right }");
        let cs = engine.compute(box_node(), None, &Env::default());
        assert!(cs.base.vn_transform.is_some_and(|t| t.rotate != 0.0));
        assert_eq!(origin(&[&cs.base]).0, gpui::TransformLength::Fraction(1.0));
    }

    #[test]
    fn two_elements_resolve_the_same_keyframes_differently() {
        let engine = Engine::compile(
            "@keyframes enter { from { opacity: var(--tw-enter-opacity, 1) } } \
             .box { animation: enter 200ms linear; --tw-enter-opacity: 0 } \
             .half { --tw-enter-opacity: 0.5 }",
        );
        let env = Env::default();
        let faint = engine.compute(box_node(), None, &env);
        let half = engine.compute(
            Node {
                tag: "div",
                class: "box half",
                attrs: &[],
            },
            None,
            &env,
        );
        let mut d = Vec::new();
        let a = engine
            .keyframes_for("enter", &faint.vars, &env, &mut d)
            .unwrap();
        let b = engine
            .keyframes_for("enter", &half.vars, &env, &mut d)
            .unwrap();
        assert_eq!(a.steps[0].style.opacity, Some(0.0));
        assert_eq!(b.steps[0].style.opacity, Some(0.5));
        assert!(d.is_empty(), "{d:?}");
    }

    #[test]
    fn an_unresolvable_keyframe_declaration_drops_only_itself() {
        let engine = Engine::compile(
            "@keyframes enter { from { opacity: var(--missing); width: 10px } } \
             .box { animation: enter 200ms linear }",
        );
        let env = Env::default();
        let cs = engine.compute(box_node(), None, &env);
        let mut d = Vec::new();
        let frames = engine
            .keyframes_for("enter", &cs.vars, &env, &mut d)
            .unwrap();
        assert_eq!(frames.steps[0].style.opacity, None);
        assert!(
            frames.steps[0].style.size.width.is_some(),
            "the sibling survives"
        );
        assert!(
            d.is_empty(),
            "an unset var() is silent — a browser drops it too"
        );
    }

    #[test]
    fn the_shadcn_dialog_enter_slides_as_well_as_zooms() {
        let engine = Engine::compile(
            "@keyframes enter { from { \
                opacity: var(--tw-enter-opacity, 1); \
                transform: translate3d(var(--tw-enter-translate-x, 0), var(--tw-enter-translate-y, 0), 0) \
                           scale3d(var(--tw-enter-scale, 1), var(--tw-enter-scale, 1), var(--tw-enter-scale, 1)) \
                           rotate(var(--tw-enter-rotate, 0)) } } \
             .animate-in { animation: enter 200ms linear; \
                    --tw-enter-opacity: initial; --tw-enter-scale: initial; \
                    --tw-enter-rotate: initial; --tw-enter-translate-x: initial; \
                    --tw-enter-translate-y: initial } \
             .fade-in-0 { --tw-enter-opacity: 0 } .zoom-in-95 { --tw-enter-scale: 0.95 } \
             .box { transform: translate(-50%, -50%) }",
        );
        let env = Env::default();
        let node = Node {
            tag: "div",
            class: "box animate-in fade-in-0 zoom-in-95",
            attrs: &[],
        };
        let cs = engine.compute(node, None, &env);
        let mut d = Vec::new();
        let frames = engine
            .keyframes_for("enter", &cs.vars, &env, &mut d)
            .unwrap();
        assert!(
            d.is_empty(),
            "`rotate(0)` and the rest must all parse: {d:?}"
        );
        let start = frames.steps[0]
            .style
            .vn_transform
            .expect("the keyframe's transform");
        assert_eq!(start.translate.0, gpui::TransformLength::Pixels(0.0));
        assert!((start.scale.0 - 0.95).abs() < 1e-6, "{:?}", start.scale);
        assert_eq!(frames.steps[0].style.opacity, Some(0.0));

        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed_animations(1, &cs, now, &|name| {
            engine.keyframes_for(name, &cs.vars, &env, &mut Vec::new())
        });
        a.tick(now);
        let half = a
            .overlay(1, &cs.base, now + Duration::from_millis(100))
            .unwrap()
            .vn_transform
            .expect("an interpolated transform");
        assert_eq!(half.translate.0, gpui::TransformLength::Fraction(-0.25));
        assert_eq!(half.translate.1, gpui::TransformLength::Fraction(-0.25));
        assert!((half.scale.0 - 0.975).abs() < 1e-4, "{:?}", half.scale);
    }

    #[test]
    fn a_longhand_patch_loses_to_a_more_specific_rule_that_declares_the_list() {
        let engine = Engine::compile(
            "@keyframes enter { from { opacity: 0 } } \
             .duration-200 { animation-duration: 200ms } \
             .animate-in[data-state=open] { animation-name: enter; animation-duration: 150ms }",
        );
        let node = Node {
            tag: "div",
            class: "duration-200 animate-in",
            attrs: &[("data-state", "open")],
        };
        let cs = engine.compute(node, None, &Env::default());
        assert_eq!(cs.animations.len(), 1);
        assert_eq!(cs.animations[0].duration, Duration::from_millis(150));

        let engine = Engine::compile(
            "@keyframes enter { from { opacity: 0 } } \
             .animate-in { animation-name: enter; animation-duration: 150ms } \
             .duration-200[data-state=open] { animation-duration: 200ms }",
        );
        let cs = engine.compute(node, None, &Env::default());
        assert_eq!(cs.animations[0].duration, Duration::from_millis(200));
    }

    #[test]
    fn animation_name_does_not_reset_separately_cascaded_component_lists() {
        let engine = Engine::compile(
            "@keyframes slide { from { transform: translateY(100%) } to { transform: translateY(0) } } \
             [data-drawer] { animation-duration: 500ms; animation-timing-function: linear; animation-delay: 20ms } \
             [data-drawer][data-state=open] { animation-name: slide }",
        );
        let node = Node {
            tag: "div",
            class: "",
            attrs: &[("data-drawer", ""), ("data-state", "open")],
        };
        let computed = engine.compute(node, None, &Env::default());
        assert_eq!(computed.animations[0].duration, Duration::from_millis(500));
        assert_eq!(
            computed.animations[0].delay,
            Duration::from_millis(20).into()
        );
        assert_eq!(computed.animations[0].easing, Easing::Linear);
    }

    #[test]
    fn animation_component_lists_cycle_after_names_and_inline_longhands_cascade() {
        let engine = Engine::compile(
            ".box { animation-duration: 100ms, 250ms; animation-iteration-count: 2, 3; animation-delay: 30ms } \
             .box.on { animation-name: first, second, third }",
        );
        let node = Node {
            tag: "div",
            class: "box on",
            attrs: &[],
        };
        let computed = engine.compute(node, None, &Env::default());
        assert_eq!(
            computed
                .animations
                .iter()
                .map(|animation| animation.duration)
                .collect::<Vec<_>>(),
            vec![
                Duration::from_millis(100),
                Duration::from_millis(250),
                Duration::from_millis(100)
            ]
        );
        assert_eq!(
            computed
                .animations
                .iter()
                .map(|animation| animation.iterations)
                .collect::<Vec<_>>(),
            vec![2.0, 3.0, 2.0]
        );
        let fold_inline = |source: &str| {
            let inline = parse_inline_style(source, &mut Vec::new());
            engine.compute_node(
                node,
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &Env::default(),
                &mut Vec::new(),
            )
        };
        let computed =
            fold_inline("animation-duration: 400ms, 600ms; animation-fill-mode: forwards");
        assert_eq!(
            computed
                .animations
                .iter()
                .map(|animation| animation.duration)
                .collect::<Vec<_>>(),
            vec![
                Duration::from_millis(400),
                Duration::from_millis(600),
                Duration::from_millis(400)
            ]
        );
        assert!(computed
            .animations
            .iter()
            .all(|animation| animation.fill == FillMode::Forwards
                && animation.delay == Duration::from_millis(30).into()));
        let computed = fold_inline("animation: replacement 75ms ease-in");
        assert_eq!(computed.animations.len(), 1);
        assert_eq!(computed.animations[0].duration, Duration::from_millis(75));
        assert_eq!(computed.animations[0].delay, Delay::ZERO);
        assert_eq!(computed.animations[0].iterations, 1.0);
        assert_eq!(computed.animations[0].easing, Easing::EaseIn);
    }

    #[test]
    fn important_motion_longhands_override_normal_inline_but_preserve_other_components() {
        let engine = Engine::compile(".box { animation: slide 2s ease-in-out; transition: opacity 2s linear } .box { animation-duration: 10ms !important; animation-iteration-count: 1 !important; transition-duration: 12ms !important }");
        let fold = |source: &str| {
            let inline = parse_inline_style(source, &mut Vec::new());
            engine.compute_node(
                box_node(),
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &Env::default(),
                &mut Vec::new(),
            )
        };
        let computed = fold("animation-duration: 500ms; animation-fill-mode: forwards; animation-iteration-count: 3; transition-property: transform, border-radius; transition-duration: 500ms; transition-timing-function: ease-in");
        assert_eq!(computed.animations[0].duration, Duration::from_millis(10));
        assert_eq!(computed.animations[0].iterations, 1.0);
        assert_eq!(computed.animations[0].fill, FillMode::Forwards);
        assert_eq!(computed.transitions.len(), 5);
        assert_eq!(
            computed.transitions[0].property,
            TransitionProperty::Transform
        );
        assert!(computed
            .transitions
            .iter()
            .all(
                |transition| transition.duration == Duration::from_millis(12)
                    && transition.easing == Easing::EaseIn
            ));
        let computed = fold("animation-duration: 500ms; animation-duration: 75ms !important; transition-property: transform; transition-duration: 500ms; transition-duration: 80ms !important");
        assert_eq!(computed.animations[0].duration, Duration::from_millis(75));
        assert_eq!(
            computed.transitions[0].property,
            TransitionProperty::Transform
        );
        assert_eq!(computed.transitions[0].duration, Duration::from_millis(80));
        let legacy = Rc::new(vec![TransitionSpec {
            property: TransitionProperty::Width,
            duration: Duration::from_millis(900),
            delay: Delay::ZERO,
            easing: Easing::Linear,
            allow_discrete: false,
        }]);
        let computed = engine.compute_with(box_node(), None, Some(&legacy), &Env::default());
        assert_eq!(computed.transitions[0].property, TransitionProperty::Width);
        assert_eq!(computed.transitions[0].duration, Duration::from_millis(12));
    }

    #[test]
    fn important_motion_shorthand_resets_normal_inline_components_and_inline_important_wins() {
        let engine = Engine::compile(".box { animation: sheet 10ms linear !important; transition: transform 20ms ease-in !important }");
        let fold = |source: &str| {
            let inline = parse_inline_style(source, &mut Vec::new());
            engine.compute_node(
                box_node(),
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &Env::default(),
                &mut Vec::new(),
            )
        };
        let computed = fold("animation: normal 500ms ease-out; animation-fill-mode: forwards; transition: opacity 500ms linear");
        assert_eq!(&*computed.animations[0].name, "sheet");
        assert_eq!(computed.animations[0].duration, Duration::from_millis(10));
        assert_eq!(computed.animations[0].fill, FillMode::None);
        assert_eq!(
            computed.transitions[0].property,
            TransitionProperty::Transform
        );
        assert_eq!(computed.transitions[0].duration, Duration::from_millis(20));
        let computed = fold("animation: own 75ms ease-out !important; animation-duration: 900ms; transition: opacity 80ms linear !important; transition-duration: 900ms");
        assert_eq!(&*computed.animations[0].name, "own");
        assert_eq!(computed.animations[0].duration, Duration::from_millis(75));
        assert_eq!(
            computed.transitions[0].property,
            TransitionProperty::Opacity
        );
        assert_eq!(computed.transitions[0].duration, Duration::from_millis(80));
    }

    #[test]
    fn an_animations_clock_starts_at_the_first_frame() {
        let engine = Engine::compile(SPIN);
        let cs = engine.compute(box_node(), None, &Env::default());
        let mut a = Animator::new();
        let created = Instant::now();
        a.on_computed_animations(1, &cs, created, &|name| {
            engine.keyframes(name, &Env::default())
        });

        let first_frame = created + Duration::from_millis(300);
        a.tick(first_frame);
        let base = StyleRefinement::default();
        let halfway = first_frame + Duration::from_millis(500);
        assert!(
            (opacity(&a.overlay(1, &base, first_frame).unwrap()) - 0.0).abs() < 1e-6,
            "the first painted frame is the animation's frame 0"
        );
        assert!((opacity(&a.overlay(1, &base, halfway).unwrap()) - 0.5).abs() < 1e-2);
        a.tick(halfway);
        assert!((opacity(&a.overlay(1, &base, halfway).unwrap()) - 0.5).abs() < 1e-2);
    }

    #[test]
    fn scale3d_decomposes_to_the_two_axes_that_exist() {
        let (r, _) =
            computed_with_env(".box { transform: scale3d(0.95, 0.8, 1) }", &Env::default());
        let t = r.vn_transform.expect("a transform");
        assert!((t.scale.0 - 0.95).abs() < 1e-6);
        assert!((t.scale.1 - 0.8).abs() < 1e-6);
    }

    #[test]
    fn a_hover_rung_gives_up_exactly_its_transitioned_properties() {
        let engine = Engine::compile(
            ".box { transition: background-color 200ms linear; background: #000 } \
             .box:hover { background: #fff; padding-left: 8px }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let rung = cs.hover.as_ref().expect("a hover rung");
        assert!(rung.background.is_some());
        assert!(rung.padding.left.is_some());

        let split = crate::strip_transitioned(rung, &cs.transitions).expect("something to strip");
        assert!(split.background.is_none());
        assert!(split.padding.left.is_some());
    }

    #[test]
    fn a_removed_line_stays_transparent_in_a_stripped_rung() {
        let engine = Engine::compile(
            ".box { transition: all 1s } .box:focus { outline: none } \
             .box.box { text-decoration: none }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let rung = cs.focus.as_ref().unwrap();
        let stripped = crate::strip_transitioned(rung, &cs.transitions).unwrap();
        assert!(rung.text.underline.is_some());
        assert_eq!(stripped.text.underline, rung.text.underline);
    }

    #[test]
    fn the_hover_fold_lets_the_more_specific_rule_win() {
        for (sheet, both) in [
            (
                ".group:hover .icon { opacity: 0.5 } .icon:hover { opacity: 0.9 } \
                 .icon { opacity: 0.1 }",
                0.5,
            ),
            (
                ".group:hover .icon { opacity: 0.5 } .icon.icon.icon:hover { opacity: 0.9 }",
                0.9,
            ),
        ] {
            let engine = Engine::compile(sheet);
            let d = group_doc();
            let states = cascade(&engine, &d, &Env::default());
            let icon = &states[2];
            assert!(
                icon.hovered(false, false).is_none(),
                "base state is not a fold"
            );
            assert_eq!(icon.hovered(false, true).unwrap().opacity, Some(0.5));
            assert_eq!(
                icon.hovered(true, true).unwrap().opacity,
                Some(both),
                "{sheet}"
            );
        }
    }

    #[test]
    fn a_hover_flip_interpolates_and_then_holds() {
        use crate::animator::Animator;
        let engine = Engine::compile(
            ".box { transition: opacity 200ms linear; opacity: 0 } .box:hover { opacity: 1 }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let base = (*cs.base).clone();
        let mut a = Animator::new();
        let now = Instant::now();

        let target = cs.hovered(true, false);
        a.on_state(1, &cs, target.as_ref(), now);
        let half = a
            .overlay(1, &base, now + Duration::from_millis(100))
            .unwrap();
        assert!(
            (half.opacity.unwrap() - 0.5).abs() < 1e-2,
            "midway through, not snapped: {:?}",
            half.opacity
        );

        let late = now + Duration::from_millis(400);
        a.finish_settled(late);
        assert!(!a.any_active(late));
        let held = a.overlay(1, &base, late).unwrap();
        assert_eq!(held.opacity, Some(1.0));

        a.on_state(1, &cs, None, late);
        let back = a
            .overlay(1, &base, late + Duration::from_millis(100))
            .unwrap();
        assert!(
            (back.opacity.unwrap() - 0.5).abs() < 1e-2,
            "reverses: {:?}",
            back.opacity
        );
        let done = late + Duration::from_millis(400);
        a.finish_settled(done);
        assert!(!a.holds_state(1));
    }

    #[test]
    fn reduced_motion_snaps_a_state_flip_rather_than_dropping_it() {
        use crate::animator::Animator;
        let engine = Engine::compile(
            ".box { transition: opacity 200ms linear; opacity: 0 } .box:hover { opacity: 1 }",
        );
        let cs = engine.compute(box_node(), None, &Env::default());
        let base = (*cs.base).clone();
        let mut a = Animator::new();
        a.set_reduce_motion(true);
        let now = Instant::now();
        a.on_state(1, &cs, cs.hovered(true, false).as_ref(), now);
        assert!(!a.any_active(now));
        assert_eq!(a.overlay(1, &base, now).unwrap().opacity, Some(1.0));
    }

    #[test]
    fn matched_rules_report_the_cascade_in_its_own_order() {
        set_capture_rule_text(true);
        let engine = Engine::compile(
            r#"@media (min-width: 100px) { .tab { color: #f00 } }
               a { color: #001 }
               .tab { color: #002; padding: 4px }
               .tab:hover { color: #003 }
               .tab::after { content: "x" }"#,
        );
        set_capture_rule_text(false);
        let d = doc();
        let rules = engine.matched_rules(DocRef { doc: &d, i: 2 }, &Env::default());

        let seen: Vec<(&str, &str)> = rules
            .iter()
            .map(|r| (r.selector.as_str(), r.state))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("a", "base"),
                (".tab", "base"),
                (".tab", "base"),
                (".tab:after", "base"),
                (".tab:hover", "hover"),
            ],
            "ascending (specificity, order) — the cascade's own order"
        );
        let keys: Vec<(u32, u32)> = rules.iter().map(|r| (r.specificity, r.order)).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);

        let media: Vec<Option<&str>> = rules.iter().map(|r| r.media.as_deref()).collect();
        assert_eq!(media[1], Some("(width >= 100px)"));
        assert_eq!(media[2], None);
        assert_eq!(rules[3].pseudo, Some("::after"));

        let tab = &rules[2];
        assert_eq!(
            tab.declarations,
            vec![
                ("color".to_string(), "#002".to_string(), false),
                ("padding".to_string(), "4px".to_string(), false),
            ]
        );
    }

    #[test]
    fn border_currentcolor_cascades_per_side_without_overwriting_literal_edges() {
        let engine = Engine::compile(".box { color:#0000ff; border:1px solid currentColor } .box { border-left-color:#ff0000 }");
        let style = engine.compute(box_node(), None, &Env::default());
        assert_eq!(
            style.base.vn_border_colors.top,
            Some(Some(gpui::rgb(0x0000ff).into()))
        );
        assert_eq!(
            style.base.vn_border_colors.left,
            Some(Some(gpui::rgb(0xff0000).into()))
        );
        let engine=Engine::compile(".box { color:#0000ff; border:1px solid #ff0000 } .box { border-left-color:currentColor }");
        let style = engine.compute(box_node(), None, &Env::default());
        assert_eq!(
            style.base.vn_border_colors.top,
            Some(Some(gpui::rgb(0xff0000).into()))
        );
        assert_eq!(
            style.base.vn_border_colors.left,
            Some(Some(gpui::rgb(0x0000ff).into()))
        );
    }

    #[test]
    fn scrollbar_color_uses_theme_variables_and_transparent_track() {
        let engine=Engine::compile(".box { --muted-foreground:240 5% 64%; scrollbar-color:hsl(var(--muted-foreground) / .35) transparent }");
        let style = engine.compute(box_node(), None, &Env::default());
        let (thumb, track) = style
            .extras
            .scrollbar_color
            .expect("theme colour pair is retained");
        assert!((thumb.a - 0.35).abs() < 0.01, "{thumb:?}");
        assert!(track.is_transparent());
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
    }

    fn test_font_metrics() -> impl Drop {
        set_font_source(|| {
            vec![
                "Arial".into(),
                "SK Metric Narrow".into(),
                "SK Metric Wide".into(),
            ]
        });
        set_font_metric_source(|font, size| {
            let ratio = match font.family.as_ref() {
                "SK Metric Narrow" => {
                    if font.weight == gpui::FontWeight::BOLD {
                        0.6
                    } else {
                        0.55
                    }
                }
                "SK Metric Wide" => 0.8,
                _ => return None,
            };
            Some(FontRelativeMetrics {
                zero_advance: ratio * size,
                x_height: 0.4 * size,
            })
        });
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                set_font_metric_source(|_, _| None);
            }
        }
        Reset
    }

    #[test]
    fn character_units_use_the_computed_face_weight_size_and_hover_face() {
        let _metrics = test_font_metrics();
        let engine = Engine::compile(".box { width:1ch; height:2ex; font-family:'SK Metric Narrow'; font-weight:bold; font-size:9px } .box:hover {font-family:'SK Metric Wide'; font-size:12px}");
        let computed = engine.compute(box_node(), None, &Env::default());
        assert_eq!(computed.base.size.width, Some(gpui::px(5.4).into()));
        assert_eq!(
            computed.base.size.height,
            Some(gpui::px(9.0 * 0.4 * 2.0).into())
        );
        assert_eq!(computed.computed_font.weight, gpui::FontWeight::BOLD);
        let hovered = computed.hover.expect("font state retained");
        assert_eq!(hovered.size.width, Some(gpui::px(9.6).into()));
    }

    #[test]
    fn character_units_in_font_size_use_the_parent_face() {
        let _metrics = test_font_metrics();
        let engine = Engine::compile(".box {font-family:'SK Metric Wide';font-size:2ch;width:1ch}");
        let computed = engine.compute_node_with_font(
            box_node(),
            None,
            &Rc::new(Vars::default()),
            None,
            10.0,
            &gpui::font("SK Metric Narrow"),
            &Env::default(),
            &mut Vec::new(),
        );
        assert_eq!(computed.font_size, 11.0);
        assert_eq!(computed.base.size.width, Some(gpui::px(11.0 * 0.8).into()));
    }

    #[test]
    fn normal_line_units_use_the_host_metrics_and_refresh_the_cache() {
        let engine = Engine::compile(
            ".box {height:1lh;font-size:13px;line-height:normal;line-metrics:snapped}",
        );
        let measure = || {
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .size
                .height
        };
        for extra in [3., 5.] {
            set_normal_line_height_source(move |_, size, metrics, _| {
                assert_eq!(metrics, gpui::LineMetrics::Snapped);
                size + extra
            });
            assert_eq!(measure(), Some(gpui::px(13. + extra).into()));
        }
        mapper::clear_normal_line_height_source();
    }

    #[test]
    fn line_units_resolve_in_math_registered_lengths_and_spacing() {
        let cs = animated(
            r#"
            @property --step { syntax:"<length>"; inherits:true; initial-value:0px }
            .box { font-size:12px; line-height:1.5; --step:calc(2lh + 4px);
                   width:var(--step); height:clamp(1lh, 100px, 3rlh);
                   margin-top:max(3px,1rlh); padding-left:min(10px,0.5lh) }
        "#,
        );
        assert_eq!(cs.vars.get("--step"), Some("40px"));
        assert_eq!(cs.base.size.width, Some(gpui::px(40.).into()));
        assert_eq!(cs.base.size.height, Some(gpui::px(54.).into()));
        assert_eq!(cs.base.margin.top, Some(gpui::px(18.).into()));
        assert_eq!(cs.base.padding.left, Some(gpui::px(9.).into()));
    }

    #[test]
    fn keyframe_font_properties_use_the_parent_and_other_lengths_use_the_target() {
        let engine = Engine::compile(
            "@keyframes grow {
                from {font-size:2em;line-height:1lh;width:1em;height:1lh}
                to {font:1lh/2lh serif}
            }
            .box { font-size:20px;line-height:32px;animation:grow 1s linear }",
        );
        let env = Env::default();
        let parent = animated(".box {font-size:10px;line-height:1.5}");
        let cs = engine.compute_node_with_text(
            box_node(),
            None,
            &parent.vars,
            None,
            parent.font_size,
            &parent.computed_font,
            parent.line_basis,
            &env,
            &mut Vec::new(),
        );
        let mut animator = Animator::new();
        animator.on_computed_animations(1, &cs, Instant::now(), &|name| {
            let frames = engine.keyframes_for(name, &cs.vars, &env, &mut Vec::new())?;
            let from = &frames.steps[0].style;
            let to = &frames.steps[1].style;
            assert_eq!(from.text.font_size, Some(gpui::px(20.).into()));
            assert_eq!(from.text.line_height, Some(gpui::px(15.).into()));
            assert_eq!(from.size.width, Some(gpui::px(20.).into()));
            assert_eq!(from.size.height, Some(gpui::px(32.).into()));
            assert_eq!(to.text.font_size, Some(gpui::px(15.).into()));
            assert_eq!(to.text.line_height, Some(gpui::px(30.).into()));
            Some(frames)
        });
        assert!(animator.has_animations(1));
    }

    #[test]
    fn line_units_resolve_before_interpolation() {
        let engine = Engine::compile(
            "@keyframes grow { from { width:1lh } to { width:calc(3rlh + 4px) } }
             .box { line-height:24px; animation:grow 1s linear; height:2lh; transition:height 1s linear }",
        );
        let env = Env::default();
        let cs = engine.compute(box_node(), None, &env);
        let old = animated(".box {line-height:12px; height:2lh}");
        let mut a = Animator::new();
        let now = Instant::now();
        a.on_computed(1, Some(&old), &cs, now);
        a.on_computed_animations(1, &cs, now, &|name| {
            engine.keyframes_for(name, &cs.vars, &env, &mut Vec::new())
        });
        let mid = a
            .overlay(1, &cs.base, now + Duration::from_millis(500))
            .unwrap();
        assert_eq!(mid.size.width, Some(gpui::px(50.).into()));
        assert_eq!(mid.size.height, Some(gpui::px(36.).into()));
    }

    #[test]
    fn line_units_use_the_final_line_height_in_each_state() {
        let state = animated(
            ".box {height:2lh;min-block-size:1lh;max-height:var(--bound); \
             --bound:3lh;--leading:150%;line-height:var(--leading);font-size:12px} \
             .box:hover {line-height:2}",
        );
        assert_eq!(state.base.size.height, Some(gpui::px(36.).into()));
        assert_eq!(state.base.min_size.height, Some(gpui::px(18.).into()));
        assert_eq!(state.base.max_size.height, Some(gpui::px(54.).into()));
        assert_eq!(state.hover.unwrap().size.height, Some(gpui::px(48.).into()));
        let shorthand = animated(".box {font:12px/1.5em serif;block-size:1lh}");
        assert_eq!(shorthand.base.size.height, Some(gpui::px(18.).into()));
    }

    #[test]
    fn line_units_recompute_percentage_leading_and_respect_important_on_hover() {
        let resized = animated(
            ".box {font-size:10px;line-height:150%;height:1lh} .box:hover {font-size:20px}",
        );
        assert_eq!(
            resized.hover.unwrap().size.height,
            Some(gpui::px(30.).into())
        );
        let custom = animated(
            ".box {font-size:10px;--leading:1;line-height:var(--leading);height:1lh} \
             .box:hover {--leading:3}",
        );
        assert_eq!(
            custom.hover.unwrap().size.height,
            Some(gpui::px(30.).into())
        );
        let important = animated(
            ".box {font-size:10px;line-height:2!important} .box:hover {height:1lh;line-height:3}",
        );
        assert_eq!(
            important.hover.unwrap().size.height,
            Some(gpui::px(20.).into())
        );
    }

    #[test]
    fn text_resets_override_earlier_rules_and_preserve_unrelated_features() {
        let state = animated(
            ".box {color:red;line-clamp:3;font-kerning:none;font-variant-numeric:tabular-nums} \
             .box {color:currentColor;-webkit-line-clamp:unset;font-variant-numeric:normal}",
        );
        assert_eq!(state.base.text.color, None);
        assert_eq!(state.base.text.line_clamp, Some(0));
        assert_eq!(&*state.computed_font.features.0, &[("kern".into(), 0)]);
        let parent = animated(
            ".box {color:green;font-feature-settings:'liga' 0;font-variation-settings:'wdth' 90}",
        );
        let child = Engine::compile(
            ".box {color:red;font-feature-settings:'kern' 0;font-variation-settings:'wght' 600} \
             .box {color:currentColor;font-feature-settings:inherit;font-variation-settings:inherit}",
        )
        .compute_node_with_font(
            box_node(), None, &parent.vars, parent.color, 16., &parent.computed_font,
            &Env::default(), &mut Vec::new(),
        );
        assert_eq!(child.color, parent.color);
        assert_eq!(child.base.text.color, parent.color);
        assert_eq!(child.computed_font.features, parent.computed_font.features);
        assert_eq!(
            child.computed_font.variations,
            parent.computed_font.variations
        );
    }

    #[test]
    fn inherited_faces_separate_character_unit_share_cache_entries() {
        let _metrics = test_font_metrics();
        let engine = Engine::compile(".box {width:2ch}");
        let vars = Rc::new(Vars::default());
        let read = |family| {
            engine.compute_node_with_font(
                box_node(),
                None,
                &vars,
                None,
                10.0,
                &gpui::font(family),
                &Env::default(),
                &mut Vec::new(),
            )
        };
        assert_eq!(
            read("SK Metric Narrow").base.size.width,
            Some(gpui::px(11.0).into())
        );
        assert_eq!(
            read("SK Metric Wide").base.size.width,
            Some(gpui::px(16.0).into())
        );
        assert_eq!(
            read("SK Metric Narrow").base.size.width,
            Some(gpui::px(11.0).into())
        );
    }

    #[test]
    fn dynamic_character_units_use_variable_font_family_and_provider_changes_invalidate_cache() {
        let _metrics = test_font_metrics();
        let engine = Engine::compile(".box {--face:'SK Metric Wide'; font-family:var(--face); width:calc(2ch + 1px);font-size:10px}");
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .size
                .width,
            Some(gpui::px(17.0).into())
        );
        set_font_metric_source(|_, size| {
            Some(FontRelativeMetrics {
                zero_advance: size * 0.9,
                x_height: size * 0.5,
            })
        });
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .size
                .width,
            Some(gpui::px(19.0).into())
        );
        set_font_metric_source(|_, _| None);
        assert_eq!(
            engine
                .compute(box_node(), None, &Env::default())
                .base
                .size
                .width,
            Some(gpui::px(11.0).into()),
            "an unavailable glyph retains the CSS half-em fallback"
        );
    }

    #[test]
    fn border_currentcolor_is_resolved_per_state_without_mask_bleed() {
        for (base_color, hover_color) in [("currentColor", "#0000ff"), ("#0000ff", "currentColor")]
        {
            let css=format!(".box {{ color:#ff0000; border:2px solid {base_color} }} .box:hover {{ border-top-color:{hover_color} }}");
            let computed = Engine::compile(&css).compute(box_node(), None, &Env::default());
            let red = gpui::rgb(0xff0000).into();
            let blue = gpui::rgb(0x0000ff).into();
            let base = if base_color == "currentColor" {
                red
            } else {
                blue
            };
            let hover = if hover_color == "currentColor" {
                red
            } else {
                blue
            };
            assert_eq!(
                computed.base.vn_border_colors.top,
                Some(Some(base)),
                "{css}: base top"
            );
            assert_eq!(
                computed.base.vn_border_colors.right,
                Some(Some(base)),
                "{css}: base right"
            );
            assert_eq!(
                computed.hover.as_ref().expect("hover").vn_border_colors.top,
                Some(Some(hover)),
                "{css}: hovered top"
            );
        }
    }

    #[test]
    fn border_currentcolor_resolves_group_and_generated_box_placeholders() {
        let engine=Engine::compile(".icon {color:#ff0000;border:2px solid blue} .group:hover .icon {border-top-color:currentColor} .group:active .icon {border-left-color:currentColor}");
        let document = group_doc();
        let computed = cascade(&engine, &document, &Env::default());
        let icon = &computed[2];
        let red = gpui::rgb(0xff0000).into();
        let blue = gpui::rgb(0x0000ff).into();
        assert_eq!(icon.base.vn_border_colors.top, Some(Some(blue)));
        assert_eq!(
            icon.group_hover
                .as_ref()
                .expect("group hover")
                .1
                .vn_border_colors
                .top,
            Some(Some(red))
        );
        assert_eq!(
            icon.group_active
                .as_ref()
                .expect("group active")
                .1
                .vn_border_colors
                .left,
            Some(Some(red))
        );
        let engine=Engine::compile(".box {color:blue;border:2px solid red} .box::before {content:'x';color:#00ff00;border-top:2px solid currentColor}");
        let computed = engine.compute(box_node(), None, &Env::default());
        assert_eq!(computed.base.vn_border_colors.top, Some(Some(red)));
        assert_eq!(
            computed
                .before
                .as_ref()
                .expect("generated box")
                .style
                .vn_border_colors
                .top,
            Some(Some(gpui::rgb(0x00ff00).into()))
        );
    }

    #[test]
    fn registered_percentage_drift_remaps_background_position_without_overriding_hover_or_typed_animation(
    ) {
        let engine = Engine::compile(
            r#"
            @property --offset { syntax: "<percentage>"; inherits: false; initial-value: 0%; }
            @keyframes travel { to { --offset: -200%; } }
            @keyframes fade { to { opacity: 1; } }
            .box { color: red; opacity: .4; background-image: linear-gradient(red, blue);
                background-size: 200% 100%; background-position: var(--offset) 0;
                animation: travel 6s linear infinite, fade 6s linear; }
            .box:hover { color: blue; transform: translateX(9px); }
            .box:focus { color: green; }
        "#,
        );
        let env = Env::default();
        let states = engine.compute(box_node(), None, &env);
        assert_eq!(states.vars.get("--offset"), Some("0%"));
        let frames = engine
            .keyframes_for("travel", &states.vars, &env, &mut Vec::new())
            .unwrap();
        assert_eq!(
            frames.steps.len(),
            1,
            "custom-only keyframes must survive compilation"
        );
        assert!(frames.steps[0].custom.is_some());
        let now = Instant::now();
        let mut animator = Animator::new();
        animator.on_computed_animations(1, &states, now, &|name| {
            engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
        });
        for (ms, expected) in [(0, 0.), (1500, -0.5), (3000, -1.), (4500, -1.5)] {
            let at = now + Duration::from_millis(ms);
            let extras = animator
                .animated_extras(1, at)
                .expect("registered dependent paint");
            assert_eq!(
                extras.background_position.as_ref().unwrap()[0].0,
                TileLength::Fraction(expected)
            );
            assert_eq!(
                extras.background_size, states.extras.background_size,
                "the travelling tile retains its authored size"
            );
            let overlay = animator.overlay(1, &states.base, at).unwrap();
            assert!(
                overlay.text.color.is_none(),
                "unrelated base text must not override interaction rungs"
            );
            assert!(overlay.vn_transform.is_none());
            assert!((overlay.opacity.unwrap() - (0.4 + 0.6 * ms as f32 / 6000.)).abs() < 1e-5);
            let mut live = (*states.base).clone();
            live.refine(&overlay);
            live.refine(states.hover.as_ref().unwrap());
            assert_eq!(live.text.color, Some(gpui::blue()));
            assert!(live.vn_transform.is_some());
            live.refine(states.focus.as_ref().unwrap());
            assert_eq!(live.text.color, Some(gpui::rgb(0x008000).into()));
        }
    }

    #[test]
    fn registered_values_compute_before_substitution() {
        let engine = Engine::compile(
            r#"
        @property --x{syntax:"<length>";inherits:false;initial-value:0}
        @property --y{syntax:"<length>";inherits:true;initial-value:1px}
        @property --c{syntax:"<color>";inherits:false;initial-value:red}
        @property --u{syntax:"*";inherits:false}
        @property --v{syntax:"*";inherits:false;initial-value:hello}
        :root{--x:12px;--y:3px;--u:foo}
        .page{font-size:20px;--y:2em;--y:red;--y:4px garbage;--z:var(--y);--tw:var(--u,yes)}
        .btn{--bad:blue;--x:var(--bad);--y:var(--bad);width:calc(2px + var(--x))}
        "#,
        );
        let states = cascade(&engine, &themed_doc(), &Env::default());
        let child = &states[1].vars;
        assert_eq!(child.get("--x"), Some("0px"));
        assert_eq!(child.get("--u"), None);
        assert_eq!(child.get("--tw"), Some("yes"));
        assert_eq!(child.get("--z"), Some("40px"));
        let leaf = &states[2].vars;
        assert_eq!(leaf.get("--y"), Some("40px"));
        assert_eq!(leaf.get("--x"), Some("0px"));
        assert_eq!(leaf.get("--v"), Some("hello"));
        assert_eq!(leaf.get("--u"), None);
        assert_eq!(
            leaf.get("--c").and_then(mapper::parse_color),
            mapper::parse_color("red")
        );
        assert_eq!(states[2].base.size.width, Some(gpui::px(2.).into()));
    }

    #[test]
    fn registered_values_use_the_element_scheme_and_state_font() {
        let engine = Engine::compile(
            r#"
            @property --w { syntax:"<length>"; inherits:false; initial-value:0px }
            @property --c { syntax:"<color>"; inherits:false; initial-value:black }
            @property --s { syntax:"<color>"; inherits:false; initial-value:black }
            .box { font-size:20px; width:var(--w); color-scheme:dark;
                   --c:light-dark(red, blue); --s:CanvasText }
            .box:hover { --w:2em }
            .box:active { font-size:30px; --w:2em }
        "#,
        );
        let state = engine.compute(box_node(), None, &Env::default());
        assert_eq!(state.hover.unwrap().size.width, Some(gpui::px(40.).into()));
        assert_eq!(state.active.unwrap().size.width, Some(gpui::px(60.).into()));
        assert_eq!(
            state.vars.get("--c").and_then(mapper::parse_color),
            mapper::parse_color("blue")
        );
        assert!(state
            .vars
            .get("--s")
            .unwrap()
            .eq_ignore_ascii_case("CanvasText"));
    }

    #[test]
    fn registered_initials_are_independent_and_shared() {
        for unit in ["em", "rem", "ex", "ch", "lh", "rlh", "cqw", "cqi"] {
            let value = format!("2{unit}");
            assert!(Registration::new("--w", "<length>", false, Some(&value)).is_none());
            let engine = Engine::compile(&format!(
                r#"@property --w {{ syntax:"<length>"; inherits:false; initial-value:{value} }}"#
            ));
            assert!(engine.registry(&Env::default()).is_none(), "{unit}");
        }
        assert!(Registration::new("--w", "*", false, Some("var(--x)")).is_none());
        for v in ["2in", "2vw", "2px"] {
            assert!(
                Registration::new("--w", "<length>", false, Some(v)).is_some(),
                "{v}"
            );
        }
        let engine = Engine::compile(
            r#"@property --w {syntax:"<length>";inherits:false;initial-value:2px}"#,
        );
        let a = engine.compute(box_node(), None, &Env::default());
        assert_eq!(a.vars.get("--w"), Some("2px"));
        assert!(a.vars.is_empty());
        assert_eq!(a.vars.iter().count(), a.vars.len());
    }

    #[test]
    fn registered_viewport_initials_recompute_after_resize() {
        let old = viewport_basis();
        set_viewport_basis(500., 500.);
        let width = Registration::new("--w", "<length>", false, Some("2vw")).unwrap();
        let sheet = r#"@property --h {syntax:"<length>";inherits:false;initial-value:2vh}"#;
        for size in [500., 1000.] {
            set_viewport_basis(size, size);
            let mut engine = Engine::compile_registered(&[sheet], std::slice::from_ref(&width));
            let state = engine.compute(box_node(), None, &Env::default());
            assert_eq!(state.vars.get("--w"), state.vars.get("--h"));
            assert_eq!(
                state.vars.get("--w"),
                Some(format!("{}px", size / 50.).as_str())
            );
            assert!(!engine.rebase_viewport());
        }
        set_viewport_basis(old.0, old.1);
    }

    #[test]
    fn registered_layers_follow_conditions_and_share_definitions() {
        let engine = Engine::compile(
            r#"
            @media (width > 640px) { @layer a; }
            @layer b { @property --w { syntax:"<length>";inherits:false;initial-value:1px } }
            @layer a { @property --w { syntax:"<length>";inherits:false;initial-value:2px } }
        "#,
        );
        let narrow = engine.registry(&env_at(400., false, false)).unwrap();
        let wide = engine.registry(&env_at(720., false, false)).unwrap();
        let wider = engine.registry(&env_at(800., false, false)).unwrap();
        assert_eq!(narrow["--w"].initial.as_deref(), Some("2px"));
        assert_eq!(wide["--w"].initial.as_deref(), Some("1px"));
        assert!(Rc::ptr_eq(&wide["--w"], &wider["--w"]));
    }

    #[test]
    fn universal_resets_respect_originating_layer_and_source_order() {
        let reset = "*, ::before, ::after, ::backdrop { --tw-ring-offset-width: 0px }";
        for css in [
            format!("@layer utilities{{.ring-offset-4{{--tw-ring-offset-width:4px}}}} {reset}"),
            format!("@layer properties{{*{{--tw-ring-offset-width:4px}} {reset}}}"),
        ] {
            let engine = Engine::compile(&format!(
                r#"
                @property --tw-ring-offset-width{{syntax:"<length>";inherits:false;initial-value:0px}}
                {css}"#
            ));
            let node = Node {
                tag: "div",
                class: "ring-2 ring-offset-4",
                attrs: &[],
            };
            let state = engine.compute(node, None, &Env::default());
            assert_eq!(state.vars.get("--tw-ring-offset-width"), Some("0px"));
        }
    }

    #[test]
    fn registered_media_and_universal_reset() {
        let condition = "(((-webkit-hyphens: none)) and (not (margin-trim: inline))) or
            ((-moz-orient: inline) and (not (color: rgb(from red r g b))))";
        let reset = "*, ::before, ::after, ::backdrop { --tw-x:0; --tw-y: initial; }";
        let engine = Engine::compile(&format!(
            r#"
        @media (width > 800px){{@property --a{{syntax:"<length>";inherits:false;initial-value:0}}}}
        @layer properties{{@supports {condition}{{{reset}}}}}
        @property --tw-x{{syntax:"<length>";inherits:false;initial-value:0}}
        @property --tw-y{{syntax:"*";inherits:false}}
        "#
        ));
        let ordinary = Engine::compile(
            r#"@property --tw-x{syntax:"<length>";inherits:false;initial-value:0}
        @layer base{.box{--tw-x:3px}} *{--tw-x:0}"#,
        );
        assert_eq!(
            ordinary
                .compute(box_node(), None, &Env::default())
                .vars
                .get("--tw-x"),
            Some("0px")
        );
        assert!(supports_condition_text(condition));
        assert!(!engine.rules.iter().any(|r| r
            .normal_custom
            .as_ref()
            .is_some_and(|ds| ds.iter().any(|(n, _)| n == "--tw-x"))));
        let env = Env::default();
        assert_eq!(
            engine.compute(box_node(), None, &env).vars.get("--a"),
            Some("0px")
        );
        assert_eq!(
            engine
                .compute(
                    box_node(),
                    None,
                    &Env {
                        viewport_width: 400.,
                        ..env
                    }
                )
                .vars
                .get("--a"),
            None
        );
    }

    #[test]
    fn registered_percentage_defaults_and_scoped_overrides_respect_inherits_false() {
        let engine = Engine::compile(
            r#"
            @property --local { syntax: "<percentage>"; inherits: false; initial-value: 7%; }
            @property --shared { syntax: "<percentage>"; inherits: true; initial-value: 3%; }
            :root { --local: 80%; --shared: 90%; }
            .page { --local: 40%; }
            .btn { background-position: var(--local) var(--shared); }
        "#,
        );
        let states = cascade(&engine, &themed_doc(), &Env::default());
        assert_eq!(states[0].vars.get("--local"), Some("80%"));
        assert_eq!(states[1].vars.get("--local"), Some("40%"));
        assert_eq!(
            states[2].vars.get("--local"),
            Some("7%"),
            "registered non-inherited values reset on each element"
        );
        assert_eq!(states[2].vars.get("--shared"), Some("90%"));
        assert_eq!(
            states[2].extras.background_position.as_ref().unwrap()[0],
            (TileLength::Fraction(0.07), TileLength::Fraction(0.9))
        );
    }

    #[test]
    fn registered_animation_preserves_important_custom_and_dependent_declarations() {
        for important in [
            "--offset: 25% !important",
            "background-position: 75% 0 !important",
        ] {
            let engine = Engine::compile(&format!(
                r#"
                @property --offset {{ syntax: "<percentage>"; inherits: false; initial-value: 0%; }}
                @keyframes travel {{ to {{ --offset: -200%; }} }}
                .box {{ background-position: var(--offset) 0; animation: travel 6s linear infinite; }}
                .box {{ {important}; }}
            "#
            ));
            let env = Env::default();
            let states = engine.compute(box_node(), None, &env);
            let now = Instant::now();
            let mut animator = Animator::new();
            animator.on_computed_animations(1, &states, now, &|name| {
                engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
            });
            let extras = animator
                .animated_extras(1, now + Duration::from_secs(3))
                .unwrap_or_else(|| states.extras.clone());
            let expected = if important.starts_with("--") {
                0.25
            } else {
                0.75
            };
            assert_eq!(
                extras.background_position.as_ref().unwrap()[0].0,
                TileLength::Fraction(expected),
                "{important}"
            );
        }
    }

    #[test]
    fn ordinary_tailwind_color_transitions_build_no_custom_context() {
        registered::BUILDS.set(0);
        let states = animated(
            r#"@property --tw-gradient-from {syntax:"<color>";inherits:false;initial-value:red}
          .box {transition-property:color,background-color,--tw-gradient-from,--tw-gradient-to;transition-duration:1s}
          .box:hover {background-color:blue}"#,
        );
        assert!(states.hover.is_some());
        assert_eq!(registered::BUILDS.get(), 0);
    }

    #[test]
    fn registered_keyframes_use_the_element_basis_and_initial_value() {
        let engine = Engine::compile(
            r#"@property --w{syntax:"<length>";inherits:false;initial-value:0px}
          @keyframes g{from{--w:initial}to{--w:2em}}
          .box{--w:10px;font-size:20px;width:var(--w);animation:g 1s linear}"#,
        );
        let env = Env::default();
        let states = engine.compute(box_node(), None, &env);
        let now = Instant::now();
        let mut a = Animator::new();
        a.on_computed_animations(1, &states, now, &|name| {
            engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
        });
        let value = mapper::with_font_basis(12., || {
            a.animated_variable(1, "--w", now + Duration::from_millis(500))
        });
        assert_eq!(value.as_deref(), Some("20px"));
    }

    #[test]
    fn registered_animation_implicit_endpoint_uses_each_elements_own_variables_and_pauses() {
        let engine = Engine::compile(
            r#"
            @property --offset { syntax: "<percentage>"; inherits: false; initial-value: 0%; }
            @keyframes travel { to { --offset: -200%; } }
            .box { background-position: var(--offset) 0; animation: travel 6s linear infinite paused; }
        "#,
        );
        let env = Env::default();
        for initial in ["0%", "50%"] {
            let inline = parse_inline_style(&format!("--offset:{initial}"), &mut Vec::new());
            let states = engine.compute_node(
                box_node(),
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &env,
                &mut Vec::new(),
            );
            let now = Instant::now();
            let mut animator = Animator::new();
            animator.on_computed_animations(1, &states, now, &|name| {
                engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
            });
            for elapsed in [0, 3000] {
                let extras = animator
                    .animated_extras(1, now + Duration::from_millis(elapsed))
                    .unwrap();
                assert_eq!(
                    extras.background_position.as_ref().unwrap()[0].0,
                    TileLength::Fraction(crate::registered::percentage(initial).unwrap())
                );
            }
        }
    }

    #[test]
    fn registered_transitions_retarget_and_shorten_on_reversal() {
        let state = |n, spec: &str| {
            animated(&format!(
                r#"
            @property --progress {{ syntax: "<number>"; inherits:false; initial-value: 0; }}
            .box {{ --progress:{n}; --alias:var(--progress);opacity:var(--alias);transition:{spec}; }}
        "#
            ))
        };
        let old = state(0, "--progress 1s linear");
        let new = state(1, "--progress 1s linear 100ms");
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut a = Animator::new();
        a.on_computed(1, Some(&old), &new, start);
        let events = |a: &mut Animator| {
            a.take_events()
                .into_iter()
                .map(|e| {
                    assert_eq!(e.name, "--progress");
                    (e.kind, e.elapsed)
                })
                .collect::<Vec<_>>()
        };
        use AnimEventKind::*;
        assert_eq!(events(&mut a), [(TransitionRun, 0.)]);
        assert_eq!(a.moving_nodes(start).collect::<Vec<_>>(), [1]);
        assert_eq!(a.overlay(1, &new.base, at(50)).unwrap().opacity, Some(0.));
        a.finish_settled(at(350));
        assert_eq!(
            a.overlay(1, &new.base, at(350)).unwrap().opacity,
            Some(0.25)
        );
        assert_eq!(events(&mut a), [(TransitionStart, 0.)]);
        a.on_computed(1, Some(&new), &old, at(350));
        assert_eq!(a.settles_at(), Some(at(600)));
        assert_eq!(
            events(&mut a),
            [
                (TransitionCancel, 0.25),
                (TransitionRun, 0.),
                (TransitionStart, 0.)
            ]
        );
        assert_eq!(
            a.overlay(1, &old.base, at(475)).unwrap().opacity,
            Some(0.125)
        );
        assert!(a.finish_settled(at(600)));
        assert_eq!(events(&mut a), [(TransitionEnd, 0.25)]);
        assert!(a.is_idle());
    }

    #[test]
    fn custom_transition_all_respects_overrides_and_discrete_behavior() {
        let state = |amount, tag: &str, spec: &str| {
            animated(&format!(
                r#"
            @property --Amount {{ syntax:"<length>";inherits:false;initial-value:0px; }}
            .box {{ --Amount:{amount}px; --tag:{tag}; transition:{spec}; }}
        "#
            ))
        };
        let old = state(2, "red", "none");
        let start = Instant::now();
        for (spec, discrete) in [
            ("all 1s linear", false),
            ("all 1s linear, --tag 1s linear allow-discrete", true),
        ] {
            let new = state(10, "blue", spec);
            let mut a = Animator::new();
            a.on_computed(1, Some(&old), &new, start);
            let value = |name, ms| {
                a.animated_variable(1, name, start + Duration::from_millis(ms))
                    .unwrap()
            };
            assert_eq!(value("--Amount", 250), "4px");
            assert_eq!(value("--tag", 499), if discrete { "red" } else { "blue" });
            assert_eq!(value("--tag", 500), "blue");
            a.on_computed(1, Some(&new), &old, start + Duration::from_millis(750));
            assert!(a.is_idle());
        }
    }

    #[test]
    fn typed_keyframes_drive_aliases_and_lists() {
        let engine = Engine::compile(
            r#"
            @property --n { syntax: "<number>"; inherits: false; initial-value: 0; }
            @property --lengths { syntax: "<length>#"; inherits: false; initial-value: 2px, 3px; }
            @property --t { syntax: "<time>"; inherits: false; initial-value: 1s; }
            @property --a { syntax: "<angle>"; inherits: false; initial-value: 0deg; }
            @property --tone { syntax: "<color>"; inherits: false; initial-value: transparent; }
            @property --tr { syntax: "<transform-list>"; inherits: false; initial-value: translateX(0px); }
            @keyframes step {
                to { --n: 1; --lengths: 4px, 9px; --t: 500ms; --a: 1turn; --tone:red; --tr: translateX(20px); }
            }
            .box { --alias: var(--n); opacity:var(--alias); animation: step 1s linear; }
        "#,
        );
        let env = Env::default();
        let states = engine.compute_node(
            box_node(),
            None,
            &Rc::new(Vars::default()),
            None,
            &env,
            &mut Vec::new(),
        );
        let mut animator = Animator::new();
        let start = Instant::now();
        animator.on_computed_animations(1, &states, start, &|n| {
            engine.keyframes_for(n, &states.vars, &env, &mut Vec::new())
        });
        animator.tick(start);
        let mid = start + Duration::from_millis(500);
        let get = |name| animator.animated_variable(1, name, mid).unwrap();
        assert_eq!(get("--alias").parse::<f32>(), Ok(0.5));
        assert_eq!(
            animator.overlay(1, &states.base, mid).unwrap().opacity,
            Some(0.5)
        );
        for (name, expected) in [
            ("--lengths", "3px, 6px"),
            ("--a", "180deg"),
            ("--t", "750ms"),
            ("--tr", "translateX(10px)"),
            ("--tone", "rgba(255,0,0,.5)"),
        ] {
            let read = |raw: &str| registered::Value::parse(&states.vars, name, raw).unwrap();
            assert_eq!(read(&get(name)), read(expected), "{name}");
        }
    }

    #[test]
    fn registered_defaults_share_variables_and_unrelated_animations_keep_no_recipe() {
        let engine = Engine::compile(
            r#"
            @property --offset { syntax: "<percentage>"; inherits: false; initial-value: 0%; }
            @keyframes spin { to { transform: rotate(360deg); } }
            .btn { animation: spin 1s linear infinite; }
        "#,
        );
        let states = cascade(&engine, &themed_doc(), &Env::default());
        assert!(Rc::ptr_eq(&states[0].vars, &states[1].vars));
        assert!(
            Rc::ptr_eq(&states[1].vars, &states[2].vars),
            "unchanged defaults retain the no-allocation inheritance path"
        );
        assert!(
            states[2].custom_animation.is_none(),
            "a spinner does not animate a registered property"
        );
    }

    #[test]
    fn registered_sample_is_invalidated_when_same_frame_computed_values_change() {
        let engine = Engine::compile(
            r#"
            @property --offset { syntax: "<percentage>"; inherits: false; initial-value: 0%; }
            @keyframes travel { to { --offset: -200%; } }
            .box { background-position: var(--offset) 0; animation: travel 6s linear infinite; }
        "#,
        );
        let env = Env::default();
        let now = Instant::now();
        let mut animator = Animator::new();
        for value in ["0%", "50%"] {
            let inline = parse_inline_style(&format!("--offset:{value}"), &mut Vec::new());
            let states = engine.compute_node(
                box_node(),
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &env,
                &mut Vec::new(),
            );
            animator.on_computed_animations(1, &states, now, &|name| {
                engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
            });
            let _ = animator.overlay(1, &states.base, now);
            let extras = animator.animated_extras(1, now).unwrap();
            assert_eq!(
                extras.background_position.as_ref().unwrap()[0].0,
                TileLength::Fraction(crate::registered::percentage(value).unwrap())
            );
        }
        animator.cancel_animations(1, now);
        assert!(
            animator.animated_extras(1, now).is_none(),
            "cancel cannot reuse a cached paint sample"
        );
    }

    #[test]
    fn registered_replay_interleaves_inline_priority_and_fences_inline_important_custom_values() {
        let env = Env::default();
        for (sheet, inline_css, expected) in [
            (
                "background-position:75% 0!important",
                "background-position:var(--offset) 0",
                0.75,
            ),
            (
                "background-position:75% 0!important",
                "background-position:35% 0!important",
                0.35,
            ),
            ("--offset:25%!important", "--offset:50%", 0.25),
            ("--offset:25%!important", "--offset:30%!important", 0.30),
        ] {
            let engine = Engine::compile(&format!(
                r#"
                @property --offset {{ syntax:"<percentage>"; inherits:false; initial-value:0%; }}
                @keyframes travel {{ to {{ --offset:-200%; }} }}
                .box {{ background-position:var(--offset) 0; animation:travel 6s linear infinite; {sheet} }}
            "#
            ));
            let inline = parse_inline_style(inline_css, &mut Vec::new());
            let states = engine.compute_node(
                box_node(),
                Some(&inline),
                &Rc::new(Vars::default()),
                None,
                &env,
                &mut Vec::new(),
            );
            let now = Instant::now();
            let mut animator = Animator::new();
            animator.on_computed_animations(1, &states, now, &|name| {
                engine.keyframes_for(name, &states.vars, &env, &mut Vec::new())
            });
            let extras = animator
                .animated_extras(1, now + Duration::from_secs(3))
                .unwrap_or_else(|| states.extras.clone());
            assert_eq!(
                extras.background_position.as_ref().unwrap()[0].0,
                TileLength::Fraction(expected),
                "sheet={sheet}, inline={inline_css}"
            );
        }
    }
}
