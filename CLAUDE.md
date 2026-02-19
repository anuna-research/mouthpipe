# CLAUDE.md — mouthpipe (Rust)

## Project Overview

Mouthpipe is an on-device speech-to-text tool for macOS Apple Silicon. Hold right ⌘, speak, release — transcribed text is pasted at cursor. This is a Rust port of the Python version, targeting a single static binary with native performance via whisper.cpp.

See `docs/SPEC-001.md` for the full specification.

## Build & Test

```bash
cargo build              # debug build
cargo build --release    # release build (LTO + strip)
cargo test               # run all tests
cargo clippy             # lint
cargo fmt --check        # format check
```

## Architecture

- **Single binary** — all modules compiled into one executable
- **whisper-rs** — Rust bindings to whisper.cpp for transcription (Metal-accelerated)
- **cpal** — cross-platform audio capture (16kHz mono f32)
- **rdev** — global keyboard listener (right ⌘ hold-to-record)
- **crossterm** — terminal styling (ANSI colors, spinners, tables)
- **hound** — WAV file I/O (16-bit PCM)
- **clap** — CLI argument parsing (derive API)
- **serde/serde_json** — JSONL log serialization
- **dirs** — `~/.mouthpipe/` path resolution
- **chrono** — UTC timestamps for logs and filenames

## Key Conventions

- **macOS-only**: uses `pbcopy`, `pbpaste`, `osascript`, `afplay` via subprocess
- **Data dir**: `~/.mouthpipe/` — contains `mouthpipes.jsonl`, `audio/`, `vocab.txt`, `models/`
- **Model**: `~/.mouthpipe/models/ggml-large-v3-turbo.bin` (whisper.cpp GGML format)
- **Audio format**: 16kHz mono, f32 in memory, 16-bit PCM WAV on disk
- **Data compatibility**: all file formats (JSONL, WAV, vocab.txt) must be byte-compatible with the Python version
- **Two mutexes**: main lock (recording state) and model lock (whisper model). Never hold both simultaneously.
- **Sound files**: embedded via `include_bytes!`, played with `afplay`
- **Timestamps**: UTC, ISO 8601 with `+00:00` suffix (not `Z`)

## Code Style

- Use `cargo fmt` formatting (rustfmt defaults)
- Use `cargo clippy` with no warnings
- Prefer `thiserror` or plain enums for error types
- Keep modules focused — one concern per module
- Tests go in `#[cfg(test)] mod tests` within each module
