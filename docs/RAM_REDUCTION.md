# Rustify RAM reduction — log

**Branch:** `memory-reduction` · **Goal:** reduce RAM as much as possible without making the app worse to use. One change at a time, largest expected saving first; keep only if the saving re-measures real and the checklist below survives.

**Research base:** `docs/FREE_ACCOUNT_MEMORY_RESEARCH.md` (engine must stay WebView2 for Free accounts; lifecycle is the lever).

**How to read this log:** per attempt — change + why, sources, commands run, RAM before/after, test results, kept/reverted. Full per-state before/after numbers in §3 (baseline) and each attempt's Measurement. Commands below assume the MSVC environment: `"C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"` then `%USERPROFILE%\.cargo\bin\cargo.exe` (rustup + VS Build Tools were installed for this work; neither existed on the machine before).

**Commits:** `a78a66b` (Attempt 0) → `5390dc9` (Attempt 1) → `e8c147a` (Attempt 2) → `5033e6a` (Attempt 3) → `ce7fa3f` (Attempt 4) → `45c45ab` (Attempt 5) → `d7be164` (log backfill) → `dc6c02c` (§5 live session). Shipped in **Rustify v0.4.1**. The deleted `bench/**`, `spike/**`, `docs/PERFORMANCE_RESEARCH.md` etc. in `git status` predate this work and were deliberately never staged.

