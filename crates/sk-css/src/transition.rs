//! `transition-*` parsing and the timing model. Names that cannot be interpolated become
//! `TransitionProperty::Other` (the animator advises once); shorthands expand to their longhands; a
//! negative `transition-delay` starts the transition part-way through.

use std::rc::Rc;
use std::time::Duration;

use lightningcss::properties::{Property, PropertyId};
use lightningcss::traits::Parse as _;
use lightningcss::values::easing::{EasingFunction, StepPosition as CssStepPosition};
use lightningcss::values::time::Time;

use crate::spring::{self, Spring};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransitionProperty {
    Opacity,
    Color,
    BackgroundColor,
    BackgroundImage,
    MaskImage,
    BorderColor,
    OutlineColor,
    OutlineWidth,
    OutlineOffset,
    TextDecorationColor,
    TextShadow,
    BoxShadow,
    BackdropFilter,
    Filter,
    /// Used value is the element's `color`: gpui tints SVG sprites with one colour; `fill: none` is
    /// a discrete endpoint.
    Fill,
    Stroke,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    BorderTopLeftRadius,
    BorderTopRightRadius,
    BorderBottomRightRadius,
    BorderBottomLeftRadius,
    /// Interpolates the normalized half corner, not `K`.
    CornerTopLeftShape,
    CornerTopRightShape,
    CornerBottomRightShape,
    CornerBottomLeftShape,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftWidth,
    RowGap,
    ColumnGap,
    FontSize,
    ObjectPosition,
    /// Interpolates the logarithm of the ratio, as browsers do; `auto` and `auto <ratio>` flip.
    AspectRatio,
    Display,
    ContentVisibility,
    Cursor,
    FlexDirection,
    FlexWrap,
    OverflowX,
    OverflowY,
    /// The whole function list travels as one value: matched lists interpolate componentwise, never
    /// through the matrix, which would shear.
    Translate,
    Rotate,
    Scale,
    Transform,
    /// Excluded from `all`: a custom property is not an animatable property without an `@property`
    /// registration.
    Shading,
    /// The insets run only for a box an anchor places ([`Animator::anchor_length`]).
    ///
    /// [`Animator::anchor_length`]: crate::Animator::anchor_length
    Top,
    Right,
    Bottom,
    Left,
    All,
    Other(Rc<str>),
}

pub const ANIMATABLE_COUNT: usize = 51;

impl TransitionProperty {
    /// By value: the enum carries an `Rc`, so it is neither `Sync` nor const-promotable.
    pub fn animatable() -> [TransitionProperty; ANIMATABLE_COUNT] {
        use TransitionProperty::*;
        [
            Opacity,
            Color,
            BackgroundColor,
            BackgroundImage,
            MaskImage,
            BorderColor,
            OutlineColor,
            OutlineWidth,
            OutlineOffset,
            TextDecorationColor,
            TextShadow,
            BoxShadow,
            BackdropFilter,
            Filter,
            Fill,
            Stroke,
            Width,
            Height,
            MinWidth,
            MinHeight,
            MaxWidth,
            MaxHeight,
            PaddingTop,
            PaddingRight,
            PaddingBottom,
            PaddingLeft,
            MarginTop,
            MarginRight,
            MarginBottom,
            MarginLeft,
            BorderTopLeftRadius,
            BorderTopRightRadius,
            BorderBottomRightRadius,
            BorderBottomLeftRadius,
            CornerTopLeftShape,
            CornerTopRightShape,
            CornerBottomRightShape,
            CornerBottomLeftShape,
            BorderTopWidth,
            BorderRightWidth,
            BorderBottomWidth,
            BorderLeftWidth,
            RowGap,
            ColumnGap,
            FontSize,
            ObjectPosition,
            AspectRatio,
            Translate,
            Rotate,
            Scale,
            Transform,
        ]
    }

    /// What keyframes animate: the [`animatable`](Self::animatable) set and the discrete properties.
    pub fn keyframed() -> impl Iterator<Item = TransitionProperty> {
        Self::animatable()
            .into_iter()
            .chain([Self::OverflowX, Self::OverflowY, Self::Shading])
    }

    fn discrete() -> [Self; 7] {
        [
            Self::Display,
            Self::ContentVisibility,
            Self::Cursor,
            Self::FlexDirection,
            Self::FlexWrap,
            Self::OverflowX,
            Self::OverflowY,
        ]
    }

    pub fn is_inset(&self) -> bool {
        matches!(self, Self::Top | Self::Right | Self::Bottom | Self::Left)
    }

    pub fn is_discrete(&self) -> bool {
        Self::discrete().contains(self)
    }

