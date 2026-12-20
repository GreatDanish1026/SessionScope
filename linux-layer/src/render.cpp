// Drawing the overlay into the game's swapchain images (see render.h).
//
// Every call goes to the next layer's functions (from the device's
// vkGetDeviceProcAddr), never back through the loader, and command buffers
// the layer or ImGui make get the loader's dispatch data
// (vkSetDeviceLoaderData), so layers below this one can find their state.

#include "render.h"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <ctime>
#include <string>
#include <unordered_map>
#include <unordered_set>

#include "../../overlay-hook/src/draw.h"
#include "imgui.h"
#include "imgui_impl_vulkan.h"
#include "log.h"
#include "overlay_frag.h"  // ss_overlay_frag: src/overlay.frag as SPIR-V

// Inter (SIL Open Font License 1.1, third_party/inter/LICENSE.txt), built in
// by fonts.cpp: games in Steam's container may not see the system's fonts.
extern "C" const unsigned char ss_inter_regular[], ss_inter_regular_end[];
extern "C" const unsigned char ss_inter_semibold[], ss_inter_semibold_end[];
extern "C" const unsigned char ss_inter_bold[], ss_inter_bold_end[];

namespace ss {
namespace {

// Command buffers and fences in a ring: a slot is reused once its fence says
// the GPU is done with it, and ImGui's vertex buffers (as many as slots,
// rotated at most once a draw) are then free as well.
constexpr uint32_t kSlots = 4;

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
    VkSemaphore done = VK_NULL_HANDLE;  // waited on by the present
};

struct Swapchain {
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkColorSpaceKHR color_space = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR;
    VkExtent2D extent{};
    std::vector<Image> images;
    bool usable = false;
};

struct Slot {
    VkCommandBuffer cmd = VK_NULL_HANDLE;
    VkFence fence = VK_NULL_HANDLE;  // signalled when the slot's last submit is done
};

}  // namespace

struct Renderer {
    DeviceInfo info;
    Fn f;
    std::unordered_map<VkQueue, uint32_t> queues;
    std::unordered_map<uint32_t, VkCommandPool> pools;
    std::unordered_map<int, VkRenderPass> passes;  // by image format
    std::unordered_map<VkSwapchainKHR, Swapchain> swapchains;
    // ImGui, while this device draws.
    bool imgui = false;
    bool imgui_failed = false;
    VkQueue imgui_queue = VK_NULL_HANDLE;  // ImGui uploads textures on it: the presenting queue
    uint32_t imgui_family = 0;
    timespec imgui_moved{};  // when ImGui last moved to another presenting queue
    uint32_t imgui_moves = 0;
    VkFormat pipeline_format = VK_FORMAT_UNDEFINED;
    int pipeline_mode = -1;  // the Output its pipeline converts to
    float pipeline_white = 0;
    Slot slots[kSlots];
    uint32_t next_slot = 0;
    std::unordered_set<std::string> logged;  // problems logged once

    bool once(const std::string& what) { return logged.insert(what).second; }
};

