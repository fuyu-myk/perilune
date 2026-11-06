//! Linux, best effort: everything comes from /proc, /sys and /etc, so nothing is cached.

use std::fs;
use std::path::Path;

use super::{
    Battery, Memory, SystemInfo, battery_state, env_lookup, format_cpu, format_packages,
    format_uptime, kernel, packages, terminal, title,
};

const KIB: u64 = 1024;

pub(super) fn gather(_cache_dir: &Path) -> SystemInfo {
    let read = |path: &str| fs::read_to_string(path).ok();
    let uname = rustix::system::uname();
    let arch = uname.machine().to_string_lossy();
    SystemInfo {
        title: title(&env_lookup, &uname.nodename().to_string_lossy()),
        os: read("/etc/os-release")
            .or_else(|| read("/usr/lib/os-release"))
            .and_then(|text| os_name(&text))
            .map(|name| format!("{name} {arch}").trim_end().to_owned()),
        host: model_name(&read),
        kernel: kernel(&uname),
        uptime: read("/proc/uptime")
            .as_deref()
            .and_then(uptime_seconds)
            .map(format_uptime),
        packages: format_packages(&packages::linux(Path::new("/"))),
        terminal: terminal(&env_lookup),
        cpu: read("/proc/cpuinfo").as_deref().and_then(|cpuinfo| {
            let max_hz = read("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
                .and_then(|khz| khz.trim().parse::<u64>().ok())
                .map(|khz| khz.saturating_mul(1_000));
            cpu(cpuinfo, max_hz)
        }),
        gpu: None,
        memory: read("/proc/meminfo").as_deref().and_then(memory),
        battery: battery(Path::new("/sys/class/power_supply")),
    }
}

/// `PRETTY_NAME` from os-release, else `NAME` and `VERSION_ID`.
fn os_name(os_release: &str) -> Option<String> {
    let field = |key: &str| {
        os_release.lines().find_map(|line| {
            let value = line.strip_prefix(key)?.strip_prefix('=')?;
            let value = value.trim().trim_matches('"').trim_matches('\'');
            (!value.is_empty()).then_some(value)
        })
    };
    field("PRETTY_NAME").map(str::to_owned).or_else(|| {
        match (field("NAME")?, field("VERSION_ID")) {
            (name, Some(version)) => Some(format!("{name} {version}")),
            (name, None) => Some(name.to_owned()),
        }
    })
}

/// The DMI product name on PCs, or the device tree model on boards like the Raspberry Pi.
fn model_name(read: &impl Fn(&str) -> Option<String>) -> Option<String> {
    [
        "/sys/devices/virtual/dmi/id/product_name",
        "/sys/firmware/devicetree/base/model",
    ]
    .into_iter()
    .filter_map(read)
    .map(|name| {
        name.trim_matches(|c: char| c.is_whitespace() || c == '\0')
            .to_owned()
    })
    .find(|name| !name.is_empty() && name != "To Be Filled By O.E.M.")
}

fn uptime_seconds(proc_uptime: &str) -> Option<u64> {
    let seconds: f64 = proc_uptime.split_whitespace().next()?.parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds as u64)
}

fn cpu(cpuinfo: &str, max_hz: Option<u64>) -> Option<String> {
    let value = |key: &str| {
        cpuinfo.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim())
        })
    };
    let brand = value("model name")
        .or_else(|| value("Model"))
        .or_else(|| value("Hardware"))?;
    let threads = cpuinfo
        .lines()
        .filter(|line| {
            line.split(':')
                .next()
                .is_some_and(|key| key.trim() == "processor")
        })
        .count();
    Some(format_cpu(brand, Some(threads), max_hz))
}

fn memory(meminfo: &str) -> Option<Memory> {
    let kib = |key: &str| {
        meminfo.lines().find_map(|line| {
            let value = line.strip_prefix(key)?.strip_prefix(':')?;
            value.split_whitespace().next()?.parse::<u64>().ok()
        })
    };
    let total_bytes = kib("MemTotal")?.saturating_mul(KIB);
    let available = kib("MemAvailable")?.saturating_mul(KIB);
    (total_bytes > 0).then(|| Memory {
        used_bytes: total_bytes.saturating_sub(available),
        total_bytes,
    })
}

