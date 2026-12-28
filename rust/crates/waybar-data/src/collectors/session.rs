use crate::{format::Formatter, hub::Hub, model::ModuleState};
use futures_util::{stream::select_all, StreamExt};
use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        mpsc::{sync_channel, RecvTimeoutError},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zbus::{
    block_on,
    connection::Builder,
    fdo::{DBusProxy, ObjectManagerProxy, PropertiesChanged},
    message::Type,
    Connection, MatchRule, Message, MessageStream, OwnedObjectPath, OwnedVariant, Proxy,
    Result as BusResult,
};
use zruntime::spawn;

const NM_NAME: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_INTERFACE: &str = "org.freedesktop.NetworkManager";
const BLUEZ_INTERFACE_ADAPTER: &str = "org.bluez.Adapter1";
const BLUEZ_INTERFACE_DEVICE: &str = "org.bluez.Device1";

const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
pub(super) enum Source {
    Network,
    Bluetooth,
    Media,
}

impl Source {
    pub(super) fn start(self, hub: Arc<Hub>, interval: Duration) {
        let module = match self {
            Self::Network => "network",
            Self::Bluetooth => "bluetooth",
            Self::Media => "media",
        };
        thread::Builder::new()
            .name(format!("waybar-data-{module}"))
            .spawn(move || {
                let mut previous_error = None;
                loop {
                    let result = self.watch(&hub, module, interval);
                    if let Err(error) = result {
                        if previous_error.as_ref() != Some(&error) {
                            eprintln!("waybar-data collector {module}: {error}");
                            previous_error = Some(error.clone());
                        }
                        hub.publish(module, self.fallback(&error));
                    }
                    thread::sleep(RETRY.min(interval));
                }
            })
            .expect("failed to start D-Bus collector");
    }

    fn fallback(self, error: &str) -> ModuleState {
        match self {
            Self::Network => kernel_network_fallback(error),
            _ => Formatter::unavailable(error),
        }
    }

