//! Styled boxes on their way into a picture: their looks are resolved once the outermost one is
//! complete, and they are painted by the code that paints a `<div>`, into a recording.

use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    point, px, App, Bounds, Pixels, Refineable as _, SharedString, TextOverflow, VnRecorded,
    WhiteSpace, Window,
};

use super::kept::Kept;
use super::looks::{Identity, Look, StyledBox, NONE};
use crate::tree::Tree;

enum Content {
    Box(u32),
    Text(SharedString),
    /// Canvas calls, by their places in the list of all.
    Ops(Range<u32>),
}

pub(super) struct Placed {
    spec: StyledBox,
    bounds: Bounds<Pixels>,
    content: Vec<Content>,
    look: u32,
}

impl Placed {
    pub fn new(spec: StyledBox, bounds: Bounds<Pixels>) -> Self {
        Self {
            spec,
            bounds,
            content: Vec::new(),
            look: NONE,
        }
    }

    pub fn push_box(&mut self, number: u32) {
        self.content.push(Content::Box(number));
    }

    pub fn push_text(&mut self, text: SharedString) {
        self.content.push(Content::Text(text));
    }

    pub fn push_op(&mut self, at: u32) {
        match self.content.last_mut() {
            Some(Content::Ops(run)) if run.end == at => run.end = at + 1,
            _ => self.content.push(Content::Ops(at..at + 1)),
        }
    }

    fn children(&self) -> impl DoubleEndedIterator<Item = u32> + '_ {
        self.content.iter().filter_map(|content| match content {
            Content::Box(number) => Some(*number),
            _ => None,
        })
    }
}

/// Finds the look of every box; `boxes[0]` holds the others. `false` when the element has no style
/// yet.
pub(super) fn resolve(
    el: &mut Kept,
    tree: &Tree,
    boxes: &mut [Placed],
    used: &mut Vec<u32>,
) -> bool {
    if el.looks.host().is_none() || boxes.is_empty() {
        return false;
    }
    resolve_box(el, tree, boxes, 0, [NONE; 3], used);
    true
}

fn resolve_box(
    el: &mut Kept,
    tree: &Tree,
    boxes: &mut [Placed],
    at: u32,
    [parent, previous, after]: [u32; 3],
    used: &mut Vec<u32>,
) -> u32 {
    let own = &boxes[at as usize];
    let identity = Identity {
        parent,
        previous,
        after,
        // Canvas calls are no content of the document.
        empty: !own.content.iter().any(|c| !matches!(c, Content::Ops(_))),
        spec: own.spec.clone(),
    };
    let look = el.looks.number(tree, el.id, identity);
    used.push(look);
    let children: Vec<u32> = own.children().collect();
    let mut tail = NONE;
    let mut tails = Vec::with_capacity(children.len());
    for child in children.iter().rev() {
        tails.push(tail);
        tail = el.looks.tail(boxes[*child as usize].spec.tag_name(), tail);
    }
    let mut previous = NONE;
    for (child, tail) in children.into_iter().zip(tails.into_iter().rev()) {
        previous = resolve_box(el, tree, boxes, child, [look, previous, tail], used);
    }
    boxes[at as usize].look = look;
    look
}

pub(super) struct Painted {
    pub recording: Vec<VnRecorded>,
    /// The canvas calls each mark in the recording stands for.
    pub runs: Vec<Range<u32>>,
    /// An image is not there yet.
    pub loading: bool,
    pub text: bool,
}

/// A text as it was laid out, for the next recording of the same part.
pub(super) struct ShapedText {
    of: TextKey,
    /// The source with the page's rules for white space and case applied.
    text: SharedString,
    lines: Vec<gpui::WrappedLine>,
}

/// What the layout of a text follows from.
struct TextKey {
    source: SharedString,
    spaces: sk_css::WhiteSpaceMode,
    case: Option<sk_css::TextTransform>,
    width: Pixels,
    rem: Pixels,
    fonts: u64,
    style: Rc<gpui::TextStyle>,
}

impl TextKey {
    fn same_layout(&self, other: &Self) -> bool {
        self.source == other.source
            && self.width == other.width
            && self.rem == other.rem
            && self.fonts == other.fonts
            && self.spaces == other.spaces
            && self.case == other.case
            && same_layout(&self.style, &other.style)
    }
}

