[CmdletBinding()]
param(
    [switch]$RestartDaemon
)

$ErrorActionPreference = "Stop"

$RepoDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$DevBinDir = Join-Path $env:LOCALAPPDATA "Programs\media-ctl"
$TargetExe = Join-Path $RepoDir "target\fast-dev\media-ctl.exe"
$DestExe = Join-Path $DevBinDir "media-ctl.exe"

Write-Host "==> Building media-ctl (fast-dev, without 'volume' feature)..."
Push-Location $RepoDir
try {
    cargo build -p media-ctl --profile fast-dev --no-default-features --features overlay
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

$Existing = Get-Process -Name "media-ctl" -ErrorAction SilentlyContinue
if ($Existing) {
    Write-Host "==> Stopping running media-ctl daemon before updating binary..."
    $Existing | Stop-Process -Force
    Start-Sleep -Milliseconds 250
}

New-Item -ItemType Directory -Force -Path $DevBinDir | Out-Null
Copy-Item -Path $TargetExe -Destination $DestExe -Force
Write-Host "==> Installed dev binary to $DestExe"

if ($RestartDaemon -or $Existing) {
    Write-Host "==> Starting media-ctl daemon in user session..."
    Start-Process -FilePath $DestExe -ArgumentList "daemon" -WindowStyle Hidden
}
