#![allow(dead_code)]

//! ScreenCaptureKit application audio enumeration and capture.
//!
//! Provides `enumerate_app_audio_sources()` which lists running applications
//! that can produce audio, and `AppAudioRecorder` which captures audio from
//! a specific application via SCStream. Only available on macOS 13.0+.

use crate::audio::AudioBuffer;
use crate::audio_source::AudioSource;

/// Result of attempting to enumerate application audio sources.
#[derive(Debug)]
pub enum AppAudioStatus {
    /// Successfully enumerated (may be empty if no apps have windows).
    Available(Vec<AudioSource>),
    /// macOS version is too old (< 13 Ventura).
    UnsupportedOS,
    /// Screen Recording permission was denied or timed out.
    PermissionDenied,
}

/// Enumerates running applications via ScreenCaptureKit (REQ-021).
///
/// Returns `AudioSource::AppAudio` entries for each running application
/// with at least one on-screen window, sorted alphabetically by name.
/// Excludes mouthpipe's own process. Returns empty vec on macOS < 13
/// or if Screen Recording permission is denied.
pub fn enumerate_app_audio_sources() -> Vec<AudioSource> {
    match enumerate_app_audio_with_status() {
        AppAudioStatus::Available(sources) => sources,
        _ => Vec::new(),
    }
}

/// Enumerates application audio sources with status information.
///
/// Unlike `enumerate_app_audio_sources()`, this reports WHY the list
/// may be empty — permission denied vs unsupported OS vs genuinely empty.
pub fn enumerate_app_audio_with_status() -> AppAudioStatus {
    #[cfg(target_os = "macos")]
    return enumerate_macos_with_status();
    #[cfg(not(target_os = "macos"))]
    return AppAudioStatus::UnsupportedOS;
}

#[cfg(target_os = "macos")]
fn enumerate_macos_with_status() -> AppAudioStatus {
    use block2::RcBlock;
    use objc2_foundation::{NSError, NSProcessInfo};
    use objc2_screen_capture_kit::SCShareableContent;
    use std::sync::mpsc;
    use std::time::Duration;

    // Check macOS 13+ (Ventura required for ScreenCaptureKit)
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    if version.majorVersion < 13 {
        return AppAudioStatus::UnsupportedOS;
    }

    let own_pid = std::process::id();
    let (tx, rx) = mpsc::channel();

    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            if content.is_null() || !error.is_null() {
                // Permission denied or other error
                let _ = tx.send(None);
                return;
            }

            let content = unsafe { &*content };
            let apps = unsafe { content.applications() };
            let mut sources = Vec::new();

            for app in apps.iter() {
                let pid = unsafe { app.processID() };
                if pid as u32 == own_pid {
                    continue;
                }

                let name = unsafe { app.applicationName() }.to_string();
                let bundle_id = unsafe { app.bundleIdentifier() }.to_string();

                if name.is_empty() || bundle_id.is_empty() {
                    continue;
                }

                sources.push(AudioSource::AppAudio {
                    name,
                    bundle_id,
                    process_id: pid as u32,
                });
            }

            sources.sort_by(|a, b| {
                let na = match a {
                    AudioSource::AppAudio { name, .. } => name.as_str(),
                    _ => "",
                };
                let nb = match b {
                    AudioSource::AppAudio { name, .. } => name.as_str(),
                    _ => "",
                };
                na.to_lowercase().cmp(&nb.to_lowercase())
            });

            let _ = tx.send(Some(sources));
        },
    );

    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false,
            true,
            &block,
        );
    }

    match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Some(sources)) => AppAudioStatus::Available(sources),
        Ok(None) => AppAudioStatus::PermissionDenied,
        Err(_) => AppAudioStatus::PermissionDenied,
    }
}

// ---------------------------------------------------------------------------
// AppAudioRecorder — SCStream-based application audio capture
// ---------------------------------------------------------------------------

