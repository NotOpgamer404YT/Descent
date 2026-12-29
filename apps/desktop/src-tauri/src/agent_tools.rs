//! Concrete agent tools. Each tool performs ONE bounded action and, where
//! possible, verifies the result by observing the machine afterwards —
//! never by assuming success.

use descent_agent::{Tool, ToolOutcome};
use descent_ai::ProviderSettings;
use descent_automation::{ComputerControl, DesktopAutomation, MouseButton};
use descent_permissions::Capability;
use descent_vision::{ConsentGrant, VisionService};
use std::sync::Arc;

#[derive(Clone)]
pub struct ProviderSnapshot {
    pub settings: ProviderSettings,
    pub api_key: String,
    pub username: String,
}

pub struct Ctx {
    pub automation: Arc<DesktopAutomation>,
    pub provider: Option<ProviderSnapshot>,
}

fn err(detail: impl Into<String>) -> ToolOutcome {
    ToolOutcome {
        success: false,
        detail: detail.into(),
        verified: false,
    }
}
fn ok(detail: impl Into<String>, verified: bool) -> ToolOutcome {
    ToolOutcome {
        success: true,
        detail: detail.into(),
        verified,
    }
}
fn arg_str(args: &serde_json::Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

pub struct OpenApplicationTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for OpenApplicationTool {
    fn name(&self) -> &'static str {
        "open_application"
    }
    fn description(&self) -> &'static str {
        "Open a Windows application BY NAME (e.g. 'Discord', 'chrome', 'notepad'). Discovery checks running windows/processes first, then installed apps (registry/Start Menu/shortcuts). Never pass a file path or .exe guess. args: {app: string}"
    }
    fn capability(&self) -> Capability {
        Capability::OpenApplication
    }
    fn retry_safe(&self) -> bool {
        true
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(app_raw) = arg_str(args, "app") else {
            return err("Missing 'app'.");
        };
        let app_l = app_raw.to_lowercase();
        // Security: the model may only name an app. Paths are discovered and
        // validated by Descent itself — never taken from the model.
        if app_raw.contains('\\') || app_raw.contains('/') || app_l.ends_with(".exe") {
            return err(
                "Give the application name only (e.g. 'Discord'). Descent discovers the real install path itself; model-supplied paths are not launched.",
            );
        }
        // Web destinations open in the default browser, not as fake "apps".
        if app_l.contains("instagram") || app_l.contains("youtube") || app_l.contains("http") {
            let url = if app_l.starts_with("http") {
                app_raw.clone()
            } else if app_l.contains("youtube") {
                "https://www.youtube.com".to_string()
            } else {
                "https://www.instagram.com".to_string()
            };
            return match open::that(&url) {
                Ok(()) => ok(format!("Opened {url} in the default browser."), false),
                Err(e) => err(format!("Could not open browser: {e}")),
            };
        }
        if app_l == "settings" || app_l == "windows settings" {
            return match open::that("ms-settings:") {
                Ok(()) => ok("Opened Windows Settings.".to_string(), false),
                Err(e) => err(format!("Could not open Settings: {e}")),
            };
        }

        use descent_automation::discovery::Resolution;
        let automation = self.0.automation.clone();
        let query = app_raw.clone();
        let resolution = tokio::task::spawn_blocking(move || {
            descent_automation::discovery::discover(&query, &std::collections::HashMap::new())
        })
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(Resolution::NotFound {
            query: app_raw.clone(),
        });
        let _ = &automation;

        match resolution {
            Resolution::RunningWindow { window_id, title, .. } => {
                match self.0.automation.focus_window(window_id) {
                    Ok(()) => {
                        let active = self.0.automation.active_window().ok().flatten();
                        let verified = active.map(|w| w.id == window_id).unwrap_or(false);
                        ok(
                            format!("{app_raw} is already running — brought its window '{title}' to the front."),
                            verified,
                        )
                    }
                    Err(e) => err(format!("{app_raw} is running but could not be focused: {e}")),
                }
            }
            Resolution::RunningProcess { name, .. } => {
                // Running without a visible window (common for Discord in the
                // tray). Give it a moment; if no window appears, say so
                // honestly instead of launching a duplicate.
                tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                let windows = self.0.automation.list_windows().unwrap_or_default();
                let needle = name.to_lowercase().replace(".exe", "");
                if let Some(w) = windows
                    .iter()
                    .find(|w| w.process_name.to_lowercase().contains(&needle))
                {
                    let id = w.id;
                    let title = w.title.clone();
                    return match self.0.automation.focus_window(id) {
                        Ok(()) => {
                            let active = self.0.automation.active_window().ok().flatten();
                            ok(
                                format!("{app_raw} was already running; focused its window '{title}'."),
                                active.map(|a| a.id == id).unwrap_or(false),
                            )
                        }
                        Err(e) => err(format!("{app_raw} is running but could not be focused: {e}")),
                    };
                }
                ok(
                    format!("{app_raw} is already running (process {name}) but has no visible window yet — it may be in the system tray or still starting. Descent did not launch a duplicate."),
                    false,
                )
            }
            Resolution::Launch { path, display_name, source } => {
                // .lnk shortcuts must go through the shell; real .exe files
                // launch directly. Both were discovered + existence-checked.
                let launched = if path.to_lowercase().ends_with(".lnk") {
                    open::that(&path).map(|_| 0u32).map_err(|e| {
                        descent_automation::AutomationError::Platform(e.to_string())
                    })
                } else {
                    self.0.automation.launch_application(&path, &[])
                };
                match launched {
                    Ok(pid) => {
                        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
                        let windows = self.0.automation.list_windows().unwrap_or_default();
                        let needle = app_raw.to_lowercase();
                        let found = windows.iter().any(|w| {
                            (pid != 0 && w.process_id == pid)
                                || w.title.to_lowercase().contains(needle.split_whitespace().next().unwrap_or(&needle))
                        });
                        ok(
                            format!(
                                "Launched {display_name} (discovered via {source}). {}",
                                if found {
                                    "A matching window is now visible."
                                } else {
                                    "No matching window was observed yet — it may still be loading or may have opened in the tray."
                                }
                            ),
                            found,
                        )
                    }
                    Err(e) => err(format!("Discovered {display_name} at {path} but launching failed: {e}")),
                }
            }
            Resolution::Ambiguous { candidates } => {
                let list = candidates
                    .iter()
                    .take(5)
                    .map(|c| format!("{} ({})", c.name, c.source))
                    .collect::<Vec<_>>()
                    .join(", ");
                err(format!(
                    "More than one installed app matches '{app_raw}': {list}. Ask the user which one they mean — Descent will not guess."
                ))
            }
            Resolution::NotFound { .. } => err(format!(
                "'{app_raw}' was not found among running apps, installed applications, Start Menu entries, or shortcuts. Check the name, or install the app first. (Descent no longer guesses an .exe name, which is why this is reported honestly.)"
            )),
        }
    }
}

