# GPUI for Skathi

GPUI is maintained here as part of Skathi. The final upstream snapshot is
[zed-industries/gpui@569d7cb](https://github.com/zed-industries/gpui/commit/569d7cb873edffc25e47794f0c240c07bc01703f).
Upstream Git history is not included; this tree retains Skathi platform and rendering extensions.
There is no ongoing upstream synchronization.

Windows uses D3D12; Linux uses Wayland and Vulkan. There is no X11, OpenGL or browser platform.
Resource bytes come from the host's `ResourceLoader`; GPUI has no HTTP client.

Font regression tests marked ignored require external fixtures in `SK_TEST_FONT_DIR`
(`ibm-plex-sans/`, `lilex/`, `manrope/`, `roboto-flex/`). Run those tests explicitly
with `--ignored`; the SDK does not bundle these fonts.

Licensed under Apache-2.0; see LICENSE-APACHE and NOTICE.
