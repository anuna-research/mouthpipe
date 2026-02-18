use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crossterm::style::{Attribute, Color, Stylize};

use crate::audio::{self, AudioRecorder};
use crate::clipboard;
use crate::config;
use crate::keyboard;
use crate::logging;
use crate::ring::{self, RingBuffer, RingEvent};
use crate::sound;
use crate::tui;
use crate::vocab;
use crate::wav;
use crate::whisper::{self, WhisperModel};

/// Runs the CLI, dispatching to the appropriate command.
/// Returns the exit code.
pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();

    // Priority 1: --version anywhere in args
    if args.iter().any(|a| a == "--version") {
        println!("blurt {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }

    // Priority 2: help / --help / -h as first arg
    if args.len() > 1 && matches!(args[1].as_str(), "help" | "--help" | "-h") {
        show_help();
        return 0;
    }

    // No subcommand — default listen mode
    if args.len() == 1 {
        return listen_mode(None);
    }

    let cmd = &args[1];

    match cmd.as_str() {
        // --key <value>: set shortcut and enter listen mode
        "--key" => {
            if let Some(val) = args.get(2) {
                listen_mode(Some(val))
            } else {
                eprintln!(
                    "{}",
                    "--key requires a value (e.g. --key ctrl, --key cmd+shift)".with(Color::Red)
                );
                1
            }
        }
        // Priority 3: log [-n N]
        "log" => {
            let n = parse_log_n(&args[2..]);
            show_log(n);
            0
        }
        // Priority 4: vocab
        "vocab" => {
            show_vocab();
            0
        }
        // Priority 5: add <word...> — requires at least one word
        "add" if args.len() >= 3 => {
            let phrase = args[2..].join(" ");
            add_vocab(&phrase);
            0
        }
        // Priority 6: rm <word...> — requires at least one word
        "rm" if args.len() >= 3 => {
            let phrase = args[2..].join(" ");
            rm_vocab(&phrase);
            0
        }
        // Priority 7: unknown command (first arg doesn't start with -)
        // Also handles add/rm without args (falls through per spec)
        other => {
            if !other.starts_with('-') {
                eprintln!("{}", format!("unknown command: {other}").with(Color::Red));
            } else {
                eprintln!("{}", format!("unknown option: {other}").with(Color::Red));
            }
            show_help();
            1
        }
    }
}

/// REQ-017: Main loop orchestration — listen mode.
fn listen_mode(key_flag: Option<&str>) -> i32 {
    // Verify macOS platform
    if std::env::consts::OS != "macos" {
        eprintln!(
            "blurt requires macOS (uses pbcopy, osascript, and whisper.cpp for Apple Silicon)"
        );
        return 1;
    }

    // Create directories
    config::ensure_dirs();

    // Resolve shortcut: --key flag > saved file > default cmd_r
    let shortcut_keys = config::resolve_shortcut(key_flag);

    // Load stats from JSONL log
    let log_stats = logging::load_stats();
    let vocab_words = vocab::load_vocab(&config::vocab_path());

    // Initialize global total_words counter from historical stats
    let total_words = Arc::new(AtomicU64::new(log_stats.total_words));

    let theme = config::theme("ocean");

    // Display banner
    tui::print_banner(&theme, env!("CARGO_PKG_VERSION"));
    tui::print_info_grid(
        &theme,
        &keyboard::shortcut_display(&shortcut_keys),
        &tui::model_display_name(config::MODEL),
        &config::jsonl_path().display().to_string(),
        &config::audio_dir().display().to_string(),
        &config::vocab_path().display().to_string(),
    );
    tui::print_stats(
        &theme,
        &tui::Stats {
            total_words: log_stats.total_words,
            avg_wpm: log_stats.avg_wpm,
            blurt_count: log_stats.count,
            vocab_count: vocab_words.len(),
        },
    );
    tui::print_hint(&theme);

    // Spawn background model pre-warm thread (daemon)
    let model = Arc::new(WhisperModel::new());
    {
        let model = Arc::clone(&model);
        std::thread::Builder::new()
            .name("model-prewarm".to_string())
            .spawn(move || {
                if let Err(e) = model.load_model() {
                    eprintln!("{}", format!("model load error: {e}").with(Color::Red));
                }
            })
            .expect("failed to spawn model pre-warm thread");
    }

    // Shared state for recording
    let recorder = Arc::new(Mutex::new(AudioRecorder::new()));
    let spinner: Arc<Mutex<Option<tui::Spinner>>> = Arc::new(Mutex::new(None));

    // Install Ctrl+C handler
    {
        let theme_dim = theme.dim;
        ctrlc::set_handler(move || {
            restore_terminal_echo();
            println!("{}", "bye".with(theme_dim));
            std::process::exit(0);
        })
        .expect("failed to set Ctrl+C handler");
    }

    // Check accessibility permission, prompt if needed (REQ-011)
    if !keyboard::check_accessibility(true) {
        println!(
            "  {}",
            "Waiting for Accessibility permission — grant it in the dialog, then restart blurt."
                .with(theme.accent)
        );
        return 1;
    }

    // Create ring buffer for history browsing
    let (ring_buf, ring_rx) = RingBuffer::new();
    let ring_buf = Arc::new(ring_buf);

    // Spawn ring buffer UI thread
    {
        let ring_buf = Arc::clone(&ring_buf);
        std::thread::Builder::new()
            .name("ring-ui".to_string())
            .spawn(move || {
                ring::run_ring_ui(ring_rx, ring_buf, theme);
            })
            .expect("failed to spawn ring buffer UI thread");
    }

    // Disable terminal echo so rdev-captured key events don't leak escape
    // sequences into the terminal (e.g. ^[ for Escape, ^[[B for Down arrow).
    disable_terminal_echo();

    // Start global keyboard listener (blocks main thread)
    let on_press = {
        let recorder = Arc::clone(&recorder);
        let spinner = Arc::clone(&spinner);
        let ring_buf = Arc::clone(&ring_buf);
        move || {
            let recorder = Arc::clone(&recorder);
            let spinner = Arc::clone(&spinner);
            let ring_buf = Arc::clone(&ring_buf);
            std::thread::spawn(move || {
                start_recording(&recorder, &spinner, &ring_buf, &theme);
            });
        }
    };

    let on_release = {
        let recorder = Arc::clone(&recorder);
        let spinner = Arc::clone(&spinner);
        let model = Arc::clone(&model);
        let total_words = Arc::clone(&total_words);
        move || {
            let recorder = Arc::clone(&recorder);
            let spinner = Arc::clone(&spinner);
            let model = Arc::clone(&model);
            let total_words = Arc::clone(&total_words);
            std::thread::spawn(move || {
                stop_recording(&recorder, &spinner, &model, &total_words, &theme);
            });
        }
    };

    let on_double_tap = {
        let ring_buf = Arc::clone(&ring_buf);
        let recorder = Arc::clone(&recorder);
        let spinner = Arc::clone(&spinner);
        move || {
            // Activate ring buffer and cancel recording under the recorder lock.
            // This prevents start_recording (Thread B) from creating a spinner
            // after we've cleaned up — it checks ring_buf.is_active() under the
            // same lock.
            {
                let mut rec = recorder.lock().unwrap();
                ring_buf.activate();
                if rec.is_recording() {
                    rec.stop();
                }
            }
            // Stop the spinner synchronously before showing ring buffer
            {
                let mut sp = spinner.lock().unwrap();
                if let Some(s) = sp.as_mut() {
                    s.stop();
                }
                *sp = None;
            }
            ring_buf.send(RingEvent::Activate);
        }
    };

    let on_key = {
        let ring_buf = Arc::clone(&ring_buf);
        let shortcut_set: std::collections::HashSet<String> =
            shortcut_keys.iter().cloned().collect();
        move |key: &str, is_press: bool| -> bool {
            if !ring_buf.is_active() {
                return false;
            }
            // Only handle key presses (not releases) for navigation
            if !is_press {
                return true; // Consume releases while ring is active
            }
            // Shortcut key dismisses ring buffer (like Escape)
            if shortcut_set.contains(key) {
                ring_buf.send(RingEvent::Escape);
                return true;
            }
            match key {
                "uparrow" => {
                    ring_buf.send(RingEvent::Up);
                    true
                }
                "downarrow" => {
                    ring_buf.send(RingEvent::Down);
                    true
                }
                "return" => {
                    ring_buf.send(RingEvent::Enter);
                    true
                }
                "escape" => {
                    ring_buf.send(RingEvent::Escape);
                    true
                }
                _ => true, // Consume all keys while ring buffer is active
            }
        }
    };

    if let Err(e) =
        keyboard::start_listener(shortcut_keys, on_press, on_release, on_double_tap, on_key)
    {
        restore_terminal_echo();
        eprintln!("{}", format!("{e}").with(Color::Red));
        return 1;
    }

    restore_terminal_echo();
    0
}

/// Delay before showing sound/spinner, so short taps during double-tap are silent.
const PRESS_CONFIRM_MS: u64 = 600;

/// REQ-004: Start recording — called from keyboard press callback in a daemon thread.
fn start_recording(
    recorder: &Arc<Mutex<AudioRecorder>>,
    spinner: &Arc<Mutex<Option<tui::Spinner>>>,
    ring_buf: &Arc<RingBuffer>,
    theme: &config::Theme,
) {
    {
        let mut rec = recorder.lock().unwrap();

        // Bail out if ring buffer is active (double-tap in progress)
        if rec.is_recording() || ring_buf.is_active() {
            return;
        }

        if let Err(e) = rec.start() {
            eprintln!("{}", format!("audio error: {e}").with(Color::Red));
            return;
        }
    }
    // Recorder lock released — audio is now being captured.

    // Delay sound + spinner so short taps (during double-tap) are invisible.
    // If the recording stops before the delay, nothing is shown.
    let recorder = Arc::clone(recorder);
    let spinner = Arc::clone(spinner);
    let ring_buf = Arc::clone(ring_buf);
    let theme = *theme;
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(PRESS_CONFIRM_MS));

        let rec = recorder.lock().unwrap();
        if !rec.is_recording() || ring_buf.is_active() {
            return;
        }
        drop(rec);

        sound::play_on();

        let mut sp = spinner.lock().unwrap();
        if ring_buf.is_active() {
            return;
        }
        *sp = Some(tui::spinner_listening(&theme));
    });
}

