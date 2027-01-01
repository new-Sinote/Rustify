//! Native system-tray icon for Rustify (`Shell_NotifyIconW`).
//!
//! The tray lives on the single STA UI thread with the rest of the app:
//! no threads, timers, or wait loops. The shell reports tray events to
//! the main window as `TRAY_CALLBACK_MESSAGE` with the mouse event in the
//! low word of `lparam`; `TrayIcon::handle_message` turns double-click
//! into "show" and right-click/context-menu into the popup menu.
//!
//! Icon lifetime: the embedded `IDI_ICON1` icon is loaded with
//! `LR_SHARED` (a shared module-resource handle) and the fallback
//! `IDI_APPLICATION` is a shared system icon. Shared handles must never
//! be passed to `DestroyIcon`, so this module deliberately never destroys
//! the icon — `Drop` only removes the tray icon itself (`NIM_DELETE`).

use std::rc::Rc;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
    NOTIFYICONDATAW, NOTIFYICONDATAW_0, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, LoadIconW, LoadImageW, PostMessageW,
    SetForegroundWindow, TrackPopupMenuEx, HICON, IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTSIZE,
    LR_SHARED, MF_SEPARATOR, MF_STRING, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_CONTEXTMENU,
    WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP,
};

/// Private tray callback message, registered as `uCallbackMessage` in the
/// `NOTIFYICONDATAW`; the shell sends the mouse event in `lparam`'s low
/// word (version-4 behaviour).
pub const TRAY_CALLBACK_MESSAGE: u32 = 0x8001;

/// Tray icon identifier within the main window.
pub const TRAY_ICON_ID: u32 = 1;

/// Actions the tray invokes on the STA thread.
pub struct TrayCallbacks {
    pub on_show: Rc<dyn Fn()>,
    pub on_unload: Rc<dyn Fn()>,
    pub on_quit: Rc<dyn Fn()>,
}

/// The installed tray icon. Dropping it removes the icon from the tray.
#[allow(dead_code)] // `icon` is kept for the shared-handle invariant below.
pub struct TrayIcon {
    hwnd: HWND,
    nid: NOTIFYICONDATAW,
    callbacks: TrayCallbacks,
    /// Shared icon handle (`LR_SHARED` resource or system icon). Never
    /// destroyed: shared handles belong to the module/system, not us.
    icon: HICON,
}

impl TrayIcon {
    /// Load the embedded icon (falling back to the system application
    /// icon) and add the tray icon to the notification area.
    pub fn install(hwnd: HWND, callbacks: TrayCallbacks) -> Result<Self, windows::core::Error> {
        // SAFETY: `PCWSTR::null()` asks for the current process module handle; the call needs no other valid pointers and fails by returning Err.
        let module = unsafe { GetModuleHandleW(PCWSTR::null()) }?;
        let instance = HINSTANCE::from(module);

        // SAFETY: `instance` is this process's module handle from GetModuleHandleW above, `w!("IDI_ICON1")` is a static literal matching the `IDI_ICON1 ICON` resource in rustify.rc (compiled by build.rs), and `IMAGE_ICON` with `LR_DEFAULTSIZE | LR_SHARED` at 0x0 requests the shared default-size icon handle, which the system/module owns and we must never destroy. The name string is read synchronously during the call.
        let icon_result = unsafe {
            LoadImageW(
                Some(instance),
                w!("IDI_ICON1"),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE | LR_SHARED,
            )
        };
        let icon = match icon_result {
            Ok(handle) => HICON(handle.0),
            Err(error) => {
                crate::logging::log(format!(
                    "tray_icon_load_failed={error}; falling back to system icon"
                ));
                // SAFETY: `None` asks for the shared system icon and `IDI_APPLICATION` is a predefined system icon resource; the returned shared handle must never be destroyed.
                unsafe { LoadIconW(None, IDI_APPLICATION) }?
            }
        };

        let mut sz_tip = [0u16; 128];
        for (dst, src) in sz_tip.iter_mut().zip("Rustify".encode_utf16()) {
            *dst = src;
        }

        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY_CALLBACK_MESSAGE,
            hIcon: icon,
            szTip: sz_tip,
            ..Default::default()
        };

        // SAFETY: `nid` is a fully initialised stack struct (cbSize set, valid `hwnd`/shared `icon` handle, callback message registered) that lives for the synchronous call; the shell copies its contents.
        let added = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if !added.as_bool() {
            // Shared icon (embedded LR_SHARED or system): deliberately NOT destroyed here or on drop.
            return Err(windows::core::Error::from_thread());
        }

