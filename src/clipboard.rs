use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

/// Saves current clipboard, copies text to clipboard, simulates ⌘V, and restores clipboard.
///
/// Steps per REQ-012:
/// 1. Save current clipboard contents as raw bytes via `pbpaste`
/// 2. Copy transcribed text to clipboard via `pbcopy`
/// 3. Wait 150ms
/// 4. Simulate ⌘V via `osascript`
/// 5. Wait 100ms
/// 6. Restore original clipboard bytes via `pbcopy`
pub fn paste_transcription(text: &str) -> io::Result<()> {
    // 1. Save current clipboard as raw bytes
    let original = pbpaste()?;

    // 2. Copy transcribed text to clipboard
    pbcopy(text.as_bytes())?;

    // 3. Wait 150ms
    thread::sleep(Duration::from_millis(150));

    // 4. Simulate ⌘V
    Command::new("osascript")
        .arg("-e")
        .arg("tell application \"System Events\" to keystroke \"v\" using command down")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;

    // 5. Wait 100ms
    thread::sleep(Duration::from_millis(100));

    // 6. Restore original clipboard
    pbcopy(&original)?;

    Ok(())
}

/// Copies text to the system clipboard (without pasting).
pub fn copy_text(text: &str) -> io::Result<()> {
    pbcopy(text.as_bytes())
}

/// Reads current clipboard contents as raw bytes.
fn pbpaste() -> io::Result<Vec<u8>> {
    let output = Command::new("pbpaste").output()?;
    Ok(output.stdout)
}

/// Writes raw bytes to the clipboard.
fn pbcopy(data: &[u8]) -> io::Result<()> {
    let mut child = Command::new("pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    child.stdin.as_mut().unwrap().write_all(data)?;
    child.wait()?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Single test to avoid clipboard races — tests run in parallel and share the system clipboard.
    #[test]
    #[cfg(target_os = "macos")]
    fn pbcopy_pbpaste_round_trip() {
        let original = pbpaste().expect("pbpaste should succeed");

        // Non-empty round-trip with UTF-8 bytes
        let test_data = b"mouthpipe-test-clipboard-\xc3\xa9\xc3\xa0";
        pbcopy(test_data).expect("pbcopy should succeed");
        let result = pbpaste().expect("pbpaste should succeed");
        assert_eq!(
            result, test_data,
            "clipboard round-trip should preserve bytes"
        );

        // Empty round-trip
        pbcopy(b"").expect("pbcopy with empty data should succeed");
        let result = pbpaste().expect("pbpaste should succeed");
        assert_eq!(result, b"", "empty clipboard round-trip should work");

        // Restore original clipboard
        pbcopy(&original).expect("pbcopy restore should succeed");
    }
}
