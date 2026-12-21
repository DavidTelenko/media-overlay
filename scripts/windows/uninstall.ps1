[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"

$InstallDir = Join-Path $env:LOCALAPPDATA "Programs\media-ctl"
$StateDir = Join-Path $env:LOCALAPPDATA "media-ctl"
$RunKeyPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$RunValueName = "media-ctl"

Write-Host "==> Stopping media-ctl processes..."
Get-Process -Name "media-ctl" -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 250

if (Test-Path $RunKeyPath) {
    $Props = Get-ItemProperty -Path $RunKeyPath -ErrorAction SilentlyContinue
    if ($null -ne $Props.$RunValueName) {
        Remove-ItemProperty -Path $RunKeyPath -Name $RunValueName -ErrorAction SilentlyContinue
        Write-Host "==> Removed user logon startup entry $RunValueName"
    }
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not [string]::IsNullOrWhiteSpace($UserPath)) {
    $Filtered = ($UserPath -split ';' | Where-Object {
        -not [string]::IsNullOrWhiteSpace($_) -and ($_ -ne $InstallDir)
    }) -join ';'
    if ($Filtered -ne $UserPath) {
        [Environment]::SetEnvironmentVariable("Path", $Filtered, "User")
        Write-Host "==> Removed $InstallDir from user PATH"
    }
}

$AddrFile = Join-Path $StateDir "daemon.addr"
if (Test-Path $AddrFile) {
    Remove-Item -Path $AddrFile -Force -ErrorAction SilentlyContinue
}

if (Test-Path $InstallDir) {
    Remove-Item -Path $InstallDir -Recurse -Force
    Write-Host "==> Removed $InstallDir"
}

Write-Host "==> media-ctl completely uninstalled."
