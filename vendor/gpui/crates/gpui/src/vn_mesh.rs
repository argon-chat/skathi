//! vue-native fork: CSS `mesh-gradient()`, a grid of coloured points joined by bicubic patches.
//!
//! Every point carries the slope of its position and colour along both grid lines, so neighbouring
//! patches meet with the same value and the same slope. The vertex shader tessellates the patches,
//! the fragment shader evaluates the colour at every pixel.

use crate::{Background, Bounds, ColorSpace, Point, Primitive, Quad, ScaledPixels, Size};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// The value of a colour component the author left out (`none`).
const MISSING: f32 = -1e19;
/// Points closer than this to the patch they are drawn as are not subdivided further.
const TOLERANCE: f32 = 0.25;
const MAX_SUBDIVISIONS: u32 = 48;
/// Subdivided pieces of one mesh, over all of its tiles.
const MAX_PIECES: u64 = 1 << 19;
const MAX_TILES: u64 = 1 << 16;

/// One coordinate of a mesh point: a fraction of the box plus logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct VnMeshLength {
    #[allow(missing_docs)]
    pub fraction: f32,
    #[allow(missing_docs)]
    pub pixels: f32,
}

/// A point of a [`VnMeshGradient`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct VnMeshColorPoint {
    /// Horizontal and vertical place in the box.
    pub position: [VnMeshLength; 2],
    /// Straight colour in the gradient's interpolation space, alpha last.
    pub color: [f32; 4],
}

/// The points of a `mesh-gradient()`, row by row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct VnMeshGradient {
    #[allow(missing_docs)]
    pub columns: u16,
    #[allow(missing_docs)]
    pub rows: u16,
    /// A CSS interpolation space, [`ColorSpace::CssSrgb`] or later.
    pub space: ColorSpace,
    /// 0 shorter, 1 longer, 2 increasing, 3 decreasing.
    pub hue: u32,
    /// The brightest sRGB-encoded channel of any point, 1 within SDR white.
    pub light: f32,
    #[allow(missing_docs)]
    pub points: Vec<VnMeshColorPoint>,
}

/// One `mesh-gradient()` of a background or mask, at its place in the CSS list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct VnMeshLayer {
    #[allow(missing_docs)]
    pub index: u16,
    #[allow(missing_docs)]
    pub mesh: Arc<VnMeshGradient>,
}

/// The `mesh-gradient()` layers of one property.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
pub struct VnMeshLayers(pub Option<Arc<Vec<VnMeshLayer>>>);

impl std::ops::Deref for VnMeshLayers {
    type Target = [VnMeshLayer];

    fn deref(&self) -> &[VnMeshLayer] {
        self.0.as_deref().map_or(&[], Vec::as_slice)
    }
}

impl From<Vec<VnMeshLayer>> for VnMeshLayers {
    fn from(layers: Vec<VnMeshLayer>) -> Self {
        Self((!layers.is_empty()).then(|| Arc::new(layers)))
    }
}

impl VnMeshLayers {
    pub(crate) fn vn_clip_light(&mut self, limit: f32) {
        if !limit.is_nan() && self.iter().any(|layer| layer.mesh.light > limit.max(1.)) {
            for layer in self.0.as_mut().map(Arc::make_mut).into_iter().flatten() {
                clip_light(&mut Arc::make_mut(&mut layer.mesh).light, limit);
            }
        }
    }

