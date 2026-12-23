use crate::{
    Background, Bounds, ColorSpace, ContentMask, Corners, Edges, Hsla, Quad, ScaledPixels, Scene,
    TransformationMatrix, VnMeshColorPoint, VnMeshGradient, VnMeshLength, VnMeshPoint,
    VnPaintedMesh, point, radians, rgb, size,
};
use anyhow::Result;

const PALETTE: [[f32; 4]; 9] = [
    [0.05, 0.65, 0.91, 1.],
    [0.39, 0.4, 0.95, 1.],
    [0.66, 0.33, 0.97, 1.],
    [0.13, 0.83, 0.93, 1.],
    [0.96, 0.45, 0.71, 1.],
    [0.98, 0.44, 0.52, 1.],
    [0.2, 0.83, 0.6, 1.],
    [0.98, 0.8, 0.08, 1.],
    [0.98, 0.45, 0.09, 1.],
];

pub fn gradient(columns: u16, rows: u16, space: ColorSpace) -> VnMeshGradient {
    let even = |i: u16, n: u16| VnMeshLength {
        fraction: f32::from(i) / f32::from(n - 1),
        pixels: 0.,
    };
    VnMeshGradient {
        columns,
        rows,
        space,
        hue: 0,
        light: 1.,
        points: (0..columns * rows)
            .map(|i| VnMeshColorPoint {
                position: [even(i % columns, columns), even(i / columns, rows)],
                color: PALETTE[i as usize % PALETTE.len()],
            })
            .collect(),
    }
}

pub fn quad(x: f32, y: f32, width: f32, height: f32) -> Quad {
    let bounds = Bounds::new(
        point(ScaledPixels(x), ScaledPixels(y)),
        size(ScaledPixels(width), ScaledPixels(height)),
    );
    Quad {
        bounds,
        content_mask: ContentMask::rect(bounds.dilate(ScaledPixels(40.))),
        background: Background::vn_mesh(0),
        ..Default::default()
    }
}

pub fn painted(gradient: &VnMeshGradient, quad: Quad) -> VnPaintedMesh {
    VnPaintedMesh::new(gradient, quad, 1., 1.).expect("the fixture's meshes show")
}

fn cell(column: usize, row: usize) -> Quad {
    quad(
        column as f32 * 400. + 50.,
        row as f32 * 400. + 50.,
        300.,
        300.,
    )
}

fn even() -> VnPaintedMesh {
    painted(&gradient(3, 3, ColorSpace::CssSrgb), cell(0, 0))
}

fn moved() -> VnMeshGradient {
    let mut mesh = gradient(3, 3, ColorSpace::CssSrgb);
    mesh.points[4].position = [0.7, 0.35].map(|fraction| VnMeshLength {
        fraction,
        pixels: 0.,
    });
    mesh
}

/// Twelve meshes of 300 px, 400 px apart.
pub fn meshes() -> Scene {
    let mut scene = Scene::default();
    scene.insert_primitive(even());
    scene.insert_primitive(painted(&moved(), cell(1, 0)));

    let mut translucent = moved();
    for (i, alpha) in [(0, 0.), (4, 0.4), (8, 0.7)] {
        translucent.points[i].color[3] = alpha;
    }
    scene.insert_primitive(painted(&translucent, cell(2, 0)));

    let mut tiled = cell(3, 0);
    tiled.background = Background::vn_mesh(0).tiled(
        (75., 100.),
        (false, false),
        (0., 0.),
        (false, false),
        (true, true),
    );
    scene.insert_primitive(painted(&moved(), tiled));

    let mut rotated = cell(0, 1);
    let center = point(ScaledPixels(200.), ScaledPixels(600.));
    rotated.transformation = TransformationMatrix::unit()
        .translate(center)
        .rotate(radians(0.2))
        .translate(point(-center.x, -center.y));
    scene.insert_primitive(painted(&moved(), rotated));

    let mut rounded = cell(1, 1);
    rounded.corner_radii = Corners::all(ScaledPixels(60.));
    scene.insert_primitive(painted(&moved(), rounded));

    // Its rim lies inside the box.
    let mut inset = moved();
    for point in &mut inset.points {
        for at in &mut point.position {
            at.fraction = 0.1 + at.fraction * 0.8;
        }
    }
    inset.points[1].position[1].fraction = 0.3;
    scene.insert_primitive(painted(&inset, cell(2, 1)));

    let mut folded = gradient(3, 3, ColorSpace::CssSrgb);
    folded.points[4].position[0].fraction = 1.3;
    scene.insert_primitive(painted(&folded, cell(3, 1)));

    let mut hues = gradient(4, 2, ColorSpace::Oklch);
    for (i, point) in hues.points.iter_mut().enumerate() {
        point.color = [0.7, 0.14, i as f32 * 97. % 360., 1.];
    }
    scene.insert_primitive(painted(&hues, cell(0, 2)));

    let mut lab = gradient(5, 5, ColorSpace::CssOklab);
    for (i, point) in lab.points.iter_mut().enumerate() {
        let angle = i as f32 * 1.7;
        point.color = [0.65, 0.05 * angle.cos(), 0.05 * angle.sin(), 1.];
    }
    scene.insert_primitive(painted(&lab, cell(1, 2)));

    let mut ring = cell(2, 2);
    ring.background = ring.background.ring();
    ring.border_widths = Edges::all(ScaledPixels(30.));
    ring.border_color = Hsla::transparent_black();
    scene.insert_primitive(painted(&moved(), ring));

    scene.insert_primitive(Quad {
        background: rgb(0x336699).into(),
        ..cell(3, 2)
    });
    let mut masked = cell(3, 2);
    masked.content_mask = ContentMask {
        bounds: masked.bounds.dilate(ScaledPixels(-20.)),
        corner_radii: Corners::all(ScaledPixels(40.)),
        ..Default::default()
    };
    scene.insert_primitive(painted(&moved(), masked));

    scene.finish();
    scene
}

