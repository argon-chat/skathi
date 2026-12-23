//! A recording is reusable only while its independently painted leaves are the sole changes.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    time::Instant,
};

use crate::{
    idmap::IdMap,
    tree::{self, Tree},
    windows,
};
use gpui::{
    Bounds, Pixels, Refineable, Style, StyleRefinement, TransformationMatrix, VnMeshLayers,
    VnMeshPatch, VnPaintPatch, Window,
};

struct Leaf {
    operation: usize,
    bounds: Bounds<Pixels>,
    parent: TransformationMatrix,
    alpha: f32,
}

#[derive(Default)]
struct Recording {
    window: windows::WinKey,
    revision: u64,
    scale: f32,
    viewport: gpui::Size<Pixels>,
    moving: HashSet<u32>,
    /// Nodes a scroll may move by animating them.
    driven: HashSet<u32>,
    scrollers: IdMap<(gpui::Point<Pixels>, Vec<u32>)>,
    scroll_children: HashSet<u32>,
    leaves: IdMap<Leaf>,
    /// The operations that paint the background meshes of an element, bottom first.
    meshes: IdMap<Vec<usize>>,
    now: Option<Instant>,
}

thread_local! {
    static FRAME: RefCell<Recording> = RefCell::default();
    static CAPTURE: Cell<bool> = const { Cell::new(false) };
    static SCROLLED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static SCROLL_ONLY: Cell<bool> = const { Cell::new(false) };
}

fn overlay(t: &Tree, id: u32, now: Instant) -> Option<Style> {
    let n = t.node(id)?;
    let cs = n.computed.as_ref()?;
    if !matches!(t.name(n.tag), "div" | "img" | "span")
        || !n.children.is_empty()
        || !n.text.is_empty()
        || cs.before.is_some()
        || cs.after.is_some()
        || cs.extras.sticky == Some(true)
        || cs.effective_zoom.unwrap_or(1.) != 1.
        || cs.hover.is_some()
        || cs.active.is_some()
        || cs.focus.is_some()
        || cs.focus_visible.is_some()
        || cs.focus_within.is_some()
        || cs.group_focus.is_some()
        || cs.group_active.is_some()
        || cs.group_hover.is_some()
        || cs.base.vn_clip_path.is_some()
        || cs.base.vn_mask.is_some()
        || matches!(
            cs.base.vn_transform_box,
            Some(gpui::VnTransformBox::Content | gpui::VnTransformBox::Fill)
        )
        || tree::animated_extras(id, now).is_some()
    {
        return None;
    }
    let sample = tree::animation_overlay(id, &cs.base, now)?;
    if !paint_only(&sample) || sample == StyleRefinement::default() {
        return None;
    }
    let mut style = Style::default();
    style.refine(&cs.base);
    style.refine(&sample);
    if style.opacity == Some(0.) || style.vn_opacity_group(false).is_some() {
        return None;
    }
    Some(style)
}

/// The background meshes of an element in which nothing else moves.
fn mesh_overlay(t: &Tree, id: u32, now: Instant) -> Option<VnMeshLayers> {
    let cs = t.node(id)?.computed.as_ref()?;
    if cs.effective_zoom.unwrap_or(1.) != 1.
        || cs.extras.background_clip_text == Some(true)
        || tree::animated_extras(id, now).is_some()
    {
        return None;
    }
    let sample = tree::animation_overlay(id, &cs.base, now)?;
    let only = StyleRefinement {
        vn_background_meshes: sample.vn_background_meshes.clone(),
        ..Default::default()
    };
    if sample != only {
        return None;
    }
    let own = |style: &StyleRefinement| style.vn_background_meshes.is_some();
    if [
        &cs.hover,
        &cs.active,
        &cs.focus,
        &cs.focus_visible,
        &cs.focus_within,
    ]
    .into_iter()
    .flatten()
    .any(|style| own(style))
        || [&cs.group_hover, &cs.group_active]
            .into_iter()
            .flatten()
            .any(|(_, style)| own(style))
        || cs
            .group_focus
            .as_ref()
            .is_some_and(|group| group.rungs().any(|(_, _, style)| own(style)))
    {
        return None;
    }
    sample
        .vn_background_meshes
        .filter(|meshes| !meshes.is_empty())
}

