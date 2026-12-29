//! Windows computer control. Platform calls live here and nowhere else.
//! Every public method is a single, bounded, verifiable action — the agent
//! and permission layers decide *whether* it may run.

pub mod discovery;
pub mod uia;

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AutomationError {
    #[error("Automation is not supported on this platform (Windows 10/11 required). Details: {0}")]
    Unsupported(String),
    #[error("Invalid input: {0}")]
    InvalidInput(String),
    #[error("Platform error: {0}")]
    Platform(String),
    #[error("Window not found: {0}")]
    WindowNotFound(i64),
}

pub type Result<T> = std::result::Result<T, AutomationError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: i64,
    pub title: String,
    pub process_id: u32,
    #[serde(default)]
    pub process_name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

pub trait ComputerControl: Send + Sync {
    fn list_windows(&self) -> Result<Vec<WindowInfo>>;
    fn active_window(&self) -> Result<Option<WindowInfo>>;
    fn monitors(&self) -> Result<Vec<MonitorInfo>>;
    fn cursor_position(&self) -> Result<(i32, i32)>;
    fn move_mouse(&self, x: i32, y: i32) -> Result<()>;
    fn click(&self, button: MouseButton) -> Result<()>;
    fn double_click(&self) -> Result<()>;
    fn scroll(&self, delta: i32) -> Result<()>;
    fn drag(&self, from: (i32, i32), to: (i32, i32)) -> Result<()>;
    fn type_text(&self, text: &str) -> Result<()>;
    /// e.g. ["ctrl", "s"] or ["enter"]
    fn press_keys(&self, keys: &[String]) -> Result<()>;
    /// PNG bytes of the primary monitor.
    fn capture_primary_png(&self) -> Result<Vec<u8>>;
    /// PNG bytes of the monitor at `index` (0 = first/primary).
    fn capture_monitor_png(&self, index: usize) -> Result<Vec<u8>>;
    fn launch_application(&self, executable: &str, args: &[String]) -> Result<u32>;
    fn focus_window(&self, id: i64) -> Result<()>;
    fn close_window(&self, id: i64) -> Result<()>;
    /// state: "minimize" | "maximize" | "restore"
    fn set_window_state(&self, id: i64, state: &str) -> Result<()>;
    /// PNG of the active window only (falls back to the primary monitor).
    fn capture_active_window_png(&self) -> Result<Vec<u8>>;
}

/// Validate an AI/user supplied executable reference: a bare program name or
/// an absolute .exe path. Shell metacharacters are rejected — Descent never
/// routes launches through a shell.
pub fn validate_executable(raw: &str) -> Result<String> {
    let exe = raw.trim();
    if exe.is_empty()
        || exe
            .chars()
            .any(|c| ";&|><`$\"'".contains(c) || c.is_control())
    {
        return Err(AutomationError::InvalidInput(format!(
            "Refusing to launch '{exe}': use a program name or absolute .exe path, without shell syntax."
        )));
    }
    if exe.contains(['/', '\\']) && !exe.to_lowercase().ends_with(".exe") {
        return Err(AutomationError::InvalidInput(
            "Application paths must point to an .exe file.".into(),
        ));
    }
    Ok(exe.to_string())
}