/// Whether text in both styles takes the same places: only its paint may differ.
fn same_layout(one: &Rc<gpui::TextStyle>, other: &Rc<gpui::TextStyle>) -> bool {
    Rc::ptr_eq(one, other)
        || **one
            == gpui::TextStyle {
                color: one.color,
                background_color: one.background_color,
                underline: one.underline,
                strikethrough: one.strikethrough,
                text_shadow: one.text_shadow.clone(),
                ..(**other).clone()
            }
}

/// The texts of the part being recorded, in the order they are painted: those of its last
/// recording not met yet, and those of this one.
#[derive(Default)]
pub(super) struct Texts {
    before: std::vec::IntoIter<ShapedText>,
    now: Vec<ShapedText>,
}

impl Texts {
    pub fn replace(&mut self, before: Vec<ShapedText>) -> Self {
        let next = Self {
            now: Vec::with_capacity(before.len()),
            before: before.into_iter(),
        };
        std::mem::replace(self, next)
    }

    pub fn into_shaped(self) -> Vec<ShapedText> {
        self.now
    }
}

struct Painter<'a> {
    el: &'a Kept,
    texts: &'a mut Texts,
    boxes: &'a [Placed],
    runs: Vec<Range<u32>>,
    loading: bool,
    text: bool,
}

pub(super) fn paint(
    el: &Kept,
    boxes: &[Placed],
    alpha: f32,
    window: &mut Window,
    app: &mut App,
    recording: Vec<VnRecorded>,
    texts: &mut Texts,
) -> Painted {
    let mut painter = Painter {
        el,
        texts,
        boxes,
        runs: Vec::new(),
        loading: false,
        text: false,
    };
    let inherited = el.looks.host().map(|host| host.text.clone());
    let recording = window.vn_record(recording, |window| {
        window.vn_with_light_limit(el.light, |window| {
            window.with_text_style(inherited, |window| {
                window.with_element_opacity(Some(alpha), |window| painter.paint(0, window, app))
            })
        });
    });
    Painted {
        recording,
        runs: painter.runs,
        loading: painter.loading,
        text: painter.text,
    }
}

