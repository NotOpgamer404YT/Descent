//! Application discovery & launching that does not depend on PATH.
//!
//! Resolution order (first hit wins, ambiguity is reported, never guessed):
//! 1. Already-running windows (focus instead of relaunching).
//! 2. Running processes without a visible window (report as running).
//! 3. Installed applications (registry Uninstall/App Paths metadata).
//! 4. Start Menu / desktop shortcuts (.lnk names).
//!
//! The model supplies only a *name*; every path used here was discovered
//! from the OS and validated to exist. Configurable aliases (e.g. "dc") are
//! resolved before matching.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub exe_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledApp {
    pub name: String,
    pub exe_path: Option<String>,
    pub source: String, // "registry", "app_paths", "start_menu", "desktop"
}

pub fn normalize_name(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .trim_end_matches(".exe")
        .replace(['-', '_'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn builtin_aliases() -> HashMap<String, String> {
    [
        ("dc", "discord"),
        ("vscode", "visual studio code"),
        ("vs code", "visual studio code"),
        ("code editor", "visual studio code"),
        ("explorer", "file explorer"),
        ("files", "file explorer"),
        ("chrome", "google chrome"),
        ("edge", "microsoft edge"),
        ("word", "microsoft word"),
        ("excel", "microsoft excel"),
        ("ppt", "microsoft powerpoint"),
        ("powerpoint", "microsoft powerpoint"),
        ("teams", "microsoft teams"),
        ("spotify music", "spotify"),
    ]
    .iter()
    .map(|(a, b)| (a.to_string(), b.to_string()))
    .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Resolution {
    /// A matching window is already on screen — focus it.
    RunningWindow {
        window_id: i64,
        title: String,
        process_name: String,
    },
    /// The process runs but has no visible window yet.
    RunningProcess {
        pid: u32,
        name: String,
    },
    /// Not running; a validated installed path/shortcut to launch.
    Launch {
        path: String,
        display_name: String,
        source: String,
    },
    /// More than one distinct app matches — the user must choose.
    Ambiguous {
        candidates: Vec<InstalledApp>,
    },
    NotFound {
        query: String,
    },
}

fn names_match(query: &str, candidate: &str) -> bool {
    let q = normalize_name(query);
    let c = normalize_name(candidate);
    !q.is_empty() && (c == q || c.contains(&q) || q.contains(&c))
}

/// Pure resolution over discovered data (unit-tested without a live OS).
pub fn resolve_from(
    query: &str,
    aliases: &HashMap<String, String>,
    windows: &[crate::WindowInfo],
    processes: &[ProcessInfo],
    installed: &[InstalledApp],
) -> Resolution {
    let canonical = aliases
        .get(&normalize_name(query))
        .cloned()
        .unwrap_or_else(|| query.to_string());

    // 1) Running windows.
    let window_matches: Vec<&crate::WindowInfo> = windows
        .iter()
        .filter(|w| names_match(&canonical, &w.process_name) || names_match(&canonical, &w.title))
        .collect();
    if let Some(w) = window_matches.first() {
        return Resolution::RunningWindow {
            window_id: w.id,
            title: w.title.clone(),
            process_name: w.process_name.clone(),
        };
    }

    // 2) Running processes (main process name like "Discord", not helpers:
    //    helpers usually contain the app name too, so prefer exact names).
    let proc_matches: Vec<&ProcessInfo> = processes
        .iter()
        .filter(|p| names_match(&canonical, &p.name))
        .collect();
    if let Some(p) = proc_matches
        .iter()
        .find(|p| normalize_name(&p.name) == normalize_name(&canonical))
        .or_else(|| proc_matches.first())
    {
        return Resolution::RunningProcess {
            pid: p.pid,
            name: p.name.clone(),
        };
    }

    // 3) Installed applications.
    let mut app_matches: Vec<InstalledApp> = installed
        .iter()
        .filter(|a| names_match(&canonical, &a.name))
        .filter(|a| a.exe_path.is_some())
        .cloned()
        .collect();
    app_matches.dedup_by(|a, b| a.exe_path == b.exe_path);
    match app_matches.len() {
        0 => Resolution::NotFound { query: canonical },
        1 => {
            let app = app_matches.into_iter().next().unwrap();
            Resolution::Launch {
                path: app.exe_path.clone().unwrap(),
                display_name: app.name.clone(),
                source: app.source.clone(),
            }
        }
        _ => Resolution::Ambiguous {
            candidates: app_matches,
        },
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::AutomationError;

    pub fn running_processes() -> Vec<ProcessInfo> {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        };
        let mut out = Vec::new();
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return out;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snapshot, &mut entry).is_ok() {
                loop {
                    let name = {
                        let s = &entry.szExeFile;
                        let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                        String::from_utf16_lossy(&s[..end])
                    };
                    out.push(ProcessInfo {
                        pid: entry.th32ProcessID,
                        name,
                        exe_path: crate::platform_support::process_path(entry.th32ProcessID),
                    });
                    if Process32NextW(snapshot, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snapshot);
        }
        out
    }

    fn env_path(var: &str) -> Option<std::path::PathBuf> {
        std::env::var_os(var).map(std::path::PathBuf::from)
    }

    pub fn installed_apps() -> Vec<InstalledApp> {
        let mut apps = Vec::new();
        // Start Menu + Desktop shortcuts (covers many Store apps too).
        let mut shortcut_dirs: Vec<std::path::PathBuf> = Vec::new();
        if let Some(appdata) = env_path("APPDATA") {
            shortcut_dirs.push(appdata.join("Microsoft\\Windows\\Start Menu\\Programs"));
            shortcut_dirs.push(appdata.join("Desktop"));
        }
        if let Some(program_data) = env_path("ProgramData") {
            shortcut_dirs.push(program_data.join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
        if let Some(user_profile) = env_path("USERPROFILE") {
            shortcut_dirs.push(user_profile.join("Desktop"));
        }
        for dir in shortcut_dirs {
            collect_shortcuts(&dir, 3, &mut apps);
        }
        // Registry: App Paths + Uninstall metadata.
        apps.extend(registry_apps());
        apps
    }

    fn collect_shortcuts(dir: &std::path::Path, depth: usize, out: &mut Vec<InstalledApp>) {
        if depth == 0 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_shortcuts(&path, depth - 1, out);
            } else if path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
            {
                if let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().to_string()) {
                    out.push(InstalledApp {
                        name: stem,
                        exe_path: Some(path.to_string_lossy().to_string()),
                        source: "start_menu".into(),
                    });
                }
            }
        }
    }

    fn registry_apps() -> Vec<InstalledApp> {
        // Read via `reg query`-free direct Win32 registry calls through the
        // windows crate would be verbose; the `winreg`-style approach is
        // re-implemented with RegOpenKeyExW below for the two key families.
        let mut apps = Vec::new();
        for (root_name, sub) in [
            (
                "HKLM",
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
            ),
            (
                "HKCU",
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths",
            ),
        ] {
            for app in enum_app_paths(root_name, sub) {
                apps.push(app);
            }
        }
        for (root_name, sub) in [
            (
                "HKLM",
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                "HKLM",
                r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                "HKCU",
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
        ] {
            for app in enum_uninstall(root_name, sub) {
                apps.push(app);
            }
        }
        apps
    }

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_READ,
    };

    fn root_key(name: &str) -> HKEY {
        if name == "HKCU" {
            HKEY_CURRENT_USER
        } else {
            HKEY_LOCAL_MACHINE
        }
    }

    fn open_key(root: HKEY, sub: &str) -> Option<HKEY> {
        let wide: Vec<u16> = sub.encode_utf16().chain([0]).collect();
        let mut key = HKEY::default();
        let rc = unsafe { RegOpenKeyExW(root, PCWSTR(wide.as_ptr()), 0, KEY_READ, &mut key) };
        if rc.is_ok() {
            Some(key)
        } else {
            None
        }
    }

    fn enum_subkeys(key: HKEY) -> Vec<String> {
        let mut names = Vec::new();
        let mut idx = 0u32;
        loop {
            let mut buf = [0u16; 256];
            let mut len = buf.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(
                    key,
                    idx,
                    PWSTR(buf.as_mut_ptr()),
                    &mut len,
                    None,
                    PWSTR::null(),
                    None,
                    None,
                )
            };
            if rc.is_err() {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
            idx += 1;
        }
        names
    }

    fn query_string(key: HKEY, value_name: &str) -> Option<String> {
        let wide: Vec<u16> = value_name.encode_utf16().chain([0]).collect();
        let mut buf = vec![0u16; 512];
        let mut bytes = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(wide.as_ptr()),
                None,
                None,
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut bytes),
            )
        };
        if rc.is_err() || bytes < 2 {
            return None;
        }
        let len = (bytes as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..len])
            .trim_matches(char::from(0))
            .trim()
            .trim_matches('"')
            .to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }

    fn enum_app_paths(root_name: &str, sub: &str) -> Vec<InstalledApp> {
        let mut out = Vec::new();
        let Some(parent) = open_key(root_key(root_name), sub) else {
            return out;
        };
        for name in enum_subkeys(parent) {
            if let Some(child) = open_key(parent, &name) {
                if let Some(path) = query_string(child, "") {
                    if std::path::Path::new(&path).exists() {
                        out.push(InstalledApp {
                            name: name.trim_end_matches(".exe").to_string(),
                            exe_path: Some(path),
                            source: "app_paths".into(),
                        });
                    }
                }
                unsafe {
                    let _ = RegCloseKey(child);
                }
            }
        }
        unsafe {
            let _ = RegCloseKey(parent);
        }
        out
    }

    fn enum_uninstall(root_name: &str, sub: &str) -> Vec<InstalledApp> {
        let mut out = Vec::new();
        let Some(parent) = open_key(root_key(root_name), sub) else {
            return out;
        };
        for name in enum_subkeys(parent) {
            if let Some(child) = open_key(parent, &name) {
                let display = query_string(child, "DisplayName");
                let icon = query_string(child, "DisplayIcon");
                let location = query_string(child, "InstallLocation");
                if let Some(display_name) = display {
                    // Derive an exe candidate from DisplayIcon (strip ,0 index) or InstallLocation.
                    let exe = icon
                        .and_then(|i| {
                            let p = i.split(',').next().unwrap_or("").trim().to_string();
                            if p.to_lowercase().ends_with(".exe")
                                && std::path::Path::new(&p).exists()
                            {
                                Some(p)
                            } else {
                                None
                            }
                        })
                        .or_else(|| {
                            location.and_then(|loc| {
                                // Only claim it if exactly one plausible exe sits there.
                                let dir = std::path::Path::new(&loc);
                                let mut exes: Vec<String> = std::fs::read_dir(dir)
                                    .ok()?
                                    .flatten()
                                    .filter(|e| {
                                        e.path()
                                            .extension()
                                            .map(|x| x.eq_ignore_ascii_case("exe"))
                                            .unwrap_or(false)
                                    })
                                    .map(|e| e.path().to_string_lossy().to_string())
                                    .collect();
                                if exes.len() == 1 {
                                    exes.pop()
                                } else {
                                    None
                                }
                            })
                        });
                    if let Some(exe_path) = exe {
                        out.push(InstalledApp {
                            name: display_name,
                            exe_path: Some(exe_path),
                            source: "registry".into(),
                        });
                    }
                }
                unsafe {
                    let _ = RegCloseKey(child);
                }
            }
        }
        unsafe {
            let _ = RegCloseKey(parent);
        }
        out
    }

    pub fn discover(
        query: &str,
        user_aliases: &HashMap<String, String>,
    ) -> Result<Resolution, AutomationError> {
        let mut aliases = builtin_aliases();
        for (k, v) in user_aliases {
            aliases.insert(normalize_name(k), v.clone());
        }
        let windows = crate::DesktopAutomation;
        use crate::ComputerControl;
        let windows = windows.list_windows().unwrap_or_default();
        Ok(resolve_from(
            query,
            &aliases,
            &windows,
            &running_processes(),
            &installed_apps(),
        ))
    }
}

