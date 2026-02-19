use std::path::{Path, PathBuf};

use chrono::Utc;
use hound::{SampleFormat, WavSpec, WavWriter};

const SAMPLE_RATE: u32 = 16_000;
const CHANNELS: u16 = 1;
const BITS_PER_SAMPLE: u16 = 16;

/// Converts f32 samples to i16 by multiplying by 32767 and casting.
fn f32_to_i16(sample: f32) -> i16 {
    (sample * 32767.0) as i16
}

/// Returns the audio directory path (`~/.mouthpipe/audio/`).
fn audio_dir() -> PathBuf {
    dirs::home_dir()
        .expect("home directory not found")
        .join(".mouthpipe")
        .join("audio")
}

/// Generates a WAV filename from the current UTC time.
/// Format: `YYYYMMDD_HHMMSS.wav`
fn wav_filename() -> String {
    Utc::now().format("%Y%m%d_%H%M%S.wav").to_string()
}

/// Saves f32 audio samples as a 16-bit PCM WAV file to `~/.mouthpipe/audio/`.
///
/// Returns the absolute path to the saved file.
pub fn save_wav(samples: &[f32]) -> std::io::Result<PathBuf> {
    let dir = audio_dir();
    std::fs::create_dir_all(&dir)?;

    let path = dir.join(wav_filename());
    write_wav(&path, samples)?;
    Ok(path)
}

/// Writes f32 audio samples as a 16-bit PCM WAV file to the given path.
pub fn write_wav(path: &Path, samples: &[f32]) -> std::io::Result<()> {
    let spec = WavSpec {
        channels: CHANNELS,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: BITS_PER_SAMPLE,
        sample_format: SampleFormat::Int,
    };

    let mut writer = WavWriter::create(path, spec).map_err(std::io::Error::other)?;

    for &sample in samples {
        writer
            .write_sample(f32_to_i16(sample))
            .map_err(std::io::Error::other)?;
    }

    writer.finalize().map_err(std::io::Error::other)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::WavReader;

    #[test]
    fn f32_to_i16_conversion() {
        assert_eq!(f32_to_i16(0.0), 0);
        assert_eq!(f32_to_i16(1.0), 32767);
        assert_eq!(f32_to_i16(-1.0), -32767);
        assert_eq!(f32_to_i16(0.5), 16383);
        assert_eq!(f32_to_i16(-0.5), -16383);
    }

    #[test]
    fn wav_round_trip() {
        let samples: Vec<f32> = vec![0.0, 0.5, -0.5, 1.0, -1.0, 0.25, -0.25];

        let dir = std::env::temp_dir().join("mouthpipe-test-wav");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("round_trip.wav");

        write_wav(&path, &samples).unwrap();

        // Read back and verify header
        let reader = WavReader::open(&path).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.sample_rate, 16_000);
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.bits_per_sample, 16);
        assert_eq!(spec.sample_format, SampleFormat::Int);

        // Verify sample values match conversion
        let read_samples: Vec<i16> = reader.into_samples::<i16>().map(|s| s.unwrap()).collect();
        let expected: Vec<i16> = samples.iter().map(|&s| f32_to_i16(s)).collect();
        assert_eq!(read_samples, expected);

        // Cleanup
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn wav_empty_samples() {
        let dir = std::env::temp_dir().join("mouthpipe-test-wav");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("empty.wav");

        write_wav(&path, &[]).unwrap();

        let reader = WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().sample_rate, 16_000);
        assert_eq!(reader.len(), 0);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn wav_filename_format() {
        let name = wav_filename();
        assert!(name.ends_with(".wav"));
        // YYYYMMDD_HHMMSS.wav = 19 chars
        assert_eq!(name.len(), 19);
        assert_eq!(&name[8..9], "_");
    }

    #[test]
    fn audio_dir_under_home() {
        let dir = audio_dir();
        let home = dirs::home_dir().unwrap();
        assert!(dir.starts_with(&home));
        assert!(dir.ends_with("audio"));
    }

    // TEST-NFR-005-D: WAV compatibility with Python wave module format

    #[test]
    fn wav_header_matches_python_spec() {
        let dir = std::env::temp_dir().join("mouthpipe-test-wav-compat");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("compat.wav");

        let samples = vec![0.5_f32; 16000]; // 1 second
        write_wav(&path, &samples).unwrap();

        let reader = WavReader::open(&path).unwrap();
        let spec = reader.spec();

        // These must match Python's wave module expectations
        assert_eq!(spec.sample_rate, 16_000, "sample rate must be 16kHz");
        assert_eq!(spec.channels, 1, "must be mono");
        assert_eq!(spec.bits_per_sample, 16, "must be 16-bit");
        assert_eq!(spec.sample_format, SampleFormat::Int, "must be PCM integer");

        // Verify sample count
        assert_eq!(reader.len(), 16000, "should have 16000 samples");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    // TEST-006: f32_to_i16 extreme/edge values

    #[test]
    fn f32_to_i16_small_positive() {
        // Very small positive value
        let result = f32_to_i16(0.00001);
        assert_eq!(result, 0); // 0.00001 * 32767 ≈ 0.32 → truncates to 0
    }

    #[test]
    fn f32_to_i16_near_boundary() {
        // Close to maximum
        let result = f32_to_i16(0.999);
        assert_eq!(result, 32734); // 0.999 * 32767 ≈ 32734.233
    }

    // TEST-006: WAV write and read with realistic audio signal

    #[test]
    fn wav_sine_wave_round_trip() {
        let dir = std::env::temp_dir().join("mouthpipe-test-wav-sine");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sine.wav");

        // Generate 1 second of 440Hz sine wave
        let samples: Vec<f32> = (0..16000)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16000.0).sin() * 0.8)
            .collect();

        write_wav(&path, &samples).unwrap();

        let reader = WavReader::open(&path).unwrap();
        assert_eq!(reader.len(), 16000);

        let read_samples: Vec<i16> = reader.into_samples::<i16>().map(|s| s.unwrap()).collect();
        // Verify the first few samples match our conversion
        for i in 0..10 {
            let expected = f32_to_i16(samples[i]);
            assert_eq!(read_samples[i], expected, "sample {i} mismatch");
        }

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    // TEST-006: Large file write

    #[test]
    fn wav_large_file() {
        let dir = std::env::temp_dir().join("mouthpipe-test-wav-large");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("large.wav");

        // 10 seconds of audio
        let samples = vec![0.1_f32; 160_000];
        write_wav(&path, &samples).unwrap();

        let reader = WavReader::open(&path).unwrap();
        assert_eq!(reader.len(), 160_000);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
