use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rdev::{Event, EventType, Key, listen};

// REQ-010: Global Keyboard Listener
// REQ-011: Accessibility Permission

// macOS Accessibility API — triggers the native permission prompt
#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: *const std::ffi::c_void;
    static kCFBooleanTrue: *const std::ffi::c_void;
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
    fn CFDictionaryCreate(
        allocator: *const std::ffi::c_void,
        keys: *const *const std::ffi::c_void,
        values: *const *const std::ffi::c_void,
        num_values: isize,
        key_callbacks: *const u8,
        value_callbacks: *const u8,
    ) -> *const std::ffi::c_void;
    fn CFRelease(cf: *const std::ffi::c_void);
}

/// Checks whether the process has accessibility permission.
/// If `prompt` is true and permission is not granted, shows the native macOS
/// dialog asking the user to enable it in System Settings.
#[cfg(target_os = "macos")]
pub fn check_accessibility(prompt: bool) -> bool {
    unsafe {
        if !prompt {
            return AXIsProcessTrustedWithOptions(std::ptr::null());
        }

        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        let trusted = AXIsProcessTrustedWithOptions(options);
        CFRelease(options);
        trusted
    }
}

/// Stub for non-macOS platforms.
#[cfg(not(target_os = "macos"))]
pub fn check_accessibility(_prompt: bool) -> bool {
    true
}

/// Default shortcut: right Command held.
#[cfg(test)]
pub const SHORTCUT: &[&str] = &["cmd_r"];

/// Errors from the keyboard listener.
#[derive(Debug)]
pub enum ListenerError {
    PermissionDenied,
    ListenerFailed(String),
}

impl std::fmt::Display for ListenerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ListenerError::PermissionDenied => write!(
                f,
                "Accessibility permission required.\n\
                 Enable in: System Settings > Privacy & Security > Accessibility"
            ),
            ListenerError::ListenerFailed(msg) => write!(f, "keyboard listener failed: {msg}"),
        }
    }
}

impl std::error::Error for ListenerError {}

/// Normalizes an rdev `Key` to a canonical string name.
///
/// Each modifier key gets a distinct left/right name so that any single
/// modifier can be used as a dedicated shortcut without conflicting with
/// the opposite side.
pub fn normalize_key(key: &Key) -> String {
    match key {
        Key::MetaLeft => "cmd_l".to_string(),
        Key::MetaRight => "cmd_r".to_string(),
        Key::ShiftLeft => "shift_l".to_string(),
        Key::ShiftRight => "shift_r".to_string(),
        Key::ControlLeft => "ctrl_l".to_string(),
        Key::ControlRight => "ctrl_r".to_string(),
        Key::Alt => "alt_l".to_string(),
        Key::AltGr => "alt_r".to_string(),
        other => format!("{other:?}").to_lowercase(),
    }
}

/// Returns a human-readable display name for a normalized key string.
pub fn key_display_name(key: &str) -> &str {
    match key {
        "cmd" => "\u{2318}",
        "cmd_l" => "Left \u{2318}",
        "cmd_r" => "Right \u{2318}",
        "ctrl" => "\u{2303}",
        "ctrl_l" => "Left \u{2303}",
        "ctrl_r" => "Right \u{2303}",
        "alt" => "\u{2325}",
        "alt_l" => "Left \u{2325}",
        "alt_r" => "Right \u{2325}",
        "shift" => "\u{21e7}",
        "shift_l" => "Left \u{21e7}",
        "shift_r" => "Right \u{21e7}",
        other => other,
    }
}

