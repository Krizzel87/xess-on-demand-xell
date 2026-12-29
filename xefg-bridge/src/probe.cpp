// Do D3D12, XeFG and XeLL start on the graphics card the game uses?
// Only makes contexts and frees them again, changes nothing in the game.
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <wrl/client.h>

#include <cstdarg>
#include <cstdio>
#include <string>

#include <xell/xell_d3d12.h>
#include <xess_fg/xefg_swapchain_d3d12.h>

using Microsoft::WRL::ComPtr;

namespace {
struct Report {
    char* out; int size; int used = 0;
    void line(const char* fmt, ...) {
        if (used >= size - 2) return;
        va_list a; va_start(a, fmt);
        int n = std::vsnprintf(out + used, size - used - 1, fmt, a);
        va_end(a);
        if (n < 0) return;
        used += n < size - used - 1 ? n : size - used - 2;
        out[used++] = '\n';
        out[used] = 0;
    }
};
HMODULE load(const std::wstring& dir, const wchar_t* name) {
    return LoadLibraryExW((dir + L"\\" + name).c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
}
} // namespace

bool game_adapter(LUID* luid);  // swapchain.cpp

#define FN(mod, name) auto p_##name = reinterpret_cast<decltype(&name)>(GetProcAddress(mod, #name)); \
    if (!p_##name) { r.line("missing function: " #name); return -1; }

// dir = folder with libxess_fg.dll and libxell.dll. 0 = everything started.
extern "C" __declspec(dllexport) int ensx_probe(const wchar_t* dir, char* out, int size) {
    if (!dir || !out || size < 16) return -1;
    out[0] = 0;
    Report r{out, size};

    ComPtr<IDXGIFactory4> factory;
    if (FAILED(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)))) { r.line("no DXGI factory"); return -1; }
    LUID luid{};
    if (!game_adapter(&luid)) { r.line("the game's Vulkan device cannot share images with D3D12"); return -1; }
    ComPtr<IDXGIAdapter1> adapter;
    DXGI_ADAPTER_DESC1 desc{};
    if (FAILED(factory->EnumAdapterByLuid(luid, IID_PPV_ARGS(&adapter))) || FAILED(adapter->GetDesc1(&desc))) {
        r.line("the game's graphics card is not known to DXGI");
        return -1;
    }
    r.line("adapter: %ls (0x%04x)", desc.Description, desc.DeviceId);

    ComPtr<ID3D12Device> device;
    HRESULT hr = D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&device));
    r.line("D3D12CreateDevice: 0x%08lx", static_cast<unsigned long>(hr));
    if (FAILED(hr)) return -1;

    HMODULE fg = load(dir, L"libxess_fg.dll");
    if (!fg) { r.line("libxess_fg.dll does not load (error %lu)", GetLastError()); return -1; }
    HMODULE ll = load(dir, L"libxell.dll");
    if (!ll) { r.line("libxell.dll does not load (error %lu)", GetLastError()); return -1; }

    FN(fg, xefgSwapChainD3D12CreateContext)
    FN(fg, xefgSwapChainGetProperties)
    FN(fg, xefgSwapChainSetLatencyReduction)
    FN(fg, xefgSwapChainDestroy)
    FN(ll, xellD3D12CreateContext)
    FN(ll, xellDestroyContext)

    xell_context_handle_t xell = nullptr;
    const int xr = p_xellD3D12CreateContext(device.Get(), &xell);
    r.line("XeLL context: %d", xr);
    xefg_swapchain_handle_t chain = nullptr;
    const int cr = p_xefgSwapChainD3D12CreateContext(device.Get(), &chain);
    r.line("XeFG context: %d", cr);

    int result = -1;
    if (xr == XELL_RESULT_SUCCESS && cr >= 0) {
        const int lr = p_xefgSwapChainSetLatencyReduction(chain, xell);
        r.line("XeFG connected to XeLL: %d", lr);
        xefg_swapchain_properties_t props{};
        const int pr = p_xefgSwapChainGetProperties(chain, &props);
        r.line("max. generated images: %u (rc %d)",
               static_cast<unsigned>(props.maxSupportedInterpolations), pr);
        if (lr >= 0) result = 0;  // above 0: a warning (old driver)
    }
    if (chain) p_xefgSwapChainDestroy(chain);
    if (xell) p_xellDestroyContext(xell);
    return result;
}
