// Drawing into the game's swapchain images (see render.h).
//
// Every call goes to the next layer's functions (from the device's
// vkGetDeviceProcAddr), never back through the loader, and command buffers
// the layer makes get the loader's dispatch data (vkSetDeviceLoaderData).
// Part 2 of the overlay: a plain rectangle, cleared with vkCmdClearAttachments
// (no shaders yet), to prove the queue, image and semaphore handling.

#include "render.h"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <string>
#include <unordered_map>
#include <unordered_set>

#include "log.h"

namespace ss {
namespace {

struct Fn {
#define FN(name) PFN_vk##name name = nullptr;
    FN(GetSwapchainImagesKHR)
    FN(CreateImageView)
    FN(DestroyImageView)
    FN(CreateRenderPass)
    FN(DestroyRenderPass)
    FN(CreateFramebuffer)
    FN(DestroyFramebuffer)
    FN(CreateCommandPool)
    FN(DestroyCommandPool)
    FN(AllocateCommandBuffers)
    FN(FreeCommandBuffers)
    FN(BeginCommandBuffer)
    FN(EndCommandBuffer)
    FN(CmdBeginRenderPass)
    FN(CmdEndRenderPass)
    FN(CmdClearAttachments)
    FN(CreateFence)
    FN(DestroyFence)
    FN(WaitForFences)
    FN(ResetFences)
    FN(CreateSemaphore)
    FN(DestroySemaphore)
    FN(QueueSubmit)
#undef FN
};

struct Image {
    VkImage image = VK_NULL_HANDLE;
    VkImageView view = VK_NULL_HANDLE;
    VkFramebuffer framebuffer = VK_NULL_HANDLE;
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    uint32_t cmd_family = UINT32_MAX;  // the pool `cmd` came from
    VkFence fence = VK_NULL_HANDLE;    // signalled when the layer's work on this image is done
    VkSemaphore done = VK_NULL_HANDLE;  // waited on by the present
};

struct Swapchain {
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkColorSpaceKHR color_space = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    VkExtent2D extent{};
    VkRenderPass pass = VK_NULL_HANDLE;
    std::vector<Image> images;
    bool usable = false;
};

}  // namespace

struct Renderer {
    VkDevice device;
    Fn f;
    PFN_vkSetDeviceLoaderData set_data;
    std::vector<VkQueueFamilyProperties> families;
    std::unordered_map<VkQueue, uint32_t> queues;
    std::unordered_map<uint32_t, VkCommandPool> pools;
    std::unordered_map<VkSwapchainKHR, Swapchain> swapchains;
    std::unordered_set<std::string> logged;  // problems logged once