pub struct ListWindowsTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for ListWindowsTool {
    fn name(&self) -> &'static str {
        "list_windows"
    }
    fn description(&self) -> &'static str {
        "List visible windows with titles. args: {}"
    }
    fn capability(&self) -> Capability {
        Capability::ReadUi
    }
    async fn execute(&self, _args: &serde_json::Value) -> ToolOutcome {
        match self.0.automation.list_windows() {
            Ok(ws) => {
                let titles: Vec<String> = ws
                    .iter()
                    .map(|w| format!("#{} {}", w.id, w.title))
                    .collect();
                ok(titles.join("; "), true)
            }
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct FocusWindowTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for FocusWindowTool {
    fn name(&self) -> &'static str {
        "focus_window"
    }
    fn description(&self) -> &'static str {
        "Focus a window by id (from list_windows) or title fragment. args: {window_id?: number, title?: string}"
    }
    fn capability(&self) -> Capability {
        Capability::OpenApplication
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let id = if let Some(id) = args.get("window_id").and_then(|v| v.as_i64()) {
            id
        } else if let Some(title) = arg_str(args, "title") {
            match self.0.automation.list_windows() {
                    Ok(ws) => match ws.iter().find(|w| w.title.to_lowercase().contains(&title.to_lowercase())) {
                        Some(w) => w.id,
                        None => return err(format!("No visible window title matches '{title}'. Open it first or check list_windows.")),
                    },
                    Err(e) => return err(e.to_string()),
                }
        } else {
            return err("Provide window_id or title.");
        };
        match self.0.automation.focus_window(id) {
            Ok(()) => {
                let active = self.0.automation.active_window().ok().flatten();
                let verified = active.map(|w| w.id == id).unwrap_or(false);
                ok(
                    format!(
                        "Focused window {id}.{}",
                        if verified {
                            " Verified: it is now the active window."
                        } else {
                            ""
                        }
                    ),
                    verified,
                )
            }
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct TypeTextTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for TypeTextTool {
    fn name(&self) -> &'static str {
        "type_text"
    }
    fn description(&self) -> &'static str {
        "Type text into the currently focused control. args: {text: string}"
    }
    fn capability(&self) -> Capability {
        Capability::Keyboard
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(text) = arg_str(args, "text") else {
            return err("Missing 'text'.");
        };
        match self.0.automation.type_text(&text) {
            Ok(()) => ok(format!("Typed {} character(s) into the focused control. (Typed text cannot be read back from every app, so this is unverified.)", text.chars().count()), false),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct PressKeysTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for PressKeysTool {
    fn name(&self) -> &'static str {
        "press_keys"
    }
    fn description(&self) -> &'static str {
        "Press a key or shortcut. args: {keys: [\"ctrl\",\"s\"]}"
    }
    fn capability(&self) -> Capability {
        Capability::Keyboard
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let keys: Vec<String> = args
            .get("keys")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if keys.is_empty() {
            return err("Provide a non-empty 'keys' array.");
        }
        match self.0.automation.press_keys(&keys) {
            Ok(()) => ok(format!("Pressed {}.", keys.join("+")), false),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct ClickAtTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for ClickAtTool {
    fn name(&self) -> &'static str {
        "click_at"
    }
    fn description(&self) -> &'static str {
        "Move the mouse to absolute screen coordinates and click. args: {x: number, y: number, button?: \"left\"|\"right\"}"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let (Some(x), Some(y)) = (
            args.get("x").and_then(|v| v.as_i64()),
            args.get("y").and_then(|v| v.as_i64()),
        ) else {
            return err("Provide numeric x and y.");
        };
        let button = match arg_str(args, "button").as_deref() {
            Some("right") => MouseButton::Right,
            _ => MouseButton::Left,
        };
        let moved = self.0.automation.move_mouse(x as i32, y as i32);
        match moved.and_then(|_| self.0.automation.click(button)) {
            Ok(()) => ok(format!("Clicked at ({x}, {y}). Click effects depend on the target app and are unverified."), false),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct ScrollTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for ScrollTool {
    fn name(&self) -> &'static str {
        "scroll"
    }
    fn description(&self) -> &'static str {
        "Scroll the mouse wheel. args: {delta: number} (negative = down in most apps, positive = up)"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let delta = args.get("delta").and_then(|v| v.as_i64()).unwrap_or(-3) as i32;
        match self.0.automation.scroll(delta) {
            Ok(()) => ok(format!("Scrolled by {delta}."), false),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct ClickElementTool;
#[async_trait::async_trait]
impl Tool for ClickElementTool {
    fn name(&self) -> &'static str {
        "click_element"
    }
    fn description(&self) -> &'static str {
        "Click a UI element by its accessible name in the active window (semantic, coordinate-free). args: {name: string}"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    fn retry_safe(&self) -> bool {
        true
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(name) = arg_str(args, "name") else {
            return err("Missing 'name'.");
        };
        tokio::task::spawn_blocking(move || {
            descent_automation::uia::invoke(&name)
                .map(|m| ok(m, true))
                .unwrap_or_else(|e| err(e.to_string()))
        })
        .await
        .unwrap_or_else(|_| err("UI Automation worker failed."))
    }
}

pub struct FocusElementTool;
#[async_trait::async_trait]
impl Tool for FocusElementTool {
    fn name(&self) -> &'static str {
        "focus_element"
    }
    fn description(&self) -> &'static str {
        "Focus a UI element by its accessible name in the active window. args: {name: string}"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    fn retry_safe(&self) -> bool {
        true
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(name) = arg_str(args, "name") else {
            return err("Missing 'name'.");
        };
        tokio::task::spawn_blocking(move || {
            descent_automation::uia::focus_element(&name)
                .map(|m| ok(m, true))
                .unwrap_or_else(|e| err(e.to_string()))
        })
        .await
        .unwrap_or_else(|_| err("UI Automation worker failed."))
    }
}

pub struct WindowStateTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for WindowStateTool {
    fn name(&self) -> &'static str {
        "window_state"
    }
    fn description(&self) -> &'static str {
        "Change the active (or named) window state. args: {state: 'minimize'|'maximize'|'restore', title?: string}"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    fn retry_safe(&self) -> bool {
        true
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let state = arg_str(args, "state").unwrap_or_else(|| "restore".into());
        let windows = self.0.automation.list_windows().unwrap_or_default();
        let target = if let Some(title) = arg_str(args, "title") {
            windows
                .iter()
                .find(|w| w.title.to_lowercase().contains(&title.to_lowercase()))
                .cloned()
        } else {
            self.0.automation.active_window().ok().flatten()
        };
        let Some(w) = target else {
            return err("No matching window to change state for.");
        };
        match self.0.automation.set_window_state(w.id, &state) {
            Ok(()) => ok(format!("Set window '{}' to {state}.", w.title), false),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct DoubleClickTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for DoubleClickTool {
    fn name(&self) -> &'static str {
        "double_click"
    }
    fn description(&self) -> &'static str {
        "Double-click the left mouse button at virtual-screen coordinates. Prefer click_element when an accessible name exists. args: {x: number, y: number}"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let (Some(x), Some(y)) = (
            args.get("x").and_then(|v| v.as_i64()),
            args.get("y").and_then(|v| v.as_i64()),
        ) else {
            return err("Missing 'x'/'y'.");
        };
        match self
            .0
            .automation
            .move_mouse(x as i32, y as i32)
            .and_then(|_| {
                self.0.automation.click(MouseButton::Left)?;
                self.0.automation.click(MouseButton::Left)
            }) {
            Ok(()) => ok(format!("Double-clicked at ({x}, {y})."), false),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct CaptureScreenTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for CaptureScreenTool {
    fn name(&self) -> &'static str {
        "see_screen"
    }
    fn description(&self) -> &'static str {
        "Capture the screen and, if args.question is set, ask the vision model about it. Requires the user's screen-capture consent (Basic permission). args: {question?: string}"
    }
    fn capability(&self) -> Capability {
        Capability::CaptureScreen
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(provider) = &self.0.provider else {
            return err("No AI provider is configured, so the screenshot cannot be interpreted.");
        };
        let svc = VisionService::new(&*self.0.automation);
        let now = chrono::Utc::now().timestamp();
        let _ = now;
        // Inside an approved agent task, this tool only runs after the
        // permission engine allowed/approved screen capture for this step.
        let consent = ConsentGrant {
            approved_at_unix: now,
            scope: descent_vision::ConsentScope::TaskSession,
        };
        let question = arg_str(args, "question").unwrap_or_else(|| "Describe what is on the screen, including open apps and any visible dialogs or errors.".to_string());
        match svc
            .describe_screen(
                &consent,
                now,
                &provider.settings,
                &provider.api_key,
                &provider.username,
                &question,
            )
            .await
        {
            Ok(text) => ok(text, true),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct OpenUrlTool;
#[async_trait::async_trait]
impl Tool for OpenUrlTool {
    fn name(&self) -> &'static str {
        "open_url"
    }
    fn description(&self) -> &'static str {
        "Open an https URL in the default browser. args: {url: string}"
    }
    fn capability(&self) -> Capability {
        Capability::BrowserNavigation
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(url) = arg_str(args, "url") else {
            return err("Missing 'url'.");
        };
        if !url.starts_with("https://") {
            return err("Only https:// URLs may be opened.");
        }
        match open::that(&url) {
            Ok(()) => ok(format!("Opened {url} in the default browser."), false),
            Err(e) => err(format!("Could not open browser: {e}")),
        }
    }
}

pub struct PrepareMessageTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for PrepareMessageTool {
    fn name(&self) -> &'static str {
        "prepare_message"
    }
    fn description(&self) -> &'static str {
        "Prepare (but do NOT send) a message: focus the recipient's conversation if open and draft the text for review. args: {recipient: string, text: string}. Sending is a separate, approval-gated step."
    }
    fn capability(&self) -> Capability {
        Capability::ReadUi
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(recipient) = arg_str(args, "recipient") else {
            return err("Missing 'recipient'.");
        };
        let Some(_text) = arg_str(args, "text") else {
            return err("Missing 'text'.");
        };
        let windows = self.0.automation.list_windows().unwrap_or_default();
        let matches_found: Vec<&descent_automation::WindowInfo> = windows
            .iter()
            .filter(|w| w.title.to_lowercase().contains(&recipient.to_lowercase()))
            .collect();
        match matches_found.len() {
            0 => err(format!("No open conversation window mentions '{recipient}'. Open the chat with {recipient} first so Descent can verify the recipient. If several people share this name, open the exact conversation.")),
            1 => ok(format!("Prepared message for {recipient}. The matching conversation window is '{}'. Nothing has been typed or sent yet — review, then approve the send step.", matches_found[0].title), true),
            n => err(format!("Found {n} windows mentioning '{recipient}'. Ambiguous recipient — open the exact conversation and try again. Descent will not guess.")),
        }
    }
}

pub struct SendPreparedMessageTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for SendPreparedMessageTool {
    fn name(&self) -> &'static str {
        "send_prepared_message"
    }
    fn description(&self) -> &'static str {
        "Send a prepared message in the currently focused conversation. Only runs after explicit user approval; the active window title must match the recipient. args: {recipient: string, text: string}"
    }
    fn capability(&self) -> Capability {
        Capability::SendMessage
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(recipient) = arg_str(args, "recipient") else {
            return err("Missing 'recipient'.");
        };
        let Some(text) = arg_str(args, "text") else {
            return err("Missing 'text'.");
        };
        // Recipient verification: the focused window must identify the recipient.
        let active = self.0.automation.active_window().ok().flatten();
        let title = active.as_ref().map(|w| w.title.clone()).unwrap_or_default();
        if title.is_empty() || !title.to_lowercase().contains(&recipient.to_lowercase()) {
            return err(format!("Refusing to send: the active window ('{title}') does not identify '{recipient}' as the recipient. Focus the correct conversation first."));
        }
        if let Err(e) = self.0.automation.type_text(&text) {
            return err(e.to_string());
        }
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        match self.0.automation.press_keys(&["enter".to_string()]) {
            Ok(()) => ok(format!("Message typed into '{title}' and Enter pressed. The app, not Descent, confirms delivery — check the conversation to confirm it appears."), false),
            Err(e) => err(format!("Typed the message but failed to press Enter: {e}")),
        }
    }
}

pub struct ListFilesTool;
#[async_trait::async_trait]
impl Tool for ListFilesTool {
    fn name(&self) -> &'static str {
        "list_files"
    }
    fn description(&self) -> &'static str {
        "List files in a directory. args: {path: string}"
    }
    fn capability(&self) -> Capability {
        Capability::FileRead
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(path) = arg_str(args, "path") else {
            return err("Missing 'path'.");
        };
        match std::fs::read_dir(&path) {
            Ok(rd) => {
                let names: Vec<String> = rd
                    .take(100)
                    .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().to_string()))
                    .collect();
                ok(names.join(", "), true)
            }
            Err(e) => err(format!("Cannot list '{path}': {e}")),
        }
    }
}

