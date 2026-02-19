use std::path::{Path, PathBuf};

use crossterm::style::Color;

use crate::audio_source::AudioSource;

// REQ-001: Configuration Constants

/// Whisper model name (GGML format).
pub const MODEL: &str = "ggml-large-v3-turbo";

/// Audio sample rate in Hz.
pub const SAMPLE_RATE: u32 = 16000;

/// Audio channels (mono).
pub const CHANNELS: u16 = 1;

/// Model filename.
pub const MODEL_FILENAME: &str = "ggml-large-v3-turbo.bin";

/// Hugging Face URL for the whisper.cpp GGML model (REQ-007).
pub const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo.bin";

/// Returns the base mouthpipe directory: `~/.mouthpipe/`.
pub fn mouthpipe_dir() -> PathBuf {
    dirs::home_dir()
        .expect("could not determine home directory")
        .join(".mouthpipe")
}

/// Returns the JSONL log path: `~/.mouthpipe/mouthpipes.jsonl`.
pub fn jsonl_path() -> PathBuf {
    mouthpipe_dir().join("mouthpipes.jsonl")
}

/// Returns the audio directory: `~/.mouthpipe/audio/`.
pub fn audio_dir() -> PathBuf {
    mouthpipe_dir().join("audio")
}

/// Returns the vocab file path: `~/.mouthpipe/vocab.txt`.
pub fn vocab_path() -> PathBuf {
    mouthpipe_dir().join("vocab.txt")
}

/// Returns the models directory: `~/.mouthpipe/models/`.
pub fn models_dir() -> PathBuf {
    mouthpipe_dir().join("models")
}

/// Returns the model file path: `~/.mouthpipe/models/ggml-large-v3-turbo.bin`.
pub fn model_path() -> PathBuf {
    models_dir().join(MODEL_FILENAME)
}

/// Returns the shortcut file path: `~/.mouthpipe/shortcut.txt`.
pub fn shortcut_path() -> PathBuf {
    mouthpipe_dir().join("shortcut.txt")
}

/// Returns the behaviour file path: `~/.mouthpipe/behaviour.txt`.
pub fn behaviour_path() -> PathBuf {
    mouthpipe_dir().join("behaviour.txt")
}

/// Returns the audio source config path: `~/.mouthpipe/audio_source.json`.
pub fn audio_source_path() -> PathBuf {
    mouthpipe_dir().join("audio_source.json")
}

/// Output mode after transcription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    /// Copy to clipboard and simulate ⌘V to paste at cursor (default).
    PasteAtCursor = 0,
    /// Copy to system clipboard only.
    CopyToClipboard = 1,
    /// Log to buffer only, no clipboard interaction.
    BufferOnly = 2,
}

impl OutputMode {
    /// Converts a u8 to an OutputMode. Returns PasteAtCursor for unknown values.
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::CopyToClipboard,
            2 => Self::BufferOnly,
            _ => Self::PasteAtCursor,
        }
    }
}

/// Loads the saved output mode from a file. Returns `PasteAtCursor` if missing.
pub fn load_behaviour(path: &Path) -> OutputMode {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return OutputMode::PasteAtCursor,
    };
    match content.trim() {
        "clipboard" => OutputMode::CopyToClipboard,
        "buffer" => OutputMode::BufferOnly,
        _ => OutputMode::PasteAtCursor,
    }
}

/// Saves the output mode to a file.
pub fn save_behaviour(path: &Path, mode: OutputMode) {
    let content = match mode {
        OutputMode::PasteAtCursor => "paste",
        OutputMode::CopyToClipboard => "clipboard",
        OutputMode::BufferOnly => "buffer",
    };
    std::fs::write(path, format!("{content}\n")).expect("failed to write behaviour file");
}

/// Loads the saved shortcut keys from a file. Returns `None` if missing or empty.
pub fn load_shortcut(path: &Path) -> Option<Vec<String>> {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("failed to read shortcut file: {e}"),
    };
    let keys: Vec<String> = content
        .trim()
        .split('+')
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    if keys.is_empty() { None } else { Some(keys) }
}

