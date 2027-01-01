# Streaming Spotify Free with less RAM

**Research note for Rustify v0.4.0 — 2027-01-01**

**Scope:** can Rustify stream Spotify without WebView2, avoid DRM, or substantially cut RAM while still supporting **Spotify Free** accounts?

**Status:** research only. No application code or existing documentation was changed. The numbers below are either from the repository's own measurements, from the live audits in §9–§10, or explicitly labelled as hypotheses.

---

## 1. Executive summary

1. **There is no known legal, lighter native playback engine for Spotify Free.** Free accounts must use Spotify's official Web Player, which needs a browser engine with Widevine DRM. The two best-known native approaches, librespot and the Spotify Web Playback SDK, are Premium-only; Spotify's Web API playback-control endpoints are also Premium-only. DRM circumvention is out of scope and is not a foundation to build a product on.

2. **"No WebView2" can be achieved only by delegating playback to an external browser or installed PWA.** That removes WebView2 from Rustify's process tree and supports Free accounts, but it does not automatically reduce *system* RAM: the browser still runs Chromium and Widevine. It is a viable optional companion mode, not a lighter engine.

3. **The largest realistic wins are lifecycle wins, not engine wins.** Rustify's native host is about 2.1 MB private working set; the WebView2 process group is effectively the whole footprint. Suspending or tearing down that process group while the player is paused and idle can remove almost all of it. Playing audio cannot be suspended or torn down.

4. **The current hide path contradicts its own documented policy.** `hide_to_tray` applies `SetIsVisible(false)` and `SetMemoryUsageTargetLevel(LOW)` unconditionally, including when audio is playing. The README and `memory.rs` comments say parking should happen only when paused or hidden-and-paused. That mismatch is the first thing to fix and measure.

5. **Ranked by expected impact:**

   - **Highest, paused states:** close the WebView2 controller after a paused-idle timeout (hidden or visible), then rebuild it on wake. This can bring a paused app from 409.4 MB PSS foreground / tens of MB parked-hidden down to near host-only memory, at the cost of a multi-second resume and loss of the media session while asleep.
   - **High, hidden playing:** stop applying `LOW` to an actively playing renderer, and separate hidden/minimized from parked in the state machine.
   - **Medium, parked hidden:** use `TrySuspend`/`Resume` (as an alternative to `LOW`, not in addition to it) for paused-and-hidden WebViews.
   - **Incremental:** Chromium process/flag experiments and an A/B test of uBlock Origin Lite may save tens of MB, but they are volatile and must be measured one at a time.
   - **Speculative:** an official Spotify embed-based mini player, or a browser/PWA companion mode.

---

## 2. Why Spotify Free pins Rustify to a browser engine

| Approach | Supports Free? | Verdict |
|---|---|---|
| Official Web Player in WebView2 (current) | **Yes.** The Phase 3 spike confirmed Widevine (`com.widevine.alpha`) and Free playback with ads. | Keep as the engine. |
| librespot / go-librespot | **No.** librespot's README: "librespot only works with Spotify Premium. This will remain the case. We will not support any features to make librespot compatible with free accounts." | Fails the hard requirement. New accounts can also no longer obtain audio decryption keys, and librespot says using it with Spotify's API is "probably forbidden by them." |
| Spotify Web Playback SDK | **No.** Official docs: "requires a Spotify Premium subscription (mobile only types of premium subscriptions are excluded)." It is also a browser-side JavaScript player, not a native engine. | Fails the hard requirement. |
| Spotify Web API playback endpoints | **No.** "Start/Resume Playback" docs state: "This API only works for users who have Spotify Premium." | Cannot be used as a native remote control for Free playback. |
| CEF, Electron, or a custom Chromium + Widevine | Technically possible, but still a bundled Chromium with Widevine. | Not lighter, and adds CDM download/update, VMP/signing, security-patching, and licensing/maintenance work. A replacement for WebView2 that is larger and more fragile. |
| External browser / installed PWA | **Yes.** Uses Spotify's official web player in the user's browser. | The only realistic "no WebView2 in Rustify" architecture. See A1. |
| Native Widevine CDM, audio interception, or a patent-free reimplementation of Spotify playback | Only by circumventing DRM/ToS. | Out of scope, legally risky, and fragile. Not researched as an implementation path. |

**Conclusion:** the engine question is closed for the current product constraint. The productive question is how small the WebView2 process group can be made, and how long it needs to exist.

---

## 3. Current Rustify baseline and code audit

### 3.1 v0.4.0 measurements (from `README.md`)

| State | Processes | Private working set | PSS | Private commit |
|---|---:|---:|---:|---:|
| Playing, foreground | 9 | 234.0 MB | 285.5 MB | 505.6 MB |
| Playing, hidden to tray (post-park) | 10 | 277.4 MB | 376.0 MB | 518.6 MB |
| Paused, foreground (post-pause) | 10 | 303.5 MB | 409.4 MB | 544.9 MB |

- `rustify.exe` itself: about **2.1 MB** private working set.
- Main Spotify renderer: about **180–207 MB** private working set.
- Measured playing CPU in v0.4.0: about 33% of one core foreground, about 0.14% of all cores hidden while playing. This is with `--disable-gpu` and `--enable-low-end-device-mode`.
- Historical v0.2.0 (different `wry`/`tao` shell, no uBOL, periodic 120 s `Normal -> Low` trim including during playback): 263.3 MB peak PSS playing and 95.1 MB peak PSS paused/hidden. Those figures are not directly comparable to v0.4.0, but they show how strongly trim policy affects this page.

### 3.2 Findings in the current code

**F1 — Hidden-to-tray parks an actively playing WebView.**

- `app/src/webview.rs` (`hide_to_tray`, lines 389–404) always calls `SetIsVisible(false)`, then `SetMemoryUsageTargetLevel(LOW)`.
- `app/src/app.rs` (`hide_to_tray`, lines 194–215) calls that path for every close-to-tray, with no audio-state check.
- `app/src/memory.rs` (`on_hidden`, lines 95–99) sets `parked = true` and discards all deadlines regardless of `playing`.
- Consequence: `on_audio_changed(false)` later returns `None` because the policy already thinks it is parked. A pause while hidden does not produce a fresh trim decision; a hide while already playing applies `LOW` to an active renderer and never calls `NORMAL` until playback state changes or the window is restored.
- This contradicts `README.md` line 115 ("The lifecycle policy parks when paused or when hidden and paused") and the module comment in `memory.rs`.
- **Hypothesis (to verify):** this contributes to the hidden-playing result being worse than foreground playing (376.0 vs 285.5 MB PSS, with one extra process). `LOW` is best-effort and may swap active audio/page memory to disk, after which continued playback faults it back in. The extra process may also account for part of the gap. Either way, parking an active audio renderer is contrary to the intended policy and adds audio-glitch risk.

**F2 — Visible-paused memory is the biggest state and is barely helped by `LOW`.**

- After a pause in the foreground, 25 s later `park()` applies `LOW` while the window is still visible. The measured post-pause state is still 303.5 MB private WS / 409.4 MB PSS.
- `LOW` is explicitly best-effort and scripts continue; a visible page still needs its compositor, DOM and timers. It is reasonable that `LOW` does little here.
- It can also make a paused player sluggish if the user is browsing their library while not playing. The current policy has no input-based wake or visible-idle concept.

**F3 — Minimize is not treated like hidden.**

- `window.rs` (`WM_SIZE`, around lines 493–499) only records `minimized` and returns; there is no `SetIsVisible(false)` or trim. Only close-to-tray hides the WebView2 controller.
- Microsoft's `TrySuspend` sample explicitly hides the WebView and suspends when `SIZE_MINIMIZED`, then shows it on `SIZE_RESTORED`.
- A user who minimizes rather than closes to tray misses the lifecycle path entirely.

