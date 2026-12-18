float4 finalColor(float4 color, RenderContext ctx) {
    return float4(color.bgr * ctx.params[0].xyz + ctx.params[3].www * color.a, color.a);
}