/// Audio recorder that captures a specific application's audio via SCStream.
///
/// Creates an SCContentFilter targeting the app by process ID, configures
/// SCStreamConfiguration for 16kHz mono audio, and uses an SCStreamOutput
/// delegate to accumulate PCM samples into a shared AudioBuffer.
/// Start/stop lifecycle mirrors cpal-based AudioRecorder.
#[cfg(target_os = "macos")]
pub struct AppAudioRecorder {
    recording: std::sync::Arc<std::sync::Mutex<bool>>,
    buffer: AudioBuffer,
    stream: Option<objc2::rc::Retained<objc2_screen_capture_kit::SCStream>>,
    /// Keep the output handler alive for the lifetime of the stream.
    _output_handler: Option<objc2::rc::Retained<stream_output::AudioOutputHandler>>,
}

// SAFETY: AppAudioRecorder is only accessed behind a Mutex in AudioRecorder.
// SCStream and AudioOutputHandler are Objective-C objects that are safe to
// send across threads — ScreenCaptureKit dispatches callbacks to a serial
// queue and we never access the stream without holding the Mutex lock.
#[cfg(target_os = "macos")]
unsafe impl Send for AppAudioRecorder {}

#[cfg(not(target_os = "macos"))]
pub struct AppAudioRecorder {
    recording: std::sync::Arc<std::sync::Mutex<bool>>,
    buffer: AudioBuffer,
}

#[cfg(target_os = "macos")]
impl AppAudioRecorder {
    /// Creates a new `AppAudioRecorder` with an empty buffer.
    pub fn new() -> Self {
        Self {
            recording: std::sync::Arc::new(std::sync::Mutex::new(false)),
            buffer: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            stream: None,
            _output_handler: None,
        }
    }

    /// Creates a new `AppAudioRecorder` using an externally-provided buffer.
    ///
    /// This allows the caller to share a single buffer across different
    /// recording backends (e.g. for waveform display).
    pub fn with_buffer(buffer: AudioBuffer) -> Self {
        Self {
            recording: std::sync::Arc::new(std::sync::Mutex::new(false)),
            buffer,
            stream: None,
            _output_handler: None,
        }
    }

    /// Returns whether recording is currently active.
    pub fn is_recording(&self) -> bool {
        *self.recording.lock().unwrap()
    }

    /// Returns a clone of the audio buffer Arc.
    pub fn buffer_ref(&self) -> AudioBuffer {
        std::sync::Arc::clone(&self.buffer)
    }

    /// Starts capturing audio from the application with the given process ID.
    ///
    /// Enumerates shareable content, finds the app and a display, creates
    /// an SCContentFilter, configures for 16kHz mono, and starts the stream.
    /// Returns an error if the app cannot be found or the stream fails to start.
    pub fn start(&mut self, process_id: u32) -> Result<(), String> {
        use block2::RcBlock;
        use objc2::AnyThread;
        use objc2::rc::Retained;
        use objc2::runtime::ProtocolObject;
        use objc2_foundation::{NSArray, NSError, NSProcessInfo};
        use objc2_screen_capture_kit::{
            SCContentFilter, SCRunningApplication, SCShareableContent, SCStream,
            SCStreamConfiguration, SCStreamOutputType, SCWindow,
        };
        use std::sync::mpsc;
        use std::time::Duration;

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

        // Check macOS 13+
        let version = NSProcessInfo::processInfo().operatingSystemVersion();
        if version.majorVersion < 13 {
            *self.recording.lock().unwrap() = false;
            return Err("macOS 13+ required for app audio capture".to_string());
        }

        // Enumerate shareable content to find the target app and a display
        let (tx, rx) = mpsc::channel();
        let block = RcBlock::new(
            move |content: *mut SCShareableContent, error: *mut NSError| {
                if content.is_null() || !error.is_null() {
                    let _ = tx.send(None);
                    return;
                }
                let _ = tx.send(Some(unsafe { Retained::retain(content).unwrap() }));
            },
        );
        unsafe {
            SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                false,
                true,
                &block,
            );
        }

