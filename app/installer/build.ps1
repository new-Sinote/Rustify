param(
  [switch]$SkipBuild,
  [switch]$SkipUblockFetch,
  [string]$Makensis = ""
)

$ErrorActionPreference = "Stop"
$appDir = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$appDir = (Resolve-Path $appDir).Path
$distDir = Join-Path $appDir "dist"

if (-not $SkipUblockFetch) {
  & (Join-Path $appDir "installer\fetch-ublock.ps1")
}

if (-not $SkipBuild) {
  Push-Location $appDir
  try {
    # Cargo writes progress to stderr; Windows PowerShell 5.1 turns that into a
    # terminating error under ErrorActionPreference=Stop even on success.
    $ErrorActionPreference = "Continue"
    # --target is required: the app is MSVC-only (windows + webview2-com
    # static loader). uBOL is a default feature, so no --features flag.
    cargo build --release --target x86_64-pc-windows-msvc
    $buildExit = $LASTEXITCODE
    $ErrorActionPreference = "Stop"
    if ($buildExit -ne 0) { throw "cargo build failed with exit code $buildExit" }
  } finally {
    $ErrorActionPreference = "Stop"
    Pop-Location
  }
}

$exe = Join-Path $appDir "target\x86_64-pc-windows-msvc\release\rustify.exe"
if (-not (Test-Path $exe)) { throw "missing $exe (build with --target x86_64-pc-windows-msvc first)" }

# Branded wizard art: NSIS embeds BMP only, so rasterize the SVG sources
# (app/installer/welcome.svg via ChatGPT art; header.svg optional) to the
# exact MUI sizes with @resvg/resvg-js (npx, no global install). Cover-crop:
# scale to fill, center-crop overflow. Missing header.svg = default header.
$installerDir = Join-Path $appDir "installer"
$svgJobs = @(
  @{ Svg = "welcome.svg"; Bmp = "welcome.bmp"; W = 164; H = 314; Required = $true },
  @{ Svg = "header.svg";  Bmp = "header.bmp";  W = 150; H = 57;  Required = $false }
)
$needRaster = $svgJobs | Where-Object { (Test-Path (Join-Path $installerDir $_.Svg)) -and -not (Test-Path (Join-Path $installerDir $_.Bmp)) }
if ($needRaster) {
  $toolDir = Join-Path $env:TEMP "rustify-svgtool"
  if (-not (Test-Path (Join-Path $toolDir "node_modules\@resvg\resvg-js"))) {
    New-Item -ItemType Directory -Force $toolDir | Out-Null
    & npm --prefix $toolDir install @resvg/resvg-js 2>&1 | Out-String | Write-Host
    if ($LASTEXITCODE -ne 0) { throw "npm install @resvg/resvg-js failed" }
  }
  $rasterScript = Join-Path $toolDir "rasterize.mjs"
  @'
import fs from "node:fs";
import { Resvg } from "@resvg/resvg-js";
const [svgPath, outPng, tw, th] = process.argv.slice(2);
const svg = fs.readFileSync(svgPath, "utf8");
// Render at 4x target, then NSIS-side BMP is downscaled by PS below.
const scale = 4;
const r = new Resvg(svg, { fitTo: { mode: "width", value: Number(tw) * scale }, font: { loadSystemFonts: true, defaultFontFamily: "Segoe UI" } });
const png = r.render().asPng();
// Center-crop in JS via raw pixel buffer is complex; instead emit PNG and
// let the PS step crop/resize with System.Drawing (exact NSIS size).
fs.writeFileSync(outPng, png);
console.error(`rasterized ${svgPath} -> ${outPng} (${png.length} bytes)`);
'@ | Set-Content -Path $rasterScript -Encoding UTF8
  Add-Type -AssemblyName System.Drawing
  foreach ($job in $svgJobs) {
    $svgPath = Join-Path $installerDir $job.Svg
    if (-not (Test-Path $svgPath)) {
      if ($job.Required) { throw "missing $svgPath (welcome art required)" }
      continue
    }
    $bmpPath = Join-Path $installerDir $job.Bmp
    if (Test-Path $bmpPath) { continue }
    $tmpPng = Join-Path $installerDir ($job.Svg -replace '\.svg$', '.tmp.png')
    & node $rasterScript $svgPath $tmpPng $job.W $job.H
    if ($LASTEXITCODE -ne 0) { throw "SVG rasterize failed for $($job.Svg)" }
    $src = [System.Drawing.Image]::FromFile($tmpPng)
    $dst = New-Object System.Drawing.Bitmap $job.W, $job.H
    $g = [System.Drawing.Graphics]::FromImage($dst)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    # cover-crop: scale to fill target. Wide header art is left-aligned
    # (logo+wordmark live on the left; right side is empty decoration),
    # tall welcome art is center-cropped and vertically top-weighted.
    $scaleF = [Math]::Max($job.W / $src.Width, $job.H / $src.Height)
    $sw = [int]($job.W / $scaleF); $sh = [int]($job.H / $scaleF)
    if ($job.W -gt $job.H) { $sx = 0 } else { $sx = [int](($src.Width - $sw) / 2) }
    $sy = [int](($src.Height - $sh) / 2)
    if ($job.H -gt $job.W) { $sy = [int](($src.Height - $sh) * 0.35) }
    if ($sx -lt 0) { $sx = 0 }; if ($sy -lt 0) { $sy = 0 }
    $g.DrawImage($src, (New-Object System.Drawing.Rectangle 0, 0, $job.W, $job.H), (New-Object System.Drawing.Rectangle $sx, $sy, $sw, $sh), [System.Drawing.GraphicsUnit]::Pixel)
    $g.Dispose(); $src.Dispose()
    # NSIS MUI requires 24-bit BMPs (32-bit falls back to the default
    # wizard art). Re-encode via a fresh 24bppRgb bitmap.
    $bmp24 = New-Object System.Drawing.Bitmap $job.W, $job.H, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $g2 = [System.Drawing.Graphics]::FromImage($bmp24)
    $g2.DrawImage($dst, 0, 0)
    $g2.Dispose()
    $dst.Dispose()
    $bmp24.Save($bmpPath, [System.Drawing.Imaging.ImageFormat]::Bmp)
    $bmp24.Dispose()
    Remove-Item $tmpPng -Force -ErrorAction SilentlyContinue
    Write-Host "installer art: $($job.Svg) -> $($job.Bmp) ($($job.W)x$($job.H))"
  }
}

