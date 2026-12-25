//! The read/drive surface `sk-devtools` sits on: selector queries against the REAL cascade matcher,
//! node dumps off the retained tree, and synthesized input through the ordinary dispatch path.
//!
//! It lives here because the node slab and side maps are private to this crate; sk-app owns the
//! transport. Nothing is dev-gated here: sk-app compiles its callers out under `--features prod`.

pub use crate::dom::computed_entries;
pub use crate::drag_source::{arm_document_drag, document_drag_offer, finish_document_drag};
pub use crate::keyboard::scripted_key;
pub use crate::touch::stamp_touch;

#[path = "devtools_edit.rs"]
pub mod edit;

use gpui::{App, Window};

use crate::css_namespace::escape;
use crate::tree::{self, Kind, NodeRef, Tree};
use crate::EventPayload;

#[derive(Debug, Clone)]
pub struct NodeInfo {
    pub id: u32,
    pub kind: &'static str,
    pub tag: String,
    pub classes: Vec<String>,
    pub scopes: Vec<String>,
    pub props: Vec<(String, String)>,
    pub text: String,
    pub parent: u32,
    pub children: Vec<u32>,
    pub listeners: Vec<&'static str>,
    pub bounds: Option<(f32, f32, f32, f32)>,
    /// A descendant's `group-hover:` rule watches this element, so it got gpui's `.group(name)` (and a hitbox).
    pub group_anchor: bool,
}

/// The listener bits as names, off [`tree::EVENT_NAMES`], so this listing cannot drift from the codes.
fn event_names(mask: tree::Listeners) -> Vec<&'static str> {
    tree::EVENT_NAMES
        .iter()
        .filter(|(ev, _)| mask & (1u128 << ev) != 0)
        .map(|(_, n)| *n)
        .collect()
}

/// Whether a window shows the subtree this node is in.
pub fn is_attached(id: u32) -> bool {
    tree::read_tree(|t| attached(t, id))
}

pub(crate) fn attached(t: &tree::Tree, id: u32) -> bool {
    let mut at = id;
    while at != 0 {
        if at == t.root || crate::windows::window_of_root(at).is_some() {
            return true;
        }
        at = t.node(at).map_or(0, |n| n.parent)
    }
    false
}

pub fn root_id() -> u32 {
    tree::read_tree(|t| t.root)
}

fn elements_in_document_order(t: &Tree) -> Vec<u32> {
    let mut out = Vec::new();
    fn walk(t: &Tree, id: u32, out: &mut Vec<u32>) {
        let Some(node) = t.node(id) else { return };
        if node.kind == Kind::Element {
            out.push(id);
        }
        for &c in &node.children {
            walk(t, c, out);
        }
    }
    if t.root != 0 {
        walk(t, t.root, &mut out);
    }
    out
}

pub fn query(selector: &str) -> Result<(Vec<u32>, Vec<String>), String> {
    tree::read_tree(|t| {
        let ids = elements_in_document_order(t);
        let live = crate::live_state::LiveStates::take(t);
        let candidates: Vec<crate::live_state::LiveRef<'_>> = ids
            .iter()
            .map(|&id| crate::live_state::LiveRef::new(t, id, &live))
            .collect();
        let result = sk_css::query_all(selector, &candidates)?;
        for w in &result.warnings {
            crate::log::record("css", format!("[query] {w}"));
        }
        Ok((
            result.matched.iter().map(|&i| ids[i]).collect(),
            result.warnings,
        ))
    })
}

/// A selector that matches the element and nothing else, by what its next version will have too: an
/// id, its tag and classes, and only then its place among its siblings.
pub fn selector_of(id: u32) -> Option<String> {
    let alone = |selector: &str| query(selector).is_ok_and(|(ids, _)| ids == [id]);
    if id == root_id() {
        return Some(":root".into());
    }
    let (mut at, mut below) = (id, String::new());
    loop {
        let (own, place, parent) = tree::read_tree(|t| step(t, at))?;
        let named = format!("{own}{below}");
        if alone(&named) {
            return Some(named);
        }
        let placed = format!("{own}:nth-child({place}){below}");
        if alone(&placed) {
            return Some(placed);
        }
        if parent == 0 || parent == root_id() {
            return None;
        }
        // The place counts where the name does not tell the element from its siblings.
        let siblings = tree::read_tree(|t| {
            let names = elements_in(t, parent).into_iter();
            names
                .filter(|&other| step(t, other).is_some_and(|(name, ..)| name == own))
                .count()
        });
        below = format!(" > {}", if siblings > 1 { placed } else { named });
        at = parent;
    }
}