**F4 — The two stronger WebView2 lifecycle tools are unused.**

- `TrySuspend`/`Resume` is not called anywhere.
- `CoreWebView2Controller.Close()` is only used during `ProcessFailed` recovery, never for intentional idle teardown. The environment-recreate machinery already exists, but there is no intentional hibernate state.
- The existing `ProcessFailed` handler recreates the environment on any browser-process exit. An intentional hibernate would need a gate so graceful teardown is not mistaken for a crash and auto-recreated.

**F5 — Historical evidence says `LOW` is a one-shot trim request.**

- The v0.2 research showed the page refills memory after a trim. A single hydration trim let memory climb to 429.8 MB at 20 minutes and 413.0 MB at 30 minutes; periodic re-application held playing PSS around 263 MB.
- v0.4 removed periodic trim while playing because of audio-interruption risk. That is defensible, but it means there is currently no long-session reclamation while playing beyond the pause/hide path.

---

## 4. Option catalogue

The matrix is intentionally blunt about confidence. "Tens of MB" estimates are order-of-magnitude expectations, not measured results, unless a source is cited.

| ID | Idea | Free? | Expected RAM effect | UX / latency cost | Main risk | Effort | Verdict |
|---|---|---|---|---|---|---|---|
| **L1** | Never park while playing; split `hidden`, `minimized`, `paused`, `parked` states | Yes | Could recover part/all of hidden-playing gap (up to ~90 MB PSS if parking is the cause); removes glitch risk | None | Low; policy rewrite plus tests | Low | **Do first** |
| **L2** | Use `TrySuspend`/`Resume` for hidden + paused | Yes | Similar to or better than `LOW` for paused hidden; pauses timers/animations and lets OS reuse renderer memory | Wake resumes automatically/quickly | Must not mix with `SetMemoryUsageTargetLevel`; must handle `TrySuspend` failure (active audio/downloads/conditions) | Low–medium | **Pilot, measure against `LOW`** |
| **L3** | Treat minimize as hidden | Yes | Same order as close-to-tray for minimized paused users | None | Requires restore path from minimize | Low | **Do with L1** |
| **L4** | Visible-paused parking only after real idle; wake on user input | Yes | Keeps UI responsive; prevents `LOW` while browsing | None if wake is reliable | Input detection / timer correctness | Low–medium | **Do with L1** |
| **H1** | Hibernate hidden + paused: close controller, keep tray host | Yes | Drops WebView2 tree to near host-only (**~2–5 MB private WS** host plus tray); from tens of MB parked, or from 409 MB foreground if also applied there | Multi-second rebuild on show; media session disappears; playback may need manual Play | Auth/session persistence, resume state, auto-recreate race, resume latency | Medium | **Biggest practical win; opt-in first** |
| **H2** | Visible-idle "sleeping" overlay; hibernate while window remains open | Yes | Attacks the 409.4 MB PSS paused-foreground state down to near host-only | Click overlay to rebuild; obvious visual change | UX design, native overlay painting, resume latency | Medium | **Best big win if paused foreground matters** |
| **H3** | Explicit "Release memory" tray action; hibernate immediately if paused | Yes | Same as H1/H2 on demand | Obvious user choice | Only allowed when paused; if playing, refuse or require pause confirmation | Low | **Good safety valve and test bed for H1/H2** |
| **L5** | Memory-pressure-aware tightening + process memory priority / EcoQoS | Yes | Helps under system RAM pressure; may not change idle private WS | None when RAM is plentiful | Process enumeration, permissions, no effect on commit | Medium | **Good companion to H1** |
| **H4** | Reload or navigate to `about:blank` when hidden+paused, as a cheaper intermediate | Yes | Frees SPA heap but keeps browser/controller processes; less than H1 | Reload on show; state lost similar to H1 | Media session still gone; less benefit than closing | Low–medium | **Only if H1 rebuild is unreliable** |
| **L6** | Revisit a long-interval or memory-threshold trim while playing | Yes | Historical 120 s pulse held playing PSS ~263 MB; current 285.5 MB foreground | None expected, but possible audio hitch | Audio interruption risk; page refills anyway | Low | **Only if long soaks show growth; A/B strictly** |
| **L7** | Force renderer memory purge via CDP before parking | Yes | Unknown; may drop JS heap/caches (historical JS heap ~77.5 MB) | Brief pause/jank on hidden page | Experimental CDP methods, runtime variance | Low–medium | **Experiment, not release-critical** |
| **E1** | Chromium process flags: disable spare renderer, in-process audio, in-process GPU, GPU on/off | Yes | Possibly 20–60 MB per eliminated process; GPU mode also shifts CPU vs RAM | Could change CPU, stability or DRM | Flags are not for production per Microsoft; in-process GPU/DRM risk | Medium | **Benchmark one at a time; ship only stable wins** |
| **E2** | A/B uBlock Origin Lite cost; optional filter toggle or native filtering | Yes | Unclear; historical short samples showed no persistent uBOL process and no clear cost | Removing filtering changes product behavior | Feature loss, maintenance of replacement filters, existing ToS considerations | Low (A/B) / High (replacement) | **Measure before changing** |
| **E3** | V8 heap cap (`--js-flags=--max-old-space-size=...`) or background-network flags | Yes | Likely small; heap cap may do nothing until near limit | OOM/GC thrash risk if cap too low | Fragile against Spotify updates | Low | **Low priority** |
| **E4** | Hard memory caps, Job Object limits, periodic `EmptyWorkingSet` | Yes | Working set drops on paper; pages move to standby/pagefile | Audio glitches, OOM, slow resume | Not real memory savings; can crash renderer | Low | **Reject** |
| **A1** | External browser/PWA companion mode; Rustify becomes tray + media-session shell | Yes | Rustify ~2 MB; system total depends on browser sharing; Edge app baseline was heavier than WebView2 | Different UX; loses integrated chrome/upsell hiding/uBOL bundling | Browser dependence, SMTC-only control, no Web API control on Free | High | **Optional companion product, not a drop-in** |
| **A2** | Native shell + official Spotify embed iframe | Unverified | Potentially much smaller Spotify page; still WebView2 | New native UI to build; embedded experience | Whether embed plays full tracks for logged-in Free is unverified; Widget Terms and engineering scope are significant | Very high | **Spike only if H1/H2 insufficient** |
| **A3** | librespot/go-librespot/Web Playback SDK native route | **No** | Would be native and small | — | Fails Free requirement; DRM key cutoff; ToS risk | — | **Reject for this requirement** |
| **A4** | DRM bypass / audio interception | **No (legally)** | — | — | Illegal/ToS, brittle | — | **Out of scope** |

### 4.1 Deep dive: L1 + L3 — fix the lifecycle state machine first

Replace the current `playing` / `parked` pair with at least:

- `playing: bool` (from `IsDocumentPlayingAudioChanged`)
- `visible: bool` (shown and not minimized; hidden-to-tray and minimize both count as not visible)
- `parked: ParkState` (`Active`, `Low`, `Suspended`, `Hibernated`)

Rules:

1. **Invariant:** `LOW`, `TrySuspend`, and hibernate are never requested while `playing == true`.
2. Hidden/minimized while playing: hide the controller (`SetIsVisible(false)`) so it is not composited, keep memory target `NORMAL`, no suspend. Music keeps running.
3. Pause while hidden/minimized: after the pause debounce, park (`LOW` or `TrySuspend`, whichever single policy is chosen).
4. Show/restore or play: wake first (`NORMAL` or `Resume`), then make visible.
5. Hidden while paused: park immediately or after a short debounce; do not wait 25 s if the page was already paused.
6. Minimize follows the same rules as hidden; restore follows the same rules as show.
7. While visible and paused, do not park until there has been a genuine idle period with no input; wake on mouse/keyboard/focus and restart the idle timer.

