//! Scroll-driven animations: `animation-timeline`, `animation-range`, `scroll-timeline`,
//! `view-timeline` and `timeline-scope`, and the maths from a scroll position to progress. The
//! renderer (`sk_tree::timeline`) finds the boxes. Writing mode is always horizontal-tb, left to
//! right: block is y, inline is x.

use std::borrow::Cow;
use std::rc::Rc;

use lightningcss::error::ParserError;
use lightningcss::traits::Parse as _;
use lightningcss::values::length::{LengthPercentage, LengthPercentageOrAuto};
use lightningcss_parser::{ParseError as CssParseError, Parser, ParserInput, Token};

use crate::snap::ScrollInset;

type Fail<'i> = CssParseError<'i, ParserError<'i>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TimelineAxis {
    #[default]
    Block,
    Inline,
    X,
    Y,
}

impl TimelineAxis {
    pub fn from_css(text: &str) -> Option<Self> {
        list(text, |input| axis(input))?.pop()
    }

    pub fn horizontal(self) -> bool {
        matches!(self, TimelineAxis::Inline | TimelineAxis::X)
    }

    pub fn as_css(self) -> &'static str {
        match self {
            TimelineAxis::Block => "block",
            TimelineAxis::Inline => "inline",
            TimelineAxis::X => "x",
            TimelineAxis::Y => "y",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scroller {
    Root,
    #[default]
    Nearest,
    Own,
}

/// A node a script's timeline holds on to. A freed node's id goes to a later one, which has another
/// `mark`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeldNode {
    pub id: u32,
    pub mark: u64,
}

/// The boxes a `ScrollTimeline` or a `ViewTimeline` object was made from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScriptTimeline {
    Scroll {
        source: HeldNode,
        axis: TimelineAxis,
    },
    View {
        subject: HeldNode,
        axis: TimelineAxis,
        inset: ViewInset,
    },
}

/// `view-timeline-inset`: the start and the end edge.
pub type ViewInset = [ScrollInset; 2];

pub const NO_INSET: ViewInset = [ScrollInset::Auto; 2];

#[derive(Clone, Debug, Default, PartialEq)]
pub enum AnimationTimeline {
    /// The document timeline.
    #[default]
    Auto,
    None,
    Named(Rc<str>),
    Scroll {
        scroller: Scroller,
        axis: TimelineAxis,
    },
    View {
        axis: TimelineAxis,
        inset: ViewInset,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RangeName {
    Cover,
    Contain,
    Entry,
    Exit,
    EntryCrossing,
    ExitCrossing,
    Scroll,
}

impl RangeName {
    const ALL: [(RangeName, &'static str); 7] = [
        (RangeName::Cover, "cover"),
        (RangeName::Contain, "contain"),
        (RangeName::Entry, "entry"),
        (RangeName::Exit, "exit"),
        (RangeName::EntryCrossing, "entry-crossing"),
        (RangeName::ExitCrossing, "exit-crossing"),
        (RangeName::Scroll, "scroll"),
    ];

    pub fn from_css(text: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(text))
            .map(|&(range, _)| range)
    }

    pub fn as_css(self) -> &'static str {
        Self::ALL[self as usize].1
    }
}

/// One end of `animation-range`. Without a name the offset is measured on the whole timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeEdge {
    pub name: Option<RangeName>,
    pub fraction: f32,
    pub px: f32,
}

/// `animation-range-start` and `animation-range-end`; `None` is `normal`.
pub type AnimationRange = [Option<RangeEdge>; 2];

/// The offset of a keyframe selector `<range> <percentage>`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RangeOffset {
    pub name: RangeName,
    pub fraction: f32,
}

impl RangeOffset {
    pub fn from_css(text: &str) -> Option<Self> {
        let (name, percentage) = text.trim().split_once(|c: char| c.is_ascii_whitespace())?;
        let percentage: f32 = percentage.trim().strip_suffix('%')?.parse().ok()?;
        Some(Self {
            name: RangeName::from_css(name)?,
            fraction: percentage / 100.0,
        })
    }

    pub fn to_css(&self) -> String {
        format!("{} {}%", self.name.as_css(), percentage(self.fraction))
    }
}

/// A keyframe selector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum KeyframeOffset {
    At(f64),
    Range(RangeOffset),
}

