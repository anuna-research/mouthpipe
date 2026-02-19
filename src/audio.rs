use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Stream, StreamConfig};

use crate::audio_source::AudioSource;
use crate::config::{CHANNELS, SAMPLE_RATE};
use crate::screen_capture::AppAudioRecorder;

// REQ-004, REQ-005: Audio Capture

/// Thread-safe audio sample buffer.
pub type AudioBuffer = Arc<Mutex<Vec<f32>>>;

/// Audio recorder that captures from input devices (cpal) or application
/// audio (ScreenCaptureKit) depending on the configured `AudioSource`.
///
/// Uses an `Arc<Mutex<bool>>` recording flag to prevent duplicate starts
/// and a shared `AudioBuffer` to accumulate samples from whichever backend
/// is active. The buffer reference is stable across source changes so that
/// the waveform display always reads from the same `Arc`.
pub struct AudioRecorder {
    source: AudioSource,
    recording: Arc<Mutex<bool>>,
    buffer: AudioBuffer,
    // cpal backend state
    stream: Option<Stream>,
    native_rate: u32,
    native_channels: u16,
    // app audio backend state
    app_recorder: Option<AppAudioRecorder>,
}

impl AudioRecorder {
    /// Creates a new `AudioRecorder` targeting the given audio source.
    pub fn new(source: AudioSource) -> Self {
        Self {
            source,
            recording: Arc::new(Mutex::new(false)),
            buffer: Arc::new(Mutex::new(Vec::new())),
            stream: None,
            native_rate: SAMPLE_RATE,
            native_channels: CHANNELS,
            app_recorder: None,
        }
    }

    /// Changes the audio source. Takes effect on the next `start()` call.
    /// Does nothing if currently recording.
    pub fn set_source(&mut self, source: AudioSource) {
        if !self.is_recording() {
            self.source = source;
        }
    }

    /// Returns a reference to the current audio source.
    #[allow(dead_code)]
    pub fn source(&self) -> &AudioSource {
        &self.source
    }

    /// Returns whether recording is currently active.
    pub fn is_recording(&self) -> bool {
        *self.recording.lock().unwrap()
    }

    /// Returns a clone of the audio buffer Arc for external reading.
    pub fn buffer_ref(&self) -> AudioBuffer {
        Arc::clone(&self.buffer)
    }

    /// Starts recording from the configured audio source.
    ///
    /// For `DefaultInput` and `InputDevice`, opens a cpal input stream.
    /// For `AppAudio`, delegates to `AppAudioRecorder` via ScreenCaptureKit.
    /// If already recording, returns immediately.
    pub fn start(&mut self) -> Result<(), String> {
        // Prevent duplicate starts
        {
            let mut recording = self.recording.lock().unwrap();
            if *recording {
                return Ok(());
            }
            *recording = true;
        }

        // Clear the buffer
        {
            let mut buf = self.buffer.lock().unwrap();
            buf.clear();
        }

        let result = match &self.source {
            AudioSource::DefaultInput => self.start_cpal(None),
            AudioSource::InputDevice { device_id, .. } => {
                self.start_cpal(Some(device_id.clone()))
            }
            AudioSource::AppAudio { process_id, .. } => self.start_app_audio(*process_id),
        };

        // On failure, reset the recording flag
        if result.is_err() {
            *self.recording.lock().unwrap() = false;
        }

        result
    }

    /// Starts cpal-based recording. If `device_id` is None, uses the default
    /// input device. Otherwise selects the device matching the given ID.
    fn start_cpal(&mut self, device_id: Option<String>) -> Result<(), String> {
        let host = cpal::default_host();
        let device = match device_id {
            None => host
                .default_input_device()
                .ok_or_else(|| "no audio input device available".to_string())?,
            Some(ref id) => {
                let mut found = None;
                if let Ok(devices) = host.input_devices() {
                    for d in devices {
                        if let Ok(did) = d.id()
                            && did.to_string() == *id
                        {
                            found = Some(d);
                            break;
                        }
                    }
                }
                found.ok_or_else(|| format!("input device '{id}' not found"))?
            }
        };

        let supported = device
            .default_input_config()
            .map_err(|e| format!("failed to get default input config: {e}"))?;

        let native_rate = supported.sample_rate();
        let native_channels = supported.channels();
        self.native_rate = native_rate;
        self.native_channels = native_channels;

        let config = StreamConfig {
            channels: native_channels,
            sample_rate: supported.sample_rate(),
            buffer_size: cpal::BufferSize::Default,
        };

        let buffer = Arc::clone(&self.buffer);
        let stream = device
            .build_input_stream(
                &config,
                move |data: &[f32], _info: &cpal::InputCallbackInfo| {
                    let mut buf = buffer.lock().unwrap();
                    buf.extend_from_slice(data);
                },
                move |err| {
                    eprintln!("Audio: {err}");
                },
                None,
            )
            .map_err(|e| format!("failed to build audio input stream: {e}"))?;

        stream
            .play()
            .map_err(|e| format!("failed to start audio stream: {e}"))?;

        self.stream = Some(stream);
        Ok(())
    }

