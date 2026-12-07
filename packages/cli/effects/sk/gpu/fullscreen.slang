// sk.gpu.fullscreen — one triangle over the whole target, for a stage that shades every pixel.
//
//     import sk.gpu;
//     import sk.gpu.fullscreen;
//
//     [SkShader("vertex")]
//     FullscreenVarying cover(uint id : SV_VertexID) { return fullscreenVertex(id); }
//
// Draw it with `draw(3)` and no vertex buffers. An `IFullscreenPass` has this stage written for
// it; write it yourself for a fragment stage of your own, one with several colour targets say.

module "sk.gpu.fullscreen";

/// What the fullscreen vertex stage hands its fragment stage.
public struct FullscreenVarying
{
    public float4 position : SV_Position;
    /// 0..1 across the target, (0, 0) at its top-left corner, as texture coordinates run.
    public float2 uv;
};

/// Corner `vertexIndex` (0, 1 or 2) of a triangle that covers the target: (-1, 1), (-1, -3) and
/// (3, 1) in clip space, so the target is the quarter of it where `uv` runs 0..1.
public FullscreenVarying fullscreenVertex(uint vertexIndex)
{
    FullscreenVarying o;
    o.uv = float2(float(vertexIndex & 2u), float((vertexIndex << 1u) & 2u));
    o.position = float4(o.uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}
