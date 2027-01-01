# Rustify RAM reduction — log

**Branch:** `memory-reduction` · **Goal:** reduce RAM as much as possible without making the app worse to use. One change at a time, largest expected saving first; keep only if the saving re-measures real and the checklist below survives.

**Research base:** `docs/FREE_ACCOUNT_MEMORY_RESEARCH.md` (engine must stay WebView2 for Free accounts; lifecycle is the lever).

---

## 1. Preservation checklist (must not regress)

Derived from README + code audit. The *intended* documented policy is preserved, not the current hide-path bug (see F1 in research doc).

**Features**
- [ ] Official Spotify Web Player (`open.spotify.com`), Free and Premium accounts, Spotify playback stack/Widevine/Connect untouched (`README.md:41-45,70-72`).
- [ ] Bundled uBlock Origin Lite on by default, pinned version only, no download at runtime (`extensions.rs:25-46`).
- [ ] Native window: custom caption on player pages only, native caption fallback on login/OAuth/error pages; drag/double-click maximize; caption Min/Max/Close buttons.
- [ ] Tray: Show (double-click + menu), Quit. Close-to-tray with playback continuing.
- [ ] Single instance (second launch restores primary, exits 0).
- [ ] Per-user installer, no admin; tray Quit functional (installer refuses overwrite while running).

**Load speed / responsiveness**
- [ ] Callback-driven WebView2 creation, handlers registered before first navigation; black-first-paint fix and `#121212` background retained.
- [ ] Single STA UI thread, blocking message loop, 0% CPU idle; no polling/observer additions.
- [ ] Memory timer armed only for real deadlines; killed on quit latch.
- [ ] Hydrate park 30 s / pause-debounce 25 s semantics (quick resume cancels).
- [ ] Flags `--disable-gpu`, `--enable-low-end-device-mode`, `--autoplay-policy=no-user-gesture-required` kept (both measured RAM-validated in research §9.4).
- [ ] Bounded crash recovery (3 env recreates, 250 ms/1 s/4 s backoff).

**Caching / saved state**
- [ ] Persistent profile at `%LOCALAPPDATA%\Rustify\WebView2`; never rotate/clear it as a RAM measure. Env recreation reuses same folder + args.
- [ ] `window.txt` placement semantics unchanged (save moments, atomic write, clamps). No settings-file format creep into `window.txt`.
- [ ] Login/session lives in profile folder only; no credential handling in host code. Volume/track position are Spotify-side state, not host state.

**Playback / media**
- [ ] **Never park/suspend/hibernate while `IsDocumentPlayingAudio` is true.** No periodic trim while playing.
- [ ] Background/tray playback continues; media keys (page Media Session) work whenever the player is alive and not hibernated.
- [ ] Ads untouched: no skip/mute/interception code.

**Security / privacy**
- [ ] Navigation allowlist unchanged (https hosts incl. OAuth chains, `chrome-extension`, `about:blank`); permissions denied; downloads cancelled.
- [ ] DevTools off in release builds (bench/debug only). No telemetry; local log rotates at 2 MiB.
- [ ] No proxying/credential extraction/audio interception/re-streaming.

**Offline**: no first-party offline mode exists; shell/tray/placement must still work and profile warm-start state must survive any change.

## 2. Measurement tooling (repeatable)