    /// The layers `t` of the way to `to`, when both hold the same grids at the same places.
    pub fn vn_lerp(&self, to: &Self, t: f32) -> Option<Self> {
        if self.len() != to.len() {
            return None;
        }
        self.iter()
            .zip(to.iter())
            .map(|(a, b)| {
                Some(VnMeshLayer {
                    index: b.index,
                    mesh: Arc::new(a.mesh.vn_lerp(&b.mesh, t)?),
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(Self::from)
    }

    /// Scales the logical pixels of the positions.
    pub fn vn_scale_pixels(&mut self, by: f32) {
        for layer in self.0.as_mut().map(Arc::make_mut).into_iter().flatten() {
            let positioned = |p: &VnMeshColorPoint| p.position.iter().any(|at| at.pixels != 0.);
            if !layer.mesh.points.iter().any(positioned) {
                continue;
            }
            for point in &mut Arc::make_mut(&mut layer.mesh).points {
                for at in &mut point.position {
                    at.pixels *= by;
                }
            }
        }
    }

    /// The mesh `background` stands for, if it is one of these.
    pub fn of(&self, background: &Background) -> Option<&Arc<VnMeshGradient>> {
        self.get(background.vn_mesh_slot()?)
            .map(|layer| &layer.mesh)
    }
}

/// A grid point as the shaders read it: its value and its slopes along the row (`du`) and the
/// column (`dv`), in device pixels from the box's corner. Colours are premultiplied, but for a hue.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
#[allow(missing_docs)]
pub struct VnMeshPoint {
    pub color: [f32; 4],
    pub color_du: [f32; 4],
    pub color_dv: [f32; 4],
    pub position: [f32; 2],
    pub du: [f32; 2],
    pub dv: [f32; 2],
    pub pad: [f32; 2],
}

/// The record of one painted mesh. `quad` gives it its shape, mask and transform.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
#[allow(missing_docs)]
pub struct VnMesh {
    pub quad: Quad,
    /// The first of its points in the renderer's point buffer.
    pub point_start: u32,
    pub columns: u32,
    pub rows: u32,
    /// Pieces along each side of a patch.
    pub subdivisions: u32,
    /// Bits 0-3: the left, top, right and bottom rim lies inside the box; bit 4: tiled.
    pub flags: u32,
    pub color_space: u32,
    pub light: f32,
    pub tile_columns: u32,
    /// The first tile's corner.
    pub origin: Point<ScaledPixels>,
    /// The size of a tile.
    pub size: Size<ScaledPixels>,
}

const TILED: u32 = 16;

/// A mesh and its points, resolved against the box it fills.
#[derive(Clone, Debug)]
#[allow(missing_docs)]
pub struct VnPaintedMesh {
    pub mesh: VnMesh,
    pub points: Arc<[VnMeshPoint]>,
    pub tiles: u32,
    /// The hitbox tag of the element that painted it.
    pub owner: u32,
    pub opacity: f32,
}

impl From<VnPaintedMesh> for Primitive {
    fn from(mesh: VnPaintedMesh) -> Self {
        Primitive::VnMesh(Box::new(mesh))
    }
}

/// One instanced draw of the mesh pipeline.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct VnMeshDraw {
    pub vertices: u32,
    /// The mesh in the high half; its tiles count up in the low one.
    pub first_instance: u32,
    pub instances: u32,
}

impl VnPaintedMesh {
    /// Meshes one buffer can hold: a draw names its mesh in 16 bits.
    pub const MAX_IN_BUFFER: usize = 1 << 16;

    /// The mesh's draw when its record is the buffer's `index`th.
    pub fn draw(&self, index: usize) -> VnMeshDraw {
        let m = &self.mesh;
        VnMeshDraw {
            vertices: (m.columns - 1) * (m.rows - 1) * m.subdivisions * m.subdivisions * 6,
            first_instance: (index as u32) << 16,
            instances: self.tiles,
        }
    }

    /// Adds the mesh to the buffers a renderer uploads.
    pub fn append_to(&self, meshes: &mut Vec<VnMesh>, points: &mut Vec<VnMeshPoint>) {
        meshes.push(VnMesh {
            point_start: points.len() as u32,
            ..self.mesh
        });
        points.extend_from_slice(&self.points);
    }

    /// `mesh` filling `quad`, whose background holds the tiling. `None` when nothing of it shows.
    pub(crate) fn new(
        gradient: &VnMeshGradient,
        quad: Quad,
        scale: f32,
        opacity: f32,
    ) -> Option<Self> {
        let (columns, rows) = (gradient.columns as usize, gradient.rows as usize);
        if columns < 2 || rows < 2 || gradient.points.len() != columns * rows || opacity <= 0. {
            return None;
        }
        let tile = quad.background.vn_tile(quad.bounds);
        let size = tile
            .as_ref()
            .map_or(quad.bounds.size, |tile| tile.bounds.size);
        if size.width.0 <= 0. || size.height.0 <= 0. {
            return None;
        }
        // Outside the mask nothing shows, so a tile lattice need not go there.
        let shown = if quad.transformation.is_unit() {
            quad.bounds.intersect(&quad.content_mask.bounds)
        } else {
            quad.bounds
        };
        let (origin, tiles) = match &tile {
            None => (quad.bounds.origin, [1, 1]),
            Some(tile) => {
                let axis = |origin: f32, size: f32, from: f32, to: f32, repeat: bool| {
                    if !repeat {
                        return (origin, u64::from(origin < to && origin + size > from));
                    }
                    let first = ((from - origin) / size).floor();
                    let last = ((to - origin) / size).ceil();
                    (origin + first * size, (last - first).max(0.) as u64)
                };
                let (x, across) = axis(
                    tile.bounds.origin.x.0,
                    size.width.0,
                    shown.left().0,
                    shown.right().0,
                    tile.repeat.0,
                );
                let (y, down) = axis(
                    tile.bounds.origin.y.0,
                    size.height.0,
                    shown.top().0,
                    shown.bottom().0,
                    tile.repeat.1,
                );
                (Point::new(ScaledPixels(x), ScaledPixels(y)), [across, down])
            }
        };
        let count = tiles[0].saturating_mul(tiles[1]);
        if count == 0 {
            return None;
        }
        let cells = ((columns - 1) * (rows - 1)) as u64;
        if count > MAX_TILES || count * cells > MAX_PIECES {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                log::warn!(
                    "a `mesh-gradient()` is not painted: its `background-size` makes {count} \
                     tiles of the box. Give it a larger size, or `no-repeat`"
                );
            });
            return None;
        }

        let points = resolve_points(gradient, size, scale, opacity);
        let side = |mut at: Box<dyn Iterator<Item = usize>>, axis: usize, edge: f32| {
            !at.all(|i| points[i].position[axis] == edge)
        };
        let last = columns * (rows - 1);
        let rims = [
            side(Box::new((0..rows).map(|r| r * columns)), 0, 0.),
            side(Box::new(0..columns), 1, 0.),
            side(
                Box::new((0..rows).map(|r| r * columns + columns - 1)),
                0,
                size.width.0,
            ),
            side(Box::new(last..last + columns), 1, size.height.0),
        ];
        let flags = rims
            .iter()
            .enumerate()
            .fold(if tile.is_some() { TILED } else { 0 }, |flags, (i, on)| {
                flags | u32::from(*on) << i
            });
        let most = ((MAX_PIECES / (count * cells)) as f32).sqrt() as u32;
        Some(Self {
            mesh: VnMesh {
                quad,
                point_start: 0,
                columns: columns as u32,
                rows: rows as u32,
                subdivisions: subdivisions(&points, columns, rows)
                    .min(MAX_SUBDIVISIONS)
                    .min(most)
                    .max(1),
                flags,
                color_space: gradient.space as u32,
                light: gradient.light,
                tile_columns: tiles[0] as u32,
                origin,
                size,
            },
            points: points.into(),
            tiles: count as u32,
            owner: 0,
            opacity,
        })
    }

    pub(crate) fn vn_clip_light(&mut self, limit: f32) {
        clip_light(&mut self.mesh.light, limit);
    }
}

fn clip_light(light: &mut f32, limit: f32) {
    if *light > 1. && !limit.is_nan() {
        *light = light.min(limit.max(1.));
    }
}

/// The slope at a point between its neighbours: their mean, held back so the curve through the
/// three neither overshoots nor turns between two of them.
fn slope(before: f32, after: f32) -> f32 {
    if before * after <= 0. {
        return 0.;
    }
    let limit = 3. * before.abs().min(after.abs());
    ((before + after) * 0.5).clamp(-limit, limit)
}

fn end_slope(step: f32, next: f32) -> f32 {
    let m = (3. * step - next) * 0.5;
    if m * step <= 0. {
        0.
    } else {
        m.clamp(-3. * step.abs(), 3. * step.abs())
    }
}

/// The slopes along one grid line of `count` values.
fn slopes(count: usize, value: impl Fn(usize) -> f32, mut set: impl FnMut(usize, f32)) {
    let step = |i: usize| value(i + 1) - value(i);
    if count == 2 {
        set(0, step(0));
        set(1, step(0));
        return;
    }
    let last = count - 1;
    for i in 1..last {
        set(i, slope(step(i - 1), step(i)));
    }
    set(0, end_slope(step(0), slope(step(0), step(1))));
    set(
        last,
        end_slope(step(last - 1), slope(step(last - 2), step(last - 1))),
    );
}

fn resolve_points(
    gradient: &VnMeshGradient,
    size: Size<ScaledPixels>,
    scale: f32,
    opacity: f32,
) -> Vec<VnMeshPoint> {
    let (columns, rows) = (gradient.columns as usize, gradient.rows as usize);
    let polar = gradient.space as u32 >= ColorSpace::Oklch as u32;
    let mut points: Vec<VnMeshPoint> = gradient
        .points
        .iter()
        .map(|point| {
            let [x, y] = point.position;
            VnMeshPoint {
                position: [
                    x.fraction * size.width.0 + x.pixels * scale,
                    y.fraction * size.height.0 + y.pixels * scale,
                ],
                color: point.color,
                ..Default::default()
            }
        })
        .collect();
    fill_missing(&mut points, columns);
    if polar {
        for i in 1..points.len() {
            let from = points[if i < columns { i - 1 } else { i - columns }].color[2];
            points[i].color[2] = from + hue_step(points[i].color[2] - from, gradient.hue);
        }
    }
    for point in &mut points {
        let alpha = point.color[3].clamp(0., 1.) * opacity;
        for value in &mut point.color[..if polar { 2 } else { 3 }] {
            *value *= alpha;
        }
        point.color[3] = alpha;
    }

    let source = points.clone();
    for row in 0..rows {
        let at = |i| row * columns + i;
        for k in 0..4 {
            slopes(
                columns,
                |i| source[at(i)].color[k],
                |i, m| points[at(i)].color_du[k] = m,
            );
        }
        for k in 0..2 {
            slopes(
                columns,
                |i| source[at(i)].position[k],
                |i, m| points[at(i)].du[k] = m,
            );
        }
    }
    for column in 0..columns {
        let at = |i| i * columns + column;
        for k in 0..4 {
            slopes(
                rows,
                |i| source[at(i)].color[k],
                |i, m| points[at(i)].color_dv[k] = m,
            );
        }
        for k in 0..2 {
            slopes(
                rows,
                |i| source[at(i)].position[k],
                |i, m| points[at(i)].dv[k] = m,
            );
        }
    }
    points
}

/// The way round from one hue to the next, `delta` degrees away, by CSS's four methods.
fn hue_step(delta: f32, method: u32) -> f32 {
    let delta = delta.rem_euclid(360.);
    match method {
        1 if delta > 0. && delta < 180. => delta - 360.,
        1 | 2 => delta,
        3 if delta > 0. => delta - 360.,
        3 => delta,
        _ if delta > 180. => delta - 360.,
        _ => delta,
    }
}

/// Gives every missing component the value of the nearest point that has it.
fn fill_missing(points: &mut [VnMeshPoint], columns: usize) {
    for k in 0..4 {
        if points.iter().all(|point| point.color[k] > MISSING) {
            continue;
        }
        let given: Vec<(usize, f32)> = points
            .iter()
            .enumerate()
            .filter(|(_, point)| point.color[k] > MISSING)
            .map(|(i, point)| (i, point.color[k]))
            .collect();
        for (i, point) in points.iter_mut().enumerate() {
            if point.color[k] > MISSING {
                continue;
            }
            let distance = |j: usize| {
                (i % columns).abs_diff(j % columns) + (i / columns).abs_diff(j / columns)
            };
            point.color[k] = given
                .iter()
                .min_by_key(|(j, _)| distance(*j))
                .map_or(0., |(_, value)| *value);
        }
    }
}

/// How finely each patch is cut for its flat pieces to stay within [`TOLERANCE`] of it.
fn subdivisions(points: &[VnMeshPoint], columns: usize, rows: usize) -> u32 {
    // The second derivative of a Hermite curve is linear, so its ends bound it.
    let bend = |a: [f32; 2], b: [f32; 2], ma: [f32; 2], mb: [f32; 2]| {
        let at = |s: f32, m: [f32; 2], n: [f32; 2]| {
            let v = [0, 1].map(|k| s * 6. * (b[k] - a[k]) - s * (4. * m[k] + 2. * n[k]));
            v[0].hypot(v[1])
        };
        at(1., ma, mb).max(at(-1., mb, ma))
    };
    let mut most = 0f32;
    for row in 0..rows - 1 {
        for column in 0..columns - 1 {
            let i = row * columns + column;
            let [a, b, c, d] = [i, i + 1, i + columns, i + columns + 1].map(|i| &points[i]);
            let across = bend(a.position, b.position, a.du, b.du)
                .max(bend(c.position, d.position, c.du, d.du));
            let down = bend(a.position, c.position, a.dv, c.dv)
                .max(bend(b.position, d.position, b.dv, d.dv));
            let twist = [0, 1]
                .map(|k| a.position[k] - b.position[k] - c.position[k] + d.position[k])
                .map(|v| v * 2.25);
            let twist = twist[0].hypot(twist[1]);
            most = most.max((across + down) / 8. + twist / 4.);
        }
    }
    // Rounding of an even grid's coordinates is no bend.
    ((most / TOLERANCE - 0.05).max(0.)).sqrt().ceil() as u32
}

impl VnMeshGradient {
    /// The gradient `t` of the way to `to`, when both have the same grid and space.
    pub fn vn_lerp(&self, to: &Self, t: f32) -> Option<Self> {
        if (self.columns, self.rows, self.space) != (to.columns, to.rows, to.space) {
            return None;
        }
        let polar = self.space as u32 >= ColorSpace::Oklch as u32;
        let mix = |a: f32, b: f32| a + (b - a) * t;
        let points = self
            .points
            .iter()
            .zip(&to.points)
            .map(|(a, b)| {
                let borrow = |x: f32, y: f32| if x > MISSING { x } else { y };
                let from: [f32; 4] = std::array::from_fn(|k| borrow(a.color[k], b.color[k]));
                let into: [f32; 4] = std::array::from_fn(|k| borrow(b.color[k], a.color[k]));
                let alpha = mix(from[3], into[3]);
                let color = std::array::from_fn(|k| {
                    if from[k] <= MISSING {
                        return from[k];
                    }
                    match k {
                        3 => alpha.clamp(0., 1.),
                        2 if polar => from[2] + hue_step(into[2] - from[2], 0) * t,
                        _ if from[3] <= MISSING || alpha <= 0. => mix(from[k], into[k]),
                        _ => mix(from[k] * from[3], into[k] * into[3]) / alpha,
                    }
                });
                VnMeshColorPoint {
                    position: std::array::from_fn(|k| VnMeshLength {
                        fraction: mix(a.position[k].fraction, b.position[k].fraction),
                        pixels: mix(a.position[k].pixels, b.position[k].pixels),
                    }),
                    color,
                }
            })
            .collect();
        Some(Self {
            columns: self.columns,
            rows: self.rows,
            space: self.space,
            hue: to.hue,
            light: self.light.max(to.light),
            points,
        })
    }
}

/// Where a tiled background puts its first tile, in device pixels.
pub(crate) struct VnTile {
    pub(crate) bounds: Bounds<ScaledPixels>,
    pub(crate) repeat: (bool, bool),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{point, size};

