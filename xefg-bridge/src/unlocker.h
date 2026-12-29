// MFG-Unlocker lifts Intel's limit of one generated image per frame on other makers' graphics cards.
// ens-fg loads and checks the DLL (src/xess_unlock.rs); it is started here, between two outputs.
#pragma once
#include <windows.h>
#include <d3d12.h>

#include <cstdint>

namespace ensx::unlocker {

enum State { Refused = -1, None = 0, Offered = 1, InUse = 2 };

void offer(void* module);  // any thread; the first one counts
State state();
// Its DirectX 12 provider hooks Intel's two DLLs: contexts made before that keep Intel's limit, and
// none may be in use meanwhile. Takes about 0.4 s. A failure is final for the process.
void start(ID3D12Device* device, void (*log)(const char*));

}  // namespace ensx::unlocker
