//! What `csrc/system.m` reads on a Mac, read from `/proc` and `/sys` here, under the same names
//! and with the same meanings. A reading a machine does not offer is not there, never a guess.

use super::{RawInterface, RawMemory, RawPower, SmcValue};
use crate::pulse::thermal::{Group, Sensor};
use crate::pulse::Fan;
use std::ffi::{c_char, c_int};
use std::fs;
use std::path::{Path, PathBuf};

fn text(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok().map(|text| text.trim().to_string())
}

fn number(path: impl AsRef<Path>) -> Option<f64> {
    text(path)?.parse().ok()
}

fn entries(folder: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    found.sort();
    found
}

// There is no SMC: the sensors and fans are read from hwmon (`sensors`, `fans`).
pub unsafe fn bbn_smc_open() -> u32 {
    0
}
pub unsafe fn bbn_smc_close(_: u32) {}
pub unsafe fn bbn_smc_read(_: u32, _: u32, _: *mut SmcValue) -> i32 {
    -1
}
pub unsafe fn bbn_smc_write(_: u32, _: u32, _: *const SmcValue) -> i32 {
    -1
}

/// User, system, idle and nice ticks since boot out of `/proc/stat`'s first line. Waiting on a
/// disk is idle time; interrupts are the system's.
pub(super) fn cpu_ticks(stat: &str) -> Option<[u32; 4]> {
    let line = stat.lines().next()?.strip_prefix("cpu ")?;
    let ticks: Vec<u64> = line.split_whitespace().filter_map(|each| each.parse().ok()).collect();
    let at = |index: usize| ticks.get(index).copied().unwrap_or(0);
    (ticks.len() >= 4).then(|| [at(0) as u32, (at(2) + at(5) + at(6) + at(7)) as u32, (at(3) + at(4)) as u32, at(1) as u32])
}

pub unsafe fn bbn_cpu_ticks(out: *mut u32) -> c_int {
    let Some(ticks) = fs::read_to_string("/proc/stat").ok().and_then(|stat| cpu_ticks(&stat)) else { return 0 };
    // SAFETY: the caller's buffer holds four counters.
    unsafe { std::ptr::copy_nonoverlapping(ticks.as_ptr(), out, 4) };
    1
}

pub unsafe fn bbn_cpu_idle_state() -> c_int {
    2
}

/// A `/proc/meminfo` figure in bytes.
fn meminfo(info: &str, key: &str) -> Option<f64> {
    let line = info.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
    Some(line.split_whitespace().next()?.parse::<f64>().ok()? * 1024.0)
}

/// The share of the last ten seconds some task spent waiting for memory, as the kernel's
/// pressure file has it: "some avg10=0.00 …".
fn stalled(pressure: &str) -> Option<f64> {
    pressure.lines().find(|line| line.starts_with("some"))?.split_whitespace().find_map(|part| part.strip_prefix("avg10="))?.parse().ok()
}

pub(super) fn memory(info: &str, pressure: Option<&str>) -> RawMemory {
    let mut out = RawMemory { total: meminfo(info, "MemTotal").unwrap_or(0.0), ..Default::default() };
    if let Some(available) = meminfo(info, "MemAvailable") {
        out.used = (out.total - available).clamp(0.0, out.total);
        out.has_used = 1;
        // The kernel's own word when it keeps one, else how little is left.
        out.pressure = match pressure.and_then(stalled) {
            Some(share) if share >= 40.0 => 4,
            Some(share) if share >= 10.0 => 2,
            Some(_) => 1,
            None if available < out.total * 0.05 => 4,
            None if available < out.total * 0.12 => 2,
            None => 1,
        };
    }
    if let (Some(total), Some(free)) = (meminfo(info, "SwapTotal"), meminfo(info, "SwapFree")) {
        out.swap_used = (total - free).max(0.0);
        out.has_swap = 1;
    }
    out
}

pub unsafe fn bbn_memory(out: *mut RawMemory) {
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    // SAFETY: the caller's struct.
    unsafe { *out = memory(&info, fs::read_to_string("/proc/pressure/memory").ok().as_deref()) };
}

/// Physical links only, once each: a bridge, a tunnel or a container's end would count traffic
/// twice. A link with a device behind it is one; where none has (a container), the ethernet
/// ones are taken.
pub unsafe fn bbn_network(out: *mut RawInterface, capacity: c_int) -> c_int {
    let links = entries("/sys/class/net");
    let mut physical: Vec<&PathBuf> = links.iter().filter(|link| link.join("device").exists()).collect();
    if physical.is_empty() {
        physical = links.iter().filter(|link| link.file_name().is_some_and(|name| name.to_string_lossy().starts_with('e'))).collect();
    }
    let mut count = 0;
    for link in physical.into_iter().take(capacity.max(0) as usize) {
        if text(link.join("operstate")).as_deref() == Some("down") {
            continue;
        }
        let (Some(received), Some(sent)) = (number(link.join("statistics/rx_bytes")), number(link.join("statistics/tx_bytes"))) else {
            continue;
        };
        let mut row = RawInterface { name: [0; 24], received: received as u64, sent: sent as u64 };
        let name = link.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        for (slot, byte) in row.name.iter_mut().zip(name.bytes().take(23)) {
            *slot = byte as c_char;
        }
        // SAFETY: fewer rows than the capacity are written.
        unsafe { *out.add(count) = row };
        count += 1;
    }
    count as c_int
}

