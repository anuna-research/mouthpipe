mod audio;
mod cli;
mod clipboard;
mod config;
mod logging;
mod sound;
mod tui;
mod vocab;
mod wav;

fn main() {
    std::process::exit(cli::run());
}
