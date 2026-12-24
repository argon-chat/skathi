// Shaders that read words load gradient stops one by one instead of copying all eight per pixel.
#if defined(SK_WGPU) || defined(SK_VN_DRAWING)
#define SK_LAZY_STOPS
#endif

enum D3dConstant : uint { Globals = 0, Batch = 1 };
enum D3dResource : uint {
    Texture = 0, Instances = 1, Mask = 2, EffectTextures = 3, Content = 7, History = 8,
    Segments = 9, TextBackgrounds = 10, PathCurves = 11, PathPaints = 12, Page = 13, Colors = 14
};
enum NativeSampler : uint { Atlas = 0, Clamp = 1, Repeat = 2 };

enum ShadowInputIndex : uint { Vertices = 0, Shadows = 1, ViewportSize = 2 };
enum QuadInputIndex : uint { Vertices = 0, Quads = 1, ViewportSize = 2 };
enum UnderlineInputIndex : uint { Vertices = 0, Underlines = 1, ViewportSize = 2 };
enum SpriteInputIndex : uint { Vertices = 0, Sprites = 1, ViewportSize = 2, AtlasTextureSize = 3, AtlasTexture = 4 };
enum SurfaceInputIndex : uint {
    Vertices = 0, Surfaces = 1, ViewportSize = 2, TextureSize = 3, YTexture = 4, CbCrTexture = 5
};
enum VnLayerInputIndex : uint {
    Layers = 0, Segments = 1, TextBackgrounds = 2, ViewportSize = 3, Texture = 4, MaskTexture = 5
};
enum PathTileInputIndex : uint { Tiles = 0, Curves = 1, Paints = 2, ViewportSize = 3 };
enum VnMeshInputIndex : uint { Meshes = 0, Points = 1, ViewportSize = 3 };
enum VnDrawingInputIndex : uint {
    Items = 0, Parts = 1, Glyphs = 2, ViewportSize = 3, Chunks = 4, Views = 5,
    GlyphTexture = 6, Image0 = 7, Image1 = 8, Image2 = 9, Image3 = 10
};
enum BackdropInputIndex : uint { Globals = 0, Instances = 1, ViewportSize = 2, Segments = 3, Colors = 14 };
enum BackdropTextureIndex : uint { Processed = 0, Original = 2, Content = 7, History = 8, Page = 13 };

enum WgpuGroup : uint { Globals = 0, Instances = 1, Textures = 2, Mask = 3 };
enum WgpuFrame : uint { Globals = 0, Gamma = 1 };
enum WgpuInstance : uint { Data = 0, YTexture = 1, CbCrTexture = 2, Sampler = 3 };
enum WgpuDrawing : uint { Items = 0, Parts = 1, Glyphs = 2, Chunks = 3, Views = 4 };
enum WgpuDrawingTexture : uint { Glyphs = 0, Sampler = 1, Image0 = 2, Image1 = 3, Image2 = 4, Image3 = 5 };
enum WgpuTexture : uint { Source = 0, Sampler = 1, Content = 7, Page = 10 };
enum WgpuOutput : uint { Params = 0, Scene = 1 };

struct FrameGlobals {
    float4 gamma_ratios;
    float2 viewport_size;
    float grayscale_enhanced_contrast;
    float subpixel_enhanced_contrast;
    uint is_bgr;
    uint extended_range;
    uint2 padding;
};

struct WgpuGlobals {
    float2 viewport_size;
    uint premultiplied_alpha;
    uint path_tile_base;
    uint path_curve_base;
    uint path_paint_base;
    uint vn_mesh_point_base;
    uint pad;
};

struct GammaParams {
    float4 gamma_ratios;
    float grayscale_enhanced_contrast;
    float subpixel_enhanced_contrast;
    uint is_bgr;
    uint _pad;
};

struct Bounds {
    float2 origin;
    float2 size;
};

struct AtlasBounds {
    int2 origin;
    int2 size;
};

struct Corners {
    float top_left;
    float top_right;
    float bottom_right;
    float bottom_left;
};

struct CornerShapes {
    uint top_left;
    uint top_right;
    uint bottom_right;
    uint bottom_left;
};

struct Edges {
    float top;
    float right;
    float bottom;
    float left;
};

struct ContentMask {
    Bounds bounds;
    Corners corner_radii;
    CornerShapes corner_shapes;
};

struct Hsla {
    float h;
    float s;
    float l;
    float a;
};

struct LinearColorStop {
    Hsla color;
    float percentage;
};

struct Background {
    uint tag;
    uint color_space;
    Hsla solid;
    float gradient_angle_or_pattern_height;
#if defined(SK_LAZY_STOPS)
    uint stop_base;
#else
    LinearColorStop colors[8];
#endif
    uint stop_count;
    uint flags;
    float params[4];
    float tile[4];
};

