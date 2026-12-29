// Runs ensxefg_bridge.dll in a window of its own, with a stand-in for the game and for ens-fg:
// swap-chain, present, XeSS FG with made-up depth / motion vectors, a swap-chain smaller than the
// window, a window resize, frame generation off, HDR10. Exit code 0 = all steps passed.
//   present_test.exe <folder> [vendor id, default 10de] [generated frames, default 1]
// <folder> holds ensxefg_bridge.dll, or is laid out like the game's (vulkan-1.dll of ens-fg and
// Mods\EnshroudedFrameGen with the bridge and fg_backend=3 in ens-fg.ini). In the second case
// the whole mod runs, with the game's own Reflex calls; without an upscaler there is nothing to
// generate frames from, so only the output is tested.
//   present_test.exe <folder> <vendor id> 1 <N> [rounds] [oldfirst,hdr,vsync,flip]
// goes through each change between Off, DLSS FG, FSR FG and XeSS FG (fg_test_cycle=N in ens-fg.ini).
#include "ensxefg_bridge.h"
#include <windows.h>
#include <dxgi1_6.h>
#include <psapi.h>

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

#define FNS(X) \
    X(vkEnumeratePhysicalDevices) X(vkGetPhysicalDeviceProperties) X(vkGetPhysicalDeviceProperties2) X(vkGetPhysicalDeviceQueueFamilyProperties) \
    X(vkGetPhysicalDeviceMemoryProperties) X(vkCreateDevice) X(vkDestroyInstance) X(vkGetDeviceProcAddr) \
    X(vkCreateWin32SurfaceKHR) X(vkDestroySurfaceKHR) X(vkGetPhysicalDeviceSurfaceSupportKHR) \
    X(vkGetDeviceQueue) X(vkCreateImage) X(vkDestroyImage) X(vkGetImageMemoryRequirements) X(vkAllocateMemory) \
    X(vkFreeMemory) X(vkBindImageMemory) X(vkCreateCommandPool) X(vkDestroyCommandPool) \
    X(vkAllocateCommandBuffers) X(vkBeginCommandBuffer) X(vkEndCommandBuffer) X(vkCmdPipelineBarrier) \
    X(vkCmdClearColorImage) X(vkCmdClearDepthStencilImage) X(vkCmdCopyImage) X(vkQueueSubmit) X(vkDeviceWaitIdle) \
    X(vkCreateSemaphore) X(vkDestroySemaphore) X(vkCreateFence) X(vkDestroyFence) X(vkWaitForFences) \
    X(vkResetFences) X(vkCreateSwapchainKHR) X(vkDestroySwapchainKHR) X(vkGetSwapchainImagesKHR) \
    X(vkAcquireNextImageKHR) X(vkQueuePresentKHR) X(vkDestroyDevice)
#define DECLARE(n) static PFN_##n n;
FNS(DECLARE)
#undef DECLARE

static HMODULE g_bridge;
static decltype(&ensx_present_init) p_init;
static decltype(&ensx_hook) p_hook;
static decltype(&ensx_state) p_state;
static decltype(&ensx_max_interpolated) p_max;
static VkPhysicalDevice g_pd;
static VkDevice g_dev;
static VkQueue g_queue;
static HWND g_hwnd;
static bool g_mod;  // the whole mod instead of the bridge alone

[[noreturn]] static void die(const char* what, long code) {
    std::printf("FAILED: %s (%ld)\n", what, code);
    std::fflush(stdout);
    ExitProcess(1);
}
static void vk(VkResult r, const char* what) { if (r != VK_SUCCESS) die(what, r); }

