//! Descent desktop backend. All secrets stay in this process: the frontend
//! can ask whether a key exists, but can never read one back.

use descent_ai::{AiClient, ChatMessage, ConnectionTestResult, ProviderSettings};
use descent_core::{
    validate_api_key, validate_endpoint, validate_username, ProfileContext, ProviderId,
};
use descent_storage::{
    ActivityEntry, Conversation, CredentialStore, KeyringCredentialStore, Message, ProviderConfig,
    Store,
};
mod agent_tools;

use descent_agent::{Approver, Executor, RunControl, Task as AgentTask};
use descent_automation::{ComputerControl, DesktopAutomation};
use descent_permissions::{Category, CategoryMode, EmergencyStop, Policy};
use descent_vision::{base64_encode, OcrEngine};
use descent_voice::{MicrophoneRecorder, NativeSpeaker, Speaker, VoiceController};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, State};

pub struct AppState {
    store: Mutex<Store>,
    creds: KeyringCredentialStore,
    ai: AiClient,
    automation: Arc<DesktopAutomation>,
    policy: Mutex<Policy>,
    emergency: EmergencyStop,
    controls: Mutex<HashMap<String, RunControl>>,
    approvals: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>,
    app: Mutex<Option<tauri::AppHandle>>,
    voice: Mutex<VoiceController>,
    recorder: RecorderHandle,
    speaker: Arc<NativeSpeaker>,
}

struct DesktopApprover {
    approvals: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>,
}

#[async_trait::async_trait]
impl Approver for DesktopApprover {
    async fn request_approval(
        &self,
        task: &AgentTask,
        _step: usize,
        _reason: &str,
        _args: &serde_json::Value,
    ) -> bool {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.approvals.lock().unwrap().insert(task.id.clone(), tx);
        // The executor has already emitted an ApprovalNeeded event; the UI
        // answers via `resolve_approval`. Auto-deny after 5 minutes.
        tokio::time::timeout(std::time::Duration::from_secs(300), rx)
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or(false)
    }
}

type CmdResult<T> = Result<T, String>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupState {
    pub setup_completed: bool,
    pub username: String,
    pub provider: Option<ProviderId>,
    pub model: String,
    pub endpoint: Option<String>,
    pub has_api_key: bool,
    pub is_local: bool,
    pub ai_configured: bool,
    pub ai_skipped: bool,
}

fn setup_state(state: &AppState) -> CmdResult<SetupState> {
    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    let profile = store.get_profile().map_err(|e| e.to_string())?;
    let cfg = store.get_provider_config().map_err(|e| e.to_string())?;
    let (provider, model, endpoint) = match &cfg {
        Some(c) => (Some(c.provider), c.model.clone(), c.endpoint.clone()),
        None => (None, String::new(), None),
    };
    let has_api_key = provider
        .map(|p| state.creds.has_api_key(p).unwrap_or(false))
        .unwrap_or(false);
    let is_local = provider.map(|p| p.is_local()).unwrap_or(false);
    Ok(SetupState {
        setup_completed: profile.setup_completed,
        username: profile.username,
        provider,
        model,
        endpoint,
        has_api_key,
        is_local,
        ai_configured: cfg.is_some() && (has_api_key || is_local),
        ai_skipped: store.ai_was_skipped().unwrap_or(false),
    })
}

#[tauri::command]
fn get_setup_state(state: State<'_, AppState>) -> CmdResult<SetupState> {
    setup_state(&state)
}

#[tauri::command]
fn save_username(state: State<'_, AppState>, username: String) -> CmdResult<SetupState> {
    let name = validate_username(&username).map_err(|e| e.to_string())?;
    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    store.set_username(&name).map_err(|e| e.to_string())?;
    store
        .log_activity("profile", "Username updated")
        .map_err(|e| e.to_string())?;
    drop(store);
    setup_state(&state)
}

#[derive(Debug, Deserialize)]
pub struct ProviderInput {
    pub provider: ProviderId,
    pub model: String,
    pub endpoint: Option<String>,
    /// Sent once from the UI for validation/storage; never returned or logged.
    pub api_key: Option<String>,
}

fn provider_settings(input: &ProviderInput) -> CmdResult<ProviderSettings> {
    if input.provider == ProviderId::Custom {
        let ep = input.endpoint.clone().unwrap_or_default();
        validate_endpoint(&ep).map_err(|e| e.to_string())?;
        if input.model.trim().is_empty() {
            return Err("A model identifier is required for custom providers.".into());
        }
    }
    Ok(ProviderSettings {
        provider: input.provider,
        model: input.model.clone(),
        endpoint: input.endpoint.clone(),
    })
}

