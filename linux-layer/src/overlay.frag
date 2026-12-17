// The overlay's fragment shader: ImGui's own, plus the colour conversion of
// overlay-hook/src/hdr.cpp (the Windows DLL's pixel shader). Keep the two in step.
//
// ImGui's colours are sRGB values, as on the page. On an HDR swapchain they are
// converted so the overlay looks as it does on the desktop: linear scRGB (FP16,
// 1.0 = 80 nits) or HDR10 (PQ, BT.2020), white at WHITE nits. The layer sets
// MODE and WHITE as specialisation constants when ImGui makes its pipeline.
//
// Built into the layer by the Makefile: glslangValidator -V --vn ss_overlay_frag
#version 450 core

layout(constant_id = 0) const int MODE = 0;  // 0 SDR (as written), 1 scRGB, 2 HDR10
layout(constant_id = 1) const float WHITE = 203.0;

layout(location = 0) out vec4 fColor;
layout(set = 0, binding = 0) uniform sampler2D sTexture;
layout(location = 0) in struct {
    vec4 Color;
    vec2 UV;
} In;

vec3 SrgbToLinear(vec3 c) {
    return mix(c / 12.92, pow((c + 0.055) / 1.055, vec3(2.4)), greaterThan(c, vec3(0.04045)));
}

vec3 Pq(vec3 nits) {
    const float m1 = 0.1593017578125, m2 = 78.84375, c1 = 0.8359375, c2 = 18.8515625, c3 = 18.6875;
    vec3 y = pow(clamp(nits / 10000.0, 0.0, 1.0), vec3(m1));
    return pow((c1 + c2 * y) / (1.0 + c3 * y), vec3(m2));
}

void main() {
    vec4 c = In.Color * texture(sTexture, In.UV.st);
    if (MODE == 1) {
        c.rgb = SrgbToLinear(c.rgb) * (WHITE / 80.0);
    } else if (MODE == 2) {
        // BT.709 -> BT.2020 (GLSL matrices are given column by column).
        const mat3 to2020 = mat3(0.6274040, 0.0690970, 0.0163916,
                                 0.3292820, 0.9195400, 0.0880132,
                                 0.0433136, 0.0113612, 0.8955950);
        c.rgb = Pq(to2020 * SrgbToLinear(c.rgb) * WHITE);
    }
    fColor = c;
}