struct Image { VkImage image{}; VkDeviceMemory memory{}; };
static Image make_image(uint32_t w, uint32_t h, VkFormat f, VkImageUsageFlags usage) {
    VkImageCreateInfo ci{VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
    ci.imageType = VK_IMAGE_TYPE_2D;
    ci.format = f;
    ci.extent = {w, h, 1};
    ci.mipLevels = ci.arrayLayers = 1;
    ci.samples = VK_SAMPLE_COUNT_1_BIT;
    ci.usage = usage;
    Image r;
    vk(vkCreateImage(g_dev, &ci, nullptr, &r.image), "vkCreateImage");
    VkMemoryRequirements q{};
    vkGetImageMemoryRequirements(g_dev, r.image, &q);
    VkPhysicalDeviceMemoryProperties m{};
    vkGetPhysicalDeviceMemoryProperties(g_pd, &m);
    uint32_t t = 0;
    while (t < m.memoryTypeCount && !((q.memoryTypeBits >> t & 1) && (m.memoryTypes[t].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT))) ++t;
    VkMemoryAllocateInfo a{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, nullptr, q.size, t};
    vk(vkAllocateMemory(g_dev, &a, nullptr, &r.memory), "vkAllocateMemory");
    vk(vkBindImageMemory(g_dev, r.image, r.memory, 0), "vkBindImageMemory");
    return r;
}
static void free_image(Image& i) {
    vkDestroyImage(g_dev, i.image, nullptr);
    vkFreeMemory(g_dev, i.memory, nullptr);
    i = {};
}

// ------------------------------------------------ the stand-in for ens-fg
static bool g_fg = true;
static uint32_t g_interpolated = 1;
static Image g_depth, g_motion, g_hudless, g_box;
static uint32_t g_w, g_h;
static VkFormat g_format;
static uint32_t g_frames;
static unsigned long long g_in, g_out;  // last "status:" line of the bridge

static void bridge_log(const char* s) {
    std::printf("    bridge: %s\n", s);
    std::sscanf(s, "status: %llu frames from the game, %llu shown", &g_in, &g_out);
}
/// Memory of this process in MB: on the graphics card, in RAM.
static void print_memory(const char* when) {
    LUID luid{};
    VkPhysicalDeviceIDProperties id{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ID_PROPERTIES};
    VkPhysicalDeviceProperties2 p{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2, &id};
    vkGetPhysicalDeviceProperties2(g_pd, &p);
    std::memcpy(&luid, id.deviceLUID, sizeof luid);
    IDXGIFactory4* f{};
    IDXGIAdapter3* a{};
    DXGI_QUERY_VIDEO_MEMORY_INFO v{};
    if (SUCCEEDED(CreateDXGIFactory2(0, IID_PPV_ARGS(&f))) && SUCCEEDED(f->EnumAdapterByLuid(luid, IID_PPV_ARGS(&a))))
        a->QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &v);
    if (a) a->Release();
    if (f) f->Release();
    PROCESS_MEMORY_COUNTERS_EX m{};
    GetProcessMemoryInfo(GetCurrentProcess(), reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&m), sizeof m);
    DWORD handles = 0;
    GetProcessHandleCount(GetCurrentProcess(), &handles);
    std::printf("memory %s: graphics card %llu MB, RAM %llu MB, %lu handles\n", when, v.CurrentUsage >> 20,
                static_cast<unsigned long long>(m.PrivateUsage >> 20), handles);
}

static bool g_keep_going, g_vsync;
static VkColorSpaceKHR g_space;
static int g_want = 1;  // XeSS FG selected
static bool g_on_xess, g_old_first;  // g_old_first: destroy the old swap-chain before making the new one
static int on_wanted() { return g_want ? static_cast<int>(g_interpolated) : 0; }
static int on_leave() { return !g_want; }
static void on_release(VkDevice, VkSwapchainKHR old, const VkAllocationCallbacks*);
static void on_swapchain(uint32_t, uint32_t, VkFormat, VkColorSpaceKHR, const uint64_t*, uint32_t) {}
static int on_frame(VkQueue, uint32_t, uint32_t, EnsxFrame* f) {
    if (!g_fg) return 0;
    *f = {};
    f->depth = g_depth.image;
    f->motion = g_motion.image;
    f->depthFormat = VK_FORMAT_D32_SFLOAT;
    f->motionFormat = VK_FORMAT_R16G16_SFLOAT;
    f->depthLayout = f->motionLayout = f->hudlessLayout = VK_IMAGE_LAYOUT_GENERAL;
    f->depthWidth = f->motionWidth = f->renderWidth = g_w;
    f->depthHeight = f->motionHeight = f->renderHeight = g_h;
    f->motionScaleX = static_cast<float>(g_w);
    f->motionScaleY = static_cast<float>(g_h);
    f->reset = g_frames == 0;
    for (int i = 0; i < 4; ++i) f->view[i * 5] = 1.0f;
    f->proj[0] = 1.0f;
    f->proj[5] = static_cast<float>(g_w) / g_h;
    f->proj[11] = 1.0f;  // reversed, infinite far plane
    f->proj[14] = 0.1f;
    f->hudless = g_hudless.image;
    f->hudlessFormat = g_format;
    f->interpolated = g_interpolated;
    return 1;
}

// ------------------------------------------------ the stand-in for the game
constexpr uint32_t kInFlight = 2;
static VkCommandPool g_pool;
static VkCommandBuffer g_cmd[kInFlight];
static VkSemaphore g_acquired[kInFlight], g_done[kInFlight];
static VkFence g_fence[kInFlight];
static VkSurfaceKHR g_surface;
static VkSwapchainKHR g_sc;
static std::vector<VkImage> g_images;

