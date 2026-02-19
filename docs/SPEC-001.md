---
title: "SPEC-001: Port Mouthpipe to Rust"
version: 1.1.0
status: draft
created: 2026-02-18
updated: 2026-02-18
author: agent:architect
plan: IMPL-001
---

# SPEC-001: Port Mouthpipe to Rust

## Overview

Mouthpipe is an on-device speech-to-text tool for macOS Apple Silicon. The user holds a keyboard shortcut (right ⌘), speaks, releases, and the transcribed text is pasted at the cursor. Currently implemented as a single-file Python app (`mouthpipe/__init__.py`, 557 lines) using MLX Whisper, sounddevice, pynput, and Rich.

This specification covers a full port to Rust targeting:
- Single static binary (no Python/pip runtime)
- Native performance via whisper.cpp (Metal-accelerated on Apple Silicon)
- Sub-100ms startup (vs ~2s Python import overhead)
- Homebrew-installable distribution

The Rust port must be **behaviorally identical** to the Python version — same hotkey, same paste mechanism, same file formats, same CLI interface — so that existing `~/.mouthpipe/` data (JSONL logs, audio files, vocab.txt) is fully compatible.

---

## User Profile

### User: Power Typist

```
Role: Knowledge worker (developer, writer, support agent)
Goals: Dictate text faster than typing, hands-free input for accessibility
Constraints: macOS only, Apple Silicon, needs Accessibility permission for global hotkeys
Daily workflow:
  1. Launch mouthpipe (or have it auto-start)
  2. Hold right ⌘ while speaking
  3. Release — transcribed text appears at cursor in any app
  4. Occasionally manage vocab for domain-specific terms
  5. Review past transcriptions via mouthpipe log
```

### Happy Path: Dictate a Sentence

