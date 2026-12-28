use std::process::ExitCode;
use waybar_data::run;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("waybar-data: {error}");
            ExitCode::FAILURE
        }
    }
}
