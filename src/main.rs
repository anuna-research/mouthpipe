mod audio;
mod audio_source;
mod cli;
mod clipboard;
mod config;
mod keyboard;
mod logging;
mod ring;
mod screen_capture;
mod sound;
mod tui;
mod vocab;
mod wav;
mod whisper;

fn main() {
    std::process::exit(cli::run());
}
