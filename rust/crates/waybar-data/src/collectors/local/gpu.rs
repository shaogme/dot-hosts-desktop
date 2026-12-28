use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct GpuPower {
    last_query: Option<Instant>,
    cached: Option<f64>,
}

impl GpuPower {
    pub(super) fn watts(&mut self, discharging: bool) -> Option<f64> {
        let binary = env::var("WAYBAR_NVIDIA_SMI").unwrap_or_default();
        self.sample(Path::new("/sys/bus/pci/drivers"), discharging, &binary)
    }

    fn sample(&mut self, drivers: &Path, discharging: bool, binary: &str) -> Option<f64> {
        let mut hardware = Vec::new();
        for driver in ["amdgpu", "nouveau"] {
            for device in devices(&drivers.join(driver)) {
                // Integrated AMD PPT can include CPU package power.
                if driver == "amdgpu" && !device.join("mem_info_vram_vendor").exists() {
                    continue;
                }
                if is_active(&device) {
                    hardware.extend(hwmon_watts(&device));
                }
            }
        }
        let nvidia = devices(&drivers.join("nvidia"));
        // nvidia-smi enumerates all cards and may wake a suspended sibling.
        let query = !discharging
            && !binary.is_empty()
            && !nvidia.is_empty()
            && nvidia.iter().all(|device| is_active(device));
        if let Some(watts) = self.nvidia_watts(query, binary) {
            hardware.push(watts);
        } else if !discharging {
            for device in nvidia {
                if is_active(&device) {
                    hardware.extend(hwmon_watts(&device));
                }
            }
        }
        (!hardware.is_empty()).then(|| hardware.iter().sum())
    }

    fn nvidia_watts(&mut self, query: bool, binary: &str) -> Option<f64> {
        if !query {
            self.cached = None;
            return None;
        }
        if self
            .last_query
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(10))
        {
            self.last_query = Some(Instant::now());
            self.cached = read_nvidia_watts(binary);
        }
        self.cached
    }
}

fn devices(driver: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(driver) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().contains(':'))
        .map(|entry| entry.path())
        .collect()
}

fn is_active(device: &Path) -> bool {
    fs::read_to_string(device.join("power/runtime_status"))
        .is_ok_and(|status| matches!(status.trim(), "active" | "unsupported"))
}

fn hwmon_watts(device: &Path) -> Option<f64> {
    fs::read_dir(device.join("hwmon"))
        .ok()?
        .flatten()
        .find_map(|entry| {
            ["power1_average", "power1_input"].iter().find_map(|name| {
                let value = fs::read_to_string(entry.path().join(name)).ok()?;
                Some(value.trim().parse::<u64>().ok()? as f64 / 1e6)
            })
        })
}

fn read_nvidia_watts(binary: &str) -> Option<f64> {
    let output = Command::new("timeout")
        .args(["-k", "1s", "3s", binary])
        .args(["--query-gpu=power.draw", "--format=csv,noheader,nounits"])
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let values: Vec<_> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<f64>().ok())
        .filter(|watts| watts.is_finite() && *watts >= 0.0)
        .collect();
    (!values.is_empty()).then(|| values.into_iter().sum())
}

#[cfg(test)]
mod tests {
    use super::GpuPower;
    use std::{env, fs, process, time::Instant};

    #[test]
    fn ignores_integrated_ppt_and_skips_suspended_or_discharging_nvidia() {
        let root = env::temp_dir().join(format!("waybar-gpus-{}", process::id()));
        let mut gpu = GpuPower::default();
        for slot in ["amdgpu/0:0", "amdgpu/0:1", "nvidia/0:2"] {
            let device = root.join(slot);
            fs::create_dir_all(device.join("power")).unwrap();
            fs::write(device.join("power/runtime_status"), "active").unwrap();
            fs::create_dir_all(device.join("hwmon/hwmon0")).unwrap();
            fs::write(device.join("hwmon/hwmon0/power1_input"), "20000000").unwrap();
        }
        fs::write(root.join("amdgpu/0:1/mem_info_vram_vendor"), "micron").unwrap();
        let status = root.join("nvidia/0:2/power/runtime_status");
        assert_eq!(gpu.sample(&root, true, "unused"), Some(20.0));
        assert!(gpu.last_query.is_none());
        fs::write(&status, "suspended").unwrap();
        assert_eq!(gpu.sample(&root, false, "unused"), Some(20.0));
        assert!(gpu.last_query.is_none());
        fs::write(&status, "active").unwrap();
        gpu.last_query = Some(Instant::now());
        gpu.cached = Some(33.0);
        assert_eq!(gpu.sample(&root, false, "unused"), Some(53.0));
        fs::write(&status, "suspended").unwrap();
        assert_eq!(gpu.sample(&root, false, "unused"), Some(20.0));
        fs::remove_dir_all(root).unwrap();
    }
}
