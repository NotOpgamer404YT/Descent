//! Windows UI Automation (accessibility tree) — Windows-only real
//! implementation. When an app exposes no accessibility information, the
//! functions here fail honestly so callers can fall back to vision.

use crate::AutomationError;
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, AutomationError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiElementInfo {
    pub name: String,
    pub control_type: String,
    pub class_name: String,
    pub automation_id: String,
    pub enabled: bool,
    pub offscreen: bool,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub depth: usize,
    pub patterns: Vec<String>,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use uiautomation::core::{UIAutomation, UIElement};
    use uiautomation::patterns::{
        UIInvokePattern, UISelectionItemPattern, UITogglePattern, UIValuePattern,
    };
    use uiautomation::UITreeWalker;

    fn automation() -> Result<UIAutomation> {
        UIAutomation::new()
            .map_err(|e| AutomationError::Platform(format!("UI Automation unavailable: {e}")))
    }

    fn top_of_focused(automation: &UIAutomation, walker: &UITreeWalker) -> Result<UIElement> {
        let focused = automation
            .get_focused_element()
            .map_err(|e| AutomationError::Platform(format!("no focused element: {e}")))?;
        let mut current = focused;
        loop {
            match walker.get_parent(&current) {
                Ok(parent) => current = parent,
                Err(_) => return Ok(current),
            }
        }
    }

    fn describe(el: &UIElement, depth: usize) -> UiElementInfo {
        let rect = el.get_bounding_rectangle().ok();
        let mut patterns = Vec::new();
        if el.get_pattern::<UIInvokePattern>().is_ok() {
            patterns.push("invoke".to_string());
        }
        if el.get_pattern::<UIValuePattern>().is_ok() {
            patterns.push("value".to_string());
        }
        if el.get_pattern::<UITogglePattern>().is_ok() {
            patterns.push("toggle".to_string());
        }
        if el.get_pattern::<UISelectionItemPattern>().is_ok() {
            patterns.push("selection_item".to_string());
        }
        let control_type = el
            .get_localized_control_type()
            .unwrap_or_else(|_| format!("{:?}", el.get_control_type()));
        UiElementInfo {
            name: el.get_name().unwrap_or_default(),
            control_type,
            class_name: el.get_classname().unwrap_or_default(),
            automation_id: el.get_automation_id().unwrap_or_default(),
            enabled: el.is_enabled().unwrap_or(false),
            offscreen: el.is_offscreen().unwrap_or(true),
            x: rect.map(|r| r.get_left()).unwrap_or(0),
            y: rect.map(|r| r.get_top()).unwrap_or(0),
            width: rect.map(|r| r.get_width()).unwrap_or(0),
            height: rect.map(|r| r.get_height()).unwrap_or(0),
            depth,
            patterns,
        }
    }

    fn walk(
        walker: &UITreeWalker,
        el: &UIElement,
        depth: usize,
        max_depth: usize,
        out: &mut Vec<UiElementInfo>,
        limit: usize,
    ) {
        if out.len() >= limit {
            return;
        }
        out.push(describe(el, depth));
        if depth >= max_depth {
            return;
        }
        if let Ok(child) = walker.get_first_child(el) {
            walk(walker, &child, depth + 1, max_depth, out, limit);
            let mut next = child;
            while let Ok(sibling) = walker.get_next_sibling(&next) {
                walk(walker, &sibling, depth + 1, max_depth, out, limit);
                if out.len() >= limit {
                    return;
                }
                next = sibling;
            }
        }
    }

    fn collect(
        max_depth: usize,
        limit: usize,
    ) -> Result<(UIAutomation, UITreeWalker, Vec<UiElementInfo>)> {
        let automation = automation()?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| AutomationError::Platform(e.to_string()))?;
        let root = top_of_focused(&automation, &walker)?;
        let mut out = Vec::new();
        walk(&walker, &root, 0, max_depth, &mut out, limit);
        Ok((automation, walker, out))
    }

    fn find(
        walker: &UITreeWalker,
        el: &UIElement,
        depth: usize,
        max_depth: usize,
        needle: &str,
    ) -> Option<UIElement> {
        if el
            .get_name()
            .map(|n| n.to_lowercase().contains(needle))
            .unwrap_or(false)
        {
            return Some(el.clone());
        }
        if depth >= max_depth {
            return None;
        }
        if let Ok(child) = walker.get_first_child(el) {
            if let Some(found) = find(walker, &child, depth + 1, max_depth, needle) {
                return Some(found);
            }
            let mut next = child;
            while let Ok(sibling) = walker.get_next_sibling(&next) {
                if let Some(found) = find(walker, &sibling, depth + 1, max_depth, needle) {
                    return Some(found);
                }
                next = sibling;
            }
        }
        None
    }

    fn find_in_focused_window(name_fragment: &str) -> Result<UIElement> {
        let automation = automation()?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| AutomationError::Platform(e.to_string()))?;
        let root = top_of_focused(&automation, &walker)?;
        let needle = name_fragment.to_lowercase();
        find(&walker, &root, 0, 12, &needle).ok_or_else(|| {
            AutomationError::Platform(format!(
                "No accessible element named like '{name_fragment}' in the active window. The app may not expose accessibility info — use the screen/vision fallback."
            ))
        })
    }

    pub fn inspect_active_window(max_depth: usize, limit: usize) -> Result<Vec<UiElementInfo>> {
        Ok(collect(max_depth.min(12), limit.min(500))?.2)
    }

    pub fn invoke(name_fragment: &str) -> Result<String> {
        let el = find_in_focused_window(name_fragment)?;
        let name = el.get_name().unwrap_or_default();
        if let Ok(p) = el.get_pattern::<UIInvokePattern>() {
            p.invoke()
                .map_err(|e| AutomationError::Platform(e.to_string()))?;
            return Ok(format!("Invoked '{name}' via UI Automation."));
        }
        if let Ok(p) = el.get_pattern::<UITogglePattern>() {
            p.toggle()
                .map_err(|e| AutomationError::Platform(e.to_string()))?;
            return Ok(format!("Toggled '{name}' via UI Automation."));
        }
        if let Ok(p) = el.get_pattern::<UISelectionItemPattern>() {
            p.select()
                .map_err(|e| AutomationError::Platform(e.to_string()))?;
            return Ok(format!("Selected '{name}' via UI Automation."));
        }
        Err(AutomationError::Platform(format!(
            "'{name}' exposes no Invoke/Toggle/Selection pattern. Use the coordinate/vision click fallback."
        )))
    }

    pub fn set_value(name_fragment: &str, value: &str) -> Result<String> {
        let el = find_in_focused_window(name_fragment)?;
        let name = el.get_name().unwrap_or_default();
        let pattern = el.get_pattern::<UIValuePattern>().map_err(|_| {
            AutomationError::Platform(format!(
                "'{name}' does not expose a Value pattern. Focus it and use type_text instead."
            ))
        })?;
        pattern
            .set_value(value)
            .map_err(|e| AutomationError::Platform(e.to_string()))?;
        // Read back where the app allows it — actual verification, not hope.
        match pattern.get_value() {
            Ok(read_back) if read_back == value => {
                Ok(format!("Set '{name}' and verified the value read back matches."))
            }
            Ok(read_back) => Ok(format!(
                "Set '{name}'; the app reports its value as '{read_back}' (it may have reformatted the input)."
            )),
            Err(_) => Ok(format!(
                "Set '{name}' via UI Automation; the app does not allow reading the value back."
            )),
        }
    }

    pub fn read_value(name_fragment: &str) -> Result<String> {
        let el = find_in_focused_window(name_fragment)?;
        let pattern = el
            .get_pattern::<UIValuePattern>()
            .map_err(|e| AutomationError::Platform(e.to_string()))?;
        pattern
            .get_value()
            .map_err(|e| AutomationError::Platform(e.to_string()))
    }

    pub fn focus_element(name_fragment: &str) -> Result<String> {
        let el = find_in_focused_window(name_fragment)?;
        let name = el.get_name().unwrap_or_default();
        if !el.try_focus() {
            return Err(AutomationError::Platform(format!(
                "Could not focus '{name}'."
            )));
        }
        Ok(format!("Focused '{name}' via UI Automation."))
    }

    pub fn type_into_element(name_fragment: &str, keys: &str) -> Result<String> {
        let el = find_in_focused_window(name_fragment)?;
        let name = el.get_name().unwrap_or_default();
        if !el.try_focus() {
            return Err(AutomationError::Platform(format!(
                "Could not focus '{name}'."
            )));
        }
        el.send_keys(keys, 30)
            .map_err(|e| AutomationError::Platform(e.to_string()))?;
        Ok(format!("Typed into '{name}' via UI Automation."))
    }
}

