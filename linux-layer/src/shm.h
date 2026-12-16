// Shared memory between the SessionScope Vulkan layer (writer, in the game)
// and SessionScope (reader). One block per game process:
// /dev/shm/sessionscope-<pid>, a Header followed by `capacity` Frames used as
// a ring. The layer writes frame i at index i % capacity and then publishes
// `written = i + 1` (release). A reader takes `written` (acquire), copies the
// frames it has not seen (at most capacity back), then reads `written` again:
// frames older than written_after - capacity may have been overwritten while
// it copied and are dropped.
//
// Little-endian, fixed sizes; the Rust reader mirrors this layout. Bump
// kVersion on any change.
#pragma once

#include <atomic>
#include <cstdint>

namespace ss {

constexpr char kMagic[8] = {'S', 'S', 'L', 'A', 'Y', 'E', 'R', '1'};
constexpr uint32_t kVersion = 1;
constexpr uint32_t kCapacity = 8192;  // ~34 s at 240 fps; the app reads every 100 ms

struct Frame {
    uint64_t present_ns;  // CLOCK_MONOTONIC when the game called vkQueuePresentKHR
    uint32_t swapchain;   // the layer's own swapchain number (1, 2, ...)
    uint32_t flags;       // reserved
};
static_assert(sizeof(Frame) == 16, "Frame layout");

struct Header {
    char magic[8];  // written last: a reader ignores the block until it is set
    uint32_t version;
    uint32_t header_size;
    uint32_t frame_size;
    uint32_t capacity;
    uint32_t pid;
    uint32_t reserved0;
    uint64_t start_ns;
    // Latest swapchain created (0 until then)
    uint32_t width, height, format, color_space, present_mode;
    uint32_t reserved1;
    char exe[256];           // /proc/self/exe (wine-preloader for Proton games)
    char argv0[256];         // argv[0]: the Windows exe path under Proton
    char steam_app_id[16];   // SteamAppId / STEAM_COMPAT_APP_ID, empty outside Steam
    uint8_t reserved2[64];
    std::atomic<uint64_t> written;  // frames written so far
};
static_assert(sizeof(std::atomic<uint64_t>) == 8, "atomic size");

}  // namespace ss