```
Preconditions: mouthpipe running, Accessibility permission granted, mic available
Steps:
  1. User holds right ⌘ → mouthpipe plays "on" sound, shows "Listening..." spinner
  2. User speaks "Hello world" → audio captured at 16kHz mono
  3. User releases right ⌘ → mouthpipe plays "off" sound, shows "Transcribing..." spinner
  4. Whisper transcribes audio → "Hello world"
  5. Hallucination check passes (valid speech)
  6. Clipboard saved → text copied → ⌘V simulated → clipboard restored
  7. "Hello world" appears at cursor position
  8. Console shows: ✓ "Hello world" 342ms
  9. Entry logged to ~/.mouthpipe/mouthpipes.jsonl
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
| `MOUTHPIPE_DIR` | `~/.mouthpipe` | Via `dirs::home_dir()` |
| `JSONL_PATH` | `~/.mouthpipe/mouthpipes.jsonl` | |
| `AUDIO_DIR` | `~/.mouthpipe/audio/` | |
| `VOCAB_PATH` | `~/.mouthpipe/vocab.txt` | |
| `SOUNDS_DIR` | Bundled in binary | Via `include_bytes!` (Python uses filesystem-relative `Path(__file__).parent / "sounds"`) |

Trace: TEST-001

### REQ-002: Directory Management

The system SHALL create `~/.mouthpipe/` and `~/.mouthpipe/audio/` on startup if they do not exist, equivalent to Python's `ensure_dirs()`. Both directories SHALL be created with default permissions via `mkdir -p` equivalent (Rust: `std::fs::create_dir_all`).

Trace: TEST-002

### REQ-003: Theme System

The system SHALL support two color themes ("ocean" and "vapor") with named color roles: accent, rec, ok, dim, border. Default theme is "ocean". The `_apply_theme(name)` function SHALL update global color variables. Colors map to ANSI 256 or truecolor terminal codes matching the Python Rich equivalents:

| Role | Ocean | Vapor |
|------|-------|-------|
| accent | dodger_blue2 | medium_purple1 |
| rec | orange1 | hot_pink |
| ok | spring_green3 | orchid1 |
| dim | grey58 | grey50 |
| border | dodger_blue2 | medium_purple1 |

Trace: TEST-003

### REQ-004: Audio Capture — Start Recording

The system SHALL open the default audio input device via cpal, configure an input stream at 16kHz, mono, f32 format, and begin accumulating samples into a thread-safe buffer (`Arc<Mutex<Vec<f32>>>`) when `start_recording()` is called. A mutex-protected `recording` flag SHALL prevent duplicate starts — if already recording, `start_recording()` returns immediately.

When recording begins:
1. Set `recording = true`
2. Clear the audio buffer
3. Open and start the audio input stream
4. Play the "on" sound asynchronously (REQ-013)
5. Start a "Listening..." spinner in `rec` color

The audio callback SHALL accumulate incoming samples into the buffer. If the audio stream reports a status warning, it SHALL be printed to the console in yellow styling (format: `"Audio: {status}"`).

Trace: TEST-004, CON-001

### REQ-005: Audio Capture — Stop Recording

The system SHALL stop recording when `stop_recording()` is called. The function acquires the main lock and performs state changes in this order:

1. Check `recording` flag — if false, return immediately
2. Set `recording = false`
3. Play the "off" sound asynchronously (REQ-013)
4. Stop and remove the "Listening..." spinner
5. Stop, close, and release the audio input stream
6. Release the main lock

After releasing the main lock, the function continues with audio processing (outside the lock for responsiveness):

7. If audio buffer is empty, return (no further processing)
8. Concatenate and flatten the audio buffer into a single `Vec<f32>`
9. Compute `duration_s = round(len / SAMPLE_RATE, 2)` (2 decimal places)
10. If `duration_s < 0.5`, return (minimum duration check)
11. Compute RMS energy: `sqrt(mean(samples²))`; if RMS < 0.003, return (silence check)
12. Start a monotonic timer (`t0`)
13. Generate UTC timestamp, save WAV file (REQ-006)
14. Show "Transcribing..." spinner in `accent` color
15. Call `load_model()` as a lazy-load fallback (REQ-007)
16. Transcribe audio with model_lock held (REQ-008)
17. Compute `latency_ms = round((now - t0) * 1000)` (includes WAV save time)
18. Strip whitespace from transcribed text
19. If text is empty OR hallucination detected (REQ-009), return
20. Count words via whitespace split (`text.split_whitespace().count()`)
21. Increment global `total_words` counter
22. Paste text at cursor (REQ-012)
23. Append JSONL log entry (REQ-018)
24. Print confirmation: `✓ "{preview}" {latency_ms}ms` where preview is first 60 chars with `"..."` suffix if truncated

Trace: TEST-005, CON-001

### REQ-006: WAV File Writing

The system SHALL save recorded audio as 16-bit PCM WAV files at 16kHz mono using the hound crate. Float32 samples SHALL be converted to i16 by multiplying by 32767 and casting (`(sample * 32767.0) as i16`). Files SHALL be saved to `~/.mouthpipe/audio/YYYYMMDD_HHMMSS.wav` using UTC timestamps (matching Python's `ts.strftime('%Y%m%d_%H%M%S')`).

Trace: TEST-006

### REQ-007: Whisper Model Loading

The system SHALL lazy-load the whisper.cpp model on first use, protected by a model mutex (`model_lock`). The `load_model()` function SHALL:

**If model is already loaded:** Return immediately.

**If model is cached locally** (file exists at `~/.mouthpipe/models/ggml-large-v3-turbo.bin`):
1. Show a "Loading..." spinner
2. Load the model from disk
3. Perform a dummy transcription warmup (1 second of silence — 16000 zero-valued f32 samples, language="en" only)
4. Print "Ready." in `ok` color

**If model is NOT cached:**
1. Print "Downloading model (~1.5 GB, first run only)..." in `accent` color
2. Download the GGML model file to `~/.mouthpipe/models/`
3. Load the model
4. Perform a dummy transcription warmup (same as cached path)
5. Print "Ready." in `ok` color

On startup, a background thread SHALL pre-warm the model (matching Python's `threading.Thread(target=load_model, daemon=True).start()`). Additionally, `stop_recording()` calls `load_model()` inline as a lazy-load fallback — if the background thread hasn't finished, the first transcription will block until the model is ready.

Trace: TEST-007, ADR-001

### REQ-008: Transcription

The system SHALL transcribe f32 audio data using whisper-rs with the following parameters:

| Parameter | Value | Python equivalent |
|-----------|-------|-------------------|
| language | "en" | `language="en"` |
| no_context | true | `condition_on_previous_text=False` |
| temperature | 0.0 | `temperature=0.0` |
| no_timestamps | true | `without_timestamps=True` |
| initial_prompt | vocab words (comma-separated) or omitted | `initial_prompt=_vocab_prompt()` |

The `initial_prompt` parameter SHALL be **omitted entirely** (not set to empty string) when `_vocab_prompt()` returns `None` (no vocab words). This matches the Python behavior where the kwarg is conditionally included:

```python
prompt = _vocab_prompt()
if prompt:
    transcribe_kwargs["initial_prompt"] = prompt