/// The child elements a selector sees, which are also those in the anchors that only group.
fn elements_in(t: &Tree, parent: u32) -> Vec<u32> {
    let mut out = Vec::new();
    for &child in t.node(parent).map_or(&[][..], |node| &node.children) {
        match t.node(child).map(|node| node.kind) {
            Some(Kind::Element) => out.push(child),
            Some(Kind::Anchor) => out.extend(elements_in(t, child)),
            _ => {}
        }
    }
    out
}

/// An element by its id or tag and classes, its place among its siblings, and the element around it.
fn step(t: &Tree, id: u32) -> Option<(String, usize, u32)> {
    let node = t.node(id)?;
    let mut parent = node.parent;
    while let Some(anchor) = t.node(parent).filter(|node| node.kind == Kind::Anchor) {
        parent = anchor.parent;
    }
    let place = elements_in(t, parent).iter().position(|&at| at == id)? + 1;
    let own = match t.prop(id, "id").filter(|id| !id.is_empty()) {
        Some(id) => format!("#{}", escape(id)),
        None => {
            let classes = node
                .classes
                .iter()
                .map(|class| format!(".{}", escape(class)));
            format!(
                "{}{}",
                escape(t.name(node.tag)),
                classes.collect::<String>()
            )
        }
    };
    Some((own, place, parent))
}

/// True while the document has no content: no root yet, or a root with no children and no text.
pub fn document_is_empty() -> bool {
    tree::read_tree(|t| {
        t.node(t.root)
            .is_none_or(|n| n.children.is_empty() && n.text.is_empty())
    })
}

pub fn node_count() -> u32 {
    tree::read_tree(|t| t.live_count())
}

/// `(element-tree builds, paint-only presents)` since start, in any window; a `<video>` or moving
/// `<canvas>` frame is a present (`crate::live`).
pub fn frame_counts() -> (u64, u64) {
    (crate::render::build_count(), crate::live::present_count())
}

/// Layouts re-run for container queries, and query containers whose size moved, since start.
pub fn container_query_counts() -> (u64, u64) {
    crate::containers::counts()
}

pub use crate::resample::ImageStats;
pub use crate::tree::TreeMem;

pub fn tree_mem() -> TreeMem {
    tree::read_tree(|t| t.mem_estimate())
}

pub fn image_stats() -> ImageStats {
    crate::resample::image_stats()
}

pub use crate::img::{KeptFull, ResidencyStats};

pub fn residency_stats() -> ResidencyStats {
    crate::img::residency_stats()
}

pub fn set_image_tracking(on: bool) {
    crate::resample::set_tracking(on);
}

