<#
.SYNOPSIS
  Build, test and run SessionScope.

.EXAMPLE
  .\build.ps1            # debug build (frontend + Rust)
  .\build.ps1 -Dev       # run with hot reload (tauri dev)
  .\build.ps1 -Test      # Rust unit tests
  .\build.ps1 -Release   # release build + NSIS installer under src-tauri\target\release\bundle
#>
[CmdletBinding()]
param(
    [switch]$Dev,
    [switch]$Test,
    [switch]$Release
)

$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

# A stray quote in a PATH entry makes cmd.exe drop every later entry (node, cargo),
# which breaks npm scripts. Strip quotes for this process only.
$env:Path = $env:Path.Replace('"', '')

function Invoke-Step([string]$Name, [scriptblock]$Body) {
    Write-Host "==> $Name" -ForegroundColor Cyan
    # cargo/npm write progress to stderr; under 'Stop' PowerShell 5.1 would treat it as fatal.
    $ErrorActionPreference = 'Continue'
    & $Body 2>&1 | ForEach-Object { "$_" }
    if ($LASTEXITCODE -ne 0) { throw "$Name failed (exit $LASTEXITCODE)" }
}

if (-not (Test-Path node_modules)) {
    Invoke-Step 'npm install' { npm install }
}

if ($Test) {
    Invoke-Step 'cargo test' { cargo test --manifest-path src-tauri/Cargo.toml }
    return
}

if ($Dev) {
    Invoke-Step 'tauri dev' { npx tauri dev }
    return
}

if ($Release) {
    Invoke-Step 'tauri build' { npx tauri build }
    Get-ChildItem src-tauri/target/release/bundle -Recurse -Include *.exe | ForEach-Object { Write-Host "Installer: $($_.FullName)" -ForegroundColor Green }
    return
}

Invoke-Step 'tauri build (debug)' { npx tauri build --debug --no-bundle }
# The CPU temperature helper and its PawnIO modules sit next to the app.
Invoke-Step 'sensor helper (debug)' { cargo build --manifest-path src-tauri/Cargo.toml --bin sessionscope-sensors }
New-Item -ItemType Directory -Force src-tauri/target/debug/pawnio | Out-Null
Copy-Item src-tauri/pawnio/*.bin src-tauri/target/debug/pawnio -Force
Write-Host "Built: $PSScriptRoot\src-tauri\target\debug\sessionscope.exe" -ForegroundColor Green
