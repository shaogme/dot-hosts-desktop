use app_logging::init_from_env;
use std::process;
use xdg_open_portal::Cli;

fn main() {
    if let Err(error) = init_from_env("xdg-open-portal") {
        eprintln!("xdg-open logging initialization failed: {error}");
    }
    process::exit(Cli::run());
}
