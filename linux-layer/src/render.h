// Drawing into the game's swapchain images, just before they are presented.
//
// Per device: which queue family each queue comes from, a command pool per
// family. Per swapchain: a render pass that keeps the game's picture (load,
// store, present layout in and out) and per image a view, framebuffer,
// command buffer, fence and semaphore. On a present the overlay is recorded
// into the presented image and submitted to the presenting queue, waiting on
// the game's semaphores; the present then waits on ours instead.
#pragma once

#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

#include <vector>

namespace ss {

struct Renderer;

// What to draw this frame.
struct Panel {
    bool visible = false;
    uint8_t corner = 0;  // shared.h: 0 top-left .. 5 bottom-right
};

enum class DrawResult { Skipped, Drawn, Failed };

Renderer* renderer_create(VkDevice device, PFN_vkGetDeviceProcAddr gdpa, PFN_vkSetDeviceLoaderData set_data,
                          std::vector<VkQueueFamilyProperties> families);
// Waits for the layer's own work and frees everything it made.
void renderer_destroy(Renderer* r);
void renderer_queue(Renderer* r, VkQueue queue, uint32_t family);
void renderer_swapchain_created(Renderer* r, VkSwapchainKHR swapchain, const VkSwapchainCreateInfoKHR& info);
void renderer_swapchain_destroyed(Renderer* r, VkSwapchainKHR swapchain);

// Draws the panel into the image being presented. On Drawn, `wait` is the
// semaphore the present must wait on (in place of the game's).
DrawResult renderer_draw(Renderer* r, VkQueue queue, const VkPresentInfoKHR& info, const Panel& panel,
                         VkSemaphore* wait);

}  // namespace ss