impl KeyframeOffset {
    pub fn from_css(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("from") {
            return Some(Self::At(0.0));
        }
        if text.eq_ignore_ascii_case("to") {
            return Some(Self::At(1.0));
        }
        match text.strip_suffix('%').map(str::parse::<f64>) {
            Some(Ok(percentage)) => Some(Self::At(percentage / 100.0)),
            _ => RangeOffset::from_css(text).map(Self::Range),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineScope {
    None,
    All,
    Names(Rc<[Rc<str>]>),
}

impl TimelineScope {
    pub fn covers(&self, name: &str) -> bool {
        match self {
            TimelineScope::None => false,
            TimelineScope::All => true,
            TimelineScope::Names(names) => names.iter().any(|n| &**n == name),
        }
    }
}

/// `fraction` in percent, without the digits its storage as an `f32` adds.
pub fn percentage(fraction: f32) -> f64 {
    (f64::from(fraction) * 1e6).round() / 1e4
}

fn length_css(px: f32, fraction: f32) -> String {
    if fraction == 0.0 {
        format!("{px}px")
    } else if px == 0.0 {
        format!("{}%", percentage(fraction))
    } else {
        let sign = if px < 0.0 { '-' } else { '+' };
        format!("calc({}% {sign} {}px)", percentage(fraction), px.abs())
    }
}

fn inset_css([start, end]: &ViewInset) -> String {
    let edge = |edge: &ScrollInset| match *edge {
        ScrollInset::Auto => "auto".to_owned(),
        ScrollInset::Length { px, fraction } => length_css(px, fraction),
    };
    if start == end {
        edge(start)
    } else {
        format!("{} {}", edge(start), edge(end))
    }
}

/// The offset of `edge` within its range.
pub fn offset_css(edge: &RangeEdge) -> String {
    length_css(edge.px, edge.fraction)
}

/// The computed value of `animation-range-start` (`default` 0) or `animation-range-end` (1).
pub fn range_edge_css(edge: &Option<RangeEdge>, default: f32) -> String {
    let Some(edge) = edge else {
        return "normal".into();
    };
    let offset = length_css(edge.px, edge.fraction);
    match edge.name {
        None => offset,
        Some(name) if edge.px == 0.0 && edge.fraction == default => name.as_css().into(),
        Some(name) => format!("{} {offset}", name.as_css()),
    }
}

/// The computed value of `animation-range`, for one animation.
pub fn range_css([start, end]: &AnimationRange) -> String {
    let first = range_edge_css(start, 0.0);
    let implied = start.filter(|s| s.name.is_some()).map(|s| RangeEdge {
        fraction: 1.0,
        px: 0.0,
        ..s
    });
    if *end == implied {
        first
    } else {
        format!("{first} {}", range_edge_css(end, 1.0))
    }
}

impl AnimationTimeline {
    pub fn to_css(&self) -> String {
        let call = |name: &str, args: [String; 2]| {
            let args: Vec<_> = args.into_iter().filter(|a| !a.is_empty()).collect();
            format!("{name}({})", args.join(" "))
        };
        let on = |axis: &TimelineAxis| match axis {
            TimelineAxis::Block => String::new(),
            axis => axis.as_css().to_owned(),
        };
        match self {
            AnimationTimeline::Auto => "auto".into(),
            AnimationTimeline::None => "none".into(),
            AnimationTimeline::Named(name) => name.to_string(),
            AnimationTimeline::Scroll { scroller, axis } => {
                let scroller = match scroller {
                    Scroller::Root => "root",
                    Scroller::Nearest => "",
                    Scroller::Own => "self",
                };
                call("scroll", [scroller.into(), on(axis)])
            }
            AnimationTimeline::View { axis, inset } => {
                let inset = if *inset == NO_INSET {
                    String::new()
                } else {
                    inset_css(inset)
                };
                call("view", [on(axis), inset])
            }
        }
    }
}

type Names = Rc<[Option<Rc<str>>]>;

/// The timelines a box declares, longhand by longhand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimelinePatch {
    pub scroll_names: Option<Names>,
    pub scroll_axes: Option<Rc<[TimelineAxis]>>,
    pub view_names: Option<Names>,
    pub view_axes: Option<Rc<[TimelineAxis]>>,
    pub view_insets: Option<Rc<[ViewInset]>>,
    pub scope: Option<TimelineScope>,
}

/// A named timeline as its box declares it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Declared {
    Scroll {
        axis: TimelineAxis,
    },
    View {
        axis: TimelineAxis,
        inset: ViewInset,
    },
}

impl TimelinePatch {
    pub(crate) fn refine(&mut self, other: &Self) {
        macro_rules! field {
            ($($field:ident),*) => {
                $(if other.$field.is_some() {
                    self.$field = other.$field.clone();
                })*
            };
        }
        field!(
            scroll_names,
            scroll_axes,
            view_names,
            view_axes,
            view_insets,
            scope
        );
    }

    /// Whether the box names a timeline or scopes one.
    pub fn declares(&self) -> bool {
        let named = |names: &Option<Names>| names.iter().any(|n| n.iter().any(Option::is_some));
        named(&self.scroll_names)
            || named(&self.view_names)
            || !matches!(self.scope, None | Some(TimelineScope::None))
    }

    /// The timeline this box declares as `name`: the last one wins, scroll before view.
    pub fn find(&self, name: &str) -> Option<Declared> {
        let last = |names: &Option<Names>| {
            names
                .as_deref()?
                .iter()
                .rposition(|n| n.as_deref() == Some(name))
        };
        if let Some(i) = last(&self.scroll_names) {
            return Some(Declared::Scroll {
                axis: cycle(&self.scroll_axes, i).unwrap_or_default(),
            });
        }
        last(&self.view_names).map(|i| Declared::View {
            axis: cycle(&self.view_axes, i).unwrap_or_default(),
            inset: cycle(&self.view_insets, i).unwrap_or(NO_INSET),
        })
    }

