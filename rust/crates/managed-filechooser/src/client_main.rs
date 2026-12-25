mod client;

use client::Client;
use std::process::{exit, ExitCode};

fn main() -> ExitCode {
    match Client::run() {
        Ok(status) => {
            if status == 0 {
                ExitCode::SUCCESS
            } else {
                exit(status)
            }
        }
        Err(error) => {
            eprintln!("managed FileChooser client: {error}");
            ExitCode::FAILURE
        }
    }
}
