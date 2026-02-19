# mouthpipe

On-device speech-to-text for macOS Apple Silicon. Hold right Command, speak, release — transcribed text is pasted at your cursor.

Powered by [whisper.cpp](https://github.com/ggerganov/whisper.cpp) (Metal-accelerated) with zero cloud dependencies. All transcription happens locally on your Mac.

## Install

```bash
brew tap anuna/mouthpipe
brew install mouthpipe
```

Or build from source:

```bash
git clone https://codeberg.org/anuna/mouthpipe.git
cd mouthpipe
cargo build --release
cp target/release/mouthpipe /usr/local/bin/
```

## Setup

1. **Accessibility permission** — System Settings > Privacy & Security > Accessibility. Grant access to your terminal app.

2. **Microphone permission** — Granted automatically on first recording.

3. **Whisper model** — Downloaded automatically on first run (~1.5 GB). Stored at `~/.mouthpipe/models/ggml-large-v3-turbo.bin`.

## Usage

```bash
mouthpipe              # Start listening (hold right ⌘ to record)
mouthpipe add <word>   # Add word to custom vocabulary
mouthpipe rm <word>    # Remove word from vocabulary
mouthpipe vocab        # List vocabulary words
mouthpipe log          # Show transcription history
mouthpipe --version    # Show version
mouthpipe --help       # Show help
```

Hold the **right Command key** to record, release to transcribe. The transcribed text is automatically pasted at your cursor position.

## Custom Vocabulary

Add domain-specific words to improve transcription accuracy:

```bash
mouthpipe add Kubernetes
mouthpipe add PostgreSQL
mouthpipe vocab
```

Words are stored in `~/.mouthpipe/vocab.txt` (one per line) and fed to Whisper as an initial prompt.

## Data Directory

All data is stored in `~/.mouthpipe/`:

| File | Purpose |
|------|---------|
| `models/ggml-large-v3-turbo.bin` | Whisper model (GGML format) |
| `mouthpipes.jsonl` | Transcription log |
| `audio/` | Recorded WAV files |
| `vocab.txt` | Custom vocabulary |

## Requirements

- macOS on Apple Silicon (M1/M2/M3/M4)
- Accessibility permission for global hotkey
- ~1.5 GB disk space for the Whisper model

## Credits

Ported from [blurt](https://github.com/satyaborg/blurt) by [@satyaborg](https://github.com/satyaborg) — motivation was to add features and ship a portable binary.

## License

MIT
