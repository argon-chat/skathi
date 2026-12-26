//! CSS Anchor Positioning as declared: the properties, and the `anchor()` and `anchor-size()` calls in
//! insets, sizes and margins. Their lengths are known only once the anchor is laid out, so the
//! refinement holds a marker ([`pending`]) and the expression travels in [`AnchorStyle`]; the
//! renderer resolves both.

use std::rc::Rc;

use gpui::{Length, StyleRefinement, VnSizeBasis};
use lightningcss::traits::Parse as _;
use lightningcss::values::length::LengthPercentage;
use lightningcss::values::percentage::Percentage;

use crate::transition::TransitionProperty;

pub type Name = Rc<str>;

/// The properties an anchor can place or size, in [`AnchorStyle::values`] order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Field {
    Top,
    Right,
    Bottom,
    Left,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
}

pub const FIELDS: [Field; 14] = [
    Field::Top,
    Field::Right,
    Field::Bottom,
    Field::Left,
    Field::Width,
    Field::Height,
    Field::MinWidth,
    Field::MinHeight,
    Field::MaxWidth,
    Field::MaxHeight,
    Field::MarginTop,
    Field::MarginRight,
    Field::MarginBottom,
    Field::MarginLeft,
];

impl Field {
    pub fn is_inset(self) -> bool {
        matches!(self, Self::Top | Self::Right | Self::Bottom | Self::Left)
    }

    pub fn is_size_bound(self) -> bool {
        matches!(
            self,
            Self::MinWidth | Self::MinHeight | Self::MaxWidth | Self::MaxHeight
        )
    }

    pub fn is_margin(self) -> bool {
        self as u8 >= Self::MarginTop as u8
    }

    /// Whether the property measures along the vertical axis.
    pub fn vertical(self) -> bool {
        matches!(
            self,
            Self::Top
                | Self::Bottom
                | Self::Height
                | Self::MinHeight
                | Self::MaxHeight
                | Self::MarginTop
                | Self::MarginBottom
        )
    }

    pub fn of(self, r: &StyleRefinement) -> Option<Length> {
        match self {
            Self::Top => r.inset.top,
            Self::Right => r.inset.right,
            Self::Bottom => r.inset.bottom,
            Self::Left => r.inset.left,
            Self::Width => r.size.width,
            Self::Height => r.size.height,
            Self::MinWidth => r.min_size.width,
            Self::MinHeight => r.min_size.height,
            Self::MaxWidth => r.max_size.width,
            Self::MaxHeight => r.max_size.height,
            Self::MarginTop => r.margin.top,
            Self::MarginRight => r.margin.right,
            Self::MarginBottom => r.margin.bottom,
            Self::MarginLeft => r.margin.left,
        }
    }

    pub fn set(self, r: &mut StyleRefinement, to: Option<Length>) {
        *match self {
            Self::Top => &mut r.inset.top,
            Self::Right => &mut r.inset.right,
            Self::Bottom => &mut r.inset.bottom,
            Self::Left => &mut r.inset.left,
            Self::Width => &mut r.size.width,
            Self::Height => &mut r.size.height,
            Self::MinWidth => &mut r.min_size.width,
            Self::MinHeight => &mut r.min_size.height,
            Self::MaxWidth => &mut r.max_size.width,
            Self::MaxHeight => &mut r.max_size.height,
            Self::MarginTop => &mut r.margin.top,
            Self::MarginRight => &mut r.margin.right,
            Self::MarginBottom => &mut r.margin.bottom,
            Self::MarginLeft => &mut r.margin.left,
        } = to;
    }

    pub fn transition(self) -> TransitionProperty {
        match self {
            Self::Top => TransitionProperty::Top,
            Self::Right => TransitionProperty::Right,
            Self::Bottom => TransitionProperty::Bottom,
            Self::Left => TransitionProperty::Left,
            Self::Width => TransitionProperty::Width,
            Self::Height => TransitionProperty::Height,
            Self::MinWidth => TransitionProperty::MinWidth,
            Self::MinHeight => TransitionProperty::MinHeight,
            Self::MaxWidth => TransitionProperty::MaxWidth,
            Self::MaxHeight => TransitionProperty::MaxHeight,
            Self::MarginTop => TransitionProperty::MarginTop,
            Self::MarginRight => TransitionProperty::MarginRight,
            Self::MarginBottom => TransitionProperty::MarginBottom,
            Self::MarginLeft => TransitionProperty::MarginLeft,
        }
    }

    /// The longhands of a property, in the order its values are written.
    fn named(name: &str) -> Option<&'static [Field]> {
        use Field::*;
        Some(match name {
            "top" | "inset-block-start" => &[Top],
            "right" | "inset-inline-end" => &[Right],
            "bottom" | "inset-block-end" => &[Bottom],
            "left" | "inset-inline-start" => &[Left],
            "inset" => &[Top, Right, Bottom, Left],
            "inset-block" => &[Top, Bottom],
            "inset-inline" => &[Left, Right],
            "width" | "inline-size" => &[Width],
            "height" | "block-size" => &[Height],
            "min-width" | "min-inline-size" => &[MinWidth],
            "min-height" | "min-block-size" => &[MinHeight],
            "max-width" | "max-inline-size" => &[MaxWidth],
            "max-height" | "max-block-size" => &[MaxHeight],
            "margin-top" | "margin-block-start" => &[MarginTop],
            "margin-right" | "margin-inline-end" => &[MarginRight],
            "margin-bottom" | "margin-block-end" => &[MarginBottom],
            "margin-left" | "margin-inline-start" => &[MarginLeft],
            "margin" => &[MarginTop, MarginRight, MarginBottom, MarginLeft],
            "margin-block" => &[MarginTop, MarginBottom],
            "margin-inline" => &[MarginLeft, MarginRight],
            _ => return None,
        })
    }
}

/// The length of a property whose value reads an anchor. Its expression is in
/// [`AnchorStyle::values`].
fn pending() -> Length {
    Length::VnCalcSize(gpui::VnCalcSize {
        basis: VnSizeBasis::Anchor,
        scale: 1.,
        offset: gpui::px(0.).into(),
    })
}

pub fn is_pending(length: Option<Length>) -> bool {
    matches!(length, Some(Length::VnCalcSize(c)) if c.basis == VnSizeBasis::Anchor)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    /// The anchor's side the inset property is on.
    Inside,
    /// The side across from it.
    Outside,
    Top,
    Right,
    Bottom,
    Left,
    /// A fraction of the way from the anchor's start side to its end side.
    At(f32),
}

impl Side {
    fn parse(text: &str) -> Option<Self> {
        Some(match text.to_ascii_lowercase().as_str() {
            "inside" => Self::Inside,
            "outside" => Self::Outside,
            "top" => Self::Top,
            "right" => Self::Right,
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "start" | "self-start" => Self::At(0.),
            "end" | "self-end" => Self::At(1.),
            "center" => Self::At(0.5),
            _ => Self::At(percentage(text)?),
        })
    }

    /// The side a try tactic turns this one into.
    fn flipped(self, tactic: Tactic) -> Self {
        match (tactic, self) {
            (Tactic::Start, Self::Top) => Self::Left,
            (Tactic::Start, Self::Left) => Self::Top,
            (Tactic::Start, Self::Bottom) => Self::Right,
            (Tactic::Start, Self::Right) => Self::Bottom,
            (Tactic::Block, Self::Top) => Self::Bottom,
            (Tactic::Block, Self::Bottom) => Self::Top,
            (Tactic::Inline, Self::Left) => Self::Right,
            (Tactic::Inline, Self::Right) => Self::Left,
            (Tactic::Block | Tactic::Inline, Self::At(fraction)) => Self::At(1. - fraction),
            _ => self,
        }
    }

    /// How far along the anchor from its left or top side `field` lines up with; `None` when the
    /// side is in the other axis.
    pub fn along(self, field: Field) -> Option<f32> {
        let far = matches!(field, Field::Bottom | Field::Right);
        Some(match self {
            Self::Inside => f32::from(u8::from(far)),
            Self::Outside => f32::from(u8::from(!far)),
            Self::At(fraction) => fraction,
            Self::Top if field.vertical() => 0.,
            Self::Bottom if field.vertical() => 1.,
            Self::Left if !field.vertical() => 0.,
            Self::Right if !field.vertical() => 1.,
            _ => return None,
        })
    }
}

