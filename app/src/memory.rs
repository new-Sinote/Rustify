//! Memory-usage policy for the WebView2 host.
//!
//! Adapted from upstream's trim timings (hydrate 30 s, pause-debounce 25 s)
//! with the Phase 3 decisions applied:
//! - Park (`MemoryUsageTargetLevel::LOW`) only when paused: after the
//!   pause debounce while visible, immediately when hidden+paused
//!   (hydrate counts as paused: no audio has played yet). Hidden or
//!   minimized while playing never parks.
//! - Wake (`NORMAL`) on show/unminimize and on playback start.
//! - **No periodic trim while actively playing.** There is deliberately no
//!   periodic deadline at all: dues exist only while paused, and a play
//!   transition cancels every pending due. (Upstream/Reworked fired an
//!   unconditional 120 s Normal-pulse→Low trim even during playback; the
//!   Phase 0 baseline log shows that behaviour, and it is intentionally
//!   not carried over.)
//!
//! The policy is pure time/event logic (`Instant` passed in) so it is unit
//! testable without a window or WebView. The app drives it from `WM_TIMER`
//! (see `app.rs`): poll on timer fire, re-arm for `next_deadline()`, and
//! never arm a timer once the quit latch is set.

use std::time::{Duration, Instant};

/// `WM_TIMER` id used for memory-policy deadlines.
pub const TIMER_ID: usize = 1;

pub const HYDRATE_DELAY: Duration = Duration::from_secs(30);
pub const PAUSE_DEBOUNCE: Duration = Duration::from_secs(25);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryAction {
    /// Nothing to do.
    None,
    /// Set `MemoryUsageTargetLevel::LOW` (paused/hidden only).
    Park,
    /// Set `MemoryUsageTargetLevel::NORMAL` (show/play).
    Wake,
    /// Tear the webview down entirely (hidden+paused idle timeout or
    /// explicit user unload). The app rebuilds it on show.
    Hibernate,
    /// Visible-idle sleep: controller becomes invisible and the
    /// webview suspends (paused foreground, no input for the
    /// configured stretch). Input or show wakes it.
    Sleep,
}

#[derive(Debug, Default)]
pub struct TrimPolicy {
    playing: bool,
    parked: bool,
    /// Window is not presentable: hidden to tray or minimized. While
    /// playing this only suppresses parking (visibility is the app's
    /// concern); while paused it parks immediately.
    hidden: bool,
    hydrate_due: Option<Instant>,
    pause_due: Option<Instant>,
    /// Auto-hibernate delay while hidden+parked; `None` = off (the
    /// explicit tray unload still works). Set from user settings.
    hibernate_after: Option<Duration>,
    hibernate_due: Option<Instant>,
    /// Visible-idle sleep delay while paused+visible+parked;
    /// `None` = off. Input (or play/show) wakes a sleeping player.
    sleep_after: Option<Duration>,
    sleep_due: Option<Instant>,
    /// True while the visible-idle sleep is applied. Distinct from
    /// `hidden`: the window stays visible; only the controller hides.
    sleeping: bool,
}