impl Painter<'_> {
    fn paint(&mut self, at: u32, window: &mut Window, app: &mut App) {
        let own = &self.boxes[at as usize];
        let Some(look) = self.el.looks.get(own.look).filter(|look| !look.hidden) else {
            return;
        };
        let style = &look.style;
        if style.vn_opacity_group(!own.content.is_empty()).is_some() {
            self.el.advise(
                "opacity",
                "`opacity` on a box with something in it fades each item by itself in a picture, \
                 so what lies under them shows through",
            );
        }
        // A box paints its border last. Content goes over it, unless the box turns or cuts its content.
        let apart = style.vn_transform.is_none() && style.vn_clip_path == Default::default();
        window.with_element_opacity(style.opacity, |window| {
            style.vn_paint_grouped(own.bounds, None, window, app, |window, app| {
                self.paint_stack(&look, own.bounds, window, app);
                if !apart {
                    self.paint_inside(own, &look, window, app);
                }
            });
            if apart {
                self.paint_inside(own, &look, window, app);
            }
        });
    }

    fn paint_inside(&mut self, own: &Placed, look: &Look, window: &mut Window, app: &mut App) {
        window.with_text_style(Some(look.text.clone()), |window| {
            let mask = look.style.overflow_mask(own.bounds, window.rem_size());
            window.with_content_mask(mask, |window| self.paint_content(own, look, window, app))
        });
    }

    fn paint_stack(
        &mut self,
        look: &Look,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        app: &mut App,
    ) {
        if let Some(stack) = &look.stack {
            let boxes = look.style.vn_mask_boxes(bounds, window.rem_size());
            let clips = &look.style.vn_background_clips;
            self.loading |=
                crate::bgimage::paint_stack(self.el.id, stack, boxes, clips, window, app);
        }
    }

    fn paint_content(&mut self, own: &Placed, look: &Look, window: &mut Window, app: &mut App) {
        let inside = inside_border(&look.style, own.bounds, window);
        if let Some(before) = &look.before {
            self.paint_generated("::before", before, look, inside, window, app);
        }
        for content in &own.content {
            match content {
                Content::Box(child) => self.paint(*child, window, app),
                Content::Text(text) => self.paint_text(text, look, inside, window, app),
                Content::Ops(run) => {
                    window.vn_record_mark(self.runs.len() as u32);
                    self.runs.push(run.clone());
                }
            }
        }
        if let Some(after) = &look.after {
            self.paint_generated("::after", after, look, inside, window, app);
        }
    }

    fn paint_generated(
        &mut self,
        name: &'static str,
        pseudo: &Rc<sk_css::PseudoBox>,
        look: &Look,
        inside: Bounds<Pixels>,
        window: &mut Window,
        app: &mut App,
    ) {
        let mut base = (*pseudo.style).clone();
        let meshes = base.vn_background_meshes.clone().unwrap_or_default();
        let stack = pseudo.extras.resolve_background_stack(&meshes);
        crate::render::apply_background_layers(&mut base, &pseudo.extras, stack.is_some());
        let mut style = gpui::Style::default();
        style.refine(&base);
        if style.display == gpui::Display::None {
            return;
        }
        let Some(bounds) = placed(&style, inside, window.rem_size()) else {
            let message = format!(
                "`{name}` on a box in a picture needs `position: absolute`, a side or two to stand \
                 at and a size; it is not shown"
            );
            self.el.advise(name, &message);
            return;
        };
        let mut hands_down = look.hands_down.clone();
        hands_down.text.refine(&base.text);
        hands_down.case = pseudo.extras.text_transform.or(hands_down.case);
        let generated = Look::generated(style, base, stack, hands_down);
        let style = &generated.style;
        window.with_element_opacity(style.opacity, |window| {
            style.vn_paint_grouped(bounds, None, window, app, |window, app| {
                self.paint_stack(&generated, bounds, window, app);
                window.with_text_style(Some(generated.text.clone()), |window| {
                    let inside = inside_border(style, bounds, window);
                    let text = SharedString::from(&*pseudo.content);
                    self.paint_text(&text, &generated, inside, window, app);
                });
            })
        });
    }

    fn paint_text(
        &mut self,
        text: &SharedString,
        look: &Look,
        inside: Bounds<Pixels>,
        window: &mut Window,
        app: &mut App,
    ) {
        let from = &look.hands_down;
        let style = look.text_style(window);
        let key = TextKey {
            source: text.clone(),
            spaces: from.ws.unwrap_or(sk_css::WhiteSpaceMode::Normal),
            case: from.case,
            width: inside.size.width,
            rem: window.rem_size(),
            fonts: crate::fonts::generation(),
            style: style.clone(),
        };
        let known = (self.texts.before.next()).filter(|known| known.of.same_layout(&key));
        let shaped = match known {
            Some(mut known) => {
                if !Rc::ptr_eq(&known.of.style, &style) {
                    known.lines.iter_mut().for_each(|l| l.vn_decorate(&style));
                }
                known.of = key;
                known
            }
            None => shape(key, window),
        };
        if shaped.text.is_empty() {
            self.texts.now.push(shaped);
            return;
        }
        self.text = true;
        crate::fonts::want_for_font(
            from.web_font.as_ref(),
            &style.font(),
            &shaped.text,
            app.text_system(),
        );
        let height = style.line_height_in_pixels(window.rem_size());
        let mut origin = inside.origin;
        for line in &shaped.lines {
            let align = style.text_align;
            let painted = line
                .paint_background(origin, height, align, Some(inside), window, app)
                .and_then(|()| line.paint(origin, height, align, Some(inside), window, app));
            if let Err(error) = painted {
                log::error!("text in a picture: {error:#}");
            }
            origin.y += line.size(height).height;
        }
        self.texts.now.push(shaped);
    }
}

fn shape(of: TextKey, window: &Window) -> ShapedText {
    let style = &of.style;
    let text = crate::render::processed_text(&of.source, of.spaces);
    let text = match of.spaces.collapses_spaces() {
        true => text.trim(),
        false => &text,
    };
    let text = crate::render::transformed_text(text, of.case);
    if text.is_empty() {
        let lines = Vec::new();
        return ShapedText { of, text, lines };
    }
    let size = style.font_size.to_pixels(of.rem);
    let wraps = style.white_space == WhiteSpace::Normal;
    let runs = [style.to_run(text.len())];
    let (shown, runs) = match (&style.text_overflow, wraps) {
        (Some(overflow), false) => {
            truncated(text.clone(), &runs, overflow, style, size, of.width, window)
        }
        _ => (text.clone(), Cow::Borrowed(&runs[..])),
    };
    let system = window.text_system();
    let lines = match style.line_clamp {
        Some(max) if wraps && max > 0 => {
            system.shape_clamped_text(shown, size, &runs, of.width, max, style.wrap())
        }
        clamp => {
            let width = wraps.then_some(of.width);
            system.shape_text_with(shown, size, &runs, width, clamp, style.wrap())
        }
    };
    let lines = lines.map(|lines| lines.into_vec()).unwrap_or_else(|error| {
        log::error!("text in a picture: {error:#}");
        Vec::new()
    });
    ShapedText { of, text, lines }
}

