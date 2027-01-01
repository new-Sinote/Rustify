<p align="center">
  <img src="app/assets/icon-256.png" width="104" alt="Rustify app icon">
</p>

<h1 align="center">Rustify</h1>

<p align="center">
  <strong>Your music. Your desktop. Less overhead.</strong>
</p>

<p align="center">
  The official Spotify Web Player in a focused, native Windows app, built with <strong>Rust</strong> and <strong>WebView2</strong>.
</p>

<p align="center">
  <a href="https://github.com/new-Sinote/Rustify/releases/latest"><img src="https://img.shields.io/github/v/release/new-Sinote/Rustify?style=flat-square&label=latest%20release&color=1ed760" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/app%20license-MIT-blue?style=flat-square" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0078D6?style=flat-square" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/built%20with-Rust-orange?style=flat-square" alt="Built with Rust">
  <img src="https://img.shields.io/badge/Rustify%20telemetry-none-1ed760?style=flat-square" alt="No Rustify telemetry">
</p>

<p align="center">
  <a href="https://github.com/new-Sinote/Rustify/releases/latest"><img src="https://img.shields.io/badge/⬇_Download_for_Windows-1ed760?style=for-the-badge" alt="Download for Windows"></a>
</p>

<p align="center">
  <a href="#-why-rustify">Why</a> ·
  <a href="#-features">Features</a> ·
  <a href="#-performance">Performance</a> ·
  <a href="#-install">Install</a> ·
  <a href="#-how-it-works">How it works</a> ·
  <a href="#%EF%B8%8F-build-from-source">Build</a> ·
  <a href="#-faq">FAQ</a>
</p>

<p align="center">
  <img src="docs/images/rustify-artist-page.jpg" width="100%" alt="Rustify showing the Spotify Web Player with the custom caption">
</p>

> [!IMPORTANT]
> ### 🚧 Next track: v0.5.0
> The next chapter of Rustify is in the works. Details will land when they're ready. Stay Tuned I'm cooking 👀
> **Watch → Custom → Releases** on this repo to hear it first.

## 🎧 Why Rustify?

- **Its own window.** Spotify without a browser full of tabs around it.
- **At home on Windows.** Tray controls, close-to-tray, media keys and a window that remembers where you left it.
- **No Electron.** A native Rust host on the WebView2 runtime, with no bundled browser engine.
- **Content filtering built in.** The official, unmodified uBlock Origin Lite, on by default.
- **Nothing watching from our side.** No Rustify analytics, proxying, credential extraction or audio interception.
- **Open source.** Rustify's own code is MIT-licensed.

> [!NOTE]
> Rustify is an independent, unofficial project. It is not affiliated with, endorsed by, or supported by Spotify AB.

## ✨ Features

| Area | What you get |
| --- | --- |
| 🎵 Spotify | Official `open.spotify.com` Web Player, Free and Premium |
| ▶️ Playback | Spotify's own playback stack, Widevine DRM and Spotify Connect |
| 🛡️ Filtering | Bundled uBlock Origin Lite with its default rulesets |
| 🪟 Window | Custom caption on Spotify pages, native drag, double-click, resize and DWM shadow |
| 🔐 Sign-in and errors | Standard caption kept on login, OAuth and error pages |
| 📥 Tray | Show, unload the player, or quit from the menu; closing hides to tray and playback can continue |
| ⏯️ Media controls | Windows System Media Transport Controls (SMTC) |
| 🧠 State | Single instance; remembers size, position and maximized state |
| 📦 Installer | Per-user, no administrator rights needed |

## 📊 Performance

The Rust host is tiny: `rustify.exe` measured about **2.1 MB** private working set. The web player is the heavy part, so these figures cover the **whole process tree**, including every `msedgewebview2.exe` child.

| State (v0.4.0) | Processes | Private working set | PSS |
| --- | :---: | ---: | ---: |
| Playing, foreground | 9 | 234.0 MB | 285.5 MB |
| Playing, hidden to tray (post-park) | 10 | 277.4 MB | 376.0 MB |
| Paused, foreground (post-pause) | 10 | 303.5 MB | 409.4 MB |

