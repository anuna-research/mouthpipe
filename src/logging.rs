use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

use chrono::{DateTime, Utc};
use crossterm::style::Stylize;
use serde::{Deserialize, Serialize};

use crate::config;
use crate::tui;

// REQ-018: JSONL Logging

/// A single JSONL log entry, byte-compatible with the Python version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub ts: String,
    pub text: String,
    pub audio: String,
    pub duration_s: f64,
    pub words: u64,
}

/// Computed stats from the JSONL log.
pub struct LogStats {
    pub total_words: u64,
    pub avg_wpm: f64,
    pub count: u64,
}

/// Appends a JSONL log entry to `~/.mouthpipe/mouthpipes.jsonl`.
pub fn append_entry(text: &str, audio_path: &Path, duration_s: f64, words: u64) {
    let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string();
    let duration_s = (duration_s * 100.0).round() / 100.0;
    let entry = LogEntry {
        ts,
        text: text.to_string(),
        audio: audio_path.to_string_lossy().to_string(),
        duration_s,
        words,
    };

    let path = config::jsonl_path();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("failed to open mouthpipes.jsonl");

    let mut line = serde_json::to_string(&entry).expect("failed to serialize log entry");
    line.push('\n');
    file.write_all(line.as_bytes())
        .expect("failed to write log entry");
}

/// Reads all valid entries from the JSONL log, skipping malformed lines.
pub fn read_entries(path: &Path) -> Vec<LogEntry> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };

    let reader = BufReader::new(file);
    let mut entries = Vec::new();

    for line in reader.lines() {
        let Ok(line) = line else { continue };
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<LogEntry>(&line) {
            entries.push(entry);
        }
    }

    entries
}

/// Deletes the most recent entry matching `text` from the JSONL log.
/// Rewrites the file without the matched line.
pub fn delete_entry(path: &Path, text: &str) {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return,
    };

    let reader = BufReader::new(file);
    let mut lines: Vec<String> = reader.lines().map_while(Result::ok).collect();

    // Find the last line whose text field matches, and remove it
    if let Some(pos) = lines.iter().rposition(|line| {
        serde_json::from_str::<LogEntry>(line)
            .map(|e| e.text == text)
            .unwrap_or(false)
    }) {
        lines.remove(pos);
        let mut content = lines.join("\n");
        if !content.is_empty() {
            content.push('\n');
        }
        fs::write(path, content).expect("failed to rewrite mouthpipes.jsonl");
    }
}

/// Computes stats from the JSONL log: total_words, avg_wpm, count.
pub fn load_stats() -> LogStats {
    let entries = read_entries(&config::jsonl_path());

    let count = entries.len() as u64;
    let total_words: u64 = entries.iter().map(|e| e.words).sum();
    let total_duration_s: f64 = entries.iter().map(|e| e.duration_s).sum();

    let avg_wpm = if total_duration_s > 0.0 {
        total_words as f64 / (total_duration_s / 60.0)
    } else {
        0.0
    };

    LogStats {
        total_words,
        avg_wpm,
        count,
    }
}

