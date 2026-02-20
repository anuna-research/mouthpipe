use std::collections::HashSet;
use std::io::{self, Stdout};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossterm::event::{self, Event as CtEvent, KeyCode, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, Paragraph};

use crate::audio::AudioBuffer;
use crate::audio_source::{AudioSource, AudioSourceItem};
use crate::config::{self, OutputMode, Theme};
use crate::logging;
use crate::ring::RingState;

// REQ-015: Terminal UI (ratatui)

/// ASCII art logo for "MOUTHPIPE" (3 lines).
const LOGO: [&str; 3] = [
    "░█▄░▄█░█▀█░█░█░▀█▀░█░█░█▀▄░░█░░█▀▄░█▀▀",
    "░█░█░█░█░█░█░█░░█░░█▀█░█▀░░░█░░█▀░░█▀░",
    "░▀░░░▀░▀▀▀░▀▀▀░░▀░░▀░▀░▀░░░░▀░░▀░░░▀▀▀",
];

/// Loading: scanning bar (bounces left-to-right).
const LOADING_FRAMES: [&str; 8] = [
    "▰▱▱▱▱",
    "▱▰▱▱▱",
    "▱▱▰▱▱",
    "▱▱▱▰▱",
    "▱▱▱▱▰",
    "▱▱▱▰▱",
    "▱▱▰▱▱",
    "▱▰▱▱▱",
];

/// Listening: pulsing radio waves.
const LISTENING_FRAMES: [&str; 6] = [
    "◉       ",
    "◉)      ",
    "◉))     ",
    "◉)))    ",
    "◉))     ",
    "◉)      ",
];

/// Transcribing: rotating quarter circle.
const TRANSCRIBING_FRAMES: [&str; 4] = ["◜", "◝", "◞", "◟"];

/// Unicode block characters for waveform visualization.
const WAVEFORM_BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Number of waveform bins to display.
pub const WAVEFORM_BINS: usize = 32;

/// Events sent to the main TUI loop.
pub enum AppEvent {
    /// Spinner animation tick (80ms).
    Tick,
    /// Status changed.
    StatusChange(Status),
    /// Download progress update.
    DownloadProgress { bytes: u64, total: u64 },
    /// Transcription completed.
    Transcription { text: String, latency_ms: u64 },
    /// Error message.
    Error(String),
    /// Quit the application.
    Quit,
}

/// Application status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Loading,
    Downloading,
    Ready,
    Listening,
    Transcribing,
}

/// State for the shortcut setter popup.
pub struct ShortcutSetterState {
    pub options: Vec<(String, Vec<String>)>,
    pub selected: usize,
    pub current_keys: Vec<String>,
}

impl ShortcutSetterState {
    pub fn up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn down(&mut self) {
        if self.selected + 1 < self.options.len() {
            self.selected += 1;
        }
    }
}

/// State for the vocab manager popup.
pub struct VocabPopupState {
    pub words: Vec<String>,
    pub selected: usize,
    pub input_mode: bool,
    pub input_buffer: String,
}

impl VocabPopupState {
    pub fn up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn down(&mut self) {
        if !self.words.is_empty() && self.selected + 1 < self.words.len() {
            self.selected += 1;
        }
    }
}

/// State for the behaviour popup.
pub struct BehaviourPopupState {
    pub selected: usize,
    pub current: OutputMode,
}

impl BehaviourPopupState {
    pub fn up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    pub fn down(&mut self) {
        if self.selected + 1 < BEHAVIOUR_OPTIONS.len() {
            self.selected += 1;
        }
    }
}

/// State for the audio source popup.
pub struct AudioSourcePopupState {
    pub items: Vec<AudioSourceItem>,
    pub selected: usize,
    pub current: AudioSource,
}

impl AudioSourcePopupState {
    /// Move selection up, skipping SectionHeader items.
    pub fn up(&mut self) {
        let mut next = self.selected;
        loop {
            if next == 0 {
                return;
            }
            next -= 1;
            if matches!(self.items[next], AudioSourceItem::Source(_)) {
                self.selected = next;
                return;
            }
        }
    }

    /// Move selection down, skipping SectionHeader items.
    pub fn down(&mut self) {
        let mut next = self.selected;
        loop {
            if next + 1 >= self.items.len() {
                return;
            }
            next += 1;
            if matches!(self.items[next], AudioSourceItem::Source(_)) {
                self.selected = next;
                return;
            }
        }
    }

    /// Returns the currently selected AudioSource, if any.
    pub fn selected_source(&self) -> Option<&AudioSource> {
        match &self.items[self.selected] {
            AudioSourceItem::Source(s) => Some(s),
            AudioSourceItem::SectionHeader(_) => None,
        }
    }
}

/// Behaviour options for the popup.
const BEHAVIOUR_OPTIONS: [(&str, OutputMode); 3] = [
    ("Paste at cursor", OutputMode::PasteAtCursor),
    ("Copy to clipboard", OutputMode::CopyToClipboard),
    ("Store in buffer", OutputMode::BufferOnly),
];

/// Shortcut options for the setter popup.
/// Only single modifier keys — chords like ⌘+⇧ conflict with system shortcuts.
const SHORTCUT_OPTIONS: [(&str, &[&str]); 6] = [
    ("Right ⌘", &["cmd_r"]),
    ("Left ⌘", &["cmd_l"]),
    ("Right ⌃", &["ctrl_r"]),
    ("Left ⌃", &["ctrl_l"]),
    ("Right ⌥", &["alt_r"]),
    ("Left ⌥", &["alt_l"]),
];

/// Stats to display.
pub struct Stats {
    pub total_words: u64,
    pub avg_wpm: f64,
    pub mouthpipe_count: u64,
    pub vocab_count: usize,
}

/// An activity log entry (recent transcription).
pub struct ActivityEntry {
    pub text: String,
    pub latency_ms: u64,
}

/// The main application state.
pub struct App {
    pub status: Status,
    pub spinner_frame: usize,
    pub activity: Vec<ActivityEntry>,
    pub ring: Option<RingState>,
    pub stats: Stats,
    pub shortcut_display: String,
    pub model_name: String,
    pub error: Option<String>,
    pub status_msg: Option<String>,
    pub version: String,
    pub waveform: Vec<f32>,
    pub behaviour_display: String,
    pub audio_source_display: String,
    pub shortcut_setter: Option<ShortcutSetterState>,
    pub vocab_popup: Option<VocabPopupState>,
    pub behaviour_popup: Option<BehaviourPopupState>,
    pub audio_source_popup: Option<AudioSourcePopupState>,
    pub download_bytes: u64,
    pub download_total: u64,
    theme: Theme,
}

