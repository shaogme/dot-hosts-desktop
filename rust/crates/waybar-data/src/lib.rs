mod client;
mod collectors;
mod daemon;
mod format;
mod gamemode;
mod hub;
mod model;

use std::{env, sync::Arc};

pub fn run() -> Result<(), String> {
    let mut arguments = env::args().skip(1);
    match arguments.next().as_deref() {
        Some("daemon") if arguments.next().is_none() => {
            let hub = Arc::new(hub::Hub::new());
            daemon::Daemon::run(hub)
        }
        Some("toggle-gamemode") if arguments.next().is_none() => gamemode::GameMode::toggle(),
        Some(action @ ("stream" | "target")) => {
            let module = arguments.next().ok_or_else(usage)?;
            if arguments.next().is_some() {
                return Err(usage());
            }
            if action == "target" {
                return client::Client::target(&module);
            }
            client::Client::run(&module)
        }
        Some("--help") | Some("-h") | None => {
            println!(
                "Usage: waybar-data daemon | toggle-gamemode | stream <module> | target <module>"
            );
            Ok(())
        }
        _ => Err(usage()),
    }
}

fn usage() -> String {
    "usage: waybar-data daemon | toggle-gamemode | stream <module> | target <module>".to_owned()
}