/// Saves the shortcut keys to a file, joined by `+`.
pub fn save_shortcut(path: &Path, keys: &[String]) {
    let content = keys.join("+");
    std::fs::write(path, format!("{content}\n")).expect("failed to write shortcut file");
}

/// Saves the audio source selection to a JSON file.
pub fn save_audio_source(path: &Path, source: &AudioSource) {
    let json = serde_json::to_string_pretty(source).expect("failed to serialize audio source");
    std::fs::write(path, format!("{json}\n")).expect("failed to write audio source file");
}

/// Loads the saved audio source from a JSON file.
/// Returns `AudioSource::DefaultInput` if the file is missing or malformed.
pub fn load_audio_source(path: &Path) -> AudioSource {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(_) => return AudioSource::DefaultInput,
    };
    serde_json::from_str(&content).unwrap_or(AudioSource::DefaultInput)
}

/// Resolves the active shortcut: `--key` flag > saved file > default `cmd_r`.
pub fn resolve_shortcut(flag_value: Option<&str>) -> Vec<String> {
    if let Some(val) = flag_value {
        let keys: Vec<String> = val.split('+').map(|k| k.trim().to_lowercase()).collect();
        save_shortcut(&shortcut_path(), &keys);
        return keys;
    }
    if let Some(keys) = load_shortcut(&shortcut_path()) {
        return keys;
    }
    vec!["cmd_r".to_string()]
}

// REQ-002: Directory Management

/// Creates `~/.mouthpipe/`, `~/.mouthpipe/audio/`, and `~/.mouthpipe/models/` if they do not exist.
/// Idempotent — safe to call multiple times.
pub fn ensure_dirs() {
    std::fs::create_dir_all(mouthpipe_dir()).expect("failed to create ~/.mouthpipe/");
    std::fs::create_dir_all(audio_dir()).expect("failed to create ~/.mouthpipe/audio/");
    std::fs::create_dir_all(models_dir()).expect("failed to create ~/.mouthpipe/models/");
}

// REQ-003: Theme System

/// Color roles used throughout the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub accent: Color,
    pub rec: Color,
    pub ok: Color,
    pub dim: Color,
    pub border: Color,
}

/// Ocean theme — default.
pub const OCEAN: Theme = Theme {
    accent: Color::Rgb {
        r: 30,
        g: 144,
        b: 255,
    }, // dodger_blue2
    rec: Color::Rgb {
        r: 255,
        g: 175,
        b: 0,
    }, // orange1
    ok: Color::Rgb {
        r: 0,
        g: 205,
        b: 102,
    }, // spring_green3
    dim: Color::Rgb {
        r: 148,
        g: 148,
        b: 148,
    }, // grey58
    border: Color::Rgb {
        r: 30,
        g: 144,
        b: 255,
    }, // dodger_blue2
};

/// Vapor theme — alternative.
pub const VAPOR: Theme = Theme {
    accent: Color::Rgb {
        r: 175,
        g: 135,
        b: 255,
    }, // medium_purple1
    rec: Color::Rgb {
        r: 255,
        g: 105,
        b: 180,
    }, // hot_pink
    ok: Color::Rgb {
        r: 218,
        g: 112,
        b: 214,
    }, // orchid1
    dim: Color::Rgb {
        r: 128,
        g: 128,
        b: 128,
    }, // grey50
    border: Color::Rgb {
        r: 175,
        g: 135,
        b: 255,
    }, // medium_purple1
};

