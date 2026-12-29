import { invoke } from "@tauri-apps/api/core";

export type ProviderId = "openai" | "gemini" | "anthropic" | "groq" | "custom" | "ollama" | "lmstudio" | "llamacpp";

export interface SetupState {
  setup_completed: boolean;
  username: string;
  provider: ProviderId | null;
  model: string;
  endpoint: string | null;
  has_api_key: boolean;
  is_local: boolean;
  ai_configured: boolean;
  ai_skipped: boolean;
}
export interface ConnectionTestResult { ok: boolean; message: string; latency_ms: number; }
export interface ProviderInput { provider: ProviderId; model: string; endpoint: string | null; api_key: string | null; }
export interface ActivityEntry { id: string; kind: string; detail: string; created_at: string; }
export interface Conversation { id: string; title: string; created_at: string; updated_at: string; }
export interface Message { id: string; conversation_id: string; role: string; content: string; created_at: string; }

export const isTauri = () => "__TAURI_INTERNALS__" in window;

/** Browser-preview fallback so the UI can be reviewed without the Rust shell.
 *  In the real app every call goes to Rust; secrets never touch this layer. */
const mockState: SetupState = {
  setup_completed: false, username: "", provider: null, model: "",
  endpoint: null, has_api_key: false, is_local: false, ai_configured: false, ai_skipped: false,
};

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (isTauri()) return invoke<T>(cmd, args);
  // Dev-preview mocks (used only outside Tauri, e.g. `npm run dev` in a browser)
  switch (cmd) {
    case "get_setup_state": return structuredClone(mockState) as T;
    case "save_username": mockState.username = String(args?.username ?? "").trim(); return structuredClone(mockState) as T;
    case "test_provider_connection": return { ok: true, message: "Connected (browser preview mock).", latency_ms: 42 } as T;
    case "save_provider_config": {
      const i = args?.input as ProviderInput;
      mockState.provider = i.provider; mockState.model = i.model; mockState.endpoint = i.endpoint;
      mockState.has_api_key = !!i.api_key; mockState.is_local = ["ollama", "lmstudio", "llamacpp"].includes(i.provider);
      mockState.ai_configured = true; return structuredClone(mockState) as T;
    }
    case "complete_setup": mockState.setup_completed = true; mockState.ai_skipped = Boolean(args?.skippedAi); return structuredClone(mockState) as T;
    case "delete_api_key": mockState.has_api_key = false; mockState.ai_configured = false; return structuredClone(mockState) as T;
    case "list_activity": return [] as T;
    case "list_conversations": return [] as T;
    case "list_messages": return [] as T;
    case "send_message": return { conversation_id: "preview", reply: "This is the browser preview — run the Tauri app for real provider replies." } as T;
    default: throw new Error(`Unknown command ${cmd}`);
  }
}

export const api = {
  getSetupState: () => call<SetupState>("get_setup_state"),
  saveUsername: (username: string) => call<SetupState>("save_username", { username }),
  testConnection: (input: ProviderInput) => call<ConnectionTestResult>("test_provider_connection", { input }),
  saveProvider: (input: ProviderInput) => call<SetupState>("save_provider_config", { input }),
  deleteApiKey: (provider: ProviderId) => call<SetupState>("delete_api_key", { provider }),
  completeSetup: (skippedAi: boolean) => call<SetupState>("complete_setup", { skippedAi }),
  listActivity: () => call<ActivityEntry[]>("list_activity", { limit: 50 }),
  listConversations: () => call<Conversation[]>("list_conversations"),
  listMessages: (conversationId: string) => call<Message[]>("list_messages", { conversationId }),
  sendMessage: (content: string, conversationId?: string) =>
    call<{ conversation_id: string; reply: string }>("send_message", { input: { conversation_id: conversationId ?? null, content } }),
};
