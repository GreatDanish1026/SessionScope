// SessionScope in-game overlay (x64). Loaded into a game by SessionScope when the game's own
// window can't be drawn over (exclusive full screen). Draws with Dear ImGui into the game's back
// buffer from an inline hook on DXGI's own Present, so it sits under every vtable/proxy layer
// (ReShade, REFramework, Streamline, Steam) and is drawn last, over their output.
//
// Rules: never take input (no window procedure hooks), never block the game, and on any failure
// stop drawing rather than retry every frame.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d11.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <atomic>
#include <cstdio>
#include <mutex>
#include <vector>

#include "MinHook.h"
#include "imgui.h"
#include "backends/imgui_impl_dx11.h"
#include "backends/imgui_impl_dx12.h"
#include "draw.h"
#include "hdr.h"
#include "log.h"
#include "shared.h"

#pragma comment(lib, "d3d11.lib")
#pragma comment(lib, "d3d12.lib")
#pragma comment(lib, "dxgi.lib")

namespace {

using PresentFn = HRESULT(STDMETHODCALLTYPE*)(IDXGISwapChain*, UINT, UINT);
using Present1Fn = HRESULT(STDMETHODCALLTYPE*)(IDXGISwapChain1*, UINT, UINT, const DXGI_PRESENT_PARAMETERS*);
using ResizeBuffersFn = HRESULT(STDMETHODCALLTYPE*)(IDXGISwapChain*, UINT, UINT, UINT, DXGI_FORMAT, UINT);
using ResizeBuffers1Fn = HRESULT(STDMETHODCALLTYPE*)(IDXGISwapChain3*, UINT, UINT, UINT, DXGI_FORMAT, UINT, const UINT*, IUnknown* const*);
using ExecuteCommandListsFn = void(STDMETHODCALLTYPE*)(ID3D12CommandQueue*, UINT, ID3D12CommandList* const*);
using SetColorSpace1Fn = HRESULT(STDMETHODCALLTYPE*)(IDXGISwapChain3*, DXGI_COLOR_SPACE_TYPE);

PresentFn g_present = nullptr;
Present1Fn g_present1 = nullptr;
ResizeBuffersFn g_resize = nullptr;
ResizeBuffers1Fn g_resize1 = nullptr;
ExecuteCommandListsFn g_execute = nullptr;
SetColorSpace1Fn g_colorspace = nullptr;

// The colour space a game set on its swap chain (SetColorSpace1). Set before we were loaded, it is
// unknown: then it is inferred from the buffer format and the display's mode (see ChooseOutput).
std::atomic<IDXGISwapChain*> g_cs_chain{nullptr};
std::atomic<int> g_cs{-1};
std::atomic<bool> g_cs_changed{false};

void OnPresent(IDXGISwapChain* chain);
thread_local int t_depth = 0;  // a Present inside our Present (another overlay's) is passed straight on
std::mutex g_lock;
std::atomic<bool> g_failed{false};

// ------------------------------------------------------------------ SessionScope's shared block
shared::Block* g_block = nullptr;  // null when loaded without SessionScope (development): sample figures

void SetState(uint32_t state) {
    if (g_block) g_block->dll_state = state;
}

uint64_t NowMs() {
    FILETIME ft;
    GetSystemTimeAsFileTime(&ft);
    const uint64_t t = (uint64_t(ft.dwHighDateTime) << 32) | ft.dwLowDateTime;
    return (t - 116444736000000000ULL) / 10000ULL;
}

// A consistent copy (sequence lock). False while SessionScope is mid-write twice in a row.
// Copies the figures when SessionScope isn't writing them; a copy caught mid-write is dropped and
// `out` keeps the last good figures.
bool ReadBlock(shared::Block& out) {
    if (!g_block) {
        SampleBlock(out);
        return true;
    }
    static shared::Block copy;
    for (int attempt = 0; attempt < 4; ++attempt) {
        const uint32_t before = g_block->seq;
        if (before & 1) { YieldProcessor(); continue; }
        MemoryBarrier();
        memcpy(&copy, g_block, sizeof(copy));
        MemoryBarrier();
        if (g_block->seq == before) {
            out = copy;
            return true;
        }
    }
    return false;
}

// Counts logged once a minute while a game runs: what each present did (queues and swap chains
// in the first summary only).
struct Stats {
    uint64_t since = 0;
    unsigned presents = 0, drawn = 0, torn = 0, hidden = 0, stale = 0, failed = 0;
    DWORD threads[4] = {};
    // Every present the hooks see, by swap chain (the drawn one included), and how it came in.
    struct Chain { void* chain; unsigned count, via1, nested, test; DWORD thread; } chains[6] = {};
    unsigned same_buffer = 0;  // presents whose back buffer index equals the previous one's
    // Direct-queue submissions by queue, and which queue submitted last before each present.
    struct Queue { void* q; unsigned submits, last_before_present; } queues[8] = {};
    void* last_queue = nullptr;
    void Submit(void* q) {
        last_queue = q;
        for (auto& e : queues) {
            if (e.q && e.q != q) continue;
            e.q = q;
            ++e.submits;
            return;
        }
    }
    void PresentQueue() {
        for (auto& e : queues)
            if (e.q && e.q == last_queue) { ++e.last_before_present; return; }
    }
    void Seen(void* chain, bool via1, bool nested, bool test) {
        for (auto& c : chains) {
            if (c.chain && c.chain != chain) continue;
            if (!c.chain) { c.chain = chain; c.thread = GetCurrentThreadId(); }
            ++c.count; c.via1 += via1; c.nested += nested; c.test += test;
            return;
        }
    }
    void Thread() {
        const DWORD id = GetCurrentThreadId();
        for (auto& t : threads) {
            if (t == id) return;
            if (!t) { t = id; return; }
        }
    }
    void Flush(uint64_t now, const void* drawn_chain, const void* drawn_queue) {
        if (!since) since = now;
        if (now - since < 60000) return;
        static int s_summaries = 0;
        const bool detail = s_summaries++ == 0;
        int n = 0;
        for (auto t : threads) n += t != 0;
        Log("1 min: %u presents, %u drawn, %u torn reads (last figures kept), %u hidden, %u stale, %u failed presents, %d present thread(s), %u same back buffer as last",
            presents, drawn, torn, hidden, stale, failed, n, same_buffer);
        for (auto& e : queues)
            if (detail && e.q)
                Log("  queue %p%s: %u submits, last before %u presents", e.q,
                    e.q == drawn_queue ? " (overlay draws here)" : "", e.submits, e.last_before_present);
        for (auto& c : chains)
            if (detail && c.chain)
                Log("  chain %p%s: %u presents (%u Present1, %u nested, %u test), first thread %lu", c.chain,
                    c.chain == drawn_chain ? " (drawn)" : "", c.count, c.via1, c.nested, c.test, c.thread);
        *this = Stats{};
        since = now;
    }
} g_stats;

void OpenBlock() {
    wchar_t name[64];
    swprintf_s(name, L"Local\\SessionScopeOverlay-%lu", GetCurrentProcessId());
    HANDLE map = OpenFileMappingW(FILE_MAP_ALL_ACCESS, FALSE, name);
    if (!map) return;
    void* view = MapViewOfFile(map, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(shared::Block));
    CloseHandle(map);  // the view keeps the mapping alive
    auto* b = static_cast<shared::Block*>(view);
    if (b && b->magic == shared::kMagic && b->version == shared::kVersion) g_block = b;
    else if (view) UnmapViewOfFile(view);
}

// ------------------------------------------------------------------ the swap chain we draw on
enum class Api { None, D3D11, D3D12 };

struct Frame12 {
    ID3D12CommandAllocator* alloc = nullptr;
    ID3D12Resource* buffer = nullptr;
    D3D12_CPU_DESCRIPTOR_HANDLE rtv{};
    UINT64 fence_value = 0;
};

struct State {
    IDXGISwapChain* chain = nullptr;  // not owned: identity only
    HWND hwnd = nullptr;
    Api api = Api::None;
    bool imgui = false;
    DXGI_FORMAT format = DXGI_FORMAT_UNKNOWN;
    OutputMode output = OutputMode::Sdr;
    // D3D11
    ID3D11Device* dev11 = nullptr;
    ID3D11DeviceContext* ctx11 = nullptr;
    // D3D12
    ID3D12Device* dev12 = nullptr;
    ID3D12CommandQueue* queue = nullptr;
    ID3D12DescriptorHeap* rtv_heap = nullptr;
    ID3D12DescriptorHeap* srv_heap = nullptr;
    ID3D12GraphicsCommandList* list = nullptr;
    ID3D12Fence* fence = nullptr;
    HANDLE fence_event = nullptr;
    UINT64 fence_next = 0;
    std::vector<Frame12> frames;
} g;


// Direct queues the game submits work on: the swap chain's is found among them (see FindQueue).
std::vector<ID3D12CommandQueue*> g_queues;
std::mutex g_queues_lock;
// The direct queue that submitted last: before a present, the queue the game drew its frame on.
std::atomic<ID3D12CommandQueue*> g_last_queue{nullptr};
// The vtable of D3D12's command queue class (from the probe queue): finds the swap chain's queue
// even when the game never submits on it (DLSS frame generation presents from its own queue).
void* g_queue_vtable = nullptr;

template <class T> void Release(T*& p) {
    if (p) { p->Release(); p = nullptr; }
}

DXGI_FORMAT ViewFormat(DXGI_FORMAT f) {
    switch (f) {
    case DXGI_FORMAT_R8G8B8A8_TYPELESS: return DXGI_FORMAT_R8G8B8A8_UNORM;
    case DXGI_FORMAT_B8G8R8A8_TYPELESS: return DXGI_FORMAT_B8G8R8A8_UNORM;
    case DXGI_FORMAT_R10G10B10A2_TYPELESS: return DXGI_FORMAT_R10G10B10A2_UNORM;
    case DXGI_FORMAT_R16G16B16A16_TYPELESS: return DXGI_FORMAT_R16G16B16A16_FLOAT;
    default: return f;
    }
}

void ShutdownRenderer() {
    if (g.api == Api::D3D12 && g.queue && g.fence && g.fence_event) {
        // Our last command lists must be done before their allocators go.
        const UINT64 v = ++g.fence_next;
        if (SUCCEEDED(g.queue->Signal(g.fence, v)) && g.fence->GetCompletedValue() < v) {
            g.fence->SetEventOnCompletion(v, g.fence_event);
            WaitForSingleObject(g.fence_event, 2000);
        }
    }
    if (g.imgui) {
        if (g.api == Api::D3D11) ImGui_ImplDX11_Shutdown();
        if (g.api == Api::D3D12) ImGui_ImplDX12_Shutdown();
        g.imgui = false;
    }
    if (ImGui::GetCurrentContext()) ImGui::DestroyContext();
    for (auto& f : g.frames) { Release(f.alloc); Release(f.buffer); }
    g.frames.clear();
    Release(g.list); Release(g.fence); Release(g.rtv_heap); Release(g.srv_heap);
    Release(g.queue); Release(g.dev12); Release(g.ctx11); Release(g.dev11);
    if (g.fence_event) { CloseHandle(g.fence_event); g.fence_event = nullptr; }
    g.chain = nullptr;
    g.api = Api::None;
}

bool Readable(const void* p, size_t n) {
    MEMORY_BASIC_INFORMATION mbi{};
    if (!p || !VirtualQuery(p, &mbi, sizeof(mbi)) || mbi.State != MEM_COMMIT ||
        (mbi.Protect & (PAGE_NOACCESS | PAGE_GUARD)))
        return false;
    return static_cast<const char*>(p) + n <= static_cast<const char*>(mbi.BaseAddress) + mbi.RegionSize;
}

// The D3D12 queue a swap chain presents with is kept inside the swap chain object, among its first
// 512 pointers (the probe hudhook uses): one of the game's direct queues, or else any object there
// that is a D3D12 command queue (its vtable) of the direct type. Unreadable memory is skipped.
ID3D12CommandQueue* FindQueue(IDXGISwapChain* chain) {
    std::lock_guard<std::mutex> lock(g_queues_lock);
    auto** p = reinterpret_cast<void**>(chain);
    int readable = 0;
    for (int i = 0; i < 512 && Readable(p + i, sizeof(void*)); ++i, ++readable)
        for (auto* q : g_queues)
            if (p[i] == q) {
                Log("D3D12 queue %p found at swap chain +0x%x", static_cast<void*>(q), i * 8);
                return q;
            }
    auto is_queue = [](void* obj) {
        if (!g_queue_vtable || !Readable(obj, sizeof(void*)) || *static_cast<void**>(obj) != g_queue_vtable) return false;
        return static_cast<ID3D12CommandQueue*>(obj)->GetDesc().Type == D3D12_COMMAND_LIST_TYPE_DIRECT;
    };
    for (int i = 0; i < readable; ++i)
        if (is_queue(p[i])) {
            Log("D3D12 queue %p found at swap chain +0x%x (not used for the game's own work: %zu queues seen)",
                p[i], i * 8, g_queues.size());
            return static_cast<ID3D12CommandQueue*>(p[i]);
        }
    // One level down: a layer (ReShade, Streamline, frame generation) may keep the queue inside an
    // object of its own that the swap chain points to.
    for (int i = 0; i < readable; ++i) {
        auto** inner = static_cast<void**>(p[i]);
        if (!Readable(inner, sizeof(void*))) continue;
        for (int k = 0; k < 64 && Readable(inner + k, sizeof(void*)); ++k) {
            for (auto* q : g_queues)
                if (inner[k] == q) {
                    Log("D3D12 queue %p found at swap chain +0x%x -> +0x%x", static_cast<void*>(q), i * 8, k * 8);
                    return q;
                }
            if (is_queue(inner[k])) {
                Log("D3D12 queue %p found at swap chain +0x%x -> +0x%x (by type)", inner[k], i * 8, k * 8);
                return static_cast<ID3D12CommandQueue*>(inner[k]);
            }
        }
    }
    return nullptr;
}

// When the queue can't be found: what the swap chain points to (objects with a vtable, by module),
// for the next fix.
void LogSwapChainObjects(IDXGISwapChain* chain) {
    auto** p = reinterpret_cast<void**>(chain);
    int logged = 0;
    for (int i = 0; i < 512 && Readable(p + i, sizeof(void*)) && logged < 40; ++i) {
        void* obj = p[i];
        if (!Readable(obj, sizeof(void*))) continue;
        void* vt = *static_cast<void**>(obj);
        HMODULE mod = nullptr;
        if (!vt || !GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                       static_cast<LPCWSTR>(vt), &mod))
            continue;
        wchar_t name[MAX_PATH] = L"";
        GetModuleFileNameW(mod, name, MAX_PATH);
        const wchar_t* base = wcsrchr(name, L'\\');
        Log("  swap chain +0x%x -> %p, vtable in %ls%s", i * 8, obj, base ? base + 1 : name, vt == g_queue_vtable ? " (a command queue)" : "");
        ++logged;
    }
    std::lock_guard<std::mutex> lock(g_queues_lock);
    for (auto* q : g_queues) Log("  direct queue seen: %p", static_cast<void*>(q));
}

