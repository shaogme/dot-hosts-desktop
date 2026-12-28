use crate::{format::Formatter, hub::Hub, model::ModuleState};
use std::{
    env,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc,
    },
    thread,
    time::Duration,
};

pub(super) struct Audio;

impl Audio {
    pub(super) fn start(hub: Arc<Hub>, interval: Duration) {
        let (notify, changes) = sync_channel(1);
        thread::Builder::new()
            .name("waybar-audio-events".to_owned())
            .spawn(move || loop {
                if let Err(error) = subscribe(&notify) {
                    eprintln!("waybar-data: audio subscription: {error}");
                }
                thread::sleep(Duration::from_secs(5));
            })
            .expect("failed to start audio subscription");
        thread::Builder::new()
            .name("waybar-audio".to_owned())
            .spawn(move || {
                let sink = env::var("WAYBAR_AUDIO_SINK")
                    .unwrap_or_else(|_| "@DEFAULT_AUDIO_SINK@".to_owned());
                loop {
                    let state =
                        volume(&sink).unwrap_or_else(|error| Formatter::unavailable(&error));
                    hub.publish("audio", state);
                    if changes.recv_timeout(interval).is_ok() {
                        thread::sleep(Duration::from_millis(60));
                        let _ = changes.try_recv();
                    }
                }
            })
            .expect("failed to start audio collector");
    }

    pub(super) fn parse(output: &str, sink: &str) -> Result<ModuleState, String> {
        let mut fields = output.split_whitespace();
        if fields.next() != Some("Volume:") {
            return Err("wpctl returned no volume".to_owned());
        }
        let percentage = fields
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| "invalid wpctl volume".to_owned())?
            * 100.0;
        let muted = fields.any(|field| field == "[MUTED]");
        let icon = if percentage < 34.0 {
            ""
        } else if percentage < 67.0 {
            ""
        } else {
            ""
        };
        Ok(Formatter::state(
            if muted {
                "".to_owned()
            } else {
                format!("{icon} {percentage:.0}%")
            },
            format!(
                "Volume: {percentage:.0}%\nSink: {}",
                Formatter::escape_pango(sink)
            ),
            if muted { "muted" } else { "normal" },
            Some(percentage),
        ))
    }
}

fn volume(sink: &str) -> Result<ModuleState, String> {
    let output = Command::new("timeout")
        .args(["-k", "1s", "3s", "wpctl", "get-volume", sink])
        .env("LC_ALL", "C")
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "wpctl exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Audio::parse(&String::from_utf8_lossy(&output.stdout), sink)
}

fn subscribe(notify: &SyncSender<()>) -> Result<(), String> {
    let mut child = Command::new("pactl")
        .arg("subscribe")
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().expect("piped pactl stdout");
    let _ = notify.try_send(());
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if line.contains(" on sink #") || line.contains(" on server #") {
            let _ = notify.try_send(());
        }
    }
    let _ = child.kill();
    child.wait().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Audio;
    use serde_json::to_value;

    #[test]
    fn parses_wpctl_mute_and_amplification() {
        let state = to_value(Audio::parse("Volume: 1.25 [MUTED]", "42").unwrap()).unwrap();
        assert_eq!(state["class"], "muted");
        assert_eq!(state["percentage"], 125.0);
        assert!(Audio::parse("Volume: NaN", "42").is_err());
    }
}
