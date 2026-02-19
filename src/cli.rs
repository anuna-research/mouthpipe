use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::style::{Attribute, Color, Stylize};

use crate::audio::{self, AudioRecorder};
use crate::clipboard;
use crate::config;
use crate::keyboard;
use crate::logging;
use crate::sound;
use crate::tui::{self, AppEvent, RingNav, Status};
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

/// REQ-017: Main loop orchestration — listen mode (event-driven with ratatui).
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
    let shortcut_display_str = keyboard::shortcut_display(&shortcut_keys);
    let shortcut: Arc<Mutex<std::collections::HashSet<String>>> =
        Arc::new(Mutex::new(shortcut_keys.into_iter().collect()));

    // Load stats from JSONL log
    let log_stats = logging::load_stats();
    let vocab_words = vocab::load_vocab(&config::vocab_path());

    let theme = config::theme("ocean");

    // Check accessibility permission, prompt if needed (REQ-011)
    // Done before entering alternate screen so the dialog is visible.
    if !keyboard::check_accessibility(true) {
        println!(
            "  {}",
            "Waiting for Accessibility permission — grant it in the dialog, then restart blurt."
                .with(theme.accent)
        );
        return 1;
    }

    // Resolve behaviour display label
    let behaviour_mode = config::load_behaviour(&config::behaviour_path());
    let behaviour_display = match behaviour_mode {
        config::OutputMode::PasteAtCursor => "Paste at cursor",
        config::OutputMode::CopyToClipboard => "Copy to clipboard",
        config::OutputMode::BufferOnly => "Store in buffer",
    }
    .to_string();

    // Create the app state
    let app = tui::App::new(
        theme,
        shortcut_display_str,
        tui::model_display_name(config::MODEL),
        tui::Stats {
            total_words: log_stats.total_words,
            avg_wpm: log_stats.avg_wpm,
            blurt_count: log_stats.count,
            vocab_count: vocab_words.len(),
        },
        env!("CARGO_PKG_VERSION").to_string(),
        behaviour_display,
    );

    // Create event channel
    let (tx, rx) = mpsc::channel::<AppEvent>();

    // Spawn tick timer (80ms)
    spawn_tick_timer(tx.clone());

    // Spawn background model pre-warm thread
    let model = Arc::new(WhisperModel::new());
    spawn_model_loader(Arc::clone(&model), tx.clone());

    // Shared state for recording
    let recorder = Arc::new(Mutex::new(AudioRecorder::new()));
    let audio_buf = recorder.lock().unwrap().buffer_ref();
    let ring_active = Arc::new(AtomicBool::new(false));
    let popup_active = Arc::new(AtomicBool::new(false));
    let output_mode = Arc::new(AtomicU8::new(
        config::load_behaviour(&config::behaviour_path()) as u8,
    ));
    let total_words = Arc::new(AtomicU64::new(log_stats.total_words));

    // Install Ctrl+C handler
    {
        let tx = tx.clone();
        ctrlc::set_handler(move || {
            let _ = tx.send(AppEvent::Quit);
        })
        .expect("failed to set Ctrl+C handler");
    }

    // Spawn keyboard listener on a background thread (was blocking main)
    spawn_keyboard_listener(
        Arc::clone(&shortcut),
        tx.clone(),
        Arc::clone(&recorder),
        Arc::clone(&model),
        Arc::clone(&ring_active),
        Arc::clone(&popup_active),
        Arc::clone(&output_mode),
        Arc::clone(&total_words),
    );

    // Run ratatui app on main thread (blocks)
    tui::run_app(app, rx, audio_buf, popup_active, output_mode, shortcut)
}

/// Spawns a tick timer that sends AppEvent::Tick every 80ms.
fn spawn_tick_timer(tx: Sender<AppEvent>) {
    std::thread::Builder::new()
        .name("tick-timer".to_string())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(80));
                if tx.send(AppEvent::Tick).is_err() {
                    break;
                }
            }
        })
        .expect("failed to spawn tick timer thread");
}

/// Spawns the model loader thread.
fn spawn_model_loader(model: Arc<WhisperModel>, tx: Sender<AppEvent>) {
    std::thread::Builder::new()
        .name("model-prewarm".to_string())
        .spawn(move || {
            if let Err(e) = model.load_model() {
                let _ = tx.send(AppEvent::Error(format!("model load error: {e}")));
                return;
            }
            let _ = tx.send(AppEvent::StatusChange(Status::Ready));
        })
        .expect("failed to spawn model pre-warm thread");
}

