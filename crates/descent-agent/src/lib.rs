//! Agent execution loop:
//! instruction → plan → permission check → (approval) → execute → observe →
//! verify → continue/recover → report. Nothing executes without the
//! permission engine, and consequential steps always wait for a human.

use descent_ai::{AiClient, ProviderSettings};
use descent_permissions::{Capability, Decision, EmergencyStop, Policy};
use descent_storage::{AgentTaskRecord, Store, ToolExecutionRecord};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use thiserror::Error;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("Planning failed: {0}")]
    Planning(String),
    #[error("Task was cancelled.")]
    Cancelled,
    #[error("Storage error: {0}")]
    Storage(String),
    #[error("AI error: {0}")]
    Ai(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Created,
    Planning,
    Running,
    AwaitingApproval,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Created => "created",
            TaskStatus::Planning => "planning",
            TaskStatus::Running => "running",
            TaskStatus::AwaitingApproval => "awaiting_approval",
            TaskStatus::Paused => "paused",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }
    /// Validated lifecycle transitions; illegal jumps are rejected, never faked.
    pub fn can_transition_to(&self, next: TaskStatus) -> bool {
        use TaskStatus::*;
        if self.is_terminal() {
            return false;
        }
        matches!(
            (self, next),
            (Created, Planning)
                | (Planning, Running)
                | (Planning, Failed)
                | (Running, AwaitingApproval)
                | (AwaitingApproval, Running)
                | (AwaitingApproval, Cancelled)
                | (Running, Paused)
                | (Paused, Running)
                | (Running, Completed)
                | (Running, Failed)
                | (Running, Cancelled)
                | (Paused, Cancelled)
                | (AwaitingApproval, Failed)
                | (Planning, Cancelled)
                | (Created, Cancelled)
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub tool: String,
    #[serde(default)]
    pub args: serde_json::Value,
    #[serde(default)]
    pub purpose: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub instruction: String,
    pub status: TaskStatus,
    pub plan: Vec<PlanStep>,
    pub current_step: usize,
    pub error: Option<String>,
    pub result: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl Task {
    pub fn new(instruction: &str) -> Task {
        let now = chrono::Utc::now();
        Task {
            id: Uuid::new_v4().to_string(),
            instruction: instruction.to_string(),
            status: TaskStatus::Created,
            plan: Vec::new(),
            current_step: 0,
            error: None,
            result: None,
            created_at: now,
            updated_at: now,
        }
    }
    pub fn transition(&mut self, next: TaskStatus) -> Result<(), AgentError> {
        if !self.status.can_transition_to(next) {
            return Err(AgentError::Planning(format!(
                "Illegal task transition {:?} → {:?}",
                self.status, next
            )));
        }
        self.status = next;
        self.updated_at = chrono::Utc::now();
        Ok(())
    }
    pub fn to_record(&self) -> AgentTaskRecord {
        AgentTaskRecord {
            id: self.id.clone(),
            instruction: self.instruction.clone(),
            status: self.status.as_str().to_string(),
            plan_json: serde_json::to_string(&self.plan).unwrap_or_else(|_| "[]".into()),
            current_step: self.current_step as i64,
            error: self.error.clone(),
            result: self.result.clone(),
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolOutcome {
    pub success: bool,
    pub detail: String,
    /// True only when the tool actually observed the expected end state.
    pub verified: bool,
}

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn capability(&self) -> Capability;
    fn retry_safe(&self) -> bool {
        false
    }
    async fn execute(&self, args: &serde_json::Value) -> ToolOutcome;
}

#[derive(Default)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn Tool>>,
}
impl ToolRegistry {
    pub fn register(&mut self, tool: Arc<dyn Tool>) {
        self.tools.insert(tool.name().to_string(), tool);
    }
    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }
    pub fn catalog(&self) -> Vec<(&'static str, &'static str, Capability)> {
        self.tools
            .values()
            .map(|t| (t.name(), t.description(), t.capability()))
            .collect()
    }
    pub fn names(&self) -> Vec<String> {
        self.tools.keys().cloned().collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    TaskUpdated {
        task: Task,
    },
    StepStarted {
        task_id: String,
        step: usize,
        tool: String,
        purpose: String,
    },
    ApprovalNeeded {
        task_id: String,
        step: usize,
        tool: String,
        reason: String,
        args: serde_json::Value,
    },
    StepFinished {
        task_id: String,
        step: usize,
        tool: String,
        success: bool,
        verified: bool,
        detail: String,
    },
    Spoken {
        text: String,
    },
}

/// Implemented by the desktop layer: shows an approval card and resolves
/// with the user's decision.
#[async_trait::async_trait]
pub trait Approver: Send + Sync {
    async fn request_approval(
        &self,
        task: &Task,
        step: usize,
        reason: &str,
        args: &serde_json::Value,
    ) -> bool;
}

/// Deterministic planner for simple, unambiguous intents (also the offline
/// fallback). It never invents actions it cannot name.
pub fn heuristic_plan(instruction: &str) -> Option<Vec<PlanStep>> {
    let lower = instruction.to_lowercase();

    // Screen questions route straight to the vision/OCR pipeline.
    if lower.contains("what is on my screen")
        || lower.contains("what's on my screen")
        || lower.contains("whats on my screen")
        || lower.contains("describe my screen")
        || lower.contains("look at my screen")
        || lower.contains("see my screen")
    {
        return Some(vec![PlanStep {
            tool: "see_screen".into(),
            args: serde_json::json!({ "question": instruction }),
            purpose: "Look at the screen and answer".into(),
        }]);
    }

    // "open X and write/type Y"
    for sep in [" and write ", " and type "] {
        if let Some(idx) = lower.find(sep) {
            if let Some(steps) = open_steps(&lower[..idx]) {
                let text = instruction[idx + sep.len()..]
                    .trim()
                    .trim_matches('"')
                    .to_string();
                if !text.is_empty() {
                    let mut plan = steps;
                    plan.push(PlanStep {
                        tool: "type_text".into(),
                        args: serde_json::json!({ "text": text }),
                        purpose: "Type the requested text".into(),
                    });
                    return Some(plan);
                }
            }
        }
    }

    // "open X and search for Y"
    if let Some(idx) = lower.find(" and search for ") {
        if let Some(steps) = open_steps(&lower[..idx]) {
            let query = instruction[idx + " and search for ".len()..]
                .trim()
                .trim_end_matches('.')
                .to_string();
            if !query.is_empty() {
                let mut plan = steps;
                plan.push(PlanStep {
                    tool: "press_keys".into(),
                    args: serde_json::json!({ "keys": ["ctrl", "l"] }),
                    purpose: "Focus the address/search field".into(),
                });
                plan.push(PlanStep {
                    tool: "type_text".into(),
                    args: serde_json::json!({ "text": query }),
                    purpose: "Enter the search query".into(),
                });
                plan.push(PlanStep {
                    tool: "press_keys".into(),
                    args: serde_json::json!({ "keys": ["enter"] }),
                    purpose: "Submit the search".into(),
                });
                return Some(plan);
            }
        }
    }

    // "open X and message Name <text>"
    if let Some(idx) = lower.find(" and message ") {
        if let Some(steps) = open_steps(&lower[..idx]) {
            let rest = instruction[idx + " and message ".len()..].trim();
            let mut parts = rest.splitn(2, ' ');
            if let (Some(name), Some(text)) = (parts.next(), parts.next()) {
                let text = text.trim().trim_matches('"').trim_end_matches('.');
                if !name.is_empty() && !text.is_empty() {
                    let mut plan = steps;
                    plan.push(PlanStep {
                        tool: "prepare_message".into(),
                        args: serde_json::json!({ "recipient": name, "text": text }),
                        purpose: format!("Find {name}'s conversation and prepare the message"),
                    });
                    plan.push(PlanStep {
                        tool: "send_prepared_message".into(),
                        args: serde_json::json!({ "recipient": name, "text": text }),
                        purpose: format!("Send the approved message to {name}"),
                    });
                    return Some(plan);
                }
            }
        }
    }

    open_steps(&lower)
}

fn open_steps(text: &str) -> Option<Vec<PlanStep>> {
    for prefix in ["open ", "launch ", "start "] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let app = rest.trim().trim_end_matches('.').to_string();
            if !app.is_empty() && app.len() < 60 {
                return Some(vec![PlanStep {
                    tool: "open_application".into(),
                    args: serde_json::json!({ "app": app }),
                    purpose: format!("Open {app}"),
                }]);
            }
        }
    }
    None
}

/// Ask the configured model for a strict-JSON plan over the registered tools.
pub struct AiPlanner {
    ai: AiClient,
}

impl Default for AiPlanner {
    fn default() -> Self {
        AiPlanner {
            ai: AiClient::new(),
        }
    }
}

impl AiPlanner {
    pub async fn plan(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        username: &str,
        instruction: &str,
        registry: &ToolRegistry,
    ) -> Result<Vec<PlanStep>, AgentError> {
        let catalog: Vec<String> = registry
            .catalog()
            .iter()
            .map(|(n, d, _)| format!("- {n}: {d}"))
            .collect();
        let system = format!(
            "You are Descent's task planner for the user's own Windows PC. The user's preferred name is {username}. \
             Reply with ONLY a JSON array of steps, each {{\"tool\": string, \"args\": object, \"purpose\": string}}. \
             Use only these tools:\n{}\n\
             Never plan shell commands, code execution, purchases, or sending messages without a prepare step. \
             If the instruction cannot be done with these tools, reply with [].",
            catalog.join("\n")
        );
        let reply = self
            .ai
            .chat(
                settings,
                api_key,
                &system,
                &[descent_ai::ChatMessage {
                    role: "user".into(),
                    content: instruction.to_string(),
                }],
            )
            .await
            .map_err(|e| AgentError::Ai(e.to_string()))?;
        parse_plan(&reply, registry)
    }
}

pub fn parse_plan(reply: &str, registry: &ToolRegistry) -> Result<Vec<PlanStep>, AgentError> {
    let trimmed = reply
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let steps: Vec<PlanStep> = serde_json::from_str(trimmed).map_err(|e| {
        AgentError::Planning(format!("Model did not return a valid JSON plan: {e}"))
    })?;
    if steps.len() > 25 {
        return Err(AgentError::Planning(
            "Plan exceeds the 25-step safety limit.".into(),
        ));
    }
    for step in &steps {
        if registry.get(&step.tool).is_none() {
            return Err(AgentError::Planning(format!(
                "Model proposed unknown tool '{}', which is not registered.",
                step.tool
            )));
        }
    }
    Ok(steps)
}

#[derive(Clone)]
pub struct RunControl {
    pub cancel: CancellationToken,
    pub paused: Arc<AtomicBool>,
}
impl Default for RunControl {
    fn default() -> Self {
        RunControl {
            cancel: CancellationToken::new(),
            paused: Arc::new(AtomicBool::new(false)),
        }
    }
}

pub struct Executor {
    pub policy: Policy,
    pub emergency: EmergencyStop,
}

impl Executor {
    #[allow(clippy::too_many_arguments)]
    pub async fn run<F>(
        &self,
        store: &Store,
        registry: &ToolRegistry,
        approver: &dyn Approver,
        control: &RunControl,
        task: &mut Task,
        plan: Vec<PlanStep>,
        mut on_event: F,
    ) -> Result<(), AgentError>
    where
        F: FnMut(AgentEvent) + Send,
    {
        task.plan = plan;
        task.transition(TaskStatus::Planning).or_else(|_| {
            // Already planning (created by caller) — accept current state.
            if task.status == TaskStatus::Planning {
                Ok(())
            } else {
                Err(AgentError::Planning("bad state".into()))
            }
        })?;
        persist(store, task)?;
        on_event(AgentEvent::TaskUpdated { task: task.clone() });
        task.transition(TaskStatus::Running)?;
        persist(store, task)?;

        let mut last_signature: Option<String> = None;
        for idx in 0..task.plan.len() {
            let step = task.plan[idx].clone();
            task.current_step = idx;
            // Pause / cancellation are checked before every step.
            loop {
                if control.cancel.is_cancelled() || self.emergency.is_stopped() {
                    task.status = TaskStatus::Cancelled;
                    task.error = Some(if self.emergency.is_stopped() {
                        "Emergency stop activated.".into()
                    } else {
                        "Cancelled by user.".into()
                    });
                    persist(store, task)?;
                    on_event(AgentEvent::TaskUpdated { task: task.clone() });
                    return Ok(());
                }
                if control.paused.load(Ordering::SeqCst) {
                    if task.status != TaskStatus::Paused {
                        task.status = TaskStatus::Paused;
                        persist(store, task)?;
                        on_event(AgentEvent::TaskUpdated { task: task.clone() });
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                } else {
                    if task.status == TaskStatus::Paused {
                        task.status = TaskStatus::Running;
                        persist(store, task)?;
                        on_event(AgentEvent::TaskUpdated { task: task.clone() });
                    }
                    break;
                }
            }

            let tool = match registry.get(&step.tool) {
                Some(t) => t,
                None => {
                    task.status = TaskStatus::Failed;
                    task.error = Some(format!("Tool '{}' is not available.", step.tool));
                    persist(store, task)?;
                    on_event(AgentEvent::TaskUpdated { task: task.clone() });
                    return Ok(());
                }
            };

            let decision = self
                .policy
                .decide(tool.capability(), self.emergency.is_stopped());
            let decision_label = match &decision {
                Decision::Allow => "allow".to_string(),
                Decision::RequireApproval { reason } => {
                    task.status = TaskStatus::AwaitingApproval;
                    persist(store, task)?;
                    on_event(AgentEvent::ApprovalNeeded {
                        task_id: task.id.clone(),
                        step: idx,
                        tool: step.tool.clone(),
                        reason: reason.clone(),
                        args: step.args.clone(),
                    });
                    on_event(AgentEvent::TaskUpdated { task: task.clone() });
                    let approved = tokio::select! {
                        a = approver.request_approval(task, idx, reason, &step.args) => a,
                        _ = control.cancel.cancelled() => false,
                    };
                    task.status = TaskStatus::Running;
                    persist(store, task)?;
                    if !approved {
                        record(
                            store,
                            task,
                            &step,
                            tool.capability(),
                            "denied",
                            false,
                            "User denied approval.",
                        );
                        on_event(AgentEvent::StepFinished {
                            task_id: task.id.clone(),
                            step: idx,
                            tool: step.tool.clone(),
                            success: false,
                            verified: false,
                            detail: "Skipped: user denied approval.".into(),
                        });
                        task.status = TaskStatus::Failed;
                        task.error = Some(format!(
                            "Step {} ({}) was not approved, so the task stopped.",
                            idx + 1,
                            step.tool
                        ));
                        persist(store, task)?;
                        on_event(AgentEvent::TaskUpdated { task: task.clone() });
                        return Ok(());
                    }
                    "approved".to_string()
                }
                Decision::Deny { reason } => {
                    record(store, task, &step, tool.capability(), "deny", false, reason);
                    task.status = TaskStatus::Failed;
                    task.error = Some(reason.clone());
                    persist(store, task)?;
                    on_event(AgentEvent::TaskUpdated { task: task.clone() });
                    return Ok(());
                }
            };

            let _ = store.save_task_step(
                &task.id,
                idx as i64,
                &step.tool,
                &step.args.to_string(),
                "running",
                None,
            );
            on_event(AgentEvent::StepStarted {
                task_id: task.id.clone(),
                step: idx,
                tool: step.tool.clone(),
                purpose: step.purpose.clone(),
            });

            // Skip an exact duplicate of the immediately previous successful
            // step: repeating it would double-apply the action.
            let signature = format!("{}:{}", step.tool, step.args);
            if last_signature.as_deref() == Some(signature.as_str()) {
                let _ = store.save_task_step(
                    &task.id,
                    idx as i64,
                    &step.tool,
                    &step.args.to_string(),
                    "skipped_duplicate",
                    Some("Identical to the previous successful step; not repeated."),
                );
                on_event(AgentEvent::StepFinished {
                    task_id: task.id.clone(),
                    step: idx,
                    tool: step.tool.clone(),
                    success: true,
                    verified: true,
                    detail: "Skipped: identical to the previous successful step.".into(),
                });
                continue;
            }

            let mut outcome = match tokio::time::timeout(
                std::time::Duration::from_secs(90),
                tool.execute(&step.args),
            )
            .await
            {
                Ok(o) => o,
                Err(_) => ToolOutcome {
                    success: false,
                    detail: "Step timed out after 90 seconds and was stopped.".into(),
                    verified: false,
                },
            };
            if outcome.success {
                last_signature = Some(signature);
            }
            if !outcome.success && tool.retry_safe() {
                // One retry for tools declared idempotent/safe.
                outcome = tool.execute(&step.args).await;
            }
            record(
                store,
                task,
                &step,
                tool.capability(),
                &decision_label,
                outcome.success,
                &outcome.detail,
            );
            let _ = store.save_task_step(
                &task.id,
                idx as i64,
                &step.tool,
                &step.args.to_string(),
                if outcome.success {
                    "completed"
                } else {
                    "failed"
                },
                Some(&outcome.detail),
            );
            on_event(AgentEvent::StepFinished {
                task_id: task.id.clone(),
                step: idx,
                tool: step.tool.clone(),
                success: outcome.success,
                verified: outcome.verified,
                detail: outcome.detail.clone(),
            });

            if !outcome.success {
                task.status = TaskStatus::Failed;
                task.error = Some(format!(
                    "Step {} ({}) failed: {}",
                    idx + 1,
                    step.tool,
                    outcome.detail
                ));
                persist(store, task)?;
                on_event(AgentEvent::TaskUpdated { task: task.clone() });
                return Ok(());
            }
        }

        task.status = TaskStatus::Completed;
        task.result = Some(format!(
            "Completed {} step(s). Only steps reported as verified were actually confirmed on the machine.",
            task.plan.len()
        ));
        persist(store, task)?;
        on_event(AgentEvent::TaskUpdated { task: task.clone() });
        Ok(())
    }
}

fn persist(store: &Store, task: &Task) -> Result<(), AgentError> {
    store
        .save_agent_task(&task.to_record())
        .map_err(|e| AgentError::Storage(e.to_string()))
}

fn record(
    store: &Store,
    task: &Task,
    step: &PlanStep,
    capability: Capability,
    decision: &str,
    success: bool,
    detail: &str,
) {
    let _ = store.record_tool_execution(&ToolExecutionRecord {
        id: Uuid::new_v4().to_string(),
        task_id: Some(task.id.clone()),
        tool: step.tool.clone(),
        capability: serde_json::to_string(&capability)
            .unwrap_or_default()
            .trim_matches('"')
            .to_string(),
        decision: decision.to_string(),
        success,
        detail: detail.to_string(),
        created_at: chrono::Utc::now(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use descent_permissions::CategoryMode;

    struct EchoTool;
    #[async_trait::async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn description(&self) -> &'static str {
            "echo args"
        }
        fn capability(&self) -> Capability {
            Capability::ReadUi
        }
        async fn execute(&self, args: &serde_json::Value) -> ToolOutcome {
            ToolOutcome {
                success: true,
                detail: format!("echo {args}"),
                verified: true,
            }
        }
    }
    struct SendTool;
    #[async_trait::async_trait]
    impl Tool for SendTool {
        fn name(&self) -> &'static str {
            "send_message"
        }
        fn description(&self) -> &'static str {
            "send a prepared message"
        }
        fn capability(&self) -> Capability {
            Capability::SendMessage
        }
        async fn execute(&self, _args: &serde_json::Value) -> ToolOutcome {
            ToolOutcome {
                success: true,
                detail: "sent".into(),
                verified: true,
            }
        }
    }
    struct Approve(bool);
    #[async_trait::async_trait]
    impl Approver for Approve {
        async fn request_approval(
            &self,
            _t: &Task,
            _s: usize,
            _r: &str,
            _a: &serde_json::Value,
        ) -> bool {
            self.0
        }
    }

    fn registry() -> ToolRegistry {
        let mut r = ToolRegistry::default();
        r.register(Arc::new(EchoTool));
        r.register(Arc::new(SendTool));
        r
    }

    #[test]
    fn lifecycle_transitions_are_validated() {
        let mut t = Task::new("x");
        assert!(t.transition(TaskStatus::Planning).is_ok());
        assert!(t.transition(TaskStatus::Completed).is_err());
    }

    #[test]
    fn heuristic_multi_step_plans() {
        let p = heuristic_plan("Open Notepad and write Hello World").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[1].tool, "type_text");
        assert_eq!(p[1].args["text"], "Hello World");

        let p = heuristic_plan("open chrome and search for Rust programming").unwrap();
        assert_eq!(p.len(), 4);
        assert_eq!(p[3].tool, "press_keys");

        let p = heuristic_plan("Open Discord and message Ray Hi").unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[1].tool, "prepare_message");
        assert_eq!(p[2].tool, "send_prepared_message");
        assert_eq!(p[2].args["recipient"], "Ray");

        let p = heuristic_plan("What is on my screen?").unwrap();
        assert_eq!(p[0].tool, "see_screen");
    }

    #[test]
    fn heuristic_open_plan() {
        let plan = heuristic_plan("open notepad").unwrap();
        assert_eq!(plan[0].tool, "open_application");
        assert!(heuristic_plan("write an essay about ducks").is_none());
    }

    #[test]
    fn parse_plan_rejects_unknown_tools() {
        let r = registry();
        assert!(parse_plan(r#"[{"tool":"nuke","args":{}}]"#, &r).is_err());
        assert_eq!(
            parse_plan(r#"[{"tool":"echo","args":{}}]"#, &r)
                .unwrap()
                .len(),
            1
        );
        assert!(parse_plan("not json", &r).is_err());
    }

    #[tokio::test]
    async fn executor_runs_and_persists() {
        let store = Store::open_in_memory().unwrap();
        let mut task = Task::new("say hi");
        let exec = Executor {
            policy: Policy::default(),
            emergency: EmergencyStop::default(),
        };
        exec.run(
            &store,
            &registry(),
            &Approve(true),
            &RunControl::default(),
            &mut task,
            vec![PlanStep {
                tool: "echo".into(),
                args: serde_json::json!({}),
                purpose: "echo".into(),
            }],
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(task.status, TaskStatus::Completed);
        assert_eq!(store.list_agent_tasks(10).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn consequential_step_denied_by_user_stops_task() {
        let store = Store::open_in_memory().unwrap();
        let mut task = Task::new("send hi");
        let exec = Executor {
            policy: Policy::default(),
            emergency: EmergencyStop::default(),
        };
        exec.run(
            &store,
            &registry(),
            &Approve(false),
            &RunControl::default(),
            &mut task,
            vec![PlanStep {
                tool: "send_message".into(),
                args: serde_json::json!({}),
                purpose: "send".into(),
            }],
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
        assert!(task.error.unwrap().contains("not approved"));
    }

    #[tokio::test]
    async fn cancellation_is_honoured() {
        let store = Store::open_in_memory().unwrap();
        let mut task = Task::new("x");
        let control = RunControl::default();
        control.cancel.cancel();
        let exec = Executor {
            policy: Policy::default(),
            emergency: EmergencyStop::default(),
        };
        exec.run(
            &store,
            &registry(),
            &Approve(true),
            &control,
            &mut task,
            vec![PlanStep {
                tool: "echo".into(),
                args: serde_json::json!({}),
                purpose: "e".into(),
            }],
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(task.status, TaskStatus::Cancelled);
    }

    #[tokio::test]
    async fn category_deny_blocks_tool() {
        let mut policy = Policy::default();
        policy.set_mode(descent_permissions::Category::Basic, CategoryMode::Deny);
        let store = Store::open_in_memory().unwrap();
        let mut task = Task::new("x");
        let exec = Executor {
            policy,
            emergency: EmergencyStop::default(),
        };
        exec.run(
            &store,
            &registry(),
            &Approve(true),
            &RunControl::default(),
            &mut task,
            vec![PlanStep {
                tool: "echo".into(),
                args: serde_json::json!({}),
                purpose: "e".into(),
            }],
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
    }
}