if (-not $Makensis) {
  $candidates = @(@(
    $env:MAKENSIS,
    "$env:LOCALAPPDATA\tauri\NSIS\makensis.exe",
    "C:\Program Files (x86)\NSIS\makensis.exe",
    "C:\Program Files\NSIS\makensis.exe"
  ) | Where-Object { $_ -and (Test-Path $_) })
  if ($candidates.Count -gt 0) {
    $Makensis = $candidates[0]
  } else {
    $cmd = Get-Command makensis -ErrorAction SilentlyContinue
    if ($cmd) { $Makensis = $cmd.Source }
  }
}
if (-not $Makensis -or -not (Test-Path $Makensis)) {
  throw "makensis.exe not found; pass -Makensis <path>"
}

New-Item -ItemType Directory -Force -Path $distDir | Out-Null
# Single source of truth for the release version: the NSIS APP_VERSION
# define (its OutFile name is built from the same value).
$nsiText = Get-Content (Join-Path $installerDir "rustify.nsi") -Raw
if ($nsiText -notmatch '!define APP_VERSION "([^"]+)"') { throw "APP_VERSION not found in rustify.nsi" }
$appVersion = $Matches[1]
$setup = Join-Path $distDir "Rustify-$appVersion-x64-setup.exe"
if (Test-Path $setup) { Remove-Item $setup -Force }

Push-Location $installerDir
try {
  # NSIS preprocessor: only define header art when header.bmp exists
  # (optional task-2 SVG). welcome.bmp is required and always rasterized.
  if (Test-Path (Join-Path $installerDir "header.bmp")) {
    & $Makensis /DHEADER_BMP=1 "rustify.nsi"
  } else {
    & $Makensis "rustify.nsi"
  }
  if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }
} finally {
  Pop-Location
}

$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLowerInvariant()
$name = Split-Path $setup -Leaf
Set-Content -Path (Join-Path $distDir "SHA256SUMS.txt") -Encoding ASCII -NoNewline -Value "$hash  $name`n"

$size = (Get-Item $setup).Length
"built={0} bytes={1} sha256={2}" -f $setup, $size, $hash