    bool once(const std::string& what) { return logged.insert(what).second; }
};

namespace {

bool is_srgb(VkFormat f) {
    switch (f) {
    case VK_FORMAT_R8G8B8A8_SRGB:
    case VK_FORMAT_B8G8R8A8_SRGB:
    case VK_FORMAT_A8B8G8R8_SRGB_PACK32:
        return true;
    default:
        return false;
    }
}

float srgb_to_linear(float c) { return c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f); }

void release_image(Renderer* r, Image& im) {
    const Fn& f = r->f;
    if (im.fence) {
        f.WaitForFences(r->device, 1, &im.fence, VK_TRUE, UINT64_MAX);
        f.DestroyFence(r->device, im.fence, nullptr);
    }
    if (im.cmd) f.FreeCommandBuffers(r->device, r->pools[im.cmd_family], 1, &im.cmd);
    if (im.done) f.DestroySemaphore(r->device, im.done, nullptr);
    if (im.framebuffer) f.DestroyFramebuffer(r->device, im.framebuffer, nullptr);
    if (im.view) f.DestroyImageView(r->device, im.view, nullptr);
    im = Image{};
}

void release_swapchain(Renderer* r, Swapchain& sc) {
    for (Image& im : sc.images) release_image(r, im);
    sc.images.clear();
    if (sc.pass) r->f.DestroyRenderPass(r->device, sc.pass, nullptr);
    sc.pass = VK_NULL_HANDLE;
    sc.usable = false;
}

VkRenderPass make_pass(Renderer* r, VkFormat format) {
    VkAttachmentDescription att{};
    att.format = format;
    att.samples = VK_SAMPLE_COUNT_1_BIT;
    att.loadOp = VK_ATTACHMENT_LOAD_OP_LOAD;  // keep the game's picture
    att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    att.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    att.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    att.initialLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    att.finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    VkAttachmentReference ref{0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription sub{};
    sub.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    sub.colorAttachmentCount = 1;
    sub.pColorAttachments = &ref;
    VkSubpassDependency deps[2]{};
    // The game's writes (made visible by its semaphores) before ours.
    deps[0].srcSubpass = VK_SUBPASS_EXTERNAL;
    deps[0].dstSubpass = 0;
    deps[0].srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    deps[0].dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    deps[0].srcAccessMask = 0;
    deps[0].dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_READ_BIT | VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    // Ours before the present (the semaphore signal covers the rest).
    deps[1].srcSubpass = 0;
    deps[1].dstSubpass = VK_SUBPASS_EXTERNAL;
    deps[1].srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    deps[1].dstStageMask = VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT;
    deps[1].srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    deps[1].dstAccessMask = 0;
    VkRenderPassCreateInfo ci{VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO};
    ci.attachmentCount = 1;
    ci.pAttachments = &att;
    ci.subpassCount = 1;
    ci.pSubpasses = &sub;
    ci.dependencyCount = 2;
    ci.pDependencies = deps;
    VkRenderPass pass = VK_NULL_HANDLE;
    if (r->f.CreateRenderPass(r->device, &ci, nullptr, &pass) != VK_SUCCESS) return VK_NULL_HANDLE;
    return pass;
}

bool setup_swapchain(Renderer* r, VkSwapchainKHR handle, Swapchain& sc) {
    const Fn& f = r->f;
    uint32_t count = 0;
    if (f.GetSwapchainImagesKHR(r->device, handle, &count, nullptr) != VK_SUCCESS || count == 0) return false;
    std::vector<VkImage> images(count);
    if (f.GetSwapchainImagesKHR(r->device, handle, &count, images.data()) != VK_SUCCESS) return false;
    sc.pass = make_pass(r, sc.format);
    if (!sc.pass) return false;
    sc.images.resize(count);
    for (uint32_t i = 0; i < count; ++i) {
        Image& im = sc.images[i];
        im.image = images[i];
        VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        vi.image = im.image;
        vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
        vi.format = sc.format;
        vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (f.CreateImageView(r->device, &vi, nullptr, &im.view) != VK_SUCCESS) return false;
        VkFramebufferCreateInfo fi{VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO};
        fi.renderPass = sc.pass;
        fi.attachmentCount = 1;
        fi.pAttachments = &im.view;
        fi.width = sc.extent.width;
        fi.height = sc.extent.height;
        fi.layers = 1;
        if (f.CreateFramebuffer(r->device, &fi, nullptr, &im.framebuffer) != VK_SUCCESS) return false;
        VkFenceCreateInfo fe{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        fe.flags = VK_FENCE_CREATE_SIGNALED_BIT;
        if (f.CreateFence(r->device, &fe, nullptr, &im.fence) != VK_SUCCESS) return false;
        VkSemaphoreCreateInfo se{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        if (f.CreateSemaphore(r->device, &se, nullptr, &im.done) != VK_SUCCESS) return false;
    }
    return true;
}

VkCommandPool pool_for(Renderer* r, uint32_t family) {
    auto it = r->pools.find(family);
    if (it != r->pools.end()) return it->second;
    VkCommandPoolCreateInfo ci{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    ci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    ci.queueFamilyIndex = family;
    VkCommandPool pool = VK_NULL_HANDLE;
    if (r->f.CreateCommandPool(r->device, &ci, nullptr, &pool) != VK_SUCCESS) return VK_NULL_HANDLE;
    r->pools[family] = pool;
    return pool;
}

// The command buffer for an image, from the presenting queue's family.
bool cmd_for(Renderer* r, Image& im, uint32_t family) {
    if (im.cmd && im.cmd_family == family) return true;
    if (im.cmd) r->f.FreeCommandBuffers(r->device, r->pools[im.cmd_family], 1, &im.cmd);
    im.cmd = VK_NULL_HANDLE;
    VkCommandPool pool = pool_for(r, family);
    if (!pool) return false;
    VkCommandBufferAllocateInfo ai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    ai.commandPool = pool;
    ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    ai.commandBufferCount = 1;
    if (r->f.AllocateCommandBuffers(r->device, &ai, &im.cmd) != VK_SUCCESS) return false;
    // A dispatchable object the layer made: the loader's dispatch table goes in first.
    if (r->set_data(r->device, im.cmd) != VK_SUCCESS) {
        r->f.FreeCommandBuffers(r->device, pool, 1, &im.cmd);
        im.cmd = VK_NULL_HANDLE;
        return false;
    }
    im.cmd_family = family;
    return true;
}

// The rectangle: a corner of the screen, sized for the image's height.
VkRect2D panel_rect(const Swapchain& sc, const Panel& p) {
    float scale = float(sc.extent.height) / 1080.0f;
    uint32_t w = uint32_t(260.0f * scale), h = uint32_t(72.0f * scale), m = uint32_t(16.0f * scale);
    w = std::min(w, sc.extent.width);
    h = std::min(h, sc.extent.height);
    int32_t x = int32_t(m), y = int32_t(m);
    int col = p.corner % 3, row = p.corner / 3;
    if (col == 1) x = int32_t(sc.extent.width - w) / 2;
    if (col == 2) x = int32_t(sc.extent.width - w - std::min(m, sc.extent.width - w));
    if (row == 1) y = int32_t(sc.extent.height - h - std::min(m, sc.extent.height - h));
    return VkRect2D{{std::max(x, 0), std::max(y, 0)}, {w, h}};
}

}  // namespace

Renderer* renderer_create(VkDevice device, PFN_vkGetDeviceProcAddr gdpa, PFN_vkSetDeviceLoaderData set_data,
                          std::vector<VkQueueFamilyProperties> families) {
    auto* r = new Renderer{device, {}, set_data, std::move(families), {}, {}, {}, {}};
    bool ok = set_data != nullptr;
#define FN(name)                                                                     \
    r->f.name = reinterpret_cast<PFN_vk##name>(gdpa(device, "vk" #name));             \
    if (!r->f.name) {                                                                 \
        log_line("overlay: vk" #name " is missing: no drawing on this device");       \
        ok = false;                                                                   \
    }
    FN(GetSwapchainImagesKHR)
    FN(CreateImageView)
    FN(DestroyImageView)
    FN(CreateRenderPass)
    FN(DestroyRenderPass)
    FN(CreateFramebuffer)
    FN(DestroyFramebuffer)
    FN(CreateCommandPool)
    FN(DestroyCommandPool)
    FN(AllocateCommandBuffers)
    FN(FreeCommandBuffers)
    FN(BeginCommandBuffer)
    FN(EndCommandBuffer)
    FN(CmdBeginRenderPass)
    FN(CmdEndRenderPass)
    FN(CmdClearAttachments)
    FN(CreateFence)
    FN(DestroyFence)
    FN(WaitForFences)
    FN(ResetFences)
    FN(CreateSemaphore)
    FN(DestroySemaphore)
    FN(QueueSubmit)
#undef FN
    if (!set_data) log_line("overlay: the loader gave no vkSetDeviceLoaderData: no drawing on this device");
    if (!ok) {
        delete r;
        return nullptr;
    }
    return r;
}

void renderer_destroy(Renderer* r) {
    if (!r) return;
    for (auto& [handle, sc] : r->swapchains) release_swapchain(r, sc);
    for (auto& [family, pool] : r->pools) r->f.DestroyCommandPool(r->device, pool, nullptr);
    delete r;
}

void renderer_queue(Renderer* r, VkQueue queue, uint32_t family) {
    if (r) r->queues[queue] = family;
}

void renderer_swapchain_created(Renderer* r, VkSwapchainKHR handle, const VkSwapchainCreateInfoKHR& info) {
    if (!r) return;
    Swapchain& sc = r->swapchains[handle];
    sc.format = info.imageFormat;
    sc.color_space = info.imageColorSpace;
    sc.extent = info.imageExtent;
    sc.usable = (info.imageUsage & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT) && info.imageArrayLayers == 1;
    if (sc.usable && !setup_swapchain(r, handle, sc)) {
        log_line("overlay: could not prepare swapchain images (format %d): no drawing on it", int(sc.format));
        release_swapchain(r, sc);
    }
}

void renderer_swapchain_destroyed(Renderer* r, VkSwapchainKHR handle) {
    if (!r) return;
    auto it = r->swapchains.find(handle);
    if (it == r->swapchains.end()) return;
    release_swapchain(r, it->second);
    r->swapchains.erase(it);
}

DrawResult renderer_draw(Renderer* r, VkQueue queue, const VkPresentInfoKHR& info, const Panel& panel,
                         VkSemaphore* wait) {
    if (!r || !panel.visible || info.swapchainCount == 0) return DrawResult::Skipped;
    if (info.swapchainCount != 1) {
        if (r->once("multi")) log_line("overlay: a present of %u swapchains at once: not drawn", info.swapchainCount);
        return DrawResult::Skipped;
    }
    auto q = r->queues.find(queue);
    if (q == r->queues.end()) {
        if (r->once("queue")) log_line("overlay: present on a queue the layer did not see created: not drawn");
        return DrawResult::Skipped;
    }
    uint32_t family = q->second;
    if (family >= r->families.size() || !(r->families[family].queueFlags & VK_QUEUE_GRAPHICS_BIT)) {
        if (r->once("family")) log_line("overlay: present on queue family %u, which can't draw: not drawn", family);
        return DrawResult::Skipped;
    }
    auto s = r->swapchains.find(info.pSwapchains[0]);
    if (s == r->swapchains.end() || !s->second.usable) return DrawResult::Skipped;
    Swapchain& sc = s->second;
    uint32_t index = info.pImageIndices[0];
    if (index >= sc.images.size()) return DrawResult::Skipped;
    Image& im = sc.images[index];
    const Fn& f = r->f;

    // The last submit for this image is done (the image was presented and acquired again since).
    if (f.WaitForFences(r->device, 1, &im.fence, VK_TRUE, UINT64_MAX) != VK_SUCCESS) return DrawResult::Failed;
    if (!cmd_for(r, im, family)) return DrawResult::Failed;

    VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (f.BeginCommandBuffer(im.cmd, &bi) != VK_SUCCESS) return DrawResult::Failed;
    VkRenderPassBeginInfo rp{VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO};
    rp.renderPass = sc.pass;
    rp.framebuffer = im.framebuffer;
    rp.renderArea = {{0, 0}, sc.extent};
    f.CmdBeginRenderPass(im.cmd, &rp, VK_SUBPASS_CONTENTS_INLINE);
    // SessionScope's fps blue (#5aaeff).
    float c[3] = {0x5a / 255.0f, 0xae / 255.0f, 0xff / 255.0f};
    if (is_srgb(sc.format))
        for (float& v : c) v = srgb_to_linear(v);
    VkClearAttachment clear{};
    clear.aspectMask = VK_IMAGE_ASPECT_COLOR_BIT;
    clear.colorAttachment = 0;
    clear.clearValue.color = {{c[0], c[1], c[2], 1.0f}};
    VkClearRect rect{panel_rect(sc, panel), 0, 1};
    f.CmdClearAttachments(im.cmd, 1, &clear, 1, &rect);
    f.CmdEndRenderPass(im.cmd);
    if (f.EndCommandBuffer(im.cmd) != VK_SUCCESS) return DrawResult::Failed;

    std::vector<VkPipelineStageFlags> stages(info.waitSemaphoreCount, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
    VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO};
    si.waitSemaphoreCount = info.waitSemaphoreCount;
    si.pWaitSemaphores = info.pWaitSemaphores;
    si.pWaitDstStageMask = stages.data();
    si.commandBufferCount = 1;
    si.pCommandBuffers = &im.cmd;
    si.signalSemaphoreCount = 1;
    si.pSignalSemaphores = &im.done;
    if (f.ResetFences(r->device, 1, &im.fence) != VK_SUCCESS) return DrawResult::Failed;
    VkResult res = f.QueueSubmit(queue, 1, &si, im.fence);
    if (res != VK_SUCCESS) {
        // The fence stays unsignalled: make a new one so the next wait doesn't hang.
        f.DestroyFence(r->device, im.fence, nullptr);
        VkFenceCreateInfo fe{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        fe.flags = VK_FENCE_CREATE_SIGNALED_BIT;
        if (f.CreateFence(r->device, &fe, nullptr, &im.fence) != VK_SUCCESS) im.fence = VK_NULL_HANDLE;
        if (!im.fence) sc.usable = false;
        if (r->once("submit")) log_line("overlay: vkQueueSubmit failed (%d)", int(res));
        return DrawResult::Failed;
    }
    *wait = im.done;
    return DrawResult::Drawn;
}

}  // namespace ss