fn paint_only(sample: &StyleRefinement) -> bool {
    *sample
        == StyleRefinement {
            opacity: sample.opacity,
            vn_transform: sample.vn_transform,
            vn_translate: sample.vn_translate,
            vn_rotate: sample.vn_rotate,
            vn_scale: sample.vn_scale,
            vn_transform_origin: sample.vn_transform_origin,
            ..Default::default()
        }
}

pub(crate) fn begin(window: &Window, now: Instant) {
    CAPTURE.set(false);
    let mut frame = Recording::default();
    if !windows::any_secondary()
        && !window.is_a11y_active()
        && crate::view_transition::active_seq().is_none()
    {
        frame.window = windows::key(window);
        frame.revision = crate::tree_revision();
        frame.scale = window.scale_factor();
        frame.viewport = window.viewport_size();
        frame.now = Some(now);
        tree::moving_nodes(now, &mut frame.moving);
        tree::scroll_nodes(&mut frame.driven);
        CAPTURE.set(!frame.moving.is_empty() || !frame.driven.is_empty());
    }
    FRAME.replace(frame);
}

pub(crate) fn scroller(t: &Tree, id: u32, node: &tree::Node, handle: &gpui::ScrollHandle) {
    if !node
        .computed
        .as_ref()
        .is_some_and(|cs| cs.extras.scrollbar_width == Some(sk_css::ScrollbarWidth::None))
        || node.children.is_empty()
        || node.children.len() > 128
    {
        return;
    }
    // If even one child is clipped out of the recording, scrolling could expose missing ink.
    let simple = node.children.iter().all(|&child| {
        t.node(child).is_some_and(|n| {
            t.name(n.tag) == "div"
                && n.children.is_empty()
                && n.text.is_empty()
                && n.computed.as_ref().is_some_and(|s| {
                    s.before.is_none()
                        && s.after.is_none()
                        && s.extras.sticky != Some(true)
                        && !s.extras.may_defer()
                        && s.base.position != Some(gpui::Position::Absolute)
                        && s.base.vn_clip_path.is_none()
                        && s.base.vn_mask.is_none()
                        && !s.state_may_change_geometry
                        && s.base.vn_transform.is_none()
                        && s.base.vn_translate.is_none()
                        && s.base.vn_scale.is_none()
                        && s.base.vn_rotate.is_none()
                })
        })
    });
    if simple {
        FRAME.with_borrow_mut(|f| {
            f.scroll_children.extend(node.children.iter().copied());
            f.scrollers
                .insert(id, (handle.offset(), node.children.clone()));
        });
        CAPTURE.set(true);
    }
}

pub(crate) fn capture(id: u32, bounds: Bounds<Pixels>, start: usize, window: &Window) {
    if !CAPTURE.get() {
        return;
    }
    FRAME.with_borrow_mut(|f| {
        let animated = f.moving.contains(&id) || f.driven.contains(&id);
        if let Some(now) = f.now.filter(|_| animated) {
            if let Some(meshes) = tree::read_tree(|t| mesh_overlay(t, id, now)) {
                let operations = window.vn_mesh_operations(id, start);
                if operations.len() == meshes.len() {
                    f.meshes.insert(id, operations);
                }
                return;
            }
        }
        if window.vn_paint_position() != start + 1 {
            return;
        }
        if animated {
            let Some(now) = f.now else { return };
            if tree::read_tree(|t| overlay(t, id, now)).is_none() {
                return;
            }
        } else if !f.scroll_children.contains(&id) {
            return;
        }
        f.leaves.insert(
            id,
            Leaf {
                operation: start,
                bounds,
                parent: window.element_transform(),
                alpha: window.vn_element_opacity(),
            },
        );
    });
}

pub(crate) fn pending_scroll(ids: &[u32]) {
    SCROLLED.with_borrow_mut(|v| {
        v.clear();
        v.extend_from_slice(ids);
    });
}

pub(crate) fn scroll_only(value: bool) {
    SCROLL_ONLY.set(value);
}

