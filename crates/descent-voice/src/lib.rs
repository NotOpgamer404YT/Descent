//! Voice: push-to-talk microphone capture, Whisper-compatible transcription
//! (via descent-ai), and native text-to-speech.
//!
//! Privacy: recording only happens between explicit start/stop calls from
//! the UI, the app shows a listening indicator while it does, and audio is
//! held in memory — never written to disk by this crate.

use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VoiceError {
    #[error("Microphone error: {0}")]
    Microphone(String),
    #[error("No microphone is available on this device.")]
    NoMicrophone,
    #[error("Speech output error: {0}")]
    Speech(String),
    #[error("Invalid voice state: cannot {0} while {1:?}.")]
    InvalidTransition(String, VoiceState),
    #[error("The microphone is muted in Descent's voice settings.")]
    Muted,
}

pub type Result<T> = std::result::Result<T, VoiceError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    Idle,
    Listening,
    Processing,
    Speaking,
}

/// Small explicit state machine so the UI can always show what the mic is
/// doing, and so an interrupt can stop speech/task output deterministically.
#[derive(Debug, Clone)]
pub struct VoiceController {
    state: VoiceState,
    muted: bool,
}

impl Default for VoiceController {
    fn default() -> Self {
        VoiceController {
            state: VoiceState::Idle,
            muted: false,
        }
    }
}

impl VoiceController {
    pub fn state(&self) -> VoiceState {
        self.state
    }
    pub fn is_muted(&self) -> bool {
        self.muted
    }
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        if muted && self.state == VoiceState::Listening {
            self.state = VoiceState::Idle;
        }
    }
    pub fn start_listening(&mut self) -> Result<()> {
        if self.muted {
            return Err(VoiceError::Muted);
        }
        match self.state {
            VoiceState::Idle | VoiceState::Speaking => {
                self.state = VoiceState::Listening;
                Ok(())
            }
            other => Err(VoiceError::InvalidTransition(
                "start listening".into(),
                other,
            )),
        }
    }
    pub fn stop_listening(&mut self) -> Result<()> {
        match self.state {
            VoiceState::Listening => {
                self.state = VoiceState::Processing;
                Ok(())
            }
            other => Err(VoiceError::InvalidTransition(
                "stop listening".into(),
                other,
            )),
        }
    }
    pub fn begin_speaking(&mut self) -> Result<()> {
        match self.state {
            VoiceState::Idle | VoiceState::Processing => {
                self.state = VoiceState::Speaking;
                Ok(())
            }
            other => Err(VoiceError::InvalidTransition("speak".into(), other)),
        }
    }
    /// Interrupt whatever is happening (barge-in / stop button).
    pub fn interrupt(&mut self) {
        self.state = VoiceState::Idle;
    }
    pub fn finish(&mut self) {
        self.state = VoiceState::Idle;
    }
}

/// Encoded audio ready for a transcription provider.
#[derive(Debug, Clone)]
pub struct RecordedAudio {
    pub wav_bytes: Vec<u8>,
    pub duration_ms: u64,
    pub sample_rate: u32,
}

pub fn encode_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec)
            .map_err(|e| VoiceError::Microphone(e.to_string()))?;
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            writer
                .write_sample(v)
                .map_err(|e| VoiceError::Microphone(e.to_string()))?;
        }
        writer
            .finalize()
            .map_err(|e| VoiceError::Microphone(e.to_string()))?;
    }
    Ok(cursor.into_inner())
}

/// Push-to-talk recorder backed by the default input device (cpal/WASAPI on
/// Windows). `start` and `stop` are explicit user actions in the UI.
pub struct MicrophoneRecorder {
    stream: Option<cpal::Stream>,
    samples: Arc<Mutex<Vec<f32>>>,
    sample_rate: u32,
    channels: u16,
}

impl Default for MicrophoneRecorder {
    fn default() -> Self {
        MicrophoneRecorder {
            stream: None,
            samples: Arc::new(Mutex::new(Vec::new())),
            sample_rate: 16_000,
            channels: 1,
        }
    }
}

impl MicrophoneRecorder {
    pub fn is_recording(&self) -> bool {
        self.stream.is_some()
    }

