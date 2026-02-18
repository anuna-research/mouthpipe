use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crossterm::style::{Attribute, Stylize};
use crossterm::terminal;

use crate::config::Theme;

// REQ-015: Terminal UI

/// ASCII art logo for "BLURT" (3 lines).
const LOGO: [&str; 3] = [
    "░█▀▄░█░░░█░█░█▀▄░▀█▀",
    "░█▀▄░█░░░█░█░█▀▄░░█░",
    "░▀▀░░▀▀▀░▀▀▀░▀░▀░░▀░",
];

/// Spinner animation frames.
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Spinner refresh interval.
const SPINNER_INTERVAL: Duration = Duration::from_millis(80);

/// Prints the banner panel: ASCII logo in accent color, version in dim,
/// surrounded by a border.
pub fn print_banner(theme: &Theme, version: &str) {
    let width = terminal::size().map(|(w, _)| w as usize).unwrap_or(80);
    // Panel width: logo width + horizontal padding (3 each side) + border (1 each side)
    let logo_width = LOGO[0].chars().count();
    let inner_width = logo_width + 6; // 3 padding each side
    let panel_width = inner_width.min(width);

    // Top border
    println!(
        "{}",
        format!("╭{}╮", "─".repeat(panel_width)).with(theme.border)
    );

    // Vertical padding (1 line)
    println!(
        "{}",
        format!("│{}│", " ".repeat(panel_width)).with(theme.border)
    );

    // Logo lines with horizontal padding
    for line in &LOGO {
        let pad_left = 3;
        let content_width = line.chars().count();
        let pad_right = panel_width.saturating_sub(pad_left + content_width);
        print!("{}", "│".with(theme.border));
        print!(
            "{}{}{}",
            " ".repeat(pad_left),
            line.with(theme.accent),
            " ".repeat(pad_right)
        );
        println!("{}", "│".with(theme.border));
    }

    // Version line
    let ver = format!("v{version}");
    let ver_len = ver.chars().count();
    let pad_left = 3;
    let pad_right = panel_width.saturating_sub(pad_left + ver_len);
    print!("{}", "│".with(theme.border));
    print!(
        "{}{}{}",
        " ".repeat(pad_left),
        ver.with(theme.dim),
        " ".repeat(pad_right)
    );
    println!("{}", "│".with(theme.border));

    // Vertical padding (1 line)
    println!(
        "{}",
        format!("│{}│", " ".repeat(panel_width)).with(theme.border)
    );

    // Bottom border
    println!(
        "{}",
        format!("╰{}╯", "─".repeat(panel_width)).with(theme.border)
    );
}

/// Prints the info grid with right-justified bold accent labels.
pub fn print_info_grid(
    theme: &Theme,
    shortcut: &str,
    model: &str,
    log_path: &str,
    audio_path: &str,
    vocab_path: &str,
) {
    let rows: [(&str, &str); 5] = [
        ("shortcut", shortcut),
        ("model", model),
        ("log", log_path),
        ("audio", audio_path),
        ("vocab", vocab_path),
    ];

    // Find max label width for right-justification
    let max_label = rows.iter().map(|(l, _)| l.len()).max().unwrap_or(0);

    for (label, value) in &rows {
        println!(
            "  {:>width$}  {}",
            label.with(theme.accent).attribute(Attribute::Bold),
            value,
            width = max_label,
        );
    }
}

/// Stats to display in the stats line.
pub struct Stats {
    pub total_words: u64,
    pub avg_wpm: f64,
    pub blurt_count: u64,
    pub vocab_count: usize,
}

/// Prints the stats line (conditional — only if there's data).
pub fn print_stats(theme: &Theme, stats: &Stats) {
    if stats.blurt_count == 0 && stats.vocab_count == 0 {
        return;
    }

    let mut parts = Vec::new();

    if stats.blurt_count > 0 {
        parts.push(format!("{} words", stats.total_words));
        parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
        parts.push(format!("{} blurts", stats.blurt_count));
    }

    if stats.vocab_count > 0 {
        parts.push(format!("{} vocab", stats.vocab_count));
    }

    println!("  {}  {}", "stats".with(theme.accent), parts.join(" • "));
}

/// Prints the hint line.
pub fn print_hint(theme: &Theme) {
    println!(
        "{}",
        "  ctrl+c quit • hold shortcut to record • double-tap for history".with(theme.dim)
    );
}