bool Init11(IDXGISwapChain* chain, ID3D11Device* dev) {
    g.api = Api::D3D11;
    g.dev11 = dev;
    dev->GetImmediateContext(&g.ctx11);
    ImGui::CreateContext();
    DrawSetup();
    g.imgui = ImGui_ImplDX11_Init(g.dev11, g.ctx11);
    Log("D3D11 swap chain %p, %s", static_cast<void*>(chain), g.imgui ? "ready" : "ImGui init failed");
    return g.imgui;
}

enum class Setup { Ready, Pending, Failed };

// Needs the game's queue, which is only known once the game has submitted work on it.
Setup Init12(IDXGISwapChain* chain) {
    ID3D12Device* dev = g.dev12;
    if (!(g.queue = FindQueue(chain))) return Setup::Pending;
    // With DLSS frame generation (Streamline), the swap chain belongs to frame generation's own
    // queue, which runs apart from the game's: drawn there, the overlay is out of step with the
    // game's frame and blinks. Streamline waits for the game's queue before it presents, so the
    // overlay is drawn on the game's queue, right after the game's last work for the frame.
    if (GetModuleHandleW(L"sl.interposer.dll")) {
        ID3D12CommandQueue* last = g_last_queue.load();
        ID3D12Device* d = nullptr;
        if (last && last != g.queue && last->GetDesc().Type == D3D12_COMMAND_LIST_TYPE_DIRECT &&
            SUCCEEDED(last->GetDevice(IID_PPV_ARGS(&d)))) {
            const bool same = d == dev;
            d->Release();
            if (same) {
                Log("Streamline: drawing on the game's queue %p, not the swap chain's %p (frame generation's)",
                    static_cast<void*>(last), static_cast<void*>(g.queue));
                g.queue = last;
            }
        }
    }
    g.queue->AddRef();
    DXGI_SWAP_CHAIN_DESC desc{};
    chain->GetDesc(&desc);
    const UINT n = desc.BufferCount;
    D3D12_DESCRIPTOR_HEAP_DESC rtv{D3D12_DESCRIPTOR_HEAP_TYPE_RTV, n, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, 0};
    D3D12_DESCRIPTOR_HEAP_DESC srv{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 8, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, 0};
    if (FAILED(dev->CreateDescriptorHeap(&rtv, IID_PPV_ARGS(&g.rtv_heap))) ||
        FAILED(dev->CreateDescriptorHeap(&srv, IID_PPV_ARGS(&g.srv_heap))) ||
        FAILED(dev->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&g.fence)))) {
        Log("D3D12 setup failed");
        return Setup::Failed;
    }
    g.fence_event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    const UINT step = dev->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV);
    g.frames.resize(n);
    for (UINT i = 0; i < n; ++i) {
        auto& f = g.frames[i];
        if (FAILED(dev->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&f.alloc)))) return Setup::Failed;
        f.rtv = g.rtv_heap->GetCPUDescriptorHandleForHeapStart();
        f.rtv.ptr += SIZE_T(i) * step;
    }
    if (FAILED(dev->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, g.frames[0].alloc, nullptr, IID_PPV_ARGS(&g.list)))) return Setup::Failed;
    g.list->Close();

    ImGui::CreateContext();
    DrawSetup();
    ImGui_ImplDX12_InitInfo info{};
    info.Device = dev;
    info.CommandQueue = g.queue;
    info.NumFramesInFlight = int(n);
    info.RTVFormat = ViewFormat(g.format);
    info.SrvDescriptorHeap = g.srv_heap;
    static UINT s_next = 0;
    s_next = 0;
    info.SrvDescriptorAllocFn = [](ImGui_ImplDX12_InitInfo* ii, D3D12_CPU_DESCRIPTOR_HANDLE* cpu, D3D12_GPU_DESCRIPTOR_HANDLE* gpu) {
        const UINT step = ii->Device->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        *cpu = ii->SrvDescriptorHeap->GetCPUDescriptorHandleForHeapStart();
        *gpu = ii->SrvDescriptorHeap->GetGPUDescriptorHandleForHeapStart();
        cpu->ptr += SIZE_T(s_next) * step;
        gpu->ptr += UINT64(s_next) * step;
        ++s_next;
    };
    info.SrvDescriptorFreeFn = [](ImGui_ImplDX12_InitInfo*, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE) {};
    g.imgui = ImGui_ImplDX12_Init(&info);
    Log("D3D12 swap chain %p, %u buffers, format %d, %s", static_cast<void*>(chain), n, int(g.format), g.imgui ? "ready" : "ImGui init failed");
    return g.imgui ? Setup::Ready : Setup::Failed;
}