This fixes F1 and F3 directly. It also gives the measurement harness a clean state to test H1/H2.

### 4.2 Deep dive: L2 — `TrySuspend` instead of `LOW`

Official behavior:

- `TrySuspend` requires `CoreWebView2Controller.IsVisible == false`; otherwise it fails with `ERROR_INVALID_STATE`.
- It pauses script timers and animations, minimizes CPU for the renderer, and lets the OS reuse renderer memory.
- It is best-effort. The completion handler can report failure (for example, pages playing audio or with active downloads may not sleep).
- It sets the memory target to `LOW` on suspend and back to `NORMAL` on `Resume`.
- Microsoft says to use **either** `TrySuspend`/`Resume` **or** `SetMemoryUsageTargetLevel(LOW/NORMAL)`, not to mix them.
- A hidden WebView automatically resumes when it becomes visible, but calling `Resume` first and then making it visible is clearer and matches Microsoft's sample.

Implications for Rustify:

- If Rustify moves to `TrySuspend`, remove the app's `SetMemoryUsageTargetLevel` calls; `TrySuspend`/`Resume` owns that state. For visible-paused memory, `TrySuspend` cannot help because the view is visible — use H2 if that state must shrink.
- If Rustify keeps `LOW` as its single policy, do not add `TrySuspend` just for one state. First run an A/B of the two complete policies on paused+hidden, measuring PSS, private WS, CPU, resume latency, and audio reliability.
- In either policy, gate on `IsDocumentPlayingAudio == false`; do not rely on WebView2's sleeping-tab heuristics to protect audio.

Expected result: `TrySuspend` mostly matches or modestly improves on `LOW` for hidden+paused, with lower CPU because timers and animations are paused. It is not a solution for the 409 MB visible-paused state.

### 4.3 Deep dive: H1/H2/H3 — hibernate by closing the controller

This is the only idea that removes nearly the whole footprint.

**How it works**

- When the policy has decided to hibernate (paused + hidden timeout, paused + visible idle timeout, user action, or low system memory), call `ICoreWebView2Controller.Close()`.
- According to Microsoft, `Close` cleans up the WebView and the underlying browser instance; the browser instance shuts down if no other WebView is using it. Rustify has one WebView, so the WebView2 process group should exit.
- Keep the native window/tray process alive. H2 draws a native overlay ("Player is sleeping to save memory. Click to resume."); H1 leaves the window hidden.
- On wake, create a fresh environment/controller through the existing `create_environment` path, register handlers, install uBOL again, navigate to `open.spotify.com`, and show/restore. The session cookies live in the WebView2 user data folder, so login should survive; this must be verified, not assumed.

**Why it is the highest-impact option**

- Hidden+paused: from a parked state (historically tens of MB PSS after `LOW`, 30–95 MB in v0.2) to roughly host-only memory (~2–5 MB).
- Visible+paused: from **409.4 MB PSS / 303.5 MB private WS** in v0.4.0 to roughly host-only plus a native overlay. This is by far the biggest reduction available without replacing the engine.

**Costs and traps**

- **Resume latency:** environment creation, navigation, SPA hydration and audio initialization are likely seconds, not milliseconds. Phase 3 measured a bare window ready in ~180 ms, but that is not "Spotify ready to play." Measure resume-to-interactive and resume-to-audible separately.
- **Media session disappears:** with the WebView closed, SMTC and hardware media keys have no Spotify session. A tray/global hotkey cannot transparently resume playback; it can only wake the player and let the user press Play (or try a fragile key-injection/script step). Do not hibernate while playing.
- **Playback position/queue:** verify whether Spotify's server-side player state restores the last track/position after a fresh page load. If it does not, H1/H2 need an explicit UX ("Your music will be reloaded; press Play to resume").
- **Session continuity:** repeated teardown/recreation could trigger a Spotify re-login, CAPTCHA, or OAuth refresh. Test with a real Free account over many cycles and with expired cookies.
- **Crash-recovery race:** `ProcessFailed`/`BrowserProcessExited` currently schedules environment recreation. Add an `intentional_close` state and ignore failure events caused by our own `Close()`. Also cancel any pending env-recreate timer.
- **State cleanup:** clear stored controllers, handler objects and tokens on hibernate so no dead COM objects survive; the existing ProcessFailed cleanup can be factored into a reusable `teardown_webview()`.
- **uBOL reinstall:** `on_webview_ready` calls `install_pinned_ublock` on every rebuild. Test whether repeated `AddBrowserExtension` on the same profile duplicates or errors; log and measure.
- **Battery/CPU:** hibernation removes CPU wakeups too; good for a paused laptop.

**Recommended product shape**

- Start with an opt-in setting: **"Release memory when paused in the tray after 10 minutes"** (default off until measured), plus a tray item **"Unload player"** enabled only when paused.
- Once resume latency, login persistence and playback-state behavior pass, consider making hidden+paused hibernation default on low-RAM machines.
- The visible-idle overlay (H2) should be a separate, clearly signposted setting because it changes what the user sees after leaving the app paused.

### 4.4 Deep dive: L5 — make the OS do the prioritizing

When paused/hidden — and **never** while playing — Rustify can lower the priority of the WebView2 processes instead of immediately freeing memory:

- Use `ICoreWebView2Environment8::GetProcessInfos` (same user data folder, excludes Crashpad) to get the process IDs and kinds.
- Use `SetProcessInformation(..., ProcessMemoryPriority, ...)` to set `MEMORY_PRIORITY_LOW` (or `BELOW_NORMAL`) when paused/hidden, and restore `MEMORY_PRIORITY_NORMAL` on wake. Windows trims lower-priority pages first under pressure. This changes *who gets trimmed*, not private commit, so do not expect a large idle-number drop in an unpressured measurement.
- Use `ProcessPowerThrottling` / `PROCESS_POWER_THROTTLING_EXECUTION_SPEED` (EcoQoS) only for paused/hidden work. Microsoft explicitly says EcoQoS should not be used for foreground or performance-critical work; audible playback is still a user-facing audio experience, so do not apply it while playing.
- Listen for system memory pressure with `CreateMemoryResourceNotification(LowMemoryResourceNotification)` (wait handle/thread, post a message to the STA). When signaled, escalate the lifecycle one step: park hidden paused pages sooner, or hibernate an already paused idle player. This avoids making active playback worse when RAM is plentiful.

This is a good low-risk companion to H1/H2, not a replacement for them. If hardware memory pressure is the actual complaint, memory priority + hibernate under pressure is more useful than a small constant PSS reduction.

### 4.5 Deep dive: L7 — CDP memory purge (experimental)

WebView2 exposes `CallDevToolsProtocolMethod` without opening a debugging port. Chromium's DevTools Protocol has `Memory.forciblyPurgeJavaScriptMemory` ("Simulate OomIntervention by purging V8 memory") and `Memory.simulatePressureNotification`.

A hidden, paused page could call one of these before parking/hibernating to force GC and release caches. This is experimental: WebView2 does not guarantee every CDP method, the effect may be short-lived, and it should never run while playing. Historical JS heap was around 77.5 MB, so the ceiling for this trick is modest compared with H1/H2. Measure on a long-session page before considering it.

### 4.6 Deep dive: E1/E2 — process and flag experiments