        // Version-4 pattern: re-send the installed data with
        // `uVersion = NOTIFYICON_VERSION_4` in the timeout/version union
        // member so events arrive directly (lparam low word) instead of
        // the legacy two-message split.
        let mut versioned = nid;
        versioned.Anonymous = NOTIFYICONDATAW_0 {
            uVersion: NOTIFYICON_VERSION_4,
        };
        // SAFETY: `versioned` is a copy of the installed `nid` with `uVersion` set to `NOTIFYICON_VERSION_4`; it lives for the synchronous call and the shell only reads the identifying fields plus the version.
        let versioned_ok = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &versioned) };
        if !versioned_ok.as_bool() {
            crate::logging::log("tray_version_failed");
        }

        Ok(Self {
            hwnd,
            nid,
            callbacks,
            icon,
        })
    }

    #[allow(dead_code)] // Phase 4 wiring/diagnostics.
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Route a window message to the tray. Returns `true` when the
    /// message was consumed (the caller must then not call
    /// `DefWindowProcW`); double-click shows the window, right-click /
    /// context menu opens the tray popup menu.
    pub fn handle_message(&self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let _ = wparam;
        if msg == TRAY_CALLBACK_MESSAGE {
            let event = (lparam.0 & 0xffff) as u32;
            match event {
                WM_LBUTTONDBLCLK => {
                    (self.callbacks.on_show)();
                    true
                }
                WM_RBUTTONUP | WM_CONTEXTMENU => {
                    self.show_context_menu();
                    true
                }
                _ => false,
            }
        } else if msg == WM_CONTEXTMENU {
            self.show_context_menu();
            true
        } else {
            false
        }
    }

    /// Show the tray popup menu ("Show Rustify" / "Quit") at the cursor.
    pub fn show_context_menu(&self) {
        // SAFETY: CreatePopupMenu takes no pointers or parameters; a null/invalid result is reported as Err by the windows-rs wrapper.
        let menu = match unsafe { CreatePopupMenu() } {
            Ok(menu) => menu,
            Err(error) => {
                crate::logging::log(format!("tray_menu_create_failed={error}"));
                return;
            }
        };

        // Owned wide buffers (the pattern window.rs uses for window text):
        // both locals live for the whole synchronous menu setup below.
        let show_wide: Vec<u16> = "Show Rustify"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let unload_wide: Vec<u16> = "Unload player"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let quit_wide: Vec<u16> = "Quit".encode_utf16().chain(std::iter::once(0)).collect();

        // SAFETY: `menu` is the valid HMENU just created above and `show_wide` is a live NUL-terminated local read synchronously; `MF_STRING` stores the text with numeric command id 1.
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, 1, PCWSTR(show_wide.as_ptr()));
        }
        // SAFETY: `menu` is still valid; `unload_wide` is a live NUL-terminated local read synchronously; numeric command id 3.
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, 3, PCWSTR(unload_wide.as_ptr()));
        }
        // SAFETY: `menu` is still valid; `MF_SEPARATOR` ignores the text pointer and command id, so a null PCWSTR and id 0 are the documented values.
        unsafe {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        // SAFETY: same valid-menu and live-buffer invariants as the "Show Rustify" item above; numeric command id 2.
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, 2, PCWSTR(quit_wide.as_ptr()));
        }

        let mut pt = POINT::default();
        // SAFETY: `&mut pt` is a valid exclusive out-pointer to a live stack POINT, filled synchronously by the call.
        let cursor_pos = unsafe { GetCursorPos(&mut pt) };
        if let Err(error) = cursor_pos {
            crate::logging::log(format!("tray_cursor_pos_failed={error}"));
            // SAFETY: `menu` was created above and has not been destroyed yet; TrackPopupMenuEx was never called, so destroying it here cannot race a displayed menu.
            unsafe {
                let _ = DestroyMenu(menu);
            }
            return;
        }

        // SAFETY: `self.hwnd` is the stored main-window handle from install; SetForegroundWindow takes it by value and does not dereference Rust memory. It must be the foreground window so the popup menu dismisses correctly on selection/ESC.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }

        // SAFETY: `menu` is valid and owned here, `self.hwnd` is our window, and `None` passes a null TPMPARAMS. TPM_RETURNCMD makes the wrapper return the chosen command id in the BOOL result's `.0` (0 = dismissed/ESC); the flag constants combine into the plain u32 parameter.
        let cmd = unsafe {
            TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            )
        }
        .0;

        // SAFETY: documented popup-menu dismiss fix — post a queued WM_NULL with zeroed parameters to our own window right after TrackPopupMenuEx returns so the shell clears the tray icon's pressed state.
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        }

        // SAFETY: `menu` was created above, TrackPopupMenuEx has returned (menu no longer displayed), and it has not been destroyed yet, so this is the single destroy for this handle.
        unsafe {
            let _ = DestroyMenu(menu);
        }

        match cmd {
            1 => (self.callbacks.on_show)(),
            3 => (self.callbacks.on_unload)(),
            2 => (self.callbacks.on_quit)(),
            _ => {}
        }
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        // SAFETY: `self.nid` is the struct stored at install (cbSize/hWnd/uID identify the icon) and lives for the synchronous call; NIM_DELETE removes the icon so no ghost remains after exit. The shared icon handle is deliberately not destroyed (see module docs).
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.nid);
        }
    }
}