// Windows' SDR content brightness on the display showing the game (Settings > Display > HDR),
// in nits: the overlay's white matches the desktop's. 203 nits (BT.2408) when unknown.
float SdrWhiteNits(const wchar_t* gdi_name) {
    UINT32 paths = 0, modes = 0;
    if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &paths, &modes) != ERROR_SUCCESS) return 203.0f;
    std::vector<DISPLAYCONFIG_PATH_INFO> p(paths);
    std::vector<DISPLAYCONFIG_MODE_INFO> m(modes);
    if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &paths, p.data(), &modes, m.data(), nullptr) != ERROR_SUCCESS) return 203.0f;
    for (UINT32 i = 0; i < paths; ++i) {
        DISPLAYCONFIG_SOURCE_DEVICE_NAME src{};
        src.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, sizeof(src), p[i].sourceInfo.adapterId, p[i].sourceInfo.id};
        if (DisplayConfigGetDeviceInfo(&src.header) != ERROR_SUCCESS || wcscmp(src.viewGdiDeviceName, gdi_name)) continue;
        DISPLAYCONFIG_SDR_WHITE_LEVEL white{};
        white.header = {DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, sizeof(white), p[i].targetInfo.adapterId, p[i].targetInfo.id};
        if (DisplayConfigGetDeviceInfo(&white.header) == ERROR_SUCCESS && white.SDRWhiteLevel >= 1000)
            return white.SDRWhiteLevel * 80.0f / 1000.0f;
    }
    return 203.0f;
}

