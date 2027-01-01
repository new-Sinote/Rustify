//! WebView2 host: async environment/controller creation, navigation
//! allowlist, handler registration, audio watch, and the tray
//! visibility + memory-level sequencing.
//!
//! Everything runs on the single STA UI thread. Creation is purely
//! callback-driven: no threads, no channels, no waits. Host state lives
//! behind `Rc<RefCell<HostInner>>` solely because WebView2 completion
//! and event handlers need to mutate it later.
//!
//! Borrow discipline: a handler closure must NEVER hold the `RefCell`
//! borrow while invoking an external callback or a COM method that
//! could re-enter this code. Every handler first clones the `Rc`
//! callbacks / COM interfaces it needs out of `HostInner`, drops the
//! borrow, and only then acts.

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::OnceLock;

use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DownloadStartingEventHandler,
    IsDocumentPlayingAudioChangedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, TrySuspendCompletedHandler,
    WebMessageReceivedEventHandler,
};
use windows::core::{w, Interface as _, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM, ERROR_CLASS_ALREADY_EXISTS,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, IsWindowVisible as IsWindowVisibleWin32,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsIconic, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, BLACK_BRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW,
    GetWindowRect, LoadCursorW, LoadIconW, RegisterClassW, SetForegroundWindow,
    SetWindowLongPtrW, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW,
    IDI_APPLICATION, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DESTROY, WM_NCCREATE,
    WM_SIZE, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WS_THICKFRAME,
};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Controller2, ICoreWebView2DownloadStartingEventArgs, ICoreWebView2Environment,
    ICoreWebView2Environment8,
    ICoreWebView2NavigationCompletedEventArgs, ICoreWebView2NavigationStartingEventArgs,
    ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2PermissionRequestedEventArgs,
    ICoreWebView2ProcessFailedEventArgs, ICoreWebView2Settings, ICoreWebView2Settings2,
    ICoreWebView2Settings3, ICoreWebView2Settings5, ICoreWebView2Settings6, ICoreWebView2Settings9,
    ICoreWebView2_19, ICoreWebView2_3, ICoreWebView2_4, ICoreWebView2_8, COREWEBVIEW2_COLOR,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, COREWEBVIEW2_PERMISSION_STATE_DENY,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_KIND, COREWEBVIEW2_PROCESS_KIND_BROWSER,
};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenProcess, ProcessMemoryPriority, SetProcessInformation, MEMORY_PRIORITY_INFORMATION,
    PROCESS_SET_INFORMATION,
};

use crate::logging;

pub const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,BackForwardCache \
    --autoplay-policy=no-user-gesture-required --enable-low-end-device-mode --disable-gpu";
pub const START_URL: &str = "https://open.spotify.com/";

/// Scoped cosmetic script (ported from the pre-migration app): hides
/// Spotify's top-nav Premium upsell buttons and download/install prompts.
/// Selectors are Spotify's own `data-testid`s / stable hrefs (no generated
/// class names, no universal rules, no observers); playback, DRM and audio
/// paths are untouched, and the cookie banner / legal / privacy links are
/// deliberately NOT hidden. Registered via
/// `AddScriptToExecuteOnDocumentCreated` so it applies on every document;
/// the CSS itself is scoped to `open.spotify.com` at runtime below.
const HIDE_UPSELLS_JS: &str = r#"
(function () {
  // Desktop-app polish stylesheet: only on the player origin. OAuth
  // (accounts.*) and other allowed origins are untouched; login/error
  // pages keep the native caption via the host-side mode toggle.
  if (location.hostname !== 'open.spotify.com') return;
  var css =
    // Hide download/install + premium prompts (stable selectors only).
    '[data-testid="global-nav-bar"] button[data-testid="upgrade-button"],' +
    'a[href="/download"],' +
    'a[role="menuitem"][href="https://spotify.com/download"],' +
    'a[role="menuitem"][href*="/premium/?ref=web_loggedin_upgrade_menu"]{display:none !important}' +
    // Task 2 custom caption: reserve the right-hand cluster width on
    // Spotify's global nav bar so injected buttons never cover
    // What's New / Friend Activity / avatar. The stylesheet is installed
    // in <head> at DOMContentLoaded, before Spotify's SPA mounts the nav
    // bar, so these rules apply the moment the bar mounts (and on every
    // later SPA remount).
    '[data-testid="global-nav-bar"]{padding-right:140px !important}' +
    // Drag surface (native behavior only): with
    // ICoreWebView2Settings9::IsNonClientRegionSupportEnabled the OS
    // provides drag AND double-click-maximize on app-region:drag; no
    // JS dblclick listener or WM_NCLBUTTONDBLCLK workaround is used.
    // Every interactive descendant is no-drag.
    '[data-testid="global-nav-bar"]{app-region:drag !important}' +
    '[data-testid="global-nav-bar"] a,[data-testid="global-nav-bar"] button,' +
    '[data-testid="global-nav-bar"] input,[data-testid="global-nav-bar"] [contenteditable],' +
    '[data-testid="global-nav-bar"] [role="button"],[data-testid="global-nav-bar"] [role="link"],' +
    '[data-testid="global-nav-bar"] [role="textbox"],[data-testid="global-nav-bar"] [role="searchbox"]{app-region:no-drag !important}' +
    '#rustify-caption-btns{app-region:no-drag !important;position:fixed;top:0;right:0;height:32px;display:flex;z-index:2147483647}' +
    '#rustify-caption-btns button{app-region:no-drag !important;width:46px;height:32px;border:0;background:transparent;color:#b3b3b3;font-size:15px;line-height:32px;cursor:pointer;padding:0}' +
    '#rustify-caption-btns button:hover{background:rgba(255,255,255,.12);color:#fff}' +
    '#rustify-caption-btns button[data-cmd="close"]:hover{background:#e81123;color:#fff}';
  function apply() {
    if (!document.head) return;
    if (!document.getElementById('rustify-hide-upsells')) {
      var el = document.createElement('style');
      el.id = 'rustify-hide-upsells';
      el.textContent = css;
      document.head.appendChild(el);
    }
    // Body may not exist yet on the earliest (interactive) call; the
    // DOMContentLoaded/load re-runs below cover that case.
    if (!document.body) return;
    // Inject caption buttons once (fixed top-right, in the reserved
    // 140px inset). Runs at DOMContentLoaded/load; no observers/polling.
    if (!document.getElementById('rustify-caption-btns')) {
      var bar = document.createElement('div');
      bar.id = 'rustify-caption-btns';
      var cmds = [['minimize', '\u2212', 'Minimize'], ['maximize', '\u2610', 'Maximize or restore'], ['close', '\u00d7', 'Close']];
      for (var i = 0; i < cmds.length; i++) {
        var b = document.createElement('button');
        b.type = 'button';
        b.dataset.cmd = cmds[i][0];
        b.textContent = cmds[i][1];
        b.setAttribute('aria-label', cmds[i][2]);
        b.title = cmds[i][2];
        b.addEventListener('click', function (ev) {
          ev.preventDefault();
          window.chrome.webview.postMessage(ev.currentTarget.dataset.cmd);
        });
        bar.appendChild(b);
      }
      document.body.appendChild(bar);
    }
  }
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', apply, { once: true });
    window.addEventListener('load', apply, { once: true });
  } else {
    apply();
  }
})();
"#;

/// Hosts allowlisted at `https`; `chrome-extension` (the pinned uBlock
/// Origin Lite) and `about:blank` are allowed by scheme instead.
const ALLOWED_HOSTS: [&str; 13] = [
    "open.spotify.com",
    "accounts.spotify.com",
    "www.spotify.com",
    "spotify.com",
    "challenges.cloudflare.com",
    "accounts.google.com",
    "www.google.com",
    // Google OAuth redirect chain passes through YouTube accounts
    // (SetSID -> consent). Without it, "Continue with Google" dies with
    // nav-blocked + page_load=failed ("fries" login). See log evidence.
    "accounts.youtube.com",
    "appleid.apple.com",
    "www.facebook.com",
    "m.facebook.com",
    "web.facebook.com",
    "graph.facebook.com",
];

/// Shell callbacks invoked from the custom caption buttons (Task 2).
/// `minimize` / `maximize` / `close` map to window commands; `close` keeps
/// the locked close-to-tray behavior (handled by the app layer).
pub struct ShellCallbacks {
    pub minimize: Rc<dyn Fn()>,
    pub maximize: Rc<dyn Fn()>,
    pub close: Rc<dyn Fn()>,
}

pub struct WebViewConfig {
    pub user_data_folder: std::path::PathBuf,
    pub browser_arguments: String,
    pub devtools_enabled: bool,
    pub start_url: String,
    pub initial_bounds: (i32, i32),
    pub on_audio_changed: Rc<dyn Fn(bool)>,
    pub on_page_loaded: Rc<dyn Fn()>,
    /// Custom caption button commands (Task 2). Messages are accepted only
    /// from `https://open.spotify.com` with an exact payload match.
    pub shell: Option<ShellCallbacks>,
    /// Called on every successful navigation completion with the source
    /// URL so the app can toggle custom-caption mode by host
    /// (Spotify origin on, everything else native — hard fallback).
    pub on_navigation_url: Rc<dyn Fn(&str)>,
}

/// Private host state. Handler objects and tokens are stored here so
/// the registrations stay alive for the webview's lifetime; the
/// `#[allow(dead_code)]` fields are never read back.
#[allow(dead_code)]
struct HostInner {
    hwnd: HWND,
    initial_bounds: (i32, i32),
    start_url: String,
    devtools_enabled: bool,
    on_audio_changed: Rc<dyn Fn(bool)>,
    on_page_loaded: Rc<dyn Fn()>,
    env: Option<ICoreWebView2Environment>,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    nav_starting_handler: Option<windows::core::IUnknown>,
    nav_starting_token: i64,
    nav_completed_handler: Option<windows::core::IUnknown>,
    nav_completed_token: i64,
    new_window_handler: Option<windows::core::IUnknown>,
    new_window_token: i64,
    permission_handler: Option<windows::core::IUnknown>,
    permission_token: i64,
    download_handler: Option<windows::core::IUnknown>,
    download_token: i64,
    process_failed_handler: Option<windows::core::IUnknown>,
    process_failed_token: i64,
    audio_handler: Option<windows::core::IUnknown>,
    audio_token: i64,
    shell: Option<ShellCallbacks>,
    on_navigation_url: Rc<dyn Fn(&str)>,
    web_message_handler: Option<windows::core::IUnknown>,
    web_message_token: i64,
    /// Environment-recreate attempts remaining for `BrowserProcessExited`
    /// recovery (arm in `new`, decrement per recreate, reset on success).
    /// Bounded so a persistently crashing browser process cannot spin the
    /// STA thread recreating environments forever.
    env_recreate_attempts_left: u32,
    /// Pending backoff timer id for a scheduled environment recreate.
    env_recreate_timer_id: usize,
    /// Captured at startup so `BrowserProcessExited` recovery can recreate
    /// the environment identically (same folder/flags/extensions).
    env_folder: std::path::PathBuf,
    env_options: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions,
    browser_arguments: String,
    /// True after a successful `TrySuspend` until `Resume`/auto-resume
    /// syncs it. Only consulted by `wake()` (which re-queries the real
    /// state via `IsSuspended` when available).
    suspended: bool,
    /// Intentional hibernate: every auto-recreate path (ProcessFailed,
    /// env-create completion, backoff timer) is gated off while true,
    /// so an intentional `Close()` is never mistaken for a crash.
    intentional_close: bool,
    /// A rebuild (post-hibernate recreation) is in flight; guards
    /// against double-create on rapid restore calls.
    rebuild_in_flight: bool,
    /// PIDs whose memory priority we lowered (hidden+paused); restored
    /// to NORMAL on wake. Empty when not lowered.
    lowered_pids: Vec<u32>,
    /// Open OAuth sign-in popup window (second top-level window with
    /// its own controller, same environment/profile). `None` normally.
    popup: Option<PopupWindowState>,
}

/// Sign-in popup window state: a separate top-level window hosting
/// its own WebView2 controller (same environment as the main view,
/// so cookies/session are shared). Opened for OAuth provider
/// sign-in popups (Facebook/Google/Apple); closed automatically
/// when the provider redirects back to a Spotify host, handing the
/// final URL to the main view. Handler objects/tokens are kept
/// alive here for the popup's lifetime (same pattern as HostInner).
#[allow(dead_code)]
struct PopupWindowState {
    hwnd: HWND,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    nav_starting_handler: Option<windows::core::IUnknown>,
    nav_starting_token: i64,
    nav_completed_handler: Option<windows::core::IUnknown>,
    nav_completed_token: i64,
    permission_handler: Option<windows::core::IUnknown>,
    permission_token: i64,
    new_window_handler: Option<windows::core::IUnknown>,
    new_window_token: i64,
    process_failed_handler: Option<windows::core::IUnknown>,
    process_failed_token: i64,
}