#[cfg(windows)]
pub use imp::{discover, installed_apps, running_processes};

#[cfg(not(windows))]
pub fn running_processes() -> Vec<ProcessInfo> {
    Vec::new()
}
#[cfg(not(windows))]
pub fn installed_apps() -> Vec<InstalledApp> {
    Vec::new()
}
#[cfg(not(windows))]
pub fn discover(
    query: &str,
    _aliases: &HashMap<String, String>,
) -> Result<Resolution, crate::AutomationError> {
    Ok(Resolution::NotFound {
        query: query.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WindowInfo;

    fn window(id: i64, title: &str, process: &str) -> WindowInfo {
        WindowInfo {
            id,
            title: title.into(),
            process_id: 1,
            process_name: process.into(),
            is_active: false,
        }
    }

    #[test]
    fn finds_already_running_discord_by_alias() {
        let windows = vec![window(7, "Discord", "Discord.exe")];
        let r = resolve_from("dc", &builtin_aliases(), &windows, &[], &[]);
        assert!(matches!(r, Resolution::RunningWindow { window_id: 7, .. }));
    }

    #[test]
    fn discovers_installed_chrome_not_on_path() {
        let installed = vec![InstalledApp {
            name: "Google Chrome".into(),
            exe_path: Some("C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".into()),
            source: "registry".into(),
        }];
        let r = resolve_from("chrome", &builtin_aliases(), &[], &[], &installed);
        assert!(matches!(r, Resolution::Launch { .. }));
    }

    #[test]
    fn running_process_without_window_is_reported() {
        let procs = vec![ProcessInfo {
            pid: 42,
            name: "Discord.exe".into(),
            exe_path: None,
        }];
        let r = resolve_from("discord", &builtin_aliases(), &[], &procs, &[]);
        assert!(matches!(r, Resolution::RunningProcess { pid: 42, .. }));
    }

    #[test]
    fn ambiguity_is_reported_not_guessed() {
        let installed = vec![
            InstalledApp {
                name: "Code".into(),
                exe_path: Some("C:\\a\\Code.exe".into()),
                source: "registry".into(),
            },
            InstalledApp {
                name: "Code - Insiders".into(),
                exe_path: Some("C:\\b\\Code - Insiders.exe".into()),
                source: "registry".into(),
            },
        ];
        // "code" normalises and matches both names by containment.
        let r = resolve_from("code", &HashMap::new(), &[], &[], &installed);
        assert!(matches!(r, Resolution::Ambiguous { .. }), "{r:?}");
    }

    #[test]
    fn missing_app_is_not_found() {
        let r = resolve_from(
            "definitely-not-installed-xyz",
            &builtin_aliases(),
            &[],
            &[],
            &[],
        );
        assert!(matches!(r, Resolution::NotFound { .. }));
    }
}