/// The machine's first battery under `/sys/class/power_supply`, skipping those of mice
/// and controllers, with AC power taken from any online mains or USB supply.
fn battery(supplies: &Path) -> Option<Battery> {
    let read = |name: &Path, file: &str| {
        fs::read_to_string(name.join(file))
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let mut entries: Vec<_> = fs::read_dir(supplies)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    let on_ac = entries.iter().any(|supply| {
        matches!(read(supply, "type").as_deref(), Some("Mains" | "USB"))
            && read(supply, "online").as_deref() == Some("1")
    });
    let supply = entries.iter().find(|supply| {
        read(supply, "type").as_deref() == Some("Battery")
            && read(supply, "scope").as_deref() != Some("Device")
    })?;
    let percent: u8 = read(supply, "capacity")?.parse().ok()?;
    let status = read(supply, "status").unwrap_or_default();
    Some(Battery {
        percent: percent.min(100),
        state: battery_state(on_ac || status == "Full", status == "Charging"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_release_prefers_the_pretty_name() {
        assert_eq!(
            os_name("NAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n")
                .as_deref(),
            Some("Ubuntu 24.04.1 LTS")
        );
        assert_eq!(
            os_name("NAME=Arch\nVERSION_ID=rolling\n").as_deref(),
            Some("Arch rolling")
        );
        assert_eq!(os_name("ID=x\n"), None);
    }

    #[test]
    fn model_names_skip_placeholders() {
        let read = |path: &str| match path {
            "/sys/devices/virtual/dmi/id/product_name" => Some("To Be Filled By O.E.M.\n".into()),
            "/sys/firmware/devicetree/base/model" => Some("Raspberry Pi 5 Model B\0".into()),
            _ => None,
        };
        assert_eq!(model_name(&read).as_deref(), Some("Raspberry Pi 5 Model B"));
    }

    #[test]
    fn proc_files_are_parsed() {
        assert_eq!(uptime_seconds("367403.21 2830912.33\n"), Some(367_403));
        assert_eq!(uptime_seconds("nan 1"), None);
        let cpuinfo = "processor\t: 0\nmodel name\t: AMD Ryzen 7 5800X 8-Core Processor\n\nprocessor\t: 1\nmodel name\t: AMD Ryzen 7 5800X 8-Core Processor\n";
        assert_eq!(
            cpu(cpuinfo, Some(4_850_000_000)).as_deref(),
            Some("AMD Ryzen 7 5800X 8-Core (2) @ 4.85 GHz")
        );
        let memory =
            memory("MemTotal:       16000000 kB\nMemFree: 1 kB\nMemAvailable:    4000000 kB\n")
                .unwrap();
        assert_eq!(memory.total_bytes, 16_000_000 * 1024);
        assert_eq!(memory.used_bytes, 12_000_000 * 1024);
        assert_eq!(memory.percent(), 75);
    }

    #[test]
    fn batteries_come_from_power_supply_entries() {
        let root = tempfile::tempdir().unwrap();
        let supply = |name: &str, files: &[(&str, &str)]| {
            let dir = root.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, value) in files {
                fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        };
        supply("AC", &[("type", "Mains"), ("online", "1")]);
        supply(
            "BAT0",
            &[
                ("type", "Battery"),
                ("capacity", "57"),
                ("status", "Charging"),
            ],
        );
        assert_eq!(
            battery(root.path()),
            Some(Battery {
                percent: 57,
                state: "AC Connected, Charging".into()
            })
        );
        supply("AC", &[("online", "0")]);
        supply("BAT0", &[("status", "Discharging")]);
        assert_eq!(battery(root.path()).unwrap().state, "Discharging");
        let desktop = tempfile::tempdir().unwrap();
        assert_eq!(battery(desktop.path()), None);
    }

    #[test]
    fn peripheral_batteries_are_skipped_and_usb_power_counts_as_ac() {
        let root = tempfile::tempdir().unwrap();
        let supply = |name: &str, files: &[(&str, &str)]| {
            let dir = root.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, value) in files {
                fs::write(dir.join(file), format!("{value}\n")).unwrap();
            }
        };
        supply(
            "hidpp_battery_0",
            &[("type", "Battery"), ("scope", "Device"), ("capacity", "5")],
        );
        assert_eq!(
            battery(root.path()),
            None,
            "a desktop with a wireless mouse"
        );
        supply(
            "macsmc-battery",
            &[
                ("type", "Battery"),
                ("capacity", "80"),
                ("status", "Not charging"),
            ],
        );
        supply("ucsi-source-psy-1", &[("type", "USB"), ("online", "1")]);
        assert_eq!(
            battery(root.path()),
            Some(Battery {
                percent: 80,
                state: "AC Connected".into()
            })
        );
    }
}