namespace {

Renderer* g_owner = nullptr;  // the device ImGui draws on

// Measurements for the 10 s summary (renderer_take_stats).
struct Stats {
    uint32_t draws = 0;
    double cpu_ms = 0, cpu_max_ms = 0;  // renderer_draw on the present thread
    uint32_t uploads = 0;               // ImGui texture uploads (each waits for the queue to go idle)
    double upload_ms = 0;
    std::unordered_map<uint64_t, uint32_t> presents;  // by queue
} g_stats;

double ms_since(const timespec& t0) {
    timespec t1;
    clock_gettime(CLOCK_MONOTONIC, &t1);
    return double(t1.tv_sec - t0.tv_sec) * 1e3 + double(t1.tv_nsec - t0.tv_nsec) / 1e6;
}

PFN_vkQueueWaitIdle g_next_wait_idle = nullptr;

VKAPI_ATTR VkResult VKAPI_CALL imgui_queue_wait_idle(VkQueue queue) {
    timespec t0;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    VkResult r = g_next_wait_idle(queue);
    g_stats.uploads++;
    g_stats.upload_ms += ms_since(t0);
    return r;
}

// ImGui allocates a command buffer for texture uploads: it gets the loader's dispatch data too.
PFN_vkAllocateCommandBuffers g_next_alloc = nullptr;
PFN_vkSetDeviceLoaderData g_set_data = nullptr;

VKAPI_ATTR VkResult VKAPI_CALL imgui_allocate_command_buffers(VkDevice device, const VkCommandBufferAllocateInfo* ai,
                                                              VkCommandBuffer* out) {
    VkResult r = g_next_alloc(device, ai, out);
    if (r == VK_SUCCESS)
        for (uint32_t i = 0; i < ai->commandBufferCount; ++i) g_set_data(device, out[i]);
    return r;
}

// How the overlay's colours are written (overlay.frag's MODE and WHITE), from the
// swapchain's colour space. False for colour spaces it doesn't draw in.
struct Output {
    int mode;     // 0 SDR, 1 scRGB, 2 HDR10
    float white;  // nits of the overlay's white
    const char* name;
};

bool output_for(VkColorSpaceKHR cs, Output* out) {
    // The overlay's white: the content's reference white by default (wp-color-management's
    // defaults: 203 nits for PQ, 80 for scRGB's 1.0), which KWin shows at its SDR brightness.
    // SESSIONSCOPE_OVERLAY_WHITE=<nits> overrides it, for testing.
    static const float forced = [] {
        const char* v = getenv("SESSIONSCOPE_OVERLAY_WHITE");
        return v ? float(atof(v)) : 0.0f;
    }();
    switch (cs) {
    case VK_COLOR_SPACE_SRGB_NONLINEAR_KHR: *out = {0, 0, "SDR"}; return true;
    case VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT: *out = {1, forced > 0 ? forced : 80.0f, "scRGB"}; return true;
    case VK_COLOR_SPACE_HDR10_ST2084_EXT: *out = {2, forced > 0 ? forced : 203.0f, "HDR10"}; return true;
    default: return false;
    }
}

// ImGui makes its pipelines without specialisation: the fragment stage gets the output's here.
struct Spec {
    int32_t mode;
    float white;
} g_spec{0, 203.0f};
PFN_vkCreateGraphicsPipelines g_next_pipelines = nullptr;

VKAPI_ATTR VkResult VKAPI_CALL imgui_create_pipelines(VkDevice device, VkPipelineCache cache, uint32_t count,
                                                      const VkGraphicsPipelineCreateInfo* infos,
                                                      const VkAllocationCallbacks* alloc, VkPipeline* out) {
    static const VkSpecializationMapEntry map[2] = {{0, offsetof(Spec, mode), sizeof(int32_t)},
                                                    {1, offsetof(Spec, white), sizeof(float)}};
    const VkSpecializationInfo spec{2, map, sizeof(Spec), &g_spec};
    std::vector<VkGraphicsPipelineCreateInfo> ci(infos, infos + count);
    std::vector<std::vector<VkPipelineShaderStageCreateInfo>> stages(count);
    for (uint32_t i = 0; i < count; ++i) {
        stages[i].assign(ci[i].pStages, ci[i].pStages + ci[i].stageCount);
        for (auto& st : stages[i])
            if (st.stage == VK_SHADER_STAGE_FRAGMENT_BIT && !st.pSpecializationInfo) st.pSpecializationInfo = &spec;
        ci[i].pStages = stages[i].data();
    }
    return g_next_pipelines(device, cache, count, ci.data(), alloc, out);
}

PFN_vkVoidFunction imgui_load(const char* name, void* user) {
    auto* r = static_cast<Renderer*>(user);
    if (strcmp(name, "vkAllocateCommandBuffers") == 0)
        return reinterpret_cast<PFN_vkVoidFunction>(imgui_allocate_command_buffers);
    if (strcmp(name, "vkCreateGraphicsPipelines") == 0) {
        g_next_pipelines = reinterpret_cast<PFN_vkCreateGraphicsPipelines>(r->info.gdpa(r->info.device, name));
        return g_next_pipelines ? reinterpret_cast<PFN_vkVoidFunction>(imgui_create_pipelines) : nullptr;
    }
    if (strcmp(name, "vkQueueWaitIdle") == 0) {
        g_next_wait_idle = reinterpret_cast<PFN_vkQueueWaitIdle>(r->info.gdpa(r->info.device, name));
        return g_next_wait_idle ? reinterpret_cast<PFN_vkVoidFunction>(imgui_queue_wait_idle) : nullptr;
    }
    PFN_vkVoidFunction f = r->info.gdpa(r->info.device, name);
    if (!f) f = r->info.gipa(r->info.instance, name);
    if (!f) log_line("overlay: ImGui needs %s, which is not there", name);
    return f;
}

void imgui_check(VkResult r) {
    static int logged = 0;
    if (r < 0 && logged++ < 5) log_line("overlay: ImGui's Vulkan call failed (%d)", int(r));
}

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

// ImGui's colours are sRGB values, as on the page. An sRGB image would encode
// them a second time: the vertex colours go in as linear values instead.
void linearize(ImDrawData* dd) {
    static uint8_t lut[256];
    static bool made = false;
    if (!made) {
        for (int i = 0; i < 256; ++i) {
            float c = float(i) / 255.0f;
            c = c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f);
            lut[i] = uint8_t(std::lround(c * 255.0f));
        }
        made = true;
    }
    for (ImDrawList* list : dd->CmdLists)
        for (ImDrawVert& v : list->VtxBuffer) {
            ImU32 c = v.col;
            v.col = (c & 0xff000000u) | ImU32(lut[(c >> 16) & 0xff]) << 16 | ImU32(lut[(c >> 8) & 0xff]) << 8 |
                    lut[c & 0xff];
        }
}

