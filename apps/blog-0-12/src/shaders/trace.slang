// A path tracer on inline ray queries. Every pixel follows `render.x` paths a frame through the scene's
// TLAS and averages them into `traced` with the frames before it. `plain` gets the same scene lit the way
// a renderer without rays would: the same lights, no shadows, the sky as the only reflection, no bounced
// light.

import sk.gpu;

static const float PI = 3.14159265;
/// The instance mask of what casts shadows; glass and the lights do not.
static const uint SOLID = 1u;

struct Instance
{
    float4 row0;
    float4 row1;
    float4 row2;
    /// x: material, y: first index, z: 1 for a sphere (exact normals), w: 0.
    uint4 info;
};

struct Material
{
    /// rgb: base colour, a: roughness.
    float4 base;
    /// x: metal, y: glass, z: 1 for the floor's tiles, w: index of refraction.
    float4 kind;
    /// rgb: emitted radiance.
    float4 emission;
};

struct Surface
{
    float3 p;
    float3 n;
    float3 base;
    float3 emission;
    float roughness;
    float metal;
    float glass;
    float ior;
    bool front;
};

uint hashOf(uint x)
{
    uint state = x * 747796405u + 2891336453u;
    uint word = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (word >> 22u) ^ word;
}

float random(inout uint seed)
{
    seed = hashOf(seed);
    return float(seed >> 8u) / 16777216.0;
}