/// The busiest card's utilisation, where the driver says it (amdgpu, and Intel's newer ones).
pub unsafe fn bbn_gpu_load(out: *mut f64) -> c_int {
    let busiest = entries("/sys/class/drm")
        .iter()
        .filter_map(|card| number(card.join("device/gpu_busy_percent")))
        .filter(|value| (0.0..=100.0).contains(value))
        .fold(None, |most: Option<f64>, value| Some(most.map_or(value, |most| most.max(value))));
    let Some(busiest) = busiest else { return 0 };
    // SAFETY: the caller's double.
    unsafe { *out = busiest };
    1
}

pub(super) fn power(folder: &Path) -> RawPower {
    let mut out = RawPower { available: 1, ..Default::default() };
    for supply in entries(&folder.to_string_lossy()) {
        // A mouse's or a headset's battery is of its device, not the system's.
        if text(supply.join("type")).as_deref() != Some("Battery") || text(supply.join("scope")).as_deref() == Some("Device") {
            continue;
        }
        let Some(percent) = number(supply.join("capacity")) else { continue };
        let status = text(supply.join("status")).unwrap_or_default();
        out.has_battery = 1;
        out.percent = percent.clamp(0.0, 100.0) as i32;
        out.on_battery = i32::from(status == "Discharging");
        out.charging = i32::from(status == "Charging");
        break;
    }
    out
}

pub unsafe fn bbn_power(out: *mut RawPower) {
    // SAFETY: the caller's struct.
    unsafe { *out = power(Path::new("/sys/class/power_supply")) };
}

pub unsafe fn bbn_disk(path: *const c_char, total: *mut f64, important: *mut f64, available: *mut f64) -> c_int {
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: the path is NUL-terminated and the struct is this frame's.
    if unsafe { libc::statvfs(path, &mut info) } != 0 {
        return 0;
    }
    let block = info.f_frsize as f64;
    // SAFETY: the caller's three doubles.
    unsafe {
        *total = info.f_blocks as f64 * block;
        *important = info.f_bavail as f64 * block;
        *available = info.f_bavail as f64 * block;
    }
    7
}

/// 0 nominal, 1 warm, 2 serious, 3 critical, by how near the hottest thermal zone is to the
/// temperature the firmware calls critical. -1 where no zone says.
pub(super) fn thermal_state(folder: &str) -> c_int {
    let mut worst = -1;
    for zone in entries(folder) {
        let Some(now) = number(zone.join("temp")) else { continue };
        for trip in 0..12 {
            if text(zone.join(format!("trip_point_{trip}_type"))).as_deref() != Some("critical") {
                continue;
            }
            let Some(limit) = number(zone.join(format!("trip_point_{trip}_temp"))).filter(|limit| *limit > 30_000.0) else { continue };
            let left = (limit - now) / 1000.0;
            worst = worst.max(if left <= 2.0 {
                3
            } else if left <= 8.0 {
                2
            } else if left <= 18.0 {
                1
            } else {
                0
            });
        }
    }
    worst
}

pub unsafe fn bbn_thermal_state() -> c_int {
    thermal_state("/sys/class/thermal")
}

/// Seconds since boot, the time asleep not counted.
pub unsafe fn bbn_uptime() -> f64 {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: reads a clock into this frame's struct.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
    now.tv_sec as f64 + now.tv_nsec as f64 / 1e9
}

pub unsafe fn bbn_active_processors() -> c_int {
    std::thread::available_parallelism().map_or(1, |count| count.get() as c_int)
}

/// Settings → Accessibility → Reduce Animation, as GNOME keeps it.
pub unsafe fn bbn_reduce_motion() -> c_int {
    let animated = crate::shell::run(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "enable-animations"],
        None,
        std::time::Duration::from_secs(3),
    );
    c_int::from(animated.is_ok_and(|answer| answer.ok() && answer.stdout.trim() == "false"))
}

pub fn chip() -> String {
    let info = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let field = |key: &str| {
        info.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim() == key).then(|| value.trim().to_string()).filter(|value| !value.is_empty())
        })
    };
    field("model name")
        .or_else(|| field("Model"))
        .or_else(|| text("/sys/firmware/devicetree/base/model").map(|name| name.trim_matches('\0').to_string()))
        .or_else(|| text("/sys/class/dmi/id/product_name"))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This computer".into())
}

