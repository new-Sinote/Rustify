//! Application wiring: startup sequence, single-instance handling, the
//! quit-latch, and ownership of the COM guard / instance token / WebView2
//! host for the process lifetime.
//!
//! Phase 3: native window + WebView2 host + memory policy. The tray
//! (`tray.rs`, Phase 4) will enter through `Core::request_quit` and the
//! restore message; until then the window is the only surface (close hides
//! to tray exactly as locked, `WM_ENDSESSION` quits, quit exits).
//!
//! Threading: everything (window proc, WebView2 callbacks, timers) runs on
//! the single STA UI thread. `Core` is therefore `Rc`-shared among
//! callbacks with a `RefCell<TrimPolicy>` and `Cell` scalars — no locks, no
//! aliasing tricks. The borrow rule is: never hold the policy
//! borrow while calling into WebView2/window code; event handlers first
//! compute the policy action (borrow released), then apply it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, CW_USEDEFAULT, SW_HIDE, SW_SHOW};

use crate::config;
use crate::logging;
use crate::memory::{self, MemoryAction, TrimPolicy};
use crate::platform::{self, SingleInstance};
use crate::tray::{TrayCallbacks, TrayIcon};
use crate::webview::{self, ShellCallbacks, WebViewConfig, WebViewHost};
use crate::window::{MainWindow, WindowEvents};

/// Bench-only flag lookup (`--cdp` / `--url` for the soak harness). Only
/// compiled/read under `feature = "bench"`; release builds never look.
#[cfg(feature = "bench")]
fn bench_arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|index| args.get(index + 1))
        .cloned()
}

fn deadline_ms(deadline: Instant) -> u32 {
    deadline
        .checked_duration_since(Instant::now())
        .map(|d| (d.as_millis() as u64).clamp(1, u32::MAX as u64) as u32)
        .unwrap_or(1)
}

/// Shared state behind the window/WebView2 callbacks (STA thread only).
struct Core {
    data_dir: std::path::PathBuf,
    policy: RefCell<TrimPolicy>,
    webview: RefCell<Option<WebViewHost>>,
    /// Tray icon (v4). Set once at startup; dropped before loop exit so
    /// `NIM_DELETE` removes it cleanly. `RefCell` only because callbacks
    /// capture `Rc<Core>` and tray handling needs `&TrayIcon`. (Quit
    /// behaviour: tray Quit in `run()` sets the mirror latch, then asks the
    /// window to latch via a posted `WM_CLOSE`-equivalent quit path —
    /// see `tray_quit` note in `run()`.)
    tray: RefCell<Option<TrayIcon>>,
    /// Main-window handle, filled in right after creation (callbacks only
    /// ever fire afterwards, on the STA thread).
    hwnd: Cell<HWND>,
    /// Whether *we* currently consider the window hidden-to-tray. Tracked
    /// explicitly because `WM_SHOWWINDOW` needs to know whether a show is a
    /// restore (run the wake sequence) or already visible (no-op).
    hidden: Cell<bool>,
    /// Whether the window is currently minimized. Tracked separately
    /// from tray-hidden; the policy treats either as "not presentable".
    minimized: Cell<bool>,
    /// Quit-latch mirror. The authoritative latch lives in `MainWindow`
    /// (`window.rs`); this mirror lets callbacks created before the window
    /// exists (and the WebView2 audio callback) gate timers identically.
    /// Set together with the window latch by `request_quit`/session-end.
    quit_latched: Cell<bool>,
    /// Shared handle to the `MainWindow` (STA-thread only), installed in
    /// `run()` right after creation so navigation/shell callbacks can
    /// toggle caption mode and issue window commands. `Rc<RefCell<…>>`
    /// because callbacks capture `Rc<Core>` clones.
    window_cell: Rc<RefCell<Option<MainWindow>>>,
}

impl Core {
    fn new(data_dir: std::path::PathBuf) -> Self {
        Self {
            data_dir,
            policy: RefCell::new(TrimPolicy::new()),
            webview: RefCell::new(None),
            tray: RefCell::new(None),
            hwnd: Cell::new(HWND::default()),
            hidden: Cell::new(false),
            minimized: Cell::new(false),
            quit_latched: Cell::new(false),
            window_cell: Rc::new(RefCell::new(None)),
        }
    }

    fn hwnd(&self) -> HWND {
        self.hwnd.get()
    }

    fn with_webview<T>(&self, f: impl FnOnce(&WebViewHost) -> T) -> Option<T> {
        let guard = self.webview.borrow();
        guard.as_ref().map(f)
    }