    /// The computed value of one of the longhands, `None` for any other name.
    pub fn computed(&self, property: &str) -> Option<String> {
        fn join<T>(list: Option<&[T]>, initial: &str, css: impl Fn(&T) -> String) -> String {
            match list {
                Some(list) if !list.is_empty() => {
                    list.iter().map(css).collect::<Vec<_>>().join(", ")
                }
                _ => initial.into(),
            }
        }
        let names = |names: &Option<Names>| {
            join(names.as_deref(), "none", |n| {
                n.as_deref().unwrap_or("none").into()
            })
        };
        let axes = |axes: &Option<Rc<[TimelineAxis]>>| {
            join(axes.as_deref(), "block", |axis| axis.as_css().into())
        };
        Some(match property {
            "scroll-timeline-name" => names(&self.scroll_names),
            "scroll-timeline-axis" => axes(&self.scroll_axes),
            "view-timeline-name" => names(&self.view_names),
            "view-timeline-axis" => axes(&self.view_axes),
            "view-timeline-inset" => join(self.view_insets.as_deref(), "auto", inset_css),
            "timeline-scope" => match &self.scope {
                None | Some(TimelineScope::None) => "none".into(),
                Some(TimelineScope::All) => "all".into(),
                Some(TimelineScope::Names(names)) => names.join(", "),
            },
            _ => return None,
        })
    }