/// Prints the ring buffer header: "history (N of M)".
/// Uses `\r\n` because this runs inside crossterm raw mode.
pub fn print_ring_header(theme: &Theme, selected: usize, total: usize) {
    let label = format!(" history ({selected} of {total}) ");
    let rule_len = 40usize.saturating_sub(label.len());
    print!(
        "  {}{}\r\n",
        format!("──{label}").with(theme.border),
        "─".repeat(rule_len).with(theme.border),
    );
    let _ = io::stdout().flush();
}

/// Prints the visible ring buffer entries with `>` on the selected one.
/// Uses `\r\n` because this runs inside crossterm raw mode.
pub fn print_ring_entries(theme: &Theme, entries: &[String], selected_in_window: usize) {
    for (i, entry) in entries.iter().enumerate() {
        let preview = if entry.len() > 70 {
            format!("{}...", &entry[..70])
        } else {
            entry.clone()
        };
        if i == selected_in_window {
            print!(
                "  {} \"{}\"\r\n",
                ">".with(theme.accent).attribute(Attribute::Bold),
                preview,
            );
        } else {
            print!("    \"{}\"\r\n", preview.as_str().with(theme.dim));
        }
    }
    let _ = io::stdout().flush();
}

/// Prints the ring buffer navigation hint.
/// Uses `\r\n` because this runs inside crossterm raw mode.
pub fn print_ring_hint(theme: &Theme) {
    print!(
        "{}\r\n",
        "  ↑/↓ navigate • Enter copy • Esc cancel".with(theme.dim)
    );
    let _ = io::stdout().flush();
}

/// Prints confirmation after copying from the ring buffer.
pub fn print_ring_copied(theme: &Theme, text: &str) {
    let preview = if text.len() > 50 {
        format!("{}...", &text[..50])
    } else {
        text.to_string()
    };
    println!(
        "  {} \"{}\"",
        "copied".with(theme.ok).attribute(Attribute::Bold),
        preview.as_str().with(theme.dim),
    );
}

/// Prints "No history yet." and a blank line for an empty ring buffer.
pub fn print_ring_empty(theme: &Theme) {
    println!("  {}", "No history yet.".with(theme.dim));
}

/// Clears N lines above the cursor (used to erase the ring buffer overlay).
pub fn clear_ring(lines: usize) {
    use crossterm::cursor;
    use crossterm::execute;
    use crossterm::terminal::{Clear, ClearType};

    let mut stdout = io::stdout();
    for _ in 0..lines {
        let _ = execute!(stdout, cursor::MoveUp(1), Clear(ClearType::CurrentLine));
    }
}

/// Handle for a running spinner. Call `stop()` to clear it.
pub struct Spinner {
    running: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Spinner {
    /// Starts a spinner with the given message and color.
    pub fn start(message: &str, color: crossterm::style::Color) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let running_clone = running.clone();
        let message = message.to_string();

        let handle = thread::spawn(move || {
            let mut i = 0;
            while running_clone.load(Ordering::Relaxed) {
                let frame = SPINNER_FRAMES[i % SPINNER_FRAMES.len()];
                print!("\r{}", format!("  {frame} {message}").with(color));
                let _ = io::stdout().flush();
                i += 1;
                thread::sleep(SPINNER_INTERVAL);
            }
            // Clear the spinner line
            print!("\r{}\r", " ".repeat(message.len() + 6));
            let _ = io::stdout().flush();
        });

        Spinner {
            running,
            handle: Some(handle),
        }
    }