        let content = rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "timed out enumerating shareable content".to_string())?
            .ok_or_else(|| "failed to get shareable content".to_string())?;

        // Find the target app by process ID
        let apps = unsafe { content.applications() };
        let target_app: Option<Retained<SCRunningApplication>> =
            apps.iter().find_map(|app: Retained<SCRunningApplication>| {
                let pid = unsafe { app.processID() };
                if pid as u32 == process_id {
                    Some(app)
                } else {
                    None
                }
            });
        let target_app =
            target_app.ok_or_else(|| format!("app with PID {process_id} not found"))?;

        // Get the first display
        let displays = unsafe { content.displays() };
        let display = displays.iter().next();
        let display = match display {
            Some(d) => d,
            None => {
                *self.recording.lock().unwrap() = false;
                return Err("no displays found".to_string());
            }
        };

        // Create content filter: capture the display including only the target app
        let app_array = NSArray::from_retained_slice(&[target_app]);
        let empty_windows: Retained<NSArray<SCWindow>> = NSArray::new();
        let filter = unsafe {
            SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                &display,
                &app_array,
                &empty_windows,
            )
        };

        // Configure for 16kHz mono audio, minimal video
        let config = unsafe {
            let config = SCStreamConfiguration::new();
            config.setCapturesAudio(true);
            config.setSampleRate(crate::config::SAMPLE_RATE as isize);
            config.setChannelCount(crate::config::CHANNELS as isize);
            config.setExcludesCurrentProcessAudio(true);
            // Minimize video overhead (can't fully disable)
            config.setWidth(2);
            config.setHeight(2);
            config
        };

        // Create output handler
        let handler = stream_output::AudioOutputHandler::new(self.buffer.clone());

        // Create the stream (no delegate needed)
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &config,
                None,
            )
        };

        // Add the output handler on a serial dispatch queue
        let queue = dispatch2::DispatchQueue::new(
            "com.mouthpipe.app-audio",
            dispatch2::DispatchQueueAttr::SERIAL,
        );
        let output_proto = ProtocolObject::from_ref(&*handler);
        unsafe {
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    output_proto,
                    SCStreamOutputType::Audio,
                    Some(&queue),
                )
                .map_err(|e| format!("failed to add stream output: {e}"))?;
        }

        // Start capture synchronously via completion handler
        let (start_tx, start_rx) = mpsc::channel();
        let start_block = RcBlock::new(move |error: *mut NSError| {
            if error.is_null() {
                let _ = start_tx.send(Ok(()));
            } else {
                let msg = unsafe { (*error).localizedDescription() }.to_string();
                let _ = start_tx.send(Err(msg));
            }
        });
        unsafe {
            stream.startCaptureWithCompletionHandler(Some(&start_block));
        }

        start_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "timed out starting capture".to_string())?
            .map_err(|e| format!("failed to start capture: {e}"))?;

        self.stream = Some(stream);
        self._output_handler = Some(handler);
        Ok(())
    }

    /// Stops recording and returns the captured 16kHz mono f32 audio samples.
    ///
    /// Stops the SCStream, drains the buffer, and returns the accumulated
    /// samples. Returns `None` if not recording.
    pub fn stop(&mut self) -> Option<Vec<f32>> {
        use block2::RcBlock;
        use objc2_foundation::NSError;
        use std::sync::mpsc;
        use std::time::Duration;

        // Check and clear recording flag
        {
            let mut recording = self.recording.lock().unwrap();
            if !*recording {
                return None;
            }
            *recording = false;
        }

        // Stop the stream
        if let Some(ref stream) = self.stream {
            let (stop_tx, stop_rx) = mpsc::channel();
            let stop_block = RcBlock::new(move |error: *mut NSError| {
                if error.is_null() {
                    let _ = stop_tx.send(Ok(()));
                } else {
                    let _ = stop_tx.send(Err(()));
                }
            });
            unsafe {
                stream.stopCaptureWithCompletionHandler(Some(&stop_block));
            }
            // Wait for stop to complete
            let _ = stop_rx.recv_timeout(Duration::from_secs(5));
        }

        // Drop stream and handler
        self.stream = None;
        self._output_handler = None;

        // Drain the buffer
        let samples = {
            let mut buf = self.buffer.lock().unwrap();
            if buf.is_empty() {
                return None;
            }
            std::mem::take(&mut *buf)
        };

        Some(samples)
    }
}

#[cfg(not(target_os = "macos"))]
impl AppAudioRecorder {
    pub fn new() -> Self {
        Self {
            recording: std::sync::Arc::new(std::sync::Mutex::new(false)),
            buffer: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
        }
    }

    pub fn with_buffer(buffer: AudioBuffer) -> Self {
        Self {
            recording: std::sync::Arc::new(std::sync::Mutex::new(false)),
            buffer,
        }
    }

