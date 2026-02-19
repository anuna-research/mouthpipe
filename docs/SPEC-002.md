---
title: "SPEC-002: Audio Source Selection via ScreenCaptureKit"
version: 1.0.0
status: draft
created: 2026-02-19
updated: 2026-02-19
author: agent:architect
plan: IMPL-003
---

# SPEC-002: Audio Source Selection via ScreenCaptureKit

## Overview

Mouthpipe currently captures audio exclusively from the default system input device (microphone) via cpal. This specification adds the ability to select between multiple audio sources:

1. **Input devices** — any microphone or audio interface enumerated by cpal (e.g., built-in mic, USB mic, audio interface)
2. **Application audio** — audio output from a specific running application (e.g., Chrome, Zoom, Safari) captured via Apple's ScreenCaptureKit framework (macOS 13+)

This enables use cases like transcribing a browser tab's audio, capturing meeting audio from a video call, or dictating from a specific input device when multiple are connected. The user selects the audio source from a TUI popup (`a` key when Ready), and the selection persists across sessions.

---

## User Profile

### User: Remote Worker

```
Role: Knowledge worker on video calls, consuming audio/video content
Goals: Transcribe meeting audio, lecture content, or browser media without external tools
Constraints: macOS 13+ (Ventura) for ScreenCaptureKit, Apple Silicon preferred
Daily workflow:
  1. Join a Zoom/Meet call or open a lecture in Chrome
  2. Launch mouthpipe, press `a` to select the application as audio source
  3. Hold shortcut to capture a segment of the call/video
  4. Release — transcribed text appears at cursor or in clipboard
  5. Switch back to microphone input when done
```

### Happy Path: Transcribe Browser Audio

```
Preconditions: mouthpipe running, macOS 13+, Chrome playing audio content
Steps:
  1. User presses `a` → audio source popup appears
  2. Popup shows: "Default Mic", "USB Microphone", then separator, then running apps with audio
  3. User selects "Google Chrome" → popup closes, status shows "audio: Google Chrome"
  4. User holds shortcut → recording starts, captures Chrome's audio output
  5. User releases → transcription of the browser audio appears
  6. User presses `a` again → selects "Default Mic" to return to microphone input
Postconditions: Transcription from application audio captured, source persisted
Failure modes: macOS < 13 (ScreenCaptureKit unavailable — input devices only), app not producing audio (silence filtered), screen recording permission denied
```

### Happy Path: Switch Microphone

```
Preconditions: mouthpipe running, multiple input devices connected (built-in + USB mic)
Steps:
  1. User presses `a` → audio source popup appears
  2. Popup shows input devices: "MacBook Pro Microphone", "Blue Yeti"
  3. User selects "Blue Yeti" → popup closes, status shows "audio: Blue Yeti"
  4. User holds shortcut → recording captures from Blue Yeti
Postconditions: Selected input device used for recording, persisted to config
Failure modes: Device disconnected between selection and recording (fall back to default)
```

---

## Functional Requirements

### REQ-019: Audio Source Types

The system SHALL support two categories of audio source:

| Category | Description | Mechanism |
|----------|-------------|-----------|
| Input device | Physical or virtual microphone / audio interface | cpal device enumeration (`host.input_devices()`) |
| Application audio | Audio output from a specific running application | ScreenCaptureKit `SCContentFilter` with `initWithDesktopIndependentWindow:` or app-level filter |

Each audio source SHALL be represented as:

```rust
pub enum AudioSource {
    /// Default system input device (current behavior).
    DefaultInput,
    /// A specific named input device.
    InputDevice { name: String, device_id: String },
    /// Audio output from a running application (macOS 13+ only).
    AppAudio { name: String, bundle_id: String, process_id: u32 },
}
```

The `DefaultInput` variant preserves the current behavior as the default when no source is configured.

Trace: TEST-019

### REQ-020: Input Device Enumeration

The system SHALL enumerate available audio input devices using cpal's `host.input_devices()` iterator. Each device SHALL be presented with its human-readable name from `device.name()`. The list SHALL always include a "Default input" entry at the top, which uses `host.default_input_device()` (current behavior).

Devices that fail to report a name SHALL be omitted from the list. The enumeration SHALL be performed each time the audio source popup is opened, so that newly connected devices appear without restart.

Trace: TEST-020

### REQ-021: Application Audio Enumeration via ScreenCaptureKit