    pub fn name(&self) -> &str {
        use TransitionProperty::*;
        match self {
            Opacity => "opacity",
            Color => "color",
            BackgroundColor => "background-color",
            BackgroundImage => "background-image",
            MaskImage => "mask-image",
            BorderColor => "border-color",
            OutlineColor => "outline-color",
            OutlineWidth => "outline-width",
            OutlineOffset => "outline-offset",
            TextDecorationColor => "text-decoration-color",
            TextShadow => "text-shadow",
            BoxShadow => "box-shadow",
            BackdropFilter => "backdrop-filter",
            Filter => "filter",
            Fill => "fill",
            Stroke => "stroke",
            Width => "width",
            Height => "height",
            MinWidth => "min-width",
            MinHeight => "min-height",
            MaxWidth => "max-width",
            MaxHeight => "max-height",
            PaddingTop => "padding-top",
            PaddingRight => "padding-right",
            PaddingBottom => "padding-bottom",
            PaddingLeft => "padding-left",
            MarginTop => "margin-top",
            MarginRight => "margin-right",
            MarginBottom => "margin-bottom",
            MarginLeft => "margin-left",
            BorderTopLeftRadius => "border-top-left-radius",
            BorderTopRightRadius => "border-top-right-radius",
            BorderBottomRightRadius => "border-bottom-right-radius",
            BorderBottomLeftRadius => "border-bottom-left-radius",
            CornerTopLeftShape => "corner-top-left-shape",
            CornerTopRightShape => "corner-top-right-shape",
            CornerBottomRightShape => "corner-bottom-right-shape",
            CornerBottomLeftShape => "corner-bottom-left-shape",
            BorderTopWidth => "border-top-width",
            BorderRightWidth => "border-right-width",
            BorderBottomWidth => "border-bottom-width",
            BorderLeftWidth => "border-left-width",
            Display => "display",
            ContentVisibility => "content-visibility",
            Cursor => "cursor",
            FlexDirection => "flex-direction",
            FlexWrap => "flex-wrap",
            OverflowX => "overflow-x",
            OverflowY => "overflow-y",
            RowGap => "row-gap",
            ColumnGap => "column-gap",
            FontSize => "font-size",
            ObjectPosition => "object-position",
            AspectRatio => "aspect-ratio",
            Translate => "translate",
            Rotate => "rotate",
            Scale => "scale",
            Transform => "transform",
            Shading => "--shading",
            Top => "top",
            Right => "right",
            Bottom => "bottom",
            Left => "left",
            All => "all",
            Other(name) => name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepPosition {
    JumpStart,
    JumpEnd,
    JumpNone,
    JumpBoth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    Linear,
    Ease,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier(f32, f32, f32, f32),
    Steps(u32, StepPosition),
    Spring(Spring),
}

impl Default for Easing {
    fn default() -> Self {
        Easing::Ease
    }
}

impl Easing {
    pub fn eval(self, t: f32) -> f32 {
        self.eval_f64(t as f64) as f32
    }

    /// The same curve for script timing, without rounding progress to GPU precision.
    pub fn eval_f64(self, t: f64) -> f64 {
        match self {
            Easing::Linear => t,
            Easing::Ease => cubic_bezier(0.25, 0.1, 0.25, 1.0, t),
            Easing::EaseIn => cubic_bezier(0.42, 0.0, 1.0, 1.0, t),
            Easing::EaseOut => cubic_bezier(0.0, 0.0, 0.58, 1.0, t),
            Easing::EaseInOut => cubic_bezier(0.42, 0.0, 0.58, 1.0, t),
            Easing::CubicBezier(x1, y1, x2, y2) => {
                cubic_bezier(x1 as f64, y1 as f64, x2 as f64, y2 as f64, t)
            }
            Easing::Steps(count, position) => steps(count, position, t),
            Easing::Spring(spring) => spring.eval(t),
        }
    }

    /// How long a run declared as `duration` takes: a spring's goes on until it settles.
    pub(crate) fn run_time(self, duration: Duration) -> Duration {
        match self {
            Easing::Spring(spring) => {
                Duration::try_from_secs_f64(spring.run_secs(duration.as_secs_f64()))
                    .unwrap_or(duration)
            }
            _ => duration,
        }
    }

    /// Progress gained per unit of time at `t`. A jump has no speed.
    pub(crate) fn slope(self, t: f64) -> f64 {
        const H: f64 = 1e-3;
        if matches!(self, Easing::Steps(..)) {
            return 0.0;
        }
        let (a, b) = ((t - H).max(0.0), (t + H).min(1.0));
        (self.eval_f64(b) - self.eval_f64(a)) / (b - a)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TransitionSpec {
    pub property: TransitionProperty,
    pub duration: Duration,
    pub delay: Delay,
    pub easing: Easing,
    pub allow_discrete: bool,
}

impl TransitionSpec {
    /// A combined duration (duration plus delay) of zero or less runs no transition.
    pub fn is_instant(&self) -> bool {
        self.delay.wait().is_zero() && self.delay.skip() >= self.easing.run_time(self.duration)
    }
}

pub fn spec_for<'s>(
    specs: &'s [TransitionSpec],
    property: &TransitionProperty,
) -> Option<&'s TransitionSpec> {
    specs
        .iter()
        .rev()
        .find(|s| s.property == *property || s.property == TransitionProperty::All)
}

pub fn covered(specs: &[TransitionSpec]) -> Vec<TransitionProperty> {
    let mut out: Vec<TransitionProperty> = Vec::new();
    for s in specs {
        match &s.property {
            TransitionProperty::All => {
                for p in TransitionProperty::animatable() {
                    if !out.contains(&p) {
                        out.push(p);
                    }
                }
            }
            TransitionProperty::Other(_) => {}
            p if p.is_inset() => {}
            p => {
                if !out.contains(p) {
                    out.push(p.clone());
                }
            }
        }
    }
    for property in TransitionProperty::discrete() {
        if spec_for(specs, &property).is_some_and(|spec| spec.allow_discrete)
            && !out.contains(&property)
        {
            out.push(property);
        }
    }
    out.retain(|property| {
        !property.is_discrete() || spec_for(specs, property).is_some_and(|spec| spec.allow_discrete)
    });
    out
}

fn bezier(a: f64, b: f64, t: f64) -> f64 {
    let mt = 1.0 - t;
    3.0 * mt * mt * t * a + 3.0 * mt * t * t * b + t * t * t
}

fn bezier_slope(a: f64, b: f64, t: f64) -> f64 {
    let mt = 1.0 - t;
    3.0 * mt * mt * a + 6.0 * mt * t * (b - a) + 3.0 * t * t * (1.0 - b)
}

fn solve_t_for_x(x1: f64, x2: f64, x: f64) -> f64 {
    let mut t = x;
    for _ in 0..8 {
        let err = bezier(x1, x2, t) - x;
        if err.abs() < 1e-7 {
            return t;
        }
        let slope = bezier_slope(x1, x2, t);
        if slope.abs() < 1e-6 {
            break;
        }
        let next = t - err / slope;
        if !(0.0..=1.0).contains(&next) {
            break;
        }
        t = next;
    }

    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    let mut t = x.clamp(0.0, 1.0);
    for _ in 0..48 {
        let v = bezier(x1, x2, t);
        if (v - x).abs() < 1e-7 {
            return t;
        }
        if v < x {
            lo = t;
        } else {
            hi = t;
        }
        t = 0.5 * (lo + hi);
    }
    t
}

fn cubic_bezier(x1: f64, y1: f64, x2: f64, y2: f64, t: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let (x1, x2) = (x1.clamp(0.0, 1.0), x2.clamp(0.0, 1.0));
    bezier(y1, y2, solve_t_for_x(x1, x2, t))
}

fn steps(count: u32, position: StepPosition, t: f64) -> f64 {
    let n = count.max(1) as f64;
    let mut current = (t * n).floor();
    if matches!(position, StepPosition::JumpStart | StepPosition::JumpBoth) {
        current += 1.0;
    }
    if t >= 0.0 && current < 0.0 {
        current = 0.0;
    }
    let jumps = match position {
        StepPosition::JumpStart | StepPosition::JumpEnd => n,
        StepPosition::JumpNone => n - 1.0,
        StepPosition::JumpBoth => n + 1.0,
    };
    if jumps <= 0.0 {
        return 0.0;
    }
    if t <= 1.0 && current > jumps {
        current = jumps;
    }
    current / jumps
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Collector {
    properties: Option<Vec<Vec<TransitionProperty>>>,
    durations: Option<Vec<Duration>>,
    delays: Option<Vec<Delay>>,
    easings: Option<Vec<Easing>>,
    behaviors: Option<Vec<bool>>,
    // From the first substitution onward, declaration order matters for shorthand/longhand pairs.
    pub(crate) deferred: Vec<(String, String)>,
    seen: bool,
}

impl Collector {
    pub(crate) fn declarations(&self) -> Option<Rc<Self>> {
        self.seen.then(|| Rc::new(self.clone()))
    }

    pub(crate) fn merge(&mut self, later: &Self) {
        if later.properties.is_some() {
            self.properties = later.properties.clone();
        }
        if later.durations.is_some() {
            self.durations = later.durations.clone();
        }
        if later.delays.is_some() {
            self.delays = later.delays.clone();
        }
        if later.easings.is_some() {
            self.easings = later.easings.clone();
        }
        if later.behaviors.is_some() {
            self.behaviors = later.behaviors.clone();
        }
        self.seen |= later.seen;
    }

    pub(crate) fn from_specs(specs: &[TransitionSpec]) -> Self {
        Self {
            properties: Some(
                specs
                    .iter()
                    .map(|spec| vec![spec.property.clone()])
                    .collect(),
            ),
            durations: Some(specs.iter().map(|spec| spec.duration).collect()),
            delays: Some(specs.iter().map(|spec| spec.delay).collect()),
            easings: Some(specs.iter().map(|spec| spec.easing).collect()),
            behaviors: Some(specs.iter().map(|spec| spec.allow_discrete).collect()),
            seen: true,
            deferred: Vec::new(),
        }
    }

    pub(crate) fn take(&mut self, p: &Property, diagnostics: &mut Vec<String>) -> bool {
        let id = p.property_id();
        let name = id.name();
        if !is_transition_id(&id) {
            return false;
        }
        if !self.deferred.is_empty()
            || matches!(p, Property::Unparsed(u) if crate::mapper::has_substitution(&u.value))
            || matches!(p, Property::Custom(c) if crate::mapper::has_substitution(&c.value))
        {
            if let Some(value) = crate::mapper::value_text(p) {
                self.deferred.push((name.to_owned(), value));
                self.seen = true;
            }
            return true;
        }
        if !self.take_literal(p, diagnostics) {
            spring::explain(p, diagnostics);
            crate::mapper::once(
                diagnostics,
                format!("invalid transition declaration '{name}'"),
            );
        }
        true
    }

    pub(crate) fn merge_resolved(
        &mut self,
        other: &Self,
        vars: &crate::Vars,
        env: &crate::Env,
        diagnostics: &mut Vec<String>,
    ) {
        use lightningcss::stylesheet::ParserOptions;
        self.merge(other);
        for (name, raw) in &other.deferred {
            if let Ok(value) = crate::vars::substitute_with(raw, vars, env) {
                let Ok(siblings) = crate::siblings::resolve(&value) else {
                    crate::mapper::once(
                        diagnostics,
                        "sibling-index() and sibling-count() take no arguments".into(),
                    );
                    continue;
                };
                let value = siblings.unwrap_or(value);
                if let Ok(property) = Property::parse_string(
                    PropertyId::from(name.as_str()),
                    &value,
                    ParserOptions::default(),
                ) {
                    if self.take_literal(&property, diagnostics) {
                        continue;
                    }
                }
                crate::mapper::once(
                    diagnostics,
                    format!("invalid `{name}: {value}` after substitution"),
                );
            }
            // Invalid at computed-value time: the affected longhands take their initial values.
            match PropertyId::from(name.as_str()) {
                PropertyId::Transition(_) => {
                    *self = Self {
                        seen: true,
                        ..Default::default()
                    }
                }
                PropertyId::TransitionProperty(_) => self.properties = None,
                PropertyId::TransitionDuration(_) => self.durations = None,
                PropertyId::TransitionDelay(_) => self.delays = None,
                PropertyId::TransitionTimingFunction(_) => self.easings = None,
                id if id.name() == "transition-behavior" => self.behaviors = None,
                _ => unreachable!(),
            }
        }
    }

    fn take_literal(&mut self, p: &Property, diagnostics: &mut Vec<String>) -> bool {
        let id = p.property_id();
        if is_css_wide_keyword(p) {
            self.reset_to_initial(&id);
            return true;
        }
        if matches!(id, PropertyId::Transition(_)) {
            let Some(value) = crate::mapper::value_text(p) else {
                return false;
            };
            let mut input = lightningcss_parser::ParserInput::new(&value);
            let mut parser = lightningcss_parser::Parser::new(&mut input);
            let Ok(entries) = parser.parse_comma_separated(parse_shorthand_entry) else {
                return false;
            };
            if entries.len() > 1 && entries.iter().any(|entry| entry.0.name() == "none") {
                return false;
            }
            self.seen = true;
            let mut properties = Vec::with_capacity(entries.len());
            let mut durations = Vec::with_capacity(entries.len());
            let mut delays = Vec::with_capacity(entries.len());
            let mut easings = Vec::with_capacity(entries.len());
            let mut behaviors = Vec::with_capacity(entries.len());
            for (property, duration, delay, easing, allow_discrete) in entries {
                if let Expansion::Props(props) = expand(&property) {
                    properties.push(props);
                }
                durations.push(duration_of(&duration, "transition-duration", diagnostics));
                delays.push(delay_of(&delay, "transition-delay", diagnostics));
                easings.push(easing.resolve(diagnostics));
                behaviors.push(allow_discrete);
            }
            self.properties = Some(properties);
            self.durations = Some(durations);
            self.delays = Some(delays);
            self.easings = Some(easings);
            self.behaviors = Some(behaviors);
            return true;
        }
        if id.name() == "transition-behavior" {
            let Some(value) = crate::mapper::value_text(p) else {
                return false;
            };
            let mut input = lightningcss_parser::ParserInput::new(&value);
            let mut parser = lightningcss_parser::Parser::new(&mut input);
            let Ok(behaviors) = parser.parse_comma_separated(parse_behavior) else {
                return false;
            };
            self.seen = true;
            self.behaviors = Some(behaviors);
            return true;
        }
        match p {
            Property::TransitionProperty(list, _) => {
                self.seen = true;
                let mut properties = Vec::with_capacity(list.len());
                for id in list.iter() {
                    match expand(id) {
                        Expansion::None => {}
                        Expansion::Props(props) => properties.push(props),
                    }
                }
                self.properties = Some(properties);
                true
            }
            Property::TransitionDuration(list, _) => {
                self.seen = true;
                self.durations = Some(
                    list.iter()
                        .map(|t| duration_of(t, "transition-duration", diagnostics))
                        .collect(),
                );
                true
            }
            Property::TransitionDelay(list, _) => {
                self.seen = true;
                self.delays = Some(
                    list.iter()
                        .map(|t| delay_of(t, "transition-delay", diagnostics))
                        .collect(),
                );
                true
            }
            Property::TransitionTimingFunction(list, _) => {
                self.seen = true;
                self.easings = Some(list.iter().map(|e| easing_of(e, diagnostics)).collect());
                true
            }
            Property::Unparsed(_) if matches!(id, PropertyId::TransitionTimingFunction(_)) => {
                let Some(easings) = parse_easings(p, diagnostics) else {
                    return false;
                };
                self.seen = true;
                self.easings = Some(easings);
                true
            }
            _ => false,
        }
    }

    /// Empty lists read as each longhand's initial value; `properties` has to say `all`.
    fn reset_to_initial(&mut self, id: &PropertyId) {
        self.seen = true;
        let all = matches!(id, PropertyId::Transition(_));
        if all || matches!(id, PropertyId::TransitionProperty(_)) {
            self.properties = Some(vec![vec![TransitionProperty::All]]);
        }
        if all || matches!(id, PropertyId::TransitionDuration(_)) {
            self.durations = Some(Vec::new());
        }
        if all || matches!(id, PropertyId::TransitionDelay(_)) {
            self.delays = Some(Vec::new());
        }
        if all || matches!(id, PropertyId::TransitionTimingFunction(_)) {
            self.easings = Some(Vec::new());
        }
        if all || id.name() == "transition-behavior" {
            self.behaviors = Some(Vec::new());
        }
    }

    pub(crate) fn finish(self) -> Option<Vec<TransitionSpec>> {
        if !self.seen {
            return None;
        }
        let entries = self
            .properties
            .unwrap_or_else(|| vec![vec![TransitionProperty::All]]);
        if entries.is_empty() {
            return Some(Vec::new());
        }
        let durations = self.durations.unwrap_or_default();
        let delays = self.delays.unwrap_or_default();
        let easings = self.easings.unwrap_or_default();
        let behaviors = self.behaviors.unwrap_or_default();

        fn pick<T: Copy + Default>(list: &[T], i: usize) -> T {
            if list.is_empty() {
                T::default()
            } else {
                list[i % list.len()]
            }
        }

        let mut out = Vec::new();
        for (i, props) in entries.iter().enumerate() {
            let d = pick(&durations, i);
            let delay = pick(&delays, i);
            let e = if easings.is_empty() {
                Easing::Ease
            } else {
                easings[i % easings.len()]
            };
            for property in props {
                out.push(TransitionSpec {
                    property: property.clone(),
                    duration: d,
                    delay,
                    easing: e,
                    allow_discrete: pick(&behaviors, i),
                });
            }
        }
        Some(out)
    }
}

/// `transition-property` reads any ident as a property name, so the keywords can arrive typed.
/// The cascade does not hand a parent's transitions down, so `inherit` and `revert` act as
/// `initial`, which is also what `unset` means for these properties.
fn is_css_wide_keyword(p: &Property) -> bool {
    crate::mapper::value_text(p).is_some_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "inherit" | "initial" | "unset" | "revert" | "revert-layer"
        )
    })
}

pub(crate) fn is_transition_id(id: &PropertyId) -> bool {
    matches!(
        id,
        PropertyId::Transition(_)
            | PropertyId::TransitionProperty(_)
            | PropertyId::TransitionDuration(_)
            | PropertyId::TransitionDelay(_)
            | PropertyId::TransitionTimingFunction(_)
    ) || id.name() == "transition-behavior"
}

enum Expansion {
    None,
    Props(Vec<TransitionProperty>),
}

pub(crate) type ParseError<'i> =
    lightningcss_parser::ParseError<'i, lightningcss::error::ParserError<'i>>;

fn parse_behavior<'i>(
    input: &mut lightningcss_parser::Parser<'i, '_>,
) -> Result<bool, ParseError<'i>> {
    let location = input.current_source_location();
    let ident = input.expect_ident_cloned()?;
    if ident.eq_ignore_ascii_case("normal") {
        Ok(false)
    } else if ident.eq_ignore_ascii_case("allow-discrete") {
        Ok(true)
    } else {
        Err(location.new_unexpected_token_error(lightningcss_parser::Token::Ident(ident)))
    }
}

