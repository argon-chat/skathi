use gpui::{RenderShaderVariant, RenderShaders};
use sk_app::embed::{reload_render_shaders, set_render_shaders};

#[test]
fn renderer_sets_are_installed_once_and_reloaded_between_frames() {
    let variant = RenderShaderVariant::native();
    let native = match variant {
        RenderShaderVariant::Dxil => sk_render_shaders::D3D12,
        RenderShaderVariant::Macos => sk_render_shaders::MACOS,
        RenderShaderVariant::Ios => sk_render_shaders::IOS,
        RenderShaderVariant::Simulator => sk_render_shaders::IOS_SIMULATOR,
        _ => sk_render_shaders::WGPU,
    };
    let other = if variant == RenderShaderVariant::Dxil {
        sk_render_shaders::WGPU
    } else {
        sk_render_shaders::D3D12
    };

    assert!(reload_render_shaders(native).is_err());
    assert!(set_render_shaders(other).is_err());
    set_render_shaders(native).unwrap();
    let frame = RenderShaders::for_host();
    assert!(set_render_shaders(native).is_err());
    assert!(reload_render_shaders(other).is_err());
    assert!(reload_render_shaders(&native[..12]).is_err());
    assert!(!frame.changed());

    reload_render_shaders(native.to_vec()).unwrap();
    assert!(frame.changed());
    let next = RenderShaders::for_host();
    assert!(!next.changed());
    let old = frame.set().unwrap().module(variant, "quad_vertex").unwrap();
    let new = next.set().unwrap().module(variant, "quad_vertex").unwrap();
    assert_eq!(old, new);
    assert_ne!(old.as_ptr(), new.as_ptr());
}