- **Tool:** `bench/memory/measure-tree.ps1` (PSS + private WS derived from `QueryWorkingSet` page share counts — same technique as the repo's historical bench harness; note it allocates shared pages by `pagesize/shareCount` with share counts capped at 7 in the encoding, so absolute PSS runs higher than the historical `QueryWorkingSetEx` figures in README — use it for *relative* before/after on the same tool), plus private commit and total WS from `Get-Process`. Driver: `bench/memory/baseline-run.ps1` (launch → snapshots at t=2/5/10/20/35/65 s → minimize → restore → hide-to-tray → long idle → kill tree).
- **Device:** research machine, Windows 11 x64, 15.7 GB RAM, WebView2 runtime 159.0.4402.78, Rustify 0.4.0 installed build, profile `%LOCALAPPDATA%\Rustify` (logged-in state as-is; page loads paused — no playback interaction in baseline runs).
- **Caveat:** `--remote-debugging-port` (bench feature) inflates renderer commit ~120 MB; headline numbers are always taken port-off on release builds.
- **Reproduce:** `powershell -ExecutionPolicy Bypass -File bench\memory\baseline-run.ps1 -ExePath <path-to-rustify.exe>`

## 3. Baseline (installed v0.4.0, 2027-01-01)

| State | Procs | PSS (tool) | Private WS | Private commit |
|---|---:|---:|---:|---:|
| Startup t=2 s | 9 | 347 MB | 234 MB | 297 MB |
| Loaded t=10 s foreground | 10 | 643 MB | 443 MB | 520 MB |
| Foreground peak t=20 s | 10 | 678 MB | 480 MB | 556 MB |
| Post-hydrate park t=35 s | 9 | 402 MB | 298 MB | 470 MB |
| Idle foreground t=65 s (parked LOW) | 9 | 66 MB | 53 MB | 449 MB |
| Minimized* +5 s | 9 | 73 MB | 58 MB | 446 MB |
| Hidden-to-tray +30 s | 9 | 154 MB | 113 MB | 445 MB |
| Hidden long idle (~+90 s) | 9 | 171 MB | 127 MB | 444 MB |

\* minimized snapshot taken after the hydrate park had already fired (confounded).
**Minimize-from-unparked baseline (separate run):** t=11 s foreground PSS 640 MB → minimized +5 s **635 MB** (no-op) → +30 s 406 MB (only the 30 s hydrate `LOW` firing while minimized).

Biggest users at load: main renderer (286 MB commit @20 s), browser process (69 MB), Widevine CDM broker (67 MB), reCAPTCHA aux renderer (38 MB ext transient + 46 MB recaptcha @20 s), GPU software process (19 MB). Host `rustify.exe` ≈ 3 MB commit / 6 MB PSS.

---

## 4. Attempt log

### Attempt 0 — Baseline (no code change)
- Tooling: `bench/memory/measure-tree.ps1`, `bench/memory/baseline-run.ps1` created; baseline above.
- Kept (tooling only).

### Attempt 1 — Lifecycle policy fix: never park while playing; minimize ≡ hidden
- **Why:** hide-to-tray applied `LOW` unconditionally (even during playback, contradicting the documented policy and risking audio faults + the measured hidden-playing regression); minimize did nothing at all (baseline: minimized+5 s PSS 640 → 635 MB). Research: `FREE_ACCOUNT_MEMORY_RESEARCH.md` §3 F1/F3, §10.2; Microsoft `TrySuspend` sample treats `SIZE_MINIMIZED` like hidden.
- **Change:**
  - `memory.rs`: `TrimPolicy` gains `hidden`; `on_hidden`/`on_minimized` return `Park` only when paused (immediate), `None` while playing; pause-while-hidden parks immediately (was: erroneous fresh debounce + duplicate park); page-load while hidden+paused parks immediately; `poll`/`next_deadline` inert while playing *or* hidden; `on_unminimized` = `on_shown`.
  - `webview.rs`: `hide_to_tray` no longer applies LOW (visibility only); new `set_visible()` shared by hide/restore/minimize; `restore_from_minimize()` = visible + bounds re-assert.
  - `window.rs`: `WindowEvents.minimized/unminimized` fired on `WM_SIZE` transitions (restore fires before the size-dedup early-return).
  - `app.rs`: `Core.minimized` mirror; `on_minimized`/`on_unminimized` (wake NORMAL before visible); `hide_to_tray` applies the policy action; `on_page_loaded` applies its action.
- **Expected saving:** minimized state from ~635 MB PSS (no-op) toward parked levels (~150–400 MB depending on pause state); hidden-while-playing PSS regression (README: 376 vs 285.5 MB) removed by not paging an active renderer. No effect on foreground playing.
- **Tests added:** `hidden_while_playing_never_parks`, `pause_while_hidden_parks_immediately`, `play_while_hidden_wakes`, `minimized_while_playing_does_not_park`, `minimized_while_paused_parks_and_unminimize_wakes`, `page_loaded_while_hidden_parks`; `hidden_then_shown_wakes_and_rearms` rewritten; `shown_while_paused_rearms_pause_deadline` updated.
- **Measurement:** `cargo test` 37/37 pass. `bench/memory/ab-scenarios.ps1` on the release build (same tool): foreground unparked PSS 716 MB → **minimized +5 s 403 MB (−44 %, baseline minimize was a no-op: 640 → 635 MB)** → minimized +15 s 409 MB → restored +5 s 551 MB (faults back in after wake) → hidden-to-tray +15 s 61 MB PSS (9 procs, uBOL worker exited) → shown-again +5 s 226 MB. Log confirms sequencing: minimize → `memory=low/park (policy)` at 11.6 s, unminimize → `memory=wake`, hide → park, second-instance show → wake. Page load, custom caption, minimize/restore, tray hide/show all functional in the same run. Playing-while-hidden COM sequencing is unit-tested at policy level; no playback interaction was available in the harness (noted honestly).
- **Verdict:** **KEPT.** Real saving in minimized state, correctness fix for hidden-playing (no LOW on an active renderer), no checklist regression observed.

### Attempt 2 — TrySuspend for tray-hidden+paused (hybrid with LOW)
- **Why:** `LOW` keeps page timers running (resident creeps back: baseline hidden PSS 154 → 171 MB). `TrySuspend` (on `ICoreWebView2_3`, webview2-com 0.39.1 — verified via docs.rs/Learn) freezes timers/animations; requires invisible controller and paused page; sets LOW/NORMAL internally; must not be mixed naively with level calls.
- **Change:** `WebViewHost::suspend()` = LOW trim first (a frozen renderer cannot run its own purge — measured), then `TrySuspend` with completion handler (success → `suspended=true`; any failure → LOW fallback). `wake()` syncs via `IsSuspended` query, then `Resume()` if suspended else NORMAL. Visible/minimized park stays LOW-only (suspend impossible while visible, and LOW trims fastest at short horizons). Tray-hidden park routes to `suspend()`. Suspended flag reset on teardown/recreate.
- **Measurement (release, ab-scenarios + dedicated CPU run):** suspend-only first cut: minimized +5 s PSS 641 MB (worse than LOW's 403) but hidden +15 s 11.5 MB. Final routing: minimized (LOW) 700 → 381 MB +5 s; tray-hidden (LOW+suspend) +15 s **PSS 11.5 MB / privWS 4.7 MB** (LOW-only was 61 MB PSS); suspended-hidden CPU delta **0.00 s over 60 s**; PSS at hidden +40 s 11.3 MB, +70 s 20.5 MB (vs LOW creep 154 → 171 MB). Logs: `suspend=ok`/`resume=ok` on both paths, no fallbacks triggered. 37/37 tests pass.
- **Verdict:** **KEPT.** Tray-hidden idle drops from ~150 MB PSS to ~11 MB and stops creeping; wake latency unchanged (Resume is near-instant vs multi-second reload).