const ENV_RECREATE_MAX_ATTEMPTS: u32 = 3;
pub const ENV_RECREATE_TIMER_ID: usize = 9001;
const ENV_RECREATE_BACKOFF_MS: [u32; 3] = [250, 1_000, 4_000];

pub struct WebViewHost {
    inner: Rc<RefCell<HostInner>>,
}

impl WebViewHost {
    /// Re-assert visibility + bounds from a fresh `GetClientRect` read.
    /// Called when this window becomes visible (startup if the controller
    /// already exists, `Restore`, and after navigation starts) because a
    /// controller created while the window was still hidden can otherwise
    /// sit at 0/1x1 bounds and never produce a first presented frame
    /// (intermittent black first paint on rapid relaunches).
    pub fn assert_visible_bounds(&self) {
        let (hwnd, controller) = {
            let guard = self.inner.borrow();
            (guard.hwnd, guard.controller.clone())
        };
        let Some(controller) = controller else {
            return;
        };
        // SAFETY: `controller` is this host's live controller on the STA
        // thread; `visible` is a plain bool result of a query on the
        // caller-owned main window handle.
        let visible = unsafe { IsWindowVisibleWin32(hwnd).as_bool() };
        if visible {
            // SAFETY: live controller on the STA thread (see above).
            if let Err(e) = unsafe { controller.SetIsVisible(true) } {
                logging::log(format!("set_is_visible_error={e}"));
            }
        }
        let mut rect = RECT::default();
        // SAFETY: `hwnd` is this host's stored main window; `&mut rect` is
        // a valid exclusive out-pointer for the synchronous call.
        let fetched = unsafe { GetClientRect(hwnd, &mut rect) };
        if fetched.is_err() {
            return;
        }
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let bounds = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        // SAFETY: live controller on the STA thread; `bounds` is a plain value.
        if let Err(e) = unsafe { controller.SetBounds(bounds) } {
            logging::log(format!("set_bounds_error={e}"));
        }
    }

    pub fn new(hwnd: HWND, config: WebViewConfig) -> windows::core::Result<Self> {
        let inner = Rc::new(RefCell::new(HostInner {
            hwnd,
            initial_bounds: config.initial_bounds,
            start_url: config.start_url.clone(),
            devtools_enabled: config.devtools_enabled,
            on_audio_changed: config.on_audio_changed.clone(),
            on_page_loaded: config.on_page_loaded.clone(),
            env: None,
            controller: None,
            webview: None,
            nav_starting_handler: None,
            nav_starting_token: 0,
            nav_completed_handler: None,
            nav_completed_token: 0,
            new_window_handler: None,
            new_window_token: 0,
            permission_handler: None,
            permission_token: 0,
            download_handler: None,
            download_token: 0,
            process_failed_handler: None,
            process_failed_token: 0,
            audio_handler: None,
            audio_token: 0,
            shell: config.shell,
            on_navigation_url: config.on_navigation_url.clone(),
            web_message_handler: None,
            web_message_token: 0,
            env_folder: config.user_data_folder.clone(),
            // Placeholder, overwritten immediately below (before any
            // recreate can be scheduled) with the real startup options.
            env_options: CoreWebView2EnvironmentOptions::default().into(),
            browser_arguments: config.browser_arguments.clone(),
            env_recreate_attempts_left: ENV_RECREATE_MAX_ATTEMPTS,
            env_recreate_timer_id: 0,
            suspended: false,
            intentional_close: false,
            rebuild_in_flight: false,
            lowered_pids: Vec::new(),
            popup: None,
        }));

        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: `set_additional_browser_arguments` writes through the
        // options object's own `UnsafeCell<String>`; `options` is a
        // plain local not shared with any other thread, and the value
        // is consumed synchronously below (the COM copy is made by the
        // loader call itself).
        unsafe {
            options.set_additional_browser_arguments(config.browser_arguments.clone());
            // Browser extensions must be enabled at environment level or
            // `AddBrowserExtension` (pinned uBOL, see `extensions.rs`)
            // fails. This only permits the one pinned extension our
            // loader installs; it does not enable arbitrary loading.
            options.set_are_browser_extensions_enabled(cfg!(feature = "ublock"));
        }
        if cfg!(feature = "ublock") {
            logging::log("browser_extensions_enabled=on (pinned uBOL only)");
        }
        let options: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions =
            options.into();
        let user_data_folder = HSTRING::from(config.user_data_folder.as_path());
        {
            let mut guard = inner.borrow_mut();
            guard.env_folder = config.user_data_folder.clone();
            guard.env_options = options.clone();
            guard.browser_arguments = config.browser_arguments.clone();
            guard.env_recreate_attempts_left = ENV_RECREATE_MAX_ATTEMPTS;
            guard.env_recreate_timer_id = 0;
        }

        // The initial environment is created by `create_environment`
        // (shared with BrowserProcessExited recovery below). A synchronous
        // failure here is the only error `new` propagates.
        create_environment(inner.clone(), &user_data_folder, &options)?;

        Ok(Self { inner })
    }

    #[allow(dead_code)] // Phase 4/6 readiness checks.
    pub fn is_ready(&self) -> bool {
        self.inner.borrow().webview.is_some()
    }

    /// `WM_TIMER` id for environment-recreate backoff (see
    /// `on_env_recreate_timer`). Exposed for `app.rs` timer routing.
    #[allow(dead_code)]
    pub const RECREATE_TIMER_ID: usize = ENV_RECREATE_TIMER_ID;

    pub fn set_bounds(&self, width: i32, height: i32) {
        // Always remember the latest size: while hibernated there is no
        // controller yet, and the rebuild must create it at the current
        // window size, not a stale startup size.
        let controller = {
            let mut guard = self.inner.borrow_mut();
            guard.initial_bounds = (width, height);
            guard.controller.clone()
        };
        let Some(controller) = controller else {
            return;
        };
        let rect = RECT {
            left: 0,
            top: 0,
            right: width.max(1),
            bottom: height.max(1),
        };
        // SAFETY: `controller` is a live WebView2 controller owned by
        // this host on the STA thread; `rect` is a plain value.
        let result = unsafe { controller.SetBounds(rect) };
        if let Err(e) = result {
            logging::log(format!("set_bounds_error={e}"));
        }
    }

    /// Toggle controller visibility without touching the window or the
    /// memory level. Parking decisions live in `app.rs`/`memory.rs`:
    /// hiding must never imply LOW (a playing renderer stays NORMAL).
    pub fn set_visible(&self, visible: bool) {
        let controller = self.inner.borrow().controller.clone();
        if let Some(controller) = controller {
            // SAFETY: live controller owned by this host on the STA thread.
            let result = unsafe { controller.SetIsVisible(visible) };
            if let Err(e) = result {
                logging::log(format!("set_is_visible_error={e}"));
            }
        }
    }

    pub fn hide_to_tray(&self, hwnd: HWND) {
        // SAFETY: `hwnd` is the caller-owned main window handle on the
        // STA thread; hiding it has no other precondition.
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        self.set_visible(false);
    }

    /// Un-minimize counterpart: make the controller visible again and
    /// re-assert bounds from the restored client rect. The caller applies
    /// the policy Wake (NORMAL) before calling this.
    pub fn restore_from_minimize(&self) {
        self.set_visible(true);
        self.assert_visible_bounds();
    }

    pub fn restore(&self, hwnd: HWND) {
        // Resume-before-visible when suspended (Resume restores NORMAL
        // internally); otherwise the plain NORMAL level.
        self.wake();
        self.set_visible(true);
        // SAFETY: `hwnd` is the caller-owned main window handle on the
        // STA thread; showing it has no other precondition. Minimized
        // windows need `SW_RESTORE` (`SW_SHOW` alone does not
        // un-minimize) — pre-existing bug, fixed here and in `app.rs`.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        }
    }

    pub fn park(&self) {
        self.set_memory_level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, "low");
    }

    /// Suspend the hidden webview (sleeping-tab semantics): script
    /// timers/animations pause and the OS may reuse renderer memory.
    /// Precondition: controller invisible and page not playing (the
    /// policy guarantees both; `TrySuspend` itself reports failure
    /// best-effort). On any failure we fall back to memory-level LOW so
    /// the hidden+paused state still trims.
    /// Lower (or restore) the OS memory priority of this environment's
    /// renderer/GPU/utility processes via `SetProcessInformation`.
    /// The browser process itself is left at NORMAL (control plane).
    /// Best-effort: any failure is logged once per call, never fatal.
    /// Only ever called from the paused+hidden suspend path and the
    /// foreground wake path — never while playing.
    fn apply_memory_priority(&self, low: bool) {
        let env = self.inner.borrow().env.clone();
        let Some(env) = env else { return };
        let env8: ICoreWebView2Environment8 = match env.cast() {
            Ok(e) => e,
            Err(_) => {
                logging::log("mempri=unavailable (no ICoreWebView2Environment8)");
                return;
            }
        };
        // SAFETY: live cast from this host's environment on the STA thread.
        let collection = match unsafe { env8.GetProcessInfos() } {
            Ok(c) => c,
            Err(e) => {
                logging::log(format!("mempri=list_error code={:#x}", e.code().0));
                return;
            }
        };
        let mut count: u32 = 0;
        // SAFETY: `&mut count` is a valid out slot for the synchronous call.
        if unsafe { collection.Count(&mut count) }.is_err() {
            return;
        }
        let level = if low { 2u32 } else { 5u32 }; // LOW / NORMAL (MEMORY_PRIORITY_*)
        let mut pids: Vec<u32> = Vec::new();
        for i in 0..count {
            let info = match unsafe { collection.GetValueAtIndex(i) } {
                Ok(info) => info,
                Err(_) => continue,
            };
            let mut kind = COREWEBVIEW2_PROCESS_KIND(0);
            let mut pid: i32 = 0;
            // SAFETY: both are valid out slots for synchronous getters.
            if unsafe { info.Kind(&mut kind) }.is_err()
                || unsafe { info.ProcessId(&mut pid) }.is_err()
                || pid <= 0
            {
                continue;
            }
            if kind == COREWEBVIEW2_PROCESS_KIND_BROWSER {
                continue;
            }
            pids.push(pid as u32);
        }
        let mut ok = 0u32;
        let mut fail = 0u32;
        for pid in &pids {
            if set_process_memory_priority(*pid, level) {
                ok += 1;
            } else {
                fail += 1;
            }
        }
        let total = pids.len();
        if low {
            self.inner.borrow_mut().lowered_pids = pids;
        } else {
            self.inner.borrow_mut().lowered_pids.clear();
        }
        logging::log(format!(
            "mempri={} ok={ok} fail={fail} total={total}",
            if low { "low" } else { "normal" },
        ));
    }

    pub fn suspend(&self) {
        if self.inner.borrow().suspended {
            return;
        }
        let webview = self.inner.borrow().webview.clone();
        let Some(webview) = webview else {
            return;
        };
        let core3: ICoreWebView2_3 = match webview.cast() {
            Ok(c) => c,
            Err(_) => {
                logging::log("suspend=unavailable (no ICoreWebView2_3), falling back to LOW");
                self.park();
                return;
            }
        };
        // Trim first while the renderer can still run its purge code
        // (measured: a frozen renderer's working set lingers until OS
        // pressure reuses it, while LOW expels it within seconds), then
        // suspend to freeze timers so the trimmed state cannot creep
        // back. `TrySuspend` re-asserts LOW internally; `wake()` only
        // ever Resumes-or-NORMALs based on the queried suspended state,
        // so the two never fight over the level.
        self.set_memory_level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, "low");
        let inner = self.inner.clone();
        let handler = TrySuspendCompletedHandler::create(Box::new(
            move |error: windows::core::Result<()>, is_successful: bool| {
                match error {
                    Err(e) => {
                        logging::log(format!("suspend_error code={:#x}, falling back to LOW", e.code().0));
                        inner.borrow_mut().suspended = false;
                        apply_memory_level(&inner, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, "low");
                    }
                    Ok(()) if is_successful => {
                        inner.borrow_mut().suspended = true;
                        logging::log("suspend=ok");
                        // Hidden+paused: let the OS trim these pages
                        // first under pressure. Restored on wake.
                        apply_memory_priority_to(&inner, true);
                    }
                    Ok(()) => {
                        logging::log("suspend=failed (best-effort), falling back to LOW");
                        inner.borrow_mut().suspended = false;
                        apply_memory_level(&inner, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, "low");
                    }
                }
                Ok(())
            },
        ));
        // SAFETY: `core3` is a live cast from this host's webview on the
        // STA thread; the handler is a COM object the runtime AddRefs
        // for the async completion (same pattern as PF recovery).
        // Controller must already be invisible (`set_visible(false)` ran
        // before this is called); otherwise the call fails sync with
        // ERROR_INVALID_STATE and we fall back to LOW.
        match unsafe { core3.TrySuspend(&handler) } {
            Ok(()) => logging::log("suspend=requested"),
            Err(e) => {
                logging::log(format!("suspend_call_error code={:#x}, falling back to LOW", e.code().0));
                self.park();
            }
        }
    }

    /// Resume a suspended webview (also restores NORMAL internally).
    /// Harmless when not suspended.
    pub fn resume(&self) {
        let webview = self.inner.borrow().webview.clone();
        let Some(webview) = webview else {
            return;
        };
        let core3: ICoreWebView2_3 = match webview.cast() {
            Ok(c) => c,
            Err(_) => {
                self.inner.borrow_mut().suspended = false;
                self.set_memory_level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, "normal");
                return;
            }
        };
        // SAFETY: live cast on the STA thread (see `suspend`).
        match unsafe { core3.Resume() } {
            Ok(()) => {
                self.inner.borrow_mut().suspended = false;
                logging::log("resume=ok");
            }
            Err(e) => {
                logging::log(format!("resume_error code={:#x}", e.code().0));
                self.inner.borrow_mut().suspended = false;
                self.set_memory_level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, "normal");
            }
        }
    }

    /// Best-effort real suspended state from the runtime (visibility
    /// changes auto-resume behind our back, so the cached flag alone
    /// is not authoritative).
    fn query_suspended(&self) -> Option<bool> {
        let webview = self.inner.borrow().webview.clone()?;
        let core3: ICoreWebView2_3 = webview.cast().ok()?;
        let mut suspended = BOOL(0);
        // SAFETY: live cast; `&mut suspended` is a valid out slot.
        unsafe { core3.IsSuspended(&mut suspended).ok()? };
        Some(suspended.as_bool())
    }

    pub fn wake(&self) {
        // Foreground again: undo any memory-priority lowering first
        // (cheap, synchronous; the pages fault back at NORMAL priority).
        if !self.inner.borrow().lowered_pids.is_empty() {
            self.apply_memory_priority(false);
        }
        match self.query_suspended() {
            Some(true) => self.resume(),
            Some(false) => {
                self.inner.borrow_mut().suspended = false;
                self.set_memory_level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, "normal");
            }
            None => {
                if self.inner.borrow().suspended {
                    self.resume();
                } else {
                    self.set_memory_level(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, "normal");
                }
            }
        }
    }

    fn set_memory_level(&self, level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL, label: &str) {
        apply_memory_level(&self.inner, level, label);
    }

    /// Intentionally tear the webview down (hibernate): closes the
    /// controller *and* drops the environment so the browser process
    /// exits — the only way to reclaim committed renderer memory.
    /// Login/profile state lives in the user-data folder and survives.
    /// All auto-recreate paths stay gated off until `rebuild()`.
    pub fn hibernate(&self) {
        {
            let mut guard = self.inner.borrow_mut();
            if guard.intentional_close {
                return;
            }
            // Set BEFORE Close(): any ProcessFailed queued by the close
            // must be ignored as intentional, never auto-recreated.
            guard.intentional_close = true;
            guard.rebuild_in_flight = false;
        }
        let hwnd = self.inner.borrow().hwnd;
        crate::platform::kill_timer(hwnd, ENV_RECREATE_TIMER_ID);
        self.inner.borrow_mut().env_recreate_timer_id = 0;
        teardown_webview(&self.inner, true);
        logging::log("hibernate=complete (webview closed, profile retained)");
    }

    /// True when hibernated (intentionally closed, no controller).
    pub fn is_hibernated(&self) -> bool {
        let guard = self.inner.borrow();
        guard.intentional_close && guard.controller.is_none()
    }

    /// Recreate environment+controller after hibernate, reusing the
    /// same folder/options as startup and crash recovery. No-op unless
    /// hibernated and not already rebuilding. Resets the recreate
    /// budget first so a single wake failure cannot brick the player.
    pub fn rebuild(&self) {
        let (folder, options) = {
            let mut guard = self.inner.borrow_mut();
            if guard.rebuild_in_flight || !guard.intentional_close {
                return;
            }
            guard.intentional_close = false;
            guard.rebuild_in_flight = true;
            guard.env_recreate_attempts_left = ENV_RECREATE_MAX_ATTEMPTS;
            (
                HSTRING::from(guard.env_folder.as_os_str()),
                guard.env_options.clone(),
            )
        };
        logging::log("hibernate_rebuild=requested");
        if let Err(e) = create_environment(self.inner.clone(), &folder, &options) {
            logging::log(format!(
                "hibernate_rebuild_call_failed code={:#x}",
                e.code().0
            ));
            schedule_env_recreate_attempt(&self.inner, "hibernate_rebuild_failed");
        }
    }
}