    pub fn scopes(&self, name: &str) -> bool {
        self.scope.as_ref().is_some_and(|scope| scope.covers(name))
    }
}

fn cycle<T: Copy>(list: &Option<Rc<[T]>>, i: usize) -> Option<T> {
    let list = list.as_deref().filter(|l| !l.is_empty())?;
    Some(list[i % list.len()])
}

fn axis<'i>(input: &mut Parser<'i, '_>) -> Result<TimelineAxis, Fail<'i>> {
    let location = input.current_source_location();
    let word = input.expect_ident()?.clone();
    Ok(match &*word.to_ascii_lowercase() {
        "block" => TimelineAxis::Block,
        "inline" => TimelineAxis::Inline,
        "x" => TimelineAxis::X,
        "y" => TimelineAxis::Y,
        _ => return Err(location.new_unexpected_token_error(Token::Ident(word))),
    })
}

fn dashed<'i>(input: &mut Parser<'i, '_>) -> Result<Rc<str>, Fail<'i>> {
    let location = input.current_source_location();
    let word = input.expect_ident()?.clone();
    if word.starts_with("--") && word.len() > 2 {
        Ok(word.as_ref().into())
    } else {
        Err(location.new_unexpected_token_error(Token::Ident(word)))
    }
}

fn name<'i>(input: &mut Parser<'i, '_>) -> Result<Option<Rc<str>>, Fail<'i>> {
    if input.try_parse(|i| i.expect_ident_matching("none")).is_ok() {
        return Ok(None);
    }
    dashed(input).map(Some)
}

fn inset_edge<'i>(input: &mut Parser<'i, '_>) -> Result<ScrollInset, Fail<'i>> {
    let value = LengthPercentageOrAuto::parse(input)?;
    crate::snap::inset(&value)
        .ok_or_else(|| input.new_custom_error::<_, ParserError>(ParserError::InvalidValue))
}

fn inset<'i>(input: &mut Parser<'i, '_>) -> Result<ViewInset, Fail<'i>> {
    let start = inset_edge(input)?;
    let end = input.try_parse(inset_edge).unwrap_or(start);
    Ok([start, end])
}

/// `<axis> || <inset>`, in either order.
fn axis_and_inset<'i>(input: &mut Parser<'i, '_>) -> Result<(TimelineAxis, ViewInset), Fail<'i>> {
    let (mut on, mut by) = (None, None);
    while !input.is_exhausted() {
        if on.is_none() {
            if let Ok(value) = input.try_parse(axis) {
                on = Some(value);
                continue;
            }
        }
        if by.is_none() {
            if let Ok(value) = input.try_parse(inset) {
                by = Some(value);
                continue;
            }
        }
        return Err(input.new_error_for_next_token());
    }
    Ok((on.unwrap_or_default(), by.unwrap_or(NO_INSET)))
}

fn scroll_arguments<'i>(input: &mut Parser<'i, '_>) -> Result<(Scroller, TimelineAxis), Fail<'i>> {
    fn scroller<'i>(input: &mut Parser<'i, '_>) -> Result<Scroller, Fail<'i>> {
        let location = input.current_source_location();
        let word = input.expect_ident()?.clone();
        Ok(match &*word.to_ascii_lowercase() {
            "root" => Scroller::Root,
            "nearest" => Scroller::Nearest,
            "self" => Scroller::Own,
            _ => return Err(location.new_unexpected_token_error(Token::Ident(word))),
        })
    }
    let (mut of, mut on) = (None, None);
    while !input.is_exhausted() {
        if of.is_none() {
            if let Ok(value) = input.try_parse(scroller) {
                of = Some(value);
                continue;
            }
        }
        if on.is_none() {
            if let Ok(value) = input.try_parse(axis) {
                on = Some(value);
                continue;
            }
        }
        return Err(input.new_error_for_next_token());
    }
    Ok((of.unwrap_or_default(), on.unwrap_or_default()))
}

fn timeline<'i>(input: &mut Parser<'i, '_>) -> Result<AnimationTimeline, Fail<'i>> {
    if let Ok(name) = input.try_parse(dashed) {
        return Ok(AnimationTimeline::Named(name));
    }
    let location = input.current_source_location();
    match input.next()?.clone() {
        Token::Ident(word) if word.eq_ignore_ascii_case("auto") => Ok(AnimationTimeline::Auto),
        Token::Ident(word) if word.eq_ignore_ascii_case("none") => Ok(AnimationTimeline::None),
        Token::Function(f) if f.eq_ignore_ascii_case("scroll") => input
            .parse_nested_block(scroll_arguments)
            .map(|(scroller, axis)| AnimationTimeline::Scroll { scroller, axis }),
        Token::Function(f) if f.eq_ignore_ascii_case("view") => input
            .parse_nested_block(axis_and_inset)
            .map(|(axis, inset)| AnimationTimeline::View { axis, inset }),
        token => Err(location.new_unexpected_token_error(token)),
    }
}

fn length_percentage<'i>(input: &mut Parser<'i, '_>) -> Result<(f32, f32), Fail<'i>> {
    let value = LengthPercentage::parse(input)?;
    match crate::snap::inset(&LengthPercentageOrAuto::LengthPercentage(value)) {
        Some(ScrollInset::Length { px, fraction }) => Ok((px, fraction)),
        _ => Err(input.new_custom_error::<_, ParserError>(ParserError::InvalidValue)),
    }
}

fn edge<'i>(input: &mut Parser<'i, '_>, default: f32) -> Result<Option<RangeEdge>, Fail<'i>> {
    if input
        .try_parse(|i| i.expect_ident_matching("normal"))
        .is_ok()
    {
        return Ok(None);
    }
    if let Ok((px, fraction)) = input.try_parse(length_percentage) {
        return Ok(Some(RangeEdge {
            name: None,
            fraction,
            px,
        }));
    }
    let location = input.current_source_location();
    let word = input.expect_ident()?.clone();
    let Some(name) = RangeName::from_css(&word) else {
        return Err(location.new_unexpected_token_error(Token::Ident(word)));
    };
    let (px, fraction) = input.try_parse(length_percentage).unwrap_or((0.0, default));
    Ok(Some(RangeEdge {
        name: Some(name),
        fraction,
        px,
    }))
}

fn range<'i>(input: &mut Parser<'i, '_>) -> Result<AnimationRange, Fail<'i>> {
    let start = edge(input, 0.0)?;
    let end = input.try_parse(|i| edge(i, 1.0)).unwrap_or_else(|_| {
        start.filter(|s| s.name.is_some()).map(|s| RangeEdge {
            name: s.name,
            fraction: 1.0,
            px: 0.0,
        })
    });
    Ok([start, end])
}

fn list<T>(
    value: &str,
    item: impl for<'i> FnMut(&mut Parser<'i, '_>) -> Result<T, Fail<'i>>,
) -> Option<Vec<T>> {
    let mut source = ParserInput::new(value);
    let mut parser = Parser::new(&mut source);
    let items = parser.parse_comma_separated(item).ok()?;
    parser.expect_exhausted().ok()?;
    Some(items)
}

/// What a CSS-wide keyword other than `inherit` leaves of a property that does not inherit.
fn resets(value: &str) -> bool {
    matches!(
        &*value.trim().to_ascii_lowercase(),
        "initial" | "unset" | "revert" | "revert-layer"
    )
}

pub(crate) fn parse_timelines(value: &str) -> Option<Vec<AnimationTimeline>> {
    if resets(value) {
        return Some(vec![AnimationTimeline::Auto]);
    }
    list(value, |input| timeline(input))
}

/// `animation-range-start` or `animation-range-end`, whose bare range name is at `default`.
pub(crate) fn parse_edges(value: &str, default: f32) -> Option<Vec<Option<RangeEdge>>> {
    if resets(value) {
        return Some(vec![None]);
    }
    list(value, |input| edge(input, default))
}

/// One end of a range, whose bare range name is at `default`; the inner `None` is `normal`.
pub fn parse_range_edge(value: &str, default: f32) -> Option<Option<RangeEdge>> {
    match &parse_edges(value, default)?[..] {
        [edge] => Some(*edge),
        _ => None,
    }
}

pub fn parse_inset(value: &str) -> Option<ViewInset> {
    match &list(value, |input| inset(input))?[..] {
        [inset] => Some(*inset),
        _ => None,
    }
}

pub(crate) fn parse_ranges(value: &str) -> Option<Vec<AnimationRange>> {
    if resets(value) {
        return Some(vec![[None; 2]]);
    }
    list(value, |input| range(input))
}

pub(crate) fn property(name: &str) -> bool {
    matches!(
        name,
        "scroll-timeline"
            | "scroll-timeline-name"
            | "scroll-timeline-axis"
            | "view-timeline"
            | "view-timeline-name"
            | "view-timeline-axis"
            | "view-timeline-inset"
            | "timeline-scope"
    )
}

/// One of the properties of [`property`], or what it takes.
pub(crate) fn declaration(property: &str, value: &str) -> Result<TimelinePatch, String> {
    let mut patch = TimelinePatch::default();
    if value.trim().eq_ignore_ascii_case("inherit") {
        return Err(format!(
            "`{property}: inherit` is not supported — the declaration was dropped"
        ));
    }
    let reset = resets(value);
    let parsed = match property {
        "scroll-timeline" if reset => {
            patch.scroll_names = Some(Rc::new([None]));
            patch.scroll_axes = Some(Rc::default());
            Some(())
        }
        "view-timeline" if reset => {
            patch.view_names = Some(Rc::new([None]));
            patch.view_axes = Some(Rc::default());
            patch.view_insets = Some(Rc::default());
            Some(())
        }
        "scroll-timeline-name" | "view-timeline-name" => {
            let names = if reset {
                Some(vec![None])
            } else {
                list(value, |input| name(input))
            };
            names.map(|names| {
                let slot = if property == "scroll-timeline-name" {
                    &mut patch.scroll_names
                } else {
                    &mut patch.view_names
                };
                *slot = Some(names.into());
            })
        }
        "scroll-timeline-axis" | "view-timeline-axis" => {
            let axes = if reset {
                Some(Vec::new())
            } else {
                list(value, |input| axis(input))
            };
            axes.map(|axes| {
                let slot = if property == "scroll-timeline-axis" {
                    &mut patch.scroll_axes
                } else {
                    &mut patch.view_axes
                };
                *slot = Some(axes.into());
            })
        }
        "view-timeline-inset" => {
            let insets = if reset {
                Some(Vec::new())
            } else {
                list(value, |input| inset(input))
            };
            insets.map(|insets| patch.view_insets = Some(insets.into()))
        }
        "scroll-timeline" => list(value, |input| {
            let name = name(input)?;
            Ok((name, input.try_parse(axis).unwrap_or_default()))
        })
        .map(|items| {
            let (names, axes): (Vec<_>, Vec<_>) = items.into_iter().unzip();
            patch.scroll_names = Some(names.into());
            patch.scroll_axes = Some(axes.into());
        }),
        "view-timeline" => list(value, |input| {
            let name = name(input)?;
            Ok((name, axis_and_inset(input)?))
        })
        .map(|items| {
            let (names, rest): (Vec<_>, Vec<_>) = items.into_iter().unzip();
            let (axes, insets): (Vec<_>, Vec<_>) = rest.into_iter().unzip();
            patch.view_names = Some(names.into());
            patch.view_axes = Some(axes.into());
            patch.view_insets = Some(insets.into());
        }),
        _ => match &*value.trim().to_ascii_lowercase() {
            _ if reset => Some(TimelineScope::None),
            "none" => Some(TimelineScope::None),
            "all" => Some(TimelineScope::All),
            _ => list(value, |input| dashed(input)).map(|n| TimelineScope::Names(n.into())),
        }
        .map(|scope| patch.scope = Some(scope)),
    };
    let expected = match property {
        "scroll-timeline" => "`none` or a `--name`, then optionally an axis",
        "view-timeline" => "`none` or a `--name`, then optionally an axis and one or two insets",
        "scroll-timeline-name" | "view-timeline-name" => "`none` or a `--name`",
        "scroll-timeline-axis" | "view-timeline-axis" => "`block` | `inline` | `x` | `y`",
        "view-timeline-inset" => "one or two of `auto`, a length or a percentage",
        _ => "`none`, `all` or a list of `--name`s",
    };
    parsed
        .map(|()| patch)
        .ok_or_else(|| format!("`{property}` takes {expected} — the declaration was dropped"))
}

/// lightningcss reads the end of `animation-range: entry exit` as `exit 0%`, not `exit 100%`, so
/// the omitted percentage is written out before it parses.
pub(crate) fn complete_ranges(css: &str) -> Cow<'_, str> {
    const PROPERTY: &str = "animation-range";
    let bytes = css.as_bytes();
    let mut out = String::new();
    let (mut copied, mut from) = (0, 0);
    while let Some(at) = css[from..].find(PROPERTY).map(|i| from + i) {
        from = at + PROPERTY.len();
        let rest = css[from..].trim_start();
        let declared = matches!(
            css[..at].trim_end().bytes().next_back(),
            None | Some(b'{' | b'}' | b';' | b'/')
        );
        if !rest.starts_with(':') || !declared {
            continue;
        }
        let start = css.len() - rest.len() + 1;
        let end = start
            + css[start..]
                .find([';', '}', '!', '{'])
                .unwrap_or(css.len() - start);
        from = end;
        if css[start..end].contains("var(") {
            continue;
        }
        let mut depth = 0;
        let mut item = start;
        for i in start..=end {
            match bytes.get(i).filter(|_| i < end) {
                Some(b'(') => depth += 1,
                Some(b')') => depth -= 1,
                Some(b',') | None if depth <= 0 => {
                    if ends_in_a_bare_second_name(&css[item..i]) {
                        out.push_str(&css[copied..i]);
                        out.push_str(" 100%");
                        copied = i;
                    }
                    item = i + 1;
                }
                _ => {}
            }
        }
    }
    if copied == 0 {
        return Cow::Borrowed(css);
    }
    out.push_str(&css[copied..]);
    Cow::Owned(out)
}

