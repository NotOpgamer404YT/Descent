//! Permission engine. No AI-generated instruction can bypass this crate:
//! the agent executor must ask `Policy::decide` before every tool call.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Read visible UI, authorized screenshots, open apps.
    Basic,
    /// Mouse/keyboard, browser navigation, file operations.
    Standard,
    /// Terminal, system settings, installs, elevated operations.
    Advanced,
}

/// A concrete capability a tool needs. Consequential actions are distinct so
/// they can never ride along on a generic "standard" grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ReadUi,
    CaptureScreen,
    OpenApplication,
    Mouse,
    Keyboard,
    BrowserNavigation,
    FileRead,
    FileWrite,
    SendMessage,
    PublishPost,
    SendEmail,
    DeleteFile,
    Terminal,
    SystemSettings,
    InstallSoftware,
    Purchase,
    SubmitForm,
    Financial,
}

impl Capability {
    pub fn category(&self) -> Category {
        use Capability::*;
        match self {
            ReadUi | CaptureScreen | OpenApplication => Category::Basic,
            Mouse | Keyboard | BrowserNavigation | FileRead | FileWrite => Category::Standard,
            SendMessage | PublishPost | SendEmail | DeleteFile | Terminal | SystemSettings
            | InstallSoftware | Purchase | SubmitForm | Financial => Category::Advanced,
        }
    }
    /// Actions that ALWAYS need explicit human approval, whatever the policy.
    pub fn is_consequential(&self) -> bool {
        use Capability::*;
        matches!(
            self,
            SendMessage
                | PublishPost
                | SendEmail
                | DeleteFile
                | InstallSoftware
                | Purchase
                | SubmitForm
                | Financial
        )
    }
    pub fn describe(&self) -> &'static str {
        use Capability::*;
        match self {
            ReadUi => "read visible UI information",
            CaptureScreen => "capture a screenshot",
            OpenApplication => "open an application",
            Mouse => "move/click the mouse",
            Keyboard => "type or press keys",
            BrowserNavigation => "navigate the browser",
            FileRead => "read files",
            FileWrite => "write files",
            SendMessage => "send a message",
            PublishPost => "publish a post",
            SendEmail => "send an email",
            DeleteFile => "delete files",
            Terminal => "use the terminal",
            SystemSettings => "change system settings",
            InstallSoftware => "install software",
            Purchase => "make a purchase",
            SubmitForm => "submit a form",
            Financial => "perform a financial operation",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CategoryMode {
    /// Allowed without asking (still blocked for consequential actions).
    Allow,
    /// Ask the user every time.
    Ask,
    /// Never allowed.
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    RequireApproval { reason: String },
    Deny { reason: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Policy {
    pub modes: HashMap<Category, CategoryMode>,
}

impl Default for Policy {
    fn default() -> Self {
        let mut modes = HashMap::new();
        modes.insert(Category::Basic, CategoryMode::Allow);
        modes.insert(Category::Standard, CategoryMode::Ask);
        modes.insert(Category::Advanced, CategoryMode::Ask);
        Policy { modes }
    }
}

impl Policy {
    pub fn decide(&self, cap: Capability, emergency_stopped: bool) -> Decision {
        if emergency_stopped {
            return Decision::Deny {
                reason: "Emergency stop is active. Resume it from the Computer page to continue."
                    .into(),
            };
        }
        // Hard rule: consequential actions always require a human, and an
        // explicit Deny can never be overridden by the model.
        if cap.is_consequential() {
            if self.mode_of(cap.category()) == CategoryMode::Deny {
                return Decision::Deny {
                    reason: format!("{} is disabled in Settings → Permissions.", cap.describe()),
                };
            }
            return Decision::RequireApproval {
                reason: format!("Approval required before Descent can {}.", cap.describe()),
            };
        }
        match self.mode_of(cap.category()) {
            CategoryMode::Allow => Decision::Allow,
            CategoryMode::Ask => Decision::RequireApproval {
                reason: format!("Approval required before Descent can {}.", cap.describe()),
            },
            CategoryMode::Deny => Decision::Deny {
                reason: format!("{} is disabled in Settings → Permissions.", cap.describe()),
            },
        }
    }
    pub fn mode_of(&self, cat: Category) -> CategoryMode {
        self.modes.get(&cat).copied().unwrap_or(CategoryMode::Ask)
    }
    pub fn set_mode(&mut self, cat: Category, mode: CategoryMode) {
        self.modes.insert(cat, mode);
    }
}

/// Global, cheap-to-check emergency stop shared across tasks.
#[derive(Debug, Clone, Default)]
pub struct EmergencyStop(Arc<AtomicBool>);
impl EmergencyStop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn reset(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basic_allowed_standard_asks_by_default() {
        let p = Policy::default();
        assert_eq!(p.decide(Capability::ReadUi, false), Decision::Allow);
        assert!(matches!(
            p.decide(Capability::Mouse, false),
            Decision::RequireApproval { .. }
        ));
    }
    #[test]
    fn consequential_always_requires_approval_even_if_category_allowed() {
        let mut p = Policy::default();
        p.set_mode(Category::Advanced, CategoryMode::Allow);
        assert!(matches!(
            p.decide(Capability::SendMessage, false),
            Decision::RequireApproval { .. }
        ));
        assert!(matches!(
            p.decide(Capability::DeleteFile, false),
            Decision::RequireApproval { .. }
        ));
    }
    #[test]
    fn deny_and_emergency_stop_cannot_be_bypassed() {
        let mut p = Policy::default();
        p.set_mode(Category::Basic, CategoryMode::Deny);
        assert!(matches!(
            p.decide(Capability::OpenApplication, false),
            Decision::Deny { .. }
        ));
        assert!(matches!(
            Policy::default().decide(Capability::ReadUi, true),
            Decision::Deny { .. }
        ));
    }
}
