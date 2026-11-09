//! macOS: one sysctl call, vm_stat and pmset each run, with ioreg probes cached per model.

use std::collections::HashMap;
use std::path::Path;
use std::thread::{self, ScopedJoinHandle};
use std::time::{Duration, SystemTime};

use super::cache::{self, Hardware};
use super::command::Ran;
use super::{
    Battery, Memory, SystemInfo, battery_state, command, env_lookup, format_cpu, format_packages,
    format_uptime, kernel, packages, terminal, title,
};

const SYSCTL: &str = "/usr/sbin/sysctl";
const VM_STAT: &str = "/usr/bin/vm_stat";
const PMSET: &str = "/usr/bin/pmset";
const IOREG: &str = "/usr/sbin/ioreg";
const SYSTEM_PROFILER: &str = "/usr/sbin/system_profiler";

const QUICK: Duration = Duration::from_millis(500);
const PROBE: Duration = Duration::from_secs(1);
const PROFILER: Duration = Duration::from_secs(3);

const SYSCTL_KEYS: [&str; 8] = [
    "kern.osproductversion",
    "kern.osversion",
    "kern.boottime",
    "hw.model",
    "hw.ncpu",
    "hw.memsize",
    "hw.cpufrequency_max",
    "machdep.cpu.brand_string",
];

pub(super) fn gather(cache_dir: &Path) -> SystemInfo {
    let (sysctl, vm_stat, pmset, packages) = thread::scope(|scope| {
        // sysctl exits non-zero when a key is unknown here, yet still prints the rest.
        let sysctl = spawn(scope, || command::run(SYSCTL, &SYSCTL_KEYS, QUICK));
        let vm_stat = spawn(scope, || command::output(VM_STAT, &[], QUICK));
        let pmset = spawn(scope, || command::output(PMSET, &["-g", "batt"], QUICK));
        let packages = spawn(scope, || packages::macos(Path::new("/")));
        (
            join(sysctl).flatten().map(|ran| ran.stdout),
            join(vm_stat).flatten(),
            join(pmset).flatten(),
            join(packages).unwrap_or_default(),
        )
    });
    let sysctl = sysctl.unwrap_or_default();
    let values = parse_sysctl(&sysctl);
    let get = |key: &str| values.get(key).copied();
    let model = get("hw.model");
    let hardware = model.map_or_else(Hardware::default, |model| hardware(cache_dir, model));
    let uname = rustix::system::uname();
    let arch = uname.machine().to_string_lossy();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let max_hz = hardware
        .cpu_max_hz
        .or_else(|| get("hw.cpufrequency_max").and_then(|hz| hz.parse().ok()));
    SystemInfo {
        title: title(&env_lookup, &uname.nodename().to_string_lossy()),
        os: get("kern.osproductversion")
            .map(|version| os_name(version, get("kern.osversion"), &arch)),
        host: hardware.host.or_else(|| model.map(str::to_owned)),
        kernel: kernel(&uname),
        uptime: get("kern.boottime")
            .and_then(boot_seconds)
            .and_then(|boot| now.checked_sub(boot))
            .map(format_uptime),
        packages: format_packages(&packages),
        terminal: terminal(&env_lookup),
        cpu: get("machdep.cpu.brand_string").map(|brand| {
            let threads = get("hw.ncpu").and_then(|count| count.parse().ok());
            format_cpu(brand, threads, max_hz)
        }),
        gpu: hardware.gpu,
        memory: get("hw.memsize")
            .and_then(|total| total.parse().ok())
            .zip(vm_stat.as_deref().and_then(used_memory))
            .filter(|(total, _)| *total > 0)
            .map(|(total_bytes, used)| Memory {
                used_bytes: used.min(total_bytes),
                total_bytes,
            }),
        battery: pmset.as_deref().and_then(parse_pmset),
    }
}

/// Runs `task` on a thread of its own; `None` when no thread could be started.
fn spawn<'scope, 'env, T: Send + 'scope>(
    scope: &'scope thread::Scope<'scope, 'env>,
    task: impl FnOnce() -> T + Send + 'scope,
) -> Option<ScopedJoinHandle<'scope, T>> {
    thread::Builder::new().spawn_scoped(scope, task).ok()
}

fn join<T>(handle: Option<ScopedJoinHandle<'_, T>>) -> Option<T> {
    handle?.join().ok()
}

/// Model name, CPU top frequency and GPU, from the cache or freshly probed.
fn hardware(cache_dir: &Path, model: &str) -> Hardware {
    let now = SystemTime::now();
    if let Some(cached) = cache::load(cache_dir, model, now) {
        return cached;
    }
    let (fresh, complete) = probe_hardware(model);
    // Without a cache the next run probes again; that costs time, not correctness.
    cache::store(cache_dir, model, &fresh, complete, now).ok();
    fresh
}