fn ends_in_a_bare_second_name(item: &str) -> bool {
    let mut words = item.split_ascii_whitespace();
    words
        .next_back()
        .is_some_and(|last| RangeName::from_css(last).is_some())
        && words.next().is_some()
}

/// A sticky box on the way from the subject to its scroller: past `from` it travels with the
/// scrollport, for `length` pixels of scrolling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Travel {
    pub from: f64,
    pub length: f64,
}

/// Where a subject lies in its scroller, along one axis and in px.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewGeometry {
    /// The subject's start border edge in the scrolled content, before any travel.
    pub start: f64,
    pub size: f64,
    pub port: f64,
    pub inset: [f64; 2],
    pub travels: Vec<Travel>,
}

impl ViewGeometry {
    /// The scroll positions at which the content point `at` is `line` px into the scrollport: the
    /// first and the last.
    fn crossing(&self, at: f64, line: f64) -> (f64, f64) {
        let target = at - line;
        if self.travels.is_empty() {
            return (target, target);
        }
        // How far the point is past the line, which falls by a pixel per pixel except where the
        // sticky boxes hold it.
        let ahead = |s: f64| {
            target
                + self
                    .travels
                    .iter()
                    .map(|t| (s - t.from).clamp(0.0, t.length))
                    .sum::<f64>()
                - s
        };
        let mut stops: Vec<f64> = self
            .travels
            .iter()
            .flat_map(|t| [t.from, t.from + t.length])
            .collect();
        stops.sort_by(f64::total_cmp);
        let (first_stop, last_stop) = (stops[0], stops[stops.len() - 1]);
        let mut found: Option<(f64, f64)> = None;
        let mut note = |s: f64| {
            found = Some(found.map_or((s, s), |(a, b)| (a.min(s), b.max(s))));
        };
        if ahead(first_stop) <= 0.0 {
            note(first_stop + ahead(first_stop));
        }
        for pair in stops.windows(2) {
            let (a, b) = (ahead(pair[0]), ahead(pair[1]));
            for (s, v) in [(pair[0], a), (pair[1], b)] {
                if v.abs() < NEAR {
                    note(s);
                }
            }
            if a.signum() != b.signum() && (a - b).abs() >= NEAR {
                note(pair[0] + (pair[1] - pair[0]) * a / (a - b));
            }
        }
        if ahead(last_stop) >= 0.0 {
            note(last_stop + ahead(last_stop));
        }
        found.unwrap_or((target, target))
    }

