mod client;
mod collectors;
mod daemon;
mod format;
mod hub;
mod model;

use std::{env, sync::Arc};

pub fn run() -> Result<(), String> {
    let mut arguments = env::args().skip(1);
    match arguments.next().as_deref() {
        Some("daemon") if arguments.next().is_none() => {
            let hub = Arc::new(hub::Hub::new());
            collectors::CollectorSet::start(Arc::clone(&hub));
            daemon::Daemon::run(hub)
        }
        Some("stream") => {
            let module = arguments.next().ok_or_else(usage)?;
            if arguments.next().is_some() {
                return Err(usage());
            }
            client::Client::run(&module)
        }
        Some("--help") | Some("-h") | None => {
            println!("Usage: waybar-data daemon | stream <module>");
            Ok(())
        }
        _ => Err(usage()),
    }
}

fn usage() -> String {
    "usage: waybar-data daemon | stream <module>".to_owned()
}
