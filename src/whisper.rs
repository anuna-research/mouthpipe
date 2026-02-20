use std::io::{Read as _, Write};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::config;
use crate::tui::{AppEvent, Status};

// REQ-007: Whisper Model Loading
// REQ-008: Transcription

/// Transcription result with text and per-segment metadata.
#[derive(Debug)]
pub struct TranscribeResult {
    pub text: String,
    pub segments: Vec<Segment>,
}

/// Per-segment metadata for hallucination detection.
#[derive(Debug)]
pub struct Segment {
    pub no_speech_prob: f32,
    pub avg_logprob: f32,
    pub compression_ratio: f32,
}

/// Errors that can occur during model loading or transcription.
#[derive(Debug)]
pub enum TranscribeError {
    ModelNotFound(String),
    InferenceFailed(String),
    DownloadFailed(String),
}

impl std::fmt::Display for TranscribeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TranscribeError::ModelNotFound(msg) => write!(f, "model not found: {msg}"),
            TranscribeError::InferenceFailed(msg) => write!(f, "inference failed: {msg}"),
            TranscribeError::DownloadFailed(msg) => write!(f, "download failed: {msg}"),
        }
    }
}

impl std::error::Error for TranscribeError {}

/// Downloads the whisper model from Hugging Face to `dest`.
///
/// Streams the response body in 8 KB chunks to a `.bin.part` temp file,
/// then atomically renames to the final path on success.
/// Cleans up the temp file on any error.
/// Sends `DownloadProgress` events via `tx` approximately every 1 MB.
fn download_model(
    dest: &std::path::Path,
    tx: Option<&Sender<AppEvent>>,
) -> Result<(), TranscribeError> {
    let part_path = dest.with_extension("bin.part");

    let result = (|| -> Result<(), TranscribeError> {
        let resp = ureq::get(config::MODEL_URL)
            .call()
            .map_err(|e| TranscribeError::DownloadFailed(format!("{e}")))?;

        let total: u64 = resp
            .header("Content-Length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);

        let mut file = std::fs::File::create(&part_path)
            .map_err(|e| TranscribeError::DownloadFailed(format!("create temp file: {e}")))?;

        let mut reader = resp.into_reader();
        let mut buf = [0u8; 8192];
        let mut downloaded: u64 = 0;
        let mut last_reported: u64 = 0;
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| TranscribeError::DownloadFailed(format!("read: {e}")))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .map_err(|e| TranscribeError::DownloadFailed(format!("write: {e}")))?;

            downloaded += n as u64;
            if downloaded - last_reported >= 1_048_576 {
                if let Some(tx) = tx {
                    let _ = tx.send(AppEvent::DownloadProgress {
                        bytes: downloaded,
                        total,
                    });
                }
                last_reported = downloaded;
            }
        }

        // Send final progress
        if let Some(tx) = tx {
            let _ = tx.send(AppEvent::DownloadProgress {
                bytes: downloaded,
                total,
            });
        }

        file.flush()
            .map_err(|e| TranscribeError::DownloadFailed(format!("flush: {e}")))?;

        std::fs::rename(&part_path, dest)
            .map_err(|e| TranscribeError::DownloadFailed(format!("rename: {e}")))?;

        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }

    result
}

/// Thread-safe whisper model wrapper with lazy loading.
pub struct WhisperModel {
    ctx: Mutex<Option<WhisperContext>>,
}

impl WhisperModel {
    /// Creates a new unloaded WhisperModel.
    pub fn new() -> Self {
        Self {
            ctx: Mutex::new(None),
        }
    }

    /// Returns whether the model is currently loaded.
    pub fn is_loaded(&self) -> bool {
        self.ctx.lock().unwrap().is_some()
    }

