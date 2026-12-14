// Development test target: a window that clears and presents with D3D11 or D3D12 (flip model).
//   dxtest.exe 11|12 [seconds] [fp16|10bit|hdr10]   (fp16 = scRGB; hdr10 = 10-bit PQ)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d11.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <cstdio>
#include <cwchar>
#include <cmath>
#include <utility>
#pragma comment(lib, "d3d11.lib")
#pragma comment(lib, "d3d12.lib")
#pragma comment(lib, "dxgi.lib")
#pragma comment(lib, "user32.lib")

static LRESULT CALLBACK Proc(HWND h, UINT m, WPARAM w, LPARAM l) {
    if (m == WM_DESTROY) { PostQuitMessage(0); return 0; }
    return DefWindowProcW(h, m, w, l);
}

int wmain(int argc, wchar_t** argv) {
    const bool d12 = argc > 1 && !wcscmp(argv[1], L"12");
    const double seconds = argc > 2 ? _wtof(argv[2]) : 30;
    DXGI_FORMAT fmt = DXGI_FORMAT_R8G8B8A8_UNORM;
    if (argc > 3 && !wcscmp(argv[3], L"fp16")) fmt = DXGI_FORMAT_R16G16B16A16_FLOAT;
    if (argc > 3 && !wcscmp(argv[3], L"10bit")) fmt = DXGI_FORMAT_R10G10B10A2_UNORM;
    const bool hdr10 = argc > 3 && !wcscmp(argv[3], L"hdr10");
    if (hdr10) fmt = DXGI_FORMAT_R10G10B10A2_UNORM;
    const DXGI_COLOR_SPACE_TYPE cs = hdr10 ? DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020
        : fmt == DXGI_FORMAT_R16G16B16A16_FLOAT ? DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709 : DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
    SetProcessDPIAware();  // real pixels on scaled displays (no bitmap stretching)
    WNDCLASSW wc{};
    wc.lpfnWndProc = Proc;
    wc.hInstance = GetModuleHandleW(nullptr);
    wc.lpszClassName = L"dxtest";
    RegisterClassW(&wc);
    // DXTEST_FULL=1: a borderless window covering the primary screen, as a fullscreen game.
    const bool full = GetEnvironmentVariableW(L"DXTEST_FULL", nullptr, 0) > 0;
    HWND hwnd = full
        ? CreateWindowW(L"dxtest", d12 ? L"dxtest D3D12" : L"dxtest D3D11", WS_POPUP | WS_VISIBLE, 0, 0,
                        GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), nullptr, nullptr, wc.hInstance, nullptr)
        : CreateWindowW(L"dxtest", d12 ? L"dxtest D3D12" : L"dxtest D3D11", WS_OVERLAPPEDWINDOW | WS_VISIBLE, 100, 100, 2560, 1440, nullptr, nullptr, wc.hInstance, nullptr);

    IDXGIFactory2* factory = nullptr;
    CreateDXGIFactory1(IID_PPV_ARGS(&factory));
    DXGI_SWAP_CHAIN_DESC1 sd{};
    sd.Format = fmt;
    sd.SampleDesc.Count = 1;
    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    sd.BufferCount = 3;
    sd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    IDXGISwapChain1* chain = nullptr;
    ID3D11Device* dev11 = nullptr; ID3D11DeviceContext* ctx = nullptr;
    ID3D12Device* dev12 = nullptr; ID3D12CommandQueue* queue = nullptr;
    ID3D12CommandAllocator* alloc[3] = {}; ID3D12GraphicsCommandList* list = nullptr;
    ID3D12DescriptorHeap* heap = nullptr; ID3D12Fence* fence = nullptr; UINT64 fv = 0;
    HANDLE ev = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (!d12) {
        D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, 0, nullptr, 0, D3D11_SDK_VERSION, &dev11, nullptr, &ctx);
        factory->CreateSwapChainForHwnd(dev11, hwnd, &sd, nullptr, nullptr, &chain);
    } else {
        D3D12CreateDevice(nullptr, D3D_FEATURE_LEVEL_11_0, IID_PPV_ARGS(&dev12));
        D3D12_COMMAND_QUEUE_DESC qd{D3D12_COMMAND_LIST_TYPE_DIRECT};
        dev12->CreateCommandQueue(&qd, IID_PPV_ARGS(&queue));
        factory->CreateSwapChainForHwnd(queue, hwnd, &sd, nullptr, nullptr, &chain);
        for (auto*& a : alloc) dev12->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&a));
        dev12->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc[0], nullptr, IID_PPV_ARGS(&list));
        list->Close();
        D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_RTV, 1};
        dev12->CreateDescriptorHeap(&hd, IID_PPV_ARGS(&heap));
        dev12->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence));
    }
    if (!chain) { fprintf(stderr, "swap chain failed\n"); return 1; }
    IDXGISwapChain3* sc3 = nullptr;
    chain->QueryInterface(IID_PPV_ARGS(&sc3));
    sc3->SetColorSpace1(cs);
    int frame = 0;
    printf("pid %lu presenting with D3D%s\n", GetCurrentProcessId(), d12 ? "12" : "11");
    fflush(stdout);
    const ULONGLONG end = GetTickCount64() + ULONGLONG(seconds * 1000);
    float t = 0;
    MSG msg{};
    while (GetTickCount64() < end) {
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) return 0;
            DispatchMessageW(&msg);
        }
        t += 0.01f;
        if (++frame % 400 == 0) sc3->SetColorSpace1(cs);  // as games do on mode changes: tests the hook
        const float c[4] = {0.05f, 0.1f + 0.05f * (1 + sinf(t)), 0.25f, 1};
        if (!d12) {
            ID3D11Texture2D* bb = nullptr; ID3D11RenderTargetView* rtv = nullptr;
            chain->GetBuffer(0, IID_PPV_ARGS(&bb));
            dev11->CreateRenderTargetView(bb, nullptr, &rtv);
            ctx->ClearRenderTargetView(rtv, c);
            rtv->Release(); bb->Release();
        } else {
            const UINT i = sc3->GetCurrentBackBufferIndex();
            ID3D12Resource* bb = nullptr;
            chain->GetBuffer(i, IID_PPV_ARGS(&bb));
            alloc[i]->Reset();
            list->Reset(alloc[i], nullptr);
            D3D12_RESOURCE_BARRIER b{};
            b.Transition.pResource = bb;
            b.Transition.Subresource = D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES;
            b.Transition.StateBefore = D3D12_RESOURCE_STATE_PRESENT;
            b.Transition.StateAfter = D3D12_RESOURCE_STATE_RENDER_TARGET;
            list->ResourceBarrier(1, &b);
            auto h = heap->GetCPUDescriptorHandleForHeapStart();
            dev12->CreateRenderTargetView(bb, nullptr, h);
            list->ClearRenderTargetView(h, c, 0, nullptr);
            std::swap(b.Transition.StateBefore, b.Transition.StateAfter);
            list->ResourceBarrier(1, &b);
            list->Close();
            ID3D12CommandList* l[] = {list};
            queue->ExecuteCommandLists(1, l);
            bb->Release();
        }
        chain->Present(1, 0);
        if (d12) {  // simple: wait for the GPU each frame
            queue->Signal(fence, ++fv);
            fence->SetEventOnCompletion(fv, ev);
            WaitForSingleObject(ev, 1000);
        }
    }
    return 0;
}