pub struct InspectUiTool;
#[async_trait::async_trait]
impl Tool for InspectUiTool {
    fn name(&self) -> &'static str {
        "inspect_ui"
    }
    fn description(&self) -> &'static str {
        "Read the active window's accessibility tree (control names, roles, states, positions). Prefer this over screenshots when it works. args: {}"
    }
    fn capability(&self) -> Capability {
        Capability::ReadUi
    }
    async fn execute(&self, _args: &serde_json::Value) -> ToolOutcome {
        match tokio::task::spawn_blocking(|| descent_automation::uia::inspect_active_window(7, 150))
            .await
        {
            Ok(Ok(elements)) => {
                let lines: Vec<String> = elements
                    .iter()
                    .filter(|e| !e.name.is_empty())
                    .map(|e| {
                        format!(
                            "{}{} [{}] @{},{} {}x{} {}",
                            "  ".repeat(e.depth),
                            e.name,
                            e.control_type,
                            e.x,
                            e.y,
                            e.width,
                            e.height,
                            if e.patterns.is_empty() {
                                String::new()
                            } else {
                                format!("({})", e.patterns.join(","))
                            }
                        )
                    })
                    .collect();
                if lines.is_empty() {
                    err("The active window exposes no named accessible elements. Use see_screen (vision) instead.")
                } else {
                    ok(lines.join("\n"), true)
                }
            }
            Ok(Err(e)) => err(format!(
                "UI Automation unavailable: {e}. Use see_screen (vision) as the fallback."
            )),
            Err(e) => err(format!("UI Automation task failed: {e}")),
        }
    }
}

