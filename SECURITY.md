# Security Policy

## Reporting a vulnerability
Please report vulnerabilities privately via GitHub Security Advisories on this repository. Do not open a public issue for credential-handling or code-execution flaws.

## Descent's security model
- **No Descent backend.** The app never sends data to Descent-operated infrastructure (there is none).
- **API keys** are stored via the `keyring` crate in the OS credential manager (Windows Credential Manager on Windows), retrieved only in Rust, never returned to the frontend, never written to SQLite/files, and never logged.
- **Local data** (username, provider choice, settings, conversations, activity) is stored in a local SQLite database in the app data directory.
- **Provider traffic** goes directly from the user's machine to the provider endpoint the user configured (HTTPS required, except `http://localhost` for local model servers).
- **Tauri surface** is restricted (`core:default` capability only; no shell/fs/http plugins exposed to the frontend). Only allow-listed settings keys are writable from the UI.
- No telemetry is collected.

## Supported versions
Only the latest release is supported during Phase 0.
