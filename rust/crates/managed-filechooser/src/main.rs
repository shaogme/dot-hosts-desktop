use managed_filechooser::ManagedFileChooser;
use std::process::ExitCode;

fn main() -> ExitCode {
    match ManagedFileChooser::run_cli() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("managed FileChooser: {error}");
            ExitCode::FAILURE
        }
    }
}