**Status at last entry:** Attempt 5 KEPT; loop stopped because the remaining candidates are all judged <2% or negative (see "Remaining ideas" in Attempt 5's follow-ups and the research doc §11.3/§12) — i.e. the stop rule (last three ideas each <2%) was met on paper for the flag/trim family, and every significant lifecycle state now has a measured mechanism.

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
- Commands: `powershell -ExecutionPolicy Bypass -File bench\memory\baseline-run.ps1 -LongIdleSeconds 60` (installed v0.4.0); minimize-from-unparked driven by posted `SC_MINIMIZE` (0x0112/0xF020) + `measure-tree.ps1` snapshots.
- **Verdict:** Kept (tooling only).

### Attempt 1 — Lifecycle policy fix: never park while playing; minimize ≡ hidden
- **Why:** hide-to-tray applied `LOW` unconditionally (even during playback, contradicting the documented policy and risking audio faults + the measured hidden-playing regression); minimize did nothing at all (baseline: minimized+5 s PSS 640 → 635 MB). Research: `FREE_ACCOUNT_MEMORY_RESEARCH.md` §3 F1/F3, §10.2; Microsoft `TrySuspend` sample treats `SIZE_MINIMIZED` like hidden.
- **Sources:** `FREE_ACCOUNT_MEMORY_RESEARCH.md` §3/§10.2 (live priority-class audit: minimized = no change at OS level); `README.md:115` documented policy; `memory.rs:5-13` module invariant.
- **Change:**
  - `memory.rs`: `TrimPolicy` gains `hidden`; `on_hidden`/`on_minimized` return `Park` only when paused (immediate), `None` while playing; pause-while-hidden parks immediately (was: erroneous fresh debounce + duplicate park); page-load while hidden+paused parks immediately; `poll`/`next_deadline` inert while playing *or* hidden; `on_unminimized` = `on_shown`.
  - `webview.rs`: `hide_to_tray` no longer applies LOW (visibility only); new `set_visible()` shared by hide/restore/minimize; `restore_from_minimize()` = visible + bounds re-assert.
  - `window.rs`: `WindowEvents.minimized/unminimized` fired on `WM_SIZE` transitions (restore fires before the size-dedup early-return).
  - `app.rs`: `Core.minimized` mirror; `on_minimized`/`on_unminimized` (wake NORMAL before visible); `hide_to_tray` applies the policy action; `on_page_loaded` applies its action.
- **Expected saving:** minimized state from ~635 MB PSS (no-op) toward parked levels (~150–400 MB depending on pause state); hidden-while-playing PSS regression (README: 376 vs 285.5 MB) removed by not paging an active renderer. No effect on foreground playing.
- **Tests added:** `hidden_while_playing_never_parks`, `pause_while_hidden_parks_immediately`, `play_while_hidden_wakes`, `minimized_while_playing_does_not_park`, `minimized_while_paused_parks_and_unminimize_wakes`, `page_loaded_while_hidden_parks`; `hidden_then_shown_wakes_and_rearms` rewritten; `shown_while_paused_rearms_pause_deadline` updated.
- **Commands:** `cargo test --manifest-path app\Cargo.toml` (37/37); `cargo build --release`; `powershell -ExecutionPolicy Bypass -File bench\memory\ab-scenarios.ps1 -ExePath .\app\target\release\rustify.exe`. Junction `app\target\release\extensions` → installed uBOL dir created so the local build finds the pinned extension.
- **Measurement:** foreground unparked PSS 716 MB → **minimized +5 s 403 MB (−44 %, baseline minimize was a no-op: 640 → 635 MB)** → minimized +15 s 409 MB → restored +5 s 551 MB (faults back in after wake) → hidden-to-tray +15 s 61 MB PSS (9 procs, uBOL worker exited) → shown-again +5 s 226 MB. Log confirms sequencing: minimize → `memory=low/park (policy)` at 11.6 s, unminimize → `memory=wake`, hide → park, second-instance show → wake. Page load, custom caption, minimize/restore, tray hide/show all functional in the same run. Playing-while-hidden COM sequencing is unit-tested at policy level; no playback interaction was available in the harness (noted honestly).
- **Verdict:** **KEPT.** Real saving in minimized state, correctness fix for hidden-playing (no LOW on an active renderer), no checklist regression observed.

### Attempt 2 — TrySuspend for tray-hidden+paused (hybrid with LOW)
- **Why:** `LOW` keeps page timers running (resident creeps back: baseline hidden PSS 154 → 171 MB). `TrySuspend` (on `ICoreWebView2_3`, webview2-com 0.39.1 — verified via docs.rs/Learn) freezes timers/animations; requires invisible controller and paused page; sets LOW/NORMAL internally; must not be mixed naively with level calls.
- **Sources:** Microsoft Learn `ICoreWebView2_3` (TrySuspend/Resume/IsSuspended preconditions, auto-resume) and `ICoreWebView2_19` ("choose either… not advisable to mix"); docs.rs `webview2-com 0.39.1` `ICoreWebView2_3` + `TrySuspendCompletedHandler` callback signatures.
- **Change:** `WebViewHost::suspend()` = LOW trim first (a frozen renderer cannot run its own purge — measured), then `TrySuspend` with completion handler (success → `suspended=true`; any failure → LOW fallback). `wake()` syncs via `IsSuspended` query, then `Resume()` if suspended else NORMAL. Visible/minimized park stays LOW-only (suspend impossible while visible, and LOW trims fastest at short horizons). Tray-hidden park routes to `suspend()`. Suspended flag reset on teardown/recreate.
- **Commands:** `cargo test` (37/37); `cargo build --release`; `ab-scenarios.ps1` ×3 variants (suspend-only, LOW→suspend, final routing); dedicated CPU run: launch, `WM_CLOSE` to tray, summed `Get-Process.CPU` at +10/+40/+70 s.
- **Measurement (release):** suspend-only first cut: minimized +5 s PSS 641 MB (worse than LOW's 403) but hidden +15 s 11.5 MB. Final routing: minimized (LOW) 700 → 381 MB +5 s; tray-hidden (LOW+suspend) +15 s **PSS 11.5 MB / privWS 4.7 MB** (LOW-only was 61 MB PSS); suspended-hidden CPU delta **0.00 s over 60 s** (10.05 → 10.00 → 10.00 cumulative sec); PSS at hidden +40 s 11.3 MB, +70 s 20.5 MB (vs LOW creep 154 → 171 MB). Logs: `suspend=ok`/`resume=ok` on both paths, no fallbacks triggered.
- **Verdict:** **KEPT.** Tray-hidden idle drops from ~150 MB PSS to ~11 MB and stops creeping; wake latency unchanged (Resume is near-instant vs multi-second reload).

### Attempt 3 — Hibernate: close controller+environment when hidden+paused idle (opt-in auto + manual tray unload)
- **Why:** parked/suspended states still hold ~450 MB private commit — only process teardown reclaims it (research §11.2: `about:blank` does not; allocator arenas die with the process). This is the largest remaining lever.
- **Sources:** `FREE_ACCOUNT_MEMORY_RESEARCH.md` §4.3/§9.1/§11.2 (commit vs working-set analysis; `Close()` semantics per Microsoft `ICoreWebView2Controller` docs); `ICoreWebView2Environment8::GetProcessInfos` for process lifetime (docs.rs 0.39.1).
- **Change:**
  - `memory.rs`: `MemoryAction::Hibernate`; `hibernate_after` config armed only while hidden+parked+paused (play/show disarm); `poll` fires it only in the hidden branch; hidden deadline = hibernate due only.
  - `webview.rs`: `teardown_webview()` extracted (shared by ProcessFailed recovery and hibernate; also clears process-failed handler and `suspended`); `hibernate()` sets `intentional_close` *before* `Close()` and kills/gates every auto-recreate path (ProcessFailed early-return, env-create and controller-create completions drop late results, `schedule_env_recreate_attempt` + timer bail while intentional); `rebuild()` resets the recreate budget, guards double-create via `rebuild_in_flight` (cleared on ready/failure/exhaustion); `set_bounds` always records size so a rebuild creates at current size.
  - `app.rs`: `Hibernate` action wired; `unload_player()` refuses while playing or quit-latched, hides to tray first when visible; `restore()`/`on_unminimized()` rebuild when hibernated (suspension still resumes normally); quit kills the env-recreate timer too; settings loaded at startup into the policy + logged.
  - `config.rs`: new sibling `settings.txt` (`hibernate_after_sec`, default 0 = auto off; atomic write; field-fallback parse; `window.txt` untouched).
  - `tray.rs`: "Unload player" menu item (id 3) — always enabled; the app layer refuses with a log while playing.
- **Commands:** `cargo test` (42/42: 3 new policy tests + 2 settings tests); `cargo build --release`; `powershell -ExecutionPolicy Bypass -File bench\memory\hibernate-scenarios.ps1 -ExePath .\app\target\release\rustify.exe` (temporary `hibernate_after_sec=8` in `settings.txt`, removed afterward; quit driven via registered `Rustify.QuitInstance` message).
- **Measurement (release):** foreground 742 MB PSS → hidden+3 s (suspended) 492 MB → hidden+13 s **hibernated: 1 process, PSS 5.7 MB, privCommit 2.8 MB, privWS 1.9 MB** (vs ~450 MB commit suspended / ~150 MB PSS LOW-parked). Show → rebuild: page_load finished ~1.0 s after the restore call (warm profile; rebuild itself ~0.2 s env + navigation; the 25 s pause-debounce had not yet armed at snapshot). Log shows clean uBOL reinstall (`ublock_install_ok`), no `process_failed` resurrection, no recreate storm. Second hide → hibernate again; **quit posted while hibernated exits cleanly** (15 s budget, exited immediately), no zombie recreation. `suspend=ok` on the tray path; auto-hibernate fired at hide+~8 s from the park (`hibernate=complete` at 19.5 s uptime vs suspend at 11.5 s).
- **QoL cost (explicit):** while hibernated there is no media session (media keys dead, page gone) until rebuild; resume is a page reload (~1 s to load here, longer on cold/slow machines) and Spotify-side last-track/position restore is unverified. Auto-hibernate ships **off by default**; the tray unload is the explicit opt-in.
- **Not tested (honest list):** tray "Unload player" by mouse (no UI automation here; logic refused/allowed paths code-reviewed only); real-account login persistence across cycles (this profile loads paused; session survival after rebuild unverified with a live account); playback→pause→hibernate and playback-state restore; 100× cycle soak; visible-idle overlay (H2) — not built, manual unload covers the need without a fake "sleeping" page.
- **Verdict:** **KEPT** (opt-in default off). Largest single saving found: ~450 MB commit → ~3 MB in the idle-hidden state.

### Attempt 4 — OS memory priority for suspended webview processes
- **Why:** while tray-hidden+paused the Chromium tree holds ~450 MB commit. Even suspended, under system RAM pressure the OS may keep its pages — or fault-snatch others'. Lowering its pages' priority (`SetProcessInformation(ProcessMemoryPriority)`, Microsoft's documented pattern for background work) makes the memory manager evict this tree first; restored to NORMAL on wake. Applied only from the suspend path (paused+hidden, never playing).
- **Sources:** Microsoft Learn `SetProcessInformation` + `MEMORY_PRIORITY_INFORMATION` (values 1–5; trim-order semantics); docs.rs 0.39.1 `ICoreWebView2Environment8::GetProcessInfos`, `ICoreWebView2ProcessInfoCollection::{Count,GetValueAtIndex}`, `COREWEBVIEW2_PROCESS_KIND_*` (BROWSER/RENDERER/GPU/UTILITY constants).
- **Change:** `WebViewHost::apply_memory_priority(low)` enumerates `ICoreWebView2Environment8::GetProcessInfos` (docs.rs-confirmed `Count`/`GetValueAtIndex` + `Kind`/`ProcessId`), skips the browser process (control plane, stays NORMAL), sets LOW (2) on success / NORMAL (5) on wake for renderer+GPU+utility PIDs, tracking `lowered_pids` so wake only restores when something was lowered. Free-function form reused from the async `TrySuspend` completion handler. Access mask corrected to `PROCESS_SET_INFORMATION` after the first run denied all 8 calls (query-limited insufficient cross-process).
- **Commands:** `cargo test` (42/42); `cargo build --release` ×2 (first run with `PROCESS_QUERY_LIMITED_INFORMATION` → `mempri=low ok=0 fail=8`, corrected to `PROCESS_SET_INFORMATION`); `ab-scenarios.ps1`.
- **Measurement (release):** unpressured totals deliberately unchanged (minimized 726 → 385 MB, hidden+suspend 11.5 MB PSS — priority only matters under pressure, which this 15.7 GB machine does not exert). Mechanism verified live in the log: `mempri=low ok=6 fail=0` (6 non-browser processes; browser correctly excluded), `mempri=normal ok=6 fail=0` on wake; correct restore-before-Resume ordering. Its value is exactly the low-RAM-machine case where the user feels the 450 MB commit.
- **Verdict:** **KEPT.** Zero idle cost when unpressured, correct state pairing (restore gated on `lowered_pids`), no checklist impact.

### Attempt 5 — Visible-idle sleep (opt-in): suspend the paused foreground player after true idle
- **Why:** the paused-foreground state is the largest remaining resident footprint (~409 MB PSS per README; ~328–480 MB on this tool after LOW). `TrySuspend` needs an invisible controller, so the window must give up its page view — a QoL cost to rebuild by setting, not a silent default.
- **Sources:** Microsoft Learn `ICoreWebView2_3` (suspend requires invisible; auto-resume on visible — here exploited via explicit input-wake); research §4.2/§11.2 (visible-paused is the state LOW barely helps and TrySuspend cannot reach while visible).
- **Change:** new `sleep_after_sec` setting (sibling key, default 0 = off). Policy: park (LOW) arms a sleep deadline from that moment; on expiry → `Sleep` action (host hides controller + suspends; timers freeze so resident collapses and cannot creep; mempri LOW applies via the suspend path). Wake: any input message (`WM_LBUTTONDOWN/RBUTTONDOWN/MBUTTONDOWN/XBUTTONDOWN/KEYDOWN/SYSKEYDOWN/SETFOCUS`) notifies the app *before* standard handling — `on_user_input` wakes (Resume + NORMAL + mempri restore + re-present) so the click/keystroke lands on a live page; play/show/minimize/hide all end sleep cleanly (policy invariants updated in `on_audio_changed`/`on_hidden`/`on_shown`/`poll`).
- **Commands:** `cargo test` (44/44: 2 new policy tests — sleep+input-wake cycle, disabled-by-default/play-cancels); `cargo build --release`; `powershell -ExecutionPolicy Bypass -File bench\memory\sleep-scenarios.ps1 -ExePath .\app\target\release\rustify.exe` (temporary `sleep_after_sec=10`, removed afterward; wake via posted `WM_LBUTTONDOWN`).
- **Measurement (release):** t=11 s 724 MB PSS → t=35 s post-park 329 MB → t=47 s just-slept 427 MB (frozen-renderer lag, the same effect measured in Attempt 2) → **t=67 s sleeping: 18.4 MB PSS / 12.6 MB privWS / 465 MB commit** → posted click wakes (`mempri=normal`, `resume=ok`, `memory=wake`) → +3 s 277 MB PSS, page alive. Log timing exact: park 31.5 s, sleep requested 41.5 s (10.0 s later), wake on input.
- **QoL cost (explicit):** the page visually disappears while the native window remains (black window until input). Opt-in default off via `sleep_after_sec`; the commit saving needs hibernate for full reclaim (sleep keeps the session — wake is instant, no reload, media keys return on Resume).
- **Verdict:** **KEPT** (opt-in default off). Paused-foreground resident: ~330–480 MB PSS → ~18 MB while asleep, with input-instant wake.

### Follow-ups considered and rejected (each <2% or negative — the loop's stop rule)
- **Periodic trim while playing (research L6):** refused by design — documented audio-interruption risk; historical 120 s pulse also refilled (research §3 F5). Expected saving <2% of playing PSS, QoL cost negative.
- **Chromium flag tweaks (E1/E3):** all measured dead ends or sandbox regressions on the live page (research §9.4, §11.3): `--spare-renderer` off, `--in-process-gpu`, network-in-process, V8 heap caps, `--host-rules`, renderer-limit, window/DPI. `--disable-gpu` and `--enable-low-end-device-mode` (already shipped) were re-validated as the keepers.
- **ReCAPTCHA-frame block (R1):** 47–95 MB while active (research §9.2) — above 2% but gated: unverified against a real account's login/play paths and removes a deliberate bot-protection frame. Left as a documented experiment, not shipped.
- **CDP memory purge / pressure simulation (L7):** measured null (heap 42.3 → 42.4 MB under `critical` pressure simulation; freeze frees ~1 MB — research §10.1).
- **Embed/mini-player shell (A2):** unverified Free full-track support + Widget Terms constraints + full product rewrite (research §4.8).

---

## 5. Live logged-in session — playing-state measurements (2027-01-01)

Build: branch `memory-reduction` at `d7be164`; release exe launched as PID 11144. The user logged in and controlled playback personally; credentials were never handled by the agent. Headline numbers use `bench/memory/measure-tree.ps1` (relative same-tool comparisons; read the §2 PSS caveat).

**Startup → play.** Log: `audio=paused` at 0.2 s, hydrate park at 32.4 s (`memory=low`/`memory=park (policy)`), then user pressed play → at 41.4 s exactly `memory=normal ok`, `memory=wake (policy)`, `audio=playing`. The policy wake on play fired in the same millisecond as the audio transition.

**Playing, foreground (two samples ~6 s apart):**

| Sample | Procs | PSS | Private WS | Private commit |
|---|---:|---:|---:|---:|
| 1 | 10 | 546.3 MB | 401.1 MB | 536.2 MB |
| 2 (+6 s) | 10 | 528.8 MB | 384.0 MB | 515.2 MB |

Per-process (sample 1): main renderer cid 5 — PSS 240.7 MB, privWS 204.6 MB, commit 271.1 MB; browser — PSS 120.5 MB; Widevine CDM broker — PSS 83.9 MB; GPU (software) — 36.1 MB PSS; reCAPTCHA aux renderer cid 9 — 21.2 MB PSS; audio service present only while playing (7.8 MB commit); uBOL extension renderer already exited. Cumulative WebView2 CPU counter read 23.45 s for the whole tree since launch (startup-inclusive, so not a playing rate).

**Hidden to tray while playing (the Attempt 1 bug case, live):** at 70.3 s the log shows only `close_button_hidden` — **no `memory=low`, no `suspend`**. Snapshot: PSS 529.8 MB, privWS 386.4 MB, commit 517.0 MB — statistically unchanged from foreground playing, and no `audio=paused` was logged until the user paused ~33 s later, i.e. playback continued through the hide with the renderer at NORMAL. (On v0.4.0 this same hide applied LOW to the active renderer.)

**Pause while tray-hidden:** at 103.7 s one timestamp carries the whole chain — `audio=paused` → `memory=low` → `suspend=requested` → `memory=park (policy)` → `suspend=ok` → `mempri=low ok=7 fail=0`. No 25 s debounce while hidden (by design). Snapshots: **PSS 14.9 MB, privWS 8.6 MB** immediately, and PSS 15.5 MB / privWS 9.0 MB after +20 s (no creep), with private commit stable at ~491 MB — the session alive but resident-free, exactly the Attempt 2/4 design point. (Hibernate would reclaim the commit too; it is off by default.)

**Not measured in this session:** a same-account A/B against the unmodified v0.4.0 binary while playing (the original binary was not re-run logged-in); per-core playing CPU rate (only cumulative counters were read); resume-from-suspend latency with a real click later than the harness's posted message. Paused-state A/Bs remain Attempts 1–5 above.
