//! Provider-independent AI client. Requests go directly from the user's
//! machine to the provider they chose — there is no Descent backend.

use descent_core::{validate_endpoint, ProviderId};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AiError {
    #[error("Network error: {0}")]
    Network(String),
    #[error("Request timed out. Check your connection and try again.")]
    Timeout,
    #[error("The provider rejected the API key (HTTP 401/403). Check the key and try again.")]
    InvalidApiKey,
    #[error("Rate limited by the provider (HTTP 429). Wait a moment and try again.")]
    RateLimited,
    #[error("Provider error (HTTP {status}): {message}")]
    Provider { status: u16, message: String },
    #[error("Invalid configuration: {0}")]
    Config(String),
    #[error("Cannot connect to {0}. The server may not be running, the endpoint/port may be wrong, or a firewall is blocking it.")]
    ConnectionRefused(String),
    #[error("The selected model '{model}' is not available on this server. Available models: {available}. Select one of these, or load/pull the model in your runtime first.")]
    ModelUnavailable { model: String, available: String },
    #[error("The server returned a malformed or unexpected response: {0}")]
    MalformedResponse(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSettings {
    pub provider: ProviderId,
    pub model: String,
    pub endpoint: Option<String>,
}

impl ProviderSettings {
    pub fn base_url(&self) -> Result<String, AiError> {
        match self.provider {
            ProviderId::Custom => {
                let ep = self.endpoint.clone().unwrap_or_default();
                let validated =
                    validate_endpoint(&ep).map_err(|e| AiError::Config(e.to_string()))?;
                Ok(normalize_openai_base(&validated))
            }
            _ => {
                let raw = self
                    .endpoint
                    .clone()
                    .filter(|e| !e.trim().is_empty())
                    .unwrap_or_else(|| {
                        self.provider
                            .default_endpoint()
                            .unwrap_or_default()
                            .to_string()
                    })
                    .trim_end_matches('/')
                    .to_string();
                Ok(match self.provider {
                    // Gemini's base already carries its version segment.
                    ProviderId::Gemini => raw,
                    ProviderId::Anthropic => {
                        // Anthropic serves versioned routes; a bare host
                        // needs /v1 appended, anything with a path is kept.
                        if has_url_path(&raw) {
                            raw
                        } else {
                            format!("{raw}/v1")
                        }
                    }
                    _ => normalize_openai_base(&raw),
                })
            }
        }
    }
    pub fn is_local(&self) -> bool {
        self.provider.is_local()
    }
    /// Local runtimes treat the endpoint as authoritative (they are usually
    /// user-configured ports), so endpoints are honoured for them as typed.
    pub fn effective_model(&self) -> String {
        if self.model.trim().is_empty() {
            self.provider.default_model().to_string()
        } else {
            self.model.trim().to_string()
        }
    }
}

/// Normalise an OpenAI-compatible base URL: users paste everything from
/// `http://localhost:11434` to `http://localhost:1234/v1/`. Requests are
/// built as `{base}/chat/completions`, so the base must end in `/v1`.
pub fn normalize_openai_base(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        return trimmed.to_string();
    }
    if has_url_path(trimmed) {
        // A custom path (e.g. a reverse-proxy prefix): respect it as-is.
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

fn has_url_path(url: &str) -> bool {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    after_scheme.contains('/')
}

pub fn model_supports_vision(settings: &ProviderSettings, explicit: Option<bool>) -> bool {
    if let Some(v) = explicit {
        return v;
    }
    capability_heuristics(&settings.effective_model()).0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalProbe {
    pub reachable: bool,
    pub endpoint: String,
    pub latency_ms: u128,
    pub models: Vec<String>,
    pub selected_model_available: Option<bool>,
    pub error: Option<String>,
    pub suggestion: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub message: String,
    pub latency_ms: u128,
}

pub struct AiClient {
    http: reqwest::Client,
}

impl Default for AiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AiClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .user_agent("Descent/0.1.0")
            .build()
            .expect("failed to build HTTP client");
        AiClient { http }
    }

    fn map_status(status: reqwest::StatusCode, body: String) -> AiError {
        let msg: String = body.chars().take(300).collect();
        match status.as_u16() {
            401 | 403 => AiError::InvalidApiKey,
            429 => AiError::RateLimited,
            s => AiError::Provider {
                status: s,
                message: msg,
            },
        }
    }

    async fn models_request(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
    ) -> Result<reqwest::Response, AiError> {
        let base = settings.base_url()?;
        // Every supported provider exposes an authenticated models listing.
        let url = format!("{base}/models");
        self.apply_auth(self.http.get(&url), settings, api_key)
            .send()
            .await
            .map_err(map_reqwest_err)
    }

    /// Performs a real authenticated request against the provider.
    /// The key is used in-memory only; it is never logged.
    pub async fn test_connection(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
    ) -> Result<ConnectionTestResult, AiError> {
        if !settings.is_local() && api_key.trim().len() < descent_core::MIN_API_KEY_LEN {
            return Err(AiError::Config(
                "API key looks too short to be valid.".into(),
            ));
        }
        let started = std::time::Instant::now();
        let resp = self.models_request(settings, api_key).await?;
        let latency_ms = started.elapsed().as_millis();
        let status = resp.status();
        if status.is_success() {
            Ok(ConnectionTestResult {
                ok: true,
                message: format!("Connected to {}.", settings.provider.display_name()),
                latency_ms,
            })
        } else {
            let body = resp.text().await.unwrap_or_default();
            Err(Self::map_status(status, body))
        }
    }

    /// Connection manager probe for local runtimes (also works for cloud):
    /// checks reachability, lists models and verifies the selected one.
    pub async fn probe_connection(&self, settings: &ProviderSettings, api_key: &str) -> LocalProbe {
        let endpoint = settings.base_url().unwrap_or_default();
        let started = std::time::Instant::now();
        let short = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .connect_timeout(Duration::from_secs(3))
            .build()
            .unwrap_or_else(|_| self.http.clone());
        let fail = |error: String, suggestion: &str| LocalProbe {
            reachable: false,
            endpoint: endpoint.clone(),
            latency_ms: started.elapsed().as_millis(),
            models: Vec::new(),
            selected_model_available: None,
            error: Some(error),
            suggestion: Some(suggestion.to_string()),
        };
        let resp = match self
            .apply_auth(short.get(format!("{endpoint}/models")), settings, api_key)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) if e.is_connect() || e.is_timeout() => {
                return fail(
                    format!("No server responded at {endpoint}."),
                    match settings.provider {
                        ProviderId::Ollama => "Start Ollama (it serves on port 11434 by default), or fix the endpoint in Models if you run it elsewhere.",
                        ProviderId::LmStudio => "Open LM Studio, load a model and start its local server (port 1234 by default).",
                        ProviderId::LlamaCpp => "Start llama-server with a model loaded (commonly port 8080, but check your launch command).",
                        _ => "Check the endpoint URL and your network connection.",
                    },
                );
            }
            Err(e) => return fail(e.to_string(), "Check the endpoint and try again."),
        };
        if !resp.status().is_success() {
            let status = resp.status();
            return fail(
                format!("Server at {endpoint} replied HTTP {status}."),
                "The server is up but rejected the models request — check the API key (cloud) or that this really is an OpenAI-compatible endpoint.",
            );
        }
        let parsed = resp.json::<serde_json::Value>().await;
        let models: Vec<String> = match &parsed {
            Ok(v) => v["data"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| m["id"].as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default(),
            Err(e) => {
                return fail(
                    format!("Malformed models response: {e}"),
                    "This endpoint does not look like an OpenAI-compatible server. Check for a missing /v1 or the wrong port.",
                )
            }
        };
        let selected = settings.effective_model();
        let selected_available = if models.is_empty() || selected.is_empty() {
            None
        } else {
            Some(models.iter().any(|m| m == &selected))
        };
        LocalProbe {
            reachable: true,
            endpoint,
            latency_ms: started.elapsed().as_millis(),
            models,
            selected_model_available: selected_available,
            error: None,
            suggestion: None,
        }
    }

    /// Preflight for local chat: never send a chat request into the void and
    /// never blame the chat endpoint for a server/model problem.
    async fn ensure_local_ready(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
    ) -> Result<(), AiError> {
        if !settings.is_local() {
            return Ok(());
        }
        let probe = self.probe_connection(settings, api_key).await;
        if !probe.reachable {
            return Err(AiError::ConnectionRefused(format!(
                "{} ({})",
                probe.endpoint,
                probe.error.unwrap_or_else(|| "unreachable".into())
            )));
        }
        if probe.selected_model_available == Some(false) {
            return Err(AiError::ModelUnavailable {
                model: settings.effective_model(),
                available: probe.models.join(", "),
            });
        }
        Ok(())
    }

    pub async fn chat(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        system_prompt: &str,
        history: &[ChatMessage],
    ) -> Result<String, AiError> {
        self.ensure_local_ready(settings, api_key).await?;
        let base = settings.base_url()?;
        let model = settings.effective_model();
        if model.is_empty() {
            return Err(AiError::Config("A model identifier is required.".into()));
        }
        let resp = match settings.provider {
            ProviderId::Anthropic => {
                let messages: Vec<_> = history
                    .iter()
                    .filter(|m| m.role != "system")
                    .map(|m| serde_json::json!({"role": m.role, "content": m.content}))
                    .collect();
                self.http
                    .post(format!("{base}/messages"))
                    .header("x-api-key", api_key)
                    .header("anthropic-version", "2023-06-01")
                    .json(&serde_json::json!({
                        "model": model, "max_tokens": 1024,
                        "system": system_prompt, "messages": messages
                    }))
                    .send()
                    .await
                    .map_err(map_reqwest_err)?
            }
            ProviderId::Gemini => {
                let contents: Vec<_> = history
                    .iter()
                    .filter(|m| m.role != "system")
                    .map(|m| {
                        serde_json::json!({
                            "role": if m.role == "assistant" { "model" } else { "user" },
                            "parts": [{"text": m.content}]
                        })
                    })
                    .collect();
                self.http
                    .post(format!("{base}/models/{model}:generateContent"))
                    .header("x-goog-api-key", api_key)
                    .json(&serde_json::json!({
                        "systemInstruction": {"parts": [{"text": system_prompt}]},
                        "contents": contents
                    }))
                    .send()
                    .await
                    .map_err(map_reqwest_err)?
            }
            _ => {
                // OpenAI, Groq and every OpenAI-compatible custom endpoint.
                let mut messages =
                    vec![serde_json::json!({"role":"system","content":system_prompt})];
                messages.extend(
                    history
                        .iter()
                        .map(|m| serde_json::json!({"role": m.role, "content": m.content})),
                );
                self.apply_auth(
                    self.http.post(format!("{base}/chat/completions")),
                    settings,
                    api_key,
                )
                .json(&serde_json::json!({"model": model, "messages": messages}))
                .send()
                .await
                .map_err(map_reqwest_err)?
            }
        };
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(Self::map_status(status, body));
        }
        let v: serde_json::Value = resp.json().await.map_err(map_reqwest_err)?;
        extract_text(settings.provider, &v).ok_or_else(|| AiError::Provider {
            status: 200,
            message: "Provider returned an unexpected response shape.".into(),
        })
    }
}

