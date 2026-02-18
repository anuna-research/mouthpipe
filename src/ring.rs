use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use crossterm::terminal;

use crate::clipboard;
use crate::config;
use crate::logging;
use crate::tui;

/// Key events the ring buffer UI handles.
pub enum RingEvent {
    /// Wake-up signal sent when the ring buffer is activated.
    Activate,
    Up,
    Down,
    Enter,
    Escape,
}

/// Shared ring buffer state accessible from the keyboard listener thread.
pub struct RingBuffer {
    active: Arc<AtomicBool>,
    tx: Sender<RingEvent>,
}

impl RingBuffer {
    /// Creates a new ring buffer and its event receiver.
    pub fn new() -> (Self, Receiver<RingEvent>) {
        let (tx, rx) = mpsc::channel();
        let ring = RingBuffer {
            active: Arc::new(AtomicBool::new(false)),
            tx,
        };
        (ring, rx)
    }

    /// Returns whether the ring buffer UI is currently active.
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    /// Activates the ring buffer UI.
    pub fn activate(&self) {
        self.active.store(true, Ordering::SeqCst);
    }

    /// Deactivates the ring buffer UI.
    pub fn deactivate(&self) {
        self.active.store(false, Ordering::SeqCst);
    }

    /// Sends a key event to the ring buffer UI thread.
    pub fn send(&self, event: RingEvent) {
        let _ = self.tx.send(event);
    }
}

/// Number of visible entries in the ring buffer display.
const VISIBLE: usize = 3;

/// Runs the ring buffer UI event loop. Blocks until the thread is terminated.
/// Receives RingEvent messages and updates the display accordingly.
pub fn run_ring_ui(rx: Receiver<RingEvent>, ring: Arc<RingBuffer>, theme: config::Theme) {
    // The loop waits for activation events via the channel
    while let Ok(_event) = rx.recv() {
        // Only process events while ring is active
        if !ring.is_active() {
            // First event after activation — load entries and show UI
            // (shouldn't normally happen, but guard anyway)
            continue;
        }

        // Enable raw mode to suppress terminal echo during ring buffer interaction
        // (prevents arrow keys / Escape from leaking as ^[ ^[[B etc.)
        let _ = terminal::enable_raw_mode();

        // Load entries from JSONL log (newest first)
        let entries = logging::read_entries(&config::jsonl_path());
        if entries.is_empty() {
            let _ = terminal::disable_raw_mode();
            tui::print_ring_empty(&theme);
            ring.deactivate();
            continue;
        }

        // Reverse for newest-first ordering
        let texts: Vec<String> = entries.iter().rev().map(|e| e.text.clone()).collect();
        let total = texts.len();
        let mut selected: usize = 0;

        // Initial render (raw mode — ring print functions use \r\n)
        render_ring(&theme, &texts, selected, total);

        // Inner event loop while ring is active
        loop {
            let Ok(ev) = rx.recv() else {
                let _ = terminal::disable_raw_mode();
                return;
            };
            match ev {
                RingEvent::Activate => {} // Already active, ignore
                RingEvent::Up => {
                    selected = selected.saturating_sub(1);
                    clear_and_render(&theme, &texts, selected, total);
                }
                RingEvent::Down => {
                    if selected < total - 1 {
                        selected += 1;
                    }
                    clear_and_render(&theme, &texts, selected, total);
                }
                RingEvent::Enter => {
                    // Copy selected entry to clipboard
                    tui::clear_ring(ring_line_count(&texts, selected));
                    let _ = terminal::disable_raw_mode();
                    ring.deactivate();
                    let _ = clipboard::copy_text(&texts[selected]);
                    tui::print_ring_copied(&theme, &texts[selected]);
                    break;
                }
                RingEvent::Escape => {
                    tui::clear_ring(ring_line_count(&texts, selected));
                    let _ = terminal::disable_raw_mode();
                    ring.deactivate();
                    tui::print_hint(&theme);
                    break;
                }
            }
        }
    }
}

