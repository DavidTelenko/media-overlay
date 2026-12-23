[CmdletBinding()]
param(
    [switch]$NoDaemon
)

$ErrorActionPreference = "Stop"

$RepoDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\media-ctl"
$TargetExe = Join-Path $RepoDir "target\release\media-ctl.exe"
$DestExe = Join-Path $InstallDir "media-ctl.exe"

# Locate fxc.exe for gpui's release HLSL shader precompilation, or fall back to runtime shader compilation.
$FxcPath = $null
if (-not [string]::IsNullOrWhiteSpace($env:GPUI_FXC_PATH) -and (Test-Path $env:GPUI_FXC_PATH)) {
    $FxcPath = $env:GPUI_FXC_PATH
} else {
    $FxcCmd = Get-Command "fxc.exe" -ErrorAction SilentlyContinue
    if ($FxcCmd) {
        $FxcPath = $FxcCmd.Source
    } else {
        $KitFxc = Get-ChildItem -Path "C:\Program Files (x86)\Windows Kits\10\bin\*\x64\fxc.exe" -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($KitFxc) {
            $FxcPath = $KitFxc.FullName
            $env:GPUI_FXC_PATH = $FxcPath
        }
    }
}

$PrevDebugAssertions = $env:CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS
if (-not $FxcPath) {
    Write-Host "==> fxc.exe (Windows SDK) not found; enabling runtime HLSL shader compilation for release build."
    $env:CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS = "true"
}

Write-Host "==> Building media-ctl (release, overlay + volume)..."
Push-Location $RepoDir
try {
    cargo build -p media-ctl --release --no-default-features --features overlay,volume
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    $env:CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS = $PrevDebugAssertions
    Pop-Location
}

Get-Process -Name "media-ctl" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 250

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
Copy-Item -Path $TargetExe -Destination $DestExe -Force
Write-Host "==> Installed binary to $DestExe"

# Ensure install directory is on the user's PATH.
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathEntries = @()
if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
    $PathEntries = $UserPath -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
}
if ($PathEntries -notcontains $InstallDir) {
    $NewPath = ($PathEntries + $InstallDir) -join ';'
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
    Write-Host "==> Added $InstallDir to user PATH (open a new shell to pick it up)"
}

if ($NoDaemon) {
    & $DestExe setup --no-daemon
} else {
    & $DestExe setup
}
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "==> media-ctl installation complete."
