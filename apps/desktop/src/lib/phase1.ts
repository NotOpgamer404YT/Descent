import { Channel, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isTauri } from "./api";

export interface WindowInfo { id: number; title: string; process_id: number; is_active: boolean; }
export interface MonitorInfo { name: string; x: number; y: number; width: number; height: number; is_primary: boolean; }
export interface ComputerInfo { active_window: WindowInfo | null; windows: WindowInfo[]; monitors: MonitorInfo[]; cursor: [number, number]; emergency_stopped: boolean; }
export interface PolicyView { basic: string; standard: string; advanced: string; emergency_stopped: boolean; }
export interface AgentTaskRecord { id: string; instruction: string; status: string; plan_json: string; current_step: number; error: string | null; result: string | null; created_at: string; updated_at: string; }
export interface ToolExecutionRecord { id: string; task_id: string | null; tool: string; capability: string; decision: string; success: boolean; detail: string; created_at: string; }
export interface VoicePreferences { tts_enabled: boolean; tts_rate: number; voice_name: string | null; push_to_talk: boolean; }

export type AgentEvent =
  | { type: "task_updated"; task: AgentTaskRecord & { plan?: unknown[] } }
  | { type: "step_started"; task_id: string; step: number; tool: string; purpose: string }
  | { type: "approval_needed"; task_id: string; step: number; tool: string; reason: string; args: unknown }
  | { type: "step_finished"; task_id: string; step: number; tool: string; success: boolean; verified: boolean; detail: string }
  | { type: "spoken"; text: string };

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauri()) return invoke<T>(cmd, args);
  // Browser-preview mocks only (the real app always talks to Rust).
  switch (cmd) {
    case "get_computer_info": return { active_window: { id: 1, title: "Preview — Notepad", process_id: 123, is_active: true }, windows: [{ id: 1, title: "Preview — Notepad", process_id: 123, is_active: true }], monitors: [{ name: "Preview display", x: 0, y: 0, width: 1920, height: 1080, is_primary: true }], cursor: [100, 100], emergency_stopped: false } as T;
    case "get_policy": return { basic: "allow", standard: "ask", advanced: "ask", emergency_stopped: false } as T;
    case "list_agent_tasks": return [] as T;
    case "list_tool_executions": return [] as T;
    case "get_voice_preferences": return { tts_enabled: true, tts_rate: 1, voice_name: null, push_to_talk: true } as T;
    case "run_agent_instruction": return { id: "preview", instruction: String((args?.instruction as string) ?? ""), status: "completed", plan_json: "[]", current_step: 0, error: null, result: "Browser preview only.", created_at: new Date().toISOString(), updated_at: new Date().toISOString() } as T;
    case "voice_stop_and_transcribe": return "open notepad (preview transcription)" as T;
    case "capture_screen_preview": return "" as T;
    default: return undefined as T;
  }
}

export const agent = {
  getComputerInfo: () => call<ComputerInfo>("get_computer_info"),
  captureScreenPreview: () => call<string>("capture_screen_preview"),
  askAboutScreen: (question: string) => call<string>("ask_about_screen", { question }),
  getPolicy: () => call<PolicyView>("get_policy"),
  setPolicyMode: (category: string, mode: string) => call<PolicyView>("set_policy_mode", { category, mode }),
  runInstruction: (instruction: string) => call<AgentTaskRecord>("run_agent_instruction", { instruction }),
  resolveApproval: (taskId: string, approved: boolean) => call<void>("resolve_approval", { taskId, approved }),
  cancelTask: (taskId: string) => call<void>("cancel_task", { taskId }),
  pauseTask: (taskId: string) => call<void>("pause_task", { taskId }),
  resumeTask: (taskId: string) => call<void>("resume_task", { taskId }),
  emergencyStop: () => call<void>("emergency_stop"),
  resetEmergencyStop: () => call<void>("reset_emergency_stop"),
  listTasks: () => call<AgentTaskRecord[]>("list_agent_tasks"),
  listToolExecutions: () => call<ToolExecutionRecord[]>("list_tool_executions"),
  voiceStart: () => call<string>("voice_start_listening"),
  voiceStopTranscribe: () => call<string>("voice_stop_and_transcribe"),
  speak: (text: string) => call<void>("speak_text", { text }),
  stopSpeech: () => call<void>("stop_speech"),
  setMicMuted: (muted: boolean) => call<void>("set_microphone_muted", { muted }),
  getVoicePrefs: () => call<VoicePreferences>("get_voice_preferences"),
  saveVoicePrefs: (prefs: VoicePreferences) => call<void>("save_voice_preferences", { prefs }),
  toggleFloating: () => call<boolean>("toggle_floating_window"),
  showMain: () => call<void>("show_main_window"),
};