pub struct UiInvokeTool;
#[async_trait::async_trait]
impl Tool for UiInvokeTool {
    fn name(&self) -> &'static str {
        "ui_invoke"
    }
    fn description(&self) -> &'static str {
        "Invoke/toggle/select an accessible control by name fragment in the active window. args: {name: string}"
    }
    fn capability(&self) -> Capability {
        Capability::Mouse
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let Some(name) = arg_str(args, "name") else {
            return err("Missing 'name'.");
        };
        match tokio::task::spawn_blocking(move || descent_automation::uia::invoke(&name)).await {
            Ok(Ok(msg)) => ok(msg, true),
            Ok(Err(e)) => err(e.to_string()),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct UiSetValueTool;
#[async_trait::async_trait]
impl Tool for UiSetValueTool {
    fn name(&self) -> &'static str {
        "ui_set_text"
    }
    fn description(&self) -> &'static str {
        "Set the text of an accessible text field by name fragment in the active window (verified by read-back where the app allows). args: {name: string, value: string}"
    }
    fn capability(&self) -> Capability {
        Capability::Keyboard
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
        let (Some(name), Some(value)) = (arg_str(args, "name"), arg_str(args, "value")) else {
            return err("Provide 'name' and 'value'.");
        };
        match tokio::task::spawn_blocking(move || descent_automation::uia::set_value(&name, &value))
            .await
        {
            Ok(Ok(msg)) => ok(msg, true),
            Ok(Err(e)) => err(e.to_string()),
            Err(e) => err(e.to_string()),
        }
    }
}

