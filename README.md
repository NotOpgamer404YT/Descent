# Descent

**Your computer. Your AI. Your control.**

Descent is an open-source AI desktop agent for Windows 10/11 (x86_64), built with Rust, Tauri 2, React, TypeScript and Microsoft Fluent UI.

Descent is a **standalone application**. There is no Descent backend, hosted database, account, VPS, subscription server or API proxy. You bring your own AI API key, Descent talks directly from your PC to the provider you choose, and everything personal stays on your machine.

## Download & install

1. Go to [GitHub Releases](../../releases) and download the NSIS installer (`Descent_*_x64-setup.exe`).
2. Run it (no internet connection is needed to install; internet is only needed for cloud AI requests).
3. Launch Descent from the Start Menu and complete the first-run setup.

## First-run setup

1. **Welcome** — what Descent does and doesn't do.
2. **Your name** — what Descent should call you (stored locally, used to personalise AI replies).
3. **AI provider** — OpenAI, Google Gemini, Anthropic, Groq, or a custom OpenAI-compatible endpoint.
4. **API key** — verified with a real request to your provider, then stored in **Windows Credential Manager** (never in plain text, never shown again).
5. **Finish** — review and launch.

You may skip AI configuration; the app then clearly shows that AI features are unavailable until you add a key in Settings.

## Security model

- API keys live only in the OS credential manager, are retrieved only by Rust, and are never exposed to the React frontend or logged.
- Profile, settings, conversations and activity live in a local SQLite database (`%APPDATA%\com.descent.desktop\descent.db`).
- No telemetry, no mandatory external services. See [SECURITY.md](SECURITY.md).

## Development

Prerequisites (Windows): Rust stable (MSVC), Node.js 20, WebView2.

```sh
cd apps/desktop
npm install
npm run tauri dev      # develop
npm run tauri build    # produce NSIS/MSI installers under target/release/bundle
```

Checks: `cargo fmt --check`, `cargo clippy --workspace`, `cargo test --workspace`, `npm run typecheck`, `npm run test`, `npm run build`.

## Repository layout

```
apps/desktop/          React + TypeScript frontend and the Tauri 2 application
  src/                 Pages, setup wizard, API bridge
  src-tauri/           Rust commands, Tauri config, capabilities, icons
crates/
  descent-core/        Domain types, username/endpoint/key validation, profile context
  descent-storage/     SQLite migrations/storage + OS credential-manager access
  descent-ai/          Provider abstraction (OpenAI, Gemini, Anthropic, Groq, custom)
docs/                  Architecture and development notes
.github/workflows/     Windows build & release pipeline
```

`descent-permissions` / `descent-tools` will be introduced when computer-control features land (a later phase); they are intentionally not empty placeholders today.

## Status

Phase 0 (foundation): desktop app, first-run wizard, secure credential storage, local SQLite, provider connectivity and chat, Windows installer pipeline.

Phase 1: streaming chat, agent planning/execution with a permission & approval engine, Windows mouse/keyboard/window control, consent-gated screen vision, push-to-talk voice input (Whisper-compatible) and native speech output, Tasks/Computer UI, floating assistant. See [docs/phase1.md](docs/phase1.md).

**v0.3.0:** custom Descent logo; **local AI** — Ollama / LM Studio / llama.cpp including Alibaba **Qwen 2.5/3** (no API key, never silently falls back to cloud), unified model discovery/switching; real Windows **UI Automation** tree inspection & control; real on-device **OCR** (Windows.Media.Ocr); browser detection; multi-monitor capture; task recovery (interrupted tasks are closed for review, never blindly resumed); design-system UI refresh. Local AI guide: [docs/local-ai.md](docs/local-ai.md) · Troubleshooting: [docs/troubleshooting.md](docs/troubleshooting.md)

Phase 1: Will be implemented soon

## License

Apache-2.0 — see [LICENSE](LICENSE).