enum TimingFunction {
    Css(EasingFunction),
    Spring(Spring),
}

impl TimingFunction {
    fn parse<'i>(input: &mut lightningcss_parser::Parser<'i, '_>) -> Result<Self, ParseError<'i>> {
        if let Ok(spring) = input.try_parse(spring::parse) {
            return Ok(Self::Spring(spring));
        }
        EasingFunction::parse(input).map(Self::Css)
    }

    fn resolve(&self, diagnostics: &mut Vec<String>) -> Easing {
        match self {
            Self::Css(easing) => easing_of(easing, diagnostics),
            Self::Spring(spring) => Easing::Spring(*spring),
        }
    }
}

/// `layout-transition`: how an element moves to the box a new layout gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayoutTransition {
    pub duration: Duration,
    pub easing: Easing,
    pub delay: Delay,
}

impl LayoutTransition {
    pub(crate) fn as_transition(&self) -> TransitionSpec {
        TransitionSpec {
            property: TransitionProperty::All,
            duration: self.duration,
            delay: self.delay,
            easing: self.easing,
            allow_discrete: false,
        }
    }
}

/// `none | <time> <timing-function>? <delay>?`; a spring that sets its own duration needs no time.
pub(crate) fn parse_layout_transition(
    value: &str,
    diagnostics: &mut Vec<String>,
) -> Option<Option<LayoutTransition>> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let mut input = lightningcss_parser::ParserInput::new(value);
    let mut input = lightningcss_parser::Parser::new(&mut input);
    parse_timing(&mut input, "layout-transition", true, diagnostics).map(Some)
}

