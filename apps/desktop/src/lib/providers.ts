import type { ProviderId } from "./api";
export interface ProviderInfo { id: ProviderId; name: string; description: string; defaultModel: string; models: string[]; }
export const PROVIDERS: ProviderInfo[] = [
  { id: "openai", name: "OpenAI", description: "GPT models from OpenAI. Requires an OpenAI platform API key.", defaultModel: "gpt-4o-mini", models: ["gpt-4o-mini", "gpt-4o", "gpt-4.1-mini"] },
  { id: "gemini", name: "Google Gemini", description: "Gemini models from Google AI Studio.", defaultModel: "gemini-2.0-flash", models: ["gemini-2.0-flash", "gemini-2.0-flash-lite", "gemini-1.5-pro"] },
  { id: "anthropic", name: "Anthropic", description: "Claude models from Anthropic.", defaultModel: "claude-3-5-haiku-latest", models: ["claude-3-5-haiku-latest", "claude-3-7-sonnet-latest"] },
  { id: "groq", name: "Groq", description: "Fast open-model inference on Groq.", defaultModel: "llama-3.3-70b-versatile", models: ["llama-3.3-70b-versatile", "llama-3.1-8b-instant"] },
  { id: "custom", name: "Custom (OpenAI-compatible)", description: "Any endpoint that speaks the OpenAI API — including local servers.", defaultModel: "", models: [] },
];
export const providerName = (id: ProviderId | null) => PROVIDERS.find((p) => p.id === id)?.name ?? "Not configured";