The system SHALL enumerate running applications that can produce audio using ScreenCaptureKit's `SCShareableContent`. The enumeration SHALL:

1. Call `SCShareableContent.getExcludingDesktopWindows(_:onScreenWindowsOnly:completionHandler:)` to retrieve shareable content
2. Extract `applications` from the result
3. Filter to applications with at least one on-screen window (indicating they are actively running with UI)
4. For each application, capture: `applicationName`, `bundleIdentifier`, `processID`
5. Sort alphabetically by application name
6. Exclude the mouthpipe process itself from the list

This enumeration SHALL only be available on macOS 13.0 (Ventura) or later. On earlier macOS versions, the application audio section SHALL be omitted from the popup, and only input devices SHALL be shown.

Trace: TEST-021, ADR-005

### REQ-022: Audio Source Selection Popup

The system SHALL present an audio source selection popup when the user presses `a` while in the Ready state (no other popup open, not recording). The popup SHALL be rendered as a centered overlay consistent with the existing shortcut setter and vocab manager popups.

**Layout:**

```
┌─ audio source ──────────────────────────┐
│                                         │
│  INPUT DEVICES                          │
│  > Default input                    ✓   │
│    MacBook Pro Microphone               │
│    Blue Yeti                            │
│                                         │
│  APPLICATION AUDIO (macOS 13+)          │
│    Google Chrome                        │
│    Zoom                                 │
│    Safari                               │
│                                         │
│  ↑/↓ navigate • Enter select • Esc back │
└─────────────────────────────────────────┘
```

**Behavior:**

- `Up`/`Down` arrow keys navigate the combined list (input devices + apps), skipping section headers
- `Enter` selects the highlighted source, closes the popup, and displays a status message: `"audio source set — {name}"`
- `Esc` closes the popup without changing the selection
- The currently active source is marked with `✓`
- Section headers ("INPUT DEVICES", "APPLICATION AUDIO") are rendered in dim color and are not selectable

**State type:**

```rust
pub struct AudioSourcePopupState {
    pub items: Vec<AudioSourceItem>,
    pub selected: usize,
    pub current_source: AudioSource,
}

pub enum AudioSourceItem {
    SectionHeader(String),
    Source(AudioSource),
}
```

Navigation SHALL skip `SectionHeader` items.

Trace: TEST-022

### REQ-023: ScreenCaptureKit Audio Capture

When an `AppAudio` source is selected, the system SHALL capture audio using ScreenCaptureKit's `SCStream` API:

1. Create an `SCContentFilter` targeting the selected application by its process ID
2. Configure `SCStreamConfiguration` with:
   - `capturesAudio = true`
   - `excludesCurrentProcessAudio = true`
   - `sampleRate = 16000` (match whisper input requirement)
   - `channelCount = 1` (mono)
3. Create an `SCStream` with the filter and configuration
4. Set a stream output delegate that receives `CMSampleBuffer` audio frames
5. Extract raw PCM samples from `CMSampleBuffer` and accumulate into the shared `AudioBuffer`
6. On stop, release the `SCStream`

The audio samples from ScreenCaptureKit SHALL be fed into the same `AudioBuffer` type used by the cpal recorder, so the downstream transcription pipeline (WAV writing, whisper inference, hallucination detection) requires no changes.

Trace: TEST-023, CON-005, ADR-005

### REQ-024: Screen Recording Permission

ScreenCaptureKit requires the "Screen Recording" permission in System Settings > Privacy & Security. The system SHALL:

1. On first attempt to enumerate application audio or capture app audio, check for permission
2. If permission is not granted, ScreenCaptureKit returns an empty content list or an error
3. Display a clear message: `"Screen Recording permission required for app audio — enable in System Settings > Privacy & Security > Screen Recording"`
4. Fall back to showing only input devices in the popup if permission is denied
5. Not prompt repeatedly — check once per popup open

This is distinct from the Accessibility permission (REQ-011) which is required for global keyboard monitoring.

Trace: TEST-024

### REQ-025: Audio Source Persistence

The system SHALL persist the selected audio source to `~/.mouthpipe/audio_source.json` using the following schema:

```json
{
  "type": "default_input"
}
```

```json
{
  "type": "input_device",
  "name": "Blue Yeti",
  "device_id": "AppleUSBAudioEngine:Blue Microphones:Yeti:..."
}
```

```json
{
  "type": "app_audio",
  "name": "Google Chrome",
  "bundle_id": "com.google.Chrome"
}
```