fn percentage(text: &str) -> Option<f32> {
    if !text.ends_with('%') && !text.ends_with(')') {
        return None;
    }
    Percentage::parse_string(text).ok().map(|p| p.0)
}

/// What an anchor function asks of the anchor `name`, or of the default anchor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Query<'a> {
    Side {
        name: Option<&'a Name>,
        side: Side,
    },
    Size {
        name: Option<&'a Name>,
        vertical: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum Call {
    Side(Side),
    Size { vertical: bool },
}

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(Box<str>),
    Call {
        name: Option<Name>,
        call: Call,
        fallback: Option<Box<Value>>,
    },
}

/// A length that reads one or more anchors.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    parts: Box<[Part]>,
}

impl Value {
    fn parse(text: &str, field: Field) -> Result<Self, String> {
        let value = Self::split(text.trim(), field)?;
        let probe = value.text(&mut |_| Some(1.)).unwrap_or_default();
        if LengthPercentage::parse_string(&probe).is_err() {
            return Err(format!(
                "`{text}` is not a length or a calculation of lengths"
            ));
        }
        Ok(value)
    }

    fn split(text: &str, field: Field) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut from = 0;
        while let Some((at, open)) = find_call(text, from) {
            let close = closing(text, open).ok_or("an anchor function is not closed")?;
            if at > from {
                parts.push(Part::Text(text[from..at].into()));
            }
            let sides = open - at == "anchor".len();
            parts.push(Self::call(sides, &text[open + 1..close], field)?);
            from = close + 1;
        }
        if from < text.len() {
            parts.push(Part::Text(text[from..].into()));
        }
        Ok(Self {
            parts: parts.into(),
        })
    }

    fn call(sides: bool, args: &str, field: Field) -> Result<Part, String> {
        if sides && !field.is_inset() {
            return Err(
                "`anchor()` works in the inset properties. Use `anchor-size()` here".into(),
            );
        }
        let (target, fallback) = match top_level(args, b',')[..] {
            [target] => (target, None),
            [target, fallback, ..] => {
                let start = fallback.as_ptr() as usize - args.as_ptr() as usize;
                (target, Some(args[start..].trim()))
            }
            [] => ("", None),
        };
        if target.is_empty() && fallback.is_some() {
            return Err("an anchor function starts with its anchor or side, not a comma".into());
        }
        let (mut name, mut keyword) = (None, None);
        for word in words(target) {
            let slot = if word.starts_with("--") {
                &mut name
            } else {
                &mut keyword
            };
            if slot.replace(word).is_some() {
                return Err(format!("`{target}` names two anchors or two sides"));
            }
        }
        let call = if sides {
            let side = keyword.and_then(Side::parse).ok_or_else(|| {
                format!("`anchor({args})` needs a side: `top`, `outside`, `center`, `50%`, …")
            })?;
            Call::Side(side)
        } else {
            let vertical = match keyword.map(str::to_ascii_lowercase).as_deref() {
                None => field.vertical(),
                Some("width" | "inline" | "self-inline") => false,
                Some("height" | "block" | "self-block") => true,
                // `anchor-size(10px)` is only a fallback.
                Some(_) if name.is_none() && fallback.is_none() => {
                    return Ok(Part::Call {
                        name: None,
                        call: Call::Size {
                            vertical: field.vertical(),
                        },
                        fallback: Some(Box::new(Self::parse(target, field)?)),
                    });
                }
                Some(other) => {
                    return Err(format!(
                        "`{other}` is not a size: use `width`, `height`, `inline` or `block`"
                    ))
                }
            };
            Call::Size { vertical }
        };
        Ok(Part::Call {
            name: name.map(Rc::from),
            call,
            fallback: fallback
                .map(|text| Self::parse(text, field).map(Box::new))
                .transpose()?,
        })
    }

    /// The value with every call replaced by its length; `None` when one has neither an anchor nor
    /// a fallback.
    fn text(&self, answer: &mut dyn FnMut(Query<'_>) -> Option<f32>) -> Option<String> {
        use std::fmt::Write as _;
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Call {
                    name,
                    call,
                    fallback,
                } => match answer(query(name.as_ref(), call)) {
                    Some(px) => {
                        let _ = write!(out, "{px}px");
                    }
                    None => {
                        out.push('(');
                        out.push_str(&fallback.as_ref()?.text(answer)?);
                        out.push(')');
                    }
                },
            }
        }
        // Parentheses are a calculation only inside a math function.
        if out.starts_with('(') {
            out.insert_str(0, "calc");
        }
        Some(out)
    }

    /// The length in px, percentages being of `basis`; `None` makes the declaration invalid at
    /// computed-value time.
    pub fn resolve(
        &self,
        basis: f32,
        answer: &mut dyn FnMut(Query<'_>) -> Option<f32>,
    ) -> Option<f32> {
        if let [Part::Call {
            name,
            call,
            fallback,
        }] = &self.parts[..]
        {
            return match (answer(query(name.as_ref(), call)), fallback) {
                (Some(px), _) => Some(px),
                (None, Some(fallback)) => fallback.resolve(basis, answer),
                (None, None) => None,
            };
        }
        let text = self.text(answer)?;
        let parsed = LengthPercentage::parse_string(&text).ok()?;
        crate::mapper::lp_px(&parsed, basis)
    }

    /// The value for the property a try tactic moves it to.
    fn flipped(&self, tactic: Tactic) -> Self {
        let parts = self.parts.iter().map(|part| match part {
            Part::Text(_) => part.clone(),
            Part::Call {
                name,
                call,
                fallback,
            } => Part::Call {
                name: name.clone(),
                call: match call {
                    Call::Side(side) => Call::Side(side.flipped(tactic)),
                    Call::Size { vertical } => Call::Size {
                        vertical: *vertical != (tactic == Tactic::Start),
                    },
                },
                fallback: fallback.as_ref().map(|f| Box::new(f.flipped(tactic))),
            },
        });
        Self {
            parts: parts.collect(),
        }
    }

    /// Every anchor name the value mentions, fallbacks included.
    pub fn each_name(&self, f: &mut dyn FnMut(&Name)) {
        self.each_call(&mut |name, _| {
            if let Some(name) = name {
                f(name);
            }
        });
    }

    /// The anchor of every `anchor()` in the value, fallbacks included.
    pub fn each_side(&self, f: &mut dyn FnMut(Option<&Name>)) {
        self.each_call(&mut |name, sides| {
            if sides {
                f(name);
            }
        });
    }

    /// The anchor of every call in the value, and whether it is an `anchor()`.
    pub fn each_call(&self, f: &mut dyn FnMut(Option<&Name>, bool)) {
        for part in &self.parts {
            if let Part::Call {
                name,
                call,
                fallback,
            } = part
            {
                f(name.as_ref(), matches!(call, Call::Side(_)));
                if let Some(fallback) = fallback {
                    fallback.each_call(f);
                }
            }
        }
    }

    /// The length where no anchor applies.
    fn without_anchor(&self) -> Option<Length> {
        let text = self.text(&mut |_| None)?;
        let parsed = LengthPercentage::parse_string(&text).ok()?;
        crate::mapper::lp_definite(&parsed).map(Length::Definite)
    }
}

fn query<'a>(name: Option<&'a Name>, call: &Call) -> Query<'a> {
    match *call {
        Call::Side(side) => Query::Side { name, side },
        Call::Size { vertical } => Query::Size { name, vertical },
    }
}

/// The next `anchor(` or `anchor-size(` at or after `from`: where it starts and its parenthesis.
fn find_call(text: &str, from: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b >= 0x80;
    let mut open = from;
    loop {
        open += bytes.get(open..)?.iter().position(|&b| b == b'(')?;
        let mut at = open;
        while at > from && ident(bytes[at - 1]) {
            at -= 1;
        }
        let name = &text[at..open];
        if name.eq_ignore_ascii_case("anchor") || name.eq_ignore_ascii_case("anchor-size") {
            return Some((at, open));
        }
        open += 1;
    }
}