const char* ColorSpaceName(int cs) {
    switch (cs) {
    case DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709: return "sRGB";
    case DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709: return "scRGB";
    case DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020: return "HDR10";
    case -1: return "not set since load";
    default: return "other";
    }
}

// How the overlay's colours must be written: from the colour space the game set, else from the
// format (FP16 is scRGB) and, for 10-bit buffers, whether the display is in HDR mode.
void ChooseOutput(IDXGISwapChain* chain) {
    const int cs = g_cs_chain.load() == chain ? g_cs.load() : -1;
    bool display_hdr = false;
    float white = 203.0f;
    IDXGIOutput* out = nullptr;
    if (SUCCEEDED(chain->GetContainingOutput(&out))) {
        IDXGIOutput6* out6 = nullptr;
        if (SUCCEEDED(out->QueryInterface(IID_PPV_ARGS(&out6)))) {
            DXGI_OUTPUT_DESC1 d{};
            if (SUCCEEDED(out6->GetDesc1(&d))) {
                display_hdr = d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                white = SdrWhiteNits(d.DeviceName);
            }
            out6->Release();
        }
        out->Release();
    }
    OutputMode mode = OutputMode::Sdr;
    if (cs == DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709) mode = OutputMode::ScRgb;
    else if (cs == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) mode = OutputMode::Hdr10;
    else if (cs == -1 && g.format == DXGI_FORMAT_R16G16B16A16_FLOAT) mode = OutputMode::ScRgb;
    else if (cs == -1 && display_hdr && (g.format == DXGI_FORMAT_R10G10B10A2_UNORM || g.format == DXGI_FORMAT_R10G10B10A2_TYPELESS))
        mode = OutputMode::Hdr10;
    // Without HDR on the display, scRGB is shown as SDR by Windows: its 1.0 is SDR white.
    if (!display_hdr) white = 80.0f;
    // Testing: screen captures clip HDR at 80 nits, so colours are compared with white there.
    wchar_t forced[16];
    if (GetEnvironmentVariableW(L"SESSIONSCOPE_OVERLAY_WHITE", forced, 16)) white = float(_wtof(forced));
    g.output = mode;
    SetOverlayOutput(mode, white);
    static const char* names[] = {"SDR", "scRGB", "HDR10"};
    Log("output %s (colour space %s, format %d, display %s, white %.0f nits)", names[int(mode)], ColorSpaceName(cs),
        int(g.format), display_hdr ? "HDR" : "SDR", white);
}

