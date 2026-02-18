---
title: "SPEC-001: Port Blurt to Rust"
version: 1.0.0
status: draft
created: 2026-02-18
author: agent:architect
plan: IMPL-001
---

# SPEC-001: Port Blurt to Rust

## Overview

Blurt is an on-device speech-to-text tool for macOS Apple Silicon. The user holds a keyboard shortcut (right ⌘), speaks, releases, and the transcribed text is pasted at the cursor. Currently implemented as a single-file Python app (`blurt.py`) using MLX Whisper, sounddevice, pynput, and Rich.

This specification covers a full port to Rust targeting:
- Single static binary (no Python/pip runtime)
- Native performance via whisper.cpp (Metal-accelerated on Apple Silicon)
- Sub-100ms startup (vs ~2s Python import overhead)
- Homebrew-installable distribution

The Rust port must be **behaviorally identical** to the Python version — same hotkey, same paste mechanism, same file formats, same CLI interface — so that existing `~/.blurt/` data (JSONL logs, audio files, vocab.txt) is fully compatible.

---

## User Profile

### User: Power Typist

```
Role: Knowledge worker (developer, writer, support agent)
Goals: Dictate text faster than typing, hands-free input for accessibility
Constraints: macOS only, Apple Silicon, needs Accessibility permission for global hotkeys
Daily workflow:
  1. Launch blurt (or have it auto-start)
  2. Hold right ⌘ while speaking
  3. Release — transcribed text appears at cursor in any app
  4. Occasionally manage vocab for domain-specific terms
  5. Review past transcriptions via blurt log
```

### Happy Path: Dictate a Sentence

```
Preconditions: blurt running, Accessibility permission granted, mic available
Steps:
  1. User holds right ⌘ → blurt plays "on" sound, shows "Listening..." spinner
  2. User speaks "Hello world" → audio captured at 16kHz mono
  3. User releases right ⌘ → blurt plays "off" sound, shows "Transcribing..." spinner
  4. Whisper transcribes audio → "Hello world"
  5. Hallucination check passes (valid speech)
  6. Clipboard saved → text copied → ⌘V simulated → clipboard restored
  7. "Hello world" appears at cursor position
  8. Console shows: ✓ "Hello world" 342ms
  9. Entry logged to ~/.blurt/blurts.jsonl
Postconditions: Text inserted, clipboard unchanged, log updated
Failure modes: No mic (error message), silence (no paste), hallucination (filtered)
```

---

## Functional Requirements

### REQ-001: Configuration Constants

The system SHALL define the following compile-time constants matching the Python version:

| Constant | Value | Notes |
|----------|-------|-------|
| `MODEL` | `ggml-large-v3-turbo` | whisper.cpp GGML format (equivalent to `mlx-community/whisper-large-v3-turbo`) |
| `SAMPLE_RATE` | `16000` | Hz |
| `CHANNELS` | `1` | Mono |
| `BLURT_DIR` | `~/.blurt` | Via `dirs::home_dir()` |
| `JSONL_PATH` | `~/.blurt/blurts.jsonl` | |
| `AUDIO_DIR` | `~/.blurt/audio/` | |
| `VOCAB_PATH` | `~/.blurt/vocab.txt` | |
| `SOUNDS_DIR` | Bundled in binary | Via `include_bytes!` or alongside binary |

Trace: TEST-001

### REQ-002: Directory Management

The system SHALL create `~/.blurt/` and `~/.blurt/audio/` on startup if they do not exist, equivalent to Python's `ensure_dirs()`.

Trace: TEST-002

### REQ-003: Theme System

The system SHALL support two color themes ("ocean" and "vapor") with named color roles: accent, rec, ok, dim, border. Default theme is "ocean". Colors map to ANSI 256 or truecolor terminal codes matching the Python Rich equivalents:

| Role | Ocean | Vapor |
|------|-------|-------|
| accent | dodger_blue2 | medium_purple1 |
| rec | orange1 | hot_pink |
| ok | spring_green3 | orchid1 |
| dim | grey58 | grey50 |
| border | dodger_blue2 | medium_purple1 |