VkRenderPass pass_for(Renderer* r, VkFormat format) {
    auto it = r->passes.find(int(format));
    if (it != r->passes.end()) return it->second;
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
    if (r->f.CreateRenderPass(r->info.device, &ci, nullptr, &pass) != VK_SUCCESS) return VK_NULL_HANDLE;
    r->passes[int(format)] = pass;
    return pass;
}

VkCommandPool pool_for(Renderer* r, uint32_t family) {
    auto it = r->pools.find(family);
    if (it != r->pools.end()) return it->second;
    VkCommandPoolCreateInfo ci{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    ci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    ci.queueFamilyIndex = family;
    VkCommandPool pool = VK_NULL_HANDLE;
    if (r->f.CreateCommandPool(r->info.device, &ci, nullptr, &pool) != VK_SUCCESS) return VK_NULL_HANDLE;
    r->pools[family] = pool;
    return pool;
}

// Every slot's last submit is done (before freeing what it used).
void wait_slots(Renderer* r) {
    for (Slot& s : r->slots)
        if (s.fence) r->f.WaitForFences(r->info.device, 1, &s.fence, VK_TRUE, UINT64_MAX);
}

void release_swapchain(Renderer* r, Swapchain& sc) {
    wait_slots(r);
    const Fn& f = r->f;
    for (Image& im : sc.images) {
        if (im.done) f.DestroySemaphore(r->info.device, im.done, nullptr);
        if (im.framebuffer) f.DestroyFramebuffer(r->info.device, im.framebuffer, nullptr);
        if (im.view) f.DestroyImageView(r->info.device, im.view, nullptr);
    }
    sc.images.clear();
    sc.usable = false;
}

bool setup_swapchain(Renderer* r, VkSwapchainKHR handle, Swapchain& sc) {
    const Fn& f = r->f;
    VkDevice dev = r->info.device;
    uint32_t count = 0;
    if (f.GetSwapchainImagesKHR(dev, handle, &count, nullptr) != VK_SUCCESS || count == 0) return false;
    std::vector<VkImage> images(count);
    if (f.GetSwapchainImagesKHR(dev, handle, &count, images.data()) != VK_SUCCESS) return false;
    VkRenderPass pass = pass_for(r, sc.format);
    if (!pass) return false;
    sc.images.resize(count);
    for (uint32_t i = 0; i < count; ++i) {
        Image& im = sc.images[i];
        im.image = images[i];
        VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
        vi.image = im.image;
        vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
        vi.format = sc.format;
        vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
        if (f.CreateImageView(dev, &vi, nullptr, &im.view) != VK_SUCCESS) return false;
        VkFramebufferCreateInfo fi{VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO};
        fi.renderPass = pass;
        fi.attachmentCount = 1;
        fi.pAttachments = &im.view;
        fi.width = sc.extent.width;
        fi.height = sc.extent.height;
        fi.layers = 1;
        if (f.CreateFramebuffer(dev, &fi, nullptr, &im.framebuffer) != VK_SUCCESS) return false;
        VkSemaphoreCreateInfo se{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        if (f.CreateSemaphore(dev, &se, nullptr, &im.done) != VK_SUCCESS) return false;
    }
    return true;
}

// Undoes imgui_start, also one that failed partway.
void imgui_stop(Renderer* r) {
    wait_slots(r);
    if (r->imgui) {
        if (g_owner == r) ImGui_ImplVulkan_Shutdown();  // the backend was set up
        ImGui::DestroyContext();
        r->imgui = false;
    }
    for (Slot& s : r->slots) {
        if (s.cmd) r->f.FreeCommandBuffers(r->info.device, r->pools[r->imgui_family], 1, &s.cmd);
        if (s.fence) r->f.DestroyFence(r->info.device, s.fence, nullptr);
        s = Slot{};
    }
    r->next_slot = 0;
    if (g_owner == r) g_owner = nullptr;
}

// ImGui with the overlay's fonts and style, drawing on this queue into images of this format.
bool imgui_start(Renderer* r, VkQueue queue, uint32_t family, VkFormat format, const Output& out) {
    const Fn& f = r->f;
    VkDevice dev = r->info.device;
    VkRenderPass pass = pass_for(r, format);
    VkCommandPool pool = pool_for(r, family);
    if (!pass || !pool) return false;
    r->imgui_family = family;  // imgui_stop frees the slots from this family's pool
    for (Slot& s : r->slots) {
        VkCommandBufferAllocateInfo ai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
        ai.commandPool = pool;
        ai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
        ai.commandBufferCount = 1;
        if (f.AllocateCommandBuffers(dev, &ai, &s.cmd) != VK_SUCCESS) return false;
        // A dispatchable object the layer made: the loader's dispatch table goes in first.
        if (r->info.set_data(dev, s.cmd) != VK_SUCCESS) return false;
        VkFenceCreateInfo fe{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        fe.flags = VK_FENCE_CREATE_SIGNALED_BIT;
        if (f.CreateFence(dev, &fe, nullptr, &s.fence) != VK_SUCCESS) return false;
    }

    g_next_alloc = f.AllocateCommandBuffers;
    g_set_data = r->info.set_data;
    uint32_t api = r->info.api_version ? r->info.api_version : VK_API_VERSION_1_0;
    if (!ImGui_ImplVulkan_LoadFunctions(api, imgui_load, r)) return false;
    ImGui::CreateContext();
    r->imgui = true;  // from here imgui_stop undoes it
    const FontData fonts[3] = {
        {ss_inter_regular, size_t(ss_inter_regular_end - ss_inter_regular)},
        {ss_inter_semibold, size_t(ss_inter_semibold_end - ss_inter_semibold)},
        {ss_inter_bold, size_t(ss_inter_bold_end - ss_inter_bold)},
    };
    DrawSetup(fonts);

    ImGui_ImplVulkan_InitInfo ii{};
    ii.ApiVersion = api;
    ii.Instance = r->info.instance;
    ii.PhysicalDevice = r->info.gpu;
    ii.Device = dev;
    ii.QueueFamily = family;
    ii.Queue = queue;
    ii.DescriptorPoolSize = 4 * IMGUI_IMPL_VULKAN_MINIMUM_IMAGE_SAMPLER_POOL_SIZE;
    ii.MinImageCount = 2;
    ii.ImageCount = kSlots;
    ii.PipelineInfoMain.RenderPass = pass;
    ii.PipelineInfoMain.Subpass = 0;
    ii.PipelineInfoMain.MSAASamples = VK_SAMPLE_COUNT_1_BIT;
    ii.CheckVkResultFn = imgui_check;
    ii.CustomShaderFragCreateInfo.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO;
    ii.CustomShaderFragCreateInfo.codeSize = sizeof(ss_overlay_frag);
    ii.CustomShaderFragCreateInfo.pCode = ss_overlay_frag;
    g_spec = {out.mode, out.white};
    if (!ImGui_ImplVulkan_Init(&ii)) return false;
    r->imgui_queue = queue;
    r->pipeline_format = format;
    r->pipeline_mode = out.mode;
    r->pipeline_white = out.white;
    g_owner = r;
    return true;
}

}  // namespace

Renderer* renderer_create(const DeviceInfo& info) {
    auto* r = new Renderer;
    r->info = info;
    bool ok = info.set_data != nullptr;
#define FN(name)                                                                       \
    r->f.name = reinterpret_cast<PFN_vk##name>(info.gdpa(info.device, "vk" #name));     \
    if (!r->f.name) {                                                                   \
        log_line("overlay: vk" #name " is missing: no drawing on this device");         \
        ok = false;                                                                     \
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
    FN(CreateFence)
    FN(DestroyFence)
    FN(WaitForFences)
    FN(ResetFences)
    FN(CreateSemaphore)
    FN(DestroySemaphore)
    FN(QueueSubmit)
#undef FN
    if (!info.set_data) log_line("overlay: the loader gave no vkSetDeviceLoaderData: no drawing on this device");
    if (!ok) {
        delete r;
        return nullptr;
    }
    return r;
}

void renderer_destroy(Renderer* r) {
    if (!r) return;
    imgui_stop(r);
    for (auto& [handle, sc] : r->swapchains) release_swapchain(r, sc);
    for (auto& [format, pass] : r->passes) r->f.DestroyRenderPass(r->info.device, pass, nullptr);
    for (auto& [family, pool] : r->pools) r->f.DestroyCommandPool(r->info.device, pool, nullptr);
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

namespace {
DrawResult draw(Renderer* r, VkQueue queue, const VkPresentInfoKHR& info, const Panel& panel, VkSemaphore* wait);
}  // namespace

std::string renderer_take_stats() {
    auto& s = g_stats;
    char buf[512];
    int n = snprintf(buf, sizeof buf, "%u draws, CPU %.2f ms avg %.2f max, %u texture uploads (%.1f ms); presents by queue:",
                     s.draws, s.draws ? s.cpu_ms / s.draws : 0.0, s.cpu_max_ms, s.uploads, s.upload_ms);
    for (auto& [q, count] : s.presents)
        if (n < int(sizeof buf) - 40) n += snprintf(buf + n, sizeof buf - size_t(n), " %llx:%u", (unsigned long long)q, count);
    s = Stats{};
    return buf;
}

DrawResult renderer_draw(Renderer* r, VkQueue queue, const VkPresentInfoKHR& info, const Panel& panel,
                         VkSemaphore* wait) {
    g_stats.presents[uint64_t(reinterpret_cast<uintptr_t>(queue))]++;
    timespec t0;
    clock_gettime(CLOCK_MONOTONIC, &t0);
    DrawResult res = draw(r, queue, info, panel, wait);
    if (res == DrawResult::Drawn) {
        double ms = ms_since(t0);
        g_stats.draws++;
        g_stats.cpu_ms += ms;
        g_stats.cpu_max_ms = std::max(g_stats.cpu_max_ms, ms);
    }
    return res;
}

namespace {

DrawResult draw(Renderer* r, VkQueue queue, const VkPresentInfoKHR& info, const Panel& panel, VkSemaphore* wait) {
    if (!r || !panel.visible || !panel.data || info.swapchainCount == 0) return DrawResult::Skipped;
    if (info.swapchainCount != 1) {
        if (r->once("multi")) log_line("overlay: a present of %u swapchains at once: not drawn", info.swapchainCount);
        return DrawResult::Skipped;
    }
    if (g_owner && g_owner != r) {
        if (r->once("owner")) log_line("overlay: another device draws the overlay: not drawn on this one");
        return DrawResult::Skipped;
    }
    auto q = r->queues.find(queue);
    if (q == r->queues.end()) {
        if (r->once("queue")) log_line("overlay: present on a queue the layer did not see created: not drawn");
        return DrawResult::Skipped;
    }
    uint32_t family = q->second;
    if (family >= r->info.families.size() || !(r->info.families[family].queueFlags & VK_QUEUE_GRAPHICS_BIT)) {
        if (r->once("family")) log_line("overlay: present on queue family %u, which can't draw: not drawn", family);
        return DrawResult::Skipped;
    }
    auto s = r->swapchains.find(info.pSwapchains[0]);
    if (s == r->swapchains.end() || !s->second.usable) return DrawResult::Skipped;
    Swapchain& sc = s->second;
    Output out;
    if (!output_for(sc.color_space, &out)) {
        if (r->once("cs " + std::to_string(int(sc.color_space))))
            log_line("overlay: colour space %d is not drawn", int(sc.color_space));
        return DrawResult::Skipped;
    }
    uint32_t index = info.pImageIndices[0];
    if (index >= sc.images.size()) return DrawResult::Skipped;
    Image& im = sc.images[index];
    const Fn& f = r->f;
    VkDevice dev = r->info.device;

    if (r->imgui_failed) return DrawResult::Failed;
    if (!r->imgui) {
        if (!imgui_start(r, queue, family, sc.format, out)) {
            log_line("overlay: could not set up ImGui on this device");
            imgui_stop(r);
            r->imgui_failed = true;
            return DrawResult::Failed;
        }
        log_line("overlay: ImGui ready (Vulkan %u.%u, queue family %u, format %d, %s%s)",
                 VK_API_VERSION_MAJOR(r->info.api_version), VK_API_VERSION_MINOR(r->info.api_version), family,
                 int(sc.format), out.name, out.mode ? (", white " + std::to_string(int(out.white)) + " nits").c_str() : "");
    }
    if (queue != r->imgui_queue) {
        // The game presents on another queue now (RDR moves to one when it makes its HDR swapchains). ImGui
        // uploads textures on its queue from this thread, which may use only the presenting queue: set it up
        // again on this one, at most once a second in case a game alternates.
        if (r->imgui_moves && ms_since(r->imgui_moved) < 1000) return DrawResult::Skipped;
        imgui_stop(r);
        clock_gettime(CLOCK_MONOTONIC, &r->imgui_moved);
        r->imgui_moves++;
        if (!imgui_start(r, queue, family, sc.format, out)) {
            log_line("overlay: could not set up ImGui on the new presenting queue");
            imgui_stop(r);
            r->imgui_failed = true;
            return DrawResult::Failed;
        }
        if (r->imgui_moves <= 5 || r->imgui_moves % 100 == 0)
            log_line("overlay: presents moved to another queue (family %u): ImGui set up again on it (move %u)",
                     family, r->imgui_moves);
    }
    if (sc.format != r->pipeline_format || out.mode != r->pipeline_mode || out.white != r->pipeline_white) {
        wait_slots(r);
        g_spec = {out.mode, out.white};
        ImGui_ImplVulkan_PipelineInfo pi{};
        pi.RenderPass = pass_for(r, sc.format);
        pi.Subpass = 0;
        pi.MSAASamples = VK_SAMPLE_COUNT_1_BIT;
        if (!pi.RenderPass) return DrawResult::Failed;
        ImGui_ImplVulkan_CreateMainPipeline(&pi);
        r->pipeline_format = sc.format;
        r->pipeline_mode = out.mode;
        r->pipeline_white = out.white;
        log_line("overlay: pipeline made again for format %d, %s%s", int(sc.format), out.name,
                 out.mode ? (", white " + std::to_string(int(out.white)) + " nits").c_str() : "");
    }

    Slot& slot = r->slots[r->next_slot];
    if (f.WaitForFences(dev, 1, &slot.fence, VK_TRUE, UINT64_MAX) != VK_SUCCESS) return DrawResult::Failed;

    ImGui_ImplVulkan_NewFrame();
    DrawFrame(float(sc.extent.width), float(sc.extent.height), *panel.data);
    ImDrawData* dd = ImGui::GetDrawData();
    if (out.mode == 0 && is_srgb(sc.format)) linearize(dd);

    VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    bi.flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT;
    if (f.BeginCommandBuffer(slot.cmd, &bi) != VK_SUCCESS) return DrawResult::Failed;
    VkRenderPassBeginInfo rp{VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO};
    rp.renderPass = pass_for(r, sc.format);
    rp.framebuffer = im.framebuffer;
    rp.renderArea = {{0, 0}, sc.extent};
    f.CmdBeginRenderPass(slot.cmd, &rp, VK_SUBPASS_CONTENTS_INLINE);
    ImGui_ImplVulkan_RenderDrawData(dd, slot.cmd);  // may upload font textures first (on imgui_queue, waiting)
    f.CmdEndRenderPass(slot.cmd);
    if (f.EndCommandBuffer(slot.cmd) != VK_SUCCESS) return DrawResult::Failed;

    std::vector<VkPipelineStageFlags> stages(info.waitSemaphoreCount, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
    VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO};
    si.waitSemaphoreCount = info.waitSemaphoreCount;
    si.pWaitSemaphores = info.pWaitSemaphores;
    si.pWaitDstStageMask = stages.data();
    si.commandBufferCount = 1;
    si.pCommandBuffers = &slot.cmd;
    si.signalSemaphoreCount = 1;
    si.pSignalSemaphores = &im.done;
    if (f.ResetFences(dev, 1, &slot.fence) != VK_SUCCESS) return DrawResult::Failed;
    VkResult res = f.QueueSubmit(queue, 1, &si, slot.fence);
    if (res != VK_SUCCESS) {
        // The fence stays unsignalled: a new one, so the next wait doesn't hang.
        f.DestroyFence(dev, slot.fence, nullptr);
        slot.fence = VK_NULL_HANDLE;
        VkFenceCreateInfo fe{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        fe.flags = VK_FENCE_CREATE_SIGNALED_BIT;
        if (f.CreateFence(dev, &fe, nullptr, &slot.fence) != VK_SUCCESS) r->imgui_failed = true;
        if (r->once("submit")) log_line("overlay: vkQueueSubmit failed (%d)", int(res));
        return DrawResult::Failed;
    }
    r->next_slot = (r->next_slot + 1) % kSlots;
    *wait = im.done;
    return DrawResult::Drawn;
}

}  // namespace

}  // namespace ss