/// Tear down controller+webview (and optionally the environment),
/// clearing every stored handler/token. Shared by ProcessFailed
/// recovery and intentional hibernate. Borrow discipline: all state
/// mutation happens in one borrow; `Close()` runs after it drops.
fn teardown_webview(inner: &Rc<RefCell<HostInner>>, drop_env: bool) {
    // The popup controller belongs to this environment: it must be
    // closed (and its window destroyed) before the environment goes.
    teardown_signin_popup(inner, "teardown");
    let old_controller = {
        let mut guard = inner.borrow_mut();
        let old = guard.controller.take();
        guard.webview = None;
        guard.suspended = false;
        if drop_env {
            guard.env = None;
        }
        guard.nav_starting_handler = None;
        guard.nav_starting_token = 0;
        guard.nav_completed_handler = None;
        guard.nav_completed_token = 0;
        guard.new_window_handler = None;
        guard.new_window_token = 0;
        guard.permission_handler = None;
        guard.permission_token = 0;
        guard.download_handler = None;
        guard.download_token = 0;
        guard.process_failed_handler = None;
        guard.process_failed_token = 0;
        guard.audio_handler = None;
        guard.audio_token = 0;
        guard.web_message_handler = None;
        guard.web_message_token = 0;
        old
    };
    if let Some(old) = old_controller {
        // SAFETY: `old` is this host's live controller taken out of
        // `HostInner` above; closing releases the webview/browser.
        let _ = unsafe { old.Close() };
    }
}

// ---------------------------------------------------------------------
// Sign-in popup window: a dedicated top-level window (own WebView2
// controller, same environment/profile as the main view) for OAuth
// provider sign-in popups (Facebook/Google/Apple). The provider
// login happens there — the player page underneath is never
// replaced — and when the provider redirects back to a Spotify
// host the popup closes itself and hands the final URL to the main
// view. All on the STA thread, callback-driven like the main host.
// ---------------------------------------------------------------------

const SIGNIN_POPUP_CLASS_NAME: &str = "RustifySigninPopup";

fn register_signin_popup_class(instance: HINSTANCE) -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| {
        // SAFETY: IDC_ARROW/IDI_APPLICATION are shared system resources; None asks the system for them, and a null default is used if loading fails.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        // SAFETY: BLACK_BRUSH is a system stock object (never deleted); wrapping its raw pointer as HBRUSH is a pure reinterpretation.
        let brush = HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0);
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(signin_popup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: icon,
            hCursor: cursor,
            hbrBackground: brush,
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("RustifySigninPopup"),
        };
        // SAFETY: `class` is fully initialized for the call and RegisterClassW copies it into system-owned storage.
        let atom = unsafe { RegisterClassW(&class as *const WNDCLASSW) };
        atom != 0 || unsafe { GetLastError() } == ERROR_CLASS_ALREADY_EXISTS
    })
}

/// Window procedure for the sign-in popup. `lpCreateParams` is the
/// `Rc<RefCell<HostInner>>` clone handed over via `Rc::into_raw` in
/// `open_signin_popup`; ownership lives in `GWLP_USERDATA` until
/// `WM_DESTROY` reclaims it with `Rc::from_raw` (exactly once).
unsafe extern "system" fn signin_popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        if lparam.0 == 0 {
            return LRESULT(0);
        }
        // SAFETY: for WM_NCCREATE the OS guarantees `lparam` points to a valid CREATESTRUCTW for this call; reading lpCreateParams is in bounds.
        let create_params = unsafe { (*(lparam.0 as *const CREATESTRUCTW)).lpCreateParams };
        if create_params.is_null() {
            return LRESULT(0);
        }
        // SAFETY: GWLP_USERDATA is a valid slot on the window being created, and `create_params` is the into_raw Rc pointer from open_signin_popup.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create_params as isize);
        }
        return LRESULT(1);
    }
    // SAFETY: GWLP_USERDATA is a valid index for any HWND during dispatch; zero means WM_NCCREATE has not stored a pointer yet.
    // NOTE: Rc::into_raw returns a pointer to the Rc's CONTENTS
    // (RefCell<HostInner>), not to the Rc itself — userdata must be
    // typed as such (mis-typing it as *const Rc<..> dereferences
    // garbage and crashes; caught live via the Google sign-in path).
    let inner_ptr =
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<HostInner>;
    if inner_ptr.is_null() {
        // SAFETY: standard default handling for OS-dispatched messages on a valid HWND.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: non-null userdata points to the RefCell contents of the Rc clone owned by this window (see fn docs); other messages borrow it for the call, only WM_DESTROY takes ownership back.
    let inner_cell = unsafe { &*inner_ptr };
    match msg {
        WM_SIZE => {
            let controller = inner_cell
                .borrow()
                .popup
                .as_ref()
                .and_then(|p| p.controller.clone());
            if let Some(controller) = controller {
                let mut rect = RECT::default();
                if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
                    // SAFETY: live popup controller on the STA thread; rect is a plain value.
                    let _ = unsafe { controller.SetBounds(rect) };
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // User clicked the popup's close button: tear down
            // (DestroyWindow inside reclaims the userdata Rc via
            // WM_DESTROY, hence ManuallyDrop here — we may borrow
            // the Rc for the call but must not drop our view of it),
            // so nothing below may touch the userdata pointer.
            let inner_rc = std::mem::ManuallyDrop::new(unsafe {
                Rc::from_raw(inner_ptr as *mut RefCell<HostInner>)
            });
            teardown_signin_popup(&inner_rc, "user_close");
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: inner_ptr came from Rc::into_raw in
            // open_signin_popup and ownership returns here, once.
            let _reclaimed =
                unsafe { Rc::from_raw(inner_ptr as *mut RefCell<HostInner>) };
            // SAFETY: standard default handling on a valid HWND.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => {
            // SAFETY: standard default handling on a valid HWND.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

/// Desired popup window rect centered on the main window (window
/// coordinates, not client). Falls back to a sane default rect if
/// the main window rect is unavailable.
fn popup_window_rect(main_hwnd: HWND) -> (i32, i32, i32, i32) {
    let mut main_rect = RECT::default();
    let (mw, mh, mx, my) = if unsafe { GetWindowRect(main_hwnd, &mut main_rect) }.is_ok() {
        (
            (main_rect.right - main_rect.left).clamp(360, 1920),
            (main_rect.bottom - main_rect.top).clamp(480, 1200),
            main_rect.left,
            main_rect.top,
        )
    } else {
        (1024, 768, 0, 0)
    };
    let win_w = 520i32.min(mw);
    let win_h = 700i32.min(mh);
    let x = mx + ((mw - win_w) / 2).max(0);
    let y = my + ((mh - win_h) / 2).max(0);
    (x, y, win_w, win_h)
}

/// Open the dedicated sign-in popup window for an OAuth provider
/// URL and navigate its own controller there. If a popup is
/// already open, raise and focus it instead of doing nothing (the
/// user may have Alt+Tabbed away or lost it behind the main
/// window; the intercepted main-view navigation is still cancelled
/// by the caller). The popup closes itself via
/// `complete_signin_popup` on return to Spotify, or via its close
/// button / `teardown_signin_popup`.
fn open_signin_popup(inner: &Rc<RefCell<HostInner>>, uri: &str) {
    let (env, main_hwnd) = {
        let guard = inner.borrow();
        (guard.env.clone(), guard.hwnd)
    };
    let Some(env) = env else {
        logging::log("popup_open_failed reason=no_env");
        return;
    };
    let existing_hwnd = {
        let guard = inner.borrow();
        guard.popup.as_ref().map(|p| p.hwnd)
    };
    if let Some(hwnd) = existing_hwnd {
        // Already open (maybe minimized or behind the main window
        // after Alt+Tab): restore + raise + focus instead of
        // silently swallowing the user's sign-in click.
        logging::log(format!(
            "popup_already_open-raised host={}",
            host_of(uri)
        ));
        // SAFETY: `hwnd` is the live popup window created below on
        // this thread; these calls take it by value.
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
        }
        return;
    }
    // SAFETY: null module asks for the current process handle; failure returns Err.
    let module = match unsafe { GetModuleHandleW(PCWSTR::null()) } {
        Ok(m) => m,
        Err(e) => {
            logging::log(format!(
                "popup_open_failed reason=module code={:#x}",
                e.code().0
            ));
            return;
        }
    };
    let instance = HINSTANCE::from(module);
    if !register_signin_popup_class(instance) {
        logging::log("popup_open_failed reason=register_class");
        return;
    }
    let (x, y, w, h) = popup_window_rect(main_hwnd);
    let style: WINDOW_STYLE =
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    // Title names the sign-in destination host, so it's always
    // obvious where credentials are being typed.
    let host = host_of(uri);
    let title = if host == "unknown" {
        "Sign in".to_string()
    } else {
        format!("Sign in — {host}")
    };
    let title_wide: Vec<u16> = title
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // Hand one Rc clone to the window (GWLP_USERDATA); reclaimed by
    // the popup wnd-proc on WM_DESTROY, or below if creation fails.
    let inner_ptr = Rc::into_raw(inner.clone());
    // SAFETY: class/instance/title buffers are live locals for this synchronous call; inner_ptr outlives the window per the ownership note above.
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RustifySigninPopup"),
            PCWSTR(title_wide.as_ptr()),
            style,
            x,
            y,
            w,
            h,
            // Owned by the main window: stays above it in z-order,
            // groups with it on the taskbar/Alt+Tab, and minimizes
            // together with it instead of getting lost behind it.
            Some(main_hwnd),
            None,
            Some(instance),
            Some(inner_ptr as *const c_void),
        )
    };
    let hwnd = match hwnd {
        Ok(h) => h,
        Err(e) => {
            // SAFETY: creation failed, so no window owns inner_ptr; reclaim it here.
            let _ = unsafe { Rc::from_raw(inner_ptr) };
            logging::log(format!(
                "popup_create_failed code={:#x}",
                e.code().0
            ));
            return;
        }
    };
    {
        let mut guard = inner.borrow_mut();
        if guard.popup.is_some() {
            drop(guard);
            let _ = unsafe { DestroyWindow(hwnd) };
            return;
        }
        guard.popup = Some(PopupWindowState {
            hwnd,
            controller: None,
            webview: None,
            nav_starting_handler: None,
            nav_starting_token: 0,
            nav_completed_handler: None,
            nav_completed_token: 0,
            permission_handler: None,
            permission_token: 0,
            new_window_handler: None,
            new_window_token: 0,
            process_failed_handler: None,
            process_failed_token: 0,
        });
    }
    // SAFETY: `hwnd` was just created above on this thread.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    logging::log(format!("popup_opening host={host}"));

    let ctrl_inner = inner.clone();
    let nav_uri = uri.to_string();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |error: windows::core::Result<()>, controller: Option<ICoreWebView2Controller>| {
            if let Err(e) = error {
                logging::log(format!(
                    "popup_controller_failed code={:#x}",
                    e.code().0
                ));
                teardown_signin_popup(&ctrl_inner, "controller_failed");
                return Ok(());
            }
            let Some(controller) = controller else {
                logging::log("popup_controller_failed code=0x0");
                teardown_signin_popup(&ctrl_inner, "controller_failed");
                return Ok(());
            };
            // Closed already (user X, teardown, hibernate) while
            // creation was in flight: close the late controller.
            let still_open = ctrl_inner
                .borrow()
                .popup
                .as_ref()
                .is_some_and(|p| p.hwnd == hwnd);
            if !still_open {
                // SAFETY: just-created live controller on the STA thread.
                let _ = unsafe { controller.Close() };
                return Ok(());
            }
            {
                let mut guard = ctrl_inner.borrow_mut();
                if let Some(popup) = guard.popup.as_mut() {
                    if popup.hwnd == hwnd {
                        popup.controller = Some(controller.clone());
                    }
                }
            }
            let mut rect = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok()
                && rect.right > rect.left
                && rect.bottom > rect.top
            {
                // SAFETY: live controller on the STA thread; rect is a plain value.
                let _ = unsafe { controller.SetBounds(rect) };
            }
            // SAFETY: the controller owns the core webview; reading it back is a synchronous getter on the STA thread.
            match unsafe { controller.CoreWebView2() } {
                Ok(webview) => {
                    {
                        let mut guard = ctrl_inner.borrow_mut();
                        if let Some(popup) = guard.popup.as_mut() {
                            if popup.hwnd == hwnd {
                                popup.webview = Some(webview.clone());
                            }
                        }
                    }
                    register_signin_popup_handlers(ctrl_inner.clone(), webview.clone());
                    let devtools_enabled = ctrl_inner.borrow().devtools_enabled;
                    // SAFETY: live webview on the STA thread.
                    if let Ok(settings) = unsafe { webview.Settings() } {
                        apply_desktop_settings(&settings, devtools_enabled, false);
                    }
                    let target = HSTRING::from(nav_uri.as_str());
                    // SAFETY: live webview on the STA thread; target outlives the call.
                    let _ = unsafe { webview.Navigate(&target) };
                }
                Err(e) => {
                    logging::log(format!(
                        "popup_webview_failed code={:#x}",
                        e.code().0
                    ));
                    teardown_signin_popup(&ctrl_inner, "webview_failed");
                }
            }
            Ok(())
        },
    ));
    // SAFETY: `env` is the stored live environment, `hwnd` is the
    // just-created popup window, and `handler` keeps the host Rc
    // alive after this synchronous call returns.
    if let Err(e) = unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) } {
        logging::log(format!(
            "popup_controller_failed code={:#x}",
            e.code().0
        ));
        teardown_signin_popup(inner, "controller_create_failed");
    }
}

