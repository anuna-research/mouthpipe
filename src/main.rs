mod audio;
mod cli;
mod clipboard;
mod config;
mod sound;
mod tui;
mod vocab;
mod wav;

fn main() {
    std::process::exit(cli::run());
}