    /// Lazy-loads the whisper model if not already loaded.
    ///
    /// If `tx` is provided, sends `StatusChange(Downloading)` and `DownloadProgress`
    /// events during model download (first run only).
    pub fn load_model(&self, tx: Option<&Sender<AppEvent>>) -> Result<(), TranscribeError> {
        let mut guard = self.ctx.lock().unwrap();
        if guard.is_some() {
            return Ok(());
        }

        let model_path = config::model_path();

        if !model_path.exists() {
            if let Some(tx) = tx {
                let _ = tx.send(AppEvent::StatusChange(Status::Downloading));
            }
            config::ensure_dirs();
            download_model(&model_path, tx)?;
        }

        // Suppress whisper.cpp/ggml C-level debug output.
        // With no log_backend or tracing_backend feature enabled, logs are discarded.
        whisper_rs::install_logging_hooks();

        // Load the model
        let path_str = model_path
            .to_str()
            .ok_or_else(|| TranscribeError::ModelNotFound("invalid path encoding".to_string()))?;

        let ctx = WhisperContext::new_with_params(path_str, WhisperContextParameters::default())
            .map_err(|e| TranscribeError::InferenceFailed(format!("failed to load model: {e}")))?;

        // Warmup: transcribe 1 second of silence (16000 zero-valued f32 samples)
        let silence = vec![0.0_f32; config::SAMPLE_RATE as usize];
        let mut state = ctx.create_state().map_err(|e| {
            TranscribeError::InferenceFailed(format!("failed to create state: {e}"))
        })?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("en"));
        params.set_no_context(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);

        let _ = state.full(params, &silence);

        *guard = Some(ctx);
        Ok(())
    }

    /// Transcribes f32 audio data using the loaded whisper model.
    ///
    /// Parameters match REQ-008: language="en", no_context=true,
    /// temperature=0.0, no_timestamps=true, initial_prompt from vocab.
    pub fn transcribe(
        &self,
        audio: &[f32],
        vocab_prompt: Option<&str>,
    ) -> Result<TranscribeResult, TranscribeError> {
        let guard = self.ctx.lock().unwrap();
        let ctx = guard
            .as_ref()
            .ok_or_else(|| TranscribeError::InferenceFailed("model not loaded".to_string()))?;

        let mut state = ctx.create_state().map_err(|e| {
            TranscribeError::InferenceFailed(format!("failed to create state: {e}"))
        })?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("en"));
        params.set_no_context(true);
        params.set_temperature(0.0);
        params.set_no_timestamps(true);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);

        // REQ-008: initial_prompt omitted entirely when None (not set to empty string)
        if let Some(prompt) = vocab_prompt {
            params.set_initial_prompt(prompt);
        }

        state
            .full(params, audio)
            .map_err(|e| TranscribeError::InferenceFailed(format!("{e}")))?;

        // Collect results
        let n_segments = state.full_n_segments();
        let mut text_parts = Vec::new();
        let mut segments = Vec::new();

        for i in 0..n_segments {
            let seg = state.get_segment(i).ok_or_else(|| {
                TranscribeError::InferenceFailed(format!("segment {i} out of bounds"))
            })?;

            let seg_text = seg.to_str_lossy().map_err(|e| {
                TranscribeError::InferenceFailed(format!("failed to get segment text: {e}"))
            })?;
            text_parts.push(seg_text.to_string());

            let no_speech_prob = seg.no_speech_probability();

            // Compute avg_logprob from token-level plog values
            let n_tokens = seg.n_tokens();
            let mut sum_logprob = 0.0_f64;
            let mut token_count = 0_i32;
            for t in 0..n_tokens {
                if let Some(token) = seg.get_token(t) {
                    let data = token.token_data();
                    sum_logprob += data.plog as f64;
                    token_count += 1;
                }
            }
            let avg_logprob = if token_count > 0 {
                (sum_logprob / token_count as f64) as f32
            } else {
                0.0
            };

            // Compute compression_ratio from segment text
            let compression_ratio = compute_compression_ratio(&seg_text);

            segments.push(Segment {
                no_speech_prob,
                avg_logprob,
                compression_ratio,
            });
        }

        let text = text_parts.concat();

        Ok(TranscribeResult { text, segments })
    }
}

/// Computes a compression ratio for hallucination detection.
///
/// Uses the ratio of raw text bytes to unique byte-pair count as a proxy
/// for repetitiveness, similar to Python's zlib-based compression ratio.
fn compute_compression_ratio(text: &str) -> f32 {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }

    // Use flate2-style deflate estimation: count unique bigrams
    let mut bigrams = std::collections::HashSet::new();
    for window in bytes.windows(2) {
        bigrams.insert((window[0], window[1]));
    }

    let raw_len = bytes.len() as f32;
    let unique_bigrams = bigrams.len().max(1) as f32;

    // Ratio: higher means more repetitive (fewer unique bigrams relative to length)
    raw_len / unique_bigrams
}

// REQ-009: Hallucination Detection