/// Close and destroy the sign-in popup (if any): closes its
/// controller, then destroys its window (which reclaims the
/// userdata Rc clone in WM_DESTROY). Borrow discipline: state is
/// taken out in one borrow; Close/DestroyWindow run after it drops.
fn teardown_signin_popup(inner: &Rc<RefCell<HostInner>>, reason: &str) {
    let state = inner.borrow_mut().popup.take();
    let Some(state) = state else {
        return;
    };
    logging::log(format!("popup_closed reason={reason}"));
    if let Some(controller) = &state.controller {
        // SAFETY: live popup controller on the STA thread.
        let _ = unsafe { controller.Close() };
    }
    if !state.hwnd.0.is_null() {
        // SAFETY: `state.hwnd` is this popup's window, created by
        // open_signin_popup on this thread. DestroyWindow runs
        // WM_DESTROY synchronously (reclaims userdata Rc).
        let _ = unsafe { DestroyWindow(state.hwnd) };
    }
}

/// OAuth finished in the popup: close it and navigate the MAIN
/// view to the final Spotify URL (carrying any auth params), so
/// the player page picks the session up exactly like a same-tab
/// redirect would.
fn complete_signin_popup(inner: &Rc<RefCell<HostInner>>, url: &str) {
    logging::log(format!(
        "popup_signin_complete host={}",
        host_of(url)
    ));
    teardown_signin_popup(inner, "complete");
    let main_webview = inner.borrow().webview.clone();
    if let Some(webview) = main_webview {
        let target = HSTRING::from(url);
        // SAFETY: live main webview on the STA thread; target outlives the call.
        let _ = unsafe { webview.Navigate(&target) };
    }
}

/// Wire the popup webview's handlers (stored in PopupWindowState):
/// same navigation allowlist as the main view, permission denial,
/// nested popups blocked, and completion detection (return to a
/// Spotify host closes the popup and resumes in the main view).
fn register_signin_popup_handlers(inner: Rc<RefCell<HostInner>>, webview: ICoreWebView2) {
    // --- NavigationStarting -------------------------------------------
    let nav_starting = NavigationStartingEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2NavigationStartingEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            let uri = {
                let mut pwstr = PWSTR::null();
                // SAFETY: `args` is the live event-args object for this
                // callback; `take_pwstr` frees the returned PWSTR.
                match unsafe { args.Uri(&mut pwstr) } {
                    Ok(()) => webview2_com::take_pwstr(pwstr),
                    Err(_) => String::new(),
                }
            };
            if is_popup_navigation_allowed(&uri) {
                return Ok(());
            }
            // SAFETY: `args` is live for this callback; cancelling a
            // disallowed navigation is its purpose.
            let _ = unsafe { args.SetCancel(true) };
            logging::log(format!(
                "popup_nav_blocked host={}",
                host_of(&uri)
            ));
            if is_external_link_allowed(&uri) {
                open_external(&uri);
            }
            Ok(())
        },
    ));
    let mut token: i64 = 0;
    match unsafe { webview.add_NavigationStarting(&nav_starting, &mut token) } {
        Ok(()) => {
            if let Some(popup) = inner.borrow_mut().popup.as_mut() {
                popup.nav_starting_handler =
                    nav_starting.cast::<windows::core::IUnknown>().ok();
                popup.nav_starting_token = token;
            }
        }
        Err(e) => logging::log(format!("popup_nav_starting_handler_error={e}")),
    }

    // --- NavigationCompleted ------------------------------------------
    let nav_inner = inner.clone();
    let nav_completed = NavigationCompletedEventHandler::create(Box::new(
        move |sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2NavigationCompletedEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut success = BOOL(0);
            // SAFETY: `args` is live for this callback.
            let success = unsafe { args.IsSuccess(&mut success) }
                .map(|()| success.as_bool())
                .unwrap_or(false);
            if !success {
                logging::log("popup_page_load=failed");
                return Ok(());
            }
            let source = sender
                .as_ref()
                .map(|core| {
                    let mut pwstr = PWSTR::null();
                    // SAFETY: `core` is the live sender webview for
                    // this callback; `take_pwstr` frees the PWSTR.
                    match unsafe { core.Source(&mut pwstr) } {
                        Ok(()) => webview2_com::take_pwstr(pwstr),
                        Err(_) => String::new(),
                    }
                })
                .unwrap_or_default();
            logging::log(format!(
                "popup_page_load=finished host={}",
                host_of(&source)
            ));
            if is_signin_completion_url(&source) {
                complete_signin_popup(&nav_inner, &source);
            }
            Ok(())
        },
    ));
    let mut token: i64 = 0;
    match unsafe { webview.add_NavigationCompleted(&nav_completed, &mut token) } {
        Ok(()) => {
            if let Some(popup) = inner.borrow_mut().popup.as_mut() {
                popup.nav_completed_handler =
                    nav_completed.cast::<windows::core::IUnknown>().ok();
                popup.nav_completed_token = token;
            }
        }
        Err(e) => logging::log(format!("popup_nav_completed_handler_error={e}")),
    }

    // --- PermissionRequested: deny everything (same as main view) -----
    let permission = PermissionRequestedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2PermissionRequestedEventArgs>| {
            if let Some(args) = args {
                // SAFETY: `args` is live for this callback; denying via
                // SetState is the documented use.
                let _ = unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY) };
            }
            Ok(())
        },
    ));
    let mut token: i64 = 0;
    match unsafe { webview.add_PermissionRequested(&permission, &mut token) } {
        Ok(()) => {
            if let Some(popup) = inner.borrow_mut().popup.as_mut() {
                popup.permission_handler =
                    permission.cast::<windows::core::IUnknown>().ok();
                popup.permission_token = token;
            }
        }
        Err(e) => logging::log(format!("popup_permission_handler_error={e}")),
    }

    // --- NewWindowRequested: no nested popups --------------------------
    let new_window = NewWindowRequestedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2NewWindowRequestedEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            // SAFETY: `args` is live for this callback; handled stops
            // WebView2 opening a nested window from the popup.
            let _ = unsafe { args.SetHandled(true) };
            let uri = {
                let mut pwstr = PWSTR::null();
                // SAFETY: live args for this callback; take_pwstr frees.
                match unsafe { args.Uri(&mut pwstr) } {
                    Ok(()) => webview2_com::take_pwstr(pwstr),
                    Err(_) => String::new(),
                }
            };
            logging::log(format!(
                "popup_nested_blocked host={}",
                host_of(&uri)
            ));
            Ok(())
        },
    ));
    let mut token: i64 = 0;
    match unsafe { webview.add_NewWindowRequested(&new_window, &mut token) } {
        Ok(()) => {
            if let Some(popup) = inner.borrow_mut().popup.as_mut() {
                popup.new_window_handler =
                    new_window.cast::<windows::core::IUnknown>().ok();
                popup.new_window_token = token;
            }
        }
        Err(e) => logging::log(format!("popup_new_window_handler_error={e}")),
    }

    // --- ProcessFailed: tear the popup down (main view unaffected) ----
    let pf_inner = inner.clone();
    let process_failed = ProcessFailedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              _args: Option<ICoreWebView2ProcessFailedEventArgs>| {
            logging::log("popup_process_failed");
            teardown_signin_popup(&pf_inner, "process_failed");
            Ok(())
        },
    ));
    let mut token: i64 = 0;
    match unsafe { webview.add_ProcessFailed(&process_failed, &mut token) } {
        Ok(()) => {
            if let Some(popup) = inner.borrow_mut().popup.as_mut() {
                popup.process_failed_handler =
                    process_failed.cast::<windows::core::IUnknown>().ok();
                popup.process_failed_token = token;
            }
        }
        Err(e) => logging::log(format!("popup_process_failed_handler_error={e}")),
    }
}

