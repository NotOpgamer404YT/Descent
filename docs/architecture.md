# Architecture (Phase 0)

## Principles
Standalone-first: no Descent server, account or proxy. All AI traffic is direct from the desktop app to the user's chosen provider. Secrets never leave Rust.

## Crates
- `descent-core` — pure domain logic: username/endpoint/key validation and the `ProfileContext` that injects "The user's preferred name is …" into AI system prompts.
- `descent-storage` — SQLite (`rusqlite`, bundled) with `PRAGMA user_version` migrations for profile/provider_config/settings/conversations/messages/activity/tasks, plus a `CredentialStore` trait. Production uses `keyring` (Windows Credential Manager); tests use an in-memory store and assert keys never appear in the DB file.
- `descent-ai` — `AiClient` with per-provider auth, 30s timeouts, and mapped errors (401/403 → invalid key, 429 → rate limited, timeouts, provider errors). `test_connection` performs a real authenticated `GET /models`-style request; `chat` implements OpenAI-compatible, Anthropic and Gemini request/response shapes.
- `apps/desktop/src-tauri` — Tauri commands. The frontend receives `has_api_key: bool`, never a key. `save_provider_config` re-tests the connection before persisting.

## Data flow (setup)
Wizard (React) → Tauri command → validate (descent-core) → real provider request (descent-ai) → on success: config to SQLite, key to Credential Manager → `setup_completed` persisted, so restarts skip the wizard.

## Future phases
Computer control, screen understanding, OCR, voice, agent loop and plugins will build on `AiClient` + a new permissions/tools layer; they are out of scope for Phase 0.
