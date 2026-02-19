use std::path::Path;

use crossterm::style::{Attribute, Stylize};

use crate::config;

// REQ-016: Vocabulary Management

/// Loads vocab words from the given file path.
/// Returns an empty vec if the file does not exist.
/// Strips whitespace from each line and filters out empty lines.
pub fn load_vocab(path: &Path) -> Vec<String> {
    let content = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => panic!("failed to read vocab file: {e}"),
    };
    content
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Saves vocab words to the given file path.
/// If words is non-empty, writes them joined by newlines with a trailing newline.
/// If words is empty, writes zero bytes (empty file).
pub fn save_vocab(path: &Path, words: &[String]) {
    if words.is_empty() {
        std::fs::write(path, "").expect("failed to write vocab file");
    } else {
        let content = words.join("\n") + "\n";
        std::fs::write(path, content).expect("failed to write vocab file");
    }
}

/// Builds the whisper initial_prompt from vocab words.
/// Returns `None` if no words exist, otherwise joins words with `", "`.
pub fn vocab_prompt(path: &Path) -> Option<String> {
    let words = load_vocab(path);
    if words.is_empty() {
        None
    } else {
        Some(words.join(", "))
    }
}

/// Adds a phrase to the vocab file.
/// Calls `ensure_dirs()` first. Prints styled confirmation or duplicate notice.
pub fn add_vocab(phrase: &str) {
    config::ensure_dirs();
    let path = config::vocab_path();
    let mut words = load_vocab(&path);

    if words.iter().any(|w| w == phrase) {
        let theme = config::theme("ocean");
        println!("{}", format!("Already in vocab: {phrase}").with(theme.dim));
        return;
    }

    words.push(phrase.to_string());
    save_vocab(&path, &words);

    let theme = config::theme("ocean");
    println!("{} Added: {phrase}", "✓".with(theme.ok),);
}

/// Removes a phrase from the vocab file.
/// Does NOT call `ensure_dirs()`. Prints styled confirmation or not-found notice.
pub fn rm_vocab(phrase: &str) {
    let path = config::vocab_path();
    let mut words = load_vocab(&path);

    let Some(pos) = words.iter().position(|w| w == phrase) else {
        let theme = config::theme("ocean");
        println!("{}", format!("Not in vocab: {phrase}").with(theme.dim));
        return;
    };

    words.remove(pos);
    save_vocab(&path, &words);

    let theme = config::theme("ocean");
    println!("{} Removed: {phrase}", "✓".with(theme.ok),);
}