/// Calculates how many terminal lines the ring buffer display occupies.
fn ring_line_count(texts: &[String], _selected: usize) -> usize {
    let visible = texts.len().min(VISIBLE);
    // header (1) + entries (visible) + hint (1)
    1 + visible + 1
}

/// Renders the ring buffer display.
fn render_ring(theme: &config::Theme, texts: &[String], selected: usize, total: usize) {
    let visible_entries = visible_window(texts, selected);
    let window_start = window_start(texts.len(), selected);
    tui::print_ring_header(theme, selected + 1, total);
    tui::print_ring_entries(theme, &visible_entries, selected - window_start);
    tui::print_ring_hint(theme);
}

/// Clears the previous display and re-renders.
fn clear_and_render(theme: &config::Theme, texts: &[String], selected: usize, total: usize) {
    let visible = texts.len().min(VISIBLE);
    tui::clear_ring(1 + visible + 1);
    render_ring(theme, texts, selected, total);
}

/// Returns the start index of the visible window.
fn window_start(total: usize, selected: usize) -> usize {
    if total <= VISIBLE || selected < VISIBLE / 2 {
        0
    } else if selected >= total - VISIBLE / 2 {
        total - VISIBLE
    } else {
        selected - VISIBLE / 2
    }
}

/// Returns the visible window of entries around the selected index.
fn visible_window(texts: &[String], selected: usize) -> Vec<String> {
    let total = texts.len();
    let start = window_start(total, selected);
    let end = (start + VISIBLE).min(total);
    texts[start..end].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_starts_inactive() {
        let (ring, _rx) = RingBuffer::new();
        assert!(!ring.is_active());
    }

    #[test]
    fn ring_buffer_activate_deactivate() {
        let (ring, _rx) = RingBuffer::new();
        ring.activate();
        assert!(ring.is_active());
        ring.deactivate();
        assert!(!ring.is_active());
    }

    #[test]
    fn window_start_small_list() {
        // With 2 entries and VISIBLE=3, always start at 0
        assert_eq!(window_start(2, 0), 0);
        assert_eq!(window_start(2, 1), 0);
    }

    #[test]
    fn window_start_at_beginning() {
        assert_eq!(window_start(10, 0), 0);
        assert_eq!(window_start(10, 1), 0);
    }

    #[test]
    fn window_start_at_end() {
        assert_eq!(window_start(10, 9), 7);
        assert_eq!(window_start(10, 8), 7);
    }

    #[test]
    fn window_start_middle() {
        assert_eq!(window_start(10, 5), 4);
    }

    #[test]
    fn visible_window_small_list() {
        let texts: Vec<String> = vec!["a".into(), "b".into()];
        let window = visible_window(&texts, 0);
        assert_eq!(window, vec!["a", "b"]);
    }

    #[test]
    fn visible_window_returns_3_entries() {
        let texts: Vec<String> = (0..10).map(|i| format!("entry {i}")).collect();
        let window = visible_window(&texts, 5);
        assert_eq!(window.len(), 3);
    }

    #[test]
    fn ring_line_count_small() {
        let texts: Vec<String> = vec!["a".into(), "b".into()];
        // header(1) + 2 entries + hint(1) = 4
        assert_eq!(ring_line_count(&texts, 0), 4);
    }

    #[test]
    fn ring_line_count_large() {
        let texts: Vec<String> = (0..20).map(|i| format!("entry {i}")).collect();
        // header(1) + 3 visible + hint(1) = 5
        assert_eq!(ring_line_count(&texts, 0), 5);
    }

    #[test]
    fn ring_buffer_send_does_not_panic() {
        let (ring, _rx) = RingBuffer::new();
        ring.send(RingEvent::Activate);
        ring.send(RingEvent::Up);
        ring.send(RingEvent::Down);
        ring.send(RingEvent::Enter);
        ring.send(RingEvent::Escape);
    }
}