pub fn side_stats() -> Vec<(&'static str, u64)> {
    let (memos, src_bytes, images, image_bytes, backgrounds) = crate::img::mem_stats();
    let (canvases, canvas_bytes) = crate::render::canvas::mem_stats();
    let (svg_docs, svg_rasters, svg_bytes) = crate::svg::mem_stats();
    let (log_entries, log_bytes) = crate::log::mem_stats();
    let (declared, waiting, waiting_bytes, registered, registered_bytes) =
        crate::fonts::mem_stats();
    let (boundaries, entities, cached_ids) = crate::cache::mem_stats();
    let (focus, inputs, scrolls, bounds) = crate::render::side_state_counts();
    let (stickers, sticker_tiles, sticker_tile_bytes) = crate::render::sticker::mem_stats();
    let u = |v: usize| v as u64;
    vec![
        ("imgMemos", u(memos)),
        ("imgSrcBytes", u(src_bytes)),
        ("imgEncodedInMemory", u(images)),
        ("imgEncodedInMemoryBytes", u(image_bytes)),
        ("cssBackgroundLayers", u(backgrounds)),
        ("canvases", u(canvases)),
        ("canvasHostCopyBytes", u(canvas_bytes)),
        ("svgDocs", u(svg_docs)),
        ("svgColourRasters", u(svg_rasters)),
        ("svgColourRasterBytes", u(svg_bytes)),
        ("videos", u(crate::video::count())),
        ("videosAudible", u(crate::video::audible_count())),
        ("lotties", u(crate::lottie::count())),
        ("stickers", u(stickers)),
        ("stickerTiles", u(sticker_tiles)),
        ("stickerTileBytes", u(sticker_tile_bytes)),
        ("logRingEntries", u(log_entries)),
        ("logRingBytes", u(log_bytes)),
        ("fontFacesDeclared", u(declared)),
        ("fontFacesLoadedNotRegistered", u(waiting)),
        ("fontFacesLoadedNotRegisteredBytes", u(waiting_bytes)),
        ("fontFacesRegistered", registered),
        ("fontFacesRegisteredBytes", registered_bytes),
        ("cacheBoundaries", u(boundaries)),
        ("cacheBoundaryEntities", u(entities)),
        ("cacheBoundaryNodeIds", u(cached_ids)),
        ("focusHandles", u(focus)),
        ("inputStates", u(inputs)),
        ("scrollHandles", u(scrolls)),
        ("boundsEntries", u(bounds)),
    ]
}

pub fn scroll_chain_count() -> u32 {
    sk_elements::scrollbar::chain_count() as u32
}

pub fn node_info(id: u32) -> Option<NodeInfo> {
    tree::read_tree(|t| {
        let n = t.node(id)?;
        Some(NodeInfo {
            id,
            kind: match n.kind {
                Kind::Element => "element",
                Kind::Text => "text",
                Kind::Anchor => "anchor",
            },
            tag: t.name(n.tag).to_string(),
            classes: n.classes.clone(),
            scopes: n.scopes.clone(),
            props: n
                .props
                .iter()
                .map(|(k, v, _)| (t.name(*k).to_string(), v.clone()))
                .collect(),
            text: match n.kind {
                Kind::Anchor => t.anchor_label(id).unwrap_or_default().to_owned(),
                _ => n.text.clone(),
            },
            parent: n.parent,
            children: n.children.clone(),
            listeners: event_names(n.listeners),
            bounds: crate::render::bounds_of(id),
            group_anchor: t.is_group_anchor(id),
        })
    })
}

/// Whether a mouse, pointer, touch or wheel listener is on the node.
pub fn hears_pointer(id: u32) -> bool {
    const HEARD: [u32; 16] = [
        tree::EV_CLICK,
        tree::EV_MOUSEDOWN,
        tree::EV_MOUSEUP,
        tree::EV_MOUSEMOVE,
        tree::EV_MOUSEENTER,
        tree::EV_MOUSELEAVE,
        tree::EV_MOUSEOVER,
        tree::EV_MOUSEOUT,
        tree::EV_WHEEL,
        tree::EV_CONTEXTMENU,
        tree::EV_AUXCLICK,
        tree::EV_POINTERCANCEL,
        tree::EV_TOUCHSTART,
        tree::EV_TOUCHMOVE,
        tree::EV_TOUCHEND,
        tree::EV_TOUCHCANCEL,
    ];
    let mask = HEARD.iter().fold(0, |mask, ev| mask | (1u128 << ev));
    tree::read_tree(|t| t.node(id).is_some_and(|n| n.listeners & mask != 0))
}

/// Where layout put an element, in window px without CSS transforms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutBox {
    pub rect: (f32, f32, f32, f32),
    /// Its corner from its parent element's, and what the parent is scrolled by.
    from_parent: (f32, f32),
    scrolled: (f32, f32),
}