    fn set_webview(&self, host: WebViewHost) {
        *self.webview.borrow_mut() = Some(host);
    }

    /// (Re)arm or cancel the memory-policy timer from the current deadline.
    /// No-op (after killing) once quit was requested: timers must never be
    /// able to fire — and thereby appear to override the quit — afterwards.
    fn rearm_timer(&self) {
        let hwnd = self.hwnd();
        if hwnd.0.is_null() {
            return;
        }
        if self.quit_latched.get() {
            platform::kill_timer(hwnd, memory::TIMER_ID);
            return;
        }
        match self.policy.borrow().next_deadline() {
            Some(deadline) => {
                platform::set_timer(hwnd, memory::TIMER_ID, deadline_ms(deadline));
            }
            None => platform::kill_timer(hwnd, memory::TIMER_ID),
        }
    }

    fn apply_action(&self, action: MemoryAction) {
        match action {
            MemoryAction::None => {}
            MemoryAction::Park => {
                // Tray-hidden (long background): LOW-trim then suspend
                // (frozen timers, resident collapses and cannot creep).
                // Minimized/visible-paused (transient): LOW level only —
                // measured fastest trim at short horizons, and suspend
                // is impossible while visible anyway. (`suspend()` falls
                // back to LOW inside the host on any failure, and
                // `wake()` resumes-or-NORMALs symmetrically.)
                let acted = if self.hidden.get() {
                    self.with_webview(|host| host.suspend())
                } else {
                    self.with_webview(|host| host.park())
                };
                if acted.is_some() {
                    logging::log("memory=park (policy)");
                }
            }
            MemoryAction::Wake => {
                if self.with_webview(|host| host.wake()).is_some() {
                    logging::log("memory=wake (policy)");
                }
            }
            MemoryAction::Hibernate => {
                if self.quit_latched.get() {
                    return;
                }
                if self.with_webview(|host| host.hibernate()).is_some() {
                    logging::log("memory=hibernate (policy)");
                }
            }
            MemoryAction::Sleep => {
                if self.quit_latched.get() {
                    return;
                }
                // Window stays on screen; the controller hides and the
                // webview suspends. Any input wakes it (see
                // `on_user_input`) before the user needs the page.
                self.with_webview(|host| host.set_visible(false));
                self.with_webview(|host| host.suspend());
                logging::log("memory=sleep (policy)");
            }
        }
    }

    /// Quit entry point (tray Quit; session-end below). Sets the quit
    /// latch FIRST — mirror here and (via `window.request_quit()` in the
    /// caller that owns `MainWindow`, same STA thread immediately after) —
    /// kills the policy timer, and only then tears down. Single-shot:
    /// repeat calls are no-ops, so timers/events can never block exit once
    /// quit was requested. This ordering is the Phase 4 lock-in: latch ->
    /// kill timers -> save -> post quit.
    fn request_quit(&self) {
        if self.quit_latched.replace(true) {
            return;
        }
        logging::log("quit_requested");
        let hwnd = self.hwnd();
        if !hwnd.0.is_null() {
            platform::kill_timer(hwnd, memory::TIMER_ID);
            platform::kill_timer(hwnd, webview::ENV_RECREATE_TIMER_ID);
        }
    }

    /// Tray "Quit": latch first (mirror + kill timer), persist placement,
    /// then ask the window itself to latch + post quit. The window is
    /// reached via a posted restore-style message handler installed in
    /// `run()` (`quit_requested`), because tray callbacks capture only
    /// `Rc<Core>`. Ordering guarantee: latch (mirror) happens before any
    /// `PostQuitMessage`, so no timer can fire in between.
    fn tray_quit(&self) {
        self.request_quit();
        let hwnd = self.hwnd();
        if !hwnd.0.is_null() {
            config::save_window_state(hwnd, &self.data_dir);
            self.request_window_quit(hwnd);
        }
    }

