use crate::{format::Formatter, model::ModuleState};
use libc::{localtime_r, strftime, time_t, tm};
use std::{
    collections::HashMap,
    env,
    ffi::CStr,
    fs,
    mem::MaybeUninit,
    path::{Path, PathBuf},
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy)]
struct CpuCounters {
    total: u64,
    idle: u64,
}

struct RaplDomain {
    path: PathBuf,
    energy: u64,
    maximum: u64,
}

#[derive(Default)]
pub(super) struct LocalCollectors {
    cpu_previous: Option<CpuCounters>,
    network_previous: HashMap<String, (u64, u64)>,
    network_sampled_at: Option<Instant>,
    rapl_previous: HashMap<PathBuf, u64>,
    rapl_sampled_at: Option<Instant>,
}

struct BatteryReading {
    state: ModuleState,
    status: String,
    power_watts: Option<f64>,
}

impl LocalCollectors {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn cpu(&mut self) -> Result<ModuleState, String> {
        let input = fs::read_to_string("/proc/stat").map_err(|error| error.to_string())?;
        let (total, idle) = Self::parse_cpu_stat(&input)?;
        let counters = CpuCounters { total, idle };
        let Some(previous) = self.cpu_previous.replace(counters) else {
            return Ok(Formatter::plain_state(
                "󰪞 --%",
                "CPU usage is initializing",
                "initializing",
            ));
        };
        let total_delta = counters.total.saturating_sub(previous.total);
        let idle_delta = counters.idle.saturating_sub(previous.idle);
        if total_delta == 0 {
            return Err("CPU counters did not advance".to_owned());
        }
        let usage = (total_delta.saturating_sub(idle_delta) as f64 / total_delta as f64) * 100.0;
        let icon = Formatter::usage_icon(usage);
        Ok(Formatter::state(
            format!("{icon}{usage:.0}%"),
            format!("CPU usage: {usage:.1}%"),
            "normal",
            Some(usage),
        ))
    }

    pub(super) fn memory(&mut self) -> Result<ModuleState, String> {
        let input = fs::read_to_string("/proc/meminfo").map_err(|error| error.to_string())?;
        let (used_kib, total_kib) = Self::parse_meminfo(&input)?;
        let percentage = used_kib as f64 * 100.0 / total_kib as f64;
        let used_gib = used_kib as f64 / 1_048_576.0;
        let total_gib = total_kib as f64 / 1_048_576.0;
        Ok(Formatter::state(
            format!(
                "{}{}%",
                Formatter::usage_icon(percentage),
                percentage.round()
            ),
            format!("Memory: {used_gib:.1} GiB / {total_gib:.1} GiB ({percentage:.1}%)"),
            "normal",
            Some(percentage),
        ))
    }

    pub(super) fn network_speed(&mut self) -> Result<ModuleState, String> {
        let input = fs::read_to_string("/proc/net/dev").map_err(|error| error.to_string())?;
        let current = Self::parse_network_counters(&input, &network_exclusions());
        let now = Instant::now();
        let elapsed = self
            .network_sampled_at
            .replace(now)
            .map(|previous| now.duration_since(previous).as_secs_f64())
            .unwrap_or(0.0);
        let mut received_rate = 0.0;
        let mut transmitted_rate = 0.0;
        let mut details = Vec::new();
        for (interface, counters) in &current {
            let (received, transmitted) = self
                .network_previous
                .get(interface)
                .map(|previous| {
                    (
                        counters.0.saturating_sub(previous.0),
                        counters.1.saturating_sub(previous.1),
                    )
                })
                .unwrap_or((0, 0));
            let receive_speed = if elapsed > 0.0 {
                received as f64 / elapsed
            } else {
                0.0
            };
            let transmit_speed = if elapsed > 0.0 {
                transmitted as f64 / elapsed
            } else {
                0.0
            };
            received_rate += receive_speed;
            transmitted_rate += transmit_speed;
            details.push(format!(
                "• {}: ⇣ {}  ⇡ {}",
                Formatter::escape_pango(interface),
                Formatter::format_bytes(receive_speed),
                Formatter::format_bytes(transmit_speed)
            ));
        }
        self.network_previous = current;
        let received = Formatter::format_bytes(received_rate);
        let transmitted = Formatter::format_bytes(transmitted_rate);
        let detail_text = if details.is_empty() {
            "No included interfaces".to_owned()
        } else {
            details.join("\n")
        };
        Ok(Formatter::state(
            format!("<span size='7000'>⇣ {received}</span>\n<span size='7000'>⇡ {transmitted}</span>"),
            format!(
                "Network throughput\n\nDownload: {received}\nUpload: {transmitted}\n\nActive interfaces:\n{detail_text}"
            ),
            "custom-netspeed",
            None,
        ))
    }