fn closing(text: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in text.bytes().enumerate().skip(open) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `text` split at `separator` outside parentheses, trimmed.
pub(crate) fn top_level(text: &str, separator: u8) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut from) = (0usize, 0);
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if b == separator && depth == 0 => {
                out.push(text[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[from..].trim());
    out
}

pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    top_level(text, b' ').into_iter().filter(|w| !w.is_empty())
}

pub fn mentions(text: &str) -> bool {
    find_call(text, 0).is_some()
}

#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    None,
    All,
    Names(Rc<[Name]>),
}

impl Scope {
    pub fn covers(&self, name: &str) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Names(names) => names.iter().any(|n| **n == *name),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PositionAnchor {
    Normal,
    None,
    Auto,
    MatchParent,
    Name(Name),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    X,
    Y,
    Block,
    Inline,
    SelfBlock,
    SelfInline,
    /// `start`, `end`: the axis comes from the position.
    Logical,
    SelfLogical,
    /// `center`, `span-all`: fits every pairing.
    Any,
}

/// The start, center and end tracks of one axis of the position-area grid.
pub const START: u8 = 1;
pub const CENTER: u8 = 2;
pub const END: u8 = 4;
pub const ALL: u8 = START | CENTER | END;

type Track = (&'static str, Group, u8);

const TRACKS: &[Track] = &[
    ("left", Group::X, START),
    ("right", Group::X, END),
    ("span-left", Group::X, START | CENTER),
    ("span-right", Group::X, CENTER | END),
    ("x-start", Group::X, START),
    ("x-end", Group::X, END),
    ("span-x-start", Group::X, START | CENTER),
    ("span-x-end", Group::X, CENTER | END),
    ("self-x-start", Group::X, START),
    ("self-x-end", Group::X, END),
    ("span-self-x-start", Group::X, START | CENTER),
    ("span-self-x-end", Group::X, CENTER | END),
    ("top", Group::Y, START),
    ("bottom", Group::Y, END),
    ("span-top", Group::Y, START | CENTER),
    ("span-bottom", Group::Y, CENTER | END),
    ("y-start", Group::Y, START),
    ("y-end", Group::Y, END),
    ("span-y-start", Group::Y, START | CENTER),
    ("span-y-end", Group::Y, CENTER | END),
    ("self-y-start", Group::Y, START),
    ("self-y-end", Group::Y, END),
    ("span-self-y-start", Group::Y, START | CENTER),
    ("span-self-y-end", Group::Y, CENTER | END),
    ("block-start", Group::Block, START),
    ("block-end", Group::Block, END),
    ("span-block-start", Group::Block, START | CENTER),
    ("span-block-end", Group::Block, CENTER | END),
    ("inline-start", Group::Inline, START),
    ("inline-end", Group::Inline, END),
    ("span-inline-start", Group::Inline, START | CENTER),
    ("span-inline-end", Group::Inline, CENTER | END),
    ("self-block-start", Group::SelfBlock, START),
    ("self-block-end", Group::SelfBlock, END),
    ("span-self-block-start", Group::SelfBlock, START | CENTER),
    ("span-self-block-end", Group::SelfBlock, CENTER | END),
    ("self-inline-start", Group::SelfInline, START),
    ("self-inline-end", Group::SelfInline, END),
    ("span-self-inline-start", Group::SelfInline, START | CENTER),
    ("span-self-inline-end", Group::SelfInline, CENTER | END),
    ("start", Group::Logical, START),
    ("end", Group::Logical, END),
    ("span-start", Group::Logical, START | CENTER),
    ("span-end", Group::Logical, CENTER | END),
    ("self-start", Group::SelfLogical, START),
    ("self-end", Group::SelfLogical, END),
    ("span-self-start", Group::SelfLogical, START | CENTER),
    ("span-self-end", Group::SelfLogical, CENTER | END),
    ("center", Group::Any, CENTER),
    ("span-all", Group::Any, ALL),
];

/// `position-area`, as the pair of keywords it computes to: the horizontal or block one first, as
/// the grammar lists them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionArea {
    first: Track,
    second: Track,
}

impl PositionArea {
    pub fn parse(text: &str) -> Option<Self> {
        let find = |word: &str| {
            TRACKS
                .iter()
                .find(|(name, ..)| name.eq_ignore_ascii_case(word))
                .copied()
        };
        let mut words = words(text);
        let a = find(words.next()?)?;
        let b = match words.next() {
            Some(word) => find(word)?,
            None if matches!(a.1, Group::Any | Group::Logical | Group::SelfLogical) => a,
            None => ("span-all", Group::Any, ALL),
        };
        if words.next().is_some() {
            return None;
        }
        use Group::*;
        let (first, second) = match (a.1, b.1) {
            (X, Y | Any) | (Any, Y) => (a, b),
            (Y, X | Any) | (Any, X) => (b, a),
            (Block, Inline | Any) | (Any, Inline) => (a, b),
            (Inline, Block | Any) | (Any, Block) => (b, a),
            (SelfBlock, SelfInline | Any) | (Any, SelfInline) => (a, b),
            (SelfInline, SelfBlock | Any) | (Any, SelfBlock) => (b, a),
            (Logical | Any, Logical | Any) | (SelfLogical | Any, SelfLogical | Any) => (a, b),
            _ => return None,
        };
        Some(Self { first, second })
    }

    /// The tracks of the horizontal and the vertical axis.
    pub fn tracks(&self) -> (u8, u8) {
        if matches!(self.first.1, Group::X) || matches!(self.second.1, Group::Y) {
            (self.first.2, self.second.2)
        } else {
            (self.second.2, self.first.2)
        }
    }

    fn flipped(self, tactic: Tactic) -> Self {
        let (across, down) = match tactic {
            Tactic::Start => return self.transposed(),
            Tactic::Inline => (true, false),
            Tactic::Block => (false, true),
        };
        let horizontal_first =
            matches!(self.first.1, Group::X) || matches!(self.second.1, Group::Y);
        let mirror = |track: Track, flip: bool| {
            if !flip || matches!(track.1, Group::Any) {
                return track;
            }
            let tracks = (track.2 & CENTER)
                | if track.2 & START != 0 { END } else { 0 }
                | if track.2 & END != 0 { START } else { 0 };
            Self::sibling(track, track.1, tracks)
        };
        let (first, second) = if horizontal_first {
            (across, down)
        } else {
            (down, across)
        };
        Self {
            first: mirror(self.first, first),
            second: mirror(self.second, second),
        }
    }

    /// The area mirrored across the diagonal, rows for columns.
    fn transposed(self) -> Self {
        let across = |track: Track| {
            let group = match track.1 {
                Group::X => Group::Y,
                Group::Y => Group::X,
                Group::Block => Group::Inline,
                Group::Inline => Group::Block,
                Group::SelfBlock => Group::SelfInline,
                Group::SelfInline => Group::SelfBlock,
                group => group,
            };
            Self::sibling(track, group, track.2)
        };
        Self {
            first: across(self.second),
            second: across(self.first),
        }
    }

    /// The keyword of `group` for `tracks` that is written the way `like` is.
    fn sibling(like: Track, group: Group, tracks: u8) -> Track {
        let of = |track: &Track| track.1 == like.1 && track.2 == like.2;
        let nth = TRACKS
            .iter()
            .filter(|t| of(t))
            .position(|t| t.0 == like.0)
            .unwrap_or(0);
        TRACKS
            .iter()
            .filter(|t| t.1 == group && t.2 == tracks)
            .nth(nth)
            .copied()
            .unwrap_or(like)
    }

    pub fn to_css(&self) -> String {
        let (a, b) = (self.first, self.second);
        if a == b {
            return a.0.into();
        }
        let sided = |t: Track| !matches!(t.1, Group::Any | Group::Logical | Group::SelfLogical);
        if b.0 == "span-all" && sided(a) {
            return a.0.into();
        }
        if a.0 == "span-all" && sided(b) {
            return b.0.into();
        }
        let short = |t: Track| t.0.replace("block-", "").replace("inline-", "");
        format!("{} {}", short(a), short(b))
    }
}

/// The self-alignment of one axis, which an anchored box reads in more detail than layout keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelfAlign {
    pub to: AlignTo,
    /// `safe` (`Some(true)`), `unsafe`, or neither.
    pub safe: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignTo {
    /// `auto` and `normal`, which are one for a box out of flow.
    Normal,
    Stretch,
    Start,
    Center,
    End,
    AnchorCenter,
}

impl SelfAlign {
    pub(crate) fn plain(to: AlignTo) -> Self {
        Self { to, safe: None }
    }