/// The laid out elements of a window's last frame, for [`layout_shifts`].
pub fn layout_boxes(window: u64) -> std::collections::HashMap<u32, LayoutBox> {
    let mut out = std::collections::HashMap::new();
    let root = match crate::windows::root_of(window) {
        0 => root_id(),
        popped => popped,
    };
    crate::windows::peek(window, |w| {
        tree::read_tree(|t| {
            let mut stack = vec![(root, (0., 0.), (0., 0.))];
            while let Some((id, mut origin, mut scrolled)) = stack.pop() {
                let Some(node) = t.node(id) else { continue };
                if node.kind == Kind::Element
                    && let Some(rect) = w.rect(id)
                {
                    out.insert(
                        id,
                        LayoutBox {
                            rect,
                            from_parent: (rect.0 - origin.0, rect.1 - origin.1),
                            scrolled,
                        },
                    );
                    origin = (rect.0, rect.1);
                    scrolled = crate::render::scroll_offset(id).unwrap_or_default();
                }
                stack.extend(node.children.iter().map(|&c| (c, origin, scrolled)));
            }
        })
    });
    out
}

/// The elements that moved within their parent by 3 px or more, neither by scrolling nor by moving
/// along with it.
pub fn layout_shifts(
    before: &std::collections::HashMap<u32, LayoutBox>,
    now: &std::collections::HashMap<u32, LayoutBox>,
) -> Vec<(f32, f32, f32, f32)> {
    const LEAST: f32 = 3.;
    now.iter()
        .filter_map(|(id, new)| {
            let old = before.get(id)?;
            let moved = |a: f32, b: f32| (a - b).abs() >= LEAST;
            (new.scrolled == old.scrolled
                && (moved(new.from_parent.0, old.from_parent.0)
                    || moved(new.from_parent.1, old.from_parent.1))
                && new.rect.2 > 0.
                && new.rect.3 > 0.)
                .then_some(new.rect)
        })
        .collect()
}

pub fn text_content(id: u32) -> Option<String> {
    tree::read_tree(|t| {
        t.node(id)?;
        let mut out = String::new();
        fn walk(t: &Tree, id: u32, out: &mut String) {
            let Some(n) = t.node(id) else { return };
            // An element's own `text` is set by `setElementText`, which is exclusive with children
            // — so this never double-counts.
            out.push_str(&n.text);
            for &c in &n.children {
                walk(t, c, out);
            }
        }
        walk(t, id, &mut out);
        Some(out)
    })
}

pub fn input_value(id: u32, cx: &App) -> Option<String> {
    crate::render::input_value(id, cx)
}

/// A text field's IME, as the platform drives the field's input handler: `text` becomes the
/// composition's pre-edit (`""` cancels it), or with `commit` its committed text.
pub fn ime(
    id: u32,
    text: &str,
    commit: bool,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    crate::render::ime(id, text, commit, window, cx)
}

/// See [`tree::is_hovered`] for the one case that answers `false` while a browser would say `true`.
pub fn is_hovered(id: u32) -> bool {
    tree::is_hovered(id)
}

pub fn computed_styles(id: u32) -> Option<Vec<(&'static str, String)>> {
    // Hoisted out of the closure below: `live_style` reads the tree itself, and a reader that only
    // works while nothing else is reading is a trap.
    let live = tree::live_style(id);
    tree::read_tree(|t| {
        let cs = t.node(id)?.computed.as_ref()?;
        let mut out = vec![("base", prune(&format!("{:#?}", cs.base)))];
        if let Some(live) = &live {
            out.push(("live", prune(&format!("{live:#?}"))));
        }
        for (name, slot) in [
            ("hover", &cs.hover),
            ("active", &cs.active),
            ("focus", &cs.focus),
            ("focus-visible", &cs.focus_visible),
        ] {
            if let Some(r) = slot {
                out.push((name, prune(&format!("{r:#?}"))));
            }
        }
        // `.group:hover .this` — the ancestor is named, because "which element am I watching" is
        // the half of a group rule that can be wrong.
        let group_focus = cs.group_focus.as_deref();
        for (name, slot) in [
            ("group-hover", &cs.group_hover),
            ("group-active", &cs.group_active),
            ("group-focus", &group_focus.and_then(|g| g.focus.clone())),
            (
                "group-focus-visible",
                &group_focus.and_then(|g| g.focus_visible.clone()),
            ),
            (
                "group-focus-within",
                &group_focus.and_then(|g| g.focus_within.clone()),
            ),
        ] {
            if let Some((anchor, r)) = slot {
                out.push((
                    name,
                    format!("watching node {anchor}\n{}", prune(&format!("{r:#?}"))),
                ));
            }
        }
        if !cs.transitions.is_empty() {
            out.push(("transitions", format!("{:#?}", cs.transitions)));
        }
        if !cs.animations.is_empty() {
            out.push(("animations", format!("{:#?}", cs.animations)));
        }
        if cs.extras != sk_css::Extras::default() {
            out.push(("extras", format!("{:#?}", cs.extras)));
        }
        Some(out)
    })
}

