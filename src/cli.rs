use crossterm::style::{Attribute, Color, Stylize};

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
        // Priority 8: start listening mode (placeholder)
        println!("listening mode not yet implemented");
        return 0;
    }

    let cmd = &args[1];

    match cmd.as_str() {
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

    // TEST-014: parse_log_n with extra args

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
        // -1 can't parse to usize
        let args: Vec<String> = vec!["-n".into(), "-1".into()];
        assert_eq!(parse_log_n(&args), 20);
    }
}