    pub(super) fn backlight(&mut self) -> Result<ModuleState, String> {
        if env::var("WAYBAR_BACKLIGHT_ENABLED").is_ok_and(|value| value == "0") {
            return Ok(Formatter::plain_state(
                "󰃞",
                "Backlight display is disabled",
                "disabled",
            ));
        }
        let device = selected_backlight_device()?;
        let brightness = read_number(&device.join("brightness"))?;
        let maximum = read_number(&device.join("max_brightness"))?;
        if maximum == 0 {
            return Err(format!(
                "{} has a zero maximum brightness",
                device.display()
            ));
        }
        let percentage = (brightness as f64 * 100.0 / maximum as f64).clamp(0.0, 100.0);
        let icon = match percentage as u8 {
            0..=24 => "󰃞",
            25..=49 => "󰃝",
            50..=74 => "󰃟",
            _ => "󰃠",
        };
        Ok(Formatter::state(
            format!("{icon} {:.0}%", percentage),
            format!(
                "Screen brightness: {percentage:.0}% ({})",
                Formatter::escape_pango(&device.display().to_string())
            ),
            "normal",
            Some(percentage),
        )
        .with_target(
            &device
                .file_name()
                .ok_or("invalid device")?
                .to_string_lossy(),
        ))
    }

    pub(super) fn battery() -> Result<ModuleState, String> {
        Self::battery_at(Path::new("/sys/class/power_supply"))
    }

    pub(super) fn battery_at(root: &Path) -> Result<ModuleState, String> {
        read_battery(root)?
            .map(|reading| reading.state)
            .ok_or_else(|| "no system battery was found".to_owned())
    }

    pub(super) fn power(&mut self) -> ModuleState {
        let battery = read_battery(Path::new("/sys/class/power_supply"))
            .ok()
            .flatten();
        let power = battery
            .as_ref()
            .and_then(|reading| reading.power_watts)
            .filter(|w| *w > 0.0);
        let status = battery
            .as_ref()
            .map(|reading| reading.status.as_str())
            .unwrap_or_default();
        self.read_power(power, status)
    }

    pub(super) fn clock(&mut self) -> Result<ModuleState, String> {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_secs() as time_t;
        let mut local = MaybeUninit::<tm>::uninit();
        let result = unsafe { localtime_r(&timestamp, local.as_mut_ptr()) };
        if result.is_null() {
            return Err("localtime_r could not convert the current time".to_owned());
        }
        let local = unsafe { local.assume_init() };
        let time_text = format_time(&local, c"%I:%M %p")?;
        let date_text = format_time(&local, c"%A, %d/%m")?;
        let tooltip = format_time(&local, c"%Y年%m月%d日 %A")?;
        Ok(Formatter::state(
            format!("{time_text}\n{date_text}"),
            tooltip,
            "normal",
            None,
        ))
    }

    pub(super) fn gamemode(&mut self) -> Result<ModuleState, String> {
        let cache = env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
            .ok_or_else(|| "XDG_CACHE_HOME and HOME are both unset".to_owned())?;
        if cache.join("niri_gamemode").is_file() {
            Ok(Formatter::plain_state("", "Game mode: enabled", "active"))
        } else {
            Ok(Formatter::plain_state(
                "",
                "Game mode: disabled",
                "inactive",
            ))
        }
    }