// MARK: Keep Awake

/// What is held, by its process: the command holding the inhibitor.
static HELD: std::sync::Mutex<Vec<std::process::Child>> = std::sync::Mutex::new(Vec::new());

/// The command that keeps the system, or the display too, awake for as long as it runs. GNOME
/// decides about sleep by itself, so it is asked in its own way; any other desktop is asked
/// through logind.
pub(super) fn awake_command(gnome: bool, display: bool, timeout: f64) -> (&'static str, Vec<String>) {
    // As long as this app runs, however it ends: `tail` follows its process.
    let mut until = vec!["tail".to_string(), format!("--pid={}", std::process::id()), "-f".into(), "/dev/null".into()];
    if timeout > 0.0 {
        until.splice(0..0, ["timeout".to_string(), "--foreground".into(), format!("{}", timeout.max(1.0).ceil() as u64)]);
    }
    let why = "Agents are working";
    let args: Vec<&str> = if gnome {
        vec!["--app-id", "sh.baboon.Baboon", "--reason", why, "--inhibit", if display { "suspend:idle" } else { "suspend" }]
    } else {
        vec!["--who=Baboon.sh", "--why=Agents are working", if display { "--what=sleep:idle" } else { "--what=sleep" }, "--mode=block"]
    };
    (if gnome { "gnome-session-inhibit" } else { "systemd-inhibit" }, args.into_iter().map(str::to_string).chain(until).collect())
}

pub unsafe fn bbn_awake_create(display: c_int, timeout: f64, code: *mut i32) -> u32 {
    use std::os::unix::process::CommandExt;
    let gnome = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| desktop.to_uppercase().contains("GNOME"))
        && crate::shell::find_tool("gnome-session-inhibit").is_some();
    let (program, args) = awake_command(gnome, display != 0, timeout);
    let null = std::process::Stdio::null;
    let mut command = std::process::Command::new(program);
    // A group of its own, so letting go ends the command under it as well.
    command.args(args).stdin(null()).stdout(null()).stderr(null()).process_group(0);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            // SAFETY: the caller's integer.
            unsafe { *code = error.raw_os_error().unwrap_or(-1) };
            return 0;
        }
    };
    // One that is refused ends at once.
    std::thread::sleep(std::time::Duration::from_millis(120));
    if let Ok(Some(status)) = child.try_wait() {
        // SAFETY: as above.
        unsafe { *code = status.code().unwrap_or(-1) };
        return 0;
    }
    let id = child.id();
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(child);
    id
}

pub unsafe fn bbn_awake_release(held: u32) {
    let mut all = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(at) = all.iter().position(|child| child.id() == held) else { return };
    let mut child = all.swap_remove(at);
    // SAFETY: the group is this child's own, and the child has not been collected yet.
    unsafe { libc::kill(-(held as i32), libc::SIGTERM) };
    let _ = child.wait();
}

// MARK: Temperatures and fans

/// A sensor of the kernel's `hwmon`, sorted into what it measures by the driver that reads it.
fn group(driver: &str) -> Option<Group> {
    Some(match driver {
        "coretemp" | "k10temp" | "zenpower" | "cpu_thermal" | "soc_thermal" | "scpi_sensors" => Group::Cpu,
        "amdgpu" | "radeon" | "nouveau" | "i915" | "xe" => Group::Gpu,
        "nvme" | "drivetemp" | "acpitz" | "thinkpad" | "dell_smm" | "asus" | "iwlwifi_1" => Group::System,
        name if name.starts_with("BAT") => Group::Battery,
        _ => return None,
    })
}

/// Every temperature under `folder` (`/sys/class/hwmon`), and every fan that turns or can.
pub(super) fn sensors(folder: &Path) -> (Vec<Sensor>, Vec<Fan>) {
    let (mut sensors, mut fans) = (Vec::new(), Vec::new());
    for chip in entries(&folder.to_string_lossy()) {
        let driver = text(chip.join("name")).unwrap_or_default();
        for index in 1..=32 {
            let at = |what: &str| chip.join(what);
            if let Some(rpm) = number(at(&format!("fan{index}_input"))) {
                let id = fans.len() as i64;
                fans.push(Fan {
                    id,
                    name: text(at(&format!("fan{index}_label"))).unwrap_or_else(|| format!("Fan {}", id + 1)),
                    rpm: Some(rpm),
                    minimum: number(at(&format!("fan{index}_min"))),
                    maximum: number(at(&format!("fan{index}_max"))).filter(|most| *most > 0.0),
                    target: None,
                    manual: None,
                });
            }
            let Some(group) = group(&driver) else { continue };
            let Some(celsius) = number(at(&format!("temp{index}_input"))).map(|milli| milli / 1000.0) else { continue };
            if !(celsius > 0.0 && celsius < 130.0) {
                continue;
            }
            let label = text(at(&format!("temp{index}_label"))).unwrap_or_else(|| match group {
                Group::Cpu => "CPU".into(),
                Group::Gpu => "GPU".into(),
                Group::Battery => "Battery".into(),
                Group::System => driver.clone(),
            });
            // One core is one share of the average; the package is the lot of them again.
            let whole = label.starts_with("Package") || label == "Tctl";
            sensors.push(Sensor { id: format!("{driver}/{index}"), name: label, group, celsius, included_in_average: !whole });
        }
    }
    // Where only the package says anything, it is the average.
    for group in [Group::Cpu, Group::Gpu] {
        if !sensors.iter().any(|sensor| sensor.group == group && sensor.included_in_average) {
            sensors.iter_mut().filter(|sensor| sensor.group == group).for_each(|sensor| sensor.included_in_average = true);
        }
    }
    (sensors, fans)
}

