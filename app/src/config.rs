//! Window-state persistence.
//!
//! Format is unchanged from the pre-migration app (`window.txt`, five lines:
//! width, height, maximized, x, y) so existing user state files keep working.
//! Values are physical pixels (the window is DPI-aware; the old tao build
//! stored logical units, identical at 100% scaling).
//! Writes are atomic: write to a sibling temp file, then rename over the
//! target (Reworked pattern, adopted in Phase 1 decisions).

use std::fs;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowPlacement, IsZoomed, SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, WINDOWPLACEMENT,
};

/// Persisted window placement/size. `position` is `None` until the window has
/// been shown in normal (non-maximized) state at least once.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowConfig {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub position: Option<(i32, i32)>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            maximized: false,
            position: None,
        }
    }
}

/// `%LOCALAPPDATA%\Rustify` (fallback: current directory), as upstream.
pub fn default_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Rustify")
}

pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("window.txt")
}

/// Load `window.txt` from `data_dir`; any failure yields defaults.
pub fn load(data_dir: &Path) -> WindowConfig {
    match fs::read_to_string(config_path(data_dir)) {
        Ok(text) => parse_window_config(&text),
        Err(_) => WindowConfig::default(),
    }
}

/// User settings (`settings.txt`, sibling of `window.txt`).
/// `hibernate_after_sec == 0` means auto-hibernate is off (the explicit
/// tray "Unload player" action always works).
/// `sleep_after_sec == 0` means visible-idle sleep is off; when set, a
/// paused foreground player with no input for that long hides the
/// controller and suspends (any input wakes it). Any parse failure falls
/// back field-by-field to defaults, mirroring `window.txt` handling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub hibernate_after_sec: u64,
    pub sleep_after_sec: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hibernate_after_sec: 0,
            sleep_after_sec: 0,
        }
    }
}

pub fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.txt")
}

/// Load `settings.txt` from `data_dir`; any failure yields defaults.
pub fn load_settings(data_dir: &Path) -> Settings {
    match fs::read_to_string(settings_path(data_dir)) {
        Ok(text) => parse_settings(&text),
        Err(_) => Settings::default(),
    }
}

/// Pure parser: `key=value` lines, unknown keys ignored.
pub fn parse_settings(text: &str) -> Settings {
    let mut settings = Settings::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("hibernate_after_sec=") {
            if let Ok(n) = value.trim().parse::<u64>() {
                settings.hibernate_after_sec = n;
            }
        } else if let Some(value) = line.strip_prefix("sleep_after_sec=") {
            if let Ok(n) = value.trim().parse::<u64>() {
                settings.sleep_after_sec = n;
            }
        }
    }
    settings
}

pub fn format_settings(settings: &Settings) -> String {
    format!(
        "hibernate_after_sec={}\nsleep_after_sec={}\n",
        settings.hibernate_after_sec, settings.sleep_after_sec
    )
}

/// Persist settings atomically (temp file + rename, like `window.txt`).
pub fn save_settings_atomic(data_dir: &Path, settings: &Settings) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let target = settings_path(data_dir);
    let tmp = target.with_extension("txt.tmp");
    fs::write(&tmp, format_settings(settings))?;
    match fs::rename(&tmp, &target) {
        Ok(()) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Pure parser for the five-line upstream format. Corrupt/missing fields
/// fall back to defaults field-by-field; width/height are clamped.
pub fn parse_window_config(text: &str) -> WindowConfig {
    let defaults = WindowConfig::default();
    let mut lines = text.lines();
    let width = lines
        .next()
        .and_then(|value| value.trim().parse::<i32>().ok())
        .unwrap_or(defaults.width)
        .clamp(720, 3840);
    let height = lines
        .next()
        .and_then(|value| value.trim().parse::<i32>().ok())
        .unwrap_or(defaults.height)
        .clamp(480, 2160);
    let maximized = lines
        .next()
        .map(|value| value.trim() == "1")
        .unwrap_or(false);
    let x = lines
        .next()
        .and_then(|value| value.trim().parse::<i32>().ok());
    let y = lines
        .next()
        .and_then(|value| value.trim().parse::<i32>().ok());
    let position = match (x, y) {
        (Some(x), Some(y)) => Some((x, y)),
        _ => None,
    };
    WindowConfig {
        width,
        height,
        maximized,
        position,
    }
}

/// Format exactly as upstream wrote it: five lines, no trailing newline,
/// empty lines for a missing position.
pub fn format_window_config(config: &WindowConfig) -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}",
        config.width.max(720),
        config.height.max(480),
        u8::from(config.maximized),
        config
            .position
            .map(|(x, _)| x.to_string())
            .unwrap_or_default(),
        config
            .position
            .map(|(_, y)| y.to_string())
            .unwrap_or_default(),
    )
}