/// Spawns the keyboard listener on a background thread.
#[allow(clippy::too_many_arguments)]
fn spawn_keyboard_listener(
    shortcut: Arc<Mutex<std::collections::HashSet<String>>>,
    tx: Sender<AppEvent>,
    recorder: Arc<Mutex<AudioRecorder>>,
    model: Arc<WhisperModel>,
    ring_active: Arc<AtomicBool>,
    popup_active: Arc<AtomicBool>,
    output_mode: Arc<AtomicU8>,
    total_words: Arc<AtomicU64>,
) {
    std::thread::Builder::new()
        .name("keyboard-listener".to_string())
        .spawn(move || {
            let on_press = {
                let recorder = Arc::clone(&recorder);
                let model = Arc::clone(&model);
                let ring_active = Arc::clone(&ring_active);
                let tx = tx.clone();
                move || {
                    let recorder = Arc::clone(&recorder);
                    let model = Arc::clone(&model);
                    let ring_active = Arc::clone(&ring_active);
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        start_recording(&recorder, &model, &ring_active, &tx);
                    });
                }
            };

            let on_release = {
                let recorder = Arc::clone(&recorder);
                let model = Arc::clone(&model);
                let output_mode = Arc::clone(&output_mode);
                let total_words = Arc::clone(&total_words);
                let tx = tx.clone();
                move || {
                    let recorder = Arc::clone(&recorder);
                    let model = Arc::clone(&model);
                    let output_mode = Arc::clone(&output_mode);
                    let total_words = Arc::clone(&total_words);
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        stop_recording(&recorder, &model, &output_mode, &total_words, &tx);
                    });
                }
            };

            let on_double_tap = {
                let ring_active = Arc::clone(&ring_active);
                let popup_active = Arc::clone(&popup_active);
                let recorder = Arc::clone(&recorder);
                let tx = tx.clone();
                move || {
                    // Skip if a popup is active
                    if popup_active.load(Ordering::SeqCst) {
                        return;
                    }

                    // Activate ring buffer and cancel recording
                    {
                        let mut rec = recorder.lock().unwrap();
                        ring_active.store(true, Ordering::SeqCst);
                        if rec.is_recording() {
                            rec.stop();
                        }
                    }

                    // Load entries and send ring data via event
                    let entries = logging::read_entries(&config::jsonl_path());
                    if entries.is_empty() {
                        ring_active.store(false, Ordering::SeqCst);
                        let _ = tx.send(AppEvent::StatusChange(Status::Ready));
                        return;
                    }
                    let texts: Vec<String> = entries.iter().rev().map(|e| e.text.clone()).collect();
                    let _ = tx.send(AppEvent::RingOpen(texts));
                }
            };

            let on_key = {
                let ring_active = Arc::clone(&ring_active);
                let popup_active = Arc::clone(&popup_active);
                let shortcut = Arc::clone(&shortcut);
                let tx = tx.clone();
                move |key: &str, is_press: bool| -> bool {
                    // Consume all keys while a TUI popup is open
                    if popup_active.load(Ordering::SeqCst) {
                        return true;
                    }

                    if !ring_active.load(Ordering::SeqCst) {
                        return false;
                    }
                    if !is_press {
                        return true;
                    }
                    if shortcut.lock().unwrap().contains(key) {
                        ring_active.store(false, Ordering::SeqCst);
                        let _ = tx.send(AppEvent::RingKey(RingNav::Escape));
                        return true;
                    }
                    match key {
                        "uparrow" => {
                            let _ = tx.send(AppEvent::RingKey(RingNav::Up));
                            true
                        }
                        "downarrow" => {
                            let _ = tx.send(AppEvent::RingKey(RingNav::Down));
                            true
                        }
                        "return" => {
                            ring_active.store(false, Ordering::SeqCst);
                            let _ = tx.send(AppEvent::RingKey(RingNav::Enter));
                            true
                        }
                        "escape" => {
                            ring_active.store(false, Ordering::SeqCst);
                            let _ = tx.send(AppEvent::RingKey(RingNav::Escape));
                            true
                        }
                        _ => true,
                    }
                }
            };

            if let Err(e) =
                keyboard::start_listener(shortcut, on_press, on_release, on_double_tap, on_key)
            {
                let _ = tx.send(AppEvent::Error(format!("{e}")));
            }
        })
        .expect("failed to spawn keyboard listener thread");
}

/// Delay before showing sound/spinner, so short taps during double-tap are silent.
const PRESS_CONFIRM_MS: u64 = 600;

