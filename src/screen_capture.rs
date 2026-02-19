#![allow(dead_code)]

//! ScreenCaptureKit application audio enumeration (REQ-021).
//!
//! Provides `enumerate_app_audio_sources()` which lists running applications
//! that can produce audio, using Apple's ScreenCaptureKit framework.
//! Only available on macOS 13.0 (Ventura) or later.

use crate::audio_source::AudioSource;

/// Enumerates running applications via ScreenCaptureKit (REQ-021).
///
/// Returns `AudioSource::AppAudio` entries for each running application
/// with at least one on-screen window, sorted alphabetically by name.
/// Excludes mouthpipe's own process. Returns empty vec on macOS < 13
/// or if Screen Recording permission is denied.
pub fn enumerate_app_audio_sources() -> Vec<AudioSource> {
    #[cfg(target_os = "macos")]
    return enumerate_macos();
    #[cfg(not(target_os = "macos"))]
    return Vec::new();
}

#[cfg(target_os = "macos")]
fn enumerate_macos() -> Vec<AudioSource> {
    use block2::RcBlock;
    use objc2_foundation::{NSError, NSProcessInfo};
    use objc2_screen_capture_kit::SCShareableContent;
    use std::sync::mpsc;
    use std::time::Duration;

    // Check macOS 13+ (Ventura required for ScreenCaptureKit)
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    if version.majorVersion < 13 {
        return Vec::new();
    }

    let own_pid = std::process::id();
    let (tx, rx) = mpsc::channel();

    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            if content.is_null() || !error.is_null() {
                let _ = tx.send(Vec::new());
                return;
            }

            let content = unsafe { &*content };
            let apps = unsafe { content.applications() };
            let mut sources = Vec::new();

            for app in apps.iter() {
                let pid = unsafe { app.processID() };
                if pid as u32 == own_pid {
                    continue;
                }

                let name = unsafe { app.applicationName() }.to_string();
                let bundle_id = unsafe { app.bundleIdentifier() }.to_string();

                if name.is_empty() || bundle_id.is_empty() {
                    continue;
                }

                sources.push(AudioSource::AppAudio {
                    name,
                    bundle_id,
                    process_id: pid as u32,
                });
            }

            sources.sort_by(|a, b| {
                let na = match a {
                    AudioSource::AppAudio { name, .. } => name.as_str(),
                    _ => "",
                };
                let nb = match b {
                    AudioSource::AppAudio { name, .. } => name.as_str(),
                    _ => "",
                };
                na.to_lowercase().cmp(&nb.to_lowercase())
            });

            let _ = tx.send(sources);
        },
    );

    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false,
            true,
            &block,
        );
    }

    rx.recv_timeout(Duration::from_secs(5)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    // TEST-021: enumerate_app_audio_sources returns only AppAudio variants

    #[test]
    fn enumerate_returns_only_app_audio() {
        let sources = enumerate_app_audio_sources();
        for source in &sources {
            assert!(
                matches!(source, AudioSource::AppAudio { .. }),
                "all entries should be AppAudio"
            );
        }
    }

    // TEST-021: results exclude mouthpipe's own PID

    #[test]
    fn enumerate_excludes_own_pid() {
        let own_pid = std::process::id();
        let sources = enumerate_app_audio_sources();
        for source in &sources {
            if let AudioSource::AppAudio { process_id, .. } = source {
                assert_ne!(*process_id, own_pid, "should not include own PID");
            }
        }
    }

    // TEST-021: results have non-empty names and bundle IDs

    #[test]
    fn enumerate_has_non_empty_fields() {
        let sources = enumerate_app_audio_sources();
        for source in &sources {
            if let AudioSource::AppAudio {
                name, bundle_id, ..
            } = source
            {
                assert!(!name.is_empty(), "app name must not be empty");
                assert!(!bundle_id.is_empty(), "bundle_id must not be empty");
            }
        }
    }

    // TEST-021: results are sorted alphabetically

    #[test]
    fn enumerate_is_sorted() {
        let sources = enumerate_app_audio_sources();
        let names: Vec<String> = sources
            .iter()
            .filter_map(|s| match s {
                AudioSource::AppAudio { name, .. } => Some(name.to_lowercase()),
                _ => None,
            })
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted, "results should be sorted alphabetically");
    }
}