/// REQ-005: Stop recording — called from keyboard release callback in a daemon thread.
fn stop_recording(
    recorder: &Arc<Mutex<AudioRecorder>>,
    spinner: &Arc<Mutex<Option<tui::Spinner>>>,
    model: &Arc<WhisperModel>,
    total_words: &Arc<AtomicU64>,
    theme: &config::Theme,
) {
    // Phase 1: with main lock — state changes only
    let samples = {
        let mut rec = recorder.lock().unwrap();

        if !rec.is_recording() {
            return;
        }

        // Stop "Listening..." spinner and play "off" sound only if the spinner
        // was started (recording lasted > PRESS_CONFIRM_MS)
        {
            let mut sp = spinner.lock().unwrap();
            if let Some(s) = sp.as_mut() {
                sound::play_off();
                s.stop();
            }
            *sp = None;
        }

        // Stop recording and get samples
        rec.stop()
    };
    // Main lock released here

    // Phase 2: audio processing (outside main lock)
    let Some(samples) = samples else { return };

    let duration_s = audio::duration_secs(samples.len());
    if duration_s < audio::MIN_DURATION_SECS {
        return;
    }

    let rms = audio::rms_energy(&samples);
    if rms < audio::SILENCE_RMS_THRESHOLD {
        return;
    }

    // Start timer for latency measurement
    let t0 = Instant::now();

    // Save WAV file
    let audio_path = match wav::save_wav(&samples) {
        Ok(path) => path,
        Err(e) => {
            eprintln!("{}", format!("wav error: {e}").with(Color::Red));
            return;
        }
    };

    // Show "Transcribing..." spinner
    let mut transcribe_spinner = tui::spinner_transcribing(theme);

    // Lazy-load model fallback
    if let Err(e) = model.load_model() {
        transcribe_spinner.stop();
        eprintln!("{}", format!("model error: {e}").with(Color::Red));
        return;
    }

    // Get vocab prompt
    let prompt = vocab::vocab_prompt(&config::vocab_path());

    // Transcribe
    let result = match model.transcribe(&samples, prompt.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            transcribe_spinner.stop();
            eprintln!("{}", format!("transcribe error: {e}").with(Color::Red));
            return;
        }
    };

    transcribe_spinner.stop();

    let latency_ms = t0.elapsed().as_millis() as u64;

    // Strip whitespace
    let text = result.text.trim().to_string();

    // Check for empty or hallucination
    if text.is_empty() || whisper::is_hallucination(&result.segments) {
        return;
    }

    // Count words
    let words = text.split_whitespace().count() as u64;
    total_words.fetch_add(words, Ordering::Relaxed);

    // Paste at cursor
    if let Err(e) = clipboard::paste_transcription(&text) {
        eprintln!("{}", format!("paste error: {e}").with(Color::Red));
    }

    // Append JSONL log entry
    logging::append_entry(&text, &audio_path, duration_s, words);

    // Print confirmation
    tui::print_confirmation(theme, &text, latency_ms);
}

