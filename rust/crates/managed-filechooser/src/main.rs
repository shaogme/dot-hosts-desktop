mod config;
mod dispatcher;
mod filesystem;
mod request;
pub mod types;

use dispatcher::Dispatcher;
use std::process::ExitCode;

fn main() -> ExitCode {
    match Dispatcher::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("managed FileChooser: {error}");
            ExitCode::FAILURE
        }
    }
}
