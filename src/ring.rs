//! Ring buffer state for history browsing (rendered as popup overlay by tui).

/// Number of visible entries in the ring buffer display.
pub const VISIBLE: usize = 8;

/// State for an open ring buffer popup.
pub struct RingState {
    pub entries: Vec<String>,
    pub selected: usize,
}

impl RingState {
    /// Creates a new RingState from history entries (newest first).
    pub fn new(entries: Vec<String>) -> Self {
        Self {
            entries,
            selected: 0,
        }
    }

    /// Move selection up.
    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// Move selection down.
    pub fn down(&mut self) {
        if self.selected < self.entries.len().saturating_sub(1) {
            self.selected += 1;
        }
    }

    /// Returns the currently selected entry text.
    pub fn selected_text(&self) -> Option<&str> {
        self.entries.get(self.selected).map(|s| s.as_str())
    }

    /// Removes the currently selected entry and adjusts the selection.
    /// Returns the removed text, or None if empty.
    pub fn remove_selected(&mut self) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let removed = self.entries.remove(self.selected);
        if self.selected >= self.entries.len() && self.selected > 0 {
            self.selected -= 1;
        }
        Some(removed)
    }

    /// Returns the start index of the visible window.
    pub fn window_start(&self) -> usize {
        let total = self.entries.len();
        if total <= VISIBLE || self.selected < VISIBLE / 2 {
            0
        } else if self.selected >= total - VISIBLE / 2 {
            total - VISIBLE
        } else {
            self.selected - VISIBLE / 2
        }
    }

    /// Returns the visible window of entries around the selected index.
    pub fn visible_window(&self) -> &[String] {
        let total = self.entries.len();
        let start = self.window_start();
        let end = (start + VISIBLE).min(total);
        &self.entries[start..end]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_state_new() {
        let state = RingState::new(vec!["a".into(), "b".into()]);
        assert_eq!(state.selected, 0);
        assert_eq!(state.entries.len(), 2);
    }

    #[test]
    fn ring_state_up_at_zero() {
        let mut state = RingState::new(vec!["a".into(), "b".into()]);
        state.up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn ring_state_down_and_up() {
        let mut state = RingState::new(vec!["a".into(), "b".into(), "c".into()]);
        state.down();
        assert_eq!(state.selected, 1);
        state.down();
        assert_eq!(state.selected, 2);
        state.down(); // clamp
        assert_eq!(state.selected, 2);
        state.up();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn ring_state_selected_text() {
        let state = RingState::new(vec!["hello".into(), "world".into()]);
        assert_eq!(state.selected_text(), Some("hello"));
    }

    #[test]
    fn ring_state_selected_text_empty() {
        let state = RingState::new(vec![]);
        assert_eq!(state.selected_text(), None);
    }

    #[test]
    fn window_start_small_list() {
        let state = RingState::new(vec!["a".into(), "b".into()]);
        assert_eq!(state.window_start(), 0);
    }

    #[test]
    fn window_start_at_beginning() {
        let state = RingState::new((0..10).map(|i| format!("entry {i}")).collect());
        assert_eq!(state.window_start(), 0);
    }

    #[test]
    fn window_start_at_end() {
        let mut state = RingState::new((0..20).map(|i| format!("entry {i}")).collect());
        state.selected = 19;
        assert_eq!(state.window_start(), 12); // 20 - VISIBLE(8)
    }

    #[test]
    fn window_start_middle() {
        let mut state = RingState::new((0..20).map(|i| format!("entry {i}")).collect());
        state.selected = 10;
        assert_eq!(state.window_start(), 6); // 10 - VISIBLE/2(4)
    }

    #[test]
    fn visible_window_small_list() {
        let state = RingState::new(vec!["a".into(), "b".into()]);
        assert_eq!(state.visible_window(), &["a", "b"]);
    }

    #[test]
    fn visible_window_returns_visible_entries() {
        let mut state = RingState::new((0..20).map(|i| format!("entry {i}")).collect());
        state.selected = 10;
        assert_eq!(state.visible_window().len(), VISIBLE);
    }
}