    /// Post the internal quit message to our own window; its handler (in
    /// `run()`) calls `MainWindow::request_quit` on the STA thread.
    fn request_window_quit(&self, hwnd: HWND) {
        let message_id = platform::quit_message_id();
        if message_id != 0 {
            // SAFETY: `hwnd` is our stored main window; PostMessageW only
            // queues the message (no Rust memory dereferenced).
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    Some(hwnd),
                    message_id,
                    windows::Win32::Foundation::WPARAM(0),
                    windows::Win32::Foundation::LPARAM(0),
                );
            }
        }
    }

    /// Full AGENTS hide sequence from `WM_CLOSE`: save placement ->
    /// `ShowWindow(SW_HIDE)` -> `put_IsVisible(FALSE)`. Parking is the
    /// policy's decision afterwards: LOW only when paused (hidden+paused
    /// parks immediately; hidden while playing stays NORMAL).
    /// Placement is saved first (upstream behaviour; must happen while
    /// the window is still placed).
    fn hide_to_tray(&self) {
        let hwnd = self.hwnd();
        logging::log("close_button_hidden");
        config::save_window_state(hwnd, &self.data_dir);
        let action = self.policy.borrow_mut().on_hidden(Instant::now());
        self.hidden.set(true);
        if self.with_webview(|host| host.hide_to_tray(hwnd)).is_none() {
            // WebView2 not ready/failed: still hide the window so close
            // never leaves a zombie window behind.
            // SAFETY: `hwnd` is our own main window (stored at creation);
            // hiding it has no precondition.
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        self.apply_action(action);
        self.rearm_timer();
    }

    /// Minimize transition: like tray-hide for visibility/policy, but the
    /// OS owns the window state (no `SW_HIDE`, no placement save).
    fn on_minimized(&self) {
        if self.minimized.replace(true) {
            return;
        }
        let action = self.policy.borrow_mut().on_minimized(Instant::now());
        self.with_webview(|host| host.set_visible(false));
        self.apply_action(action);
        self.rearm_timer();
    }

    /// Explicit unload (tray "Unload player"): usable only while paused
    /// and never after the quit latch. A visible/minimized window is
    /// hidden to the tray first so placement and hidden state stay
    /// consistent; the policy is then parked for the rebuild wake path.
    fn unload_player(&self) {
        if self.quit_latched.get() {
            logging::log("unload_refused reason=quit_latched");
            return;
        }
        if self.policy.borrow().playing() {
            logging::log("unload_refused reason=playing");
            return;
        }
        if self.with_webview(|host| host.is_hibernated()).unwrap_or(false) {
            logging::log("unload_done reason=already_hibernated");
            return;
        }
        if !self.hidden.get() {
            self.hide_to_tray();
        }
        logging::log("unload_requested");
        if self.with_webview(|host| host.hibernate()).is_some() {
            logging::log("unload=complete");
        }
        self.rearm_timer();
    }

    /// Any user input while the player is sleeping: wake first, then
    /// re-present the controller so the click/keystroke lands on a live
    /// page. No-op unless sleeping (checked by the policy).
    fn on_user_input(&self) {
        let action = self.policy.borrow_mut().on_input(Instant::now());
        if action == MemoryAction::Wake {
            self.apply_action(action);
            self.with_webview(|host| host.set_visible(true));
            self.rearm_timer();
        }
    }

    /// Un-minimize transition: policy wake first, then visible again.
    /// A hibernated webview cannot be resumed, so rebuild it instead.
    fn on_unminimized(&self) {
        let action = self.policy.borrow_mut().on_unminimized(Instant::now());
        self.minimized.set(false);
        self.apply_action(action);
        if self.with_webview(|host| host.is_hibernated()).unwrap_or(false) {
            self.with_webview(|host| {
                host.rebuild();
            });
        } else {
            self.with_webview(|host| host.restore_from_minimize());
        }
        self.rearm_timer();
    }

    /// Full AGENTS restore sequence (explicit `NORMAL` ->
    /// `put_IsVisible(TRUE)` -> show), via the restore message or
    /// `WM_SHOWWINDOW`. Idempotent when already visible: policy only wakes
    /// when parked, and the COM sequence is harmless to repeat.
    /// Minimized windows need `SW_RESTORE` (`SW_SHOW` alone does not
    /// un-minimize) — e.g. after taskbar minimize or a future minimize
    /// command; this pre-dates Task 2 and is fixed independently.
    fn restore(&self) {
        let hwnd = self.hwnd();
        let action = self.policy.borrow_mut().on_shown(Instant::now());
        self.apply_action(action);
        self.hidden.set(false);
        self.minimized.set(false);
        if self.with_webview(|host| host.is_hibernated()).unwrap_or(false) {
            // Suspended/hibernated are distinct: suspension resumes in
            // `wake()` above, but a closed controller must be rebuilt.
            // Show the native shell now; the rebuilt page paints when ready.
            self.with_webview(|host| {
                host.rebuild();
            });
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE};
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
            }
            self.rearm_timer();
            return;
        }
        if self.with_webview(|host| host.restore(hwnd)).is_none() {
            // SAFETY: same main-window invariant as the hide fallback.
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SW_RESTORE};
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
            }
        }
        self.rearm_timer();
    }

    fn on_timer(&self, hwnd: HWND, id: usize) {
        if id != memory::TIMER_ID {
            return;
        }
        if self.quit_latched.get() {
            platform::kill_timer(hwnd, id);
            return;
        }
        let action = self.policy.borrow_mut().poll(Instant::now());
        if action != MemoryAction::None {
            self.apply_action(action);
        }
        self.rearm_timer();
    }

    fn on_audio_changed(&self, playing: bool) {
        let action = self
            .policy
            .borrow_mut()
            .on_audio_changed(Instant::now(), playing);
        self.apply_action(action);
        logging::log(format!(
            "audio={}",
            if playing { "playing" } else { "paused" }
        ));
        self.rearm_timer();
    }

    fn on_page_loaded(&self) {
        let action = self.policy.borrow_mut().on_page_loaded(Instant::now());
        self.apply_action(action);
        self.rearm_timer();
    }

    /// Task 2 host toggle: custom caption only on the player origin.
    /// Every other host (login/OAuth/error) keeps the native caption —
    /// the hard fallback. Called from NavigationCompleted (STA thread).
    fn on_navigation_url(&self, url: &str) {
        let want_custom = url.starts_with("https://open.spotify.com");
        if let Some(win) = self.window_cell.borrow_mut().as_mut() {
            win.set_custom_caption(want_custom);
        }
    }

    /// Custom caption button commands (Task 2). `close` reuses the locked
    /// hide-to-tray path exactly (never quits directly).
    fn shell_close(&self) {
        self.hide_to_tray();
    }

    fn shell_minimize(&self) {
        if let Some(win) = self.window_cell.borrow().as_ref() {
            win.minimize();
        }
    }

    fn shell_maximize(&self) {
        if let Some(win) = self.window_cell.borrow().as_ref() {
            win.toggle_maximize();
        }
    }

    fn on_session_ending(&self) {
        logging::log("session_ending");
        // Latch first (kills timers), then persist placement. The window
        // proc itself posts WM_QUIT right after this handler returns.
        self.request_quit();
        let hwnd = self.hwnd();
        if !hwnd.0.is_null() {
            config::save_window_state(hwnd, &self.data_dir);
        }
    }

    /// Route a tray callback message to the installed tray icon.
    /// Returns `true` when consumed (skip `DefWindowProcW`).
    fn on_tray_message(
        &self,
        msg: u32,
        wparam: windows::Win32::Foundation::WPARAM,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> bool {
        let guard = self.tray.borrow();
        match guard.as_ref() {
            Some(tray) => tray.handle_message(msg, wparam, lparam),
            None => false,
        }
    }
}