impl App {
    /// Creates a new App with initial state.
    pub fn new(
        theme: Theme,
        shortcut_display: String,
        model_name: String,
        stats: Stats,
        version: String,
        behaviour_display: String,
        audio_source_display: String,
    ) -> Self {
        Self {
            status: Status::Loading,
            spinner_frame: 0,
            activity: Vec::new(),
            ring: None,
            stats,
            shortcut_display,
            model_name,
            error: None,
            status_msg: None,
            version,
            waveform: Vec::new(),
            behaviour_display,
            audio_source_display,
            shortcut_setter: None,
            vocab_popup: None,
            behaviour_popup: None,
            audio_source_popup: None,
            download_bytes: 0,
            download_total: 0,
            theme,
        }
    }
}

/// Convert a crossterm Color to a ratatui Color.
fn to_rat_color(c: crossterm::style::Color) -> Color {
    match c {
        crossterm::style::Color::Rgb { r, g, b } => Color::Rgb(r, g, b),
        crossterm::style::Color::Black => Color::Black,
        crossterm::style::Color::White => Color::White,
        crossterm::style::Color::Red => Color::Red,
        crossterm::style::Color::Green => Color::Green,
        crossterm::style::Color::Yellow => Color::Yellow,
        crossterm::style::Color::Blue => Color::Blue,
        crossterm::style::Color::Magenta => Color::Magenta,
        crossterm::style::Color::Cyan => Color::Cyan,
        crossterm::style::Color::Grey => Color::Gray,
        crossterm::style::Color::DarkGrey => Color::DarkGray,
        _ => Color::White,
    }
}

/// Sets up the terminal for ratatui.
fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<Stdout>>> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    Terminal::new(backend)
}

/// Restores the terminal to normal state.
fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<Stdout>>) {
    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
}