fn truncated<'a>(
    text: SharedString,
    runs: &'a [gpui::TextRun],
    overflow: &TextOverflow,
    style: &gpui::TextStyle,
    size: Pixels,
    width: Pixels,
    window: &Window,
) -> (SharedString, Cow<'a, [gpui::TextRun]>) {
    let (affix, from) = match overflow {
        TextOverflow::Clip => return (text, Cow::Borrowed(runs)),
        TextOverflow::Truncate(affix) => (affix, gpui::TruncateFrom::End),
        TextOverflow::TruncateStart(affix) => (affix, gpui::TruncateFrom::Start),
        TextOverflow::TruncateMiddle(affix) => (affix, gpui::TruncateFrom::Middle),
    };
    let system = window.text_system();
    if text.contains('\n') || system.shape_line(text.clone(), size, runs, None).width <= width {
        return (text, Cow::Borrowed(runs));
    }
    let mut wrapper = system.line_wrapper(style.font(), size, style.letter_spacing);
    wrapper.truncate_line(text, width, affix, runs, from)
}

fn inside_border(style: &gpui::Style, bounds: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
    let border = style.border_widths.to_pixels(window.rem_size());
    Bounds::from_corners(
        bounds.origin + point(border.left, border.top),
        bounds.bottom_right() - point(border.right, border.bottom),
    )
}

