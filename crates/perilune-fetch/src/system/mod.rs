//! Facts about this machine, gathered quickly enough to run at every shell start.
//!
//! Nothing here fails: whatever cannot be found is left out. Probes that are slow or
//! that never change for a machine are cached per hardware model.

mod cache;
mod command;
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod linux;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod macos;
mod packages;

use std::path::Path;

const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemInfo {
    pub title: Option<Title>,
    /// For example `macOS Tahoe 26.6.2 (25G83) arm64`.
    pub os: Option<String>,
    /// The model's marketing name, or its identifier when that is all there is.
    pub host: Option<String>,
    /// For example `Darwin 25.6.0`.
    pub kernel: Option<String>,
    /// For example `4 days, 5 hours, 11 mins`.
    pub uptime: Option<String>,
    /// For example `136 (brew), 4 (brew-cask)`.
    pub packages: Option<String>,
    /// The terminal program and its version, as the terminal announces them.
    pub terminal: Option<String>,
    /// For example `Apple M3 Pro (12) @ 4.06 GHz`.
    pub cpu: Option<String>,
    /// For example `Apple M3 Pro (18) [Integrated]`.
    pub gpu: Option<String>,
    pub memory: Option<Memory>,
    /// `None` on machines without a battery.
    pub battery: Option<Battery>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Title {
    pub user: String,
    pub host: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

impl Memory {
    pub fn used_gib(&self) -> f64 {
        self.used_bytes as f64 / BYTES_PER_GIB
    }

    pub fn total_gib(&self) -> f64 {
        self.total_bytes as f64 / BYTES_PER_GIB
    }

    /// Rounded to the nearest whole percent.
    pub fn percent(&self) -> u8 {
        percent_of(self.used_bytes, self.total_bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    /// `AC Connected`, `AC Connected, Charging` or `Discharging`.
    pub state: String,
}

#[cfg(not(target_os = "macos"))]
use linux::gather as gather_here;
#[cfg(target_os = "macos")]
use macos::gather as gather_here;

/// Collects everything it can about this machine, caching slow probes in `cache_dir`.
pub fn gather(cache_dir: &Path) -> SystemInfo {
    gather_here(cache_dir)
}

/// The user from the environment and the host name up to its first dot.
fn title(lookup: &impl Fn(&str) -> Option<String>, node_name: &str) -> Option<Title> {
    let user = lookup("USER").or_else(|| lookup("LOGNAME"))?;
    let host = node_name.split('.').next().unwrap_or_default();
    (!host.is_empty()).then(|| Title {
        user,
        host: host.to_owned(),
    })
}

fn terminal(lookup: &impl Fn(&str) -> Option<String>) -> Option<String> {
    let program = lookup("TERM_PROGRAM")?;
    Some(match lookup("TERM_PROGRAM_VERSION") {
        Some(version) => format!("{program} {version}"),
        None => program,
    })
}

fn env_lookup(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

fn kernel(uname: &rustix::system::Uname) -> Option<String> {
    let name = uname.sysname().to_string_lossy();
    let release = uname.release().to_string_lossy();
    (!name.is_empty()).then(|| format!("{name} {release}").trim_end().to_owned())
}

/// Days, hours and minutes, leaving out units that are zero; seconds only under a minute.
pub fn format_uptime(seconds: u64) -> String {
    let unit = |count: u64, name: &str| {
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {name}{plural}")
    };
    let parts: Vec<String> = [
        (seconds / 86_400, "day"),
        (seconds % 86_400 / 3_600, "hour"),
        (seconds % 3_600 / 60, "min"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, name)| unit(count, name))
    .collect();
    if parts.is_empty() {
        return unit(seconds, "sec");
    }
    parts.join(", ")
}

/// For example `Apple M3 Pro (12) @ 4.06 GHz`, from a brand string that may carry its
/// own trademarks and base frequency.
pub fn format_cpu(brand: &str, threads: Option<usize>, max_hz: Option<u64>) -> String {
    let brand = brand.split(" @ ").next().unwrap_or(brand);
    let mut name = ["(R)", "(r)", "(TM)", "(tm)", " CPU", " Processor"]
        .into_iter()
        .fold(brand.to_owned(), |name, noise| name.replace(noise, ""))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(threads) = threads.filter(|threads| *threads > 0) {
        name.push_str(&format!(" ({threads})"));
    }
    if let Some(hz) = max_hz.filter(|hz| *hz > 0) {
        name.push_str(&format!(" @ {:.2} GHz", hz as f64 / 1e9));
    }
    name
}

/// For example `136 (brew), 4 (brew-cask)`; managers with nothing installed are left out.
pub fn format_packages(counts: &[(&str, usize)]) -> Option<String> {
    let parts: Vec<String> = counts
        .iter()
        .filter(|(_, count)| *count > 0)
        .map(|(manager, count)| format!("{count} ({manager})"))
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn battery_state(on_ac: bool, charging: bool) -> String {
    match (on_ac || charging, charging) {
        (true, true) => "AC Connected, Charging",
        (true, false) => "AC Connected",
        (false, _) => "Discharging",
    }
    .to_owned()
}

fn percent_of(part: u64, whole: u64) -> u8 {
    if whole == 0 {
        return 0;
    }
    let percent = (u128::from(part) * 100 + u128::from(whole) / 2) / u128::from(whole);
    u8::try_from(percent.min(100)).unwrap_or(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uptime_reads_like_fastfetch() {
        assert_eq!(
            format_uptime(4 * 86_400 + 5 * 3_600 + 11 * 60 + 7),
            "4 days, 5 hours, 11 mins"
        );
        assert_eq!(format_uptime(86_400 + 60), "1 day, 1 min");
        assert_eq!(format_uptime(3_600), "1 hour");
        assert_eq!(format_uptime(42), "42 secs");
        assert_eq!(format_uptime(1), "1 sec");
    }

    #[test]
    fn cpu_names_lose_trademarks_and_gain_counts() {
        assert_eq!(
            format_cpu("Apple M3 Pro", Some(12), Some(4_056_000_000)),
            "Apple M3 Pro (12) @ 4.06 GHz"
        );
        assert_eq!(
            format_cpu("Intel(R) Core(TM) i9-9980HK CPU @ 2.40GHz", Some(16), None),
            "Intel Core i9-9980HK (16)"
        );
        assert_eq!(
            format_cpu("AMD Ryzen 7 5800X 8-Core Processor", None, None),
            "AMD Ryzen 7 5800X 8-Core"
        );
    }

    #[test]
    fn packages_skip_empty_managers() {
        assert_eq!(
            format_packages(&[("brew", 136), ("brew-cask", 4), ("macports", 0)]).as_deref(),
            Some("136 (brew), 4 (brew-cask)")
        );
        assert_eq!(format_packages(&[("brew", 0)]), None);
    }

    #[test]
    fn memory_reports_gib_and_a_rounded_percent() {
        let memory = Memory {
            used_bytes: 7_650_000_000,
            total_bytes: 18 * 1024 * 1024 * 1024,
        };
        assert_eq!(format!("{:.2}", memory.used_gib()), "7.12");
        assert_eq!(format!("{:.2}", memory.total_gib()), "18.00");
        assert_eq!(memory.percent(), 40);
        assert_eq!(percent_of(1, 0), 0);
        assert_eq!(percent_of(5, 4), 100);
        assert_eq!(percent_of(u64::MAX, u64::MAX), 100);
    }

    #[test]
    fn title_and_terminal_come_from_the_environment() {
        let lookup = |key: &str| match key {
            "LOGNAME" => Some("fuyu".to_owned()),
            "TERM_PROGRAM" => Some("Perilune".to_owned()),
            "TERM_PROGRAM_VERSION" => Some("0.1.0".to_owned()),
            _ => None,
        };
        assert_eq!(
            title(&lookup, "moon.local"),
            Some(Title {
                user: "fuyu".into(),
                host: "moon".into()
            })
        );
        assert_eq!(title(&lookup, ""), None);
        assert_eq!(terminal(&lookup).as_deref(), Some("Perilune 0.1.0"));
        assert_eq!(terminal(&|_: &str| None), None);
    }

    #[test]
    fn battery_states_name_the_power_source() {
        assert_eq!(battery_state(true, false), "AC Connected");
        assert_eq!(battery_state(true, true), "AC Connected, Charging");
        assert_eq!(battery_state(false, false), "Discharging");
    }
}
