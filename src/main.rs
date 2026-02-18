mod cli;
mod clipboard;
mod config;
mod sound;
mod wav;

fn main() {
    std::process::exit(cli::run());
}