All Chromium flags are officially "for testing forthcoming features or diagnosing issues"; Microsoft warns that production apps should not use them because they can be removed or changed without notice. Rustify already ships several flags, so additional experiments should be held to a high bar: demonstrated saving, no DRM regression, no audio regression, and acceptable runtime compatibility.

| Experiment | Mechanism | Expected result | Risk / decision rule |
|---|---|---|---|
| `--disable-features=SpareRendererForSitePerProcess` (add to existing `--disable-features` list) | Chromium normally keeps a spare renderer; this feature is enabled by default in Chromium source. | If a spare renderer exists, removing it saves one renderer process (order tens of MB). | Low code effort. Check process tree before/after. If no process disappears, drop the flag. |
| `--disable-features=AudioServiceOutOfProcess` | Runs the audio service inside the browser process instead of a utility process. | One fewer process (order 10–30 MB); audio buffers move into the browser process. | Audio reliability and sandboxing risk. Only keep if long playback/ads survive. |
| `--in-process-gpu` (probably with current `--disable-gpu`, or instead of it) | Avoids a separate GPU process. | Potentially one fewer GPU process (order 40–60 MB), but memory moves into browser/renderer. | High risk: unsupported combinations, possible compositor/Widevine effects, larger crash domain. Test DRM playback explicitly. |
| Remove `--disable-gpu` (hardware acceleration on) | Uses real GPU for compositing instead of software rasterization. | Might reduce renderer/raster RAM and CPU, but adds GPU/shared memory; total RAM may rise. | Compare on target low-RAM hardware; current 33%-of-one-core playing CPU suggests this is worth measuring for CPU even if RAM is neutral. |
| Remove/keep `--enable-low-end-device-mode` | Already shipped; affects memory limits/tile behavior. | Unknown; A/B. | Do not assume it helps; measure. |
| `--renderer-process-limit=1`, `--process-per-site`, site-isolation overrides | Consolidates renderers. | Likely little benefit for one top-level WebView; may break embedded frames/login flows. | Security regression. Not recommended. |
| `--js-flags=--max-old-space-size=192` (or similar) | Caps V8 old space. | Historical JS heap ~77.5 MB; a 192+ MB cap likely does nothing. A tighter cap risks GC thrash/OOM. | Low priority; fragile with Spotify releases. |
| `--disable-background-networking`, `--disable-component-update`, `--disable-domain-reliability`, `--disable-sync`, `--no-first-run` | Fewer background tasks/requests. | Small CPU/network savings; likely small RAM effect. | Optional cleanup, not a headline memory feature. |
| A/B uBlock Origin Lite (build with `ublock` feature off or a runtime toggle) | Removes extension service worker/DNR work from the profile. | Historical short samples saw no persistent hidden process and no clear difference; v0.4 not measured. | First measure full-tree PSS/process count in a long session. If saving is small, keep uBOL and do not build a replacement filter engine. If large, offer an optional "content filtering" toggle rather than silently dropping a headline feature. |

**Anti-patterns:** `--single-process` (no sandbox/site isolation, unstable), hard Job Object memory limits, `SetProcessWorkingSetSizeEx` caps, and periodic `EmptyWorkingSet` on the whole tree. They create the appearance of lower "in use" memory by pushing pages to standby/pagefile, while increasing faults, stutter and OOM risk. They are not real savings in commit or working-set pressure.

### 4.7 Deep dive: A1 — external browser/PWA companion mode

If "no WebView2" is a hard architectural requirement rather than a RAM tactic, the only Free-compatible design is a small Rustify companion that:

- launches `open.spotify.com` in the user's default browser, an Edge/Chrome app window, or an installed PWA;
- keeps the tray icon, single-instance behavior, window placement (as far as the browser permits), and perhaps a native media-session/SMTC bridge;
- does not host the web player itself.

What it buys: Rustify's own runtime drops to roughly the ~2 MB host. If the user already runs Edge/Chrome, the marginal browser-process cost may be lower than a dedicated WebView2 profile. Playback, Widevine and login are handled by the browser; Free accounts work.

What it costs: the Edge app-window baseline measured in the earlier research was **732.7–754.2 MB PSS**, heavier than the v0.2 WebView2 shell, because it carries Edge's browser process, extra renderer, CDP/extension overhead, etc. A PWA may reuse an existing Edge browser process if it uses the default profile, but then it shares the user's browser state and can be affected by browser extensions/settings. Rustify loses its custom caption/upsell hiding, its bundled extension, its dedicated profile, and its tight navigation allowlist. Web API playback control is not available on Free, so control is limited to launching URLs and OS media keys/SMTC.

**Verdict:** a legitimate optional product mode, especially for users who live in Edge/Chrome and object to another Chromium process group. It is not a reliable way to reduce total RAM and should not replace the integrated WebView2 app unless "no WebView2" outranks memory and integration.

### 4.8 Wildcard: A2 — official embed player + native shell

Spotify's official Embeds/iframe API is a much smaller page than the full Web Player. In principle, a different Rustify architecture could use a native Rust UI for search/library/auth backed by the Web API, and an embedded Spotify player iframe for playback. That would still be WebView2, but the Spotify-controlled page could be far lighter.

Why this is not recommended yet:

- **Unverified Free playback:** the embed is designed for third-party websites; whether a signed-in Free account gets full tracks (rather than 30-second previews) inside a Rustify-hosted embed must be tested live. The public embed docs do not make this guarantee.
- **Legal/ToS:** Spotify's Widget Terms tightly constrain how Widgets may be displayed: they may not be edited, modified, altered, or used to create derivative works; they may not be obfuscated or have their form/format changed; and the Spotify Play Button may not be used for commercial purposes (embedding it on ad-supported sites is allowed). Building a full client replacement around an embed is not clearly within those terms; Spotify approval may be needed.
- **Large product rewrite:** native search, library, playlist, queue and auth are a new app. Auth requires registering a Spotify developer app and implementing OAuth/PKCE; Free Web API limits still apply.
- **Playback control:** the Web API player endpoints are Premium-only, so Free playback would have to be driven through the embed's limited iframe API. The documented controller methods are `loadEntity`/`loadUri`, `play`, `pause`, `resume`, `togglePlay`, `restart`, `seek`, and `destroy`, with `ready`, `playback_started`, and `playback_update` events. There are no documented next/previous-track, queue, library, or device-selection methods, and the docs' examples and event descriptions centre on podcast episodes/collections. The docs also warn that programmatic `play()` may be blocked for some browsers/users by autoplay policy.

**Verdict:** worth a small isolated spike only if H1/H2 cannot meet the memory target and the product is willing to own a native metadata UI. Do not make it the main plan on current evidence.

---

## 5. Recommended sequence

### Phase 0 — Measure the real baseline

- Re-run the v0.4 measurement matrix with the process tree broken out by WebView2 role (browser, renderer, GPU, utility/audio, utility/network, extension worker, crashpad, spare renderer). Use `GetProcessInfos`/`Get-Counter`/ETW or the historical `bench` harness.
- Specifically test hiding **while already playing** vs. starting playback **after hiding**. The two follow different `on_audio_changed` paths and should explain part of the 376 MB hidden-playing figure.
- Log state transitions: `visible`, `hidden`, `minimized`, `playing`, `parked`, `memory level`, `suspend result`.

### Phase 1 — Fix policy correctness (low risk, ship)

- Implement L1 + L3 + L4: explicit state machine; never park a playing page; minimize behaves like hidden; visible-paused parking only after idle with input wake.
- Run an A/B of **LOW-only** versus **TrySuspend-only** for hidden+paused. Pick one; do not mix memory APIs.
- Acceptance: no audio interruption in a 60-minute soak with track/ad boundaries; hidden-playing PSS no worse than foreground playing and ideally lower; paused-hidden PSS at least as good as the current LOW state; minimize path matches hide path; CPU while paused-hidden below 1% of one core.