/// Where an absolutely positioned box lies in `within`, when its own style alone says so.
fn placed(style: &gpui::Style, within: Bounds<Pixels>, rem: Pixels) -> Option<Bounds<Pixels>> {
    if style.position != gpui::Position::Absolute {
        return None;
    }
    let along = |from: &gpui::Length, to: &gpui::Length, size: &gpui::Length, whole: Pixels| {
        let length = |length: &gpui::Length| match length {
            gpui::Length::Definite(length) => Some(length.to_pixels(whole.into(), rem)),
            _ => None,
        };
        Some(match (length(from), length(to), length(size)) {
            (Some(from), _, Some(size)) => (from, size),
            (None, Some(to), Some(size)) => (whole - to - size, size),
            (Some(from), Some(to), None) => (from, (whole - from - to).max(px(0.))),
            _ => return None,
        })
    };
    let (inset, size) = (&style.inset, &style.size);
    let (x, width) = along(&inset.left, &inset.right, &size.width, within.size.width)?;
    let (y, height) = along(&inset.top, &inset.bottom, &size.height, within.size.height)?;
    Some(Bounds {
        origin: within.origin + point(x, y),
        size: gpui::size(width, height),
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::kept::Reads;
    use super::*;
    use crate::tree::{read_tree, restyle_all, set_stylesheet, with_tree};

    /// `(classes, children)`, in document order.
    struct Spec(&'static str, &'static [Spec]);

    const PICTURE: Spec = Spec(
        "a",
        &[
            Spec("b", &[]),
            Spec("c", &[Spec("d", &[]), Spec("d x", &[]), Spec("d", &[])]),
            Spec("b", &[Spec("e", &[])]),
            Spec("b", &[]),
        ],
    );

    /// root > .outer > .host, which holds `PICTURE` as elements when it is `real`.
    fn page(css: &str, real: bool) -> (u32, u32, Vec<u32>) {
        fn build(t: &mut Tree, spec: &Spec, parent: u32, all: &mut Vec<u32>) {
            let div = t.intern("div");
            let own = t.create_element(div);
            t.set_class(own, spec.0);
            t.insert(own, parent, 0);
            all.push(own);
            spec.1.iter().for_each(|child| build(t, child, own, all));
        }
        set_stylesheet(css.into());
        let ids = with_tree(|t| {
            let root = t.create_root();
            let mut chain = Vec::new();
            build(t, &Spec("outer", &[Spec("host", &[])]), root, &mut chain);
            let mut all = Vec::new();
            if real {
                build(t, &PICTURE, chain[1], &mut all);
            }
            (chain[0], chain[1], all)
        });
        restyle_all();
        ids
    }

    fn boxes(spec: &Spec, all: &mut Vec<Placed>) -> u32 {
        let own = all.len() as u32;
        all.push(Placed::new(spec.0.into(), Bounds::default()));
        for child in spec.1 {
            let child = boxes(child, all);
            all[own as usize].push_box(child);
        }
        own
    }

    fn painted(host: u32) -> (Kept, Vec<u32>) {
        let mut kept = Kept::new(host, "test-picture".into());
        let mut placed = Vec::new();
        boxes(&PICTURE, &mut placed);
        let mut looks = Vec::new();
        read_tree(|t| {
            kept.follow(t, Instant::now());
            assert!(resolve(&mut kept, t, &mut placed, &mut looks));
        });
        (kept, looks)
    }

    #[test]
    fn a_box_matches_what_an_element_in_its_place_matches() {
        for selector in [
            ".b",
            ".outer .d",
            ".host > .a > .b",
            ".host > .b",
            ".c + .b",
            ".c ~ .b",
            ".b:first-child",
            ".b:last-child",
            ".d:nth-child(2)",
            ".b:nth-last-child(2)",
            ".d:not(.x)",
            ".b:empty",
            ".a:only-child",
            ":is(.c, .e):nth-of-type(2)",
            "[class~=x]",
        ] {
            let css = format!("{selector} {{ opacity: 0.5 }}");
            let (_, _, real) = page(&css, true);
            let wanted: Vec<bool> = read_tree(|t| {
                let own = |id: &u32| t.node(*id).and_then(|n| n.computed.as_ref());
                real.iter()
                    .map(|id| own(id).is_some_and(|cs| cs.base.opacity == Some(0.5)))
                    .collect()
            });
            assert!(wanted.contains(&true) != (selector == ".host > .b"));
            let (_, host, _) = page(&css, false);
            let (kept, looks) = painted(host);
            let got: Vec<bool> = looks
                .iter()
                .map(|look| kept.looks.get(*look).unwrap().style.opacity == Some(0.5))
                .collect();
            assert_eq!(got, wanted, "{selector}");
        }
    }

    #[test]
    fn boxes_no_selector_tells_apart_share_a_look() {
        let (_, host, _) = page(".b { opacity: 0.5 }", false);
        let (mut kept, first) = painted(host);
        let mut again = Vec::new();
        let mut placed = Vec::new();
        boxes(&PICTURE, &mut placed);
        read_tree(|t| resolve(&mut kept, t, &mut placed, &mut again));
        assert_eq!(first, again, "the same picture once more");
        let mut apart = first.clone();
        apart.sort_unstable();
        apart.dedup();
        assert_eq!(apart.len(), first.len(), "each has a place of its own");
    }

    #[test]
    fn a_change_of_the_page_reaches_the_parts_that_show_it() {
        const SHEET: &str = ".outer.on .c { opacity: 0.5 } .host { --ink: red; font-size: 10px } \
            .outer.blue .host { --ink: blue } .e { color: var(--ink) } \
            .outer.big .host { font-size: 20px }";
        let (outer, host, _) = page(SHEET, false);
        let (mut kept, looks) = painted(host);
        // One part for each box, and one that shows none.
        for look in looks.iter().map(Some).chain([None]) {
            let mut part = kept.new_part(0);
            let reads = Reads {
                looks: look.into_iter().copied().collect(),
                ..Default::default()
            };
            kept.store(&mut part, &mut gpui::VnPartPaint::default(), reads);
            let key = part.index;
            kept.parts.insert(key.into(), part);
        }
        let mut stale_after = |classes: &str| {
            with_tree(|t| t.set_class(outer, classes));
            restyle_all();
            read_tree(|t| kept.follow(t, Instant::now()));
            let mut stale: Vec<u32> = Vec::new();
            for part in kept.parts.values_mut() {
                if std::mem::take(&mut part.stale) {
                    stale.push(part.index);
                }
            }
            stale.sort_unstable();
            stale
        };
        assert_eq!(stale_after("outer").len(), 0, "nothing changed");
        assert_eq!(stale_after("outer unknown").len(), 0, "no rule asks for it");
        let c = stale_after("outer on");
        assert_eq!(c.len(), 1, "only the box the rule is for: {c:?}");
        let text = stale_after("outer on big");
        assert_eq!(text.len(), looks.len(), "every box hands the font down");
        assert!(!stale_after("outer on big blue").is_empty());
    }
}