/// The `--shading` effect each state of `id` resolved to, `base` first; `none` is left out.
pub fn shading(id: u32) -> Vec<(&'static str, gpui::EffectSpec)> {
    tree::flush_pending_style();
    tree::read_tree(|t| {
        t.node(id)
            .and_then(|n| n.computed.as_ref())
            .map(shading_states)
            .unwrap_or_default()
    })
}

fn shading_states(cs: &sk_css::ComputedStates) -> Vec<(&'static str, gpui::EffectSpec)> {
    let mut out = Vec::new();
    let mut push = |name: &'static str, r: Option<&gpui::StyleRefinement>| {
        if let Some(spec) = r.and_then(|r| r.vn_effect.clone()).filter(|s| s.is_some()) {
            out.push((name, spec));
        }
    };
    push("base", Some(&cs.base));
    push("hover", cs.hover.as_deref());
    push("active", cs.active.as_deref());
    push("focus", cs.focus.as_deref());
    push("focus-visible", cs.focus_visible.as_deref());
    push("focus-within", cs.focus_within.as_deref());
    push("group-hover", cs.group_hover.as_ref().map(|(_, r)| &**r));
    push("group-active", cs.group_active.as_ref().map(|(_, r)| &**r));
    out
}

/// Elements in document order whose computed style paints a `--shading` effect in some state, or
/// whose inline style declares one.
pub fn shading_nodes() -> Vec<u32> {
    tree::flush_pending_style();
    tree::read_tree(|t| {
        elements_in_document_order(t)
            .into_iter()
            .filter(|&id| {
                t.node(id).is_some_and(|n| {
                    n.computed
                        .as_ref()
                        .is_some_and(|cs| !shading_states(cs).is_empty())
                }) || t.style_value(id, "--shading").is_some()
            })
            .collect()
    })
}

pub fn inline_declarations(id: u32) -> Vec<(String, String, bool)> {
    tree::read_tree(|tree| tree.style_entries(id))
}

/// One inline declaration as `(value, important)`.
pub fn inline_style(id: u32, name: &str) -> Option<(String, bool)> {
    tree::read_tree(|t| t.style_value(id, name).map(|(v, i)| (v.to_string(), i)))
}

/// Writes one inline declaration (`None` removes it) as `style.setProperty` would, minus the
/// mutation observers: the inspector's edits are not the app's.
pub fn set_inline_style(id: u32, name: &str, value: Option<(&str, bool)>) -> bool {
    tree::with_tree(|t| match value {
        Some((value, important)) => t.style_write(id, name, value.trim(), important),
        None => t.style_remove(id, name).is_some(),
    })
}

pub fn matched_rules(id: u32) -> Option<Vec<sk_css::MatchedRule>> {
    let env = crate::env();
    tree::read_tree(|t| {
        t.node(id)?;
        tree::with_engine(|engine| Some(engine?.matched_rules(NodeRef { tree: t, id }, &env)))
    })
}

pub fn grid_lanes(root: u32, id: u32) -> Option<gpui::GridLaneTracks> {
    let win = crate::windows::window_of_root(root)?;
    crate::windows::peek(win, |w| w.lanes.get(&id).cloned()).flatten()
}

pub fn overlay_bounds(id: u32) -> Option<(f32, f32, f32, f32)> {
    crate::render::painted_bounds(id)
}

