use gpui::{
    px, AnyElement, App, Bounds, Display, Element, ElementId, FlexDirection, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Style, VnTextEdge, VnTextTrim, Window,
};
use sk_css::{TextBoxEdge, TextBoxMetrics, TextBoxTrim};

use crate::tree::Tree;

pub(crate) fn depends_on_metrics(extras: &sk_css::Extras, tag: &str) -> bool {
    use sk_css::{FieldSizing, LayoutValue::Value};
    extras
        .text_box_trim
        .is_some_and(|trim| trim != Value(TextBoxTrim::None))
        || (tag == "select"
            && extras
                .field_sizing
                .is_some_and(|sizing| sizing != Value(FieldSizing::Fixed)))
}

#[derive(Clone, Copy)]
pub(crate) struct Trim {
    trim: TextBoxTrim,
    edge: TextBoxEdge,
}

impl Trim {
    /// The trim of a block container; `outer` is what the containers around it trim of its lines.
    pub(crate) fn for_node(tree: &Tree, id: u32, outer: TextBoxTrim) -> Option<Self> {
        let trim = crate::inherit::layout_value(tree, id, false, |style| style.text_box_trim);
        Self::for_inline(tree, id, trim.and(outer))
    }

    /// `outer` in an inline box, which has no trim of its own.
    pub(crate) fn for_inline(tree: &Tree, id: u32, outer: TextBoxTrim) -> Option<Self> {
        (outer != TextBoxTrim::None).then(|| Self {
            trim: outer,
            edge: crate::inherit::layout_value(tree, id, true, |style| style.text_box_edge),
        })
    }

    pub(crate) fn sides(trim: Option<Self>) -> TextBoxTrim {
        trim.map_or(TextBoxTrim::None, |trim| trim.trim)
    }

    /// What is left of `outer`, the trim of a container, in a box that holds its first or last line:
    /// padding and a border end it, and so do the edges an inline box has in that line.
    pub(crate) fn inside(
        outer: TextBoxTrim,
        style: &gpui::StyleRefinement,
        inline: bool,
    ) -> TextBoxTrim {
        use gpui::IsZero as _;
        if outer == TextBoxTrim::None {
            return outer;
        }
        let (padding, border, margin) = (&style.padding, &style.border_widths, &style.margin);
        let flat = |padding: &Option<gpui::DefiniteLength>,
                    border: &Option<gpui::AbsoluteLength>| {
            padding.as_ref().is_none_or(|p| p.is_zero())
                && border.as_ref().is_none_or(|b| b.is_zero())
        };
        if inline {
            let close = |margin: &Option<gpui::Length>| match margin {
                Some(gpui::Length::Definite(margin)) => margin.is_zero(),
                _ => true,
            };
            let flat = flat(&padding.left, &border.left)
                && flat(&padding.right, &border.right)
                && close(&margin.left)
                && close(&margin.right);
            return outer.only(flat, flat);
        }
        if !matches!(style.display, None | Some(Display::Block)) {
            return TextBoxTrim::None;
        }
        outer.only(
            flat(&padding.top, &border.top),
            flat(&padding.bottom, &border.bottom),
        )
    }

    /// What is left of it where only these sides can be trimmed.
    pub(crate) fn only(self, start: bool, end: bool) -> Option<Self> {
        let trim = self.trim.only(start, end);
        (trim != TextBoxTrim::None).then_some(Self { trim, ..self })
    }

    /// The trim, as the lines of a paragraph take it.
    pub(crate) fn of_lines(trim: Option<Self>) -> VnTextTrim {
        let Some(Self { trim, edge }) = trim else {
            return VnTextTrim::default();
        };
        let over = match edge {
            TextBoxEdge::Cap | TextBoxEdge::CapAlphabetic => VnTextEdge::Cap,
            TextBoxEdge::Ex | TextBoxEdge::ExAlphabetic => VnTextEdge::Ex,
            _ => VnTextEdge::Text,
        };
        let under = match edge.ends_at_baseline() {
            true => VnTextEdge::Alphabetic,
            false => VnTextEdge::Text,
        };
        VnTextTrim {
            start: trim.trims_start().then_some(over),
            end: trim.trims_end().then_some(under),
        }
    }

    pub(crate) fn wrap(trim: Option<Self>, child: AnyElement) -> AnyElement {
        match trim {
            Some(trim) => Text { trim, child }.into_any(),
            None => child,
        }
    }
}

struct Text {
    trim: Trim,
    child: AnyElement,
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = window.text_style();
        let rem = window.rem_size();
        let size = style.font_size.to_pixels(rem);
        let line_height = window.pixel_snap(style.line_height.to_pixels(size.into(), rem));
        let text = window.text_system();
        let face = text.resolve_font(&style.font());
        let rules = style.line_box();
        let mut metrics = TextBoxMetrics {
            line_height: f32::from(line_height),
            ascent: f32::from(text.ascent(face, size)),
            descent: f32::from(text.descent(face, size).abs()),
            cap_height: f32::from(text.cap_height(face, size)),
            x_height: f32::from(text.x_height(face, size)),
            leading_above: None,
        };
        if rules != gpui::LineBoxRules::default() {
            let (ascent, descent) = text.line_extent(face, size, rules.metrics);
            let baseline = gpui::line_baseline(line_height, ascent, descent, rules.leading);
            metrics.ascent = f32::from(ascent);
            metrics.descent = f32::from(descent);
            metrics.leading_above = Some(f32::from(baseline - ascent));
        }
        let (start, end) = self.trim.trim.insets(self.trim.edge, metrics);
        let child = self.child.request_layout(window, cx);
        if start == 0.0 && end == 0.0 {
            return (child, ());
        }

        let mut inset = Style::default();
        inset.margin.top = px(-start).into();
        inset.margin.bottom = px(-end).into();
        let inset = window.request_layout(inset, [child], cx);
        // Keep the negative margins internal so block margin collapse cannot move siblings.
        let outer = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            ..Style::default()
        };
        (window.request_layout(outer, [inset], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