```

The transcription call SHALL be protected by the `model_lock` mutex. This lock is separate from the main recording lock and is held only during the `transcribe()` call itself.

The result SHALL include the transcribed text and per-segment metadata: `no_speech_prob`, `avg_logprob`, `compression_ratio`.

Trace: TEST-008, CON-002

### REQ-009: Hallucination Detection

The system SHALL filter transcription results using the following rules, matching Python's `_is_hallucination()` plus pre-transcription checks in `stop_recording()`:

**Pre-transcription checks** (in `stop_recording()`, before transcription):
1. **Minimum duration**: Skip if audio duration < 0.5 seconds
2. **Silence (RMS)**: Skip if RMS energy < 0.003

**Post-transcription checks** (`_is_hallucination(segments)`):
1. **Empty segments**: Return `false` (NOT a hallucination) — this explicit check prevents Python's `all()` on an empty iterator returning `True`
2. **All silence segments**: Return `true` if ALL segments have `no_speech_prob > 0.6`
3. **Repetitive hallucination**: Return `true` if ANY segment has `avg_logprob < -1.0` AND `compression_ratio > 2.4`
4. **Otherwise**: Return `false`

**Post-transcription guard** (in `stop_recording()`):
- If text is empty after stripping whitespace, OR `_is_hallucination()` returns true → skip paste and logging (return early)

Trace: TEST-009

### REQ-010: Global Keyboard Listener

The system SHALL listen for global keyboard events using rdev. The default shortcut is right ⌘ (held), represented as a set containing a single key.

**Key normalization:** Key events SHALL be normalized using a lookup map that maps left/right modifier variants to generic forms, **except** `cmd_r` which is intentionally NOT normalized. This asymmetry is the core mechanism that makes the right ⌘ shortcut work — `cmd_r` stays as `cmd_r` to match the shortcut set, while `cmd_l` normalizes to generic `cmd`.

Normalization map (Python's `_KEY_NORMALIZE`):
| Raw Key | Normalized To |
|---------|--------------|
| `cmd_l` | `cmd` |
| `shift_l` | `shift` |
| `shift_r` | `shift` |
| `ctrl_l` | `ctrl` |
| `ctrl_r` | `ctrl` |
| `alt_l` | `alt` |
| `alt_r` | `alt` |

Keys not in the map (including `cmd_r`) pass through unchanged.

**Key display names:** For rendering shortcut names in the banner, the system SHALL use a display name map:

| Key Name | Display |
|----------|---------|
| `cmd` | ⌘ |
| `cmd_l` | Left ⌘ |
| `cmd_r` | Right ⌘ |
| `ctrl` | ⌃ |
| `ctrl_l` | Left ⌃ |
| `ctrl_r` | Right ⌃ |
| `alt` | ⌥ |
| `alt_l` | Left ⌥ |
| `alt_r` | Right ⌥ |
| `shift` | ⇧ |
| `shift_l` | Left ⇧ |
| `shift_r` | Right ⇧ |

**Press handling (`on_press`):**
1. Normalize the key
2. Add to `pressed_keys` set
3. If `SHORTCUT` is a subset of `pressed_keys` AND `recording` is false → spawn `start_recording()` in a new daemon thread

**Release handling (`on_release`):**
1. Normalize the key
2. Discard from `pressed_keys` set
3. If `recording` is true AND `SHORTCUT` is NOT a subset of `pressed_keys` → spawn `stop_recording()` in a new daemon thread

The recording state guards prevent redundant thread spawning.

Trace: TEST-010, ADR-002

### REQ-011: Accessibility Permission

The system SHALL require macOS Accessibility permission for global keyboard monitoring. If permission is not granted, the system SHALL display a clear error message explaining how to enable it in System Settings > Privacy & Security > Accessibility.

Trace: TEST-011

### REQ-012: Clipboard Paste

The system SHALL paste transcribed text at the cursor by:
1. Saving current clipboard contents as raw bytes via `pbpaste` (subprocess, capture stdout)
2. Copying transcribed text as UTF-8 bytes via `pbcopy` (subprocess, write to stdin)
3. Waiting 150ms
4. Simulating ⌘V via `osascript -e 'tell application "System Events" to keystroke "v" using command down'`
5. Waiting 100ms
6. Restoring original clipboard bytes via `pbcopy`

Clipboard contents SHALL be handled as raw bytes throughout for accurate round-trip restoration. The `pbcopy` subprocess SHALL have its stdin piped and data written via `communicate()` equivalent.

This matches Python's `paste_transcription()` exactly.

Trace: TEST-012

### REQ-013: Sound Playback

The system SHALL play `on.mp3` when recording starts and `off.mp3` when recording stops, using `afplay` as a non-blocking subprocess (spawn without waiting). The subprocess stdout and stderr SHALL be redirected to `/dev/null`. Before playing, the system SHALL check that the sound file exists; if it does not exist, skip silently. Playback failure SHALL be silent (no error to user).

In the Rust port, sound files are embedded in the binary via `include_bytes!` and written to a temporary location (or played directly) rather than loaded from a filesystem path.

Trace: TEST-013

### REQ-014: CLI Interface

The system SHALL provide the following CLI commands. Argument parsing SHALL match the Python ordering — earlier checks take priority:

| Priority | Command | Description |
|----------|---------|-------------|
| 1 | `mouthpipe --version` | Print `"mouthpipe {version}"` via plain print (no styling), exit. Checked anywhere in args. |
| 2 | `mouthpipe help` / `mouthpipe --help` / `mouthpipe -h` | Show styled help text, exit |
| 3 | `mouthpipe log [-n N]` | Show last N transcriptions (default 20) |
| 4 | `mouthpipe vocab` | List vocab words |
| 5 | `mouthpipe add <word...>` | Add word/phrase to vocab. Phrase is constructed by joining all args after "add" with spaces (e.g., `mouthpipe add MLX Whisper` → phrase `"MLX Whisper"`). Requires at least one word after "add". |
| 6 | `mouthpipe rm <word...>` | Remove word/phrase from vocab. Phrase is constructed by joining all args after "rm" with spaces. Requires at least one word after "rm". |
| 7 | Unknown command | If first arg does not start with `-`, print `"unknown command: {cmd}"` in red, show help, exit with code 1 |
| 8 | `mouthpipe` (no args) | Start listening mode |

If `add` or `rm` is given with no additional arguments, the command falls through to the unknown command handler (Python behavior due to `len(sys.argv) >= 3` guard).

**Help text format** (Python's `show_help()`):
```
  mouthpipe — on-device speech-to-text for macOS    [bold accent]

  Usage:                                          [bold]
    mouthpipe                      start listening (hold shortcut to record)
    mouthpipe add <word/phrase>     add word to vocab for better recognition
    mouthpipe rm <word/phrase>      remove word from vocab
    mouthpipe vocab                 list vocab words
    mouthpipe log [-n N]            show recent transcriptions (default 20)
    mouthpipe help                  show this help
    mouthpipe --version             show version
