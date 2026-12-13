use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use sk_app::embed::{
    self, FrameEvent, FrameWatch, Handle, Layer, LayerHost, LayerPlacement, SharedTexture,
    SurfaceError, SurfaceHandle,
};

use crate::{boundary, host_context, Context, Report, Slice, CLOSED};

const BGRA: u32 = 1;
const WINDOWS_KEYED: u32 = 2;
const WINDOWS_FENCE: u32 = 4;
const IOSURFACE: u32 = 8;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn error(e: SurfaceError) -> Report {
    if matches!(e, SurfaceError::Closed) {
        Report::new(CLOSED, 0, e.to_string())
    } else {
        Report::invalid(&e.to_string())
    }
}

struct Surface {
    handle: SurfaceHandle,
    feedback: Arc<Mutex<Feedback>>,
    _watch: FrameWatch,
}

#[derive(Default)]
struct Feedback {
    completed: u64,
    dropped: u64,
}

static SURFACES: Mutex<Vec<Weak<Surface>>> = Mutex::new(Vec::new());

pub(super) fn clear_frames() {
    let open: Vec<_> = lock(&SURFACES).iter().filter_map(Weak::upgrade).collect();
    for surface in open {
        surface.handle.clear();
    }
}

#[repr(C)]
struct SurfaceInfo {
    width: u32,
    height: u32,
    scale: f32,
    visible: u32,
    presented: u64,
    shown: u64,
    completed: u64,
    dropped: u64,
}