    fn grid(columns: u16, rows: u16, color: impl Fn(usize) -> [f32; 4]) -> VnMeshGradient {
        let even = |i: usize, n: u16| VnMeshLength {
            fraction: i as f32 / (n - 1) as f32,
            pixels: 0.,
        };
        VnMeshGradient {
            columns,
            rows,
            space: ColorSpace::CssOklab,
            hue: 0,
            light: 1.,
            points: (0..columns as usize * rows as usize)
                .map(|i| VnMeshColorPoint {
                    position: [
                        even(i % columns as usize, columns),
                        even(i / columns as usize, rows),
                    ],
                    color: color(i),
                })
                .collect(),
        }
    }

    fn painted(gradient: &VnMeshGradient, background: Background) -> Option<VnPaintedMesh> {
        let bounds = Bounds::new(
            point(ScaledPixels(10.), ScaledPixels(20.)),
            size(ScaledPixels(300.), ScaledPixels(200.)),
        );
        let quad = Quad {
            bounds,
            content_mask: crate::ContentMask::rect(bounds),
            background,
            ..Default::default()
        };
        VnPaintedMesh::new(gradient, quad, 2., 1.)
    }

    #[test]
    fn an_even_grid_is_not_subdivided_and_a_moved_point_is() {
        let mut mesh = grid(4, 3, |i| [i as f32 / 12., 0., 0., 1.]);
        let even = painted(&mesh, Background::vn_mesh(0)).unwrap();
        assert_eq!((even.mesh.subdivisions, even.mesh.flags), (1, 0));
        mesh.points[5].position[0].fraction += 0.2;
        let moved = painted(&mesh, Background::vn_mesh(0)).unwrap();
        assert!(moved.mesh.subdivisions > 4);
        assert_eq!(moved.mesh.flags, 0);
        mesh.points[4].position[0].pixels = 3.;
        assert_eq!(
            painted(&mesh, Background::vn_mesh(0)).unwrap().mesh.flags,
            1
        );
    }