```

Trace: TEST-014

### REQ-015: Terminal UI

The system SHALL render terminal output matching the Python Rich-based UI:

**Banner:**
- ASCII art logo ("░█▀▄░█░░░█░█░█▀▄░▀█▀" pattern, 3 lines) in `accent` color, with `"v{version}"` in `dim` color below
- Rendered inside a Panel with border in `border` color, inner padding of 1 vertical / 3 horizontal

**Info grid** (Table.grid with 2-unit horizontal padding):
- First column: bold `accent`, right-justified (labels)
- Second column: default style (values)
- Rows:

| Label | Value |
|-------|-------|
| shortcut | Display name(s) from `_KEY_NAMES` map (e.g., "Right ⌘"), joined with "+" for multi-key |
| model | Last segment after "/" split (e.g., "whisper-large-v3-turbo" from the full model path) |
| log | Full path to JSONL file (e.g., `~/.mouthpipe/mouthpipes.jsonl` expanded) |
| audio | Full path to audio directory |
| vocab | Full path to vocab file |

**Stats line** (conditional — only shown if `hist_count > 0` or `vocab_count > 0`):
- Format: `"  stats  {parts}"` where "stats" is in `accent` color
- Parts joined with ` • ` (bullet separator):
  - If `hist_count > 0`: `"{N} words"`, `"{N:.0f} avg wpm"`, `"{N} mouthpipes"`
  - If `vocab_count > 0`: `"{N} vocab"`

**Hint line:** `"  ctrl+c quit • hold shortcut to record"` in `dim` color, printed after stats.

**Status spinners:**
- "Loading..." — shown during model load from cache
- "Listening..." — shown during recording, in `rec` color
- "Transcribing..." — shown during transcription, in `accent` color

**Transcription confirmation:**
- Format: `✓ "{preview}" {latency_ms}ms`
- `✓` in `ok` color, preview in default, latency in `dim` color with "ms" suffix
- Preview is first 60 characters of text; if text is longer than 60 chars, append `"..."` (three ASCII dots)

**Tables** (for log and vocab display):
- Log table: themed border in `border` color, columns: `#` (bold accent, right), `time` (dim), `text` (max_width=80, wraps), `dur` (dim, right), `words` (accent, right). Time format: `YYYY-MM-DD HH:MM:SS`. Duration format: `"{value}s"`. Row index is 1-based.
- Vocab table: themed border in `border` color, columns: `#` (bold accent, right), `word / phrase` (default). Row index is 1-based.

