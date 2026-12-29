// Small things the files of the bridge share.
#pragma once
#include "ensxefg_bridge.h"

#include <dxgiformat.h>

#include <cstdarg>
#include <cstdint>
#include <cstdio>

namespace ensx {

// One line for ens-fg.log. Nothing happens without `log`.
inline void say(void (*log)(const char*), const char* fmt, ...) {
    if (!log) return;
    char buf[512];
    va_list a;
    va_start(a, fmt);
    std::vsnprintf(buf, sizeof buf, fmt, a);
    va_end(a);
    log(buf);
}

// DXGI_FORMAT_UNKNOWN: images of this format cannot be shared
inline DXGI_FORMAT to_dxgi(VkFormat f) {
    switch (f) {
    case VK_FORMAT_R8G8B8A8_UNORM:           return DXGI_FORMAT_R8G8B8A8_UNORM;
    case VK_FORMAT_B8G8R8A8_UNORM:           return DXGI_FORMAT_B8G8R8A8_UNORM;
    case VK_FORMAT_A2B10G10R10_UNORM_PACK32: return DXGI_FORMAT_R10G10B10A2_UNORM;
    case VK_FORMAT_R16G16B16A16_SFLOAT:      return DXGI_FORMAT_R16G16B16A16_FLOAT;
    case VK_FORMAT_R16G16_SFLOAT:            return DXGI_FORMAT_R16G16_FLOAT;
    case VK_FORMAT_R32_SFLOAT:               return DXGI_FORMAT_R32_FLOAT;
    default:                                 return DXGI_FORMAT_UNKNOWN;
    }
}

// The memory type for an image or buffer: on the graphics card if one of the allowed types is, else
// the first allowed one. UINT32_MAX: none is allowed.
inline uint32_t memory_type(const VkPhysicalDeviceMemoryProperties& mem, uint32_t allowed) {
    uint32_t first = UINT32_MAX;
    for (uint32_t i = 0; i < mem.memoryTypeCount; ++i) {
        if (!(allowed & (1u << i))) continue;
        if (mem.memoryTypes[i].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) return i;
        if (first == UINT32_MAX) first = i;
    }
    return first;
}

}  // namespace ensx