    #[test]
    fn curves_stay_between_their_points() {
        let values = [0., 0.9, 1., 1., 0.2, 0.8];
        let mut m = [0.; 6];
        slopes(6, |i| values[i], |i, v| m[i] = v);
        for i in 0..5 {
            let (lo, hi) = (values[i].min(values[i + 1]), values[i].max(values[i + 1]));
            for step in 0..=50 {
                let t = step as f32 / 50.;
                let (t2, t3) = (t * t, t * t * t);
                let rise = 3. * t2 - 2. * t3;
                let v = values[i] * (1. - rise)
                    + values[i + 1] * rise
                    + m[i] * (t3 - 2. * t2 + t)
                    + m[i + 1] * (t3 - t2);
                assert!((lo - 1e-5..=hi + 1e-5).contains(&v), "{i} {t} {v}");
            }
        }
    }

    #[test]
    fn tiles_cover_the_box_and_too_many_paint_nothing() {
        let mesh = grid(2, 2, |_| [0.5, 0., 0., 1.]);
        let tiled = |size: (f32, f32), offset: (f32, f32), repeat| {
            Background::vn_mesh(0)
                .tiled(size, (false, false), offset, (false, false), repeat)
                .scale_lengths(2.)
                .positioned_in([0., 0.], [300., 200.])
        };
        // 40x25 CSS pixels at scale 2, the first one half a tile in.
        let mesh_of = |b| painted(&mesh, b);
        let all = mesh_of(tiled((40., 25.), (20., 0.), (true, true))).unwrap();
        assert_eq!(
            all.mesh.origin,
            point(ScaledPixels(-30.), ScaledPixels(20.))
        );
        assert_eq!((all.tiles, all.mesh.tile_columns), (5 * 4, 5));
        let one = mesh_of(tiled((40., 25.), (20., 0.), (false, false))).unwrap();
        assert_eq!((one.tiles, one.mesh.origin.x), (1, ScaledPixels(50.)));
        assert!(mesh_of(tiled((40., 25.), (200., 0.), (false, false))).is_none());
        assert!(mesh_of(tiled((0.1, 0.1), (0., 0.), (true, true))).is_none());
    }

    #[test]
    fn hues_take_the_short_way_and_missing_components_are_borrowed() {
        let mut mesh = grid(3, 2, |i| {
            [0.6, 0.1, [350., 20., 90., -1e20, 10., 80.][i], 1.]
        });
        mesh.space = ColorSpace::Oklch;
        let points = painted(&mesh, Background::vn_mesh(0)).unwrap().points;
        let hues: Vec<f32> = points.iter().map(|p| p.color[2]).collect();
        assert_eq!(hues, [350., 380., 450., 350., 370., 440.]);
    }

    #[test]
    fn a_fade_from_transparent_keeps_the_colour() {
        let from = grid(2, 2, |_| [0.2, 0.3, 0.1, 0.]);
        let to = grid(2, 2, |_| [0.8, 0.1, 0.2, 1.]);
        let half = from.vn_lerp(&to, 0.5).unwrap();
        assert_eq!(half.points[0].color, [0.8, 0.1, 0.2, 0.5]);
        assert!(from.vn_lerp(&grid(3, 2, |_| [0.; 4]), 0.5).is_none());
    }
}
