use super::*;
use crate::corners::CornerFrame;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows_numerics::Matrix3x2;

/// The composition of a window with corners of its own:
///
/// ```text
/// frame
/// ├─ notches   (the shadow between the system's corner and the window's)
/// ├─ root      (the window's own tree, clipped)
/// └─ border    (four corners and four edges)
/// ```
pub(super) struct WindowCorners {
    frame: IDCompositionVisual,
    clip: IDCompositionRectangleClip,
    notches: [IDCompositionVisual; 4],
    corners: [IDCompositionVisual; 4],
    edges: [IDCompositionVisual; 4],
    /// The pixels the visuals show, and the frame they were drawn for.
    pixels: IDXGISwapChain3,
    drawn: CornerFrame,
}

impl Composition {
    /// Cuts the window to `wanted`, or gives it back the whole client area. The caller commits.
    pub(super) fn set_corners(&mut self, gpu: &Device, wanted: Option<&CornerFrame>) -> Result<()> {
        let Some(wanted) = wanted else {
            if let Some(corners) = self.corners.take() {
                unsafe {
                    corners.frame.RemoveAllVisuals()?;
                    self.root.SetClip(None::<&IDCompositionClip>)?;
                    self.root.SetBorderMode(DCOMPOSITION_BORDER_MODE_INHERIT)?;
                    self.target.SetRoot(&self.root)?;
                }
            }
            return Ok(());
        };
        let fresh = match &mut self.corners {
            Some(corners) => {
                corners.show(gpu, wanted)?;
                return corners.place(wanted);
            }
            None => WindowCorners::new(&self.device, gpu, wanted)?,
        };
        // A target's root cannot also be a child, so it leaves the target first.
        let attached = unsafe {
            self.target
                .SetRoot(None::<&IDCompositionVisual>)
                .and_then(|()| fresh.adopt(&self.root))
                .and_then(|()| self.target.SetRoot(&fresh.frame))
        };
        if let Err(error) = attached {
            unsafe {
                fresh.frame.RemoveAllVisuals()?;
                self.root.SetClip(None::<&IDCompositionClip>)?;
                self.root.SetBorderMode(DCOMPOSITION_BORDER_MODE_INHERIT)?;
                self.target.SetRoot(&self.root)?;
            }
            return Err(error.into());
        }
        self.corners = Some(fresh);
        Ok(())
    }
}

impl WindowCorners {
    fn new(device: &IDCompositionDevice, gpu: &Device, wanted: &CornerFrame) -> Result<Self> {
        let visual = || unsafe { device.CreateVisual() };
        let four = || -> Result<[IDCompositionVisual; 4]> {
            Ok([visual()?, visual()?, visual()?, visual()?])
        };
        let this = Self {
            frame: visual()?,
            clip: unsafe { device.CreateRectangleClip()? },
            notches: four()?,
            corners: four()?,
            edges: four()?,
            pixels: draw(gpu, wanted)?,
            drawn: *wanted,
        };
        this.fill()?;
        this.place(wanted)?;
        Ok(this)
    }

    /// Builds the tree around the window's own.
    fn adopt(&self, root: &IDCompositionVisual) -> windows::core::Result<()> {
        // With no reference visual, `false` puts each one over those before it.
        unsafe {
            for notch in &self.notches {
                self.frame.AddVisual(notch, false, None)?;
            }
            self.frame.AddVisual(root, false, None)?;
            for border in self.corners.iter().chain(&self.edges) {
                border.SetBitmapInterpolationMode(
                    DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                )?;
                self.frame.AddVisual(border, false, None)?;
            }
            // The clip's curve is antialiased only with soft borders.
            root.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
            root.SetClip(&self.clip)?;
        }
        Ok(())
    }

    fn show(&mut self, gpu: &Device, wanted: &CornerFrame) -> Result<()> {
        if (wanted.radii, wanted.look) != (self.drawn.radii, self.drawn.look) {
            self.pixels = draw(gpu, wanted)?;
            self.fill()?;
        }
        self.drawn = *wanted;
        Ok(())
    }

    fn fill(&self) -> Result<()> {
        for visual in self.notches.iter().chain(&self.corners).chain(&self.edges) {
            unsafe { visual.SetContent(&self.pixels)? };
        }
        Ok(())
    }

