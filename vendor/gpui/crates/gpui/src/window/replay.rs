use super::*;
use crate::{Primitive, scene::PaintOperation};

/// A single, independently painted leaf of the current frame.
#[expect(missing_docs)]
pub struct VnPaintPatch {
    pub tag: u32,
    pub operation: usize,
    pub transform: TransformationMatrix,
    pub opacity: Option<f32>,
    pub offset: Point<Pixels>,
}

/// A `mesh-gradient()` of the current frame with other points and colours.
#[expect(missing_docs)]
pub struct VnMeshPatch {
    pub operation: usize,
    pub mesh: Arc<crate::VnMeshGradient>,
}

impl VnMeshPatch {
    fn primitive(&self, scene: &Scene, scale: f32) -> Option<Primitive> {
        let PaintOperation::Primitive(Primitive::VnMesh(original)) =
            scene.paint_operations.get(self.operation)?
        else {
            return None;
        };
        // The recorded light may already be cut to the element's limit.
        if self.mesh.light > original.mesh.light {
            return None;
        }
        let mut mesh =
            crate::VnPaintedMesh::new(&self.mesh, original.mesh.quad, scale, original.opacity)?;
        mesh.owner = original.owner;
        Some(mesh.into())
    }
}

impl VnPaintPatch {
    fn primitive(&self, scene: &Scene, scale: f32) -> Option<Primitive> {
        let PaintOperation::Primitive(original) = scene.paint_operations.get(self.operation)?
        else {
            return None;
        };
        let delta = self.offset.scale(scale);
        if delta.x.0.fract() != 0. || delta.y.0.fract() != 0. {
            return None;
        }
        let mut primitive = original.clone();
        match &mut primitive {
            Primitive::Quad(q) => {
                q.transformation = self.transform;
                q.bounds.origin += delta;
                if let Some(alpha) = self.opacity {
                    if q.border_widths != Edges::default() || q.background.as_solid().is_none() {
                        return None;
                    }
                    q.background.solid.a = alpha;
                }
            }
            Primitive::PolychromeSprite(s) => {
                s.transformation = self.transform;
                s.bounds.origin += delta;
                if let Some(alpha) = self.opacity {
                    s.opacity = alpha;
                }
            }
            _ => return None,
        }
        let bounds = self.transform.transform_bounds(*primitive.bounds());
        (!bounds
            .intersect(&primitive.content_mask().bounds)
            .is_empty())
        .then_some(primitive)
    }

    fn apply_hitbox(&self, hit: &mut Hitbox) {
        hit.transformation = self.transform;
        hit.bounds.origin += self.offset;
    }
}

impl Window {
    /// Position in the recording currently being painted.
    pub fn vn_paint_position(&self) -> usize {
        self.next_frame.scene.paint_operations.len()
    }

    /// The recorded operations from `start` on that paint a mesh under the hitbox tag `owner`.
    pub fn vn_mesh_operations(&self, owner: u32, start: usize) -> Vec<usize> {
        let operations = &self.next_frame.scene.paint_operations;
        (start..operations.len())
            .filter(|&at| {
                matches!(
                    &operations[at],
                    PaintOperation::Primitive(Primitive::VnMesh(mesh)) if mesh.owner == owner
                )
            })
            .collect()
    }

    /// Rebuilds draw order from the last recording, retaining dispatch and layout state.
    pub fn vn_replay_paint(&mut self, patches: &[VnPaintPatch], meshes: &[VnMeshPatch]) -> bool {
        if (patches.is_empty() && meshes.is_empty())
            || self.vn_is_dirty()
            || self.is_a11y_active()
            || self.scene_animation_interval.get().is_some()
            || !self.rendered_frame.scene.vn_captures.is_empty()
            || !self.rendered_frame.scene.vn_underlays.is_empty()
            || !self.rendered_frame.scene.native_views.is_empty()
            || !self.rendered_frame.scene.surfaces.is_empty()
        {
            return false;
        }
        let frame = &mut self.rendered_frame;
        let mut edits = Vec::with_capacity(patches.len() + meshes.len());
        for patch in meshes {
            let Some(primitive) = patch.primitive(&frame.scene, self.scale_factor) else {
                return false;
            };
            edits.push((patch.operation, primitive));
        }
        let mut hits = Vec::new();
        for patch in patches {
            let Some(primitive) = patch.primitive(&frame.scene, self.scale_factor) else {
                return false;
            };
            edits.push((patch.operation, primitive));
            for (index, (tag, hitbox)) in frame.vn_tagged_hitboxes.iter().enumerate() {
                if *tag != patch.tag {
                    continue;
                }
                if frame
                    .window_control_hitboxes
                    .iter()
                    .any(|(_, control)| control.id == hitbox.id)
                {
                    return false;
                }
                let mut next = hitbox.clone();
                patch.apply_hitbox(&mut next);
                // A hover edge can restyle arbitrary descendants and change the cursor.
                if Frame::box_contains(hitbox, self.mouse_position, self.scale_factor)
                    != Frame::box_contains(&next, self.mouse_position, self.scale_factor)
                {
                    return false;
                }
                hits.push((index, next));
            }
        }
        for (index, next) in hits {
            if next.id != HitboxId::VN_PICK
                && let Some(hitbox) = frame.hitboxes.iter_mut().find(|h| h.id == next.id)
            {
                *hitbox = next.clone();
            }
            frame.vn_tagged_hitboxes[index].1 = next;
        }
        let src = &mut frame.scene;
        for (index, primitive) in edits {
            src.paint_operations[index] = PaintOperation::Primitive(primitive);
        }
        let dst = &mut self.next_frame.scene;
        dst.clear();
        dst.final_color = src.final_color.take();
        dst.replay(0..src.paint_operations.len(), src);
        dst.finish();
        mem::swap(src, dst);
        dst.clear();
        self.request_present();
        true
    }
}