/// Free-function form of `apply_memory_priority` for async handlers.
fn apply_memory_priority_to(inner: &Rc<RefCell<HostInner>>, low: bool) {
    let env = inner.borrow().env.clone();
    let Some(env) = env else { return };
    let env8: ICoreWebView2Environment8 = match env.cast() {
        Ok(e) => e,
        Err(_) => {
            logging::log("mempri=unavailable (no ICoreWebView2Environment8)");
            return;
        }
    };
    let collection = match unsafe { env8.GetProcessInfos() } {
        Ok(c) => c,
        Err(e) => {
            logging::log(format!("mempri=list_error code={:#x}", e.code().0));
            return;
        }
    };
    let mut count: u32 = 0;
    if unsafe { collection.Count(&mut count) }.is_err() {
        return;
    }
    let level = if low { 2u32 } else { 5u32 };
    let mut pids: Vec<u32> = Vec::new();
    for i in 0..count {
        let info = match unsafe { collection.GetValueAtIndex(i) } {
            Ok(info) => info,
            Err(_) => continue,
        };
        let mut kind = COREWEBVIEW2_PROCESS_KIND(0);
        let mut pid: i32 = 0;
        if unsafe { info.Kind(&mut kind) }.is_err()
            || unsafe { info.ProcessId(&mut pid) }.is_err()
            || pid <= 0
        {
            continue;
        }
        if kind == COREWEBVIEW2_PROCESS_KIND_BROWSER {
            continue;
        }
        pids.push(pid as u32);
    }
    let mut ok = 0u32;
    let mut fail = 0u32;
    for pid in &pids {
        if set_process_memory_priority(*pid, level) {
            ok += 1;
        } else {
            fail += 1;
        }
    }
    let total = pids.len();
    if low {
        inner.borrow_mut().lowered_pids = pids;
    } else {
        inner.borrow_mut().lowered_pids.clear();
    }
    logging::log(format!(
        "mempri={} ok={ok} fail={fail} total={total}",
        if low { "low" } else { "normal" },
    ));
}

/// Set one process's default memory priority (best-effort).
/// `level`: 2 = MEMORY_PRIORITY_LOW, 5 = MEMORY_PRIORITY_NORMAL.
fn set_process_memory_priority(pid: u32, level: u32) -> bool {
    // SAFETY: `PROCESS_SET_INFORMATION` is the documented access
    // `SetProcessInformation` requires (query-limited alone is denied
    // cross-process); the handle is closed here.
    let handle = match unsafe { OpenProcess(PROCESS_SET_INFORMATION, false, pid) } {
        Ok(h) => h,
        Err(_) => return false,
    };
    let info = MEMORY_PRIORITY_INFORMATION {
        MemoryPriority: windows::Win32::System::Threading::MEMORY_PRIORITY(level),
    };
    // SAFETY: `info` is a live struct passed by pointer for the
    // synchronous call; class+size match the struct per the docs.
    let result = unsafe {
        SetProcessInformation(
            handle,
            ProcessMemoryPriority,
            &info as *const _ as *const core::ffi::c_void,
            core::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32,
        )
    };
    // SAFETY: `handle` is ours from `OpenProcess` above; closed exactly once.
    let _ = unsafe { CloseHandle(handle) };
    result.is_ok()
}

/// Apply `MemoryUsageTargetLevel` to the stored webview (if any).
/// Free-function form so async completion handlers can reuse it.
fn apply_memory_level(
    inner: &Rc<RefCell<HostInner>>,
    level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL,
    label: &str,
) {
    let webview = inner.borrow().webview.clone();
    let Some(webview) = webview else {
        return;
    };
    let core19: Option<ICoreWebView2_19> = webview.cast().ok();
    let Some(core19) = core19 else {
        return;
    };
    // SAFETY: `core19` is a live `ICoreWebView2_19` cast from this
    // host's own webview on the STA thread.
    let result = unsafe { core19.SetMemoryUsageTargetLevel(level) };
    match result {
        Ok(()) => logging::log(format!("memory={label} ok")),
        Err(e) => logging::log(format!("memory={label} error={e}")),
    }
}

/// (Re)create the WebView2 environment asynchronously. Used at startup and
/// by `BrowserProcessExited` recovery (a dead browser process invalidates
/// the environment itself, so recreating only the controller would call
/// into a corpse). On success the attempt budget resets. The caller owns
/// `folder`/`options` for the synchronous call; completion keeps `inner`.
fn create_environment(
    inner: Rc<RefCell<HostInner>>,
    folder: &HSTRING,
    options: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions,
) -> Result<(), windows::core::Error> {
    let env_inner = inner.clone();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |error: windows::core::Result<()>, environment: Option<ICoreWebView2Environment>| {
            match error {
                Err(e) => {
                    logging::log(format!("webview_env_failed code={:#x}", e.code().0));
                    // Retry within the recreate budget (initial creation
                    // counts as attempt 1 of the same budget).
                    schedule_env_recreate_attempt(&env_inner, "env_create_failed");
                    Ok(())
                }
                Ok(()) => {
                    let Some(environment) = environment else {
                        logging::log("webview_env_failed code=0x0");
                        schedule_env_recreate_attempt(&env_inner, "env_create_null");
                        return Ok(());
                    };
                    if env_inner.borrow().intentional_close {
                        // Hibernate landed while creation was in flight:
                        // drop the fresh environment instead of storing
                        // it and resurrecting the player.
                        logging::log("env_create_ignored reason=intentional_close");
                        return Ok(());
                    }
                    {
                        let mut guard = env_inner.borrow_mut();
                        guard.env = Some(environment);
                        // Healthy environment: restore the full budget.
                        guard.env_recreate_attempts_left = ENV_RECREATE_MAX_ATTEMPTS;
                        guard.env_recreate_timer_id = 0;
                    }
                    create_controller(env_inner.clone());
                    Ok(())
                }
            }
        },
    ));

    // SAFETY: `folder` and `options` are caller-owned locals living through
    // this synchronous loader call; `PCWSTR::null()` selects the default
    // browser executable folder. The completion handler keeps the host
    // `Rc` alive after the call returns.
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), folder, Some(options), &handler)
    }
}

/// If attempts remain, arm a one-shot STA timer to recreate the environment
/// after an exponentially growing backoff (250ms -> 1s -> 4s), then return
/// `true`. Returns `false` (and logs `env_recreate_exhausted`) when spent.
fn schedule_env_recreate_attempt(inner: &Rc<RefCell<HostInner>>, reason: &str) -> bool {
    let (hwnd, backoff_ms) = {
        let mut guard = inner.borrow_mut();
        if guard.intentional_close {
            logging::log(format!(
                "env_recreate_ignored reason={reason} (intentional_close)"
            ));
            return false;
        }
        if guard.env_recreate_attempts_left == 0 {
            // A failed hibernate rebuild must not wedge `rebuild_in_flight`.
            guard.rebuild_in_flight = false;
            logging::log(format!(
                "env_recreate_exhausted reason={reason} (giving up; app stays on blank window)"
            ));
            return false;
        }
        let used = (ENV_RECREATE_MAX_ATTEMPTS - guard.env_recreate_attempts_left) as usize;
        let backoff = ENV_RECREATE_BACKOFF_MS[used.min(ENV_RECREATE_BACKOFF_MS.len() - 1)];
        guard.env_recreate_attempts_left -= 1;
        guard.env_recreate_timer_id = ENV_RECREATE_TIMER_ID;
        (guard.hwnd, backoff)
    };
    logging::log(format!(
        "env_recreate_scheduled reason={reason} backoff_ms={backoff_ms}"
    ));
    // `hwnd` is this host's stored main window; the platform timer helper
    // delivers WM_TIMER to its window procedure, where the app routes
    // ENV_RECREATE_TIMER_ID back into `on_env_recreate_timer`.
    let armed = crate::platform::set_timer(hwnd, ENV_RECREATE_TIMER_ID, backoff_ms);
    if !armed {
        logging::log("env_recreate_scheduled reason=timer_arm_failed");
    }
    true
}

/// Timer-fire entry point for a scheduled environment recreate. Called by
/// the app's `WM_TIMER` handler (STA thread) when it sees
/// `ENV_RECREATE_TIMER_ID`. Recreates the environment with the same
/// folder/options captured at startup.
pub fn on_env_recreate_timer(host: &WebViewHost) {
    let (folder, options, timer_id) = {
        let guard = host.inner.borrow();
        if guard.intentional_close || guard.env_recreate_timer_id != ENV_RECREATE_TIMER_ID {
            return;
        }
        (
            HSTRING::from(guard.env_folder.as_os_str()),
            guard.env_options.clone(),
            guard.env_recreate_timer_id,
        )
    };
    crate::platform::kill_timer(host.inner.borrow().hwnd, timer_id);
    host.inner.borrow_mut().env_recreate_timer_id = 0;
    if let Err(e) = create_environment(host.inner.clone(), &folder, &options) {
        logging::log(format!(
            "webview_env_recreate_failed code={:#x}",
            e.code().0
        ));
        schedule_env_recreate_attempt(&host.inner, "env_recreate_call_failed");
    }
}

/// Starts controller creation from the stored environment. The
/// completion handler owns the host `Rc` until it fires.
fn create_controller(inner: Rc<RefCell<HostInner>>) {
    let env = inner.borrow().env.clone();
    let Some(env) = env else {
        return;
    };
    let ctrl_inner = inner.clone();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |error: windows::core::Result<()>, controller: Option<ICoreWebView2Controller>| {
            if let Err(e) = error {
                logging::log(format!("webview_controller_failed code={:#x}", e.code().0));
                ctrl_inner.borrow_mut().rebuild_in_flight = false;
                return Ok(());
            }
            let Some(controller) = controller else {
                logging::log("webview_controller_failed code=0x0");
                ctrl_inner.borrow_mut().rebuild_in_flight = false;
                return Ok(());
            };
            if ctrl_inner.borrow().intentional_close {
                // Hibernate landed while creation was in flight: close
                // the late controller instead of storing/resurrecting.
                logging::log("controller_create_ignored reason=intentional_close");
                // SAFETY: just-created live controller on the STA thread.
                let _ = unsafe { controller.Close() };
                return Ok(());
            }
            let (width, height) = {
                let mut guard = ctrl_inner.borrow_mut();
                guard.controller = Some(controller.clone());
                // The host re-sizes via `WM_SIZE`/`set_bounds`
                // afterwards; `initial_bounds` is the first size.
                guard.initial_bounds
            };
            let rect = RECT {
                left: 0,
                top: 0,
                right: width.max(1),
                bottom: height.max(1),
            };
            // SAFETY: `controller` is the just-created live controller
            // on the STA thread; `rect` is a plain value.
            if let Err(e) = unsafe { controller.SetBounds(rect) } {
                logging::log(format!("set_bounds_error={e}"));
            }
            // SAFETY: the controller owns the core webview; reading it
            // back is a plain synchronous getter on the STA thread.
            match unsafe { controller.CoreWebView2() } {
                Ok(webview) => {
                    on_webview_ready(ctrl_inner.clone(), controller, webview);
                }
                Err(e) => {
                    logging::log(format!("webview_create_failed code={:#x}", e.code().0));
                }
            }
            Ok(())
        },
    ));
    let hwnd = inner.borrow().hwnd;
    // SAFETY: `env` is the stored live environment, `hwnd` is this
    // host's main window, and `handler` keeps the host `Rc` alive
    // after this synchronous call returns.
    if let Err(e) = unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) } {
        logging::log(format!("webview_controller_failed code={:#x}", e.code().0));
    }
}

