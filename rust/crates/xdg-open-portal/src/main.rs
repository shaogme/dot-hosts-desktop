use std::process;
use xdg_open_portal::Cli;

fn main() {
    process::exit(Cli::run());
}
