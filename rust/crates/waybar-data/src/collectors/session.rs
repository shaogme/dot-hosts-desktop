use crate::{format::Formatter, model::ModuleState};
use std::{collections::HashMap, fs, process::Command, time::Duration};
use zbus::{
    block_on,
    connection::Builder,
    fdo::{DBusProxy, ObjectManagerProxy},
    Connection, OwnedObjectPath, OwnedVariant, Proxy,
};

const NM_NAME: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_INTERFACE: &str = "org.freedesktop.NetworkManager";
const BLUEZ_INTERFACE_ADAPTER: &str = "org.bluez.Adapter1";
const BLUEZ_INTERFACE_DEVICE: &str = "org.bluez.Device1";

pub(super) struct SessionCollectors;

impl SessionCollectors {
    pub(super) fn new() -> Self {
        Self
    }

    pub(super) fn network(&self) -> Result<ModuleState, String> {
        match block_on(network_manager_state()) {
            Ok(state) => Ok(state),
            Err(error) => Ok(kernel_network_fallback(&error)),
        }
    }

    pub(super) fn bluetooth(&self) -> Result<ModuleState, String> {
        block_on(bluetooth_state())
    }

    pub(super) fn audio(&self) -> Result<ModuleState, String> {
        pulse_state()
    }

    pub(super) fn media(&self) -> Result<ModuleState, String> {
        block_on(media_state())
    }

    pub(super) fn parse_volume(output: &str) -> Result<f64, String> {
        let percentage = output
            .split_whitespace()
            .find_map(|token| token.strip_suffix('%')?.parse::<f64>().ok())
            .ok_or_else(|| "PulseAudio returned no valid volume percentage".to_owned())?;
        Ok(percentage.clamp(0.0, 150.0))
    }

    pub(super) fn truncate(value: &str, maximum: usize) -> String {
        let mut characters = value.chars();
        let prefix: String = characters.by_ref().take(maximum).collect();
        if characters.next().is_some() {
            format!(
                "{}…",
                prefix
                    .chars()
                    .take(maximum.saturating_sub(1))
                    .collect::<String>()
            )
        } else {
            prefix
        }
    }
}

async fn network_manager_state() -> Result<ModuleState, String> {
    let connection = system_connection().await?;
    let manager = Proxy::new(&connection, NM_NAME, NM_PATH, NM_INTERFACE)
        .await
        .map_err(|error| error.to_string())?;
    let active: Vec<OwnedObjectPath> = manager
        .get_property("ActiveConnections")
        .await
        .map_err(|error| error.to_string())?;
    if let Some(path) = active.into_iter().next() {
        let active_connection = Proxy::new(
            &connection,
            NM_NAME,
            path.to_string(),
            "org.freedesktop.NetworkManager.Connection.Active",
        )
        .await
        .map_err(|error| error.to_string())?;
        let connection_type: String = active_connection
            .get_property("Type")
            .await
            .map_err(|error| error.to_string())?;
        let id: String = active_connection
            .get_property("Id")
            .await
            .unwrap_or_else(|_| "Network connection".to_owned());
        let devices: Vec<OwnedObjectPath> = active_connection
            .get_property("Devices")
            .await
            .map_err(|error| error.to_string())?;
        let wireless = connection_type == "802-11-wireless";
        let mut ssid = String::new();
        let mut strength = 0_u8;
        for device in devices {
            if wireless {
                let (name, signal) = wireless_access_point(&connection, &device).await?;
                ssid = name;
                strength = signal;
                break;
            }
        }
        return Ok(network_state(&connection_type, &id, &ssid, strength));
    }
    Ok(Formatter::plain_state(
        "󰤮",
        "NetworkManager reports no active connection",
        "disconnected",
    ))
}

async fn wireless_access_point(
    connection: &Connection,
    device: &OwnedObjectPath,
) -> Result<(String, u8), String> {
    let wireless = Proxy::new(
        connection,
        NM_NAME,
        device.to_string(),
        "org.freedesktop.NetworkManager.Device.Wireless",
    )
    .await
    .map_err(|error| error.to_string())?;
    let active: OwnedObjectPath = wireless
        .get_property("ActiveAccessPoint")
        .await
        .map_err(|error| error.to_string())?;
    if active.as_str() == "/" {
        return Ok((String::new(), 0));
    }
    let access_point = Proxy::new(
        connection,
        NM_NAME,
        active.to_string(),
        "org.freedesktop.NetworkManager.AccessPoint",
    )
    .await
    .map_err(|error| error.to_string())?;
    let ssid: Vec<u8> = access_point
        .get_property("Ssid")
        .await
        .map_err(|error| error.to_string())?;
    let strength: u8 = access_point
        .get_property("Strength")
        .await
        .map_err(|error| error.to_string())?;
    Ok((String::from_utf8_lossy(&ssid).into_owned(), strength))
}

