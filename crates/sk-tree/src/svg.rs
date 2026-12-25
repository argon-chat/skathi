//! Inline `<svg>` — a LEAF that gpui rasterises: the subtree is serialized once and handed to resvg;
//! its children are not lowered into boxes (they would double-render every icon and distort `gap`).
//!
//! Size is ordinary CSS on the `<svg>`; resvg rasterises at the laid-out device size. Colour takes one
//! of two paths ([`Paint`]): the mask path (`Paint::Mono`: every painted part is `currentColor`, a
//! cached alpha mask tinted by the text colour, so a `:hover` recolour does not re-rasterise) or the
//! colour path (`Paint::Colour`: anything else, rasterised in full colour and cached by [`RasterKey`]).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, Bounds, Pixels, RenderImage, Window};

use crate::tree::{Kind, Tree};
use crate::windows::{self, WinKey};

mod geometry;

/// The viewport that supplies user units to a shape serialized inside an SVG leaf.
pub(crate) fn sizing_viewport(t: &Tree, id: u32) -> Option<u32> {
    let n = t.node(id)?;
    if !geometry::has_dimensions(t.name(n.tag)) {
        return None;
    }
    enclosing_viewport(t, n.parent)
}

fn enclosing_viewport(t: &Tree, mut id: u32) -> Option<u32> {
    while let Some(n) = t.node(id) {
        if matches!(t.name(n.tag), "svg" | "symbol") {
            return Some(id);
        }
        id = n.parent;
    }
    None
}

pub(crate) fn viewport_user_size(t: &Tree, mut id: u32) -> Option<(f32, f32)> {
    let mut inner = Vec::new();
    let mut size = loop {
        if let Some([w, h]) = t.prop(id, "viewBox").and_then(geometry::view_box_size) {
            break (w, h);
        }
        let n = t.node(id)?;
        let Some(parent) = enclosing_viewport(t, n.parent) else {
            let (_, _, w, h) = crate::render::bounds_of(id)?;
            break (w, h);
        };
        inner.push(id);
        id = parent;
    };
    for id in inner.into_iter().rev() {
        size = (
            used_dimension(t, id, "width", size.0, size.0),
            used_dimension(t, id, "height", size.1, size.1),
        );
    }
    Some(size)
}

pub(crate) fn intrinsic_size(t: &Tree, id: u32, style: &mut gpui::StyleRefinement) -> Option<f32> {
    use gpui::{px, Length};
    let dimension = |name| {
        let v = t.prop(id, name)?.trim();
        if let Some(percent) = v.strip_suffix('%') {
            let percent = percent.parse::<f32>().ok()?;
            return (percent.is_finite() && percent >= 0.)
                .then(|| Length::Definite(gpui::relative(percent / 100.)));
        }
        let value = sk_css::svg_user_length(v, 0.)?;
        (value.is_finite() && value >= 0.).then(|| Length::Definite(px(value).into()))
    };
    let (width, height) = (dimension("width"), dimension("height"));
    style.size.width = style.size.width.or(width);
    style.size.height = style.size.height.or(height);
    let absolute = |length| match length {
        Some(Length::Definite(gpui::DefiniteLength::Absolute(v))) => {
            Some(f32::from(v.to_pixels(px(sk_css::rem_basis()))))
        }
        _ => None,
    };
    let natural = absolute(width)
        .zip(absolute(height))
        .filter(|&(w, h)| w > 0. && h > 0.);
    let ratio = style
        .aspect_ratio
        .filter(|r| *r > 0.)
        .or_else(|| {
            t.prop(id, "viewBox")
                .and_then(geometry::view_box_size)
                .map(|[w, h]| w / h)
        })
        .or_else(|| natural.map(|(w, h)| w / h));
    let ratio = ratio.filter(|r| r.is_finite() && *r > 0.)?;
    style.aspect_ratio = Some(ratio);
    if matches!(style.size.width, Some(Length::Definite(_)))
        || matches!(style.size.height, Some(Length::Definite(_)))
    {
        return None;
    }
    if let Some((w, h)) = natural {
        style.size.width = Some(px(w).into());
        style.size.height = Some(px(h).into());
        return None;
    }
    Some(ratio)
}

pub(crate) fn measure_auto(
    ratio: f32,
    known: gpui::Size<Option<Pixels>>,
    available: gpui::Size<gpui::AvailableSpace>,
) -> gpui::Size<Pixels> {
    let width = known
        .width
        .or_else(|| known.height.map(|h| h * ratio))
        .unwrap_or_else(|| match available.width {
            gpui::AvailableSpace::Definite(w) => w,
            gpui::AvailableSpace::MinContent => gpui::px(0.),
            gpui::AvailableSpace::MaxContent => gpui::px(300_f32.min(150. * ratio)),
        });
    gpui::size(width, known.height.unwrap_or(width / ratio))
}

fn used_dimension(t: &Tree, id: u32, name: &str, basis: f32, auto: f32) -> f32 {
    let css = t.node(id).and_then(|n| n.computed.as_ref()).and_then(|cs| {
        if name == "width" {
            cs.base.size.width
        } else {
            cs.base.size.height
        }
    });
    match css {
        Some(gpui::Length::Definite(length)) => {
            f32::from(length.to_pixels(gpui::px(basis).into(), gpui::px(sk_css::rem_basis())))
        }
        Some(gpui::Length::Auto) => auto,
        _ => t
            .prop(id, name)
            .and_then(|v| sk_css::svg_user_length(v, basis))
            .unwrap_or(auto),
    }
    .max(0.)
}

pub(crate) fn observed_size(t: &Tree, id: u32) -> Option<(f32, f32)> {
    let n = t.node(id)?;
    let viewport = enclosing_viewport(t, n.parent)?;
    let tag = t.name(n.tag);
    if tag == "rect" {
        return Some((
            rect_dimension(t, id, "width")?,
            rect_dimension(t, id, "height")?,
        ));
    }
    if !is_shape(tag) && !matches!(tag, "g" | "svg") {
        return None;
    }
    let (w, h) = viewport_user_size(t, viewport)?;
    let key = (
        t.sub_rev(viewport),
        t.computed_rev,
        w.to_bits(),
        h.to_bits(),
    );
    OBSERVED.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some((revision, size)) = cache.get(&id)
            && *revision == key
        {
            return *size;
        }
        let size = measure_geometry(t, id, w, h);
        cache.insert(id, (key, size));
        size
    })
}

type GeometryKey = (u64, u64, u32, u32);
type GeometryCache = HashMap<u32, (GeometryKey, Option<(f32, f32)>)>;