    /// Starts ScreenCaptureKit-based recording for application audio.
    fn start_app_audio(&mut self, process_id: u32) -> Result<(), String> {
        let mut app_rec = AppAudioRecorder::with_buffer(Arc::clone(&self.buffer));
        app_rec.start(process_id)?;
        self.app_recorder = Some(app_rec);
        Ok(())
    }

    /// Stops recording and returns the captured audio samples.
    ///
    /// For cpal sources, converts from native format to 16kHz mono.
    /// For app audio, samples are already 16kHz mono (configured in SCStream).
    /// Returns `None` if not recording or buffer is empty.
    pub fn stop(&mut self) -> Option<Vec<f32>> {
        // Check and clear recording flag
        {
            let mut recording = self.recording.lock().unwrap();
            if !*recording {
                return None;
            }
            *recording = false;
        }

        // Stop the active backend
        if let Some(mut app_rec) = self.app_recorder.take() {
            // App audio path — stop SCStream, drain shared buffer (already 16kHz mono)
            let _ = app_rec.stop();
            let samples = {
                let mut buf = self.buffer.lock().unwrap();
                if buf.is_empty() {
                    return None;
                }
                std::mem::take(&mut *buf)
            };
            Some(samples)
        } else {
            // cpal path — stop stream, drain buffer, resample
            if let Some(stream) = self.stream.take() {
                let _ = stream.pause();
                drop(stream);
            }
            let raw = {
                let mut buf = self.buffer.lock().unwrap();
                if buf.is_empty() {
                    return None;
                }
                std::mem::take(&mut *buf)
            };
            Some(to_16khz_mono(&raw, self.native_rate, self.native_channels))
        }
    }
}

/// Converts raw interleaved audio to 16kHz mono f32.
///
/// 1. Downmix to mono by averaging channels per frame.
/// 2. Resample to 16kHz using linear interpolation.
fn to_16khz_mono(raw: &[f32], native_rate: u32, native_channels: u16) -> Vec<f32> {
    // Step 1: downmix to mono
    let mono: Vec<f32> = if native_channels == 1 {
        raw.to_vec()
    } else {
        let ch = native_channels as usize;
        raw.chunks(ch)
            .map(|frame| frame.iter().sum::<f32>() / ch as f32)
            .collect()
    };

    // Step 2: resample to 16kHz
    if native_rate == SAMPLE_RATE {
        return mono;
    }

    let ratio = native_rate as f64 / SAMPLE_RATE as f64;
    let output_len = (mono.len() as f64 / ratio) as usize;
    let mut resampled = Vec::with_capacity(output_len);

    for i in 0..output_len {
        let src_pos = i as f64 * ratio;
        let src_idx = src_pos as usize;
        let frac = (src_pos - src_idx as f64) as f32;
        let sample = if src_idx + 1 < mono.len() {
            mono[src_idx] * (1.0 - frac) + mono[src_idx + 1] * frac
        } else if src_idx < mono.len() {
            mono[src_idx]
        } else {
            0.0
        };
        resampled.push(sample);
    }

    resampled
}

/// Computes the duration in seconds from a sample count, rounded to 2 decimal places.
pub fn duration_secs(sample_count: usize) -> f64 {
    let raw = sample_count as f64 / SAMPLE_RATE as f64;
    (raw * 100.0).round() / 100.0
}

