<p align="center">
  <img src="app/assets/icon-256.png" width="104" alt="Rustify app icon">
</p>

<h1 align="center">Rustify</h1>

<p align="center">
  <strong>Your music. Your desktop. Less overhead.</strong><br>
  The official Spotify Web Player in a focused, native Windows app — built with Rust and WebView2.
</p>

<p align="center">
  <a href="https://github.com/new-Sinote/Rustify/releases/latest">
    <img src="https://img.shields.io/github/v/release/new-Sinote/Rustify?style=flat-square&label=latest%20release&color=1ed760" alt="Latest release">
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/app%20license-MIT-blue?style=flat-square" alt="MIT license for Rustify application code">
  </a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0078D6?style=flat-square" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/built%20with-Rust-orange?style=flat-square" alt="Built with Rust">
  <img src="https://img.shields.io/badge/Rustify%20telemetry-none-1ed760?style=flat-square" alt="No Rustify telemetry">
</p>

<p align="center">
  <a href="https://github.com/new-Sinote/Rustify/releases/latest">
    <img src="https://img.shields.io/github/v/release/new-Sinote/Rustify?style=for-the-badge&label=Download%20for%20Windows&logo=windows&logoColor=white&color=1ed760" alt="Download the latest Rustify release">
  </a>
  <a href="https://www.scanrepo.dev/scan/github/new-Sinote/Rustify">
    <img src="https://img.shields.io/badge/Scan_with-ScanRepo-181717?style=for-the-badge&logo=github&logoColor=white" alt="Scan with ScanRepo">
  </a>
</p>

<p align="center">
  <sub>Free to use · Open source · No Rustify app telemetry · Windows 10/11 x64</sub>
</p>

---

## What is Rustify?

Rustify is an independent Windows desktop application that brings the **official Spotify Web Player** into a focused native Windows window.

It keeps Spotify's familiar web experience while adding Windows features such as a system tray, persistent window placement, and media-session integration. The application shell is written in Rust and uses Microsoft's WebView2 runtime instead of bundling a separate Chromium browser.

Rustify also includes **uBlock Origin Lite**, the official content-blocking extension, enabled by default.

**No Electron. No separate browser interface. No Rustify analytics or usage tracking.** Just the Spotify Web Player in a small, purpose-built Windows app.

> Rustify is an independent, unofficial project. It is not affiliated with, endorsed by, or supported by Spotify AB.

<p align="center">
  <img src="docs/images/rustify-artist-page.jpg" width="100%" alt="Rustify showing Spotify Web Player home with the custom caption">
</p>



## Why Rustify?

- **A focused desktop experience:** Spotify runs in its own Windows app window, without a separate browser interface.
- **Native Windows integration:** System tray controls, close-to-tray behavior, window persistence, and Windows media-session support.
- **Built-in content filtering:** Official, unmodified uBlock Origin Lite is bundled and enabled by default.
- **Rust + WebView2:** A native Rust host uses the WebView2 runtime already designed for Windows application embedding, rather than shipping a separate browser engine.
- **Privacy-conscious by design:** Rustify itself adds no analytics, telemetry, proxying, credential extraction, or audio interception.
- **Open source:** Rustify's application code is MIT-licensed; bundled third-party components retain their own licences.

## Features

| Area | What you get |
|---|---|
| Spotify | Official `open.spotify.com` Web Player |
| Accounts | Spotify Free and Premium |
| Playback | Spotify's own playback stack, Widevine DRM, and Spotify Connect |
| Content filtering | Bundled uBlock Origin Lite with its default rulesets enabled |
| Window | Native Windows window, custom caption on Spotify pages, native drag/double-click behavior, resize edges, and DWM shadow |
| Authentication and errors | Standard caption retained on login, OAuth, and error pages |
| System tray | Show Rustify, unload the player, or quit from the tray menu |
| Close to tray | Closing the window hides Rustify to the tray; playback can continue |
| Media controls | Windows System Media Transport Controls (SMTC) integration |
| Single instance | Prevents multiple application instances |
| Window state | Remembers size, position, and maximized state |
| Installation | Per-user installer; administrator privileges are not required |

## Performance and memory