    /// `anchor-center`, `safe anchor-center` or `unsafe anchor-center`.
    fn anchor_center(text: &str) -> Option<Self> {
        let mut words = words(text);
        let first = words.next()?.to_ascii_lowercase();
        let (safe, keyword) = match first.as_str() {
            "safe" => (Some(true), words.next()?.to_ascii_lowercase()),
            "unsafe" => (Some(false), words.next()?.to_ascii_lowercase()),
            _ => (None, first),
        };
        (keyword == "anchor-center" && words.next().is_none()).then_some(Self {
            to: AlignTo::AnchorCenter,
            safe,
        })
    }
}

/// What an element declares of anchor positioning.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnchorStyle {
    /// `anchor-name`; empty is `none`.
    pub names: Option<Rc<[Name]>>,
    pub scope: Option<Scope>,
    pub position_anchor: Option<PositionAnchor>,
    /// `position-area`; `Some(None)` is `none`.
    pub area: Option<Option<PositionArea>>,
    /// The expression of each [`Field`] whose length is [`is_pending`].
    pub values: [Option<Rc<Value>>; FIELDS.len()],
    /// `position-try-fallbacks`; empty is `none`.
    pub fallbacks: Option<Rc<[Fallback]>>,
    pub order: Option<TryOrder>,
    pub visibility: Option<Visibility>,
    /// `position-scale`: whether the box grows with the world its anchor is drawn in, which is the
    /// default anchor's for every option of `position-try-fallbacks`.
    pub scaled: Option<bool>,
    /// What [`Self::fallbacks`] stand for, read from the `@position-try` rules when the cascade
    /// ends.
    pub options: Rc<[TryOption]>,
}

/// How a try tactic turns a box: over the horizontal or vertical line through its anchor, or over
/// the diagonal between the start corner and the end corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tactic {
    Block,
    Inline,
    Start,
}

/// One entry of `position-try-fallbacks`.
#[derive(Clone, Debug, PartialEq)]
pub enum Fallback {
    Try {
        name: Option<Name>,
        tactics: Box<[(Tactic, &'static str)]>,
    },
    Area(PositionArea),
}

const TACTICS: [(Tactic, &str); 5] = [
    (Tactic::Block, "flip-block"),
    (Tactic::Inline, "flip-inline"),
    (Tactic::Start, "flip-start"),
    (Tactic::Inline, "flip-x"),
    (Tactic::Block, "flip-y"),
];

impl Fallback {
    fn parse(text: &str) -> Option<Self> {
        if let Some(area) = PositionArea::parse(text) {
            return Some(Self::Area(area));
        }
        let (mut name, mut tactics) = (None, Vec::new());
        for word in words(text) {
            if dashed(word) {
                if name.replace(Name::from(word)).is_some() {
                    return None;
                }
            } else {
                let tactic = *TACTICS.iter().find(|t| t.1.eq_ignore_ascii_case(word))?;
                if tactics.contains(&tactic) {
                    return None;
                }
                tactics.push(tactic);
            }
        }
        // The name stands before or after the tactics, not among them.
        let written: Vec<&str> = words(text).collect();
        let at = written.iter().position(|w| dashed(w));
        if at.is_some_and(|at| at != 0 && at + 1 != written.len()) {
            return None;
        }
        (!written.is_empty()).then(|| Self::Try {
            name,
            tactics: tactics.into(),
        })
    }

    fn to_css(&self) -> String {
        match self {
            Self::Area(area) => area.to_css(),
            Self::Try { name, tactics } => name
                .as_deref()
                .into_iter()
                .chain(tactics.iter().map(|t| t.1))
                .collect::<Vec<_>>()
                .join(" "),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryOrder {
    Normal,
    MostWidth,
    MostHeight,
    MostBlockSize,
    MostInlineSize,
}

impl TryOrder {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Normal, "normal"),
        (Self::MostWidth, "most-width"),
        (Self::MostHeight, "most-height"),
        (Self::MostBlockSize, "most-block-size"),
        (Self::MostInlineSize, "most-inline-size"),
    ];

    fn parse(keyword: &str) -> Option<Self> {
        Self::ALL.iter().find(|o| o.1 == keyword).map(|o| o.0)
    }

    fn to_css(self) -> &'static str {
        Self::ALL.iter().find(|o| o.0 == self).map_or("", |o| o.1)
    }

    /// The axis whose room sorts the options, vertical when true.
    pub fn vertical(self) -> Option<bool> {
        match self {
            Self::Normal => None,
            Self::MostWidth | Self::MostInlineSize => Some(false),
            Self::MostHeight | Self::MostBlockSize => Some(true),
        }
    }
}

/// `position-visibility`: what hides the box. Nothing is `always`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Visibility {
    /// `anchors-valid`: its default anchor is not there.
    pub valid: bool,
    /// `anchors-visible`: its default anchor is not to be seen.
    pub visible: bool,
    /// `no-overflow`: it fits nowhere.
    pub no_overflow: bool,
}

impl Default for Visibility {
    fn default() -> Self {
        Self {
            valid: false,
            visible: true,
            no_overflow: false,
        }
    }
}

impl Visibility {
    fn parse(keyword: &str) -> Option<Self> {
        let mut out = Self {
            valid: false,
            visible: false,
            no_overflow: false,
        };
        if keyword == "always" {
            return Some(out);
        }
        let mut any = false;
        for word in words(keyword) {
            let flag = match word {
                "anchors-valid" | "anchor-valid" => &mut out.valid,
                "anchors-visible" | "anchor-visible" => &mut out.visible,
                "no-overflow" => &mut out.no_overflow,
                _ => return None,
            };
            if std::mem::replace(flag, true) {
                return None;
            }
            any = true;
        }
        any.then_some(out)
    }

    fn to_css(self) -> String {
        let words: Vec<&str> = [
            (self.valid, "anchors-valid"),
            (self.visible, "anchors-visible"),
            (self.no_overflow, "no-overflow"),
        ]
        .into_iter()
        .filter_map(|(on, word)| on.then_some(word))
        .collect();
        if words.is_empty() {
            "always".into()
        } else {
            words.join(" ")
        }
    }
}

/// What a `@position-try` rule sets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    style: StyleRefinement,
    anchor: Option<Rc<AnchorStyle>>,
    align_self: Option<SelfAlign>,
    justify_self: Option<SelfAlign>,
}

/// A position option: the box's own style, with a rule over it, turned by the tactics.
#[derive(Clone, Debug, PartialEq)]
pub struct TryOption {
    patch: Option<Rc<Patch>>,
    tactics: Box<[Tactic]>,
}

/// The part of a box's style that places it.
#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    pub style: StyleRefinement,
    pub anchor: Option<Rc<AnchorStyle>>,
    pub align_self: Option<SelfAlign>,
    pub justify_self: Option<SelfAlign>,
}

impl Position {
    pub fn new(style: StyleRefinement, x: &crate::Extras) -> Self {
        Self {
            style,
            anchor: x.anchor.clone(),
            align_self: x.align_self,
            justify_self: x.justify_self,
        }
    }

    pub fn with(mut self, option: &TryOption) -> Self {
        use gpui::Refineable as _;
        if let Some(patch) = &option.patch {
            self.style.refine(&patch.style);
            if let Some(over) = &patch.anchor {
                Rc::make_mut(self.anchor.get_or_insert_with(Default::default)).refine(over);
            }
            self.align_self = patch.align_self.or(self.align_self);
            self.justify_self = patch.justify_self.or(self.justify_self);
        }
        for &tactic in &option.tactics {
            self.flip(tactic);
        }
        self
    }