    pub fn start(&mut self) -> Result<()> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        if self.stream.is_some() {
            return Ok(());
        }
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or(VoiceError::NoMicrophone)?;
        let config = device
            .default_input_config()
            .map_err(|e| VoiceError::Microphone(e.to_string()))?;
        self.sample_rate = config.sample_rate().0;
        self.channels = config.channels();
        let channels = self.channels as usize;
        self.samples.lock().unwrap().clear();
        let samples = Arc::clone(&self.samples);
        let stream = device
            .build_input_stream(
                &config.into(),
                move |data: &[f32], _| {
                    // Downmix to mono on the fly; raw audio never leaves RAM.
                    let mut buf = samples.lock().unwrap();
                    if channels <= 1 {
                        buf.extend_from_slice(data);
                    } else {
                        for frame in data.chunks(channels) {
                            buf.push(frame.iter().sum::<f32>() / channels as f32);
                        }
                    }
                },
                |err| eprintln!("Descent microphone stream error: {err}"),
                None,
            )
            .map_err(|e| VoiceError::Microphone(e.to_string()))?;
        stream
            .play()
            .map_err(|e| VoiceError::Microphone(e.to_string()))?;
        self.stream = Some(stream);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<RecordedAudio> {
        // Dropping the stream stops capture immediately.
        self.stream = None;
        let samples = std::mem::take(&mut *self.samples.lock().unwrap());
        if samples.is_empty() {
            return Err(VoiceError::Microphone(
                "No audio was captured. Check the microphone and try again.".into(),
            ));
        }
        let duration_ms = (samples.len() as u64 * 1000) / self.sample_rate as u64;
        let wav_bytes = encode_wav(&samples, self.sample_rate)?;
        Ok(RecordedAudio {
            wav_bytes,
            duration_ms,
            sample_rate: self.sample_rate,
        })
    }
}

/// Text-to-speech output.
pub trait Speaker: Send + Sync {
    fn speak(&self, text: &str, rate: f32) -> Result<()>;
    fn stop(&self) -> Result<()>;
}

/// Native speaker (SAPI on Windows via the `tts` crate).
pub struct NativeSpeaker {
    inner: Mutex<Option<tts::Tts>>,
}

impl Default for NativeSpeaker {
    fn default() -> Self {
        NativeSpeaker {
            inner: Mutex::new(None),
        }
    }
}

impl NativeSpeaker {
    fn ensure(&self) -> Result<std::sync::MutexGuard<'_, Option<tts::Tts>>> {
        let mut guard = self.inner.lock().unwrap();
        if guard.is_none() {
            *guard = Some(tts::Tts::default().map_err(|e| VoiceError::Speech(format!("{e:?}")))?);
        }
        Ok(guard)
    }
}

impl Speaker for NativeSpeaker {
    fn speak(&self, text: &str, rate: f32) -> Result<()> {
        let mut guard = self.ensure()?;
        let tts = guard.as_mut().unwrap();
        if rate.is_finite() && rate > 0.0 {
            // Rate support varies by platform voice; failure is not fatal.
            let _ = tts.set_rate(rate);
        }
        tts.speak(text, false)
            .map_err(|e| VoiceError::Speech(format!("{e:?}")))?;
        Ok(())
    }
    fn stop(&self) -> Result<()> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(tts) = guard.as_mut() {
            tts.stop()
                .map_err(|e| VoiceError::Speech(format!("{e:?}")))?;
        }
        Ok(())
    }
}

/// Speaker used in tests / when TTS is disabled.
#[derive(Default)]
pub struct RecordingSpeaker {
    pub spoken: Mutex<Vec<String>>,
    pub stopped: Mutex<bool>,
}
impl Speaker for RecordingSpeaker {
    fn speak(&self, text: &str, _rate: f32) -> Result<()> {
        self.spoken.lock().unwrap().push(text.to_string());
        Ok(())
    }
    fn stop(&self) -> Result<()> {
        *self.stopped.lock().unwrap() = true;
        Ok(())
    }
}

/// Wake-word support is *prepared for* but deliberately not implemented:
/// Descent does not do always-on recording.
pub trait WakeWordEngine: Send + Sync {
    fn is_enabled(&self) -> bool;
}
pub struct DisabledWakeWord;
impl WakeWordEngine for DisabledWakeWord {
    fn is_enabled(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_machine_push_to_talk_flow() {
        let mut c = VoiceController::default();
        c.start_listening().unwrap();
        assert_eq!(c.state(), VoiceState::Listening);
        c.stop_listening().unwrap();
        assert_eq!(c.state(), VoiceState::Processing);
        c.begin_speaking().unwrap();
        c.interrupt();
        assert_eq!(c.state(), VoiceState::Idle);
    }

    #[test]
    fn mute_blocks_and_cancels_listening() {
        let mut c = VoiceController::default();
        c.set_muted(true);
        assert!(matches!(c.start_listening(), Err(VoiceError::Muted)));
        c.set_muted(false);
        c.start_listening().unwrap();
        c.set_muted(true);
        assert_eq!(c.state(), VoiceState::Idle);
    }

    #[test]
    fn wav_encoding_produces_valid_header() {
        let samples = vec![0.0f32, 0.5, -0.5, 0.25];
        let wav = encode_wav(&samples, 16_000).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let reader = hound::WavReader::new(Cursor::new(wav)).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.len(), 4);
    }

    #[test]
    fn recording_speaker_and_disabled_wake_word() {
        let s = RecordingSpeaker::default();
        s.speak("Opening Instagram.", 1.0).unwrap();
        s.stop().unwrap();
        assert_eq!(s.spoken.lock().unwrap().len(), 1);
        assert!(!DisabledWakeWord.is_enabled());
    }
}