    pub fn ranges(&self) -> ViewRanges {
        let near = self.inset[0];
        let far = self.port - self.inset[1];
        let end = self.start + self.size;
        let start_at_far = self.crossing(self.start, far);
        let end_at_far = self.crossing(end, far);
        let start_at_near = self.crossing(self.start, near);
        let end_at_near = self.crossing(end, near);
        let cover = [start_at_far.1, end_at_near.0];
        let contain = [
            start_at_near.0.min(end_at_far.0),
            start_at_near.1.max(end_at_far.1),
        ];
        ViewRanges {
            cover,
            contain,
            entry: [cover[0], contain[0]],
            exit: [contain[1], cover[1]],
            entry_crossing: [start_at_far.1, end_at_far.0],
            exit_crossing: [start_at_near.1, end_at_near.0],
        }
    }
}

/// Closer scroll positions than this are the same: layout works in fractions of a pixel, and the
/// ends of a range must be reached.
const NEAR: f64 = 1.0 / 64.0;

/// The named ranges of a view timeline, as scroll positions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewRanges {
    pub cover: [f64; 2],
    pub contain: [f64; 2],
    pub entry: [f64; 2],
    pub exit: [f64; 2],
    pub entry_crossing: [f64; 2],
    pub exit_crossing: [f64; 2],
}

/// An active timeline: everything about it but the scroll position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimelineGeometry {
    pub max_scroll: f64,
    /// `None` for a scroll timeline.
    pub view: Option<ViewRanges>,
}

impl TimelineGeometry {
    /// The scroll positions of 0% and 100%.
    pub fn ends(&self) -> [f64; 2] {
        self.view.map_or([0.0, self.max_scroll], |view| view.cover)
    }

    fn named(&self, name: RangeName) -> [f64; 2] {
        match (&self.view, name) {
            (None, _) | (_, RangeName::Scroll) => [0.0, self.max_scroll],
            (Some(v), RangeName::Cover) => v.cover,
            (Some(v), RangeName::Contain) => v.contain,
            (Some(v), RangeName::Entry) => v.entry,
            (Some(v), RangeName::Exit) => v.exit,
            (Some(v), RangeName::EntryCrossing) => v.entry_crossing,
            (Some(v), RangeName::ExitCrossing) => v.exit_crossing,
        }
    }

    /// `animation-range` as scroll positions.
    pub fn attach(&self, range: &AnimationRange) -> [f64; 2] {
        let ends = self.ends();
        let at = |edge: &Option<RangeEdge>, normal: f64| match edge {
            None => normal,
            Some(edge) => {
                let [a, b] = edge.name.map_or(ends, |name| self.named(name));
                a + (b - a) * f64::from(edge.fraction) + f64::from(edge.px)
            }
        };
        [at(&range[0], ends[0]), at(&range[1], ends[1])]
    }

    /// The scroll positions on the side of `at` that neither `range` nor the timeline reaches; `None`
    /// when one of them reaches `at`.
    pub fn outside(&self, range: [f64; 2], at: f64) -> Option<[f64; 2]> {
        let [start, end] = self.ends();
        let first = range[0].min(range[1]).min(start) - NEAR;
        let last = range[0].max(range[1]).max(end) + NEAR;
        if at < first {
            Some([f64::NEG_INFINITY, first])
        } else if at > last {
            Some([last, f64::INFINITY])
        } else {
            None
        }
    }

    /// Where a keyframe attached to a named range falls in the animation's own range; `None` when
    /// this timeline has no such range.
    pub fn keyframe(&self, offset: RangeOffset, range: [f64; 2]) -> Option<f32> {
        if self.view.is_none() && offset.name != RangeName::Scroll {
            return None;
        }
        let [a, b] = self.named(offset.name);
        let at = a + (b - a) * f64::from(offset.fraction);
        let length = range[1] - range[0];
        if length.abs() < NEAR {
            return Some(if at < range[0] { 0.0 } else { 1.0 });
        }
        Some(((at - range[0]) / length) as f32)
    }
}

/// A timeline read at a scroll position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimelineSample {
    pub scroll: f64,
    pub geometry: TimelineGeometry,
}