    fn watch(self, hub: &Hub, module: &str, interval: Duration) -> Result<(), String> {
        let bus = block_on(
            match self {
                Self::Media => Builder::session(),
                _ => Builder::system(),
            }
            .method_timeout(Duration::from_secs(2))
            .build(),
        )
        .map_err(|e| e.to_string())?;
        let (send, changes) = sync_channel(1);
        // Drain signals even during slow queries and coalesce bursts into one refresh.
        let listener = match block_on(self.subscribe(&bus)) {
            Ok(streams) => Some(spawn(async move {
                let mut events = select_all(streams);
                while let Some(Ok(message)) = events.next().await {
                    if self.relevant(message) {
                        let _ = send.try_send(());
                    }
                }
            })),
            Err(error) => {
                eprintln!("waybar-data {module} subscription: {error}");
                None
            }
        };
        loop {
            let result = block_on(async {
                match self {
                    Self::Network => network_manager_state(&bus).await,
                    Self::Bluetooth => bluetooth_state(&bus).await,
                    Self::Media => media_state(&bus).await,
                }
            });
            let network_error = match result {
                Ok(state) => {
                    hub.publish(module, state);
                    None
                }
                Err(error) => {
                    hub.publish(module, self.fallback(&error));
                    matches!(self, Self::Network).then_some(error)
                }
            };
            if listener.is_none() || bus.is_closed() {
                return Ok(());
            }
            // Keep route changes visible while NetworkManager is unavailable,
            // without probing D-Bus again until an event or the full sync.
            let synced = Instant::now();
            loop {
                let remaining = interval.saturating_sub(synced.elapsed());
                let wait = if network_error.is_some() {
                    remaining.min(RETRY)
                } else {
                    remaining
                };
                match changes.recv_timeout(wait) {
                    Ok(()) => {
                        thread::sleep(Duration::from_millis(80));
                        let _ = changes.try_recv();
                        break;
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err("D-Bus disconnected".to_owned())
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(error) = network_error
                            .as_deref()
                            .filter(|_| synced.elapsed() < interval)
                        {
                            hub.publish(module, kernel_network_fallback(error));
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }

    async fn subscribe(self, bus: &Connection) -> BusResult<Vec<MessageStream>> {
        let signal = || MatchRule::builder().msg_type(Type::Signal);
        let owners = signal()
            .sender("org.freedesktop.DBus")
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged");
        let properties = signal()
            .interface("org.freedesktop.DBus.Properties")
            .member("PropertiesChanged");
        let rules = match self {
            Self::Network => vec![
                owners.add_arg(NM_NAME).build()?,
                properties.sender(NM_NAME).path_namespace(NM_PATH).build()?,
            ],
            Self::Bluetooth => vec![
                owners.add_arg("org.bluez").build()?,
                properties
                    .sender("org.bluez")
                    .path_namespace("/org/bluez")
                    .build()?,
                signal()
                    .sender("org.bluez")
                    .interface("org.freedesktop.DBus.ObjectManager")
                    .build()?,
            ],
            Self::Media => vec![
                owners.arg0ns("org.mpris.MediaPlayer2").build()?,
                properties
                    .path("/org/mpris/MediaPlayer2")
                    .add_arg("org.mpris.MediaPlayer2.Player")
                    .build()?,
            ],
        };
        let mut streams = Vec::new();
        for rule in rules {
            streams.push(MessageStream::for_match_rule(rule, bus, None).await?);
        }
        Ok(streams)
    }

    fn relevant(self, message: Message) -> bool {
        let Some(signal) = PropertiesChanged::from_message(message) else {
            return true;
        };
        let Ok(args) = signal.args() else {
            return false;
        };
        let keys: &[&str] = match (self, args.interface_name.as_str()) {
            (Self::Bluetooth, BLUEZ_INTERFACE_DEVICE) => &["Connected"],
            (Self::Bluetooth, BLUEZ_INTERFACE_ADAPTER) => &["Powered"],
            (Self::Media, "org.mpris.MediaPlayer2.Player") => &["PlaybackStatus", "Metadata"],
            (Self::Network, NM_INTERFACE) => &["PrimaryConnection", "State"],
            (Self::Network, "org.freedesktop.NetworkManager.Connection.Active") => {
                &["Id", "Type", "Devices", "State"]
            }
            (Self::Network, "org.freedesktop.NetworkManager.Device.Wireless") => {
                &["ActiveAccessPoint"]
            }
            (Self::Network, "org.freedesktop.NetworkManager.AccessPoint") => &["Strength", "Ssid"],
            _ => return false,
        };
        keys.iter().any(|key| {
            args.changed_properties.contains_key(*key) || args.invalidated_properties.contains(key)
        })
    }

    pub(super) fn has_default_route(ipv4: &str, ipv6: &str, active: impl Fn(&str) -> bool) -> bool {
        let usable = |name: &str, flags: &str| {
            // RTF_UP without RTF_REJECT. IPv6 includes unreachable defaults on lo.
            name != "lo"
                && u32::from_str_radix(flags, 16).is_ok_and(|bits| bits & 0x201 == 1)
                && active(name)
        };
        ipv4.lines().any(|line| {
            matches!(line.split_whitespace().collect::<Vec<_>>().as_slice(),
                [name, "00000000", _, flags, _, _, _, "00000000", ..] if usable(name, flags))
        }) || ipv6.lines().any(|line| {
            matches!(line.split_whitespace().collect::<Vec<_>>().as_slice(),
                ["00000000000000000000000000000000", "00", _, _, _, _, _, _, flags, name] if usable(name, flags))
        })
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

async fn network_manager_state(connection: &Connection) -> Result<ModuleState, String> {
    let manager = Proxy::new(connection, NM_NAME, NM_PATH, NM_INTERFACE)
        .await
        .map_err(|error| error.to_string())?;
    let path: OwnedObjectPath = manager
        .get_property("PrimaryConnection")
        .await
        .map_err(|error| error.to_string())?;
    if path.as_str() != "/" {
        let active_connection = Proxy::new(
            connection,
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
                let (name, signal) = wireless_access_point(connection, &device).await?;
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
    let ipv4 = fs::read_to_string("/proc/net/route").unwrap_or_default();
    let ipv6 = fs::read_to_string("/proc/net/ipv6_route").unwrap_or_default();
    let connected = Source::has_default_route(&ipv4, &ipv6, |name| {
        let device = Path::new("/sys/class/net").join(name);
        let state = fs::read_to_string(device.join("operstate")).unwrap_or_default();
        match state.trim() {
            "up" => true,
            "unknown" => fs::read_to_string(device.join("carrier")).is_ok_and(|v| v.trim() == "1"),
            _ => false,
        }
    });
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

async fn bluetooth_state(connection: &Connection) -> Result<ModuleState, String> {
    let manager = ObjectManagerProxy::new(connection, "org.bluez", "/")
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

async fn media_state(connection: &Connection) -> Result<ModuleState, String> {
    let dbus = DBusProxy::new(connection)
        .await
        .map_err(|error| error.to_string())?;
    let mut names = dbus.list_names().await.map_err(|error| error.to_string())?;
    names.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    let mut paused = None;
    for name in names
        .into_iter()
        .filter(|name| name.as_str().starts_with("org.mpris.MediaPlayer2."))
    {
        let Ok(player) = Proxy::new(
            connection,
            name.as_str(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        )
        .await
        else {
            continue;
        };
        let Ok(playback) = player.get_property::<String>("PlaybackStatus").await else {
            continue;
        };
        if !matches!(playback.as_str(), "Playing" | "Paused") {
            continue;
        }
        let Ok(metadata) = player
            .get_property::<HashMap<String, OwnedVariant>>("Metadata")
            .await
        else {
            continue;
        };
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
        let shown_title = Source::truncate(&title, 20);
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
        ).with_target(name.as_str().trim_start_matches("org.mpris.MediaPlayer2."));
        if playback == "Playing" {
            return Ok(result);
        }
        paused = Some(result);
    }
    Ok(paused.unwrap_or_else(|| {
        Formatter::plain_state("  No media", "No media is playing", "inactive")
    }))
}

#[cfg(test)]
mod tests {
    use super::Source;

    #[test]
    fn fallback_requires_a_usable_default_route_on_the_active_link() {
        let active = |name: &str| name == "eth0";
        let route = "eth0 00000000 0100000A 0003 0 0 100 00000000";
        assert!(Source::has_default_route(route, "", active));
        assert!(!Source::has_default_route(route, "", |_| false));
        for invalid in [
            "eth0 00000000 00000000 0001 0 0 100 00000080",
            "eth0 00000000 0100000A 0201 0 0 100 00000000",
            "eth0 00000000 0100000A 0000 0 0 100 00000000",
            "lo 00000000 0100000A 0001 0 0 100 00000000",
        ] {
            assert!(!Source::has_default_route(invalid, "", |_| true));
        }
        let v6 = "00000000000000000000000000000000 00 00000000000000000000000000000000 00 fe800000000000000000000000000001 00000064 0 0 00000003 eth0";
        assert!(Source::has_default_route("", v6, active));
        assert!(!Source::has_default_route(
            "",
            &v6.replace("00000003", "00200200"),
            active
        ));
    }

    #[test]
    fn media_title_truncation_respects_unicode_character_boundaries() {
        assert_eq!(Source::truncate("a界bc", 3), "a界…");
        assert_eq!(Source::truncate("short", 8), "short");
    }
}