**Quit message:** On Ctrl+C, print `"bye"` in `dim` color.

Trace: TEST-015, ADR-003

### REQ-016: Vocabulary Management

The system SHALL read/write `~/.mouthpipe/vocab.txt` (one word/phrase per line). Operations:

- **`_load_vocab()`**: If file does not exist, return empty list (not an error). Otherwise, read file, strip outer whitespace, split by newlines, strip each line, filter out empty lines, return as vec.
- **`_save_vocab(words)`**: If `words` is non-empty, write words joined by `"\n"` with a **trailing newline** (e.g., `"hello\nworld\n"`). If `words` is empty, write an **empty string** (zero bytes, NOT a single `"\n"`). This distinction is required for NFR-005 byte-level compatibility.
- **`_vocab_prompt()`**: Load vocab. If empty, return `None`/`Option::None` (NOT an empty string). Otherwise, join words with `", "` and return.
- **`add_vocab(phrase)`**: Call `ensure_dirs()` first (creates `~/.mouthpipe/` if needed). Load vocab. If phrase already present, print `"Already in vocab: {phrase}"` in `dim` color and return. Otherwise, append phrase, save, print `"✓ Added: {phrase}"` (✓ in `ok` color).
- **`rm_vocab(phrase)`**: Do NOT call `ensure_dirs()`. Load vocab. If phrase not present, print `"Not in vocab: {phrase}"` in `dim` color and return. Otherwise, remove phrase, save, print `"✓ Removed: {phrase}"` (✓ in `ok` color).
- **`show_vocab()`**: Always print the vocab file path first in `dim` color. If empty, print `"No vocab words yet. Add with: mouthpipe add <word>"` in `dim` color and return. Otherwise, display themed table with 1-based index numbers (columns: `#` bold accent right-justified, `word / phrase`), then print `"{N} word(s)"` in `dim` color after the table.

File format SHALL be byte-compatible with the Python version (NFR-005).

Trace: TEST-016

### REQ-017: Main Loop Orchestration

The system SHALL implement the main event loop matching Python's `main()`:

1. Parse CLI arguments, dispatch subcommands (REQ-014 priority order)
2. Verify macOS platform — if not macOS, print `"mouthpipe requires macOS (uses pbcopy, osascript, and whisper.cpp for Apple Silicon)"` and exit with code 1
3. Create directories via `ensure_dirs()` (REQ-002)
4. Load stats from JSONL log via `load_stats()` (REQ-018)
5. Initialize global `total_words` counter from historical stats
6. Display banner: logo panel, info grid, stats line, hint line (REQ-015)
7. Spawn background model pre-warm thread (daemon) (REQ-007)
8. Start global keyboard listener (blocks main thread) (REQ-010)
9. On Ctrl+C: print "bye" in dim, exit cleanly