CPU while playing was about **2%** of all cores in the foreground and **0.14%** hidden.

**v0.4.1 memory improvements:** On top of the v0.4.0 baseline above, v0.4.1 suspends the WebView2 player when it is paused and hidden in the tray (measured ~15 MB PSS for the whole tree, versus ~150 MB PSS for the old low-memory park), treats minimizing like hiding, and never parks or suspends the player while audio is playing — hiding to tray mid-track now leaves playback untouched. Two further savings are opt-in via `settings.txt` next to `window.txt` (both default to `0` = off): `hibernate_after_sec` fully closes the player after that many idle hidden seconds (tray → **Unload player** does the same on demand; the session/profile is kept and the player rebuilds on show, ~1 s on the test machine), and `sleep_after_sec` suspends a paused foreground player after that much input idle (any click or key wakes it instantly). Full before/after numbers, methods, and caveats are in [docs/RAM_REDUCTION.md](docs/RAM_REDUCTION.md).

**Same-tool comparison:** The v0.4.0 table above used the previous measurement harness, so its PSS values run lower and aren't directly comparable with newer figures. Measured with one tool (`bench/memory/measure-tree.ps1`, whole process tree), the before/after is:

| State (PSS) | v0.4.0 | v0.4.1 |
|---|---:|---:|
| Minimized while paused (+5 s) | 640 → 635 MB (no-op) | 716 → 403 MB (parks) |
| Hidden in tray, paused, long idle | 171 MB, creeping up (444 MB commit) | ~15 MB suspended, stable |
| Hidden, hibernated (opt-in) | session always kept | 5.7 MB / 2.8 MB commit, 1 process |
| Paused foreground, asleep (opt-in) | — | ~18 MB |
| Playing, signed-in (live) | — | 529–546 MB foreground; hiding mid-track leaves playback untouched |

Playing itself is intentionally unchanged — the active renderer is never trimmed while audio is playing, because that can glitch sound. The savings are in every not-listening state: minimized, tray-hidden, idle, and hibernated.

<details>
<summary><strong>How to read these numbers</strong></summary>

- Measured on an installed v0.4.0 build, Windows 11 x64, signed in, with uBlock Origin Lite loaded.
- **Private working set** is resident RAM belonging only to Rustify's processes.
- **PSS** splits shared pages between the processes using them, so it is higher.
- **Task Manager** counts shared pages once per process, so expect roughly 350–400 MB there while playing.
- The main renderer accounted for about 180–207 MB. It is not parked while hidden audio is playing, because that can interrupt playback.
- CPU in the foreground is about 33% of one core, mostly the main renderer.

**Private commit** (reserved memory, not RAM in use; `private_commit_mb` in `bench/measure/tree-metrics.ps1`):

| State | Private commit |
| --- | ---: |
| Playing, foreground | 505.6 MB |
| Playing, hidden to tray | 518.6 MB |
| Paused, foreground | 544.9 MB |

These are a Rustify baseline, not proof that it uses less memory than Spotify Desktop. Earlier v0.2.0 results (95.1 MB PSS paused/hidden, against 754.6 MB for Spotify Desktop) came from a different tao/wry shell without uBlock, so they don't describe v0.4.0. See the [certification report](docs/CERTIFICATION_0.2.0.md) and [performance research](docs/PERFORMANCE_RESEARCH.md).
</details>

## 🚀 Install

**You need:** Windows 10 or 11 (64-bit), the [WebView2 Evergreen Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) and a Spotify account.

