use gpui::{
    px, AbsoluteLength, DefiniteLength, GridTrackSize, Length, StyleRefinement, TransformLength,
};

pub(crate) fn factor(id: u32) -> f32 {
    crate::tree::read_tree(|tree| tree.node(id)?.computed.as_ref()?.effective_zoom).unwrap_or(1.)
}

fn absolute(v: &mut AbsoluteLength, z: f32) {
    match v {
        AbsoluteLength::Pixels(p) => *p *= z,
        AbsoluteLength::Rems(r) => r.0 *= z,
    }
}

fn definite(v: &mut DefiniteLength, z: f32) {
    match v {
        DefiniteLength::Absolute(a) => absolute(a, z),
        DefiniteLength::Calc { pixels, .. } => *pixels *= z,
        DefiniteLength::Fraction(_) => {}
    }
}

fn length(v: &mut Length, z: f32) {
    match v {
        Length::Definite(d) => definite(d, z),
        Length::VnCalcSize(s) => definite(&mut s.offset, z),
        Length::Auto => {}
    }
}

fn transform_lengths(pair: &mut (TransformLength, TransformLength), z: f32) {
    for v in [&mut pair.0, &mut pair.1] {
        if let TransformLength::Pixels(p) | TransformLength::Calc { pixels: p, .. } = v {
            *p *= z;
        }
    }
}

pub(crate) fn apply(s: &mut StyleRefinement, cs: &sk_css::ComputedStates) {
    let z = cs.effective_zoom.unwrap_or(1.);
    if cs.extras.zoom.is_some_and(|zoom| zoom != 1.) && s.text.font_size.is_none() {
        s.text.font_size = Some(px(cs.font_size).into());
    }
    scale(s, z);
}

pub(crate) fn state(style: &StyleRefinement, zoom: Option<f32>) -> StyleRefinement {
    let mut result = style.clone();
    if let Some(z) = zoom {
        scale(&mut result, z)
    }
    result
}

fn scale(s: &mut StyleRefinement, z: f32) {
    if z == 1. {
        return;
    }
    for size in [&mut s.size, &mut s.min_size, &mut s.max_size] {
        for v in [&mut size.width, &mut size.height].into_iter().flatten() {
            length(v, z);
        }
    }
    for edges in [&mut s.inset, &mut s.margin] {
        for v in [
            &mut edges.left,
            &mut edges.top,
            &mut edges.right,
            &mut edges.bottom,
        ]
        .into_iter()
        .flatten()
        {
            length(v, z);
        }
    }
    if let Some(basis) = &mut s.flex_basis {
        length(basis, z);
    }
    let p = &mut s.padding;
    for v in [
        &mut p.left,
        &mut p.top,
        &mut p.right,
        &mut p.bottom,
        &mut s.gap.width,
        &mut s.gap.height,
        &mut s.text.line_height,
    ]
    .into_iter()
    .flatten()
    {
        definite(v, z);
    }
    let b = &mut s.border_widths;
    let r = &mut s.corner_radii;
    for v in [
        &mut b.left,
        &mut b.top,
        &mut b.right,
        &mut b.bottom,
        &mut r.top_left,
        &mut r.top_right,
        &mut r.bottom_left,
        &mut r.bottom_right,
        &mut s.text.font_size,
        &mut s.scrollbar_width,
    ]
    .into_iter()
    .flatten()
    {
        absolute(v, z);
    }
    let radii = &mut s.vn_corner_radii;
    for v in [
        &mut radii.top_left,
        &mut radii.top_right,
        &mut radii.bottom_left,
        &mut radii.bottom_right,
    ]
    .into_iter()
    .flatten()
    .flatten()
    {
        definite(&mut v.x, z);
        definite(&mut v.y, z);
    }
    for tracks in [
        &mut s.vn_grid_cols,
        &mut s.vn_grid_rows,
        &mut s.vn_grid_auto_cols,
        &mut s.vn_grid_auto_rows,
    ]
    .into_iter()
    .flatten()
    {
        for track in tracks {
            for axis in [&mut track.min, &mut track.max] {
                if let GridTrackSize::Px(p) = axis {
                    *p *= z;
                }
            }
        }
    }
    for spec in [&mut s.vn_transform, &mut s.vn_translate, &mut s.vn_rotate]
        .into_iter()
        .flatten()
    {
        transform_lengths(&mut spec.origin, z);
        transform_lengths(&mut spec.translate, z);
        if let Some(basis) = &mut spec.translation_basis {
            for row in basis {
                row[0] *= z;
            }
        }
    }
    if let Some(origin) = &mut s.vn_transform_origin {
        transform_lengths(origin, z);
    }
    for meshes in [&mut s.vn_background_meshes, &mut s.vn_mask_meshes]
        .into_iter()
        .flatten()
    {
        meshes.vn_scale_pixels(z);
    }
    if let Some(o) = &mut s.vn_outline {
        o.width *= z;
        o.offset *= z;
    }
    for v in [&mut s.text.letter_spacing, &mut s.text.word_spacing]
        .into_iter()
        .flatten()
    {
        *v *= z;
    }
    for function in [&mut s.vn_filter, &mut s.vn_backdrop_filter]
        .into_iter()
        .flatten()
        .flatten()
    {
        match function {
            gpui::VnFilterFunction::Blur(radius) => *radius *= z,
            gpui::VnFilterFunction::DropShadow(shadow) => {
                shadow.offset.x *= z;
                shadow.offset.y *= z;
                shadow.blur *= z;
            }
            _ => {}
        }
    }
    if let Some(line) = &mut s.text.underline {
        line.thickness *= z;
        line.offset *= z;
    }
    if let Some(line) = &mut s.text.strikethrough {
        line.thickness *= z;
    }
    for shadow in s.box_shadow.iter_mut().flatten() {
        shadow.offset.x *= z;
        shadow.offset.y *= z;
        shadow.blur_radius *= z;
        shadow.spread_radius *= z;
    }
    for shadow in s.text.text_shadow.iter_mut().flatten() {
        shadow.offset.x *= z;
        shadow.offset.y *= z;
        shadow.blur_radius *= z;
    }
}

#[test]
fn active_padding_uses_the_same_zoom_as_base_padding() {
    let mut active = StyleRefinement::default();
    active.padding.left = Some(px(16.).into());
    let pressed = state(&active, Some(2.));
    assert_eq!(pressed.padding.left, Some(px(32.).into()));
    assert_eq!(pressed.text.font_size, None);
}