/// Checks whether transcription segments indicate a hallucination.
///
/// Rules (in order):
/// 1. Empty segments → false (not a hallucination)
/// 2. All segments have no_speech_prob > 0.6 → true
/// 3. Any segment has avg_logprob < -1.0 AND compression_ratio > 2.4 → true
/// 4. Otherwise → false
pub fn is_hallucination(segments: &[Segment]) -> bool {
    // Rule 1: empty segments → not a hallucination
    if segments.is_empty() {
        return false;
    }

    // Rule 2: all silence
    if segments.iter().all(|s| s.no_speech_prob > 0.6) {
        return true;
    }

    // Rule 3: repetitive hallucination
    if segments
        .iter()
        .any(|s| s.avg_logprob < -1.0 && s.compression_ratio > 2.4)
    {
        return true;
    }

    // Rule 4: otherwise
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-007: Model creates without panic

    #[test]
    fn new_model_is_not_loaded() {
        let model = WhisperModel::new();
        assert!(!model.is_loaded());
    }

    #[test]
    fn load_model_never_returns_model_not_found() {
        // With auto-download, a missing model file triggers a download attempt
        // rather than returning ModelNotFound. The result is either:
        //   - Ok(()) if the download + load succeeds (machine has network + GPU)
        //   - Err(DownloadFailed) if the download fails (CI, no network)
        //   - Err(InferenceFailed) if download succeeds but load fails
        // It should NEVER be Err(ModelNotFound).
        let model = WhisperModel::new();
        let result = model.load_model(None);
        if let Err(TranscribeError::ModelNotFound(msg)) = &result {
            panic!("should not get ModelNotFound with auto-download, got: {msg}");
        }
    }

    #[test]
    fn transcribe_without_load_returns_error() {
        let model = WhisperModel::new();
        let audio = vec![0.0_f32; 16000];
        let result = model.transcribe(&audio, None);
        assert!(result.is_err());
        match result.unwrap_err() {
            TranscribeError::InferenceFailed(msg) => {
                assert!(msg.contains("not loaded"), "unexpected message: {msg}");
            }
            other => panic!("expected InferenceFailed, got: {other}"),
        }
    }

    // TEST-009: Hallucination detection

    #[test]
    fn hallucination_empty_segments_is_false() {
        assert!(!is_hallucination(&[]));
    }

    #[test]
    fn hallucination_all_silence_is_true() {
        let segments = vec![
            Segment {
                no_speech_prob: 0.7,
                avg_logprob: -0.5,
                compression_ratio: 1.0,
            },
            Segment {
                no_speech_prob: 0.8,
                avg_logprob: -0.3,
                compression_ratio: 1.2,
            },
        ];
        assert!(is_hallucination(&segments));
    }

    #[test]
    fn hallucination_not_all_silence_is_false() {
        let segments = vec![
            Segment {
                no_speech_prob: 0.7,
                avg_logprob: -0.5,
                compression_ratio: 1.0,
            },
            Segment {
                no_speech_prob: 0.4, // below 0.6 threshold
                avg_logprob: -0.3,
                compression_ratio: 1.2,
            },
        ];
        assert!(!is_hallucination(&segments));
    }

    #[test]
    fn hallucination_repetitive_is_true() {
        let segments = vec![Segment {
            no_speech_prob: 0.1,
            avg_logprob: -1.5,      // below -1.0
            compression_ratio: 3.0, // above 2.4
        }];
        assert!(is_hallucination(&segments));
    }

    #[test]
    fn hallucination_low_logprob_but_low_compression_is_false() {
        let segments = vec![Segment {
            no_speech_prob: 0.1,
            avg_logprob: -1.5,      // below -1.0
            compression_ratio: 1.5, // below 2.4
        }];
        assert!(!is_hallucination(&segments));
    }

    #[test]
    fn hallucination_high_compression_but_ok_logprob_is_false() {
        let segments = vec![Segment {
            no_speech_prob: 0.1,
            avg_logprob: -0.5,      // above -1.0
            compression_ratio: 3.0, // above 2.4
        }];
        assert!(!is_hallucination(&segments));
    }

    #[test]
    fn hallucination_normal_segment_is_false() {
        let segments = vec![Segment {
            no_speech_prob: 0.1,
            avg_logprob: -0.5,
            compression_ratio: 1.5,
        }];
        assert!(!is_hallucination(&segments));
    }

    #[test]
    fn hallucination_boundary_no_speech_at_0_6_is_false() {
        // Exactly 0.6 is NOT > 0.6, so not silence
        let segments = vec![Segment {
            no_speech_prob: 0.6,
            avg_logprob: -0.5,
            compression_ratio: 1.0,
        }];
        assert!(!is_hallucination(&segments));
    }

    #[test]
    fn hallucination_boundary_logprob_at_minus_1_is_false() {
        // Exactly -1.0 is NOT < -1.0
        let segments = vec![Segment {
            no_speech_prob: 0.1,
            avg_logprob: -1.0,
            compression_ratio: 3.0,
        }];
        assert!(!is_hallucination(&segments));
    }

    #[test]
    fn hallucination_boundary_compression_at_2_4_is_false() {
        // Exactly 2.4 is NOT > 2.4
        let segments = vec![Segment {
            no_speech_prob: 0.1,
            avg_logprob: -1.5,
            compression_ratio: 2.4,
        }];
        assert!(!is_hallucination(&segments));
    }

    // Compression ratio tests

    #[test]
    fn compression_ratio_empty_is_zero() {
        assert_eq!(compute_compression_ratio(""), 0.0);
    }

    #[test]
    fn compression_ratio_repetitive_is_high() {
        let text = "aaa".repeat(100); // very repetitive
        let ratio = compute_compression_ratio(&text);
        assert!(
            ratio > 2.0,
            "expected high ratio for repetitive text, got {ratio}"
        );
    }

    #[test]
    fn compression_ratio_varied_is_low() {
        let text = "The quick brown fox jumps over the lazy dog near the riverbank.";
        let ratio = compute_compression_ratio(text);
        assert!(
            ratio < 2.0,
            "expected low ratio for varied text, got {ratio}"
        );
    }

    // TEST-009: Hallucination with multiple segments where only one triggers rule 3

    #[test]
    fn hallucination_one_bad_segment_among_good_ones() {
        let segments = vec![
            Segment {
                no_speech_prob: 0.1,
                avg_logprob: -0.5,
                compression_ratio: 1.0,
            },
            Segment {
                no_speech_prob: 0.1,
                avg_logprob: -1.5,      // bad
                compression_ratio: 3.0, // bad
            },
            Segment {
                no_speech_prob: 0.1,
                avg_logprob: -0.3,
                compression_ratio: 1.2,
            },
        ];
        assert!(is_hallucination(&segments));
    }

    #[test]
    fn hallucination_single_silence_segment() {
        let segments = vec![Segment {
            no_speech_prob: 0.9,
            avg_logprob: -0.5,
            compression_ratio: 1.0,
        }];
        assert!(is_hallucination(&segments));
    }

    // Compression ratio: single character

    #[test]
    fn compression_ratio_single_char() {
        // Single char → no bigrams → returns raw_len / 1 = 1.0
        let ratio = compute_compression_ratio("a");
        assert_eq!(ratio, 1.0);
    }

    #[test]
    fn compression_ratio_two_chars() {
        // "ab" → 1 bigram → 2 / 1 = 2.0
        let ratio = compute_compression_ratio("ab");
        assert_eq!(ratio, 2.0);
    }

    // TranscribeError display

    #[test]
    fn error_display_model_not_found() {
        let err = TranscribeError::ModelNotFound("test.bin".to_string());
        assert_eq!(format!("{err}"), "model not found: test.bin");
    }

    #[test]
    fn error_display_inference_failed() {
        let err = TranscribeError::InferenceFailed("timeout".to_string());
        assert_eq!(format!("{err}"), "inference failed: timeout");
    }

    #[test]
    fn error_display_download_failed() {
        let err = TranscribeError::DownloadFailed("connection refused".to_string());
        assert_eq!(format!("{err}"), "download failed: connection refused");
    }

    // TranscribeError is Error trait

    #[test]
    fn transcribe_error_is_std_error() {
        let err: Box<dyn std::error::Error> =
            Box::new(TranscribeError::ModelNotFound("x".to_string()));
        assert!(err.to_string().contains("model not found"));
    }

    // TranscribeResult fields

    #[test]
    fn transcribe_result_fields() {
        let result = TranscribeResult {
            text: "hello world".to_string(),
            segments: vec![Segment {
                no_speech_prob: 0.1,
                avg_logprob: -0.5,
                compression_ratio: 1.2,
            }],
        };
        assert_eq!(result.text, "hello world");
        assert_eq!(result.segments.len(), 1);
        assert_eq!(result.segments[0].no_speech_prob, 0.1);
    }
}