    fn flip(&mut self, tactic: Tactic) {
        use Field::*;
        let pairs: &[(Field, Field)] = match tactic {
            Tactic::Block => &[(Top, Bottom), (MarginTop, MarginBottom)],
            Tactic::Inline => &[(Left, Right), (MarginLeft, MarginRight)],
            Tactic::Start => &[
                (Top, Left),
                (Bottom, Right),
                (MarginTop, MarginLeft),
                (MarginBottom, MarginRight),
                (Width, Height),
                (MinWidth, MinHeight),
                (MaxWidth, MaxHeight),
            ],
        };
        for &(a, b) in pairs {
            let (from_a, from_b) = (a.of(&self.style), b.of(&self.style));
            a.set(&mut self.style, from_b);
            b.set(&mut self.style, from_a);
        }
        if let Some(anchor) = &mut self.anchor {
            let anchor = Rc::make_mut(anchor);
            for &(a, b) in pairs {
                anchor.values.swap(a as usize, b as usize);
            }
            for value in anchor.values.iter_mut().flatten() {
                let moved = value.flipped(tactic);
                *value = Rc::new(moved);
            }
            if let Some(Some(area)) = &mut anchor.area {
                *area = area.flipped(tactic);
            }
        }
        let mirror = |align: &mut Option<SelfAlign>| {
            if let Some(align) = align {
                align.to = match align.to {
                    AlignTo::Start => AlignTo::End,
                    AlignTo::End => AlignTo::Start,
                    to => to,
                };
            }
        };
        match tactic {
            Tactic::Block => mirror(&mut self.align_self),
            Tactic::Inline => mirror(&mut self.justify_self),
            Tactic::Start => {
                std::mem::swap(&mut self.align_self, &mut self.justify_self);
                std::mem::swap(&mut self.style.align_self, &mut self.style.vn_justify_self);
            }
        }
    }
}

/// A `@position-try` rule.
#[derive(Clone, Debug)]
pub(crate) struct TryRule {
    body: String,
    /// The rule's style when it reads no variable.
    fixed: Option<Rc<Patch>>,
}

impl TryRule {
    /// The name and body of the rule in `css`.
    pub(crate) fn parse(css: &str, diagnostics: &mut Vec<String>) -> Option<(Name, Self)> {
        let (head, rest) = css.split_once('{')?;
        let name = head.trim().get("@position-try".len()..)?.trim();
        if !dashed(name) {
            crate::mapper::once(
                diagnostics,
                format!("`@position-try {name}` needs a name that starts with `--`"),
            );
            return None;
        }
        let mut body = String::new();
        for declaration in top_level(rest.trim().strip_suffix('}')?, b';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let (property, value) = (property.trim().to_ascii_lowercase(), value.trim());
            let mut refuse = |why: &str| {
                crate::mapper::once(
                    diagnostics,
                    format!("`{property}` in `@position-try {name}` was dropped: {why}"),
                );
            };
            if !in_try_rule(&property) {
                refuse("a position option sets only insets, margins, sizes, self-alignment, `position-anchor` and `position-area`");
            } else if value
                .to_ascii_lowercase()
                .replace(' ', "")
                .ends_with("!important")
            {
                refuse("`!important` is not allowed here");
            } else {
                body.push_str(&format!("{property}:{value};"));
            }
        }
        let fixed = (!crate::vars::references(&body, |_| true))
            .then(|| Rc::new(Patch::parse(&body, diagnostics)));
        Some((name.into(), Self { body, fixed }))
    }

    pub(crate) fn patch(
        &self,
        vars: &crate::Vars,
        env: &crate::Env,
        diagnostics: &mut Vec<String>,
    ) -> Rc<Patch> {
        if let Some(fixed) = &self.fixed {
            return fixed.clone();
        }
        let body: String = top_level(&self.body, b';')
            .into_iter()
            .filter(|declaration| !declaration.is_empty())
            .filter_map(|declaration| crate::vars::substitute_with(declaration, vars, env).ok())
            .map(|declaration| declaration + ";")
            .collect();
        Rc::new(Patch::parse(&body, diagnostics))
    }
}

fn in_try_rule(property: &str) -> bool {
    Field::named(property).is_some()
        || align_axes(property).is_some()
        || matches!(property, "position-anchor" | "position-area")
}

impl Patch {
    fn parse(body: &str, diagnostics: &mut Vec<String>) -> Self {
        let inline = crate::parse_inline_style(body, diagnostics);
        Self {
            style: inline.refinement.map(|r| (*r).clone()).unwrap_or_default(),
            anchor: inline.extras.anchor,
            align_self: inline.extras.align_self,
            justify_self: inline.extras.justify_self,
        }
    }
}

/// The options the declared fallbacks stand for. `rule` finds a `@position-try` rule; an entry that
/// names none is skipped.
pub(crate) fn resolve_options(
    x: &mut crate::Extras,
    rule: &mut dyn FnMut(&Name) -> Option<Rc<Patch>>,
) {
    let Some(anchor) = &mut x.anchor else {
        return;
    };
    let Some(fallbacks) = anchor.fallbacks.clone().filter(|f| !f.is_empty()) else {
        return;
    };
    let options = fallbacks.iter().filter_map(|fallback| match fallback {
        Fallback::Area(area) => Some(TryOption {
            patch: Some(Rc::new(Patch {
                anchor: Some(Rc::new(AnchorStyle {
                    area: Some(Some(*area)),
                    ..AnchorStyle::default()
                })),
                ..Patch::default()
            })),
            tactics: Box::default(),
        }),
        Fallback::Try { name, tactics } => Some(TryOption {
            patch: match name {
                Some(name) => Some(rule(name)?),
                None => None,
            },
            tactics: tactics.iter().map(|t| t.0).collect(),
        }),
    });
    let options = options.collect();
    Rc::make_mut(anchor).options = options;
}

impl AnchorStyle {
    pub(crate) fn refine(&mut self, other: &Self) {
        fn take<T: Clone>(to: &mut Option<T>, from: &Option<T>) {
            if from.is_some() {
                to.clone_from(from);
            }
        }
        take(&mut self.names, &other.names);
        take(&mut self.scope, &other.scope);
        take(&mut self.position_anchor, &other.position_anchor);
        take(&mut self.area, &other.area);
        take(&mut self.fallbacks, &other.fallbacks);
        take(&mut self.order, &other.order);
        take(&mut self.visibility, &other.visibility);
        take(&mut self.scaled, &other.scaled);
        for (to, from) in self.values.iter_mut().zip(&other.values) {
            take(to, from);
        }
    }

    pub fn value(&self, field: Field) -> Option<&Rc<Value>> {
        self.values[field as usize].as_ref()
    }

    /// The property's computed value, for `getComputedStyle()`.
    pub fn css(this: Option<&Self>, name: &str) -> Option<String> {
        let list = |names: &[Name]| match names {
            [] => "none".to_owned(),
            _ => names.join(", "),
        };
        Some(match name {
            "anchor-name" => list(this.and_then(|a| a.names.as_deref()).unwrap_or_default()),
            "anchor-scope" => match this.and_then(|a| a.scope.as_ref()) {
                None | Some(Scope::None) => "none".into(),
                Some(Scope::All) => "all".into(),
                Some(Scope::Names(names)) => list(names),
            },
            "position-anchor" => match this.and_then(|a| a.position_anchor.as_ref()) {
                None | Some(PositionAnchor::Normal) => "normal".into(),
                Some(PositionAnchor::None) => "none".into(),
                Some(PositionAnchor::Auto) => "auto".into(),
                Some(PositionAnchor::MatchParent) => "match-parent".into(),
                Some(PositionAnchor::Name(name)) => name.to_string(),
            },
            "position-area" => match this.and_then(|a| a.area).flatten() {
                None => "none".into(),
                Some(area) => area.to_css(),
            },
            "position-try-fallbacks" => fallbacks_css(this),
            "position-try-order" => this
                .and_then(|a| a.order)
                .unwrap_or(TryOrder::Normal)
                .to_css()
                .into(),
            "position-try" => match this.and_then(|a| a.order) {
                None | Some(TryOrder::Normal) => fallbacks_css(this),
                Some(order) => format!("{} {}", order.to_css(), fallbacks_css(this)),
            },
            "position-visibility" => this.and_then(|a| a.visibility).unwrap_or_default().to_css(),
            "position-scale" => match this.and_then(|a| a.scaled) {
                Some(true) => "anchor".into(),
                _ => "none".into(),
            },
            _ => return None,
        })
    }
}

