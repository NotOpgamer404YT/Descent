import type { ProviderId } from "./api";
export interface ProviderInfo { id: ProviderId; name: string; description: string; defaultModel: string; models: string[]; local: boolean; defaultEndpoint?: string; }
export const PROVIDERS: ProviderInfo[] = [
  { id: "openai", name: "OpenAI", description: "GPT models from OpenAI. Requires an OpenAI platform API key.", defaultModel: "gpt-4o-mini", models: ["gpt-4o-mini", "gpt-4o", "gpt-4.1-mini"], local: false },
  { id: "gemini", name: "Google Gemini", description: "Gemini models from Google AI Studio.", defaultModel: "gemini-2.0-flash", models: ["gemini-2.0-flash", "gemini-2.0-flash-lite", "gemini-1.5-pro"], local: false },
  { id: "anthropic", name: "Anthropic", description: "Claude models from Anthropic.", defaultModel: "claude-3-5-haiku-latest", models: ["claude-3-5-haiku-latest", "claude-3-7-sonnet-latest"], local: false },
  { id: "groq", name: "Groq", description: "Fast open-model inference on Groq.", defaultModel: "llama-3.3-70b-versatile", models: ["llama-3.3-70b-versatile", "llama-3.1-8b-instant"], local: false },
  { id: "custom", name: "Custom (OpenAI-compatible)", description: "Any endpoint that speaks the OpenAI API — including local servers.", defaultModel: "", models: [], local: false },
  { id: "ollama", name: "Ollama (local)", description: "Run models on your own PC with Ollama. No API key; Qwen 2.5/3 recommended. Nothing leaves this machine.", defaultModel: "Qwen2.5:7b", models: ["Qwen2.5:7b", "Qwen2.5:14b", "Qwen3:8b", "llama3.2:3b"], local: true, defaultEndpoint: "http://localhost:11434/v1" },
  { id: "lmstudio", name: "LM Studio (local)", description: "Models served by LM Studio's local OpenAI-compatible server. No API key.", defaultModel: "Qwen2.5-7b-instruct", models: [], local: true, defaultEndpoint: "http://localhost:1234/v1" },
  { id: "llamacpp", name: "llama.cpp (local)", description: "Models served by llama.cpp's server (llama-server). No API key.", defaultModel: "", models: [], local: true, defaultEndpoint: "http://localhost:8080/v1" },
];
export const providerName = (id: ProviderId | null) => PROVIDERS.find((p) => p.id === id)?.name ?? "Not configured";