/// Apply desktop-app WebView2 settings (all best-effort, each logged on
/// failure so a missing interface version degrades gracefully):
/// - Status bar OFF (link preview), zoom control OFF, pinch zoom OFF,
///   swipe navigation OFF, browser accelerator keys OFF (F5/Ctrl+F/Ctrl+P
///   etc. belong to the browser, not the app).
/// - DevTools per config (debug/bench on, release off — locked decision).
/// - Default context menus intentionally LEFT ENABLED: disabling them
///   also kills the browser-provided Copy/Paste/Cut shortcuts (WebView2
///   has no built-in clipboard accelerators), which are required desktop
///   behavior. Spotify's own right-click menus are HTML and unaffected
///   either way; the default browser menu only appears on non-Spotify
///   surfaces (and provides copy/paste there).
fn apply_desktop_settings(
    settings: &ICoreWebView2Settings,
    devtools_enabled: bool,
    enable_nonclient_region: bool,
) {
    // SAFETY: `settings` is the live settings object of this host's webview
    // on the STA thread for the duration of this call.
    unsafe {
        match settings.SetAreDevToolsEnabled(devtools_enabled) {
            Ok(()) => {
                if devtools_enabled {
                    logging::log("devtools=on");
                }
            }
            Err(e) => logging::log(format!("devtools_setting_error={e}")),
        }
        if let Err(e) = settings.SetIsStatusBarEnabled(false) {
            logging::log(format!("statusbar_setting_error={e}"));
        }
        if let Err(e) = settings.SetIsZoomControlEnabled(false) {
            logging::log(format!("zoom_setting_error={e}"));
        }
        // Deliberately NOT calling SetAreDefaultContextMenusEnabled(false):
        // see function docs (clipboard shortcuts depend on it).
    }
    // Settings3: browser accelerator keys (F5 reload, Ctrl+F find, Ctrl+P print).
    if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
        // SAFETY: live settings3 cast on the STA thread.
        unsafe {
            if let Err(e) = s3.SetAreBrowserAcceleratorKeysEnabled(false) {
                logging::log(format!("accelerator_keys_setting_error={e}"));
            }
        }
    }
    // Settings5: pinch zoom.
    if let Ok(s5) = settings.cast::<ICoreWebView2Settings5>() {
        // SAFETY: live settings5 cast on the STA thread.
        unsafe {
            if let Err(e) = s5.SetIsPinchZoomEnabled(false) {
                logging::log(format!("pinch_zoom_setting_error={e}"));
            }
        }
    }
    // Settings6: swipe navigation.
    if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
        // SAFETY: live settings6 cast on the STA thread.
        unsafe {
            if let Err(e) = s6.SetIsSwipeNavigationEnabled(false) {
                logging::log(format!("swipe_nav_setting_error={e}"));
            }
        }
    }
    let _ = settings.cast::<ICoreWebView2Settings2>();
    // Settings9: non-client region support (Task 2 custom caption).
    // Enabled here — settings are applied in `on_webview_ready` BEFORE
    // the first `Navigate` — so the native drag/double-click caption
    // behavior is in effect from the first document. Best-effort: on
    // failure the host keeps the native caption (mode toggle stays off
    // visually because window frame reclaim requires this agreement).
    // Main window only: the sign-in popup is a plain native-caption
    // window whose wnd-proc does not implement the non-client region
    // agreement, so it keeps the stock caption untouched.
    if enable_nonclient_region {
        if let Ok(s9) = settings.cast::<ICoreWebView2Settings9>() {
            // SAFETY: live settings9 cast on the STA thread.
            unsafe {
                match s9.SetIsNonClientRegionSupportEnabled(true) {
                    Ok(()) => logging::log("nonclient_region=on"),
                    Err(e) => logging::log(format!("nonclient_region_error={e}")),
                }
            }
        } else {
            logging::log("nonclient_region=unavailable (native caption fallback)");
        }
    }
}