#[tauri::command]
async fn test_provider_connection(
    state: State<'_, AppState>,
    input: ProviderInput,
) -> CmdResult<ConnectionTestResult> {
    let settings = provider_settings(&input)?;
    let key = match input.api_key {
        Some(k) if !k.trim().is_empty() => validate_api_key(&k).map_err(|e| e.to_string())?,
        // Local runtimes (Ollama/LM Studio/llama.cpp) need no key at all.
        _ if input.provider.is_local() => String::new(),
        // Allow re-testing a previously saved key without re-typing it.
        _ => state
            .creds
            .get_api_key(input.provider)
            .map_err(|e| e.to_string())?
            .ok_or("No API key provided.")?,
    };
    let result = state
        .ai
        .test_connection(&settings, &key)
        .await
        .map_err(|e| e.to_string());
    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    let _ = store.log_activity(
        "connection_test",
        if result.is_ok() {
            "Provider connection test succeeded"
        } else {
            "Provider connection test failed"
        },
    );
    result
}

/// Validates (when a key is supplied), then persists provider config to SQLite
/// and the key — if supplied — to the OS credential manager only.
#[tauri::command]
async fn save_provider_config(
    state: State<'_, AppState>,
    input: ProviderInput,
) -> CmdResult<SetupState> {
    let settings = provider_settings(&input)?;
    if let Some(k) = &input.api_key {
        let key = validate_api_key(k).map_err(|e| e.to_string())?;
        state
            .ai
            .test_connection(&settings, &key)
            .await
            .map_err(|e| e.to_string())?;
        state
            .creds
            .set_api_key(input.provider, &key)
            .map_err(|e| e.to_string())?;
    }
    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    store
        .save_provider_config(&ProviderConfig {
            provider: input.provider,
            model: settings.effective_model(),
            endpoint: input.endpoint.clone().filter(|e| !e.trim().is_empty()),
        })
        .map_err(|e| e.to_string())?;
    let _ = store.log_activity("provider", "AI provider configuration saved");
    drop(store);
    setup_state(&state)
}

#[tauri::command]
fn delete_api_key(state: State<'_, AppState>, provider: ProviderId) -> CmdResult<SetupState> {
    state
        .creds
        .delete_api_key(provider)
        .map_err(|e| e.to_string())?;
    setup_state(&state)
}

#[tauri::command]
fn complete_setup(state: State<'_, AppState>, skipped_ai: bool) -> CmdResult<SetupState> {
    {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        if store
            .get_profile()
            .map_err(|e| e.to_string())?
            .username
            .trim()
            .is_empty()
        {
            return Err("Please enter a username before finishing setup.".into());
        }
        if !skipped_ai {
            let cfg = store.get_provider_config().map_err(|e| e.to_string())?;
            let configured = cfg
                .map(|c| state.creds.has_api_key(c.provider).unwrap_or(false))
                .unwrap_or(false);
            if !configured {
                return Err("Configure an AI provider, or choose to skip AI setup.".into());
            }
        }
        store
            .complete_setup(skipped_ai)
            .map_err(|e| e.to_string())?;
    }
    setup_state(&state)
}

#[tauri::command]
fn get_profile_context(state: State<'_, AppState>) -> CmdResult<ProfileContext> {
    let s = setup_state(&state)?;
    Ok(ProfileContext {
        preferred_name: s.username,
        provider: s.provider,
        setup_completed: s.setup_completed,
    })
}

#[tauri::command]
fn list_activity(state: State<'_, AppState>, limit: i64) -> CmdResult<Vec<ActivityEntry>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .list_activity(limit.clamp(1, 200))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_conversations(state: State<'_, AppState>) -> CmdResult<Vec<Conversation>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .list_conversations()
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_messages(state: State<'_, AppState>, conversation_id: String) -> CmdResult<Vec<Message>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .list_messages(&conversation_id)
        .map_err(|e| e.to_string())
}

#[derive(Debug, Deserialize)]
pub struct SendMessageInput {
    pub conversation_id: Option<String>,
    pub content: String,
}

#[derive(Debug, Serialize)]
pub struct SendMessageResult {
    pub conversation_id: String,
    pub reply: String,
}

#[tauri::command]
async fn send_message(
    state: State<'_, AppState>,
    input: SendMessageInput,
) -> CmdResult<SendMessageResult> {
    if input.content.trim().is_empty() {
        return Err("Message must not be empty.".into());
    }
    let s = setup_state(&state)?;
    let provider = s
        .provider
        .ok_or("No AI provider is configured. Open Settings to add one.")?;
    if !s.ai_configured {
        return Err(
            "No API key is stored for the selected provider. Open Settings to add one.".into(),
        );
    }
    let api_key = state
        .creds
        .get_api_key(provider)
        .map_err(|e| e.to_string())?
        .ok_or("Stored API key could not be found. Please re-enter it in Settings.")?;
    let settings = ProviderSettings {
        provider,
        model: s.model.clone(),
        endpoint: s.endpoint.clone(),
    };
    let context = ProfileContext {
        preferred_name: s.username.clone(),
        provider: Some(provider),
        setup_completed: s.setup_completed,
    };
    let system = format!(
        "You are Descent, a helpful desktop AI assistant running locally on the user's Windows PC. {}",
        context.system_prompt_fragment()
    );

    // Create/load conversation and build history under the lock, then release
    // the lock before the network call.
    let (conversation_id, history) = {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        let conv_id = match &input.conversation_id {
            Some(id) => id.clone(),
            None => {
                store
                    .create_conversation(input.content.trim())
                    .map_err(|e| e.to_string())?
                    .id
            }
        };
        store
            .add_message(&conv_id, "user", input.content.trim())
            .map_err(|e| e.to_string())?;
        let msgs = store.list_messages(&conv_id).map_err(|e| e.to_string())?;
        let history = msgs
            .iter()
            .map(|m| ChatMessage {
                role: m.role.clone(),
                content: m.content.clone(),
            })
            .collect::<Vec<_>>();
        (conv_id, history)
    };

    let reply = state
        .ai
        .chat(&settings, &api_key, &system, &history)
        .await
        .map_err(|e| e.to_string())?;

    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    store
        .add_message(&conversation_id, "assistant", &reply)
        .map_err(|e| e.to_string())?;
    let _ = store.log_activity("chat", "Assistant reply received");
    Ok(SendMessageResult {
        conversation_id,
        reply,
    })
}