fn fallbacks_css(this: Option<&AnchorStyle>) -> String {
    match this.and_then(|a| a.fallbacks.as_deref()) {
        None | Some([]) => "none".into(),
        Some(list) => list
            .iter()
            .map(Fallback::to_css)
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A self-alignment to `anchor-center` as `getComputedStyle()` writes it.
pub fn alignment_css(align: Option<SelfAlign>) -> Option<&'static str> {
    let align = align.filter(|a| a.to == AlignTo::AnchorCenter)?;
    Some(match align.safe {
        Some(true) => "safe anchor-center",
        Some(false) => "unsafe anchor-center",
        None => "anchor-center",
    })
}

const PROPERTIES: [&str; 9] = [
    "anchor-name",
    "anchor-scope",
    "position-anchor",
    "position-area",
    "position-try",
    "position-try-fallbacks",
    "position-try-order",
    "position-visibility",
    "position-scale",
];

pub fn property(name: &str) -> Option<&'static str> {
    PROPERTIES
        .into_iter()
        .find(|p| p.eq_ignore_ascii_case(name))
}

/// Whether a declaration left for the cascade could set an anchor style.
pub(crate) fn declares(name: &str, value: &str) -> bool {
    property(name).is_some() || align_axes(name).is_some() || takes(name, value)
}

fn names(text: &str) -> Option<Rc<[Name]>> {
    top_level(text, b',')
        .into_iter()
        .map(|name| dashed(name).then(|| Name::from(name)))
        .collect()
}

pub(crate) fn dashed(text: &str) -> bool {
    text.len() > 2 && text.starts_with("--") && !text.contains(char::is_whitespace)
}

/// Sets one of [`property`]'s properties from its value.
pub(crate) fn apply(property: &str, value: &str, x: &mut crate::Extras) -> Result<(), String> {
    let value = value.trim();
    let keyword = value.to_ascii_lowercase();
    let initial = matches!(
        keyword.as_str(),
        "initial" | "unset" | "revert" | "revert-layer"
    );
    let mut patch = AnchorStyle::default();
    let ok = match property {
        "anchor-name" => {
            patch.names = if initial || keyword == "none" {
                Some(Rc::from([]))
            } else {
                names(value)
            };
            patch.names.is_some()
        }
        "anchor-scope" => {
            patch.scope = match keyword.as_str() {
                _ if initial => Some(Scope::None),
                "none" => Some(Scope::None),
                "all" => Some(Scope::All),
                _ => names(value).map(Scope::Names),
            };
            patch.scope.is_some()
        }
        "position-anchor" => {
            patch.position_anchor = match keyword.as_str() {
                _ if initial => Some(PositionAnchor::Normal),
                "normal" => Some(PositionAnchor::Normal),
                "none" => Some(PositionAnchor::None),
                "auto" => Some(PositionAnchor::Auto),
                "match-parent" => Some(PositionAnchor::MatchParent),
                _ => dashed(value).then(|| PositionAnchor::Name(value.into())),
            };
            patch.position_anchor.is_some()
        }
        "position-area" => {
            patch.area = if initial || keyword == "none" {
                Some(None)
            } else {
                PositionArea::parse(value).map(Some)
            };
            patch.area.is_some()
        }
        "position-try-fallbacks" => {
            patch.fallbacks = parse_fallbacks(value, initial);
            patch.fallbacks.is_some()
        }
        "position-try-order" => {
            patch.order = if initial {
                Some(TryOrder::Normal)
            } else {
                TryOrder::parse(&keyword)
            };
            patch.order.is_some()
        }
        "position-try" => {
            let (first, rest) = value.split_once(char::is_whitespace).unwrap_or((value, ""));
            let order = TryOrder::parse(&first.to_ascii_lowercase());
            patch.order = Some(order.unwrap_or(TryOrder::Normal));
            patch.fallbacks = parse_fallbacks(if order.is_some() { rest } else { value }, initial);
            patch.fallbacks.is_some()
        }
        "position-visibility" => {
            patch.visibility = if initial {
                Some(Visibility::default())
            } else {
                Visibility::parse(&keyword)
            };
            patch.visibility.is_some()
        }
        "position-scale" => {
            patch.scaled = match keyword.as_str() {
                _ if initial => Some(false),
                "none" => Some(false),
                "anchor" => Some(true),
                _ => None,
            };
            patch.scaled.is_some()
        }
        _ => false,
    };
    if !ok {
        return Err(format!("`{property}: {value}` is not valid"));
    }
    x.refine_anchor(&Rc::new(patch));
    Ok(())
}

fn parse_fallbacks(text: &str, initial: bool) -> Option<Rc<[Fallback]>> {
    let text = text.trim();
    if initial || text.eq_ignore_ascii_case("none") {
        return Some(Rc::from([]));
    }
    top_level(text, b',')
        .into_iter()
        .map(Fallback::parse)
        .collect()
}

/// Whether a property has values an anchor sets.
pub(crate) fn could_take(name: &str) -> bool {
    Field::named(name).is_some() || align_axes(name).is_some()
}

/// Whether [`apply_value`] is the one to read this value.
pub(crate) fn takes(name: &str, text: &str) -> bool {
    (Field::named(name).is_some() && mentions(text))
        || (align_axes(name).is_some() && text.to_ascii_lowercase().contains("anchor-center"))
}

/// Sets an inset, size or margin that calls an anchor function, or a self-alignment to
/// `anchor-center`.
pub(crate) fn apply_value(
    name: &str,
    text: &str,
    r: &mut StyleRefinement,
    x: &mut crate::Extras,
) -> Result<(), String> {
    if let Some(axes) = align_axes(name) {
        return apply_alignment(name, axes, text, r, x);
    }
    let fields = Field::named(name).unwrap_or_default();
    let values: Vec<&str> = words(text).collect();
    if values.len() > fields.len() {
        return Err(format!("`{name}: {text}` has too many values"));
    }
    let value_of = |side: usize| match (fields.len(), values.len()) {
        (_, 1) => values[0],
        (4, 2) => values[side % 2],
        (4, 3) if side == 3 => values[1],
        _ => values[side],
    };
    let mut patch = AnchorStyle::default();
    let mut lengths = Vec::with_capacity(fields.len());
    for (side, &field) in fields.iter().enumerate() {
        let value = value_of(side);
        let dropped = |why: &str| format!("`{name}: {text}` was dropped: {why}");
        lengths.push(if mentions(value) {
            let value = Value::parse(value, field).map_err(|why| dropped(&why))?;
            patch.values[field as usize] = Some(Rc::new(value));
            pending()
        } else if value.eq_ignore_ascii_case("auto") {
            Length::Auto
        } else {
            LengthPercentage::parse_string(value)
                .ok()
                .and_then(|v| crate::mapper::lp_definite(&v))
                .map(Length::Definite)
                .ok_or_else(|| dropped(&format!("`{value}` is not a length")))?
        });
    }
    for (field, length) in fields.iter().zip(lengths) {
        field.set(r, Some(length));
    }
    x.refine_anchor(&Rc::new(patch));
    Ok(())
}

/// The block and inline alignment a property sets.
fn align_axes(name: &str) -> Option<(bool, bool)> {
    match name {
        "align-self" => Some((true, false)),
        "justify-self" => Some((false, true)),
        "place-self" => Some((true, true)),
        _ => None,
    }
}

fn apply_alignment(
    name: &str,
    (block, inline): (bool, bool),
    text: &str,
    r: &mut StyleRefinement,
    x: &mut crate::Extras,
) -> Result<(), String> {
    if let Some(align) = SelfAlign::anchor_center(text) {
        // A box no anchor places centres as `center` does.
        if block {
            r.align_self = Some(gpui::AlignItems::Center);
            r.vn_align_self_auto = Some(false);
            x.align_self = Some(align);
        }
        if inline {
            r.vn_justify_self = Some(gpui::AlignItems::Center);
            r.vn_justify_self_auto = Some(false);
            x.justify_self = Some(align);
        }
        return Ok(());
    }
    if block && inline {
        let words: Vec<&str> = words(text).collect();
        for at in 1..words.len() {
            let (mut both, mut extras) = (r.clone(), x.clone());
            let mut set = |name, words: &[&str]| {
                crate::mapper::apply_text(name, &words.join(" "), &mut both, &mut extras)
            };
            if set("align-self", &words[..at]) && set("justify-self", &words[at..]) {
                (*r, *x) = (both, extras);
                return Ok(());
            }
        }
    }
    Err(format!("`{name}: {text}` is not valid"))
}

