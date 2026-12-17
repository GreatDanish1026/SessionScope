// HDR test window for the overlay's colours (the Linux counterpart of overlay-hook's dxtest).
//
//   build/hdrtest sdr|hdr10|scrgb [seconds]
//
// A Wayland window (SDL3 + Vulkan) with a swapchain in that colour space, filled with dark grey,
// and reference squares on the right: white, the overlay's FPS blue (#5aaeff) and its graph orange
// (#f86a2b), converted as the layer's overlay.frag converts them, white at the same nits
// (203 for HDR10, 80 for scRGB, or SESSIONSCOPE_OVERLAY_WHITE). With the layer drawing its test
// overlay, its white text and colours should match the squares:
//
//   SESSIONSCOPE_LAYER=1 SESSIONSCOPE_OVERLAY_TEST=1 build/hdrtest hdr10
//
// Up / Down change the squares' white by 5 % (shown in the window title), for finding the level
// that matches the desktop's white; the overlay keeps its own. Escape quits.
#include <SDL3/SDL.h>
#include <SDL3/SDL_vulkan.h>
#include <vulkan/vulkan.h>

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace {

#define CHECK(x)                                                              \
    do {                                                                      \
        VkResult r_ = (x);                                                    \
        if (r_ != VK_SUCCESS) {                                               \
            fprintf(stderr, "%s failed: %d (line %d)\n", #x, int(r_), __LINE__); \
            exit(1);                                                          \
        }                                                                     \
    } while (0)

enum Mode { Sdr, Hdr10, ScRgb };
Mode g_mode = Sdr;
float g_white = 203.0f;

float srgb_to_linear(float c) { return c <= 0.04045f ? c / 12.92f : std::pow((c + 0.055f) / 1.055f, 2.4f); }

float pq(float nits) {
    const float m1 = 0.1593017578125f, m2 = 78.84375f, c1 = 0.8359375f, c2 = 18.8515625f, c3 = 18.6875f;
    float y = std::pow(std::clamp(nits / 10000.0f, 0.0f, 1.0f), m1);
    return std::pow((c1 + c2 * y) / (1.0f + c3 * y), m2);
}

// An sRGB colour (0xRRGGBB) in the swapchain's encoding, as overlay.frag writes it.
VkClearColorValue colour(uint32_t rgb) {
    float c[3] = {float((rgb >> 16) & 0xff) / 255.0f, float((rgb >> 8) & 0xff) / 255.0f, float(rgb & 0xff) / 255.0f};
    VkClearColorValue v{};
    v.float32[3] = 1.0f;
    if (g_mode == Sdr) {
        for (int i = 0; i < 3; ++i) v.float32[i] = c[i];
    } else if (g_mode == ScRgb) {
        for (int i = 0; i < 3; ++i) v.float32[i] = srgb_to_linear(c[i]) * g_white / 80.0f;
    } else {
        float l[3] = {srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2])};
        const float m[3][3] = {{0.6274040f, 0.3292820f, 0.0433136f},
                               {0.0690970f, 0.9195400f, 0.0113612f},
                               {0.0163916f, 0.0880132f, 0.8955950f}};
        for (int i = 0; i < 3; ++i) v.float32[i] = pq((m[i][0] * l[0] + m[i][1] * l[1] + m[i][2] * l[2]) * g_white);
    }
    return v;
}

struct Swapchain {
    VkSwapchainKHR handle = VK_NULL_HANDLE;
    VkExtent2D extent{};
    std::vector<VkImageView> views;
    std::vector<VkFramebuffer> framebuffers;
    std::vector<VkSemaphore> done;  // per image: rendering finished, waited on by the present
};

}  // namespace