/// Parses `-n N` from args after "log". Returns default 20 if not specified.
fn parse_log_n(args: &[String]) -> usize {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-n"
            && let Some(val) = args.get(i + 1)
            && let Ok(n) = val.parse::<usize>()
        {
            return n;
        }
        i += 1;
    }
    20
}

/// Prints styled help text matching the Python `show_help()` format.
fn show_help() {
    let theme = crate::config::theme("ocean");
    println!(
        "  {}",
        "blurt — on-device speech-to-text for macOS"
            .with(theme.accent)
            .attribute(Attribute::Bold)
    );
    println!();
    println!("  {}", "Usage:".attribute(Attribute::Bold));
    println!("    blurt                      start listening (hold shortcut to record)");
    println!("    blurt --key <key>          set shortcut key and start listening");
    println!("                               examples: --key ctrl, --key cmd+shift");
    println!("    blurt add <word/phrase>     add word to vocab for better recognition");
    println!("    blurt rm <word/phrase>      remove word from vocab");
    println!("    blurt vocab                 list vocab words");
    println!("    blurt log [-n N]            show recent transcriptions (default 20)");
    println!("    blurt help                  show this help");
    println!("    blurt --version             show version");
}

/// Shows recent transcriptions from the JSONL log.
fn show_log(n: usize) {
    crate::logging::show_log(n);
}