fn animated(
    frame: &Recording,
    id: u32,
    offset: gpui::Point<Pixels>,
    now: Instant,
) -> Option<VnPaintPatch> {
    let leaf = frame.leaves.get(&id)?;
    let style = tree::read_tree(|t| overlay(t, id, now))?;
    let mut bounds = leaf.bounds;
    bounds.origin += offset;
    let transform = leaf
        .parent
        .compose(style.transform_matrix(bounds, frame.scale));
    let opacity = match style.opacity {
        Some(alpha) => {
            let base = match &style.background {
                Some(fill) => fill.color()?.as_solid()?.a,
                None => 1.,
            };
            Some(base * (leaf.alpha * alpha))
        }
        None => None,
    };
    Some(VnPaintPatch {
        tag: id,
        operation: leaf.operation,
        transform,
        opacity,
        offset,
    })
}

fn patches(
    frame: &Recording,
    window: &Window,
    scroll: &[u32],
) -> Option<(Vec<VnPaintPatch>, Vec<VnMeshPatch>)> {
    if frame.window != windows::key(window)
        || frame.revision != crate::tree_revision()
        || frame.scale != window.scale_factor()
        || frame.viewport != window.viewport_size()
        || windows::any_secondary()
        || crate::observe::watching()
        || crate::anchor::places_boxes(frame.window)
        || crate::view_transition::active_seq().is_some()
    {
        return None;
    }
    let now = Instant::now();
    let mut moving = HashSet::new();
    tree::moving_nodes(now, &mut moving);
    if moving != frame.moving || (!scroll.is_empty() && !moving.is_empty()) {
        return None;
    }
    moving.extend(crate::timeline::take_moved());
    let mut patches = Vec::new();
    let mut meshes = Vec::new();
    for id in scroll {
        let (old, children) = frame.scrollers.get(id)?;
        let offset = crate::render::scroll_handle_of(*id)?.offset() - *old;
        for child in children {
            let leaf = frame.leaves.get(child)?;
            if !leaf.parent.is_unit() {
                return None;
            }
            moving.remove(child);
            patches.push(if frame.driven.contains(child) {
                animated(frame, *child, offset, now)?
            } else {
                VnPaintPatch {
                    tag: *child,
                    operation: leaf.operation,
                    transform: leaf.parent,
                    opacity: None,
                    offset,
                }
            });
        }
    }
    for id in moving {
        if let Some(operations) = frame.meshes.get(&id) {
            let layers = tree::read_tree(|t| mesh_overlay(t, id, now))?;
            if layers.len() != operations.len() {
                return None;
            }
            meshes.extend(
                operations
                    .iter()
                    .zip(layers.iter().rev())
                    .map(|(&operation, layer)| VnMeshPatch {
                        operation,
                        mesh: layer.mesh.clone(),
                    }),
            );
            continue;
        }
        patches.push(animated(frame, id, Default::default(), now)?);
    }
    Some((patches, meshes))
}

pub fn try_replay(window: &mut Window, media_moved: bool) -> bool {
    if !CAPTURE.get()
        || window.vn_is_dirty()
        || crate::resample::holds_replays()
        || crate::live::page_hidden()
        || (media_moved && !SCROLL_ONLY.get())
    {
        return false;
    }
    let _span = sk_runtime::redjs::profiling::span("paint", "Replay retained paint");
    let timer = crate::perf::Span::start();
    let scroll = SCROLLED.take();
    if media_moved && scroll.is_empty() {
        return false;
    }
    FRAME.with_borrow_mut(|frame| {
        let Some((patches, meshes)) = patches(frame, window, &scroll) else {
            return false;
        };
        if !window.vn_replay_paint(&patches, &meshes) {
            return false;
        }
        for patch in patches {
            let leaf = frame.leaves.get_mut(&patch.tag).unwrap();
            leaf.bounds.origin += patch.offset;
            crate::render::record_bounds(patch.tag, leaf.bounds, patch.transform, window);
        }
        for id in scroll {
            let handle = crate::render::scroll_handle_of(id).unwrap();
            frame.scrollers.get_mut(&id).unwrap().0 = handle.offset();
            crate::scroll::note_built(id, &handle);
        }
        crate::perf::note_replay(timer.ms());
        true
    })
}