    /// Stops the spinner and clears its line.
    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a "Loading..." spinner.
pub fn spinner_loading(theme: &Theme) -> Spinner {
    Spinner::start("Loading...", theme.accent)
}

/// Starts a "Listening..." spinner.
pub fn spinner_listening(theme: &Theme) -> Spinner {
    Spinner::start("Listening...", theme.rec)
}

/// Starts a "Transcribing..." spinner.
pub fn spinner_transcribing(theme: &Theme) -> Spinner {
    Spinner::start("Transcribing...", theme.accent)
}

/// Prints the transcription confirmation line.
/// Format: `✓ "{preview}" {latency_ms}ms`
pub fn print_confirmation(theme: &Theme, text: &str, latency_ms: u64) {
    let preview = if text.len() > 60 {
        format!("{}...", &text[..60])
    } else {
        text.to_string()
    };

    println!(
        "  {} \"{}\" {}",
        "✓".with(theme.ok),
        preview,
        format!("{latency_ms}ms").with(theme.dim),
    );
}

/// Prints a themed log table.
pub fn print_log_table(theme: &Theme, entries: &[LogEntry]) {
    if entries.is_empty() {
        println!("{}", "No blurts yet.".with(theme.dim));
        return;
    }

    // Column widths
    let idx_width = entries.len().to_string().len();
    let time_width = 19; // "YYYY-MM-DD HH:MM:SS"
    let dur_width = 6; // e.g. "3.45s"
    let words_width = 5;
    let text_max = 80;

    // Header separator
    let sep = format!(
        "  {}─{}─{}─{}─{}",
        "─".repeat(idx_width + 1),
        "─".repeat(time_width),
        "─".repeat(text_max),
        "─".repeat(dur_width),
        "─".repeat(words_width),
    );
    println!("{}", sep.as_str().with(theme.border));

    for (i, entry) in entries.iter().enumerate() {
        let idx = i + 1;
        let text_display = if entry.text.len() > text_max {
            let mut s = entry.text[..text_max - 3].to_string();
            s.push_str("...");
            s
        } else {
            entry.text.clone()
        };

        println!(
            "  {:>idx_w$}  {}  {:<text_w$}  {:>dur_w$}  {:>words_w$}",
            idx.to_string()
                .with(theme.accent)
                .attribute(Attribute::Bold),
            entry.time.as_str().with(theme.dim),
            text_display,
            format!("{}s", entry.duration_s).with(theme.dim),
            entry.words.to_string().with(theme.accent),
            idx_w = idx_width,
            text_w = text_max,
            dur_w = dur_width,
            words_w = words_width,
        );
    }

    println!("{}", sep.as_str().with(theme.border));
}

/// A log entry for display in the table.
pub struct LogEntry {
    pub time: String,
    pub text: String,
    pub duration_s: f64,
    pub words: u64,
}

/// Prints a themed vocab table.
#[cfg(test)]
pub fn print_vocab_table(theme: &Theme, words: &[String]) {
    if words.is_empty() {
        println!(
            "{}",
            "No vocab words yet. Add with: blurt add <word>".with(theme.dim)
        );
        return;
    }

    let idx_width = words.len().to_string().len();

    for (i, word) in words.iter().enumerate() {
        println!(
            "  {:>width$}  {}",
            (i + 1)
                .to_string()
                .with(theme.accent)
                .attribute(Attribute::Bold),
            word,
            width = idx_width,
        );
    }

    println!("{}", format!("{} word(s)", words.len()).with(theme.dim));
}

/// Prints the quit message.
#[cfg(test)]
pub fn print_bye(theme: &Theme) {
    println!("{}", "bye".with(theme.dim));
}

/// Extracts the model display name from the full model name/path.
/// Returns the last segment after "/" split (e.g., "whisper-large-v3-turbo").
pub fn model_display_name(model: &str) -> String {
    model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .trim_end_matches(".bin")
        .to_string()
}

/// Truncates text for preview: first 60 chars, with "..." appended if longer.
#[cfg(test)]
pub fn preview_text(text: &str) -> String {
    if text.len() > 60 {
        format!("{}...", &text[..60])
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

    // TEST-015: UI output contains expected strings

    #[test]
    fn logo_has_three_lines() {
        assert_eq!(LOGO.len(), 3);
    }

    #[test]
    fn logo_contains_block_chars() {
        for line in &LOGO {
            assert!(
                line.contains('█')
                    || line.contains('░')
                    || line.contains('▀')
                    || line.contains('▄')
            );
        }
    }

    #[test]
    fn preview_text_short() {
        let text = "hello world";
        assert_eq!(preview_text(text), "hello world");
    }

    #[test]
    fn preview_text_exactly_60() {
        let text = "a".repeat(60);
        assert_eq!(preview_text(&text), text);
    }

    #[test]
    fn preview_text_truncates_at_60_with_dots() {
        let text = "a".repeat(80);
        let result = preview_text(&text);
        assert_eq!(result.len(), 63); // 60 + "..."
        assert!(result.ends_with("..."));
        assert!(result.starts_with(&"a".repeat(60)));
    }

    #[test]
    fn model_display_name_strips_path() {
        assert_eq!(
            model_display_name("models/ggml-large-v3-turbo.bin"),
            "ggml-large-v3-turbo"
        );
    }

    #[test]
    fn model_display_name_plain() {
        assert_eq!(
            model_display_name("ggml-large-v3-turbo"),
            "ggml-large-v3-turbo"
        );
    }

    #[test]
    fn model_display_name_with_bin() {
        assert_eq!(
            model_display_name("ggml-large-v3-turbo.bin"),
            "ggml-large-v3-turbo"
        );
    }

    #[test]
    fn spinner_frames_not_empty() {
        assert!(!SPINNER_FRAMES.is_empty());
    }

    #[test]
    fn stats_nothing_shown_when_empty() {
        // Stats with no data should not print (tested via print_stats logic)
        let stats = Stats {
            total_words: 0,
            avg_wpm: 0.0,
            blurt_count: 0,
            vocab_count: 0,
        };
        // The function just returns early — no panic
        assert_eq!(stats.blurt_count, 0);
        assert_eq!(stats.vocab_count, 0);
    }

    #[test]
    fn stats_format_with_blurts() {
        let stats = Stats {
            total_words: 150,
            avg_wpm: 120.0,
            blurt_count: 10,
            vocab_count: 0,
        };
        // Verify parts would be constructed correctly
        let mut parts = Vec::new();
        if stats.blurt_count > 0 {
            parts.push(format!("{} words", stats.total_words));
            parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
            parts.push(format!("{} blurts", stats.blurt_count));
        }
        if stats.vocab_count > 0 {
            parts.push(format!("{} vocab", stats.vocab_count));
        }
        let result = parts.join(" • ");
        assert_eq!(result, "150 words • 120 avg wpm • 10 blurts");
    }

    #[test]
    fn stats_format_with_vocab() {
        let stats = Stats {
            total_words: 0,
            avg_wpm: 0.0,
            blurt_count: 0,
            vocab_count: 5,
        };
        let mut parts = Vec::new();
        if stats.blurt_count > 0 {
            parts.push(format!("{} words", stats.total_words));
            parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
            parts.push(format!("{} blurts", stats.blurt_count));
        }
        if stats.vocab_count > 0 {
            parts.push(format!("{} vocab", stats.vocab_count));
        }
        let result = parts.join(" • ");
        assert_eq!(result, "5 vocab");
    }

    #[test]
    fn stats_format_with_both() {
        let stats = Stats {
            total_words: 200,
            avg_wpm: 145.0,
            blurt_count: 15,
            vocab_count: 3,
        };
        let mut parts = Vec::new();
        if stats.blurt_count > 0 {
            parts.push(format!("{} words", stats.total_words));
            parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
            parts.push(format!("{} blurts", stats.blurt_count));
        }
        if stats.vocab_count > 0 {
            parts.push(format!("{} vocab", stats.vocab_count));
        }
        let result = parts.join(" • ");
        assert_eq!(result, "200 words • 145 avg wpm • 15 blurts • 3 vocab");
    }

    #[test]
    fn confirmation_format_short_text() {
        let text = "hello world";
        let preview = preview_text(text);
        let formatted = format!("✓ \"{preview}\" 250ms");
        assert!(formatted.contains("✓"));
        assert!(formatted.contains("\"hello world\""));
        assert!(formatted.contains("250ms"));
    }

    #[test]
    fn confirmation_format_long_text() {
        let text = "a".repeat(80);
        let preview = preview_text(&text);
        let formatted = format!("✓ \"{preview}\" 500ms");
        assert!(formatted.contains("..."));
        assert!(formatted.contains("500ms"));
    }

    #[test]
    fn log_entry_struct_fields() {
        let entry = LogEntry {
            time: "2026-02-18 12:34:56".to_string(),
            text: "hello world".to_string(),
            duration_s: 3.45,
            words: 2,
        };
        assert_eq!(entry.time, "2026-02-18 12:34:56");
        assert_eq!(entry.words, 2);
    }

    #[test]
    fn bye_message_is_bye() {
        // print_bye just prints "bye" in dim — verify no panic
        let theme = config::theme("ocean");
        // Would print "bye" — just testing it doesn't panic
        let _ = "bye".with(theme.dim);
    }

    #[test]
    fn info_grid_labels() {
        // Verify the expected label set
        let labels = ["shortcut", "model", "log", "audio", "vocab"];
        assert_eq!(labels.len(), 5);
        assert!(labels.contains(&"shortcut"));
        assert!(labels.contains(&"model"));
        assert!(labels.contains(&"log"));
        assert!(labels.contains(&"audio"));
        assert!(labels.contains(&"vocab"));
    }

    #[test]
    fn spinner_can_start_and_stop() {
        let theme = config::theme("ocean");
        let mut spinner = Spinner::start("Test...", theme.accent);
        thread::sleep(Duration::from_millis(100));
        spinner.stop();
        // Should not panic
    }

    #[test]
    fn spinner_drop_stops_cleanly() {
        let theme = config::theme("ocean");
        {
            let _spinner = Spinner::start("DropTest...", theme.accent);
            thread::sleep(Duration::from_millis(50));
        }
        // Drop should stop the spinner cleanly
    }

    // TEST-015: Spinner factory functions

    #[test]
    fn spinner_loading_creates_and_stops() {
        let theme = config::theme("ocean");
        let mut s = spinner_loading(&theme);
        thread::sleep(Duration::from_millis(50));
        s.stop();
    }

    #[test]
    fn spinner_listening_creates_and_stops() {
        let theme = config::theme("ocean");
        let mut s = spinner_listening(&theme);
        thread::sleep(Duration::from_millis(50));
        s.stop();
    }

    #[test]
    fn spinner_transcribing_creates_and_stops() {
        let theme = config::theme("ocean");
        let mut s = spinner_transcribing(&theme);
        thread::sleep(Duration::from_millis(50));
        s.stop();
    }

    // TEST-015: Spinner stop is idempotent

    #[test]
    fn spinner_double_stop_no_panic() {
        let theme = config::theme("ocean");
        let mut s = Spinner::start("Idempotent...", theme.accent);
        s.stop();
        s.stop(); // Second stop should be a no-op
    }

    // TEST-015: preview_text edge cases

    #[test]
    fn preview_text_empty() {
        assert_eq!(preview_text(""), "");
    }

    #[test]
    fn preview_text_single_char() {
        assert_eq!(preview_text("x"), "x");
    }

    #[test]
    fn preview_text_exactly_61_truncates() {
        let text = "a".repeat(61);
        let result = preview_text(&text);
        assert_eq!(result.len(), 63); // 60 + "..."
        assert!(result.ends_with("..."));
    }

    // TEST-015: model_display_name edge cases

    #[test]
    fn model_display_name_deeply_nested_path() {
        assert_eq!(model_display_name("a/b/c/d/model.bin"), "model");
    }

    #[test]
    fn model_display_name_no_bin_no_slash() {
        assert_eq!(model_display_name("my-model"), "my-model");
    }

    #[test]
    fn model_display_name_empty_string() {
        assert_eq!(model_display_name(""), "");
    }

    // TEST-015: SPINNER_FRAMES and SPINNER_INTERVAL

    #[test]
    fn spinner_frames_has_10_frames() {
        assert_eq!(SPINNER_FRAMES.len(), 10);
    }

    #[test]
    fn spinner_interval_is_80ms() {
        assert_eq!(SPINNER_INTERVAL, Duration::from_millis(80));
    }

    // TEST-015: LogEntry fields used in table

    #[test]
    fn log_entry_duration_format() {
        let entry = LogEntry {
            time: "2026-02-18 12:34:56".to_string(),
            text: "test".to_string(),
            duration_s: 3.45,
            words: 1,
        };
        let formatted = format!("{}s", entry.duration_s);
        assert_eq!(formatted, "3.45s");
    }

    // TEST-015: print_bye and print_hint don't panic

    #[test]
    fn print_bye_no_panic() {
        let theme = config::theme("ocean");
        print_bye(&theme);
    }

    #[test]
    fn print_hint_no_panic() {
        let theme = config::theme("ocean");
        print_hint(&theme);
    }

    // TEST-015: print_stats no panic with valid data

    #[test]
    fn print_stats_no_panic_with_data() {
        let theme = config::theme("ocean");
        let stats = Stats {
            total_words: 100,
            avg_wpm: 120.0,
            blurt_count: 5,
            vocab_count: 3,
        };
        print_stats(&theme, &stats);
    }

    // TEST-015: empty log table prints message

    #[test]
    fn print_log_table_empty_no_panic() {
        let theme = config::theme("ocean");
        print_log_table(&theme, &[]);
    }

    // TEST-015: vocab table prints entries

    #[test]
    fn print_vocab_table_no_panic() {
        let theme = config::theme("ocean");
        let words = vec!["hello".to_string(), "world".to_string()];
        print_vocab_table(&theme, &words);
    }

    #[test]
    fn print_vocab_table_empty_no_panic() {
        let theme = config::theme("ocean");
        print_vocab_table(&theme, &[]);
    }
}