pub(super) fn hardware() -> (Vec<Sensor>, Vec<Fan>) {
    sensors(Path::new("/sys/class/hwmon"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_figures_are_read_as_the_deck_means_them() {
        assert_eq!(cpu_ticks("cpu  10 2 30 400 5 6 7 8 0 0\ncpu0 1 1 1 1"), Some([10, 51, 405, 2]));
        assert_eq!(cpu_ticks("intr 1"), None);
        let info = "MemTotal:       1000 kB\nMemFree: 1 kB\nMemAvailable:    400 kB\nSwapTotal: 50 kB\nSwapFree: 20 kB\n";
        let read = memory(info, Some("some avg10=12.50 avg60=0.00 avg300=0.00 total=1\nfull avg10=0.00"));
        assert_eq!((read.total, read.used, read.swap_used, read.pressure), (1_024_000.0, 614_400.0, 30_720.0, 2));
        assert_eq!(memory(info, None).pressure, 1);
        assert_eq!(memory("MemTotal: 1000 kB\nMemAvailable: 30 kB", None).pressure, 4);
    }

    #[test]
    fn sensors_fans_and_the_battery_are_found_where_the_kernel_keeps_them() {
        let base = std::env::temp_dir().join(format!("baboon-hwmon-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let write = |path: &str, value: &str| {
            let path = base.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, format!("{value}\n")).unwrap();
        };
        for (path, value) in [
            ("hwmon/hwmon0/name", "coretemp"),
            ("hwmon/hwmon0/temp1_input", "61000"),
            ("hwmon/hwmon0/temp1_label", "Package id 0"),
            ("hwmon/hwmon0/temp2_input", "55000"),
            ("hwmon/hwmon0/temp2_label", "Core 0"),
            ("hwmon/hwmon1/name", "thinkpad"),
            ("hwmon/hwmon1/fan1_input", "2100"),
            ("power/BAT0/type", "Battery"),
            ("power/BAT0/capacity", "73"),
            ("power/BAT0/status", "Discharging"),
            ("power/mouse/type", "Battery"),
            ("power/mouse/scope", "Device"),
            ("power/mouse/capacity", "9"),
            ("thermal/thermal_zone0/temp", "95000"),
            ("thermal/thermal_zone0/trip_point_0_type", "critical"),
            ("thermal/thermal_zone0/trip_point_0_temp", "100000"),
        ] {
            write(path, value);
        }
        let (found, fans) = sensors(&base.join("hwmon"));
        assert_eq!(
            found.iter().map(|s| (s.name.as_str(), s.celsius, s.included_in_average)).collect::<Vec<_>>(),
            [("Package id 0", 61.0, false), ("Core 0", 55.0, true)]
        );
        assert_eq!(fans.iter().map(|f| (f.name.as_str(), f.rpm)).collect::<Vec<_>>(), [("Fan 1", Some(2100.0))]);
        let battery = power(&base.join("power"));
        assert_eq!((battery.has_battery, battery.percent, battery.on_battery, battery.charging), (1, 73, 1, 0));
        assert_eq!(thermal_state(&base.join("thermal").to_string_lossy()), 2);
        assert_eq!(thermal_state(&base.join("none").to_string_lossy()), -1, "no zone, no claim that all is well");
        assert_eq!(power(&base.join("none")).has_battery, 0);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn keeping_awake_asks_the_desktop_in_its_own_way() {
        let (program, args) = awake_command(true, true, 0.0);
        assert_eq!((program, args[5].as_str(), args[6].as_str()), ("gnome-session-inhibit", "suspend:idle", "tail"));
        let (program, args) = awake_command(false, false, 90.2);
        assert_eq!((program, args[2].as_str(), args[6].as_str()), ("systemd-inhibit", "--what=sleep", "91"));
    }
}