impl AiClient {
    /// Streaming chat. OpenAI-compatible providers stream real SSE tokens;
    /// Anthropic/Gemini fall back to one chunk (still delivered via on_token).
    pub async fn chat_stream(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        system_prompt: &str,
        history: &[ChatMessage],
        on_token: &mut (dyn FnMut(String) + Send),
    ) -> Result<String, AiError> {
        self.chat_stream_cancellable(settings, api_key, system_prompt, history, on_token, None)
            .await
    }

    pub async fn chat_stream_cancellable(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        system_prompt: &str,
        history: &[ChatMessage],
        on_token: &mut (dyn FnMut(String) + Send),
        cancel: Option<tokio_util::sync::CancellationToken>,
    ) -> Result<String, AiError> {
        self.ensure_local_ready(settings, api_key).await?;
        if matches!(
            settings.provider,
            ProviderId::Anthropic | ProviderId::Gemini
        ) {
            let full = self.chat(settings, api_key, system_prompt, history).await?;
            on_token(full.clone());
            return Ok(full);
        }
        use futures_util::StreamExt;
        let base = settings.base_url()?;
        let model = settings.effective_model();
        let mut messages = vec![serde_json::json!({"role":"system","content":system_prompt})];
        messages.extend(
            history
                .iter()
                .map(|m| serde_json::json!({"role": m.role, "content": m.content})),
        );
        let resp = self
            .http
            .post(format!("{base}/chat/completions"))
            .bearer_auth(api_key)
            .json(&serde_json::json!({"model": model, "messages": messages, "stream": true}))
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(Self::map_status(status, body));
        }
        let mut stream = resp.bytes_stream();
        let mut full = String::new();
        let mut buffer = String::new();
        loop {
            if let Some(token) = &cancel {
                if token.is_cancelled() {
                    return Err(AiError::Config("Streaming cancelled by the user.".into()));
                }
            }
            let chunk = match stream.next().await {
                Some(c) => c,
                None => break,
            };
            let chunk = chunk.map_err(map_reqwest_err)?;
            buffer.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(idx) = buffer.find('\n') {
                let line = buffer[..idx].trim().to_string();
                buffer.drain(..=idx);
                if let Some(data) = line.strip_prefix("data:") {
                    let data = data.trim();
                    if data == "[DONE]" {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(data) {
                        if let Some(tok) = v["choices"][0]["delta"]["content"].as_str() {
                            full.push_str(tok);
                            on_token(tok.to_string());
                        }
                    }
                }
            }
        }
        if full.is_empty() {
            return Err(AiError::Provider {
                status: 200,
                message: "Provider returned an empty stream.".into(),
            });
        }
        Ok(full)
    }