### Phase 2 — Hibernate paused idle pages (highest impact)

- Factor `teardown_webview()` out of ProcessFailed recovery; add an `intentional_close` guard; make `create_environment` rebuild on wake.
- Implement H3 first (tray "Unload player" when paused) as the smallest test bed, then H1 (auto-hibernate hidden+paused after a configurable timeout, default 10–15 min, initially opt-in).
- Then implement H2 (visible-idle overlay) behind a separate setting if the 409 MB paused-foreground figure is a priority.
- Acceptance:
  - After hibernation, only `rustify.exe` remains (or host + native tray/overlay); no `msedgewebview2.exe` children.
  - Session/login survives at least 10 hibernate/wake cycles, including one after a WebView2 runtime update if possible.
  - Resume-to-interactive and resume-to-audible times measured and documented.
  - No crash-recovery loop, no duplicate uBOL installation, no lost window placement.
  - If Spotify does not restore the last track/position, document it in the UI and keep hibernation opt-in.
- Expected outcome: paused-hidden idle footprint approaches host-only memory; paused-foreground idle footprint drops from ~409 MB PSS to near host-only while asleep.

### Phase 3 — Active-process experiments (only if more is needed)

- Run E1 and E2 as separate, single-variable experiments on the same test page and account:
  - spare renderer flag;
  - audio-service in-process flag;
  - GPU on/off and in-process GPU (with explicit Widevine/DRM and audio checks);
  - uBOL on/off.
- Keep a flag only if it removes a process or produces a repeatable ≥10–15% PSS/private-WS reduction without changing DRM playback, audio continuity, or crash rate. Prefer dropping unsupported flags if the win is small; WebView2 updates can silently erase them.
- Revisit L6 (long-interval trim while playing) only if 60–120 minute soaks show the current no-trim policy grows materially. If tested, compare 120 s vs 5 min vs 15 min vs no trim, not just "periodic trim yes/no."

### Phase 4 — Optional architecture explorations

- A1 companion mode as a separate build/mode, evaluated on *system* memory with and without an already-running browser, not just Rustify's process tree.
- A2 embed spike only if Phases 1–2 miss the target and the product is open to a native metadata UI plus legal review.

---

## 6. Benchmark matrix for any follow-up implementation

| Scenario | What to capture |
|---|---|
| Playing foreground, 60–120 min soak with ads/track changes | Full tree PSS, private WS, private commit, process roles, CPU, audio dropouts, JS heap/DOM if available |
| Hide while playing; hide then start playing; minimize while playing | Same metrics after 1, 5, 30 min; confirm no `LOW`/suspend while playing |
| Pause foreground; wait 25 s; wait 10 min | Same metrics; UI responsiveness while paused; input wake-to-normal latency |
| Pause then hide; wait 25 s; wait 10 min | Same metrics; compare LOW-only vs TrySuspend-only |
| Hibernate then wake after 1, 10, 60 min | Host-only footprint while asleep; resume-to-interactive; resume-to-audible; login persistence; last-track/queue restoration; media-key/SMTC behavior |
| System low-memory notification | Whether app escalates to park/hibernate; whether active playback is protected |
| Session expiry / password change / runtime update | Recovery and re-login behavior after hibernate/wake |
| Minimize/restore and tray show/hide cycles (100×) | Leaks, duplicate handlers/extensions, process count drift |

Definitions to keep consistent with the historical research: full process tree including `rustify.exe` and all `msedgewebview2.exe` children tied to Rustify's user data folder; PSS via `QueryWorkingSetEx` as the primary metric; private WS and private commit separately; native `rustify.exe` reported separately so host memory is not confused with the WebView2 group.

---

## 7. What would change the conclusion

- Spotify allows Free accounts to use the Web Playback SDK, a native playback API, or a documented embed with full on-demand playback in desktop apps.
- librespot or another native client obtains a sanctioned, stable way to receive audio keys for Free accounts (currently not the case; new accounts already fail key delivery).
- A legal, widely available non-Chromium Windows engine with Widevine and a lighter footprint appears. None is known today.
- Deep hibernation proves to log users out, lose playback position, or take too long to resume; then the best realistic outcome is the parked hidden state plus policy fixes, not host-only memory.

---

## 8. Sources

**Repository files and history**

- `README.md` — v0.4.0 memory table, CPU figures, Free/Premium support, policy description.
- `app/src/memory.rs` — `TrimPolicy`, `on_hidden`, pause/hydrate logic.
- `app/src/webview.rs` — `BROWSER_ARGUMENTS`, `hide_to_tray`, `restore`, `park`/`wake`, `ProcessFailed` recovery, `on_webview_ready`.
- `app/src/app.rs` — hide/restore orchestration, timer wiring.
- `app/src/window.rs` — `WM_SIZE` minimize handling.
- `app/src/extensions.rs` — pinned uBlock Origin Lite installation.
- `git show HEAD:docs/PERFORMANCE_RESEARCH.md`, `git show HEAD:docs/PHASE-3-SPIKE.md`, `git show HEAD:docs/UBOL_INTEGRATION_RESEARCH.md` — historical v0.2 research, Widevine/Free spike, and uBOL findings. These files are deleted in the current working tree and were read from git history only.

**Spotify**

- librespot README: https://raw.githubusercontent.com/librespot-org/librespot/dev/README.md
- librespot issue #1649: https://github.com/librespot-org/librespot/issues/1649
- Spotify Web Playback SDK: https://developer.spotify.com/documentation/web-playback-sdk
- Spotify Web API — Start/Resume Playback: https://developer.spotify.com/documentation/web-api/reference/start-a-users-playback
- Spotify Embeds: https://developer.spotify.com/documentation/embeds
- Spotify Widget Terms of Use: https://developer.spotify.com/documentation/embeds/terms

**Microsoft WebView2**

- `ICoreWebView2_3` (`TrySuspend` / `Resume`): https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_3
- `ICoreWebView2_19` (`MemoryUsageTargetLevel`): https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19
- `ICoreWebView2Controller` (`Close`, `SetIsVisible`): https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2controller
- `ICoreWebView2Environment8` (`GetProcessInfos`): https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2environment8
- WebView2 process model: https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/process-model
- WebView2 browser flags warning: https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/webview-features-flags
- WebView2 `CallDevToolsProtocolMethod`: https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2

**Chromium**

- `content_features.cc` (`SpareRendererForSitePerProcess`, `AudioServiceOutOfProcess`, `NetworkServiceInProcess`): https://chromium.googlesource.com/chromium/src/+/main/content/public/common/content_features.cc
- `content_switches.cc` (`in-process-gpu`, `renderer-process-limit`, `single-process`, `disable-gpu`): https://chromium.googlesource.com/chromium/src/+/main/content/public/common/content_switches.cc
- Chrome DevTools Protocol Memory domain: https://chromedevtools.github.io/devtools-protocol/tot/Memory/

**Windows**

- `SetProcessInformation` (memory priority, power throttling/EcoQoS): https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setprocessinformation
- `MEMORY_PRIORITY_INFORMATION`: https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/ns-processthreadsapi-memory_priority_information
- `CreateMemoryResourceNotification`: https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-creatememoryresourcenotification

**CEF / Widevine**