pub struct OcrScreenTool(pub Arc<Ctx>);
#[async_trait::async_trait]
impl Tool for OcrScreenTool {
    fn name(&self) -> &'static str {
        "ocr_screen"
    }
    fn description(&self) -> &'static str {
        "Extract visible text and coordinates from the screen using on-device Windows OCR. args: {}"
    }
    fn capability(&self) -> Capability {
        Capability::ReadUi
    }
    async fn execute(&self, _args: &serde_json::Value) -> ToolOutcome {
        let automation = self.0.automation.clone();
        match tokio::task::spawn_blocking(move || {
            let svc = descent_vision::VisionService::new(&*automation);
            let now = chrono::Utc::now().timestamp();
            let consent = ConsentGrant {
                approved_at_unix: now,
                scope: descent_vision::ConsentScope::TaskSession,
            };
            svc.ocr_primary(&consent, now)
        })
        .await
        {
            Ok(Ok(regions)) => {
                let lines: Vec<String> = regions
                    .iter()
                    .map(|r| format!("[{},{} {}x{}] {}", r.x, r.y, r.width, r.height, r.text))
                    .collect();
                ok(lines.join("\n"), true)
            }
            Ok(Err(e)) => err(e.to_string()),
            Err(e) => err(e.to_string()),
        }
    }
}