/// Returns the display string for the given shortcut keys.
pub fn shortcut_display(keys: &[String]) -> String {
    keys.iter()
        .map(|k| key_display_name(k))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Maximum hold duration for a tap to count as "short" (for double-tap detection).
const SHORT_TAP_MS: u128 = 300;

/// Maximum gap between two short taps for a double-tap.
const DOUBLE_TAP_WINDOW_MS: u128 = 500;

/// Starts the global keyboard listener. Blocks the calling thread.
///
/// `shortcut` is a shared set of key names — when all keys in the set are held,
/// `on_press` fires. The set can be mutated at runtime to change the shortcut.
///
/// `on_double_tap` is called when the shortcut key is tapped twice quickly
/// (each hold < 300ms, gap < 500ms).
///
/// `on_key` receives all key events as `(normalized_name, is_press)`. If it returns
/// `true`, the event is consumed and shortcut logic is skipped.
///
/// The caller is responsible for managing recording state to prevent redundant calls.
pub fn start_listener<P, R, D, K>(
    shortcut: Arc<Mutex<HashSet<String>>>,
    mut on_press: P,
    mut on_release: R,
    mut on_double_tap: D,
    mut on_key: K,
) -> Result<(), ListenerError>
where
    P: FnMut() + Send + 'static,
    R: FnMut() + Send + 'static,
    D: FnMut() + Send + 'static,
    K: FnMut(&str, bool) -> bool + Send + 'static,
{
    let mut pressed_keys: HashSet<String> = HashSet::new();
    let mut shortcut_active = false;
    let mut press_time: Option<Instant> = None;

    // Double-tap state
    let mut last_short_tap: Option<Instant> = None;

    // Minimum hold duration to debounce macOS modifier key oscillation
    const DEBOUNCE_MS: u128 = 80;

    let callback = move |event: Event| match event.event_type {
        EventType::KeyPress(key) => {
            let normalized = normalize_key(&key);

            // Route to on_key first — if consumed, skip shortcut logic
            if on_key(&normalized, true) {
                return;
            }

            pressed_keys.insert(normalized);

            let current_shortcut = shortcut.lock().unwrap().clone();
            if !shortcut_active && current_shortcut.is_subset(&pressed_keys) {
                shortcut_active = true;
                press_time = Some(Instant::now());
                on_press();
            }
        }
        EventType::KeyRelease(key) => {
            let normalized = normalize_key(&key);

            // Route to on_key first — if consumed, skip shortcut logic
            if on_key(&normalized, false) {
                return;
            }

            pressed_keys.remove(&normalized);

            let current_shortcut = shortcut.lock().unwrap().clone();
            if shortcut_active && !current_shortcut.is_subset(&pressed_keys) {
                // Debounce: ignore spurious releases within DEBOUNCE_MS of press
                if let Some(t) = press_time
                    && t.elapsed().as_millis() < DEBOUNCE_MS
                {
                    // Re-insert the key — treat as still held
                    pressed_keys.insert(normalize_key(&key));
                    return;
                }
                shortcut_active = false;

                // Double-tap detection: check if this was a short tap
                let hold_ms = press_time
                    .map(|t| t.elapsed().as_millis())
                    .unwrap_or(u128::MAX);
                if hold_ms < SHORT_TAP_MS {
                    if let Some(prev) = last_short_tap
                        && prev.elapsed().as_millis() < DOUBLE_TAP_WINDOW_MS
                    {
                        // Double-tap detected — on_double_tap handles cleanup
                        on_double_tap();
                        last_short_tap = None;
                        return;
                    }
                    last_short_tap = Some(Instant::now());
                } else {
                    last_short_tap = None;
                }

                on_release();
            }
        }
        _ => {}
    };

    listen(callback).map_err(|e| match e {
        rdev::ListenError::EventTapError => ListenerError::PermissionDenied,
        other => ListenerError::ListenerFailed(format!("{other:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-010: Key normalization

    #[test]
    fn normalize_cmd_l_to_cmd_l() {
        assert_eq!(normalize_key(&Key::MetaLeft), "cmd_l");
    }

    #[test]
    fn normalize_cmd_r_stays_cmd_r() {
        assert_eq!(normalize_key(&Key::MetaRight), "cmd_r");
    }

    #[test]
    fn normalize_shift_l_to_shift_l() {
        assert_eq!(normalize_key(&Key::ShiftLeft), "shift_l");
    }

    #[test]
    fn normalize_shift_r_to_shift_r() {
        assert_eq!(normalize_key(&Key::ShiftRight), "shift_r");
    }

    #[test]
    fn normalize_ctrl_l_to_ctrl_l() {
        assert_eq!(normalize_key(&Key::ControlLeft), "ctrl_l");
    }

    #[test]
    fn normalize_ctrl_r_to_ctrl_r() {
        assert_eq!(normalize_key(&Key::ControlRight), "ctrl_r");
    }

    #[test]
    fn normalize_alt_to_alt_l() {
        assert_eq!(normalize_key(&Key::Alt), "alt_l");
    }

    #[test]
    fn normalize_altgr_to_alt_r() {
        assert_eq!(normalize_key(&Key::AltGr), "alt_r");
    }

    #[test]
    fn normalize_passthrough_unmapped() {
        let key = Key::Space;
        let result = normalize_key(&key);
        assert_eq!(result, "space");
    }

    // TEST-010: Key display names

    #[test]
    fn display_name_cmd() {
        assert_eq!(key_display_name("cmd"), "\u{2318}");
    }

    #[test]
    fn display_name_cmd_r() {
        assert_eq!(key_display_name("cmd_r"), "Right \u{2318}");
    }

    #[test]
    fn display_name_ctrl() {
        assert_eq!(key_display_name("ctrl"), "\u{2303}");
    }

    #[test]
    fn display_name_alt() {
        assert_eq!(key_display_name("alt"), "\u{2325}");
    }

    #[test]
    fn display_name_shift() {
        assert_eq!(key_display_name("shift"), "\u{21e7}");
    }

    #[test]
    fn display_name_unknown_passthrough() {
        assert_eq!(key_display_name("space"), "space");
    }

    // TEST-010: Shortcut display

    #[test]
    fn shortcut_display_is_right_cmd() {
        let keys = vec!["cmd_r".to_string()];
        let display = shortcut_display(&keys);
        assert_eq!(display, "Right \u{2318}");
    }

    #[test]
    fn shortcut_display_chord() {
        let keys = vec!["cmd".to_string(), "shift".to_string()];
        let display = shortcut_display(&keys);
        assert_eq!(display, "\u{2318} + \u{21e7}");
    }

    // TEST-010: Shortcut set matching

    #[test]
    fn shortcut_set_matches_cmd_r() {
        let shortcut: HashSet<String> = SHORTCUT.iter().map(|s| s.to_string()).collect();
        let mut pressed = HashSet::new();
        pressed.insert("cmd_r".to_string());
        assert!(shortcut.is_subset(&pressed));
    }

    #[test]
    fn shortcut_set_does_not_match_cmd_l() {
        let shortcut: HashSet<String> = SHORTCUT.iter().map(|s| s.to_string()).collect();
        let mut pressed = HashSet::new();
        pressed.insert("cmd_l".to_string());
        assert!(!shortcut.is_subset(&pressed));
    }

    #[test]
    fn shortcut_set_matches_with_extras() {
        let shortcut: HashSet<String> = SHORTCUT.iter().map(|s| s.to_string()).collect();
        let mut pressed = HashSet::new();
        pressed.insert("cmd_r".to_string());
        pressed.insert("shift".to_string());
        assert!(shortcut.is_subset(&pressed));
    }

    // TEST-011: Error messages

    #[test]
    fn permission_denied_error_message() {
        let err = ListenerError::PermissionDenied;
        let msg = format!("{err}");
        assert!(msg.contains("Accessibility"));
        assert!(msg.contains("System Settings"));
        assert!(msg.contains("Privacy & Security"));
    }

    #[test]
    fn listener_failed_error_message() {
        let err = ListenerError::ListenerFailed("test error".to_string());
        let msg = format!("{err}");
        assert!(msg.contains("test error"));
    }

    // TEST-010: Shortcut is specifically cmd_r

    #[test]
    fn shortcut_contains_cmd_r() {
        assert_eq!(SHORTCUT, &["cmd_r"]);
    }

    #[test]
    fn shortcut_has_one_key() {
        assert_eq!(SHORTCUT.len(), 1);
    }

    // TEST-010: Pressed keys simulation — full cycle

    #[test]
    fn shortcut_press_release_cycle() {
        let shortcut: HashSet<String> = SHORTCUT.iter().map(|s| s.to_string()).collect();
        let mut pressed: HashSet<String> = HashSet::new();

        // Start: nothing pressed, shortcut not active
        assert!(!shortcut.is_subset(&pressed));

        // Press cmd_r → shortcut active
        pressed.insert("cmd_r".to_string());
        assert!(shortcut.is_subset(&pressed));

        // Release cmd_r → shortcut inactive
        pressed.remove("cmd_r");
        assert!(!shortcut.is_subset(&pressed));
    }

    // TEST-010: Normalize key for letter keys

    #[test]
    fn normalize_letter_key() {
        let result = normalize_key(&Key::KeyA);
        assert_eq!(result, "keya");
    }

    // TEST-011: ListenerError is Error trait

    #[test]
    fn listener_error_is_std_error() {
        let err: Box<dyn std::error::Error> = Box::new(ListenerError::PermissionDenied);
        assert!(err.to_string().contains("Accessibility"));
    }

    // TEST-010: Display names for left/right variants

    #[test]
    fn display_name_cmd_l() {
        assert_eq!(key_display_name("cmd_l"), "Left \u{2318}");
    }

    #[test]
    fn display_name_ctrl_l() {
        assert_eq!(key_display_name("ctrl_l"), "Left \u{2303}");
    }

    #[test]
    fn display_name_ctrl_r() {
        assert_eq!(key_display_name("ctrl_r"), "Right \u{2303}");
    }

    #[test]
    fn display_name_alt_l() {
        assert_eq!(key_display_name("alt_l"), "Left \u{2325}");
    }

    #[test]
    fn display_name_alt_r() {
        assert_eq!(key_display_name("alt_r"), "Right \u{2325}");
    }

    #[test]
    fn display_name_shift_l() {
        assert_eq!(key_display_name("shift_l"), "Left \u{21e7}");
    }

    #[test]
    fn display_name_shift_r() {
        assert_eq!(key_display_name("shift_r"), "Right \u{21e7}");
    }
}