/// The probed hardware, and whether every probe finished in time.
fn probe_hardware(model: &str) -> (Hardware, bool) {
    let ioreg = |args: &[&str]| command::run(IOREG, args, PROBE);
    let (product, pmgr, gpu) = thread::scope(|scope| {
        let product = spawn(scope, || {
            ioreg(&["-p", "IODeviceTree", "-rd1", "-n", "product"])
        });
        let pmgr = spawn(scope, || ioreg(&["-rd1", "-n", "pmgr"]));
        let gpu = spawn(scope, || ioreg(&["-rd1", "-c", "AGXAccelerator"]));
        (
            join(product).flatten(),
            join(pmgr).flatten(),
            join(gpu).flatten(),
        )
    });
    let mut complete = product.is_some() && pmgr.is_some() && gpu.is_some();
    let mut hardware = Hardware {
        host: succeeded(&product).and_then(|text| ioreg_string(text, "product-name")),
        cpu_max_hz: succeeded(&pmgr)
            .and_then(|text| ioreg_data(text, "voltage-states5-sram"))
            .and_then(|states| max_frequency_hz(&states)),
        gpu: succeeded(&gpu).and_then(apple_gpu),
    };
    // Intel Macs have neither node; system_profiler knows both, slowly.
    if hardware.host.is_none() || hardware.gpu.is_none() {
        let profile = command::run(
            SYSTEM_PROFILER,
            &["-json", "SPHardwareDataType", "SPDisplaysDataType"],
            PROFILER,
        );
        complete &= profile.is_some();
        let (host, gpu) = succeeded(&profile)
            .map(|text| parse_profiler(text, model))
            .unwrap_or_default();
        hardware.host = hardware.host.or(host);
        hardware.gpu = hardware.gpu.or(gpu);
    }
    (hardware, complete)
}

fn succeeded(ran: &Option<Ran>) -> Option<&str> {
    ran.as_ref()
        .filter(|ran| ran.success)
        .map(|ran| ran.stdout.as_str())
}

/// `key: value` lines, as sysctl prints them without `-n`.
fn parse_sysctl(text: &str) -> HashMap<&str, &str> {
    text.lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(key, value)| (key.trim(), value.trim()))
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

/// For example `macOS Tahoe 26.6.2 (25G83) arm64`.
fn os_name(version: &str, build: Option<&str>, arch: &str) -> String {
    let release = version
        .split('.')
        .next()
        .and_then(|major| major.parse().ok())
        .and_then(release_name);
    let mut name = String::from("macOS");
    for part in [release, Some(version)].into_iter().flatten() {
        name.push(' ');
        name.push_str(part);
    }
    if let Some(build) = build {
        name.push_str(&format!(" ({build})"));
    }
    if !arch.is_empty() {
        name.push(' ');
        name.push_str(arch);
    }
    name
}

fn release_name(major: u32) -> Option<&'static str> {
    match major {
        26 => Some("Tahoe"),
        15 => Some("Sequoia"),
        14 => Some("Sonoma"),
        13 => Some("Ventura"),
        12 => Some("Monterey"),
        11 => Some("Big Sur"),
        _ => None,
    }
}

/// The seconds from `kern.boottime`, which reads `{ sec = 1793597587, usec = 212476 } ...`.
fn boot_seconds(value: &str) -> Option<u64> {
    let (_, rest) = value.split_once("sec = ")?;
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok()
}

/// Memory in use as Activity Monitor counts it: app memory, wired and compressed.
fn used_memory(vm_stat: &str) -> Option<u64> {
    let page_size: u64 = vm_stat
        .lines()
        .next()?
        .split_once("page size of ")?
        .1
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let pages = |label: &str| {
        vm_stat.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.trim() != label {
                return None;
            }
            value.trim().trim_end_matches('.').parse::<u64>().ok()
        })
    };
    let optional = |label: &str| pages(label).unwrap_or(0);
    let held = [
        pages("Pages active")?,
        pages("Pages wired down")?,
        optional("Pages inactive"),
        optional("Pages speculative"),
        optional("Pages occupied by compressor"),
    ]
    .into_iter()
    .fold(0u64, u64::saturating_add);
    let reclaimable = optional("Pages purgeable").saturating_add(optional("File-backed pages"));
    Some(held.saturating_sub(reclaimable).saturating_mul(page_size))
}

