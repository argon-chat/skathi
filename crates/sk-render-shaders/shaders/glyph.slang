// Adapted from Microsoft Terminal's dwrite.hlsl, copyright Microsoft Corporation, MIT.
float3 correct_glyph(float3 coverage, float3 color, uint mode) {
    color = saturate(color);
    float brightness = dot(color, float3(0.30, 0.59, 0.11));
    float multiplier = saturate(4.0 * (0.75 - brightness));
    if (mode == 2u) {
        float luminance = dot(srgb_to_linear(color), float3(0.2126, 0.7152, 0.0722));
        multiplier = 1.0 + 0.86 * (floor(4.0 * luminance + 0.5) / 4.0);
    }
#if defined(SK_SUBPIXEL_SPRITE)
    float contrast = SK_GAMMA.subpixel_enhanced_contrast * multiplier;
    float3 b = color;
#else
    float contrast = SK_GAMMA.grayscale_enhanced_contrast * multiplier;
    float3 b = brightness;
#endif
    float3 a = coverage * (contrast + 1.0) / (coverage * contrast + 1.0);
    float4 gamma_ratios = SK_GAMMA.gamma_ratios;
    float3 correction = (gamma_ratios.x * b + gamma_ratios.y) * a + (gamma_ratios.z * b + gamma_ratios.w);
    return a + a * (1.0 - a) * correction;
}