Note: `process_id` is NOT persisted because PIDs change between launches. When loading a persisted `app_audio` source, the system SHALL match by `bundle_id` against currently running applications. If the application is not running, the system SHALL fall back to `DefaultInput` and display a dim message: `"saved app not running — using default input"`.

Similarly, if a persisted `input_device` is not found in the current device list (disconnected), fall back to `DefaultInput` with message: `"saved device not found — using default input"`.

Trace: TEST-025

### REQ-026: Audio Recorder Abstraction

The system SHALL refactor `AudioRecorder` to support both cpal input devices and ScreenCaptureKit app audio behind a unified interface. The recorder SHALL accept an `AudioSource` parameter that determines which capture backend to use:

```rust
impl AudioRecorder {
    pub fn new(source: AudioSource) -> Self;
    pub fn start(&mut self) -> Result<(), String>;
    pub fn stop(&mut self) -> Option<Vec<f32>>;
    pub fn is_recording(&self) -> bool;
    pub fn set_source(&mut self, source: AudioSource);
}
```

- `DefaultInput` and `InputDevice` use the existing cpal path, with `InputDevice` selecting a specific device by name/ID instead of `host.default_input_device()`
- `AppAudio` uses the ScreenCaptureKit path (REQ-023)
- `set_source()` allows changing the source at runtime (from the TUI popup) without restarting mouthpipe. It SHALL only take effect on the next `start()` call — it SHALL NOT interrupt an in-progress recording.

Trace: TEST-026, CON-005

### REQ-027: TUI Audio Source Display

The system SHALL display the current audio source in the TUI info line, between the behaviour display and the model name:

```
  shortcut  Right ⌘ • Paste at cursor • Default input • whisper-large-v3-turbo
```

For input devices, display the device name. For app audio, display the application name. For default input, display "Default input".

The footer hint line SHALL include `a audio` when in Ready state:

```
  ctrl+c quit • s shortcut • v vocab • b behaviour • a audio • h history • hold to record
```

Trace: TEST-027

---

## Non-Functional Requirements

### NFR-006: ScreenCaptureKit Latency

Audio capture via ScreenCaptureKit SHALL introduce ≤ 50ms additional latency compared to direct microphone capture via cpal, measured from audio production to buffer availability.

Trace: TEST-NFR-006

### NFR-007: Minimum macOS Version

ScreenCaptureKit features SHALL only be available on macOS 13.0 (Ventura) or later. The system SHALL compile and run correctly on macOS 12 (Monterey) with application audio features gracefully disabled. Input device selection SHALL work on all supported macOS versions.

Trace: TEST-NFR-007

### NFR-008: Permission UX

The system SHALL NOT repeatedly prompt or nag the user about Screen Recording permission. If denied, the system SHALL show the permission message once per popup open and continue functioning with input devices only. The system SHALL NOT crash or panic due to permission denial.

Trace: TEST-NFR-008

---

## Architecture Decision Records

### ADR-005: ScreenCaptureKit over Virtual Audio Devices

**Context:** Capturing application audio on macOS can be achieved through several approaches:

1. **ScreenCaptureKit** (macOS 13+) — Apple's first-party framework for capturing screen and audio content per-application
2. **Virtual audio devices** (BlackHole, Soundflower) — kernel extensions or audio HAL plugins that create loopback devices
3. **Core Audio tap** — low-level audio unit taps on the system mixer
4. **Aggregate devices** — combining input + loopback via Core Audio

**Decision:** Use ScreenCaptureKit.

**Rationale:**
- First-party Apple framework with guaranteed forward compatibility
- Per-application audio isolation (capture Chrome without capturing Spotify)
- No kernel extensions or third-party drivers required
- Clean Swift/ObjC API with Rust FFI via `objc2` crate or raw `objc` bindings
- Used by OBS Studio, QuickTime, and other major capture tools
- Handles audio format conversion (can request specific sample rate and channel count)

**Trade-offs:**
- Requires macOS 13+ (Ventura) — users on Monterey get input device selection only
- Requires Screen Recording permission (separate from Accessibility permission)
- Requires Objective-C FFI from Rust (via `objc2` or `objc` crate)
- More complex implementation than simple cpal device selection
- Apple may change API between major releases (mitigated by framework stability track record)

