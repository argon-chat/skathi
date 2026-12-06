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
/// clamped WITH an advisory, never dropped.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkRangeAttribute
{
    public float lo;
    public float hi;
};

/// The CSS argument is a `<color>`. Only legal on a `float4`; the four
/// channels arrive as straight-alpha RGBA in 0..1.
[__AttributeUsage(_AttributeTargets.Var)]
public struct SkColorAttribute
{
};