#[tauri::command]
fn get_setting(state: State<'_, AppState>, key: String) -> CmdResult<Option<String>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .get_setting(&key)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_setting(state: State<'_, AppState>, key: String, value: String) -> CmdResult<()> {
    // Only non-sensitive preference keys may be written from the frontend.
    const ALLOWED: &[&str] = &["theme", "send_on_enter"];
    if !ALLOWED.contains(&key.as_str()) {
        return Err("That setting key is not writable.".into());
    }
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .set_setting(&key, &value)
        .map_err(|e| e.to_string())
}

/// The cpal stream is not Send, so the recorder lives on a dedicated audio
/// thread; the app talks to it over a channel. All recording still only
/// happens between explicit UI start/stop calls.
pub struct RecorderHandle {
    tx: std::sync::mpsc::Sender<RecorderMsg>,
}

enum RecorderMsg {
    Start(std::sync::mpsc::Sender<Result<(), String>>),
    Stop(std::sync::mpsc::Sender<Result<descent_voice::RecordedAudio, String>>),
}

impl RecorderHandle {
    fn spawn() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<RecorderMsg>();
        std::thread::spawn(move || {
            let mut recorder = MicrophoneRecorder::default();
            while let Ok(msg) = rx.recv() {
                match msg {
                    RecorderMsg::Start(reply) => {
                        let _ = reply.send(recorder.start().map_err(|e| e.to_string()));
                    }
                    RecorderMsg::Stop(reply) => {
                        let _ = reply.send(recorder.stop().map_err(|e| e.to_string()));
                    }
                }
            }
        });
        RecorderHandle { tx }
    }
    fn start(&self) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx
            .send(RecorderMsg::Start(tx))
            .map_err(|_| "audio thread unavailable".to_string())?;
        rx.recv()
            .map_err(|_| "audio thread unavailable".to_string())?
    }
    fn stop(&self) -> Result<descent_voice::RecordedAudio, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx
            .send(RecorderMsg::Stop(tx))
            .map_err(|_| "audio thread unavailable".to_string())?;
        rx.recv()
            .map_err(|_| "audio thread unavailable".to_string())?
    }
}

// ---------------- Phase 1: provider snapshot ----------------

fn provider_snapshot(state: &AppState) -> CmdResult<agent_tools::ProviderSnapshot> {
    let s = setup_state(state)?;
    let provider = s
        .provider
        .ok_or("No AI provider is configured. Open Settings to add one.")?;
    let api_key = if provider.is_local() {
        state
            .creds
            .get_api_key(provider)
            .ok()
            .flatten()
            .unwrap_or_default()
    } else {
        state
            .creds
            .get_api_key(provider)
            .map_err(|e| e.to_string())?
            .ok_or("No stored API key for the selected provider.")?
    };
    Ok(agent_tools::ProviderSnapshot {
        settings: ProviderSettings {
            provider,
            model: s.model.clone(),
            endpoint: s.endpoint.clone(),
        },
        api_key,
        username: s.username.clone(),
    })
}

// ---------------- Phase 1: streaming chat ----------------