/// `pmset -g batt`; `None` when there is no internal battery.
fn parse_pmset(text: &str) -> Option<Battery> {
    let on_ac = text
        .lines()
        .next()
        .is_some_and(|line| line.contains("'AC Power'"));
    let line = text.lines().find(|line| line.contains("InternalBattery"))?;
    let (before, after) = line.split_once('%')?;
    let percent: u8 = before
        .rsplit(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    let status = after
        .trim_start_matches(';')
        .split(';')
        .next()
        .unwrap_or_default()
        .trim();
    let charging = matches!(status, "charging" | "finishing charge");
    Some(Battery {
        percent: percent.min(100),
        state: battery_state(on_ac, charging),
    })
}

/// A property from `ioreg` output: `"key" = "text"` or `"key" = <"text">`.
fn ioreg_string(text: &str, key: &str) -> Option<String> {
    let value = ioreg_value(text, key)?;
    let inner = value
        .strip_prefix("<\"")
        .and_then(|rest| rest.strip_suffix("\">"))
        .or_else(|| value.strip_prefix('"')?.strip_suffix('"'))?;
    (!inner.is_empty()).then(|| inner.to_owned())
}

fn ioreg_number(text: &str, key: &str) -> Option<u64> {
    ioreg_value(text, key)?.parse().ok()
}

/// Bytes written as `<0a1b2c>`.
fn ioreg_data(text: &str, key: &str) -> Option<Vec<u8>> {
    let hex = ioreg_value(text, key)?
        .strip_prefix('<')?
        .strip_suffix('>')?
        .as_bytes();
    if hex.len() % 2 != 0 {
        return None;
    }
    hex.as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(digits, 16).ok()
        })
        .collect()
}

fn ioreg_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("\"{key}\" = ");
    text.lines()
        .find_map(|line| line.trim_start().strip_prefix(prefix.as_str()))
        .map(str::trim_end)
}

/// The top frequency in a `voltage-states` table of (frequency, voltage) pairs. Apple
/// Silicon before M4 stores hertz; M4 and later store kilohertz.
fn max_frequency_hz(states: &[u8]) -> Option<u64> {
    let top = states
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&[a, b, c, d, ..]| u32::from_le_bytes([a, b, c, d]))
        .max()
        .filter(|top| *top > 0)?;
    let top = u64::from(top);
    Some(if top < 100_000_000 { top * 1_000 } else { top })
}

fn apple_gpu(ioreg: &str) -> Option<String> {
    let model = ioreg_string(ioreg, "model")?;
    Some(format_gpu(
        &model,
        ioreg_number(ioreg, "gpu-core-count"),
        true,
    ))
}

fn format_gpu(name: &str, cores: Option<u64>, integrated: bool) -> String {
    let cores = cores.map(|cores| format!(" ({cores})")).unwrap_or_default();
    let kind = if integrated { "Integrated" } else { "Discrete" };
    format!("{name}{cores} [{kind}]")
}

