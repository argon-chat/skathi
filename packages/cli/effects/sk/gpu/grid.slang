// sk.gpu.grid — cells of a 2D or 3D grid and their places in a buffer, for compute over a grid.
//
//     import sk.gpu;
//     import sk.gpu.grid;
//
//     [SkWorkgroup(8, 8)]
//     struct Step : IComputeKernel {
//         RWStructuredBuffer<float> cells;
//         uint2 size;
//         void run(uint3 id) {
//             if (!inGrid(id.xy, size)) return;
//             cells[gridIndex(id.xy, size)] = ...;
//         }
//     }
//
// Grids are row-major, x fastest.

module "sk.gpu.grid";

/// Where `cell` is in a grid of `size`, as an index into a buffer: `y * width + x`.
public uint gridIndex(uint2 cell, uint2 size)
{
    return cell.y * size.x + cell.x;
}

/// Where `cell` is in a grid of `size`, as an index into a buffer: `(z * height + y) * width + x`.
public uint gridIndex(uint3 cell, uint3 size)
{
    return (cell.z * size.y + cell.y) * size.x + cell.x;
}

/// The cell at `index` of a grid of `size`.
public uint2 gridCell(uint index, uint2 size)
{
    return uint2(index % size.x, index / size.x);
}

/// The cell at `index` of a grid of `size`.
public uint3 gridCell(uint index, uint3 size)
{
    return uint3(index % size.x, (index / size.x) % size.y, index / (size.x * size.y));
}

/// Whether `cell` is in a grid of `size`. A kernel runs whole workgroups, so where the grid is not
/// a multiple of the workgroup size the last ones reach past it.
public bool inGrid(uint2 cell, uint2 size)
{
    return all(cell < size);
}

/// Whether `cell` is in a grid of `size`.
public bool inGrid(uint3 cell, uint3 size)
{
    return all(cell < size);
}

/// The centre of `cell` in 0..1 across a grid of `size`: where to sample a texture of the grid's size.
public float2 cellUv(uint2 cell, uint2 size)
{
    return (float2(cell) + 0.5) / float2(size);
}

/// The centre of `cell` in 0..1 across a grid of `size`.
public float3 cellUv(uint3 cell, uint3 size)
{
    return (float3(cell) + 0.5) / float3(size);
}

/// `cell` wrapped onto a ring of `size` cells: -1 is the last. For the neighbours of a cell on a
/// row without ends, such as angles around a circle.
public uint wrapCell(int cell, uint size)
{
    int s = int(size);
    return uint(((cell % s) + s) % s);
}

/// `cell` wrapped onto a grid of `size` as onto a torus: (-1, 0) is the last cell of the first
/// row. For the neighbours of a cell on a grid without edges.
public uint2 wrapCell(int2 cell, uint2 size)
{
    int2 s = int2(size);
    return uint2(((cell % s) + s) % s);
}

/// `cell` wrapped onto a grid of `size` as onto a torus.
public uint3 wrapCell(int3 cell, uint3 size)
{
    int3 s = int3(size);
    return uint3(((cell % s) + s) % s);
}

/// `cell` held inside a row of `size` cells: a neighbour past an end is the cell at it.
public uint clampCell(int cell, uint size)
{
    return uint(clamp(cell, 0, int(size) - 1));
}

/// `cell` held inside a grid of `size`: a neighbour past the edge is the cell on it.
public uint2 clampCell(int2 cell, uint2 size)
{
    return uint2(clamp(cell, int2(0, 0), int2(size) - 1));
}

/// `cell` held inside a grid of `size`.
public uint3 clampCell(int3 cell, uint3 size)
{
    return uint3(clamp(cell, int3(0, 0, 0), int3(size) - 1));
}