fn network_state(connection_type: &str, id: &str, ssid: &str, strength: u8) -> ModuleState {
    if connection_type == "802-11-wireless" {
        let icon = wifi_icon(strength);
        let shown_ssid = if ssid.is_empty() { "Wi-Fi" } else { ssid };
        return Formatter::state(
            format!("{icon} {}%", strength),
            format!(
                "Wi-Fi: {} ({}%)\nConnection: {}",
                Formatter::escape_pango(shown_ssid),
                strength,
                Formatter::escape_pango(id)
            ),
            "connected",
            Some(strength as f64),
        );
    }
    if connection_type == "802-3-ethernet" {
        return Formatter::state(
            "󰌘".to_owned(),
            format!("Ethernet: {}", Formatter::escape_pango(id)),
            "connected",
            None,
        );
    }
    Formatter::state(
        "󰛳".to_owned(),
        format!("Connected: {}", Formatter::escape_pango(id)),
        "connected",
        None,
    )
}

fn kernel_network_fallback(reason: &str) -> ModuleState {
    let default_route = fs::read_to_string("/proc/net/route")
        .ok()
        .is_some_and(|input| {
            input.lines().skip(1).any(|line| {
                let fields: Vec<_> = line.split_whitespace().collect();
                fields.get(1) == Some(&"00000000")
                    && fields
                        .get(3)
                        .and_then(|flags| u16::from_str_radix(flags, 16).ok())
                        .is_some_and(|flags| flags & 1 == 1)
            })
        });
    let active_link = fs::read_dir("/sys/class/net").ok().is_some_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            name != "lo"
                && fs::read_to_string(entry.path().join("operstate"))
                    .is_ok_and(|value| value.trim() == "up")
        })
    });
    let connected = default_route || active_link;
    let state = if connected {
        "connected"
    } else {
        "disconnected"
    };
    let label = if connected { "󰛳" } else { "󰤮" };
    let tooltip = format!(
        "NetworkManager unavailable; kernel link fallback is {}\nWi-Fi details unavailable: {}",
        state,
        Formatter::escape_pango(reason)
    );
    Formatter::state(label.to_owned(), tooltip, state, None)
}

fn wifi_icon(strength: u8) -> &'static str {
    match strength {
        0..=19 => "󰤯",
        20..=39 => "󰤟",
        40..=59 => "󰤢",
        60..=79 => "󰤥",
        _ => "󰤨",
    }
}

async fn bluetooth_state() -> Result<ModuleState, String> {
    let connection = system_connection().await?;
    let manager = ObjectManagerProxy::new(&connection, "org.bluez", "/")
        .await
        .map_err(|error| error.to_string())?;
    let objects = manager
        .get_managed_objects()
        .await
        .map_err(|error| error.to_string())?;
    let mut controllers = 0_usize;
    let mut powered = 0_usize;
    let mut connected = 0_usize;
    for interfaces in objects.values() {
        for (name, properties) in interfaces {
            let name = name.to_string();
            if name == BLUEZ_INTERFACE_ADAPTER {
                controllers += 1;
                if property_bool(properties, "Powered").unwrap_or(false) {
                    powered += 1;
                }
            } else if name == BLUEZ_INTERFACE_DEVICE
                && property_bool(properties, "Connected").unwrap_or(false)
            {
                connected += 1;
            }
        }
    }
    if controllers == 0 {
        return Ok(Formatter::plain_state(
            "󰂲",
            "No Bluetooth controller",
            "no-controller",
        ));
    }
    if powered == 0 {
        return Ok(Formatter::plain_state(
            "󰂲",
            "Bluetooth is disabled",
            "disabled",
        ));
    }
    let icon = if connected > 0 { "" } else { "󰂯" };
    Ok(Formatter::plain_state(
        icon,
        &format!("Bluetooth devices connected: {connected}"),
        if connected > 0 {
            "connected"
        } else {
            "enabled"
        },
    ))
}

