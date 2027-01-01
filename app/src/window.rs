//! Native Win32 host window for Rustify.
//!
//! `MainWindow` owns a heap `Box<WindowState>`; the pointee address is
//! stable for the window's lifetime and is passed to `CreateWindowExW`
//! as `lpParam`, then stored in `GWLP_USERDATA` by `wnd_proc` during
//! `WM_NCCREATE`. No `Drop` implementation destroys the window: the app
//! keeps `MainWindow` alive for the process lifetime and the OS cleans
//! up the window at process exit.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use windows::core::{w, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WIN32_ERROR,
    WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetWindowLongPtrW, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW,
    ShowWindow, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW, IDI_APPLICATION,
    NCCALCSIZE_PARAMS, SIZE_MINIMIZED, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WINDOW_EX_STYLE, WM_CLOSE, WM_CONTEXTMENU,
    WM_DESTROY, WM_ENDSESSION, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_NCCALCSIZE,
    WM_NCCREATE, WM_QUERYENDSESSION, WM_RBUTTONDOWN, WM_SETFOCUS, WM_SHOWWINDOW, WM_SIZE,
    WM_SYSKEYDOWN, WM_TIMER, WM_XBUTTONDOWN, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CYCAPTION};

// Keep the `w!` literals in `new()` / `register_window_class()` in sync
// with these constants.
#[allow(dead_code)] // Phase 4 FindWindow/restore uses these.
pub const WINDOW_CLASS_NAME: &str = "RustifyMainWindow";
#[allow(dead_code)] // Phase 4 FindWindow/restore uses these.
pub const WINDOW_TITLE: &str = "Rustify";

pub type BoundsChangedHandler = Box<dyn FnMut(i32, i32)>;
pub type HWndHandler = Box<dyn FnMut(HWND)>;
pub type TimerHandler = Box<dyn FnMut(HWND, usize)>;
pub type TrayMessageHandler = Box<dyn FnMut(HWND, u32, WPARAM, LPARAM) -> bool>;

#[derive(Default)]
pub struct WindowEvents {
    pub bounds_changed: Option<BoundsChangedHandler>,
    pub close_requested: Option<HWndHandler>,
    pub shown: Option<HWndHandler>,
    pub timer: Option<TimerHandler>,
    pub session_ending: Option<HWndHandler>,
    /// Invoked when another instance posts the restore message
    /// (`platform::restore_message_id`); the app runs its full
    /// visibility/memory restore sequence here.
    pub restore_requested: Option<HWndHandler>,
    /// Invoked for tray callback messages (`tray::TRAY_CALLBACK_MESSAGE`)
    /// and `WM_CONTEXTMENU`. Return value: `true` = consumed (skip
    /// `DefWindowProcW`). Signature is `(hwnd, msg, wparam, lparam)`.
    pub tray_message: Option<TrayMessageHandler>,
    /// Invoked when the internal quit message (`platform::quit_message_id`)
    /// arrives (tray "Quit"); the handler calls `MainWindow::request_quit`.
    /// Handled here because only `WndProc` can mutate the authoritative
    /// latch state.
    pub quit_requested: Option<HWndHandler>,
    /// Invoked on the transition into minimized (`WM_SIZE` with
    /// `SIZE_MINIMIZED`); the app treats minimized like tray-hidden
    /// (controller invisible, policy hidden).
    pub minimized: Option<HWndHandler>,
    /// Invoked on the transition out of minimized (first non-minimized
    /// `WM_SIZE` after a minimized state), before `bounds_changed`.
    pub unminimized: Option<HWndHandler>,
    /// Invoked on user input (mouse/keyboard/focus) while the app may
    /// be sleeping the player; the app no-ops unless sleeping.
    pub user_input: Option<HWndHandler>,
}

struct WindowState {
    events: WindowEvents,
    hwnd: HWND,
    minimized: bool,
    last_width: i32,
    last_height: i32,
    quit_latched: bool,
    /// Custom-caption mode (Task 2): when true, `WM_NCCALCSIZE` reclaims
    /// only the top frame (native caption glyphs are not painted there);
    /// resize borders/shadow/maximized bounds come from `DefWindowProcW`
    /// unchanged. Toggled by navigation host (Spotify origin only) with
    /// the stock caption as the always-available fallback.
    custom_caption: bool,
}

/// Process-wide custom-caption flag mirrored for `WM_NCCALCSIZE`.
static CUSTOM_CAPTION: AtomicBool = AtomicBool::new(false);

