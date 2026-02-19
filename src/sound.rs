use std::io::Write;
use std::process::{Command, Stdio};

static ON_MP3: &[u8] = include_bytes!("../sounds/on.mp3");
static OFF_MP3: &[u8] = include_bytes!("../sounds/off.mp3");

/// Plays the "on" sound asynchronously (non-blocking).
/// Failures are silently ignored.
pub fn play_on() {
    play_embedded(ON_MP3, "on.mp3");
}

/// Plays the "off" sound asynchronously (non-blocking).
/// Failures are silently ignored.
pub fn play_off() {
    play_embedded(OFF_MP3, "off.mp3");
}

fn play_embedded(data: &[u8], filename: &str) {
    let dir = std::env::temp_dir().join("mouthpipe-sounds");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }

    let path = dir.join(filename);

    // Write the file if it doesn't exist or has wrong size
    if !path.exists() || std::fs::metadata(&path).is_ok_and(|m| m.len() != data.len() as u64) {
        let mut file = match std::fs::File::create(&path) {
            Ok(f) => f,
            Err(_) => return,
        };
        if file.write_all(data).is_err() {
            return;
        }
    }

    // Spawn afplay without waiting
    let _ = Command::new("afplay")
        .arg(&path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_sounds_are_nonempty() {
        assert!(!ON_MP3.is_empty(), "on.mp3 should be embedded");
        assert!(!OFF_MP3.is_empty(), "off.mp3 should be embedded");
    }

    #[test]
    fn embedded_sounds_have_mp3_header() {
        // MP3 files start with 0xFF 0xFB (or similar sync word) or ID3 tag
        assert!(
            ON_MP3[0] == 0xFF || (ON_MP3[0] == b'I' && ON_MP3[1] == b'D'),
            "on.mp3 should have valid MP3 header"
        );
        assert!(
            OFF_MP3[0] == 0xFF || (OFF_MP3[0] == b'I' && OFF_MP3[1] == b'D'),
            "off.mp3 should have valid MP3 header"
        );
    }

    #[test]
    fn play_embedded_writes_temp_file() {
        let temp_dir = std::env::temp_dir().join("mouthpipe-sounds");
        let _ = std::fs::create_dir_all(&temp_dir);

        play_embedded(ON_MP3, "test_on.mp3");

        let path = temp_dir.join("test_on.mp3");
        assert!(path.exists(), "temp file should be written");
        let contents = std::fs::read(&path).unwrap();
        assert_eq!(
            contents.len(),
            ON_MP3.len(),
            "temp file should match embedded data"
        );

        // Cleanup
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn play_on_does_not_panic() {
        // Just verify it doesn't panic — actual playback may or may not work in CI
        play_on();
    }

    #[test]
    fn play_off_does_not_panic() {
        play_off();
    }

    // TEST-013: Embedded sounds have reasonable size

    #[test]
    fn on_mp3_has_reasonable_size() {
        // MP3 files are typically at least a few KB
        assert!(ON_MP3.len() > 100, "on.mp3 should be more than 100 bytes");
    }

    #[test]
    fn off_mp3_has_reasonable_size() {
        assert!(OFF_MP3.len() > 100, "off.mp3 should be more than 100 bytes");
    }

    // TEST-013: Idempotent temp file writing

    #[test]
    fn play_embedded_idempotent() {
        let temp_dir = std::env::temp_dir().join("mouthpipe-sounds");
        let _ = std::fs::create_dir_all(&temp_dir);

        // Write twice — should not fail
        play_embedded(ON_MP3, "test_idempotent.mp3");
        play_embedded(ON_MP3, "test_idempotent.mp3");

        let path = temp_dir.join("test_idempotent.mp3");
        assert!(path.exists());

        let _ = std::fs::remove_file(&path);
    }
}