/// Displays the vocab list as a themed table.
/// Always prints the vocab file path first in dim color.
pub fn show_vocab() {
    let theme = config::theme("ocean");
    let path = config::vocab_path();

    println!("{}", path.display().to_string().with(theme.dim));

    let words = load_vocab(&path);

    if words.is_empty() {
        println!(
            "{}",
            "No vocab words yet. Add with: mouthpipe add <word>".with(theme.dim)
        );
        return;
    }

    // Determine width for index column based on number of words
    let width = words.len().to_string().len();

    for (i, word) in words.iter().enumerate() {
        println!(
            "  {:>width$}  {}",
            (i + 1)
                .to_string()
                .with(theme.accent)
                .attribute(Attribute::Bold),
            word,
            width = width,
        );
    }

    println!("{}", format!("{} word(s)", words.len()).with(theme.dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // TEST-016: Vocab tests

    fn temp_vocab_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir()
            .join("mouthpipe_test_vocab")
            .join(name)
            .join("vocab.txt")
    }

    fn setup_temp(name: &str) -> std::path::PathBuf {
        let path = temp_vocab_path(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        // Clean up any existing file
        let _ = fs::remove_file(&path);
        path
    }

    fn cleanup_temp(name: &str) {
        let path = temp_vocab_path(name);
        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn load_missing_file_returns_empty() {
        let path = temp_vocab_path("load_missing");
        let _ = fs::remove_file(&path);
        let words = load_vocab(&path);
        assert!(words.is_empty());
    }

    #[test]
    fn load_with_words_strips_and_filters() {
        let path = setup_temp("load_words");
        fs::write(&path, "  hello \n\n  world  \n").unwrap();

        let words = load_vocab(&path);
        assert_eq!(words, vec!["hello", "world"]);

        cleanup_temp("load_words");
    }

    #[test]
    fn save_non_empty_has_trailing_newline() {
        let path = setup_temp("save_nonempty");
        let words = vec!["hello".to_string(), "world".to_string()];
        save_vocab(&path, &words);

        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(content, "hello\nworld\n");

        cleanup_temp("save_nonempty");
    }

    #[test]
    fn save_empty_writes_zero_bytes() {
        let path = setup_temp("save_empty");
        // First write some content
        fs::write(&path, "something").unwrap();

        save_vocab(&path, &[]);

        let content = fs::read(&path).unwrap();
        assert!(content.is_empty());

        cleanup_temp("save_empty");
    }

    #[test]
    fn prompt_with_words_returns_comma_joined() {
        let path = setup_temp("prompt_words");
        fs::write(&path, "hello\nworld\n").unwrap();

        let prompt = vocab_prompt(&path);
        assert_eq!(prompt, Some("hello, world".to_string()));

        cleanup_temp("prompt_words");
    }

    #[test]
    fn prompt_empty_returns_none() {
        let path = setup_temp("prompt_empty");
        // Write empty file
        fs::write(&path, "").unwrap();

        let prompt = vocab_prompt(&path);
        assert_eq!(prompt, None);

        cleanup_temp("prompt_empty");
    }

    #[test]
    fn prompt_missing_file_returns_none() {
        let path = temp_vocab_path("prompt_missing");
        let _ = fs::remove_file(&path);

        let prompt = vocab_prompt(&path);
        assert_eq!(prompt, None);
    }

    #[test]
    fn save_load_round_trip() {
        let path = setup_temp("round_trip");
        let words = vec![
            "Kubernetes".to_string(),
            "machine learning".to_string(),
            "résumé".to_string(),
        ];
        save_vocab(&path, &words);

        let loaded = load_vocab(&path);
        assert_eq!(loaded, words);

        cleanup_temp("round_trip");
    }

    #[test]
    fn load_only_whitespace_returns_empty() {
        let path = setup_temp("whitespace_only");
        fs::write(&path, "   \n  \n\n").unwrap();

        let words = load_vocab(&path);
        assert!(words.is_empty());

        cleanup_temp("whitespace_only");
    }

    // TEST-NFR-005-C: Vocab.txt Python/Rust compatibility

    #[test]
    fn python_compatible_vocab_format_nonempty() {
        // Python writes: "hello\nworld\n" (trailing newline)
        let path = setup_temp("python_compat");
        fs::write(&path, "hello\nworld\n").unwrap();

        let words = load_vocab(&path);
        assert_eq!(words, vec!["hello", "world"]);

        cleanup_temp("python_compat");
    }

    #[test]
    fn python_compatible_vocab_format_empty() {
        // Python writes zero bytes for empty list
        let path = setup_temp("python_compat_empty");
        fs::write(&path, "").unwrap();

        let words = load_vocab(&path);
        assert!(words.is_empty());

        cleanup_temp("python_compat_empty");
    }

    #[test]
    fn rust_writes_python_compatible_format() {
        let path = setup_temp("rust_compat");
        let words = vec!["Kubernetes".to_string(), "MLX Whisper".to_string()];
        save_vocab(&path, &words);

        let content = fs::read_to_string(&path).unwrap();
        // Must match Python format: words joined by \n with trailing \n
        assert_eq!(content, "Kubernetes\nMLX Whisper\n");

        cleanup_temp("rust_compat");
    }

    #[test]
    fn rust_empty_writes_zero_bytes() {
        let path = setup_temp("rust_empty_compat");
        save_vocab(&path, &[]);

        let content = fs::read(&path).unwrap();
        assert_eq!(content.len(), 0, "empty vocab must write zero bytes");

        cleanup_temp("rust_empty_compat");
    }

    // TEST-016: Vocab prompt with single word

    #[test]
    fn prompt_single_word_no_comma() {
        let path = setup_temp("prompt_single");
        fs::write(&path, "hello\n").unwrap();

        let prompt = vocab_prompt(&path);
        assert_eq!(prompt, Some("hello".to_string()));

        cleanup_temp("prompt_single");
    }

    // TEST-016: Vocab with Unicode/special characters

    #[test]
    fn vocab_unicode_round_trip() {
        let path = setup_temp("unicode");
        let words = vec![
            "café".to_string(),
            "naïve".to_string(),
            "日本語".to_string(),
        ];
        save_vocab(&path, &words);

        let loaded = load_vocab(&path);
        assert_eq!(loaded, words);

        cleanup_temp("unicode");
    }

    // TEST-016: Load with no trailing newline (edge case)

    #[test]
    fn load_without_trailing_newline() {
        let path = setup_temp("no_trailing");
        fs::write(&path, "hello\nworld").unwrap(); // no trailing \n

        let words = load_vocab(&path);
        assert_eq!(words, vec!["hello", "world"]);

        cleanup_temp("no_trailing");
    }

    // TEST-INT-003: Vocab prompt integration with transcription

    #[test]
    fn vocab_prompt_for_transcription() {
        let path = setup_temp("prompt_for_transcribe");
        let words = vec!["Kubernetes".to_string(), "gRPC".to_string()];
        save_vocab(&path, &words);

        let prompt = vocab_prompt(&path);
        assert_eq!(prompt, Some("Kubernetes, gRPC".to_string()));

        // Verify it can be used as initial_prompt (not None, not empty)
        let prompt_str = prompt.unwrap();
        assert!(!prompt_str.is_empty());
        assert!(prompt_str.contains("Kubernetes"));
        assert!(prompt_str.contains("gRPC"));

        cleanup_temp("prompt_for_transcribe");
    }
}
