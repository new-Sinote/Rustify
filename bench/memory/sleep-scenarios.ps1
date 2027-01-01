<#
.SYNOPSIS
  Visible-idle sleep scenario: with sleep_after_sec=10 written temporarily
  to %LOCALAPPDATA%\Rustify\settings.txt (removed again afterwards), the
  paused foreground player should park at the 30 s hydrate mark and then
  sleep ~10 s later (controller hidden + suspended). A posted left-button
  down wakes it; snapshot after each step.
.PARAMETER ExePath
  Path to rustify.exe under test (installed build by default).
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File bench\memory\sleep-scenarios.ps1
  powershell -ExecutionPolicy Bypass -File bench\memory\sleep-scenarios.ps1 -ExePath .\app\target\release\rustify.exe
#>
param(
    [string]$ExePath = "$env:LOCALAPPDATA\Programs\Rustify\rustify.exe"
)

$ErrorActionPreference = 'Stop'
$measure = Join-Path $PSScriptRoot 'measure-tree.ps1'
if (-not (Test-Path $ExePath)) { throw "exe not found: $ExePath" }

Add-Type -Namespace U32 -Name W6 -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
'@

function Snap($label) {
    Write-Host "`n===== $label ====="
    & powershell -NoProfile -ExecutionPolicy Bypass -File $measure | Select-Object -Last 2
}

$settingsPath = "$env:LOCALAPPDATA\Rustify\settings.txt"
$hadSettings = Test-Path $settingsPath
$oldSettings = if ($hadSettings) { Get-Content $settingsPath -Raw } else { $null }
Set-Content -Path $settingsPath -Value "sleep_after_sec=10" -Encoding ascii
Write-Host "temporary settings written: sleep_after_sec=10 (restore at end)"

try {
    $p = Start-Process $ExePath -PassThru
    Write-Host "launched pid=$($p.Id) exe=$ExePath"
    Start-Sleep -Seconds 11
    $p.Refresh(); $hwnd = $p.MainWindowHandle
    Snap "foreground unparked t=11s"
    Start-Sleep -Seconds 24; Snap "t=35s (post hydrate park, pre-sleep)"
    Start-Sleep -Seconds 12; Snap "t=47s (should be sleeping)"
    Start-Sleep -Seconds 20; Snap "t=67s (still sleeping, no creep)"

    Write-Host "`n--- wake via posted WM_LBUTTONDOWN ---"
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    [U32.W6]::PostMessage($hwnd, 0x0201, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 3
    $sw.Stop()
    "wake-to-snapshot seconds={0:N1}" -f $sw.Elapsed.TotalSeconds
    Snap "after wake +3s"

    Write-Host "`n--- log tail ---"
    Get-Content "$env:LOCALAPPDATA\Rustify\rustify.log" -Tail 20
    taskkill /PID $p.Id /T /F 2>&1 | Select-Object -Last 2 | Out-String
}
finally {
    if ($hadSettings) {
        Set-Content -Path $settingsPath -Value $oldSettings -Encoding ascii -NoNewline
        Write-Host "settings.txt restored"
    } else {
        Remove-Item $settingsPath -ErrorAction SilentlyContinue
        Write-Host "settings.txt removed (did not exist before)"
    }
}
Write-Host "sleep scenario run complete"