/// Whether an anchor places the box, or it has other positions to try. One that only names its
/// default anchor stays an ordinary out-of-flow box.
pub fn places(cs: &crate::ComputedStates) -> bool {
    let x = &cs.extras;
    x.anchor.is_some()
        && (places_style(&cs.base, x)
            || (cs.base.position == Some(gpui::Position::Absolute)
                && cs.rungs(0).any(|(_, _, rung)| reads_length(rung, x))))
}

/// [`places`] for a box without states.
pub fn places_style(style: &StyleRefinement, x: &crate::Extras) -> bool {
    let Some(anchor) = x.anchor.as_deref() else {
        return false;
    };
    let centers = |a: Option<SelfAlign>| a.is_some_and(|a| a.to == AlignTo::AnchorCenter);
    style.position == Some(gpui::Position::Absolute)
        && (anchor.area.flatten().is_some()
            || !anchor.options.is_empty()
            || anchor.visibility.is_some_and(|v| v.no_overflow)
            || reads_length(style, x)
            || (anchor.position_anchor.is_some()
                && (centers(x.align_self) || centers(x.justify_self))))
}

/// An expression a later plain length replaced is still in `x`, so the length decides.
fn reads_length(style: &StyleRefinement, x: &crate::Extras) -> bool {
    x.anchor.as_deref().is_some_and(|anchor| {
        FIELDS
            .into_iter()
            .any(|f| is_pending(f.of(style)) && anchor.value(f).is_some())
    })
}

/// Whether the box has a transition for the length.
pub fn transitions(cs: &crate::ComputedStates, field: Field) -> bool {
    crate::transition::spec_for(&cs.transitions, &field.transition())
        .is_some_and(|spec| !spec.is_instant())
}

