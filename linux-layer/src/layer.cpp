// SessionScope Vulkan layer (Linux): frame timing for games.
//
// Loaded by the Vulkan loader into games started with SESSIONSCOPE_LAYER=1
// (Steam launch options: SESSIONSCOPE_LAYER=1 %command%). Proton games run on
// Vulkan through DXVK / VKD3D-Proton, so DirectX 11 and 12 games come through
// here too.
//
// On every vkQueuePresentKHR it stores the time (CLOCK_MONOTONIC, ns) in a
// ring in shared memory, /dev/shm/sessionscope-<pid> (layout in shm.h), which
// SessionScope reads the way it reads PresentMon on Windows. It also writes a
// summary line every 10 s to ~/.local/state/sessionscope/layer.log, so the
// layer can be checked without the app.
//
// Prototype scope: timing only, no drawing. The layer never changes what the
// game submits and passes every call straight on.

#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <mutex>
#include <string>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <unordered_map>
#include <vector>

#include "shm.h"

#define SS_EXPORT extern "C" __attribute__((visibility("default")))

namespace {

// ---------------------------------------------------------------- helpers

uint64_t now_ns() {
    timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return uint64_t(ts.tv_sec) * 1000000000ull + uint64_t(ts.tv_nsec);
}

// The loader's dispatch table pointer: the same for an instance or device and
// every object made from it (queues, command buffers).
template <typename T> void* key(T handle) { return *reinterpret_cast<void**>(handle); }

std::string read_file(const char* path, size_t max = 65536) {
    std::string out;
    FILE* f = fopen(path, "rb");
    if (!f) return out;
    out.resize(max);
    out.resize(fread(&out[0], 1, max, f));
    fclose(f);
    return out;
}

std::string self_exe() {
    char buf[4096];
    ssize_t n = readlink("/proc/self/exe", buf, sizeof buf - 1);
    return n > 0 ? std::string(buf, size_t(n)) : std::string();
}

// argv[0]: under Wine / Proton this is the Windows exe's path
// (e.g. "Z:\...\Resonance.exe" or "C:\...\Game.exe"), not wine-preloader.
std::string self_argv0() {
    std::string cmd = read_file("/proc/self/cmdline");
    return std::string(cmd.c_str());
}

std::string env(const char* name) {
    const char* v = getenv(name);
    return v ? v : "";
}

void copy_str(char* dst, size_t cap, const std::string& s) {
    size_t n = std::min(cap - 1, s.size());
    memcpy(dst, s.data(), n);
    dst[n] = 0;
}

// ---------------------------------------------------------------- log

int g_log = -1;
std::once_flag g_log_once;

void log_line(const char* fmt, ...) {
    std::call_once(g_log_once, [] {
        std::string dir = env("XDG_STATE_HOME");
        if (dir.empty()) dir = env("HOME") + "/.local/state";
        dir += "/sessionscope";
        // mkdir -p for the last two levels (~/.local/state may not exist)
        mkdir(dir.substr(0, dir.rfind('/')).c_str(), 0755);
        mkdir(dir.c_str(), 0755);
        g_log = open((dir + "/layer.log").c_str(), O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
    });
    if (g_log < 0) return;
    char line[1024];
    time_t t = time(nullptr);
    tm lt;
    localtime_r(&t, &lt);
    int n = int(strftime(line, sizeof line, "%Y-%m-%d %H:%M:%S ", &lt));
    n += snprintf(line + n, sizeof line - size_t(n), "[%d] ", int(getpid()));
    va_list ap;
    va_start(ap, fmt);
    n += vsnprintf(line + n, sizeof line - size_t(n) - 1, fmt, ap);
    va_end(ap);
    if (n > int(sizeof line) - 2) n = int(sizeof line) - 2;
    line[n++] = '\n';
    ssize_t w = write(g_log, line, size_t(n));
    (void)w;
}

// ---------------------------------------------------------------- shared memory

ss::Header* g_shm = nullptr;
std::once_flag g_shm_once;
char g_shm_name[64];

void open_shm() {
    snprintf(g_shm_name, sizeof g_shm_name, "/sessionscope-%d", int(getpid()));
    int fd = shm_open(g_shm_name, O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    if (fd < 0) {
        log_line("shared memory %s: %s", g_shm_name, strerror(errno));
        return;
    }
    size_t size = sizeof(ss::Header) + sizeof(ss::Frame) * ss::kCapacity;
    if (ftruncate(fd, off_t(size)) != 0) {
        log_line("shared memory size: %s", strerror(errno));
        close(fd);
        return;
    }
    void* p = mmap(nullptr, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (p == MAP_FAILED) {
        log_line("shared memory map: %s", strerror(errno));
        return;
    }
    auto* h = static_cast<ss::Header*>(p);
    h->version = ss::kVersion;
    h->header_size = sizeof(ss::Header);
    h->frame_size = sizeof(ss::Frame);
    h->capacity = ss::kCapacity;
    h->pid = uint32_t(getpid());
    h->start_ns = now_ns();
    copy_str(h->exe, sizeof h->exe, self_exe());
    copy_str(h->argv0, sizeof h->argv0, self_argv0());
    std::string app = env("SteamAppId");
    if (app.empty()) app = env("STEAM_COMPAT_APP_ID");
    copy_str(h->steam_app_id, sizeof h->steam_app_id, app);
    h->written.store(0, std::memory_order_relaxed);
    memcpy(h->magic, ss::kMagic, sizeof h->magic);  // last: readers check it
    g_shm = h;
}

// Removed when the game exits normally; SessionScope deletes ones left by a
// crash (their pid is gone).
struct ShmCleanup {
    ~ShmCleanup() {
        if (g_shm) shm_unlink(g_shm_name);
    }
} g_cleanup;

// ---------------------------------------------------------------- dispatch

struct InstanceData {
    PFN_vkGetInstanceProcAddr gipa = nullptr;
    PFN_vkDestroyInstance destroy = nullptr;
    PFN_vkGetPhysicalDeviceProperties properties = nullptr;
    uint32_t api_version = 0;
    std::string app_name, engine_name;
};

struct SwapchainInfo {
    uint32_t id = 0;
    uint32_t width = 0, height = 0;
    VkFormat format = VK_FORMAT_UNDEFINED;
    VkPresentModeKHR mode = VK_PRESENT_MODE_FIFO_KHR;
};

struct DeviceData {
    PFN_vkGetDeviceProcAddr gdpa = nullptr;
    PFN_vkDestroyDevice destroy = nullptr;
    PFN_vkQueuePresentKHR present = nullptr;
    PFN_vkCreateSwapchainKHR create_swapchain = nullptr;
    PFN_vkDestroySwapchainKHR destroy_swapchain = nullptr;
    std::unordered_map<VkSwapchainKHR, SwapchainInfo> swapchains;
};

std::mutex g_lock;
std::unordered_map<void*, InstanceData> g_instances;
std::unordered_map<void*, DeviceData> g_devices;
uint32_t g_next_swapchain = 1;

// ---------------------------------------------------------------- 10 s summary

struct Stats {
    uint64_t window_start = 0;
    uint64_t last = 0;
    std::vector<float> ms;  // frame intervals in this window
    uint32_t swapchain = 0;
} g_stats;

void summarize(uint64_t t) {
    auto& s = g_stats;
    if (s.ms.empty()) return;
    double secs = double(t - s.window_start) / 1e9;
    std::vector<float> v = s.ms;
    std::sort(v.begin(), v.end());
    // 1% low: average of the slowest 1% of frames, as SessionScope computes it
    size_t n1 = std::max<size_t>(1, v.size() / 100);
    double slow = 0;
    for (size_t i = v.size() - n1; i < v.size(); ++i) slow += v[i];
    slow /= double(n1);
    log_line("%zu frames in %.1f s: %.1f fps, 1%% low %.1f fps, median %.2f ms, slowest %.1f ms (swapchain %u)",
             v.size(), secs, double(v.size()) / secs, 1000.0 / slow, double(v[v.size() / 2]), double(v.back()),
             s.swapchain);
    s.ms.clear();
    s.window_start = t;
}

void on_present(uint32_t swapchain_id) {
    uint64_t t = now_ns();
    std::call_once(g_shm_once, open_shm);
    if (g_shm) {
        uint64_t i = g_shm->written.load(std::memory_order_relaxed);
        ss::Frame& f = reinterpret_cast<ss::Frame*>(g_shm + 1)[i % ss::kCapacity];
        f.present_ns = t;
        f.swapchain = swapchain_id;
        f.flags = 0;
        g_shm->written.store(i + 1, std::memory_order_release);
    }
    auto& s = g_stats;
    if (s.window_start == 0) {
        s.window_start = t;
        log_line("first frame: exe %s, argv0 %s, SteamAppId %s", self_exe().c_str(), self_argv0().c_str(),
                 env("SteamAppId").c_str());
    }
    // Several swapchains (a launcher window, a menu): the summary follows the
    // one presenting most recently, which is good enough for a prototype; the
    // app picks the busiest one per second, as on Windows.
    if (s.last != 0 && swapchain_id == s.swapchain) s.ms.push_back(float(double(t - s.last) / 1e6));
    s.swapchain = swapchain_id;
    s.last = t;
    if (t - s.window_start >= 10000000000ull) summarize(t);
}

// ---------------------------------------------------------------- instance

VKAPI_ATTR VkResult VKAPI_CALL ss_CreateInstance(const VkInstanceCreateInfo* info, const VkAllocationCallbacks* alloc,
                                                 VkInstance* out) {
    auto* link = static_cast<VkLayerInstanceCreateInfo*>(const_cast<void*>(info->pNext));
    while (link && !(link->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO && link->function == VK_LAYER_LINK_INFO))
        link = static_cast<VkLayerInstanceCreateInfo*>(const_cast<void*>(link->pNext));
    if (!link) return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr gipa = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;  // the next layer sees its own link
    auto create = reinterpret_cast<PFN_vkCreateInstance>(gipa(VK_NULL_HANDLE, "vkCreateInstance"));
    VkResult r = create(info, alloc, out);
    if (r != VK_SUCCESS) return r;

    InstanceData d;
    d.gipa = gipa;
    d.destroy = reinterpret_cast<PFN_vkDestroyInstance>(gipa(*out, "vkDestroyInstance"));
    d.properties = reinterpret_cast<PFN_vkGetPhysicalDeviceProperties>(gipa(*out, "vkGetPhysicalDeviceProperties"));
    if (auto* ai = info->pApplicationInfo) {
        d.api_version = ai->apiVersion;
        if (ai->pApplicationName) d.app_name = ai->pApplicationName;
        if (ai->pEngineName) d.engine_name = ai->pEngineName;
    }
    log_line("instance: app \"%s\", engine \"%s\", Vulkan %u.%u", d.app_name.c_str(), d.engine_name.c_str(),
             VK_API_VERSION_MAJOR(d.api_version), VK_API_VERSION_MINOR(d.api_version));
    std::lock_guard<std::mutex> g(g_lock);
    g_instances[key(*out)] = d;
    return VK_SUCCESS;
}

VKAPI_ATTR void VKAPI_CALL ss_DestroyInstance(VkInstance instance, const VkAllocationCallbacks* alloc) {
    PFN_vkDestroyInstance destroy;
    {
        std::lock_guard<std::mutex> g(g_lock);
        auto it = g_instances.find(key(instance));
        if (it == g_instances.end()) return;
        destroy = it->second.destroy;
        g_instances.erase(it);
    }
    destroy(instance, alloc);
}

// ---------------------------------------------------------------- device

VKAPI_ATTR VkResult VKAPI_CALL ss_CreateDevice(VkPhysicalDevice gpu, const VkDeviceCreateInfo* info,
                                               const VkAllocationCallbacks* alloc, VkDevice* out) {
    auto* link = static_cast<VkLayerDeviceCreateInfo*>(const_cast<void*>(info->pNext));
    while (link && !(link->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO && link->function == VK_LAYER_LINK_INFO))
        link = static_cast<VkLayerDeviceCreateInfo*>(const_cast<void*>(link->pNext));
    if (!link) return VK_ERROR_INITIALIZATION_FAILED;
    PFN_vkGetInstanceProcAddr gipa = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    PFN_vkGetDeviceProcAddr gdpa = link->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    auto create = reinterpret_cast<PFN_vkCreateDevice>(gipa(VK_NULL_HANDLE, "vkCreateDevice"));
    VkResult r = create(gpu, info, alloc, out);
    if (r != VK_SUCCESS) return r;

    DeviceData d;
    d.gdpa = gdpa;
    d.destroy = reinterpret_cast<PFN_vkDestroyDevice>(gdpa(*out, "vkDestroyDevice"));
    d.present = reinterpret_cast<PFN_vkQueuePresentKHR>(gdpa(*out, "vkQueuePresentKHR"));
    d.create_swapchain = reinterpret_cast<PFN_vkCreateSwapchainKHR>(gdpa(*out, "vkCreateSwapchainKHR"));
    d.destroy_swapchain = reinterpret_cast<PFN_vkDestroySwapchainKHR>(gdpa(*out, "vkDestroySwapchainKHR"));

    // The GPU's name, through the instance that owns it.
    {
        std::lock_guard<std::mutex> g(g_lock);
        auto it = g_instances.find(key(gpu));
        if (it != g_instances.end()) {
            if (auto props = it->second.properties) {
                VkPhysicalDeviceProperties p;
                props(gpu, &p);
                log_line("device: %s, driver version 0x%x", p.deviceName, p.driverVersion);
            }
        }
        g_devices[key(*out)] = d;
    }
    return VK_SUCCESS;
}

VKAPI_ATTR void VKAPI_CALL ss_DestroyDevice(VkDevice device, const VkAllocationCallbacks* alloc) {
    PFN_vkDestroyDevice destroy;
    {
        std::lock_guard<std::mutex> g(g_lock);
        auto it = g_devices.find(key(device));
        if (it == g_devices.end()) return;
        destroy = it->second.destroy;
        g_devices.erase(it);
        if (g_stats.window_start) summarize(now_ns());
    }
    destroy(device, alloc);
}

// ---------------------------------------------------------------- swapchain and present

VKAPI_ATTR VkResult VKAPI_CALL ss_CreateSwapchainKHR(VkDevice device, const VkSwapchainCreateInfoKHR* info,
                                                     const VkAllocationCallbacks* alloc, VkSwapchainKHR* out) {
    PFN_vkCreateSwapchainKHR create;
    {
        std::lock_guard<std::mutex> g(g_lock);
        create = g_devices[key(device)].create_swapchain;
    }
    VkResult r = create(device, info, alloc, out);
    if (r != VK_SUCCESS) return r;
    std::call_once(g_shm_once, open_shm);
    std::lock_guard<std::mutex> g(g_lock);
    SwapchainInfo s;
    s.id = g_next_swapchain++;
    s.width = info->imageExtent.width;
    s.height = info->imageExtent.height;
    s.format = info->imageFormat;
    s.mode = info->presentMode;
    g_devices[key(device)].swapchains[*out] = s;
    log_line("swapchain %u: %ux%u, format %d, colour space %d, present mode %d, %u images", s.id, s.width, s.height,
             int(s.format), int(info->imageColorSpace), int(s.mode), info->minImageCount);
    if (g_shm) {
        g_shm->width = s.width;
        g_shm->height = s.height;
        g_shm->format = uint32_t(s.format);
        g_shm->color_space = uint32_t(info->imageColorSpace);
        g_shm->present_mode = uint32_t(s.mode);
    }
    return VK_SUCCESS;
}

VKAPI_ATTR void VKAPI_CALL ss_DestroySwapchainKHR(VkDevice device, VkSwapchainKHR swapchain,
                                                  const VkAllocationCallbacks* alloc) {
    PFN_vkDestroySwapchainKHR destroy;
    {
        std::lock_guard<std::mutex> g(g_lock);
        auto& d = g_devices[key(device)];
        destroy = d.destroy_swapchain;
        d.swapchains.erase(swapchain);
    }
    destroy(device, swapchain, alloc);
}

VKAPI_ATTR VkResult VKAPI_CALL ss_QueuePresentKHR(VkQueue queue, const VkPresentInfoKHR* info) {
    PFN_vkQueuePresentKHR present;
    {
        std::lock_guard<std::mutex> g(g_lock);
        auto& d = g_devices[key(queue)];
        present = d.present;
        uint32_t id = 0;
        if (info->swapchainCount > 0) {
            auto it = d.swapchains.find(info->pSwapchains[0]);
            if (it != d.swapchains.end()) id = it->second.id;
        }
        on_present(id);
    }
    return present(queue, info);
}

// ---------------------------------------------------------------- proc addr

PFN_vkVoidFunction device_hook(const char* name);

VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL ss_GetDeviceProcAddr(VkDevice device, const char* name) {
    if (PFN_vkVoidFunction f = device_hook(name)) return f;
    std::lock_guard<std::mutex> g(g_lock);
    auto it = g_devices.find(key(device));
    return it == g_devices.end() ? nullptr : it->second.gdpa(device, name);
}

PFN_vkVoidFunction device_hook(const char* name) {
#define HOOK(fn) \
    if (strcmp(name, "vk" #fn) == 0) return reinterpret_cast<PFN_vkVoidFunction>(ss_##fn)
    HOOK(GetDeviceProcAddr);
    HOOK(DestroyDevice);
    HOOK(CreateSwapchainKHR);
    HOOK(DestroySwapchainKHR);
    HOOK(QueuePresentKHR);
    return nullptr;
}

VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL ss_GetInstanceProcAddr(VkInstance instance, const char* name) {
    HOOK(GetInstanceProcAddr);
    HOOK(CreateInstance);
    HOOK(DestroyInstance);
    HOOK(CreateDevice);
    if (PFN_vkVoidFunction f = device_hook(name)) return f;
#undef HOOK
    if (!instance) return nullptr;
    std::lock_guard<std::mutex> g(g_lock);
    auto it = g_instances.find(key(instance));
    return it == g_instances.end() ? nullptr : it->second.gipa(instance, name);
}

}  // namespace

// ---------------------------------------------------------------- loader entry point

SS_EXPORT VKAPI_ATTR VkResult VKAPI_CALL vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface* v) {
    if (!v || v->sType != LAYER_NEGOTIATE_INTERFACE_STRUCT) return VK_ERROR_INITIALIZATION_FAILED;
    if (v->loaderLayerInterfaceVersion >= 2) {
        v->pfnGetInstanceProcAddr = ss_GetInstanceProcAddr;
        v->pfnGetDeviceProcAddr = ss_GetDeviceProcAddr;
        v->pfnGetPhysicalDeviceProcAddr = nullptr;
        v->loaderLayerInterfaceVersion = 2;
    }
    return VK_SUCCESS;
}
