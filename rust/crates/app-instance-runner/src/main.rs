mod cli;

use app_logging::init_from_env;

fn main() {
    if let Err(error) = init_from_env("instance-runner") {
        eprintln!("app-instance-runner logging initialization failed: {error}");
    }
    cli::Cli::run();
}