/// Safety ceiling for the top-frame reclaim (physical px). The actual
/// reclaim is the runtime caption height (`SM_CYCAPTION`, DPI-scaled for
/// this PerMonitorV2 app), so native glyphs are fully cleared at any DPI;
/// this only guards against a pathological metric.
const CUSTOM_CAPTION_TOP_PX: i32 = 128;

pub struct MainWindow {
    state: Box<WindowState>,
}

#[allow(dead_code)] // Several methods are Phase 3/4 seams (bounds/timer handlers, hide/restore).
impl MainWindow {
    pub fn new(
        events: WindowEvents,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        maximized: bool,
    ) -> windows::core::Result<Self> {
        // SAFETY: PCWSTR::null() asks for the current process module handle; the call needs no other valid pointers and fails by returning Err.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }?;
        let instance = HINSTANCE::from(module);

        register_window_class(instance)?;

        // The Box pointee address is stable even though the Box itself
        // is moved into `Self` below, so `state_ptr` stays valid for
        // the window's lifetime. On creation failure the Box is simply
        // dropped with the error return and no window retains the pointer.
        let mut state = Box::new(WindowState {
            events,
            hwnd: HWND::default(),
            minimized: false,
            last_width: 0,
            last_height: 0,
            quit_latched: false,
            custom_caption: false,
        });
        let state_ptr = std::ptr::from_mut(&mut *state);

        // Owned wide buffers passed as raw `PCWSTR`s: both `w!` literals and
        // `&HSTRING` through `Param<PCWSTR>` produced an empty window title
        // in smoke tests (creation succeeded, `GetWindowText` read ""), which
        // also broke single-instance `FindWindowW` by title. Explicit buffers
        // with identity `PCWSTR` conversion avoid that path; the
        // `SetWindowTextW` below is belt-and-braces for the same reason.
        let class_wide: Vec<u16> = WINDOW_CLASS_NAME
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let title_wide: Vec<u16> = WINDOW_TITLE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        // SAFETY: `class_wide`/`title_wide` are live locals for the duration of the synchronous call, `instance` came from GetModuleHandleW, and `state_ptr` points to the heap Box above which outlives the CreateWindowExW call (and, on success, the returned MainWindow).
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                x,
                y,
                width,
                height,
                None,
                None,
                Some(instance),
                Some(state_ptr as *const c_void),
            )
        }?;
        state.hwnd = hwnd;

        // SAFETY: `hwnd` was just created above and `title_wide` is still a live local; SetWindowTextW copies the string synchronously. Belt-and-braces against the empty-title creation-param behaviour described above.
        unsafe {
            let _ = SetWindowTextW(hwnd, PCWSTR(title_wide.as_ptr()));
        }

        let dark_mode = 1i32;
        let corner_preference = DWMWCP_ROUND;
        // SAFETY: `hwnd` was just created above; both pointers refer to live stack variables and DwmSetWindowAttribute copies the 4-byte values synchronously during each call. Errors are deliberately ignored (best-effort chrome).
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_mode as *const _ as _,
                4,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner_preference as *const _ as _,
                4,
            );
        }

        if maximized {
            // SAFETY: `hwnd` is the window just created above and remains valid while `state` is owned by the returned MainWindow.
            unsafe {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            }
        }

        crate::logging::log(format!("window_created hwnd={:#x}", hwnd.0 as usize));
        Ok(Self { state })
    }

    pub fn hwnd(&self) -> HWND {
        self.state.hwnd
    }

    pub fn show(&self) {
        // SAFETY: `hwnd` was stored by `new` right after successful creation, the window is never destroyed while MainWindow lives, and the app owns MainWindow for the process lifetime.
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_SHOW);
        }
    }

    /// Post the restore message to this window's own queue, so the full
    /// restore runs on this STA thread via `WndProc` (same path as a second
    /// launch's cross-process post). Used when the window is hidden but the
    /// caller holds no `HWND` event context.
    pub fn request_restore(&self) {
        let message_id = crate::platform::restore_message_id();
        if message_id == 0 {
            return;
        }
        // SAFETY: `hwnd` is the stored main-window handle (see `show`); the
        // message is a plain queued u32 with zeroed params.
        unsafe {
            let _ = PostMessageW(Some(self.state.hwnd), message_id, WPARAM(0), LPARAM(0));
        }
    }

    pub fn hide(&self) {
        // Phase 3: the app layer adds the WebView2 visibility/memory
        // sequence around this raw window hide.
        // SAFETY: same stored-handle invariant as `show` above.
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_HIDE);
        }
    }

    pub fn restore_and_focus(&self) {
        // SAFETY: same stored-handle invariant as `show`; the queried handle is only passed by value to Win32 calls that do not dereference Rust memory.
        unsafe {
            if IsIconic(self.state.hwnd).as_bool() {
                let _ = ShowWindow(self.state.hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(self.state.hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(self.state.hwnd);
        }
    }

    pub fn is_visible(&self) -> bool {
        // SAFETY: same stored-handle invariant as `show`.
        unsafe { IsWindowVisible(self.state.hwnd).as_bool() }
    }

    pub fn is_minimized(&self) -> bool {
        self.state.minimized
    }

    pub fn client_size(&self) -> (i32, i32) {
        let mut rect = RECT::default();
        // SAFETY: same stored-handle invariant as `show`, and `&mut rect` is a valid exclusive out-pointer for the synchronous call.
        let result = unsafe { GetClientRect(self.state.hwnd, &mut rect) };
        if result.is_err() {
            return (0, 0);
        }
        (rect.right - rect.left, rect.bottom - rect.top)
    }

    pub fn request_quit(&mut self) {
        if self.state.quit_latched {
            return;
        }
        self.state.quit_latched = true;
        // SAFETY: PostQuitMessage(0) only posts WM_QUIT to the current thread's queue; the exit code is a plain i32.
        unsafe {
            PostQuitMessage(0);
        }
    }

    pub fn quit_latched(&self) -> bool {
        self.state.quit_latched
    }

    pub fn set_bounds_handler(&mut self, handler: Option<BoundsChangedHandler>) {
        self.state.events.bounds_changed = handler;
    }

    pub fn set_timer_handler(&mut self, handler: Option<TimerHandler>) {
        self.state.events.timer = handler;
    }

    pub fn set_shown_handler(&mut self, handler: Option<HWndHandler>) {
        self.state.events.shown = handler;
    }

    /// Toggle custom-caption mode and recalculate the frame
    /// (`SWP_FRAMECHANGED | SWP_NOSIZE | SWP_NOMOVE` — NOSIZE/NOMOVE are
    /// essential, otherwise the 0,0,0,0 args would resize the window).
    /// No-op when unchanged. Off = stock native caption exactly.
    pub fn set_custom_caption(&mut self, enabled: bool) {
        if self.state.custom_caption == enabled {
            return;
        }
        self.state.custom_caption = enabled;
        CUSTOM_CAPTION.store(enabled, Ordering::Relaxed);
        // SAFETY: `hwnd` is the stored main window; FRAMECHANGED only asks
        // the system to recalculate the frame (sends WM_NCCALCSIZE).
        unsafe {
            let _ = SetWindowPos(
                self.state.hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOSIZE | SWP_NOMOVE,
            );
        }
        crate::logging::log(if enabled {
            "custom_caption=on"
        } else {
            "custom_caption=off (native)"
        });
    }

    pub fn custom_caption(&self) -> bool {
        self.state.custom_caption
    }

    /// Minimize (custom caption Min button).
    pub fn minimize(&self) {
        // SAFETY: stored main-window handle (see `show`).
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_MINIMIZE);
        }
    }

    /// Toggle maximize/restore (custom caption Max button).
    pub fn toggle_maximize(&self) {
        // SAFETY: stored main-window handle (see `show`); IsZoomed only queries it.
        unsafe {
            if IsZoomed(self.state.hwnd).as_bool() {
                let _ = ShowWindow(self.state.hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(self.state.hwnd, SW_MAXIMIZE);
            }
        }
    }
}

/// Restore and focus another process's window (single-instance handoff).
#[allow(dead_code)] // Phase 4 restore paths may use this in place of `platform::`'s.
pub fn restore_and_focus(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    // SAFETY: IsWindow(Some(hwnd)) accepts any HWND value, including a stale handle, and reports validity without dereferencing Rust memory; a false result returns before any other call uses the handle.
    let valid = unsafe { IsWindow(Some(hwnd)).as_bool() };
    if !valid {
        return;
    }
    // SAFETY: `hwnd` was just verified with IsWindow on this thread; IsIconic/ShowWindow/SetForegroundWindow take it by value and do not dereference Rust memory.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

// Registration choice: a process-wide OnceLock<Option<WIN32_ERROR>>
// registers the class exactly once. `None` means success; an
// ERROR_CLASS_ALREADY_EXISTS result (1410) is also mapped to `None`
// inside the initializer. A real failure code is stored so later
// `new` calls can rebuild an equivalent windows::core::Error via
// HRESULT::from_win32 + Error::from_hresult (0.62 has no
// Error::from_win32; the from-last-error constructor is from_thread).
fn register_window_class(instance: HINSTANCE) -> windows::core::Result<()> {
    static CLASS_REGISTRATION: OnceLock<Option<WIN32_ERROR>> = OnceLock::new();

    let failure = CLASS_REGISTRATION.get_or_init(|| {
        // SAFETY: IDC_ARROW is a predefined system cursor resource; None asks for the shared system cursor, and a null default is used if loading somehow fails.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        // SAFETY: IDI_APPLICATION is a predefined system icon resource; None asks for the shared system icon, and a null default is used if loading somehow fails.
        let icon = unsafe { LoadIconW(None, IDI_APPLICATION) }.unwrap_or_default();
        // SAFETY: BLACK_BRUSH is a system stock object; the returned handle is owned by the system, must never be deleted, and wraps the same pointer a brush handle carries. Wrapping it in HBRUSH is a pure pointer reinterpretation.
        let brush = HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0);

        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: icon,
            hCursor: cursor,
            hbrBackground: brush,
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("RustifyMainWindow"),
        };

        // SAFETY: `class` is fully initialized and lives for the whole call; its class-name pointer is a static `w!` literal, all handles are valid system handles or null defaults, and RegisterClassW copies the struct contents into system-owned storage.
        let atom = unsafe { RegisterClassW(&class as *const WNDCLASSW) };
        if atom != 0 {
            return None;
        }
        // SAFETY: GetLastError only reads the thread-local last-error value; it is called immediately after the failed RegisterClassW on this thread, before any other API call could overwrite it.
        let code = unsafe { GetLastError() };
        if code == ERROR_CLASS_ALREADY_EXISTS {
            None
        } else {
            Some(code)
        }
    });

    match failure {
        None => Ok(()),
        Some(code) => Err(windows::core::Error::from_hresult(HRESULT::from_win32(
            code.0,
        ))),
    }
}