Rustify is designed to keep its native host small and manage the WebView2 lifecycle deliberately. The web player itself still runs in WebView2 renderer processes, so the **total application footprint is not the same as the memory used by `rustify.exe` alone**.

The measurements below are from an installed **Rustify v0.4.0** build on a Windows 11 x64 test machine, with Spotify signed in and uBlock Origin Lite loaded. They cover the full process tree: `rustify.exe` and its `msedgewebview2.exe` child processes.

| State (v0.4.0) | Processes | Private working set | PSS |
|---|---:|---:|---:|
| Playing, foreground | 9 | 234.0 MB | 285.5 MB |
| Playing, hidden to tray (post-park) | 10 | 277.4 MB | 376.0 MB |
| Paused, foreground (post-pause) | 10 | 303.5 MB | 409.4 MB |

### How to read these numbers

- **Private working set** is memory actually resident in RAM that belongs only to Rustify's processes — the real RAM footprint.
- **PSS** (Proportional Set Size) apportions shared pages across the processes that use them, so it sits above private working set.
- Task Manager sums each process's total working set and counts shared WebView2/Chromium pages once per process, inflating the total (expect roughly 350–400 MB there while playing). That sum is not used here; the figures above are per-process private measurements added across the tree.

<details>
  <summary><strong>Benchmark details — Private commit (PrivateUsage)</strong></summary>
  <p>Committed private memory (reserved, not resident RAM). Shown for reproducibility against the measurement harness (<code>bench/measure/tree-metrics.ps1</code>, <code>private_commit_mb</code>); <strong>do not read this as RAM usage</strong> — the table above reports actual resident memory.</p>

  | State (v0.4.0) | Processes | Private commit |
  |---|---:|---:|
  | Playing, foreground | 9 | 505.6 MB |
  | Playing, hidden to tray (post-park) | 10 | 518.6 MB |
  | Paused, foreground (post-pause) | 10 | 544.9 MB |
</details>

### What the measurements show

- The WebView2 renderer processes account for most of the footprint. The main renderer was measured at approximately 180–207 MB private working set; the `rustify.exe` host itself was approximately 2.1 MB.
- Hiding Rustify while audio is playing does not immediately move the renderer to its lowest-memory state, because aggressively parking an active renderer can interrupt playback. The lifecycle policy parks when paused or when hidden and paused.
- Measured CPU usage was approximately 2% of all cores while playing in the foreground (about 33% of one core, mostly the main renderer) and approximately 0.14% of all cores while hidden and playing.

**v0.4.1 memory improvements:** On top of the v0.4.0 baseline above, v0.4.1 suspends the WebView2 player when it is paused and hidden in the tray (measured ~15 MB PSS for the whole tree, versus ~150 MB PSS for the old low-memory park), treats minimizing like hiding, and never parks or suspends the player while audio is playing — hiding to tray mid-track now leaves playback untouched. Two further savings are opt-in via `settings.txt` next to `window.txt` (both default to `0` = off): `hibernate_after_sec` fully closes the player after that many idle hidden seconds (tray → **Unload player** does the same on demand; the session/profile is kept and the player rebuilds on show, ~1 s on the test machine), and `sleep_after_sec` suspends a paused foreground player after that much input idle (any click or key wakes it instantly). Full before/after numbers, methods, and caveats are in [docs/RAM_REDUCTION.md](docs/RAM_REDUCTION.md).

**These v0.4.0 figures are a Rustify baseline, not proof that Rustify uses less memory than Spotify Desktop.** A fair comparison requires both applications to be measured on the same machine, under equivalent playback and background conditions, using the same process-tree accounting method.

Earlier **v0.2.0** reports recorded a paused/hidden peak of 95.1 MB PSS and a 754.6 MB Spotify Desktop comparison. Those results came from a different `tao`/`wry` shell without uBlock Origin Lite, so they do **not** describe the current v0.4.0 implementation. They are retained as historical research only:

- [v0.2.0 Certification Report](docs/CERTIFICATION_0.2.0.md)
- [Performance Research](docs/PERFORMANCE_RESEARCH.md)

## Installation

### Requirements

- Windows 10 or Windows 11 (64-bit).
- Microsoft Edge WebView2 Evergreen Runtime.
- A Spotify account (Free or Premium).

### Install Rustify

