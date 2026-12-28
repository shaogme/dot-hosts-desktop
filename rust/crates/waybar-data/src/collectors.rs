mod audio;
mod local;
mod niri;
mod session;

use crate::{format::Formatter, hub::Hub, model::ModuleState};
use std::{env, sync::Arc, thread, time::Duration};

pub(super) struct CollectorSet;

impl CollectorSet {
    pub(super) fn start(hub: Arc<Hub>) {
        let mut cpu = local::LocalCollectors::new();
        spawn_collector("cpu", interval("cpu", 2), Arc::clone(&hub), move || {
            cpu.cpu()
        });

        let mut memory = local::LocalCollectors::new();
        spawn_collector(
            "memory",
            interval("memory", 2),
            Arc::clone(&hub),
            move || memory.memory(),
        );

        let mut speed = local::LocalCollectors::new();
        spawn_collector(
            "netspeed",
            interval("network", 1),
            Arc::clone(&hub),
            move || speed.network_speed(),
        );
        let mut network = session::SessionCollectors::new();
        spawn_collector(
            "network",
            interval("network", 1),
            Arc::clone(&hub),
            move || network.network(),
        );

        let mut session = session::SessionCollectors::new();
        spawn_collector(
            "bluetooth",
            interval("bluetooth", 5),
            Arc::clone(&hub),
            move || session.bluetooth(),
        );
        audio::Audio::start(Arc::clone(&hub), interval("audio", 60));
        let mut session = session::SessionCollectors::new();
        spawn_collector("media", interval("media", 2), Arc::clone(&hub), move || {
            session.media()
        });

        let mut backlight = local::LocalCollectors::new();
        spawn_collector(
            "backlight",
            interval("backlight", 2),
            Arc::clone(&hub),
            move || backlight.backlight(),
        );

        spawn_collector(
            "battery",
            interval("battery", 5),
            Arc::clone(&hub),
            local::LocalCollectors::battery,
        );
        let mut hardware = local::LocalCollectors::new();
        spawn_collector("power", interval("power", 2), Arc::clone(&hub), move || {
            Ok(hardware.power())
        });

        let mut clock = local::LocalCollectors::new();
        spawn_collector("clock", interval("clock", 1), Arc::clone(&hub), move || {
            clock.clock()
        });
        let mut gamemode = local::LocalCollectors::new();
        spawn_collector(
            "gamemode",
            interval("gamemode", 2),
            Arc::clone(&hub),
            move || gamemode.gamemode(),
        );

        niri::NiriCollector::start(Arc::clone(&hub));
    }
}

fn interval(module: &str, default_seconds: u64) -> Duration {
    let key = format!("WAYBAR_INTERVAL_{}", module.to_uppercase());
    let seconds = env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default_seconds);
    Duration::from_secs(seconds)
}

fn spawn_collector<F>(module: &'static str, interval: Duration, hub: Arc<Hub>, mut collect: F)
where
    F: FnMut() -> Result<ModuleState, String> + Send + 'static,
{
    thread::Builder::new()
        .name(format!("waybar-data-{module}"))
        .spawn(move || {
            let mut previous_error = None;
            loop {
                match collect() {
                    Ok(state) => {
                        if previous_error.take().is_some() {
                            eprintln!("waybar-data collector {module}: source recovered");
                        }
                        hub.publish(module, state);
                    }
                    Err(error) => {
                        if previous_error.as_deref() != Some(error.as_str()) {
                            eprintln!("waybar-data collector {module}: {error}");
                            previous_error = Some(error.clone());
                        }
                        hub.publish(module, Formatter::unavailable(&error));
                    }
                }
                thread::sleep(interval);
            }
        })
        .unwrap_or_else(|error| panic!("failed to start {module} collector: {error}"));
}