/// Resolves the pending lengths of a box in flow, or of one of its states: no anchor can place it.
pub(crate) fn settle(r: &mut StyleRefinement, x: &crate::Extras) {
    let Some(anchor) = x.anchor.as_deref() else {
        return;
    };
    for field in FIELDS {
        if is_pending(field.of(r)) {
            field.set(r, anchor.value(field).and_then(|v| v.without_anchor()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accepts_declaration as accepts;

    fn extras(css: &str) -> (StyleRefinement, crate::Extras) {
        let mut diagnostics = Vec::new();
        let style = crate::parse_inline_style(css, &mut diagnostics);
        assert!(diagnostics.is_empty(), "{css}: {diagnostics:?}");
        (
            style.refinement.map(|r| (*r).clone()).unwrap_or_default(),
            style.extras,
        )
    }

    fn computed(property: &str, value: &str) -> String {
        let (_, x) = extras(&format!("{property}: {value}"));
        AnchorStyle::css(x.anchor.as_deref(), property).unwrap()
    }

    /// Resolves against an anchor `--a` 100 wide and 40 high at (200, 300) and a default anchor
    /// half that size at the origin.
    fn answer(field: Field, query: Query<'_>) -> Option<f32> {
        let rect = match query {
            Query::Side { name, .. } | Query::Size { name, .. } => match name {
                Some(name) if &**name == "--a" => (200., 300., 100., 40.),
                Some(_) => return None,
                None => (0., 0., 50., 20.),
            },
        };
        Some(match query {
            Query::Side { side, .. } => {
                let along = side.along(field)?;
                if field.vertical() {
                    rect.1 + rect.3 * along
                } else {
                    rect.0 + rect.2 * along
                }
            }
            Query::Size { vertical, .. } => {
                if vertical {
                    rect.3
                } else {
                    rect.2
                }
            }
        })
    }

    fn resolved(field: Field, name: &str, value: &str) -> Option<f32> {
        let (r, x) = extras(&format!("position: absolute; {name}: {value}"));
        assert!(is_pending(field.of(&r)), "{name}: {value}");
        let value = x.anchor.unwrap().value(field).unwrap().clone();
        value.resolve(1000., &mut |q| answer(field, q))
    }

    #[test]
    fn a_plain_length_after_an_anchor_leaves_an_ordinary_box() {
        for (css, placed) in [
            ("position: absolute; top: anchor(--a bottom)", true),
            (
                "position: absolute; top: anchor(--a bottom); top: 9px",
                false,
            ),
            ("position: absolute; top: 9px; position-area: top", true),
            ("position: relative; top: anchor(--a bottom)", false),
        ] {
            let (style, x) = extras(css);
            assert_eq!(places_style(&style, &x), placed, "{css}");
        }
    }

    #[test]
    fn a_fallback_in_em_is_of_the_boxs_own_font() {
        let engine =
            crate::Engine::compile(".box { font-size: 32px; width: anchor-size(width, 2em) }");
        let cs = engine.compute(crate::tests::box_node(), None, &crate::Env::default());
        assert_eq!(cs.base.size.width, Some(gpui::px(64.).into()));
    }

    #[test]
    fn a_later_rule_takes_the_scale_of_the_anchor_back() {
        assert_eq!(computed("position-scale", "ANCHOR"), "anchor");
        let engine = crate::Engine::compile(
            ".box { position-anchor: --a; position-scale: anchor } .box { position-scale: none }",
        );
        let cs = engine.compute(crate::tests::box_node(), None, &crate::Env::default());
        let anchor = cs.extras.anchor.as_deref();
        assert_eq!(AnchorStyle::css(anchor, "position-scale").unwrap(), "none");
        assert_eq!(AnchorStyle::css(anchor, "position-anchor").unwrap(), "--a");
        assert!(!accepts("position-scale", "2"));
    }

    #[test]
    fn position_area_computes_as_chromium_writes_it() {
        for (value, expected) in [
            ("top left", "left top"),
            ("center left", "left center"),
            ("top center", "center top"),
            ("span-all top", "top"),
            ("self-inline-end span-all", "self-inline-end"),
            ("center center", "center"),
            ("span-all span-all", "span-all"),
            ("block-start inline-end", "start end"),
            ("inline-start center", "center start"),
            ("self-block-start self-inline-end", "self-start self-end"),
            ("block-start", "block-start"),
            ("span-inline-start", "span-inline-start"),
            ("BOTTOM Span-Right", "span-right bottom"),
        ] {
            assert_eq!(computed("position-area", value), expected, "{value}");
        }
        for value in [
            "top bottom",
            "top top",
            "top start",
            "start self-start",
            "block-start self-inline-start",
            "block-start block-end",
            "x-self-start",
            "top left center",
        ] {
            assert!(!accepts("position-area", value), "{value}");
        }
    }

    #[test]
    fn position_area_tracks_are_horizontal_then_vertical() {
        let tracks = |v| PositionArea::parse(v).unwrap().tracks();
        assert_eq!(tracks("bottom span-right"), (CENTER | END, END));
        assert_eq!(tracks("left"), (START, ALL));
        assert_eq!(tracks("block-end inline-start"), (START, END));
        assert_eq!(tracks("start end"), (END, START));
        assert_eq!(tracks("start"), (START, START));
        assert_eq!(tracks("inline-end"), (END, ALL));
        assert_eq!(tracks("center y-end"), (CENTER, END));
    }

    #[test]
    fn names_and_scopes() {
        assert_eq!(computed("anchor-name", "--a,--b"), "--a, --b");
        assert_eq!(computed("anchor-scope", "ALL"), "all");
        assert_eq!(computed("position-anchor", "--Menu"), "--Menu");
        for (name, value) in [
            ("anchor-name", "--a --b"),
            ("anchor-name", "a"),
            ("anchor-name", "none, --a"),
            ("anchor-scope", "--a all"),
            ("position-anchor", "--a, --b"),
        ] {
            assert!(!accepts(name, value), "{name}: {value}");
        }
    }

    #[test]
    fn anchor_functions_resolve() {
        for (field, name, value, expected) in [
            (Field::Top, "top", "anchor(--a bottom)", Some(340.)),
            (Field::Top, "top", "anchor(bottom --a)", Some(340.)),
            (Field::Left, "left", "anchor(--a 25%)", Some(225.)),
            (
                Field::Left,
                "left",
                "anchor(--a calc(20% + 5%))",
                Some(225.),
            ),
            (Field::Top, "top", "anchor(outside)", Some(20.)),
            (Field::Bottom, "bottom", "anchor(--a inside)", Some(340.)),
            (Field::Top, "top", "anchor(--a left)", None),
            (Field::Top, "top", "anchor(--a left, 5%)", Some(50.)),
            (
                Field::Top,
                "top",
                "anchor(--x top, anchor(--a top))",
                Some(300.),
            ),
            (
                Field::Left,
                "left",
                "calc(anchor(--a right) + 10% - 5px)",
                Some(395.),
            ),
            (
                Field::Left,
                "left",
                "calc(anchor(--x right, calc(1px + 2px)) * 2)",
                Some(6.),
            ),
            (Field::Width, "width", "anchor-size()", Some(50.)),
            (Field::Width, "width", "anchor-size(--a)", Some(100.)),
            (Field::Width, "width", "anchor-size(--a height)", Some(40.)),
            (Field::Width, "width", "anchor-size(10px)", Some(50.)),
            (
                Field::MaxHeight,
                "max-height",
                "min(anchor-size(--a block), 30px)",
                Some(30.),
            ),
            (
                Field::MarginLeft,
                "margin-inline-start",
                "anchor-size(--a self-inline)",
                Some(100.),
            ),
            (
                Field::Left,
                "inset",
                "0 anchor(--a right) auto anchor(--a left)",
                Some(200.),
            ),
        ] {
            assert_eq!(resolved(field, name, value), expected, "{name}: {value}");
        }
    }

    #[test]
    fn anchor_functions_are_refused_where_chromium_refuses_them() {
        for (name, value) in [
            ("top", "anchor()"),
            ("top", "anchor(--a)"),
            ("top", "anchor(--a top, auto)"),
            ("top", "anchor(--a top,)"),
            ("top", "anchor(--a --b top)"),
            ("width", "anchor(--a right)"),
            ("width", "anchor-size(, 10px)"),
            ("width", "anchor-size(--a tall)"),
            ("padding-left", "anchor-size(width)"),
            ("align-items", "anchor-center"),
            ("justify-content", "anchor-center"),
        ] {
            assert!(!accepts(name, value), "{name}: {value}");
        }
        for (name, value) in [
            ("align-self", "safe anchor-center"),
            ("place-self", "anchor-center"),
            ("place-self", "start unsafe anchor-center"),
        ] {
            assert!(accepts(name, value), "{name}: {value}");
        }
    }

    #[test]
    fn the_last_declaration_wins_whether_or_not_it_reads_an_anchor() {
        let (r, _) = extras("position: absolute; top: anchor(top); top: 4px");
        assert_eq!(r.inset.top, Some(gpui::px(4.).into()));
        let (r, x) = extras("position: absolute; inset: 4px; top: anchor(--a top)");
        assert!(is_pending(r.inset.top));
        assert_eq!(r.inset.left, Some(gpui::px(4.).into()));
        assert!(x.anchor.unwrap().value(Field::Top).is_some());
    }

    #[test]
    fn position_try_computes_as_chromium_writes_it() {
        for (property, value, expected) in [
            ("position-try-fallbacks", "flip-block --a", "--a flip-block"),
            (
                "position-try-fallbacks",
                "flip-inline flip-block, top left, --b",
                "flip-inline flip-block, left top, --b",
            ),
            ("position-try-fallbacks", "none", "none"),
            ("position-try-order", "Most-Width", "most-width"),
            (
                "position-try",
                "most-height flip-start",
                "most-height flip-start",
            ),
            ("position-try", "normal none", "none"),
            ("position-visibility", "always", "always"),
            (
                "position-visibility",
                "no-overflow anchors-visible",
                "anchors-visible no-overflow",
            ),
        ] {
            assert_eq!(computed(property, value), expected, "{property}: {value}");
        }
        for (property, value) in [
            ("position-try-fallbacks", "flip-block --a flip-inline"),
            ("position-try-fallbacks", "flip-block flip-block"),
            ("position-try-fallbacks", "top flip-block"),
            ("position-try-fallbacks", "none, --a"),
            ("position-try-fallbacks", "--a,"),
            ("position-try", "most-width"),
            ("position-visibility", "always no-overflow"),
        ] {
            assert!(!accepts(property, value), "{property}: {value}");
        }
        assert_eq!(
            AnchorStyle::css(None, "position-visibility").unwrap(),
            "anchors-visible"
        );
    }

    /// The first position option of `.box`.
    fn option(css: &str) -> Position {
        let engine = crate::Engine::compile(css);
        assert!(engine.diagnostics.is_empty(), "{:?}", engine.diagnostics);
        let cs = engine.compute(crate::tests::box_node(), None, &crate::Env::default());
        let options = cs.extras.anchor.as_ref().unwrap().options.clone();
        Position::new((*cs.base).clone(), &cs.extras).with(&options[0])
    }

    #[test]
    fn tactics_turn_every_property_that_places_a_box() {
        let of = |tactics: &str| {
            option(&format!(
                ".box {{ position: absolute; top: anchor(bottom); left: anchor(20%); right: 3px; width: anchor-size(width); max-width: 9px; margin: 1px 2px 3px 4px; align-self: start; position-area: top span-right; position-try-fallbacks: {tactics} }}"
            ))
        };
        let side = |p: &Position, field: Field| {
            let value = p.anchor.as_ref().unwrap().value(field).unwrap().clone();
            value.resolve(0., &mut |q| match q {
                Query::Side { side, .. } => side.along(field),
                Query::Size { vertical, .. } => Some(if vertical { 7. } else { 5. }),
            })
        };
        let area = |p: &Position| AnchorStyle::css(p.anchor.as_deref(), "position-area").unwrap();

        let p = of("flip-block");
        assert_eq!(side(&p, Field::Bottom), Some(0.));
        assert!(p.style.inset.top.is_none());
        assert_eq!(p.style.margin.top, Some(gpui::px(3.).into()));
        assert_eq!(p.align_self.unwrap().to, AlignTo::End);
        assert_eq!(area(&p), "span-right bottom");

        let p = of("flip-inline");
        assert_eq!(side(&p, Field::Right), Some(0.8));
        assert_eq!(p.style.inset.left, Some(gpui::px(3.).into()));
        assert_eq!(p.style.margin.left, Some(gpui::px(2.).into()));
        assert_eq!(area(&p), "span-left top");

        let p = of("flip-start");
        assert_eq!(side(&p, Field::Left), Some(1.));
        assert_eq!(side(&p, Field::Top), Some(0.2));
        assert_eq!(side(&p, Field::Height), Some(7.));
        assert_eq!(p.style.max_size.height, Some(gpui::px(9.).into()));
        assert_eq!(p.style.margin.left, Some(gpui::px(1.).into()));
        assert_eq!(p.justify_self.unwrap().to, AlignTo::Start);
        assert_eq!(area(&p), "left span-bottom");

        assert_eq!(area(&of("flip-block flip-start")), "right span-bottom");
    }

    #[test]
    fn a_position_try_rule_sets_only_what_places_a_box() {
        let css = ".box { --gap: 6px; position: absolute; top: 1px; position-try-fallbacks: --missing, --t flip-block }
             @position-try --t { top: var(--gap); width: 50px }
             @media (min-width: 1px) { @position-try --t { bottom: var(--gap); margin: 2px } }";
        let p = option(css);
        assert_eq!(p.style.inset.top, Some(gpui::px(6.).into()));
        assert_eq!(p.style.inset.bottom, Some(gpui::px(1.).into()));
        assert_eq!(p.style.margin.left, Some(gpui::px(2.).into()));
        assert_eq!(p.style.size.width, None);

        let engine = crate::Engine::compile(
            "@position-try --t { color: red; top: 1px !important; left: 2px } @position-try t { top: 0 }",
        );
        assert_eq!(engine.diagnostics.len(), 3, "{:?}", engine.diagnostics);
    }

    #[test]
    fn a_box_in_flow_takes_the_fallback() {
        let engine = crate::Engine::compile(
            ".box { width: anchor-size(--a width, 30px); height: anchor-size(--a height) }",
        );
        let cs = engine.compute(crate::tests::box_node(), None, &crate::Env::default());
        assert_eq!(cs.base.size.width, Some(gpui::px(30.).into()));
        assert_eq!(cs.base.size.height, None);
    }
}
