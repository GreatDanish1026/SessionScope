// Drawing the overlay into the game's swapchain images, just before they are presented.
//
// Per device: which queue family each queue comes from, a command pool per
// family, a render pass per image format that keeps the game's picture (load,
// store, present layout in and out), and a small ring of command buffers and
// fences. Per swapchain image: a view, framebuffer and semaphore. On a present
// the overlay (overlay-hook/src/draw.cpp, Dear ImGui) is recorded into the
// presented image and submitted to the presenting queue, waiting on the game's
// semaphores; the present then waits on the layer's semaphore instead.
//
// ImGui's Vulkan backend keeps its function pointers globally, so one device
// per process draws: the first that presents with the overlay shown.
#pragma once

#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

#include <string>
#include <vector>

#include "../../overlay-hook/src/shared.h"

namespace ss {

struct Renderer;

// What to draw this frame.
struct Panel {
    bool visible = false;
    const shared::Block* data = nullptr;  // SessionScope's settings and figures
};

enum class DrawResult { Skipped, Drawn, Failed };

struct DeviceInfo {
    VkInstance instance;
    PFN_vkGetInstanceProcAddr gipa;  // the next layer's, for the instance
    uint32_t api_version;            // the instance's (0: 1.0)
    VkPhysicalDevice gpu;
    VkDevice device;
    PFN_vkGetDeviceProcAddr gdpa;  // the next layer's
    PFN_vkSetDeviceLoaderData set_data;
    std::vector<VkQueueFamilyProperties> families;
};

Renderer* renderer_create(const DeviceInfo& info);
// Waits for the layer's own work and frees everything it made.
void renderer_destroy(Renderer* r);
void renderer_queue(Renderer* r, VkQueue queue, uint32_t family);
void renderer_swapchain_created(Renderer* r, VkSwapchainKHR swapchain, const VkSwapchainCreateInfoKHR& info);
void renderer_swapchain_destroyed(Renderer* r, VkSwapchainKHR swapchain);

// Draws the panel into the image being presented. On Drawn, `wait` is the
// semaphore the present must wait on (in place of the game's).
DrawResult renderer_draw(Renderer* r, VkQueue queue, const VkPresentInfoKHR& info, const Panel& panel,
                         VkSemaphore* wait);

// Measurements since the last call, for the layer's 10 s summary.
std::string renderer_take_stats();

}  // namespace ss