impl Surface {
    fn capabilities(&self) -> u32 {
        let mut flags = BGRA;
        if self.handle.d3d11_device().is_ok() {
            flags |= WINDOWS_KEYED | WINDOWS_FENCE;
        } else if self.handle.d3d12_device().is_ok() {
            flags |= WINDOWS_FENCE;
        }
        if self.handle.metal_device().is_ok() {
            flags |= IOSURFACE;
        }
        flags
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_open(
    handle: *const Handle,
    name: Slice,
    out: *mut *const Surface,
) -> Report {
    boundary(|| {
        // SAFETY: the host lends a live handle, UTF-8 name and output slot.
        let (handle, name, out) = unsafe {
            (
                handle.as_ref().ok_or("supply a handle")?,
                name.text()?,
                out.as_mut().ok_or("supply a surface output")?,
            )
        };
        *out = std::ptr::null();
        if name.is_empty() {
            return Err(Report::invalid("supply the surface name"));
        }
        if handle.is_closed() {
            return Err(error(SurfaceError::Closed));
        }
        let mut registry = lock(&SURFACES);
        registry.retain(|entry| entry.strong_count() != 0);
        if let Some(surface) = registry
            .iter()
            .filter_map(Weak::upgrade)
            .find(|s| s.handle.name() == name)
        {
            *out = Arc::into_raw(surface);
            return Ok(Report::ok());
        }
        let handle = embed::surface(name);
        let feedback = Arc::new(Mutex::new(Feedback::default()));
        let latest = feedback.clone();
        let watch = handle.on_frame(move |event| {
            let mut feedback = lock(&latest);
            feedback.completed = event.frame();
            if matches!(event, FrameEvent::Dropped { .. }) {
                feedback.dropped += 1;
            }
        });
        let surface = Arc::new(Surface {
            handle,
            feedback,
            _watch: watch,
        });
        registry.push(Arc::downgrade(&surface));
        *out = Arc::into_raw(surface);
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_release(surface: *const Surface) {
    if !surface.is_null() {
        let mut registry = lock(&SURFACES);
        // SAFETY: each successful open transfers one Arc reference.
        let producer = unsafe { Arc::from_raw(surface) };
        if Arc::strong_count(&producer) == 1 {
            registry.retain(|entry| entry.as_ptr() != surface);
            producer.handle.clear();
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_clear(surface: *const Surface) {
    // SAFETY: the caller holds its reference during this call.
    if let Some(surface) = unsafe { surface.as_ref() } {
        surface.handle.clear();
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_info_get(
    surface: *const Surface,
    out: *mut SurfaceInfo,
) -> Report {
    boundary(|| {
        // SAFETY: the caller holds its surface and lends a writable info slot.
        let (surface, out) = unsafe {
            (
                surface.as_ref().ok_or("supply a surface")?,
                out.as_mut().ok_or("supply a surface info output")?,
            )
        };
        let info = surface.handle.info();
        let stats = surface.handle.stats();
        let feedback = lock(&surface.feedback);
        *out = SurfaceInfo {
            width: info.width,
            height: info.height,
            scale: info.scale,
            visible: u32::from(info.visible),
            presented: stats.presented,
            shown: stats.shown,
            completed: feedback.completed,
            dropped: feedback.dropped,
        };
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_capabilities(surface: *const Surface) -> u32 {
    std::panic::catch_unwind(|| {
        // SAFETY: the caller holds its surface through the query.
        unsafe { surface.as_ref() }.map_or(0, Surface::capabilities)
    })
    .unwrap_or(0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_present_bgra(
    surface: *const Surface,
    pixels: Slice,
    width: u32,
    height: u32,
    stride: usize,
    frame: *mut u64,
) -> Report {
    boundary(|| {
        // SAFETY: pixels and the output slot are valid until this function returns.
        let (surface, pixels, frame) = unsafe {
            (
                surface.as_ref().ok_or("supply a surface")?,
                pixels.bytes()?,
                frame.as_mut().ok_or("supply a frame output")?,
            )
        };
        let row = (width as usize)
            .checked_mul(4)
            .ok_or("reduce the frame width")?;
        let size = stride
            .checked_mul(height.saturating_sub(1) as usize)
            .and_then(|bytes| bytes.checked_add(row));
        if stride < row || size.is_none_or(|size| size > pixels.len()) {
            return Err(Report::invalid(
                "supply all BGRA rows with at least four bytes per pixel",
            ));
        }
        *frame = surface
            .handle
            .present_bgra(pixels, width, height, stride)
            .map_err(error)?;
        Ok(Report::ok())
    })
}

#[repr(C)]
struct Texture {
    kind: u32,
    handle: u64,
    fence: u64,
    acquire: u64,
    release: u64,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_surface_present_shared(
    surface: *const Surface,
    texture: *const Texture,
    frame: *mut u64,
) -> Report {
    boundary(|| {
        // SAFETY: the caller keeps the surface, handles and descriptor alive during the import.
        let (surface, texture, frame) = unsafe {
            (
                surface.as_ref().ok_or("supply a surface")?,
                texture.as_ref().ok_or("supply a texture")?,
                frame.as_mut().ok_or("supply a frame output")?,
            )
        };
        if surface.capabilities() & texture.kind == 0 || texture.handle == 0 {
            return Err(Report::invalid(
                "check surface capabilities and supply an open texture handle",
            ));
        }
        let image = match texture.kind {
            WINDOWS_KEYED => SharedTexture::open(texture.handle)
                .map(|t| t.with_keyed_mutex(texture.acquire, texture.release)),
            WINDOWS_FENCE if texture.fence != 0 && texture.release > texture.acquire => {
                SharedTexture::open(texture.handle).and_then(|t| t.with_fence(texture.fence))
            }
            IOSURFACE => {
                SharedTexture::from_mach_port(u32::try_from(texture.handle).map_err(|_| {
                    "invalid Mach port. Supply a Mach send right that fits in 32 bits"
                })?)
            }
            _ => {
                return Err(Report::invalid(
                    "supply a supported texture type and an increasing fence signal",
                ))
            }
        }
        .map_err(error)?
        .with_timeout(Duration::ZERO);
        *frame = if texture.kind == WINDOWS_FENCE {
            surface
                .handle
                .present_shared_fenced(&image, texture.acquire, texture.release)
        } else {
            surface.handle.present_shared(&image)
        }
        .map_err(error)?;
        Ok(Report::ok())
    })
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Change {
    instance: u64,
    window: u64,
    kind: u32,
    index: u32,
    bounds: [f32; 4],
    clip: [f32; 4],
    radii: [f32; 4],
    scale: f32,
    opacity: f32,
}

type Changes = Mutex<VecDeque<Change>>;

struct Placed {
    queue: Weak<Changes>,
    change: Change,
}

impl Placed {
    fn send(&mut self, kind: u32) {
        self.change.kind = kind;
        if let Some(queue) = self.queue.upgrade() {
            let mut queue = lock(&queue);
            if queue.len() == 64 {
                queue.pop_front();
            }
            queue.push_back(self.change);
        }
    }
}

impl Layer for Placed {
    fn attach(&mut self, host: &LayerHost) {
        self.change.window = host.window;
        self.change.kind = 0;
    }

    fn stack(&mut self, index: u32) {
        self.change.index = index;
        if self.change.kind == 1 {
            self.send(1);
        }
    }

    fn place(&mut self, placement: Option<LayerPlacement>) {
        if let Some(value) = placement {
            self.change.bounds = value.bounds;
            self.change.clip = value.clip;
            self.change.radii = value.radii;
            self.change.scale = value.scale;
            self.change.opacity = value.opacity;
            self.send(1);
        } else {
            self.send(2);
        }
    }
}

impl Drop for Placed {
    fn drop(&mut self) {
        self.send(3);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_layer_open(
    context: *const Context,
    name: Slice,
    out: *mut *const Changes,
) -> Report {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    boundary(|| {
        // SAFETY: the current callback lends the context, name and writable slot.
        let (host, name, out) = unsafe {
            (
                host_context(context)?,
                name.text()?,
                out.as_mut().ok_or("supply a layer output")?,
            )
        };
        if name.is_empty() {
            return Err(Report::invalid("supply a layer name"));
        }
        let events = Arc::new(Mutex::new(VecDeque::with_capacity(64)));
        let queue = Arc::downgrade(&events);
        host.layer(name, move || {
            Box::new(Placed {
                queue: queue.clone(),
                change: Change {
                    instance: NEXT.fetch_add(1, Ordering::Relaxed),
                    ..Change::default()
                },
            })
        });
        *out = Arc::into_raw(events);
        Ok(Report::ok())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_layer_poll(layer: *const Changes, out: *mut Change) -> i32 {
    // SAFETY: the caller lends a live subscription and a writable event slot.
    if let (Some(layer), Some(out)) = unsafe { (layer.as_ref(), out.as_mut()) } {
        if let Some(change) = lock(layer).pop_front() {
            *out = change;
            return 1;
        }
        *out = Change::default();
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_layer_release(layer: *const Changes) {
    if !layer.is_null() {
        // SAFETY: the caller returns its one subscription.
        drop(unsafe { Arc::from_raw(layer) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_subscriber_keeps_only_recent_placements_and_removal() {
        let changes = Arc::new(Mutex::new(VecDeque::new()));
        let mut layer = Placed {
            queue: Arc::downgrade(&changes),
            change: Change::default(),
        };
        for width in 1..=200 {
            layer.place(Some(LayerPlacement {
                bounds: [0.0, 0.0, width as f32, 32.0],
                clip: [0.0; 4],
                radii: [0.0; 4],
                scale: 1.0,
                opacity: 1.0,
            }));
        }
        layer.stack(7);
        layer.place(None);
        drop(layer);
        let mut queue = lock(&changes);
        assert_eq!(queue.len(), 64);
        assert_eq!(queue.pop_back().unwrap().kind, 3);
        assert_eq!(queue.pop_back().unwrap().kind, 2);
        let last = queue.pop_back().unwrap();
        assert_eq!(last.index, 7);
        assert_eq!(last.bounds[2], 200.0);
    }
}