/// The premultiplied colour of the even mesh `at` its box, as the shader evaluates it.
fn color_at(mesh: &VnPaintedMesh, at: [f32; 2]) -> [f32; 4] {
    let hermite = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        let rise = 3. * t2 - 2. * t3;
        [1. - rise, rise, t3 - 2. * t2 + t, t3 - t2]
    };
    let grid = [mesh.mesh.columns as usize - 1, mesh.mesh.rows as usize - 1];
    let cell = [0, 1].map(|k| ((at[k] * grid[k] as f32) as usize).min(grid[k] - 1));
    let [u, v] = [0, 1].map(|k| hermite(at[k] * grid[k] as f32 - cell[k] as f32));
    let start = cell[1] * (grid[0] + 1) + cell[0];
    let points: [&VnMeshPoint; 4] =
        [0, 1, grid[0] + 1, grid[0] + 2].map(|i| &mesh.points[start + i]);
    std::array::from_fn(|k| {
        let row = |a: &VnMeshPoint, b: &VnMeshPoint| {
            u[0] * a.color[k] + u[1] * b.color[k] + u[2] * a.color_du[k] + u[3] * b.color_du[k]
        };
        v[0] * row(points[0], points[1])
            + v[1] * row(points[2], points[3])
            + v[2] * (u[0] * points[0].color_dv[k] + u[1] * points[1].color_dv[k])
            + v[3] * (u[0] * points[2].color_dv[k] + u[1] * points[3].color_dv[k])
    })
}

pub(super) fn check(label: &str, width: u32, rgba: &[u8]) -> Result<()> {
    let pixel = |x: u32, y: u32| {
        let offset = ((y * width + x) * 4) as usize;
        <[u8; 4]>::try_from(&rgba[offset..offset + 4]).unwrap()
    };
    // Dithering shifts a colour by up to 2/255 and its alpha by up to 3/255.
    let close = |x: u32, y: u32, expected: [f32; 4], what: &str| {
        let actual = pixel(x, y);
        anyhow::ensure!(
            (0..3).all(|k| (f32::from(actual[k]) - expected[k] * 255.).abs() <= 6.),
            "{label}: {what} at ({x}, {y}) expected {expected:?}, got {actual:?}"
        );
        Ok(())
    };
    let mesh = even();
    for y in (0..300).step_by(7) {
        for x in (0..300).step_by(7) {
            let at = [(x as f32 + 0.5) / 300., (y as f32 + 0.5) / 300.];
            close(50 + x, 50 + y, color_at(&mesh, at), "even mesh")?;
        }
    }
    close(450 + 210, 50 + 105, PALETTE[4], "moved point")?;
    for (x, y) in [(450, 51), (450 + 298, 348)] {
        let corner = PALETTE[if y < 100 { 0 } else { 8 }];
        close(x, y, corner, "corner of the box")?;
    }
    for (x, y) in [(5, 5), (40, 60), (70, 95)] {
        for (dx, dy) in [(75, 0), (225, 200)] {
            let (a, b) = (pixel(1250 + x, 50 + y), pixel(1250 + x + dx, 50 + y + dy));
            anyhow::ensure!(
                (0..3).all(|k| a[k].abs_diff(b[k]) <= 11),
                "{label}: tiles differ at ({x}, {y}): {a:?} vs {b:?}"
            );
        }
    }
    for (x, y, what) in [
        (49, 200, "left of the box"),
        (450 + 3, 450 + 3, "outside a rounded corner"),
        (850 + 10, 450 + 150, "outside the rim"),
        (850 + 150, 850 + 150, "inside the ring"),
    ] {
        anyhow::ensure!(
            pixel(x, y)[..3] == [0; 3],
            "{label}: {what} is painted: {:?}",
            pixel(x, y)
        );
    }
    let covered = pixel(1250 + 10, 850 + 150);
    anyhow::ensure!(
        covered == [0x33, 0x66, 0x99, 255],
        "{label}: the content mask does not cut the mesh: {covered:?}"
    );
    // Neighbours within a mesh differ by its slope and the dithering, never by a cell's edge.
    for (left, top) in [(50, 50), (450, 50), (450, 850)] {
        for y in (top + 2..top + 298).step_by(5) {
            let mean = |x: u32| {
                [0, 1, 2].map(|k| (x..x + 8).map(|x| f32::from(pixel(x, y)[k])).sum::<f32>() / 8.)
            };
            for x in (left + 2..left + 270).step_by(8) {
                let [a, b, c] = [mean(x), mean(x + 8), mean(x + 16)];
                let bend = [0, 1, 2].map(|k| (a[k] - 2. * b[k] + c[k]).abs());
                anyhow::ensure!(
                    bend.iter().all(|&v| v < 9.),
                    "{label}: a visible edge at ({x}, {y}): {bend:?}"
                );
            }
        }
    }
    Ok(())
}
