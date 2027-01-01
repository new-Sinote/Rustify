<#
.SYNOPSIS
  One-shot snapshot of the Rustify process tree memory.
  Prints per-process role, working set, private commit, PSS and totals.
  Methodology: PSS/private working set derived from PSAPI QueryWorkingSet
  page share counts (same technique as the repo's historical bench harness):
    shared page  -> PSS += pagesize / shareCount
    private page -> PSS += pagesize
  Private working set ~= total WS pages - shared pages.
.PARAMETER Json
  Emit JSON instead of a table.
.EXAMPLE
  powershell -File bench\memory\measure-tree.ps1
#>
param(
    [switch]$Json,
    [string]$ExePath = "$env:LOCALAPPDATA\Programs\Rustify\rustify.exe"
)

$ErrorActionPreference = 'Continue'
$pageSize = 4096

if (-not ([System.Management.Automation.PSTypeName]'MemProbe').Type) {
    Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class MemProbe {
    [DllImport("kernel32.dll", SetLastError=true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool CloseHandle(IntPtr h);
    [DllImport("psapi.dll", SetLastError=true)] static extern bool QueryWorkingSet(IntPtr p, IntPtr buf, uint size);
    public class R { public long Pages; public long SharedBytes; public long PssBytes; public string Error; }
    public static R Read(int pid, int pageSize) {
        var r = new R();
        IntPtr h = OpenProcess(0x0400 | 0x0010, false, pid);
        if (h == IntPtr.Zero) { r.Error = "open:" + Marshal.GetLastWin32Error(); return r; }
        IntPtr buf = IntPtr.Zero;
        try {
            uint size = 1 << 16; bool ok = false;
            for (int a = 0; a < 14; a++) {
                if (buf != IntPtr.Zero) Marshal.FreeHGlobal(buf);
                buf = Marshal.AllocHGlobal((int)size);
                ok = QueryWorkingSet(h, buf, size);
                if (ok) break;
                if (Marshal.GetLastWin32Error() != 24) { r.Error = "query:" + Marshal.GetLastWin32Error(); return r; }
                size *= 2;
                if (size > (1u << 28)) { r.Error = "too_large"; return r; }
            }
            if (!ok) { r.Error = "query_failed"; return r; }
            long entries = Marshal.ReadIntPtr(buf).ToInt64();
            long baseAddr = buf.ToInt64() + IntPtr.Size;
            long pss = 0, shared = 0;
            for (long i = 0; i < entries; i++) {
                long v = Marshal.ReadIntPtr(new IntPtr(baseAddr + i * IntPtr.Size)).ToInt64();
                long share = (v >> 5) & 0x7;
                bool isShared = ((v >> 8) & 0x1) != 0;
                if (share < 1) share = 1;
                if (isShared) { shared += pageSize; pss += pageSize / share; } else { pss += pageSize; }
            }
            r.Pages = entries; r.SharedBytes = shared; r.PssBytes = pss;
            return r;
        } finally { if (buf != IntPtr.Zero) Marshal.FreeHGlobal(buf); CloseHandle(h); }
    }
}
"@
}

$udf = "$env:LOCALAPPDATA\Rustify\WebView2\EBWebView"
$allWv = Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -match [regex]::Escape($udf) }
$hosts = Get-CimInstance Win32_Process -Filter "Name='rustify.exe'"

$rows = @()
function Add-Row($proc, $kind) {
    $p = Get-Process -Id $proc.ProcessId -ErrorAction SilentlyContinue
    if (-not $p) { return }
    $cmd = $proc.CommandLine
    $type = if ($kind -eq 'host') { 'HOST' } elseif ($cmd -match '--type=([\w-]+)') { $matches[1] } else { 'browser' }
    $cid = if ($cmd -match '--renderer-client-id=(\d+)') { $matches[1] } else { '-' }
    $sub = if ($cmd -match '--utility-sub-type=([\w.-]+)') { $matches[1] } else { '' }
    $ext = if ($cmd -match '--renderer-sub-type=extension') { ' EXT' } else { '' }
    $r = [MemProbe]::Read([int]$proc.ProcessId, $pageSize)
    $wsBytes = $p.WorkingSet64
    $shared = if ($r.Error) { 0 } else { $r.SharedBytes }
    $pss = if ($r.Error) { 0 } else { $r.PssBytes }
    $script:rows += [pscustomobject]@{
        Pid = [int]$proc.ProcessId; Kind = $kind; Type = $type + $ext; Sub = $sub; Cid = $cid
        WS_MB = [math]::Round($wsBytes/1MB, 1)
        PrivCommit_MB = [math]::Round($p.PrivateMemorySize64/1MB, 1)
        PSS_MB = [math]::Round($pss/1MB, 1)
        PrivWS_MB = [math]::Round(($wsBytes - $shared)/1MB, 1)
        Err = $r.Error
    }
}
foreach ($h in $hosts) { Add-Row $h 'host' }
foreach ($w in $allWv) { Add-Row $w 'wv2' }

$hostRows = @($rows | Where-Object Kind -eq 'host')
$wvRows = @($rows | Where-Object Kind -eq 'wv2')
$totals = [ordered]@{
    hostCount = $hostRows.Count
    wv2Count = $wvRows.Count
    totalCount = $rows.Count
    hostPSS_MB = [math]::Round(($hostRows | Measure-Object PSS_MB -Sum).Sum, 1)
    wv2PSS_MB = [math]::Round(($wvRows | Measure-Object PSS_MB -Sum).Sum, 1)
    totalPSS_MB = [math]::Round(($rows | Measure-Object PSS_MB -Sum).Sum, 1)
    totalPrivCommit_MB = [math]::Round(($rows | Measure-Object PrivCommit_MB -Sum).Sum, 1)
    totalPrivWS_MB = [math]::Round(($rows | Measure-Object PrivWS_MB -Sum).Sum, 1)
    totalWS_MB = [math]::Round(($rows | Measure-Object WS_MB -Sum).Sum, 1)
    unixtime = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
}

if ($Json) {
    @{ processes = $rows; totals = $totals } | ConvertTo-Json -Depth 4
} else {
    $rows | Format-Table Pid, Type, Sub, Cid, WS_MB, PrivCommit_MB, PSS_MB, PrivWS_MB -AutoSize | Out-String -Width 200
    "TOTALS hostPSS={0}MB wv2PSS={1}MB totalPSS={2}MB privCommit={3}MB privWS={4}MB WSsum={5}MB procs={6}(host {7} + wv2 {8})" -f $totals.hostPSS_MB, $totals.wv2PSS_MB, $totals.totalPSS_MB, $totals.totalPrivCommit_MB, $totals.totalPrivWS_MB, $totals.totalWS_MB, $totals.totalCount, $totals.hostCount, $totals.wv2Count
}
