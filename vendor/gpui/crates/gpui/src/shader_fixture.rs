use crate::{
    BorderStyle, Bounds, ContentMask, Corners, DevicePixels, Edges, Quad, ScaledPixels, Scene,
    Size, TransformationMatrix, checkerboard, conic_gradient, linear_color_stop,
    linear_gradient_stops, pattern_slash, point, radial_gradient, radians, rgb, rgba, size,
};
use std::path::PathBuf;

pub fn generated(name: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("SK_RENDER_FIXTURE_DIR") {
        return PathBuf::from(dir).join(name);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../crates/sk-render-shaders/sets")
        .join(name)
}

pub fn shader_set(name: &str) -> anyhow::Result<crate::RenderShaderSet> {
    use anyhow::Context;
    let data = std::fs::read(generated(&format!("{name}.skrs"))).with_context(|| {
        format!("run bun run renderer-shaders --target {name} before the renderer tests")
    })?;
    crate::RenderShaderSet::parse(data)
}

pub fn frame() -> Size<DevicePixels> {
    size(DevicePixels(1600), DevicePixels(1200))
}

pub fn quads() -> Scene {
    let mut scene = Scene::default();
    let stops = [
        linear_color_stop(rgb(0x152e75), 0.),
        linear_color_stop(rgba(0x28cad6a0), 0.42),
        linear_color_stop(rgb(0xe28b48), 1.),
    ];
    let backgrounds = [
        rgb(0x457acf).into(),
        rgba(0xe26fb070).into(),
        linear_gradient_stops(63., &stops),
        radial_gradient(&stops),
        conic_gradient(27., &stops),
        pattern_slash(rgb(0x409857), 1., 3.),
        checkerboard(rgb(0xa6c280), 3.),
    ];
    let styles = [
        BorderStyle::Solid,
        BorderStyle::Dashed,
        BorderStyle::Dotted,
        BorderStyle::Double,
    ];
    for i in 0..10_000 {
        let x = (i % 100) as f32 * 16.;
        let y = (i / 100) as f32 * 12.;
        let rect = |x, y, w, h| {
            Bounds::new(
                point(ScaledPixels(x), ScaledPixels(y)),
                size(ScaledPixels(w), ScaledPixels(h)),
            )
        };
        let inset = if i % 3 == 0 { 2. } else { 0. };
        let content_mask = ContentMask {
            bounds: rect(x + inset, y, 16. - inset, 12. - inset),
            corner_radii: Corners::all(ScaledPixels(inset * 2.)),
            ..Default::default()
        };
        scene.insert_primitive(Quad {
            bounds: rect(x + 1., y + 1., 14., 10.),
            content_mask,
            background: backgrounds[i % backgrounds.len()],
            border_style: styles[(i / 7) % styles.len()],
            border_widths: Edges::all(ScaledPixels((i % 4) as f32)),
            border_color: rgba(0xf8c850df).into(),
            corner_radii: Corners::all(ScaledPixels((i % 5) as f32)),
            transformation: if i % 11 == 0 {
                let center = point(ScaledPixels(x + 8.), ScaledPixels(y + 6.));
                TransformationMatrix::unit()
                    .translate(center)
                    .rotate(radians(0.13))
                    .translate(point(-center.x, -center.y))
            } else {
                TransformationMatrix::unit()
            },
            ..Default::default()
        });
    }
    scene.finish();
    assert_eq!(scene.quads.len(), 10_000);
    scene
}

#[derive(Clone, Copy)]
pub enum Case {
    Quads,
    Corners,
    Solid,
    Shadows,
    Underlines,
    Meshes,
    Monochrome,
    Polychrome,
}

impl Case {
    pub fn primitive(self) -> &'static str {
        match self {
            Self::Quads | Self::Corners | Self::Solid => "quad",
            Self::Shadows => "shadow",
            Self::Underlines => "underline",
            Self::Meshes => "vn_mesh",
            Self::Monochrome => "monochrome_sprite",
            Self::Polychrome => "polychrome_sprite",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Quads => "quads",
            Self::Corners => "corners",
            Self::Solid => "solid",
            Self::Shadows => "shadows",
            Self::Underlines => "underlines",
            Self::Meshes => "meshes",
            Self::Monochrome => "monochrome",
            Self::Polychrome => "polychrome",
        }
    }

    pub fn timed(self) -> bool {
        !matches!(self, Self::Solid | Self::Corners)
    }

    pub fn check(self, label: &str, rgba: &[u8], width: u32) -> anyhow::Result<()> {
        let result = self.check_pixels(label, rgba, width);
        if result.is_err() && std::env::var_os("SK_RENDER_FIXTURE_DIR").is_some() {
            let name = self.label();
            let path = generated(&format!("{name}.candidate.rgba"));
            if let Err(error) = std::fs::write(&path, rgba) {
                eprintln!("{label}: could not save {}: {error}", path.display());
            }
        }
        result
    }

    fn check_pixels(self, label: &str, rgba: &[u8], width: u32) -> anyhow::Result<()> {
        let size = frame();
        anyhow::ensure!(
            width == size.width.0 as u32
                && rgba.len() == (width * size.height.0 as u32 * 4) as usize,
            "{label}: expected a full fixture frame"
        );
        let pixel = |x: u32, y: u32| {
            let offset = ((y * width + x) * 4) as usize;
            &rgba[offset..offset + 4]
        };
        let probe = |x, y, expected: [u8; 3]| {
            let value = pixel(x, y);
            anyhow::ensure!(
                value[..3]
                    .iter()
                    .zip(expected)
                    .all(|(&c, e)| c.abs_diff(e) <= 1),
                "{label}: ({x}, {y}) expected RGB {expected:?}, got {value:?}"
            );
            Ok(())
        };
        match self {
            Self::Solid => {
                for (offset, value) in rgba.chunks_exact(4).enumerate() {
                    let (x, y) = (offset as u32 % width, offset as u32 / width);
                    let index = y / 12 * 100 + x / 16;
                    let [_, r, g, b] = (index * 197_531).to_be_bytes();
                    anyhow::ensure!(
                        value == [r, g, b, 255],
                        "{label}: ({x}, {y}) expected [{r}, {g}, {b}, 255], got {value:?}"
                    );
                }
                Ok(())
            }
            Self::Corners => {
                for (x, y, expected, what) in crate::corner_shape_fixture::expectations() {
                    let value = pixel(x, y);
                    anyhow::ensure!(
                        value == expected,
                        "{label}: {what} at ({x}, {y}): {value:?}"
                    );
                }
                scene::check_corner_gradients(label, width, rgba)
            }
            Self::Quads => {
                for i in (0..10_000).step_by(7) {
                    probe(i % 100 * 16 + 8, i / 100 * 12 + 6, [69, 122, 207])?;
                }
                // Quad 8 is rgba(0xe26fb070) without a border, premultiplied over the clear frame.
                probe(8 * 16 + 8, 6, [99, 49, 77])?;
                // Quad 12 draws 1px slash stripes without a border: every pixel is the stripe
                // colour at some coverage, and stripes alternate with clear gaps.
                let color = [0x40, 0x98, 0x57];
                let (mut peak, mut clear) = (0f32, false);
                for y in 3..9 {
                    for x in 12 * 16 + 4..12 * 16 + 12 {
                        let value = pixel(x, y);
                        let coverage = value[1] as f32 / color[1] as f32;
                        anyhow::ensure!(
                            value[..3]
                                .iter()
                                .zip(color)
                                .all(|(&c, e)| (c as f32 - e as f32 * coverage).abs() <= 2.),
                            "{label}: ({x}, {y}) is not {color:?} at any coverage: {value:?}"
                        );
                        peak = peak.max(coverage);
                        clear |= value[..3] == [0; 3];
                    }
                }
                anyhow::ensure!(
                    peak > 0.75 && clear,
                    "{label}: slash stripes peak at {peak} coverage, clear gap {clear}"
                );
                // Quad 20 draws a 3px checkerboard from its top left corner without a border.
                for y in 3..9 {
                    for x in 20 * 16 + 4..20 * 16 + 12 {
                        let (dx, dy) = (x - 20 * 16 - 1, y - 1);
                        let on = (dx / 3 + dy / 3) % 2 == 1;
                        probe(x, y, if on { [0xa6, 0xc2, 0x80] } else { [0; 3] })?;
                    }
                }
                Ok(())
            }
            Self::Shadows => {
                probe(40, 30, [0; 3])?;
                probe(120, 30, [0; 3])?;
                probe(200, 30, [79, 144, 204])
            }
            Self::Underlines => {
                probe(840, 12, [247, 136, 70])?;
                probe(840, 8, [0; 3])
            }
            Self::Meshes => mesh::check(label, width, rgba),
            // Sprite 6 samples the 12x12 atlas tile at pixel centres without a transform.
            Self::Monochrome => {
                probe(197, 8, [66, 100, 152])?;
                probe(201, 8, [0; 3])
            }
            Self::Polychrome => {
                probe(206, 4, [55, 20, 200])?;
                probe(197, 4, [0; 3])
            }
        }
    }

    fn within_tolerance(self, max_delta: u8, over_one: usize, pixels: usize) -> bool {
        match self {
            Self::Solid => max_delta == 0,
            _ => max_delta <= 2 && over_one <= pixels / 1000,
        }
    }

    pub fn compare(
        self,
        label: &str,
        reference: &[u8],
        candidate: &[u8],
        width: u32,
    ) -> anyhow::Result<()> {
        assert_eq!(reference.len(), candidate.len());
        assert_eq!(reference.len() % 4, 0);
        assert!(reference.iter().any(|&v| v != 0 && v != 255));
        let pixels = reference.len() / 4;
        let mut changed = 0;
        let mut over_one = 0;
        let mut worst = (0, 0);
        for (i, (a, b)) in reference
            .chunks_exact(4)
            .zip(candidate.chunks_exact(4))
            .enumerate()
        {
            let delta = a.iter().zip(b).map(|(&a, &b)| a.abs_diff(b)).max().unwrap();
            changed += usize::from(delta > 0);
            over_one += usize::from(delta > 1);
            if delta > worst.0 {
                worst = (delta, i);
            }
        }
        let (delta, i) = worst;
        let (x, y) = (i as u32 % width, i as u32 / width);
        let passes = self.within_tolerance(delta, over_one, pixels);
        eprintln!(
            "{label}: {changed}/{pixels} pixels differ, {over_one} above 1/255, max channel delta {delta}/255"
        );
        if !passes && std::env::var_os("SK_RENDER_FIXTURE_DIR").is_some() {
            let name = self.label();
            std::fs::write(generated(&format!("{name}.reference.rgba")), reference)?;
            std::fs::write(generated(&format!("{name}.candidate.rgba")), candidate)?;
        }
        anyhow::ensure!(
            passes,
            "{label}: ({x}, {y}) {:?} vs {:?}",
            &reference[i * 4..][..4],
            &candidate[i * 4..][..4]
        );
        Ok(())
    }
}