#[cfg(windows)]
mod platform {
    use super::*;
    use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};

    pub struct DesktopAutomation;

    fn enigo() -> Result<Enigo> {
        Enigo::new(&Settings::default())
            .map_err(|e| AutomationError::Platform(format!("input device: {e}")))
    }

    fn key_from_name(name: &str) -> Result<Key> {
        Ok(match name.to_lowercase().as_str() {
            "ctrl" | "control" => Key::Control,
            "alt" => Key::Alt,
            "shift" => Key::Shift,
            "win" | "meta" | "super" => Key::Meta,
            "enter" | "return" => Key::Return,
            "tab" => Key::Tab,
            "esc" | "escape" => Key::Escape,
            "backspace" => Key::Backspace,
            "delete" | "del" => Key::Delete,
            "space" => Key::Space,
            "up" => Key::UpArrow,
            "down" => Key::DownArrow,
            "left" => Key::LeftArrow,
            "right" => Key::RightArrow,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            other if other.len() == 1 => Key::Unicode(other.chars().next().unwrap()),
            other if other.starts_with('f') && other[1..].parse::<u8>().is_ok() => {
                match other {
                    "f1" => Key::F1, "f2" => Key::F2, "f3" => Key::F3, "f4" => Key::F4,
                    "f5" => Key::F5, "f6" => Key::F6, "f7" => Key::F7, "f8" => Key::F8,
                    "f9" => Key::F9, "f10" => Key::F10, "f11" => Key::F11, "f12" => Key::F12,
                    _ => return Err(AutomationError::InvalidInput(format!("Unknown key '{other}'"))),
                }
            }
            other => {
                return Err(AutomationError::InvalidInput(format!(
                    "Unknown key name '{other}'. Use names like ctrl, alt, shift, enter, tab, esc, or a single character."
                )))
            }
        })
    }

    impl ComputerControl for DesktopAutomation {
        fn list_windows(&self) -> Result<Vec<WindowInfo>> {
            list_windows_impl()
        }
        fn active_window(&self) -> Result<Option<WindowInfo>> {
            Ok(list_windows_impl()?.into_iter().find(|w| w.is_active))
        }
        fn monitors(&self) -> Result<Vec<MonitorInfo>> {
            let mons = xcap::Monitor::all()
                .map_err(|e| AutomationError::Platform(format!("monitors: {e}")))?;
            Ok(mons
                .iter()
                .enumerate()
                .map(|(i, m)| MonitorInfo {
                    name: m.name().to_string(),
                    x: m.x(),
                    y: m.y(),
                    width: m.width(),
                    height: m.height(),
                    is_primary: i == 0,
                })
                .collect())
        }
        fn cursor_position(&self) -> Result<(i32, i32)> {
            cursor_position_impl()
        }
        fn move_mouse(&self, x: i32, y: i32) -> Result<()> {
            enigo()?
                .move_mouse(x, y, Coordinate::Abs)
                .map_err(|e| AutomationError::Platform(e.to_string()))
        }
        fn click(&self, button: MouseButton) -> Result<()> {
            let b = match button {
                MouseButton::Left => Button::Left,
                MouseButton::Right => Button::Right,
                MouseButton::Middle => Button::Middle,
            };
            enigo()?
                .button(b, Direction::Click)
                .map_err(|e| AutomationError::Platform(e.to_string()))
        }
        fn double_click(&self) -> Result<()> {
            let mut e = enigo()?;
            e.button(Button::Left, Direction::Click)
                .and_then(|_| e.button(Button::Left, Direction::Click))
                .map_err(|err| AutomationError::Platform(err.to_string()))
        }
        fn scroll(&self, delta: i32) -> Result<()> {
            enigo()?
                .scroll(delta, Axis::Vertical)
                .map_err(|e| AutomationError::Platform(e.to_string()))
        }
        fn drag(&self, from: (i32, i32), to: (i32, i32)) -> Result<()> {
            let mut e = enigo()?;
            e.move_mouse(from.0, from.1, Coordinate::Abs)
                .and_then(|_| e.button(Button::Left, Direction::Press))
                .and_then(|_| e.move_mouse(to.0, to.1, Coordinate::Abs))
                .and_then(|_| e.button(Button::Left, Direction::Release))
                .map_err(|err| AutomationError::Platform(err.to_string()))
        }
        fn type_text(&self, text: &str) -> Result<()> {
            if text.len() > 10_000 {
                return Err(AutomationError::InvalidInput(
                    "Refusing to type more than 10,000 characters at once.".into(),
                ));
            }
            enigo()?
                .text(text)
                .map_err(|e| AutomationError::Platform(e.to_string()))
        }
        fn press_keys(&self, keys: &[String]) -> Result<()> {
            if keys.is_empty() || keys.len() > 4 {
                return Err(AutomationError::InvalidInput(
                    "A key combination needs 1–4 keys.".into(),
                ));
            }
            let parsed: Vec<Key> = keys
                .iter()
                .map(|k| key_from_name(k))
                .collect::<Result<_>>()?;
            let mut e = enigo()?;
            for k in &parsed[..parsed.len().saturating_sub(1)] {
                e.key(*k, Direction::Press)
                    .map_err(|err| AutomationError::Platform(err.to_string()))?;
            }
            if let Some(last) = parsed.last() {
                e.key(*last, Direction::Click)
                    .map_err(|err| AutomationError::Platform(err.to_string()))?;
            }
            for k in parsed[..parsed.len().saturating_sub(1)].iter().rev() {
                e.key(*k, Direction::Release)
                    .map_err(|err| AutomationError::Platform(err.to_string()))?;
            }
            Ok(())
        }
        fn capture_primary_png(&self) -> Result<Vec<u8>> {
            self.capture_monitor_png(0)
        }
        fn capture_monitor_png(&self, index: usize) -> Result<Vec<u8>> {
            let monitors = xcap::Monitor::all()
                .map_err(|e| AutomationError::Platform(format!("capture: {e}")))?;
            let monitor = monitors.get(index).ok_or_else(|| {
                AutomationError::Platform(format!(
                    "Monitor {index} not found ({} connected).",
                    monitors.len()
                ))
            })?;
            let img = monitor
                .capture_image()
                .map_err(|e| AutomationError::Platform(format!("capture: {e}")))?;
            let mut png = Vec::new();
            let encoder = image::codecs::png::PngEncoder::new(&mut png);
            image::ImageEncoder::write_image(
                encoder,
                img.as_raw(),
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| AutomationError::Platform(format!("png encode: {e}")))?;
            Ok(png)
        }
        fn launch_application(&self, executable: &str, args: &[String]) -> Result<u32> {
            let exe = validate_executable(executable)?;
            // No shell: the program is spawned directly with typed arguments.
            let child = std::process::Command::new(&exe)
                .args(args)
                .spawn()
                .map_err(|e| {
                    AutomationError::Platform(format!(
                        "Could not launch '{exe}': {e}. Check the application is installed."
                    ))
                })?;
            Ok(child.id())
        }
        fn focus_window(&self, id: i64) -> Result<()> {
            focus_window_impl(id)
        }
        fn set_window_state(&self, id: i64, state: &str) -> Result<()> {
            set_window_state_impl(id, state)
        }
        fn capture_active_window_png(&self) -> Result<Vec<u8>> {
            let active_title = self
                .active_window()
                .ok()
                .flatten()
                .map(|w| w.title)
                .unwrap_or_default();
            let windows = xcap::Window::all()
                .map_err(|e| AutomationError::Platform(format!("windows: {e}")))?;
            let target = windows
                .iter()
                .find(|w| !active_title.is_empty() && w.title() == active_title)
                .or_else(|| windows.first());
            match target {
                Some(w) => {
                    let img = w
                        .capture_image()
                        .map_err(|e| AutomationError::Platform(format!("window capture: {e}")))?;
                    let mut png = Vec::new();
                    let encoder = image::codecs::png::PngEncoder::new(&mut png);
                    image::ImageEncoder::write_image(
                        encoder,
                        img.as_raw(),
                        img.width(),
                        img.height(),
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(|e| AutomationError::Platform(format!("png encode: {e}")))?;
                    Ok(png)
                }
                None => self.capture_primary_png(),
            }
        }
        fn close_window(&self, id: i64) -> Result<()> {
            close_window_impl(id)
        }
    }

    use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, TRUE, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetCursorPos, GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible, PostMessageW, SetForegroundWindow, ShowWindow, SW_RESTORE, WM_CLOSE,
    };

    fn cursor_position_impl() -> Result<(i32, i32)> {
        unsafe {
            let mut pt = POINT::default();
            GetCursorPos(&mut pt).map_err(|e| AutomationError::Platform(format!("cursor: {e}")))?;
            Ok((pt.x, pt.y))
        }
    }

    pub(crate) fn process_path_impl(pid: u32) -> Option<String> {
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };
        if pid == 0 {
            return None;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = [0u16; 260];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            if ok.is_err() {
                return None;
            }
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    fn process_name(pid: u32) -> String {
        use windows::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION,
        };
        if pid == 0 {
            return String::new();
        }
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return String::new();
            };
            let mut buf = [0u16; 260];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            if ok.is_err() {
                return String::new();
            }
            let path = String::from_utf16_lossy(&buf[..len as usize]);
            path.rsplit(['\\', '/']).next().unwrap_or(&path).to_string()
        }
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut (Vec<WindowInfo>, i64));
        if IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len > 0 {
                let title = String::from_utf16_lossy(&buf[..len as usize]);
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let id = hwnd.0 as i64;
                ctx.0.push(WindowInfo {
                    id,
                    title,
                    process_id: pid,
                    process_name: process_name(pid),
                    is_active: id == ctx.1,
                });
            }
        }
        TRUE
    }

    fn list_windows_impl() -> Result<Vec<WindowInfo>> {
        unsafe {
            let fg = GetForegroundWindow();
            let mut ctx: (Vec<WindowInfo>, i64) = (Vec::new(), fg.0 as i64);
            EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut _ as isize))
                .map_err(|e| AutomationError::Platform(format!("EnumWindows: {e}")))?;
            Ok(ctx.0)
        }
    }

    pub fn set_window_state_impl(id: i64, state: &str) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{
            ShowWindow, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
        };
        let cmd = match state {
            "minimize" => SW_MINIMIZE,
            "maximize" => SW_MAXIMIZE,
            "restore" => SW_RESTORE,
            other => {
                return Err(AutomationError::InvalidInput(format!(
                    "Unknown window state '{other}'"
                )))
            }
        };
        unsafe {
            let hwnd = HWND(id as *mut std::ffi::c_void);
            let _ = ShowWindow(hwnd, cmd);
        }
        Ok(())
    }

    fn focus_window_impl(id: i64) -> Result<()> {
        unsafe {
            let hwnd = HWND(id as *mut std::ffi::c_void);
            let _ = ShowWindow(hwnd, SW_RESTORE);
            if !SetForegroundWindow(hwnd).as_bool() {
                // Focus can be denied when another app owns the foreground;
                // report it honestly instead of claiming success.
                return Err(AutomationError::Platform(
                    "Windows denied the focus change (foreground lock).".into(),
                ));
            }
            Ok(())
        }
    }

    fn close_window_impl(id: i64) -> Result<()> {
        unsafe {
            let hwnd = HWND(id as *mut std::ffi::c_void);
            // WM_CLOSE asks politely; the app itself may prompt to save work.
            PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0))
                .map_err(|e| AutomationError::Platform(format!("close: {e}")))?;
            Ok(())
        }
    }
}