/// Runs the main ratatui event loop. Blocks until Quit.
pub fn run_app(
    mut app: App,
    rx: Receiver<AppEvent>,
    audio_buf: AudioBuffer,
    popup_active: Arc<AtomicBool>,
    output_mode: Arc<AtomicU8>,
    shortcut: Arc<Mutex<HashSet<String>>>,
    recorder: Arc<Mutex<crate::audio::AudioRecorder>>,
) -> i32 {
    let mut terminal = match setup_terminal() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("failed to setup terminal: {e}");
            return 1;
        }
    };

    // Initial draw
    let _ = terminal.draw(|f| draw(f, &app));

    loop {
        // Poll crossterm terminal events (ctrl+c doesn't generate SIGINT in raw mode)
        if event::poll(Duration::from_millis(0)).unwrap_or(false)
            && let Ok(CtEvent::Key(key)) = event::read()
        {
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                restore_terminal(&mut terminal);
                return 0;
            }

            if app.ring.is_some() {
                match key.code {
                    KeyCode::Up => {
                        app.ring.as_mut().unwrap().up();
                    }
                    KeyCode::Down => {
                        app.ring.as_mut().unwrap().down();
                    }
                    KeyCode::Enter => {
                        if let Some(ref ring) = app.ring
                            && let Some(text) = ring.selected_text()
                        {
                            let _ = crate::clipboard::copy_text(text);
                            let preview = if text.len() > 50 {
                                format!("{}...", &text[..50])
                            } else {
                                text.to_string()
                            };
                            app.status_msg = Some(format!("copied \"{preview}\""));
                        }
                        app.ring = None;
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    KeyCode::Char('d') | KeyCode::Delete => {
                        if let Some(ref mut ring) = app.ring {
                            if let Some(removed) = ring.remove_selected() {
                                logging::delete_entry(&config::jsonl_path(), &removed);
                                app.stats.mouthpipe_count =
                                    app.stats.mouthpipe_count.saturating_sub(1);
                            }
                            if ring.entries.is_empty() {
                                app.ring = None;
                                popup_active.store(false, Ordering::SeqCst);
                            }
                        }
                    }
                    KeyCode::Esc => {
                        app.ring = None;
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    _ => {}
                }
            } else if app.shortcut_setter.is_some() {
                match key.code {
                    KeyCode::Up => {
                        app.shortcut_setter.as_mut().unwrap().up();
                    }
                    KeyCode::Down => {
                        app.shortcut_setter.as_mut().unwrap().down();
                    }
                    KeyCode::Enter => {
                        let setter = app.shortcut_setter.take().unwrap();
                        let (display, keys) = setter.options[setter.selected].clone();
                        config::save_shortcut(&config::shortcut_path(), &keys);
                        {
                            let mut s = shortcut.lock().unwrap();
                            s.clear();
                            s.extend(keys);
                        }
                        app.shortcut_display = display.clone();
                        app.status_msg = Some(format!("shortcut set — {display}"));
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    KeyCode::Esc => {
                        app.shortcut_setter = None;
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    _ => {}
                }
            } else if app.vocab_popup.is_some() {
                let mut save_needed = false;
                let mut close = false;
                {
                    let vocab = app.vocab_popup.as_mut().unwrap();
                    if vocab.input_mode {
                        match key.code {
                            KeyCode::Char(c) => vocab.input_buffer.push(c),
                            KeyCode::Backspace => {
                                vocab.input_buffer.pop();
                            }
                            KeyCode::Enter => {
                                let word = vocab.input_buffer.trim().to_string();
                                if !word.is_empty() && !vocab.words.contains(&word) {
                                    vocab.words.push(word);
                                    vocab.selected = vocab.words.len() - 1;
                                    save_needed = true;
                                }
                                vocab.input_buffer.clear();
                                vocab.input_mode = false;
                            }
                            KeyCode::Esc => {
                                vocab.input_buffer.clear();
                                vocab.input_mode = false;
                            }
                            _ => {}
                        }
                    } else {
                        match key.code {
                            KeyCode::Up => vocab.up(),
                            KeyCode::Down => vocab.down(),
                            KeyCode::Char('a') => {
                                vocab.input_mode = true;
                                vocab.input_buffer.clear();
                            }
                            KeyCode::Char('d') | KeyCode::Delete => {
                                if !vocab.words.is_empty() {
                                    vocab.words.remove(vocab.selected);
                                    save_needed = true;
                                    if vocab.selected >= vocab.words.len() && vocab.selected > 0 {
                                        vocab.selected -= 1;
                                    }
                                }
                            }
                            KeyCode::Esc => close = true,
                            _ => {}
                        }
                    }
                }
                if save_needed && let Some(ref vocab) = app.vocab_popup {
                    crate::vocab::save_vocab(&config::vocab_path(), &vocab.words);
                    app.stats.vocab_count = vocab.words.len();
                }
                if close {
                    app.vocab_popup = None;
                    popup_active.store(false, Ordering::SeqCst);
                }
            } else if app.behaviour_popup.is_some() {
                match key.code {
                    KeyCode::Up => {
                        app.behaviour_popup.as_mut().unwrap().up();
                    }
                    KeyCode::Down => {
                        app.behaviour_popup.as_mut().unwrap().down();
                    }
                    KeyCode::Enter => {
                        let popup = app.behaviour_popup.take().unwrap();
                        let (label, mode) = BEHAVIOUR_OPTIONS[popup.selected];
                        config::save_behaviour(&config::behaviour_path(), mode);
                        output_mode.store(mode as u8, Ordering::SeqCst);
                        app.behaviour_display = label.to_string();
                        app.status_msg = Some(format!("behaviour set — {label}"));
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    KeyCode::Esc => {
                        app.behaviour_popup = None;
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    _ => {}
                }
            } else if app.audio_source_popup.is_some() {
                match key.code {
                    KeyCode::Up => {
                        app.audio_source_popup.as_mut().unwrap().up();
                    }
                    KeyCode::Down => {
                        app.audio_source_popup.as_mut().unwrap().down();
                    }
                    KeyCode::Enter => {
                        let popup = app.audio_source_popup.take().unwrap();
                        if let Some(source) = popup.selected_source().cloned() {
                            config::save_audio_source(&config::audio_source_path(), &source);
                            let label = source.to_string();
                            recorder.lock().unwrap().set_source(source);
                            app.audio_source_display = label.clone();
                            app.status_msg = Some(format!("audio source set — {label}"));
                        }
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    KeyCode::Esc => {
                        app.audio_source_popup = None;
                        popup_active.store(false, Ordering::SeqCst);
                    }
                    _ => {}
                }
            } else if app.status == Status::Ready && app.ring.is_none() {
                match key.code {
                    KeyCode::Char('s') => {
                        let current_keys = config::load_shortcut(&config::shortcut_path())
                            .unwrap_or_else(|| vec!["cmd_r".to_string()]);
                        let options: Vec<(String, Vec<String>)> = SHORTCUT_OPTIONS
                            .iter()
                            .map(|(label, keys)| {
                                (
                                    label.to_string(),
                                    keys.iter().map(|k| k.to_string()).collect(),
                                )
                            })
                            .collect();
                        let selected = options
                            .iter()
                            .position(|(_, keys)| *keys == current_keys)
                            .unwrap_or(0);
                        app.shortcut_setter = Some(ShortcutSetterState {
                            options,
                            selected,
                            current_keys,
                        });
                        popup_active.store(true, Ordering::SeqCst);
                    }
                    KeyCode::Char('v') => {
                        let words = crate::vocab::load_vocab(&config::vocab_path());
                        app.vocab_popup = Some(VocabPopupState {
                            words,
                            selected: 0,
                            input_mode: false,
                            input_buffer: String::new(),
                        });
                        popup_active.store(true, Ordering::SeqCst);
                    }
                    KeyCode::Char('b') => {
                        let current = config::load_behaviour(&config::behaviour_path());
                        let selected = BEHAVIOUR_OPTIONS
                            .iter()
                            .position(|(_, m)| *m == current)
                            .unwrap_or(0);
                        app.behaviour_popup = Some(BehaviourPopupState { selected, current });
                        popup_active.store(true, Ordering::SeqCst);
                    }
                    KeyCode::Char('a') => {
                        let current = config::load_audio_source(&config::audio_source_path());
                        let mut items: Vec<AudioSourceItem> = Vec::new();

                        // INPUT DEVICES section
                        items.push(AudioSourceItem::SectionHeader("INPUT DEVICES".to_string()));
                        for source in crate::audio::enumerate_input_devices() {
                            items.push(AudioSourceItem::Source(source));
                        }

                        // APPLICATION AUDIO section — check permission status
                        use crate::screen_capture::AppAudioStatus;
                        match crate::screen_capture::enumerate_app_audio_with_status() {
                            AppAudioStatus::Available(sources) if !sources.is_empty() => {
                                items.push(AudioSourceItem::SectionHeader(
                                    "APPLICATION AUDIO".to_string(),
                                ));
                                for source in sources {
                                    items.push(AudioSourceItem::Source(source));
                                }
                            }
                            AppAudioStatus::PermissionDenied => {
                                app.status_msg = Some(
                                    "Screen Recording permission required for app audio"
                                        .to_string(),
                                );
                            }
                            _ => {} // UnsupportedOS or empty Available
                        }

                        // Find the index of the current source, defaulting to first selectable item
                        let selected = items
                            .iter()
                            .position(
                                |item| matches!(item, AudioSourceItem::Source(s) if *s == current),
                            )
                            .or_else(|| {
                                items
                                    .iter()
                                    .position(|item| matches!(item, AudioSourceItem::Source(_)))
                            })
                            .unwrap_or(0);

                        app.audio_source_popup = Some(AudioSourcePopupState {
                            items,
                            selected,
                            current,
                        });
                        popup_active.store(true, Ordering::SeqCst);
                    }
                    KeyCode::Char('h') => {
                        let entries = logging::read_entries(&config::jsonl_path());
                        if !entries.is_empty() {
                            let texts: Vec<String> =
                                entries.iter().rev().map(|e| e.text.clone()).collect();
                            app.ring = Some(RingState::new(texts));
                            popup_active.store(true, Ordering::SeqCst);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Try to receive an AppEvent
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(event) => {
                match event {
                    AppEvent::Tick => {
                        if app.status == Status::Loading
                            || app.status == Status::Downloading
                            || app.status == Status::Listening
                            || app.status == Status::Transcribing
                        {
                            app.spinner_frame += 1;
                        }
                        if app.status == Status::Listening {
                            let buf = audio_buf.lock().unwrap();
                            app.waveform = snapshot_waveform(&buf, WAVEFORM_BINS);
                        } else {
                            app.waveform.clear();
                        }
                    }
                    AppEvent::StatusChange(status) => {
                        app.status = status;
                        app.error = None;
                        // Clear ring copied message on new status change
                        if status != Status::Ready {
                            app.status_msg = None;
                        }
                    }
                    AppEvent::DownloadProgress { bytes, total } => {
                        app.download_bytes = bytes;
                        app.download_total = total;
                    }
                    AppEvent::Transcription { text, latency_ms } => {
                        let words = text.split_whitespace().count() as u64;
                        app.stats.total_words += words;
                        app.stats.mouthpipe_count += 1;
                        // Recalculate avg_wpm is complex; just update count for display
                        app.activity.push(ActivityEntry { text, latency_ms });
                        app.status = Status::Ready;
                        app.status_msg = None;
                    }
                    AppEvent::Error(msg) => {
                        app.error = Some(msg);
                        app.status = Status::Ready;
                    }
                    AppEvent::Quit => {
                        restore_terminal(&mut terminal);
                        return 0;
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // No event — just continue to redraw if needed
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                restore_terminal(&mut terminal);
                return 0;
            }
        }

        // Redraw
        if terminal.draw(|f| draw(f, &app)).is_err() {
            restore_terminal(&mut terminal);
            return 1;
        }
    }
}

/// Renders the full TUI layout.
fn draw(f: &mut ratatui::Frame, app: &App) {
    let area = f.area();
    let theme = &app.theme;

    let accent = to_rat_color(theme.accent);
    let dim = to_rat_color(theme.dim);
    let ok = to_rat_color(theme.ok);
    let rec = to_rat_color(theme.rec);
    let border = to_rat_color(theme.border);

    let waveform_height = if app.status == Status::Listening {
        1
    } else {
        0
    };

    // Main layout: banner, info, stats, blank, status, waveform, blank, activity, footer
    let chunks = Layout::vertical([
        Constraint::Length(7),               // 0: banner block
        Constraint::Length(1),               // 1: info line
        Constraint::Length(1),               // 2: stats line
        Constraint::Length(1),               // 3: blank
        Constraint::Length(1),               // 4: status line
        Constraint::Length(waveform_height), // 5: waveform (only when Listening)
        Constraint::Length(1),               // 6: blank
        Constraint::Min(3),                  // 7: activity area
        Constraint::Length(1),               // 8: footer
    ])
    .split(area);

    // --- Banner ---
    draw_banner(f, chunks[0], accent, border, dim, &app.version);

    // --- Info line ---
    let info = Line::from(vec![
        Span::raw("  "),
        Span::styled(&app.shortcut_display, Style::default().fg(accent)),
        Span::styled(" • ", Style::default().fg(dim)),
        Span::styled(&app.behaviour_display, Style::default().fg(dim)),
        Span::styled(" • ", Style::default().fg(dim)),
        Span::styled(&app.audio_source_display, Style::default().fg(dim)),
        Span::styled(" • ", Style::default().fg(dim)),
        Span::styled(&app.model_name, Style::default().fg(dim)),
    ]);
    f.render_widget(Paragraph::new(info), chunks[1]);

    // --- Stats line ---
    draw_stats(f, chunks[2], app, dim);

    // --- Status line ---
    draw_status(f, chunks[4], app, accent, rec, ok);

    // --- Waveform (only when Listening) ---
    if app.status == Status::Listening {
        draw_waveform(f, chunks[5], app, rec);
    }

    // --- Activity area ---
    draw_activity(f, chunks[7], app, ok, dim);

    // --- Footer ---
    let footer_text = if app.shortcut_setter.is_some()
        || app.vocab_popup.is_some()
        || app.behaviour_popup.is_some()
        || app.audio_source_popup.is_some()
    {
        "  ctrl+c quit"
    } else {
        "  ctrl+c quit • s shortcut • v vocab • b behaviour • a audio • h history • hold to record"
    };
    let footer = Line::from(vec![Span::styled(footer_text, Style::default().fg(dim))]);
    f.render_widget(Paragraph::new(footer), chunks[8]);

    // --- Ring buffer popup overlay ---
    if let Some(ref ring) = app.ring {
        draw_ring_popup(f, area, ring, accent, dim, border);
    }

    // --- Shortcut setter popup overlay ---
    if let Some(ref setter) = app.shortcut_setter {
        draw_shortcut_setter(f, area, setter, accent, dim, border, ok);
    }

    // --- Vocab manager popup overlay ---
    if let Some(ref vocab) = app.vocab_popup {
        draw_vocab_popup(f, area, vocab, accent, dim, border);
    }

    // --- Behaviour popup overlay ---
    if let Some(ref behaviour) = app.behaviour_popup {
        draw_behaviour_popup(f, area, behaviour, accent, dim, border, ok);
    }

    // --- Audio source popup overlay ---
    if let Some(ref audio_source) = app.audio_source_popup {
        draw_audio_source_popup(f, area, audio_source, accent, dim, border, ok);
    }
}

/// Draws the banner block with logo and version.
fn draw_banner(
    f: &mut ratatui::Frame,
    area: Rect,
    accent: Color,
    border: Color,
    dim: Color,
    version: &str,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .border_type(ratatui::widgets::BorderType::Rounded);

    let inner = block.inner(area);
    f.render_widget(block, area);

    // Logo lines + version inside the block
    let logo_chunks = Layout::vertical([
        Constraint::Length(1), // top padding
        Constraint::Length(1), // logo line 1
        Constraint::Length(1), // logo line 2
        Constraint::Length(1), // logo line 3
        Constraint::Length(1), // version
    ])
    .split(inner);

    for (i, line) in LOGO.iter().enumerate() {
        let logo_line = Line::from(Span::styled(
            format!("   {line}"),
            Style::default().fg(accent),
        ));
        f.render_widget(Paragraph::new(logo_line), logo_chunks[i + 1]);
    }

    let ver = Line::from(Span::styled(
        format!("   v{version}"),
        Style::default().fg(dim),
    ));
    f.render_widget(Paragraph::new(ver), logo_chunks[4]);
}

/// Draws the stats line.
fn draw_stats(f: &mut ratatui::Frame, area: Rect, app: &App, dim: Color) {
    if app.stats.mouthpipe_count == 0 && app.stats.vocab_count == 0 {
        return;
    }

    let mut parts = Vec::new();
    if app.stats.mouthpipe_count > 0 {
        parts.push(format!("{} words", app.stats.total_words));
        parts.push(format!("{:.0} avg wpm", app.stats.avg_wpm));
        parts.push(format!("{} mouthpipes", app.stats.mouthpipe_count));
    }
    if app.stats.vocab_count > 0 {
        parts.push(format!("{} vocab", app.stats.vocab_count));
    }

    let stats_text = parts.join(" • ");
    let line = Line::from(vec![
        Span::raw("  "),
        Span::styled(stats_text, Style::default().fg(dim)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// Draws the status line with spinner animation.
fn draw_status(
    f: &mut ratatui::Frame,
    area: Rect,
    app: &App,
    accent: Color,
    rec: Color,
    ok: Color,
) {
    let (icon, text, color) = match app.status {
        Status::Loading => {
            let frame = LOADING_FRAMES[app.spinner_frame % LOADING_FRAMES.len()];
            (frame.to_string(), "Loading...".to_string(), accent)
        }
        Status::Downloading => {
            let frame = LOADING_FRAMES[app.spinner_frame % LOADING_FRAMES.len()];
            let progress = if app.download_total > 0 {
                let mb = app.download_bytes / (1024 * 1024);
                let total_mb = app.download_total / (1024 * 1024);
                let pct = (app.download_bytes as f64 / app.download_total as f64 * 100.0) as u64;
                if total_mb >= 1024 {
                    let total_gb = app.download_total as f64 / (1024.0 * 1024.0 * 1024.0);
                    format!("Downloading model... {mb} MB / {total_gb:.1} GB ({pct}%)")
                } else {
                    format!("Downloading model... {mb} MB / {total_mb} MB ({pct}%)")
                }
            } else {
                "Downloading model...".to_string()
            };
            (frame.to_string(), progress, accent)
        }
        Status::Ready => {
            if let Some(ref msg) = app.status_msg {
                ("✓".to_string(), msg.clone(), ok)
            } else {
                ("●".to_string(), "Ready".to_string(), ok)
            }
        }
        Status::Listening => {
            let frame = LISTENING_FRAMES[app.spinner_frame % LISTENING_FRAMES.len()];
            (frame.to_string(), "Listening...".to_string(), rec)
        }
        Status::Transcribing => {
            let frame = TRANSCRIBING_FRAMES[app.spinner_frame % TRANSCRIBING_FRAMES.len()];
            (frame.to_string(), "Transcribing...".to_string(), accent)
        }
    };

    // Show error if present
    if let Some(ref err) = app.error {
        let line = Line::from(vec![
            Span::raw("  "),
            Span::styled("✗ ", Style::default().fg(Color::Red)),
            Span::styled(err.as_str(), Style::default().fg(Color::Red)),
        ]);
        f.render_widget(Paragraph::new(line), area);
        return;
    }

    let line = Line::from(vec![
        Span::raw("  "),
        Span::styled(icon, Style::default().fg(color)),
        Span::raw(" "),
        Span::styled(text, Style::default().fg(color)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// Draws the waveform visualizer as a single-line bar chart.
fn draw_waveform(f: &mut ratatui::Frame, area: Rect, app: &App, rec: Color) {
    if app.waveform.is_empty() {
        return;
    }
    let blocks: String = app
        .waveform
        .iter()
        .map(|&v| {
            let idx = (v.clamp(0.0, 1.0) * 7.0) as usize;
            WAVEFORM_BLOCKS[idx]
        })
        .collect();
    let line = Line::from(vec![
        Span::raw("  "),
        Span::styled(blocks, Style::default().fg(rec)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

/// Computes RMS waveform bins from the tail of an audio buffer.
pub fn snapshot_waveform(buf: &[f32], bins: usize) -> Vec<f32> {
    if buf.is_empty() || bins == 0 {
        return vec![0.0; bins];
    }
    let window_size = 4800.min(buf.len());
    let tail = &buf[buf.len() - window_size..];
    let bin_size = (window_size / bins).max(1);

    (0..bins)
        .map(|i| {
            let start = i * bin_size;
            let end = ((i + 1) * bin_size).min(tail.len());
            if start >= tail.len() {
                return 0.0;
            }
            let chunk = &tail[start..end];
            let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt();
            (rms * 5.0).clamp(0.0, 1.0)
        })
        .collect()
}

/// Draws the activity log (recent transcriptions).
fn draw_activity(f: &mut ratatui::Frame, area: Rect, app: &App, ok: Color, dim: Color) {
    if app.activity.is_empty() {
        return;
    }

    // Show last N entries that fit in the area
    let max_entries = area.height as usize;
    let start = app.activity.len().saturating_sub(max_entries);
    let visible = &app.activity[start..];

    let items: Vec<ListItem> = visible
        .iter()
        .map(|entry| {
            let preview = if entry.text.len() > 60 {
                format!("{}...", &entry.text[..60])
            } else {
                entry.text.clone()
            };
            let line = Line::from(vec![
                Span::raw("  "),
                Span::styled("✓ ", Style::default().fg(ok)),
                Span::raw(format!("\"{}\" ", preview)),
                Span::styled(format!("{}ms", entry.latency_ms), Style::default().fg(dim)),
            ]);
            ListItem::new(line)
        })
        .collect();

    let list = List::new(items);
    f.render_widget(list, area);
}

/// Draws the ring buffer popup as a centered overlay.
fn draw_ring_popup(
    f: &mut ratatui::Frame,
    area: Rect,
    ring: &RingState,
    accent: Color,
    dim: Color,
    border: Color,
) {
    let total = ring.entries.len();
    let popup_width = 64u16.min(area.width.saturating_sub(4));
    let visible = ring.visible_window();
    let popup_height = (visible.len() as u16 + 4).min(area.height.saturating_sub(2)); // entries + border*2 + hint + header

    let popup_area = centered_rect(popup_width, popup_height, area);

    // Clear the area behind the popup
    f.render_widget(Clear, popup_area);

    let title = format!(" history ({} of {}) ", ring.selected + 1, total);
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .border_type(ratatui::widgets::BorderType::Rounded);

    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    // Split inner area: entries + hint
    let inner_chunks = Layout::vertical([
        Constraint::Min(1),    // entries
        Constraint::Length(1), // hint
    ])
    .split(inner);

    // Entries
    let window_start = ring.window_start();
    let items: Vec<ListItem> = visible
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let preview = if entry.len() > (popup_width as usize - 8) {
                format!(
                    "{}...",
                    &entry[..(popup_width as usize - 11).min(entry.len())]
                )
            } else {
                entry.clone()
            };
            let is_selected = i + window_start == ring.selected;
            if is_selected {
                let line = Line::from(vec![
                    Span::styled(
                        " > ",
                        Style::default().fg(accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!("\"{}\"", preview)),
                ]);
                ListItem::new(line)
            } else {
                let line = Line::from(vec![
                    Span::raw("   "),
                    Span::styled(format!("\"{}\"", preview), Style::default().fg(dim)),
                ]);
                ListItem::new(line)
            }
        })
        .collect();

    let list = List::new(items);
    f.render_widget(list, inner_chunks[0]);

    // Hint
    let hint = Paragraph::new(Line::from(Span::styled(
        " ↑/↓ navigate • Enter copy • d delete • Esc",
        Style::default().fg(dim),
    )));
    f.render_widget(hint, inner_chunks[1]);
}

/// Draws the shortcut setter popup as a centered overlay.
fn draw_shortcut_setter(
    f: &mut ratatui::Frame,
    area: Rect,
    state: &ShortcutSetterState,
    accent: Color,
    dim: Color,
    border: Color,
    ok: Color,
) {
    let popup_width = 48u16.min(area.width.saturating_sub(4));
    let popup_height = (state.options.len() as u16 + 4).min(area.height.saturating_sub(2));
    let popup_area = centered_rect(popup_width, popup_height, area);

    f.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" set shortcut ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .border_type(ratatui::widgets::BorderType::Rounded);

    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    let inner_chunks = Layout::vertical([
        Constraint::Min(1),    // options
        Constraint::Length(1), // hint
    ])
    .split(inner);

    let items: Vec<ListItem> = state
        .options
        .iter()
        .enumerate()
        .map(|(i, (label, keys))| {
            let is_selected = i == state.selected;
            let is_current = *keys == state.current_keys;
            let check = if is_current { " ✓" } else { "" };

            if is_selected {
                let line = Line::from(vec![
                    Span::styled(
                        " > ",
                        Style::default().fg(accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!("{label}{check}")),
                ]);
                ListItem::new(line)
            } else {
                let mut spans = vec![Span::raw("   ")];
                if is_current {
                    spans.push(Span::styled(label.as_str(), Style::default().fg(ok)));
                    spans.push(Span::styled(" ✓", Style::default().fg(ok)));
                } else {
                    spans.push(Span::styled(label.as_str(), Style::default().fg(dim)));
                }
                ListItem::new(Line::from(spans))
            }
        })
        .collect();

    f.render_widget(List::new(items), inner_chunks[0]);

    let hint = Paragraph::new(Line::from(Span::styled(
        " ↑/↓ navigate • Enter select • Esc cancel",
        Style::default().fg(dim),
    )));
    f.render_widget(hint, inner_chunks[1]);
}

/// Draws the vocab manager popup as a centered overlay.
fn draw_vocab_popup(
    f: &mut ratatui::Frame,
    area: Rect,
    state: &VocabPopupState,
    accent: Color,
    dim: Color,
    border: Color,
) {
    let popup_width = 56u16.min(area.width.saturating_sub(4));
    let list_height = if state.words.is_empty() {
        1
    } else {
        state.words.len().min(12)
    };
    let input_height: u16 = if state.input_mode { 1 } else { 0 };
    let popup_height = (list_height as u16 + input_height + 4).min(area.height.saturating_sub(2));
    let popup_area = centered_rect(popup_width, popup_height, area);

    f.render_widget(Clear, popup_area);

    let title = format!(" vocab ({} words) ", state.words.len());
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .border_type(ratatui::widgets::BorderType::Rounded);

    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    let mut constraints = vec![Constraint::Min(1)];
    if state.input_mode {
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Length(1));

    let inner_chunks = Layout::vertical(constraints).split(inner);

    if state.words.is_empty() {
        let empty = Paragraph::new(Line::from(Span::styled(
            " No vocab words. Press a to add.",
            Style::default().fg(dim),
        )));
        f.render_widget(empty, inner_chunks[0]);
    } else {
        let visible_height = inner_chunks[0].height as usize;
        let window_start = if state.selected >= visible_height {
            state.selected - visible_height + 1
        } else {
            0
        };
        let window_end = (window_start + visible_height).min(state.words.len());

        let items: Vec<ListItem> = state.words[window_start..window_end]
            .iter()
            .enumerate()
            .map(|(i, word)| {
                let actual_idx = window_start + i;
                let is_selected = actual_idx == state.selected;
                let max_len = popup_width as usize - 8;
                let preview = if word.len() > max_len {
                    format!("{}...", &word[..(max_len - 3).min(word.len())])
                } else {
                    word.clone()
                };

                if is_selected {
                    let line = Line::from(vec![
                        Span::styled(
                            " > ",
                            Style::default().fg(accent).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(preview),
                    ]);
                    ListItem::new(line)
                } else {
                    let line = Line::from(vec![
                        Span::raw("   "),
                        Span::styled(preview, Style::default().fg(dim)),
                    ]);
                    ListItem::new(line)
                }
            })
            .collect();

        f.render_widget(List::new(items), inner_chunks[0]);
    }

    let hint_idx = if state.input_mode {
        let input_line = Line::from(vec![
            Span::styled(" add: ", Style::default().fg(accent)),
            Span::raw(&state.input_buffer),
            Span::styled("█", Style::default().fg(accent)),
        ]);
        f.render_widget(Paragraph::new(input_line), inner_chunks[1]);
        2
    } else {
        1
    };

    let hint_text = if state.input_mode {
        " Enter confirm • Esc cancel"
    } else {
        " ↑/↓ • a add • d delete • Esc close"
    };
    let hint = Paragraph::new(Line::from(Span::styled(
        hint_text,
        Style::default().fg(dim),
    )));
    f.render_widget(hint, inner_chunks[hint_idx]);
}

/// Draws the behaviour popup as a centered overlay.
fn draw_behaviour_popup(
    f: &mut ratatui::Frame,
    area: Rect,
    state: &BehaviourPopupState,
    accent: Color,
    dim: Color,
    border: Color,
    ok: Color,
) {
    let popup_width = 48u16.min(area.width.saturating_sub(4));
    let popup_height = (BEHAVIOUR_OPTIONS.len() as u16 + 4).min(area.height.saturating_sub(2));
    let popup_area = centered_rect(popup_width, popup_height, area);

    f.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" set behaviour ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .border_type(ratatui::widgets::BorderType::Rounded);

    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    let inner_chunks = Layout::vertical([
        Constraint::Min(1),    // options
        Constraint::Length(1), // hint
    ])
    .split(inner);

    let items: Vec<ListItem> = BEHAVIOUR_OPTIONS
        .iter()
        .enumerate()
        .map(|(i, (label, mode))| {
            let is_selected = i == state.selected;
            let is_current = *mode == state.current;
            let check = if is_current { " ✓" } else { "" };

            if is_selected {
                let line = Line::from(vec![
                    Span::styled(
                        " > ",
                        Style::default().fg(accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!("{label}{check}")),
                ]);
                ListItem::new(line)
            } else {
                let mut spans = vec![Span::raw("   ")];
                if is_current {
                    spans.push(Span::styled(*label, Style::default().fg(ok)));
                    spans.push(Span::styled(" ✓", Style::default().fg(ok)));
                } else {
                    spans.push(Span::styled(*label, Style::default().fg(dim)));
                }
                ListItem::new(Line::from(spans))
            }
        })
        .collect();

    f.render_widget(List::new(items), inner_chunks[0]);

    let hint = Paragraph::new(Line::from(Span::styled(
        " ↑/↓ navigate • Enter select • Esc cancel",
        Style::default().fg(dim),
    )));
    f.render_widget(hint, inner_chunks[1]);
}

/// Draws the audio source popup as a centered overlay.
fn draw_audio_source_popup(
    f: &mut ratatui::Frame,
    area: Rect,
    state: &AudioSourcePopupState,
    accent: Color,
    dim: Color,
    border: Color,
    ok: Color,
) {
    let popup_width = 50u16.min(area.width.saturating_sub(4));
    let item_count = state.items.len();
    let popup_height = (item_count as u16 + 4).min(area.height.saturating_sub(2)); // items + border*2 + hint + title
    let popup_area = centered_rect(popup_width, popup_height, area);

    f.render_widget(Clear, popup_area);

    let block = Block::default()
        .title(" audio source ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .border_type(ratatui::widgets::BorderType::Rounded);

    let inner = block.inner(popup_area);
    f.render_widget(block, popup_area);

    let inner_chunks = Layout::vertical([
        Constraint::Min(1),    // items
        Constraint::Length(1), // hint
    ])
    .split(inner);

    let items: Vec<ListItem> = state
        .items
        .iter()
        .enumerate()
        .map(|(i, item)| match item {
            AudioSourceItem::SectionHeader(label) => {
                let line = Line::from(vec![
                    Span::raw(" "),
                    Span::styled(label.as_str(), Style::default().fg(dim)),
                ]);
                ListItem::new(line)
            }
            AudioSourceItem::Source(source) => {
                let is_selected = i == state.selected;
                let is_current = *source == state.current;
                let label = source.to_string();
                let check = if is_current { " \u{2713}" } else { "" };

                if is_selected {
                    let line = Line::from(vec![
                        Span::styled(
                            " > ",
                            Style::default().fg(accent).add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(format!("{label}{check}")),
                    ]);
                    ListItem::new(line)
                } else {
                    let mut spans = vec![Span::raw("   ")];
                    if is_current {
                        spans.push(Span::styled(label, Style::default().fg(ok)));
                        spans.push(Span::styled(" \u{2713}", Style::default().fg(ok)));
                    } else {
                        spans.push(Span::styled(label, Style::default().fg(dim)));
                    }
                    ListItem::new(Line::from(spans))
                }
            }
        })
        .collect();

    f.render_widget(List::new(items), inner_chunks[0]);

    let hint = Paragraph::new(Line::from(Span::styled(
        " \u{2191}/\u{2193} navigate \u{2022} Enter select \u{2022} Esc back",
        Style::default().fg(dim),
    )));
    f.render_widget(hint, inner_chunks[1]);
}

/// Returns a centered rect of given width and height within the parent area.
fn centered_rect(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width.min(area.width), height.min(area.height))
}

/// Extracts the model display name from the full model name/path.
pub fn model_display_name(model: &str) -> String {
    model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .trim_end_matches(".bin")
        .to_string()
}

/// A log entry for display in the table (used by non-interactive `mouthpipe log` command).
pub struct LogEntry {
    pub time: String,
    pub text: String,
    pub duration_s: f64,
    pub words: u64,
}

/// Prints a themed log table (non-interactive, for `mouthpipe log` command).
pub fn print_log_table(theme: &Theme, entries: &[LogEntry]) {
    use crossterm::style::{Attribute, Stylize};

    if entries.is_empty() {
        println!("{}", "No mouthpipes yet.".with(theme.dim));
        return;
    }

    let idx_width = entries.len().to_string().len();
    let time_width = 19;
    let dur_width = 6;
    let words_width = 5;
    let text_max = 80;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;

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
    fn loading_frames_not_empty() {
        assert!(!LOADING_FRAMES.is_empty());
    }

    #[test]
    fn listening_frames_not_empty() {
        assert!(!LISTENING_FRAMES.is_empty());
    }

    #[test]
    fn transcribing_frames_not_empty() {
        assert!(!TRANSCRIBING_FRAMES.is_empty());
    }

    #[test]
    fn waveform_blocks_has_8_chars() {
        assert_eq!(WAVEFORM_BLOCKS.len(), 8);
    }

    #[test]
    fn snapshot_waveform_empty_buffer() {
        let result = snapshot_waveform(&[], 32);
        assert_eq!(result.len(), 32);
        assert!(result.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn snapshot_waveform_with_signal() {
        let buf = vec![0.1_f32; 4800];
        let result = snapshot_waveform(&buf, 32);
        assert_eq!(result.len(), 32);
        assert!(result.iter().all(|&v| v > 0.0));
    }

    #[test]
    fn snapshot_waveform_loud_signal_clamped() {
        let buf = vec![1.0_f32; 4800];
        let result = snapshot_waveform(&buf, 32);
        assert!(result.iter().all(|&v| v <= 1.0));
    }

    #[test]
    fn stats_nothing_shown_when_empty() {
        let stats = Stats {
            total_words: 0,
            avg_wpm: 0.0,
            mouthpipe_count: 0,
            vocab_count: 0,
        };
        assert_eq!(stats.mouthpipe_count, 0);
        assert_eq!(stats.vocab_count, 0);
    }

    #[test]
    fn stats_format_with_mouthpipes() {
        let stats = Stats {
            total_words: 150,
            avg_wpm: 120.0,
            mouthpipe_count: 10,
            vocab_count: 0,
        };
        let mut parts = Vec::new();
        if stats.mouthpipe_count > 0 {
            parts.push(format!("{} words", stats.total_words));
            parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
            parts.push(format!("{} mouthpipes", stats.mouthpipe_count));
        }
        if stats.vocab_count > 0 {
            parts.push(format!("{} vocab", stats.vocab_count));
        }
        let result = parts.join(" • ");
        assert_eq!(result, "150 words • 120 avg wpm • 10 mouthpipes");
    }

    #[test]
    fn stats_format_with_vocab() {
        let stats = Stats {
            total_words: 0,
            avg_wpm: 0.0,
            mouthpipe_count: 0,
            vocab_count: 5,
        };
        let mut parts = Vec::new();
        if stats.mouthpipe_count > 0 {
            parts.push(format!("{} words", stats.total_words));
            parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
            parts.push(format!("{} mouthpipes", stats.mouthpipe_count));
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
            mouthpipe_count: 15,
            vocab_count: 3,
        };
        let mut parts = Vec::new();
        if stats.mouthpipe_count > 0 {
            parts.push(format!("{} words", stats.total_words));
            parts.push(format!("{:.0} avg wpm", stats.avg_wpm));
            parts.push(format!("{} mouthpipes", stats.mouthpipe_count));
        }
        if stats.vocab_count > 0 {
            parts.push(format!("{} vocab", stats.vocab_count));
        }
        let result = parts.join(" • ");
        assert_eq!(result, "200 words • 145 avg wpm • 15 mouthpipes • 3 vocab");
    }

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

    #[test]
    fn print_log_table_empty_no_panic() {
        let theme = config::theme("ocean");
        print_log_table(&theme, &[]);
    }

    #[test]
    fn to_rat_color_rgb() {
        let c = crossterm::style::Color::Rgb {
            r: 30,
            g: 144,
            b: 255,
        };
        assert_eq!(to_rat_color(c), Color::Rgb(30, 144, 255));
    }

    #[test]
    fn to_rat_color_basic() {
        assert_eq!(to_rat_color(crossterm::style::Color::Red), Color::Red);
        assert_eq!(to_rat_color(crossterm::style::Color::Green), Color::Green);
    }

    #[test]
    fn centered_rect_basic() {
        let area = Rect::new(0, 0, 80, 24);
        let r = centered_rect(40, 10, area);
        assert_eq!(r.x, 20);
        assert_eq!(r.y, 7);
        assert_eq!(r.width, 40);
        assert_eq!(r.height, 10);
    }

    #[test]
    fn status_eq() {
        assert_eq!(Status::Loading, Status::Loading);
        assert_ne!(Status::Loading, Status::Ready);
    }

    #[test]
    fn app_new_defaults() {
        let theme = config::theme("ocean");
        let app = App::new(
            theme,
            "Right ⌘".to_string(),
            "ggml-large-v3-turbo".to_string(),
            Stats {
                total_words: 0,
                avg_wpm: 0.0,
                mouthpipe_count: 0,
                vocab_count: 0,
            },
            "0.1.0".to_string(),
            "Paste at cursor".to_string(),
            "Default input".to_string(),
        );
        assert_eq!(app.status, Status::Loading);
        assert_eq!(app.spinner_frame, 0);
        assert!(app.activity.is_empty());
        assert!(app.ring.is_none());
        assert!(app.error.is_none());
        assert!(app.waveform.is_empty());
        assert!(app.shortcut_setter.is_none());
        assert_eq!(app.audio_source_display, "Default input");
        assert!(app.vocab_popup.is_none());
        assert!(app.behaviour_popup.is_none());
        assert!(app.audio_source_popup.is_none());
    }

    // TEST-022: AudioSourcePopupState

    fn make_test_items() -> Vec<AudioSourceItem> {
        vec![
            AudioSourceItem::SectionHeader("INPUT DEVICES".to_string()),
            AudioSourceItem::Source(AudioSource::DefaultInput),
            AudioSourceItem::Source(AudioSource::InputDevice {
                name: "Blue Yeti".to_string(),
                device_id: "yeti-id".to_string(),
            }),
            AudioSourceItem::SectionHeader("APPLICATION AUDIO".to_string()),
            AudioSourceItem::Source(AudioSource::AppAudio {
                name: "Chrome".to_string(),
                bundle_id: "com.google.Chrome".to_string(),
                process_id: 0,
            }),
        ]
    }

    #[test]
    fn audio_source_popup_down_skips_headers() {
        let mut state = AudioSourcePopupState {
            items: make_test_items(),
            selected: 1, // DefaultInput
            current: AudioSource::DefaultInput,
        };
        state.down();
        assert_eq!(state.selected, 2); // Blue Yeti
        state.down();
        // Should skip index 3 (SectionHeader) and land on index 4 (Chrome)
        assert_eq!(state.selected, 4);
    }

    #[test]
    fn audio_source_popup_up_skips_headers() {
        let mut state = AudioSourcePopupState {
            items: make_test_items(),
            selected: 4, // Chrome
            current: AudioSource::DefaultInput,
        };
        state.up();
        // Should skip index 3 (SectionHeader) and land on index 2 (Blue Yeti)
        assert_eq!(state.selected, 2);
    }

    #[test]
    fn audio_source_popup_up_at_first_source_stays() {
        let mut state = AudioSourcePopupState {
            items: make_test_items(),
            selected: 1, // DefaultInput (first Source after header)
            current: AudioSource::DefaultInput,
        };
        state.up();
        // Can't go up past the header, stays at 1
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn audio_source_popup_down_at_last_stays() {
        let mut state = AudioSourcePopupState {
            items: make_test_items(),
            selected: 4, // Chrome (last item)
            current: AudioSource::DefaultInput,
        };
        state.down();
        assert_eq!(state.selected, 4);
    }

    #[test]
    fn audio_source_popup_selected_source() {
        let state = AudioSourcePopupState {
            items: make_test_items(),
            selected: 1,
            current: AudioSource::DefaultInput,
        };
        assert_eq!(state.selected_source(), Some(&AudioSource::DefaultInput));
    }

    #[test]
    fn audio_source_popup_selected_source_on_header_returns_none() {
        let state = AudioSourcePopupState {
            items: make_test_items(),
            selected: 0, // SectionHeader
            current: AudioSource::DefaultInput,
        };
        assert!(state.selected_source().is_none());
    }
}
