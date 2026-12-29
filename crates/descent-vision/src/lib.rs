//! Vision: screenshots, coordinate mapping and (pluggable) OCR.
//!
//! Consent model: a screenshot may only be analysed after the caller hands
//! over a `ConsentGrant` created from an explicit user action in the UI.
//! Screenshots live in memory; nothing here writes them to disk.

pub mod ocr_windows;
pub use ocr_windows::WindowsOcrEngine;

use descent_ai::{AiClient, ProviderSettings};
use descent_automation::{ComputerControl, MonitorInfo};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VisionError {
    #[error("Screenshot analysis requires explicit user consent.")]
    ConsentRequired,
    #[error("Automation error: {0}")]
    Automation(String),
    #[error("AI error: {0}")]
    Ai(String),
    #[error("OCR is not available: {0}")]
    OcrUnavailable(String),
}

/// Proof of an explicit, recent user consent to capture/analyse the screen.
/// Constructed only by the desktop layer in response to a user click or an
/// approved agent step.
#[derive(Debug, Clone)]
pub struct ConsentGrant {
    pub approved_at_unix: i64,
    pub scope: ConsentScope,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsentScope {
    /// One screenshot, analysed once.
    SingleCapture,
    /// Captures during one approved agent task.
    TaskSession,
}

impl ConsentGrant {
    pub fn single(now_unix: i64) -> Self {
        ConsentGrant {
            approved_at_unix: now_unix,
            scope: ConsentScope::SingleCapture,
        }
    }
    fn is_fresh(&self, now_unix: i64) -> bool {
        // Single captures expire after 2 minutes; task sessions are bounded
        // by the task itself (checked by the executor, not here).
        self.scope == ConsentScope::TaskSession || (now_unix - self.approved_at_unix) <= 120
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextRegion {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// OCR is an interface, not a promise: not every machine has an OCR engine.
pub trait OcrEngine: Send + Sync {
    fn recognize(&self, png: &[u8]) -> Result<Vec<TextRegion>, VisionError>;
}

/// Placeholder used until a native Windows OCR engine is wired in. It is
/// honest about being unavailable rather than returning empty garbage.
pub struct UnavailableOcr;
impl OcrEngine for UnavailableOcr {
    fn recognize(&self, _png: &[u8]) -> Result<Vec<TextRegion>, VisionError> {
        Err(VisionError::OcrUnavailable(
            "No OCR engine is installed in this build. Vision-capable AI providers can still read screenshots.".into(),
        ))
    }
}

/// Maps between screenshot pixels and absolute screen coordinates, handling
/// monitor origin and DPI/render scaling (screenshot px per screen unit).
#[derive(Debug, Clone)]
pub struct CoordinateMapper {
    pub monitor: MonitorInfo,
    pub screenshot_width: u32,
    pub screenshot_height: u32,
}

impl CoordinateMapper {
    pub fn new(monitor: MonitorInfo, screenshot_width: u32, screenshot_height: u32) -> Self {
        CoordinateMapper {
            monitor,
            screenshot_width,
            screenshot_height,
        }
    }
    pub fn scale_x(&self) -> f64 {
        if self.screenshot_width == 0 {
            1.0
        } else {
            self.monitor.width as f64 / self.screenshot_width as f64
        }
    }
    pub fn scale_y(&self) -> f64 {
        if self.screenshot_height == 0 {
            1.0
        } else {
            self.monitor.height as f64 / self.screenshot_height as f64
        }
    }
    /// Screenshot pixel -> absolute screen coordinate (for clicking).
    pub fn to_screen(&self, px: u32, py: u32) -> (i32, i32) {
        (
            self.monitor.x + (px as f64 * self.scale_x()).round() as i32,
            self.monitor.y + (py as f64 * self.scale_y()).round() as i32,
        )
    }
    /// Absolute screen coordinate -> screenshot pixel.
    pub fn to_image(&self, sx: i32, sy: i32) -> (u32, u32) {
        let ix = ((sx - self.monitor.x) as f64 / self.scale_x()).round();
        let iy = ((sy - self.monitor.y) as f64 / self.scale_y()).round();
        (ix.max(0.0) as u32, iy.max(0.0) as u32)
    }
}

pub struct VisionService<'a> {
    automation: &'a dyn ComputerControl,
    ai: AiClient,
}

impl<'a> VisionService<'a> {
    pub fn new(automation: &'a dyn ComputerControl) -> Self {
        VisionService {
            automation,
            ai: AiClient::new(),
        }
    }

    /// Capture one monitor by index (PNG bytes, in-memory only).
    pub fn capture_monitor(
        &self,
        consent: &ConsentGrant,
        now_unix: i64,
        index: usize,
    ) -> Result<Vec<u8>, VisionError> {
        if !consent.is_fresh(now_unix) {
            return Err(VisionError::ConsentRequired);
        }
        self.automation
            .capture_monitor_png(index)
            .map_err(|e| VisionError::Automation(e.to_string()))
    }

    /// Run the real OS OCR engine over the primary monitor's current pixels.
    pub fn ocr_primary(
        &self,
        consent: &ConsentGrant,
        now_unix: i64,
    ) -> Result<Vec<TextRegion>, VisionError> {
        let png = self.capture(consent, now_unix)?;
        WindowsOcrEngine.recognize(&png)
    }

    /// Capture the primary monitor (PNG bytes, in-memory only).
    /// Capture only the active window when available (privacy-first default).
    pub fn capture_active_window(
        &self,
        consent: &ConsentGrant,
        now_unix: i64,
    ) -> Result<Vec<u8>, VisionError> {
        if !consent.valid(now_unix) {
            return Err(VisionError::ConsentRequired);
        }
        self.automation
            .capture_active_window_png()
            .map_err(|e| VisionError::Capture(e.to_string()))
    }

    pub fn capture(&self, consent: &ConsentGrant, now_unix: i64) -> Result<Vec<u8>, VisionError> {
        if !consent.is_fresh(now_unix) {
            return Err(VisionError::ConsentRequired);
        }
        self.automation
            .capture_primary_png()
            .map_err(|e| VisionError::Automation(e.to_string()))
    }

    /// Capture + ask a vision-capable provider a question about the screen.
    pub async fn describe_screen(
        &self,
        consent: &ConsentGrant,
        now_unix: i64,
        settings: &ProviderSettings,
        api_key: &str,
        username: &str,
        question: &str,
    ) -> Result<String, VisionError> {
        // Honest capability gating: never send a screenshot to a model that
        // cannot see it. Text-only models get an OCR-based explanation of
        // what is visible instead of a silent failure or a fake answer.
        if !descent_ai::AiClient::model_supports_vision(&settings.provider, &settings.model) {
            let ocr_text = match self.ocr_primary(consent, now_unix) {
                Ok(regions) if !regions.is_empty() => regions
                    .iter()
                    .map(|r| r.text.clone())
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            if ocr_text.trim().is_empty() {
                return Err(VisionError::Ai(format!(
                    "The selected model '{}' cannot understand images, and on-device OCR found no readable text.                      Switch to a vision-capable model (for example a Qwen-VL / Qwen2.5-VL or a cloud vision model) to let Descent look at your screen.",
                    settings.model
                )));
            }
            return Ok(format!(
                "The selected model '{}' is text-only, so no screenshot was sent anywhere.                  Using on-device OCR instead, the readable text on your screen is:\n\n{}",
                settings.model, ocr_text
            ));
        }
        let png = self.capture(consent, now_unix)?;
        let b64 = base64_encode(&png);
        let system = format!(
            "You are Descent, a desktop AI assistant on the user's own Windows PC. The user's preferred name is {username}. \
             You are looking at a screenshot the user explicitly approved sharing for this request. \
             Describe only what is visible and answer the question. If asked for coordinates, give approximate pixel positions."
        );
        self.ai
            .chat_with_image(settings, api_key, &system, question, &b64)
            .await
            .map_err(|e| VisionError::Ai(e.to_string()))
    }
}

// Minimal base64 encoder (avoids a dependency for one small job).
pub fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use descent_automation::{MonitorInfo, RecordingAutomation};

    fn monitor() -> MonitorInfo {
        MonitorInfo {
            name: "m".into(),
            x: 100,
            y: 50,
            width: 1920,
            height: 1080,
            is_primary: true,
        }
    }

    #[test]
    fn coordinate_mapping_handles_origin_and_scaling() {
        // Screenshot rendered at half resolution (DPI scaling).
        let m = CoordinateMapper::new(monitor(), 960, 540);
        assert_eq!(m.to_screen(10, 10), (120, 70));
        assert_eq!(m.to_image(120, 70), (10, 10));
    }

    #[test]
    fn consent_expires_for_single_captures() {
        let g = ConsentGrant::single(1_000);
        let auto = RecordingAutomation::default();
        let svc = VisionService::new(&auto);
        assert!(svc.capture(&g, 1_030).is_ok());
        assert!(matches!(
            svc.capture(&g, 2_000),
            Err(VisionError::ConsentRequired)
        ));
    }

    #[test]
    fn base64_roundtrip_shape() {
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
        assert_eq!(base64_encode(&[0x89, 0x50]), "iVA=");
    }

    #[test]
    fn ocr_unavailable_is_honest() {
        assert!(UnavailableOcr.recognize(&[]).is_err());
    }
}
