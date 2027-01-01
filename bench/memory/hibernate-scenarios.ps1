<#
.SYNOPSIS
  Hibernate scenario driver: pause-idle -> hide -> auto-hibernate (via a
  temporary hibernate_after_sec=8 in %LOCALAPPDATA%\Rustify\settings.txt,
  removed again afterwards) -> memory snapshot -> show (second instance)
  with resume timing -> hide again -> quit while hibernated (posted
  Rustify.QuitInstance message). The window flow is driven by posted
  window messages; the tray "Unload player" click is NOT automated.
.PARAMETER ExePath
  Path to rustify.exe under test (installed build by default).
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File bench\memory\hibernate-scenarios.ps1
  powershell -ExecutionPolicy Bypass -File bench\memory\hibernate-scenarios.ps1 -ExePath .\app\target\release\rustify.exe
#>
param(
    [string]$ExePath = "$env:LOCALAPPDATA\Programs\Rustify\rustify.exe"
)

$ErrorActionPreference = 'Stop'
$measure = Join-Path $PSScriptRoot 'measure-tree.ps1'
if (-not (Test-Path $ExePath)) { throw "exe not found: $ExePath" }

Add-Type -Namespace U32 -Name W5 -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern uint RegisterWindowMessage(string name);
[DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string cls, string title);
'@

function Snap($label) {
    Write-Host "`n===== $label ====="
    & powershell -NoProfile -ExecutionPolicy Bypass -File $measure | Select-Object -Last 2
}

$settingsPath = "$env:LOCALAPPDATA\Rustify\settings.txt"
$hadSettings = Test-Path $settingsPath
$oldSettings = if ($hadSettings) { Get-Content $settingsPath -Raw } else { $null }
Set-Content -Path $settingsPath -Value "hibernate_after_sec=8" -Encoding ascii
Write-Host "temporary settings written: hibernate_after_sec=8 (restore at end)"

try {
    $p = Start-Process $ExePath -PassThru
    Write-Host "launched pid=$($p.Id) exe=$ExePath"
    Start-Sleep -Seconds 11
    $p.Refresh(); $hwnd = $p.MainWindowHandle
    Snap "foreground unparked t=11s"

    Write-Host "`n--- hide to tray (WM_CLOSE) ---"
    [U32.W5]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 3;  Snap "hidden+3s (suspended, pre-hibernate)"
    Start-Sleep -Seconds 10; Snap "hidden+13s (auto-hibernate should have fired)"

    Write-Host "`n--- show via second instance (rebuild) ---"
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    Start-Process $ExePath | Out-Null
    $painted = $false
    for ($i = 0; $i -lt 30; $i++) {
        Start-Sleep -Seconds 1
        $log = Get-Content "$env:LOCALAPPDATA\Rustify\rustify.log" -Tail 30
        if ($log -match 'page_load=finished') { $painted = $true; break }
    }
    $sw.Stop()
    "resume-to-page-load seconds={0:N1} painted={1}" -f $sw.Elapsed.TotalSeconds, $painted
    Snap "after show (rebuilt)"

    Write-Host "`n--- hide again, then quit while hibernated ---"
    [U32.W5]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    Start-Sleep -Seconds 12
    Snap "hidden again +12s (hibernated)"
    $quitMsg = [U32.W5]::RegisterWindowMessage("Rustify.QuitInstance")
    "quit message id=$quitMsg"
    [U32.W5]::PostMessage($hwnd, $quitMsg, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    $exited = $p.WaitForExit(15000)
    "process exited within 15s: $exited"
    if (-not $exited) { taskkill /PID $p.Id /T /F 2>&1 | Out-String }

    Write-Host "`n--- log tail ---"
    Get-Content "$env:LOCALAPPDATA\Rustify\rustify.log" -Tail 30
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
Write-Host "hibernate scenario run complete"