- CEF issue #3149 — Widevine component updater support and update complexity: https://github.com/chromiumembedded/cef/issues/3149
- CEF issue #3820 — Widevine does not work out of the box in recent CEF: https://github.com/chromiumembedded/cef/issues/3820
- CEF issue #3952 — Widevine VMP/signing support: https://github.com/chromiumembedded/cef/issues/3952

---

## 9. Addendum — live process audit and flag experiments (2027-01-01, batch 2)

Method: the installed Rustify 0.4.0 binary was launched twice on the research machine (15.7 GB RAM, WebView2 runtime 159.0.4402.78) and its `msedgewebview2.exe` children were enumerated by user-data-folder path at 3 s / 10 s / 18 s / 43 s / 63 s. Chromium-flag A/B tests used Chrome for Testing 139.0.7258.68 (`--app=https://open.spotify.com`, fresh profile per run, 14 s settle, unauthenticated page; the same page and process model, minus WebView2 host bits, uBOL and the Widevine CDM broker which CfT does not spawn). Microsoft Edge, Chrome and Firefox desktop binaries are not installed on this machine, so Edge `--app` tests were not possible. No Rust toolchain is present (`cargo`/`dotnet` SDK absent; `dotnet` runtime only), so Rustify itself could not be rebuilt for flag tests. Figures are private commit (`PrivateMemorySize64`) unless labelled working set; single-run variance between identical runs was up to ±50 MB total, so only deltas larger than that are treated as signal.

### 9.1 Live Rustify process tree (paused at the player page, never played)

| Process | Private commit | Notes |
|---|---:|---|
| browser | 63.9–77.5 MB | Stable across states; working set trimmed 159 → 8.4 MB after the 30 s hydrate park |
| main renderer (cid 5) | 198.6–281.5 MB | 232 MB at 18 s; working set 347 → 130 → 16 MB between 18 s and 63 s after `LOW` |
| aux renderer cid 7 | 42.9–47.7 MB | Working set → 0.7 MB parked; **identity resolved in 9.2** |
| extension renderer cid 6 (uBOL) | 35.9–37.8 MB, then **exits** | Spawned ~1 s after install; gone by 43 s (see 9.3) |
| `media.mojom.CdmServiceBroker` (Widevine) | 67.7 MB | Spawns ~4.6 s in, when the page requests a key system; working set → 0 parked |
| gpu-process (software, `--disable-gpu`) | 19.4–20.5 MB | Still exists with `--disable-gpu` (SwiftShader/compositor in a process) |
| utility network | 14.1–16.1 MB | |
| utility storage | 8.2 MB | |
| crashpad-handler | 2.6–3.5 MB | |

Totals: 9 processes while uBOL's worker is alive, 8 after it idles out. Private commit stayed ~418 MB at 63 s while the summed working set collapsed from ~941 MB (t=18 s, first launch) to ~38 MB — `LOW` pages processes out (to standby/modified/compressed store) without reducing commit. Any resumed activity must fault it back in. This reframes the README table: "paused foreground 303.5 MB private WS" is a moment in the trim/fault-in cycle, not a stable resident size; commit (~418–545 MB) is the stable cost of keeping the session alive.

Renderer command lines (inherited, not set by Rustify) already include `--device-scale-factor=1`, `--num-raster-threads=4` and `--disable-gpu-compositing`, so DPI surface inflation is not a factor at this window/DPI.

### 9.2 The aux renderer is Spotify's invisible reCAPTCHA frame (new idea R1)

CDP target listing on the CfT instance shows exactly four targets for the player page: the page, an invisible **reCAPTCHA Enterprise iframe** (`www.google.com/recaptcha/enterprise/anchor`, `size=invisible`), Spotify's `service-worker.js`, and one blank worker. The aux renderer matches the reCAPTCHA frame: 47 MB private when freshly loaded, growing to ~91–95 MB in runs where its timed challenge execution (`anchor-ms=20000`, `execute-ms=30000`) had fired by snapshot time.

Controlled test (CDP Fetch interception aborting only `*recaptcha*`, so `enterprise.js` never loads): the iframe target disappears, **no second renderer is spawned**, the main renderer is unchanged (341.1 vs 346.4 MB control), and total private commit drops by the frame's full 47–95 MB. Aborting the script surgically is therefore the only identified way to remove this process entirely; merging it via `--disable-site-isolation-trials` merely moves its heap into the main renderer (275.8 MB, total roughly unchanged) at a real security cost — reject that variant.

Caveats, in descending order of importance:

1. **Functionality unverified with a real account.** The unauthenticated page loads and runs without `enterprise.js`, but Spotify may call `grecaptcha.execute()` on login/play actions. Blocking it could break sign-in, playback start, or degrade into challenge failures. This needs a maintainer-run Free-account test (login, play, ad break, skip) before any consideration.
2. **It weakens a protection Spotify deliberately deployed.** Silently dropping a bot-protection frame to save RAM may trip Spotify-side risk controls (the same class of concern as the uBOL/ad path). Legal/product judgment required; do not ship by default even if it works.
3. The saving is only real while the frame would otherwise be resident; parked, its working set already trims to ~0 (commit stays). R1 matters most for the *playing/foreground* state, where the frame periodically executes.

Verdict: highest-value single-process saving found (47–95 MB), highest functional risk. Classify as **experiment behind a maintainer-verified gate**, never a silent default.

### 9.3 uBOL's extension renderer is transient (E2 revised downward)

