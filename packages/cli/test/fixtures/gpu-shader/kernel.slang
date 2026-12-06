import sk.gpu;
import sk.gpu.grid;

static const int TILE = 8;

struct Rule
{
    [SkDefault("3")] uint born;
    [SkDefault("2")] uint survives;
};

[SkWorkgroup(TILE, TILE)]
struct Life : IComputeKernel
{
    StructuredBuffer<uint> from;
    RWStructuredBuffer<uint> to;
    uint2 size;
    ConstantBuffer<Rule> rule;

    void run(uint3 id)
    {
        if (!inGrid(id.xy, size))
            return;
        uint alive = 0;
        for (int y = -1; y <= 1; y++)
            for (int x = -1; x <= 1; x++)
                if (x != 0 || y != 0)
                    alive += from[gridIndex(wrapCell(int2(id.xy) + int2(x, y), size), size)];
        uint self = from[gridIndex(id.xy, size)];
        to[gridIndex(id.xy, size)] = alive == rule.born || (self == 1 && alive == rule.survives) ? 1 : 0;
    }
};
