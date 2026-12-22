//! `vertical-align` from the cascade to the layout: an editor's atoms, and the boxes in a line.

use gpui::{px, Pixels, VnBaselineShift, VnBaselineSource, VnInlineAlign, Window};
use sk_elements::vertical_align::{Alignment, LineText, VerticalAlign};

use crate::inline::Level;
use crate::tree::{Node, Tree};

/// Node `n`'s computed `vertical-align`, a percentage against its own line height when it sets one.
pub(crate) fn of(t: &Tree, id: u32, n: &Node, window: &Window) -> VerticalAlign {
    let Some(cs) = n.computed.as_ref() else {
        return VerticalAlign::default();
    };
    computed(cs.extras.vertical_align.unwrap_or_default(), || {
        cs.base.text.line_height.map(|lh| {
            window.text_system().resolve_line_height(
                lh,
                &cs.computed_font,
                px(cs.font_size),
                window.rem_size(),
                crate::inherit::line_box(t, id).metrics,
            )
        })
    })
}

/// `own_line_height`: the line height the box itself sets.
fn computed(
    align: sk_css::VerticalAlign,
    own_line_height: impl FnOnce() -> Option<Pixels>,
) -> VerticalAlign {
    use sk_css::VerticalAlign as V;
    match align {
        V::Baseline => VerticalAlign::Baseline,
        V::Sub => VerticalAlign::Sub,
        V::Super => VerticalAlign::Super,
        V::TextTop => VerticalAlign::TextTop,
        V::TextBottom => VerticalAlign::TextBottom,
        V::Middle => VerticalAlign::Middle,
        V::Top => VerticalAlign::Top,
        V::Bottom => VerticalAlign::Bottom,
        V::Shift { fraction, px: by } => VerticalAlign::Shift {
            fraction,
            px: px(by),
            line_height: own_line_height(),
        },
    }
}

/// The line height `id`'s text has: the nearest declared `line-height`, a number or percentage
/// of `id`'s own font size as CSS inherits it, else the document's initial `normal`.
fn line_height(t: &Tree, id: u32, font: &gpui::Font, font_size: Pixels, window: &Window) -> Pixels {
    let mut at = id;
    let mut declared = gpui::line_height_normal();
    while let Some(n) = t.node(at) {
        if let Some(lh) = n.computed.as_ref().and_then(|cs| cs.base.text.line_height) {
            declared = lh;
            break;
        }
        if n.parent == 0 || n.parent == at {
            break;
        }
        at = n.parent;
    }
    window.text_system().resolve_line_height(
        declared,
        font,
        font_size,
        window.rem_size(),
        crate::inherit::line_box(t, id).metrics,
    )
}

/// Which baseline an atomic box has for its own (CSS 2 §10.8.1): an `inline-block` its last line's,
/// unless it scrolls; a replaced element none.
fn own_baseline(t: &Tree, node: &Node) -> VnBaselineSource {
    let cs = node.computed.as_ref();
    match t.name(node.tag) {
        "img" | "svg" | "sk-sticker" | "textarea" | "canvas" | "video" | "iframe" | "lottie"
        | "sk-layer" | "sk-surface" => return VnBaselineSource::MarginEdge,
        "input" | "select" => return VnBaselineSource::First,
        "button" => {
            let display = cs.and_then(|cs| cs.base.display);
            if matches!(display, None | Some(gpui::Display::Block)) {
                return VnBaselineSource::Last;
            }
        }
        _ => {}
    }
    match cs {
        Some(cs) => box_baseline(&cs.base, &cs.extras),
        None => VnBaselineSource::Last,
    }
}

fn box_baseline(base: &gpui::StyleRefinement, extras: &sk_css::Extras) -> VnBaselineSource {
    if !matches!(base.display, None | Some(gpui::Display::Block)) {
        VnBaselineSource::First
    } else if extras.is_scroll_container(base) {
        VnBaselineSource::MarginEdge
    } else {
        VnBaselineSource::Last
    }
}

/// Where element `id` goes in its line. The line is its parent's, so its text is the parent's text.
pub(crate) fn in_line(t: &Tree, id: u32, node: &Node, window: &Window) -> VnInlineAlign {
    aligned(
        t,
        node.parent,
        of(t, id, node, window),
        own_baseline(t, node),
        window,
    )
}

/// Where a `::before` or `::after` of `owner` goes in its line.
pub(crate) fn pseudo_in_line(
    t: &Tree,
    owner: u32,
    pseudo: &sk_css::PseudoBox,
    level: Level,
    window: &Window,
) -> VnInlineAlign {
    if !matches!(level, Level::Inline | Level::Atom) {
        return VnInlineAlign::default();
    }
    let align = computed(pseudo.extras.vertical_align.unwrap_or_default(), || None);
    let source = box_baseline(&pseudo.style, &pseudo.extras);
    aligned(t, owner, align, source, window)
}

fn aligned(
    t: &Tree,
    parent: u32,
    align: VerticalAlign,
    source: VnBaselineSource,
    window: &Window,
) -> VnInlineAlign {
    let baseline = VnInlineAlign::Baseline(VnBaselineShift {
        source,
        own: 1.0,
        height: 0.0,
        offset: px(0.0),
    });
    if align.is_baseline() {
        return baseline;
    }
    let Some(cs) = t.node(parent).and_then(|parent| parent.computed.as_ref()) else {
        return baseline;
    };
    let font_size = px(cs.font_size);
    let line = LineText::measure(
        &cs.computed_font,
        font_size,
        line_height(t, parent, &cs.computed_font, font_size, window),
        crate::inherit::line_box(t, parent),
        window,
    );
    match align.alignment(&line) {
        Alignment::Baseline(shift) => VnInlineAlign::Baseline(VnBaselineShift { source, ..shift }),
        Alignment::Top => VnInlineAlign::Top,
        Alignment::Bottom => VnInlineAlign::Bottom,
    }
}
