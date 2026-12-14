# Builds SessionScopeOverlay.dll (x64, static CRT) and the development injector with MSVC.
# Output: overlay-hook\bin\. The app's build.ps1 copies the DLL into src-tauri\resources\tools.
$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -property installationPath
if (-not $vs) { throw 'Visual Studio with C++ tools not found' }
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
$obj = Join-Path $root 'obj'
$bin = Join-Path $root 'bin'
New-Item -ItemType Directory -Force $obj, $bin | Out-Null

$imgui = "$root\third_party\imgui"
$mh = "$root\third_party\minhook"
$sources = @(
    "$root\src\overlay.cpp", "$root\src\draw.cpp", "$root\src\hdr.cpp",
    "$imgui\imgui.cpp", "$imgui\imgui_draw.cpp", "$imgui\imgui_tables.cpp", "$imgui\imgui_widgets.cpp",
    "$imgui\backends\imgui_impl_dx11.cpp", "$imgui\backends\imgui_impl_dx12.cpp",
    "$mh\src\buffer.c", "$mh\src\hook.c", "$mh\src\trampoline.c", "$mh\src\hde\hde64.c"
) | ForEach-Object { "`"$_`"" }
$inc = "/I `"$imgui`" /I `"$mh\include`" /I `"$root\src`""
$dll = "$bin\SessionScopeOverlay.dll"
# Run from a .cmd file: PowerShell 5.1 re-escapes the quotes of a command line handed to cmd /c.
$script = @(
    '@echo off',
    "call `"$vcvars`" >nul 2>&1",
    "cd /d `"$obj`"",
    "cl /nologo /c /std:c++17 /O2 /EHsc /MT /W3 /MP /GS /Zi /DNDEBUG /D_CRT_SECURE_NO_WARNINGS /DNOMINMAX /DIMGUI_DISABLE_OBSOLETE_FUNCTIONS $inc $($sources -join ' ') || exit /b 1",
    "link /nologo /DLL /OUT:`"$dll`" /PDB:SessionScopeOverlay.pdb /DEBUG /OPT:REF /OPT:ICF overlay.obj draw.obj hdr.obj imgui.obj imgui_draw.obj imgui_tables.obj imgui_widgets.obj imgui_impl_dx11.obj imgui_impl_dx12.obj buffer.obj hook.obj trampoline.obj hde64.obj || exit /b 1",
    "cl /nologo /c /std:c++17 /O2 /EHsc /MT /W3 `"$root\src\inject_test.cpp`" || exit /b 1",
    "link /nologo /SUBSYSTEM:CONSOLE /OUT:`"$bin\inject_test.exe`" inject_test.obj || exit /b 1",
    "cl /nologo /c /std:c++17 /O2 /EHsc /MT /W3 `"$root\src\dxtest.cpp`" || exit /b 1",
    "link /nologo /SUBSYSTEM:CONSOLE /OUT:`"$bin\dxtest.exe`" dxtest.obj || exit /b 1"
)
$file = Join-Path $obj 'build.cmd'
Set-Content -Path $file -Value $script -Encoding ASCII
cmd /c "`"$file`""
if ($LASTEXITCODE) { throw "build failed ($LASTEXITCODE)" }
Get-Item $dll | ForEach-Object { '{0}  {1:N0} bytes' -f $_.FullName, $_.Length }
