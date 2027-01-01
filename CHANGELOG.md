# Changelog

All notable changes to Rustify are documented here, following
[Keep a Changelog](https://keepachangelog.com/) style. Dates are
release dates on GitHub.

## [0.4.1] — 2027-01-01

Memory-focused release on top of the v0.4.0 rewrite, plus a reworked
sign-in flow. The official Spotify Web Player, Widevine playback
(Free and Premium), pinned uBlock Origin Lite, tray, single-instance
and window-persistence behavior are unchanged.

### Memory (RAM reduction)

Measured with one tool (`bench/memory/measure-tree.ps1`, whole
process tree) before/after:

| State (PSS) | v0.4.0 | v0.4.1 |
|---|---:|---:|
| Minimized while paused (+5 s) | 640 → 635 MB (no-op) | 716 → 403 MB (parks) |
| Hidden in tray, paused, long idle | 171 MB, creeping up | ~15 MB suspended, stable |
| Hidden, hibernated (opt-in) | session always kept | 5.7 MB / 2.8 MB commit, 1 process |
| Paused foreground, asleep (opt-in) | — | ~18 MB |
| Playing, signed-in (live) | — | 529–546 MB foreground |

- **Never park while playing (fix):** hiding to the tray or minimizing
  during playback no longer applies the low-memory trim to the active
  renderer. Playback continues untouched at normal priority; verified
  live signed-in (hidden-while-playing ≈ foreground, no park/suspend
  in the log). The renderer is never trimmed, suspended, or
  hibernated while audio is playing, by design.
- **Minimize behaves like hide-to-tray:** a minimized, paused player
  parks immediately instead of staying fully resident (minimizing was
  previously a memory no-op).
- **Tray-hidden + paused fully suspends:** after the low-memory trim,
  WebView2 `TrySuspend` freezes the page (timers included) —
  whole-tree footprint ~15 MB PSS and stable (no creep back). Resume
  on show/play/input is near-instant; the session is kept.
- **OS memory priority:** while suspended in the tray, background
  WebView2 processes are marked low memory priority so Windows
  reclaims them first under RAM pressure (restored on wake). The
  browser/control process stays at normal priority.
- **Hibernate (opt-in):** tray → **Unload player** fully closes the
  player (measured 1 process, ~5.7 MB PSS / ~2.8 MB private commit).
  Auto-hibernate via `hibernate_after_sec` in `settings.txt`
  (default `0` = off). Login/profile is kept; showing the window
  rebuilds the player (~1 s measured on the test machine).
- **Visible-idle sleep (opt-in):** `sleep_after_sec` in `settings.txt`
  (default `0` = off) suspends a paused foreground player after that
  much input idle (~18 MB PSS while asleep); any click or key wakes
  it instantly. The window is blank while asleep, by design.

Full attempt-by-attempt log, methods and caveats:
[docs/RAM_REDUCTION.md](docs/RAM_REDUCTION.md).

### Sign-in

- **Dedicated sign-in window:** Facebook, Google and Apple sign-in
  now open in a separate “Sign in — \<provider host\>” window (its own
  WebView2 view, same profile/cookies as the main window) instead of
  replacing the player page. When the provider redirects back to
  Spotify, the window closes itself and the main window picks up the
  session. Clicking sign-in again while it’s open raises and focuses
  the existing window. The popup is owned by the main window (stays
  above it, groups with it, minimizes together).
- **Facebook sign-in fixed (#4):** “Continue with Facebook” no longer
  strands you on a Facebook page. Root causes fixed: `about:blank`
  popups no longer navigate/destroy the main view, blocked OAuth
  navigations are no longer dumped into your default browser
  mid-flow, same-tab provider navigations are routed into the popup
  window, and Google’s auth redirect chain (including its
  `*.google.com` / `*.google.com.om` ccTLD hops) is followed.
- **Hardening kept:** `about:blank`/nested popups blocked, permissions
  denied, downloads cancelled, navigation allowlist enforced in both
  windows, and only `spotify.com` hosts may open in the default
  browser. Verified live end-to-end for Facebook, Google and Apple.

### Notes and limitations

- Hibernate and visible-idle sleep are opt-in (off by default).
  Hibernate resume reloads the player page; Spotify-side
  track/position restore after hibernate was not verified with a live
  account.
- Creating a *brand-new* Facebook account inside Spotify’s Facebook
  dialog can hit Facebook error pages; create the Facebook account
  in a regular browser first, then use Continue with Facebook.
- If your Google/Facebook identity has no Spotify account linked,
  Spotify shows “No Spotify account found” after sign-in — use
  **Sign up** there to create+link the Spotify account.
- Ads are untouched: Rustify does not skip, mute, or intercept
  Spotify audio ads. Installer remains unsigned (SmartScreen warning
  expected); no auto-update.

## [0.4.0] — 2026-12-28

Full rewrite of the shell: removed `tao`/`wry`; raw `windows` crate
0.62.2 + `webview2-com` 0.39.1 on a single STA UI thread with a
blocking `GetMessageW` loop, and the static WebView2 loader (no
`WebView2Loader.dll` shipped).

- Browser arguments via environment options: `--disable-gpu`
  (software rendering), `--enable-low-end-device-mode`, and
  BackForwardCache disabled.
- uBlock Origin Lite bundled: pinned MV3 version `2026.1124.1811`,
  SHA-256 verified at install time, manifest-version checked at
  runtime, on by default. No runtime downloads, no CLI/env override.
- Custom caption on Spotify player pages (native caption retained on
  login/OAuth/error pages), injected Min/Max/Close via validated
  `postMessage`, desktop polish (premium-upsell/download prompts
  hidden via scoped stylesheet, status bar/zoom/accelerator keys
  off, DevTools off in release).
- Fixes: black first paint, restore-from-minimized, caption buttons
  on sub-pages (scheme+host validation), Google sign-in redirect
  chain (`accounts.youtube.com` allowlisted).
- Preserved: official Web Player playback with Widevine for Free and
  Premium, playback continuing when hidden to tray, Spotify Connect,
  persistent login/profile, tray controls, media keys, single
  instance, per-user installer, no telemetry.

## [0.3.0] — 2026-11-25

- uBOL build: first release on the then-new native shell line with
  bundled uBlock Origin Lite (see also the experimental
  `v0.3.0-adblock-pre.1` build the day after).

## [0.2.0] — 2026-11-25 (pre-release line)

- Low-memory build on the earlier `tao`/`wry` shell, without uBOL.
  Historical measurements from this line (e.g. 95.1 MB PSS
  paused/hidden) do not describe the current implementation and are
  retained as research only.

## [0.1.0] — 2026-11-25 (pre-release)

- Phase 3 research spike: proof-of-concept native host for the
  official Spotify Web Player.
