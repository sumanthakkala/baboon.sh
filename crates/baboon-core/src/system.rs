//! This Mac, read natively: load, memory, network, disk, power, and the SMC's sensors and
//! fans. No subprocess and no privilege; the one thing here that needs root is writing a fan's
//! speed, which only the privileged helper does.
//!
//! One `Reader` is shared by everything that shows these figures and is confined to the worker
//! that samples. There is no all-key enumeration of the SMC and no permanent negative cache:
//! a reading that is not there now can be there at the next sample.

use crate::pulse::thermal::{self, Probe, Readings, Sensor};
use crate::pulse::{Fan, NetworkRateCounter, PowerReading, Snapshot};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, CString};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SmcValue {
    kind: u32,
    size: u32,
    bytes: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct RawMemory {
    total: f64,
    used: f64,
    swap_used: f64,
    has_used: i32,
    has_swap: i32,
    pressure: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawInterface {
    name: [c_char; 24],
    received: u64,
    sent: u64,
}

#[repr(C)]
#[derive(Default)]
struct RawPower {
    available: i32,
    has_battery: i32,
    percent: i32,
    on_battery: i32,
    charging: i32,
}

#[cfg(target_os = "linux")]
#[path = "linux/system.rs"]
mod native;
#[cfg(target_os = "linux")]
use native::*;

#[cfg(target_os = "macos")]
extern "C" {
    fn bbn_smc_open() -> u32;
    fn bbn_smc_close(connection: u32);
    fn bbn_smc_read(connection: u32, key: u32, value: *mut SmcValue) -> i32;
    fn bbn_smc_write(connection: u32, key: u32, value: *const SmcValue) -> i32;
    fn bbn_cpu_ticks(out: *mut u32) -> c_int;
    fn bbn_cpu_idle_state() -> c_int;
    fn bbn_memory(out: *mut RawMemory);
    fn bbn_network(out: *mut RawInterface, capacity: c_int) -> c_int;
    fn bbn_gpu_load(out: *mut f64) -> c_int;
    fn bbn_power(out: *mut RawPower);
    fn bbn_disk(path: *const c_char, total: *mut f64, important: *mut f64, available: *mut f64) -> c_int;
    fn bbn_thermal_state() -> c_int;
    fn bbn_uptime() -> f64;
    fn bbn_active_processors() -> c_int;
    fn bbn_reduce_motion() -> c_int;
    fn bbn_awake_create(display: c_int, timeout: f64, code: *mut i32) -> u32;
    fn bbn_awake_release(assertion: u32);
}

/// How many files the app asks to be allowed open: a workspace of many worktrees, each with
/// watchers, pipes and logs, ran into the 256 a process starts with.
pub const WANTED_OPEN_FILES: u64 = 8192;
/// macOS caps the soft limit here whatever the hard limit says.
const OPEN_MAX: u64 = 10240;

/// Raises the soft limit on open files towards [`WANTED_OPEN_FILES`], as far as the hard limit
/// and macOS (10240) allow. Returns the limit now in force.
pub fn raise_open_files() -> u64 {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return 0;
    }
    let target = limit.rlim_max.min(WANTED_OPEN_FILES).min(OPEN_MAX);
    if limit.rlim_cur >= target {
        return limit.rlim_cur;
    }
    let before = limit.rlim_cur;
    limit.rlim_cur = target;
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0 {
        return before;
    }
    target
}

/// The system's own alert, with an OK button, for what has to be said before there is a window
/// to say it in. Returns once it is closed. Needs no running app.
#[cfg(target_os = "macos")]
pub fn alert(title: &str, message: &str) {
    use std::ffi::{c_void, CString};
    type Ref = *const c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(allocator: Ref, text: *const std::ffi::c_char, encoding: u32) -> Ref;
        fn CFRelease(object: Ref);
        fn CFUserNotificationDisplayAlert(
            timeout: f64,
            flags: usize,
            icon: Ref,
            sound: Ref,
            localization: Ref,
            header: Ref,
            message: Ref,
            default_button: Ref,
            alternate_button: Ref,
            other_button: Ref,
            response: *mut usize,
        ) -> i32;
    }
    const UTF8: u32 = 0x0800_0100;
    let none = std::ptr::null();
    let text = |text: &str| CString::new(text.replace('\0', "")).unwrap_or_default();
    let (title, message) = (text(title), text(message));
    // SAFETY: both strings are NUL-terminated UTF-8 and outlive the calls; null is allowed for
    // every reference left out; what is created here is released here.
    unsafe {
        let (title, message) =
            (CFStringCreateWithCString(none, title.as_ptr(), UTF8), CFStringCreateWithCString(none, message.as_ptr(), UTF8));
        let mut response = 0;
        CFUserNotificationDisplayAlert(0.0, 0, none, none, none, title, message, none, none, none, &mut response);
        for made in [title, message] {
            if !made.is_null() {
                CFRelease(made);
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn alert(title: &str, message: &str) {
    let (text, titled) = (format!("--text={message}"), format!("--title={title}"));
    let null = std::process::Stdio::null;
    // Whichever dialog tool the desktop came with; with none, a notification.
    let tools: [(&str, Vec<&str>); 3] = [
        ("zenity", vec!["--error", "--no-markup", &titled, &text]),
        ("kdialog", vec!["--title", title, "--error", message]),
        ("notify-send", vec!["--urgency=critical", title, message]),
    ];
    for (program, args) in tools {
        if std::process::Command::new(program).args(args).stdin(null()).stdout(null()).stderr(null()).status().is_ok() {
            return;
        }
    }
}

/// The account's full name, as `NSFullUserName` gives it: the password database's name field
/// up to its first comma, else the login name, else `$USER`. The stash signs messages with it.
pub fn account_name() -> String {
    let mut record: libc::passwd = unsafe { std::mem::zeroed() };
    let mut buffer = vec![0 as c_char; 4096];
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let status = unsafe { libc::getpwuid_r(libc::getuid(), &mut record, buffer.as_mut_ptr(), buffer.len(), &mut found) };
    let field = |pointer: *const c_char| {
        if pointer.is_null() {
            String::new()
        } else {
            unsafe { std::ffi::CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
        }
    };
    if status == 0 && !found.is_null() {
        let full = field(record.pw_gecos);
        let full = full.split(',').next().unwrap_or("").trim();
        if !full.is_empty() {
            return full.to_string();
        }
        let login = field(record.pw_name);
        if !login.is_empty() {
            return login;
        }
    }
    std::env::var("USER").unwrap_or_default()
}

/// Whether the user asked macOS to reduce motion: pets stand still, flourishes are skipped.
pub fn reduce_motion() -> bool {
    (unsafe { bbn_reduce_motion() }) != 0
}

/// Seconds since boot, the time asleep not counted: the clock rates and intervals are measured on.
pub fn uptime() -> f64 {
    // SAFETY: reads a clock.
    unsafe { bbn_uptime() }
}

/// The kernel's word on memory: 1 normal, 2 warning, 4 critical. Normal when it says nothing.
pub fn memory_pressure() -> i32 {
    let mut memory = RawMemory::default();
    // SAFETY: the struct is the one the helper fills.
    unsafe { bbn_memory(&mut memory) };
    memory.pressure.max(1)
}

/// The kernel's one-minute load average over this Mac's cores: 1.0 is every core busy. One
/// call, maintained whether or not anything is watching.
pub fn load() -> f64 {
    let mut values = [0f64; 3];
    // SAFETY: the buffer holds the three values asked for.
    if unsafe { libc::getloadavg(values.as_mut_ptr(), 3) } <= 0 {
        return 0.0;
    }
    // SAFETY: reads a count.
    values[0].max(0.0) / unsafe { bbn_active_processors() }.max(1) as f64
}

/// macOS's own word on heat: "Nominal", "Warm", "Serious", "Critical".
pub fn thermal_state() -> &'static str {
    // SAFETY: reads a value from the process's own information.
    match unsafe { bbn_thermal_state() } {
        0 => "Nominal",
        1 => "Warm",
        2 => "Serious",
        3 => "Critical",
        _ => "Unknown",
    }
}

/// Whether macOS reports thermal pressure: the moment automatic cooling goes to full speed.
pub fn under_thermal_pressure() -> bool {
    // SAFETY: as above.
    (unsafe { bbn_thermal_state() }) >= 2
}

pub fn power() -> PowerReading {
    let mut raw = RawPower::default();
    // SAFETY: the struct is the one the helper fills.
    unsafe { bbn_power(&mut raw) };
    if raw.available == 0 {
        return PowerReading::unavailable();
    }
    if raw.has_battery == 0 {
        return PowerReading::default();
    }
    PowerReading {
        battery_percent: Some(raw.percent as i64),
        on_battery: raw.on_battery != 0,
        charging: raw.charging != 0,
        available: true,
    }
}

#[cfg(target_os = "macos")]
fn sysctl_string(name: &str) -> Option<String> {
    let name = CString::new(name).ok()?;
    let mut size = 0usize;
    // SAFETY: a null buffer asks for the size alone.
    if unsafe { libc::sysctlbyname(name.as_ptr(), std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0
        || size == 0
        || size >= 1024
    {
        return None;
    }
    let mut bytes = vec![0u8; size];
    // SAFETY: the buffer is `size` bytes, as passed.
    if unsafe { libc::sysctlbyname(name.as_ptr(), bytes.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned()).filter(|text| !text.is_empty())
}

#[cfg(target_os = "linux")]
pub use native::chip;

/// The chip's name as macOS gives it: "Apple M2 Max".
#[cfg(target_os = "macos")]
pub fn chip() -> String {
    sysctl_string("machdep.cpu.brand_string").or_else(|| sysctl_string("hw.model")).unwrap_or_else(|| crate::say::said("This Mac"))
}

fn smc_key(name: &str) -> u32 {
    name.bytes().fold(0u32, |key, byte| (key << 8) | byte as u32)
}

/// A connection to the SMC. Fan keys, numeric formats and the Apple Silicon unlock sequence
/// adapted from Stats, Copyright (c) 2019 Serhiy Mytrovtsiy, MIT.
pub struct Smc {
    connection: u32,
    unlocked: bool,
}

impl Drop for Smc {
    fn drop(&mut self) {
        // SAFETY: the connection is this value's own, closed once.
        unsafe { bbn_smc_close(self.connection) }
    }
}

impl Default for Smc {
    fn default() -> Smc {
        Smc::open()
    }
}

impl Smc {
    pub fn open() -> Smc {
        // SAFETY: opens a connection or answers zero.
        Smc { connection: unsafe { bbn_smc_open() }, unlocked: false }
    }

    pub fn available(&self) -> bool {
        self.connection != 0
    }

    fn read(&self, name: &str) -> Option<SmcValue> {
        if name.len() != 4 || self.connection == 0 {
            return None;
        }
        let mut value = SmcValue::default();
        // SAFETY: the value is the struct the helper fills.
        (unsafe { bbn_smc_read(self.connection, smc_key(name), &mut value) } == 0).then_some(value)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        let value = self.read(name)?;
        let kind = value.kind.to_be_bytes();
        thermal::decode_smc(std::str::from_utf8(&kind).ok()?, &value.bytes[..(value.size as usize).min(32)])
    }

    fn mode_key(&self, id: i64) -> String {
        let lower = format!("F{id}md");
        if self.read(&lower).is_some() {
            lower
        } else {
            format!("F{id}Md")
        }
    }

    /// The fans as the hardware reports them now, or nothing where there is no count to read.
    pub fn fans(&self) -> Option<Vec<Fan>> {
        let count = self.number("FNum").filter(|count| (0.0..=10.0).contains(count))? as i64;
        let fans = (0..count).map(|id| {
            let mut name = format!("Fan {}", id + 1);
            if let Some(raw) = self.read(&format!("F{id}ID")) {
                let data = &raw.bytes[..(raw.size as usize).min(32)];
                let offset = if raw.kind == smc_key("{fds") { 4 } else { 0 };
                let label: Vec<u8> = data.iter().skip(offset).take_while(|byte| **byte != 0).copied().collect();
                if let Some(label) = String::from_utf8(label)
                    .ok()
                    .filter(|label| label.is_ascii())
                    .map(|label| label.trim().to_string())
                    .filter(|label| !label.is_empty())
                {
                    name = label;
                }
            }
            let mode = self.number(&self.mode_key(id));
            let forced = self.number("FS! ").map(|mask| mask as i64 & (1 << id) != 0);
            Fan {
                id,
                name,
                rpm: self.number(&format!("F{id}Ac")),
                minimum: self.number(&format!("F{id}Mn")),
                maximum: self.number(&format!("F{id}Mx")),
                target: self.number(&format!("F{id}Tg")),
                manual: mode.map(|mode| mode == 1.0).or(forced),
            }
        });
        Some(fans.collect())
    }

    /// A processor temperature from a bounded set of sensors.
    pub fn temperature(&self) -> Option<f64> {
        ["TC0P", "TC0D", "Tp0P", "Tp01", "Tp05", "Te05", "Te0S"]
            .iter()
            .find_map(|name| self.number(name).filter(|value| *value > 0.0 && *value < 130.0))
    }

    fn write(&self, name: &str, number: f64, attempts: usize) -> Result<(), String> {
        let mut value = self.read(name).ok_or_else(|| format!("This Mac does not expose {name}."))?;
        let kind = value.kind.to_be_bytes();
        let data: Vec<u8> = match &kind {
            b"ui8 " => vec![(number as i64).clamp(0, 255) as u8],
            b"ui16" => ((number as i64).clamp(0, 65_535) as u16).to_be_bytes().to_vec(),
            b"fpe2" => (((number * 4.0) as i64).clamp(0, 65_535) as u16).to_be_bytes().to_vec(),
            b"flt " => (number as f32).to_le_bytes().to_vec(),
            _ => return Err("Unsupported fan control format.".into()),
        };
        if data.len() != value.size as usize {
            return Err("Unexpected fan control size.".into());
        }
        value.bytes[..data.len()].copy_from_slice(&data);
        let mut result = 0;
        for attempt in 0..attempts.max(1) {
            // SAFETY: the value is a whole struct of this process's own.
            result = unsafe { bbn_smc_write(self.connection, smc_key(name), &value) };
            if result == 0 {
                return Ok(());
            }
            if attempt + 1 < attempts {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        Err(format!("macOS rejected the fan change ({result}). Automatic cooling will be restored."))
    }

    fn fan(&self, id: i64) -> Option<Fan> {
        self.fans()?.into_iter().find(|fan| fan.id == id)
    }

    /// Called only by the privileged helper, after validating against the live hardware range.
    pub fn set_fan(&mut self, id: i64, rpm: i64) -> Result<(), String> {
        let fan = self.fan(id).ok_or("Fan is unavailable.")?;
        fan.validate(rpm)?;
        let pause = |seconds: f64| std::thread::sleep(std::time::Duration::from_secs_f64(seconds));
        if cfg!(target_arch = "aarch64") {
            let mode = self.mode_key(id);
            let direct = self.write(&mode, 1.0, 1).and_then(|_| {
                if wait_for_value(1.0, 0.0, 6, || self.number(&mode), pause) {
                    Ok(())
                } else {
                    Err("macOS did not switch this fan to Manual.".to_string())
                }
            });
            if let Err(error) = direct {
                if self.number("Ftst").is_none() {
                    return Err(error);
                }
                if !self.unlocked {
                    if self.number("Ftst") != Some(0.0) {
                        return Err("Another application is controlling the fans. Return it to automatic first.".into());
                    }
                    // Ownership is recorded before the first write so a failed unlock is restored too.
                    self.unlocked = true;
                    self.write("Ftst", 1.0, 10)?;
                    pause(3.0);
                }
                self.write(&mode, 1.0, 40)?;
                if !wait_for_value(1.0, 0.0, 51, || self.number(&mode), pause) {
                    return Err("macOS did not switch this fan to Manual.".into());
                }
            }
        } else {
            let mode = self.mode_key(id);
            let has_mode = self.read(&mode).is_some();
            let mask = self.number("FS! ");
            if !has_mode && mask.is_none() {
                return Err("This Mac does not expose manual fan control.".into());
            }
            if has_mode {
                self.write(&mode, 1.0, 1)?;
            }
            if let Some(mask) = mask {
                self.write("FS! ", (mask as i64 | (1 << id)) as f64, 1)?;
            }
        }
        self.write(&format!("F{id}Tg"), rpm as f64, 10)?;
        // The SMC acknowledges the write before its read register necessarily catches up: one
        // immediate read falsely rejected real changes. The target (F*Tg) is what confirms it,
        // not the fan's actual speed (F*Ac), which takes seconds to follow.
        let target = format!("F{id}Tg");
        if !wait_for_value(rpm as f64, 1.0, 51, || self.number(&target), pause) || self.fan(id).and_then(|fan| fan.manual) != Some(true) {
            return Err(format!("macOS did not confirm the requested {rpm} RPM. Automatic cooling was requested; try again."));
        }
        Ok(())
    }

    pub fn automatic(&mut self, id: i64) -> Result<(), String> {
        if !(0..10).contains(&id) {
            return Err("Invalid fan.".into());
        }
        let mode = self.mode_key(id);
        if cfg!(target_arch = "aarch64") {
            self.write(&mode, 0.0, 10)?;
            self.write(&format!("F{id}Tg"), 0.0, 10)?;
        } else {
            if self.read(&mode).is_some() {
                self.write(&mode, 0.0, 1)?;
            }
            if let Some(mask) = self.number("FS! ") {
                self.write("FS! ", (mask as i64 & !(1 << id)) as f64, 1)?;
            }
        }
        let pause = |seconds: f64| std::thread::sleep(std::time::Duration::from_secs_f64(seconds));
        if wait_for_value(0.0, 0.0, 51, || self.fan(id).and_then(|fan| fan.manual).map(|manual| if manual { 1.0 } else { 0.0 }), pause) {
            Ok(())
        } else {
            Err("macOS has not confirmed automatic cooling yet.".into())
        }
    }

    pub fn finish_control(&mut self) -> Result<(), String> {
        if self.unlocked {
            self.write("Ftst", 0.0, 10)?;
            self.unlocked = false;
        }
        Ok(())
    }
}

/// Firmware writes can acknowledge before their read registers update. Bounded (51 reads, five
/// seconds), shared by target and mode verification, and never used by the monitoring reader.
pub fn wait_for_value(
    expected: f64,
    tolerance: f64,
    attempts: usize,
    mut read: impl FnMut() -> Option<f64>,
    mut pause: impl FnMut(f64),
) -> bool {
    for attempt in 0..attempts {
        if read().is_some_and(|actual| actual.is_finite() && (actual - expected).abs() <= tolerance) {
            return true;
        }
        if attempt + 1 < attempts {
            pause(0.1);
        }
    }
    false
}

/// One automatic-cooling reading: the hottest processor or graphics sensor, and the fans.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoolingSample {
    pub hottest: Option<Sensor>,
    pub fans: Option<Vec<Fan>>,
}

/// What samples the Mac. The deck's controller holds one; a test hands it a stand-in.
pub trait Reading: Send {
    fn reset(&mut self);
    fn sample(&mut self, include_thermal_details: bool) -> Snapshot;
    fn cooling_sample(&mut self) -> CoolingSample;
}

#[derive(Default)]
pub struct Reader {
    smc: Option<Smc>,
    cpu_ticks: Option<[u32; 4]>,
    network: NetworkRateCounter,
    disk: (Option<f64>, Option<f64>, Option<f64>),
    disk_read_at: Option<f64>,
    chip: Option<String>,
    probes: Vec<Probe>,
    thermals: Option<Readings>,
    thermals_read_at: Option<f64>,
}

// The SMC connection is a Mach port: usable from whichever one thread holds the reader.
unsafe impl Send for Reader {}

impl Reader {
    fn prepare(&mut self) {
        if self.smc.is_none() {
            self.smc = Some(Smc::open()).filter(Smc::available);
        }
        if self.chip.is_none() {
            let chip = chip();
            self.probes = thermal::probes(&chip);
            self.chip = Some(chip);
        }
    }

    fn cpu_load(&mut self) -> Option<f64> {
        let mut current = [0u32; 4];
        // SAFETY: the buffer holds the four counters the helper writes.
        if unsafe { bbn_cpu_ticks(current.as_mut_ptr()) } == 0 {
            self.cpu_ticks = None;
            return None;
        }
        let previous = self.cpu_ticks.replace(current)?;
        let differences: Vec<f64> = current.iter().zip(previous).map(|(now, before)| now.wrapping_sub(before) as f64).collect();
        let total: f64 = differences.iter().sum();
        // SAFETY: reads a constant.
        let idle = unsafe { bbn_cpu_idle_state() } as usize;
        (total > 0.0).then(|| ((1.0 - differences[idle.min(3)] / total) * 100.0).clamp(0.0, 100.0))
    }

    fn network_counters() -> HashMap<String, (u64, u64)> {
        let mut raw = [RawInterface { name: [0; 24], received: 0, sent: 0 }; 32];
        // SAFETY: the buffer holds the capacity passed.
        let count = unsafe { bbn_network(raw.as_mut_ptr(), raw.len() as c_int) }.clamp(0, raw.len() as c_int) as usize;
        raw[..count]
            .iter()
            .map(|interface| {
                // C's `char` is signed on some machines and not on others.
                #[allow(clippy::unnecessary_cast)]
                let name: Vec<u8> = interface.name.iter().take_while(|byte| **byte != 0).map(|byte| *byte as u8).collect();
                (String::from_utf8_lossy(&name).into_owned(), (interface.received, interface.sent))
            })
            .collect()
    }

    fn read_disk() -> (Option<f64>, Option<f64>, Option<f64>) {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let Ok(path) = CString::new(home) else { return (None, None, None) };
        let (mut total, mut important, mut available) = (0.0, 0.0, 0.0);
        // SAFETY: the path is NUL-terminated and the three doubles are this frame's.
        let read = unsafe { bbn_disk(path.as_ptr(), &mut total, &mut important, &mut available) };
        ((read & 1 != 0).then_some(total), (read & 2 != 0).then_some(important), (read & 4 != 0).then_some(available))
    }
}

impl Reading for Reader {
    /// Monitoring paused: rates and baselines are forgotten so a revisit never averages a long
    /// hidden interval into a live figure, and the disk is read fresh.
    fn reset(&mut self) {
        self.smc = None;
        self.cpu_ticks = None;
        self.network = NetworkRateCounter::default();
        self.disk_read_at = None;
        self.thermals = None;
        self.thermals_read_at = None;
    }

    fn sample(&mut self, include_thermal_details: bool) -> Snapshot {
        let _trace = crate::trace::span(c"PulseDeck.Sample");
        self.prepare();
        let now = uptime();
        let mut snapshot =
            Snapshot { chip: self.chip.clone().unwrap_or_else(|| crate::say::said("This Mac")), uptime: now, ..Default::default() };
        snapshot.cpu = self.cpu_load();
        let mut gpu = 0.0;
        // SAFETY: the double is this frame's.
        snapshot.gpu = (unsafe { bbn_gpu_load(&mut gpu) } != 0).then_some(gpu);
        let mut memory = RawMemory::default();
        // SAFETY: the struct is the one the helper fills.
        unsafe { bbn_memory(&mut memory) };
        snapshot.memory_total = memory.total;
        snapshot.memory_used = (memory.has_used != 0).then_some(memory.used);
        snapshot.swap_used = (memory.has_swap != 0).then_some(memory.swap_used);
        if memory.pressure != 0 {
            snapshot.memory_pressure = match memory.pressure {
                4 => "Critical",
                2 => "Elevated",
                _ => "Normal",
            }
            .into();
        }
        (snapshot.download_bytes, snapshot.upload_bytes) = self.network.sample(&Reader::network_counters(), now);
        // Two scalars kept for at most thirty visible seconds. A failed read replaces the old
        // capacity with nothing; resuming forces a fresh one.
        if self.disk_read_at.is_none_or(|at| now - at >= 30.0) {
            self.disk = Reader::read_disk();
            self.disk_read_at = Some(now);
        }
        (snapshot.disk_total, snapshot.disk_available, snapshot.disk_free) = self.disk;
        if let Some(smc) = &self.smc {
            // Expanded details add at most one bounded, family-specific probe every five
            // visible seconds. Collapsing releases the values.
            if include_thermal_details {
                if self.thermals_read_at.is_none_or(|at| now - at >= 5.0) {
                    self.thermals = Some(thermal::read(&self.probes, |key| smc.number(key)));
                    self.thermals_read_at = Some(now);
                }
                snapshot.thermals = self.thermals.clone();
            } else {
                self.thermals = None;
                self.thermals_read_at = None;
            }
            let first = self
                .probes
                .iter()
                .filter(|probe| probe.group == thermal::Group::Cpu)
                .find_map(|probe| thermal::read(std::slice::from_ref(probe), |key| smc.number(key)).sensors.into_iter().next());
            if let Some(sensor) = first {
                snapshot.temperature = Some(sensor.celsius);
                snapshot.temperature_sensor = Some(sensor.name);
            }
            snapshot.fans = smc.fans();
        }
        #[cfg(target_os = "linux")]
        {
            let (sensors, fans) = native::hardware();
            let readings = Readings { sensors };
            if let Some(hottest) = readings.hottest_chip() {
                snapshot.temperature = Some(hottest.celsius);
                snapshot.temperature_sensor = Some(hottest.name.clone());
            }
            snapshot.fans = Some(fans).filter(|fans| !fans.is_empty());
            snapshot.thermals = include_thermal_details.then_some(readings);
        }
        snapshot.power = power();
        snapshot.thermal_state = thermal_state().into();
        snapshot
    }

    /// What automatic cooling reads every few seconds, page shown or not: every processor and
    /// graphics sensor of this chip's bounded probe list (the hottest of them is what is
    /// cooled), and the fans. Nothing else, so a hidden page costs a few dozen SMC reads and
    /// the deck's own sampling and its counters are left alone.
    fn cooling_sample(&mut self) -> CoolingSample {
        self.prepare();
        let Some(smc) = &self.smc else { return CoolingSample::default() };
        let chip: Vec<Probe> =
            self.probes.iter().filter(|probe| matches!(probe.group, thermal::Group::Cpu | thermal::Group::Gpu)).cloned().collect();
        let readings = thermal::read(&chip, |key| smc.number(key));
        let hottest = readings.sensors.into_iter().fold(None, |best: Option<Sensor>, sensor| match best {
            Some(best) if best.celsius >= sensor.celsius => Some(best),
            _ => Some(sensor),
        });
        CoolingSample { hottest, fans: smc.fans() }
    }
}

/// What holds the Mac awake. The real one is `PowerAssertions`; a test hands in its own.
pub trait AwakeDriving {
    /// Replaces whatever is held: nothing (`None`), the system kept awake, or the display too.
    /// `timeout` is seconds from now after which macOS lets go by itself.
    fn replace(&mut self, display: Option<bool>, timeout: Option<f64>) -> Result<(), String>;
    fn power(&mut self) -> PowerReading;
}

/// The native form of KeepingYouAwake's `caffeinate -i` / `-di`. macOS owns an assertion's
/// lifetime, so the process ending releases it even when no cleanup gets to run.
#[derive(Default)]
pub struct PowerAssertions {
    held: Vec<u32>,
}

impl PowerAssertions {
    fn release(&mut self) {
        for assertion in self.held.drain(..) {
            // SAFETY: each assertion is this value's own, released once.
            unsafe { bbn_awake_release(assertion) }
        }
    }

    pub fn holding(&self) -> usize {
        self.held.len()
    }
}

impl Drop for PowerAssertions {
    fn drop(&mut self) {
        self.release();
    }
}

impl AwakeDriving for PowerAssertions {
    fn replace(&mut self, display: Option<bool>, timeout: Option<f64>) -> Result<(), String> {
        self.release();
        let Some(display) = display else { return Ok(()) };
        for with_display in if display { vec![false, true] } else { vec![false] } {
            let mut code = 0;
            // SAFETY: the code is this frame's.
            let assertion = unsafe { bbn_awake_create(with_display as c_int, timeout.unwrap_or(0.0), &mut code) };
            if assertion == 0 {
                self.release();
                return Err(crate::say::said(&format!("macOS could not enable Keep Awake ({code}).")));
            }
            self.held.push(assertion);
        }
        Ok(())
    }

    fn power(&mut self) -> PowerReading {
        power()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_open_files_limit_is_raised_and_never_lowered() {
        let mut before = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut before) }, 0);
        let now = raise_open_files();
        assert!(now >= before.rlim_cur);
        assert!(now <= before.rlim_max.min(WANTED_OPEN_FILES.max(before.rlim_cur)));
        // Asked again, it stays.
        assert_eq!(raise_open_files(), now);
    }

    #[test]
    fn firmware_verification_waits_for_the_register_and_is_bounded() {
        let mut readings = vec![None, Some(f64::NAN), Some(1800.0), Some(1800.0), Some(3000.0)].into_iter();
        let mut waits = 0;
        assert!(wait_for_value(
            3000.0,
            1.0,
            51,
            || readings.next().flatten(),
            |delay| {
                assert_eq!(delay, 0.1);
                waits += 1;
            }
        ));
        assert_eq!(waits, 4, "an acknowledgement must not fail on the first stale read");

        // An ignored small change is rejected, and the retrying stops.
        let (mut reads, mut waits) = (0, 0);
        assert!(!wait_for_value(
            3050.0,
            1.0,
            51,
            || {
                reads += 1;
                Some(3000.0)
            },
            |_| waits += 1
        ));
        assert_eq!((reads, waits), (51, 50), "verification is bounded to five seconds");
        assert_eq!(smc_key("FNum"), 0x464e_756d);
    }

    /// Reads only: no fan is ever written by a test, and nothing here needs privilege.
    #[test]
    fn the_native_reader_samples_without_privileges_or_subprocesses() {
        let mut reader = Reader::default();
        let first = reader.sample(false);
        assert!(first.thermals.is_none());
        assert!(first.memory_total > 0.0 && first.memory_used.is_some_and(|used| used > 0.0 && used <= first.memory_total));
        assert_eq!(first.cpu, None, "CPU requires two time-separated samples");
        assert_eq!(first.download_bytes, None);
        assert!(first.disk_total.is_some_and(|total| total > 0.0) && first.disk_free.is_some());
        assert!(first.uptime > 0.0 && !first.chip.is_empty());
        let unknown = if cfg!(target_os = "macos") { "Nominal" } else { "Unknown" };
        assert!([unknown, "Nominal", "Warm", "Serious", "Critical"].contains(&first.thermal_state.as_str()));
        assert!(["Normal", "Elevated", "Critical"].contains(&first.memory_pressure.as_str()));
        std::thread::sleep(std::time::Duration::from_millis(120));
        let second = reader.sample(true);
        assert!(second.cpu.is_none_or(|cpu| (0.0..=100.0).contains(&cpu)));
        assert!(second.gpu.is_none_or(|gpu| (0.0..=100.0).contains(&gpu)));
        assert!(second.fans.as_ref().is_none_or(|fans| fans.len() <= 10));
        assert!(second.thermals.as_ref().is_none_or(|thermals| thermals.sensors.len() <= 64));
        assert!(second.temperature.is_none_or(|celsius| celsius > 0.0 && celsius < 130.0));
        let cooling = reader.cooling_sample();
        assert!(cooling.hottest.as_ref().is_none_or(|sensor| sensor.celsius > 0.0 && sensor.celsius < 130.0));
        assert_eq!(cooling.fans.map(|fans| fans.len()), second.fans.as_ref().map(Vec::len));
        reader.reset();
        let resumed = reader.sample(false);
        assert_eq!((resumed.cpu, resumed.download_bytes, resumed.thermals), (None, None, None));
        assert!(load() >= 0.0 && uptime() >= resumed.uptime);
        let power = power();
        assert!(power.battery_percent.is_none_or(|percent| (0..=100).contains(&percent)));
    }

    /// A real assertion, held for an instant and released: what `caffeinate` does, and gone
    /// with this process whatever happens.
    #[cfg(target_os = "macos")]
    #[test]
    fn power_assertions_are_taken_replaced_and_released() {
        let mut driver = PowerAssertions::default();
        driver.replace(Some(false), None).unwrap();
        assert_eq!(driver.holding(), 1);
        driver.replace(Some(true), Some(30.0)).unwrap();
        assert_eq!(driver.holding(), 2, "the system and the display");
        driver.replace(None, None).unwrap();
        assert_eq!(driver.holding(), 0);
    }
}