#[cfg(windows)]
pub use platform::DesktopAutomation;

#[cfg(windows)]
pub(crate) mod platform_support {
    pub fn process_path(pid: u32) -> Option<String> {
        super::platform::process_path_impl(pid)
    }
}

#[cfg(not(windows))]
pub struct DesktopAutomation;
#[cfg(not(windows))]
impl ComputerControl for DesktopAutomation {
    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        Err(AutomationError::Unsupported("window enumeration".into()))
    }
    fn active_window(&self) -> Result<Option<WindowInfo>> {
        Err(AutomationError::Unsupported("active window".into()))
    }
    fn monitors(&self) -> Result<Vec<MonitorInfo>> {
        Err(AutomationError::Unsupported("monitors".into()))
    }
    fn cursor_position(&self) -> Result<(i32, i32)> {
        Err(AutomationError::Unsupported("cursor".into()))
    }
    fn move_mouse(&self, _x: i32, _y: i32) -> Result<()> {
        Err(AutomationError::Unsupported("mouse".into()))
    }
    fn click(&self, _b: MouseButton) -> Result<()> {
        Err(AutomationError::Unsupported("mouse".into()))
    }
    fn double_click(&self) -> Result<()> {
        Err(AutomationError::Unsupported("mouse".into()))
    }
    fn scroll(&self, _d: i32) -> Result<()> {
        Err(AutomationError::Unsupported("mouse".into()))
    }
    fn drag(&self, _f: (i32, i32), _t: (i32, i32)) -> Result<()> {
        Err(AutomationError::Unsupported("mouse".into()))
    }
    fn type_text(&self, _t: &str) -> Result<()> {
        Err(AutomationError::Unsupported("keyboard".into()))
    }
    fn press_keys(&self, _k: &[String]) -> Result<()> {
        Err(AutomationError::Unsupported("keyboard".into()))
    }
    fn capture_primary_png(&self) -> Result<Vec<u8>> {
        Err(AutomationError::Unsupported("capture".into()))
    }
    fn capture_monitor_png(&self, _i: usize) -> Result<Vec<u8>> {
        Err(AutomationError::Unsupported("capture".into()))
    }
    fn launch_application(&self, _e: &str, _a: &[String]) -> Result<u32> {
        Err(AutomationError::Unsupported("launch".into()))
    }
    fn focus_window(&self, _id: i64) -> Result<()> {
        Err(AutomationError::Unsupported("focus".into()))
    }
    fn close_window(&self, _id: i64) -> Result<()> {
        Err(AutomationError::Unsupported("close".into()))
    }
    fn set_window_state(&self, _id: i64, _s: &str) -> Result<()> {
        Err(AutomationError::Unsupported("window state".into()))
    }
    fn capture_active_window_png(&self) -> Result<Vec<u8>> {
        Err(AutomationError::Unsupported("window capture".into()))
    }
}

