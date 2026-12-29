#[cfg(all(feature = "webgpu", target_os = "windows"))]
use crate::{boot_mode, shared_gpu};
#[cfg(feature = "webgpu")]
use sk_runtime::redjs::trim;

pub(crate) fn configure() {
    #[cfg(target_os = "windows")]
    if let Err(error) = gpui_platform_windows::install_device_loss_observer(on_device_loss) {
        log::warn!("[gpu] {error:#}");
    }
    // `SK_GPU_BACKEND=vulkan` (dx12, metal, gl) picks the backend of a WebGPU device the host does
    // not share with the renderer; a user's `WGPU_BACKEND` does not.
    #[cfg(feature = "webgpu")]
    if let Ok(names) = std::env::var("SK_GPU_BACKEND") {
        use sk_runtime::redjs_webgpu::{backend, video::wgpu};
        trim::when::<{ trim::WEB_GPU.id }>(|| {
            let backends = wgpu::Backends::from_comma_list(&names);
            backend::set_standalone_backends((!backends.is_empty()).then_some(backends));
        });
    }
    #[cfg(all(feature = "webgpu", target_os = "windows"))]
    trim::when::<{ trim::WEB_GPU.id }>(|| {
        use sk_runtime::redjs_webgpu::backend;
        backend::set_dx12_shaders(backend::Dx12Shaders {
            dxc: boot_mode::dxcompiler(),
            shader_model: boot_mode::shader_model().and_then(|name| backend::shader_model(&name)),
        });
        shared_gpu::install().expect("installing shared graphics device provider");
    });
}

#[cfg(target_os = "macos")]
pub(crate) fn observe_metal_device_loss(cx: &mut gpui::App) {
    use futures::StreamExt;
    let mut loss = gpui::observe_metal_device_loss();
    cx.spawn(async move |cx| {
        while let Some(reason) = loss.next().await {
            if crate::js::device_loss_handled(&reason) {
                continue;
            }
            crate::shutdown::failed(format!("Metal device lost. Restart the app. {reason}"));
            cx.update(|cx| cx.quit());
            break;
        }
    })
    .detach();
}

/// Refreshes the renderer device borrowed by video elements after device loss.
#[cfg(target_os = "windows")]
pub(crate) fn publish_video_device() {
    use std::cell::Cell;

    {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            fn provide() -> Result<Option<sk_tree::SharedVideoDevice>, String> {
                gpui_platform_windows::ensure_renderer_d3d11_device()
                    .map(|lease| {
                        lease.map(|lease| sk_tree::SharedVideoDevice {
                            device: lease.device,
                            generation: lease.generation,
                            keep_alive: lease.keep_alive,
                        })
                    })
                    .map_err(|error| {
                        format!("Could not initialize renderer video bridge: {error:#}")
                    })
            }
            // SAFETY: the renderer's owned lease keeps the raw COM pointer valid.
            if let Err(error) = unsafe { sk_tree::install_video_device_provider(provide) } {
                log::error!("Could not install lazy video device provider: {error}");
            }
            sk_tree::surface::install_d3d12_provider(|| {
                gpui_platform_windows::renderer_d3d12_device().map(|handle| {
                    sk_tree::surface::D3D12Lease {
                        device: handle.device,
                        queue: handle.queue,
                        generation: handle.generation,
                        keep_alive: handle.keep_alive,
                    }
                })
            });
        });
    }
    thread_local! {
        /// 0 is never a live generation.
        static PUBLISHED: Cell<u64> = const { Cell::new(0) };
    }
    let (ptr, generation) = gpui_platform_windows::renderer_d3d11_device();
    let previous = PUBLISHED.with(Cell::get);
    if generation == 0 || previous == generation || (ptr.is_null() && previous == 0) {
        return;
    }
    // A new native12 generation has no D3D11 bridge yet: old decoders still rebuild; the next load asks the lazy provider.
    let first = previous == 0;
    PUBLISHED.with(|p| p.set(generation));
    // SAFETY: the pointer comes straight from the live `DirectXDevices`.
    unsafe { sk_tree::set_video_device(ptr, generation) };
    if first {
        return;
    }
    let rebuilt = sk_tree::video_device_changed();
    let msg = format!(
        "[video] the renderer recreated its D3D11 device (generation {generation}) — rebuilt \
         {rebuilt} <video> element(s) on it, resuming where they were"
    );
    eprintln!("{msg}");
    sk_tree::log::record("window", msg);
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn publish_video_device() {}

/// On the UI thread, from the platform window's message.
#[cfg(target_os = "windows")]
fn on_device_loss(event: gpui_platform_windows::DeviceLoss<'_>) {
    use gpui_platform_windows::DeviceLoss;
    match event {
        DeviceLoss::Removed { reason } => {
            let msg = format!(
                "[gpu] the renderer's GPU device was removed ({reason}); releasing everything on \
                 it before making a new one"
            );
            log::warn!("{msg}");
            sk_tree::log::record("window", msg);
            sk_tree::surface_device_removed();
            // SAFETY: a null device is "none".
            unsafe { sk_tree::set_video_device(std::ptr::null_mut(), 0) };
            sk_tree::video_device_changed();
            #[cfg(feature = "webgpu")]
            trim::when::<{ trim::WEB_GPU.id }>(shared_gpu::device_removed);
        }
        DeviceLoss::Recovered => {
            log::info!("[gpu] the renderer made a new GPU device");
            sk_tree::log::record("window", "[gpu] the renderer made a new GPU device");
            sk_tree::surface_device_changed();
        }
        DeviceLoss::Failed { error } => {
            let msg = format!(
                "The GPU stopped working and no new graphics device could be made ({error}). \
                 The app has to close; update or reinstall the graphics driver if this repeats."
            );
            log::error!("{msg}");
            crate::shutdown::failed(msg.clone());
            crate::payload::message_box(&msg);
        }
    }
}