1. Open the [latest GitHub release](https://github.com/new-Sinote/Rustify/releases/latest).
2. Download the **x64 Windows installer** from the release assets.
3. Run the installer and follow the setup steps. Administrator privileges are not required.
4. Launch Rustify and sign in with your Spotify account.

uBlock Origin Lite is bundled and loaded automatically; no separate extension installation is needed.

### Windows SmartScreen

Rustify is currently unsigned, so Windows SmartScreen may show an unknown-publisher warning. You can compare the downloaded installer's SHA-256 hash with the checksum published alongside the release before running it.

### Uninstall

Open **Settings → Apps → Installed apps → Rustify** and choose Uninstall. The uninstaller will ask whether you also want to remove your local application profile and settings.

## Content filtering with uBlock Origin Lite

Rustify bundles **uBlock Origin Lite (uBOL)**, the official, unmodified Chromium extension developed by Raymond Hill and contributors. It is included with the application and loaded automatically into its WebView2 environment. Its default filtering rulesets are enabled.

### Important limitations

- Rustify does not guarantee an entirely ad-free Spotify experience. Spotify audio advertisements may still play.
- WebView2 does not expose uBOL's standard extension popup, dashboard, or per-site settings interface in Rustify.
- The bundled extension does not update independently. Extension updates are delivered through Rustify releases.
- Content filtering changes network-request behavior. Spotify's account and service policies still apply.

For implementation details, see [uBlock Origin Lite integration research](docs/UBOL_INTEGRATION_RESEARCH.md).

### Third-party licence

uBlock Origin Lite is licensed under **GPL-3.0**. Its licence and source information are distributed with the installer. Rustify's original application code remains licensed under **MIT**. See [Licensing](#licensing) for details.

## How it works

Rustify is a native Rust application shell built directly on Win32 using the `windows` crate. It hosts Microsoft's WebView2 runtime through `webview2-com`, using a single UI thread and a blocking message loop.

```mermaid
flowchart TD
    A["Rustify · Rust application"] --> B["Native Win32 shell"]
    A --> C["WebView2 environment"]
    C --> D["Official Spotify Web Player"]
    C --> E["uBlock Origin Lite"]
    D --> F["Spotify playback and Widevine"]
    B --> G["System tray and Windows integration"]
    E --> H["Content filtering"]
```

Rustify hosts Spotify's official web player; it does not implement a separate playback engine. It does not proxy Spotify traffic, extract account credentials, intercept audio, or re-stream music.

## Privacy and security

Rustify is designed to avoid collecting data of its own and to leave account authentication and playback within Spotify's official web player.

- **No Rustify telemetry:** The application does not add analytics or usage tracking.
- **No credential extraction:** Sign-in and authentication take place in Spotify's official web player.
- **No proxying:** Rustify does not route Spotify traffic through an external proxy or Rustify-operated server.
- **No audio interception:** Playback remains within Spotify's web player.
- **Local application profile:** Rustify's own profile and settings are stored on your Windows device.

This does not mean Spotify collects no data. Spotify continues to process information associated with your account and use of its service under its own policies.

### Repository security scan

You can view the repository's [ScanRepo report](https://www.scanrepo.dev/scan/github/new-Sinote/Rustify). Third-party scan results are automated signals, not a security certification or a substitute for reviewing the source code and release artifacts yourself.

## Frequently asked questions

<details>
  <summary><strong>Is Rustify an official Spotify application?</strong></summary>
  <p>No. Rustify is an independent, unofficial application. It is not affiliated with, endorsed by, or supported by Spotify AB.</p>
</details>

<details>
  <summary><strong>Does Rustify support Spotify Free?</strong></summary>
  <p>Yes. Rustify uses the official Spotify Web Player and supports both Free and Premium accounts.</p>
</details>

<details>
  <summary><strong>Does Rustify block every Spotify advertisement?</strong></summary>
  <p>No. Rustify includes uBlock Origin Lite with its default rulesets enabled, but it does not guarantee that every advertisement will be blocked. Spotify audio advertisements may still play.</p>
</details>

<details>
  <summary><strong>Can I configure uBlock Origin Lite inside Rustify?</strong></summary>
  <p>Not currently. WebView2 does not expose uBOL's standard popup, dashboard, or per-site settings interface in Rustify.</p>
</details>

<details>
  <summary><strong>Does Rustify collect my data?</strong></summary>
  <p>Rustify itself does not implement telemetry, analytics, or usage tracking. Spotify still processes information associated with your account and use of its service.</p>
</details>

<details>
  <summary><strong>Does Rustify update automatically?</strong></summary>
  <p>No. Updates are currently distributed manually through <a href="https://github.com/new-Sinote/Rustify/releases">GitHub Releases</a>.</p>
</details>

<details>
  <summary><strong>Is Rustify available on macOS or Linux?</strong></summary>
  <p>No. Rustify currently targets Windows 10 and Windows 11 (x64).</p>
</details>

<details>
  <summary><strong>Can I use Spicetify with Rustify?</strong></summary>
  <p>No. Spicetify modifies the installed Spotify desktop application, while Rustify hosts the Spotify Web Player.</p>
</details>

## Building from source

### Prerequisites

- Rust toolchain with the `x86_64-pc-windows-msvc` target.
- Visual Studio Build Tools with the C++ build tools and Windows SDK 10.0.26100 or newer.
- Microsoft Edge WebView2 Evergreen Runtime.
- NSIS 3 or later (for installer generation).

### Build the application and benchmark configuration

From the repository root, run:

```powershell
cd app
cargo build --release --target x86_64-pc-windows-msvc
cargo build --features bench --target x86_64-pc-windows-msvc
cd ..
```

The uBlock Origin Lite feature is enabled by default. Its pinned extension payload is loaded from the `extensions\ublock` directory alongside the executable; there is no CLI or environment override for a custom extension path.

The `bench` feature exposes a local CDP port and a `--url` flag for the soak harness in debug builds only. Release builds do not expose CDP or DevTools.

### Build the installer

From the repository root, run:

```powershell
.\app\installer\build.ps1
```

The installer script downloads and verifies the pinned uBlock Origin Lite payload, builds the application for `x86_64-pc-windows-msvc`, and generates the Windows installer and SHA-256 checksums.

For additional development information, see [CONTRIBUTING.md](CONTRIBUTING.md).

## Repository structure

<details>
  <summary><strong>Show repository layout</strong></summary>

  ```text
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
  ```
</details>

## Contributing

Bug reports, suggestions, and contributions are welcome. Before submitting a change, please read [CONTRIBUTING.md](CONTRIBUTING.md).

Rustify aims to remain focused, lightweight, transparent, privacy-conscious, and open source.

## Licensing

- **Rustify application code:** [MIT License](LICENSE).
- **Bundled uBlock Origin Lite:** [GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html). Its original licence and source information are included with the distribution.

The MIT licence applies to Rustify's original application code; it does not replace the licences of bundled third-party components.

---

## Special thanks

<p align="center">
  <a href="https://github.com/mreclick"><img src="docs/images/contributors/mreclick.png" width="80" alt="mreclick avatar"></a>
  &nbsp;&nbsp;
  <a href="https://github.com/Rifky-AmongUs"><img src="docs/images/contributors/Rifky-AmongUs.png" width="80" alt="Rifky-AmongUs avatar"></a>
</p>

<p align="center">
  <strong>Huge thanks to <a href="https://github.com/mreclick">@mreclick</a> and <a href="https://github.com/Rifky-AmongUs">@Rifky-AmongUs</a> —</strong><br>
  creators of <a href="https://github.com/mreclick/Rustify-Reworked">Rustify-Reworked</a> and <a href="https://github.com/Rifky-AmongUs/Rustify-Hardened">Rustify-Hardened</a>.<br>
  Their work really motivated this project. The rewrite, hardening, and polish in v0.4.0 stand on their shoulders. Thank you both!
</p>

---

<p align="center">
  <strong>Built with Rust. Made for Windows. Powered by Spotify.</strong>
</p>

<p align="center">
  <a href="https://github.com/new-Sinote/Rustify">Repository</a> ·
  <a href="https://github.com/new-Sinote/Rustify/releases">Releases</a> ·
  <a href="https://github.com/new-Sinote/Rustify/issues">Issues</a> ·
  <a href="https://www.scanrepo.dev/scan/github/new-Sinote/Rustify">Security scan</a>
</p>