#[cfg(windows)]
pub use imp::{
    focus_element, inspect_active_window, invoke, read_value, set_value, type_into_element,
};

#[cfg(not(windows))]
pub fn inspect_active_window(_d: usize, _l: usize) -> Result<Vec<UiElementInfo>> {
    Err(AutomationError::Unsupported(
        "UI Automation requires Windows".into(),
    ))
}
#[cfg(not(windows))]
pub fn invoke(_n: &str) -> Result<String> {
    Err(AutomationError::Unsupported(
        "UI Automation requires Windows".into(),
    ))
}
#[cfg(not(windows))]
pub fn set_value(_n: &str, _v: &str) -> Result<String> {
    Err(AutomationError::Unsupported(
        "UI Automation requires Windows".into(),
    ))
}
#[cfg(not(windows))]
pub fn read_value(_n: &str) -> Result<String> {
    Err(AutomationError::Unsupported(
        "UI Automation requires Windows".into(),
    ))
}
#[cfg(not(windows))]
pub fn focus_element(_n: &str) -> Result<String> {
    Err(AutomationError::Unsupported(
        "UI Automation requires Windows".into(),
    ))
}
#[cfg(not(windows))]
pub fn type_into_element(_n: &str, _k: &str) -> Result<String> {
    Err(AutomationError::Unsupported(
        "UI Automation requires Windows".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn element_info_serializes() {
        let info = UiElementInfo {
            name: "Save".into(),
            control_type: "Button".into(),
            class_name: "Button".into(),
            automation_id: "saveBtn".into(),
            enabled: true,
            offscreen: false,
            x: 1,
            y: 2,
            width: 30,
            height: 10,
            depth: 2,
            patterns: vec!["invoke".into()],
        };
        let json = serde_json::to_string(&info).unwrap();
        assert!(json.contains("Save"));
    }
}
