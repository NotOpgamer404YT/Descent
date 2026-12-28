//! Core domain types for Descent: user profile, provider identity and validation.
//! No I/O lives here, which keeps the rules trivially unit-testable.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_USERNAME_LEN: usize = 40;
pub const MIN_API_KEY_LEN: usize = 8;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("Username must not be empty.")]
    EmptyUsername,
    #[error("Username must be {MAX_USERNAME_LEN} characters or fewer.")]
    UsernameTooLong,
    #[error("Username contains characters that are not allowed.")]
    UsernameInvalidChars,
    #[error("API key looks too short to be valid.")]
    ApiKeyTooShort,
    #[error("Custom providers require an http(s) API endpoint.")]
    InvalidEndpoint,
    #[error("A model identifier is required.")]
    MissingModel,
}

pub fn validate_username(raw: &str) -> Result<String, ValidationError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ValidationError::EmptyUsername);
    }
    if name.chars().count() > MAX_USERNAME_LEN {
        return Err(ValidationError::UsernameTooLong);
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(ValidationError::UsernameInvalidChars);
    }
    Ok(name.to_string())
}

pub fn validate_api_key(raw: &str) -> Result<String, ValidationError> {
    let key = raw.trim();
    if key.len() < MIN_API_KEY_LEN {
        return Err(ValidationError::ApiKeyTooShort);
    }
    Ok(key.to_string())
}

pub fn validate_endpoint(raw: &str) -> Result<String, ValidationError> {
    let ep = raw.trim().trim_end_matches('/');
    if !(ep.starts_with("https://")
        || ep.starts_with("http://localhost")
        || ep.starts_with("http://127.0.0.1"))
    {
        return Err(ValidationError::InvalidEndpoint);
    }
    Ok(ep.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Openai,
    Gemini,
    Anthropic,
    Groq,
    Custom,
}

impl ProviderId {
    pub fn display_name(&self) -> &'static str {
        match self {
            ProviderId::Openai => "OpenAI",
            ProviderId::Gemini => "Google Gemini",
            ProviderId::Anthropic => "Anthropic",
            ProviderId::Groq => "Groq",
            ProviderId::Custom => "Custom (OpenAI-compatible)",
        }
    }
    pub fn default_model(&self) -> &'static str {
        match self {
            ProviderId::Openai => "gpt-4o-mini",
            ProviderId::Gemini => "gemini-2.0-flash",
            ProviderId::Anthropic => "claude-3-5-haiku-latest",
            ProviderId::Groq => "llama-3.3-70b-versatile",
            ProviderId::Custom => "",
        }
    }
    pub fn default_endpoint(&self) -> Option<&'static str> {
        match self {
            ProviderId::Openai => Some("https://api.openai.com/v1"),
            ProviderId::Gemini => Some("https://generativelanguage.googleapis.com/v1beta"),
            ProviderId::Anthropic => Some("https://api.anthropic.com/v1"),
            ProviderId::Groq => Some("https://api.groq.com/openai/v1"),
            ProviderId::Custom => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserProfile {
    pub username: String,
    pub setup_completed: bool,
}

/// Safe, minimal context handed to the AI engine. Contains only data the user
/// explicitly provided for this purpose — never unrelated personal data.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileContext {
    pub preferred_name: String,
    pub provider: Option<ProviderId>,
    pub setup_completed: bool,
}

impl ProfileContext {
    pub fn system_prompt_fragment(&self) -> String {
        format!(
            "The user's preferred name is {}. Address them by this name when natural.",
            self.preferred_name
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trims_and_accepts_username() {
        assert_eq!(validate_username("  Naaz  ").unwrap(), "Naaz");
        assert_eq!(validate_username("Developer404").unwrap(), "Developer404");
    }
    #[test]
    fn rejects_empty_and_long_usernames() {
        assert_eq!(
            validate_username("   "),
            Err(ValidationError::EmptyUsername)
        );
        assert_eq!(
            validate_username(&"a".repeat(41)),
            Err(ValidationError::UsernameTooLong)
        );
    }
    #[test]
    fn endpoint_requires_https_except_localhost() {
        assert!(validate_endpoint("http://127.0.0.1:8080/v1").is_ok());
        assert!(validate_endpoint("https://example.com/v1").is_ok());
        assert!(validate_endpoint("http://localhost:11434/v1").is_ok());
        assert_eq!(
            validate_endpoint("http://example.com/v1"),
            Err(ValidationError::InvalidEndpoint)
        );
    }
    #[test]
    fn context_fragment_uses_name() {
        let ctx = ProfileContext {
            preferred_name: "Naaz".into(),
            provider: Some(ProviderId::Openai),
            setup_completed: true,
        };
        assert!(ctx.system_prompt_fragment().contains("Naaz"));
    }
}