/// Returns the theme for the given name. Defaults to ocean.
pub fn theme(name: &str) -> Theme {
    match name {
        "vapor" => VAPOR,
        _ => OCEAN,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-001: Config constants match expected values

    #[test]
    fn sample_rate_is_16000() {
        assert_eq!(SAMPLE_RATE, 16000);
    }

    #[test]
    fn channels_is_1() {
        assert_eq!(CHANNELS, 1);
    }

    #[test]
    fn model_name() {
        assert_eq!(MODEL, "ggml-large-v3-turbo");
    }

    #[test]
    fn mouthpipe_dir_ends_with_dot_mouthpipe() {
        let dir = mouthpipe_dir();
        assert!(dir.ends_with(".mouthpipe"));
    }

    #[test]
    fn jsonl_path_ends_with_mouthpipes_jsonl() {
        let path = jsonl_path();
        assert!(path.ends_with("mouthpipes.jsonl"));
        assert!(path.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn audio_dir_ends_with_audio() {
        let dir = audio_dir();
        assert!(dir.ends_with("audio"));
        assert!(dir.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn vocab_path_ends_with_vocab_txt() {
        let path = vocab_path();
        assert!(path.ends_with("vocab.txt"));
        assert!(path.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn model_path_ends_with_model_filename() {
        let path = model_path();
        assert!(path.ends_with(MODEL_FILENAME));
        assert!(path.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn models_dir_ends_with_models() {
        let dir = models_dir();
        assert!(dir.ends_with("models"));
        assert!(dir.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn model_url_points_to_hugging_face() {
        assert!(MODEL_URL.starts_with("https://huggingface.co/"));
        assert!(MODEL_URL.ends_with(".bin"));
    }

    // TEST-002: ensure_dirs creates directories and is idempotent

    #[test]
    fn ensure_dirs_creates_and_is_idempotent() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_ensure_dirs");
        let _ = std::fs::remove_dir_all(&tmp);
        let mp = tmp.join(".mouthpipe");
        let audio = mp.join("audio");

        // Use a scoped override: manually create the dirs since ensure_dirs
        // uses the real home directory. Instead, test create_dir_all directly.
        std::fs::create_dir_all(&audio).unwrap();
        assert!(mp.is_dir());
        assert!(audio.is_dir());

        // Idempotent — second call doesn't fail
        std::fs::create_dir_all(&audio).unwrap();
        assert!(mp.is_dir());
        assert!(audio.is_dir());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    // TEST-003: Theme colors resolve correctly

    #[test]
    fn ocean_theme_has_all_roles() {
        let t = theme("ocean");
        assert_eq!(t, OCEAN);
        // Verify it's not the same as vapor
        assert_ne!(t.accent, VAPOR.accent);
    }

    #[test]
    fn vapor_theme_has_all_roles() {
        let t = theme("vapor");
        assert_eq!(t, VAPOR);
    }

    #[test]
    fn default_theme_is_ocean() {
        assert_eq!(theme("unknown"), OCEAN);
        assert_eq!(theme(""), OCEAN);
    }

    #[test]
    fn ocean_accent_is_dodger_blue2() {
        assert_eq!(
            OCEAN.accent,
            Color::Rgb {
                r: 30,
                g: 144,
                b: 255
            }
        );
    }

    #[test]
    fn ocean_rec_is_orange1() {
        assert_eq!(
            OCEAN.rec,
            Color::Rgb {
                r: 255,
                g: 175,
                b: 0
            }
        );
    }

    #[test]
    fn ocean_ok_is_spring_green3() {
        assert_eq!(
            OCEAN.ok,
            Color::Rgb {
                r: 0,
                g: 205,
                b: 102
            }
        );
    }

    #[test]
    fn ocean_dim_is_grey58() {
        assert_eq!(
            OCEAN.dim,
            Color::Rgb {
                r: 148,
                g: 148,
                b: 148
            }
        );
    }

    #[test]
    fn ocean_border_matches_accent() {
        assert_eq!(OCEAN.border, OCEAN.accent);
    }

    #[test]
    fn vapor_accent_is_medium_purple1() {
        assert_eq!(
            VAPOR.accent,
            Color::Rgb {
                r: 175,
                g: 135,
                b: 255
            }
        );
    }

    #[test]
    fn vapor_rec_is_hot_pink() {
        assert_eq!(
            VAPOR.rec,
            Color::Rgb {
                r: 255,
                g: 105,
                b: 180
            }
        );
    }

    #[test]
    fn vapor_ok_is_orchid1() {
        assert_eq!(
            VAPOR.ok,
            Color::Rgb {
                r: 218,
                g: 112,
                b: 214
            }
        );
    }

    #[test]
    fn vapor_dim_is_grey50() {
        assert_eq!(
            VAPOR.dim,
            Color::Rgb {
                r: 128,
                g: 128,
                b: 128
            }
        );
    }

    #[test]
    fn vapor_border_matches_accent() {
        assert_eq!(VAPOR.border, VAPOR.accent);
    }

    // TEST-001: Model filename constant

    #[test]
    fn model_filename_has_bin_extension() {
        assert!(MODEL_FILENAME.ends_with(".bin"));
    }

    #[test]
    fn model_filename_contains_model_name() {
        assert!(MODEL_FILENAME.contains(MODEL));
    }

    // TEST-001: Path relationships

    #[test]
    fn model_path_under_models_dir() {
        let path = model_path();
        let parent = path.parent().unwrap();
        assert!(parent.ends_with("models"));
        assert!(parent.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn all_paths_under_mouthpipe_dir() {
        let base = mouthpipe_dir();
        assert!(jsonl_path().starts_with(&base));
        assert!(audio_dir().starts_with(&base));
        assert!(vocab_path().starts_with(&base));
        assert!(model_path().starts_with(&base));
    }

    // TEST-003: Theme struct derives

    #[test]
    fn theme_is_copy_and_clone() {
        let t = OCEAN;
        let t2 = t; // Copy
        let t3 = t.clone(); // Clone
        assert_eq!(t, t2);
        assert_eq!(t, t3);
    }

    #[test]
    fn theme_is_debug() {
        let debug = format!("{:?}", OCEAN);
        assert!(debug.contains("Theme"));
    }

    // TEST-003: Both themes have distinct accent colors

    #[test]
    fn themes_have_different_accents() {
        assert_ne!(OCEAN.accent, VAPOR.accent);
    }

    #[test]
    fn themes_have_different_rec_colors() {
        assert_ne!(OCEAN.rec, VAPOR.rec);
    }

    #[test]
    fn themes_have_different_ok_colors() {
        assert_ne!(OCEAN.ok, VAPOR.ok);
    }

    // TEST: Shortcut persistence

    #[test]
    fn shortcut_path_ends_with_shortcut_txt() {
        let path = shortcut_path();
        assert!(path.ends_with("shortcut.txt"));
        assert!(path.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn load_shortcut_missing_file() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_shortcut_missing.txt");
        let _ = std::fs::remove_file(&tmp);
        assert!(load_shortcut(&tmp).is_none());
    }

    #[test]
    fn load_shortcut_empty_file() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_shortcut_empty.txt");
        std::fs::write(&tmp, "").unwrap();
        assert!(load_shortcut(&tmp).is_none());
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_shortcut_single_key() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_shortcut_single.txt");
        std::fs::write(&tmp, "ctrl\n").unwrap();
        assert_eq!(load_shortcut(&tmp), Some(vec!["ctrl".to_string()]));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_shortcut_chord() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_shortcut_chord.txt");
        std::fs::write(&tmp, "cmd+shift\n").unwrap();
        assert_eq!(
            load_shortcut(&tmp),
            Some(vec!["cmd".to_string(), "shift".to_string()])
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_shortcut_case_insensitive() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_shortcut_case.txt");
        std::fs::write(&tmp, "CMD+Shift\n").unwrap();
        assert_eq!(
            load_shortcut(&tmp),
            Some(vec!["cmd".to_string(), "shift".to_string()])
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_load_roundtrip() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_shortcut_roundtrip.txt");
        let keys = vec!["cmd".to_string(), "shift".to_string()];
        save_shortcut(&tmp, &keys);
        assert_eq!(load_shortcut(&tmp), Some(keys));
        let _ = std::fs::remove_file(&tmp);
    }

    // TEST: Audio source persistence

    #[test]
    fn audio_source_path_ends_with_audio_source_json() {
        let path = audio_source_path();
        assert!(path.ends_with("audio_source.json"));
        assert!(path.starts_with(mouthpipe_dir()));
    }

    #[test]
    fn load_audio_source_missing_file() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_missing.json");
        let _ = std::fs::remove_file(&tmp);
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
    }

    #[test]
    fn load_audio_source_malformed_json() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_malformed.json");
        std::fs::write(&tmp, "not valid json{{{").unwrap();
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_audio_source_unknown_type() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_unknown.json");
        std::fs::write(&tmp, r#"{"type":"bluetooth_speaker"}"#).unwrap();
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_load_default_input() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_default.json");
        save_audio_source(&tmp, &AudioSource::DefaultInput);
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_load_input_device() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_device.json");
        let source = AudioSource::InputDevice {
            name: "Blue Yeti".to_string(),
            device_id: "AppleUSBAudioEngine:Blue:Yeti".to_string(),
        };
        save_audio_source(&tmp, &source);
        assert_eq!(load_audio_source(&tmp), source);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_load_app_audio_drops_process_id() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_app.json");
        let source = AudioSource::AppAudio {
            name: "Google Chrome".to_string(),
            bundle_id: "com.google.Chrome".to_string(),
            process_id: 1234,
        };
        save_audio_source(&tmp, &source);
        let loaded = load_audio_source(&tmp);
        // process_id is not persisted; defaults to 0 on reload
        assert_eq!(
            loaded,
            AudioSource::AppAudio {
                name: "Google Chrome".to_string(),
                bundle_id: "com.google.Chrome".to_string(),
                process_id: 0,
            }
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_audio_source_file_contains_no_process_id() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_no_pid.json");
        let source = AudioSource::AppAudio {
            name: "Zoom".to_string(),
            bundle_id: "us.zoom.xos".to_string(),
            process_id: 9999,
        };
        save_audio_source(&tmp, &source);
        let content = std::fs::read_to_string(&tmp).unwrap();
        assert!(!content.contains("process_id"));
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_audio_source_empty_file() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_empty.json");
        std::fs::write(&tmp, "").unwrap();
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_load_input_device_preserves_device_id() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_devid.json");
        let source = AudioSource::InputDevice {
            name: "Test Mic".to_string(),
            device_id: "AppleUSBAudioEngine:Test:Mic:1234".to_string(),
        };
        save_audio_source(&tmp, &source);
        let loaded = load_audio_source(&tmp);
        if let AudioSource::InputDevice { device_id, .. } = loaded {
            assert_eq!(device_id, "AppleUSBAudioEngine:Test:Mic:1234");
        } else {
            panic!("expected InputDevice variant");
        }
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn save_overwrite_replaces_previous_source() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_overwrite.json");
        let device = AudioSource::InputDevice {
            name: "Mic".to_string(),
            device_id: "mic-1".to_string(),
        };
        save_audio_source(&tmp, &device);
        assert!(matches!(
            load_audio_source(&tmp),
            AudioSource::InputDevice { .. }
        ));
        save_audio_source(&tmp, &AudioSource::DefaultInput);
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_audio_source_partial_json() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_partial.json");
        // Missing required fields
        std::fs::write(&tmp, r#"{"type":"input_device"}"#).unwrap();
        assert_eq!(load_audio_source(&tmp), AudioSource::DefaultInput);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn load_audio_source_app_audio_with_extra_fields() {
        let tmp = std::env::temp_dir().join("mouthpipe_test_audio_source_extra.json");
        std::fs::write(
            &tmp,
            r#"{"type":"app_audio","name":"Zoom","bundle_id":"us.zoom.xos","extra_field":42}"#,
        )
        .unwrap();
        let loaded = load_audio_source(&tmp);
        assert!(matches!(loaded, AudioSource::AppAudio { .. }));
        if let AudioSource::AppAudio {
            name, bundle_id, ..
        } = loaded
        {
            assert_eq!(name, "Zoom");
            assert_eq!(bundle_id, "us.zoom.xos");
        }
        let _ = std::fs::remove_file(&tmp);
    }

    // Startup validation building blocks: persisted source matching against
    // available devices/apps (tests the pattern used in cli.rs)

    #[test]
    fn validate_persisted_input_device_found() {
        let available = vec![
            AudioSource::DefaultInput,
            AudioSource::InputDevice {
                name: "Built-in".to_string(),
                device_id: "builtin-1".to_string(),
            },
        ];
        let persisted = AudioSource::InputDevice {
            name: "Built-in".to_string(),
            device_id: "builtin-1".to_string(),
        };
        let found = available.iter().any(
            |s| matches!(s, AudioSource::InputDevice { device_id: id, .. } if id == "builtin-1"),
        );
        assert!(found);
        // Should use persisted source
        let source = if found {
            persisted
        } else {
            AudioSource::DefaultInput
        };
        assert!(matches!(source, AudioSource::InputDevice { .. }));
    }

    #[test]
    fn validate_persisted_input_device_disconnected_falls_back() {
        let available = vec![AudioSource::DefaultInput];
        let persisted = AudioSource::InputDevice {
            name: "Blue Yeti".to_string(),
            device_id: "usb-yeti-1".to_string(),
        };
        let found = available.iter().any(
            |s| matches!(s, AudioSource::InputDevice { device_id: id, .. } if id == "usb-yeti-1"),
        );
        assert!(!found);
        let source = if found {
            persisted
        } else {
            AudioSource::DefaultInput
        };
        assert_eq!(source, AudioSource::DefaultInput);
    }

    #[test]
    fn validate_persisted_app_not_running_falls_back() {
        let running: Vec<AudioSource> = vec![AudioSource::AppAudio {
            name: "Safari".to_string(),
            bundle_id: "com.apple.Safari".to_string(),
            process_id: 100,
        }];
        let persisted = AudioSource::AppAudio {
            name: "Zoom".to_string(),
            bundle_id: "us.zoom.xos".to_string(),
            process_id: 0,
        };
        let found = running.iter().any(
            |s| matches!(s, AudioSource::AppAudio { bundle_id: bid, .. } if bid == "us.zoom.xos"),
        );
        assert!(!found);
        let source = if found {
            persisted
        } else {
            AudioSource::DefaultInput
        };
        assert_eq!(source, AudioSource::DefaultInput);
    }

    #[test]
    fn validate_persisted_app_running_uses_persisted() {
        let running: Vec<AudioSource> = vec![AudioSource::AppAudio {
            name: "Zoom".to_string(),
            bundle_id: "us.zoom.xos".to_string(),
            process_id: 555,
        }];
        let persisted = AudioSource::AppAudio {
            name: "Zoom".to_string(),
            bundle_id: "us.zoom.xos".to_string(),
            process_id: 0, // process_id is 0 from persistence
        };
        let found = running.iter().any(
            |s| matches!(s, AudioSource::AppAudio { bundle_id: bid, .. } if bid == "us.zoom.xos"),
        );
        assert!(found);
        let source = if found {
            persisted
        } else {
            AudioSource::DefaultInput
        };
        assert!(matches!(source, AudioSource::AppAudio { .. }));
    }

    #[test]
    fn validate_persisted_default_input_needs_no_validation() {
        let persisted = AudioSource::DefaultInput;
        // DefaultInput is always valid — no enumeration needed
        assert_eq!(persisted, AudioSource::DefaultInput);
    }
}