    /// Vision: send one screenshot (base64 PNG) plus a prompt. Screenshots are
    /// only sent when the caller (UI/agent) explicitly requests this.
    pub async fn chat_with_image(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        system_prompt: &str,
        prompt: &str,
        image_base64_png: &str,
    ) -> Result<String, AiError> {
        self.ensure_local_ready(settings, api_key).await?;
        if !model_supports_vision(settings, None) {
            return Err(AiError::Config(format!(
                "The selected model '{}' does not appear to support image input, so Descent will not send it a screenshot. Choose a vision model (e.g. a *-VL / llava model), or use OCR to read the screen as text.",
                settings.effective_model()
            )));
        }
        let base = settings.base_url()?;
        let model = settings.effective_model();
        let resp = match settings.provider {
            ProviderId::Anthropic => self.http.post(format!("{base}/messages"))
                .header("x-api-key", api_key).header("anthropic-version", "2023-06-01")
                .json(&serde_json::json!({"model": model, "max_tokens": 1024, "system": system_prompt,
                    "messages": [{"role":"user","content":[
                        {"type":"image","source":{"type":"base64","media_type":"image/png","data":image_base64_png}},
                        {"type":"text","text":prompt}]}]}))
                .send().await.map_err(map_reqwest_err)?,
            ProviderId::Gemini => self.http.post(format!("{base}/models/{model}:generateContent"))
                .header("x-goog-api-key", api_key)
                .json(&serde_json::json!({
                    "systemInstruction": {"parts":[{"text":system_prompt}]},
                    "contents":[{"role":"user","parts":[
                        {"text":prompt},
                        {"inline_data":{"mime_type":"image/png","data":image_base64_png}}]}]}))
                .send().await.map_err(map_reqwest_err)?,
            _ => self.apply_auth(self.http.post(format!("{base}/chat/completions")), settings, api_key)
                .json(&serde_json::json!({"model": model, "messages":[
                    {"role":"system","content":system_prompt},
                    {"role":"user","content":[
                        {"type":"text","text":prompt},
                        {"type":"image_url","image_url":{"url":format!("data:image/png;base64,{image_base64_png}")}}]}]}))
                .send().await.map_err(map_reqwest_err)?,
        };
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(Self::map_status(status, body));
        }
        let v: serde_json::Value = resp.json().await.map_err(map_reqwest_err)?;
        extract_text(settings.provider, &v).ok_or_else(|| AiError::Provider {
            status: 200,
            message: "Provider returned an unexpected vision response.".into(),
        })
    }

    /// Speech-to-text via a Whisper-compatible endpoint (OpenAI, Groq, custom).
    pub async fn transcribe_audio(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        wav_bytes: Vec<u8>,
    ) -> Result<String, AiError> {
        if matches!(
            settings.provider,
            ProviderId::Anthropic | ProviderId::Gemini
        ) {
            return Err(AiError::Config(format!(
                "{} does not offer a Whisper-compatible transcription endpoint in Descent yet. Configure OpenAI, Groq or a custom endpoint for voice input.",
                settings.provider.display_name()
            )));
        }
        let base = settings.base_url()?;
        let model = match settings.provider {
            ProviderId::Groq => "whisper-large-v3-turbo",
            _ => "whisper-1",
        };
        let part = reqwest::multipart::Part::bytes(wav_bytes)
            .file_name("descent-voice.wav")
            .mime_str("audio/wav")
            .map_err(|e| AiError::Network(e.to_string()))?;
        let form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("model", model.to_string());
        let resp = self
            .http
            .post(format!("{base}/audio/transcriptions"))
            .bearer_auth(api_key)
            .multipart(form)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(Self::map_status(status, body));
        }
        let v: serde_json::Value = resp.json().await.map_err(map_reqwest_err)?;
        v["text"]
            .as_str()
            .map(|s| s.to_string())
            .ok_or_else(|| AiError::Provider {
                status: 200,
                message: "Transcription response had no text.".into(),
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredModel {
    pub id: String,
    pub provider: ProviderId,
    pub local: bool,
    pub context_window: Option<u64>,
    /// Heuristic from the model name/family — not every model reports real
    /// capabilities, so these are labelled "detected" in the UI.
    pub vision_detected: bool,
    pub tool_calling_detected: bool,
    pub streaming: bool,
}

pub fn capability_heuristics(model_id: &str) -> (bool, bool) {
    let m = model_id.to_lowercase();
    let vision = m.contains("vl")
        || m.contains("vision")
        || m.contains("llava")
        || m.contains("moondream")
        || m.contains("minicpm-v")
        || m.contains("pixtral")
        || m.contains("gpt-4o")
        || m.contains("gemini")
        || m.contains("claude");
    let tools = m.contains("qwen")
        || m.contains("llama-3.1")
        || m.contains("llama-3.2")
        || m.contains("llama-3.3")
        || m.contains("llama3.1")
        || m.contains("llama3.2")
        || m.contains("llama3.3")
        || m.contains("mistral")
        || m.contains("command-r")
        || m.contains("gpt-4")
        || m.contains("gpt-5")
        || m.contains("gemini")
        || m.contains("claude");
    (vision, tools)
}

impl AiClient {
    fn apply_auth(
        &self,
        req: reqwest::RequestBuilder,
        settings: &ProviderSettings,
        api_key: &str,
    ) -> reqwest::RequestBuilder {
        // Local runtimes need no key; sending an empty bearer header breaks
        // some of them, so it is omitted entirely.
        if api_key.trim().is_empty() && settings.is_local() {
            return req;
        }
        match settings.provider {
            ProviderId::Anthropic => req
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01"),
            ProviderId::Gemini => req.header("x-goog-api-key", api_key),
            _ => req.bearer_auth(api_key),
        }
    }

    /// Discover models from the configured endpoint: the OpenAI-compatible
    /// `/models` listing for every runtime, enriched with Ollama's native
    /// `/api/tags` when the provider is Ollama.
    pub async fn discover_models(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
    ) -> Result<Vec<DiscoveredModel>, AiError> {
        let base = settings.base_url()?;
        let resp = self
            .apply_auth(self.http.get(format!("{base}/models")), settings, api_key)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            return Err(Self::map_status(status, body));
        }
        let v: serde_json::Value = resp.json().await.map_err(map_reqwest_err)?;
        let mut models: Vec<DiscoveredModel> = v["data"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m["id"].as_str().map(|s| s.to_string()))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
            .into_iter()
            .map(|id| {
                let (vision_detected, tool_calling_detected) = capability_heuristics(&id);
                DiscoveredModel {
                    id,
                    provider: settings.provider,
                    local: settings.is_local(),
                    context_window: None,
                    vision_detected,
                    tool_calling_detected,
                    streaming: true,
                }
            })
            .collect();

        if settings.provider == ProviderId::Ollama {
            // Ollama's native API reports family/context details.
            let native = base.trim_end_matches("/v1");
            if let Ok(resp) = self.http.get(format!("{native}/api/tags")).send().await {
                if resp.status().is_success() {
                    if let Ok(tags) = resp.json::<serde_json::Value>().await {
                        if let Some(arr) = tags["models"].as_array() {
                            let known: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
                            for entry in arr {
                                if let Some(name) = entry["name"].as_str() {
                                    if !known.iter().any(|k| k == name) {
                                        let (vision_detected, tool_calling_detected) =
                                            capability_heuristics(name);
                                        models.push(DiscoveredModel {
                                            id: name.to_string(),
                                            provider: settings.provider,
                                            local: true,
                                            context_window: None,
                                            vision_detected,
                                            tool_calling_detected,
                                            streaming: true,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }
}

fn extract_text(provider: ProviderId, v: &serde_json::Value) -> Option<String> {
    match provider {
        ProviderId::Anthropic => v["content"]
            .as_array()?
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("")
            .into(),
        ProviderId::Gemini => v["candidates"][0]["content"]["parts"][0]["text"]
            .as_str()
            .map(|s| s.to_string()),
        _ => v["choices"][0]["message"]["content"]
            .as_str()
            .map(|s| s.to_string()),
    }
    .filter(|s: &String| !s.is_empty())
}

fn map_reqwest_err(e: reqwest::Error) -> AiError {
    if e.is_timeout() {
        AiError::Timeout
    } else if e.is_connect() {
        AiError::ConnectionRefused(e.to_string())
    } else {
        AiError::Network(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn settings(provider: ProviderId) -> ProviderSettings {
        ProviderSettings {
            provider,
            model: String::new(),
            endpoint: None,
        }
    }

    #[test]
    fn defaults_and_custom_endpoint_validation() {
        assert_eq!(
            settings(ProviderId::Openai).effective_model(),
            "gpt-4o-mini"
        );
        assert_eq!(
            settings(ProviderId::Openai).base_url().unwrap(),
            "https://api.openai.com/v1"
        );
        let custom = ProviderSettings {
            provider: ProviderId::Custom,
            model: "llama3".into(),
            endpoint: Some("http://example.com/v1".into()),
        };
        assert!(custom.base_url().is_err());
    }

    #[test]
    fn status_mapping() {
        assert!(matches!(
            AiClient::map_status(reqwest::StatusCode::UNAUTHORIZED, "bad".into()),
            AiError::InvalidApiKey
        ));
        assert!(matches!(
            AiClient::map_status(reqwest::StatusCode::TOO_MANY_REQUESTS, String::new()),
            AiError::RateLimited
        ));
    }

    #[test]
    fn extracts_text_shapes() {
        let v = serde_json::json!({"choices":[{"message":{"content":"hi"}}]});
        assert_eq!(extract_text(ProviderId::Openai, &v).as_deref(), Some("hi"));
        let v = serde_json::json!({"content":[{"text":"a"},{"text":"b"}]});
        assert_eq!(
            extract_text(ProviderId::Anthropic, &v).as_deref(),
            Some("ab")
        );
        let v = serde_json::json!({"candidates":[{"content":{"parts":[{"text":"hey"}]}}]});
        assert_eq!(extract_text(ProviderId::Gemini, &v).as_deref(), Some("hey"));
    }

    /// Mock provider: a one-shot local HTTP server returning a canned response.
    fn mock_server(body: &'static str, status: u16) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        format!("http://127.0.0.1:{}/v1", addr.port())
    }

    #[test]
    fn endpoint_normalization_and_vision_detection() {
        assert_eq!(
            normalize_openai_base("http://localhost:11434"),
            "http://localhost:11434/v1"
        );
        assert_eq!(
            normalize_openai_base("http://localhost:1234/v1/"),
            "http://localhost:1234/v1"
        );
        assert_eq!(
            normalize_openai_base("https://api.groq.com/openai/v1"),
            "https://api.groq.com/openai/v1"
        );
        let text_only = ProviderSettings {
            provider: ProviderId::Ollama,
            model: "Qwen2.5:7b".into(),
            endpoint: None,
        };
        assert!(!model_supports_vision(&text_only, None));
        let vl = ProviderSettings {
            provider: ProviderId::Ollama,
            model: "Qwen2.5-vl:7b".into(),
            endpoint: None,
        };
        assert!(model_supports_vision(&vl, None));
        // base_url adds /v1 for bare local endpoints
        let bare = ProviderSettings {
            provider: ProviderId::LmStudio,
            model: "m".into(),
            endpoint: Some("http://localhost:1234".into()),
        };
        assert_eq!(bare.base_url().unwrap(), "http://localhost:1234/v1");
    }

    #[tokio::test]
    async fn probe_reports_unreachable_and_model_unavailable() {
        // Nothing listens here: connection refused must be classified, not a raw network error.
        let s = ProviderSettings {
            provider: ProviderId::LlamaCpp,
            model: "my-model".into(),
            endpoint: Some("http://127.0.0.1:9/v1".into()),
        };
        let probe = AiClient::new().probe_connection(&s, "").await;
        assert!(!probe.reachable);
        assert!(probe.suggestion.unwrap().contains("llama-server"));

        let url = mock_server("{\"data\":[{\"id\":\"other-model\"}]}", 200);
        let s2 = ProviderSettings {
            provider: ProviderId::Ollama,
            model: "missing-model".into(),
            endpoint: Some(url),
        };
        let err = AiClient::new()
            .chat(
                &s2,
                "",
                "sys",
                &[ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AiError::ModelUnavailable { .. }), "{err}");
    }

    #[test]
    fn local_providers_need_no_key_and_qwen_heuristics() {
        let s = ProviderSettings {
            provider: ProviderId::Ollama,
            model: String::new(),
            endpoint: None,
        };
        assert!(s.is_local());
        assert_eq!(s.effective_model(), "Qwen2.5:7b");
        assert_eq!(s.base_url().unwrap(), "http://localhost:11434/v1");
        let (vision, tools) = capability_heuristics("Qwen2.5-vl:7b");
        assert!(vision && tools);
        let (vision, tools) = capability_heuristics("Qwen2.5:7b");
        assert!(!vision && tools);
        let cloud = ProviderSettings {
            provider: ProviderId::Openai,
            model: String::new(),
            endpoint: None,
        };
        assert!(!cloud.is_local());
    }

    #[tokio::test]
    async fn discover_models_against_mock_ollama() {
        let url = mock_server(
            "{\"data\":[{\"id\":\"Qwen2.5:7b\"},{\"id\":\"llama3.2:3b\"}]}",
            200,
        );
        let s = ProviderSettings {
            provider: ProviderId::Ollama,
            model: String::new(),
            endpoint: Some(url),
        };
        let models = AiClient::new().discover_models(&s, "").await.unwrap();
        assert_eq!(models.len(), 2);
        assert!(models.iter().all(|m| m.local));
        assert!(
            models
                .iter()
                .find(|m| m.id == "Qwen2.5:7b")
                .unwrap()
                .tool_calling_detected
        );
    }

    #[tokio::test]
    async fn connection_test_against_mock_succeeds_and_rejects() {
        let url = mock_server("{\"data\":[]}", 200);
        // Custom endpoints may be http only for localhost — the mock qualifies.
        let s = ProviderSettings {
            provider: ProviderId::Custom,
            model: "m".into(),
            endpoint: Some(url),
        };
        let r = AiClient::new()
            .test_connection(&s, "sk-test-123456")
            .await
            .unwrap();
        assert!(r.ok);

        let url = mock_server("{\"error\":\"bad key\"}", 401);
        let s = ProviderSettings {
            provider: ProviderId::Custom,
            model: "m".into(),
            endpoint: Some(url),
        };
        let err = AiClient::new()
            .test_connection(&s, "sk-test-123456")
            .await
            .unwrap_err();
        assert!(matches!(err, AiError::InvalidApiKey), "{err}");
    }
}