    fn read_power(&mut self, battery_power: Option<f64>, battery_status: &str) -> ModuleState {
        if env::var("WAYBAR_POWER_ENABLED").is_ok_and(|value| value == "0") {
            return Formatter::plain_state("⚡ --W", "Power display is disabled", "disabled");
        }
        let cpu_reading = self.rapl_watts().or_else(read_cpu_hwmon_watts);
        let gpu_reading = read_nvidia_watts().or_else(read_gpu_hwmon_watts);
        let discharging = battery_status == "Discharging";
        let total = match battery_power.filter(|_| discharging) {
            Some(watts) => watts,
            None if cpu_reading.is_some() || gpu_reading.is_some() => {
                cpu_reading.unwrap_or_default() + gpu_reading.unwrap_or_default()
            }
            None => {
                return Formatter::unavailable(
                    "no readable RAPL, hwmon, battery, or NVIDIA power sensor",
                )
            }
        };
        let mut classes = if discharging {
            "discharging".to_owned()
        } else if battery_status == "Charging" {
            "charging".to_owned()
        } else {
            "normal".to_owned()
        };
        classes.push_str(if total > 75.0 {
            " high"
        } else if total > 30.0 {
            " medium"
        } else {
            " low"
        });
        let state_line = if discharging {
            "Battery discharging".to_owned()
        } else if battery_status == "Charging" {
            "Battery charging".to_owned()
        } else {
            "AC power".to_owned()
        };
        Formatter::state(
            format!("⚡ {total:.1}W"),
            format!(
                "Hardware power: {total:.1} W\nCPU package: {}\nGPU: {}\nPower source: {state_line}",
                Self::format_power_sensor(cpu_reading),
                Self::format_power_sensor(gpu_reading),
            ),
            &classes,
            None,
        )
    }

    fn rapl_watts(&mut self) -> Option<f64> {
        let domains = rapl_domains();
        if domains.is_empty() {
            return None;
        }
        let now = Instant::now();
        let elapsed = self
            .rapl_sampled_at
            .replace(now)
            .map(|previous| now.duration_since(previous).as_secs_f64())
            .unwrap_or(0.0);
        let mut watts = 0.0;
        let mut found = false;
        let mut next_previous = HashMap::new();
        for domain in domains {
            if let Some(previous) = self.rapl_previous.get(&domain.path) {
                if elapsed > 0.0 {
                    let energy_delta = if domain.energy >= *previous {
                        domain.energy - previous
                    } else if domain.maximum > *previous {
                        domain
                            .energy
                            .saturating_add(domain.maximum)
                            .saturating_sub(*previous)
                    } else {
                        0
                    };
                    watts += energy_delta as f64 / elapsed / 1_000_000.0;
                    found = true;
                }
            }
            next_previous.insert(domain.path, domain.energy);
        }
        self.rapl_previous = next_previous;
        found.then_some(watts)
    }

    pub(super) fn parse_cpu_stat(input: &str) -> Result<(u64, u64), String> {
        let line = input
            .lines()
            .next()
            .ok_or_else(|| "/proc/stat has no aggregate CPU line".to_owned())?;
        let values = line
            .split_whitespace()
            .skip(1)
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("invalid /proc/stat counter: {error}"))?;
        if values.len() < 4 {
            return Err("/proc/stat CPU line has fewer than four counters".to_owned());
        }
        let total = values
            .iter()
            .take(8)
            .fold(0_u64, |sum, value| sum.saturating_add(*value));
        let idle = values[3].saturating_add(values.get(4).copied().unwrap_or(0));
        Ok((total, idle))
    }

    pub(super) fn parse_meminfo(input: &str) -> Result<(u64, u64), String> {
        let values: HashMap<_, _> = input
            .lines()
            .filter_map(|line| {
                let (key, value) = line.split_once(':')?;
                let amount = value.split_whitespace().next()?.parse::<u64>().ok()?;
                Some((key, amount))
            })
            .collect();
        let total = *values
            .get("MemTotal")
            .ok_or_else(|| "/proc/meminfo is missing MemTotal".to_owned())?;
        let available = *values
            .get("MemAvailable")
            .ok_or_else(|| "/proc/meminfo is missing MemAvailable".to_owned())?;
        Ok((total.saturating_sub(available), total))
    }

    pub(super) fn parse_network_counters(
        input: &str,
        excluded: &[String],
    ) -> HashMap<String, (u64, u64)> {
        input
            .lines()
            .filter_map(|line| {
                let (interface, counters) = line.split_once(':')?;
                let interface = interface.trim();
                if interface.is_empty()
                    || excluded
                        .iter()
                        .any(|pattern| matches_pattern(interface, pattern))
                {
                    return None;
                }
                let values = counters
                    .split_whitespace()
                    .map(str::parse::<u64>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                if values.len() < 9 {
                    return None;
                }
                Some((interface.to_owned(), (values[0], values[8])))
            })
            .collect()
    }

    pub(super) fn format_power_sensor(watts: Option<f64>) -> String {
        watts
            .map(|value| format!("{value:.1} W"))
            .unwrap_or_else(|| "unavailable".to_owned())
    }
}

