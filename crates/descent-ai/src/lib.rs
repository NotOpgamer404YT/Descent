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
                validate_endpoint(&ep).map_err(|e| AiError::Config(e.to_string()))
            }
            _ => Ok(self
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
                .to_string()),
        }
    }
    pub fn effective_model(&self) -> String {
        if self.model.trim().is_empty() {
            self.provider.default_model().to_string()
        } else {
            self.model.trim().to_string()
        }
    }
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
        let mut req = self.http.get(&url);
        req = match settings.provider {
            ProviderId::Anthropic => req
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01"),
            ProviderId::Gemini => req.header("x-goog-api-key", api_key),
            _ => req.bearer_auth(api_key),
        };
        req.send().await.map_err(map_reqwest_err)
    }

    /// Performs a real authenticated request against the provider.
    /// The key is used in-memory only; it is never logged.
    pub async fn test_connection(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
    ) -> Result<ConnectionTestResult, AiError> {
        if api_key.trim().len() < descent_core::MIN_API_KEY_LEN {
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

    pub async fn chat(
        &self,
        settings: &ProviderSettings,
        api_key: &str,
        system_prompt: &str,
        history: &[ChatMessage],
    ) -> Result<String, AiError> {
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
                self.http
                    .post(format!("{base}/chat/completions"))
                    .bearer_auth(api_key)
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
        while let Some(chunk) = stream.next().await {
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
            _ => self.http.post(format!("{base}/chat/completions"))
                .bearer_auth(api_key)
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