1. Download the x64 installer from the [latest release](https://github.com/new-Sinote/Rustify/releases/latest).
2. Run it. No administrator rights needed.
3. Launch Rustify and sign in.

> [!WARNING]
> Rustify is unsigned, so SmartScreen may show an unknown-publisher warning. Check the installer's SHA-256 against the checksum published with the release before running it.

**Uninstall:** Settings → Apps → Installed apps → Rustify. You'll be asked whether to remove your local profile and settings too.

## 🛡️ Content filtering

[uBlock Origin Lite](https://github.com/uBlockOrigin/uBOL-home), by Raymond Hill and contributors, ships with Rustify and loads automatically.

- It does **not** guarantee an ad-free experience. Spotify audio ads may still play.
- Its popup, dashboard and per-site settings aren't available inside WebView2.
- It updates only through Rustify releases.
- It changes network requests. Spotify's account and service policies still apply.

More in the [integration research](docs/UBOL_INTEGRATION_RESEARCH.md).

## 🧩 How it works

Rustify is built directly on Win32 with the `windows` crate and hosts WebView2 through `webview2-com`, using a single UI thread and a blocking message loop.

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

## 🔒 Privacy

Sign-in and playback stay inside Spotify's official web player, and Rustify's profile and settings stay on your device. Spotify still processes data about your account and listening under its own policies.

You can also view the [ScanRepo report](https://www.scanrepo.dev/scan/github/new-Sinote/Rustify). Automated scans are a signal, not a security certification.

## 🛠️ Build from source

**Prerequisites:** Rust with `x86_64-pc-windows-msvc`, Visual Studio C++ Build Tools, Windows SDK 10.0.26100+, WebView2 Runtime, and NSIS 3+ for the installer.

```powershell
# App and benchmark builds
cd app
cargo build --release --target x86_64-pc-windows-msvc
cargo build --features bench --target x86_64-pc-windows-msvc
cd ..

# Installer and SHA-256 checksums
.\app\installer\build.ps1
```

uBlock is enabled by default and loads from `extensions\ublock` next to the executable, with no override. The `bench` feature exposes a CDP port and `--url` in debug builds only; release builds expose neither CDP nor DevTools.

<details>
<summary><strong>📁 Repository layout</strong></summary>

```text
Rustify/
├── app/
│   ├── src/          # main, app, window, webview, tray, platform,
│   │                 # config, memory, extensions, logging (.rs)
│   ├── installer/
│   └── assets/
├── bench/            # wryhost, tauri-shell, measure, results
├── docs/             # certification, research, release notes
├── spike/
├── CONTRIBUTING.md
├── LICENSE
└── README.md
```
</details>

## ❓ FAQ

<details><summary><strong>Is this an official Spotify app?</strong></summary><br>No. It's independent and unofficial.</details>
<details><summary><strong>Does it work with Spotify Free?</strong></summary><br>Yes, Free and Premium both work.</details>
<details><summary><strong>Does it block every ad?</strong></summary><br>No. Audio ads may still play.</details>
<details><summary><strong>Does it update automatically?</strong></summary><br>No. Get updates from <a href="https://github.com/new-Sinote/Rustify/releases">GitHub Releases</a>.</details>
<details><summary><strong>macOS or Linux?</strong></summary><br>Not currently. Windows 10/11 x64 only.</details>
<details><summary><strong>Can I use Spicetify?</strong></summary><br>No. Spicetify modifies the Spotify desktop app, while Rustify hosts the web player.</details>

## 🤝 Contributing

Bug reports, ideas and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first, or [open an issue](https://github.com/new-Sinote/Rustify/issues).

## 💚 Special thanks

<p align="center">
  <a href="https://github.com/mreclick"><img src="docs/images/contributors/mreclick.png" width="80" alt="mreclick"></a>
  &nbsp;&nbsp;
  <a href="https://github.com/Rifky-AmongUs"><img src="docs/images/contributors/Rifky-AmongUs.png" width="80" alt="Rifky-AmongUs"></a>
</p>

<p align="center">
  <a href="https://github.com/mreclick">@mreclick</a> and <a href="https://github.com/Rifky-AmongUs">@Rifky-AmongUs</a>, creators of
  <a href="https://github.com/mreclick/Rustify-Reworked">Rustify-Reworked</a> and <a href="https://github.com/Rifky-AmongUs/Rustify-Hardened">Rustify-Hardened</a>.<br>
  Their work really motivated this project. The rewrite, hardening and polish in v0.4.0 stand on their shoulders. Thank you both!
</p>

## 📄 License

Rustify's application code is [MIT](LICENSE). The bundled uBlock Origin Lite is **GPL-3.0**, with its license and source information included in the distribution. The MIT license does not replace third-party licenses.

---

<p align="center"><strong>Built with Rust. Made for Windows. Powered by Spotify.</strong></p>