**Recording flow** (triggered by keyboard events, runs in daemon threads):
1. `start_recording()` → acquire lock, check flag, open stream, play sound, start spinner (REQ-004)
2. `stop_recording()` → acquire lock for state change, release lock, then: check duration/RMS/silence, save WAV, transcribe (with model_lock), check hallucination, paste text, log entry, print confirmation (REQ-005)

**Lock design:** Two separate mutexes:
- **Main lock** (`lock`): Protects recording state (recording flag, stream, spinner, audio buffer). Held only during state transitions in `start_recording()` and the first part of `stop_recording()`. Released before audio processing.
- **Model lock** (`model_lock`): Protects whisper model loading and transcription. Held during `load_model()` and during the `transcribe()` call in `stop_recording()`. Prevents concurrent model access between the background pre-warm thread and a recording thread.

Trace: TEST-017

### REQ-018: JSONL Logging

The system SHALL append one JSON object per line to `~/.mouthpipe/mouthpipes.jsonl` with fields:

```json
{
  "ts": "2026-02-18T12:34:56.789012+00:00",
  "text": "transcribed text",
  "audio": "/Users/x/.mouthpipe/audio/20260218_123456.wav",
  "duration_s": 3.45,
  "words": 5
}
```

Field specifications:
- `ts`: UTC timestamp in ISO 8601 format with `+00:00` suffix (NOT `Z`), matching Python's `datetime.now(timezone.utc).isoformat()`
- `text`: Stripped transcription text
- `audio`: **Absolute path** to the WAV file (not relative)
- `duration_s`: Audio duration rounded to 2 decimal places
- `words`: Word count via whitespace split (`text.split_whitespace().count()`)

**`load_stats()`** SHALL compute:
- `total_words`: Sum of all `words` fields
- `avg_wpm`: `total_words / (total_duration_s / 60.0)` if `total_duration_s > 0`, else `0`
- `count`: Number of valid entries

Both `load_stats()` and `show_log()` SHALL silently skip malformed JSON lines (catch parse errors, continue to next line).

**`show_log(n)`** SHALL:
1. If file does not exist, print `"No mouthpipes yet."` in `dim` color and return
2. Read all entries, take last N
3. If no valid entries, print `"No mouthpipes yet."` in `dim` color and return
4. Display themed table (see REQ-015 for column spec)
5. Time column: parse ISO timestamp, format as `YYYY-MM-DD HH:MM:SS`
6. Duration column: format as `"{value}s"`
7. Row index: 1-based

JSON schema SHALL be identical to the Python version for cross-compatibility (NFR-005).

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

All file formats (JSONL, WAV, vocab.txt) SHALL be byte-level compatible with the Python version. A user SHALL be able to switch between Python and Rust versions using the same `~/.mouthpipe/` directory without data loss. Specific compatibility requirements:

- **vocab.txt**: Empty list → zero-byte file. Non-empty list → words joined by `"\n"` with trailing `"\n"`.
- **JSONL**: Same field names, same value types, same timestamp format (`+00:00` not `Z`), same duration rounding (2 decimal places), absolute paths for audio field.
- **WAV**: 16kHz mono 16-bit PCM, f32-to-i16 conversion via `sample * 32767`.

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
- Model cache location changes: Python uses HuggingFace cache (`~/.cache/huggingface/`), Rust uses `~/.mouthpipe/models/`

