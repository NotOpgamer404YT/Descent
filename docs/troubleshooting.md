# Troubleshooting

- **"Could not reach Ollama…"** — Is the runtime running? Ollama listens on 11434, LM Studio's server on 1234, llama-server on 8080. Descent does not start runtimes or download models for you.
- **No models found** — Load/pull a model in the runtime first, then Discover again.
- **Vision answers are wrong/unavailable** — Use a vision model (e.g. `Qwen2.5-vl`), confirm the Assistant header shows the right model, and remember cloud vision sends the screenshot to that provider.
- **UI Automation shows nothing** — Some apps expose no accessibility tree. Descent says so; use `see_screen`/OCR instead.
- **OCR says no language pack** — Install an OCR language in Windows Settings (Time & language → Language) for Windows.Media.Ocr.
- **Voice transcription rejected** — Ollama/LM Studio/llama.cpp/Anthropic/Gemini have no Whisper-compatible endpoint in Descent; configure OpenAI/Groq/custom for voice input, or type instead.
- **A task is stuck after a crash** — On startup Descent closes interrupted tasks as *failed (interrupted)* rather than resuming them; review the recorded steps and use "Retry as a fresh task".
- **Emergency stop active** — Computer page → Resume automation.

## Critical fixes update

**"Network error … localhost:8080/v1/chat/completions" (fixed).** Three causes: (1) switching providers in Settings kept the previous provider's endpoint, (2) a bare `host:port` endpoint was used verbatim instead of the OpenAI-compatible `/v1` base, and (3) no check ran before sending chat, so a stopped server surfaced as a raw network error. Now: each provider switch resets the endpoint to that runtime's default; endpoints are normalised; every local chat/stream/vision call first probes the server (Models → **Test connection** shows server status, endpoint, model availability, latency, the exact error type and how to fix it). Descent never falls back to a cloud provider when a local one fails.

**"Open Discord" said `discord.exe not found` (fixed).** Descent no longer guesses executable names. It checks running windows and processes first (a running Discord is focused, never relaunched), then installed apps from the registry, Start Menu and desktop shortcuts, then built-in aliases (`dc` → Discord). If several apps match, it asks; if none match, it says so. Model-supplied file paths are refused — only paths Descent discovered and verified are launched.

**"What is on my screen?" (fixed).** The pipeline is permission → capture (active window by default) → vision-capable model. Text-only models never receive the screenshot: Descent explains that and offers an on-device OCR summary instead. No screenshot is uploaded anywhere without that flow.
