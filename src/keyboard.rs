use std::collections::HashSet;

use rdev::{Event, EventType, Key, listen};

// REQ-010: Global Keyboard Listener
// REQ-011: Accessibility Permission

/// Default shortcut: right Command held.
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
/// Left modifier variants normalize to their generic form (e.g. `MetaLeft` → `"cmd"`),
/// but `MetaRight` intentionally stays as `"cmd_r"` — this asymmetry is the core
/// mechanism that makes the right ⌘ shortcut work.
pub fn normalize_key(key: &Key) -> String {
    match key {
        Key::MetaLeft => "cmd".to_string(),
        Key::MetaRight => "cmd_r".to_string(),
        Key::ShiftLeft => "shift".to_string(),
        Key::ShiftRight => "shift".to_string(),
        Key::ControlLeft => "ctrl".to_string(),
        Key::ControlRight => "ctrl".to_string(),
        Key::Alt => "alt".to_string(),
        Key::AltGr => "alt".to_string(),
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

/// Returns the display string for the default shortcut.
pub fn shortcut_display() -> String {
    SHORTCUT
        .iter()
        .map(|k| key_display_name(k))
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Starts the global keyboard listener. Blocks the calling thread.
///
/// Calls `on_press` when the shortcut is fully pressed (all keys in `SHORTCUT` held)
/// and `on_release` when the shortcut is no longer fully held.
///
/// The caller is responsible for managing recording state to prevent redundant calls.
pub fn start_listener<P, R>(mut on_press: P, mut on_release: R) -> Result<(), ListenerError>
where
    P: FnMut() + Send + 'static,
    R: FnMut() + Send + 'static,
{
    let shortcut: HashSet<String> = SHORTCUT.iter().map(|s| s.to_string()).collect();
    let mut pressed_keys: HashSet<String> = HashSet::new();
    let mut shortcut_active = false;

    let callback = move |event: Event| match event.event_type {
        EventType::KeyPress(key) => {
            let normalized = normalize_key(&key);
            pressed_keys.insert(normalized);

            if !shortcut_active && shortcut.is_subset(&pressed_keys) {
                shortcut_active = true;
                on_press();
            }
        }
        EventType::KeyRelease(key) => {
            let normalized = normalize_key(&key);
            pressed_keys.remove(&normalized);

            if shortcut_active && !shortcut.is_subset(&pressed_keys) {
                shortcut_active = false;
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
    fn normalize_cmd_l_to_cmd() {
        assert_eq!(normalize_key(&Key::MetaLeft), "cmd");
    }

    #[test]
    fn normalize_cmd_r_stays_cmd_r() {
        assert_eq!(normalize_key(&Key::MetaRight), "cmd_r");
    }

    #[test]
    fn normalize_shift_l_to_shift() {
        assert_eq!(normalize_key(&Key::ShiftLeft), "shift");
    }

    #[test]
    fn normalize_shift_r_to_shift() {
        assert_eq!(normalize_key(&Key::ShiftRight), "shift");
    }

    #[test]
    fn normalize_ctrl_l_to_ctrl() {
        assert_eq!(normalize_key(&Key::ControlLeft), "ctrl");
    }

    #[test]
    fn normalize_ctrl_r_to_ctrl() {
        assert_eq!(normalize_key(&Key::ControlRight), "ctrl");
    }

    #[test]
    fn normalize_alt_to_alt() {
        assert_eq!(normalize_key(&Key::Alt), "alt");
    }

    #[test]
    fn normalize_altgr_to_alt() {
        assert_eq!(normalize_key(&Key::AltGr), "alt");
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
        let display = shortcut_display();
        assert_eq!(display, "Right \u{2318}");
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
    fn shortcut_set_does_not_match_cmd() {
        let shortcut: HashSet<String> = SHORTCUT.iter().map(|s| s.to_string()).collect();
        let mut pressed = HashSet::new();
        pressed.insert("cmd".to_string());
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
}
