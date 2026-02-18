mod cli;
mod clipboard;
mod sound;
mod wav;

fn main() {
    std::process::exit(cli::run());
}