static TEXT_TRANSITION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether any style ever turned `text-transition` on. Without one no text has to be watched.
pub fn uses_text_transition() -> bool {
    TEXT_TRANSITION.load(std::sync::atomic::Ordering::Relaxed)
}

/// `none | numeric <time> <timing-function>?`, the time as in [`parse_layout_transition`].
pub(crate) fn parse_text_transition(
    value: &str,
    diagnostics: &mut Vec<String>,
) -> Option<Option<LayoutTransition>> {
    if value.trim().eq_ignore_ascii_case("none") {
        return Some(None);
    }
    let mut input = lightningcss_parser::ParserInput::new(value);
    let mut input = lightningcss_parser::Parser::new(&mut input);
    input.expect_ident_matching("numeric").ok()?;
    let timing = parse_timing(&mut input, "text-transition", false, diagnostics)?;
    TEXT_TRANSITION.store(true, std::sync::atomic::Ordering::Relaxed);
    Some(Some(timing))
}

fn parse_timing(
    input: &mut lightningcss_parser::Parser<'_, '_>,
    what: &str,
    delays: bool,
    diagnostics: &mut Vec<String>,
) -> Option<LayoutTransition> {
    let (mut duration, mut delay, mut easing) = (None, None, None);
    while !input.is_exhausted() {
        if easing.is_none() {
            if let Ok(found) = input.try_parse(TimingFunction::parse) {
                easing = Some(found.resolve(diagnostics));
                continue;
            }
        }
        let slot = if duration.is_none() {
            &mut duration
        } else if delays && delay.is_none() {
            &mut delay
        } else {
            return None;
        };
        *slot = Some(input.try_parse(Time::parse).ok()?);
    }
    let easing = easing.unwrap_or(Easing::Ease);
    if duration.is_none() && easing.run_time(Duration::ZERO).is_zero() {
        return None;
    }
    Some(LayoutTransition {
        duration: duration.map_or(Duration::ZERO, |t| duration_of(&t, what, diagnostics)),
        easing,
        delay: delay.map_or(Delay::ZERO, |t| delay_of(&t, what, diagnostics)),
    })
}