Setup Attach(IDXGISwapChain* chain) {
    DXGI_SWAP_CHAIN_DESC desc{};
    if (FAILED(chain->GetDesc(&desc))) return Setup::Failed;
    g.chain = chain;
    g.hwnd = desc.OutputWindow;
    g.format = desc.BufferDesc.Format;
    ChooseOutput(chain);
    ID3D11Device* d11 = nullptr;
    if (SUCCEEDED(chain->GetDevice(IID_PPV_ARGS(&d11)))) return Init11(chain, d11) ? Setup::Ready : Setup::Failed;
    if (SUCCEEDED(chain->GetDevice(IID_PPV_ARGS(&g.dev12)))) {
        g.api = Api::D3D12;
        return Init12(chain);
    }
    Log("swap chain %p: neither D3D11 nor D3D12 (left alone)", static_cast<void*>(chain));
    return Setup::Failed;
}

void Render11(IDXGISwapChain* chain) {
    ID3D11Texture2D* buffer = nullptr;
    if (FAILED(chain->GetBuffer(0, IID_PPV_ARGS(&buffer)))) return;
    D3D11_RENDER_TARGET_VIEW_DESC rd{};
    rd.Format = ViewFormat(g.format);
    rd.ViewDimension = D3D11_RTV_DIMENSION_TEXTURE2D;
    ID3D11RenderTargetView* rtv = nullptr;
    const HRESULT hr = g.dev11->CreateRenderTargetView(buffer, &rd, &rtv);
    buffer->Release();
    if (FAILED(hr)) return;
    // The backend saves and restores the pipeline state it touches, except the render targets.
    ID3D11RenderTargetView* old_rtv[D3D11_SIMULTANEOUS_RENDER_TARGET_COUNT] = {};
    ID3D11DepthStencilView* old_dsv = nullptr;
    g.ctx11->OMGetRenderTargets(D3D11_SIMULTANEOUS_RENDER_TARGET_COUNT, old_rtv, &old_dsv);
    g.ctx11->OMSetRenderTargets(1, &rtv, nullptr);
    ImGui_ImplDX11_RenderDrawData(ImGui::GetDrawData());
    g.ctx11->OMSetRenderTargets(D3D11_SIMULTANEOUS_RENDER_TARGET_COUNT, old_rtv, old_dsv);
    for (auto* v : old_rtv) if (v) v->Release();
    if (old_dsv) old_dsv->Release();
    rtv->Release();
}

