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
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::State;

pub struct AppState {
    store: Mutex<Store>,
    creds: KeyringCredentialStore,
    ai: AiClient,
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
    Ok(SetupState {
        setup_completed: profile.setup_completed,
        username: profile.username,
        provider,
        model,
        endpoint,
        has_api_key,
        ai_configured: cfg.is_some() && has_api_key,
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
        Some(k) => validate_api_key(&k).map_err(|e| e.to_string())?,
        // Allow re-testing a previously saved key without re-typing it.
        None => state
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
            app.manage(AppState {
                store: Mutex::new(store),
                creds: KeyringCredentialStore,
                ai: AiClient::new(),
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
            save_setting
        ])
        .run(tauri::generate_context!())
        .expect("error while running Descent");
}
