// sk.attributes — field attributes shared by CSS effects (`import sk;`) and
// window.gpu shaders (`import sk.gpu;`); both re-export this module.

module "sk.attributes";

/// The parameter's default, written the way it would be written in CSS:
/// `"1.5"`, `"0 0.5"`, `"#7fd4ff"`, `"#ffffff28"`.
///
/// A STRING rather than floats on purpose: Slang attribute structs have a
/// fixed field list, so a numeric spelling would need one attribute per arity
/// (`SkDefault`, `SkDefault2`, `SkDefault3`, `SkDefault4`). One string covers
/// every arity AND lets a colour default be written as a hex literal.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkDefaultAttribute
{
    public string value;
};

/// Inclusive clamp for a scalar parameter. Out-of-range CSS values are
/// clamped WITH an advisory, never dropped. In a window.gpu shader it is a
/// hint for tools on a scalar or vector field, per component; bounds on an
/// integer field are whole numbers.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkRangeAttribute
{
    public float lo;
    public float hi;
};

/// The CSS argument is a `<color>`. Only legal on a `float4`; the four
/// channels arrive as straight-alpha RGBA in 0..1. In a window.gpu shader it
/// marks a `float3` (RGB) or `float4` (RGBA) field, the only fields whose
/// `[SkDefault]` may be a hex colour, `#rgb`/`#rrggbb` on a `float3`.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkColorAttribute
{
};