/// Computes the RMS (root mean square) energy of an audio buffer.
pub fn rms_energy(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Minimum recording duration in seconds.
pub const MIN_DURATION_SECS: f64 = 0.5;

/// RMS threshold below which audio is considered silence.
pub const SILENCE_RMS_THRESHOLD: f32 = 0.003;

/// Enumerates available audio input devices (REQ-020).
///
/// Returns a list of `AudioSource` entries with `DefaultInput` always first,
/// followed by each named input device reported by cpal. Devices with empty
/// names are filtered out. The list is built fresh on each call (no caching).
pub fn enumerate_input_devices() -> Vec<AudioSource> {
    let mut sources = vec![AudioSource::DefaultInput];

    let host = cpal::default_host();
    if let Ok(devices) = host.input_devices() {
        for device in devices {
            let name = match device.description() {
                Ok(desc) => desc.name().trim().to_string(),
                Err(_) => continue,
            };
            if name.is_empty() {
                continue;
            }
            let device_id = match device.id() {
                Ok(id) => id.to_string(),
                Err(_) => continue,
            };
            sources.push(AudioSource::InputDevice { name, device_id });
        }
    }

    sources
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-004: AudioRecorder state management

    #[test]
    fn new_recorder_is_not_recording() {
        let rec = AudioRecorder::new(AudioSource::DefaultInput);
        assert!(!rec.is_recording());
    }

    #[test]
    fn stop_when_not_recording_returns_none() {
        let mut rec = AudioRecorder::new(AudioSource::DefaultInput);
        assert!(rec.stop().is_none());
    }

    #[test]
    fn buffer_starts_empty() {
        let rec = AudioRecorder::new(AudioSource::DefaultInput);
        let buf = rec.buffer.lock().unwrap();
        assert!(buf.is_empty());
    }

    // TEST-004: Duration calculation

    #[test]
    fn duration_one_second() {
        assert_eq!(duration_secs(16000), 1.0);
    }

    #[test]
    fn duration_half_second() {
        assert_eq!(duration_secs(8000), 0.5);
    }

    #[test]
    fn duration_zero() {
        assert_eq!(duration_secs(0), 0.0);
    }

    #[test]
    fn duration_rounds_to_two_decimals() {
        // 16001 samples / 16000 = 1.0000625 → rounds to 1.0
        assert_eq!(duration_secs(16001), 1.0);
        // 16160 samples / 16000 = 1.01 → exactly 1.01
        assert_eq!(duration_secs(16160), 1.01);
        // 24567 samples / 16000 = 1.535... → rounds to 1.54
        assert_eq!(duration_secs(24567), 1.54);
    }

    // TEST-005: RMS energy calculation

    #[test]
    fn rms_of_empty_is_zero() {
        assert_eq!(rms_energy(&[]), 0.0);
    }

    #[test]
    fn rms_of_silence_is_zero() {
        assert_eq!(rms_energy(&[0.0; 1000]), 0.0);
    }

    #[test]
    fn rms_of_ones_is_one() {
        let samples = vec![1.0_f32; 100];
        let rms = rms_energy(&samples);
        assert!((rms - 1.0).abs() < 1e-6);
    }

    #[test]
    fn rms_of_known_signal() {
        // A signal of all 0.5 should have RMS = 0.5
        let samples = vec![0.5_f32; 1000];
        let rms = rms_energy(&samples);
        assert!((rms - 0.5).abs() < 1e-6);
    }

    #[test]
    fn rms_below_silence_threshold() {
        // Very quiet signal
        let samples = vec![0.001_f32; 1000];
        let rms = rms_energy(&samples);
        assert!(rms < SILENCE_RMS_THRESHOLD);
    }

    #[test]
    fn rms_above_silence_threshold() {
        // Normal speech level
        let samples = vec![0.1_f32; 1000];
        let rms = rms_energy(&samples);
        assert!(rms > SILENCE_RMS_THRESHOLD);
    }

    // TEST-004/005: Constants

    #[test]
    fn min_duration_is_half_second() {
        assert_eq!(MIN_DURATION_SECS, 0.5);
    }

    #[test]
    fn silence_threshold_is_0_003() {
        assert_eq!(SILENCE_RMS_THRESHOLD, 0.003);
    }

    // TEST-004: Thread-safe buffer simulation

    #[test]
    fn buffer_accumulates_samples() {
        let buffer: AudioBuffer = Arc::new(Mutex::new(Vec::new()));

        // Simulate audio callback writing samples
        {
            let mut buf = buffer.lock().unwrap();
            buf.extend_from_slice(&[0.1, 0.2, 0.3]);
        }
        {
            let mut buf = buffer.lock().unwrap();
            buf.extend_from_slice(&[0.4, 0.5]);
        }

        let buf = buffer.lock().unwrap();
        assert_eq!(buf.len(), 5);
        assert_eq!(&*buf, &[0.1, 0.2, 0.3, 0.4, 0.5]);
    }

    #[test]
    fn buffer_drain_clears() {
        let buffer: AudioBuffer = Arc::new(Mutex::new(vec![0.1, 0.2, 0.3]));
        let drained = {
            let mut buf = buffer.lock().unwrap();
            std::mem::take(&mut *buf)
        };
        assert_eq!(drained, vec![0.1, 0.2, 0.3]);

        let buf = buffer.lock().unwrap();
        assert!(buf.is_empty());
    }

    // TEST-004: Recording flag prevents duplicate starts

    #[test]
    fn recording_flag_prevents_duplicate() {
        let flag = Arc::new(Mutex::new(false));

        // First start sets flag
        {
            let mut recording = flag.lock().unwrap();
            assert!(!*recording);
            *recording = true;
        }

        // Second start sees flag is true
        {
            let recording = flag.lock().unwrap();
            assert!(*recording);
        }
    }

    // TEST-INT-001: Recording state machine simulation

    #[test]
    fn recorder_state_machine_not_recording_to_stop() {
        // Stopping when not recording should be a no-op
        let mut rec = AudioRecorder::new(AudioSource::DefaultInput);
        assert!(!rec.is_recording());
        let result = rec.stop();
        assert!(result.is_none());
        assert!(!rec.is_recording());
    }

    #[test]
    fn buffer_concurrent_access() {
        // Simulate concurrent writes from multiple "callbacks"
        let buffer: AudioBuffer = Arc::new(Mutex::new(Vec::new()));

        let handles: Vec<_> = (0..4)
            .map(|i| {
                let buf = Arc::clone(&buffer);
                std::thread::spawn(move || {
                    let samples = vec![i as f32 * 0.1; 100];
                    let mut b = buf.lock().unwrap();
                    b.extend_from_slice(&samples);
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }

        let buf = buffer.lock().unwrap();
        assert_eq!(buf.len(), 400); // 4 threads × 100 samples
    }

    // TEST-005: Duration edge cases

    #[test]
    fn duration_large_count() {
        // 10 minutes of audio
        let samples = 16000 * 600;
        assert_eq!(duration_secs(samples), 600.0);
    }

    #[test]
    fn duration_one_sample() {
        // 1 sample / 16000 = 0.0000625 → rounds to 0.0
        assert_eq!(duration_secs(1), 0.0);
    }

    // TEST-005: RMS with mixed signal

    #[test]
    fn rms_of_alternating_signal() {
        // Alternating +0.5, -0.5 → RMS = 0.5
        let samples: Vec<f32> = (0..1000)
            .map(|i| if i % 2 == 0 { 0.5 } else { -0.5 })
            .collect();
        let rms = rms_energy(&samples);
        assert!((rms - 0.5).abs() < 1e-6);
    }

    #[test]
    fn rms_of_single_sample() {
        assert_eq!(rms_energy(&[0.5]), 0.5);
    }

    // TEST-005: MIN_DURATION_SECS boundary

    // TEST-020: Input device enumeration

    #[test]
    fn enumerate_always_starts_with_default() {
        let sources = enumerate_input_devices();
        assert!(!sources.is_empty());
        assert_eq!(sources[0], AudioSource::DefaultInput);
    }

    #[test]
    fn enumerate_has_no_empty_names() {
        let sources = enumerate_input_devices();
        for source in &sources {
            if let AudioSource::InputDevice { name, device_id } = source {
                assert!(!name.is_empty(), "device name must not be empty");
                assert!(!device_id.is_empty(), "device_id must not be empty");
            }
        }
    }

    #[test]
    fn enumerate_returns_fresh_results() {
        // Two consecutive calls should both succeed and start with DefaultInput
        let first = enumerate_input_devices();
        let second = enumerate_input_devices();
        assert_eq!(first[0], AudioSource::DefaultInput);
        assert_eq!(second[0], AudioSource::DefaultInput);
    }

    // TEST-005: MIN_DURATION_SECS boundary

    #[test]
    fn min_duration_boundary() {
        // 8000 samples = 0.5s, exactly at boundary
        let dur = duration_secs(8000);
        assert!(dur >= MIN_DURATION_SECS);

        // 7999 samples = 0.499... → rounds to 0.5
        let dur = duration_secs(7999);
        assert!(dur >= MIN_DURATION_SECS);

        // 7900 samples = 0.49375 → rounds to 0.49, below threshold
        let dur = duration_secs(7900);
        assert!(dur < MIN_DURATION_SECS);
    }

    // Recorder source management

    #[test]
    fn new_recorder_stores_source() {
        let rec = AudioRecorder::new(AudioSource::DefaultInput);
        assert_eq!(*rec.source(), AudioSource::DefaultInput);

        let rec = AudioRecorder::new(AudioSource::InputDevice {
            name: "Test".to_string(),
            device_id: "test-id".to_string(),
        });
        assert!(matches!(rec.source(), AudioSource::InputDevice { .. }));
    }

    #[test]
    fn set_source_when_not_recording() {
        let mut rec = AudioRecorder::new(AudioSource::DefaultInput);
        rec.set_source(AudioSource::InputDevice {
            name: "Mic".to_string(),
            device_id: "mic-id".to_string(),
        });
        assert!(matches!(rec.source(), AudioSource::InputDevice { .. }));
    }

    #[test]
    fn set_source_preserves_buffer_identity() {
        let rec = AudioRecorder::new(AudioSource::DefaultInput);
        let buf1 = rec.buffer_ref();
        // Buffer Arc should be the same object
        assert!(Arc::ptr_eq(&buf1, &rec.buffer_ref()));
    }

    #[test]
    fn new_recorder_with_app_audio_source() {
        let rec = AudioRecorder::new(AudioSource::AppAudio {
            name: "Chrome".to_string(),
            bundle_id: "com.google.Chrome".to_string(),
            process_id: 1234,
        });
        assert!(!rec.is_recording());
        assert!(matches!(rec.source(), AudioSource::AppAudio { .. }));
    }

    #[test]
    fn set_source_is_noop_while_recording() {
        let mut rec = AudioRecorder::new(AudioSource::DefaultInput);
        // Simulate recording state by setting the flag directly
        *rec.recording.lock().unwrap() = true;
        rec.set_source(AudioSource::InputDevice {
            name: "Other".to_string(),
            device_id: "other-id".to_string(),
        });
        // Source should be unchanged because we were "recording"
        assert_eq!(*rec.source(), AudioSource::DefaultInput);
        // Cleanup: clear recording flag
        *rec.recording.lock().unwrap() = false;
    }

    #[test]
    fn set_source_changes_after_recording_stops() {
        let mut rec = AudioRecorder::new(AudioSource::DefaultInput);
        // Simulate recording then stopping
        *rec.recording.lock().unwrap() = true;
        rec.set_source(AudioSource::InputDevice {
            name: "Mic".to_string(),
            device_id: "mic-id".to_string(),
        });
        assert_eq!(*rec.source(), AudioSource::DefaultInput); // unchanged while recording
        *rec.recording.lock().unwrap() = false;
        rec.set_source(AudioSource::InputDevice {
            name: "Mic".to_string(),
            device_id: "mic-id".to_string(),
        });
        assert!(matches!(rec.source(), AudioSource::InputDevice { .. })); // changed after stop
    }

    #[test]
    fn set_source_preserves_buffer_identity_after_change() {
        let rec = AudioRecorder::new(AudioSource::DefaultInput);
        let buf_before = rec.buffer_ref();
        // Buffer should still be the same Arc after construction
        let mut rec = rec;
        rec.set_source(AudioSource::InputDevice {
            name: "Mic".to_string(),
            device_id: "mic-id".to_string(),
        });
        let buf_after = rec.buffer_ref();
        assert!(Arc::ptr_eq(&buf_before, &buf_after));
    }

    #[test]
    fn enumerate_input_device_ids_are_non_empty() {
        let sources = enumerate_input_devices();
        for source in &sources {
            if let AudioSource::InputDevice { device_id, .. } = source {
                assert!(!device_id.is_empty(), "device_id must not be empty");
            }
        }
    }

    #[test]
    fn enumerate_default_is_default_input() {
        let sources = enumerate_input_devices();
        assert!(!sources.is_empty());
        assert_eq!(sources[0], AudioSource::DefaultInput);
    }

    #[test]
    fn start_with_nonexistent_device_resets_recording_flag() {
        let mut rec = AudioRecorder::new(AudioSource::InputDevice {
            name: "Nonexistent Device".to_string(),
            device_id: "device-that-does-not-exist-xyz".to_string(),
        });
        let result = rec.start();
        assert!(result.is_err());
        assert!(!rec.is_recording(), "recording flag should be reset on failure");
    }
}
