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
// It also reads the overlay's settings and figures from SessionScope
// (/dev/shm/sessionscope-overlay-<pid>, overlay-hook/src/shared.h), logs
// them with the summary, and while the overlay is shown draws it into each
// presented image (render.cpp, with the Windows overlay's draw.cpp and ImGui). Otherwise the
// layer passes every call straight on; the one change it makes is asking for
// swapchain images that can be drawn into.

#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <map>
#include <mutex>
#include <string>
#include <sys/mman.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#include <unordered_map>
#include <vector>

#include "log.h"
#include "render.h"
#include "shm.h"
#include "../../overlay-hook/src/draw.h"
#include "../../overlay-hook/src/shared.h"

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

}  // namespace

void ss::log_line(const char* fmt, ...) {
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

namespace {

using ss::log_line;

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

// ---------------------------------------------------------------- overlay block
//
// SessionScope writes the overlay's settings and figures to
// /dev/shm/sessionscope-overlay-<pid> (shared::Block, the Windows DLL's layout)
// while it follows this game, and removes it when it stops. The layer looks
// for it once a second, and again when the figures stop changing (SessionScope
// restarted: a new block under the same name).

struct Overlay {
    shared::Block* block = nullptr;
    ino_t inode = 0;
    uint64_t checked_ns = 0;
    uint64_t last_updated_ms = 0;
    uint64_t updated_seen_ns = 0;  // when updated_ms last changed
    shared::Block copy{};          // the latest consistent copy
    bool have_copy = false;
} g_overlay;

void overlay_detach(const char* why) {
    auto& o = g_overlay;
    if (!o.block) return;
    munmap(o.block, sizeof(shared::Block));
    o.block = nullptr;
    o.have_copy = false;
    log_line("overlay: block closed (%s)", why);
}

// Opens the block if there is one (or a new one replaced it).
void overlay_open() {
    auto& o = g_overlay;
    char name[64];
    snprintf(name, sizeof name, "/sessionscope-overlay-%d", int(getpid()));
    int fd = shm_open(name, O_RDWR | O_CLOEXEC, 0);
    if (fd < 0) {
        if (o.block) overlay_detach("SessionScope removed it");
        return;
    }
    struct stat st;
    if (fstat(fd, &st) != 0 || size_t(st.st_size) < sizeof(shared::Block) || (o.block && st.st_ino == o.inode)) {
        close(fd);
        return;
    }
    void* p = mmap(nullptr, sizeof(shared::Block), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (p == MAP_FAILED) return;
    auto* b = static_cast<shared::Block*>(p);
    if (b->magic != shared::kMagic || b->version != shared::kVersion) {
        log_line("overlay: block %s has magic %08x version %u, expected %08x version %u", name, b->magic, b->version,
                 shared::kMagic, shared::kVersion);
        munmap(p, sizeof(shared::Block));
        return;
    }
    if (o.block) overlay_detach("replaced by a new one");
    o.block = b;
    o.inode = st.st_ino;
    o.last_updated_ms = 0;
    o.updated_seen_ns = now_ns();
    b->dll_api = 1;  // Vulkan
    __atomic_store_n(&b->dll_state, uint32_t(shared::Loaded), __ATOMIC_RELEASE);
    log_line("overlay: block %s open", name);
}

// A consistent copy of SessionScope's fields (sequence lock: seq is odd while it writes).
bool overlay_read(shared::Block& out) {
    const shared::Block* b = g_overlay.block;
    for (int tries = 0; tries < 4; ++tries) {
        uint32_t before = __atomic_load_n(&b->seq, __ATOMIC_ACQUIRE);
        if (before & 1) continue;
        memcpy(&out, const_cast<const void*>(static_cast<const volatile void*>(b)), sizeof out);
        __atomic_thread_fence(__ATOMIC_ACQUIRE);
        if (__atomic_load_n(&b->seq, __ATOMIC_RELAXED) == before) return true;
    }
    return false;
}

// Once per present (under g_lock).
void overlay_tick(uint64_t t) {
    auto& o = g_overlay;
    bool stale = o.block && t - o.updated_seen_ns > 3000000000ull;
    if (t - o.checked_ns >= 1000000000ull && (!o.block || stale)) {
        o.checked_ns = t;
        overlay_open();
    }
    if (!o.block) return;
    shared::Block copy;
    if (overlay_read(copy)) {
        if (copy.updated_ms != o.last_updated_ms) {
            o.last_updated_ms = copy.updated_ms;
            o.updated_seen_ns = t;
        }
        o.copy = copy;
        o.have_copy = true;
    }
}

int64_t wall_ms() {
    timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    return int64_t(now.tv_sec) * 1000 + now.tv_nsec / 1000000;
}

// What to draw: shown while SessionScope says so and keeps the figures fresh
// (a stopped or hung app leaves no stale overlay behind).
ss::Panel overlay_panel() {
    auto& o = g_overlay;
    ss::Panel p;
    // Development: SESSIONSCOPE_OVERLAY_TEST=1 draws without SessionScope, =blink
    // switches it on and off every second.
    static const std::string test = env("SESSIONSCOPE_OVERLAY_TEST");
    if (test == "1" || test == "blink") {
        static shared::Block sample;
        static bool made = false;
        if (!made) {
            SampleBlock(sample);
            // SESSIONSCOPE_OVERLAY_CORNER=0..5 (top-left, top-center, top-right, bottom-...),
            // SESSIONSCOPE_OVERLAY_LAYOUT=0 full / 1 compact, SESSIONSCOPE_OVERLAY_SIZE=0..2.
            const std::string corner = env("SESSIONSCOPE_OVERLAY_CORNER"), layout = env("SESSIONSCOPE_OVERLAY_LAYOUT"),
                              size = env("SESSIONSCOPE_OVERLAY_SIZE");
            if (!corner.empty()) sample.corner = uint8_t(atoi(corner.c_str()));
            if (!layout.empty()) sample.layout = uint8_t(atoi(layout.c_str()));
            if (!size.empty()) sample.size = uint8_t(atoi(size.c_str()));
            made = true;
        }
        p.visible = test == "1" || (now_ns() / 1000000000ull) % 2 == 0;
        p.data = &sample;
        return p;
    }
    if (!o.block || !o.have_copy) return p;
    p.visible = (o.copy.flags & shared::Visible) && wall_ms() - int64_t(o.copy.updated_ms) < 3000;
    p.data = &o.copy;
    return p;
}

// Tells SessionScope what the layer does (the DLL's fields: state, frames drawn).
void overlay_drawn(ss::DrawResult r) {
    auto& o = g_overlay;
    static bool failed_logged = false;
    if (r == ss::DrawResult::Failed && !failed_logged) {
        failed_logged = true;
        log_line("overlay: drawing failed");
    }
    if (!o.block || r == ss::DrawResult::Skipped) return;
    uint32_t state = r == ss::DrawResult::Drawn ? shared::Drawing : shared::Failed;
    if (__atomic_load_n(&o.block->dll_state, __ATOMIC_RELAXED) != state) {
        __atomic_store_n(&o.block->dll_state, state, __ATOMIC_RELEASE);
        log_line("overlay: %s", state == shared::Drawing ? "drawing" : "could not draw");
    }
    if (r == ss::DrawResult::Drawn) __atomic_add_fetch(&o.block->dll_frames, 1u, __ATOMIC_RELEASE);
}

std::string fmt_value(float v, const char* unit, int decimals = 0) {
    if (std::isnan(v)) return "-";
    char buf[32];
    snprintf(buf, sizeof buf, "%.*f%s", decimals, double(v), unit);
    return buf;
}

// The figures as the layer sees them, with the 10 s summary.
void overlay_summary() {
    auto& o = g_overlay;
    if (!o.block) return;
    if (!o.have_copy) {
        log_line("overlay: no consistent copy yet");
        return;
    }
    const auto& c = o.copy;
    using namespace shared;
    auto v = [&](int i) { return c.values[i]; };
    double age = double(wall_ms() - int64_t(c.updated_ms)) / 1000.0;
    log_line("overlay: %s, %s, corner %u size %u layout %u show %02x opacity %.2f | %s fps %s ms, 1%% low %s | "
             "GPU %s %s %s | CPU %s (core %s) %s | VRAM %s/%s RAM %s/%s | %u graph frames, last %s | "
             "limit \"%s\" | written %.1f s ago",
             c.name, (c.flags & Visible) ? "visible" : "hidden", c.corner, c.size, c.layout, c.show,
             double(c.opacity), fmt_value(v(Fps), "", 1).c_str(), fmt_value(v(FrameMs), "", 2).c_str(),
             fmt_value(v(Low1), "", 1).c_str(), fmt_value(v(GpuPct), "%").c_str(),
             fmt_value(v(GpuTemp), " C").c_str(), fmt_value(v(GpuPower), " W").c_str(),
             fmt_value(v(CpuPct), "%").c_str(), fmt_value(v(CpuMaxCore), "%").c_str(),
             fmt_value(v(CpuTemp), " C").c_str(), fmt_value(v(VramUsedMb), "").c_str(),
             fmt_value(v(VramTotalMb), " MB").c_str(), fmt_value(v(RamUsedMb), "").c_str(),
             fmt_value(v(RamTotalMb), " MB").c_str(), c.frame_count,
             c.frame_count ? fmt_value(c.frames[c.frame_count - 1], " ms", 2).c_str() : "-", c.gpu_limit, age);
}

// ---------------------------------------------------------------- dispatch

struct InstanceData {
    VkInstance handle = VK_NULL_HANDLE;
    PFN_vkGetInstanceProcAddr gipa = nullptr;
    PFN_vkDestroyInstance destroy = nullptr;
    PFN_vkGetPhysicalDeviceProperties properties = nullptr;
    PFN_vkGetPhysicalDeviceQueueFamilyProperties queue_families = nullptr;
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
    PFN_vkGetDeviceQueue get_queue = nullptr;
    PFN_vkGetDeviceQueue2 get_queue2 = nullptr;
    std::unordered_map<VkSwapchainKHR, SwapchainInfo> swapchains;
    ss::Renderer* renderer = nullptr;  // draws the overlay; null if it can't on this device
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

// What the presents asked for and got, for the 10 s summary: the present mode
// (the swapchain's, or one chosen per present with VK_KHR/EXT_swapchain_maintenance1),
// the results, and the structures chained to VkPresentInfoKHR.
struct PresentDiag {
    std::map<int, uint32_t> modes, results, chained;
} g_diag;

std::string diag_counts(const std::map<int, uint32_t>& m) {
    std::string out;
    char buf[48];
    for (auto& [k, n] : m) {
        snprintf(buf, sizeof buf, "%s%d:%u", out.empty() ? "" : " ", k, n);
        out += buf;
    }
    return out.empty() ? "-" : out;
}

void diag_summary() {
    log_line("presents: modes %s | results %s | chained %s", diag_counts(g_diag.modes).c_str(),
             diag_counts(g_diag.results).c_str(), diag_counts(g_diag.chained).c_str());
    g_diag = PresentDiag{};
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
    overlay_tick(t);
    if (t - s.window_start >= 10000000000ull) {
        summarize(t);
        diag_summary();
        overlay_summary();
        log_line("overlay: %s", ss::renderer_take_stats().c_str());
    }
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
    d.handle = *out;
    d.gipa = gipa;
    d.destroy = reinterpret_cast<PFN_vkDestroyInstance>(gipa(*out, "vkDestroyInstance"));
    d.properties = reinterpret_cast<PFN_vkGetPhysicalDeviceProperties>(gipa(*out, "vkGetPhysicalDeviceProperties"));
    d.queue_families = reinterpret_cast<PFN_vkGetPhysicalDeviceQueueFamilyProperties>(
        gipa(*out, "vkGetPhysicalDeviceQueueFamilyProperties"));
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
    // The loader's callback that sets up dispatchable objects the layer makes (command buffers).
    PFN_vkSetDeviceLoaderData set_data = nullptr;
    for (auto* c = static_cast<const VkLayerDeviceCreateInfo*>(info->pNext); c;
         c = static_cast<const VkLayerDeviceCreateInfo*>(c->pNext))
        if (c->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO && c->function == VK_LOADER_DATA_CALLBACK)
            set_data = c->u.pfnSetDeviceLoaderData;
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
    d.get_queue = reinterpret_cast<PFN_vkGetDeviceQueue>(gdpa(*out, "vkGetDeviceQueue"));
    d.get_queue2 = reinterpret_cast<PFN_vkGetDeviceQueue2>(gdpa(*out, "vkGetDeviceQueue2"));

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
            if (auto qf = it->second.queue_families) {
                uint32_t n = 0;
                qf(gpu, &n, nullptr);
                std::vector<VkQueueFamilyProperties> families(n);
                qf(gpu, &n, families.data());
                ss::DeviceInfo di{it->second.handle, it->second.gipa, it->second.api_version, gpu, *out, gdpa,
                                  set_data, std::move(families)};
                d.renderer = ss::renderer_create(di);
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
        ss::renderer_destroy(it->second.renderer);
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
    // The overlay draws into the images: they must be usable as colour attachments
    // (every surface supports that usage).
    VkSwapchainCreateInfoKHR ci = *info;
    ci.imageUsage |= VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    VkResult r = create(device, &ci, alloc, out);
    if (r != VK_SUCCESS) return r;
    std::call_once(g_shm_once, open_shm);
    std::lock_guard<std::mutex> g(g_lock);
    SwapchainInfo s;
    s.id = g_next_swapchain++;
    s.width = info->imageExtent.width;
    s.height = info->imageExtent.height;
    s.format = info->imageFormat;
    s.mode = info->presentMode;
    DeviceData& dd = g_devices[key(device)];
    dd.swapchains[*out] = s;
    ss::renderer_swapchain_created(dd.renderer, *out, ci);
    log_line("swapchain %u: %ux%u, format %d, colour space %d, present mode %d, %u images", s.id, s.width, s.height,
             int(s.format), int(info->imageColorSpace), int(s.mode), info->minImageCount);
    for (auto* c = static_cast<const VkBaseInStructure*>(info->pNext); c; c = c->pNext) {
        if (c->sType == VK_STRUCTURE_TYPE_SWAPCHAIN_PRESENT_MODES_CREATE_INFO_EXT) {
            auto* m = reinterpret_cast<const VkSwapchainPresentModesCreateInfoEXT*>(c);
            std::string list;
            for (uint32_t i = 0; i < m->presentModeCount; ++i) list += " " + std::to_string(int(m->pPresentModes[i]));
            log_line("swapchain %u: may switch per present between modes%s", s.id, list.c_str());
        } else {
            log_line("swapchain %u: create info chains sType %d", s.id, int(c->sType));
        }
    }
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
        ss::renderer_swapchain_destroyed(d.renderer, swapchain);
    }
    destroy(device, swapchain, alloc);
}

VKAPI_ATTR VkResult VKAPI_CALL ss_QueuePresentKHR(VkQueue queue, const VkPresentInfoKHR* info) {
    PFN_vkQueuePresentKHR present;
    VkPresentInfoKHR changed;
    VkSemaphore wait = VK_NULL_HANDLE;
    {
        std::lock_guard<std::mutex> g(g_lock);
        auto& d = g_devices[key(queue)];
        present = d.present;
        uint32_t id = 0;
        if (info->swapchainCount > 0) {
            auto it = d.swapchains.find(info->pSwapchains[0]);
            if (it != d.swapchains.end()) id = it->second.id;
        }
        VkPresentModeKHR mode = VK_PRESENT_MODE_MAX_ENUM_KHR;
        if (info->swapchainCount > 0) {
            auto it = d.swapchains.find(info->pSwapchains[0]);
            if (it != d.swapchains.end()) mode = it->second.mode;
        }
        for (auto* c = static_cast<const VkBaseInStructure*>(info->pNext); c; c = c->pNext) {
            g_diag.chained[int(c->sType)]++;
            if (c->sType == VK_STRUCTURE_TYPE_SWAPCHAIN_PRESENT_MODE_INFO_EXT) {
                auto* m = reinterpret_cast<const VkSwapchainPresentModeInfoEXT*>(c);
                if (m->swapchainCount > 0) mode = m->pPresentModes[0];
            }
        }
        g_diag.modes[int(mode)]++;
        if (g_shm && mode != VK_PRESENT_MODE_MAX_ENUM_KHR) g_shm->present_mode = uint32_t(mode);
        on_present(id);
        // The overlay, drawn into the presented image; the present then waits on that.
        ss::DrawResult drawn = ss::renderer_draw(d.renderer, queue, *info, overlay_panel(), &wait);
        overlay_drawn(drawn);
    }
    VkResult r;
    if (wait == VK_NULL_HANDLE) {
        r = present(queue, info);
    } else {
        changed = *info;
        changed.waitSemaphoreCount = 1;
        changed.pWaitSemaphores = &wait;
        r = present(queue, &changed);
    }
    std::lock_guard<std::mutex> g(g_lock);
    g_diag.results[int(r)]++;
    return r;
}

VKAPI_ATTR void VKAPI_CALL ss_GetDeviceQueue(VkDevice device, uint32_t family, uint32_t index, VkQueue* queue) {
    PFN_vkGetDeviceQueue get;
    {
        std::lock_guard<std::mutex> g(g_lock);
        get = g_devices[key(device)].get_queue;
    }
    get(device, family, index, queue);
    std::lock_guard<std::mutex> g(g_lock);
    if (*queue) ss::renderer_queue(g_devices[key(device)].renderer, *queue, family);
}

VKAPI_ATTR void VKAPI_CALL ss_GetDeviceQueue2(VkDevice device, const VkDeviceQueueInfo2* info, VkQueue* queue) {
    PFN_vkGetDeviceQueue2 get;
    {
        std::lock_guard<std::mutex> g(g_lock);
        get = g_devices[key(device)].get_queue2;
    }
    get(device, info, queue);
    std::lock_guard<std::mutex> g(g_lock);
    if (*queue) ss::renderer_queue(g_devices[key(device)].renderer, *queue, info->queueFamilyIndex);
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
    HOOK(GetDeviceQueue);
    HOOK(GetDeviceQueue2);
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