Trace: TEST-003

### REQ-004: Audio Capture — Start Recording

The system SHALL open the default audio input device via cpal, configure an input stream at 16kHz, mono, f32 format, and begin accumulating samples into a thread-safe buffer (`Arc<Mutex<Vec<f32>>>`) when `start_recording()` is called. A mutex-protected `recording` flag SHALL prevent duplicate starts. The "on" sound SHALL play asynchronously when recording begins.

Trace: TEST-004, CON-001

### REQ-005: Audio Capture — Stop Recording

The system SHALL stop the audio stream, set the recording flag to false, and play the "off" sound when `stop_recording()` is called. The accumulated audio buffer SHALL be moved out for processing. If no audio was captured, no further processing occurs.

Trace: TEST-005, CON-001

### REQ-006: WAV File Writing

The system SHALL save recorded audio as 16-bit PCM WAV files at 16kHz mono using the hound crate. Float32 samples SHALL be converted to i16 by multiplying by 32767. Files SHALL be saved to `~/.blurt/audio/YYYYMMDD_HHMMSS.wav` using UTC timestamps.

Trace: TEST-006

### REQ-007: Whisper Model Loading

The system SHALL lazy-load the whisper.cpp model on first use, protected by a mutex. On startup, a background thread SHALL pre-warm the model (matching Python's `threading.Thread(target=load_model, daemon=True).start()`). If the model is not cached locally, it SHALL be downloaded with progress indication. The model cache location SHALL be `~/.blurt/models/`.

Trace: TEST-007, ADR-001

### REQ-008: Transcription

The system SHALL transcribe f32 audio data using whisper-rs with the following parameters:

| Parameter | Value | Python equivalent |
|-----------|-------|-------------------|
| language | "en" | `language="en"` |
| no_context | true | `condition_on_previous_text=False` |
| temperature | 0.0 | `temperature=0.0` |
| no_timestamps | true | `without_timestamps=True` |
| initial_prompt | vocab words (comma-separated) | `initial_prompt=_vocab_prompt()` |

The result SHALL include the transcribed text and per-segment metadata: `no_speech_prob`, `avg_logprob`, `compression_ratio`.

Trace: TEST-008, CON-002

### REQ-009: Hallucination Detection

The system SHALL filter transcription results using the following rules, matching Python's `_is_hallucination()` plus pre-transcription checks:

1. **Minimum duration**: Skip if audio duration < 0.5 seconds
2. **Silence (RMS)**: Skip if RMS energy < 0.003
3. **All silence segments**: Hallucination if all segments have `no_speech_prob > 0.6`
4. **Repetitive hallucination**: Hallucination if any segment has `avg_logprob < -1.0` AND `compression_ratio > 2.4`

Trace: TEST-009

### REQ-010: Global Keyboard Listener

The system SHALL listen for global keyboard events using rdev. The default shortcut is right ⌘ (held). Key events SHALL be normalized (left/right modifier variants mapped to generic forms) matching Python's `_KEY_NORMALIZE` map. When the shortcut key set is fully held, recording starts in a new thread. When any shortcut key is released, recording stops in a new thread.

Trace: TEST-010, ADR-002

### REQ-011: Accessibility Permission

The system SHALL require macOS Accessibility permission for global keyboard monitoring. If permission is not granted, the system SHALL display a clear error message explaining how to enable it in System Settings > Privacy & Security > Accessibility.

Trace: TEST-011

### REQ-012: Clipboard Paste

The system SHALL paste transcribed text at the cursor by:
1. Saving current clipboard contents via `pbpaste`
2. Copying transcribed text via `pbcopy`
3. Waiting 150ms
4. Simulating ⌘V via `osascript -e 'tell application "System Events" to keystroke "v" using command down'`
5. Waiting 100ms
6. Restoring original clipboard via `pbcopy`

This matches Python's `paste_transcription()` exactly.

Trace: TEST-012

### REQ-013: Sound Playback

The system SHALL play `on.mp3` when recording starts and `off.mp3` when recording stops, using `afplay` as a non-blocking subprocess (spawn without waiting). Playback failure SHALL be silent (no error to user).

Trace: TEST-013

### REQ-014: CLI Interface

The system SHALL provide the following CLI commands via clap:

| Command | Description |
|---------|-------------|
| `blurt` (no args) | Start listening mode |
| `blurt add <phrase>` | Add word/phrase to vocab |
| `blurt rm <phrase>` | Remove word/phrase from vocab |
| `blurt vocab` | List vocab words |
| `blurt log [-n N]` | Show recent transcriptions (default 20) |
| `blurt help` | Show help |
| `blurt --version` | Show version |

Unknown commands SHALL print an error message and help text, then exit with code 1.

Trace: TEST-014

### REQ-015: Terminal UI

The system SHALL render terminal output matching the Python Rich-based UI:

- ASCII art logo ("░█▀▄░█░░░█░█░█▀▄░▀█▀" pattern) with version
- Info grid: shortcut, model name, log path, audio path, vocab path
- Stats line: total words, avg WPM, blurt count, vocab count
- Status spinners: "Loading...", "Listening...", "Transcribing..."
- Transcription confirmation: `✓ "preview..." 123ms`
- Tables for log and vocab display with themed borders and columns

Trace: TEST-015, ADR-003

### REQ-016: Vocabulary Management

The system SHALL read/write `~/.blurt/vocab.txt` (one word/phrase per line). Operations:

- `_load_vocab()`: Read file, return vec of trimmed non-empty lines
- `_save_vocab(words)`: Write words joined by newlines
- `_vocab_prompt()`: Join words with ", " for whisper initial_prompt
- `add_vocab(phrase)`: Append if not already present, print confirmation
- `rm_vocab(phrase)`: Remove if present, print confirmation
- `show_vocab()`: Display as themed table with index numbers

File format SHALL be byte-compatible with the Python version.

Trace: TEST-016

### REQ-017: Main Loop Orchestration

The system SHALL implement the main event loop matching Python's `main()`:

1. Parse CLI arguments, dispatch subcommands
2. Verify macOS platform
3. Create directories (`ensure_dirs`)
4. Load stats from JSONL log
5. Display banner, info grid, stats
6. Spawn background model pre-warm thread
7. Start global keyboard listener (blocks main thread)
8. On Ctrl+C: print "bye", exit cleanly

Recording flow (triggered by keyboard events):
1. `start_recording()` → open stream, accumulate audio
2. `stop_recording()` → close stream, check duration/RMS/silence
3. Save WAV file
4. Transcribe via whisper
5. Check hallucination
6. Paste text at cursor
7. Log entry to JSONL
8. Print confirmation with latency

All mutable state protected by `Mutex`.

Trace: TEST-017

### REQ-018: JSONL Logging

The system SHALL append one JSON object per line to `~/.blurt/blurts.jsonl` with fields:

```json
{
  "ts": "2026-02-18T12:34:56.789012+00:00",
  "text": "transcribed text",
  "audio": "/Users/x/.blurt/audio/20260218_123456.wav",
  "duration_s": 3.45,
  "words": 5
}
```

`load_stats()` SHALL compute total words, average WPM, and blurt count by reading the full file. `show_log(n)` SHALL display the last N entries as a themed table.

JSON schema SHALL be identical to the Python version for cross-compatibility.

Trace: TEST-018

---

## Non-Functional Requirements

### NFR-001: Startup Latency

Startup time (to "Ready" state with model loaded) SHALL be ≤ 3 seconds on Apple M1 with a cached model, measured from process launch to model pre-warm completion.

Trace: TEST-NFR-001, OBS-001

### NFR-002: Transcription Latency

Transcription of a 5-second audio clip SHALL complete in ≤ 1000ms on Apple M1, excluding model load time.

Trace: TEST-NFR-002, OBS-002

### NFR-003: Binary Size

Release binary (with LTO and strip) SHALL be ≤ 20MB, excluding the whisper model file.

Trace: TEST-NFR-003

### NFR-004: Memory Usage

Resident memory during idle listening SHALL be ≤ 200MB (excluding model weights). Peak memory during transcription SHALL be ≤ 1GB.

Trace: TEST-NFR-004, OBS-003

### NFR-005: Data Compatibility

All file formats (JSONL, WAV, vocab.txt) SHALL be byte-level compatible with the Python version. A user SHALL be able to switch between Python and Rust versions using the same `~/.blurt/` directory without data loss.

Trace: TEST-NFR-005

---

## Architecture Decision Records

### ADR-001: whisper-rs (whisper.cpp) over candle-whisper

**Context:** The Python version uses MLX Whisper (Apple's ML framework). Rust has two main options for Whisper inference: whisper-rs (bindings to whisper.cpp C library) and candle-whisper (pure Rust, Hugging Face candle framework).

**Decision:** Use whisper-rs.

**Rationale:**
- whisper.cpp has 3+ years of maturity, extensive optimization for Apple Silicon via Accelerate and Metal
- whisper-rs provides safe Rust bindings with active maintenance
- candle-whisper is newer, less optimized for Apple Silicon specifically
- whisper.cpp GGML model format is well-established with broad community support
- Performance benchmarks show whisper.cpp is competitive with or faster than MLX Whisper on Apple Silicon

**Trade-offs:**
- Requires C/C++ compilation (whisper.cpp) in build step
- Model format differs from Python version (GGML vs MLX), requiring separate model download
- Less "pure Rust" than candle approach

**Consequences:** Model cache moves to `~/.blurt/models/` with GGML format files. First-run experience includes model download (~1.5GB GGML file).

### ADR-002: rdev over cocoa-rs for Global Hotkeys

**Context:** Blurt needs to listen for keyboard events globally (even when not focused). Options: rdev (cross-platform input event library), cocoa-rs (direct macOS Cocoa bindings), or CGEvent tap via core-foundation.

**Decision:** Use rdev.

**Rationale:**
- Simple callback-based API matching Python's pynput pattern closely
- Handles Accessibility permission checks
- Active maintenance, good macOS support
- Cross-platform potential if Linux/Windows port is ever desired

**Trade-offs:**
- Slightly higher abstraction than raw CGEvent taps
- May have edge cases with certain keyboard layouts

### ADR-003: crossterm over ratatui for Terminal Output

**Context:** Python uses Rich for styled console output. Rust options: ratatui (full TUI framework), crossterm (terminal manipulation library), or termcolor (basic coloring).

**Decision:** Use crossterm directly (without ratatui).

**Rationale:**
- Blurt's UI is linear console output (print lines, spinners, tables), not a full-screen TUI application
- crossterm provides ANSI styling, cursor control, and terminal size — sufficient for all Blurt UI needs
- ratatui adds unnecessary complexity for non-interactive output
- Smaller dependency footprint

**Trade-offs:**
- Table rendering must be implemented manually (or use a lightweight table crate like `comfy-table`)
- No built-in spinner widget (simple implementation with crossterm + thread)

### ADR-004: Single Binary Distribution via Homebrew Tap

**Context:** Python version installs via pip (`pip install blurt`). Rust version can distribute as a static binary.

**Decision:** Distribute via Homebrew tap with pre-built ARM64 binary.

**Rationale:**
- Zero runtime dependencies (no Python, no pip, no venv)
- Single `brew install` command
- GitHub Actions builds release binaries on tag push
- Binary includes embedded sound files via `include_bytes!`

**Trade-offs:**
- No PyPI presence (separate package identity)
- Users must have Homebrew (standard on macOS for developers)
- Model still downloaded separately on first run

---

## Contract Specifications

### CON-001: Audio Recording Interface

```rust
pub trait AudioRecorder {
    fn start_recording(&self) -> Result<(), AudioError>;
    fn stop_recording(&self) -> Result<Option<Vec<f32>>, AudioError>;
    fn is_recording(&self) -> bool;
}
```

Pre-conditions: Audio device available, Accessibility permission granted (for keyboard trigger)
Post-conditions: start returns Ok and sets recording flag; stop returns audio buffer or None if empty
Error model: `AudioError` enum — DeviceNotFound, StreamError, AlreadyRecording

Implements: REQ-004, REQ-005
Verified by: TEST-004, TEST-005

### CON-002: Transcription Interface

```rust
pub struct TranscribeResult {
    pub text: String,
    pub segments: Vec<Segment>,
}

pub struct Segment {
    pub no_speech_prob: f32,
    pub avg_logprob: f32,
    pub compression_ratio: f32,
}

pub trait Transcriber {
    fn load_model(&self) -> Result<(), TranscribeError>;
    fn transcribe(&self, audio: &[f32], vocab_prompt: Option<&str>) -> Result<TranscribeResult, TranscribeError>;
    fn is_loaded(&self) -> bool;
}
```

Pre-conditions: Model loaded (or will lazy-load); audio is 16kHz mono f32
Post-conditions: Returns text and segment metadata for hallucination checking
Error model: `TranscribeError` — ModelNotFound, DownloadFailed, InferenceFailed

Implements: REQ-007, REQ-008
Verified by: TEST-007, TEST-008

---

## Test Specifications

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-001 | REQ-001 | Config constants match expected values |
| TEST-002 | REQ-002 | ensure_dirs creates directories in temp dir |
| TEST-003 | REQ-003 | Theme colors resolve correctly for both themes |
| TEST-004 | REQ-004 | start_recording sets flag, prevents double-start |
| TEST-005 | REQ-005 | stop_recording clears flag, returns buffer |
| TEST-006 | REQ-006 | WAV round-trip: write f32 audio, read back, compare |
| TEST-007 | REQ-007 | Model loads without panic (may be integration-only) |
| TEST-008 | REQ-008 | Transcription returns expected structure |
| TEST-009 | REQ-009 | Hallucination detection: empty segs, silence, repetitive, valid |
| TEST-010 | REQ-010 | Key normalization maps left/right to generic |
| TEST-011 | REQ-011 | Accessibility check provides useful error |
| TEST-012 | REQ-012 | Clipboard save/restore round-trip |
| TEST-013 | REQ-013 | Sound playback spawns without blocking |
| TEST-014 | REQ-014 | CLI parsing: all subcommands, unknown commands, --version |
| TEST-015 | REQ-015 | UI output contains expected strings and ANSI codes |
| TEST-016 | REQ-016 | Vocab load/save/add/rm/prompt with temp files |
| TEST-017 | REQ-017 | Main loop state machine (mock components) |
| TEST-018 | REQ-018 | JSONL write/read/stats with temp files |
| TEST-NFR-001 | NFR-001 | Startup benchmark ≤ 3s (CI, cached model) |
| TEST-NFR-002 | NFR-002 | Transcription benchmark ≤ 1s for 5s clip |
| TEST-NFR-003 | NFR-003 | Binary size ≤ 20MB |
| TEST-NFR-005 | NFR-005 | Python-generated JSONL/vocab parseable by Rust and vice versa |

---

## Observability

| Signal ID | Type | Description |
|-----------|------|-------------|
| OBS-001 | Metric | Startup time (process launch to model ready) |
| OBS-002 | Metric | Transcription latency per blurt |
| OBS-003 | Metric | Peak RSS memory during transcription |
| OBS-004 | Log | Each transcription logged to JSONL with duration and word count |

---

## Traceability Matrix

```
REQ-001 → TEST-001
REQ-002 → TEST-002
REQ-003 → TEST-003
REQ-004 → TEST-004 → CON-001
REQ-005 → TEST-005 → CON-001
REQ-006 → TEST-006
REQ-007 → TEST-007 → CON-002 → ADR-001
REQ-008 → TEST-008 → CON-002
REQ-009 → TEST-009
REQ-010 → TEST-010 → ADR-002
REQ-011 → TEST-011
REQ-012 → TEST-012
REQ-013 → TEST-013
REQ-014 → TEST-014
REQ-015 → TEST-015 → ADR-003
REQ-016 → TEST-016
REQ-017 → TEST-017
REQ-018 → TEST-018 → OBS-004
NFR-001 → TEST-NFR-001 → OBS-001
NFR-002 → TEST-NFR-002 → OBS-002
NFR-003 → TEST-NFR-003
NFR-005 → TEST-NFR-005
```