float luminance(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

float3x3 basisAbout(float3 n)
{
    float3 a = abs(n.y) < 0.99 ? float3(0.0, 1.0, 0.0) : float3(1.0, 0.0, 0.0);
    float3 t = normalize(cross(a, n));
    return float3x3(t, cross(n, t), n);
}

float3 cosineDirection(float3 n, float2 u)
{
    float r = sqrt(u.x);
    float a = 2.0 * PI * u.y;
    return normalize(mul(float3(r * cos(a), r * sin(a), sqrt(max(1.0 - u.x, 0.0))), basisAbout(n)));
}

float3 coneDirection(float3 axis, float cosMax, float2 u)
{
    float c = 1.0 - u.x * (1.0 - cosMax);
    float s = sqrt(max(1.0 - c * c, 0.0));
    float a = 2.0 * PI * u.y;
    return normalize(mul(float3(s * cos(a), s * sin(a), c), basisAbout(axis)));
}

float3 ggxHalfVector(float3 n, float alpha, float2 u)
{
    float a2 = alpha * alpha;
    float c = sqrt((1.0 - u.x) / (1.0 + (a2 - 1.0) * u.x));
    float s = sqrt(max(1.0 - c * c, 0.0));
    float phi = 2.0 * PI * u.y;
    return normalize(mul(float3(s * cos(phi), s * sin(phi), c), basisAbout(n)));
}

float smithG1(float nv, float alpha)
{
    float k = alpha * 0.5;
    return nv / (nv * (1.0 - k) + k);
}

float3 fresnel(float3 f0, float vh)
{
    return f0 + (1.0 - f0) * pow(1.0 - saturate(vh), 5.0);
}

float3 specularF0(Surface s)
{
    return lerp(float3(0.04), s.base, s.metal);
}

/// Diffuse plus GGX specular, times the cosine of `l`.
float3 brdfCos(Surface s, float3 v, float3 l)
{
    float nl = dot(s.n, l);
    float nv = dot(s.n, v);
    if (nl <= 0.0 || nv <= 0.0)
        return float3(0.0);
    float3 h = normalize(v + l);
    float nh = saturate(dot(s.n, h));
    float alpha = max(s.roughness * s.roughness, 0.002);
    float a2 = alpha * alpha;
    float d = a2 / (PI * pow(nh * nh * (a2 - 1.0) + 1.0, 2.0));
    float3 f = fresnel(specularF0(s), dot(v, h));
    float3 spec = d * smithG1(nv, alpha) * smithG1(nl, alpha) * f / (4.0 * nv);
    float3 diffuse = (1.0 - f) * (1.0 - s.metal) * s.base / PI * nl;
    return diffuse + spec;
}

bool isMirror(Surface s)
{
    return s.glass > 0.5 || s.roughness < 0.05;
}

float3 floorTiles(float3 p, out float roughness)
{
    float2 cell = floor(p.xz);
    float2 f = abs(frac(p.xz) - 0.5);
    float grout = smoothstep(0.485, 0.495, max(f.x, f.y));
    float tile = float(hashOf(uint(int(cell.x) + 4096) * 9781u + uint(int(cell.y) + 4096))) / 4294967296.0;
    float fade = saturate(length(p.xz) / 40.0);
    roughness = lerp(0.1 + tile * 0.12, 0.45, grout);
    float3 tone = lerp(float3(0.1, 0.095, 0.11), float3(0.15, 0.14, 0.16), tile);
    return lerp(lerp(tone, float3(0.03), grout), float3(0.12), fade);
}

[SkWorkgroup(8, 8)]
struct Trace : IComputeKernel
{
    RaytracingAccelerationStructure scene;
    StructuredBuffer<float> vertices;
    StructuredBuffer<uint> indices;
    StructuredBuffer<Instance> instances;
    StructuredBuffer<Material> materials;
    RWStructuredBuffer<float4> traced;
    RWStructuredBuffer<float4> plain;

    /// xyz: camera position, w: lens radius.
    float4 eye;
    /// xyz: view direction, w: focus distance.
    float4 forward;
    /// The image's half width and half height at distance 1, along the camera's axes.
    float4 right;
    float4 up;
    /// xyz: toward the sun, w: cosine of the sun's angular radius.
    float4 sun;
    /// rgb: the sun's irradiance, w: the sky's brightness.
    float4 sunColor;
    /// Two glowing spheres: xyz centre, w radius; and their radiance.
    float4 orbA;
    float4 orbAColor;
    float4 orbB;
    float4 orbBColor;
    /// The softbox: centre, half edges, radiance.
    float4 boxCenter;
    float4 boxU;
    float4 boxV;
    float4 boxColor;
    /// x, y: image size, z: frame seed, w: frames already averaged.
    float4 frame;
    /// x: bounces, y: shadows, z: reflections, w: global illumination (1 = on).
    float4 options;
    /// x: paths per pixel.
    float4 render;

    float3 sky(float3 d, bool withSun)
    {
        float y = d.y;
        float3 c = float3(0.008, 0.01, 0.03) + float3(0.2, 0.09, 0.16) * exp(-max(y, 0.0) * 7.0);
        if (y < 0.0)
            c = lerp(c, float3(0.01, 0.009, 0.014), saturate(-y * 6.0));
        c *= sunColor.w;
        if (withSun && dot(d, sun.xyz) > sun.w)
            c += sunColor.rgb / (2.0 * PI * (1.0 - sun.w));
        return c;
    }

    bool closest(float3 o, float3 d, out Surface s)
    {
        RayDesc ray;
        ray.Origin = o;
        ray.Direction = d;
        ray.TMin = 0.0;
        ray.TMax = 1000.0;
        RayQuery<RAY_FLAG_NONE> query;
        query.TraceRayInline(scene, RAY_FLAG_FORCE_OPAQUE, 0xff, ray);
        query.Proceed();
        s = (Surface)0;
        if (query.CommittedStatus() != COMMITTED_TRIANGLE_HIT)
            return false;
        Instance inst = instances[query.CommittedInstanceID()];
        uint first = inst.info.y + query.CommittedPrimitiveIndex() * 3u;
        float2 b = query.CommittedTriangleBarycentrics();
        float3 w = float3(1.0 - b.x - b.y, b.x, b.y);
        float3 n = float3(0.0);
        for (uint k = 0u; k < 3u; k++)
        {
            uint v = indices[first + k] * 6u;
            n += float3(vertices[v + 3u], vertices[v + 4u], vertices[v + 5u]) * w[k];
        }
        s.p = o + d * query.CommittedRayT();
        float3 centre = float3(inst.row0.w, inst.row1.w, inst.row2.w);
        if (inst.info.z == 1u)
            n = s.p - centre;
        else
            n = mul(float3x3(inst.row0.xyz, inst.row1.xyz, inst.row2.xyz), n);
        n = normalize(n);
        s.front = dot(n, d) < 0.0;
        s.n = s.front ? n : -n;

        Material m = materials[inst.info.x];
        s.base = m.base.rgb;
        s.roughness = m.base.a;
        s.metal = m.kind.x;
        s.glass = m.kind.y;
        s.ior = m.kind.w;
        // A light is hottest where it faces the viewer, which makes a glowing ball read as a ball; on
        // average over its disc it gives what NEE assumes.
        s.emission = s.front ? m.emission.rgb * lerp(0.2, 1.4, dot(s.n, -d)) : float3(0.0);
        if (m.kind.z > 0.5)
            s.base = floorTiles(s.p, s.roughness);
        return true;
    }

    bool visible(float3 o, float3 d, float reach)
    {
        if (options.y < 0.5)
            return true;
        RayDesc ray;
        ray.Origin = o;
        ray.Direction = d;
        ray.TMin = 0.0;
        ray.TMax = reach;
        RayQuery<RAY_FLAG_NONE> query;
        query.TraceRayInline(scene, RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH | RAY_FLAG_FORCE_OPAQUE, SOLID, ray);
        query.Proceed();
        return query.CommittedStatus() != COMMITTED_TRIANGLE_HIT;
    }

    float3 orbLight(Surface s, float3 v, float3 o, float4 orb, float3 radiance, float2 u)
    {
        float3 toOrb = orb.xyz - s.p;
        float dist2 = dot(toOrb, toOrb);
        float cosMax = sqrt(max(1.0 - orb.w * orb.w / dist2, 0.0));
        float3 l = coneDirection(toOrb * rsqrt(dist2), cosMax, u);
        float3 f = brdfCos(s, v, l);
        if (all(f == 0.0) || !visible(o, l, sqrt(dist2) - orb.w))
            return float3(0.0);
        return radiance * f * (2.0 * PI * (1.0 - cosMax));
    }

    float3 boxLight(Surface s, float3 v, float3 o, float2 u)
    {
        float3 q = boxCenter.xyz + boxU.xyz * (u.x * 2.0 - 1.0) + boxV.xyz * (u.y * 2.0 - 1.0);
        float3 toQ = q - s.p;
        float dist2 = dot(toQ, toQ);
        float3 l = toQ * rsqrt(dist2);
        float3 boxN = normalize(cross(boxU.xyz, boxV.xyz));
        float cosL = -dot(l, boxN);
        if (cosL <= 0.0)
            return float3(0.0);
        float3 f = brdfCos(s, v, l);
        if (all(f == 0.0) || !visible(o, l, sqrt(dist2) - 0.01))
            return float3(0.0);
        float area = 4.0 * length(boxU.xyz) * length(boxV.xyz);
        return boxColor.rgb * f * cosL * area / dist2;
    }

    /// Light arriving straight from the sun, the orbs and the softbox, each sampled once.
    float3 direct(Surface s, float3 v, inout uint seed)
    {
        float3 o = s.p + s.n * 0.002;
        float2 u = float2(random(seed), random(seed));
        float3 l = coneDirection(sun.xyz, sun.w, u);
        float3 sum = float3(0.0);
        float3 f = brdfCos(s, v, l);
        if (any(f > 0.0) && visible(o, l, 1000.0))
            sum += sunColor.rgb * f;
        sum += orbLight(s, v, o, orbA, orbAColor.rgb, float2(random(seed), random(seed)));
        sum += orbLight(s, v, o, orbB, orbBColor.rgb, float2(random(seed), random(seed)));
        sum += boxLight(s, v, o, float2(random(seed), random(seed)));
        return sum;
    }

    float3 path(float3 o, float3 d, inout uint seed)
    {
        float3 radiance = float3(0.0);
        float3 weight = float3(1.0);
        bool mirrored = true;
        // Light that reached a rough surface through glass or a mirror is a caustic, which these paths
        // find only by chance: capped, it adds a glow instead of sparkles.
        float cap = 1e6;
        uint bounces = uint(options.x);
        for (uint depth = 0u; depth <= bounces; depth++)
        {
            Surface s;
            if (!closest(o, d, s))
            {
                radiance += min(weight * sky(d, mirrored), float3(cap));
                break;
            }
            if (mirrored || depth == 0u)
                radiance += min(weight * s.emission, float3(cap));
            if (any(s.emission > 0.0))
                break;
            float3 v = -d;
            if (!isMirror(s))
            {
                radiance += min(weight * direct(s, v, seed), float3(cap));
                cap = 4.0;
            }
            if (depth == bounces)
                break;

            float2 u = float2(random(seed), random(seed));
            if (s.glass > 0.5)
            {
                float eta = s.front ? 1.0 / s.ior : s.ior;
                float cosI = dot(v, s.n);
                float f0 = pow((1.0 - s.ior) / (1.0 + s.ior), 2.0);
                float f = f0 + (1.0 - f0) * pow(1.0 - cosI, 5.0);
                float3 t = refract(d, s.n, eta);
                if (options.z < 0.5)
                {
                    radiance += weight * lerp(s.base * sky(d, false), sky(reflect(d, s.n), false), f);
                    break;
                }
                if (u.x < f || all(t == 0.0))
                {
                    d = reflect(d, s.n);
                    o = s.p + s.n * 0.002;
                }
                else
                {
                    d = normalize(t);
                    o = s.p - s.n * 0.002;
                    if (s.front)
                        weight *= s.base;
                }
                mirrored = true;
                continue;
            }

            float nv = max(dot(s.n, v), 1e-4);
            float3 f0 = specularF0(s);
            float3 fv = fresnel(f0, nv);
            float pSpec = s.metal > 0.5 ? 1.0 : clamp(luminance(fv) * 2.0, 0.1, 0.9);
            if (random(seed) < pSpec)
            {
                if (options.z < 0.5)
                {
                    if (isMirror(s) || s.metal > 0.5)
                        radiance += weight * fv * sky(reflect(d, s.n), false);
                    break;
                }
                mirrored = isMirror(s);
                if (mirrored)
                {
                    weight *= fv / pSpec;
                    d = reflect(d, s.n);
                }
                else
                {
                    float alpha = s.roughness * s.roughness;
                    float3 h = ggxHalfVector(s.n, alpha, u);
                    float3 l = reflect(d, h);
                    float nl = dot(s.n, l);
                    if (nl <= 0.0)
                        break;
                    float vh = saturate(dot(v, h));
                    float nh = max(dot(s.n, h), 1e-4);
                    weight *= fresnel(f0, vh) * smithG1(nv, alpha) * smithG1(nl, alpha) * vh / (nv * nh * pSpec);
                    d = l;
                }
            }
            else
            {
                if (options.w < 0.5)
                {
                    radiance += weight * (1.0 - fv) * s.base * sky(s.n * 0.5 + float3(0.0, 0.5, 0.0), false) * 0.35;
                    break;
                }
                weight *= (1.0 - fv) * (1.0 - s.metal) * s.base / (1.0 - pSpec);
                d = cosineDirection(s.n, u);
                mirrored = false;
            }
            o = s.p + s.n * 0.002;
            if (depth >= 2u)
            {
                float keep = clamp(max(weight.r, max(weight.g, weight.b)), 0.05, 0.95);
                if (random(seed) > keep)
                    break;
                weight /= keep;
            }
        }
        return radiance;
    }

    float3 pointLight(Surface s, float3 v, float3 at, float3 power)
    {
        float3 toL = at - s.p;
        float d2 = max(dot(toL, toL), 0.05);
        return power * brdfCos(s, v, toL * rsqrt(d2)) / d2;
    }

    /// The pixel without rays past the first opaque hit: glass is see-through without bending light, as
    /// alpha blending draws it.
    float3 flat(float3 o, float3 d)
    {
        Surface s;
        float3 tint = float3(1.0);
        float3 glare = float3(0.0);
        for (uint layer = 0u; layer < 4u; layer++)
        {
            if (!closest(o, d, s))
                return glare + tint * sky(d, true);
            if (s.glass < 0.5)
                break;
            float f = 0.04 + 0.96 * pow(1.0 - dot(-d, s.n), 5.0);
            glare += tint * f * sky(reflect(d, s.n), false);
            tint *= (1.0 - f) * (s.front ? s.base : float3(1.0));
            o = s.p + d * 0.002;
        }
        return glare + tint * lit(s, d);
    }

    float3 lit(Surface s, float3 d)
    {
        if (any(s.emission > 0.0))
            return s.emission;
        float3 v = -d;
        float3 r = reflect(d, s.n);
        float3 c = sunColor.rgb * brdfCos(s, v, sun.xyz);
        float3 boxN = normalize(cross(boxU.xyz, boxV.xyz));
        float area = 4.0 * length(boxU.xyz) * length(boxV.xyz);
        c += pointLight(s, v, orbA.xyz, orbAColor.rgb * PI * orbA.w * orbA.w);
        c += pointLight(s, v, orbB.xyz, orbBColor.rgb * PI * orbB.w * orbB.w);
        c += pointLight(s, v, boxCenter.xyz - boxN * 0.1, boxColor.rgb * area * 0.5);
        float3 fv = fresnel(specularF0(s), dot(v, s.n));
        c += (1.0 - fv) * (1.0 - s.metal) * s.base * sky(s.n * 0.5 + float3(0.0, 0.5, 0.0), false) * 0.35;
        c += fv * sky(r, false) * (s.metal > 0.5 ? 1.0 : 1.0 - s.roughness);
        return c;
    }

    void run(uint3 id)
    {
        uint2 size = uint2(frame.xy);
        if (id.x >= size.x || id.y >= size.y)
            return;
        uint index = id.y * size.x + id.x;
        uint seed = hashOf(id.x + hashOf(id.y + hashOf(uint(frame.z))));
        float3 axisX = normalize(right.xyz);
        float3 axisY = normalize(up.xyz);

        uint count = max(uint(render.x), 1u);
        float3 sum = float3(0.0);
        float3 pinhole = float3(0.0);
        for (uint i = 0u; i < count; i++)
        {
            float2 px = float2(id.xy) + float2(random(seed), random(seed));
            float2 ndc = float2(px.x / frame.x * 2.0 - 1.0, 1.0 - px.y / frame.y * 2.0);
            float3 d = normalize(forward.xyz + right.xyz * ndc.x + up.xyz * ndc.y);
            float3 focus = eye.xyz + d * (forward.w / dot(d, forward.xyz));
            float a = random(seed) * 2.0 * PI;
            float2 lens = float2(cos(a), sin(a)) * sqrt(random(seed)) * eye.w;
            float3 o = eye.xyz + axisX * lens.x + axisY * lens.y;
            sum += path(o, normalize(focus - o), seed);
            if (i == 0u)
                pinhole = flat(eye.xyz, d);
        }
        float3 now = sum / float(count);
        float n = frame.w;
        traced[index] = n < 0.5 ? float4(now, 1.0) : float4(lerp(traced[index].rgb, now, 1.0 / (n + 1.0)), 1.0);
        plain[index] = n < 0.5 ? float4(pinhole, 1.0) : float4(lerp(plain[index].rgb, pinhole, 1.0 / (n + 1.0)), 1.0);
    }
};