/// Wires the freshly created core webview: stores it, applies
/// settings, registers every event handler before navigating.
fn on_webview_ready(
    inner: Rc<RefCell<HostInner>>,
    _controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
) {
    let (devtools_enabled, start_url, on_page_loaded, on_audio_changed) = {
        let mut guard = inner.borrow_mut();
        guard.webview = Some(webview.clone());
        guard.suspended = false;
        guard.rebuild_in_flight = false;
        (
            guard.devtools_enabled,
            guard.start_url.clone(),
            guard.on_page_loaded.clone(),
            guard.on_audio_changed.clone(),
        )
    };

    // SAFETY: `webview` is the live core webview just created on the
    // STA thread; `Settings()` returns a borrowed settings object
    // owned by the webview.
    match unsafe { webview.Settings() } {
        Ok(settings) => {
            apply_desktop_settings(&settings, devtools_enabled, true);
        }
        Err(e) => logging::log(format!("settings_error={e}")),
    }

    // Default background #121212 (matches Spotify dark theme; avoids a
    // white flash before first paint). Controller2 cast is best-effort.
    if let Some(controller) = inner.borrow().controller.clone() {
        if let Ok(ctrl2) = controller.cast::<ICoreWebView2Controller2>() {
            // SAFETY: `ctrl2` is a live controller cast on the STA thread;
            // `color` is a plain value copied synchronously by the call.
            let color = COREWEBVIEW2_COLOR {
                A: 255,
                R: 0x12,
                G: 0x12,
                B: 0x12,
            };
            // SAFETY: live controller2 cast on the STA thread; plain value.
            if let Err(e) = unsafe { ctrl2.SetDefaultBackgroundColor(color) } {
                logging::log(format!("background_color_error={e}"));
            } else {
                logging::log("background_color=#121212");
            }
        }
    }

    // --- NavigationStarting -------------------------------------------
    let nav_popup_inner = inner.clone();
    let nav_starting = NavigationStartingEventHandler::create(Box::new(
        move |sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2NavigationStartingEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            let uri = {
                let mut pwstr = PWSTR::null();
                // SAFETY: `args` is the live event-args object supplied
                // by WebView2 for this callback; `&mut pwstr` is a valid
                // out slot and the returned PWSTR is CoTaskMem owned,
                // freed by `take_pwstr` below.
                match unsafe { args.Uri(&mut pwstr) } {
                    Ok(()) => webview2_com::take_pwstr(pwstr),
                    Err(_) => String::new(),
                }
            };
            // OAuth sign-in buttons on Spotify's login pages navigate
            // the SAME tab to the provider (no window.open, so
            // NewWindowRequested never fires). Route that first hop
            // into the dedicated sign-in window instead: cancel the
            // main-view navigation and open the popup on this URL.
            // The main view stays on the login page underneath and
            // resumes via complete_signin_popup on return.
            if is_oauth_signin_url(&uri) {
                let source_host = sender
                    .as_ref()
                    .map(|core| {
                        let mut pwstr = PWSTR::null();
                        // SAFETY: `core` is the live sender webview for
                        // this callback; take_pwstr frees the PWSTR.
                        match unsafe { core.Source(&mut pwstr) } {
                            Ok(()) => host_of(&webview2_com::take_pwstr(pwstr)),
                            Err(_) => String::new(),
                        }
                    })
                    .unwrap_or_default();
                if source_host == "accounts.spotify.com"
                    || source_host == "open.spotify.com"
                {
                    // SAFETY: `args` is live for this callback;
                    // cancelling keeps the main view on the login page.
                    let _ = unsafe { args.SetCancel(true) };
                    logging::log(format!(
                        "signin_nav_redirected_to_popup host={}",
                        host_of(&uri)
                    ));
                    open_signin_popup(&nav_popup_inner, &uri);
                    return Ok(());
                }
            }
            if is_navigation_allowed(&uri) {
                return Ok(());
            }
            // SAFETY: `args` is live for this callback (see above);
            // cancelling a disallowed navigation is its purpose.
            let _ = unsafe { args.SetCancel(true) };
            let host = host_of(&uri);
            // Log the host only, never the full URI (query strings can
            // carry tokens). Only spotify.com hosts may leave the app
            // for the default browser; every other blocked navigation
            // is dropped instead of being handed to the shell. This
            // also stops non-allowlisted OAuth redirect hops from
            // hijacking sign-in into the external browser mid-flow
            // (the Facebook login bug; policy ported from
            // Rustify-Hardened).
            logging::log(format!("nav blocked host={host}"));
            if is_external_link_allowed(&uri) {
                open_external(&uri);
            }
            Ok(())
        },
    ));
    let mut nav_starting_token: i64 = 0;
    #[rustfmt::skip]
    // SAFETY: `webview` is live on the STA thread; `nav_starting` is a
    // valid handler object and `&mut nav_starting_token` a valid slot.
    let nav_starting_result = unsafe {
        webview.add_NavigationStarting(&nav_starting, &mut nav_starting_token)
    };
    match nav_starting_result {
        Ok(()) => {
            let mut guard = inner.borrow_mut();
            guard.nav_starting_handler = nav_starting.cast::<windows::core::IUnknown>().ok();
            guard.nav_starting_token = nav_starting_token;
        }
        Err(e) => logging::log(format!("nav_starting_handler_error={e}")),
    }

    // --- NavigationCompleted ------------------------------------------
    let nav_completed_cb = on_page_loaded.clone();
    let nav_url_cb = {
        let guard = inner.borrow();
        guard.on_navigation_url.clone()
    };
    let nav_completed = NavigationCompletedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2NavigationCompletedEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut success = BOOL(0);
            // SAFETY: `args` is live for this callback and `&mut
            // success` is a valid out slot.
            let success = unsafe { args.IsSuccess(&mut success) }
                .map(|()| success.as_bool())
                .unwrap_or(false);
            if success {
                // `NavigationCompleted` args carry no URI; the current
                // page is read from the sender's `Source` instead.
                let source = _sender
                    .as_ref()
                    .map(|core| {
                        let mut pwstr = PWSTR::null();
                        // SAFETY: `core` is the live sender webview and
                        // `&mut pwstr` a valid out slot; the PWSTR is
                        // CoTaskMem owned and freed by `take_pwstr`.
                        match unsafe { core.Source(&mut pwstr) } {
                            Ok(()) => webview2_com::take_pwstr(pwstr),
                            Err(_) => String::new(),
                        }
                    })
                    .unwrap_or_default();
                logging::log(format!("page_load=finished host={}", host_of(&source)));
                // Task 2: host toggles custom caption (Spotify on, rest native).
                nav_url_cb(&source);
                nav_completed_cb();
            } else {
                logging::log("page_load=failed");
            }
            Ok(())
        },
    ));
    let mut nav_completed_token: i64 = 0;
    // SAFETY: `webview` is live on the STA thread; `nav_completed` is a
    // valid handler object and `&mut nav_completed_token` a valid slot.
    match unsafe { webview.add_NavigationCompleted(&nav_completed, &mut nav_completed_token) } {
        Ok(()) => {
            let mut guard = inner.borrow_mut();
            guard.nav_completed_handler = nav_completed.cast::<windows::core::IUnknown>().ok();
            guard.nav_completed_token = nav_completed_token;
        }
        Err(e) => logging::log(format!("nav_completed_handler_error={e}")),
    }

    // --- WebMessageReceived (Task 2 caption buttons) -------------------
    // Only exact payloads from https://open.spotify.com are accepted.
    {
        let shell_opt = {
            let guard = inner.borrow();
            guard.shell.as_ref().map(|s| ShellCallbacks {
                minimize: s.minimize.clone(),
                maximize: s.maximize.clone(),
                close: s.close.clone(),
            })
        };
        if let Some(shell) = shell_opt {
            let handler = WebMessageReceivedEventHandler::create(Box::new(
                move |_sender: Option<ICoreWebView2>,
                      args: Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2WebMessageReceivedEventArgs>| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut src_pw = PWSTR::null();
                    // SAFETY: `args` is live for this callback; PWSTR is
                    // CoTaskMem-owned, freed via take_pwstr.
                    let source = match unsafe { args.Source(&mut src_pw) } {
                        Ok(()) => webview2_com::take_pwstr(src_pw),
                        Err(_) => String::new(),
                    };
                    // Origin check: scheme+host (Source includes path).
                    // See `is_shell_message_source_allowed`.
                    if !is_shell_message_source_allowed(&source) {
                        logging::log(format!("shell_msg_rejected source={source}"));
                        return Ok(());
                    }
                    // String payloads only (postMessage from our buttons sends
                    // a bare string); anything else is rejected below.
                    let mut payload = String::new();
                    let mut msg_pw = PWSTR::null();
                    // SAFETY: live args; out slot stack-owned.
                    if unsafe { args.TryGetWebMessageAsString(&mut msg_pw) }.is_ok() {
                        payload = webview2_com::take_pwstr(msg_pw);
                    }
                    match payload.as_str() {
                        "\"minimize\"" | "minimize" => {
                            logging::log("shell_cmd=minimize");
                            (shell.minimize)();
                        }
                        "\"maximize\"" | "maximize" => {
                            logging::log("shell_cmd=maximize");
                            (shell.maximize)();
                        }
                        "\"close\"" | "close" => {
                            logging::log("shell_cmd=close");
                            (shell.close)();
                        }
                        other => {
                            logging::log(format!("shell_msg_rejected payload={other}"));
                        }
                    }
                    Ok(())
                },
            ));
            let mut token: i64 = 0;
            // SAFETY: `webview` is live on the STA thread; handler is a valid
            // handler object and `&mut token` a valid slot.
            let res = unsafe { webview.add_WebMessageReceived(&handler, &mut token) };
            match res {
                Ok(()) => {
                    let mut guard = inner.borrow_mut();
                    guard.web_message_handler = handler.cast::<windows::core::IUnknown>().ok();
                    guard.web_message_token = token;
                    logging::log("webmessage_handler_ready");
                }
                Err(e) => logging::log(format!("webmessage_handler_error={e}")),
            }
        }
    }

    // --- NewWindowRequested -------------------------------------------
    let popup_inner = inner.clone();
    let new_window = NewWindowRequestedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2NewWindowRequestedEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            let uri = {
                let mut pwstr = PWSTR::null();
                // SAFETY: `args` is live for this callback; `&mut pwstr`
                // is a valid out slot and the returned PWSTR is
                // CoTaskMem owned, freed by `take_pwstr` below.
                match unsafe { args.Uri(&mut pwstr) } {
                    Ok(()) => webview2_com::take_pwstr(pwstr),
                    Err(_) => String::new(),
                }
            };
            // SAFETY: `args` is live for this callback; marking the
            // popup handled is what stops WebView2 opening a new window.
            let _ = unsafe { args.SetHandled(true) };
            if is_popup_allowed(&uri) {
                // OAuth sign-in (Facebook/Google/Apple): open a
                // dedicated sign-in window (own controller, same
                // profile) so the provider login never replaces the
                // player page. It closes itself on return to a
                // Spotify host and hands the final URL to the main
                // view (see open_signin_popup/complete_signin_popup).
                open_signin_popup(&popup_inner, &uri);
            } else if uri == "about:blank" {
                // window.open('about:blank')-first popup flows (OAuth
                // sign-in, Document PiP/miniplayer) must never navigate
                // the main view to about:blank: that destroyed the
                // player page (black window) and stranded popup-based
                // sign-ins. Blocked outright (Rustify-Hardened policy).
                logging::log("popup_blocked=about_blank");
            } else {
                logging::log(format!("popup blocked host={}", host_of(&uri)));
            }
            Ok(())
        },
    ));
    let mut new_window_token: i64 = 0;
    // SAFETY: `webview` is live on the STA thread; `new_window` is a
    // valid handler object and `&mut new_window_token` a valid slot.
    match unsafe { webview.add_NewWindowRequested(&new_window, &mut new_window_token) } {
        Ok(()) => {
            let mut guard = inner.borrow_mut();
            guard.new_window_handler = new_window.cast::<windows::core::IUnknown>().ok();
            guard.new_window_token = new_window_token;
        }
        Err(e) => logging::log(format!("new_window_handler_error={e}")),
    }

    // --- PermissionRequested ------------------------------------------
    let permission = PermissionRequestedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2PermissionRequestedEventArgs>| {
            if let Some(args) = args {
                // SAFETY: `args` is live for this callback; denying the
                // permission is the documented use of `SetState`.
                let _ = unsafe { args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY) };
            }
            Ok(())
        },
    ));
    let mut permission_token: i64 = 0;
    // SAFETY: `webview` is live on the STA thread; `permission` is a
    // valid handler object and `&mut permission_token` a valid slot.
    match unsafe { webview.add_PermissionRequested(&permission, &mut permission_token) } {
        Ok(()) => {
            let mut guard = inner.borrow_mut();
            guard.permission_handler = permission.cast::<windows::core::IUnknown>().ok();
            guard.permission_token = permission_token;
        }
        Err(e) => logging::log(format!("permission_handler_error={e}")),
    }

    // --- DownloadStarting (on ICoreWebView2_4) -------------------------
    let download = DownloadStartingEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>,
              args: Option<ICoreWebView2DownloadStartingEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            // SAFETY: `args` is live for this callback; cancelling the
            // download is the documented use of `SetCancel`.
            let _ = unsafe { args.SetCancel(true) };
            // `DownloadStarting` args have no `Uri()`; the URI lives on
            // the download operation.
            // SAFETY: `args` is live for this callback and returns a
            // borrowed operation owned by the args object.
            let host = match unsafe { args.DownloadOperation() } {
                Ok(operation) => {
                    let mut pwstr = PWSTR::null();
                    // SAFETY: `operation` is live for this callback and
                    // `&mut pwstr` a valid out slot; the PWSTR is
                    // CoTaskMem owned and freed by `take_pwstr` below.
                    match unsafe { operation.Uri(&mut pwstr) } {
                        Ok(()) => host_of(&webview2_com::take_pwstr(pwstr)),
                        Err(_) => "unknown".to_string(),
                    }
                }
                Err(_) => "unknown".to_string(),
            };
            logging::log(format!("download blocked host={host}"));
            Ok(())
        },
    ));
    let mut download_token: i64 = 0;
    match webview.cast::<ICoreWebView2_4>() {
        Ok(core4) => {
            // SAFETY: `core4` is a live `ICoreWebView2_4` cast from
            // this host's webview; `download` is a valid handler and
            // `&mut download_token` a valid slot.
            match unsafe { core4.add_DownloadStarting(&download, &mut download_token) } {
                Ok(()) => {
                    let mut guard = inner.borrow_mut();
                    guard.download_handler = download.cast::<windows::core::IUnknown>().ok();
                    guard.download_token = download_token;
                }
                Err(e) => logging::log(format!("download_handler_error={e}")),
            }
        }
        Err(e) => logging::log(format!("download_handler_cast_error={e}")),
    }

    // --- ProcessFailed -------------------------------------------------
    let pf_inner = inner.clone();
    let process_failed = ProcessFailedEventHandler::create(Box::new(
        move |_sender: Option<ICoreWebView2>, args: Option<ICoreWebView2ProcessFailedEventArgs>| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
            // SAFETY: `args` is live for this callback and `&mut kind`
            // is a valid out slot.
            let kind = unsafe { args.ProcessFailedKind(&mut kind) }
                .map(|()| kind)
                .unwrap_or(COREWEBVIEW2_PROCESS_FAILED_KIND(0));
            if pf_inner.borrow().intentional_close {
                // We closed this webview on purpose (hibernate): never
                // auto-recreate from a failure this close may have caused.
                logging::log("process_failed_ignored reason=intentional_close");
                return Ok(());
            }
            logging::log(format!("process_failed kind={kind:?}"));
            let browser_exited = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
            if browser_exited {
                logging::log(
                    "process_failed_recovery=recreate_environment (browser process exited; controller-only recreate would use a dead environment)",
                );
            }
            // Recovery: `BrowserProcessExited` invalidates the environment
            // itself (per Microsoft Learn: "The WebView automatically moves
            // to the Closed state. The app has to recreate a new WebView" —
            // via a new environment), so recreate the ENVIRONMENT with a
            // bounded retry/backoff. Other kinds (render process etc.)
            // keep the uniform controller recreate on the live environment.
            // Borrow discipline lives in `teardown_webview` (shared with
            // intentional hibernate): take the old controller out, drop
            // the borrow, then `Close()`/recreate. A dead environment
            // (browser process exited) is dropped with the controller.
            let (env_folder, env_options) = {
                let guard = pf_inner.borrow();
                (guard.env_folder.clone(), guard.env_options.clone())
            };
            teardown_webview(&pf_inner, browser_exited);
            if browser_exited {
                // Recreate the ENVIRONMENT (bounded retry + backoff via
                // `schedule_env_recreate_attempt`); its completion handler
                // then creates the controller. A synchronous failure here
                // feeds the same bounded schedule.
                let folder_h = HSTRING::from(env_folder.as_os_str());
                match create_environment(pf_inner.clone(), &folder_h, &env_options) {
                    Ok(()) => {
                        logging::log("process_failed_recovery=env_recreate_requested");
                    }
                    Err(e) => {
                        logging::log(format!(
                            "process_failed_recovery=env_recreate_call_failed code={:#x}",
                            e.code().0
                        ));
                        schedule_env_recreate_attempt(&pf_inner, "browser_process_exited");
                    }
                }
            } else {
                create_controller(pf_inner.clone());
            }
            Ok(())
        },
    ));
    let mut process_failed_token: i64 = 0;
    // SAFETY: `webview` is live on the STA thread; `process_failed` is
    // a valid handler object and `&mut process_failed_token` a valid slot.
    match unsafe { webview.add_ProcessFailed(&process_failed, &mut process_failed_token) } {
        Ok(()) => {
            let mut guard = inner.borrow_mut();
            guard.process_failed_handler = process_failed.cast::<windows::core::IUnknown>().ok();
            guard.process_failed_token = process_failed_token;
        }
        Err(e) => logging::log(format!("process_failed_handler_error={e}")),
    }

    // --- Audio watch (on ICoreWebView2_8) ------------------------------
    let audio_cb = on_audio_changed.clone();
    let audio = IsDocumentPlayingAudioChangedEventHandler::create(Box::new(
        move |sender: Option<ICoreWebView2>, _args: Option<windows::core::IUnknown>| {
            let Some(sender) = sender else {
                return Ok(());
            };
            let Ok(core8) = sender.cast::<ICoreWebView2_8>() else {
                return Ok(());
            };
            let mut playing = BOOL(0);
            // SAFETY: `core8` is a live `ICoreWebView2_8` cast from the
            // event sender on the STA thread and `&mut playing` is a
            // valid out slot.
            let playing = unsafe { core8.IsDocumentPlayingAudio(&mut playing) }
                .map(|()| playing.as_bool())
                .unwrap_or(false);
            audio_cb(playing);
            Ok(())
        },
    ));
    let mut audio_token: i64 = 0;
    match webview.cast::<ICoreWebView2_8>() {
        Ok(core8) => {
            // SAFETY: `core8` is a live `ICoreWebView2_8` cast from
            // this host's webview; `audio` is a valid handler and
            // `&mut audio_token` a valid slot.
            match unsafe { core8.add_IsDocumentPlayingAudioChanged(&audio, &mut audio_token) } {
                Ok(()) => {
                    {
                        let mut guard = inner.borrow_mut();
                        guard.audio_handler = audio.cast::<windows::core::IUnknown>().ok();
                        guard.audio_token = audio_token;
                    }
                    // Initial read so the tray/media state starts correct.
                    let mut playing = BOOL(0);
                    // SAFETY: `core8` is live on the STA thread and
                    // `&mut playing` is a valid out slot.
                    if unsafe { core8.IsDocumentPlayingAudio(&mut playing) }.is_ok() {
                        on_audio_changed(playing.as_bool());
                    }
                    logging::log(format!("audio_watch_ready token={audio_token}"));
                }
                Err(e) => logging::log(format!("audio_handler_error={e}")),
            }
        }
        Err(e) => logging::log(format!("audio_handler_cast_error={e}")),
    }

    // --- uBlock: log-and-continue on any failure -----------------------
    if let Err(e) = crate::extensions::install_pinned_ublock(&webview) {
        logging::log(format!("ublock_install_error={e}"));
    }

    // --- Cosmetic init script (scoped to the player page) --------------
    // Hides only Spotify's own Premium upsell chrome (top-nav buttons +
    // the offer dialog's close affordance via CSS on known selectors from
    // the pre-migration app). Playback/DRM/audio paths are untouched.
    // SAFETY: `webview` is live on the STA thread and `script` outlives
    // this synchronous call, which copies the string.
    if let Err(e) = unsafe {
        webview.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(HIDE_UPSELLS_JS), None)
    } {
        logging::log(format!("init_script_error={e}"));
    }

    // Fresh-bounds + visibility assert (black-first-paint fix): if the
    // window is already visible when the controller completes, re-read the
    // client rect and present explicitly; the startup `initial_bounds`
    // may predate `window.show()` (or be 1x1 if the pre-show read failed).
    {
        let (hwnd, controller) = {
            let guard = inner.borrow();
            (guard.hwnd, guard.controller.clone())
        };
        if let Some(controller) = controller {
            // SAFETY: live controller on the STA thread; `hwnd` is this
            // host's stored main window.
            let visible = unsafe { IsWindowVisibleWin32(hwnd).as_bool() };
            if visible {
                // SAFETY: live controller on the STA thread.
                let _ = unsafe { controller.SetIsVisible(true) };
                let mut rect = RECT::default();
                // SAFETY: `hwnd` is this host's stored main window;
                // `&mut rect` is a valid exclusive out-pointer.
                if unsafe { GetClientRect(hwnd, &mut rect) }.is_ok() {
                    let bounds = RECT {
                        left: 0,
                        top: 0,
                        right: (rect.right - rect.left).max(1),
                        bottom: (rect.bottom - rect.top).max(1),
                    };
                    // SAFETY: live controller on the STA thread; plain value.
                    let _ = unsafe { controller.SetBounds(bounds) };
                }
                logging::log("first_paint_asserted");
            }
        }
    }

    let target = HSTRING::from(start_url.as_str());
    // SAFETY: `webview` is live on the STA thread and `target` outlives
    // this call; handlers above are registered before navigating.
    if let Err(e) = unsafe { webview.Navigate(&target) } {
        logging::log(format!("navigate_error={e}"));
    }
    logging::log("main_webview_ready");
}

/// Opens `uri` in the user's default browser. Best-effort: failures
/// are logged, never fatal.
fn open_external(uri: &str) {
    let target = HSTRING::from(uri);
    // SAFETY: `None` hwnd means no parent window; `w!("open")` is a
    // static null-terminated literal; `target` outlives the call and
    // the null params are valid "absent" values for ShellExecuteW.
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &target,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // `HINSTANCE` values <= 32 are errors per ShellExecuteW docs.
    if (result.0 as isize) <= 32 {
        logging::log(format!("shell_execute_failed code={}", result.0 as isize));
    }
}