    fn place(&self, frame: &CornerFrame) -> Result<()> {
        let (width, height) = (frame.width as f32, frame.height as f32);
        let (cell, border) = (frame.cell() as f32, frame.border() as f32);
        let [top_left, top_right, bottom_right, bottom_left] = frame.radii;
        unsafe {
            self.clip.SetLeft2(0.)?;
            self.clip.SetTop2(0.)?;
            self.clip.SetRight2(width)?;
            self.clip.SetBottom2(height)?;
            self.clip.SetTopLeftRadiusX2(top_left)?;
            self.clip.SetTopLeftRadiusY2(top_left)?;
            self.clip.SetTopRightRadiusX2(top_right)?;
            self.clip.SetTopRightRadiusY2(top_right)?;
            self.clip.SetBottomRightRadiusX2(bottom_right)?;
            self.clip.SetBottomRightRadiusY2(bottom_right)?;
            self.clip.SetBottomLeftRadiusX2(bottom_left)?;
            self.clip.SetBottomLeftRadiusY2(bottom_left)?;
        }
        let at = [
            (0., 0.),
            (width - cell, 0.),
            (width - cell, height - cell),
            (0., height - cell),
        ];
        let source = [(0., 0.), (cell, 0.), (cell, cell), (0., cell)];
        for (index, ((x, y), (sx, sy))) in at.into_iter().zip(source).enumerate() {
            show_part(
                &self.notches[index],
                [sx, sy, cell, cell],
                [x, y, cell, cell],
            )?;
            let sx = sx + 2. * cell;
            show_part(
                &self.corners[index],
                [sx, sy, cell, cell],
                [x, y, cell, cell],
            )?;
        }
        // Each edge stretches the straight pixels at the end of a corner's border.
        let (across, down) = ((width - 2. * cell).max(0.), (height - 2. * cell).max(0.));
        let edges = [
            ([3. * cell - 1., 0., 1., border], [cell, 0., across, border]),
            (
                [3. * cell - 1., 2. * cell - border, 1., border],
                [cell, height - border, across, border],
            ),
            ([2. * cell, cell - 1., border, 1.], [0., cell, border, down]),
            (
                [4. * cell - border, cell - 1., border, 1.],
                [width - border, cell, border, down],
            ),
        ];
        for (visual, (from, to)) in self.edges.iter().zip(edges) {
            show_part(visual, from, to)?;
        }
        Ok(())
    }
}

/// Shows the part `from` of a visual's content over `to`, each `[x, y, width, height]`.
fn show_part(visual: &IDCompositionVisual, from: [f32; 4], to: [f32; 4]) -> Result<()> {
    let scale = (to[2] / from[2], to[3] / from[3]);
    unsafe {
        visual.SetClip2(&D2D_RECT_F {
            left: from[0],
            top: from[1],
            right: from[0] + from[2],
            bottom: from[1] + from[3],
        })?;
        visual.SetTransform2(&Matrix3x2 {
            M11: scale.0,
            M12: 0.,
            M21: 0.,
            M22: scale.1,
            M31: to[0] - from[0] * scale.0,
            M32: to[1] - from[1] * scale.1,
        })?;
    }
    Ok(())
}

fn draw(gpu: &Device, frame: &CornerFrame) -> Result<IDXGISwapChain3> {
    let cell = frame.cell() as u32;
    let descriptor = DXGI_SWAP_CHAIN_DESC1 {
        Width: 4 * cell,
        Height: 2 * cell,
        Format: FORMAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    unsafe {
        let chain: IDXGISwapChain3 = gpu
            .dxgi_factory
            .CreateSwapChainForComposition(&gpu.queue, &descriptor, None)?
            .cast()?;
        let buffer: ID3D12Resource = chain.GetBuffer(chain.GetCurrentBackBufferIndex())?;
        gpu.upload_texture(
            &buffer,
            (0, 0),
            (4 * cell, 2 * cell),
            4,
            &frame.pixels(),
            D3D12_RESOURCE_STATE_PRESENT,
        )?;
        chain.Present(0, DXGI_PRESENT(0)).ok()?;
        Ok(chain)
    }
}