/// The deepest ELEMENT gpui would hit at `(x, y)`, as the path from the root down (empty over
/// nothing): gpui's own hit test (every element gets a hitbox tagged with its node id in a dev host),
/// so transforms, paint order and masks are exact. Ties go to the deepest, then the last in document order.
pub fn hit_test(x: f32, y: f32, window: &Window) -> Vec<u32> {
    hit_test_in(0, x, y, window)
}

/// [`hit_test`] restricted to the window that paints `root` (0 = primary): hitboxes live in the
/// painting window's frame. The path is still root-first from the document root.
pub fn hit_test_in(root: u32, x: f32, y: f32, window: &Window) -> Vec<u32> {
    let point = gpui::Point::new(gpui::px(x), gpui::px(y));
    tree::read_tree(|t| {
        fn walk(
            t: &Tree,
            window_root: u32,
            id: u32,
            depth: usize,
            point: gpui::Point<gpui::Pixels>,
            window: &Window,
            best: &mut Option<(usize, u32)>,
        ) {
            let Some(node) = t.node(id) else { return };
            if node.kind == Kind::Element
                && crate::render::pick_hitbox(window, id)
                    .is_some_and(|h| h.is_hovered_at(point, window))
                && best.is_none_or(|(d, _)| depth >= d)
            {
                *best = Some((depth, id));
            }
            for &c in &node.children {
                // A popped-out subtree is painted by a DIFFERENT window; its hitboxes are not in
                // this window's frame, so descending into it can only waste time.
                if window_root == 0 && crate::render::popped_out(c) {
                    continue;
                }
                walk(t, window_root, c, depth + 1, point, window, best);
            }
        }
        let mut best = None;
        let start = if root == 0 { t.root } else { root };
        if start != 0 && t.node(start).is_some() {
            walk(t, root, start, 0, point, window, &mut best);
        }
        let Some((_, mut id)) = best else {
            return Vec::new();
        };
        let mut path = vec![id];
        for _ in 0..1024 {
            let Some(node) = t.node(id) else { break };
            if node.parent == 0 {
                break;
            }
            id = node.parent;
            path.push(id);
        }
        path.reverse();
        path
    })
}

pub fn reveal(id: u32, window: &Window) -> Result<bool, String> {
    tree::flush_pending_style();
    tree::read_tree(|t| {
        if crate::render::in_display_none(t, id) {
            Err(format!("node {id} is hidden by display: none"))
        } else if !crate::render::css_visible(t, id) {
            Err(format!("node {id} is hidden by visibility: hidden"))
        } else {
            Ok(())
        }
    })?;
    let Some((_, _, w, h)) = crate::render::bounds_here(window, id) else {
        return Err(format!("node {id} has no painted box in this window"));
    };
    if w <= 0. || h <= 0. {
        return Err(format!("node {id} has zero size ({w} × {h})"));
    }
    crate::scroll::reveal(id)
}

pub fn aim_point(id: u32, window: &Window) -> Result<(f32, f32), String> {
    let hitbox = crate::render::pick_hitbox(window, id)
        .ok_or_else(|| format!("node {id} has no hitbox in this window"))?;
    let visible = window
        .transformed_bounds(hitbox.transformation, hitbox.bounds)
        .intersect(&hitbox.content_mask.bounds);
    if visible.size.width <= gpui::px(0.) || visible.size.height <= gpui::px(0.) {
        return Err(format!("node {id} is clipped outside the visible area"));
    }
    let point = visible.center();
    let path = crate::pointer::path_at(window, point);
    if let Some(cover) = path.first().filter(|_| !path.contains(&id)) {
        return Err(format!(
            "node {id} is covered at its visible centre by node {cover}"
        ));
    }
    if path.is_empty() || !hitbox.is_hovered_at(point, window) {
        return Err(format!(
            "node {id} cannot receive pointer events at its visible centre"
        ));
    }
    Ok((point.x.into(), point.y.into()))
}

fn prune(dump: &str) -> String {
    let mut lines: Vec<String> = dump
        .lines()
        .filter(|l| !l.trim_end().ends_with(": None,") && l.trim() != "None,")
        .map(str::to_string)
        .collect();
    loop {
        let mut removed = false;
        let mut i = 0;
        while i + 1 < lines.len() {
            let open = lines[i].trim_end().ends_with('{');
            let close = matches!(lines[i + 1].trim(), "}" | "}," | ")" | "),");
            if open && close {
                lines.drain(i..=i + 1);
                removed = true;
            } else {
                i += 1;
            }
        }
        if !removed {
            break;
        }
    }
    lines.join("\n")
}