impl TimelineSample {
    /// Progress of the timeline itself, `currentTime` as a fraction.
    pub fn progress(&self) -> f64 {
        let [start, end] = self.geometry.ends();
        (self.scroll - start) / (end - start)
    }

    /// The timeline's time and the ends of `range`, in percent of the timeline. At an end the time is
    /// exactly that end.
    pub fn percent(&self, range: &AnimationRange) -> [f64; 3] {
        let [first, last] = self.geometry.ends();
        let share = |at: f64| (at - first) / (last - first) * 100.0;
        let ends = self.geometry.attach(range);
        let at = [first, last, ends[0], ends[1]]
            .into_iter()
            .find(|end| (self.scroll - end).abs() < NEAR)
            .unwrap_or(self.scroll);
        [share(at), share(ends[0]), share(ends[1])]
    }

    /// The share of `range` scrolled through, below 0 before it and above 1 past it.
    pub fn through(&self, range: [f64; 2]) -> f64 {
        let [start, end] = range;
        if (self.scroll - start).abs() < NEAR {
            return 0.0;
        }
        if (self.scroll - end).abs() < NEAR {
            return 1.0;
        }
        if end - start < NEAR {
            return if self.scroll < start { -1.0 } else { 2.0 };
        }
        (self.scroll - start) / (end - start)
    }