pub fn run() -> i32 {
    let data_dir = config::default_data_dir();
    logging::init(&data_dir.join("rustify.log"));
    logging::log(format!(
        "start pid={} version={} data_dir={}",
        std::process::id(),
        env!("CARGO_PKG_VERSION"),
        data_dir.display()
    ));
    // Upstream parity line (timings now live in `memory.rs`).
    logging::log("policy hydrate_sec=30 pause_sec=25");

    #[cfg(feature = "bench")]
    let bench_args: Vec<String> = std::env::args().collect();
    #[cfg(feature = "bench")]
    let bench_cdp = bench_arg_value(&bench_args, "--cdp");
    #[cfg(feature = "bench")]
    let bench_url = bench_arg_value(&bench_args, "--url");
    #[cfg(not(feature = "bench"))]
    let bench_cdp: Option<String> = None;
    #[cfg(not(feature = "bench"))]
    let bench_url: Option<String> = None;
    #[cfg(not(feature = "bench"))]
    let _ = &bench_cdp;

    let window_config = config::load(&data_dir);
    let settings = config::load_settings(&data_dir);
    logging::log(format!(
        "settings hibernate_after_sec={} sleep_after_sec={}",
        settings.hibernate_after_sec, settings.sleep_after_sec
    ));

    // Single instance (Phase 2, verified): a second launch asks the primary
    // to restore itself via posted message — so the WebView2 restore
    // sequence runs on the primary's STA thread — and exits 0. The direct
    // cross-process ShowWindow fallback only fires if posting fails
    // (window-only restore, no COM sequence).
    let instance = match platform::acquire_single_instance() {
        Ok(SingleInstance::Existing(hwnd)) => {
            logging::log("another instance is already running");
            if !platform::request_existing_instance_restore() {
                platform::restore_and_focus(hwnd);
            }
            return 0;
        }
        Ok(token @ SingleInstance::Primary(_)) => Some(token),
        Err(error) => {
            logging::log(format!("single_instance_error={error}"));
            None
        }
    };

    // Register the inter-instance messages up front so their IDs are
    // stable (non-zero) before the first WndProc dispatch; `window.rs`
    // matches on these values and a 0 sentinel would alias WM_NULL.
    let _ = platform::restore_message_id();
    let _ = platform::quit_message_id();

    let com_guard = match platform::ComStaGuard::init() {
        Ok(guard) => guard,
        Err(error) => {
            logging::log(format!("com_init_error={error}"));
            return 1;
        }
    };

    let core = Rc::new(Core::new(data_dir.clone()));
    core.policy.borrow_mut().set_hibernate_after(
        Instant::now(),
        (settings.hibernate_after_sec > 0)
            .then(|| std::time::Duration::from_secs(settings.hibernate_after_sec)),
    );
    core.policy.borrow_mut().set_sleep_after(
        Instant::now(),
        (settings.sleep_after_sec > 0)
            .then(|| std::time::Duration::from_secs(settings.sleep_after_sec)),
    );

    // --- Window event handlers (STA thread only) ------------------------
    let events = {
        let c = core.clone();
        let bounds_core = core.clone();
        let close_core = core.clone();
        let shown_core = core.clone();
        let timer_core = core.clone();
        let restore_core = core.clone();
        let minimized_core = core.clone();
        let unminimized_core = core.clone();
        let input_core = core.clone();
        let session_core = core.clone();
        let tray_core = core.clone();
        let _ = c; // (single owner below; kept clones are explicit)
        WindowEvents {
            bounds_changed: Some(Box::new(move |width: i32, height: i32| {
                bounds_core.with_webview(|host| host.set_bounds(width, height));
            })),
            close_requested: Some(Box::new(move |_hwnd: HWND| {
                close_core.hide_to_tray();
            })),
            shown: Some(Box::new(move |_hwnd: HWND| {
                // WM_SHOWWINDOW (wParam != 0 in window.rs): only a real
                // restore (we think we're hidden) runs the wake sequence.
                if shown_core.hidden.get() {
                    shown_core.restore();
                }
            })),
            timer: Some(Box::new(move |hwnd: HWND, id: usize| {
                if id == webview::ENV_RECREATE_TIMER_ID {
                    if let Some(host) = timer_core.webview.borrow().as_ref() {
                        webview::on_env_recreate_timer(host);
                    }
                    return;
                }
                timer_core.on_timer(hwnd, id);
            })),
            session_ending: Some(Box::new(move |_hwnd: HWND| {
                session_core.on_session_ending();
            })),
            restore_requested: Some(Box::new(move |_hwnd: HWND| {
                restore_core.restore();
            })),
            tray_message: Some(Box::new(
                move |_hwnd: HWND,
                      msg: u32,
                      wparam: windows::Win32::Foundation::WPARAM,
                      lparam: windows::Win32::Foundation::LPARAM| {
                    tray_core.on_tray_message(msg, wparam, lparam)
                },
            )),
            quit_requested: {
                let qc = core.clone();
                Some(Box::new(move |_hwnd: HWND| {
                    // Mirror latch here; the authoritative MainWindow latch
                    // is set by `window.rs` right after this handler.
                    qc.request_quit();
                }))
            },
            minimized: Some(Box::new(move |_hwnd: HWND| {
                minimized_core.on_minimized();
            })),
            unminimized: Some(Box::new(move |_hwnd: HWND| {
                unminimized_core.on_unminimized();
            })),
            user_input: Some(Box::new(move |_hwnd: HWND| {
                input_core.on_user_input();
            })),
        }
    };

    let (x, y) = window_config
        .position
        .unwrap_or((CW_USEDEFAULT, CW_USEDEFAULT));
    let window = match MainWindow::new(
        events,
        x,
        y,
        window_config.width,
        window_config.height,
        window_config.maximized,
    ) {
        Ok(window) => window,
        Err(error) => {
            logging::log(format!("window_create_error={error}"));
            return 1;
        }
    };
    core.hwnd.set(window.hwnd());
    *core.window_cell.borrow_mut() = Some(window);

    // --- WebView2 host ---------------------------------------------------
    #[allow(unused_mut)] // bench appends the CDP port below.
    let mut browser_arguments = webview::BROWSER_ARGUMENTS.to_string();
    #[cfg(feature = "bench")]
    if let Some(port) = &bench_cdp {
        browser_arguments.push_str(&format!(" --remote-debugging-port={port}"));
    }
    logging::log(format!("browser_args={browser_arguments}"));

    // DevTools: debug builds and bench only (locked decision). Release
    // shipping builds hard-disable it in `webview.rs` settings.
    #[cfg(any(debug_assertions, feature = "bench"))]
    let devtools_enabled = true;
    #[cfg(not(any(debug_assertions, feature = "bench")))]
    let devtools_enabled = false;

    let (client_w, client_h) = {
        let guard = core.window_cell.borrow();
        guard.as_ref().expect("window installed").client_size()
    };

    let audio_core = core.clone();
    let loaded_core = core.clone();
    let nav_core = core.clone();
    let shell_close_core = core.clone();
    let shell_min_core = core.clone();
    let shell_max_core = core.clone();
    let host_config = WebViewConfig {
        user_data_folder: data_dir.join("WebView2"),
        browser_arguments,
        devtools_enabled,
        start_url: bench_url
            .clone()
            .unwrap_or_else(|| webview::START_URL.to_string()),
        initial_bounds: (client_w.max(1), client_h.max(1)),
        on_audio_changed: Rc::new(move |playing: bool| {
            audio_core.on_audio_changed(playing);
        }),
        on_page_loaded: Rc::new(move || {
            loaded_core.on_page_loaded();
        }),
        shell: Some(ShellCallbacks {
            minimize: Rc::new(move || shell_min_core.shell_minimize()),
            maximize: Rc::new(move || shell_max_core.shell_maximize()),
            close: Rc::new(move || shell_close_core.shell_close()),
        }),
        on_navigation_url: Rc::new(move |url: &str| {
            nav_core.on_navigation_url(url);
        }),
    };

    let host = match WebViewHost::new(core.hwnd(), host_config) {
        Ok(host) => host,
        Err(error) => {
            logging::log(format!("webview_host_error={error}"));
            return 1;
        }
    };
    core.set_webview(host);

    // --- Tray icon (Phase 4) ---------------------------------------------
    // Show -> restore (full sequence) ; Quit -> latch-first (see Core).
    let show_core = core.clone();
    let unload_core = core.clone();
    let quit_core = core.clone();
    let tray_callbacks = TrayCallbacks {
        on_show: Rc::new(move || {
            show_core.restore();
        }),
        on_unload: Rc::new(move || {
            unload_core.unload_player();
        }),
        on_quit: Rc::new(move || {
            quit_core.tray_quit();
        }),
    };
    match TrayIcon::install(core.hwnd(), tray_callbacks) {
        Ok(tray) => {
            *core.tray.borrow_mut() = Some(tray);
            logging::log("tray_installed");
        }
        Err(error) => {
            // Non-fatal: window still works; close still hides (no way back
            // except relaunch-restore, which still works via posted msg).
            logging::log(format!("tray_install_failed={error}"));
        }
    }

    // `window` lives in `core.window_cell` for the whole loop (callbacks
    // need it); borrow it briefly for show/size, then recover at exit.
    {
        let guard = core.window_cell.borrow();
        let win = guard.as_ref().expect("window installed");
        win.show();
    }
    // Black-first-paint fix (other half): if the async controller already
    // completed before the window was shown, its initial bounds/visibility
    // predate the show. Re-assert from a fresh client-rect read now that
    // the window is visible; no-op when the controller isn't ready yet
    // (on_webview_ready asserts instead when it completes).
    core.with_webview(|host| host.assert_visible_bounds());
    {
        let guard = core.window_cell.borrow();
        let win = guard.as_ref().expect("window installed");
        let (width, height) = win.client_size();
        logging::log(format!("window_ready client={width}x{height}"));
    }
    logging::log("window_icon=embedded (rustify.ico via IDI_ICON1; tray uses same resource)");

    let exit_code = platform::run_message_loop();

    let window = core
        .window_cell
        .borrow_mut()
        .take()
        .expect("window installed");
    if !window.quit_latched() {
        logging::log("message_loop_ended_without_quit_latch");
    }
    // Remove the tray icon before exit (Drop also does NIM_DELETE; explicit
    // take here makes the ordering visible and avoids a ghost icon).
    drop(core.tray.borrow_mut().take());
    config::save_window_state(window.hwnd(), &core.data_dir);
    let _ = instance;
    let _ = com_guard;
    exit_code
}