pub fn focus(id: u32, window: &mut Window, cx: &mut App) -> Result<(), String> {
    crate::render::focus_node(id, window, cx)?;
    keyboard_input(window);
    Ok(())
}

pub fn keyboard_input(window: &mut Window) {
    window.vn_set_keyboard_input(true);
    crate::live_state::note_modality(window);
}

pub fn is_focused(id: u32, window: &Window, cx: &App) -> bool {
    crate::render::is_node_focused(id, window, cx)
}

pub fn focused_node(window: &Window, cx: &App) -> Option<u32> {
    crate::render::focused_node(window, cx)
}

pub fn scroll(
    id: u32,
    dx: f32,
    dy: f32,
    window: &mut Window,
    cx: &mut App,
) -> Result<(f32, f32), String> {
    crate::render::scroll_node(id, dx, dy, window, cx)
}

pub fn click(id: u32, x: f32, y: f32, button: f64, window: &mut Window, cx: &mut App) -> bool {
    let payload = |b: f64| EventPayload {
        a: x as f64,
        b: y as f64,
        c: b,
        ..Default::default()
    };
    window.vn_set_keyboard_input(false);
    if crate::render::synth_event(id, tree::EV_MOUSEDOWN, &payload(button), window, cx) {
        crate::render::focus_synthetic_press(id, window, cx);
    }
    crate::render::synth_event(id, tree::EV_MOUSEUP, &payload(button), window, cx);
    // A browser's `click` carries button 0 whatever `MouseEvent.button` the press had (a right
    // press produces `contextmenu`, never `click`).
    let proceed = crate::render::synth_event(id, tree::EV_CLICK, &payload(0.0), window, cx);
    window.refresh();
    proceed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_follow_a_pressure_change_before_the_next_paint() {
        let (id, other) = tree::with_tree(|t| {
            let root = t.create_root();
            let tag = t.intern("div");
            let id = t.create_element(tag);
            let other = t.create_element(tag);
            t.insert(id, root, 0);
            t.insert(other, root, 0);
            t.set_class(other, "panel");
            (id, other)
        });
        tree::set_engine(sk_css::Engine::compile(
            ".panel { --shading: frost(0.6) }
             @media (currently-compute-pressure: critical) { div { --shading: none !important } }",
        ));
        set_inline_style(id, "--shading", Some(("noise(0.3)", false)));
        crate::flush_changes();
        assert_eq!(shading_nodes(), vec![id, other]);
        let env = crate::env();
        crate::set_env(sk_css::Env {
            compute_pressure: sk_css::ComputePressure::Critical,
            ..env
        });
        assert_eq!(shading_nodes(), vec![id]);
        assert!(shading(id).is_empty());
        crate::set_env(env);
        assert_eq!(shading(id).len(), 1);
    }

    /// `tag: 0` means "this node has no tag" — `create_text` and `create_anchor` both set it.
    #[test]
    fn text_and_anchor_nodes_have_no_tag_name() {
        let (root, div, text, anchor) = tree::with_tree(|t| {
            let root = t.create_root();
            let div_tag = t.intern("div");
            let div = t.create_element(div_tag);
            let text = t.create_text();
            let anchor = t.create_anchor();
            t.insert(div, root, 0);
            t.insert(text, div, 0);
            t.insert(anchor, div, 0);
            (root, div, text, anchor)
        });

        let info = |id: u32| node_info(id).expect("node exists");
        assert_eq!(tree::read_tree(|t| t.name(0).to_string()), "");

        assert_eq!(info(root).kind, "element");
        assert_eq!(info(root).tag, "root");
        assert_eq!(info(div).kind, "element");
        assert_eq!(info(div).tag, "div");

        assert_eq!(info(text).kind, "text");
        assert_eq!(info(text).tag, "", "a text node has no tag name");
        assert_eq!(info(anchor).kind, "anchor");
        assert_eq!(info(anchor).tag, "", "a fragment anchor has no tag name");
    }
}

