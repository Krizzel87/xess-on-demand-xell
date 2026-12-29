cmake_minimum_required(VERSION 3.24)
project(ensxefg_bridge LANGUAGES CXX)

if(NOT WIN32 OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
  message(FATAL_ERROR "Windows x64 only")
endif()

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
# The C++ runtime goes into the DLL: players need no Visual C++ redistributable
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

# The headers only: do NOT link against vulkan-1.lib. In the game folder
# vulkan-1.dll is the ens-fg proxy; the caller passes in all Vulkan functions.
include(FetchContent)
FetchContent_Declare(vulkan_headers
  URL https://github.com/KhronosGroup/Vulkan-Headers/archive/b32b336a4e540ca06c830c48deee337b6f5bca20.tar.gz)
FetchContent_MakeAvailable(vulkan_headers)
# XeSS SDK: headers for the build, DLLs for the test programs
FetchContent_Declare(xess
  URL https://github.com/intel/xess/archive/de0fb9c1c510661c571164e1418ceca8101dab69.tar.gz)
FetchContent_MakeAvailable(xess)

add_library(ensxefg_bridge SHARED src/d3d12_bridge.cpp src/probe.cpp src/swapchain.cpp src/unlocker.cpp src/xefg.cpp)
target_include_directories(ensxefg_bridge PRIVATE ${xess_SOURCE_DIR}/inc)
target_include_directories(ensxefg_bridge PUBLIC include)
target_compile_definitions(ensxefg_bridge PRIVATE
  ENSXEFG_BUILD VK_NO_PROTOTYPES VK_USE_PLATFORM_WIN32_KHR NOMINMAX WIN32_LEAN_AND_MEAN)
target_link_libraries(ensxefg_bridge PUBLIC Vulkan::Headers PRIVATE d3d12 dxgi)
if(MSVC)
  target_compile_options(ensxefg_bridge PRIVATE /W4 /permissive-)
endif()

# Test programs, not shipped: present_test runs the bridge alone, frame_test the whole mod, both without the
# game (tools/offscreen-test.ps1)
option(ENSXEFG_TEST "build the test programs" OFF)
if(ENSXEFG_TEST)
  add_executable(present_test test/present_test.cpp)
  target_compile_definitions(present_test PRIVATE VK_NO_PROTOTYPES VK_USE_PLATFORM_WIN32_KHR NOMINMAX WIN32_LEAN_AND_MEAN)
  target_link_libraries(present_test PRIVATE Vulkan::Headers user32 gdi32 dxgi)
  target_include_directories(present_test PRIVATE include)
  add_executable(frame_test test/frame_test.cpp)
  target_compile_definitions(frame_test PRIVATE NOMINMAX WIN32_LEAN_AND_MEAN _CRT_SECURE_NO_WARNINGS)
  target_link_libraries(frame_test PRIVATE Vulkan::Headers user32 gdi32 d3d11)
endif()
