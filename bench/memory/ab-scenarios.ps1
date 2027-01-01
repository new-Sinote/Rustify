<#
.SYNOPSIS
  Scenario A/B driver for lifecycle changes: foreground -> minimize ->
  restore -> hide-to-tray -> show (via second-instance restore message).
  Snapshots the tree with measure-tree.ps1 at each step. Usage-identical
  before/after a build change; compare the TOTALS lines per step.
.PARAMETER ExePath
  Path to rustify.exe under test (installed build by default).
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File bench\memory\ab-scenarios.ps1
  powershell -ExecutionPolicy Bypass -File bench\memory\ab-scenarios.ps1 -ExePath .\app\target\release\rustify.exe
#>
param(
    [string]$ExePath = "$env:LOCALAPPDATA\Programs\Rustify\rustify.exe"
)

$ErrorActionPreference = 'Stop'
$measure = Join-Path $PSScriptRoot 'measure-tree.ps1'
if (-not (Test-Path $ExePath)) { throw "exe not found: $ExePath" }

Add-Type -Namespace U32 -Name W3 -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);' -ErrorAction SilentlyContinue

function Snap($label) {
    Write-Host "`n===== $label ====="
    & powershell -NoProfile -ExecutionPolicy Bypass -File $measure | Select-Object -Last 2
}

$p = Start-Process $ExePath -PassThru
Write-Host "launched pid=$($p.Id) exe=$ExePath"
Start-Sleep -Seconds 11
$p.Refresh(); $hwnd = $p.MainWindowHandle
Snap "foreground unparked t=11s"

Write-Host "`n--- minimize ---"
[U32.W3]::PostMessage($hwnd, 0x0112, [IntPtr]0xF020, [IntPtr]::Zero) | Out-Null
Start-Sleep -Seconds 5;  Snap "minimized +5s"
Start-Sleep -Seconds 10; Snap "minimized +15s"

Write-Host "`n--- restore from minimize (SC_RESTORE) ---"
[U32.W3]::PostMessage($hwnd, 0x0112, [IntPtr]0xF120, [IntPtr]::Zero) | Out-Null
Start-Sleep -Seconds 5;  Snap "restored +5s"

Write-Host "`n--- hide to tray (WM_CLOSE) ---"
[U32.W3]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
Start-Sleep -Seconds 5;  Snap "hidden-to-tray +5s"
Start-Sleep -Seconds 10; Snap "hidden-to-tray +15s"

Write-Host "`n--- show via second instance (restore message) ---"
Start-Process $ExePath | Out-Null
Start-Sleep -Seconds 5;  Snap "shown again +5s"

Write-Host "`n--- log tail ---"
Get-Content "$env:LOCALAPPDATA\Rustify\rustify.log" -Tail 14
taskkill /PID $p.Id /T /F 2>&1 | Select-Object -Last 2 | Out-String
Write-Host "scenario run complete"
