// Colour output of the ImGui pixel shaders (SessionScope change to the vendored DX11/DX12
// backends: they compile OverlayPixelShader() instead of their own).
//
// ImGui's colours are sRGB, as on the web page. On an HDR swap chain they are converted so the
// overlay looks as it does on the desktop: linear scRGB (FP16, 1.0 = 80 nits) or HDR10 (PQ,
// BT.2020), with white at Windows' SDR content brightness for that display.
#pragma once

enum class OutputMode { Sdr = 0, ScRgb = 1, Hdr10 = 2 };

void SetOverlayOutput(OutputMode mode, float paper_white_nits);
// HLSL source of the pixel shader for the current output; register syntax for DX12 when asked.
const char* OverlayPixelShader(bool registers);