int main(int argc, char** argv) {
    const std::string mode = argc > 1 ? argv[1] : "sdr";
    const int seconds = argc > 2 ? atoi(argv[2]) : 30;
    if (mode == "hdr10") g_mode = Hdr10;
    else if (mode == "scrgb") g_mode = ScRgb;
    else if (mode != "sdr") {
        fprintf(stderr, "usage: hdrtest sdr|hdr10|scrgb [seconds]\n");
        return 2;
    }
    if (g_mode == ScRgb) g_white = 80.0f;
    if (const char* w = getenv("SESSIONSCOPE_OVERLAY_WHITE")) g_white = float(atof(w));

    if (!SDL_Init(SDL_INIT_VIDEO)) {
        fprintf(stderr, "SDL_Init: %s\n", SDL_GetError());
        return 1;
    }
    SDL_Window* window = SDL_CreateWindow("SessionScope HDR test", 1600, 900, SDL_WINDOW_VULKAN | SDL_WINDOW_RESIZABLE |
                                                                                  SDL_WINDOW_HIGH_PIXEL_DENSITY);
    if (!window) {
        fprintf(stderr, "SDL_CreateWindow: %s\n", SDL_GetError());
        return 1;
    }
    printf("video driver: %s\n", SDL_GetCurrentVideoDriver());

    // Instance with SDL's surface extensions and the HDR colour spaces.
    Uint32 n_ext = 0;
    const char* const* sdl_ext = SDL_Vulkan_GetInstanceExtensions(&n_ext);
    std::vector<const char*> ext(sdl_ext, sdl_ext + n_ext);
    ext.push_back(VK_EXT_SWAPCHAIN_COLOR_SPACE_EXTENSION_NAME);
    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.pApplicationName = "hdrtest";
    app.apiVersion = VK_API_VERSION_1_1;
    VkInstanceCreateInfo ici{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
    ici.pApplicationInfo = &app;
    ici.enabledExtensionCount = uint32_t(ext.size());
    ici.ppEnabledExtensionNames = ext.data();
    VkInstance instance;
    CHECK(vkCreateInstance(&ici, nullptr, &instance));
    VkSurfaceKHR surface;
    if (!SDL_Vulkan_CreateSurface(window, instance, nullptr, &surface)) {
        fprintf(stderr, "SDL_Vulkan_CreateSurface: %s\n", SDL_GetError());
        return 1;
    }

    // The first GPU with a graphics queue that presents to the window.
    uint32_t n_gpu = 0;
    vkEnumeratePhysicalDevices(instance, &n_gpu, nullptr);
    std::vector<VkPhysicalDevice> gpus(n_gpu);
    vkEnumeratePhysicalDevices(instance, &n_gpu, gpus.data());
    VkPhysicalDevice gpu = VK_NULL_HANDLE;
    uint32_t family = 0;
    for (VkPhysicalDevice g : gpus) {
        uint32_t n = 0;
        vkGetPhysicalDeviceQueueFamilyProperties(g, &n, nullptr);
        std::vector<VkQueueFamilyProperties> fams(n);
        vkGetPhysicalDeviceQueueFamilyProperties(g, &n, fams.data());
        for (uint32_t i = 0; i < n && !gpu; ++i) {
            VkBool32 present = VK_FALSE;
            vkGetPhysicalDeviceSurfaceSupportKHR(g, i, surface, &present);
            if ((fams[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) && present) {
                gpu = g;
                family = i;
            }
        }
        if (gpu) break;
    }
    if (!gpu) {
        fprintf(stderr, "no GPU presents to this window\n");
        return 1;
    }
    VkPhysicalDeviceProperties props;
    vkGetPhysicalDeviceProperties(gpu, &props);

    // The surface format for the mode.
    uint32_t n_fmt = 0;
    vkGetPhysicalDeviceSurfaceFormatsKHR(gpu, surface, &n_fmt, nullptr);
    std::vector<VkSurfaceFormatKHR> fmts(n_fmt);
    vkGetPhysicalDeviceSurfaceFormatsKHR(gpu, surface, &n_fmt, fmts.data());
    VkSurfaceFormatKHR chosen{VK_FORMAT_UNDEFINED, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR};
    for (const auto& f : fmts) {
        bool ok = false;
        if (g_mode == Sdr)
            ok = f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR &&
                 (f.format == VK_FORMAT_B8G8R8A8_UNORM || f.format == VK_FORMAT_R8G8B8A8_UNORM);
        else if (g_mode == Hdr10)
            ok = f.colorSpace == VK_COLOR_SPACE_HDR10_ST2084_EXT &&
                 (f.format == VK_FORMAT_A2B10G10R10_UNORM_PACK32 || f.format == VK_FORMAT_A2R10G10B10_UNORM_PACK32);
        else
            ok = f.colorSpace == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT && f.format == VK_FORMAT_R16G16B16A16_SFLOAT;
        if (ok) {
            chosen = f;
            break;
        }
    }
    if (chosen.format == VK_FORMAT_UNDEFINED) {
        fprintf(stderr, "%s: no such surface format on %s (is this an XWayland window?)\n", mode.c_str(), props.deviceName);
        return 1;
    }
    printf("%s on %s: format %d, colour space %d, white %.0f nits\n", mode.c_str(), props.deviceName,
           int(chosen.format), int(chosen.colorSpace), double(g_white));

    float prio = 1.0f;
    VkDeviceQueueCreateInfo qci{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
    qci.queueFamilyIndex = family;
    qci.queueCount = 1;
    qci.pQueuePriorities = &prio;
    const char* dev_ext[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    VkDeviceCreateInfo dci{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
    dci.queueCreateInfoCount = 1;
    dci.pQueueCreateInfos = &qci;
    dci.enabledExtensionCount = 1;
    dci.ppEnabledExtensionNames = dev_ext;
    VkDevice dev;
    CHECK(vkCreateDevice(gpu, &dci, nullptr, &dev));
    VkQueue queue;
    vkGetDeviceQueue(dev, family, 0, &queue);

    VkAttachmentDescription att{};
    att.format = chosen.format;
    att.samples = VK_SAMPLE_COUNT_1_BIT;
    att.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
    att.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
    att.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE;
    att.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE;
    att.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED;
    att.finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
    VkAttachmentReference ref{0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription sub{};
    sub.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS;
    sub.colorAttachmentCount = 1;
    sub.pColorAttachments = &ref;
    VkSubpassDependency dep{};
    dep.srcSubpass = VK_SUBPASS_EXTERNAL;
    dep.dstSubpass = 0;
    dep.srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
    dep.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT;
    VkRenderPassCreateInfo rpci{VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO};
    rpci.attachmentCount = 1;
    rpci.pAttachments = &att;
    rpci.subpassCount = 1;
    rpci.pSubpasses = &sub;
    rpci.dependencyCount = 1;
    rpci.pDependencies = &dep;
    VkRenderPass pass;
    CHECK(vkCreateRenderPass(dev, &rpci, nullptr, &pass));

    VkCommandPoolCreateInfo pci{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    pci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
    pci.queueFamilyIndex = family;
    VkCommandPool pool;
    CHECK(vkCreateCommandPool(dev, &pci, nullptr, &pool));
    VkCommandBufferAllocateInfo cai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
    cai.commandPool = pool;
    cai.level = VK_COMMAND_BUFFER_LEVEL_PRIMARY;
    cai.commandBufferCount = 1;
    VkCommandBuffer cmd;
    CHECK(vkAllocateCommandBuffers(dev, &cai, &cmd));
    VkFenceCreateInfo fci{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
    fci.flags = VK_FENCE_CREATE_SIGNALED_BIT;
    VkFence fence;
    CHECK(vkCreateFence(dev, &fci, nullptr, &fence));
    VkSemaphoreCreateInfo sci{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    VkSemaphore acquired;
    CHECK(vkCreateSemaphore(dev, &sci, nullptr, &acquired));

    Swapchain sc;
    auto destroy = [&](Swapchain& s) {
        vkDeviceWaitIdle(dev);
        for (auto fb : s.framebuffers) vkDestroyFramebuffer(dev, fb, nullptr);
        for (auto v : s.views) vkDestroyImageView(dev, v, nullptr);
        for (auto d : s.done) vkDestroySemaphore(dev, d, nullptr);
        s.framebuffers.clear();
        s.views.clear();
        s.done.clear();
    };
    auto create = [&]() {
        VkSurfaceCapabilitiesKHR caps;
        CHECK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(gpu, surface, &caps));
        VkExtent2D extent = caps.currentExtent;
        if (extent.width == 0xFFFFFFFFu) {
            int w = 0, h = 0;
            SDL_GetWindowSizeInPixels(window, &w, &h);
            extent = {uint32_t(w), uint32_t(h)};
        }
        VkSwapchainCreateInfoKHR ci{VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
        ci.surface = surface;
        ci.minImageCount = std::max(3u, caps.minImageCount);
        if (caps.maxImageCount) ci.minImageCount = std::min(ci.minImageCount, caps.maxImageCount);
        ci.imageFormat = chosen.format;
        ci.imageColorSpace = chosen.colorSpace;
        ci.imageExtent = extent;
        ci.imageArrayLayers = 1;
        ci.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
        ci.preTransform = caps.currentTransform;
        ci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
        ci.presentMode = VK_PRESENT_MODE_FIFO_KHR;
        ci.clipped = VK_TRUE;
        ci.oldSwapchain = sc.handle;
        VkSwapchainKHR handle;
        CHECK(vkCreateSwapchainKHR(dev, &ci, nullptr, &handle));
        destroy(sc);
        if (sc.handle) vkDestroySwapchainKHR(dev, sc.handle, nullptr);
        sc.handle = handle;
        sc.extent = extent;
        uint32_t n = 0;
        vkGetSwapchainImagesKHR(dev, handle, &n, nullptr);
        std::vector<VkImage> images(n);
        vkGetSwapchainImagesKHR(dev, handle, &n, images.data());
        for (VkImage im : images) {
            VkImageViewCreateInfo vi{VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
            vi.image = im;
            vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
            vi.format = chosen.format;
            vi.subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
            VkImageView view;
            CHECK(vkCreateImageView(dev, &vi, nullptr, &view));
            VkFramebufferCreateInfo fi{VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO};
            fi.renderPass = pass;
            fi.attachmentCount = 1;
            fi.pAttachments = &view;
            fi.width = extent.width;
            fi.height = extent.height;
            fi.layers = 1;
            VkFramebuffer fb;
            CHECK(vkCreateFramebuffer(dev, &fi, nullptr, &fb));
            VkSemaphore done;
            CHECK(vkCreateSemaphore(dev, &sci, nullptr, &done));
            sc.views.push_back(view);
            sc.framebuffers.push_back(fb);
            sc.done.push_back(done);
        }
        printf("swapchain %ux%u, %u images\n", extent.width, extent.height, n);
    };
    create();

    VkClearColorValue bg = colour(0x1a1a1a);
    auto show_white = [&] {
        char title[96];
        snprintf(title, sizeof title, "SessionScope HDR test: %s, white %.0f nits", mode.c_str(), double(g_white));
        SDL_SetWindowTitle(window, title);
    };
    show_white();
    const uint32_t refs[3] = {0xffffff, 0x5aaeff, 0xf86a2b};
    const Uint64 end = SDL_GetTicks() + Uint64(seconds) * 1000;
    bool running = true, stale = false;
    uint64_t frames = 0;
    while (running && SDL_GetTicks() < end) {
        SDL_Event e;
        while (SDL_PollEvent(&e)) {
            if (e.type == SDL_EVENT_QUIT || (e.type == SDL_EVENT_KEY_DOWN && e.key.key == SDLK_ESCAPE)) running = false;
            if (e.type == SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED) stale = true;
            if (e.type == SDL_EVENT_KEY_DOWN && g_mode != Sdr && (e.key.key == SDLK_UP || e.key.key == SDLK_DOWN)) {
                g_white *= e.key.key == SDLK_UP ? 1.05f : 1.0f / 1.05f;
                bg = colour(0x1a1a1a);
                show_white();
                printf("white %.0f nits\n", double(g_white));
                fflush(stdout);
            }
        }
        if (stale) {
            create();
            stale = false;
        }
        CHECK(vkWaitForFences(dev, 1, &fence, VK_TRUE, UINT64_MAX));
        uint32_t index = 0;
        VkResult r = vkAcquireNextImageKHR(dev, sc.handle, UINT64_MAX, acquired, VK_NULL_HANDLE, &index);
        if (r == VK_ERROR_OUT_OF_DATE_KHR) {
            stale = true;
            continue;
        }
        if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) CHECK(r);
        CHECK(vkResetFences(dev, 1, &fence));

        VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        CHECK(vkBeginCommandBuffer(cmd, &bi));
        VkClearValue clear{};
        clear.color = bg;
        VkRenderPassBeginInfo rp{VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO};
        rp.renderPass = pass;
        rp.framebuffer = sc.framebuffers[index];
        rp.renderArea = {{0, 0}, sc.extent};
        rp.clearValueCount = 1;
        rp.pClearValues = &clear;
        vkCmdBeginRenderPass(cmd, &rp, VK_SUBPASS_CONTENTS_INLINE);
        // Three squares down the right half, clear of the overlay's corners.
        const uint32_t side = sc.extent.height / 5;
        for (int i = 0; i < 3; ++i) {
            VkClearAttachment ca{VK_IMAGE_ASPECT_COLOR_BIT, 0, {}};
            ca.clearValue.color = colour(refs[i]);
            VkClearRect rect{};
            rect.rect.offset = {int32_t(sc.extent.width / 2 + side / 2 + uint32_t(i) * side * 5 / 4),
                                int32_t(sc.extent.height / 2 - side / 2)};
            rect.rect.extent = {side, side};
            rect.layerCount = 1;
            vkCmdClearAttachments(cmd, 1, &ca, 1, &rect);
        }
        vkCmdEndRenderPass(cmd);
        CHECK(vkEndCommandBuffer(cmd));
        VkPipelineStageFlags stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
        VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO};
        si.waitSemaphoreCount = 1;
        si.pWaitSemaphores = &acquired;
        si.pWaitDstStageMask = &stage;
        si.commandBufferCount = 1;
        si.pCommandBuffers = &cmd;
        si.signalSemaphoreCount = 1;
        si.pSignalSemaphores = &sc.done[index];
        CHECK(vkQueueSubmit(queue, 1, &si, fence));
        VkPresentInfoKHR pi{VK_STRUCTURE_TYPE_PRESENT_INFO_KHR};
        pi.waitSemaphoreCount = 1;
        pi.pWaitSemaphores = &sc.done[index];
        pi.swapchainCount = 1;
        pi.pSwapchains = &sc.handle;
        pi.pImageIndices = &index;
        r = vkQueuePresentKHR(queue, &pi);
        if (r == VK_ERROR_OUT_OF_DATE_KHR || r == VK_SUBOPTIMAL_KHR) stale = true;
        else if (r != VK_SUCCESS) CHECK(r);
        ++frames;
    }
    printf("%llu frames\n", (unsigned long long)frames);
    destroy(sc);
    vkDestroySwapchainKHR(dev, sc.handle, nullptr);
    vkDestroySemaphore(dev, acquired, nullptr);
    vkDestroyFence(dev, fence, nullptr);
    vkDestroyCommandPool(dev, pool, nullptr);
    vkDestroyRenderPass(dev, pass, nullptr);
    vkDestroyDevice(dev, nullptr);
    vkDestroySurfaceKHR(instance, surface, nullptr);
    vkDestroyInstance(instance, nullptr);
    SDL_DestroyWindow(window);
    SDL_Quit();
    return 0;
}