/// A `*-timing-function` list with a `spring()` in it.
pub(crate) fn parse_easings(p: &Property, diagnostics: &mut Vec<String>) -> Option<Vec<Easing>> {
    let value = crate::mapper::value_text(p)?;
    let mut input = lightningcss_parser::ParserInput::new(&value);
    let list = lightningcss_parser::Parser::new(&mut input)
        .parse_comma_separated(TimingFunction::parse)
        .ok()?;
    Some(list.iter().map(|e| e.resolve(diagnostics)).collect())
}

fn parse_shorthand_entry<'i>(
    input: &mut lightningcss_parser::Parser<'i, '_>,
) -> Result<(PropertyId<'i>, Time, Time, TimingFunction, bool), ParseError<'i>> {
    let (mut property, mut duration, mut delay, mut easing, mut behavior) =
        (None, None, None, None, None);
    while !input.is_exhausted() {
        macro_rules! take {
            ($slot:ident, $parse:expr_2021) => {
                if $slot.is_none() {
                    if let Ok(value) = input.try_parse($parse) {
                        $slot = Some(value);
                        continue;
                    }
                }
            };
        }
        take!(duration, Time::parse);
        take!(easing, TimingFunction::parse);
        take!(delay, Time::parse);
        take!(behavior, parse_behavior);
        if property.is_some() {
            return Err(input.new_custom_error(lightningcss::error::ParserError::InvalidValue));
        }
        property = Some(PropertyId::parse(input)?);
    }
    if property.is_none() && duration.is_none() && easing.is_none() && behavior.is_none() {
        return Err(input.new_custom_error(lightningcss::error::ParserError::InvalidValue));
    }
    Ok((
        property.unwrap_or(PropertyId::All),
        duration.unwrap_or(Time::Seconds(0.0)),
        delay.unwrap_or(Time::Seconds(0.0)),
        easing.unwrap_or(TimingFunction::Css(EasingFunction::Ease)),
        behavior.unwrap_or_default(),
    ))
}

fn expand(id: &PropertyId) -> Expansion {
    use TransitionProperty::*;
    let name = id.name();
    let one = |p: TransitionProperty| Expansion::Props(vec![p]);
    match name {
        "none" => Expansion::None,
        "all" => one(All),
        "opacity" => one(Opacity),
        "color" => one(Color),
        "background" => Expansion::Props(vec![BackgroundColor, BackgroundImage]),
        "background-color" => one(BackgroundColor),
        "background-image" => one(BackgroundImage),
        "mask" | "mask-image" => one(MaskImage),
        "border" => Expansion::Props(vec![
            BorderColor,
            BorderTopWidth,
            BorderRightWidth,
            BorderBottomWidth,
            BorderLeftWidth,
        ]),
        "border-color" => one(BorderColor),
        "outline" => Expansion::Props(vec![OutlineColor, OutlineWidth]),
        "outline-color" => one(OutlineColor),
        "outline-width" => one(OutlineWidth),
        "outline-offset" => one(OutlineOffset),
        "border-width" => Expansion::Props(vec![
            BorderTopWidth,
            BorderRightWidth,
            BorderBottomWidth,
            BorderLeftWidth,
        ]),
        "border-top-width" => one(BorderTopWidth),
        "border-right-width" => one(BorderRightWidth),
        "border-bottom-width" => one(BorderBottomWidth),
        "border-left-width" => one(BorderLeftWidth),
        "display" => one(Display),
        "content-visibility" => one(ContentVisibility),
        "cursor" => one(Cursor),
        "flex-direction" => one(FlexDirection),
        "flex-wrap" => one(FlexWrap),
        "flex-flow" => Expansion::Props(vec![FlexDirection, FlexWrap]),
        "overflow" => Expansion::Props(vec![OverflowX, OverflowY]),
        "overflow-x" => one(OverflowX),
        "overflow-y" => one(OverflowY),
        "text-decoration-color" => one(TextDecorationColor),
        "text-shadow" => one(TextShadow),
        "box-shadow" => one(BoxShadow),
        "backdrop-filter" => one(BackdropFilter),
        "filter" => one(Filter),
        "fill" => one(Fill),
        "stroke" => one(Stroke),
        "width" => one(Width),
        "height" => one(Height),
        "min-width" => one(MinWidth),
        "min-height" => one(MinHeight),
        "max-width" => one(MaxWidth),
        "max-height" => one(MaxHeight),
        "padding" => Expansion::Props(vec![PaddingTop, PaddingRight, PaddingBottom, PaddingLeft]),
        "padding-top" => one(PaddingTop),
        "padding-right" => one(PaddingRight),
        "padding-bottom" => one(PaddingBottom),
        "padding-left" => one(PaddingLeft),
        "margin" => Expansion::Props(vec![MarginTop, MarginRight, MarginBottom, MarginLeft]),
        "margin-top" => one(MarginTop),
        "margin-right" => one(MarginRight),
        "margin-bottom" => one(MarginBottom),
        "margin-left" => one(MarginLeft),
        "padding-inline" => Expansion::Props(vec![PaddingLeft, PaddingRight]),
        "padding-block" => Expansion::Props(vec![PaddingTop, PaddingBottom]),
        "padding-inline-start" => one(PaddingLeft),
        "padding-inline-end" => one(PaddingRight),
        "padding-block-start" => one(PaddingTop),
        "padding-block-end" => one(PaddingBottom),
        "margin-inline" => Expansion::Props(vec![MarginLeft, MarginRight]),
        "margin-block" => Expansion::Props(vec![MarginTop, MarginBottom]),
        "margin-inline-start" => one(MarginLeft),
        "margin-inline-end" => one(MarginRight),
        "margin-block-start" => one(MarginTop),
        "margin-block-end" => one(MarginBottom),
        "border-radius" => Expansion::Props(vec![
            BorderTopLeftRadius,
            BorderTopRightRadius,
            BorderBottomRightRadius,
            BorderBottomLeftRadius,
        ]),
        "border-top-left-radius" => one(BorderTopLeftRadius),
        "border-top-right-radius" => one(BorderTopRightRadius),
        "border-bottom-right-radius" => one(BorderBottomRightRadius),
        "border-bottom-left-radius" => one(BorderBottomLeftRadius),
        "corner-shape" => Expansion::Props(vec![
            CornerTopLeftShape,
            CornerTopRightShape,
            CornerBottomRightShape,
            CornerBottomLeftShape,
        ]),
        "corner-top-left-shape" | "corner-start-start-shape" => one(CornerTopLeftShape),
        "corner-top-right-shape" | "corner-start-end-shape" => one(CornerTopRightShape),
        "corner-bottom-right-shape" | "corner-end-end-shape" => one(CornerBottomRightShape),
        "corner-bottom-left-shape" | "corner-end-start-shape" => one(CornerBottomLeftShape),
        "corner-top-shape" | "corner-block-start-shape" => {
            Expansion::Props(vec![CornerTopLeftShape, CornerTopRightShape])
        }
        "corner-bottom-shape" | "corner-block-end-shape" => {
            Expansion::Props(vec![CornerBottomLeftShape, CornerBottomRightShape])
        }
        "corner-left-shape" | "corner-inline-start-shape" => {
            Expansion::Props(vec![CornerTopLeftShape, CornerBottomLeftShape])
        }
        "corner-right-shape" | "corner-inline-end-shape" => {
            Expansion::Props(vec![CornerTopRightShape, CornerBottomRightShape])
        }
        "gap" => Expansion::Props(vec![RowGap, ColumnGap]),
        "row-gap" => one(RowGap),
        "column-gap" => one(ColumnGap),
        "font-size" => one(FontSize),
        "object-position" => one(ObjectPosition),
        "aspect-ratio" => one(AspectRatio),
        "translate" => one(Translate),
        "rotate" => one(Rotate),
        "scale" => one(Scale),
        "transform" => one(Transform),
        // lightningcss parses an unknown property id — including a custom property — into
        // `PropertyId::Custom`, whose `name()` keeps the leading dashes.
        "--shading" => one(Shading),
        "top" | "inset-block-start" => one(Top),
        "right" | "inset-inline-end" => one(Right),
        "bottom" | "inset-block-end" => one(Bottom),
        "left" | "inset-inline-start" => one(Left),
        "inset" => Expansion::Props(vec![Top, Right, Bottom, Left]),
        "inset-block" => Expansion::Props(vec![Top, Bottom]),
        "inset-inline" => Expansion::Props(vec![Left, Right]),
        other => one(Other(Rc::from(other))),
    }
}

pub(crate) fn animates(name: &str) -> bool {
    match expand(&PropertyId::from(name)) {
        Expansion::None => false,
        Expansion::Props(list) => TransitionProperty::keyframed().any(|p| list.contains(&p)),
    }
}

pub fn parse_easing(text: &str) -> Option<Easing> {
    use lightningcss::stylesheet::ParserOptions;
    let id = PropertyId::from("animation-timing-function");
    let property = Property::parse_string(id, text.trim(), ParserOptions::default()).ok()?;
    match &property {
        Property::Unparsed(_) => {
            let mut diagnostics = Vec::new();
            match parse_easings(&property, &mut diagnostics)?.as_slice() {
                [easing] if diagnostics.is_empty() => Some(*easing),
                _ => None,
            }
        }
        Property::AnimationTimingFunction(list, _) if list.len() == 1 => {
            let mut diagnostics = Vec::new();
            let easing = easing_of(&list[0], &mut diagnostics);
            diagnostics.is_empty().then_some(easing)
        }
        _ => None,
    }
}

pub(crate) fn duration_of(t: &Time, what: &str, diagnostics: &mut Vec<String>) -> Duration {
    let ms = t.to_ms();
    if !ms.is_finite() {
        diagnostics.push(format!("non-finite {what} treated as 0s"));
        return Duration::ZERO;
    }
    if ms < 0.0 {
        diagnostics.push(format!(
            "negative {what} ({ms}ms) is not supported yet (v1) — clamped to 0s"
        ));
        return Duration::ZERO;
    }
    // `transition-delay: 9999999s` is an idiom for "never"; the cap says the same.
    Duration::from_secs_f64((ms as f64 / 1000.0).min(MAX_TIME_SECS))
}

pub(crate) fn delay_of(t: &Time, what: &str, diagnostics: &mut Vec<String>) -> Delay {
    let ms = t.to_ms();
    if !ms.is_finite() {
        diagnostics.push(format!("non-finite {what} treated as 0s"));
        return Delay::ZERO;
    }
    Delay::from_secs_f64(ms as f64 / 1000.0)
}

/// A signed `transition-delay` / `animation-delay`: a negative one starts the timeline that far in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Delay {
    nanos: i64,
}

