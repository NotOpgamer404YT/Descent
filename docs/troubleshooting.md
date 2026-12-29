# Troubleshooting

- **"Could not reach Ollama…"** — Is the runtime running? Ollama listens on 11434, LM Studio's server on 1234, llama-server on 8080. Descent does not start runtimes or download models for you.
- **No models found** — Load/pull a model in the runtime first, then Discover again.
- **Vision answers are wrong/unavailable** — Use a vision model (e.g. `Qwen2.5-vl`), confirm the Assistant header shows the right model, and remember cloud vision sends the screenshot to that provider.
- **UI Automation shows nothing** — Some apps expose no accessibility tree. Descent says so; use `see_screen`/OCR instead.
- **OCR says no language pack** — Install an OCR language in Windows Settings (Time & language → Language) for Windows.Media.Ocr.
- **Voice transcription rejected** — Ollama/LM Studio/llama.cpp/Anthropic/Gemini have no Whisper-compatible endpoint in Descent; configure OpenAI/Groq/custom for voice input, or type instead.
- **A task is stuck after a crash** — On startup Descent closes interrupted tasks as *failed (interrupted)* rather than resuming them; review the recorded steps and use "Retry as a fresh task".
- **Emergency stop active** — Computer page → Resume automation.