void Render12(IDXGISwapChain* chain) {
    IDXGISwapChain3* sc3 = nullptr;
    if (FAILED(chain->QueryInterface(IID_PPV_ARGS(&sc3)))) return;
    const UINT i = sc3->GetCurrentBackBufferIndex();
    sc3->Release();
    static UINT s_last = ~0u;
    if (i == s_last) ++g_stats.same_buffer;
    s_last = i;
    if (i >= g.frames.size()) return;
    auto& f = g.frames[i];
    if (f.fence_value && g.fence->GetCompletedValue() < f.fence_value) {
        g.fence->SetEventOnCompletion(f.fence_value, g.fence_event);
        WaitForSingleObject(g.fence_event, 100);
    }
    if (!f.buffer) {
        if (FAILED(chain->GetBuffer(i, IID_PPV_ARGS(&f.buffer)))) return;
        D3D12_RENDER_TARGET_VIEW_DESC rd{};
        rd.Format = ViewFormat(g.format);
        rd.ViewDimension = D3D12_RTV_DIMENSION_TEXTURE2D;
        g.dev12->CreateRenderTargetView(f.buffer, &rd, f.rtv);
    }
    f.alloc->Reset();
    g.list->Reset(f.alloc, nullptr);
    D3D12_RESOURCE_BARRIER b{};
    b.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    b.Transition.pResource = f.buffer;
    b.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
    b.Transition.StateBefore = D3D12_RESOURCE_STATE_PRESENT;
    b.Transition.StateAfter = D3D12_RESOURCE_STATE_RENDER_TARGET;
    g.list->ResourceBarrier(1, &b);
    g.list->OMSetRenderTargets(1, &f.rtv, FALSE, nullptr);
    g.list->SetDescriptorHeaps(1, &g.srv_heap);
    ImGui_ImplDX12_RenderDrawData(ImGui::GetDrawData(), g.list);
    std::swap(b.Transition.StateBefore, b.Transition.StateAfter);
    g.list->ResourceBarrier(1, &b);
    g.list->Close();
    ID3D12CommandList* lists[] = {g.list};
    g_execute(g.queue, 1, lists);  // the original: our own lists aren't queue candidates
    f.fence_value = ++g.fence_next;
    g.queue->Signal(g.fence, f.fence_value);
}

void OnPresent(IDXGISwapChain* chain) {
    if (g_failed) return;
    std::lock_guard<std::mutex> lock(g_lock);
    static int s_pending = 0;
    if (g.chain == chain && g_cs_changed.exchange(false) && g.imgui) {
        // The game changed its colour space (HDR switched in its menu): set up again if the
        // overlay's output changes with it.
        Log("colour space set to %s", ColorSpaceName(g_cs.load()));
        const OutputMode before = g.output;
        ChooseOutput(chain);
        if (g.output != before) ShutdownRenderer();
    }
    if (g.chain && g.chain != chain) {
        // A second swap chain (launcher, video, recreated window): follow the one presenting now.
        Log("swap chain changed %p -> %p", static_cast<void*>(g.chain), static_cast<void*>(chain));
        ShutdownRenderer();
    }
    if (!g.imgui) {
        const Setup s = g.chain ? Init12(chain) : Attach(chain);  // a set chain without ImGui is D3D12 waiting for its queue
        if (s == Setup::Pending && ++s_pending < 600) return;
        if (s != Setup::Ready) {
            if (s == Setup::Pending) {
                Log("overlay off: the game's D3D12 queue was not found; the swap chain points to:");
                LogSwapChainObjects(chain);
            } else {
                Log("overlay off: renderer setup failed");
            }
            ShutdownRenderer();
            g_failed = true;
            SetState(shared::Failed);
            return;
        }
        s_pending = 0;
        if (g_block) {
            g_block->dll_api = g.api == Api::D3D11 ? 11 : 12;
            g_block->dll_format = uint32_t(g.format);
        }
        SetState(shared::Drawing);
    }
    if (g_block) g_block->dll_frames = g_block->dll_frames + 1;

    // Exclusive full screen or not, logged as it changes (about once a second): tells why the
    // overlay window could or could not be seen over the game.
    static int s_fs_frames = 0, s_fs_logged = -1;
    if (s_fs_frames++ % 120 == 0) {
        BOOL fs = FALSE;
        if (SUCCEEDED(chain->GetFullscreenState(&fs, nullptr)) && int(fs) != s_fs_logged) {
            s_fs_logged = int(fs);
            Log("game is %s", fs ? "in exclusive full screen" : "windowed or borderless");
        }
    }

    // Figures: hidden when SessionScope says so or has gone quiet (closed, crashed).
    static shared::Block data;
    static bool have_data = false;
    const uint64_t now = NowMs();
    ++g_stats.presents;
    g_stats.Thread();
    { std::lock_guard<std::mutex> ql(g_queues_lock); g_stats.Flush(now, g.chain, g.queue); }
    if (ReadBlock(data)) have_data = true;
    else ++g_stats.torn;
    if (!have_data) return;
    if (!(data.flags & shared::Visible)) { ++g_stats.hidden; return; }
    if (g_block && now - data.updated_ms > 3000 && data.updated_ms < now) { ++g_stats.stale; return; }
    ++g_stats.drawn;
    if (g.api == Api::D3D11) ImGui_ImplDX11_NewFrame(); else ImGui_ImplDX12_NewFrame();
    DXGI_SWAP_CHAIN_DESC desc{};
    chain->GetDesc(&desc);
    DrawFrame(float(desc.BufferDesc.Width), float(desc.BufferDesc.Height), g.format, data);
    if (g.api == Api::D3D11) Render11(chain); else Render12(chain);
}