/// Lists all vocab words.
fn show_vocab() {
    crate::vocab::show_vocab();
}

/// Adds a word/phrase to vocab.
fn add_vocab(phrase: &str) {
    crate::vocab::add_vocab(phrase);
}

/// Removes a word/phrase from vocab.
fn rm_vocab(phrase: &str) {
    crate::vocab::rm_vocab(phrase);
}

/// Disables terminal echo so rdev key events don't appear as escape sequences.
fn disable_terminal_echo() {
    let _ = std::process::Command::new("stty").arg("-echo").status();
}

/// Restores terminal echo (called on exit).
fn restore_terminal_echo() {
    let _ = std::process::Command::new("stty").arg("echo").status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_log_n_default() {
        let args: Vec<String> = vec![];
        assert_eq!(parse_log_n(&args), 20);
    }

    #[test]
    fn parse_log_n_specified() {
        let args: Vec<String> = vec!["-n".into(), "5".into()];
        assert_eq!(parse_log_n(&args), 5);
    }

    #[test]
    fn parse_log_n_invalid() {
        let args: Vec<String> = vec!["-n".into(), "abc".into()];
        assert_eq!(parse_log_n(&args), 20);
    }

    #[test]
    fn parse_log_n_missing_value() {
        let args: Vec<String> = vec!["-n".into()];
        assert_eq!(parse_log_n(&args), 20);
    }

    // TEST-014: parse_log_n with extra args

    #[test]
    fn parse_log_n_with_extra_args_before() {
        let args: Vec<String> = vec!["--verbose".into(), "-n".into(), "10".into()];
        assert_eq!(parse_log_n(&args), 10);
    }

    #[test]
    fn parse_log_n_zero() {
        let args: Vec<String> = vec!["-n".into(), "0".into()];
        assert_eq!(parse_log_n(&args), 0);
    }

    #[test]
    fn parse_log_n_large_value() {
        let args: Vec<String> = vec!["-n".into(), "1000".into()];
        assert_eq!(parse_log_n(&args), 1000);
    }

    #[test]
    fn parse_log_n_negative_is_invalid() {
        // -1 can't parse to usize
        let args: Vec<String> = vec!["-n".into(), "-1".into()];
        assert_eq!(parse_log_n(&args), 20);
    }
}
