# Phase 1 — AI intelligence, voice, vision & desktop automation

## New crates
- `descent-permissions` — capability/category policy engine. Consequential actions (send message, publish, email, delete file, install, purchase, submit form, financial) ALWAYS require human approval; a Deny can never be overridden by the model; a global emergency stop blocks everything.
- `descent-automation` — Windows computer control: window enumeration/foreground (Win32), monitors & screenshots (xcap), mouse/keyboard (enigo SendInput), validated app launching (no shell), polite WM_CLOSE. A `RecordingAutomation` mock verifies logic without touching a real desktop.
- `descent-vision` — consent-gated screenshots (single-capture grants expire in 2 min), DPI/multi-monitor coordinate mapping, vision-model Q&A, OCR as an honest pluggable interface (no engine bundled in this build).
- `descent-voice` — push-to-talk mic capture (cpal/WASAPI), in-memory WAV, Whisper-compatible transcription via `descent-ai`, native TTS (`tts`/SAPI) with rate + stop, explicit voice state machine, mute, wake-word interface prepared but disabled (no always-on recording).
- `descent-agent` — typed plans/tasks, AI planner (strict JSON over registered tools, unknown tools rejected, 25-step cap) + deterministic "open X" heuristic, executor with permission gate → approval → execute → record, pause/resume/cancel via `RunControl` + Tokio cancellation, one retry for retry-safe tools, SQLite persistence.

## Flow
Instruction (text or voice) → plan → per-step permission decision → approval card when required → tool execution with post-action verification where observable → events streamed to the UI (`agent-event`) → completion report distinguishes verified vs unverified steps.

## Instagram-style messaging, safely
`prepare_message` refuses ambiguous/absent recipients; `send_prepared_message` is a consequential capability (always approval), re-verifies the active window title matches the recipient, types, and presses Enter. CAPTCHA/MFA are never bypassed.

## Data
Migration v2 adds `agent_tasks`, `task_steps`, `tool_executions`, `automation_permissions`, `voice_preferences` to the existing Phase 0 database. API keys remain only in Windows Credential Manager. Screenshots/recordings are not persisted by default.

## Honest limitations
- OCR engine not bundled (interface + honest error; vision models cover screenshots).
- Transcription needs an OpenAI/Groq/custom Whisper-compatible endpoint (Anthropic/Gemini return a clear error).
- Real-desktop automation tests are mock-based in CI (a CI runner cannot have its mouse driven meaningfully); live behaviour needs a human Windows smoke test.
- UI Automation (accessibility tree) is represented by window/title observation today; deep UIA tree inspection is future work — visual + title verification is the current fallback, as designed.