fn matches_pattern(interface: &str, pattern: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(last) = parts.next_back() else {
        return interface == first;
    };
    let Some(mut rest) = interface
        .strip_prefix(first)
        .and_then(|s| s.strip_suffix(last))
    else {
        return false;
    };
    for part in parts {
        let Some((_, tail)) = rest.split_once(part) else {
            return false;
        };
        rest = tail;
    }
    true
}

fn network_exclusions() -> Vec<String> {
    env::var("WAYBAR_NETWORK_EXCLUDE_INTERFACES")
        .ok()
        .map(|value| {
            value
                .split(',')
                .filter(|pattern| !pattern.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_else(|| {
            ["lo", "docker*", "veth*", "br-*", "virbr*"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        })
}

fn selected_backlight_device() -> Result<PathBuf, String> {
    let root = Path::new("/sys/class/backlight");
    if let Ok(configured) = env::var("WAYBAR_BACKLIGHT_DEVICE") {
        if !configured.is_empty() {
            let selected = root.join(&configured);
            if selected.join("brightness").is_file() {
                return Ok(selected);
            }
            return Err(format!(
                "configured backlight device '{}' is unavailable",
                configured
            ));
        }
    }
    let entries = fs::read_dir(root).map_err(|error| error.to_string())?;
    let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.join("brightness").is_file() && path.join("max_brightness").is_file() {
            return Ok(path);
        }
    }
    Err("no readable backlight device was found".to_owned())
}

fn read_number(path: &Path) -> Result<u64, String> {
    let value = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    value
        .trim()
        .parse::<u64>()
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn read_battery(root: &Path) -> Result<Option<BatteryReading>, String> {
    let entries = fs::read_dir(root).map_err(|error| error.to_string())?;
    let mut batteries = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = fs::read_to_string(path.join("type")) else {
            continue;
        };
        if kind.trim() == "Battery"
            && !fs::read_to_string(path.join("scope")).is_ok_and(|s| s.trim() == "Device")
            && read_number(&path.join("present")).ok() != Some(0)
        {
            batteries.push(path);
        }
    }
    if batteries.is_empty() {
        return Ok(None);
    }
    let mut total_now = 0.0;
    let mut percentages = Vec::new();
    let mut complete_energy = true;
    let mut total_full = 0.0;
    let mut total_power = 0.0_f64;
    let mut has_power = true;
    let mut status = String::from("Unknown");
    for battery in &batteries {
        if let Ok(value) = fs::read_to_string(battery.join("status")) {
            let candidate = value.trim();
            if candidate == "Discharging" || candidate == "Charging" || status == "Unknown" {
                status = candidate.to_owned();
            }
        }
        if let Some((now, full)) = read_energy_pair(battery) {
            percentages.push(now * 100.0 / full);
            total_now += now;
            total_full += full;
        } else if let Some(percent) = charge_percent(battery) {
            complete_energy = false;
            percentages.push(percent);
        } else {
            return Err("battery capacity and energy values are unreadable".to_owned());
        }
        if let Some(power) = read_battery_power(battery) {
            total_power += power;
        } else {
            has_power = false;
        }
    }
    let percent = if complete_energy {
        total_now * 100.0 / total_full
    } else {
        // Without voltage, only the per-battery percentages are comparable.
        percentages.iter().sum::<f64>() / percentages.len() as f64
    }
    .clamp(0.0, 100.0);
    let battery_power = has_power.then_some(total_power);
    let eta = if complete_energy && has_power && total_power > 0.0 {
        let wh = match status.as_str() {
            "Charging" => Some((total_full - total_now).max(0.0)),
            "Discharging" => Some(total_now),
            _ => None,
        };
        wh.map(|value| (value / total_power * 3600.0) as u64)
    } else {
        None
    };
    let icon = battery_icon(percent);
    let class = if percent <= 15.0 {
        "critical"
    } else if percent <= 30.0 {
        "warning"
    } else {
        "normal"
    };
    let shown_icon = match status.as_str() {
        "Charging" => "󰂄",
        "Full" => "󰂅",
        _ => icon,
    };
    let estimate = eta
        .map(Formatter::format_duration)
        .unwrap_or_else(|| "unknown".to_owned());
    let state = Formatter::state(
        format!("{percent:.0}% {shown_icon}"),
        format!("Battery: {percent:.0}% · {status} · time remaining: {estimate}"),
        class,
        Some(percent),
    );
    Ok(Some(BatteryReading {
        state,
        status,
        power_watts: battery_power,
    }))
}

fn read_energy_pair(path: &Path) -> Option<(f64, f64)> {
    // sysfs reports µWh or µAh. Normalize both to Wh before summing batteries.
    if let (Ok(now), Ok(full)) = (
        read_number(&path.join("energy_now")),
        read_number(&path.join("energy_full")),
    ) {
        if full > 0 {
            return Some((now as f64 / 1e6, full as f64 / 1e6));
        }
    }
    let now = read_number(&path.join("charge_now")).ok()?;
    let full = read_number(&path.join("charge_full")).ok()?;
    let voltage = ["voltage_min_design", "voltage_now"]
        .iter()
        .find_map(|name| read_number(&path.join(name)).ok().filter(|v| *v > 0))?;
    let factor = voltage as f64 / 1e12;
    (full > 0).then_some((now as f64 * factor, full as f64 * factor))
}

fn charge_percent(path: &Path) -> Option<f64> {
    if let Ok(capacity) = read_number(&path.join("capacity")) {
        return Some(capacity as f64);
    }
    let now = read_number(&path.join("charge_now")).ok()?;
    let full = read_number(&path.join("charge_full")).ok()?;
    (full > 0).then(|| now as f64 * 100.0 / full as f64)
}

fn read_battery_power(path: &Path) -> Option<f64> {
    if let Ok(power) = read_number(&path.join("power_now")) {
        return Some(power as f64 / 1_000_000.0);
    }
    let current = read_number(&path.join("current_now")).ok()?;
    let voltage = read_number(&path.join("voltage_now")).ok()?;
    Some(current as f64 * voltage as f64 / 1_000_000_000_000.0)
}

fn battery_icon(percent: f64) -> &'static str {
    match percent as u8 {
        0..=10 => "󰁺",
        11..=20 => "󰁻",
        21..=30 => "󰁼",
        31..=40 => "󰁽",
        41..=50 => "󰁾",
        51..=60 => "󰁿",
        61..=70 => "󰂀",
        71..=80 => "󰂁",
        81..=90 => "󰂂",
        _ => "󰁹",
    }
}

fn rapl_domains() -> Vec<RaplDomain> {
    let Ok(entries) = fs::read_dir("/sys/class/powercap") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = fs::read_to_string(path.join("name")).ok()?;
            if name.to_lowercase().contains("core")
                || name.to_lowercase().contains("dram")
                || name.to_lowercase().contains("uncore")
            {
                return None;
            }
            let energy = read_number(&path.join("energy_uj")).ok()?;
            let maximum = read_number(&path.join("max_energy_range_uj")).unwrap_or_default();
            Some(RaplDomain {
                path,
                energy,
                maximum,
            })
        })
        .collect()
}