**Consequences:**
- New Rust module `src/screen_capture.rs` with Objective-C FFI bindings
- Conditional compilation via `#[cfg(target_os = "macos")]` — Linux builds exclude this entirely
- Two permission prompts for full functionality: Accessibility (keyboard) + Screen Recording (app audio)
- Feature degrades gracefully: macOS < 13 gets input devices only; permission denied gets input devices only

### ADR-006: objc2 Crate for ScreenCaptureKit FFI

**Context:** ScreenCaptureKit is an Objective-C/Swift framework. Rust needs FFI bindings to call it. Options:

1. **`objc2`** — Safe, typed Objective-C bindings with framework crates (`objc2-screen-capture-kit`)
2. **`objc`** — Raw, untyped Objective-C message sending
3. **Swift bridge** — Write a Swift helper library and link via C FFI
4. **Command-line tool** — Shell out to a helper binary

**Decision:** Use `objc2` with `objc2-screen-capture-kit` if available, otherwise raw `objc2` bindings.

**Rationale:**
- `objc2` provides safe, idiomatic Rust wrappers for Objective-C frameworks
- Type-safe message sending prevents common FFI mistakes
- Active maintenance and growing framework coverage
- No external helper binaries or Swift compilation step
- Aligns with single-binary distribution goal (ADR-004)

**Trade-offs:**
- `objc2-screen-capture-kit` may not cover all needed APIs (fallback to raw `objc2` msg_send)
- Objective-C async patterns (completion handlers) require bridging to Rust async or channels
- Adds compile-time dependency on macOS SDK frameworks

---

## Contract Specifications

### CON-005: Audio Source Capture Interface

```rust
/// Unified audio capture that supports both cpal input devices
/// and ScreenCaptureKit application audio.
pub struct AudioRecorder {
    source: AudioSource,
    recording: Arc<Mutex<bool>>,
    buffer: AudioBuffer,
    // Backend-specific state
    cpal_stream: Option<cpal::Stream>,
    sc_stream: Option<SCStreamHandle>,  // ScreenCaptureKit stream wrapper
    native_rate: u32,
    native_channels: u16,
}

impl AudioRecorder {
    /// Creates a new recorder targeting the given audio source.
    pub fn new(source: AudioSource) -> Self;

    /// Starts capturing audio from the configured source.
    /// For DefaultInput/InputDevice: opens cpal stream.
    /// For AppAudio: creates and starts SCStream.
    pub fn start(&mut self) -> Result<(), String>;

    /// Stops capturing and returns accumulated samples as 16kHz mono f32.
    pub fn stop(&mut self) -> Option<Vec<f32>>;

    /// Returns whether recording is active.
    pub fn is_recording(&self) -> bool;

    /// Changes the audio source. Takes effect on next start().
    pub fn set_source(&mut self, source: AudioSource);

    /// Returns a clone of the shared audio buffer.
    pub fn buffer_ref(&self) -> AudioBuffer;
}
```

Pre-conditions:
- For `DefaultInput`/`InputDevice`: audio device available
- For `AppAudio`: macOS 13+, Screen Recording permission granted, target app running

Post-conditions:
- `start()` returns `Ok(())` and begins accumulating samples into shared buffer
- `stop()` returns `Some(Vec<f32>)` with 16kHz mono samples, or `None` if no audio captured
- Buffer format is identical regardless of source (downstream pipeline unchanged)

Error model:
- Device not found (disconnected input device) — returns descriptive error string
- Permission denied (Screen Recording) — returns error string with guidance
- App not running (stale AppAudio selection) — returns error string, caller falls back to default

Implements: REQ-023, REQ-026
Verified by: TEST-023, TEST-026

### CON-006: Audio Source Popup Interface

```rust
/// Enumerates available audio sources for the popup.
pub fn enumerate_audio_sources() -> Vec<AudioSourceItem>;

/// Enumerates cpal input devices.
pub fn enumerate_input_devices() -> Vec<AudioSource>;

/// Enumerates running applications via ScreenCaptureKit (macOS 13+ only).
/// Returns empty vec on older macOS or permission denial.
pub fn enumerate_app_audio_sources() -> Vec<AudioSource>;

/// Persists the selected audio source to ~/.mouthpipe/audio_source.json.
pub fn save_audio_source(path: &Path, source: &AudioSource);

/// Loads the persisted audio source. Returns DefaultInput if file missing or invalid.
pub fn load_audio_source(path: &Path) -> AudioSource;
```

Pre-conditions: Filesystem accessible; for app enumeration, macOS 13+
Post-conditions: Returns current device/app list; persistence round-trips correctly
Error model: Enumeration failures return empty lists (graceful degradation); load failures return `DefaultInput`