#[cfg(feature = "webgpu")]
pub fn gpu_canvas_presentation_stats() -> (u64, u64) {
    crate::render::canvas::native_stats()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Created(u32),
    Inserted {
        id: u32,
        parent: u32,
        index: usize,
        old_parent: u32,
    },
    Removed {
        id: u32,
        parent: u32,
    },
    Props(u32),
    Classes(u32),
    Text(u32),
    Restyled,
}

#[derive(Default)]
pub(crate) struct ChangeLog {
    pending: Vec<Change>,
    committed: Option<(u64, Vec<Change>)>,
    overflow: bool,
}

impl ChangeLog {
    pub fn push(&mut self, change: Change) {
        if self.pending.len() >= 4096 {
            self.overflow = true;
        } else {
            self.pending.push(change);
        }
    }

    pub fn commit(&mut self, seq: u64) {
        // A second flush can reuse ids before the first diff is serialized.
        self.overflow |= self.committed.is_some();
        self.committed = Some((seq, std::mem::take(&mut self.pending)));
    }

    pub fn take(&mut self, seq: u64) -> Option<Vec<Change>> {
        let (revision, changes) = self.committed.take()?;
        (!std::mem::take(&mut self.overflow) && seq == revision).then_some(changes)
    }
}

pub fn changes(subscribed: bool, seq: u64) -> Option<Vec<Change>> {
    tree::with_tree(|t| {
        if !subscribed {
            t.changes = None;
            return None;
        }
        t.changes.get_or_insert_with(Default::default).take(seq)
    })
}

pub fn position(id: u32) -> Option<(u32, usize, usize)> {
    tree::read_tree(|t| {
        let parent = t.node(id)?.parent;
        let index = t.node(parent)?.children.iter().position(|&n| n == id)?;
        let mut depth = 1;
        let mut cur = parent;
        while cur != t.root {
            cur = t.node(cur)?.parent;
            depth += 1;
            if depth > 4096 {
                return None;
            }
        }
        Some((parent, index, depth))
    })
}

pub fn toggle(id: u32, order: u32, index: usize) -> bool {
    tree::with_tree(|t| {
        let disabled = t.disabled.entry(id).or_default();
        let enabled = if let Some(pos) = disabled.iter().position(|&key| key == (order, index)) {
            disabled.swap_remove(pos);
            true
        } else {
            disabled.push((order, index));
            false
        };
        if disabled.is_empty() {
            t.disabled.remove(&id);
        }
        t.mark_dirty();
        t.touch(id);
        enabled
    })
}

pub fn disabled(id: u32, order: u32, index: usize) -> bool {
    tree::read_tree(|t| {
        t.disabled
            .get(&id)
            .is_some_and(|items| items.contains(&(order, index)))
    })
}

/// The JS object of node `id`, or `null`.
///
/// # Safety
/// `g` is the live context of this thread's runtime.
pub unsafe fn mirror(g: *mut std::ffi::c_void, id: u32) -> u64 {
    // SAFETY: the caller's contract; the lookup checks its owning context.
    unsafe { crate::native_dom::node_by_id(g, id) }
}

pub fn install_lookup(rt: &sk_runtime::JsRuntime) {
    sk_runtime::host_fn!(fn lookup(g, args) {
        let id = args.arg(0).as_number().unwrap_or_default() as u32;
        // SAFETY: the lookup checks its owning runtime against this live context.
        unsafe { crate::native_dom::node_by_id(g,id) }
    });
    rt.register("__sk_devtools_node", 1, lookup as *const _);
}

#[test]
fn log_overflow_and_sequence_gaps_require_a_base() {
    let mut log = ChangeLog::default();
    for _ in 0..4097 {
        log.push(Change::Text(2));
    }
    log.commit(10);
    assert!(log.take(10).is_none());
    log.commit(11);
    assert!(log.take(12).is_none());
    log.push(Change::Restyled);
    log.commit(13);
    assert_eq!(log.take(13), Some(vec![Change::Restyled]));
}