impl Delay {
    pub const ZERO: Delay = Delay { nanos: 0 };

    pub fn from_secs_f64(secs: f64) -> Self {
        let secs = secs.clamp(-MAX_TIME_SECS, MAX_TIME_SECS);
        Delay {
            nanos: (secs * 1e9).round() as i64,
        }
    }

    pub fn is_zero(self) -> bool {
        self.nanos == 0
    }

    pub fn as_secs_f64(self) -> f64 {
        self.nanos as f64 / 1e9
    }

    /// The wait before the timeline starts; zero when negative.
    pub fn wait(self) -> Duration {
        Duration::from_nanos(self.nanos.max(0) as u64)
    }

    /// How far into the timeline it starts; zero when positive.
    pub fn skip(self) -> Duration {
        Duration::from_nanos(self.nanos.min(0).unsigned_abs())
    }

    /// The time into the timeline `elapsed` after the start, `None` while still waiting.
    pub fn active(self, elapsed: Duration) -> Option<Duration> {
        let wait = self.wait();
        (elapsed >= wait).then(|| elapsed - wait + self.skip())
    }

    /// `run` measured from the start, so less the skipped part.
    pub fn end_after(self, run: Duration) -> Option<Duration> {
        Some(self.wait().checked_add(run)?.saturating_sub(self.skip()))
    }
}

impl From<Duration> for Delay {
    fn from(d: Duration) -> Self {
        Delay::from_secs_f64(d.as_secs_f64())
    }
}

pub(crate) const MAX_TIME_SECS: f64 = 1.0e9;