export function onAgentEvent(handler: (e: AgentEvent) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(() => {});
  return listen<AgentEvent>("agent-event", (ev) => handler(ev.payload));
}

export async function sendMessageStream(
  content: string,
  conversationId: string | undefined,
  onToken: (tok: string) => void,
): Promise<{ conversation_id: string; reply: string }> {
  if (!isTauri()) {
    const reply = "Streaming preview: run the Tauri app for live provider responses.";
    onToken(reply);
    return { conversation_id: conversationId ?? "preview", reply };
  }
  const channel = new Channel<string>();
  channel.onmessage = onToken;
  return invoke("send_message_stream", {
    input: { conversation_id: conversationId ?? null, content },
    onToken: channel,
  });
}

export interface DiscoveredModel { id: string; provider: string; local: boolean; context_window: number | null; vision_detected: boolean; tool_calling_detected: boolean; streaming: boolean; }
export interface ModelConfigRecord { id: string; provider: string; model: string; endpoint: string | null; is_local: boolean; vision_detected: boolean; tool_calling_detected: boolean; context_window: number | null; is_default: boolean; }
export interface UiElementInfo { name: string; control_type: string; class_name: string; automation_id: string; enabled: boolean; offscreen: boolean; x: number; y: number; width: number; height: number; depth: number; patterns: string[]; }
export interface TextRegion { text: string; x: number; y: number; width: number; height: number; }
export interface BrowserWindowInfo { window: WindowInfo; browser: string; tab_title: string; address_text: string | null; }

export interface ConnectionTestResult {
  reachable: boolean;
  model_available: boolean | null;
  endpoint: string;
  latency_ms: number | null;
  error_kind: string | null;
  detail: string;
  troubleshooting: string;
}

export type AppResolution =
  | { kind: "running_window"; window_id: number; title: string; process_name: string }
  | { kind: "running_process"; pid: number; name: string }
  | { kind: "launch"; path: string; display_name: string; source: string }
  | { kind: "ambiguous"; candidates: { name: string; exe_path?: string; source: string }[] }
  | { kind: "not_found"; query: string };

export const localModels = {
  discover: (provider: string, endpoint: string | null, model: string | null) =>
    isTauri() ? invoke<DiscoveredModel[]>("discover_models", { provider, endpoint, model }) :
      Promise.resolve([
        { id: "Qwen2.5:7b", provider, local: true, context_window: null, vision_detected: false, tool_calling_detected: true, streaming: true },
        { id: "Qwen2.5-vl:7b", provider, local: true, context_window: null, vision_detected: true, tool_calling_detected: true, streaming: true },
      ] as DiscoveredModel[]),
  saveSelection: (input: { provider: string; model: string; endpoint: string | null; api_key: string | null }, vision: boolean, tools: boolean) =>
    call<unknown>("save_model_selection", { input, visionDetected: vision, toolCallingDetected: tools }),
  listConfigs: () => call<ModelConfigRecord[]>("list_model_configs"),
  inspectUi: () => call<UiElementInfo[]>("inspect_ui"),
  uiInvoke: (name: string) => call<string>("ui_invoke", { name }),
  uiSetValue: (name: string, value: string) => call<string>("ui_set_value", { name, value }),
  uiReadValue: (name: string) => call<string>("ui_read_value", { name }),
  ocrScreen: (monitor: number) => call<TextRegion[]>("ocr_screen", { monitor }),
  captureMonitor: (monitor: number) => call<string>("capture_monitor_preview", { monitor }),
  browserInfo: () => call<BrowserWindowInfo[]>("get_browser_info"),
  voiceState: () => call<{ state: string; muted: boolean; recording: boolean }>("get_voice_state"),
};
export async function connectionTest(
  provider: string,
  endpoint: string,
  model: string,
): Promise<ConnectionTestResult> {
  if (!isTauri()) {
    // Browser preview cannot reach the local runtime: report honestly
    // instead of faking success.
    return {
      reachable: false,
      model_available: null,
      endpoint,
      latency_ms: null,
      error_kind: "invalid_endpoint",
      detail:
        "Connection tests run in the Descent desktop app (this is the browser preview).",
      troubleshooting:
        "Open the installed Descent app, select the local runtime, then test again.",
    };
  }
  return invoke<ConnectionTestResult>("provider_connection_test", {
    provider,
    endpoint,
    model,
  });
}

export async function discoverApp(app: string): Promise<AppResolution> {
  if (!isTauri()) return { kind: "not_found", query: app };
  return invoke<AppResolution>("discover_app", { app });
}