fn host_of(uri: &str) -> String {
    match url::Url::parse(uri) {
        Ok(parsed) => parsed
            .host_str()
            .map(str::to_string)
            .unwrap_or_else(|| "unknown".to_string()),
        Err(_) => "unknown".to_string(),
    }
}

/// Custom-caption message origin check: `https` + exact host
/// `open.spotify.com` (any path — WebMessageReceived Source is the full
/// page URL, e.g. `/playlist/...`). No userinfo, no explicit port.
/// Regression: exact-string match on the bare origin rejected every
/// sub-page, so Min/Max did nothing without a second click that landed
/// on the root document and Close never fired.
pub fn is_shell_message_source_allowed(source: &str) -> bool {
    url::Url::parse(source)
        .map(|u| {
            u.scheme() == "https"
                && u.host_str() == Some("open.spotify.com")
                && u.username().is_empty()
                && u.port().is_none()
        })
        .unwrap_or(false)
}

/// Navigation allowlist: `https` on a known host, any
/// `chrome-extension` URL (the pinned uBlock Origin Lite), or
/// `about:blank`. `www.google.com` is included for OAuth redirect
/// chains; `accounts.google.com` is the real login host.
pub fn is_navigation_allowed(url: &str) -> bool {
    if url == "about:blank" {
        return true;
    }
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() == "chrome-extension" {
        return true;
    }
    if parsed.scheme() != "https" {
        return false;
    }
    match parsed.host_str() {
        Some(host) => ALLOWED_HOSTS.contains(&host),
        None => false,
    }
}

/// Popup policy (ported from Rustify-Hardened): a popup may open
/// the dedicated sign-in window ONLY for https on an allowlisted
/// host (OAuth sign-in popups). `about:blank` popups
/// (window.open-first flows, Document Picture-in-Picture /
/// Miniplayer) and `chrome-extension` popups are blocked:
/// navigating the main view to about:blank destroys the player
/// page (black window) and strands popup-based sign-ins on the
/// provider page.
pub fn is_popup_allowed(uri: &str) -> bool {
    if uri == "about:blank" {
        return false;
    }
    let Ok(parsed) = url::Url::parse(uri) else {
        return false;
    };
    if parsed.scheme() != "https" {
        return false;
    }
    match parsed.host_str() {
        Some(host) => ALLOWED_HOSTS.contains(&host),
        None => false,
    }
}

/// Google-owned host check for the sign-in popup's redirect
/// chains: Google's auth flow hops between its own properties
/// (accounts.google.com -> accounts.google.com.om (ccTLD CNAME to
/// accounts-cctld.l.google.com, verified) -> www.google.com ...),
/// which a fixed exact-match list keeps missing (live blocker:
/// post-password submit froze on the cancelled .com.om hop). The
/// suffix rules can only match domains Google itself owns
/// (subdomains of google.com / google.com.om cannot be registered
/// by anyone else); lookalikes (evilgoogle.com,
/// google.com.evil.com) do not match. Popup-only: the main view
/// keeps the exact-match allowlist.
fn is_google_owned_host(host: &str) -> bool {
    host == "google.com"
        || host == "google.com.om"
        || host.ends_with(".google.com")
        || host.ends_with(".google.com.om")
}

/// Popup navigation policy: the main allowlist, plus Google-owned
/// hosts for the auth redirect chain (see is_google_owned_host).
fn is_popup_navigation_allowed(uri: &str) -> bool {
    if is_navigation_allowed(uri) {
        return true;
    }
    url::Url::parse(uri)
        .map(|u| {
            u.scheme() == "https"
                && u.host_str().is_some_and(is_google_owned_host)
        })
        .unwrap_or(false)
}

/// OAuth sign-in entry URLs: the provider hosts Spotify's login
/// buttons navigate to (same-tab, from the Spotify login pages).
/// A main-view navigation from a Spotify host to one of these is
/// redirected into the sign-in popup window instead of replacing
/// the player page.
fn is_oauth_signin_url(url: &str) -> bool {
    const OAUTH_SIGNIN_HOSTS: [&str; 6] = [
        "www.facebook.com",
        "m.facebook.com",
        "web.facebook.com",
        "accounts.google.com",
        "accounts.youtube.com",
        "appleid.apple.com",
    ];
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed
            .host_str()
            .is_some_and(|h| OAUTH_SIGNIN_HOSTS.contains(&h))
}

/// Sign-in completion: the popup finished when it lands back on a
/// Spotify host (the provider redirected there with the auth
/// result). The popup then closes and the main view navigates to
/// this URL. Provider hosts (facebook/google/apple) never match.
fn is_signin_completion_url(url: &str) -> bool {
    const SIGNIN_RETURN_HOSTS: [&str; 4] = [
        "open.spotify.com",
        "accounts.spotify.com",
        "www.spotify.com",
        "spotify.com",
    ];
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed
            .host_str()
            .is_some_and(|h| SIGNIN_RETURN_HOSTS.contains(&h))
}

/// External-link policy (ported from Rustify-Hardened): only
/// `https://spotify.com` and its subdomains (default port, no
/// userinfo) may open in the default browser. Everything else
/// blocked stays blocked — never handed to ShellExecute.
fn is_external_link_allowed(uri: &str) -> bool {
    url::Url::parse(uri)
        .map(|u| {
            u.scheme() == "https"
                && u.username().is_empty()
                && u.port().is_none()
                && u.host_str()
                    .is_some_and(|h| h == "spotify.com" || h.ends_with(".spotify.com"))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{
        is_external_link_allowed, is_navigation_allowed, is_oauth_signin_url, is_popup_allowed,
        is_popup_navigation_allowed, is_shell_message_source_allowed,
        is_signin_completion_url,
    };

    #[test]
    fn spotify_https_allowed() {
        assert!(is_navigation_allowed("https://open.spotify.com/"));
        assert!(is_navigation_allowed("https://accounts.spotify.com/login"));
        assert!(is_navigation_allowed("https://www.spotify.com/"));
        assert!(is_navigation_allowed("https://spotify.com/"));
    }

    #[test]
    fn oauth_hosts_allowed() {
        assert!(is_navigation_allowed("https://accounts.google.com/"));
        assert!(is_navigation_allowed("https://www.google.com/"));
        // Regression: Google OAuth SetSID redirect via YouTube accounts.
        assert!(is_navigation_allowed(
            "https://accounts.youtube.com/accounts/SetSID?ssdc=1"
        ));
        assert!(is_navigation_allowed("https://appleid.apple.com/"));
        assert!(is_navigation_allowed("https://www.facebook.com/"));
        assert!(is_navigation_allowed("https://m.facebook.com/"));
        assert!(is_navigation_allowed("https://web.facebook.com/"));
        assert!(is_navigation_allowed("https://graph.facebook.com/"));
    }

    #[test]
    fn popup_oauth_allowed() {
        assert!(is_popup_allowed("https://accounts.google.com/o/oauth2"));
        assert!(is_popup_allowed("https://open.spotify.com/"));
        assert!(is_popup_allowed(
            "https://www.facebook.com/dialog/oauth?client_id=x"
        ));
    }

    #[test]
    fn popup_about_blank_and_others_blocked() {
        // window.open('about:blank')-first flows must never open a
        // popup onto the main view (black window / stranded sign-in).
        assert!(!is_popup_allowed("about:blank"));
        assert!(!is_popup_allowed("chrome-extension://x"));
        assert!(!is_popup_allowed("https://evil.com/"));
        assert!(!is_popup_allowed("http://accounts.google.com/"));
        assert!(!is_popup_allowed(""));
        assert!(!is_popup_allowed("garbage"));
    }

    #[test]
    fn popup_navigation_google_suffix() {
        // Live blocker: Google's post-password hop to its ccTLD host.
        assert!(is_popup_navigation_allowed(
            "https://accounts.google.com.om/signin/challenge/pwd"
        ));
        assert!(is_popup_navigation_allowed("https://accounts.google.com/"));
        assert!(is_popup_navigation_allowed("https://www.google.com/"));
        assert!(is_popup_navigation_allowed("https://myaccount.google.com/"));
        // Main allowlist still applies inside the popup.
        assert!(is_popup_navigation_allowed("https://www.facebook.com/"));
        assert!(is_popup_navigation_allowed("about:blank"));
        // Lookalikes never match.
        assert!(!is_popup_navigation_allowed("https://evilgoogle.com/"));
        assert!(!is_popup_navigation_allowed("https://google.com.evil.com/"));
        assert!(!is_popup_navigation_allowed("http://accounts.google.com.om/"));
        assert!(!is_popup_navigation_allowed("https://accounts.google.com.evil.com/"));
    }

    #[test]
    fn oauth_signin_hosts() {
        assert!(is_oauth_signin_url(
            "https://www.facebook.com/dialog/oauth?client_id=x"
        ));
        assert!(is_oauth_signin_url("https://accounts.google.com/o/oauth2"));
        assert!(is_oauth_signin_url("https://appleid.apple.com/auth/authorize"));
        assert!(!is_oauth_signin_url("https://open.spotify.com/"));
        assert!(!is_oauth_signin_url("https://graph.facebook.com/"));
        assert!(!is_oauth_signin_url("http://www.facebook.com/"));
        assert!(!is_oauth_signin_url("about:blank"));
        assert!(!is_oauth_signin_url("garbage"));
    }

    #[test]
    fn signin_completion_hosts() {
        assert!(is_signin_completion_url("https://open.spotify.com/"));
        assert!(is_signin_completion_url(
            "https://accounts.spotify.com/login?continue=x"
        ));
        assert!(!is_signin_completion_url(
            "https://www.facebook.com/dialog/oauth"
        ));
        assert!(!is_signin_completion_url("https://accounts.google.com/"));
        assert!(!is_signin_completion_url("http://open.spotify.com/"));
        assert!(!is_signin_completion_url("about:blank"));
        assert!(!is_signin_completion_url("garbage"));
    }

    #[test]
    fn external_links_spotify_only() {
        assert!(is_external_link_allowed("https://spotify.com/download"));
        assert!(is_external_link_allowed("https://www.spotify.com/premium"));
        assert!(is_external_link_allowed("https://open.spotify.com/"));
        assert!(!is_external_link_allowed("https://evil.com/"));
        assert!(!is_external_link_allowed("https://spotify.com@evil.com/"));
        assert!(!is_external_link_allowed("http://spotify.com/"));
        assert!(!is_external_link_allowed("https://spotify.com:8443/"));
    }

    #[test]
    fn cloudflare_challenge_allowed() {
        assert!(is_navigation_allowed("https://challenges.cloudflare.com/"));
    }

    #[test]
    fn evil_host_blocked() {
        assert!(!is_navigation_allowed("https://evil.com/"));
        assert!(!is_navigation_allowed("https://open.spotify.com.evil.com/"));
    }

    #[test]
    fn http_blocked() {
        assert!(!is_navigation_allowed("http://open.spotify.com/"));
    }

    #[test]
    fn extension_allowed() {
        assert!(is_navigation_allowed("chrome-extension://x"));
        assert!(is_navigation_allowed(
            "chrome-extension://cjpalhdlnbpafiamejdnhcphjbkeiagm/"
        ));
    }

    #[test]
    fn about_blank_allowed() {
        assert!(is_navigation_allowed("about:blank"));
    }

    #[test]
    fn shell_source_subpages_allowed() {
        // Regression: caption buttons on any Spotify sub-page must pass
        // (Source is the full URL incl. path). Root still passes.
        assert!(is_shell_message_source_allowed("https://open.spotify.com/"));
        assert!(is_shell_message_source_allowed(
            "https://open.spotify.com/playlist/1VdvsYVIwWL6PSj0SljagC"
        ));
        assert!(is_shell_message_source_allowed(
            "https://open.spotify.com/artist/xyz?si=abc#frag"
        ));
        assert!(is_shell_message_source_allowed(
            "https://open.spotify.com/search?q=drake"
        ));
    }

    #[test]
    fn shell_source_evil_blocked() {
        assert!(!is_shell_message_source_allowed(
            "https://evil.com/playlist/x"
        ));
        assert!(!is_shell_message_source_allowed(
            "https://open.spotify.com.evil.com/"
        ));
        assert!(!is_shell_message_source_allowed("http://open.spotify.com/"));
        assert!(!is_shell_message_source_allowed(
            "https://accounts.spotify.com/"
        ));
        assert!(!is_shell_message_source_allowed(
            "https://user@open.spotify.com/"
        ));
        assert!(!is_shell_message_source_allowed(
            "https://open.spotify.com:8443/"
        ));
        assert!(!is_shell_message_source_allowed(""));
        assert!(!is_shell_message_source_allowed("garbage"));
    }

    #[test]
    fn garbage_blocked() {
        assert!(!is_navigation_allowed("garbage"));
        assert!(!is_navigation_allowed(""));
        assert!(!is_navigation_allowed("not a url"));
    }
}
