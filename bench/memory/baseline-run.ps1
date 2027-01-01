<#
.SYNOPSIS
  Repeatable Rustify memory baseline timeline.
  Launches the given exe, snapshots the process tree at fixed marks,
  exercises minimize and hide-to-tray via posted window messages,
  then terminates the tree. Requires no interaction with the Spotify
  account beyond what the profile already holds (page loads paused).
.PARAMETER ExePath
  Path to rustify.exe (installed build by default).
.PARAMETER LongIdleSeconds
  Extra idle wait before the long-session snapshot (default 120).
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File bench\memory\baseline-run.ps1
  powershell -ExecutionPolicy Bypass -File bench\memory\baseline-run.ps1 -ExePath .\app\target\release\rustify.exe
#>
param(
    [string]$ExePath = "$env:LOCALAPPDATA\Programs\Rustify\rustify.exe",
    [int]$LongIdleSeconds = 120
)

$ErrorActionPreference = 'Stop'
$measure = Join-Path $PSScriptRoot 'measure-tree.ps1'
if (-not (Test-Path $measure)) { throw "measure-tree.ps1 not found next to this script" }
if (-not (Test-Path $ExePath)) { throw "exe not found: $ExePath" }

Add-Type -Namespace U32 -Name Win -MemberDefinition '[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);' -ErrorAction SilentlyContinue

function Snap($label) {
    Write-Host "`n===== $label ====="
    & powershell -NoProfile -ExecutionPolicy Bypass -File $measure
    try { Get-Content "$env:LOCALAPPDATA\Rustify\rustify.log" -Tail 3 } catch {}
}

$sw = [System.Diagnostics.Stopwatch]::StartNew()
$p = Start-Process $ExePath -PassThru
Write-Host "launched pid=$($p.Id) exe=$ExePath"
Start-Sleep -Seconds 2;  Snap "t=2s startup"
Start-Sleep -Seconds 3;  Snap "t=5s"
Start-Sleep -Seconds 5;  Snap "t=10s page loaded"
Start-Sleep -Seconds 10; Snap "t=20s"
Start-Sleep -Seconds 15; Snap "t=35s post-hydrate park (30s policy)"
Start-Sleep -Seconds 30; Snap "t=65s idle foreground"
$p.Refresh(); $hwnd = $p.MainWindowHandle
Write-Host "`n--- minimize window ---"
[U32.Win]::PostMessage($hwnd, 0x0112, [IntPtr]0xF020, [IntPtr]::Zero) | Out-Null
Start-Sleep -Seconds 5;  Snap "minimized +5s"
Write-Host "`n--- restore via SC_RESTORE ---"
[U32.Win]::PostMessage($hwnd, 0x0112, [IntPtr]0xF120, [IntPtr]::Zero) | Out-Null
Start-Sleep -Seconds 5;  Snap "restored +5s"
Write-Host "`n--- hide to tray via WM_CLOSE ---"
[U32.Win]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
Start-Sleep -Seconds 5;  Snap "hidden-to-tray +5s"
Start-Sleep -Seconds 25; Snap "hidden-to-tray +30s"
Write-Host "`n--- long idle wait ${LongIdleSeconds}s (hidden) ---"
Start-Sleep -Seconds $LongIdleSeconds
Snap "hidden long idle done"
Write-Host ("total elapsed: {0:N1}s" -f $sw.Elapsed.TotalSeconds)
taskkill /PID $p.Id /T /F 2>&1 | Select-Object -Last 2 | Out-String
Write-Host "baseline run complete"