pub(crate) fn easing_of(e: &EasingFunction, diagnostics: &mut Vec<String>) -> Easing {
    match e {
        EasingFunction::Linear => Easing::Linear,
        EasingFunction::Ease => Easing::Ease,
        EasingFunction::EaseIn => Easing::EaseIn,
        EasingFunction::EaseOut => Easing::EaseOut,
        EasingFunction::EaseInOut => Easing::EaseInOut,
        EasingFunction::CubicBezier { x1, y1, x2, y2 } => {
            if !(0.0..=1.0).contains(x1) || !(0.0..=1.0).contains(x2) {
                diagnostics.push(format!(
                    "cubic-bezier x control points must be within 0..1 ({x1}, {x2}) — clamped"
                ));
            }
            Easing::CubicBezier(x1.clamp(0.0, 1.0), *y1, x2.clamp(0.0, 1.0), *y2)
        }
        EasingFunction::Steps { count, position } => {
            let position = match position {
                CssStepPosition::Start => StepPosition::JumpStart,
                CssStepPosition::End => StepPosition::JumpEnd,
                CssStepPosition::JumpNone => StepPosition::JumpNone,
                CssStepPosition::JumpBoth => StepPosition::JumpBoth,
            };
            let mut count = (*count).max(1) as u32;
            if position == StepPosition::JumpNone && count < 2 {
                diagnostics.push("steps(<2, jump-none) is invalid CSS — treated as 2".into());
                count = 2;
            }
            Easing::Steps(count, position)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lightningcss::declaration::DeclarationBlock;
    use lightningcss::stylesheet::ParserOptions;

    fn parse(body: &str) -> (Option<Vec<TransitionSpec>>, Vec<String>) {
        let mut diagnostics = Vec::new();
        let block = DeclarationBlock::parse_string(body, ParserOptions::default())
            .expect("declaration block parses");
        let mut collector = Collector::default();
        for p in block
            .declarations
            .iter()
            .chain(block.important_declarations.iter())
        {
            assert!(
                collector.take(p, &mut diagnostics),
                "non-transition property in test body: {p:?}"
            );
        }
        (collector.finish(), diagnostics)
    }

    fn specs(body: &str) -> Vec<TransitionSpec> {
        parse(body).0.expect("block declared a transition")
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn shorthand_single_property() {
        let s = specs("transition: opacity 200ms ease-in 50ms");
        assert_eq!(
            s,
            vec![TransitionSpec {
                property: TransitionProperty::Opacity,
                duration: ms(200),
                delay: ms(50).into(),
                easing: Easing::EaseIn,
                allow_discrete: false,
            }]
        );
    }

    #[test]
    fn css_wide_keywords_are_not_property_names() {
        let props = |body: &str| -> Vec<TransitionProperty> {
            specs(body).into_iter().map(|s| s.property).collect()
        };
        for keyword in ["initial", "unset", "inherit", "revert"] {
            assert_eq!(
                props(&format!(
                    "transition-property: opacity; transition-duration: 1s; \
                     transition-property: {keyword}"
                )),
                vec![TransitionProperty::All]
            );
        }
        let reset = specs("transition: opacity 1s; transition: inherit");
        assert_eq!(reset.len(), 1);
        assert_eq!(reset[0].property, TransitionProperty::All);
        assert_eq!(reset[0].duration, Duration::ZERO);
    }

    #[test]
    fn logical_margin_and_padding_names_transition_their_physical_sides() {
        let props = |body: &str| -> Vec<TransitionProperty> {
            specs(body).into_iter().map(|s| s.property).collect()
        };
        use TransitionProperty::*;
        assert_eq!(
            props("transition: margin-inline 1s"),
            vec![MarginLeft, MarginRight]
        );
        assert_eq!(
            props("transition: padding-block 1s"),
            vec![PaddingTop, PaddingBottom]
        );
        assert_eq!(props("transition: margin-inline-end 1s"), vec![MarginRight]);
        assert_eq!(
            props("transition: padding-block-start 1s"),
            vec![PaddingTop]
        );
    }

    #[test]
    fn shorthand_defaults_to_all_with_ease() {
        let s = specs("transition: 300ms");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].property, TransitionProperty::All);
        assert_eq!(s[0].duration, ms(300));
        assert_eq!(s[0].delay, Delay::ZERO);
        assert_eq!(s[0].easing, Easing::Ease);
    }

    #[test]
    fn shorthand_comma_list() {
        let s = specs("transition: opacity 1s linear, color 2s ease-out 100ms");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].property, TransitionProperty::Opacity);
        assert_eq!(s[0].duration, Duration::from_secs(1));
        assert_eq!(s[0].easing, Easing::Linear);
        assert_eq!(s[1].property, TransitionProperty::Color);
        assert_eq!(s[1].duration, Duration::from_secs(2));
        assert_eq!(s[1].delay, ms(100).into());
        assert_eq!(s[1].easing, Easing::EaseOut);
    }

    #[test]
    fn longhands_zip_and_cycle() {
        let s = specs(
            "transition-property: opacity, color, width; \
             transition-duration: 100ms, 200ms; \
             transition-delay: 10ms; \
             transition-timing-function: linear, ease-in",
        );
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].duration, ms(100));
        assert_eq!(s[1].duration, ms(200));
        assert_eq!(s[2].duration, ms(100));
        assert!(s.iter().all(|x| x.delay == ms(10).into()));
        assert_eq!(s[2].easing, Easing::Linear);
    }

    #[test]
    fn duration_only_longhand_means_all() {
        let s = specs("transition-duration: 250ms");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].property, TransitionProperty::All);
        assert_eq!(s[0].duration, ms(250));
    }

    #[test]
    fn transition_none_clears() {
        assert_eq!(specs("transition: none"), Vec::new());
        assert_eq!(specs("transition-property: none"), Vec::new());
    }

    #[test]
    fn shorthand_resets_earlier_longhands() {
        let s = specs("transition-duration: 5s; transition: opacity 100ms");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].duration, ms(100));
    }

    #[test]
    fn longhand_after_shorthand_overrides_component() {
        let s = specs("transition: opacity 100ms; transition-duration: 900ms");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].property, TransitionProperty::Opacity);
        assert_eq!(s[0].duration, ms(900));
    }

    #[test]
    fn shorthand_names_expand_to_longhands() {
        let s = specs("transition: padding 100ms, border-radius 200ms, gap 300ms");
        let names: Vec<&str> = s.iter().map(|x| x.property.name()).collect();
        assert_eq!(
            names,
            vec![
                "padding-top",
                "padding-right",
                "padding-bottom",
                "padding-left",
                "border-top-left-radius",
                "border-top-right-radius",
                "border-bottom-right-radius",
                "border-bottom-left-radius",
                "row-gap",
                "column-gap",
            ]
        );
        assert!(s[..4].iter().all(|x| x.duration == ms(100)));
        assert!(s[4..8].iter().all(|x| x.duration == ms(200)));
        assert!(s[8..].iter().all(|x| x.duration == ms(300)));
    }

    #[test]
    fn a_huge_time_is_capped_and_stays_addable() {
        let s = specs("transition: opacity 1e20s 1e20s");
        assert_eq!(s[0].duration, Duration::from_secs(1_000_000_000));
        assert_eq!(s[0].delay, Duration::from_secs(1_000_000_000).into());
        let _ = std::time::Instant::now() + s[0].delay.wait() + s[0].duration;
    }

    #[test]
    fn a_negative_delay_is_kept() {
        let (s, _) = parse("transition: opacity 1s -200ms");
        assert_eq!(s.unwrap()[0].delay.skip(), ms(200));
    }

    #[test]
    fn spec_for_prefers_the_last_matching_entry() {
        let s = specs("transition: all 1s, opacity 2s");
        let opacity = spec_for(&s, &TransitionProperty::Opacity).unwrap();
        assert_eq!(opacity.duration, Duration::from_secs(2));
        let color = spec_for(&s, &TransitionProperty::Color).unwrap();
        assert_eq!(color.duration, Duration::from_secs(1));
        assert!(spec_for(&s, &TransitionProperty::Width).is_some());
    }

    #[test]
    fn covered_expands_all_and_skips_unsupported() {
        let s = specs("transition: all 1s, transform 1s");
        assert_eq!(covered(&s).len(), ANIMATABLE_COUNT);
        let s = specs("transition: cursor 1s");
        assert!(covered(&s).is_empty());
        let s = specs("transition: transform 1s");
        assert_eq!(covered(&s), vec![TransitionProperty::Transform]);
        let s = specs("transition: opacity 1s, opacity 2s");
        assert_eq!(covered(&s), vec![TransitionProperty::Opacity]);
    }

    #[test]
    fn border_widths_transition_and_overflow_does_not() {
        let s = specs("transition: border-width 1s, overflow 1s");
        assert_eq!(
            covered(&s),
            vec![
                TransitionProperty::BorderTopWidth,
                TransitionProperty::BorderRightWidth,
                TransitionProperty::BorderBottomWidth,
                TransitionProperty::BorderLeftWidth,
            ]
        );
        assert!(!covered(&specs("transition: all 1s")).contains(&TransitionProperty::OverflowX));
        assert!(animates("overflow") && animates("border-top-width"));
    }

    const EPS: f32 = 1e-3;

    #[test]
    fn script_easing_keeps_double_progress_and_step_boundaries() {
        let progress = 0.123456789123;
        assert_eq!(Easing::Linear.eval_f64(progress), progress);
        let step = Easing::Steps(10, StepPosition::JumpEnd);
        assert_eq!(step.eval_f64(0.3 - 1e-12), 0.2);
        assert_eq!(step.eval_f64(0.3), 0.3);
        assert!(
            (Easing::Ease.eval_f64(0.5) - Easing::CubicBezier(0.25, 0.1, 0.25, 1.0).eval_f64(0.5))
                .abs()
                < 1e-8
        );
    }

    #[test]
    fn easing_endpoints_are_exact() {
        for e in [
            Easing::Linear,
            Easing::Ease,
            Easing::EaseIn,
            Easing::EaseOut,
            Easing::EaseInOut,
            Easing::CubicBezier(0.7, -0.4, 0.3, 1.4),
        ] {
            assert_eq!(e.eval(0.0), 0.0, "{e:?}");
            assert_eq!(e.eval(1.0), 1.0, "{e:?}");
        }
    }

    #[test]
    fn cubic_bezier_matches_known_values() {
        assert!((Easing::Ease.eval(0.5) - 0.802_4).abs() < EPS);
        assert!((Easing::EaseIn.eval(0.5) - 0.315_4).abs() < EPS);
        assert!((Easing::EaseOut.eval(0.5) - 0.684_6).abs() < EPS);
        assert!((Easing::EaseInOut.eval(0.5) - 0.5).abs() < EPS);
        for t in [0.1, 0.25, 0.5, 0.75, 0.9] {
            assert!(
                (Easing::Ease.eval(t) - Easing::CubicBezier(0.25, 0.1, 0.25, 1.0).eval(t)).abs()
                    < 1e-5
            );
        }
    }

    #[test]
    fn cubic_bezier_identity_and_monotonicity() {
        let identity = Easing::CubicBezier(1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0);
        for i in 0..=20 {
            let t = i as f32 / 20.0;
            assert!((identity.eval(t) - t).abs() < EPS, "t={t}");
        }
        let mut prev = -1.0;
        for i in 0..=100 {
            let v = Easing::Ease.eval(i as f32 / 100.0);
            assert!(v >= prev - 1e-6, "ease is not monotonic at {i}");
            prev = v;
        }
    }

    #[test]
    fn cubic_bezier_solver_agrees_with_brute_force() {
        let (x1, y1, x2, y2) = (0.68, -0.55, 0.265, 1.55);
        let curve = Easing::CubicBezier(x1, y1, x2, y2);
        for i in 1..100 {
            let x = i as f64 / 100.0;
            let mut best = (f64::MAX, 0.0f64);
            for j in 0..=200_000 {
                let s = j as f64 / 200_000.0;
                let d = (bezier(x1 as f64, x2 as f64, s) - x).abs();
                if d < best.0 {
                    best = (d, s);
                }
            }
            let reference = bezier(y1 as f64, y2 as f64, best.1);
            assert!(
                (curve.eval_f64(x) - reference).abs() < 2e-3,
                "x={x}: {} vs {reference}",
                curve.eval_f64(x)
            );
        }
    }

    #[test]
    fn cubic_bezier_can_overshoot() {
        let overshoot = Easing::CubicBezier(0.34, 1.56, 0.64, 1.0);
        assert!((1..100).any(|i| overshoot.eval(i as f32 / 100.0) > 1.0));
    }

    #[test]
    fn steps_follow_the_css_algorithm() {
        let start = Easing::Steps(4, StepPosition::JumpStart);
        assert_eq!(start.eval(0.0), 0.25);
        assert_eq!(start.eval(0.24), 0.25);
        assert_eq!(start.eval(0.26), 0.5);
        assert_eq!(start.eval(1.0), 1.0);

        let end = Easing::Steps(4, StepPosition::JumpEnd);
        assert_eq!(end.eval(0.0), 0.0);
        assert_eq!(end.eval(0.24), 0.0);
        assert_eq!(end.eval(0.26), 0.25);
        assert_eq!(end.eval(0.99), 0.75);
        assert_eq!(end.eval(1.0), 1.0);

        let none = Easing::Steps(3, StepPosition::JumpNone);
        assert_eq!(none.eval(0.0), 0.0);
        assert_eq!(none.eval(0.5), 0.5);
        assert_eq!(none.eval(1.0), 1.0);

        let both = Easing::Steps(3, StepPosition::JumpBoth);
        assert!((both.eval(0.0) - 0.25).abs() < 1e-6);
        assert!((both.eval(0.5) - 0.5).abs() < 1e-6);
        assert_eq!(both.eval(1.0), 1.0);
    }

    #[test]
    fn step_keywords_and_invalid_counts() {
        let s = specs("transition: opacity 1s step-start");
        assert_eq!(s[0].easing, Easing::Steps(1, StepPosition::JumpStart));
        let s = specs("transition: opacity 1s step-end");
        assert_eq!(s[0].easing, Easing::Steps(1, StepPosition::JumpEnd));

        let (s, _) = parse("transition: opacity 1s steps(1, jump-none)");
        assert_eq!(
            s.unwrap()[0].easing,
            Easing::Steps(2, StepPosition::JumpNone)
        );
    }

    #[test]
    fn out_of_range_bezier_x_is_clamped() {
        let (s, _) = parse("transition: opacity 1s cubic-bezier(1.5, 0, -0.2, 1)");
        assert_eq!(
            s.unwrap()[0].easing,
            Easing::CubicBezier(1.0, 0.0, 0.0, 1.0)
        );
    }
}
