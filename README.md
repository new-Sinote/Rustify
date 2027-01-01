<p align="center">
<img src="app/assets/icon-256.png" width="104" alt="Rustify app icon">{=html}
</p>
<h1 align="center">
Rustify
</h1>
<p align="center">
<strong>{=html}Your music. Your desktop. Less overhead.</strong>{=html}<br>{=html} The official Spotify Web Player in a focused, native Windows app --- built with Rust and WebView2.
</p>
<p align="center">
<a href="https://github.com/new-Sinote/Rustify/releases/latest">{=html} <img src="https://img.shields.io/github/v/release/new-Sinote/Rustify?style=flat-square&label=latest%20release&color=1ed760" alt="Latest release">{=html} </a>{=html} <a href="LICENSE">{=html} <img src="https://img.shields.io/badge/app%20license-MIT-blue?style=flat-square" alt="MIT license for Rustify application code">{=html} </a>{=html} <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0078D6?style=flat-square" alt="Windows 10 and 11">{=html} <img src="https://img.shields.io/badge/built%20with-Rust-orange?style=flat-square" alt="Built with Rust">{=html} <img src="https://img.shields.io/badge/Rustify%20telemetry-none-1ed760?style=flat-square" alt="No Rustify telemetry">{=html}
</p>
<p align="center">
<a href="https://github.com/new-Sinote/Rustify/releases/latest">{=html} <img src="https://img.shields.io/github/v/release/new-Sinote/Rustify?style=for-the-badge&label=Download%20for%20Windows&logo=windows&logoColor=white&color=1ed760" alt="Download the latest Rustify release">{=html} </a>{=html} <a href="https://www.scanrepo.dev/scan/github/new-Sinote/Rustify">{=html} <img src="https://img.shields.io/badge/Scan_with-ScanRepo-181717?style=for-the-badge&logo=github&logoColor=white" alt="Scan with ScanRepo">{=html} </a>{=html}
</p>
<p align="center">
<sub>{=html}Free to use · Open source · No Rustify app telemetry · Windows 10/11 x64</sub>{=html}
</p>
<!-- Upcoming major update banner -->
<p align="center">
<img src="https://img.shields.io/badge/STATUS-MAJOR%20UPDATE%20IN%20PROGRESS-1ed760?style=for-the-badge" alt="Major update in progress">{=html}
</p>
<p align="center">
<strong>{=html}Something big is coming to Rustify.</strong>{=html}<br>{=html} A major update is in the works. More details will be revealed soon.<br>{=html} <sub>{=html}New chapter. Same goal: your music, your desktop, less overhead.</sub>{=html}
</p>
<p align="center">
<a href="https://github.com/new-Sinote/Rustify/discussions">{=html}Follow development</a>{=html} · <a href="https://github.com/new-Sinote/Rustify/releases">{=html}Watch for releases</a>{=html}
</p>
What is Rustify?
Rustify is an independent Windows desktop application that brings the official Spotify Web Player into a focused native Windows window.
It keeps Spotify's familiar web experience while adding Windows features such as a system tray, persistent window placement, and media-session integration. The application shell is written in Rust and uses Microsoft's WebView2 runtime instead of bundling a separate Chromium browser.
Rustify also includes uBlock Origin Lite, the official content-blocking extension, enabled by default.
No Electron. No separate browser interface. No Rustify analytics or usage tracking. Just the Spotify Web Player in a small, purpose-built Windows app.
Rustify is an independent, unofficial project. It is not affiliated with, endorsed by, or supported by Spotify AB.
<p align="center">
<img src="docs/images/rustify-artist-page.jpg" width="100%" alt="Rustify showing Spotify Web Player home with the custom caption">{=html}
</p>
Why Rustify?
A focused desktop experience: Spotify runs in its own Windows app window, without a separate browser interface.
Native Windows integration: System tray controls, close-to-tray behavior, window persistence, and Windows media-session support.
Built-in content filtering: Official, unmodified uBlock Origin Lite is bundled and enabled by default.
Rust + WebView2: A native Rust host uses the WebView2 runtime already designed for Windows application embedding, rather than shipping a separate browser engine.
Privacy-conscious by design: Rustify itself adds no analytics, telemetry, proxying, credential extraction, or audio interception.
Open source: Rustify's application code is MIT-licensed; bundled third-party components retain their own licences.
Features
Area                                What you get
Spotify                             Official open.spotify.com Web Player
Accounts                            Spotify Free and Premium
Playback                            Spotify's own playback stack, Widevine DRM, and Spotify Connect
Content filtering                   Bundled uBlock Origin Lite with its default rulesets enabled
Window                              Native Windows window, custom caption on Spotify pages, native drag/double-click behavior, resize edges, and DWM shadow
Authentication and errors           Standard caption retained on login, OAuth, and error pages
System tray                         Show Rustify or quit from the tray menu
Close to tray                       Closing the window hides Rustify to the tray; playback can continue
Media controls                      Windows System Media Transport Controls (SMTC) integration
Single instance                     Prevents multiple application instances
Window state                        Remembers size, position, and maximized state
Installation                        Per-user installer; administrator privileges are not required
Performance and memory
Rustify is designed to keep its native host small and manage the WebView2 lifecycle deliberately. The web player itself still runs in WebView2 renderer processes, so the total application footprint is not the same as the memory used by rustify.exe alone.
The measurements below are from an installed Rustify v0.4.0 build on a Windows 11 x64 test machine, with Spotify signed in and uBlock Origin Lite loaded. They cover the full process tree: rustify.exe and its msedgewebview2.exe child processes.
State (v0.4.0)                          Processes   Private working set        PSS
Playing, foreground                             9              234.0 MB   285.5 MB Playing, hidden to tray (post-park)            10              277.4 MB   376.0 MB Paused, foreground (post-pause)                10              303.5 MB   409.4 MB
How to read these numbers
Private working set is memory actually resident in RAM that belongs only to Rustify's processes --- the real RAM footprint.
PSS (Proportional Set Size) apportions shared pages across the processes that use them, so it sits above private working set.
Task Manager sums each process's total working set and counts shared WebView2/Chromium pages once per process, inflating the total (expect roughly 350--400 MB there while playing). That sum is not used here; the figures above are per-process private measurements added across the tree.
<details>
<summary>
<strong>{=html}Benchmark details --- Private commit (PrivateUsage)</strong>{=html}
</summary>
<p>
Committed private memory (reserved, not resident RAM). Shown for reproducibility against the measurement harness (<code>{=html}bench/measure/tree-metrics.ps1</code>{=html}, <code>{=html}private_commit_mb</code>{=html}); <strong>{=html}do not read this as RAM usage</strong>{=html} --- the table above reports actual resident memory.
</p>
State (v0.4.0)                          Processes   Private commit
Playing, foreground                             9         505.6 MB Playing, hidden to tray (post-park)            10         518.6 MB Paused, foreground (post-pause)                10         544.9 MB
</details>
What the measurements show
The WebView2 renderer processes account for most of the footprint. The main renderer was measured at approximately 180--207 MB private working set; the rustify.exe host itself was approximately 2.1 MB.
Hiding Rustify while audio is playing does not immediately move the renderer to its lowest-memory state, because aggressively parking an active renderer can interrupt playback. The lifecycle policy parks when paused or when hidden and paused.
Measured CPU usage was approximately 2% of all cores while playing in the foreground (about 33% of one core, mostly the main renderer) and approximately 0.14% of all cores while hidden and playing.
These v0.4.0 figures are a Rustify baseline, not proof that Rustify uses less memory than Spotify Desktop. A fair comparison requires both applications to be measured on the same machine, under equivalent playback and background conditions, using the same process-tree accounting method.
Earlier v0.2.0 reports recorded a paused/hidden peak of 95.1 MB PSS and a 754.6 MB Spotify Desktop comparison. Those results came from a different tao/wry shell without uBlock Origin Lite, so they do not describe the current v0.4.0 implementation. They are retained as historical research only:
v0.2.0 Certification Report
Performance Research
Installation
Requirements
Windows 10 or Windows 11 (64-bit).
Microsoft Edge WebView2 Evergreen Runtime.
A Spotify account (Free or Premium).
Install Rustify
Open the latest GitHub release.
Download the x64 Windows installer from the release assets.
Run the installer and follow the setup steps. Administrator privileges are not required.
Launch Rustify and sign in with your Spotify account.
uBlock Origin Lite is bundled and loaded automatically; no separate extension installation is needed.
Windows SmartScreen
Rustify is currently unsigned, so Windows SmartScreen may show an unknown-publisher warning. You can compare the downloaded installer's SHA-256 hash with the checksum published alongside the release before running it.
Uninstall
Open Settings → Apps → Installed apps → Rustify and choose Uninstall. The uninstaller will ask whether you also want to remove your local application profile and settings.
Content filtering with uBlock Origin Lite
Rustify bundles uBlock Origin Lite (uBOL), the official, unmodified Chromium extension developed by Raymond Hill and contributors. It is included with the application and loaded automatically into its WebView2 environment. Its default filtering rulesets are enabled.
Important limitations
Rustify does not guarantee an entirely ad-free Spotify experience. Spotify audio advertisements may still play.
WebView2 does not expose uBOL's standard extension popup, dashboard, or per-site settings interface in Rustify.
The bundled extension does not update independently. Extension updates are delivered through Rustify releases.
Content filtering changes network-request behavior. Spotify's account and service policies still apply.
For implementation details, see uBlock Origin Lite integration research.
Third-party licence
uBlock Origin Lite is licensed under GPL-3.0. Its licence and source information are distributed with the installer. Rustify's original application code remains licensed under MIT. See Licensing for details.
How it works
Rustify is a native Rust application shell built directly on Win32 using the windows crate. It hosts Microsoft's WebView2 runtime through webview2-com, using a single UI thread and a blocking message loop.
flowchart TD
    A["Rustify · Rust application"] --> B["Native Win32 shell"]
    A --> C["WebView2 environment"]
    C --> D["Official Spotify Web Player"]
    C --> E["uBlock Origin Lite"]
    D --> F["Spotify playback and Widevine"]
    B --> G["System tray and Windows integration"]
    E --> H["Content filtering"]
