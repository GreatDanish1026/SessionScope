#pragma once
#include <dxgiformat.h>

#include "shared.h"

// Fonts and style, once per ImGui context.
void DrawSetup();
// Builds this frame's overlay (ImGui::NewFrame .. ImGui::Render) for a back buffer of this size
// from a consistent copy of the shared block. Mirrors src/overlay/OverlayPanel.jsx.
void DrawFrame(float width, float height, DXGI_FORMAT format, const shared::Block& data);
// Sample figures (the Settings preview's) for running without SessionScope (development).
void SampleBlock(shared::Block& out);