#[test]
fn solid_requires_exact_channels() {
    assert!(Case::Solid.within_tolerance(0, 0, 1_000));
    assert!(!Case::Solid.within_tolerance(1, 0, 1_000));
    assert!(Case::Quads.within_tolerance(1, 0, 1_000));
    assert!(Case::Quads.within_tolerance(2, 1, 1_000));
    assert!(!Case::Quads.within_tolerance(2, 2, 1_000));
    assert!(!Case::Quads.within_tolerance(3, 1, 1_000));
}

pub fn report(label: &str, mut ms: Vec<f64>) {
    assert!(!ms.is_empty() && ms.iter().all(|&x| x.is_finite() && x > 0.));
    ms.sort_by(f64::total_cmp);
    eprintln!(
        "{label}: median {:.4} ms, p10 {:.4}, p90 {:.4} (n={})",
        ms[ms.len() / 2],
        ms[ms.len() / 10],
        ms[ms.len() * 9 / 10],
        ms.len()
    );
}

pub mod drawing;
pub mod mesh;
pub mod scene;

pub fn cases(atlas: &dyn crate::PlatformAtlas) -> anyhow::Result<[(Case, Scene); 8]> {
    Ok([
        (Case::Quads, quads()),
        (Case::Corners, scene::corners()),
        (Case::Solid, scene::solid_quads()),
        (Case::Shadows, scene::shadows()),
        (Case::Underlines, scene::underlines()),
        (Case::Meshes, mesh::meshes()),
        (Case::Monochrome, scene::monochrome_sprites(atlas)?),
        (Case::Polychrome, scene::polychrome_sprites(atlas)?),
    ])
}
