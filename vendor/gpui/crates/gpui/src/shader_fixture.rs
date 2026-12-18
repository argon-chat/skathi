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
        format!("run bun run renderer-shaders --target {name} before the renderer comparison")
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

pub fn compare(label: &str, reference: &[u8], candidate: &[u8], width: u32) {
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
    let passes = delta <= 2 && over_one <= pixels / 1000;
    if !passes && std::env::var_os("SK_RENDER_FIXTURE_DIR").is_some() {
        std::fs::write(generated("reference.rgba"), reference).unwrap();
        std::fs::write(generated("candidate.rgba"), candidate).unwrap();
    }
    eprintln!(
        "{label}: {changed}/{pixels} pixels differ, {over_one} above 1/255, max channel delta {delta}/255"
    );
    assert!(
        passes,
        "{label}: ({x}, {y}) {:?} vs {:?}",
        &reference[i * 4..][..4],
        &candidate[i * 4..][..4]
    );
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

pub mod scene;

pub fn cases(
    atlas: &dyn crate::PlatformAtlas,
) -> anyhow::Result<[(&'static str, &'static str, Scene); 5]> {
    Ok([
        ("quad", "quads", quads()),
        ("quad", "corners", crate::corner_shape_fixture::scene()),
        ("quad", "solid", scene::solid_quads()),
        ("shadow", "shadows", scene::shadows()),
        (
            "monochrome_sprite",
            "monochrome",
            scene::monochrome_sprites(atlas)?,
        ),
    ])
}
