# blurt

On-device speech-to-text for macOS Apple Silicon. Hold right Command, speak, release — transcribed text is pasted at your cursor.

Powered by [whisper.cpp](https://github.com/ggerganov/whisper.cpp) (Metal-accelerated) with zero cloud dependencies. All transcription happens locally on your Mac.

## Install

```bash
brew tap anuna-02/blurt
brew install blurt
```

Or build from source:

```bash
git clone https://github.com/anuna-02/blurt.git
cd blurt
cargo build --release
cp target/release/blurt /usr/local/bin/
```

## Setup

1. **Accessibility permission** — System Settings > Privacy & Security > Accessibility. Grant access to your terminal app.

2. **Microphone permission** — Granted automatically on first recording.

3. **Whisper model** — Downloaded automatically on first run (~1.5 GB). Stored at `~/.blurt/models/ggml-large-v3-turbo.bin`.

## Usage

```bash
blurt              # Start listening (hold right ⌘ to record)
blurt add <word>   # Add word to custom vocabulary
blurt rm <word>    # Remove word from vocabulary
blurt vocab        # List vocabulary words
blurt log          # Show transcription history
blurt --version    # Show version
blurt --help       # Show help
```

Hold the **right Command key** to record, release to transcribe. The transcribed text is automatically pasted at your cursor position.

## Custom Vocabulary

Add domain-specific words to improve transcription accuracy:

```bash
blurt add Kubernetes
blurt add PostgreSQL
blurt vocab
```

Words are stored in `~/.blurt/vocab.txt` (one per line) and fed to Whisper as an initial prompt.

## Data Directory

All data is stored in `~/.blurt/`:

| File | Purpose |
|------|---------|
| `models/ggml-large-v3-turbo.bin` | Whisper model (GGML format) |
| `blurts.jsonl` | Transcription log |
| `audio/` | Recorded WAV files |
| `vocab.txt` | Custom vocabulary |

## Migrating from Python

If you were using the Python version of blurt (`pip install blurt`), migration is seamless:

1. **Install the Rust version** using the instructions above.

2. **Your data carries over automatically.** The Rust version uses the same `~/.blurt/` directory with identical file formats:
   - `blurts.jsonl` — same JSONL schema, new entries append to existing log
   - `audio/*.wav` — same 16kHz mono 16-bit PCM WAV format
   - `vocab.txt` — same one-word-per-line format
   - `models/` — same GGML model files

3. **Uninstall the Python version** (optional):
   ```bash
   pip uninstall blurt
   ```

4. **Key differences:**
   - Single static binary — no Python runtime, no pip, no virtualenv
   - Faster startup and lower memory usage
   - Same keyboard shortcut (right Command hold-to-record)
   - Same transcription quality (same Whisper model)

## Requirements

- macOS on Apple Silicon (M1/M2/M3/M4)
- Accessibility permission for global hotkey
- ~1.5 GB disk space for the Whisper model

## Credits

Rust port of [blurt v0.4.1](https://github.com/satyaborg/blurt) by [@satyaborg](https://github.com/satyaborg).

## License

MIT
