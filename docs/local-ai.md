# Local AI in Descent (Qwen, Ollama, LM Studio, llama.cpp)

Descent talks to local runtimes directly on your PC. No API key is needed, prompts stay on your machine, and Descent **never silently falls back to a cloud provider** — the Assistant header always shows `LOCAL` or `CLOUD` plus the exact model.

## Qwen via Ollama (recommended)
1. Install Ollama from ollama.com and keep it running.
2. Pull a model yourself (Descent never downloads weights): `ollama pull Qwen2.5:7b` (chat/agent), `ollama pull Qwen2.5-vl:7b` (vision), or `ollama pull Qwen3:8b`.
3. In Descent: Models → **Ollama (local)** → Discover models → Use. Or finish first-run setup choosing Ollama.

Defaults: endpoint `http://localhost:11434/v1`, model `Qwen2.5:7b`.

## LM Studio
Load a model in LM Studio, start the local server (default port 1234), then Models → **LM Studio (local)** → Discover → Use. Endpoint default `http://localhost:1234/v1`.

## llama.cpp
Start `llama-server -m <model.gguf>` (default port 8080), then Models → **llama.cpp (local)** → Discover → Use. Endpoint default `http://localhost:8080/v1`. You can point any of these at another machine on your LAN (private-IP http endpoints are allowed); public http endpoints are refused.

## Hardware expectations
- 7–8B Qwen models: comfortable on 16 GB RAM / any recent CPU, fast on a mid-range GPU.
- 14B+: 24–32 GB RAM recommended. VL (vision) variants are larger and slower.
- Local models may produce weaker agent plans than frontier cloud models; Descent's step approvals and verification stay on regardless.

## Capabilities
Vision/tool-calling chips are *detected* from model names where a runtime doesn't report them (`-vl` ⇒ vision; Qwen/Llama 3.1+/Mistral families ⇒ tool-style planning). Treat them as hints — if a model misbehaves on tool plans, use Chat mode or a stronger model.

## Cloud providers
OpenAI, Gemini, Anthropic, Groq and custom OpenAI-compatible endpoints work exactly as before, with keys in Windows Credential Manager.