Implements: REQ-020, REQ-021, REQ-022, REQ-025
Verified by: TEST-020, TEST-021, TEST-022, TEST-025

---

## Test Specifications

### Unit Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-019 | REQ-019 | `AudioSource` enum variants serialize and deserialize correctly. `DefaultInput` is the default. Display names render correctly for each variant. |
| TEST-020 | REQ-020 | `enumerate_input_devices()` returns at least one device (default). Device names are non-empty strings. Default device is always first in the list. |
| TEST-021 | REQ-021 | `enumerate_app_audio_sources()` returns empty vec on macOS < 13. On macOS 13+, returns list excluding mouthpipe's own PID. Entries have non-empty name and bundle_id. |
| TEST-022 | REQ-022 | `AudioSourcePopupState` navigation skips `SectionHeader` items. Up at first selectable item stays put. Down at last item stays put. Selected index always points to a `Source` variant. |
| TEST-023 | REQ-023 | ScreenCaptureKit stream starts and stops without panic. Audio samples arrive in the shared buffer within 100ms of stream start. Buffer contains valid f32 PCM data (not NaN/Inf). |
| TEST-024 | REQ-024 | Permission check returns meaningful error string when denied. System does not crash on permission denial. Input device enumeration still works when Screen Recording is denied. |
| TEST-025 | REQ-025 | Persistence round-trip: save `DefaultInput`, load → `DefaultInput`. Save `InputDevice`, load → `InputDevice` with matching fields. Save `AppAudio`, load → `AppAudio` with matching fields. Missing file → `DefaultInput`. Malformed JSON → `DefaultInput`. |
| TEST-026 | REQ-026 | `AudioRecorder::set_source()` does not interrupt in-progress recording. Source change takes effect on next `start()`. Recorder with `DefaultInput` produces identical output to current implementation. |
| TEST-027 | REQ-027 | Info line includes audio source display name. Footer includes `a audio` hint. Audio source popup opens on `a` key in Ready state. Popup does not open during recording or when another popup is active. |

### Integration Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-INT-004 | REQ-023, REQ-026 | End-to-end: select app audio source → start recording → capture samples → stop → verify non-empty buffer with valid 16kHz mono f32 data. |
| TEST-INT-005 | REQ-020, REQ-026 | Select specific input device by name → start recording → verify audio comes from that device (not default). |
| TEST-INT-006 | REQ-025, REQ-026 | Persist app audio source → restart (simulate reload) → verify source restored. Persist source for non-running app → reload → verify fallback to DefaultInput with message. |

### Non-Functional Tests

| Test ID | Requirement | Description |
|---------|-------------|-------------|
| TEST-NFR-006 | NFR-006 | Measure latency between audio production and buffer availability for ScreenCaptureKit capture. Must be ≤ 50ms. |
| TEST-NFR-007 | NFR-007 | Verify compilation succeeds with `#[cfg(target_os = "macos")]` gates. Verify no ScreenCaptureKit code paths execute on macOS < 13 (runtime version check). Verify Linux cross-compilation excludes ScreenCaptureKit module. |
| TEST-NFR-008 | NFR-008 | Deny Screen Recording permission → open audio source popup → verify input devices shown, app section absent or shows permission message. No crash, no repeated prompts. |

---

## Observability

| Signal ID | Type | Description |
|-----------|------|-------------|
| OBS-005 | Log | Audio source changes logged to JSONL: `{"event": "source_change", "from": "...", "to": "..."}` |
| OBS-006 | Metric | ScreenCaptureKit capture latency (time from stream start to first buffer write) |
| OBS-007 | Log | Permission denial events for Screen Recording |

---

## Traceability Matrix

```
REQ-019 → TEST-019
REQ-020 → TEST-020 → CON-006
REQ-021 → TEST-021 → CON-006 → ADR-005
REQ-022 → TEST-022 → CON-006
REQ-023 → TEST-023 → TEST-INT-004 → CON-005 → ADR-005
REQ-024 → TEST-024
REQ-025 → TEST-025 → TEST-INT-006 → CON-006
REQ-026 → TEST-026 → TEST-INT-004 → TEST-INT-005 → CON-005
REQ-027 → TEST-027
NFR-006 → TEST-NFR-006 → OBS-006
NFR-007 → TEST-NFR-007
NFR-008 → TEST-NFR-008
```