/// Displays the last N log entries in a themed table.
pub fn show_log(n: usize) {
    let theme = config::theme("ocean");
    let path = config::jsonl_path();

    if !path.exists() {
        println!("{}", "No mouthpipes yet.".with(theme.dim));
        return;
    }

    let entries = read_entries(&path);

    if entries.is_empty() {
        println!("{}", "No mouthpipes yet.".with(theme.dim));
        return;
    }

    let start = entries.len().saturating_sub(n);
    let display_entries: Vec<tui::LogEntry> = entries[start..]
        .iter()
        .map(|e| {
            let time = DateTime::parse_from_rfc3339(&e.ts)
                .or_else(|_| {
                    // Handle the +00:00 suffix format from chrono's format!
                    DateTime::parse_from_str(&e.ts, "%Y-%m-%dT%H:%M:%S%.f+00:00")
                })
                .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
                .unwrap_or_else(|_| e.ts.clone());

            tui::LogEntry {
                time,
                text: e.text.clone(),
                duration_s: e.duration_s,
                words: e.words,
            }
        })
        .collect();

    tui::print_log_table(&theme, &display_entries);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_jsonl(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("mouthpipe_test_logging");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn log_entry_serialization_roundtrip() {
        let entry = LogEntry {
            ts: "2026-02-18T12:34:56.789012+00:00".to_string(),
            text: "hello world".to_string(),
            audio: "/Users/x/.mouthpipe/audio/20260218_123456.wav".to_string(),
            duration_s: 3.45,
            words: 2,
        };

        let json = serde_json::to_string(&entry).unwrap();
        let parsed: LogEntry = serde_json::from_str(&json).unwrap();

        assert_eq!(parsed.ts, entry.ts);
        assert_eq!(parsed.text, entry.text);
        assert_eq!(parsed.audio, entry.audio);
        assert_eq!(parsed.duration_s, entry.duration_s);
        assert_eq!(parsed.words, entry.words);
    }

    #[test]
    fn log_entry_has_all_fields() {
        let entry = LogEntry {
            ts: "2026-02-18T12:34:56.789012+00:00".to_string(),
            text: "test".to_string(),
            audio: "/path/to/audio.wav".to_string(),
            duration_s: 1.23,
            words: 1,
        };

        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("\"ts\""));
        assert!(json.contains("\"text\""));
        assert!(json.contains("\"audio\""));
        assert!(json.contains("\"duration_s\""));
        assert!(json.contains("\"words\""));
    }

    #[test]
    fn duration_rounded_to_2_decimals() {
        let val: f64 = 3.456789;
        let rounded = (val * 100.0).round() / 100.0;
        assert_eq!(rounded, 3.46);
    }

    #[test]
    fn duration_exact_2_decimals() {
        let val: f64 = 3.45;
        let rounded = (val * 100.0).round() / 100.0;
        assert_eq!(rounded, 3.45);
    }

    #[test]
    fn word_count_whitespace_split() {
        let text = "hello world foo bar";
        assert_eq!(text.split_whitespace().count(), 4);
    }

    #[test]
    fn word_count_empty() {
        let text = "";
        assert_eq!(text.split_whitespace().count(), 0);
    }

    #[test]
    fn word_count_extra_whitespace() {
        let text = "  hello   world  ";
        assert_eq!(text.split_whitespace().count(), 2);
    }

    #[test]
    fn read_entries_missing_file() {
        let path = std::path::Path::new("/nonexistent/mouthpipes.jsonl");
        let entries = read_entries(path);
        assert!(entries.is_empty());
    }

    #[test]
    fn read_entries_empty_file() {
        let path = temp_jsonl("empty.jsonl");
        std::fs::write(&path, "").unwrap();
        let entries = read_entries(&path);
        assert!(entries.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_entries_valid_entries() {
        let path = temp_jsonl("valid.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(file, r#"{{"ts":"2026-02-18T12:00:00.000000+00:00","text":"hello","audio":"/a.wav","duration_s":1.5,"words":1}}"#).unwrap();
        writeln!(file, r#"{{"ts":"2026-02-18T12:01:00.000000+00:00","text":"world","audio":"/b.wav","duration_s":2.0,"words":1}}"#).unwrap();

        let entries = read_entries(&path);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, "hello");
        assert_eq!(entries[1].text, "world");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_entries_skips_malformed_lines() {
        let path = temp_jsonl("malformed.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(file, r#"{{"ts":"2026-02-18T12:00:00.000000+00:00","text":"good","audio":"/a.wav","duration_s":1.0,"words":1}}"#).unwrap();
        writeln!(file, "this is not json").unwrap();
        writeln!(file, r#"{{"ts":"2026-02-18T12:01:00.000000+00:00","text":"also good","audio":"/b.wav","duration_s":2.0,"words":2}}"#).unwrap();
        writeln!(file, "").unwrap(); // empty line

        let entries = read_entries(&path);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, "good");
        assert_eq!(entries[1].text, "also good");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_stats_empty() {
        // load_stats uses config::jsonl_path() which points to user's home.
        // Test the computation logic directly instead.
        let entries: Vec<LogEntry> = vec![];
        let total_words: u64 = entries.iter().map(|e| e.words).sum();
        let total_duration_s: f64 = entries.iter().map(|e| e.duration_s).sum();
        let count = entries.len() as u64;
        let avg_wpm = if total_duration_s > 0.0 {
            total_words as f64 / (total_duration_s / 60.0)
        } else {
            0.0
        };
        assert_eq!(total_words, 0);
        assert_eq!(avg_wpm, 0.0);
        assert_eq!(count, 0);
    }

    #[test]
    fn load_stats_computation() {
        let entries = vec![
            LogEntry {
                ts: "2026-02-18T12:00:00.000000+00:00".to_string(),
                text: "hello world".to_string(),
                audio: "/a.wav".to_string(),
                duration_s: 2.0,
                words: 2,
            },
            LogEntry {
                ts: "2026-02-18T12:01:00.000000+00:00".to_string(),
                text: "foo bar baz".to_string(),
                audio: "/b.wav".to_string(),
                duration_s: 3.0,
                words: 3,
            },
        ];

        let total_words: u64 = entries.iter().map(|e| e.words).sum();
        let total_duration_s: f64 = entries.iter().map(|e| e.duration_s).sum();
        let count = entries.len() as u64;
        let avg_wpm = if total_duration_s > 0.0 {
            total_words as f64 / (total_duration_s / 60.0)
        } else {
            0.0
        };

        assert_eq!(total_words, 5);
        assert_eq!(count, 2);
        // 5 words / (5.0s / 60.0) = 5 / 0.0833... = 60.0 wpm
        assert!((avg_wpm - 60.0).abs() < 0.01);
    }

    #[test]
    fn avg_wpm_zero_when_no_duration() {
        let total_words = 10u64;
        let total_duration_s = 0.0f64;
        let avg_wpm = if total_duration_s > 0.0 {
            total_words as f64 / (total_duration_s / 60.0)
        } else {
            0.0
        };
        assert_eq!(avg_wpm, 0.0);
    }

    #[test]
    fn timestamp_format_has_plus_suffix() {
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string();
        assert!(ts.ends_with("+00:00"));
        assert!(!ts.ends_with("Z"));
        // Should have microsecond precision
        assert!(ts.len() >= 32);
    }

    #[test]
    fn timestamp_parses_back() {
        let ts = "2026-02-18T12:34:56.789012+00:00";
        let parsed = DateTime::parse_from_rfc3339(ts);
        assert!(parsed.is_ok());
        let dt = parsed.unwrap();
        assert_eq!(
            dt.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2026-02-18 12:34:56"
        );
    }

    #[test]
    fn json_schema_matches_python() {
        // Verify the JSON output matches the expected Python-compatible schema
        let entry = LogEntry {
            ts: "2026-02-18T12:34:56.789012+00:00".to_string(),
            text: "transcribed text".to_string(),
            audio: "/Users/x/.mouthpipe/audio/20260218_123456.wav".to_string(),
            duration_s: 3.45,
            words: 5,
        };

        let json: serde_json::Value = serde_json::to_value(&entry).unwrap();
        assert!(json.get("ts").unwrap().is_string());
        assert!(json.get("text").unwrap().is_string());
        assert!(json.get("audio").unwrap().is_string());
        assert!(json.get("duration_s").unwrap().is_f64());
        assert!(json.get("words").unwrap().is_u64());
    }

    // TEST-NFR-005-A: Python-generated JSONL parseable by Rust

    #[test]
    fn python_compatible_jsonl_parses() {
        // Simulates a JSONL line written by the Python version
        let python_json = r#"{"ts": "2026-02-18T12:34:56.789012+00:00", "text": "hello world", "audio": "/Users/x/.mouthpipe/audio/20260218_123456.wav", "duration_s": 3.45, "words": 2}"#;
        let entry: LogEntry = serde_json::from_str(python_json).unwrap();
        assert_eq!(entry.ts, "2026-02-18T12:34:56.789012+00:00");
        assert_eq!(entry.text, "hello world");
        assert_eq!(entry.audio, "/Users/x/.mouthpipe/audio/20260218_123456.wav");
        assert_eq!(entry.duration_s, 3.45);
        assert_eq!(entry.words, 2);
    }

    // TEST-NFR-005-B: Rust-generated JSONL matches Python schema

    #[test]
    fn rust_generated_jsonl_matches_python_schema() {
        let entry = LogEntry {
            ts: "2026-02-18T12:34:56.789012+00:00".to_string(),
            text: "hello world".to_string(),
            audio: "/Users/x/.mouthpipe/audio/20260218_123456.wav".to_string(),
            duration_s: 3.45,
            words: 2,
        };

        let json = serde_json::to_string(&entry).unwrap();

        // Verify all field names are present (not renamed by serde)
        assert!(json.contains("\"ts\":"));
        assert!(json.contains("\"text\":"));
        assert!(json.contains("\"audio\":"));
        assert!(json.contains("\"duration_s\":"));
        assert!(json.contains("\"words\":"));

        // Verify no extra fields
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        let obj = parsed.as_object().unwrap();
        assert_eq!(obj.len(), 5, "should have exactly 5 fields");
    }

    // TEST-018: JSONL multi-entry read and last-N behavior

    #[test]
    fn read_entries_preserves_order() {
        let path = temp_jsonl("order.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        for i in 0..5 {
            writeln!(file, r#"{{"ts":"2026-02-18T12:0{}:00.000000+00:00","text":"msg{}","audio":"/a.wav","duration_s":1.0,"words":1}}"#, i, i).unwrap();
        }

        let entries = read_entries(&path);
        assert_eq!(entries.len(), 5);
        for i in 0..5 {
            assert_eq!(entries[i].text, format!("msg{i}"));
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn read_entries_last_n() {
        let path = temp_jsonl("last_n.jsonl");
        let mut file = std::fs::File::create(&path).unwrap();
        for i in 0..10 {
            writeln!(file, r#"{{"ts":"2026-02-18T12:0{}:00.000000+00:00","text":"msg{}","audio":"/a.wav","duration_s":1.0,"words":1}}"#, i % 10, i).unwrap();
        }

        let entries = read_entries(&path);
        let n = 3;
        let start = entries.len().saturating_sub(n);
        let last_n = &entries[start..];
        assert_eq!(last_n.len(), 3);
        assert_eq!(last_n[0].text, "msg7");
        assert_eq!(last_n[1].text, "msg8");
        assert_eq!(last_n[2].text, "msg9");
        let _ = std::fs::remove_file(&path);
    }

    // TEST-018: Stats computation edge cases

    #[test]
    fn load_stats_single_entry() {
        let entries = vec![LogEntry {
            ts: "2026-02-18T12:00:00.000000+00:00".to_string(),
            text: "one two three".to_string(),
            audio: "/a.wav".to_string(),
            duration_s: 1.0,
            words: 3,
        }];

        let total_words: u64 = entries.iter().map(|e| e.words).sum();
        let total_duration_s: f64 = entries.iter().map(|e| e.duration_s).sum();
        let avg_wpm = total_words as f64 / (total_duration_s / 60.0);

        assert_eq!(total_words, 3);
        // 3 words / (1.0s / 60.0) = 180 wpm
        assert!((avg_wpm - 180.0).abs() < 0.01);
    }

    // TEST-018: Duration rounding in append_entry

    #[test]
    fn duration_rounding_values() {
        // Verify rounding formula works for various inputs
        // Note: 1.005 rounds to 1.0 (not 1.01) due to IEEE 754 float representation
        let cases: Vec<(f64, f64)> = vec![
            (1.0, 1.0),
            (1.006, 1.01), // rounds up
            (1.004, 1.0),  // rounds down
            (3.456, 3.46),
            (0.0, 0.0),
            (99.999, 100.0),
        ];
        for (input, expected) in cases {
            let rounded = (input * 100.0).round() / 100.0;
            assert_eq!(rounded, expected, "rounding {input} should give {expected}");
        }
    }

    // TEST-018: Timestamp microsecond precision

    #[test]
    fn timestamp_has_microsecond_precision() {
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string();
        // Format: 2026-02-18T12:34:56.789012+00:00
        // The fractional part should have 6 digits
        let dot_pos = ts.find('.').expect("should have decimal point");
        let plus_pos = ts.find('+').expect("should have + for timezone");
        let fractional = &ts[dot_pos + 1..plus_pos];
        assert_eq!(
            fractional.len(),
            6,
            "expected 6-digit microsecond precision, got '{fractional}'"
        );
    }

    // TEST-018: LogEntry clone and debug

    #[test]
    fn log_entry_is_clone_and_debug() {
        let entry = LogEntry {
            ts: "2026-02-18T12:34:56.789012+00:00".to_string(),
            text: "test".to_string(),
            audio: "/a.wav".to_string(),
            duration_s: 1.0,
            words: 1,
        };
        let cloned = entry.clone();
        assert_eq!(cloned.text, entry.text);
        let debug = format!("{:?}", entry);
        assert!(debug.contains("LogEntry"));
    }
}