static void barrier(VkCommandBuffer c, VkImage i, VkImageLayout from, VkImageLayout to, VkImageAspectFlags aspect = VK_IMAGE_ASPECT_COLOR_BIT) {
    VkImageMemoryBarrier b{VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
    b.srcAccessMask = b.dstAccessMask = VK_ACCESS_MEMORY_READ_BIT | VK_ACCESS_MEMORY_WRITE_BIT;
    b.oldLayout = from;
    b.newLayout = to;
    b.srcQueueFamilyIndex = b.dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED;
    b.image = i;
    b.subresourceRange = {aspect, 0, 1, 0, 1};
    vkCmdPipelineBarrier(c, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT, 0, 0, nullptr, 0, nullptr, 1, &b);
}

static void on_release(VkDevice d, VkSwapchainKHR, const VkAllocationCallbacks*) {
    vkDeviceWaitIdle(d);  // the game's own destroy of `old` follows
}
static PFN_vkCreateSwapchainKHR real_create;
static bool g_refuse;  // the driver does not give the window to a Vulkan swap-chain
static VkResult VKAPI_CALL maybe_create(VkDevice d, const VkSwapchainCreateInfoKHR* ci, const VkAllocationCallbacks* a, VkSwapchainKHR* out) {
    return g_refuse ? VK_ERROR_NATIVE_WINDOW_IN_USE_KHR : real_create(d, ci, a, out);
}

static void make_swapchain(uint32_t w, uint32_t h, VkFormat f, VkColorSpaceKHR cs) {
    vkDeviceWaitIdle(g_dev);
    VkSwapchainCreateInfoKHR ci{VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
    ci.surface = g_surface;
    ci.minImageCount = 3;
    ci.imageFormat = f;
    ci.imageColorSpace = cs;
    ci.imageExtent = {w, h};
    ci.imageArrayLayers = 1;
    ci.imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    ci.preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR;
    ci.compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    ci.presentMode = g_vsync ? VK_PRESENT_MODE_FIFO_KHR : VK_PRESENT_MODE_IMMEDIATE_KHR;
    if (g_old_first && g_sc) {
        vkDestroySwapchainKHR(g_dev, g_sc, nullptr);
        g_sc = VK_NULL_HANDLE;
    }
    ci.oldSwapchain = g_sc;
    VkSwapchainKHR sc{};
    vk(vkCreateSwapchainKHR(g_dev, &ci, nullptr, &sc), "vkCreateSwapchainKHR");
    if (g_sc) vkDestroySwapchainKHR(g_dev, g_sc, nullptr);
    g_sc = sc;
    uint32_t n = 0;
    vkGetSwapchainImagesKHR(g_dev, sc, &n, nullptr);
    g_images.resize(n);
    vkGetSwapchainImagesKHR(g_dev, sc, &n, g_images.data());
    if (g_depth.image)
        for (Image* i : {&g_depth, &g_motion, &g_hudless, &g_box}) free_image(*i);
    const VkImageUsageFlags copy = VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
    g_depth = make_image(w, h, VK_FORMAT_D32_SFLOAT, copy | VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT);
    g_motion = make_image(w, h, VK_FORMAT_R16G16_SFLOAT, copy | VK_IMAGE_USAGE_STORAGE_BIT);
    g_hudless = make_image(w, h, f, copy);
    g_box = make_image(96, 96, f, copy);
    g_w = w;
    g_h = h;
    g_format = f;
    g_space = cs;
    g_frames = 0;
}

static int g_red = 13;  // of the background: tells the pictures of two steps apart
/// The red value the window shows at the top, -1 if it cannot be read.
static int shown_red() {
    RECT rc{};
    GetClientRect(g_hwnd, &rc);
    HDC w = GetDC(g_hwnd), m = CreateCompatibleDC(w);
    BITMAPINFO b{};
    b.bmiHeader = {sizeof(BITMAPINFOHEADER), rc.right, -rc.bottom, 1, 32, BI_RGB};
    uint32_t* px{};
    HBITMAP bm = CreateDIBSection(w, &b, DIB_RGB_COLORS, reinterpret_cast<void**>(&px), nullptr, 0);
    HGDIOBJ before = SelectObject(m, bm);
    int red = -1;
    if (PrintWindow(g_hwnd, m, PW_CLIENTONLY | 2)) {
        GdiFlush();
        red = px[20 * rc.right + rc.right / 2] >> 16 & 255;
    }
    SelectObject(m, before);
    DeleteObject(bm);
    DeleteDC(m);
    ReleaseDC(g_hwnd, w);
    return red;
}

static VkResult draw() {
    MSG m;
    while (PeekMessageW(&m, nullptr, 0, 0, PM_REMOVE)) DispatchMessageW(&m);
    const uint32_t k = g_frames % kInFlight;
    vk(vkWaitForFences(g_dev, 1, &g_fence[k], VK_TRUE, 5000000000ull), "vkWaitForFences");
    uint32_t i = 0;
    VkResult r = vkAcquireNextImageKHR(g_dev, g_sc, UINT64_MAX, g_acquired[k], VK_NULL_HANDLE, &i);
    if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) return r;
    const bool again = r == VK_SUBOPTIMAL_KHR;  // like the game: this frame still goes out
    vkResetFences(g_dev, 1, &g_fence[k]);
    VkCommandBuffer c = g_cmd[k];
    VkCommandBufferBeginInfo bi{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    vkBeginCommandBuffer(c, &bi);
    const VkImageLayout U = VK_IMAGE_LAYOUT_UNDEFINED, G = VK_IMAGE_LAYOUT_GENERAL;
    for (VkImage x : {g_images[i], g_motion.image, g_hudless.image, g_box.image}) barrier(c, x, U, G);
    barrier(c, g_depth.image, U, G, VK_IMAGE_ASPECT_DEPTH_BIT);
    const VkImageSubresourceRange all{VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}, dep{VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1};
    const VkClearColorValue back{{g_red / 255.0f, 0.1f, 0.2f, 1.0f}}, zero{}, white{{1.0f, 0.8f, 0.2f, 1.0f}};
    const VkClearDepthStencilValue d{0.01f, 0};
    vkCmdClearColorImage(c, g_images[i], G, &back, 1, &all);
    vkCmdClearColorImage(c, g_motion.image, G, &zero, 1, &all);
    vkCmdClearColorImage(c, g_box.image, G, &white, 1, &all);
    vkCmdClearDepthStencilImage(c, g_depth.image, G, &d, 1, &dep);
    barrier(c, g_images[i], G, G);
    barrier(c, g_box.image, G, G);
    VkImageCopy box{};
    box.srcSubresource = box.dstSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
    box.dstOffset = {static_cast<int32_t>(g_frames * 6 % (g_w - 96)), static_cast<int32_t>(g_h / 2 - 48), 0};
    box.extent = {96, 96, 1};
    vkCmdCopyImage(c, g_box.image, G, g_images[i], G, 1, &box);
    barrier(c, g_images[i], G, G);
    VkImageCopy whole = box;
    whole.dstOffset = {};
    whole.extent = {g_w, g_h, 1};
    vkCmdCopyImage(c, g_images[i], G, g_hudless.image, G, 1, &whole);
    barrier(c, g_images[i], G, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR);
    vkEndCommandBuffer(c);
    const VkPipelineStageFlags stage = VK_PIPELINE_STAGE_ALL_COMMANDS_BIT;
    VkSubmitInfo si{VK_STRUCTURE_TYPE_SUBMIT_INFO, nullptr, 1, &g_acquired[k], &stage, 1, &c, 1, &g_done[k]};
    vk(vkQueueSubmit(g_queue, 1, &si, g_fence[k]), "vkQueueSubmit");
    VkPresentInfoKHR pi{VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, nullptr, 1, &g_done[k], 1, &g_sc, &i, nullptr};
    r = vkQueuePresentKHR(g_queue, &pi);
    ++g_frames;
    return r == VK_SUCCESS && again ? VK_SUBOPTIMAL_KHR : r;
}

/// What the game does with VK_NV_low_latency2, with whatever swap-chain handle it was given.
static PFN_vkSetLatencySleepModeNV p_mode;
static PFN_vkLatencySleepNV p_sleep;
static PFN_vkSetLatencyMarkerNV p_marker;
static PFN_vkGetLatencyTimingsNV p_timings;
static PFN_vkWaitSemaphores p_wait;
static VkSemaphore g_sleep;
static uint64_t g_slept;
static bool g_reflex_ok = true;
static void reflex() {
    if (!p_mode) return;
    if (g_frames == 0) {
        VkLatencySleepModeInfoNV m{VK_STRUCTURE_TYPE_LATENCY_SLEEP_MODE_INFO_NV, nullptr, VK_TRUE, VK_FALSE, 0};
        const VkResult r = p_mode(g_dev, g_sc, &m);
        std::printf("vkSetLatencySleepModeNV(%llx) -> %d\n", static_cast<unsigned long long>((uint64_t)g_sc), r);
        g_reflex_ok &= r == VK_SUCCESS;
    }
    VkLatencySleepInfoNV s{VK_STRUCTURE_TYPE_LATENCY_SLEEP_INFO_NV, nullptr, g_sleep, ++g_slept};
    const VkResult r = p_sleep(g_dev, g_sc, &s);
    VkSemaphoreWaitInfo w{VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO, nullptr, 0, 1, &g_sleep, &g_slept};
    const VkResult q = r == VK_SUCCESS ? p_wait(g_dev, &w, 500000000ull) : r;
    if (q != VK_SUCCESS && g_reflex_ok) std::printf("vkLatencySleepNV -> %d, wait -> %d\n", r, q);
    g_reflex_ok &= q == VK_SUCCESS;
    for (int k = 0; k < 6; ++k) {
        VkSetLatencyMarkerInfoNV m{VK_STRUCTURE_TYPE_SET_LATENCY_MARKER_INFO_NV, nullptr, g_slept, static_cast<VkLatencyMarkerNV>(k)};
        p_marker(g_dev, g_sc, &m);
    }
    if (g_frames % 60 == 59) {
        VkGetLatencyMarkerInfoNV t{VK_STRUCTURE_TYPE_GET_LATENCY_MARKER_INFO_NV};
        p_timings(g_dev, g_sc, &t);
    }
}

/// `count` frames; out of date -> a new swap-chain, like the game. Returns how often that was.
static int run(int count) {
    int rebuilt = 0;
    for (int i = 0; i < count; ++i) {
        reflex();
        const VkResult r = draw();
        if (r == VK_ERROR_OUT_OF_DATE_KHR || r == VK_SUBOPTIMAL_KHR) {
            if (++rebuilt >= 20 && !g_keep_going) return rebuilt;
            make_swapchain(g_w, g_h, g_format, g_space);
        } else {
            vk(r, "present");
        }
        Sleep(8);
    }
    return rebuilt;
}

int main(int argc, char** argv) {
    std::setvbuf(stdout, nullptr, _IONBF, 0);
    const std::string dir = argc > 1 ? argv[1] : ".";
    const uint32_t vendor = argc > 2 ? std::strtoul(argv[2], nullptr, 16) : 0x10de;
    const uint32_t generated = argc > 3 ? std::strtoul(argv[3], nullptr, 10) : 1;
    g_interpolated = generated;
    HMODULE loader = LoadLibraryExA((dir + "\\vulkan-1.dll").c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
    g_mod = loader != nullptr;
    if (!loader) loader = LoadLibraryExA("vulkan-1.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    g_bridge = LoadLibraryExA((dir + (g_mod ? "\\Mods\\EnshroudedFrameGen" : "") + "\\ensxefg_bridge.dll").c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
    if (!g_bridge) die("ensxefg_bridge.dll does not load", GetLastError());
    p_init = reinterpret_cast<decltype(p_init)>(GetProcAddress(g_bridge, "ensx_present_init"));
    p_hook = reinterpret_cast<decltype(p_hook)>(GetProcAddress(g_bridge, "ensx_hook"));
    p_state = reinterpret_cast<decltype(p_state)>(GetProcAddress(g_bridge, "ensx_state"));
    p_max = reinterpret_cast<decltype(p_max)>(GetProcAddress(g_bridge, "ensx_max_interpolated"));
    auto gipa = reinterpret_cast<PFN_vkGetInstanceProcAddr>(GetProcAddress(loader, "vkGetInstanceProcAddr"));

    VkApplicationInfo app{VK_STRUCTURE_TYPE_APPLICATION_INFO};
    app.apiVersion = VK_API_VERSION_1_3;
    const char* iext[] = {"VK_KHR_surface", "VK_KHR_win32_surface", "VK_EXT_swapchain_colorspace"};
    VkInstanceCreateInfo ici{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, nullptr, 0, &app, 0, nullptr, 3, iext};
    VkInstance inst{};
    vk(reinterpret_cast<PFN_vkCreateInstance>(gipa(nullptr, "vkCreateInstance"))(&ici, nullptr, &inst), "vkCreateInstance");
    // in the mod, ens-fg puts the bridge in front itself
    auto hooked = [&](const char* name) {
        void* f = reinterpret_cast<void*>(gipa(inst, name));
        if (!g_mod && !std::strcmp(name, "vkCreateSwapchainKHR")) {
            real_create = reinterpret_cast<PFN_vkCreateSwapchainKHR>(f);
            f = reinterpret_cast<void*>(maybe_create);
        }
        return g_mod ? f : p_hook(name, f);
    };
#define LOAD(n) n = reinterpret_cast<PFN_##n>(hooked(#n));
    FNS(LOAD)
#undef LOAD
    uint32_t n = 8;
    VkPhysicalDevice pds[8];
    vkEnumeratePhysicalDevices(inst, &n, pds);
    for (uint32_t i = 0; i < n && !g_pd; ++i) {
        VkPhysicalDeviceProperties p{};
        vkGetPhysicalDeviceProperties(pds[i], &p);
        if (p.vendorID == vendor) {
            g_pd = pds[i];
            std::printf("graphics card: %s\n", p.deviceName);
        }
    }
    if (!g_pd) die("no graphics card of this vendor", vendor);
    WNDCLASSW wc{};
    wc.lpfnWndProc = DefWindowProcW;
    wc.hInstance = GetModuleHandleW(nullptr);
    wc.lpszClassName = L"ensxefg_test";
    RegisterClassW(&wc);
    // Left of all monitors, never activated, not in the taskbar: nothing to see, no focus taken.
    // PRESENT_TEST_SHOW=1 puts it on the screen.
    const bool show = GetEnvironmentVariableW(L"PRESENT_TEST_SHOW", nullptr, 0) != 0;
    const int left = show ? 60 : GetSystemMetrics(SM_XVIRTUALSCREEN) - 6000;
    g_hwnd = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, wc.lpszClassName, L"ensxefg present_test", WS_POPUP | WS_VISIBLE, left, 60, 1280, 720, nullptr, nullptr, wc.hInstance, nullptr);
    VkWin32SurfaceCreateInfoKHR sci{VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR, nullptr, 0, wc.hInstance, g_hwnd};
    vk(vkCreateWin32SurfaceKHR(inst, &sci, nullptr, &g_surface), "vkCreateWin32SurfaceKHR");
    uint32_t fn = 16, fam = UINT32_MAX;
    VkQueueFamilyProperties fams[16];
    vkGetPhysicalDeviceQueueFamilyProperties(g_pd, &fn, fams);
    for (uint32_t i = 0; i < fn; ++i)
        if (fams[i].queueFlags & VK_QUEUE_GRAPHICS_BIT) { fam = i; break; }
    if (fam == UINT32_MAX) die("no graphics queue", 0);
    const float prio[2] = {1.0f, 1.0f};
    const uint32_t queues = std::min(fams[fam].queueCount, 2u);
    VkDeviceQueueCreateInfo qci{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, nullptr, 0, fam, queues, prio};
    VkPhysicalDeviceVulkan12Features f12{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES};
    f12.timelineSemaphore = VK_TRUE;
    VkPhysicalDevicePresentIdFeaturesKHR pid{VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PRESENT_ID_FEATURES_KHR, nullptr, VK_TRUE};
    const bool nv = g_mod && vendor == 0x10de;
    if (nv) f12.pNext = &pid;
    const char* dext[] = {"VK_KHR_swapchain", "VK_KHR_external_memory_win32", "VK_KHR_external_semaphore_win32", "VK_KHR_present_id", "VK_NV_low_latency2"};
    VkDeviceCreateInfo dci{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, &f12, 0, 1, &qci, 0, nullptr, nv ? 5u : 3u, dext};
    vk(vkCreateDevice(g_pd, &dci, nullptr, &g_dev), "vkCreateDevice");
    vkGetDeviceQueue(g_dev, fam, 0, &g_queue);
    VkQueue second{};
    if (queues > 1) vkGetDeviceQueue(g_dev, fam, 1, &second);
    EnsxInit init{sizeof(EnsxInit), sizeof(EnsxFrame), inst, g_pd, g_dev, gipa, bridge_log, second, on_frame, on_swapchain, on_wanted, on_release, on_leave};
    if (!g_mod) p_init(&init);
    if (nv) {
#define DEV(p, n) p = reinterpret_cast<PFN_##n>(vkGetDeviceProcAddr(g_dev, #n))
        DEV(p_mode, vkSetLatencySleepModeNV);
        DEV(p_sleep, vkLatencySleepNV);
        DEV(p_marker, vkSetLatencyMarkerNV);
        DEV(p_timings, vkGetLatencyTimingsNV);
        DEV(p_wait, vkWaitSemaphores);
#undef DEV
        VkSemaphoreTypeCreateInfo t{VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO, nullptr, VK_SEMAPHORE_TYPE_TIMELINE, 0};
        VkSemaphoreCreateInfo s{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO, &t};
        vk(vkCreateSemaphore(g_dev, &s, nullptr, &g_sleep), "vkCreateSemaphore");
    }
    VkCommandPoolCreateInfo pci{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, nullptr, VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, fam};
    vk(vkCreateCommandPool(g_dev, &pci, nullptr, &g_pool), "vkCreateCommandPool");
    VkCommandBufferAllocateInfo cai{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, nullptr, g_pool, VK_COMMAND_BUFFER_LEVEL_PRIMARY, kInFlight};
    vkAllocateCommandBuffers(g_dev, &cai, g_cmd);
    for (uint32_t i = 0; i < kInFlight; ++i) {
        VkSemaphoreCreateInfo s{VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        VkFenceCreateInfo f{VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, nullptr, VK_FENCE_CREATE_SIGNALED_BIT};
        vkCreateSemaphore(g_dev, &s, nullptr, &g_acquired[i]);
        vkCreateSemaphore(g_dev, &s, nullptr, &g_done[i]);
        vkCreateFence(g_dev, &f, nullptr, &g_fence[i]);
    }

    int bad = 0, r_steps = 0;
    auto step = [&](const char* what, bool ok, int rebuilt) {
        std::printf("%s: %s (rebuilt %d times)\n", ok ? "ok" : "NOT OK", what, rebuilt);
        bad += !ok;
    };
    const VkFormat sdr = VK_FORMAT_B8G8R8A8_UNORM;
    if (!g_mod && argc > 4) {
        // XeSS FG in one format, changed to another while it has the window, then back to Vulkan.
        // argv[4]: letters for the swap-chains made one after the other: s(DR) h(DR) b(igger window)
        // v(ulkan) r(efused Vulkan); o: from here on destroy the old one before / after making the new
        const VkFormat hdrFormat = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
        bool hdr = false;
        uint32_t w = 1280, h = 720;
        int r_steps_shown = 0;
        for (const char* k = argv[4]; *k; ++k) {
            if (*k == 'o') { g_old_first = !g_old_first; continue; }
            if (*k == 'h' || *k == 's') hdr = *k == 'h';
            if (*k == 'b') {
                w += 160, h += 90;
                SetWindowPos(g_hwnd, nullptr, 0, 0, static_cast<int>(w), static_cast<int>(h), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            g_want = *k != 'v' && *k != 'r';
            g_refuse = *k == 'r';
            std::printf("--- %c\n", *k);
            make_swapchain(w, h, hdr ? hdrFormat : sdr, hdr ? VK_COLOR_SPACE_HDR10_ST2084_EXT : VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
            r_steps = run(100);
            g_red = 40 + r_steps_shown++ * 37 % 200;
            r_steps += run(20);
            RECT at{};
            GetWindowRect(g_hwnd, &at);
            std::printf("%c: state %d, rebuilt %d, the window shows %d (%d), the mouse reaches the game's window: %s\n", *k, p_state(), r_steps, shown_red(), g_red,
                        WindowFromPoint({at.left + 200, at.top + 200}) == g_hwnd ? "yes" : "no");
        }
        std::printf("sequence done\n");
        return 0;
    }
    if (g_mod && argc > 4) {
        // the mod switches by itself (fg_test_cycle=N in its ini, N = argv[4]), in this order
        const int order[] = {1, 0, 2, 0, 3, 1, 2, 1, 3, 2, 3, 0}, every = std::atoi(argv[4]), rounds = argc > 5 ? std::atoi(argv[5]) : 1;
        const std::string with = argc > 6 ? argv[6] : "";  // any of: oldfirst hdr vsync
        g_old_first = with.find("oldfirst") != std::string::npos;
        g_vsync = with.find("vsync") != std::string::npos;
        const bool flip = with.find("flip") != std::string::npos;  // HDR on / off while XeSS FG has the window
        bool hdr = with.find("hdr") != std::string::npos;
        g_keep_going = true;
        if (hdr) make_swapchain(1280, 720, VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_COLOR_SPACE_HDR10_ST2084_EXT);
        else make_swapchain(1280, 720, sdr, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
        run(every * 9 / 10);
        int wrong = 0, picture = 0, state = p_state();
        for (int i = 0; i < 12 * rounds; ++i) {
            const int b = order[i % 12];
            if (b) state = b == 3 ? 2 : 0;
            g_red = (hdr ? 40 : 20) + i * 37 % 200;  // PQ: 20 is as good as black
            int n = 0;
            if (flip && b == 3) {
                n = run(every / 2);
                hdr = !hdr;
                g_red = std::max(g_red, 40);
                make_swapchain(g_w, g_h, hdr ? VK_FORMAT_A2B10G10R10_UNORM_PACK32 : sdr, hdr ? VK_COLOR_SPACE_HDR10_ST2084_EXT : VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
                std::printf("HDR %s\n", hdr ? "on" : "off");
            }
            n += run(flip && b == 3 ? every - every / 2 : every);
            const int red = shown_red();
            // HDR10: what PrintWindow makes of it is not the same value, only not black
            const bool shown = hdr ? red > 0 : red >= g_red - 2 && red <= g_red + 2;
            std::printf("change %d to %d: state %d, rebuilt %d times, the window shows %d (%d)\n", i, b, p_state(), n, red, g_red);
            wrong += p_state() != state;
            picture += !shown;
            if (b == 1) print_memory("with a Vulkan output");
        }
        step("changes between Off, DLSS, FSR and XeSS", wrong == 0, wrong);
        step("the right picture after each change", picture == 0, picture);
        step("the game's Reflex calls", g_reflex_ok, 0);
        vkDeviceWaitIdle(g_dev);
        vkDestroySwapchainKHR(g_dev, g_sc, nullptr);
        vkDestroyDevice(g_dev, nullptr);
        vkDestroySurfaceKHR(inst, g_surface, nullptr);
        std::printf(bad ? "%d step(s) NOT OK\n" : "all steps passed\n", bad);
        return bad ? 1 : 0;
    }
    make_swapchain(1280, 720, sdr, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
    std::printf("state %d (2 = XeSS FG), up to %d generated frame(s)\n", p_state(), p_max());
    int r = run(620);
    const double ratio = g_in ? static_cast<double>(g_out) / g_in : 0;
    const uint32_t expect = std::min<uint32_t>(generated, p_max());
    std::printf("shown per rendered frame: %.2f\n", ratio);
    if (g_mod) step("output through the mod", p_state() == 2 && r == 0, r);
    else step("frame generation", p_state() == 2 && r == 0 && ratio > expect + 0.8, r);
    if (nv) step("the game's Reflex calls", g_reflex_ok, 0);
    make_swapchain(960, 540, sdr, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
    r = run(120);
    step("swap-chain smaller than the window", r == 0, r);
    SetWindowPos(g_hwnd, nullptr, 0, 0, 1600, 900, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
    r = run(120);
    step("window resized once", r == 1, r);
    g_fg = false;
    r = run(120);
    step("frame generation off", r == 0, r);
    g_fg = true;
    if (!g_mod) {
        // XeSS FG <-> Vulkan on the same window
        make_swapchain(1600, 900, sdr, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
        int wrong = 0, picture = 0;
        for (int i = 0; i < 24; ++i) {
            g_old_first = i % 4 > 1;
            g_want = i % 2;
            if (g_want) make_swapchain(g_w, g_h, sdr, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);  // away: through on_leave
            g_red = 20 + i * 9;
            r = run(40);
            const int red = shown_red();
            wrong += p_state() != (g_want ? 2 : 0) || r != !g_want;
            picture += red < g_red - 2 || red > g_red + 2;
            if (red < g_red - 2 || red > g_red + 2) std::printf("switch %d: the window shows %d instead of %d\n", i, red, g_red);
        }
        g_old_first = false;
        g_want = 1;
        step("switching between XeSS FG and Vulkan", wrong == 0, wrong);
        step("the right picture after each switch", picture == 0, picture);
        make_swapchain(g_w, g_h, sdr, VK_COLOR_SPACE_SRGB_NONLINEAR_KHR);
    }
    make_swapchain(1600, 900, VK_FORMAT_A2B10G10R10_UNORM_PACK32, VK_COLOR_SPACE_HDR10_ST2084_EXT);
    r = run(240);
    step("HDR10 swap-chain", r == 0 && p_state() == 2, r);

    vkDeviceWaitIdle(g_dev);
    vkDestroySwapchainKHR(g_dev, g_sc, nullptr);
    for (Image* i : {&g_depth, &g_motion, &g_hudless, &g_box}) free_image(*i);
    for (uint32_t i = 0; i < kInFlight; ++i) {
        vkDestroySemaphore(g_dev, g_acquired[i], nullptr);
        vkDestroySemaphore(g_dev, g_done[i], nullptr);
        vkDestroyFence(g_dev, g_fence[i], nullptr);
    }
    if (g_sleep) vkDestroySemaphore(g_dev, g_sleep, nullptr);
    vkDestroyCommandPool(g_dev, g_pool, nullptr);
    vkDestroyDevice(g_dev, nullptr);
    vkDestroySurfaceKHR(inst, g_surface, nullptr);
    vkDestroyInstance(inst, nullptr);
    std::printf(bad ? "%d step(s) NOT OK\n" : "all steps passed\n", bad);
    return bad ? 1 : 0;
}