/// REQ-004: Start recording — called from keyboard press callback in a daemon thread.
fn start_recording(
    recorder: &Arc<Mutex<AudioRecorder>>,
    model: &Arc<WhisperModel>,
    ring_active: &Arc<AtomicBool>,
    tx: &Sender<AppEvent>,
) {
    {
        let mut rec = recorder.lock().unwrap();

        // Bail out if model not loaded, ring buffer active, or already recording
        if rec.is_recording() || ring_active.load(Ordering::SeqCst) || !model.is_loaded() {
            return;
        }

        if let Err(e) = rec.start() {
            let _ = tx.send(AppEvent::Error(format!("audio error: {e}")));
            return;
        }
    }
    // Recorder lock released — audio is now being captured.

    // Delay sound + spinner so short taps (during double-tap) are invisible.
    let recorder = Arc::clone(recorder);
    let ring_active = Arc::clone(ring_active);
    let tx = tx.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(PRESS_CONFIRM_MS));

        let rec = recorder.lock().unwrap();
        if !rec.is_recording() || ring_active.load(Ordering::SeqCst) {
            return;
        }
        drop(rec);

        sound::play_on();
        let _ = tx.send(AppEvent::StatusChange(Status::Listening));
    });
}

/// REQ-005: Stop recording — called from keyboard release callback in a daemon thread.
fn stop_recording(
    recorder: &Arc<Mutex<AudioRecorder>>,
    model: &Arc<WhisperModel>,
    output_mode: &Arc<AtomicU8>,
    total_words: &Arc<AtomicU64>,
    tx: &Sender<AppEvent>,
) {
    // Phase 1: with main lock — state changes only
    let samples = {
        let mut rec = recorder.lock().unwrap();

        if !rec.is_recording() {
            return;
        }

        rec.stop()
    };
    // Main lock released here

    // Phase 2: audio processing (outside main lock)
    let Some(samples) = samples else { return };

    // Play off sound
    sound::play_off();

    let duration_s = audio::duration_secs(samples.len());
    if duration_s < audio::MIN_DURATION_SECS {
        let _ = tx.send(AppEvent::StatusChange(Status::Ready));
        return;
    }

    let rms = audio::rms_energy(&samples);
    if rms < audio::SILENCE_RMS_THRESHOLD {
        let _ = tx.send(AppEvent::StatusChange(Status::Ready));
        return;
    }

    // Start timer for latency measurement
    let t0 = Instant::now();

    // Save WAV file
    let audio_path = match wav::save_wav(&samples) {
        Ok(path) => path,
        Err(e) => {
            let _ = tx.send(AppEvent::Error(format!("wav error: {e}")));
            return;
        }
    };

    // Send transcribing status
    let _ = tx.send(AppEvent::StatusChange(Status::Transcribing));

    // Lazy-load model fallback
    if let Err(e) = model.load_model() {
        let _ = tx.send(AppEvent::Error(format!("model error: {e}")));
        return;
    }

    // Get vocab prompt
    let prompt = vocab::vocab_prompt(&config::vocab_path());

    // Transcribe
    let result = match model.transcribe(&samples, prompt.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(AppEvent::Error(format!("transcribe error: {e}")));
            return;
        }
    };

    let latency_ms = t0.elapsed().as_millis() as u64;

    // Strip whitespace
    let text = result.text.trim().to_string();

    // Check for empty or hallucination
    if text.is_empty() || whisper::is_hallucination(&result.segments) {
        let _ = tx.send(AppEvent::StatusChange(Status::Ready));
        return;
    }

    // Count words
    let words = text.split_whitespace().count() as u64;
    total_words.fetch_add(words, Ordering::Relaxed);

    // Output based on behaviour mode
    let mode = config::OutputMode::from_u8(output_mode.load(Ordering::SeqCst));
    match mode {
        config::OutputMode::PasteAtCursor => {
            if let Err(e) = clipboard::paste_transcription(&text) {
                let _ = tx.send(AppEvent::Error(format!("paste error: {e}")));
            }
        }
        config::OutputMode::CopyToClipboard => {
            if let Err(e) = clipboard::copy_text(&text) {
                let _ = tx.send(AppEvent::Error(format!("clipboard error: {e}")));
            }
        }
        config::OutputMode::BufferOnly => {}
    }

    // Append JSONL log entry
    logging::append_entry(&text, &audio_path, duration_s, words);

    // Send transcription result to UI
    let _ = tx.send(AppEvent::Transcription { text, latency_ms });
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
        let args: Vec<String> = vec!["-n".into(), "-1".into()];
        assert_eq!(parse_log_n(&args), 20);
    }
}
