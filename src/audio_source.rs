#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::fmt;

/// An audio capture source (REQ-019).
///
/// Supports microphone input via cpal and application audio via ScreenCaptureKit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AudioSource {
    /// Default system input device (current behavior).
    DefaultInput,
    /// A specific named input device.
    InputDevice { name: String, device_id: String },
    /// Audio output from a running application (macOS 13+ only).
    AppAudio {
        name: String,
        bundle_id: String,
        #[serde(skip_serializing, default)]
        process_id: u32,
    },
}

impl fmt::Display for AudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AudioSource::DefaultInput => write!(f, "Default input"),
            AudioSource::InputDevice { name, .. } => write!(f, "{name}"),
            AudioSource::AppAudio { name, .. } => write!(f, "{name}"),
        }
    }
}

/// An item in the audio source selection popup (REQ-022).
///
/// Combines section headers (non-selectable) with selectable audio sources.
#[derive(Debug, Clone)]
pub enum AudioSourceItem {
    /// A non-selectable section header (e.g., "INPUT DEVICES").
    SectionHeader(String),
    /// A selectable audio source.
    Source(AudioSource),
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-019: AudioSource Display

    #[test]
    fn display_default_input() {
        assert_eq!(AudioSource::DefaultInput.to_string(), "Default input");
    }

    #[test]
    fn display_input_device() {
        let source = AudioSource::InputDevice {
            name: "Blue Yeti".to_string(),
            device_id: "AppleUSBAudioEngine:Blue:Yeti".to_string(),
        };
        assert_eq!(source.to_string(), "Blue Yeti");
    }

    #[test]
    fn display_app_audio() {
        let source = AudioSource::AppAudio {
            name: "Google Chrome".to_string(),
            bundle_id: "com.google.Chrome".to_string(),
            process_id: 1234,
        };
        assert_eq!(source.to_string(), "Google Chrome");
    }

    // TEST-019: AudioSource serialization

    #[test]
    fn serialize_default_input() {
        let source = AudioSource::DefaultInput;
        let json = serde_json::to_string(&source).unwrap();
        assert_eq!(json, r#"{"type":"default_input"}"#);
    }

    #[test]
    fn serialize_input_device() {
        let source = AudioSource::InputDevice {
            name: "Blue Yeti".to_string(),
            device_id: "AppleUSBAudioEngine:Blue:Yeti".to_string(),
        };
        let json = serde_json::to_string(&source).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["type"], "input_device");
        assert_eq!(parsed["name"], "Blue Yeti");
        assert_eq!(parsed["device_id"], "AppleUSBAudioEngine:Blue:Yeti");
    }

    #[test]
    fn serialize_app_audio_excludes_process_id() {
        let source = AudioSource::AppAudio {
            name: "Google Chrome".to_string(),
            bundle_id: "com.google.Chrome".to_string(),
            process_id: 1234,
        };
        let json = serde_json::to_string(&source).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["type"], "app_audio");
        assert_eq!(parsed["name"], "Google Chrome");
        assert_eq!(parsed["bundle_id"], "com.google.Chrome");
        assert!(parsed.get("process_id").is_none());
    }

    // TEST-019: AudioSource deserialization

    #[test]
    fn deserialize_default_input() {
        let json = r#"{"type":"default_input"}"#;
        let source: AudioSource = serde_json::from_str(json).unwrap();
        assert_eq!(source, AudioSource::DefaultInput);
    }

    #[test]
    fn deserialize_input_device() {
        let json = r#"{"type":"input_device","name":"Blue Yeti","device_id":"AppleUSBAudioEngine:Blue:Yeti"}"#;
        let source: AudioSource = serde_json::from_str(json).unwrap();
        assert_eq!(
            source,
            AudioSource::InputDevice {
                name: "Blue Yeti".to_string(),
                device_id: "AppleUSBAudioEngine:Blue:Yeti".to_string(),
            }
        );
    }

    #[test]
    fn deserialize_app_audio_without_process_id() {
        let json = r#"{"type":"app_audio","name":"Google Chrome","bundle_id":"com.google.Chrome"}"#;
        let source: AudioSource = serde_json::from_str(json).unwrap();
        assert_eq!(
            source,
            AudioSource::AppAudio {
                name: "Google Chrome".to_string(),
                bundle_id: "com.google.Chrome".to_string(),
                process_id: 0,
            }
        );
    }

    // TEST-019: Round-trip serialization

    #[test]
    fn roundtrip_default_input() {
        let source = AudioSource::DefaultInput;
        let json = serde_json::to_string(&source).unwrap();
        let restored: AudioSource = serde_json::from_str(&json).unwrap();
        assert_eq!(source, restored);
    }

    #[test]
    fn roundtrip_input_device() {
        let source = AudioSource::InputDevice {
            name: "MacBook Pro Microphone".to_string(),
            device_id: "BuiltInMicrophoneDevice".to_string(),
        };
        let json = serde_json::to_string(&source).unwrap();
        let restored: AudioSource = serde_json::from_str(&json).unwrap();
        assert_eq!(source, restored);
    }

    #[test]
    fn roundtrip_app_audio() {
        let original = AudioSource::AppAudio {
            name: "Zoom".to_string(),
            bundle_id: "us.zoom.xos".to_string(),
            process_id: 5678,
        };
        let json = serde_json::to_string(&original).unwrap();
        let restored: AudioSource = serde_json::from_str(&json).unwrap();
        // process_id is not persisted, so it defaults to 0 on restore
        assert_eq!(
            restored,
            AudioSource::AppAudio {
                name: "Zoom".to_string(),
                bundle_id: "us.zoom.xos".to_string(),
                process_id: 0,
            }
        );
    }

    // TEST-019: Malformed JSON

    #[test]
    fn deserialize_unknown_type_fails() {
        let json = r#"{"type":"bluetooth_speaker"}"#;
        let result = serde_json::from_str::<AudioSource>(json);
        assert!(result.is_err());
    }

    #[test]
    fn deserialize_missing_type_fails() {
        let json = r#"{"name":"Blue Yeti"}"#;
        let result = serde_json::from_str::<AudioSource>(json);
        assert!(result.is_err());
    }

    // TEST-019: AudioSourceItem

    #[test]
    fn audio_source_item_section_header() {
        let item = AudioSourceItem::SectionHeader("INPUT DEVICES".to_string());
        match item {
            AudioSourceItem::SectionHeader(label) => assert_eq!(label, "INPUT DEVICES"),
            _ => panic!("expected SectionHeader"),
        }
    }

    #[test]
    fn audio_source_item_source() {
        let item = AudioSourceItem::Source(AudioSource::DefaultInput);
        match item {
            AudioSourceItem::Source(s) => assert_eq!(s, AudioSource::DefaultInput),
            _ => panic!("expected Source"),
        }
    }

    // TEST-019: Clone and equality

    #[test]
    fn audio_source_clone_eq() {
        let source = AudioSource::InputDevice {
            name: "Test".to_string(),
            device_id: "test-id".to_string(),
        };
        let cloned = source.clone();
        assert_eq!(source, cloned);
    }

    #[test]
    fn default_input_is_default_variant() {
        let source = AudioSource::DefaultInput;
        assert!(matches!(source, AudioSource::DefaultInput));
    }
}