Rustify hosts Spotify's official web player; it does not implement a separate playback engine. It does not proxy Spotify traffic, extract account credentials, intercept audio, or re-stream music.
Privacy and security
Rustify is designed to avoid collecting data of its own and to leave account authentication and playback within Spotify's official web player.
No Rustify telemetry: The application does not add analytics or usage tracking.
No credential extraction: Sign-in and authentication take place in Spotify's official web player.
No proxying: Rustify does not route Spotify traffic through an external proxy or Rustify-operated server.
No audio interception: Playback remains within Spotify's web player.
Local application profile: Rustify's own profile and settings are stored on your Windows device.
This does not mean Spotify collects no data. Spotify continues to process information associated with your account and use of its service under its own policies.
Repository security scan
You can view the repository's ScanRepo report. Third-party scan results are automated signals, not a security certification or a substitute for reviewing the source code and release artifacts yourself.
Frequently asked questions
<details>
<summary>
<strong>{=html}Is Rustify an official Spotify application?</strong>{=html}
</summary>
<p>
No. Rustify is an independent, unofficial application. It is not affiliated with, endorsed by, or supported by Spotify AB.
</p>
</details>
<details>
<summary>
<strong>{=html}Does Rustify support Spotify Free?</strong>{=html}
</summary>
<p>
Yes. Rustify uses the official Spotify Web Player and supports both Free and Premium accounts.
</p>
</details>
<details>
<summary>
<strong>{=html}Does Rustify block every Spotify advertisement?</strong>{=html}
</summary>
<p>
No. Rustify includes uBlock Origin Lite with its default rulesets enabled, but it does not guarantee that every advertisement will be blocked. Spotify audio advertisements may still play.
</p>
</details>
<details>
<summary>
<strong>{=html}Can I configure uBlock Origin Lite inside Rustify?</strong>{=html}
</summary>
<p>
Not currently. WebView2 does not expose uBOL's standard popup, dashboard, or per-site settings interface in Rustify.
</p>
</details>
<details>
<summary>
<strong>{=html}Does Rustify collect my data?</strong>{=html}
</summary>
<p>
Rustify itself does not implement telemetry, analytics, or usage tracking. Spotify still processes information associated with your account and use of its service.
</p>
</details>
<details>
<summary>
<strong>{=html}Does Rustify update automatically?</strong>{=html}
</summary>
<p>
No. Updates are currently distributed manually through <a href="https://github.com/new-Sinote/Rustify/releases">{=html}GitHub Releases</a>{=html}.
</p>
</details>
<details>
<summary>
<strong>{=html}Is Rustify available on macOS or Linux?</strong>{=html}
</summary>
<p>
No. Rustify currently targets Windows 10 and Windows 11 (x64).
</p>
</details>
<details>
<summary>
<strong>{=html}Can I use Spicetify with Rustify?</strong>{=html}
</summary>
<p>
No. Spicetify modifies the installed Spotify desktop application, while Rustify hosts the Spotify Web Player.
</p>
</details>
Building from source
Prerequisites
Rust toolchain with the x86_64-pc-windows-msvc target.
Visual Studio Build Tools with the C++ build tools and Windows SDK 10.0.26100 or newer.
Microsoft Edge WebView2 Evergreen Runtime.
NSIS 3 or later (for installer generation).
Build the application and benchmark configuration
From the repository root, run:
cd app
cargo build --release --target x86_64-pc-windows-msvc
cargo build --features bench --target x86_64-pc-windows-msvc
cd ..
The uBlock Origin Lite feature is enabled by default. Its pinned extension payload is loaded from the extensions\ublock directory alongside the executable; there is no CLI or environment override for a custom extension path.
The bench feature exposes a local CDP port and a --url flag for the soak harness in debug builds only. Release builds do not expose CDP or DevTools.
Build the installer
From the repository root, run:
.\app\installer\build.ps1
The installer script downloads and verifies the pinned uBlock Origin Lite payload, builds the application for x86_64-pc-windows-msvc, and generates the Windows installer and SHA-256 checksums.
For additional development information, see CONTRIBUTING.md.
Repository structure
<details>
<summary>
<strong>{=html}Show repository layout</strong>{=html}
</summary>
  Rustify/
  ├── app/
  │   ├── src/
  │   │   ├── main.rs
  │   │   ├── app.rs
  │   │   ├── window.rs
  │   │   ├── webview.rs
  │   │   ├── tray.rs
  │   │   ├── platform.rs
  │   │   ├── config.rs
  │   │   ├── memory.rs
  │   │   ├── extensions.rs
  │   │   └── logging.rs
  │   ├── installer/
  │   └── assets/
  ├── bench/
  │   ├── wryhost/
  │   ├── tauri-shell/
  │   ├── measure/
  │   └── results/
  ├── docs/
  │   ├── CERTIFICATION_0.2.0.md
  │   ├── PERFORMANCE_RESEARCH.md
  │   ├── UBOL_INTEGRATION_RESEARCH.md
  │   └── releases/
  ├── spike/
  ├── LICENSE
  ├── CONTRIBUTING.md
  └── README.md