fn property_bool(properties: &HashMap<String, OwnedVariant>, key: &str) -> Option<bool> {
    properties
        .get(key)
        .and_then(|value| bool::try_from(value).ok())
}

fn pulse_state() -> Result<ModuleState, String> {
    let sink = command_output("pactl", &["get-default-sink"])?;
    let sink = sink.trim();
    if sink.is_empty() {
        return Err("PulseAudio has no default sink".to_owned());
    }
    let volume = command_output("pactl", &["get-sink-volume", sink])?;
    let percentage = SessionCollectors::parse_volume(&volume)?;
    let muted = command_output("pactl", &["get-sink-mute", sink])?
        .to_lowercase()
        .contains("yes");
    let icon = if muted {
        ""
    } else if percentage < 34.0 {
        ""
    } else if percentage < 67.0 {
        ""
    } else {
        ""
    };
    Ok(Formatter::state(
        if muted {
            "<span></span>".to_owned()
        } else {
            format!("{icon} {percentage:.0}%")
        },
        format!(
            "Volume: {percentage:.0}%\nDefault sink: {}",
            Formatter::escape_pango(sink)
        ),
        if muted { "muted" } else { "normal" },
        Some(percentage),
    ))
}

fn command_output(program: &str, arguments: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(arguments)
        .output()
        .map_err(|error| format!("could not start {program}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

async fn media_state() -> Result<ModuleState, String> {
    let connection = session_connection().await?;
    let dbus = DBusProxy::new(&connection)
        .await
        .map_err(|error| error.to_string())?;
    let names = dbus.list_names().await.map_err(|error| error.to_string())?;
    let mut paused = None;
    for name in names
        .into_iter()
        .filter(|name| name.as_str().starts_with("org.mpris.MediaPlayer2."))
    {
        let player = Proxy::new(
            &connection,
            name.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .await
        .map_err(|error| error.to_string())?;
        let playback: String = player
            .get_property("PlaybackStatus")
            .await
            .map_err(|error| error.to_string())?;
        if playback == "Stopped" {
            continue;
        }
        let metadata: HashMap<String, OwnedVariant> = player
            .get_property("Metadata")
            .await
            .map_err(|error| error.to_string())?;
        let title = metadata
            .get("xesam:title")
            .and_then(|value| String::try_from(value.try_clone().ok()?).ok())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let artist = metadata
            .get("xesam:artist")
            .and_then(|value| Vec::<String>::try_from(value.try_clone().ok()?).ok())
            .unwrap_or_default()
            .join(", ");
        let icon = if playback == "Playing" {
            "󰎈"
        } else {
            "󰏤"
        };
        let shown_title = SessionCollectors::truncate(&title, 20);
        let tooltip_artist = if artist.is_empty() {
            String::new()
        } else {
            format!(" ({})", Formatter::escape_pango(&artist))
        };
        let result = Formatter::state(
            format!("{icon} {}", Formatter::escape_pango(&shown_title)),
            format!(
                "Media: {}{}\nStatus: {playback}\n• Left click: play/pause\n• Right click: next\n• Middle click: previous",
                Formatter::escape_pango(&title),
                tooltip_artist
            ),
            &playback.to_lowercase(),
            None,
        );
        if playback == "Playing" {
            return Ok(result);
        }
        paused = Some(result);
    }
    Ok(paused.unwrap_or_else(|| {
        Formatter::plain_state("  No media", "No media is playing", "inactive")
    }))
}

async fn system_connection() -> Result<Connection, String> {
    Builder::system()
        .method_timeout(Duration::from_secs(2))
        .build()
        .await
        .map_err(|error| error.to_string())
}

async fn session_connection() -> Result<Connection, String> {
    Builder::session()
        .method_timeout(Duration::from_secs(2))
        .build()
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::SessionCollectors;

    #[test]
    fn pulse_volume_parser_reads_and_clamps_default_sink_volume() {
        assert_eq!(
            SessionCollectors::parse_volume("Volume: front-left: 65536 / 100% / 0.00 dB").unwrap(),
            100.0
        );
        assert_eq!(
            SessionCollectors::parse_volume("Volume: 172%\n").unwrap(),
            150.0
        );
        assert!(SessionCollectors::parse_volume("no volume").is_err());
    }

    #[test]
    fn media_title_truncation_respects_unicode_character_boundaries() {
        assert_eq!(SessionCollectors::truncate("a界bc", 3), "a界…");
        assert_eq!(SessionCollectors::truncate("short", 8), "short");
    }
}
