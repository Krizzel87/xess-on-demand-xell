#include "unlocker.h"
#include "common.h"

#include <atomic>

namespace ensx::unlocker {
namespace {

// MfgXeMFGProviderApi, version 1 (mfg_xemfg_provider.h of MFG-Unlocker); only grows at the end
struct Api {
    uint32_t size, version;
    void* vulkan[5];
    uint32_t (*maxGeneratedFrames)();
    uint32_t (*refusal)(char* reason, uint32_t capacity);
    int32_t (*d3d12Init)(ID3D12Device* device);
};
constexpr uint32_t kVersion = 1;
constexpr int32_t kSuccess = 1;  // NVSDK_NGX_Result_Success

std::atomic<HMODULE> g_module{};
std::atomic<int> g_state{None};

}  // namespace

void offer(void* module) {
    int none = None, offered = Offered;
    if (!module) {
        g_state.compare_exchange_strong(offered, None);
        return;
    }
    g_module = static_cast<HMODULE>(module);  // always the same one
    g_state.compare_exchange_strong(none, Offered);
}

State state() { return static_cast<State>(g_state.load()); }

void start(ID3D12Device* device, void (*log)(const char*)) {
    int offered = Offered;
    if (!g_state.compare_exchange_strong(offered, Refused)) return;  // refused until it says otherwise
    const auto get = reinterpret_cast<const Api* (*)(uint32_t)>(GetProcAddress(g_module.load(), "MfgXeMFGProviderGetApi"));
    const Api* api = get ? get(kVersion) : nullptr;
    if (!api || api->size < sizeof(Api)) {
        say(log, "unlocker: this MFGUnlocker.dll has no DirectX 12 interface");
        return;
    }
    const ULONGLONG t = GetTickCount64();
    const int32_t rc = api->d3d12Init(device);
    char why[128]{};
    const uint32_t refused = api->refusal(why, sizeof why);
    const uint32_t most = refused ? 0 : api->maxGeneratedFrames();
    if (rc == kSuccess && most > 1) g_state = InUse;
    say(log, "unlocker: started in %llu ms, rc %d, up to %u generated images%s%s",
        static_cast<unsigned long long>(GetTickCount64() - t), rc, most, refused ? ", refused: " : "", refused ? why : "");
}

}  // namespace ensx::unlocker
