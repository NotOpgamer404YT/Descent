//! Real OCR using the Windows.Media.Ocr engine built into Windows 10/11.
//! Runs entirely on-device; screenshots are decoded in memory only.

use crate::{TextRegion, VisionError};

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::Graphics::Imaging::BitmapDecoder;
    use windows::Media::Ocr::OcrEngine;
    use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

    pub fn recognize_png(png: &[u8]) -> Result<Vec<TextRegion>, VisionError> {
        // Feed the PNG bytes through an in-memory stream -> SoftwareBitmap.
        let stream = InMemoryRandomAccessStream::new()
            .map_err(|e| VisionError::OcrUnavailable(format!("stream: {e}")))?;
        let writer = DataWriter::CreateDataWriter(&stream)
            .map_err(|e| VisionError::OcrUnavailable(format!("writer: {e}")))?;
        writer
            .WriteBytes(png)
            .map_err(|e| VisionError::OcrUnavailable(format!("write: {e}")))?;
        writer
            .StoreAsync()
            .map_err(|e| VisionError::OcrUnavailable(format!("store: {e}")))?
            .get()
            .map_err(|e| VisionError::OcrUnavailable(format!("store: {e}")))?;
        writer
            .DetachStream()
            .map_err(|e| VisionError::OcrUnavailable(format!("detach: {e}")))?;
        stream
            .Seek(0)
            .map_err(|e| VisionError::OcrUnavailable(format!("seek: {e}")))?;

        let decoder = BitmapDecoder::CreateAsync(&stream)
            .map_err(|e| VisionError::OcrUnavailable(format!("decoder: {e}")))?
            .get()
            .map_err(|e| VisionError::OcrUnavailable(format!("decoder: {e}")))?;
        let bitmap = decoder
            .GetSoftwareBitmapAsync()
            .map_err(|e| VisionError::OcrUnavailable(format!("bitmap: {e}")))?
            .get()
            .map_err(|e| VisionError::OcrUnavailable(format!("bitmap: {e}")))?;

        let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| {
            VisionError::OcrUnavailable(format!(
                "No OCR language pack is installed for the current Windows user: {e}"
            ))
        })?;
        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| VisionError::OcrUnavailable(format!("recognize: {e}")))?
            .get()
            .map_err(|e| VisionError::OcrUnavailable(format!("recognize: {e}")))?;

        let mut regions = Vec::new();
        if let Ok(lines) = result.Lines() {
            for line in lines {
                let mut text = String::new();
                let (mut min_x, mut min_y) = (f64::MAX, f64::MAX);
                let (mut max_x, mut max_y) = (0f64, 0f64);
                if let Ok(words) = line.Words() {
                    for word in words {
                        if let Ok(t) = word.Text() {
                            if !text.is_empty() {
                                text.push(' ');
                            }
                            text.push_str(&t.to_string());
                        }
                        if let Ok(rect) = word.BoundingRect() {
                            min_x = min_x.min(rect.X as f64);
                            min_y = min_y.min(rect.Y as f64);
                            max_x = max_x.max((rect.X + rect.Width) as f64);
                            max_y = max_y.max((rect.Y + rect.Height) as f64);
                        }
                    }
                }
                if !text.trim().is_empty() && min_x != f64::MAX {
                    regions.push(TextRegion {
                        text,
                        x: min_x as i32,
                        y: min_y as i32,
                        width: (max_x - min_x).max(1.0) as u32,
                        height: (max_y - min_y).max(1.0) as u32,
                    });
                }
            }
        }
        Ok(regions)
    }
}

#[cfg(windows)]
pub use imp::recognize_png;

#[cfg(not(windows))]
pub fn recognize_png(_png: &[u8]) -> Result<Vec<TextRegion>, VisionError> {
    Err(VisionError::OcrUnavailable(
        "Windows.Media.Ocr requires Windows 10/11.".into(),
    ))
}

/// OCR engine backed by the operating system (replaces the Phase 1
/// placeholder with a real implementation on Windows).
pub struct WindowsOcrEngine;

impl crate::OcrEngine for WindowsOcrEngine {
    fn recognize(&self, png: &[u8]) -> Result<Vec<TextRegion>, VisionError> {
        recognize_png(png)
    }
}
