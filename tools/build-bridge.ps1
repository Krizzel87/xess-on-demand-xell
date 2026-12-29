# Builds ensxefg_bridge.dll (XeSS FG, C++) with CMake and Visual Studio into target\xefg-bridge.
# -Test: also the test programs in xefg-bridge/test (not shipped; tools\offscreen-test.ps1 runs them).
# CMake downloads the Vulkan and XeSS headers it needs, each at a pinned commit.
param([switch]$Test)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$build = Join-Path $root "target\xefg-bridge"
$cmake = (Get-Command cmake -ErrorAction SilentlyContinue).Source
if (-not $cmake) {
    # the one that comes with Visual Studio is not on the PATH
    $vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        $cmake = & $vswhere -latest -products * -find "Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe" | Select-Object -First 1
    }
}
if (-not $cmake) { throw "cmake not found: install Visual Studio (or its Build Tools) with 'Desktop development with C++'" }
& $cmake -S (Join-Path $root "xefg-bridge") -B $build -A x64 "-DENSXEFG_TEST=$(if ($Test) { "ON" } else { "OFF" })"
if ($LASTEXITCODE -ne 0) { throw "configuring the XeSS FG bridge failed" }
& $cmake --build $build --config Release --target $(if ($Test) { "ALL_BUILD" } else { "ensxefg_bridge" })
if ($LASTEXITCODE -ne 0) { throw "building the XeSS FG bridge failed" }
$dll = Join-Path $build "Release\ensxefg_bridge.dll"
if (-not (Test-Path $dll)) { throw "missing $dll" }
Write-Host "XeSS FG bridge: $dll"