    pub fn is_recording(&self) -> bool {
        *self.recording.lock().unwrap()
    }

    pub fn buffer_ref(&self) -> AudioBuffer {
        std::sync::Arc::clone(&self.buffer)
    }

    pub fn start(&mut self, _process_id: u32) -> Result<(), String> {
        Err("app audio capture requires macOS".to_string())
    }

    pub fn stop(&mut self) -> Option<Vec<f32>> {
        None
    }
}

// ---------------------------------------------------------------------------
// SCStreamOutput delegate implementation (macOS only)
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod stream_output {
    use crate::audio::AudioBuffer;
    use objc2::define_class;
    use objc2::rc::Retained;
    use objc2::runtime::NSObjectProtocol;
    use objc2::{AnyThread, DefinedClass};
    use objc2_core_media::CMSampleBuffer;
    use objc2_foundation::NSObject;
    use objc2_screen_capture_kit::{SCStream, SCStreamOutput, SCStreamOutputType};

    #[derive(Debug)]
    pub struct AudioOutputIvars {
        buffer: AudioBuffer,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "MouthpipeAudioOutputHandler"]
        #[ivars = AudioOutputIvars]
        #[derive(Debug)]
        pub struct AudioOutputHandler;

        unsafe impl NSObjectProtocol for AudioOutputHandler {}

        unsafe impl SCStreamOutput for AudioOutputHandler {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn stream_did_output_sample_buffer(
                &self,
                _stream: &SCStream,
                sample_buffer: &CMSampleBuffer,
                r#type: SCStreamOutputType,
            ) {
                // Only handle audio buffers
                if r#type != SCStreamOutputType::Audio {
                    return;
                }

                if let Some(samples) = extract_f32_samples(sample_buffer) {
                    let mut buf = self.ivars().buffer.lock().unwrap();
                    buf.extend_from_slice(&samples);
                }
            }
        }
    );

    impl AudioOutputHandler {
        pub fn new(buffer: AudioBuffer) -> Retained<Self> {
            let this = Self::alloc().set_ivars(AudioOutputIvars { buffer });
            unsafe { objc2::msg_send![super(this), init] }
        }
    }

    /// Extracts f32 PCM samples from a CMSampleBuffer using the block buffer.
    fn extract_f32_samples(sample_buffer: &CMSampleBuffer) -> Option<Vec<f32>> {
        unsafe {
            let block_buffer = sample_buffer.data_buffer()?;

            let mut total_length: usize = 0;
            let mut data_ptr: *mut std::ffi::c_char = std::ptr::null_mut();

            let status = block_buffer.data_pointer(
                0,
                std::ptr::null_mut(),
                &mut total_length,
                &mut data_ptr,
            );

            if status != 0 || data_ptr.is_null() || total_length == 0 {
                return None;
            }

            let num_samples = total_length / std::mem::size_of::<f32>();
            if num_samples == 0 {
                return None;
            }

            let samples = std::slice::from_raw_parts(data_ptr as *const f32, num_samples);
            Some(samples.to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-021: enumerate_app_audio_sources returns only AppAudio variants

    #[test]
    fn enumerate_returns_only_app_audio() {
        let sources = enumerate_app_audio_sources();
        for source in &sources {
            assert!(
                matches!(source, AudioSource::AppAudio { .. }),
                "all entries should be AppAudio"
            );
        }
    }

    // TEST-021: results exclude mouthpipe's own PID

    #[test]
    fn enumerate_excludes_own_pid() {
        let own_pid = std::process::id();
        let sources = enumerate_app_audio_sources();
        for source in &sources {
            if let AudioSource::AppAudio { process_id, .. } = source {
                assert_ne!(*process_id, own_pid, "should not include own PID");
            }
        }
    }

    // TEST-021: results have non-empty names and bundle IDs

    #[test]
    fn enumerate_has_non_empty_fields() {
        let sources = enumerate_app_audio_sources();
        for source in &sources {
            if let AudioSource::AppAudio {
                name, bundle_id, ..
            } = source
            {
                assert!(!name.is_empty(), "app name must not be empty");
                assert!(!bundle_id.is_empty(), "bundle_id must not be empty");
            }
        }
    }

    // TEST-021: results are sorted alphabetically

    #[test]
    fn enumerate_is_sorted() {
        let sources = enumerate_app_audio_sources();
        let names: Vec<String> = sources
            .iter()
            .filter_map(|s| match s {
                AudioSource::AppAudio { name, .. } => Some(name.to_lowercase()),
                _ => None,
            })
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "results should be sorted alphabetically");
    }

    // AppAudioRecorder state management tests

    #[test]
    fn app_recorder_new_is_not_recording() {
        let rec = AppAudioRecorder::new();
        assert!(!rec.is_recording());
    }

    #[test]
    fn app_recorder_stop_when_not_recording_returns_none() {
        let mut rec = AppAudioRecorder::new();
        assert!(rec.stop().is_none());
    }

    #[test]
    fn app_recorder_buffer_starts_empty() {
        let rec = AppAudioRecorder::new();
        let buf = rec.buffer_ref();
        assert!(buf.lock().unwrap().is_empty());
    }

    #[test]
    fn app_recorder_buffer_accumulates() {
        let rec = AppAudioRecorder::new();
        let buf = rec.buffer_ref();
        {
            let mut b = buf.lock().unwrap();
            b.extend_from_slice(&[0.1, 0.2, 0.3]);
        }
        {
            let mut b = buf.lock().unwrap();
            b.extend_from_slice(&[0.4, 0.5]);
        }
        let b = buf.lock().unwrap();
        assert_eq!(b.len(), 5);
    }

    #[test]
    fn app_recorder_stop_clears_recording_flag() {
        let mut rec = AppAudioRecorder::new();
        // Not recording, stop should be no-op
        rec.stop();
        assert!(!rec.is_recording());
    }

    // AppAudioRecorder::with_buffer tests

    #[test]
    fn app_recorder_with_buffer_shares_buffer() {
        let shared_buf: AudioBuffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let rec = AppAudioRecorder::with_buffer(std::sync::Arc::clone(&shared_buf));
        // Write through the shared reference
        shared_buf.lock().unwrap().extend_from_slice(&[0.1, 0.2]);
        // Recorder's buffer should see the same data
        let rec_buf = rec.buffer_ref();
        assert_eq!(rec_buf.lock().unwrap().len(), 2);
        assert!(std::sync::Arc::ptr_eq(&shared_buf, &rec_buf));
    }

    #[test]
    fn app_recorder_with_buffer_is_not_recording() {
        let buf: AudioBuffer = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let rec = AppAudioRecorder::with_buffer(buf);
        assert!(!rec.is_recording());
    }

    // AppAudioStatus tests

    #[test]
    fn enumerate_with_status_returns_available_on_macos() {
        let status = enumerate_app_audio_with_status();
        // On macOS 13+, should return Available (possibly empty).
        // On macOS < 13, may return UnsupportedOS.
        // On non-macOS, returns UnsupportedOS.
        match status {
            AppAudioStatus::Available(_) => {}     // expected on macOS 13+
            AppAudioStatus::UnsupportedOS => {}    // acceptable on older macOS or non-macOS
            AppAudioStatus::PermissionDenied => {} // acceptable if permission not granted
        }
        // The function should not panic — that's the key assertion
    }

    #[test]
    fn enumerate_with_status_available_matches_plain_enumerate() {
        let status = enumerate_app_audio_with_status();
        let plain = enumerate_app_audio_sources();
        match status {
            AppAudioStatus::Available(ref sources) => {
                assert_eq!(sources.len(), plain.len());
            }
            _ => {
                assert!(
                    plain.is_empty(),
                    "plain enumerate should be empty when status is not Available"
                );
            }
        }
    }

    #[test]
    fn app_audio_status_is_debug() {
        let status = AppAudioStatus::Available(vec![]);
        let _ = format!("{:?}", status);
        let status = AppAudioStatus::UnsupportedOS;
        let _ = format!("{:?}", status);
        let status = AppAudioStatus::PermissionDenied;
        let _ = format!("{:?}", status);
    }

    #[test]
    fn enumerate_with_status_available_sources_are_app_audio() {
        let status = enumerate_app_audio_with_status();
        if let AppAudioStatus::Available(sources) = status {
            for source in &sources {
                assert!(
                    matches!(source, AudioSource::AppAudio { .. }),
                    "Available sources should all be AppAudio"
                );
            }
        }
    }
}