// ------------------------------------------------------------------ hooks
HRESULT STDMETHODCALLTYPE HkPresent(IDXGISwapChain* chain, UINT sync, UINT flags) {
    g_stats.Seen(chain, false, t_depth > 0, flags & DXGI_PRESENT_TEST);
    { std::lock_guard<std::mutex> ql(g_queues_lock); g_stats.PresentQueue(); }
    if (t_depth++ == 0 && !(flags & DXGI_PRESENT_TEST)) OnPresent(chain);
    const HRESULT hr = g_present(chain, sync, flags);
    if (FAILED(hr) || hr == DXGI_STATUS_OCCLUDED) ++g_stats.failed;
    --t_depth;
    return hr;
}

HRESULT STDMETHODCALLTYPE HkPresent1(IDXGISwapChain1* chain, UINT sync, UINT flags, const DXGI_PRESENT_PARAMETERS* p) {
    g_stats.Seen(chain, true, t_depth > 0, flags & DXGI_PRESENT_TEST);
    { std::lock_guard<std::mutex> ql(g_queues_lock); g_stats.PresentQueue(); }
    if (t_depth++ == 0 && !(flags & DXGI_PRESENT_TEST)) OnPresent(chain);
    const HRESULT hr = g_present1(chain, sync, flags, p);
    if (FAILED(hr) || hr == DXGI_STATUS_OCCLUDED) ++g_stats.failed;
    --t_depth;
    return hr;
}

// Buffers are released before a resize (the game's ResizeBuffers fails while we hold them).
void BeforeResize(IDXGISwapChain* chain) {
    std::lock_guard<std::mutex> lock(g_lock);
    if (g.chain == chain) ShutdownRenderer();
}

HRESULT STDMETHODCALLTYPE HkResize(IDXGISwapChain* chain, UINT n, UINT w, UINT h, DXGI_FORMAT f, UINT flags) {
    BeforeResize(chain);
    return g_resize(chain, n, w, h, f, flags);
}

HRESULT STDMETHODCALLTYPE HkResize1(IDXGISwapChain3* chain, UINT n, UINT w, UINT h, DXGI_FORMAT f, UINT flags, const UINT* mask, IUnknown* const* queues) {
    BeforeResize(chain);
    return g_resize1(chain, n, w, h, f, flags, mask, queues);
}

HRESULT STDMETHODCALLTYPE HkColorSpace(IDXGISwapChain3* chain, DXGI_COLOR_SPACE_TYPE cs) {
    const HRESULT hr = g_colorspace(chain, cs);
    if (SUCCEEDED(hr)) {
        IDXGISwapChain* base = chain;  // the same object: the pointer identifies the chain
        const bool changed = g_cs_chain.load() != base || g_cs.load() != int(cs);
        g_cs_chain = base;
        g_cs = int(cs);
        if (changed) g_cs_changed = true;
    }
    return hr;
}

void STDMETHODCALLTYPE HkExecute(ID3D12CommandQueue* q, UINT n, ID3D12CommandList* const* lists) {
    if (q->GetDesc().Type == D3D12_COMMAND_LIST_TYPE_DIRECT) {
        std::lock_guard<std::mutex> lock(g_queues_lock);
        g_stats.Submit(q);
        g_last_queue = q;
        bool known = false;
        for (auto* k : g_queues) known |= k == q;
        if (!known && g_queues.size() < 64) g_queues.push_back(q);  // identity only, never released
    }
    g_execute(q, n, lists);
}