/// The model name and graphics from `system_profiler -json`, whose keys are not localized.
fn parse_profiler(text: &str, model: &str) -> (Option<String>, Option<String>) {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else {
        return (None, None);
    };
    let host = json["SPHardwareDataType"][0]["machine_name"]
        .as_str()
        .map(|name| format!("{name} ({model})"));
    let gpus: Vec<String> = json["SPDisplaysDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|gpu| {
            let name = gpu["sppci_model"].as_str()?;
            let cores = gpu["sppci_cores"]
                .as_str()
                .and_then(|cores| cores.parse().ok());
            let integrated = gpu["sppci_bus"].as_str() == Some("spdisplays_builtin");
            Some(format_gpu(name, cores, integrated))
        })
        .collect();
    (host, (!gpus.is_empty()).then(|| gpus.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSCTL_OUTPUT: &str = "kern.osproductversion: 26.6.2
kern.osversion: 25G83
kern.boottime: { sec = 1793597587, usec = 212476 } Sun Nov  1 21:33:07 2026
hw.model: Mac15,6
hw.ncpu: 12
hw.memsize: 19327352832
machdep.cpu.brand_string: Apple M3 Pro
";

    const VM_STAT_OUTPUT: &str = "Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                                    16020.
Pages active:                                 302602.
Pages inactive:                               297424.
Pages speculative:                              9677.
Pages throttled:                                   0.
Pages wired down:                             224943.
Pages purgeable:                                2809.
\"Translation faults\":                     3603406323.
File-backed pages:                            206577.
Anonymous pages:                              403126.
Pages stored in compressor:                  1502797.
Pages occupied by compressor:                 275430.
";

    #[test]
    fn sysctl_lines_become_a_map() {
        let values = parse_sysctl(SYSCTL_OUTPUT);
        assert_eq!(values["hw.model"], "Mac15,6");
        assert_eq!(values["machdep.cpu.brand_string"], "Apple M3 Pro");
        assert_eq!(boot_seconds(values["kern.boottime"]), Some(1_793_597_587));
        assert_eq!(boot_seconds("garbage"), None);
    }

    #[test]
    fn os_names_carry_the_release_build_and_arch() {
        assert_eq!(
            os_name("26.6.2", Some("25G83"), "arm64"),
            "macOS Tahoe 26.6.2 (25G83) arm64"
        );
        assert_eq!(
            os_name("15.1", Some("24B83"), "x86_64"),
            "macOS Sequoia 15.1 (24B83) x86_64"
        );
        assert_eq!(os_name("14.0", None, ""), "macOS Sonoma 14.0");
        assert_eq!(os_name("13.6", None, "arm64"), "macOS Ventura 13.6 arm64");
        assert_eq!(os_name("27.0", None, "arm64"), "macOS 27.0 arm64");
    }

    #[test]
    fn used_memory_counts_app_wired_and_compressed_pages() {
        let pages = 302_602 + 297_424 + 9_677 + 224_943 + 275_430 - 2_809 - 206_577;
        assert_eq!(used_memory(VM_STAT_OUTPUT), Some(pages * 16_384));
        assert_eq!(used_memory("Pages active: 1."), None, "no page size");
    }

    #[test]
    fn batteries_report_charge_and_power_source() {
        let charged = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=21889123)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(
            parse_pmset(charged),
            Some(Battery {
                percent: 100,
                state: "AC Connected".into()
            })
        );
        let charging = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1)\t45%; charging; 1:10 remaining present: true\n";
        assert_eq!(
            parse_pmset(charging).unwrap().state,
            "AC Connected, Charging"
        );
        let draining = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1)\t9%; discharging; 0:20 remaining present: true\n";
        assert_eq!(
            parse_pmset(draining),
            Some(Battery {
                percent: 9,
                state: "Discharging".into()
            })
        );
        assert_eq!(
            parse_pmset("Now drawing from 'AC Power'\n"),
            None,
            "a desktop"
        );
    }

    #[test]
    fn ioreg_properties_are_read_by_key() {
        let product = "+-o product  <class IOPlatformDevice>\n    {\n      \"product-name\" = <\"MacBook Pro (14-inch, Nov 2023)\">\n      \"product-soc-name\" = <\"Apple M3 Pro\">\n    }\n";
        assert_eq!(
            ioreg_string(product, "product-name").as_deref(),
            Some("MacBook Pro (14-inch, Nov 2023)")
        );
        assert_eq!(ioreg_string(product, "missing"), None);
        let agx =
            "    {\n      \"model\" = \"Apple M3 Pro\"\n      \"gpu-core-count\" = 18\n    }\n";
        assert_eq!(
            apple_gpu(agx).as_deref(),
            Some("Apple M3 Pro (18) [Integrated]")
        );
    }

    #[test]
    fn voltage_tables_give_the_top_frequency_in_either_unit() {
        let hertz =
            "      \"voltage-states5-sram\" = <001e7c2916030000a6c1f17e00000000f64fe64204000000>\n";
        let states = ioreg_data(hertz, "voltage-states5-sram").unwrap();
        assert_eq!(states.len(), 24);
        assert_eq!(max_frequency_hz(&states), Some(0x7ef1_c1a6));
        let real = "\"voltage-states5-sram\" = <00a6c1f17e040000>";
        let states = ioreg_data(real, "voltage-states5-sram").unwrap();
        assert_eq!(max_frequency_hz(&states), Some(4_056_000_000));
        let kilohertz = 4_512_000u32.to_le_bytes();
        let states = [kilohertz, [0x16, 3, 0, 0]].concat();
        assert_eq!(max_frequency_hz(&states), Some(4_512_000_000));
        assert_eq!(max_frequency_hz(&[0; 8]), None);
        assert_eq!(ioreg_data("\"k\" = <abc>", "k"), None, "odd length");
    }

    #[test]
    fn system_profiler_fills_in_for_intel_macs() {
        let json = r#"{
            "SPDisplaysDataType": [
                {"sppci_model": "Intel UHD Graphics 630", "sppci_bus": "spdisplays_builtin"},
                {"sppci_model": "AMD Radeon Pro 5500M", "sppci_bus": "spdisplays_pcie"}
            ],
            "SPHardwareDataType": [{"machine_name": "MacBook Pro", "machine_model": "MacBookPro16,1"}]
        }"#;
        let (host, gpu) = parse_profiler(json, "MacBookPro16,1");
        assert_eq!(host.as_deref(), Some("MacBook Pro (MacBookPro16,1)"));
        assert_eq!(
            gpu.as_deref(),
            Some("Intel UHD Graphics 630 [Integrated], AMD Radeon Pro 5500M [Discrete]")
        );
        assert_eq!(parse_profiler("not json", "x"), (None, None));
        assert_eq!(parse_profiler("{}", "x"), (None, None));
    }
}