// Runs on the single UI thread that created the window. During
// WM_NCCREATE, `lparam` points to a CREATESTRUCTW whose
// lpCreateParams is the *mut WindowState handed to CreateWindowExW;
// afterwards the same pointer is recovered from GWLP_USERDATA. The
// pointee is the heap Box<WindowState> owned by MainWindow, which
// the app keeps alive for the process lifetime, and no Drop path
// destroys the window while messages are being dispatched.
// SAFETY: the pointer/threading invariants in the preceding lines are what every dereference and Win32 call below relies on.
unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        if lparam.0 == 0 {
            return LRESULT(0);
        }
        let create_ptr = lparam.0 as *const CREATESTRUCTW;
        // SAFETY: for WM_NCCREATE the OS guarantees `lparam` points to a valid CREATESTRUCTW for the duration of this call, and it was checked non-null above, so reading only its lpCreateParams field is in bounds.
        let create_params = unsafe { (*create_ptr).lpCreateParams };
        if create_params.is_null() {
            return LRESULT(0);
        }
        // SAFETY: GWLP_USERDATA is a valid slot on the window being created, and `create_params` is the Box<WindowState> pointer passed as lpParam to CreateWindowExW, whose pointee outlives the window per the invariants above.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create_params as isize);
        }
        return LRESULT(1);
    }

    // SAFETY: GWLP_USERDATA is a valid index for any HWND during dispatch; a zero result means WM_NCCREATE has not stored a state pointer yet.
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
    if state_ptr.is_null() {
        // SAFETY: DefWindowProcW is the standard default handling for OS-dispatched messages on a valid HWND.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // The single UI thread dispatches this window's messages
    // sequentially, and nothing else can hold a reference to the
    // state while this procedure runs.
    // SAFETY: state_ptr is non-null (checked above) and points to the MainWindow-owned Box<WindowState> per the invariants above, so this &mut is exclusive for this call.
    let state = unsafe { &mut *state_ptr };

    match msg {
        WM_NCCALCSIZE => {
            // Custom caption (Task 2, native behavior only): let
            // DefWindowProcW compute the standard client rect (preserves
            // sizing borders, shadow and maximized work-area handling),
            // then move ONLY its top edge up by the caption height so web
            // content reaches the top border and the native caption glyphs
            // are not painted there. wParam==FALSE (query) never mutated;
            // when the flag is off this is pure DefWindowProc (fallback).
            if CUSTOM_CAPTION.load(Ordering::Relaxed) && wparam.0 != 0 && lparam.0 != 0 {
                // SAFETY: DefWindowProcW for WM_NCCALCSIZE fills
                // NCCALCSIZE_PARAMS.rgrc in place (params still valid).
                let result = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
                let params = lparam.0 as *mut NCCALCSIZE_PARAMS;
                // SAFETY: same OS-provided struct, still valid this call;
                // rgrc[0] now holds the standard client rect.
                unsafe {
                    let raw = &mut (*params).rgrc[0];
                    let caption = GetSystemMetrics(SM_CYCAPTION).max(0) as i32;
                    let reclaim = caption.clamp(0, CUSTOM_CAPTION_TOP_PX);
                    raw.top -= reclaim;
                }
                return result;
            }
            // SAFETY: standard default handling (native caption path).
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SIZE => {
            if wparam.0 == SIZE_MINIMIZED as usize {
                let was_minimized = state.minimized;
                state.minimized = true;
                if !was_minimized {
                    if let Some(handler) = state.events.minimized.as_mut() {
                        handler(hwnd);
                    }
                }
                return LRESULT(0);
            }
            let was_minimized = state.minimized;
            state.minimized = false;
            if was_minimized {
                if let Some(handler) = state.events.unminimized.as_mut() {
                    handler(hwnd);
                }
            }
            let packed = lparam.0 as u32;
            let width = (packed & 0xFFFF) as i32;
            let height = ((packed >> 16) & 0xFFFF) as i32;
            if width == state.last_width && height == state.last_height {
                return LRESULT(0);
            }
            state.last_width = width;
            state.last_height = height;
            if let Some(handler) = state.events.bounds_changed.as_mut() {
                handler(width, height);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            if let Some(handler) = state.events.close_requested.as_mut() {
                handler(hwnd);
            } else {
                // SAFETY: `hwnd` is the window currently dispatching WM_CLOSE, and ShowWindow with SW_HIDE is a valid synchronous call on it. The window is intentionally hidden, never destroyed, here.
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            LRESULT(0)
        }
        WM_SHOWWINDOW => {
            if wparam.0 != 0 {
                if let Some(handler) = state.events.shown.as_mut() {
                    handler(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if let Some(handler) = state.events.timer.as_mut() {
                handler(hwnd, wparam.0);
            }
            LRESULT(0)
        }
        _ if crate::platform::quit_message_id() != 0
            && msg == crate::platform::quit_message_id()
            && msg >= 0xC000 =>
        {
            if let Some(handler) = state.events.quit_requested.as_mut() {
                handler(hwnd);
            }
            if !state.quit_latched {
                state.quit_latched = true;
                // SAFETY: PostQuitMessage(0) only posts WM_QUIT to this
                // thread's queue; the exit code is a plain i32.
                unsafe {
                    PostQuitMessage(0);
                }
            }
            LRESULT(0)
        }
        _ if crate::platform::restore_message_id() != 0
            && msg == crate::platform::restore_message_id()
            && msg >= 0xC000 =>
        {
            if let Some(handler) = state.events.restore_requested.as_mut() {
                handler(hwnd);
            }
            LRESULT(0)
        }
        _ if msg == crate::tray::TRAY_CALLBACK_MESSAGE || msg == WM_CONTEXTMENU => {
            if let Some(handler) = state.events.tray_message.as_mut() {
                if handler(hwnd, msg, wparam, lparam) {
                    return LRESULT(0);
                }
            }
            // SAFETY: standard default handling for an unclaimed tray message.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // User input wakes a sleeping player (app no-ops otherwise).
        // Notify first, then standard handling so the click/keystroke
        // itself still reaches the window (and, once woken, the page).
        msg if matches!(
            msg,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN | WM_KEYDOWN
                | WM_SYSKEYDOWN | WM_SETFOCUS
        ) =>
        {
            if let Some(handler) = state.events.user_input.as_mut() {
                handler(hwnd);
            }
            // SAFETY: standard default handling for OS-dispatched messages on a valid HWND.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // Allow session end; any cleanup belongs in WM_ENDSESSION.
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                if let Some(handler) = state.events.session_ending.as_mut() {
                    handler(hwnd);
                }
                if !state.quit_latched {
                    state.quit_latched = true;
                    // SAFETY: PostQuitMessage(0) only posts WM_QUIT to this thread's queue; the exit code is a plain i32.
                    unsafe {
                        PostQuitMessage(0);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: PostQuitMessage(0) only posts WM_QUIT to this thread's queue; the exit code is a plain i32.
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => {
            // SAFETY: DefWindowProcW is the standard default handling for OS-dispatched messages on a valid HWND.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}
