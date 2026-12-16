// Shared memory between SessionScope (writer of settings and figures) and the in-game overlay DLL
// (writer of its own state). Must match src-tauri/src/ingame.rs `Block` byte for byte.
// The Linux Vulkan layer (linux-layer/) uses the same block.
//
// Name: Local\SessionScopeOverlay-<game pid>. SessionScope creates it before loading the DLL.
// On Linux: /dev/shm/sessionscope-overlay-<game pid>, created by SessionScope while it follows the
// game and removed when it stops; the layer opens it.
// Figures are published with a sequence lock: `seq` is odd while SessionScope writes; a reader
// copies the block and keeps the copy only if `seq` was even and unchanged around the copy.
#pragma once
#include <cstdint>

namespace shared {

constexpr uint32_t kMagic = 0x564F5353;  // "SSOV"
constexpr uint32_t kVersion = 1;
constexpr int kFrames = 180;

enum Value : int {
    Fps, FrameMs, Low1, GpuPct, GpuTemp, GpuPower, CpuPct, CpuTemp, CpuMaxCore,
    VramUsedMb, VramTotalMb, RamUsedMb, RamTotalMb, kValues
};
enum Flag : uint32_t { Visible = 1 };
enum Show : uint8_t { Graph = 1, Lows = 2, Gpu = 4, Cpu = 8, Memory = 16 };
// corner: 0 top-left, 1 top-center, 2 top-right, 3 bottom-left, 4 bottom-center, 5 bottom-right
// size: 0 small, 1 medium, 2 large; layout: 0 full, 1 compact
enum DllState : uint32_t { Loaded = 1, Hooked = 2, Drawing = 3, Failed = 4 };
// dll_api: 11 or 12 (the DLL's Direct3D), 1 for Vulkan (the Linux layer).

#pragma pack(push, 4)
struct Block {
    uint32_t magic;
    uint32_t version;
    volatile uint32_t seq;
    uint32_t flags;
    uint64_t updated_ms;        // SessionScope's clock (ms since 1970) at the last write
    uint8_t corner, size, layout, show;
    float opacity;              // backdrop, 0..1
    float ui_scale;             // Windows display scale of the game's monitor (3.0 = 300%)
    uint32_t screen_height;     // that monitor's height (px); 0 = unknown
    float values[kValues];      // NaN = not known
    uint32_t frame_count;       // valid entries of frames, oldest first
    float frames[kFrames];      // frame times (ms)
    char name[128];             // game name, UTF-8, NUL-terminated
    char gpu_limit[32];         // e.g. "power limited", UTF-8, may be empty
#ifdef _WIN32
    wchar_t log_dir[260];       // SessionScope's data folder (the DLL's log goes there)
#else
    char16_t log_dir[260];      // the same, UTF-16 (wchar_t is 4 bytes on Linux; unused by the layer)
#endif
    // Written by the DLL:
    volatile uint32_t dll_state;
    volatile uint32_t dll_frames;  // frames drawn (wraps)
    uint32_t dll_api;              // 11 or 12
    uint32_t dll_format;           // DXGI_FORMAT of the back buffer
};
#pragma pack(pop)

static_assert(sizeof(Block) == 1512, "Block layout changed: update ingame.rs too");

}  // namespace shared
