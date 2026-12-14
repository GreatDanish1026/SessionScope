#include "hdr.h"

#include <cstdio>
#include <string>

namespace {
OutputMode g_mode = OutputMode::Sdr;
float g_white = 203.0f;
std::string g_source;
}  // namespace

void SetOverlayOutput(OutputMode mode, float paper_white_nits) {
    g_mode = mode;
    g_white = paper_white_nits;
}

const char* OverlayPixelShader(bool registers) {
    char head[160];
    std::snprintf(head, sizeof(head), "#define MODE %d\n#define WHITE %.3f\n", int(g_mode), g_white);
    g_source = head;
    g_source += registers ? "SamplerState sampler0 : register(s0);\nTexture2D texture0 : register(t0);\n"
                          : "sampler sampler0;\nTexture2D texture0;\n";
    g_source += R"(
struct PS_INPUT { float4 pos : SV_POSITION; float4 col : COLOR0; float2 uv : TEXCOORD0; };

float3 SrgbToLinear(float3 c) {
    return c <= 0.04045 ? c / 12.92 : pow(abs((c + 0.055) / 1.055), 2.4);
}

float3 Pq(float3 nits) {
    const float m1 = 0.1593017578125, m2 = 78.84375, c1 = 0.8359375, c2 = 18.8515625, c3 = 18.6875;
    float3 y = pow(saturate(nits / 10000.0), m1);
    return pow((c1 + c2 * y) / (1.0 + c3 * y), m2);
}

float4 main(PS_INPUT input) : SV_Target {
    float4 c = input.col * texture0.Sample(sampler0, input.uv);
#if MODE == 1
    c.rgb = SrgbToLinear(c.rgb) * (WHITE / 80.0);
#elif MODE == 2
    float3 lin = SrgbToLinear(c.rgb);
    const float3x3 to2020 = {
        0.6274040, 0.3292820, 0.0433136,
        0.0690970, 0.9195400, 0.0113612,
        0.0163916, 0.0880132, 0.8955950 };
    c.rgb = Pq(mul(to2020, lin) * WHITE);
#endif
    return c;
}
)";
    return g_source.c_str();
}