/// Atomically replace `window.txt` in `data_dir` (temp file + rename).
pub fn save_atomic(data_dir: &Path, config: &WindowConfig) -> std::io::Result<()> {
    fs::create_dir_all(data_dir)?;
    let target = config_path(data_dir);
    let tmp = target.with_extension("txt.tmp");
    fs::write(&tmp, format_window_config(config))?;
    match fs::rename(&tmp, &target) {
        Ok(()) => Ok(()),
        Err(error) => {
            let _ = fs::remove_file(&tmp);
            Err(error)
        }
    }
}

/// Snapshot the current window placement and save it atomically.
/// Skipped while minimized; while maximized the previous normal size and
/// position are retained (upstream behaviour).
pub fn save_window_state(hwnd: HWND, data_dir: &Path) {
    // SAFETY: `hwnd` is the app's own main window, owned by the caller for the
    // whole process lifetime; `placement` is a fully initialised stack value
    // whose `length` field is set before the call, as the API requires.
    let config = unsafe {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        if GetWindowPlacement(hwnd, &mut placement).is_err() {
            return;
        }
        if placement.showCmd == SW_SHOWMINIMIZED.0 as u32 {
            return;
        }
        let maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32 || IsZoomed(hwnd).as_bool();
        if maximized {
            let previous = load(data_dir);
            WindowConfig {
                width: previous.width,
                height: previous.height,
                maximized: true,
                position: previous.position,
            }
        } else {
            let rect = placement.rcNormalPosition;
            WindowConfig {
                width: rect.right - rect.left,
                height: rect.bottom - rect.top,
                maximized: false,
                position: Some((rect.left, rect.top)),
            }
        }
    };
    if let Err(error) = save_atomic(data_dir, &config) {
        crate::logging::log(format!("save_window_state_error={error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "rustify-config-test-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn parse_empty_is_defaults() {
        assert_eq!(parse_window_config(""), WindowConfig::default());
    }

    #[test]
    fn parse_full_upstream_format() {
        let parsed = parse_window_config("1920\n1080\n1\n100\n200");
        assert_eq!(
            parsed,
            WindowConfig {
                width: 1920,
                height: 1080,
                maximized: true,
                position: Some((100, 200)),
            }
        );
    }

    #[test]
    fn parse_clamps_and_tolerates_damage() {
        // Out-of-range size clamps; non-numeric height falls back; a lone
        // x without y yields no position.
        let parsed = parse_window_config("99999\nx\n0\n50\n");
        assert_eq!(parsed.width, 3840);
        assert_eq!(parsed.height, 800);
        assert!(!parsed.maximized);
        assert_eq!(parsed.position, None);
    }

    #[test]
    fn format_roundtrips_through_parse() {
        let config = WindowConfig {
            width: 1440,
            height: 900,
            maximized: false,
            position: Some((-10, 30)),
        };
        assert_eq!(parse_window_config(&format_window_config(&config)), config);
        let bare = WindowConfig::default();
        assert_eq!(parse_window_config(&format_window_config(&bare)), bare);
    }

    #[test]
    fn save_atomic_creates_then_replaces() {
        let dir = unique_temp_dir("atomic");
        let first = WindowConfig {
            width: 1024,
            height: 640,
            maximized: false,
            position: Some((0, 0)),
        };
        save_atomic(&dir, &first).expect("first save");
        assert_eq!(load(&dir), first);
        assert!(
            !dir.join("window.txt.tmp").exists(),
            "temp file renamed away"
        );

        let second = WindowConfig {
            maximized: true,
            ..first.clone()
        };
        save_atomic(&dir, &second).expect("replace save");
        assert_eq!(load(&dir), second);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_parse_defaults_and_roundtrip() {
        assert_eq!(parse_settings(""), Settings::default());
        assert_eq!(
            parse_settings("hibernate_after_sec=1800\n"),
            Settings {
                hibernate_after_sec: 1800,
                sleep_after_sec: 0,
            }
        );
        assert_eq!(
            parse_settings("garbage=1\nhibernate_after_sec=oops\n"),
            Settings::default()
        );
        let dir = unique_temp_dir("settings");
        let settings = Settings {
            hibernate_after_sec: 42,
            sleep_after_sec: 7,
        };
        save_settings_atomic(&dir, &settings).expect("save settings");
        assert_eq!(load_settings(&dir), settings);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_missing_file_is_defaults() {
        let dir = unique_temp_dir("settings-missing");
        assert_eq!(load_settings(&dir), Settings::default());
    }
}