/// Test double that records every action instead of touching the real desktop.
/// Real-host automation tests are `#[ignore]`d on Windows CI (they would move
/// the CI runner's own mouse); the *logic* is verified with this mock.
#[derive(Default)]
pub struct RecordingAutomation {
    pub calls: Mutex<Vec<String>>,
    pub windows: Mutex<Vec<WindowInfo>>,
}
impl RecordingAutomation {
    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}
impl ComputerControl for RecordingAutomation {
    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(self.windows.lock().unwrap().clone())
    }
    fn active_window(&self) -> Result<Option<WindowInfo>> {
        Ok(self.windows.lock().unwrap().first().cloned())
    }
    fn monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(vec![MonitorInfo {
            name: "Mock".into(),
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
        }])
    }
    fn cursor_position(&self) -> Result<(i32, i32)> {
        Ok((0, 0))
    }
    fn move_mouse(&self, x: i32, y: i32) -> Result<()> {
        self.record(format!("move_mouse:{x},{y}"));
        Ok(())
    }
    fn click(&self, b: MouseButton) -> Result<()> {
        self.record(format!("click:{b:?}"));
        Ok(())
    }
    fn double_click(&self) -> Result<()> {
        self.record("double_click".into());
        Ok(())
    }
    fn scroll(&self, d: i32) -> Result<()> {
        self.record(format!("scroll:{d}"));
        Ok(())
    }
    fn drag(&self, f: (i32, i32), t: (i32, i32)) -> Result<()> {
        self.record(format!("drag:{f:?}->{t:?}"));
        Ok(())
    }
    fn type_text(&self, t: &str) -> Result<()> {
        self.record(format!("type:{t}"));
        Ok(())
    }
    fn press_keys(&self, k: &[String]) -> Result<()> {
        self.record(format!("keys:{}", k.join("+")));
        Ok(())
    }
    fn capture_primary_png(&self) -> Result<Vec<u8>> {
        self.record("capture".into());
        Ok(vec![0x89, 0x50, 0x4E, 0x47])
    }
    fn capture_monitor_png(&self, index: usize) -> Result<Vec<u8>> {
        self.record(format!("capture_monitor:{index}"));
        Ok(vec![0x89, 0x50, 0x4E, 0x47])
    }
    fn launch_application(&self, e: &str, args: &[String]) -> Result<u32> {
        validate_executable(e)?;
        self.record(format!("launch:{e} {}", args.join(" ")));
        Ok(4242)
    }
    fn focus_window(&self, id: i64) -> Result<()> {
        self.record(format!("focus:{id}"));
        Ok(())
    }
    fn close_window(&self, id: i64) -> Result<()> {
        self.record(format!("close:{id}"));
        Ok(())
    }
    fn set_window_state(&self, id: i64, state: &str) -> Result<()> {
        self.record(format!("window_state:{id}:{state}"));
        Ok(())
    }
    fn capture_active_window_png(&self) -> Result<Vec<u8>> {
        self.record("capture_window".into());
        Ok(vec![0x89, 0x50, 0x4E, 0x47])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn executable_validation_rejects_shell_syntax() {
        assert!(validate_executable("notepad.exe").is_ok());
        assert!(validate_executable("C:\\Windows\\notepad.exe").is_ok());
        assert!(validate_executable("calc & del C:\\*").is_err());
        assert!(validate_executable("cmd /c whoami").is_err());
        assert!(validate_executable("C:\\tools\\script.bat").is_err());
    }
    #[test]
    fn recording_mock_captures_actions() {
        let a = RecordingAutomation::default();
        a.move_mouse(10, 20).unwrap();
        a.type_text("hello").unwrap();
        a.press_keys(&["ctrl".into(), "s".into()]).unwrap();
        let calls = a.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert!(calls[2].contains("ctrl+s"));
    }
    #[test]
    fn monitors_mock_reports_primary() {
        let a = RecordingAutomation::default();
        assert!(a.monitors().unwrap()[0].is_primary);
    }
}