The uBOL renderer is the `--extension-process --renderer-sub-type=extension` process (cid 6). Per Chrome's extension service-worker lifecycle docs, MV3 workers terminate after 30 s of inactivity (event/API activity resets the timer), and the live audit shows exactly that: present at 3–18 s, exited by 43 s. During continuous browsing it wakes per request burst; during steady playback with no page loads it should stay dead most of the time. uBOL's *persistent* cost while parked/playing is therefore ~0 MB private; its cost is a ~36 MB transient at page-load/navigation bursts. The case for replacing uBOL with native `WebResourceRequested` filtering on memory grounds collapses — measure wake frequency during playback before revisiting. (Profile disk state, for scale: `Default/Service Worker` cache storage 48.1 MB on disk, HTTP cache 29.9 MB, Local Extension Settings 5.0 MB; profile total 116.6 MB. Disk cache size is not RAM, but the 48 MB service-worker precache is Spotify's own PWA cache.)

### 9.4 Flag A/B results (CfT, `--app` player page, private commit totals)

| Variant | Processes | Total private | Reading |
|---|---:|---:|---|
| Control (GPU on, no low-end, 4 renderers incl. two ~14 MB privates) | 10 | 542.8 MB | Baseline noise floor |
| Rustify-equivalent (`--disable-gpu --enable-low-end-device-mode`) | 8 | 418.7 MB | GPU process 126.8 → 18.6 MB private (**`--disable-gpu` validated: ~-108 MB**); main renderer 259.6 → 227.7 |
| + `--disable-features=SpareRendererForSitePerProcess` (×3 repeats) | 8 | 366–417 MB | **No effect.** cid 7 persists in all runs — it is the reCAPTCHA frame, not a spare. Spare-renderer flag idea refuted for this page |
| + `--in-process-gpu` | 6 | 407.2 MB | GPU process gone, browser +7.8 MB; net ≈ -11 MB. Marginal, crash-domain risk — not worth it |
| GPU on + low-end | 7 | 461.4 MB | GPU process 124.4 MB private but main renderer smaller (210.0) and summed WS lower; `--disable-gpu` is the right RAM-first choice, GPU-on is a CPU trade |
| `--disable-gpu` **without** low-end | 10 | 508.4 MB | Main renderer 321.9 vs 227.7 MB (**low-end mode validated: ~-94 MB** on the main renderer, plus fewer aux renderers) |
| `NetworkServiceInProcess2` enabled | 7 | 360.6 MB | Network utility eliminated; browser absorbs most of it; net within noise. Sandbox loss — reject |
| Kitchen-sink feature disables (MediaRouter, Translate, ServiceWorkerAutoPreload, OptimizationHints, InterestFeed, DnsOverHttps) | 8 | 420.0 MB | No measurable saving; these subsystems are on-demand |
| `--js-flags=--max-old-space-size=64` | 8 | 422.2 MB | No effect at load scale (main renderer unchanged); a cap would only bite during long playback at GC-thrash/OOM risk. E3 stays low priority |
| `--host-rules=MAP www.google.com 127.0.0.1` | — | no change | Bypassed by Chrome's built-in DoH resolver; host-rules is not a reliable blocking tool here (CDP Fetch / WebResourceRequested are) |

Why low-end mode saves ~94 MB: Chromium source (`v8_flag_definitions.h`) shows V8 `lite_mode` implies `jitless` and `optimize_for_size` (which itself implies `max_semi_space_size=1`). The low-end-device switch feeds this path, trading JIT code cache and heap growth for footprint. Removing the flag — sometimes suggested to fix sluggishness — would cost roughly 90 MB on the main renderer. Keep it; if UI jank is ever attributed to it, A/B locally rather than assuming.

### 9.5 Methodological warning: debug ports inflate measurements

Enabling CDP (remote-debugging-port / Fetch domain) inflated the main renderer by ~120 MB private (346 vs ~222–230 MB) with identical page/flags. The `bench` feature's remote-debugging port therefore *overstates* production renderer commit, and any heap/DOM numbers gathered through it need a production-config cross-check. Benchmarks in §6 should be run port-off for memory headlines, port-on only for target/heap inspection.

### 9.6 New findings on related surfaces

- **Spotify's own video settings are a zero-code saving (C1).** The official Video settings page documents account-level toggles — Music videos, Other videos, Canvas (short looping visuals) — that apply across all devices; video ads cannot be turned off, and Canvas may still show with Free audio ads. Disabling Canvas/music videos removes video decode/render work from the playing state (looping video frames live in renderer/GPU memory). Rustify cannot set account settings without scripting the settings page, but it can document the toggle in-app/help. Unquantified until measured while playing with the Now Playing view open.
- **Web API read endpoints are not Premium-gated; control endpoints are.** "Get Playback State" (`user-read-playback-state`) and "Get Available Devices" carry no Premium restriction in their docs, while Start/Resume, Transfer, Skip Next/Previous all state "only works for users who have Spotify Premium." A native shell could therefore *read* Free playback state for UI/tray display, but still cannot control it — reinforcing that even an embed/native-UI design (A2) cannot drive Free playback through the sanctioned API.
- **librespot is now broken for some Premium accounts too** (issues #1603, #1649 follow-ups through Aug–Nov 2026: `audio key error 0 1` on Premium accounts that never registered an eSDK v1 device). The Premium escape hatch is closing, not opening.
- **CEF #3820 is closed "not planned"** with Widevine downloaded but non-functional in the sample apps on recent CEF — the custom-Chromium path remains exactly as unattractive as §2 states.
- **Connect handoff wildcard (N1).** Spotify's own Connect documentation describes remote-controlling playback on other devices from the web player (devices you've logged into, or Cast from Chrome; pause >10 min may need reconnect). If Free web-player transfer to a speaker/phone works, Rustify could hand playback off and then hibernate locally while audio continues on the target device — the one legal way to drop to host-only memory *while music plays*. Requires a target device and a Free-account verification test; niche, but keep on the list.
- **Firefox** runs Widevine in a separate sandboxed plugin (GMP) process, so no isolation advantage either way; community memory reports blame the Spotify page itself across all browsers. No evidence Firefox-as-external-browser beats a parked WebView2 tree.
- **Spotube-style alternative sourcing** (Spotify metadata + YouTube/other audio) is not streaming Spotify audio at all, depends on unofficial metadata plugins and ToS-contested audio extraction, and inherits AGPL obligations. Recorded for completeness; rejected for this product.

### 9.7 Revised experiment queue (supersedes §5 Phase 3 ordering where they conflict)

1. **R1 account test** (maintainer, real Free account): block `www.google.com/recaptcha` via `WebResourceRequested` in a throwaway build; verify login, play, ad boundary, skip, password-change path. Only if everything works flawlessly should the product/legal question even be opened. Expected: -47 to -95 MB private while playing/foreground.
2. **C1 measurement**: playing soak with Canvas/music-videos on vs off (account setting), Now Playing view open/closed.
3. **N1 verification**: Free web-player device transfer to a hardware target, then local hibernate — does audio continue, does SMTC matter, does the 10-minute reconnect note bite?
4. Flag set is now *closed* except GPU on/off re-check on low-RAM hardware: spare-renderer, in-process-gpu, network-in-process, host-rules, V8 caps and kitchen-sink disables are measured dead ends or sandbox regressions.
5. Lifecycle work (L1–L4, H1–H3) is unchanged as the primary roadmap; this batch only strengthens its premise by showing commit (~418 MB parked) — not working set — is what hibernation actually reclaims.

---

## 10. Addendum — pressure/freeze null results and OS priority audit (2027-01-01, batch 3)

### 10.1 Chromium memory-pressure and lifecycle APIs do not shrink this page (L7 closed)

Measured on the CfT instance via CDP (`Performance.getMetrics`, identical flags throughout):

- Baseline (idle, unauthenticated player page): JS heap used 42.3 MB / total 45.6 MB, 3,762 DOM nodes, 9 documents (page + frames), ~3,000 event listeners. The page's JS-heap ceiling at idle is therefore ~42 MB; even a perfect purge cannot save more than that, and any resumed activity refills it.
- `Memory.simulatePressureNotification` (`critical`): heap 42.3 → 42.4 MB. **No effect.** V8's memory reducer does not release heap for this page on simulated pressure (the historical ~77.5 MB heap was a *playing* state; at idle there is little to give back).
- `Page.setWebLifecycleState` → `frozen`: heap 42.3 → 41.4 MB, total heap 45.6 → 43.1 MB. Freezing is a CPU measure, as documented — it does not release memory. `discarded` is not reachable through CDP (`Unidentified lifecycle state`); tab discarding is a browser-internal decision under memory pressure, not something a WebView2 host can invoke directly. The sanctioned host-level equivalents remain `TrySuspend` (freeze-like) and controller teardown (discard-like, §4.3).

L7 (force GC/pressure purge before parking) is closed as a dead end for this page. The one mid-test curiosity — main-renderer private commit falling to 159.6 MB in the final snapshot after the lifecycle manipulations, the lowest seen — is within the observed run-to-run variance and had fully refilled heap metrics, so it is not evidence of a purge effect.

### 10.2 OS priority audit: Chromium already manages renderer priority; minimize is a blind spot

Per-process priority classes on the live Rustify tree (`GetPriorityClass`), across three window states driven by posted window messages:

| State | Main renderer | reCAPTCHA renderer | GPU process | uBOL extension renderer | Main-renderer working set |
|---|---|---|---|---|---|
| Visible | NORMAL (0x20) | NORMAL | **ABOVE_NORMAL (0x8000)** | IDLE (0x40) | 327–410 MB |
| Minimized (`SC_MINIMIZE`) | NORMAL — unchanged | NORMAL | ABOVE_NORMAL | IDLE | 407 MB — unchanged |
| Hidden to tray (`WM_CLOSE` → hide) | **IDLE (0x40)** | **IDLE** | ABOVE_NORMAL (unchanged) | IDLE | 62–164 MB within 4–5 s |

Readings:

- Chromium itself drops renderer processes to IDLE priority class when the WebView2 controller is hidden — Rustify gets this for free from `SetIsVisible(false)`. It does **not** do so for CPU-throttling/EcoQoS in any observed state (the GPU process stays ABOVE_NORMAL even hidden), so a host-applied `ProcessPowerThrottling`/`ProcessMemoryPriority` nudge (L5) remains available and non-duplicative, with the caveat from §4.4 to never apply it while playing. (Direct `GetProcessInformation` queries for memory-priority/power-throttling state returned unexpected values in this audit — treated as inconclusive tooling, not evidence; the priority-class data above is solid.)
- **Minimize is a total blind spot, confirmed at OS level:** posting `SC_MINIMIZE` changes no priority class and no working set, because nothing calls `SetIsVisible(false)` on minimize (F3). The minimized window keeps full foreground renderer treatment indefinitely. L3 (treat minimize as hidden) is thereby promoted from "consistency fix" to measured waste.
- The uBOL extension renderer sits at IDLE priority even while alive — Chromium already deprioritizes it; combined with its 30 s exit (§9.3), uBOL's runtime cost is negligible in every state except navigation bursts.

### 10.3 Implementation-readiness notes (from code audit)

- Rustify's host implements **no SMTC** (`SystemMediaTransportControls` absent); media keys/session come from the page's Media Session inside the renderer. Hibernate (§4.3) therefore loses hardware media keys exactly as predicted — there is no host-side session to fall back on.
- No process-priority, working-set-trim, or memory-notification APIs are used anywhere today.
- The `windows` crate features already include `Win32_System_Threading`, so `SetProcessInformation` (L5) needs no dependency change. `CreateMemoryResourceNotification` lives in `Win32_System_Memory`, which is not yet enabled — one feature flag to add when L5's pressure escalation is built.
- `TrySuspend` remains entirely unused in the codebase (F4 stands); nothing in the current handler registration blocks adding it behind the §4.2 single-policy choice.

---

## 11. Addendum — page census, allocator retention, and closed flag avenues (2027-01-01, batch 4)

### 11.1 Page census (CDP, idle unauthenticated player page)

- Frame tree: the main `open.spotify.com` document plus subframes that are `about:blank` placeholders at census time; the DOM contains exactly three `<iframe>` elements — the reCAPTCHA Enterprise anchor (§9.2) and two empty-`src` frames. There are no other cross-origin frames on the idle page, so the reCAPTCHA renderer really is the only auxiliary renderer to eliminate.
- 56 `<img>` elements, 0 `<video>` elements, ~3,762 DOM nodes at idle. The unauthenticated shell is not DOM-heavy; DOM/image suppression schemes would chase single-digit MB at idle (playing state with populated lists will differ, but the SPA virtualizes).
- `performance.memory`: JS heap used 66 MB / total 68 MB against a **259 MB heap limit** — the low-end/lite-mode path caps the V8 heap at ~256 MB on this configuration. This explains why `--max-old-space-size=64` did nothing measurable (§9.4): the binding constraint is Chromium's own limit logic, and Spotify's idle heap sits far below either cap.

### 11.2 `about:blank` does not reclaim commit — H4 is dead, H1 strengthened

Measured unload/reload cycle on the CfT instance (private commit):

| Moment | Total private | Main renderer |
|---|---:|---:|
| Spotify loaded | 364.9 MB | 217.0 MB |
| After navigate → `about:blank` (+4 s) | 450.7 MB | 352.3 MB |
| `about:blank` (+10 s) | 343.9 MB | 244.6 MB |
| Back to Spotify (+1 s / +9 s) | 475.1 / 482.3 MB | 276.8 / 281.7 MB |

Navigating away destroys the document but **not the renderer's committed allocator arenas** — PartitionAlloc/V8 arenas are retained by the still-living renderer process, so private commit does not fall (it wobbles upward from allocator churn), and a reload lands *above* the original footprint. The reCAPTCHA renderer does exit on blank navigation, but that is the only saving, and it is obtainable directly (§9.2). Conclusion: intermediate "unload to blank page" hibernation (H4) does not work as a memory measure on modern Chromium. Only process teardown — `Controller.Close()` (H1) — reclaims commit. This also retroactively explains why §9.1's parked state keeps ~418 MB commit: nothing short of process death gives it back. Reload-to-title after blank was 1.3 s from the warm profile cache (CDP-inflated build; a cold `Close()`/recreate cycle will be slower and must be timed separately per §6).

### 11.3 Remaining flag avenues closed by measurement

- `--renderer-process-limit=1`: no effect in app mode — the reCAPTCHA renderer still spawns (94.7 MB). Dead end.
- Window size 3840×2160 and `--force-device-scale-factor=2`: main renderer within noise of the 1280×800 baseline (213–235 MB across sizes, vs the ±50 MB run variance). Raster-surface inflation is negligible under `--disable-gpu` at these sizes. Dead end.
- The flag space is now exhaustively covered for this page: every tested switch is either validated-keep (`--disable-gpu`, `--enable-low-end-device-mode`), measured-neutral (spare renderer, kitchen-sink disables, V8 cap, host-rules, process limit, window/DPI), or rejected-on-security (site isolation off, network/GPU in-process, in-process CDM). No further flag research is warranted; remaining gains are lifecycle (H1/L1–L4), the gated R1 experiment, and the C1/N1 verifications listed in §9.7.

### 11.4 Net effect on the roadmap

Nothing in batches 2–4 weakens the §5 sequence; three items sharpen: (1) L1/L3 move from policy hygiene to measured waste (minimized window burning foreground-class memory indefinitely, §10.2); (2) H1 is the *only* mechanism that reclaims the ~418 MB parked commit, and H4-style half-measures are now measured ineffective (§11.2); (3) R1 (reCAPTCHA frame, 47–95 MB while active) joins the queue as the largest single-process saving available without touching the lifecycle, gated on a real-account functionality test and a product decision about defeating a deliberate bot-protection frame.

---

## 12. Addendum — discard-path and platform-feature dead ends (2027-01-01, batch 5)

- **Chromium tab discarding is not a host-usable mechanism here.** With `--enable-features=WebContentsDiscard` forced on and three simulated critical memory-pressure notifications, nothing was discarded (total private 398.3 → 426.7 → 432.7 MB, i.e. noise). Simulated CDP pressure does not reach the TabManager discard path, the only thing being discarded would be the app's sole WebContents, and the feature is disabled by default off Android in Chromium source (§10.1). Whatever internal discarding Edge performs for multi-tab browsing does not transfer to a single-WebView host; §4.3's explicit `Close()` hibernate remains the discard equivalent.
- **Edge Efficiency Mode / Sleeping Tabs policies do not apply to WebView2 hosts.** Those are Edge-browser features (increasingly policy-driven in recent Edge); there is no WebView2 API to enroll a controller in sleeping-tabs. `TrySuspend` plus `MemoryUsageTargetLevel` are the WebView2-native equivalents, already covered in §4.2. (Secondary-source confidence on the policy details; the inapplicability to WebView2 follows from the primary API surface.)
- **Spotify PWA manifest is not at `/manifest.json`** (404). A1 should not assume a standards-manifest installable PWA at that path; browser `--app` mode on the player URL remains the companion-mode vehicle described in §4.7.
- **No Edge/Chrome/Firefox desktop binary exists on the research machine** (§9), and no Rust toolchain either. All remaining empirical items (R1/C1/N1 account tests, TrySuspend A/B, low-RAM hardware GPU check) require either a maintainer Free account or a Rust build environment — they are queued, not blocked on further literature research.