fn read_cpu_hwmon_watts() -> Option<f64> {
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = fs::read_to_string(path.join("name")).unwrap_or_default();
        if ["k10temp", "zenpower", "coretemp"]
            .iter()
            .any(|known| name.trim().contains(known))
        {
            if let Ok(power) = read_number(&path.join("power1_input")) {
                return Some(power as f64 / 1_000_000.0);
            }
        }
    }
    None
}

fn read_gpu_hwmon_watts() -> Option<f64> {
    let cards = fs::read_dir("/sys/class/drm").ok()?;
    let readings: Vec<_> = cards
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("card"))
        .map(|entry| entry.path().join("device/hwmon"))
        .filter_map(|root| fs::read_dir(root).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            read_number(&path.join("power1_average"))
                .or_else(|_| read_number(&path.join("power1_input")))
                .ok()
        })
        .map(|power| power as f64 / 1_000_000.0)
        .collect();
    (!readings.is_empty()).then(|| readings.into_iter().sum())
}

fn read_nvidia_watts() -> Option<f64> {
    let binary = env::var("WAYBAR_NVIDIA_SMI").ok()?;
    if binary.is_empty() {
        return None;
    }
    let output = Command::new("timeout")
        .args(["-k", "1s", "3s", &binary])
        .args(["--query-gpu=power.draw", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let values: Vec<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<f64>().ok())
        .collect();
    (!values.is_empty()).then(|| values.into_iter().sum())
}

fn format_time(local: &tm, format: &CStr) -> Result<String, String> {
    let mut output = [0_u8; 128];
    let written = unsafe {
        strftime(
            output.as_mut_ptr().cast(),
            output.len(),
            format.as_ptr(),
            local,
        )
    };
    if written == 0 {
        return Err("strftime returned an empty date string".to_owned());
    }
    String::from_utf8(output[..written].to_vec()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::LocalCollectors;
    use serde_json::to_value;
    use std::{env, fs, process};

    #[test]
    fn clock_has_two_lines_and_a_valid_date() {
        let clock = to_value(LocalCollectors::new().clock().unwrap()).unwrap();
        let text = clock["text"].as_str().unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.starts_with(|c: char| c.is_ascii_digit()));
        assert!(clock["tooltip"].as_str().unwrap().contains("年"));
    }

    #[test]
    fn network_globs_match_whole_interface_names() {
        for pattern in ["*eth*", "v*h0", "v*th*", "*0", "veth0", "*"] {
            assert!(
                LocalCollectors::parse_network_counters(
                    "veth0: 1 0 0 0 0 0 0 0 2",
                    &[pattern.to_owned()]
                )
                .is_empty(),
                "{pattern}"
            );
        }
        assert_eq!(
            LocalCollectors::parse_network_counters("lo: 1 0 0 0 0 0 0 0 2", &[])["lo"],
            (1, 2)
        );
    }

    #[test]
    fn battery_energy_units_and_external_devices() {
        let root = env::temp_dir().join(format!("waybar-battery-{}", process::id()));
        fs::create_dir(&root).unwrap();
        let battery = root.join("BAT0");
        fs::create_dir(&battery).unwrap();
        for (key, value) in [
            ("type", "Battery"),
            ("status", "Discharging"),
            ("charge_now", "4000000"),
            ("charge_full", "8000000"),
            ("voltage_now", "12000000"),
            ("power_now", "12000000"),
        ] {
            fs::write(battery.join(key), value).unwrap();
        }
        for (name, (key, value)) in [("mouse", ("scope", "Device")), ("spare", ("present", "0"))] {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::write(path.join("type"), "Battery").unwrap();
            fs::write(path.join(key), value).unwrap();
        }
        let snapshot = || to_value(LocalCollectors::battery_at(&root).unwrap()).unwrap();
        assert_eq!(snapshot()["percentage"], 50.0);
        assert!(snapshot()["tooltip"].as_str().unwrap().contains("4h 0m"));
        let second = root.join("BAT1");
        fs::create_dir(&second).unwrap();
        for (key, value) in [
            ("type", "Battery"),
            ("energy_now", "24000000"),
            ("energy_full", "24000000"),
        ] {
            fs::write(second.join(key), value).unwrap();
        }
        assert_eq!(snapshot()["percentage"], 60.0);
        fs::remove_file(battery.join("voltage_now")).unwrap();
        assert_eq!(snapshot()["percentage"], 75.0);
        assert!(snapshot()["tooltip"].as_str().unwrap().contains("unknown"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cpu_usage_counters_exclude_guest_time_and_include_iowait() {
        let counters = LocalCollectors::parse_cpu_stat("cpu 100 2 30 400 10 5 6 7 8 9\n").unwrap();

        assert_eq!(counters, (560, 410));
    }

    #[test]
    fn memory_parser_uses_mem_available() {
        let (used, total) =
            LocalCollectors::parse_meminfo("MemTotal: 1000 kB\nMemAvailable: 250 kB\n").unwrap();

        assert_eq!((used, total), (750, 1000));
    }

    #[test]
    fn network_parser_aggregates_only_included_interfaces() {
        let input =
            "  lo: 10 0 0 0 0 0 0 0 20 0 0 0 0 0 0 0\n eth0: 100 0 0 0 0 0 0 0 200 0 0 0 0 0 0 0\n";
        let counters = LocalCollectors::parse_network_counters(
            input,
            &["lo".to_owned(), "docker*".to_owned()],
        );

        assert_eq!(counters.len(), 1);
        assert_eq!(counters["eth0"], (100, 200));
    }

    #[test]
    fn missing_power_sensor_is_reported_as_unavailable() {
        assert_eq!(LocalCollectors::format_power_sensor(None), "unavailable");
        assert_eq!(LocalCollectors::format_power_sensor(Some(12.5)), "12.5 W");
    }
}
