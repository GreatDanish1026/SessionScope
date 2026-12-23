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

# The in-game overlay DLL (C++, needs Visual Studio's C++ tools): built from overlay-hook
# and bundled from src-tauri\resources\tools.
function Build-Overlay {
    Invoke-Step 'in-game overlay DLL' { powershell -NoProfile -ExecutionPolicy Bypass -File overlay-hook\build.ps1 }
    Copy-Item overlay-hook\bin\SessionScopeOverlay.dll src-tauri\resources\tools\ -Force
}

# DXVK for the per-game experiment: the official release, checked against a fixed hash.
function Get-Dxvk {
    $version = '3.2.1' # also dxvk.rs VERSION
    $hash = '18798917339c189a6b310f7f72a52fb85bbffc3b2c947b7934b5d271e522405c'
    $dir = 'src-tauri\resources\dxvk'
    $archive = "$dir\dxvk-$version.tar.gz"
    New-Item -ItemType Directory -Force $dir | Out-Null
    if (-not (Test-Path $archive)) {
        Write-Host "==> DXVK $version" -ForegroundColor Cyan
        Invoke-WebRequest "https://github.com/doitsujin/dxvk/releases/download/v$version/dxvk-$version.tar.gz" -OutFile $archive -UseBasicParsing
    }
    if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $hash) { throw "$archive is not the expected file: delete it and build again" }
    # Always unpacked again, so the files are certain to be the checked ones.
    & "$env:SystemRoot\System32\tar.exe" -xzf $archive -C $dir --strip-components=1 "dxvk-$version/x32" "dxvk-$version/x64"
    if ($LASTEXITCODE -ne 0) { throw 'Unpacking DXVK failed' }
    Copy-Item src-tauri\licenses\DXVK-LICENSE.txt "$dir\LICENSE.txt" -Force
}
Get-Dxvk

if ($Test) {
    Invoke-Step 'cargo test' { cargo test --manifest-path src-tauri/Cargo.toml }
    return
}

if ($Dev) {
    Build-Overlay
    Invoke-Step 'tauri dev' { npx tauri dev }
    return
}

if ($Release) {
    # Updates are signed with the key in %USERPROFILE%\.tauri (never in the repo).
    $keyFile = Join-Path $env:USERPROFILE '.tauri\sessionscope.key'
    if (-not (Test-Path $keyFile)) { throw "Signing key not found: $keyFile" }
    $env:TAURI_SIGNING_PRIVATE_KEY = (Get-Content $keyFile -Raw).Trim()
    $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''
    Build-Overlay
    try {
        Invoke-Step 'tauri build' { npx tauri build }
    } finally {
        Remove-Item Env:TAURI_SIGNING_PRIVATE_KEY, Env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD -ErrorAction SilentlyContinue
    }

    # release\v<version>: the installer, its signature and latest.json for the updater.
    $version = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
    $setup = Get-Item "src-tauri/target/release/bundle/nsis/SessionScope_${version}_x64-setup.exe"
    $out = New-Item -ItemType Directory -Force "release/v$version"
    Copy-Item $setup.FullName, "$($setup.FullName).sig" $out -Force
    # Notes: this version's section of CHANGELOG.md (also the GitHub release text).
    $changelog = Get-Content CHANGELOG.md -Encoding UTF8
    $start = [array]::IndexOf($changelog, "## $version")
    if ($start -lt 0) { throw "CHANGELOG.md has no '## $version' section" }
    $section = @($changelog | Select-Object -Skip ($start + 1) | ForEach-Object -Begin { $go = $true } -Process {
        if ($_ -like '## *') { $go = $false }
        if ($go) { $_ }
    })
    $notes = ($section -join "`n").Trim()
    [IO.File]::WriteAllText((Join-Path $out 'notes.md'), $notes, (New-Object Text.UTF8Encoding $false))
    $latest = [ordered]@{
        version   = $version
        notes     = $notes
        pub_date  = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
        platforms = [ordered]@{
            'windows-x86_64' = [ordered]@{
                signature = (Get-Content "$($setup.FullName).sig" -Raw).Trim()
                url       = "https://github.com/GreatDanish1026/SessionScope/releases/download/v$version/$($setup.Name)"
            }
        }
    }
    [IO.File]::WriteAllText((Join-Path $out 'latest.json'), ($latest | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding $false))
    Write-Host "Release files: $($out.FullName)" -ForegroundColor Green
    return
}

Build-Overlay
Invoke-Step 'tauri build (debug)' { npx tauri build --debug --no-bundle }
Write-Host "Built: $PSScriptRoot\src-tauri\target\debug\sessionscope.exe" -ForegroundColor Green