#[tauri::command]
async fn send_message_stream(
    state: State<'_, AppState>,
    input: SendMessageInput,
    on_token: tauri::ipc::Channel<String>,
) -> CmdResult<SendMessageResult> {
    if input.content.trim().is_empty() {
        return Err("Message must not be empty.".into());
    }
    let snap = provider_snapshot(&state)?;
    let system = format!(
        "You are Descent, a helpful desktop AI assistant running locally on the user's Windows PC. The user's preferred name is {}. Address them by this name when natural.",
        snap.username
    );
    let (conversation_id, history) = {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        let conv_id = match &input.conversation_id {
            Some(id) => id.clone(),
            None => {
                store
                    .create_conversation(input.content.trim())
                    .map_err(|e| e.to_string())?
                    .id
            }
        };
        store
            .add_message(&conv_id, "user", input.content.trim())
            .map_err(|e| e.to_string())?;
        let msgs = store.list_messages(&conv_id).map_err(|e| e.to_string())?;
        (
            conv_id,
            msgs.iter()
                .map(|m| ChatMessage {
                    role: m.role.clone(),
                    content: m.content.clone(),
                })
                .collect::<Vec<_>>(),
        )
    };
    let reply = state
        .ai
        .chat_stream(
            &snap.settings,
            &snap.api_key,
            &system,
            &history,
            &mut |tok| {
                let _ = on_token.send(tok);
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    store
        .add_message(&conversation_id, "assistant", &reply)
        .map_err(|e| e.to_string())?;
    Ok(SendMessageResult {
        conversation_id,
        reply,
    })
}

// ---------------- Phase 1: computer ----------------

#[derive(Debug, Serialize)]
pub struct ComputerInfo {
    pub active_window: Option<descent_automation::WindowInfo>,
    pub windows: Vec<descent_automation::WindowInfo>,
    pub monitors: Vec<descent_automation::MonitorInfo>,
    pub cursor: (i32, i32),
    pub emergency_stopped: bool,
}

#[tauri::command]
fn get_computer_info(state: State<'_, AppState>) -> CmdResult<ComputerInfo> {
    Ok(ComputerInfo {
        active_window: state
            .automation
            .active_window()
            .map_err(|e| e.to_string())?,
        windows: state.automation.list_windows().map_err(|e| e.to_string())?,
        monitors: state.automation.monitors().map_err(|e| e.to_string())?,
        cursor: state
            .automation
            .cursor_position()
            .map_err(|e| e.to_string())?,
        emergency_stopped: state.emergency.is_stopped(),
    })
}

/// Explicit user action in the Computer page = consent for this one capture.
/// Returns a data URL for preview; the PNG is not persisted anywhere.
#[tauri::command]
fn capture_screen_preview(state: State<'_, AppState>) -> CmdResult<String> {
    let png = state
        .automation
        .capture_primary_png()
        .map_err(|e| e.to_string())?;
    {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        let _ = store.log_activity("screenshot", "User captured a screen preview");
    }
    Ok(format!("data:image/png;base64,{}", base64_encode(&png)))
}

#[tauri::command]
async fn ask_about_screen(state: State<'_, AppState>, question: String) -> CmdResult<String> {
    let snap = provider_snapshot(&state)?;
    let svc = descent_vision::VisionService::new(&*state.automation);
    let now = chrono::Utc::now().timestamp();
    let consent = descent_vision::ConsentGrant::single(now);
    svc.describe_screen(
        &consent,
        now,
        &snap.settings,
        &snap.api_key,
        &snap.username,
        &question,
    )
    .await
    .map_err(|e| e.to_string())
}

// ---------------- Phase 1: permissions ----------------

#[derive(Debug, Serialize, Deserialize)]
pub struct PolicyView {
    pub basic: String,
    pub standard: String,
    pub advanced: String,
    pub emergency_stopped: bool,
}

fn mode_name(m: CategoryMode) -> String {
    match m {
        CategoryMode::Allow => "allow",
        CategoryMode::Ask => "ask",
        CategoryMode::Deny => "deny",
    }
    .to_string()
}
fn parse_mode(s: &str) -> CmdResult<CategoryMode> {
    match s {
        "allow" => Ok(CategoryMode::Allow),
        "ask" => Ok(CategoryMode::Ask),
        "deny" => Ok(CategoryMode::Deny),
        _ => Err("Mode must be allow, ask or deny.".into()),
    }
}

#[tauri::command]
fn get_policy(state: State<'_, AppState>) -> CmdResult<PolicyView> {
    let p = state
        .policy
        .lock()
        .map_err(|_| "policy locked".to_string())?;
    Ok(PolicyView {
        basic: mode_name(p.mode_of(Category::Basic)),
        standard: mode_name(p.mode_of(Category::Standard)),
        advanced: mode_name(p.mode_of(Category::Advanced)),
        emergency_stopped: state.emergency.is_stopped(),
    })
}

#[tauri::command]
fn set_policy_mode(
    state: State<'_, AppState>,
    category: String,
    mode: String,
) -> CmdResult<PolicyView> {
    let cat = match category.as_str() {
        "basic" => Category::Basic,
        "standard" => Category::Standard,
        "advanced" => Category::Advanced,
        _ => return Err("Unknown permission category.".into()),
    };
    let m = parse_mode(&mode)?;
    {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        store
            .set_permission_mode(&category, &mode)
            .map_err(|e| e.to_string())?;
    }
    state
        .policy
        .lock()
        .map_err(|_| "policy locked".to_string())?
        .set_mode(cat, m);
    get_policy(state)
}

// ---------------- Phase 1: agent tasks ----------------

#[tauri::command]
async fn run_agent_instruction(
    state: State<'_, AppState>,
    instruction: String,
) -> CmdResult<descent_storage::AgentTaskRecord> {
    if instruction.trim().is_empty() {
        return Err("Instruction must not be empty.".into());
    }
    let mut task = AgentTask::new(instruction.trim());
    {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        store
            .save_agent_task(&task.to_record())
            .map_err(|e| e.to_string())?;
    }
    let record = task.to_record();
    let task_id = task.id.clone();

    // Plan: deterministic heuristic for simple "open X", else the model.
    let plan = if let Some(p) = descent_agent::heuristic_plan(&instruction) {
        p
    } else {
        let snap = provider_snapshot(&state)?;
        let ctx = Arc::new(agent_tools::Ctx {
            automation: state.automation.clone(),
            provider: Some(snap.clone()),
        });
        let registry = agent_tools::build_registry(ctx);
        let planner = descent_agent::AiPlanner::default();
        match planner
            .plan(&snap.settings, &snap.api_key, &snap.username, &instruction, &registry)
            .await
        {
            Ok(p) if !p.is_empty() => p,
            Ok(_) => {
                return Err(
                    "Descent couldn't turn that into actions with the available tools. Try a more specific instruction, e.g. \"open notepad\"."
                        .into(),
                )
            }
            Err(e) => return Err(e.to_string()),
        }
    };

    let snap = provider_snapshot(&state).ok();
    let ctx = Arc::new(agent_tools::Ctx {
        automation: state.automation.clone(),
        provider: snap,
    });
    let registry = agent_tools::build_registry(ctx);
    let control = RunControl::default();
    state
        .controls
        .lock()
        .map_err(|_| "controls locked".to_string())?
        .insert(task_id.clone(), control.clone());
    let policy = state
        .policy
        .lock()
        .map_err(|_| "policy locked".to_string())?
        .clone();
    let executor = Executor {
        policy,
        emergency: state.emergency.clone(),
    };
    let approver = DesktopApprover {
        approvals: state.approvals.clone(),
    };

    // The store is not Sync-shared across the spawn; open a second handle to
    // the same database file for the background task.
    let db_path = {
        let store = state
            .store
            .lock()
            .map_err(|_| "storage locked".to_string())?;
        store.db_path().map_err(|e| e.to_string())?
    };
    let app_handle = state.app.lock().unwrap().clone();
    // The SQLite connection is !Sync, so the agent runs on its own thread
    // with a current-thread runtime instead of tokio::spawn.
    std::thread::spawn(move || {
        let Ok(bg_store) = Store::open(&db_path) else {
            return;
        };
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        let emit_app = app_handle.clone();
        rt.block_on(async move {
            let _ = executor
                .run(
                    &bg_store,
                    &registry,
                    &approver,
                    &control,
                    &mut task,
                    plan,
                    move |event| {
                        if let Some(app) = &emit_app {
                            let _ = app.emit("agent-event", &event);
                        }
                    },
                )
                .await;
        });
    });
    Ok(record)
}

#[tauri::command]
fn resolve_approval(state: State<'_, AppState>, task_id: String, approved: bool) -> CmdResult<()> {
    if let Some(tx) = state.approvals.lock().unwrap().remove(&task_id) {
        let _ = tx.send(approved);
        Ok(())
    } else {
        Err("No pending approval for that task (it may have timed out).".into())
    }
}

#[tauri::command]
fn cancel_task(state: State<'_, AppState>, task_id: String) -> CmdResult<()> {
    match state.controls.lock().unwrap().get(&task_id) {
        Some(c) => {
            c.cancel.cancel();
            Ok(())
        }
        None => Err("That task is not running.".into()),
    }
}

#[tauri::command]
fn pause_task(state: State<'_, AppState>, task_id: String) -> CmdResult<()> {
    match state.controls.lock().unwrap().get(&task_id) {
        Some(c) => {
            c.paused.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        None => Err("That task is not running.".into()),
    }
}

#[tauri::command]
fn resume_task(state: State<'_, AppState>, task_id: String) -> CmdResult<()> {
    match state.controls.lock().unwrap().get(&task_id) {
        Some(c) => {
            c.paused.store(false, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        None => Err("That task is not running.".into()),
    }
}

#[tauri::command]
fn emergency_stop(state: State<'_, AppState>) -> CmdResult<()> {
    state.emergency.stop();
    for c in state.controls.lock().unwrap().values() {
        c.cancel.cancel();
    }
    let _ = state.speaker.stop();
    state.voice.lock().unwrap().interrupt();
    Ok(())
}

#[tauri::command]
fn reset_emergency_stop(state: State<'_, AppState>) -> CmdResult<()> {
    state.emergency.reset();
    Ok(())
}

#[tauri::command]
fn list_agent_tasks(
    state: State<'_, AppState>,
) -> CmdResult<Vec<descent_storage::AgentTaskRecord>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .list_agent_tasks(50)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn list_tool_executions(
    state: State<'_, AppState>,
) -> CmdResult<Vec<descent_storage::ToolExecutionRecord>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .list_tool_executions(100)
        .map_err(|e| e.to_string())
}

// ---------------- Phase 1: voice ----------------

#[tauri::command]
fn voice_start_listening(state: State<'_, AppState>) -> CmdResult<String> {
    state
        .voice
        .lock()
        .unwrap()
        .start_listening()
        .map_err(|e| e.to_string())?;
    match state.recorder.start() {
        Ok(()) => Ok("listening".into()),
        Err(e) => {
            state.voice.lock().unwrap().interrupt();
            Err(e.to_string())
        }
    }
}

#[tauri::command]
async fn voice_stop_and_transcribe(state: State<'_, AppState>) -> CmdResult<String> {
    state
        .voice
        .lock()
        .unwrap()
        .stop_listening()
        .map_err(|e| e.to_string())?;
    let audio = state.recorder.stop()?;
    let snap = provider_snapshot(&state)?;
    let text = state
        .ai
        .transcribe_audio(&snap.settings, &snap.api_key, audio.wav_bytes)
        .await
        .map_err(|e| e.to_string());
    state.voice.lock().unwrap().finish();
    text
}

#[tauri::command]
async fn speak_text(state: State<'_, AppState>, text: String) -> CmdResult<()> {
    let prefs = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .get_voice_preferences()
        .map_err(|e| e.to_string())?;
    if !prefs.tts_enabled {
        return Err("Text-to-speech is disabled in Settings.".into());
    }
    state
        .voice
        .lock()
        .unwrap()
        .begin_speaking()
        .map_err(|e| e.to_string())?;
    let speaker = state.speaker.clone();
    let spoken = text.clone();
    let result = tokio::task::spawn_blocking(move || speaker.speak(&spoken, prefs.tts_rate))
        .await
        .map_err(|e| e.to_string())?;
    state.voice.lock().unwrap().finish();
    result.map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_speech(state: State<'_, AppState>) -> CmdResult<()> {
    state.speaker.stop().map_err(|e| e.to_string())?;
    state.voice.lock().unwrap().interrupt();
    Ok(())
}

#[tauri::command]
fn set_microphone_muted(state: State<'_, AppState>, muted: bool) -> CmdResult<()> {
    state.voice.lock().unwrap().set_muted(muted);
    if muted {
        let _ = state.recorder.stop();
    }
    Ok(())
}

#[tauri::command]
fn get_voice_preferences(
    state: State<'_, AppState>,
) -> CmdResult<descent_storage::VoicePreferences> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .get_voice_preferences()
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_voice_preferences(
    state: State<'_, AppState>,
    prefs: descent_storage::VoicePreferences,
) -> CmdResult<()> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .save_voice_preferences(&prefs)
        .map_err(|e| e.to_string())
}

// ---------------- v0.3.0: local models, UIA, OCR, browsers ----------------

#[tauri::command]
async fn provider_connection_test(
    state: State<'_, AppState>,
    provider: ProviderId,
    endpoint: String,
    model: String,
) -> CmdResult<serde_json::Value> {
    // Real preflight: never trusts saved settings, never needs an API key
    // for local runtimes, and reports each failure class distinctly.
    let provider_id = provider;
    let mut settings = ProviderSettings {
        provider: provider_id,
        endpoint: if endpoint.trim().is_empty() {
            None
        } else {
            Some(endpoint)
        },
        model,
    };
    let api_key = if provider_id.requires_api_key() {
        state
            .creds
            .get_api_key(provider_id)
            .ok()
            .flatten()
            .unwrap_or_default()
    } else {
        String::new()
    };
    let client = AiClient::new();
    if provider_id.is_local() {
        let probe = client.probe_connection(&settings, &api_key).await;
        let error_kind = if probe.reachable {
            if probe.selected_model_available == Some(false) {
                Some("model_unavailable")
            } else {
                None
            }
        } else {
            Some("connection_refused")
        };
        return Ok(serde_json::json!({
            "reachable": probe.reachable,
            "model_available": probe.selected_model_available,
            "endpoint": probe.endpoint,
            "latency_ms": probe.latency_ms,
            "error_kind": error_kind,
            "detail": probe.error.unwrap_or_else(|| "The local runtime responded and listed its models.".to_string()),
            "troubleshooting": probe.suggestion.unwrap_or_default(),
        }));
    }
    // Cloud path: use the real provider validation (models list) so a green
    // result here means the credentials genuinely work.
    let result = client.test_connection(&mut settings, &api_key).await;
    Ok(serde_json::json!({
        "reachable": result.is_ok(),
        "model_available": result.as_ref().map(|_| true).unwrap_or(false),
        "endpoint": settings.endpoint,
        "latency_ms": null,
        "error_kind": if result.is_ok() { serde_json::Value::Null } else { serde_json::json!("provider_error") },
        "detail": match &result { Ok(r) => r.message.clone(), Err(e) => e.to_string() },
        "troubleshooting": if result.is_ok() { "" } else { "Check the API key in Windows Credential Manager and the endpoint. Cloud providers need internet access; local runtimes never use this path." },
    }))
}

#[tauri::command]
async fn discover_app(app: String) -> CmdResult<serde_json::Value> {
    let result = tokio::task::spawn_blocking(move || {
        descent_automation::discovery::discover(&app, &std::collections::HashMap::new())
    })
    .await
    .map_err(|e| e.to_string())?;
    let resolution = result.map_err(|e| e.to_string())?;
    serde_json::to_value(resolution).map_err(|e| e.to_string())
}

#[tauri::command]
async fn discover_models(
    state: State<'_, AppState>,
    provider: ProviderId,
    endpoint: Option<String>,
    model: Option<String>,
) -> CmdResult<Vec<descent_ai::DiscoveredModel>> {
    let key = if provider.is_local() {
        String::new()
    } else {
        state
            .creds
            .get_api_key(provider)
            .map_err(|e| e.to_string())?
            .unwrap_or_default()
    };
    let settings = ProviderSettings {
        provider,
        model: model.unwrap_or_default(),
        endpoint,
    };
    state
        .ai
        .discover_models(&settings, &key)
        .await
        .map_err(|e| format!(
            "Could not reach {} at {}: {e}. For local runtimes, make sure the runtime is running (Descent never downloads models or starts runtimes for you).",
            provider.display_name(),
            settings.base_url().unwrap_or_default()
        ))
}

#[tauri::command]
async fn save_model_selection(
    state: State<'_, AppState>,
    input: ProviderInput,
    vision_detected: bool,
    tool_calling_detected: bool,
) -> CmdResult<SetupState> {
    let is_local = input.provider.is_local();
    let model = input.model.clone();
    let endpoint = input.endpoint.clone();
    let provider_name = serde_json::to_string(&input.provider)
        .unwrap_or_default()
        .trim_matches('"')
        .to_string();
    let result = save_provider_config(state.clone(), input).await?;
    let store = state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?;
    store
        .save_model_config(&descent_storage::ModelConfigRecord {
            id: format!("{provider_name}:{model}"),
            provider: provider_name,
            model,
            endpoint,
            is_local,
            vision_detected,
            tool_calling_detected,
            context_window: None,
            is_default: true,
        })
        .map_err(|e| e.to_string())?;
    Ok(result)
}

#[tauri::command]
fn list_model_configs(
    state: State<'_, AppState>,
) -> CmdResult<Vec<descent_storage::ModelConfigRecord>> {
    state
        .store
        .lock()
        .map_err(|_| "storage locked".to_string())?
        .list_model_configs()
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn inspect_ui(
    state: State<'_, AppState>,
) -> CmdResult<Vec<descent_automation::uia::UiElementInfo>> {
    let _ = &state;
    tokio::task::spawn_blocking(|| descent_automation::uia::inspect_active_window(8, 300))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e: descent_automation::AutomationError| e.to_string())
}

#[tauri::command]
async fn ui_invoke(name: String) -> CmdResult<String> {
    tokio::task::spawn_blocking(move || descent_automation::uia::invoke(&name))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e: descent_automation::AutomationError| e.to_string())
}

#[tauri::command]
async fn ui_set_value(name: String, value: String) -> CmdResult<String> {
    tokio::task::spawn_blocking(move || descent_automation::uia::set_value(&name, &value))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e: descent_automation::AutomationError| e.to_string())
}

#[tauri::command]
async fn ui_read_value(name: String) -> CmdResult<String> {
    tokio::task::spawn_blocking(move || descent_automation::uia::read_value(&name))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e: descent_automation::AutomationError| e.to_string())
}

#[tauri::command]
async fn ocr_screen(
    state: State<'_, AppState>,
    monitor: usize,
) -> CmdResult<Vec<descent_vision::TextRegion>> {
    let automation = state.automation.clone();
    tokio::task::spawn_blocking(move || {
        let svc = descent_vision::VisionService::new(&*automation);
        let now = chrono::Utc::now().timestamp();
        let consent = descent_vision::ConsentGrant::single(now);
        let png = svc.capture_monitor(&consent, now, monitor)?;
        descent_vision::WindowsOcrEngine.recognize(&png)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e: descent_vision::VisionError| e.to_string())
}

#[tauri::command]
fn capture_monitor_preview(state: State<'_, AppState>, monitor: usize) -> CmdResult<String> {
    let png = state
        .automation
        .capture_monitor_png(monitor)
        .map_err(|e| e.to_string())?;
    Ok(format!("data:image/png;base64,{}", base64_encode(&png)))
}

#[derive(Debug, Serialize)]
pub struct BrowserWindowInfo {
    pub window: descent_automation::WindowInfo,
    pub browser: String,
    pub tab_title: String,
    pub address_text: Option<String>,
}

#[tauri::command]
async fn get_browser_info(state: State<'_, AppState>) -> CmdResult<Vec<BrowserWindowInfo>> {
    let windows = state.automation.list_windows().map_err(|e| e.to_string())?;
    let browsers = [
        "chrome.exe",
        "msedge.exe",
        "firefox.exe",
        "brave.exe",
        "opera.exe",
    ];
    let mut out: Vec<BrowserWindowInfo> = windows
        .into_iter()
        .filter(|w| browsers.contains(&w.process_name.to_lowercase().as_str()))
        .map(|w| BrowserWindowInfo {
            tab_title: w.title.clone(),
            browser: w.process_name.clone(),
            window: w,
            address_text: None,
        })
        .collect();
    // For the active browser window, try the accessibility tree's address bar.
    if out.iter().any(|b| b.window.is_active) {
        if let Ok(addr) =
            tokio::task::spawn_blocking(|| descent_automation::uia::read_value("Address"))
                .await
                .unwrap_or(Err(descent_automation::AutomationError::Platform(
                    "join".into(),
                )))
        {
            if let Some(b) = out.iter_mut().find(|b| b.window.is_active) {
                b.address_text = Some(addr);
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Serialize)]
pub struct VoiceStateView {
    pub state: String,
    pub muted: bool,
    pub recording: bool,
}

#[tauri::command]
fn get_voice_state(state: State<'_, AppState>) -> CmdResult<VoiceStateView> {
    let vc = state.voice.lock().unwrap();
    Ok(VoiceStateView {
        state: format!("{:?}", vc.state()).to_lowercase(),
        muted: vc.is_muted(),
        recording: vc.state() == descent_voice::VoiceState::Listening,
    })
}

// ---------------- Phase 1: floating assistant window ----------------

#[tauri::command]
async fn show_main_window(app: tauri::AppHandle) -> CmdResult<()> {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("main") {
        w.show().map_err(|e| e.to_string())?;
        w.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn toggle_floating_window(app: tauri::AppHandle) -> CmdResult<bool> {
    use tauri::Manager;
    if let Some(w) = app.get_webview_window("floating") {
        let visible = w.is_visible().unwrap_or(false);
        if visible {
            w.hide().map_err(|e| e.to_string())?;
            return Ok(false);
        }
        w.show().map_err(|e| e.to_string())?;
        return Ok(true);
    }
    tauri::WebviewWindowBuilder::new(
        &app,
        "floating",
        tauri::WebviewUrl::App("index.html?window=floating".into()),
    )
    .title("Descent")
    .inner_size(380.0, 210.0)
    .always_on_top(true)
    .decorations(false)
    .resizable(false)
    .build()
    .map_err(|e| e.to_string())?;
    Ok(true)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            use tauri::Manager;
            let data_dir = app
                .path()
                .app_data_dir()
                .expect("failed to resolve app data dir");
            let store =
                Store::open(&data_dir.join("descent.db")).expect("failed to open Descent database");
            // Close out tasks interrupted by a previous exit; they are never
            // blindly resumed (see Store::recover_interrupted_tasks).
            if let Ok(n) = store.recover_interrupted_tasks() {
                if n > 0 {
                    let _ = store.log_activity(
                        "task_recovery",
                        &format!("{n} interrupted task(s) closed on startup for review"),
                    );
                }
            }
            let mut policy = Policy::default();
            if let Ok(rows) = store.get_permissions_json() {
                for (cat, mode) in rows {
                    let c = match cat.as_str() {
                        "basic" => Some(Category::Basic),
                        "standard" => Some(Category::Standard),
                        "advanced" => Some(Category::Advanced),
                        _ => None,
                    };
                    let m = match mode.as_str() {
                        "allow" => Some(CategoryMode::Allow),
                        "ask" => Some(CategoryMode::Ask),
                        "deny" => Some(CategoryMode::Deny),
                        _ => None,
                    };
                    if let (Some(c), Some(m)) = (c, m) {
                        policy.set_mode(c, m);
                    }
                }
            }
            app.manage(AppState {
                store: Mutex::new(store),
                creds: KeyringCredentialStore,
                ai: AiClient::new(),
                automation: Arc::new(DesktopAutomation),
                policy: Mutex::new(policy),
                emergency: EmergencyStop::default(),
                controls: Mutex::new(HashMap::new()),
                approvals: Arc::new(Mutex::new(HashMap::new())),
                app: Mutex::new(Some(app.handle().clone())),
                voice: Mutex::new(VoiceController::default()),
                recorder: RecorderHandle::spawn(),
                speaker: Arc::new(NativeSpeaker::default()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_setup_state,
            save_username,
            test_provider_connection,
            save_provider_config,
            delete_api_key,
            complete_setup,
            get_profile_context,
            list_activity,
            list_conversations,
            list_messages,
            send_message,
            get_setting,
            save_setting,
            send_message_stream,
            get_computer_info,
            capture_screen_preview,
            ask_about_screen,
            get_policy,
            set_policy_mode,
            run_agent_instruction,
            resolve_approval,
            cancel_task,
            pause_task,
            resume_task,
            emergency_stop,
            reset_emergency_stop,
            list_agent_tasks,
            list_tool_executions,
            voice_start_listening,
            voice_stop_and_transcribe,
            speak_text,
            stop_speech,
            set_microphone_muted,
            get_voice_preferences,
            save_voice_preferences,
            toggle_floating_window,
            show_main_window,
            discover_models,
            provider_connection_test,
            discover_app,
            save_model_selection,
            list_model_configs,
            inspect_ui,
            ui_invoke,
            ui_set_value,
            ui_read_value,
            ocr_screen,
            capture_monitor_preview,
            get_browser_info,
            get_voice_state
        ])
        .run(tauri::generate_context!())
        .expect("error while running Descent");
}