struct AtlasTextureId {
    uint index;
    uint kind;
};

struct AtlasTile {
    AtlasTextureId texture_id;
    uint tile_id;
    uint padding;
    AtlasBounds bounds;
};

struct TransformationMatrix {
    float2 rotation_scale[2];
    float2 translation;
};

struct SurfaceBounds {
    Bounds bounds;
    ContentMask content_mask;
};

struct Quad {
    uint order;
    uint border_style;
    Bounds bounds;
    ContentMask content_mask;
    Background background;
    Hsla border_color;
    Corners corner_radii;
    Edges border_widths;
    TransformationMatrix transformation;
    CornerShapes corner_shapes;
};

struct Shadow {
    uint order;
    float blur_radius;
    Bounds bounds;
    Corners corner_radii;
    ContentMask content_mask;
    Hsla color;
    Bounds shape_bounds;
    Corners shape_corner_radii;
    uint inset;
    uint pad;
    TransformationMatrix transformation;
    Bounds element_bounds;
    CornerShapes corner_shapes;
};

struct Underline {
    uint order;
    uint pad;
    Bounds bounds;
    ContentMask content_mask;
    Hsla color;
    float thickness;
    uint style;
    TransformationMatrix transformation;
};

struct MonochromeSprite {
    uint order;
    uint raw_coverage;
    AtlasTile tile;
    Bounds bounds;
    ContentMask content_mask;
    Hsla color;
    TransformationMatrix transformation;
    uint animation;
    uint pad;
};

struct SubpixelSprite {
    uint order;
    uint pad;
    AtlasTile tile;
    Bounds bounds;
    ContentMask content_mask;
    Hsla color;
    TransformationMatrix transformation;
};

struct PolychromeSprite {
    uint order;
    uint pad;
    AtlasTile tile;
    uint grayscale;
    float opacity;
    Bounds bounds;
    ContentMask content_mask;
    Corners corner_radii;
    TransformationMatrix transformation;
    Hsla tint;
    CornerShapes corner_shapes;
};

struct PathCurve {
    float2 p0;
    float2 p1;
    float2 a;
    float2 b;
    float sign;
    uint pad;
};

struct PathPaint {
    Bounds bounds;
    ContentMask content_mask;
    Background color;
    uint even_odd;
    uint pad;
};

struct PathTile {
    uint paint;
    uint curve_start;
    uint curve_count;
    int backdrop;
    float2 top_left;
    float2 bottom_right;
    float2 reference;
    float2 curves_top_left;
    float2 curves_bottom_right;
};

struct VnMeshPoint {
    float4 color;
    float4 color_du;
    float4 color_dv;
    float2 position;
    float2 du;
    float2 dv;
    float2 pad;
};

struct VnMesh {
    Quad quad;
    uint point_start;
    uint columns;
    uint rows;
    uint subdivisions;
    uint flags;
    uint color_space;
    float light;
    uint tile_columns;
    float2 origin;
    float2 size;
};

struct BackdropBlurRect {
    uint order;
    uint filter_start;
    Bounds bounds;
    ContentMask content_mask;
    Corners corner_radii;
    float blur_radius;
    float opacity;
    Hsla tint;
    CornerShapes corner_shapes;
    uint filter_before;
    uint filter_after;
};

struct EffectQuad {
    uint order;
    uint effect_id;
    Bounds bounds;
    ContentMask content_mask;
    Corners corner_radii;
    float params[32];
    float opacity;
    float time;
    float bleed;
    float backdrop_blur_radius;
    float scale;
    uint flags;
    CornerShapes corner_shapes;
    float backdrop_reach;
    uint pad;
};

struct VnLayer {
    uint order;
    uint group;
    uint segment_start;
    uint segment_count;
    uint fill_rule;
    uint pad[3];
    uint filter_start;
    uint filter_count;
    float filter_light;
    Bounds bounds;
    ContentMask content_mask;
    uint snapshot[2];
    uint flags;
    float opacity;
    float source_rect[4];
    float source_transform[8];
};

struct VnTextBackground {
    Background background;
    Bounds bounds;
    TransformationMatrix inverse;
    float scale_factor;
    float pad;
};

struct VnUnderlay {
    uint order;
    uint sampling;
    AtlasTile tile;
    Bounds bounds;
    Bounds clip;
    Corners corner_radii;
    Bounds content;
    float opacity;
    uint flags;
    uint key[2];
    uint pad[2];
};

struct VnDrawPart {
    float2 offset;
    float opacity;
    uint view;
};

struct VnDrawGlyph {
    uint origin;
    uint size;
    uint raster;
    uint info;
};

struct VnDrawChunk {
    uint start;
    uint count;
};

struct VnDrawView {
    float4 place;
    float4 turn;
    float4 shift;
    float4 clip;
    float4 clip_radii;
    uint4 clip_shapes;
    uint4 flags;
};