// Addresses of DXGI's Present/ResizeBuffers (shared by every swap chain in the process) and of
// D3D12's ExecuteCommandLists, from throwaway objects on a hidden window.
bool InstallHooks() {
    WNDCLASSEXW wc{sizeof(wc)};
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = GetModuleHandleW(nullptr);
    wc.lpszClassName = L"SessionScopeOverlayProbe";
    RegisterClassExW(&wc);
    HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", WS_OVERLAPPED, 0, 0, 64, 64, nullptr, nullptr, wc.hInstance, nullptr);
    if (!hwnd) return false;

    DXGI_SWAP_CHAIN_DESC sd{};
    sd.BufferCount = 2;
    sd.BufferDesc.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    sd.OutputWindow = hwnd;
    sd.SampleDesc.Count = 1;
    sd.Windowed = TRUE;
    sd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    IDXGISwapChain* chain = nullptr;
    ID3D11Device* dev = nullptr;
    ID3D11DeviceContext* ctx = nullptr;
    HRESULT hr = D3D11CreateDeviceAndSwapChain(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0, nullptr, 0, D3D11_SDK_VERSION, &sd, &chain, &dev, nullptr, &ctx);
    if (FAILED(hr)) {
        Log("probe swap chain failed 0x%08x", unsigned(hr));
        DestroyWindow(hwnd);
        return false;
    }
    void** vt = *reinterpret_cast<void***>(chain);
    void* present = vt[8], *resize = vt[13], *present1 = nullptr, *resize1 = nullptr, *colorspace = nullptr;
    IDXGISwapChain3* sc3 = nullptr;
    if (SUCCEEDED(chain->QueryInterface(IID_PPV_ARGS(&sc3)))) {
        void** vt3 = *reinterpret_cast<void***>(sc3);
        present1 = vt3[22];
        colorspace = vt3[38];
        resize1 = vt3[39];
        sc3->Release();
    }
    chain->Release(); ctx->Release(); dev->Release();

    void* execute = nullptr;
    if (GetModuleHandleW(L"d3d12.dll")) {  // only a D3D12 game has it loaded
        ID3D12Device* d12 = nullptr;
        if (SUCCEEDED(D3D12CreateDevice(nullptr, D3D_FEATURE_LEVEL_11_0, IID_PPV_ARGS(&d12)))) {
            D3D12_COMMAND_QUEUE_DESC qd{D3D12_COMMAND_LIST_TYPE_DIRECT};
            ID3D12CommandQueue* q = nullptr;
            if (SUCCEEDED(d12->CreateCommandQueue(&qd, IID_PPV_ARGS(&q)))) {
                g_queue_vtable = *reinterpret_cast<void**>(q);
                execute = (*reinterpret_cast<void***>(q))[10];
                q->Release();
            }
            d12->Release();
        }
    }
    DestroyWindow(hwnd);
    UnregisterClassW(wc.lpszClassName, wc.hInstance);

    if (MH_Initialize() != MH_OK) return false;
    auto hook = [](void* target, void* detour, void** original, const char* name) {
        if (!target) return;
        const MH_STATUS s = MH_CreateHook(target, detour, original);
        Log("hook %s at %p: %s", name, target, MH_StatusToString(s));
    };
    hook(present, reinterpret_cast<void*>(&HkPresent), reinterpret_cast<void**>(&g_present), "Present");
    hook(present1, reinterpret_cast<void*>(&HkPresent1), reinterpret_cast<void**>(&g_present1), "Present1");
    hook(resize, reinterpret_cast<void*>(&HkResize), reinterpret_cast<void**>(&g_resize), "ResizeBuffers");
    hook(resize1, reinterpret_cast<void*>(&HkResize1), reinterpret_cast<void**>(&g_resize1), "ResizeBuffers1");
    hook(colorspace, reinterpret_cast<void*>(&HkColorSpace), reinterpret_cast<void**>(&g_colorspace), "SetColorSpace1");
    hook(execute, reinterpret_cast<void*>(&HkExecute), reinterpret_cast<void**>(&g_execute), "ExecuteCommandLists");
    const MH_STATUS on = MH_EnableHook(MH_ALL_HOOKS);
    Log("hooks enabled: %s", MH_StatusToString(on));
    return on == MH_OK;
}

DWORD WINAPI Start(LPVOID) {
    OpenBlock();
    LogOpen(g_block ? g_block->log_dir : nullptr);
    Log("loaded into pid %lu (%s)", GetCurrentProcessId(), g_block ? "SessionScope connected" : "no SessionScope: sample figures");
    SetState(shared::Loaded);
    if (!InstallHooks()) {
        Log("overlay off: hooks not installed");
        SetState(shared::Failed);
        return 0;
    }
    SetState(shared::Hooked);
    return 0;
}

}  // namespace

BOOL APIENTRY DllMain(HMODULE module, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(module);
        // Hooks are installed off the loader lock.
        if (HANDLE t = CreateThread(nullptr, 0, Start, nullptr, 0, nullptr)) CloseHandle(t);
    }
    return TRUE;
}
