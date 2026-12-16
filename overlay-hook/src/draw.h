#pragma once
#include <cstddef>

#include "shared.h"

// A font file in memory (the Linux layer builds its fonts in).
struct FontData {
    const unsigned char* data;
    size_t size;
};

// Fonts and style, once per ImGui context. `fonts` are regular, semibold and bold; without them
// (Windows) the system's Segoe UI is used.
void DrawSetup(const FontData* fonts = nullptr);
// Builds this frame's overlay (ImGui::NewFrame .. ImGui::Render) for a back buffer of this size
// from a consistent copy of the shared block. Mirrors src/overlay/OverlayPanel.jsx.
void DrawFrame(float width, float height, const shared::Block& data);
// Sample figures (the Settings preview's) for running without SessionScope (development).
void SampleBlock(shared::Block& out);
