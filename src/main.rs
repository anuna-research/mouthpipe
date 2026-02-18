mod audio;
mod cli;
mod clipboard;
mod config;
mod keyboard;
mod logging;
mod sound;
mod tui;
mod vocab;
mod wav;
mod whisper;

fn main() {
    std::process::exit(cli::run());
}