**Consequences:** Model cache moves to `~/.mouthpipe/models/` with GGML format files. First-run experience includes model download (~1.5GB GGML file). Model existence check is a simple file-exists check on `~/.mouthpipe/models/ggml-large-v3-turbo.bin` (vs Python's HuggingFace cache scan via `scan_cache_dir()`).

### ADR-002: rdev over cocoa-rs for Global Hotkeys

**Context:** Mouthpipe needs to listen for keyboard events globally (even when not focused). Options: rdev (cross-platform input event library), cocoa-rs (direct macOS Cocoa bindings), or CGEvent tap via core-foundation.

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
- Mouthpipe's UI is linear console output (print lines, spinners, tables), not a full-screen TUI application
- crossterm provides ANSI styling, cursor control, and terminal size — sufficient for all Mouthpipe UI needs
- ratatui adds unnecessary complexity for non-interactive output
- Smaller dependency footprint

**Trade-offs:**
- Table rendering must be implemented manually (or use a lightweight table crate like `comfy-table`)
- No built-in spinner widget (simple implementation with crossterm + thread)

### ADR-004: Single Binary Distribution via Homebrew Tap

**Context:** Python version installs via pip (`pip install mouthpipe`). Rust version can distribute as a static binary.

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
Thread safety: Main lock held during state transitions, released before audio processing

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
Thread safety: Model lock held during both `load_model()` and `transcribe()` calls
Note: `vocab_prompt` is `Option<&str>` — when `None`, the whisper `initial_prompt` parameter is omitted entirely (not set to empty string)

Implements: REQ-007, REQ-008
Verified by: TEST-007, TEST-008

### CON-003: Keyboard Listener Interface

```rust
pub trait KeyboardListener {
    fn start(&self, on_press: Box<dyn Fn(Key) + Send>, on_release: Box<dyn Fn(Key) + Send>) -> Result<(), ListenerError>;
}

pub fn normalize_key(key: Key) -> Key;
pub fn key_display_name(key: &Key) -> String;
```

Pre-conditions: Accessibility permission granted
Post-conditions: Listener blocks current thread, callbacks fire on key events
Error model: `ListenerError` — PermissionDenied, ListenerFailed
Note: `normalize_key` maps left variants to generic but leaves `cmd_r` unchanged

Implements: REQ-010, REQ-011
Verified by: TEST-010, TEST-011

### CON-004: Vocabulary Interface

```rust
pub fn load_vocab(path: &Path) -> Vec<String>;
pub fn save_vocab(path: &Path, words: &[String]);
pub fn vocab_prompt(path: &Path) -> Option<String>;
pub fn add_vocab(phrase: &str);
pub fn rm_vocab(phrase: &str);
pub fn show_vocab();
```

Pre-conditions: Filesystem accessible
Post-conditions: File read/written with Python-compatible format
Note: `save_vocab` with empty slice writes zero bytes. `vocab_prompt` returns `None` when no words exist. `add_vocab` calls `ensure_dirs()`, `rm_vocab` does not.

Implements: REQ-016
Verified by: TEST-016

---

## Test Specifications

### Unit Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-001 | REQ-001 | Config constants match expected values (SAMPLE_RATE=16000, CHANNELS=1, paths) |
| TEST-002 | REQ-002 | `ensure_dirs` creates MOUTHPIPE_DIR and AUDIO_DIR in temp dir; idempotent on second call |
| TEST-003 | REQ-003 | Theme colors resolve correctly for both "ocean" and "vapor" themes; all 5 roles present |
| TEST-004 | REQ-004 | `start_recording` sets flag to true, prevents double-start (returns immediately if already recording) |
| TEST-005 | REQ-005 | `stop_recording` clears flag, returns buffer; no-op if not recording |
| TEST-006 | REQ-006 | WAV round-trip: write f32 audio, read back, compare; verify 16kHz/mono/16-bit header |
| TEST-007 | REQ-007 | Model loads without panic; dummy warmup completes (may be integration-only) |
| TEST-008 | REQ-008 | Transcription returns `TranscribeResult` with text and segments; initial_prompt omitted when None |
| TEST-009 | REQ-009 | Hallucination detection: empty segments→false, all silence→true, repetitive→true, normal→false, mixed no_speech→false |
| TEST-010 | REQ-010 | Key normalization: cmd_l→cmd, cmd_r→cmd_r (unchanged), shift_l→shift, shift_r→shift, passthrough for unmapped keys |
| TEST-011 | REQ-011 | Accessibility check provides useful error message when permission not granted |
| TEST-012 | REQ-012 | Clipboard save/restore round-trip preserves original bytes |
| TEST-013 | REQ-013 | Sound playback spawns subprocess without blocking caller; missing file skipped silently |
| TEST-014 | REQ-014 | CLI parsing: --version (print + exit), help/--help/-h, log (default n=20), log -n 5, add (multi-word join), rm (multi-word join), unknown command (exit 1), add with no args (falls through to unknown) |
| TEST-015 | REQ-015 | UI output contains expected strings: logo art, version, info labels, stats format, spinner text, confirmation format, preview truncation at 60 chars |
| TEST-016 | REQ-016 | Vocab: load missing file→empty, load with words (strips/filters), save non-empty (trailing newline), save empty (zero bytes), prompt with words (comma-join), prompt empty→None, add new, add duplicate ("Already"), rm existing, rm missing ("Not in vocab"), show empty ("No vocab words yet"), show with words (path + table + count) |
| TEST-017 | REQ-017 | Main loop state machine: startup sequence, recording state transitions (mock components) |
| TEST-018 | REQ-018 | JSONL: write entry with all fields, read back and verify schema, load_stats computes correct totals/avg_wpm/count, load_stats skips bad JSON, show_log respects -n limit, show_log handles missing/empty file ("No mouthpipes yet"), avg_wpm formula (total_words / (total_duration / 60)), zero-duration→avg_wpm=0 |

### Integration Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-INT-001 | REQ-004, REQ-005 | Recording state machine: start→stop cycle with mock audio device |
| TEST-INT-002 | REQ-005, REQ-012 | End-to-end: mock audio → transcribe → paste → log (with mocked clipboard/osascript) |
| TEST-INT-003 | REQ-016, REQ-008 | Vocab prompt fed to transcription: add words, verify initial_prompt parameter |

### Benchmark Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-NFR-001 | NFR-001 | Startup benchmark ≤ 3s on Apple M1 (CI, cached model) |
| TEST-NFR-002 | NFR-002 | Transcription benchmark ≤ 1s for 5s audio clip on Apple M1 |
| TEST-NFR-003 | NFR-003 | Binary size ≤ 20MB (release build with LTO + strip) |

### Compatibility Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-NFR-005-A | NFR-005 | Python-generated JSONL parseable by Rust: read Python JSONL fixture, verify all fields parse correctly |
| TEST-NFR-005-B | NFR-005 | Rust-generated JSONL parseable by Python: write JSONL from Rust, verify Python can read (cross-validate fixture) |
| TEST-NFR-005-C | NFR-005 | vocab.txt round-trip: Python-written vocab read by Rust and vice versa, including empty file case |
| TEST-NFR-005-D | NFR-005 | WAV compatibility: Rust-written WAV readable by Python's `wave` module with correct format |

---

## Observability

| Signal ID | Type | Description |
|-----------|------|-------------|
| OBS-001 | Metric | Startup time (process launch to model ready) |
| OBS-002 | Metric | Transcription latency per mouthpipe (includes WAV save time) |
| OBS-003 | Metric | Peak RSS memory during transcription |
| OBS-004 | Log | Each transcription logged to JSONL with duration and word count |

---

## Traceability Matrix

```
REQ-001 → TEST-001
REQ-002 → TEST-002
REQ-003 → TEST-003
REQ-004 → TEST-004 → TEST-INT-001 → CON-001
REQ-005 → TEST-005 → TEST-INT-001 → TEST-INT-002 → CON-001
REQ-006 → TEST-006 → TEST-NFR-005-D
REQ-007 → TEST-007 → CON-002 → ADR-001
REQ-008 → TEST-008 → TEST-INT-003 → CON-002
REQ-009 → TEST-009
REQ-010 → TEST-010 → CON-003 → ADR-002
REQ-011 → TEST-011 → CON-003
REQ-012 → TEST-012 → TEST-INT-002
REQ-013 → TEST-013
REQ-014 → TEST-014
REQ-015 → TEST-015 → ADR-003
REQ-016 → TEST-016 → TEST-INT-003 → CON-004
REQ-017 → TEST-017
REQ-018 → TEST-018 → TEST-NFR-005-A → TEST-NFR-005-B → OBS-004
NFR-001 → TEST-NFR-001 → OBS-001
NFR-002 → TEST-NFR-002 → OBS-002
NFR-003 → TEST-NFR-003
NFR-004 → OBS-003
NFR-005 → TEST-NFR-005-A → TEST-NFR-005-B → TEST-NFR-005-C → TEST-NFR-005-D
```