pub fn build_registry(ctx: Arc<Ctx>) -> descent_agent::ToolRegistry {
    let mut r = descent_agent::ToolRegistry::default();
    r.register(Arc::new(OpenApplicationTool(ctx.clone())));
    r.register(Arc::new(ListWindowsTool(ctx.clone())));
    r.register(Arc::new(FocusWindowTool(ctx.clone())));
    r.register(Arc::new(TypeTextTool(ctx.clone())));
    r.register(Arc::new(PressKeysTool(ctx.clone())));
    r.register(Arc::new(ClickAtTool(ctx.clone())));
    r.register(Arc::new(ScrollTool(ctx.clone())));
    r.register(Arc::new(CaptureScreenTool(ctx.clone())));
    r.register(Arc::new(OpenUrlTool));
    r.register(Arc::new(PrepareMessageTool(ctx.clone())));
    r.register(Arc::new(SendPreparedMessageTool(ctx.clone())));
    r.register(Arc::new(ListFilesTool));
    r.register(Arc::new(ClickElementTool));
    r.register(Arc::new(FocusElementTool));
    r.register(Arc::new(WindowStateTool(ctx.clone())));
    r.register(Arc::new(DoubleClickTool(ctx.clone())));
    r.register(Arc::new(InspectUiTool));
    r.register(Arc::new(UiInvokeTool));
    r.register(Arc::new(UiSetValueTool));
    r.register(Arc::new(OcrScreenTool(ctx)));
    r
}