impl TrimPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(dead_code)] // Phase 4 tray label / diagnostics.
    pub fn playing(&self) -> bool {
        self.playing
    }

    #[allow(dead_code)] // Phase 4 tray label / diagnostics.
    pub fn parked(&self) -> bool {
        self.parked
    }

    /// Window is hidden-to-tray or minimized (not presentable).
    #[allow(dead_code)] // diagnostics/tests.
    pub fn hidden(&self) -> bool {
        self.hidden
    }

    /// Configure (or disable) auto-hibernate while hidden+parked.
    /// Arming from the current state happens here so toggling the
    /// setting while already hidden behaves immediately.
    pub fn set_hibernate_after(&mut self, now: Instant, after: Option<Duration>) {
        self.hibernate_after = after;
        self.hibernate_due = None;
        self.arm_hibernate(now);
    }

    /// Arm the hibernate deadline iff every precondition holds.
    fn arm_hibernate(&mut self, now: Instant) {
        if let Some(after) = self.hibernate_after {
            if self.hidden && self.parked && !self.playing {
                self.hibernate_due = Some(now + after);
            }
        }
    }

    /// Configure (or disable) visible-idle sleep. When enabling while
    /// already parked+paused+visible, the idle clock starts now.
    pub fn set_sleep_after(&mut self, now: Instant, after: Option<Duration>) {
        self.sleep_after = after;
        self.sleep_due = None;
        self.arm_sleep(now);
    }

    /// Arm the sleep deadline iff paused, visible (not hidden or
    /// already sleeping), and parked at LOW.
    fn arm_sleep(&mut self, now: Instant) {
        if let Some(after) = self.sleep_after {
            if !self.hidden && !self.sleeping && self.parked && !self.playing {
                self.sleep_due = Some(now + after);
            }
        }
    }

    /// User input (mouse/keyboard/focus) while sleeping: wake the
    /// player and restart the idle clock from now.
    pub fn on_input(&mut self, now: Instant) -> MemoryAction {
        if !self.sleeping {
            return MemoryAction::None;
        }
        self.sleeping = false;
        self.parked = false;
        self.sleep_due = None;
        self.pause_due = Some(now + PAUSE_DEBOUNCE);
        MemoryAction::Wake
    }

    /// True while visible-idle sleep is applied.
    pub fn sleeping(&self) -> bool {
        self.sleeping
    }

    /// WebView finished loading a page: schedule the hydrate park in case
    /// nothing starts playing (a login page never plays audio). While
    /// hidden+paused there is nothing to wait for: park immediately.
    pub fn on_page_loaded(&mut self, now: Instant) -> MemoryAction {
        if self.playing {
            return MemoryAction::None;
        }
        if self.hidden {
            self.hydrate_due = None;
            self.pause_due = None;
            if self.parked {
                return MemoryAction::None;
            }
            self.parked = true;
            self.arm_hibernate(now);
            return MemoryAction::Park;
        }
        self.hydrate_due = Some(now + HYDRATE_DELAY);
        MemoryAction::None
    }

    /// Audio-playing state changed. Returns `Wake` only on a transition
    /// into playing from the parked state; duplicate events are `None`.
    pub fn on_audio_changed(&mut self, now: Instant, playing: bool) -> MemoryAction {
        if self.playing == playing {
            return MemoryAction::None;
        }
        self.playing = playing;
        if playing {
            // Play cancels every pending park deadline — nothing may park
            // while actively playing.
            self.pause_due = None;
            self.hydrate_due = None;
            self.hibernate_due = None;
            self.sleep_due = None;
            self.sleeping = false;
            if self.parked {
                self.parked = false;
                return MemoryAction::Wake;
            }
            MemoryAction::None
        } else if self.hidden {
            // Pause while hidden/minimized: nobody is watching, so the
            // debounce is pointless — park now.
            self.hydrate_due = None;
            self.pause_due = None;
            if self.parked {
                MemoryAction::None
            } else {
                self.parked = true;
                self.arm_hibernate(now);
                MemoryAction::Park
            }
        } else {
            self.pause_due = Some(now + PAUSE_DEBOUNCE);
            MemoryAction::None
        }
    }

    /// Window became not presentable (hidden to tray or minimized).
    /// While playing: record hidden, park nothing (an active renderer
    /// must stay NORMAL). While paused: park immediately.
    pub fn on_hidden(&mut self, now: Instant) -> MemoryAction {
        self.hidden = true;
        self.sleeping = false;
        self.sleep_due = None;
        self.hydrate_due = None;
        self.pause_due = None;
        self.hibernate_due = None;
        if self.playing {
            self.parked = false;
            MemoryAction::None
        } else if self.parked {
            self.arm_hibernate(now);
            MemoryAction::None
        } else {
            self.parked = true;
            self.arm_hibernate(now);
            MemoryAction::Park
        }
    }

    /// Minimize is hidden for policy purposes.
    pub fn on_minimized(&mut self, now: Instant) -> MemoryAction {
        self.on_hidden(now)
    }

    /// Window was restored/shown again. Returns `Wake` if policy believed
    /// it was parked. Deadlines restart from the current playing state.
    pub fn on_shown(&mut self, now: Instant) -> MemoryAction {
        self.hidden = false;
        self.sleeping = false;
        self.sleep_due = None;
        let was_parked = self.parked;
        self.parked = false;
        self.hibernate_due = None;
        self.hydrate_due = None;
        self.pause_due = if self.playing {
            None
        } else {
            Some(now + PAUSE_DEBOUNCE)
        };
        if was_parked {
            MemoryAction::Wake
        } else {
            MemoryAction::None
        }
    }

    /// Window was un-minimized (taskbar restore / maximize). Same wake
    /// semantics as `on_shown`.
    pub fn on_unminimized(&mut self, now: Instant) -> MemoryAction {
        self.on_shown(now)
    }

    /// Timer fired: park if a pause/hydrate deadline has passed. While
    /// playing this always returns `None` and clears every due (belt and
    /// braces — dues are already cancelled on the play transition).
    pub fn poll(&mut self, now: Instant) -> MemoryAction {
        if self.playing {
            self.hydrate_due = None;
            self.pause_due = None;
            self.hibernate_due = None;
            self.sleep_due = None;
            self.sleeping = false;
            return MemoryAction::None;
        }
        if self.sleeping {
            // Only input (on_input), play, or show can end sleep; the
            // hibernate deadline is armed by on_hidden instead.
            return MemoryAction::None;
        }
        if self.hidden {
            // Park/hydrate dues are inert while hidden (parking there
            // is immediate); only the hibernate deadline can fire.
            self.hydrate_due = None;
            self.pause_due = None;
            if self.parked {
                if let Some(due) = self.hibernate_due {
                    if now >= due {
                        self.hibernate_due = None;
                        return MemoryAction::Hibernate;
                    }
                }
            }
            return MemoryAction::None;
        }
        let hydrate_hit = self.hydrate_due.map(|due| now >= due).unwrap_or(false);
        let pause_hit = self.pause_due.map(|due| now >= due).unwrap_or(false);
        if hydrate_hit || pause_hit {
            self.hydrate_due = None;
            self.pause_due = None;
            self.parked = true;
            self.arm_sleep(now);
            return MemoryAction::Park;
        }
        if let Some(due) = self.sleep_due {
            if now >= due {
                self.sleep_due = None;
                self.sleeping = true;
                return MemoryAction::Sleep;
            }
        }
        MemoryAction::None
    }

    /// Earliest pending deadline, if any. Always `None` while playing or
    /// hidden — the app must not arm a memory timer in those states
    /// (hidden parking is immediate, not debounced).
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.playing || self.sleeping {
            return None;
        }
        if self.hidden {
            // Only a hibernate deadline can be pending while hidden.
            return self.hibernate_due;
        }
        let mut best: Option<Instant> = None;
        for due in [self.hydrate_due, self.pause_due, self.sleep_due] {
            if let Some(d) = due {
                best = Some(match best {
                    Some(b) => b.min(d),
                    None => d,
                });
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn hydrate_parks_when_nothing_plays() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_page_loaded(start);
        assert_eq!(
            policy.poll(start + Duration::from_secs(29)),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(30)),
            MemoryAction::Park
        );
        assert!(policy.parked());
        // Already parked: further polls are no-ops, no periodic re-park.
        assert_eq!(
            policy.poll(start + Duration::from_secs(300)),
            MemoryAction::None
        );
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn play_before_hydrate_cancels_it() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_page_loaded(start);
        assert_eq!(
            policy.on_audio_changed(start + Duration::from_secs(10), true),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(120)),
            MemoryAction::None
        );
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn pause_parks_after_debounce() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        assert_eq!(policy.on_audio_changed(start, true), MemoryAction::None);
        let paused_at = start + Duration::from_secs(5);
        assert_eq!(
            policy.on_audio_changed(paused_at, false),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(paused_at + Duration::from_secs(24)),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(paused_at + Duration::from_secs(25)),
            MemoryAction::Park
        );
    }

    #[test]
    fn quick_resume_cancels_pause_park() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        policy.on_audio_changed(start + Duration::from_secs(5), false);
        policy.on_audio_changed(start + Duration::from_secs(20), true);
        assert_eq!(
            policy.poll(start + Duration::from_secs(60)),
            MemoryAction::None
        );
        assert!(!policy.parked());
    }

    #[test]
    fn play_after_park_wakes() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_page_loaded(start);
        assert_eq!(
            policy.poll(start + Duration::from_secs(30)),
            MemoryAction::Park
        );
        assert_eq!(
            policy.on_audio_changed(start + Duration::from_secs(31), true),
            MemoryAction::Wake
        );
        assert!(!policy.parked());
    }

    #[test]
    fn no_periodic_trim_while_playing() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        for secs in [30, 120, 600, 3600] {
            assert_eq!(
                policy.poll(start + Duration::from_secs(secs)),
                MemoryAction::None,
                "poll at +{secs}s while playing must never park"
            );
        }
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn duplicate_audio_events_are_noops() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        assert_eq!(policy.on_audio_changed(start, true), MemoryAction::None);
        assert_eq!(
            policy.on_audio_changed(start + Duration::from_secs(1), true),
            MemoryAction::None
        );
        assert_eq!(
            policy.on_audio_changed(start + Duration::from_secs(2), false),
            MemoryAction::None
        );
        assert_eq!(
            policy.on_audio_changed(start + Duration::from_secs(3), false),
            MemoryAction::None
        );
        // Only one pause deadline (from the first transition at +2s).
        assert_eq!(
            policy.poll(start + Duration::from_secs(26)),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(27)),
            MemoryAction::Park
        );
    }

    #[test]
    fn hidden_while_playing_never_parks() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        // Hide during playback: hidden, but no park, no deadlines.
        assert_eq!(policy.on_hidden(start), MemoryAction::None);
        assert!(policy.hidden());
        assert!(!policy.parked());
        assert_eq!(policy.next_deadline(), None);
        assert_eq!(
            policy.poll(start + Duration::from_secs(3600)),
            MemoryAction::None
        );
        // Show again while playing: nothing to wake, still no deadlines.
        assert_eq!(
            policy.on_shown(start + Duration::from_secs(60)),
            MemoryAction::None
        );
        assert!(policy.playing());
        assert!(!policy.parked());
        assert!(!policy.hidden());
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn shown_while_paused_rearms_pause_deadline() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        // Hide while paused (never played): parks immediately.
        assert_eq!(policy.on_hidden(start), MemoryAction::Park);
        assert!(policy.parked());
        assert_eq!(
            policy.on_shown(start + Duration::from_secs(10)),
            MemoryAction::Wake
        );
        assert_eq!(
            policy.next_deadline(),
            Some(start + Duration::from_secs(10) + PAUSE_DEBOUNCE)
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(10) + PAUSE_DEBOUNCE),
            MemoryAction::Park
        );
    }

    #[test]
    fn pause_while_hidden_parks_immediately() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        assert_eq!(policy.on_hidden(start), MemoryAction::None);
        let paused_at = start + Duration::from_secs(600);
        assert_eq!(
            policy.on_audio_changed(paused_at, false),
            MemoryAction::Park
        );
        assert!(policy.parked());
        assert_eq!(policy.next_deadline(), None);
        // No duplicate park from a later poll (the old bug armed a due).
        assert_eq!(
            policy.poll(paused_at + PAUSE_DEBOUNCE),
            MemoryAction::None
        );
    }

    #[test]
    fn play_while_hidden_wakes() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        policy.on_audio_changed(start + Duration::from_secs(5), false);
        assert_eq!(policy.on_hidden(start), MemoryAction::Park);
        assert_eq!(
            policy.on_audio_changed(start + Duration::from_secs(120), true),
            MemoryAction::Wake
        );
        assert!(policy.hidden());
        assert!(!policy.parked());
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn minimized_while_playing_does_not_park() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        assert_eq!(policy.on_minimized(start), MemoryAction::None);
        assert!(policy.hidden());
        assert!(!policy.parked());
        assert_eq!(policy.next_deadline(), None);
        assert_eq!(
            policy.on_unminimized(start + Duration::from_secs(30)),
            MemoryAction::None
        );
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn minimized_while_paused_parks_and_unminimize_wakes() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        assert_eq!(policy.on_minimized(start), MemoryAction::Park);
        assert_eq!(
            policy.on_unminimized(start + Duration::from_secs(10)),
            MemoryAction::Wake
        );
        assert_eq!(
            policy.next_deadline(),
            Some(start + Duration::from_secs(10) + PAUSE_DEBOUNCE)
        );
    }

    #[test]
    fn page_loaded_while_hidden_parks() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_audio_changed(start, true);
        // Hidden while playing, then a fresh page loads paused semantics:
        // still playing -> no park from the load itself.
        policy.on_hidden(start);
        assert_eq!(
            policy.on_page_loaded(start + Duration::from_secs(10)),
            MemoryAction::None
        );
        // Pause-then-load while hidden parks immediately.
        let mut policy = TrimPolicy::new();
        policy.on_hidden(start);
        assert_eq!(
            policy.on_page_loaded(start + Duration::from_secs(10)),
            MemoryAction::None // already parked by on_hidden
        );
        assert!(policy.parked());
    }

    #[test]
    fn hibernate_fires_after_hidden_timeout() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.set_hibernate_after(start, Some(Duration::from_secs(60)));
        policy.on_audio_changed(start, true);
        assert_eq!(policy.on_hidden(start), MemoryAction::None);
        let paused_at = start + Duration::from_secs(10);
        assert_eq!(policy.on_audio_changed(paused_at, false), MemoryAction::Park);
        // Deadline armed from the pause moment; shown never happens.
        assert_eq!(
            policy.next_deadline(),
            Some(paused_at + Duration::from_secs(60))
        );
        assert_eq!(
            policy.poll(paused_at + Duration::from_secs(59)),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(paused_at + Duration::from_secs(60)),
            MemoryAction::Hibernate
        );
        // Consumed: no repeat fire.
        assert_eq!(
            policy.poll(paused_at + Duration::from_secs(600)),
            MemoryAction::None
        );
        assert_eq!(policy.next_deadline(), None);
    }

    #[test]
    fn sleep_after_visible_idle_and_input_wakes() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.set_sleep_after(start, Some(Duration::from_secs(60)));
        policy.on_page_loaded(start);
        // Hydrate park at 30s arms the sleep clock.
        assert_eq!(
            policy.poll(start + Duration::from_secs(30)),
            MemoryAction::Park
        );
        assert_eq!(
            policy.next_deadline(),
            Some(start + Duration::from_secs(90))
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(89)),
            MemoryAction::None
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(90)),
            MemoryAction::Sleep
        );
        assert!(policy.sleeping());
        // Sleeping: no deadlines, hibernate never fires from here.
        assert_eq!(policy.next_deadline(), None);
        assert_eq!(
            policy.poll(start + Duration::from_secs(36000)),
            MemoryAction::None
        );
        // Input wakes and restarts the pause debounce.
        let woke_at = start + Duration::from_secs(100);
        assert_eq!(policy.on_input(woke_at), MemoryAction::Wake);
        assert!(!policy.sleeping());
        assert_eq!(
            policy.next_deadline(),
            Some(woke_at + PAUSE_DEBOUNCE)
        );
        // Input while not sleeping is a no-op (deadline stands).
        assert_eq!(policy.on_input(woke_at), MemoryAction::None);
    }

    #[test]
    fn sleep_disabled_by_default_and_play_cancels() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.on_page_loaded(start);
        assert_eq!(
            policy.poll(start + Duration::from_secs(30)),
            MemoryAction::Park
        );
        assert_eq!(policy.next_deadline(), None);
        assert_eq!(
            policy.poll(start + Duration::from_secs(86400)),
            MemoryAction::None
        );
        assert!(!policy.sleeping());

        // Play cancels a pending sleep; show also ends an active sleep.
        let mut policy = TrimPolicy::new();
        policy.set_sleep_after(start, Some(Duration::from_secs(10)));
        policy.on_page_loaded(start);
        policy.on_audio_changed(start + Duration::from_secs(5), true);
        assert_eq!(
            policy.poll(start + Duration::from_secs(3600)),
            MemoryAction::None
        );
        assert!(!policy.sleeping());
    }

    #[test]
    fn hibernate_disabled_by_default() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        assert_eq!(policy.on_hidden(start), MemoryAction::Park);
        assert_eq!(policy.next_deadline(), None);
        assert_eq!(
            policy.poll(start + Duration::from_secs(86400)),
            MemoryAction::None
        );
    }

    #[test]
    fn show_or_play_cancels_hibernate() {
        let start = t0();
        let mut policy = TrimPolicy::new();
        policy.set_hibernate_after(start, Some(Duration::from_secs(60)));
        assert_eq!(policy.on_hidden(start), MemoryAction::Park);
        assert_eq!(
            policy.on_shown(start + Duration::from_secs(30)),
            MemoryAction::Wake
        );
        assert_eq!(
            policy.poll(start + Duration::from_secs(3600)),
            MemoryAction::Park // the ordinary visible pause-debounce park
        );
        // And playing cancels a freshly armed deadline too.
        let mut policy = TrimPolicy::new();
        policy.set_hibernate_after(start, Some(Duration::from_secs(60)));
        policy.on_audio_changed(start, true);
        policy.on_hidden(start);
        policy.on_audio_changed(start + Duration::from_secs(5), false);
        policy.on_audio_changed(start + Duration::from_secs(10), true);
        assert_eq!(
            policy.poll(start + Duration::from_secs(3600)),
            MemoryAction::None
        );
    }
}