</details>
Contributing
Bug reports, suggestions, and contributions are welcome. Before submitting a change, please read CONTRIBUTING.md.
Rustify aims to remain focused, lightweight, transparent, privacy-conscious, and open source.
Licensing
Rustify application code: MIT License.
Bundled uBlock Origin Lite: GPL-3.0. Its original licence and source information are included with the distribution.
The MIT licence applies to Rustify's original application code; it does not replace the licences of bundled third-party components.
Special thanks
<p align="center">
<a href="https://github.com/mreclick">{=html}<img src="docs/images/contributors/mreclick.png" width="80" alt="mreclick avatar">{=html}</a>{=html}    <a href="https://github.com/Rifky-AmongUs">{=html}<img src="docs/images/contributors/Rifky-AmongUs.png" width="80" alt="Rifky-AmongUs avatar">{=html}</a>{=html}
</p>
<p align="center">
<strong>{=html}Huge thanks to <a href="https://github.com/mreclick">{=html}@mreclick</a>{=html} and <a href="https://github.com/Rifky-AmongUs">{=html}@Rifky-AmongUs</a>{=html} ---</strong>{=html}<br>{=html} creators of <a href="https://github.com/mreclick/Rustify-Reworked">{=html}Rustify-Reworked</a>{=html} and <a href="https://github.com/Rifky-AmongUs/Rustify-Hardened">{=html}Rustify-Hardened</a>{=html}.<br>{=html} Their work really motivated this project. The rewrite, hardening, and polish in v0.4.0 stand on their shoulders. Thank you both!
</p>
<p align="center">
<strong>{=html}Built with Rust. Made for Windows. Powered by Spotify.</strong>{=html}
</p>
<p align="center">
<a href="https://github.com/new-Sinote/Rustify">{=html}Repository</a>{=html} · <a href="https://github.com/new-Sinote/Rustify/releases">{=html}Releases</a>{=html} · <a href="https://github.com/new-Sinote/Rustify/issues">{=html}Issues</a>{=html} · <a href="https://www.scanrepo.dev/scan/github/new-Sinote/Rustify">{=html}Security scan</a>{=html}
</p>