    /// Whether the timeline is at either of its ends, where an animation's own ends are still
    /// active.
    pub fn at_boundary(&self) -> bool {
        self.geometry
            .ends()
            .iter()
            .any(|end| (self.scroll - end).abs() < NEAR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(start: f64, size: f64, port: f64) -> ViewGeometry {
        ViewGeometry {
            start,
            size,
            port,
            ..Default::default()
        }
    }

    #[test]
    fn a_small_subject_is_contained_between_entry_and_exit() {
        let r = view(500.0, 100.0, 300.0).ranges();
        assert_eq!(r.cover, [200.0, 600.0]);
        assert_eq!(r.entry, [200.0, 300.0]);
        assert_eq!(r.contain, [300.0, 500.0]);
        assert_eq!(r.exit, [500.0, 600.0]);
        assert_eq!(r.entry_crossing, r.entry);
        assert_eq!(r.exit_crossing, r.exit);
    }

    #[test]
    fn a_subject_taller_than_the_scrollport_covers_it_while_contained() {
        let r = view(500.0, 400.0, 300.0).ranges();
        assert_eq!(r.cover, [200.0, 900.0]);
        assert_eq!(r.contain, [500.0, 600.0]);
        assert_eq!(r.entry, [200.0, 500.0]);
        assert_eq!(r.exit, [600.0, 900.0]);
        assert_eq!(r.entry_crossing, [200.0, 600.0]);
        assert_eq!(r.exit_crossing, [500.0, 900.0]);
    }

    #[test]
    fn insets_move_the_edges_of_the_visibility_range() {
        let mut g = view(500.0, 100.0, 300.0);
        g.inset = [50.0, 20.0];
        let r = g.ranges();
        assert_eq!(r.cover, [220.0, 550.0]);
        assert_eq!(r.contain, [320.0, 450.0]);
    }

    #[test]
    fn a_subject_stuck_at_the_start_edge_is_contained_for_as_long_as_it_travels() {
        // `position: sticky; top: 0`, 200px of room.
        let mut g = view(500.0, 100.0, 300.0);
        g.travels = vec![Travel {
            from: 500.0,
            length: 200.0,
        }];
        let r = g.ranges();
        assert_eq!(r.cover, [200.0, 800.0]);
        assert_eq!(r.contain, [300.0, 700.0]);
        assert_eq!(r.exit, [700.0, 800.0]);
        assert_eq!(r.exit_crossing, [700.0, 800.0]);
    }

    #[test]
    fn a_subject_stuck_across_an_edge_uses_the_position_nearest_to_the_middle() {
        // Held with its start edge exactly at the scrollport's end: entry starts once it leaves.
        let mut g = view(500.0, 100.0, 300.0);
        g.travels = vec![Travel {
            from: 200.0,
            length: 50.0,
        }];
        let r = g.ranges();
        assert_eq!(r.cover[0], 250.0);
        assert_eq!(r.entry, [250.0, 350.0]);
    }

    fn sample(scroll: f64, view: Option<ViewRanges>) -> TimelineSample {
        TimelineSample {
            scroll,
            geometry: TimelineGeometry {
                max_scroll: 1000.0,
                view,
            },
        }
    }

    #[test]
    fn a_range_attaches_to_part_of_the_timeline() {
        let g = sample(0.0, Some(view(500.0, 100.0, 300.0).ranges())).geometry;
        let ranges = |text: &str| g.attach(&parse_ranges(text).unwrap()[0]);
        assert_eq!(ranges("normal"), [200.0, 600.0]);
        assert_eq!(ranges("entry"), [200.0, 300.0]);
        assert_eq!(ranges("entry 50% exit 50%"), [250.0, 550.0]);
        assert_eq!(ranges("entry exit"), [200.0, 600.0]);
        assert_eq!(ranges("contain 20px calc(100% - 40px)"), [320.0, 560.0]);
        assert_eq!(ranges("25%"), [300.0, 600.0]);
        assert_eq!(ranges("scroll"), [0.0, 1000.0]);
        let scroll = sample(0.0, None).geometry;
        assert_eq!(
            scroll.attach(&parse_ranges("100px 50%").unwrap()[0]),
            [100.0, 500.0]
        );
    }

    #[test]
    fn progress_reaches_both_ends_despite_layout_rounding() {
        let s = sample(999.995, None);
        assert_eq!(s.through([0.0, 1000.0]), 1.0);
        assert!(s.at_boundary());
        assert!(!sample(500.0, None).at_boundary());
        assert_eq!(sample(250.0, None).through([0.0, 1000.0]), 0.25);
    }

    #[test]
    fn an_empty_range_is_before_or_past() {
        assert!(sample(10.0, None).through([20.0, 20.0]) < 0.0);
        assert!(sample(30.0, None).through([20.0, 20.0]) > 1.0);
    }

    #[test]
    fn keyframes_attached_to_a_range_are_placed_in_the_animation() {
        let g = sample(0.0, Some(view(500.0, 100.0, 300.0).ranges())).geometry;
        let at = |text: &str| g.keyframe(RangeOffset::from_css(text).unwrap(), g.ends());
        assert_eq!(at("entry 0%"), Some(0.0));
        assert_eq!(at("entry 100%"), Some(0.25));
        assert_eq!(at("exit 0%"), Some(0.75));
        assert_eq!(
            sample(0.0, None)
                .geometry
                .keyframe(RangeOffset::from_css("entry 0%").unwrap(), [0.0, 1000.0]),
            None
        );
    }

    #[test]
    fn timelines_parse_with_their_arguments_in_any_order() {
        let one = |text: &str| parse_timelines(text).map(|mut l| l.remove(0));
        let scroll = |scroller, axis| Some(AnimationTimeline::Scroll { scroller, axis });
        assert_eq!(one("auto"), Some(AnimationTimeline::Auto));
        assert_eq!(one("none"), Some(AnimationTimeline::None));
        assert_eq!(one("--x"), Some(AnimationTimeline::Named("--x".into())));
        assert_eq!(
            one("scroll()"),
            scroll(Scroller::Nearest, TimelineAxis::Block)
        );
        assert_eq!(
            one("scroll(inline root)"),
            scroll(Scroller::Root, TimelineAxis::Inline)
        );
        assert_eq!(
            one("scroll(self x)"),
            scroll(Scroller::Own, TimelineAxis::X)
        );
        let len = |px, fraction| ScrollInset::Length { px, fraction };
        assert_eq!(
            one("view(10px 20% inline)"),
            Some(AnimationTimeline::View {
                axis: TimelineAxis::Inline,
                inset: [len(10.0, 0.0), len(0.0, 0.2)],
            })
        );
        for bad in ["scroll(diagonal)", "view(x y)", "progress", "scroll", "-x"] {
            assert_eq!(one(bad), None, "{bad}");
        }
    }

    #[test]
    fn longhands_pair_up_with_the_names_and_cascade_apart() {
        let mut p = declaration("scroll-timeline", "--a x, --b").unwrap();
        p.refine(&declaration("view-timeline-name", "--c, --d, --b").unwrap());
        p.refine(&declaration("view-timeline-axis", "inline, y").unwrap());
        assert_eq!(
            p.find("--a"),
            Some(Declared::Scroll {
                axis: TimelineAxis::X
            })
        );
        assert_eq!(
            p.find("--c"),
            Some(Declared::View {
                axis: TimelineAxis::Inline,
                inset: NO_INSET
            })
        );
        assert!(matches!(p.find("--b"), Some(Declared::Scroll { .. })));
        p.refine(&declaration("scroll-timeline", "none").unwrap());
        assert_eq!(p.find("--a"), None);
        assert!(matches!(p.find("--b"), Some(Declared::View { .. })));
        assert!(declaration("scroll-timeline", "a").is_err());
        assert!(declaration("view-timeline", "--a x y").is_err());
        assert!(declaration("timeline-scope", "all, --x").is_err());
    }

    #[test]
    fn values_print_in_their_shortest_form() {
        for (css, out) in [
            ("scroll(nearest block)", "scroll()"),
            ("scroll(x self)", "scroll(self x)"),
            ("view(10px 10px)", "view(10px)"),
            ("view(auto 20% inline)", "view(inline auto 20%)"),
        ] {
            assert_eq!(parse_timelines(css).unwrap()[0].to_css(), out);
        }
        for (css, out) in [
            ("normal", "normal"),
            ("entry 0% entry 100%", "entry"),
            ("entry 25% exit", "entry 25% exit"),
            ("10px", "10px"),
            ("cover calc(50% - 4px) 90%", "cover calc(50% - 4px) 90%"),
        ] {
            assert_eq!(range_css(&parse_ranges(css).unwrap()[0]), out);
        }
    }

    #[test]
    fn an_omitted_end_percentage_is_written_out() {
        assert_eq!(
            complete_ranges("a{animation-range:entry exit;b:c}.x{animation-range : cover, entry 5% contain}"),
            "a{animation-range:entry exit 100%;b:c}.x{animation-range : cover, entry 5% contain 100%}"
        );
        for same in [
            "a{animation-range: entry; animation-range-end: exit}",
            "a{--animation-range: entry exit}",
            "a{content:\"animation-range: entry exit;\"}",
            "a{animation-range: entry 10% exit 20%}",
        ] {
            assert!(matches!(complete_ranges(same), Cow::Borrowed(_)), "{same}");
        }
    }
}
