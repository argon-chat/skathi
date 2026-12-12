#ifndef SKATHI_RENDER_H
#define SKATHI_RENDER_H

#include "skathi.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef struct skathi_surface skathi_surface;
typedef struct skathi_layer skathi_layer;

enum {
    SKATHI_BGRA = 1,
    SKATHI_WINDOWS_KEYED = 2,
    SKATHI_WINDOWS_FENCE = 4,
    SKATHI_IOSURFACE = 8
};

typedef struct skathi_surface_info {
    uint32_t width, height;
    float scale;
    uint32_t visible;
    uint64_t presented, shown, completed, dropped;
} skathi_surface_info;

typedef struct skathi_texture {
    uint32_t kind;
    uint64_t handle, fence, acquire, release;
} skathi_texture;

/* Keep each successful open alive through all concurrent operations and release
   it once. Handles for the same name share the surface across page reloads.
   Reload or release of the final handle withdraws the image. */
SKATHI_API skathi_result SKATHI_CALL skathi_surface_open(const skathi_handle *handle, skathi_slice name,
                                                        const skathi_surface **out);
SKATHI_API void SKATHI_CALL skathi_surface_release(const skathi_surface *surface);
SKATHI_API void SKATHI_CALL skathi_surface_clear(const skathi_surface *surface);
SKATHI_API skathi_result SKATHI_CALL skathi_surface_info_get(const skathi_surface *surface, skathi_surface_info *out);
SKATHI_API uint32_t SKATHI_CALL skathi_surface_capabilities(const skathi_surface *surface);
/* BGRA8, straight alpha. The producer may reuse the pixels as soon as the call returns. */
SKATHI_API skathi_result SKATHI_CALL skathi_surface_present_bgra(const skathi_surface *surface, skathi_slice pixels,
    uint32_t width, uint32_t height, size_t stride, uint64_t *frame);
/* Check capabilities after the first paint. All OS handles stay the caller's.
   Windows takes a shared NT texture handle and either keyed mutex keys or a
   shared fence handle with wait and signal values. Wait for release before
   writing again. IOSURFACE takes a Mach send right to an immutable image.
   The command buffer retains the image through the asynchronous copy. */
SKATHI_API skathi_result SKATHI_CALL skathi_surface_present_shared(const skathi_surface *surface,
    const skathi_texture *texture, uint64_t *frame);

enum { SKATHI_LAYER_PLACED = 1, SKATHI_LAYER_HIDDEN = 2, SKATHI_LAYER_REMOVED = 3 };
typedef struct skathi_layer_change {
    uint64_t instance, window;
    uint32_t kind, index;
    float bounds[4], clip[4], radii[4], scale, opacity;
} skathi_layer_change;

/* Subscribe in setup. Each paint publishes changed placements in device pixels.
   Poll from any thread. A stopped consumer retains at most 64 recent changes. */
SKATHI_API skathi_result SKATHI_CALL skathi_layer_open(const skathi_context *context, skathi_slice name,
                                                      const skathi_layer **out);
SKATHI_API int32_t SKATHI_CALL skathi_layer_poll(const skathi_layer *layer, skathi_layer_change *out);
SKATHI_API void SKATHI_CALL skathi_layer_release(const skathi_layer *layer);

#ifdef __cplusplus
}
#endif
#endif