fn measure_geometry(t: &Tree, id: u32, w: f32, h: f32) -> Option<(f32, f32)> {
    // Serialized SVG children have no layout node. Measure the same geometry in viewport user units.
    let mut source = format!(r#"<svg xmlns="{SVG_NS}" width="{w}" height="{h}">"#);
    let mut class = Class::default();
    write_element(t, id, false, &Inherited::root(), &mut class, &mut source);
    source.push_str("</svg>");
    if !class.relative_geometry.is_empty() {
        source = geometry::materialize(&source, &class.relative_geometry, [w, h]);
    }
    let mut options = usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    options.image_href_resolver.resolve_data = Box::new(|_, _, _| None);
    let tree = usvg::Tree::from_str(&source, &options).ok()?;
    let bounds = tree.root().bounding_box();
    Some((bounds.width(), bounds.height()))
}

/// A rect has SVG geometry even when it has no gpui layout box or its other dimension is zero.
pub(crate) fn rect_dimension(t: &Tree, id: u32, name: &str) -> Option<f32> {
    let n = t.node(id)?;
    if t.name(n.tag) != "rect" {
        return None;
    }
    let viewport = enclosing_viewport(t, n.parent)?;
    let (w, h) = viewport_user_size(t, viewport).unwrap_or_default();
    Some(used_dimension(
        t,
        id,
        name,
        if name == "width" { w } else { h },
        0.,
    ))
}

pub(crate) struct SvgDoc {
    pub(crate) bytes: Vec<u8>,
    pub(crate) source: u64,
    pub(crate) paint: Paint,
    pub(crate) uses_current: bool,
    /// The cascade gave an element a paint sk-css does not carry (a paint server, `context-fill`); it is drawn in `currentColor`.
    pub(crate) css_paint_server: bool,
    relative_geometry: Vec<geometry::Attribute>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Paint {
    Mono,
    Colour(&'static str),
}

thread_local! {
    static OBSERVED: RefCell<GeometryCache> = RefCell::new(HashMap::new());
    static CACHE: RefCell<HashMap<u32, (u64, Rc<SvgDoc>)>> = RefCell::new(HashMap::new());
}

/// A dropped raster's atlas tile goes back to the window that painted it, at that window's next
/// frame.
pub(crate) fn gc(alive: impl Fn(u32) -> bool) {
    OBSERVED.with(|m| m.borrow_mut().retain(|&id, _| alive(id)));
    CACHE.with(|m| m.borrow_mut().retain(|&id, _| alive(id)));
    let dead: Vec<NodeRaster> = RASTERS.with(|m| {
        let mut m = m.borrow_mut();
        let ids: Vec<u32> = m.keys().copied().filter(|&id| !alive(id)).collect();
        ids.into_iter().filter_map(|id| m.remove(&id)).collect()
    });
    for r in dead {
        windows::queue_drops(r.win, [r.image]);
    }
}

pub(crate) fn document(t: &Tree, id: u32) -> Rc<SvgDoc> {
    let key = hash_subtree(t, id);
    CACHE.with(|m| {
        let mut m = m.borrow_mut();
        if let Some((cached, doc)) = m.get(&id) {
            if *cached == key {
                return doc.clone();
            }
        }
        let doc = Rc::new(build(t, id));
        m.insert(id, (key, doc.clone()));
        doc
    })
}

pub(crate) fn can_replay(t: &Tree, id: u32) -> bool {
    if !replayable_geometry(t, id, true, false) {
        return false;
    }
    let doc = document(t, id);
    doc.paint == Paint::Mono && !doc.css_paint_server
}

fn replayable_geometry(t: &Tree, id: u32, root: bool, metadata: bool) -> bool {
    let Some(node) = t.node(id) else { return false };
    match node.kind {
        Kind::Anchor => {
            return !root
                && node
                    .children
                    .iter()
                    .all(|&child| replayable_geometry(t, child, false, metadata))
        }
        Kind::Text => return !root && (metadata || node.text.trim().is_empty()),
        Kind::Element => {}
    }
    let tag = t.name(node.tag);
    let metadata = matches!(tag, "title" | "desc");
    if (root && tag != "svg")
        || (!root
            && !matches!(
                tag,
                "g" | "path"
                    | "rect"
                    | "circle"
                    | "ellipse"
                    | "line"
                    | "polyline"
                    | "polygon"
                    | "title"
                    | "desc"
            ))
    {
        return false;
    }
    if (!metadata && !node.text.trim().is_empty()) || t.is_group_anchor(id) {
        return false;
    }
    if let Some(cs) = &node.computed {
        if crate::filter::drop_shadow(&cs.base.vn_filter).is_some()
            || cs.extras.filter_url().is_some()
            || !cs.animations.is_empty()
            || cs
                .extras
                .background_urls
                .as_ref()
                .is_some_and(|urls| !urls.is_empty())
            || cs.extras.mask_images.is_some()
        {
            return false;
        }
        if !root
            && (cs.hover.is_some()
                || cs.active.is_some()
                || cs.focus.is_some()
                || cs.focus_visible.is_some()
                || cs.focus_within.is_some()
                || cs.group_hover.is_some()
                || cs.group_active.is_some()
                || cs.group_focus.is_some()
                || !cs.transitions.is_empty())
        {
            return false;
        }
    }
    for (key, value, _) in &node.props {
        let name = t.name(*key);
        if matches_ascii(
            name,
            &[
                "href",
                "xlink:href",
                "src",
                "xml:base",
                "externalResourcesRequired",
                "begin",
                "end",
                "dur",
                "repeatCount",
                "repeatDur",
                "keyTimes",
                "keySplines",
                "calcMode",
                "attributeName",
                "attributeType",
                "restart",
                "syncBehavior",
                "syncTolerance",
            ],
        ) || (name.eq_ignore_ascii_case("style") && !value.trim().is_empty())
            || replay_context_value(value)
        {
            return false;
        }
    }
    for (key, value) in &node.style {
        if t.name(*key).starts_with("animation") || replay_context_value(value) {
            return false;
        }
    }
    node.children
        .iter()
        .all(|&child| replayable_geometry(t, child, false, metadata))
}

fn matches_ascii(value: &str, names: &[&str]) -> bool {
    names.iter().any(|name| value.eq_ignore_ascii_case(name))
}

fn replay_context_value(value: &str) -> bool {
    ["url(", "context-fill", "context-stroke", "@import"]
        .into_iter()
        .any(|dependency| {
            value
                .as_bytes()
                .windows(dependency.len())
                .any(|part| part.eq_ignore_ascii_case(dependency.as_bytes()))
        })
}

fn build(t: &Tree, id: u32) -> SvgDoc {
    let mut out = String::with_capacity(256);
    let mut class = Class::default();
    write_element(t, id, true, &Inherited::root(), &mut class, &mut out);
    let mut relative_geometry = std::mem::take(&mut class.relative_geometry);
    if !relative_geometry.is_empty() {
        if let Some(size) = t.prop(id, "viewBox").and_then(geometry::view_box_size) {
            out = geometry::materialize(&out, &relative_geometry, size);
            relative_geometry.clear();
        } else {
            class.colour(NO_VIEWBOX);
        }
    }
    let uses_current = out.to_ascii_lowercase().contains("currentcolor");
    let mut h = std::collections::hash_map::DefaultHasher::new();
    out.hash(&mut h);
    let css_paint_server = class.server;
    SvgDoc {
        source: h.finish(),
        paint: class.finish(),
        uses_current,
        css_paint_server,
        relative_geometry,
        bytes: out.into_bytes(),
    }
}

fn attributes<'a>(
    t: &'a Tree,
    id: u32,
    n: &'a crate::tree::Node,
) -> impl Iterator<Item = (&'a str, Cow<'a, str>)> {
    n.props.iter().filter_map(move |(k, value, _)| {
        let name = t.name(*k);
        if value.contains('(') && matches!(name, "fill" | "stroke" | "color" | "stop-color") {
            if let Some(cs) = &n.computed {
                let env = windows::env_for_node(t, id, &crate::tree::env());
                return cs.vars.resolve_value(value, &env).map(|v| (name, v));
            }
        }
        Some((name, Cow::Borrowed(value.as_str())))
    })
}

fn cascaded(
    n: &crate::tree::Node,
    tag: &str,
    root: bool,
) -> Vec<(&'static str, Cow<'static, str>)> {
    let Some(cs) = &n.computed else {
        return Vec::new();
    };
    let x = &cs.extras;
    let mut out: Vec<(&'static str, Cow<'static, str>)> = Vec::new();
    if let Some(p) = x.fill {
        out.push(("fill", p.as_attr()));
    }
    if let Some(p) = x.stroke {
        out.push(("stroke", p.as_attr()));
    }
    if let Some(list) = &x.svg_presentation {
        for (name, value) in list.iter() {
            let attr = if *name == "stop-color" && value.eq_ignore_ascii_case("currentColor") {
                cs.color.map(|c| sk_css::SvgPaint::Color(c).as_attr())
            } else {
                None
            };
            out.push((name, attr.unwrap_or_else(|| Cow::Owned(value.to_string()))));
        }
    }
    if root {
        match cs.base.overflow.x {
            Some(gpui::Overflow::Visible) => out.push(("overflow", "visible".into())),
            Some(_) => out.push(("overflow", "hidden".into())),
            None => {}
        }
    } else {
        if let Some(color) = cs.base.text.color {
            out.push(("color", sk_css::SvgPaint::Color(color).as_attr()));
        }
        if geometry::has_dimensions(tag) {
            for (name, length) in [
                ("width", cs.base.size.width),
                ("height", cs.base.size.height),
            ] {
                match length {
                    Some(gpui::Length::Definite(v)) => {
                        out.push((name, sk_css::svg_length_text(v).into()))
                    }
                    Some(gpui::Length::Auto) => out.push((name, "auto".into())),
                    _ => {}
                }
            }
        }
        if let Some(o) = cs.base.opacity {
            out.push(("opacity", Cow::Owned(format!("{}", o.clamp(0.0, 1.0)))));
        }
        if cs.base.display == Some(gpui::Display::None) {
            out.push(("display", "none".into()));
        }
    }
    out
}

fn hash_cascaded(n: &crate::tree::Node, tag: &str, root: bool, h: &mut impl Hasher) {
    let Some(cs) = &n.computed else {
        0u8.hash(h);
        return;
    };
    1u8.hash(h);
    let x = &cs.extras;
    x.fill.hash(h);
    x.stroke.hash(h);
    x.svg_presentation.hash(h);
    if tag == "stop" {
        cs.color.hash(h);
    }
    if root {
        cs.base
            .overflow
            .x
            .map(|o| o == gpui::Overflow::Visible)
            .hash(h);
    } else {
        cs.base.text.color.hash(h);
        if geometry::has_dimensions(tag) {
            for length in [cs.base.size.width, cs.base.size.height] {
                match length {
                    Some(gpui::Length::Definite(v)) => {
                        std::mem::discriminant(&v).hash(h);
                        match v {
                            gpui::DefiniteLength::Absolute(a) => {
                                f32::from(a.to_pixels(gpui::px(sk_css::rem_basis())))
                                    .to_bits()
                                    .hash(h)
                            }
                            gpui::DefiniteLength::Fraction(f) => f.to_bits().hash(h),
                            gpui::DefiniteLength::Calc { fraction, pixels } => {
                                fraction.to_bits().hash(h);
                                f32::from(pixels).to_bits().hash(h);
                            }
                        }
                    }
                    Some(gpui::Length::Auto) => 1u8.hash(h),
                    _ => 0u8.hash(h),
                }
            }
        }
        cs.base.opacity.map(f32::to_bits).hash(h);
        (cs.base.display == Some(gpui::Display::None)).hash(h);
    }
}

fn overridden(declared: &[(&'static str, Cow<'static, str>)], name: &str) -> bool {
    declared.iter().any(|(p, _)| name.eq_ignore_ascii_case(p))
}

#[derive(Clone, Debug, PartialEq)]
enum Eff {
    None,
    /// `currentColor`, resolved per shape (it inherits as the keyword).
    Current,
    Url,
    Concrete(String),
}

enum Spec {
    Unset,
    Inherit,
    Is(Eff),
}

fn normalized(v: &str) -> String {
    v.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn paint_spec(v: &str) -> Spec {
    let l = normalized(v);
    match l.as_str() {
        "" => Spec::Unset,
        "inherit" => Spec::Inherit,
        "none" | "transparent" => Spec::Is(Eff::None),
        "currentcolor" => Spec::Is(Eff::Current),
        _ if l.starts_with("url(") => Spec::Is(Eff::Url),
        _ => Spec::Is(Eff::Concrete(l)),
    }
}

#[derive(Clone)]
struct Inherited {
    fill: Eff,
    stroke: Eff,
    color: Option<String>,
    /// False inside `<clipPath>` / `<mask>`: their content shapes coverage and paints no colour.
    painted: bool,
}

impl Inherited {
    fn root() -> Self {
        Inherited {
            fill: Eff::Concrete("black".into()),
            stroke: Eff::None,
            color: None,
            painted: true,
        }
    }
}

#[derive(Default)]
struct Class {
    relative_geometry: Vec<geometry::Attribute>,
    paints: Vec<String>,
    reason: Option<&'static str>,
    server: bool,
}

impl Class {
    fn colour(&mut self, why: &'static str) {
        self.reason.get_or_insert(why);
    }

    fn paint(&mut self, p: &Eff, color: &Option<String>) {
        match p {
            Eff::None => {}
            Eff::Current => {
                if let Some(c) = color {
                    self.concrete(c);
                }
            }
            Eff::Url => self.colour("a gradient or pattern paint (`url(…)`)"),
            Eff::Concrete(c) => self.concrete(c),
        }
    }

    fn concrete(&mut self, c: &str) {
        if !self.paints.iter().any(|p| p == c) {
            self.paints.push(c.to_string());
        }
    }

    fn finish(self) -> Paint {
        match (self.reason, self.paints.len()) {
            (Some(why), _) => Paint::Colour(why),
            (None, 0) => Paint::Mono,
            (None, 1) => {
                Paint::Colour("a concrete fill/stroke colour (SVG's default fill is black)")
            }
            (None, _) => Paint::Colour("more than one fill/stroke colour"),
        }
    }
}

const NO_VIEWBOX: &str = "no viewBox (its user units are the CSS pixels of its box)";

fn is_shape(tag: &str) -> bool {
    matches!(
        tag,
        "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
            | "text"
            | "tspan"
            | "textPath"
    )
}

fn colour_element(tag: &str) -> Option<&'static str> {
    match tag {
        "linearGradient" | "radialGradient" | "pattern" => Some("a gradient or pattern"),
        "image" => Some("an <image>"),
        "filter" => Some("a filter"),
        "style" => Some("a <style> element (its rules are not analysed)"),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn classify(
    t: &Tree,
    id: u32,
    n: &crate::tree::Node,
    tag: &str,
    root: bool,
    declared: &[(&'static str, Cow<'static, str>)],
    parent: &Inherited,
    class: &mut Class,
) -> Inherited {
    let mut own_fill = Spec::Unset;
    let mut own_stroke = Spec::Unset;
    let mut own_color: Option<String> = None;
    let mut color_inherit = false;
    let mut look =
        |name: &str, value: &str, own_fill: &mut Spec, own_stroke: &mut Spec, class: &mut Class| {
            match name {
                "fill" => *own_fill = paint_spec(value),
                "stroke" => *own_stroke = paint_spec(value),
                "color" => match normalized(value).as_str() {
                    "" | "inherit" | "currentcolor" => color_inherit = true,
                    c => {
                        color_inherit = false;
                        own_color = Some(c.to_string());
                    }
                },
                "filter" if !matches!(normalized(value).as_str(), "" | "none") => {
                    class.colour("a filter")
                }
                "mix-blend-mode" if !matches!(normalized(value).as_str(), "" | "normal") => {
                    class.colour("a blend mode")
                }
                _ => {}
            }
        };
    for (name, value) in attributes(t, id, n) {
        look(name, &value, &mut own_fill, &mut own_stroke, class);
    }
    for (name, value) in declared {
        look(name, value, &mut own_fill, &mut own_stroke, class);
    }
    for (k, v) in &n.style {
        let name = t.name(*k);
        if !overridden(declared, name) {
            look(name, v, &mut own_fill, &mut own_stroke, class);
        }
    }
    if let Some(cs) = &n.computed {
        let server = |p: Option<sk_css::SvgPaint>| p == Some(sk_css::SvgPaint::Server);
        class.server |= server(cs.extras.fill) || server(cs.extras.stroke);
    }
    let resolve = |spec: Spec, inherited: &Eff| match spec {
        Spec::Unset | Spec::Inherit => inherited.clone(),
        Spec::Is(e) => e,
    };
    let here = Inherited {
        fill: resolve(own_fill, &parent.fill),
        stroke: resolve(own_stroke, &parent.stroke),
        color: if own_color.is_some() && !color_inherit {
            own_color
        } else {
            parent.color.clone()
        },
        painted: parent.painted && !matches!(tag, "clipPath" | "mask"),
    };
    if let Some(why) = colour_element(tag) {
        class.colour(why);
    }
    // Without a `viewBox` user units are the CSS pixels of the box, whatever `width`/`height` say.
    if root && !n.props.iter().any(|(k, _, _)| t.name(*k) == "viewBox") {
        class.colour(NO_VIEWBOX);
    }
    if here.painted && is_shape(tag) {
        if tag != "line" {
            class.paint(&here.fill, &here.color);
        }
        class.paint(&here.stroke, &here.color);
    }
    here
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RasterKey {
    pub(crate) source: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The scale ×1000; without a `viewBox` content is drawn 1:1 in CSS px, so one size at two scales is two pictures.
    pub(crate) scale_milli: u32,
    /// What `currentColor` resolved to, 8 bits a channel; `None` when the document never says it.
    pub(crate) color: Option<[u8; 4]>,
    /// The shadow, and a hash of what recolours the picture before it is cast.
    pub(crate) shadow: Option<([u32; 3], [u8; 4], u64)>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shadow {
    pub(crate) dx: f32,
    pub(crate) dy: f32,
    pub(crate) sigma: f32,
    pub(crate) color: [u8; 4],
    /// The colour functions written before the `drop-shadow()`.
    pub(crate) before: Vec<gpui::VnColorStage>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShadowSpec {
    shadow: gpui::VnDropShadow,
    before: Vec<gpui::VnColorStage>,
}

impl ShadowSpec {
    /// `None` without a `drop-shadow()`.
    pub(crate) fn new(filter: &Option<Vec<gpui::VnFilterFunction>>) -> Option<Self> {
        let (at, shadow) = crate::filter::drop_shadow(filter)?;
        Some(Self {
            shadow,
            before: gpui::vn_color_stages(&filter.as_ref()?[..at]),
        })
    }
}

/// Leaves in `style` what the raster of a `filter` with a `drop-shadow()` does not draw: the
/// functions after the shadow, and those ahead of it for the element's own box alone, which casts
/// no shadow.
pub(crate) fn outside_raster(
    style: &mut gpui::StyleRefinement,
    filter: &Option<Vec<gpui::VnFilterFunction>>,
) {
    if let Some((at, _)) = crate::filter::drop_shadow(filter) {
        style.vn_box_filter = filter.as_ref().map(|filter| filter[..at].to_vec());
    }
    let shadow = |function: &gpui::VnFilterFunction| {
        matches!(function, gpui::VnFilterFunction::DropShadow(_))
    };
    if let Some(drawn) = &mut style.vn_filter
        && let Some(at) = drawn.iter().position(shadow)
    {
        drawn.drain(if style.vn_box_filter.is_some() { 0 } else { at }..=at);
    }
}

impl Shadow {
    pub(crate) fn of(spec: &ShadowSpec, color: Option<gpui::Hsla>) -> Shadow {
        let ShadowSpec { shadow, before } = spec;
        Shadow {
            dx: shadow.offset.x.into(),
            dy: shadow.offset.y.into(),
            sigma: f32::from(shadow.blur).max(0.0),
            color: rgba8(shadow.color.or(color).unwrap_or_else(gpui::black)),
            before: before.clone(),
        }
    }

    pub(crate) fn margins(&self) -> [f32; 4] {
        let reach = (3.0 * self.sigma).ceil();
        let side = |offset: f32| (reach + offset).max(0.0).ceil();
        [side(-self.dx), side(-self.dy), side(self.dx), side(self.dy)]
    }

    fn key(&self) -> ([u32; 3], [u8; 4], u64) {
        let mut before = std::hash::DefaultHasher::new();
        for value in self.before.iter().flatten() {
            value.to_bits().hash(&mut before);
        }
        (
            [self.dx.to_bits(), self.dy.to_bits(), self.sigma.to_bits()],
            self.color,
            before.finish(),
        )
    }
}

fn rgba8(c: gpui::Hsla) -> [u8; 4] {
    let c = gpui::Rgba::from(c);
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [q(c.r), q(c.g), q(c.b), q(c.a)]
}

const SHADOW_ID: &str = "__sk_drop_shadow";

impl RasterKey {
    fn recolour_of(&self, other: &RasterKey) -> bool {
        self.color != other.color
            && RasterKey {
                color: other.color,
                ..*self
            } == *other
    }
}

pub(crate) fn raster_key(
    doc: &SvgDoc,
    size: gpui::Size<Pixels>,
    scale: f32,
    color: Option<gpui::Hsla>,
    shadow: Option<&Shadow>,
) -> Option<RasterKey> {
    let (bw, bh) = (f32::from(size.width), f32::from(size.height));
    if !((bw * scale).round() >= 1.0 && (bh * scale).round() >= 1.0) {
        return None;
    }
    let [l, t, r, b] = shadow.map_or([0.0; 4], Shadow::margins);
    let w = ((bw + l + r) * scale).round();
    let h = ((bh + t + b) * scale).round();
    let color = doc
        .uses_current
        .then(|| rgba8(color.unwrap_or_else(gpui::black)));
    Some(RasterKey {
        source: doc.source,
        width: w as u32,
        height: h as u32,
        scale_milli: (scale * 1000.0).round() as u32,
        color,
        shadow: shadow.map(Shadow::key),
    })
}

/// The document as the colour raster reads it: the root's `width`/`height` are the laid-out CSS size
/// (so `viewBox` and `preserveAspectRatio` fit as in a browser), and `currentColor` resolves through
/// the root's `color` unless the root sets its own.
pub(crate) fn raster_source(
    doc: &SvgDoc,
    css_w: f32,
    css_h: f32,
    color: Option<[u8; 4]>,
    shadow: Option<&Shadow>,
) -> Vec<u8> {
    let inner = root_source(doc, css_w, css_h, color, shadow.map(|s| s.margins()));
    let Some(s) = shadow else { return inner };
    let Ok(inner) = String::from_utf8(inner) else {
        return doc.bytes.clone();
    };
    let [l, t, r, b] = s.margins();
    let (w, h) = (css_w + l + r, css_h + t + b);
    let [cr, cg, cb, ca] = s.color;
    let mut before = String::new();
    for stage in &s.before {
        let values = stage.map(|value| value.to_string()).join(" ");
        before.push_str(&format!(
            "<feColorMatrix type=\"matrix\" values=\"{values}\"/>"
        ));
    }
    format!(
        "<svg xmlns=\"{SVG_NS}\" width=\"{w}\" height=\"{h}\">\
         <filter id=\"{SHADOW_ID}\" filterUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" \
         color-interpolation-filters=\"sRGB\">{before}\
         <feDropShadow dx=\"{dx}\" dy=\"{dy}\" stdDeviation=\"{sd}\" flood-color=\"rgb({cr},{cg},{cb})\" \
         flood-opacity=\"{fo}\"/></filter>\
         <g filter=\"url(#{SHADOW_ID})\">{inner}</g></svg>",
        dx = s.dx,
        dy = s.dy,
        sd = s.sigma,
        fo = ca as f32 / 255.0,
    )
    .into_bytes()
}

fn root_source(
    doc: &SvgDoc,
    css_w: f32,
    css_h: f32,
    color: Option<[u8; 4]>,
    offset: Option<[f32; 4]>,
) -> Vec<u8> {
    let Ok(raw) = std::str::from_utf8(&doc.bytes) else {
        return doc.bytes.clone();
    };
    let materialized;
    let text = if doc.relative_geometry.is_empty() {
        raw
    } else {
        materialized = geometry::materialize(raw, &doc.relative_geometry, [css_w, css_h]);
        &materialized
    };
    let Some(end) = text.find('>') else {
        return doc.bytes.clone();
    };
    let Some(mut rest) = text[..end].strip_prefix("<svg") else {
        return doc.bytes.clone();
    };
    let mut out = String::with_capacity(text.len() + 64);
    out.push_str("<svg");
    let mut has_color = false;
    while let Some(eq) = rest.find("=\"") {
        let name = rest[..eq].trim();
        let after = &rest[eq + 2..];
        let Some(close) = after.find('"') else { break };
        let value = &after[..close];
        rest = &after[close + 1..];
        // `x` / `y` do nothing on an outermost `<svg>`, and would move the nested one the shadow
        // wrapper makes of it.
        if matches!(name, "width" | "height" | "x" | "y") {
            continue;
        }
        has_color |= name == "color";
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(value);
        out.push('"');
    }
    if let Some([l, t, _, _]) = offset {
        out.push_str(&format!(" x=\"{l}\" y=\"{t}\""));
    }
    out.push_str(&format!(" width=\"{css_w}\" height=\"{css_h}\""));
    if let (Some([r, g, b, a]), false) = (color, has_color) {
        out.push_str(&format!(
            " color=\"rgba({r},{g},{b},{})\"",
            a as f32 / 255.0
        ));
    }
    out.push_str(&text[end..]);
    out.into_bytes()
}

pub(crate) fn rasterize(
    renderer: &gpui::SvgRenderer,
    src: &[u8],
    key: &RasterKey,
) -> Option<Arc<RenderImage>> {
    let parsed = renderer
        .parse_svg_from(src, &gpui::Resource::Embedded("".into()))
        .ok()?;
    renderer
        .render_parsed(
            &parsed,
            gpui::SvgSize::ExactSize(gpui::size(
                gpui::DevicePixels(key.width as i32),
                gpui::DevicePixels(key.height as i32),
            )),
        )
        .ok()
}

/// A colour change re-rasterises at most this often per node (a 150 ms `transition: color` costs
/// about four rasters, not ten).
pub(crate) const RECOLOUR_EVERY: Duration = Duration::from_millis(50);

struct NodeRaster {
    key: RasterKey,
    image: Arc<RenderImage>,
    at: Instant,
    win: WinKey,
}

thread_local! {
    static RASTERS: RefCell<HashMap<u32, NodeRaster>> = RefCell::new(HashMap::new());
}

pub(crate) fn forget_raster(id: u32) {
    if let Some(r) = RASTERS.with(|m| m.borrow_mut().remove(&id)) {
        windows::queue_drops(r.win, [r.image]);
    }
}

#[allow(dead_code)]
pub(crate) fn raster_count() -> usize {
    RASTERS.with(|m| m.borrow().len())
}

pub(crate) fn mem_stats() -> (usize, usize, usize) {
    let docs = CACHE.with(|c| c.borrow().len());
    let (n, bytes) = RASTERS.with(|m| {
        let m = m.borrow();
        (
            m.len(),
            m.values()
                .map(|r| r.image.as_bytes(0).map_or(0, <[u8]>::len))
                .sum(),
        )
    });
    (docs, n, bytes)
}

fn paint_colour(
    id: u32,
    doc: &SvgDoc,
    bounds: Bounds<Pixels>,
    color: Option<gpui::Hsla>,
    shadow: Option<&ShadowSpec>,
    window: &mut Window,
    cx: &mut App,
) {
    let shadow = shadow.map(|s| Shadow::of(s, color));
    let Some(key) = raster_key(
        doc,
        bounds.size,
        window.scale_factor(),
        color,
        shadow.as_ref(),
    ) else {
        return;
    };
    let [l, t, r, b] = shadow.as_ref().map_or([0.0; 4], Shadow::margins);
    let area = Bounds {
        origin: gpui::point(bounds.origin.x - gpui::px(l), bounds.origin.y - gpui::px(t)),
        size: gpui::size(
            bounds.size.width + gpui::px(l + r),
            bounds.size.height + gpui::px(t + b),
        ),
    };
    let now = Instant::now();
    let held = RASTERS.with(|m| m.borrow().get(&id).map(|r| (r.key, r.image.clone(), r.at)));
    let image = match held {
        Some((k, image, _)) if k == key => image,
        Some((k, image, at)) if k.recolour_of(&key) && now.duration_since(at) < RECOLOUR_EVERY => {
            window.request_animation_frame();
            image
        }
        _ => {
            let src = raster_source(
                doc,
                f32::from(bounds.size.width),
                f32::from(bounds.size.height),
                key.color,
                shadow.as_ref(),
            );
            let Some(image) = rasterize(&cx.svg_renderer(), &src, &key) else {
                crate::render::warn_compat(
                    "svg-raster",
                    "an inline <svg> could not be rasterised in full colour (resvg rejected the serialized \
                     document); it paints nothing",
                );
                return;
            };
            let win = windows::key(window);
            let old = RASTERS.with(|m| {
                m.borrow_mut().insert(
                    id,
                    NodeRaster {
                        key,
                        image: image.clone(),
                        at: now,
                        win,
                    },
                )
            });
            if let Some(old) = old {
                windows::queue_drops(old.win, [old.image]);
            }
            image
        }
    };
    let _ = window.paint_image(area, area, gpui::Corners::default(), image, 0, false);
}

/// The colour path's element: `gpui::svg()`'s layout, hit-testing and style painting, with the raster
/// painted where `Svg` would paint its mask (so `transform`, `opacity` and clipping apply).
pub(crate) struct SvgRaster {
    interactivity: gpui::Interactivity,
    id: u32,
    doc: Rc<SvgDoc>,
    shadow: Option<ShadowSpec>,
}

pub(crate) fn raster(id: u32, doc: Rc<SvgDoc>, shadow: Option<ShadowSpec>) -> SvgRaster {
    SvgRaster {
        interactivity: gpui::Interactivity::new(),
        id,
        doc,
        shadow,
    }
}

impl gpui::Element for SvgRaster {
    type RequestLayoutState = ();
    type PrepaintState = Option<gpui::Hitbox>;

    fn id(&self) -> Option<gpui::ElementId> {
        self.interactivity.element_id.clone()
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.interactivity.source_location()
    }

    fn request_layout(
        &mut self,
        global_id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let layout_id = self.interactivity.request_layout(
            global_id,
            inspector_id,
            window,
            cx,
            |style, window, cx| window.request_layout(style, None, cx),
        );
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        global_id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<gpui::Hitbox> {
        self.interactivity.prepaint(
            global_id,
            inspector_id,
            bounds,
            bounds.size,
            window,
            cx,
            |_, _, hitbox, _, _| hitbox,
        )
    }

    fn paint(
        &mut self,
        global_id: Option<&gpui::GlobalElementId>,
        inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        hitbox: &mut Option<gpui::Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (id, doc, shadow) = (self.id, self.doc.clone(), self.shadow.clone());
        self.interactivity.paint(
            global_id,
            inspector_id,
            bounds,
            hitbox.as_ref(),
            window,
            cx,
            |style, window, cx| {
                paint_colour(
                    id,
                    &doc,
                    bounds,
                    style.text.color,
                    shadow.as_ref(),
                    window,
                    cx,
                );
            },
        );
    }
}

impl gpui::Styled for SvgRaster {
    fn style(&mut self) -> &mut gpui::StyleRefinement {
        &mut self.interactivity.base_style
    }
}

impl gpui::InteractiveElement for SvgRaster {
    fn interactivity(&mut self) -> &mut gpui::Interactivity {
        &mut self.interactivity
    }
}

fn hash_subtree(t: &Tree, id: u32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    hash_node(t, id, true, &mut h);
    h.finish()
}

fn hash_node(t: &Tree, id: u32, root: bool, h: &mut impl Hasher) {
    let Some(n) = t.node(id) else { return };
    (n.kind as u8).hash(h);
    match n.kind {
        Kind::Anchor => return,
        Kind::Text => {
            n.text.hash(h);
            return;
        }
        Kind::Element => {}
    }
    t.name(n.tag).hash(h);
    n.text.hash(h);
    for (name, v) in attributes(t, id, n) {
        name.hash(h);
        v.hash(h);
    }
    for (k, v) in &n.style {
        t.name(*k).hash(h);
        v.hash(h);
        if v.contains('(') {
            if let Some(cs) = &n.computed {
                let env = windows::env_for_node(t, id, &crate::tree::env());
                cs.vars.resolve_value(v, &env).hash(h);
            }
        }
    }
    hash_cascaded(n, t.name(n.tag), root, h);
    for &c in &n.children {
        hash_node(t, c, false, h);
    }
}

/// SVG's namespace: usvg refuses a document without it, and the HTML parser supplies it for inline `<svg>`.
const SVG_NS: &str = "http://www.w3.org/2000/svg";

fn write_element(
    t: &Tree,
    id: u32,
    root: bool,
    parent: &Inherited,
    class: &mut Class,
    out: &mut String,
) {
    let Some(n) = t.node(id) else { return };
    match n.kind {
        Kind::Anchor => return,
        Kind::Text => {
            escape_text(&n.text, out);
            return;
        }
        Kind::Element => {}
    }
    let tag = t.name(n.tag);
    if !is_name(tag) {
        return;
    }
    let declared = cascaded(n, tag, root);
    let value = |name: &str| {
        declared
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, v)| v.as_ref())
            .or_else(|| t.prop(id, name))
    };
    if let Some(attr) = geometry::skipped_parameter(tag, value) {
        let label = t
            .prop(id, "id")
            .map_or_else(|| n.classes.join("."), |v| format!("#{v}"));
        geometry::warn_skipped(id, tag, &label, attr);
    }
    let here = classify(t, id, n, tag, root, &declared, parent, class);
    out.push('<');
    out.push_str(tag);

    let mut wrote_ns = false;
    for (name, v) in attributes(t, id, n) {
        if !is_name(name) {
            continue;
        }
        if overridden(&declared, name) {
            continue;
        }
        if name == "xmlns" {
            wrote_ns = true;
        }
        write_attr(name, &v, out);
    }
    for (name, value) in &declared {
        if geometry::is_length(name) && (value.contains('%') || value.contains('(')) {
            class.relative_geometry.push(geometry::Attribute {
                offset: out.len() + 1,
                node: id,
            });
        }
        write_attr(name, value, out);
    }
    if root && !wrote_ns {
        write_attr("xmlns", SVG_NS, out);
    }
    // Inline `style` travels on its own channel (`__sk_set_style`), so it is rebuilt into the declaration body.
    if n.style
        .iter()
        .any(|(k, _)| !overridden(&declared, t.name(*k)))
    {
        let mut body = String::new();
        for (k, v) in &n.style {
            let name = t.name(*k);
            if name.starts_with("--") || overridden(&declared, name) {
                continue;
            }
            let value = if let Some(cs) = &n.computed {
                let env = windows::env_for_node(t, id, &crate::tree::env());
                let Some(v) = cs.vars.resolve_value(v, &env) else {
                    continue;
                };
                v
            } else {
                Cow::Borrowed(v.as_str())
            };
            if !body.is_empty() {
                body.push(';');
            }
            body.push_str(name);
            body.push(':');
            body.push_str(&value);
        }
        if !body.is_empty() {
            write_attr("style", &body, out);
        }
    }
    out.push('>');

    if !n.text.is_empty() {
        escape_text(&n.text, out);
    } else {
        for &c in &n.children {
            write_element(t, c, false, &here, class, out);
        }
    }
    out.push_str("</");
    out.push_str(tag);
    out.push('>');
}

fn write_attr(name: &str, value: &str, out: &mut String) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

fn escape_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
}

fn is_name(s: &str) -> bool {
    let local = match s.split_once(':') {
        None => s,
        Some((prefix @ ("xlink" | "xml"), local)) if !prefix.is_empty() => local,
        Some(_) => return false,
    };
    let mut chars = local.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::with_tree;

    fn serialize(t: &Tree, id: u32) -> String {
        String::from_utf8(build(t, id).bytes).unwrap()
    }

    fn computed(
        t: &mut Tree,
        id: u32,
        f: impl FnOnce(&mut sk_css::Extras),
        g: impl FnOnce(&mut gpui::StyleRefinement),
    ) {
        let mut cs = sk_css::ComputedStates::default();
        f(&mut cs.extras);
        g(Rc::make_mut(&mut cs.base));
        t.node_mut(id).unwrap().computed = Some(cs);
    }

    fn paints(
        t: &mut Tree,
        id: u32,
        fill: Option<sk_css::SvgPaint>,
        stroke: Option<sk_css::SvgPaint>,
    ) {
        computed(
            t,
            id,
            |x| {
                x.fill = fill;
                x.stroke = stroke;
            },
            |_| {},
        );
    }

    fn colour(hex: u32) -> sk_css::SvgPaint {
        sk_css::SvgPaint::Color(gpui::Hsla::from(gpui::rgb(hex)))
    }

    fn el(t: &mut Tree, tag: &str, attrs: &[(&str, &str)], parent: u32) -> u32 {
        let tag = t.intern(tag);
        let id = t.create_element(tag);
        for (k, v) in attrs {
            let key = t.intern(k);
            t.set_prop(id, key, Some(v.to_string()));
        }
        if parent != 0 {
            t.insert(id, parent, 0);
        }
        id
    }

    fn doc_of(f: impl FnOnce(&mut Tree) -> u32) -> SvgDoc {
        with_tree(|t| {
            let id = f(t);
            build(t, id)
        })
    }

    const NS: (&str, &str) = ("xmlns", SVG_NS);

    #[test]
    fn auto_measure_uses_the_intrinsic_rectangle_only_without_a_definite_width() {
        use gpui::{
            px, size,
            AvailableSpace::{Definite, MaxContent},
        };
        let unknown = size(None, None);
        let max = size(MaxContent, MaxContent);
        assert_eq!(measure_auto(3., unknown, max), size(px(300.), px(100.)));
        assert_eq!(measure_auto(1., unknown, max), size(px(150.), px(150.)));
        assert_eq!(
            measure_auto(3., unknown, size(Definite(px(420.)), MaxContent)),
            size(px(420.), px(140.))
        );
        assert_eq!(
            measure_auto(3., size(Some(px(90.)), None), max),
            size(px(90.), px(30.))
        );
    }

    #[test]
    fn observed_shape_tracks_viewport_and_geometry_revisions() {
        with_tree(|t| {
            let root = t.create_root();
            let svg = el(t, "svg", &[("viewBox", "0 0 100 100")], root);
            let circle = el(t, "circle", &[("r", "5")], svg);
            assert_eq!(observed_size(t, circle), Some((10., 10.)));
            let r = t.intern("r");
            t.set_prop(circle, r, Some("7".into()));
            assert_eq!(observed_size(t, circle), Some((14., 14.)));
        });
    }

    #[test]
    fn svg_css_geometry_and_stop_styles_reach_resvg() {
        let doc = doc_of(|tree| {
            let root = tree.create_root();
            let svg = el(tree, "svg", &[NS], root);
            let defs = el(tree, "defs", &[], svg);
            let grad = el(tree, "linearGradient", &[("id", "g")], defs);
            let left = el(tree, "stop", &[("offset", "0")], grad);
            let right = el(tree, "stop", &[("offset", "1")], grad);
            tree.set_class(right, "end");
            let stop_color = tree.intern("stop-color");
            tree.set_style(left, stop_color, "var(--a)".into());
            let rect = el(tree, "rect", &[("fill", "url(#g)")], svg);
            tree.set_class(rect, "outline");
            let sheet = sk_css::Engine::compile("svg { --a: red; --b: blue } .end { stop-color: var(--b); stop-opacity: 100% } .outline { x: .5px; y: .5px; width: calc(100% - 1px); height: calc(100% - 1px); rx: 7.5px }");
            tree.restyle(Some(&sheet), &sk_css::Env::default());
            svg
        });
        for (w, h) in [(120., 44.), (180., 65.)] {
            let bytes = raster_source(&doc, w, h, None, None);
            let src = std::str::from_utf8(&bytes).unwrap();
            assert!(!src.contains("var(") && !src.contains("calc("), "{src}");
            let xml = usvg::roxmltree::Document::parse(src).unwrap();
            let rect = xml.descendants().find(|n| n.has_tag_name("rect")).unwrap();
            assert_eq!(
                rect.attribute("width").unwrap().parse::<f32>().unwrap(),
                w - 1.
            );
            assert_eq!(
                rect.attribute("height").unwrap().parse::<f32>().unwrap(),
                h - 1.
            );
            assert_eq!(rect.attribute("rx"), Some("7.5"));
            let img = render(&doc, (w, h), 1., None);
            let a = pixel(&img, 5, h as usize / 2);
            let b = pixel(&img, w as usize - 6, h as usize / 2);
            assert!(
                a[0] > 230 && a[2] < 25 && b[2] > 230 && b[0] < 25,
                "{a:?} {b:?}: {src}"
            );
        }
    }

    #[test]
    fn svg_css_percentages_follow_the_nested_viewbox_and_normalized_diagonal() {
        let doc = doc_of(|tree| {
            let root = tree.create_root();
            let svg = el(tree, "svg", &[NS, ("viewBox", "0 0 300 160")], root);
            let nested = el(tree, "svg", &[("viewBox", "0 0 60 80")], svg);
            el(tree, "circle", &[], nested);
            let sheet = sk_css::Engine::compile("circle { cx: 50%; cy: 25%; r: 10% }");
            tree.restyle(Some(&sheet), &sk_css::Env::default());
            svg
        });
        let src = String::from_utf8(doc.bytes).unwrap();
        let xml = usvg::roxmltree::Document::parse(&src).unwrap();
        let circle = xml
            .descendants()
            .find(|n| n.has_tag_name("circle"))
            .unwrap();
        assert_eq!(
            (circle.attribute("cx"), circle.attribute("cy")),
            (Some("30"), Some("20"))
        );
        let radius = circle.attribute("r").unwrap().parse::<f32>().unwrap();
        assert!((radius - 7.071068).abs() < 0.001, "{src}");
    }

    #[test]
    fn currentcolor_icons_are_mono() {
        let lucide = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[
                    NS,
                    ("viewBox", "0 0 24 24"),
                    ("fill", "none"),
                    ("stroke", "currentColor"),
                ],
                0,
            );
            el(t, "path", &[("d", "M20 6 9 17l-5-5")], s);
            el(
                t,
                "line",
                &[("x1", "0"), ("y1", "0"), ("x2", "4"), ("y2", "4")],
                s,
            );
            s
        });
        assert_eq!(lucide.paint, Paint::Mono);
        let solid = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[NS, ("viewBox", "0 0 24 24"), ("fill", "currentColor")],
                0,
            );
            el(t, "path", &[("d", "M0 0h4v4z")], s);
            s
        });
        assert_eq!(solid.paint, Paint::Mono);
        assert!(solid.uses_current);
    }

    #[test]
    fn opacity_and_clipping_stay_mono_because_the_mask_carries_coverage() {
        let duotone = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[NS, ("viewBox", "0 0 24 24"), ("fill", "currentColor")],
                0,
            );
            el(t, "path", &[("d", "M0 0h4v4z"), ("opacity", "0.2")], s);
            el(t, "path", &[("d", "M4 4h4v4z"), ("fill-opacity", "0.5")], s);
            let clip = el(t, "clipPath", &[("id", "c")], s);
            el(t, "rect", &[("width", "4"), ("height", "4")], clip);
            s
        });
        assert_eq!(duotone.paint, Paint::Mono);
    }

    #[test]
    fn what_needs_full_colour() {
        let reason = |f: &dyn Fn(&mut Tree, u32)| {
            doc_of(|t| {
                let s = el(
                    t,
                    "svg",
                    &[NS, ("viewBox", "0 0 24 24"), ("fill", "currentColor")],
                    0,
                );
                f(t, s);
                s
            })
            .paint
        };
        let bare = doc_of(|t| {
            let s = el(t, "svg", &[NS, ("viewBox", "0 0 24 24")], 0);
            el(t, "path", &[("d", "M0 0h4v4z")], s);
            s
        });
        assert!(matches!(bare.paint, Paint::Colour(_)));
        assert!(matches!(
            reason(&|t, s| {
                el(t, "rect", &[("fill", "#3b82f6")], s);
            }),
            Paint::Colour(_)
        ));
        assert!(matches!(
            reason(&|t, s| {
                el(t, "rect", &[("fill", "#f00")], s);
                el(t, "circle", &[("stroke", "#00f"), ("fill", "none")], s);
            }),
            Paint::Colour(_)
        ));
        assert!(matches!(
            reason(&|t, s| {
                let g = el(t, "radialGradient", &[("id", "g")], s);
                el(t, "stop", &[("stop-color", "#000")], g);
                el(t, "rect", &[("fill", "url(#g)")], s);
            }),
            Paint::Colour(_)
        ));
        assert!(matches!(
            reason(&|t, s| {
                el(t, "image", &[("href", "a.png")], s);
            }),
            Paint::Colour(_)
        ));
        assert!(matches!(
            reason(&|t, s| {
                el(t, "rect", &[("filter", "url(#f)")], s);
            }),
            Paint::Colour(_)
        ));
        assert!(matches!(
            reason(&|t, s| {
                el(t, "rect", &[("mix-blend-mode", "multiply")], s);
            }),
            Paint::Colour(_)
        ));
        assert!(matches!(
            reason(&|t, s| {
                let g = el(t, "g", &[("color", "red")], s);
                el(t, "rect", &[], g);
            }),
            Paint::Colour(_)
        ));
    }

    #[test]
    fn a_root_with_no_viewbox_is_drawn_in_its_box_s_own_pixels() {
        let rope = with_tree(|t| {
            let s = el(t, "svg", &[("class", "broadcast-connectors")], 0);
            el(t, "path", &[("d", "M3.5 106.5 V169.5 M3.5 169.5 h4")], s);
            paints(
                t,
                s,
                Some(sk_css::SvgPaint::None),
                Some(sk_css::SvgPaint::Current),
            );
            build(t, s)
        });
        assert_eq!(rope.paint, Paint::Colour(NO_VIEWBOX));
        let src = String::from_utf8(raster_source(
            &rope,
            240.0,
            372.0,
            Some([0, 0, 0, 255]),
            None,
        ))
        .unwrap();
        assert!(src.contains(r#"width="240" height="372""#), "{src}");
        assert!(!src.contains("viewBox"), "{src}");
        let faint: Vec<(&'static str, Rc<str>)> = vec![
            ("stroke-opacity", "0.28".into()),
            ("stroke-width", "1".into()),
        ];
        let doc = with_tree(|t| {
            let s = el(t, "svg", &[("stroke-width", "2")], 0);
            el(t, "path", &[("d", "M3.5 106.5 V169.5")], s);
            computed(
                t,
                s,
                |x| {
                    x.stroke = Some(sk_css::SvgPaint::Current);
                    x.svg_presentation = Some(Rc::new(faint));
                },
                |_| {},
            );
            serialize(t, s)
        });
        assert!(doc.contains(r#"stroke-opacity="0.28""#), "{doc}");
        assert!(
            doc.contains(r#"stroke-width="1""#) && !doc.contains(r#"stroke-width="2""#),
            "{doc}"
        );
        let icon = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[
                    NS,
                    ("viewBox", "0 0 24 24"),
                    ("fill", "none"),
                    ("stroke", "currentColor"),
                ],
                0,
            );
            el(t, "path", &[("d", "M3 3h4")], s);
            s
        });
        assert_eq!(icon.paint, Paint::Mono);
    }

    #[test]
    fn an_inline_style_beats_the_presentation_attribute_in_the_classifier() {
        let doc = doc_of(|t| {
            let s = el(t, "svg", &[NS, ("viewBox", "0 0 24 24")], 0);
            let p = el(t, "path", &[("d", "M0 0h4v4z"), ("fill", "red")], s);
            let fill = t.intern("fill");
            t.set_style(p, fill, "currentColor".into());
            s
        });
        assert_eq!(doc.paint, Paint::Mono);
    }

    #[test]
    fn a_paint_server_from_a_rule_is_drawn_in_currentcolor_and_said() {
        let doc = with_tree(|t| {
            let s = el(
                t,
                "svg",
                &[NS, ("viewBox", "0 0 24 24"), ("fill", "#f00")],
                0,
            );
            el(t, "path", &[("d", "M0 0h4v4z")], s);
            paints(t, s, Some(sk_css::SvgPaint::Server), None);
            build(t, s)
        });
        assert_eq!(doc.paint, Paint::Mono);
        assert!(doc.css_paint_server);
    }

    fn notch(stroke: sk_css::SvgPaint) -> SvgDoc {
        with_tree(|t| {
            let s = el(t, "svg", &[("width", "40"), ("height", "20")], 0);
            el(t, "path", &[("d", "M0 0 H40 V20 H0 Z")], s);
            computed(
                t,
                s,
                |x| {
                    x.fill = Some(colour(0x06080b));
                    x.stroke = Some(stroke);
                    x.svg_presentation = Some(Rc::new(vec![("stroke-width", "1px".into())]));
                },
                |_| {},
            );
            build(t, s)
        })
    }

    #[test]
    fn a_concrete_paint_from_a_rule_is_drawn_as_computed() {
        let faint = sk_css::SvgPaint::Color(gpui::Hsla::from(gpui::Rgba {
            r: 219.0 / 255.0,
            g: 232.0 / 255.0,
            b: 1.0,
            a: 0.17,
        }));
        let doc = notch(faint);
        let src = String::from_utf8(doc.bytes.clone()).unwrap();
        assert!(src.contains(r#"fill="rgb(6,8,11)""#), "{src}");
        assert!(src.contains(r#"stroke="rgba(219,232,255,0.17)""#), "{src}");
        assert!(src.contains(r#"stroke-width="1px""#), "{src}");
        assert!(!doc.css_paint_server);
        assert!(matches!(doc.paint, Paint::Colour(_)));
        let white = Some(gpui::Hsla::from(gpui::rgb(0xf4f4f6)));
        let image = render(&doc, (40.0, 20.0), 1.0, white);
        assert!(
            close(pixel(&image, 20, 10), [6, 8, 11, 255]),
            "{:?}",
            pixel(&image, 20, 10)
        );
        let other = notch(colour(0x7c99f4));
        assert_ne!(doc.source, other.source);
    }

    #[test]
    fn rules_on_shapes_inside_win_over_attributes_and_lose_to_inline_style() {
        let src = with_tree(|t| {
            let s = el(t, "svg", &[NS, ("viewBox", "0 0 30 10")], 0);
            let g = el(t, "g", &[("fill", "#00f")], s);
            let a = el(
                t,
                "rect",
                &[("x", "0"), ("width", "10"), ("height", "10")],
                g,
            );
            let b = el(
                t,
                "rect",
                &[
                    ("x", "10"),
                    ("width", "10"),
                    ("height", "10"),
                    ("fill", "#000"),
                ],
                g,
            );
            let c = el(
                t,
                "rect",
                &[("x", "20"), ("width", "10"), ("height", "10")],
                g,
            );
            paints(t, g, Some(colour(0xff0000)), None);
            paints(t, b, Some(colour(0x00ff00)), None);
            let fill = t.intern("fill");
            t.set_style(c, fill, "var(--x)".into());
            paints(t, c, Some(colour(0x0000ff)), None);
            computed(t, a, |_| {}, |r| r.opacity = Some(0.5));
            let hidden = el(t, "circle", &[("r", "3")], s);
            computed(t, hidden, |_| {}, |r| r.display = Some(gpui::Display::None));
            serialize(t, s)
        });
        assert!(src.contains(r##"<g fill="rgb(255,0,0)">"##), "{src}");
        assert!(src.contains(r#"opacity="0.5""#), "{src}");
        assert!(
            src.contains(r#"x="10" width="10" height="10" fill="rgb(0,255,0)""#),
            "{src}"
        );
        assert!(!src.contains("#000") && !src.contains("#00f"), "{src}");
        assert!(
            src.contains(r#"fill="rgb(0,0,255)""#) && !src.contains("var("),
            "{src}"
        );
        assert!(src.contains(r#"display="none""#), "{src}");
        assert!(
            usvg::Tree::from_data(src.as_bytes(), &usvg::Options::default()).is_ok(),
            "{src}"
        );
    }

    #[test]
    fn a_drop_shadow_follows_the_shape_and_grows_the_raster() {
        let doc = doc_of(|t| {
            let s = el(t, "svg", &[NS, ("viewBox", "0 0 20 20")], 0);
            el(
                t,
                "rect",
                &[("width", "10"), ("height", "10"), ("fill", "#0000ff")],
                s,
            );
            s
        });
        let shadow = Shadow {
            dx: 10.0,
            dy: 10.0,
            sigma: 0.0,
            color: [255, 0, 0, 255],
            before: Vec::new(),
        };
        assert_eq!(shadow.margins(), [0.0, 0.0, 10.0, 10.0]);
        let key = raster_key(
            &doc,
            gpui::size(gpui::px(20.0), gpui::px(20.0)),
            1.0,
            None,
            Some(&shadow),
        )
        .unwrap();
        assert_eq!((key.width, key.height), (30, 30));
        let src = raster_source(&doc, 20.0, 20.0, key.color, Some(&shadow));
        let image =
            rasterize(&gpui::SvgRenderer::new(Arc::new(())), &src, &key).expect("resvg renders it");
        assert_eq!(pixel(&image, 5, 5), [0, 0, 255, 255], "the shape");
        assert_eq!(pixel(&image, 15, 15), [255, 0, 0, 255], "its shadow");
        assert_eq!(pixel(&image, 15, 5)[3], 0, "beside the shape, no shadow");
        assert_eq!(
            pixel(&image, 25, 25)[3],
            0,
            "the box's shadow corner stays empty"
        );

        let recoloured = Shadow {
            before: gpui::vn_color_stages(&[gpui::VnFilterFunction::Brightness(0.0)]),
            ..shadow.clone()
        };
        assert_ne!(recoloured.key(), shadow.key());
        let src = raster_source(&doc, 20.0, 20.0, key.color, Some(&recoloured));
        let image =
            rasterize(&gpui::SvgRenderer::new(Arc::new(())), &src, &key).expect("resvg renders it");
        assert_eq!(pixel(&image, 5, 5), [0, 0, 0, 255], "the shape is darkened");
        assert_eq!(pixel(&image, 15, 15), [255, 0, 0, 255], "its shadow is not");
        let soft = Shadow {
            dx: 0.0,
            dy: 18.0,
            sigma: 30.0,
            color: [0, 0, 0, 115],
            before: Vec::new(),
        };
        assert_eq!(soft.margins(), [90.0, 72.0, 90.0, 108.0]);
    }

    fn sample_doc(uses_current: bool) -> SvgDoc {
        SvgDoc {
            bytes: Vec::new(),
            source: 7,
            paint: Paint::Colour("t"),
            uses_current,
            css_paint_server: false,
            relative_geometry: Vec::new(),
        }
    }

    #[test]
    fn the_raster_key_is_source_device_size_scale_and_the_resolved_colour() {
        let size = gpui::size(gpui::px(24.0), gpui::px(24.0));
        let blue = Some(gpui::Hsla::from(gpui::rgb(0x3b82f6)));
        let red = Some(gpui::Hsla::from(gpui::rgb(0xff0000)));
        let doc = sample_doc(true);
        let a = raster_key(&doc, size, 1.25, blue, None).unwrap();
        assert_eq!((a.width, a.height, a.scale_milli), (30, 30, 1250));
        assert!(
            close(a.color.unwrap(), [0x3b, 0x82, 0xf6, 255]),
            "{:?}",
            a.color
        );
        assert_eq!(raster_key(&doc, size, 1.25, blue, None), Some(a));
        let b = raster_key(&doc, size, 1.25, red, None).unwrap();
        assert!(a.recolour_of(&b));
        let c = raster_key(
            &doc,
            gpui::size(gpui::px(48.0), gpui::px(24.0)),
            1.25,
            red,
            None,
        )
        .unwrap();
        assert!(!a.recolour_of(&c) && a != c);
        let d = raster_key(&doc, size, 1.5, blue, None).unwrap();
        assert_eq!(d.width, 36);
        assert!(!a.recolour_of(&d) && a != d);
        let fixed = sample_doc(false);
        assert_eq!(
            raster_key(&fixed, size, 1.0, blue, None),
            raster_key(&fixed, size, 1.0, red, None)
        );
        assert_eq!(
            raster_key(
                &doc,
                gpui::size(gpui::px(0.0), gpui::px(24.0)),
                1.0,
                blue,
                None
            ),
            None
        );
    }

    #[test]
    fn the_raster_source_takes_the_box_as_its_viewport_and_the_colour_as_currentcolor() {
        let doc = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[
                    NS,
                    ("width", "24"),
                    ("height", "24"),
                    ("viewBox", "0 0 24 24"),
                    ("fill", "currentColor"),
                ],
                0,
            );
            el(t, "path", &[("d", "M0 0h4v4z")], s);
            s
        });
        let src =
            String::from_utf8(raster_source(&doc, 48.0, 32.0, Some([1, 2, 3, 255]), None)).unwrap();
        assert!(src.contains(r#"width="48" height="32""#), "{src}");
        assert!(!src.contains(r#"width="24""#), "{src}");
        assert!(src.contains(r#"color="rgba(1,2,3,1)""#), "{src}");
        assert!(src.ends_with("</svg>"), "{src}");
        let tree = usvg::Tree::from_data(src.as_bytes(), &usvg::Options::default())
            .expect("usvg parses it");
        assert_eq!((tree.size().width(), tree.size().height()), (48.0, 32.0));
        let own = doc_of(|t| el(t, "svg", &[NS, ("color", "red")], 0));
        let src =
            String::from_utf8(raster_source(&own, 10.0, 10.0, Some([1, 2, 3, 255]), None)).unwrap();
        assert!(!src.contains("rgba"), "{src}");
    }

    fn close(a: [u8; 4], b: [u8; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1)
    }

    fn pixel(image: &RenderImage, x: usize, y: usize) -> [u8; 4] {
        let w = image.size(0).width.0 as usize;
        let b = image.as_bytes(0).unwrap();
        let i = (y * w + x) * 4;
        [b[i + 2], b[i + 1], b[i], b[i + 3]]
    }

    fn render(
        doc: &SvgDoc,
        css: (f32, f32),
        scale: f32,
        color: Option<gpui::Hsla>,
    ) -> Arc<RenderImage> {
        let key = raster_key(
            doc,
            gpui::size(gpui::px(css.0), gpui::px(css.1)),
            scale,
            color,
            None,
        )
        .unwrap();
        let src = raster_source(doc, css.0, css.1, key.color, None);
        let renderer = gpui::SvgRenderer::new(Arc::new(()));
        rasterize(&renderer, &src, &key).expect("resvg renders it")
    }

    #[test]
    fn inline_svg_paints_project_images_and_skips_file_urls() {
        struct Assets;
        impl gpui::AssetSource for Assets {
            fn svg_image_key(&self, source: Option<&gpui::Resource>, href: &str) -> Option<String> {
                let Some(gpui::Resource::Embedded(doc)) = source else {
                    return None;
                };
                sk_payload::svg_asset_key(doc, href)
            }
            fn read_svg_image(
                &self,
                _: Option<&gpui::Resource>,
                key: &str,
            ) -> Result<Vec<u8>, String> {
                assert_eq!(key, "photo.svg");
                Ok(br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1" fill="lime"/></svg>"#.to_vec())
            }
            fn load(&self, _: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
                Ok(None)
            }
            fn list(&self, _: &str) -> gpui::Result<Vec<gpui::SharedString>> {
                Ok(Vec::new())
            }
        }
        let doc = doc_of(|t| {
            let svg = el(t, "svg", &[NS, ("viewBox", "0 0 2 1")], 0);
            for (x, href) in [("0", "/photo.svg"), ("1", "file:///photo.svg")] {
                el(
                    t,
                    "image",
                    &[("x", x), ("width", "1"), ("height", "1"), ("href", href)],
                    svg,
                );
            }
            svg
        });
        let key = raster_key(&doc, gpui::size(gpui::px(2.), gpui::px(1.)), 1., None, None).unwrap();
        let src = raster_source(&doc, 2., 1., key.color, None);
        let image = rasterize(&gpui::SvgRenderer::new(Arc::new(Assets)), &src, &key).unwrap();
        assert_eq!(pixel(&image, 0, 0), [0, 255, 0, 255]);
        assert_eq!(pixel(&image, 1, 0), [0; 4]);
    }

    #[test]
    fn a_two_colour_svg_rasterises_with_both_colours_at_the_device_size() {
        let doc = doc_of(|t| {
            let s = el(t, "svg", &[NS, ("viewBox", "0 0 2 1")], 0);
            el(
                t,
                "rect",
                &[
                    ("x", "0"),
                    ("width", "1"),
                    ("height", "1"),
                    ("fill", "#ff0000"),
                ],
                s,
            );
            el(
                t,
                "rect",
                &[
                    ("x", "1"),
                    ("width", "1"),
                    ("height", "1"),
                    ("fill", "#0000ff"),
                ],
                s,
            );
            s
        });
        assert!(matches!(doc.paint, Paint::Colour(_)));
        let image = render(&doc, (20.0, 10.0), 1.5, None);
        assert_eq!((image.size(0).width.0, image.size(0).height.0), (30, 15));
        assert_eq!(pixel(&image, 7, 7), [255, 0, 0, 255]);
        assert_eq!(pixel(&image, 22, 7), [0, 0, 255, 255]);
    }

    #[test]
    fn currentcolor_in_a_colour_raster_is_the_elements_color() {
        let doc = doc_of(|t| {
            let s = el(t, "svg", &[NS, ("viewBox", "0 0 2 1")], 0);
            el(
                t,
                "rect",
                &[
                    ("x", "0"),
                    ("width", "1"),
                    ("height", "1"),
                    ("fill", "currentColor"),
                ],
                s,
            );
            el(
                t,
                "rect",
                &[
                    ("x", "1"),
                    ("width", "1"),
                    ("height", "1"),
                    ("fill", "#ff0000"),
                ],
                s,
            );
            s
        });
        let green = Some(gpui::Hsla::from(gpui::rgb(0x00ff00)));
        let image = render(&doc, (20.0, 10.0), 1.0, green);
        assert!(
            close(pixel(&image, 5, 5), [0, 255, 0, 255]),
            "{:?}",
            pixel(&image, 5, 5)
        );
        assert_eq!(pixel(&image, 15, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn preserve_aspect_ratio_fits_the_viewbox_into_the_box() {
        let doc = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[
                    NS,
                    ("viewBox", "0 0 10 10"),
                    ("width", "10"),
                    ("height", "10"),
                ],
                0,
            );
            el(
                t,
                "rect",
                &[("width", "10"), ("height", "10"), ("fill", "#ff0000")],
                s,
            );
            s
        });
        let image = render(&doc, (20.0, 10.0), 1.0, None);
        assert_eq!(
            pixel(&image, 2, 5)[3],
            0,
            "left of the centred square is empty"
        );
        assert_eq!(pixel(&image, 10, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&image, 17, 5)[3], 0, "right of it too");
        let stretched = doc_of(|t| {
            let s = el(
                t,
                "svg",
                &[
                    NS,
                    ("viewBox", "0 0 10 10"),
                    ("preserveAspectRatio", "none"),
                ],
                0,
            );
            el(
                t,
                "rect",
                &[("width", "10"), ("height", "10"), ("fill", "#ff0000")],
                s,
            );
            s
        });
        let image = render(&stretched, (20.0, 10.0), 1.0, None);
        assert_eq!(pixel(&image, 2, 5), [255, 0, 0, 255]);
    }

    fn lucide_check() -> (u32, String) {
        with_tree(|t| {
            let svg_tag = t.intern("svg");
            let path_tag = t.intern("path");
            let svg = t.create_element(svg_tag);
            for (k, v) in [
                ("xmlns", SVG_NS),
                ("viewBox", "0 0 24 24"),
                ("fill", "none"),
                ("stroke", "currentColor"),
                ("stroke-width", "2"),
            ] {
                let key = t.intern(k);
                t.set_prop(svg, key, Some(v.to_string()));
            }
            let path = t.create_element(path_tag);
            let d = t.intern("d");
            t.set_prop(path, d, Some("M20 6 9 17l-5-5".to_string()));
            t.insert(path, svg, 0);
            let doc = serialize(t, svg);
            (svg, doc)
        })
    }

    #[test]
    fn resvg_parses_what_we_write() {
        let (_, doc) = lucide_check();
        let tree = usvg::Tree::from_data(doc.as_bytes(), &usvg::Options::default());
        assert!(tree.is_ok(), "usvg rejected {doc}: {:?}", tree.err());
        let tree = tree.unwrap();
        assert_eq!(tree.size().width(), 24.0);
        assert_eq!(tree.size().height(), 24.0);
    }

    #[test]
    fn the_cascade_overrides_a_presentation_attribute() {
        let (svg, _) = lucide_check();
        let doc = with_tree(|t| {
            paints(t, svg, Some(sk_css::SvgPaint::Current), None);
            serialize(t, svg)
        });
        assert!(doc.contains(r#"fill="currentColor""#), "{doc}");
        assert!(!doc.contains(r#"fill="none""#), "{doc}");
        assert!(usvg::Tree::from_data(doc.as_bytes(), &usvg::Options::default()).is_ok());
    }

    #[test]
    fn re_serializes_only_when_the_subtree_moves() {
        let (svg, _) = lucide_check();
        let a = with_tree(|t| document(t, svg));
        let b = with_tree(|t| document(t, svg));
        assert!(
            Rc::ptr_eq(&a, &b),
            "an unchanged subtree must not re-serialize"
        );
        with_tree(|t| {
            let d = t.intern("d");
            let child = t.node(svg).unwrap().children[0];
            t.set_prop(child, d, Some("M0 0 1 1".to_string()));
        });
        let c = with_tree(|t| document(t, svg));
        assert!(!Rc::ptr_eq(&a, &c), "a changed `d` must re-serialize");
        let d = with_tree(|t| {
            paints(t, svg, Some(sk_css::SvgPaint::None), None);
            document(t, svg)
        });
        assert!(!Rc::ptr_eq(&c, &d));
        let e = with_tree(|t| {
            let child = t.node(svg).unwrap().children[0];
            paints(t, child, Some(colour(0x123456)), None);
            document(t, svg)
        });
        assert!(!Rc::ptr_eq(&d, &e));
    }

    #[test]
    fn a_malformed_attribute_name_cannot_break_the_document() {
        let doc = with_tree(|t| {
            let svg_tag = t.intern("svg");
            let svg = t.create_element(svg_tag);
            let bad = t.intern("onUpdate:modelValue");
            t.set_prop(svg, bad, Some("x".to_string()));
            let worse = t.intern("2bad");
            t.set_prop(svg, worse, Some("y".to_string()));
            let vb = t.intern("viewBox");
            t.set_prop(svg, vb, Some("0 0 10 10".to_string()));
            serialize(t, svg)
        });
        assert!(!doc.contains("2bad"), "{doc}");
        assert!(
            usvg::Tree::from_data(doc.as_bytes(), &usvg::Options::default()).is_ok(),
            "{doc}"
        );
    }
}
