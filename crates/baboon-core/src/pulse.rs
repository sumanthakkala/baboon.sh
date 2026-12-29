//! The Pulse Deck's values: its settings and Keep Awake's, a reading of the Mac and how each
//! figure stands, the fans and the lease on them, the curve automatic cooling runs them along,
//! the chip's temperature probes, and the clocks. Everything here is a value: what reads the
//! hardware, holds the Mac awake or talks to the fan helper hands these in and takes them out.

use crate::headroom::Limits;
use crate::zones::{self, Zone};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

pub mod deck;
#[cfg(target_os = "macos")]
pub mod fan_wire;
pub mod fan_worker;
pub mod fans;
pub mod helper;
#[cfg(not(target_os = "macos"))]
mod speed;
pub mod thermal;

fn flag(value: &Value, key: &str, default: bool) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn whole(value: &Value, key: &str, default: i64) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(default)
}

// MARK: Keep Awake

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AwakeSettings {
    pub keep_display_awake: bool,
    /// On by default: the app is open because agents are at work in it, and a Mac that sleeps
    /// mid-turn leaves them stopped halfway.
    pub activate_on_launch: bool,
    /// Whether this state file has been handed the launch default above. True on a fresh one;
    /// absent, in a file written before this existed, is false, which is the point
    /// (`Engine::hand_over_awake_default`).
    pub launch_default_applied: bool,
    pub only_on_power: bool,
    pub battery_floor: i64,
    /// Zero is unlimited. A custom duration is bounded to a week.
    pub duration_minutes: i64,
}

impl Default for AwakeSettings {
    fn default() -> AwakeSettings {
        AwakeSettings {
            keep_display_awake: true,
            activate_on_launch: true,
            launch_default_applied: true,
            only_on_power: false,
            battery_floor: 20,
            duration_minutes: 0,
        }
    }
}

impl AwakeSettings {
    /// As written, never corrected here: the hand-over is one decision taken once, where it can
    /// also be written back.
    pub fn from_json(value: &Value) -> AwakeSettings {
        AwakeSettings {
            keep_display_awake: flag(value, "keepDisplayAwake", true),
            activate_on_launch: flag(value, "activateOnLaunch", true),
            launch_default_applied: flag(value, "launchDefaultApplied", false),
            only_on_power: flag(value, "onlyOnPower", false),
            battery_floor: whole(value, "batteryFloor", 20).clamp(0, 100),
            duration_minutes: whole(value, "durationMinutes", 0).clamp(0, 10_080),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "keepDisplayAwake": self.keep_display_awake, "activateOnLaunch": self.activate_on_launch,
            "launchDefaultApplied": self.launch_default_applied, "onlyOnPower": self.only_on_power,
            "batteryFloor": self.battery_floor, "durationMinutes": self.duration_minutes,
        })
    }
}

/// How long a break to suggest after a run awake: nothing under two hours, then quarter hours
/// that grow with the hours and with how hard the Mac worked, never more than an hour.
pub fn rest_minutes(awake_seconds: f64, load: Option<f64>) -> Option<i64> {
    let hours = awake_seconds / 3600.0;
    if hours < 2.0 {
        return None;
    }
    let busy = (load.unwrap_or(0.3) + 0.4).clamp(0.4, 1.5);
    let quarters = (hours * 5.0 * busy / 15.0).round();
    Some((quarters as i64 * 15).clamp(15, 60))
}

/// A stretch of time as a person would say it: 45m, 2h 05m, 1d 3h.
pub fn duration(seconds: f64) -> String {
    let total = seconds.max(0.0) as i64;
    let (days, hours, minutes) = (total / 86_400, total / 3600 % 24, total / 60 % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}

// MARK: The deck's settings

/// A reading the top bar can show (Settings → Pulse Deck → Top bar readouts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stat {
    Cpu,
    Memory,
    Storage,
    Temperature,
    Gpu,
    Bluetooth,
}

impl Stat {
    pub const ALL: [Stat; 6] = [Stat::Cpu, Stat::Memory, Stat::Storage, Stat::Temperature, Stat::Gpu, Stat::Bluetooth];

    /// Whether this system offers the reading.
    pub fn offered(self) -> bool {
        crate::platform::READS_SENSORS || matches!(self, Stat::Cpu | Stat::Memory | Stat::Storage)
    }

    pub fn raw(self) -> &'static str {
        match self {
            Stat::Cpu => "cpu",
            Stat::Memory => "memory",
            Stat::Storage => "storage",
            Stat::Temperature => "temperature",
            Stat::Gpu => "gpu",
            Stat::Bluetooth => "bluetooth",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Stat::Cpu => "Processor",
            Stat::Memory => "Memory",
            Stat::Storage => "Storage",
            Stat::Temperature => "Temperature",
            Stat::Gpu => "Graphics",
            Stat::Bluetooth => "Bluetooth batteries",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Stat::Cpu => "cpu",
            Stat::Memory => "memorychip",
            Stat::Storage => "internaldrive",
            Stat::Temperature => "thermometer.medium",
            Stat::Gpu => "square.3.layers.3d",
            Stat::Bluetooth => "battery.75percent",
        }
    }

    /// The widest value it can show, for the bar to measure; for the Bluetooth batteries, each
    /// device's.
    pub fn widest(self) -> &'static str {
        match self {
            Stat::Cpu | Stat::Memory | Stat::Gpu | Stat::Bluetooth => "100%",
            Stat::Storage => "999 GB",
            Stat::Temperature => "105°",
        }
    }
}

/// Automatic cooling: while it is on, the hottest processor or graphics sensor is read every
/// few seconds and the fans are run along a line from `start` (macOS's own speed, or more) to
/// full speed at `full`; below the start, less a margin, they are macOS's again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoolingSettings {
    pub enabled: bool,
    pub start_celsius: i64,
    pub full_celsius: i64,
}

impl Default for CoolingSettings {
    fn default() -> CoolingSettings {
        CoolingSettings { enabled: false, start_celsius: 75, full_celsius: 92 }
    }
}

impl CoolingSettings {
    pub const START_RANGE: (i64, i64) = (55, 90);
    pub const FULL_RANGE: (i64, i64) = (70, 100);

    pub fn from_json(value: &Value) -> CoolingSettings {
        let mut settings = CoolingSettings {
            enabled: flag(value, "enabled", false),
            start_celsius: whole(value, "startCelsius", 75),
            full_celsius: whole(value, "fullCelsius", 92),
        };
        settings.normalize();
        settings
    }

    /// The start within its range, full speed at least five degrees above it.
    pub fn normalize(&mut self) {
        self.start_celsius = self.start_celsius.clamp(Self::START_RANGE.0, Self::START_RANGE.1);
        self.full_celsius = self.full_celsius.max(self.start_celsius + 5).max(Self::FULL_RANGE.0).min(Self::FULL_RANGE.1);
    }

    pub fn to_json(&self) -> Value {
        json!({ "enabled": self.enabled, "startCelsius": self.start_celsius, "fullCelsius": self.full_celsius })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub show_clock: bool,
    pub show_seconds: bool,
    pub use_24_hour_clock: bool,
    /// None follows the system zone. Up to four more clocks are pinned.
    pub clock_time_zone_id: Option<String>,
    pub world_time_zone_ids: Vec<String>,
    /// The same clocks across the top of the window, whatever page is showing.
    pub show_clocks_in_toolbar: bool,
    /// Readings shown small in the top bar; none at first.
    pub toolbar_stats: Vec<Stat>,
    /// Weather and daylight beside each clock. Off means the app asks the internet nothing.
    pub show_weather: bool,
    pub refresh_seconds: i64,
    pub cooling: CoolingSettings,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            enabled: true,
            show_clock: true,
            show_seconds: true,
            use_24_hour_clock: true,
            clock_time_zone_id: None,
            world_time_zone_ids: Vec::new(),
            show_clocks_in_toolbar: true,
            toolbar_stats: Vec::new(),
            show_weather: true,
            refresh_seconds: 2,
            cooling: CoolingSettings::default(),
        }
    }
}

impl Settings {
    pub const MAXIMUM_WORLD_CLOCKS: usize = 4;

    /// Pins a city beside the main clock, or takes it down; a fifth is not pinned.
    pub fn toggle_world_clock(&mut self, id: &str) {
        if let Some(index) = self.world_time_zone_ids.iter().position(|each| each == id) {
            self.world_time_zone_ids.remove(index);
        } else if self.world_time_zone_ids.len() < Self::MAXIMUM_WORLD_CLOCKS {
            self.world_time_zone_ids.push(id.to_string());
        }
    }

    /// As stored: zones the database does not know dropped, pinned clocks once each and four
    /// at most, readings in the list's own order.
    pub fn from_json(value: &Value) -> Settings {
        let mut seen = HashSet::new();
        let world = value.get("worldTimeZoneIDs").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        let stats: Vec<&str> = value
            .get("toolbarStats")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        Settings {
            enabled: flag(value, "enabled", true),
            show_clock: flag(value, "showClock", true),
            show_seconds: flag(value, "showSeconds", true),
            use_24_hour_clock: flag(value, "use24HourClock", true),
            clock_time_zone_id: value.get("clockTimeZoneID").and_then(Value::as_str).filter(|id| zones::is_valid(id)).map(str::to_string),
            world_time_zone_ids: world
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| zones::is_valid(id) && seen.insert(*id))
                .take(Self::MAXIMUM_WORLD_CLOCKS)
                .map(str::to_string)
                .collect(),
            show_clocks_in_toolbar: flag(value, "showClocksInToolbar", true),
            toolbar_stats: Stat::ALL.into_iter().filter(|stat| stats.contains(&stat.raw())).collect(),
            show_weather: flag(value, "showWeather", true),
            refresh_seconds: whole(value, "refreshSeconds", 2),
            cooling: value.get("cooling").filter(|cooling| cooling.is_object()).map(CoolingSettings::from_json).unwrap_or_default(),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("enabled".into(), json!(self.enabled));
        out.insert("showClock".into(), json!(self.show_clock));
        out.insert("showSeconds".into(), json!(self.show_seconds));
        out.insert("use24HourClock".into(), json!(self.use_24_hour_clock));
        if let Some(id) = &self.clock_time_zone_id {
            out.insert("clockTimeZoneID".into(), json!(id));
        }
        out.insert("worldTimeZoneIDs".into(), json!(self.world_time_zone_ids));
        out.insert("showClocksInToolbar".into(), json!(self.show_clocks_in_toolbar));
        out.insert("toolbarStats".into(), json!(self.toolbar_stats.iter().map(|stat| stat.raw()).collect::<Vec<_>>()));
        out.insert("showWeather".into(), json!(self.show_weather));
        out.insert("refreshSeconds".into(), json!(self.refresh_seconds));
        out.insert("cooling".into(), self.cooling.to_json());
        Value::Object(out)
    }

    /// How often the page samples: one, two or five seconds.
    pub fn interval(&self) -> i64 {
        if [1, 2, 5].contains(&self.refresh_seconds) {
            self.refresh_seconds
        } else {
            2
        }
    }
}

/// One clock: the main one or a pinned city's.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockFace {
    pub zone: Zone,
    pub city: String,
    pub title: String,
    pub twenty_four: bool,
    pub seconds: bool,
}

impl ClockFace {
    pub fn new(zone: Zone, local: bool, settings: &Settings) -> ClockFace {
        let city = zones::city(&zone.id);
        let title = if local { format!("Local time · {city}") } else { city.clone() };
        ClockFace { zone, city, title, twenty_four: settings.use_24_hour_clock, seconds: settings.show_seconds }
    }

    pub fn id(&self) -> &str {
        &self.zone.id
    }

    /// Hour and minute in the deck's own form, and never seconds: what the top bar writes.
    pub fn hour_minute(&self, unix: i64) -> String {
        self.zone.hour_minute(unix, self.twenty_four)
    }

    /// The time as the deck's card writes it, with seconds when the deck shows them.
    pub fn time(&self, unix: i64) -> String {
        if self.seconds {
            self.zone.hour_minute_second(unix, self.twenty_four)
        } else {
            self.zone.hour_minute(unix, self.twenty_four)
        }
    }

    /// The clocks the settings ask for, main first: the chosen zone or the Mac's own, then the
    /// pinned cities, none of them the main one twice. What the deck's card and the top bar's
    /// strip both show.
    pub fn faces(settings: &Settings) -> Vec<ClockFace> {
        let chosen = settings.clock_time_zone_id.as_deref().and_then(Zone::load);
        let local = chosen.is_none();
        let main = chosen.unwrap_or_else(Zone::local);
        let main_id = main.id.clone();
        let mut faces = vec![ClockFace::new(main, local, settings)];
        faces.extend(
            settings
                .world_time_zone_ids
                .iter()
                .take(Settings::MAXIMUM_WORLD_CLOCKS)
                .filter(|id| **id != main_id)
                .filter_map(|id| Zone::load(id))
                .map(|zone| ClockFace::new(zone, false, settings)),
        );
        faces
    }
}

// MARK: A reading of the Mac

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerReading {
    pub battery_percent: Option<i64>,
    pub on_battery: bool,
    pub charging: bool,
    pub available: bool,
}

impl Default for PowerReading {
    fn default() -> PowerReading {
        PowerReading { battery_percent: None, on_battery: false, charging: false, available: true }
    }
}

impl PowerReading {
    pub fn unavailable() -> PowerReading {
        PowerReading { available: false, ..Default::default() }
    }

    pub fn label(&self) -> &'static str {
        if !self.available {
            "Power unavailable"
        } else if self.battery_percent.is_none() {
            "AC power"
        } else if self.on_battery {
            "On battery"
        } else if self.charging {
            "Charging"
        } else {
            "Plugged in"
        }
    }

    /// Why Keep Awake may not hold the Mac right now, if it may not.
    pub fn prevents_awake(&self, settings: &AwakeSettings) -> Option<String> {
        if !self.available && (settings.only_on_power || settings.battery_floor > 0) {
            return Some("Power status is unavailable.".into());
        }
        if self.on_battery && settings.only_on_power {
            return Some("Connect power to keep this Mac awake.".into());
        }
        match self.battery_percent {
            Some(percent) if self.on_battery && settings.battery_floor > 0 && percent <= settings.battery_floor.min(100) => {
                Some(format!("Awake stopped at the battery limit ({percent}%)."))
            }
            _ => None,
        }
    }
}

/// How a reading stands: fine, worth a look, or a problem. The same colours on the deck and in
/// the top bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Unknown,
    Ok,
    Warn,
    Alert,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub memory_used: Option<f64>,
    pub memory_total: f64,
    pub memory_pressure: String,
    pub swap_used: Option<f64>,
    pub download_bytes: Option<f64>,
    pub upload_bytes: Option<f64>,
    pub disk_total: Option<f64>,
    /// Free counting what macOS could reclaim (caches, purgeable files): what Finder shows.
    pub disk_available: Option<f64>,
    /// Free right now, reclaimable space not counted: what swap and a new worktree can use.
    pub disk_free: Option<f64>,
    pub temperature: Option<f64>,
    pub temperature_sensor: Option<String>,
    pub thermals: Option<thermal::Readings>,
    pub thermal_state: String,
    pub power: PowerReading,
    pub fans: Option<Vec<Fan>>,
    pub chip: String,
    pub uptime: f64,
}

impl Default for Snapshot {
    fn default() -> Snapshot {
        Snapshot {
            cpu: None,
            gpu: None,
            memory_used: None,
            memory_total: 0.0,
            memory_pressure: "Unavailable".into(),
            swap_used: None,
            download_bytes: None,
            upload_bytes: None,
            disk_total: None,
            disk_available: None,
            disk_free: None,
            temperature: None,
            temperature_sensor: None,
            thermals: None,
            thermal_state: "Unavailable".into(),
            power: PowerReading::unavailable(),
            fans: None,
            chip: crate::say::said("This Mac"),
            uptime: 0.0,
        }
    }
}

impl Snapshot {
    pub fn memory_percent(&self) -> Option<f64> {
        self.memory_used.filter(|_| self.memory_total > 0.0).map(|used| used / self.memory_total * 100.0)
    }

    pub fn cooling_description(&self) -> &'static str {
        match self.thermal_state.as_str() {
            "Nominal" => "Cooling is keeping up",
            "Warm" => "Getting warm",
            "Serious" => "Performance is being limited",
            "Critical" => "Needs to cool down",
            _ => "Heat assessment unavailable",
        }
    }

    pub fn memory_comfort(&self) -> &'static str {
        match self.memory_pressure.as_str() {
            "Normal" => "Comfortable",
            "Elevated" => "Working harder",
            "Critical" => "Under strain",
            _ => "Unavailable",
        }
    }

    /// The reading as the top bar writes it, or nothing before there is one. The Bluetooth
    /// batteries are a figure per device, from their own monitor, not this snapshot.
    pub fn value(&self, stat: Stat) -> Option<String> {
        let percent = |value: Option<f64>| value.map(|value| format!("{}%", value.round() as i64));
        match stat {
            Stat::Bluetooth => None,
            Stat::Cpu => percent(self.cpu),
            Stat::Memory => percent(self.memory_percent()),
            Stat::Gpu => percent(self.gpu),
            Stat::Temperature => self.temperature.map(|value| format!("{}°", value.round() as i64)),
            Stat::Storage => self.disk_free.or(self.disk_available).map(|free| crate::headroom::bytes(free.clamp(0.0, 9e17) as u64)),
        }
    }

    /// Where a reading stands. Memory follows the system's own pressure, not the percentage (a
    /// Mac with its memory full of cache is fine); storage follows Settings → Headroom: red
    /// below the free space it keeps, amber below twice that (5 and 15 GB when it keeps none).
    pub fn level(&self, stat: Stat, headroom: &Limits) -> Level {
        let percent = |value: Option<f64>, warn: f64, alert: f64| match value {
            None => Level::Unknown,
            Some(value) if value >= alert => Level::Alert,
            Some(value) if value >= warn => Level::Warn,
            Some(_) => Level::Ok,
        };
        match stat {
            Stat::Bluetooth => Level::Unknown,
            Stat::Cpu => percent(self.cpu, 70.0, 90.0),
            Stat::Gpu => percent(self.gpu, 70.0, 90.0),
            Stat::Temperature => percent(self.temperature, 80.0, 95.0),
            Stat::Memory => match self.memory_pressure.as_str() {
                "Normal" => Level::Ok,
                "Elevated" => Level::Warn,
                "Critical" => Level::Alert,
                _ => Level::Unknown,
            },
            Stat::Storage => {
                let Some(free) = self.disk_free.or(self.disk_available) else { return Level::Unknown };
                let gigabyte = (1u64 << 30) as f64;
                let kept = headroom.minimum_free_disk_gb as f64 * gigabyte;
                let (floor, comfortable) =
                    if headroom.minimum_free_disk_gb > 0 { (kept, kept * 2.0) } else { (5.0 * gigabyte, 15.0 * gigabyte) };
                if free < floor {
                    Level::Alert
                } else if free < comfortable {
                    Level::Warn
                } else {
                    Level::Ok
                }
            }
        }
    }
}

/// What `networkQuality -c` measured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NetworkSpeed {
    pub download_mbps: f64,
    pub upload_mbps: f64,
    pub idle_latency_ms: Option<f64>,
    pub responsiveness: Option<f64>,
}

impl NetworkSpeed {
    pub fn decode(data: &[u8]) -> Result<NetworkSpeed, String> {
        let json: Value = serde_json::from_slice(data).map_err(|_| "The speed test returned an unreadable result.".to_string())?;
        if !json.is_object() {
            return Err("The speed test returned an unreadable result.".into());
        }
        let number = |key: &str| json.get(key).and_then(Value::as_f64).filter(|value| value.is_finite() && *value >= 0.0);
        match (number("dl_throughput"), number("ul_throughput")) {
            (Some(down), Some(up)) if down > 0.0 && up > 0.0 => Ok(NetworkSpeed {
                download_mbps: down / 1e6,
                upload_mbps: up / 1e6,
                idle_latency_ms: number("base_rtt").or(number("idle_latency")),
                responsiveness: number("responsiveness"),
            }),
            _ => Err("The speed test could not measure both download and upload. Check your connection and try again.".into()),
        }
    }
}

/// Bytes per second from the interfaces' counters. The state is discarded whenever monitoring
/// pauses, so a revisit never averages a long hidden interval into a live rate; a counter that
/// went backwards or an interface that was replaced gives no figure rather than a spike.
#[derive(Debug, Clone, Default)]
pub struct NetworkRateCounter {
    previous: HashMap<String, (u64, u64)>,
    time: Option<f64>,
}

impl NetworkRateCounter {
    /// Download and upload since the last sample; `current` is received and sent per interface.
    pub fn sample(&mut self, current: &HashMap<String, (u64, u64)>, now: f64) -> (Option<f64>, Option<f64>) {
        let previous = std::mem::replace(&mut self.previous, current.clone());
        let Some(time) = self.time.replace(now).filter(|time| now > *time) else { return (None, None) };
        let (mut down, mut up, mut matched) = (0u64, 0u64, false);
        for (name, (received, sent)) in current {
            if let Some((old_received, old_sent)) = previous.get(name).filter(|old| *received >= old.0 && *sent >= old.1) {
                down += received - old_received;
                up += sent - old_sent;
                matched = true;
            }
        }
        if matched {
            (Some(down as f64 / (now - time)), Some(up as f64 / (now - time)))
        } else {
            (None, None)
        }
    }
}

// MARK: Fans

/// How long the helper holds a fan without hearing from the app.
pub const FAN_LEASE_SECONDS: f64 = 30.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Fan {
    pub id: i64,
    pub name: String,
    pub rpm: Option<f64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub target: Option<f64>,
    pub manual: Option<bool>,
}

impl Fan {
    pub fn percentage(&self) -> Option<f64> {
        match (self.rpm, self.maximum) {
            (Some(rpm), Some(maximum)) if maximum > 0.0 => Some((rpm / maximum * 100.0).clamp(0.0, 100.0)),
            _ => None,
        }
    }

    /// The speeds this fan may be set to: its own limits as read from the hardware, never under
    /// a thousand turns, and nothing at all when the limits make no sense.
    pub fn control_range(&self) -> Option<(f64, f64)> {
        let (minimum, maximum) = (self.minimum?, self.maximum?);
        (minimum.is_finite() && maximum.is_finite() && minimum >= 0.0 && maximum > minimum.max(1000.0) && maximum < 30_000.0)
            .then(|| (minimum.max(1000.0), maximum))
    }

    pub fn validate(&self, rpm: i64) -> Result<(), String> {
        match self.control_range() {
            Some((low, high)) if (0..10).contains(&self.id) && (low..=high).contains(&(rpm as f64)) => Ok(()),
            _ => Err("The requested speed is outside this fan’s supported range.".into()),
        }
    }
}

/// The helper's lease: no manual speed outlives the app by more than `FAN_LEASE_SECONDS`, and
/// only fans this connection changed are the app's to give back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FanLease {
    pub fans: std::collections::BTreeSet<i64>,
    pub deadline: Option<f64>,
}

impl FanLease {
    pub fn claim(&mut self, id: i64, now: f64) {
        self.fans.insert(id);
        self.renew(now);
    }

    pub fn renew(&mut self, now: f64) {
        self.deadline = (!self.fans.is_empty()).then_some(now + FAN_LEASE_SECONDS);
    }

    pub fn release(&mut self, id: i64) {
        self.fans.remove(&id);
        if self.fans.is_empty() {
            self.deadline = None;
        }
    }

    pub fn expired(&self, now: f64) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

/// What thermal pressure may leave in the app's hands. Under pressure macOS's own cooling wins
/// over a manual speed, except a speed at or near the fan's maximum, which is more cooling than
/// macOS would ask for: handing that back is what let a Mac sit at 100 °C with its fans short
/// of full.
pub mod pressure_policy {
    /// The share of a fan's maximum at or above which a held speed counts as full cooling.
    pub const FULL_COOLING_SHARE: f64 = 0.85;

    pub fn is_full_cooling(rpm: i64, maximum: Option<f64>) -> bool {
        maximum.is_some_and(|maximum| maximum > 0.0 && rpm as f64 >= maximum * FULL_COOLING_SHARE)
    }
}

/// A change the curve calls for: a fan to a speed, or back to macOS (`None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanChange {
    pub fan: i64,
    pub rpm: Option<i64>,
}

/// The fan curve, as a value: what to do with the fans given a reading.
///
/// Under the start temperature nothing is held: macOS cools as it does. At the start the app
/// takes the fans and runs them along a straight line to full speed at the full temperature,
/// never slower than macOS had them when it took them, so taking over can only add cooling.
/// Thermal pressure means full speed at once. It lets go once the hottest sensor is
/// `RELEASE_MARGIN` under the start, so a reading hovering at the start does not hand the fans
/// back and forth. A speed goes up as soon as it is called for; it comes down only by a clear
/// step and not more often than `LOWER_INTERVAL`, so the fans do not hunt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoolingCurve {
    pub engaged: bool,
    /// The speed each held fan was last set to.
    pub targets: BTreeMap<i64, i64>,
    /// The speed each fan was turning at when it was taken: the floor while held.
    pub baselines: BTreeMap<i64, i64>,
    last_change: BTreeMap<i64, f64>,
}

impl CoolingCurve {
    pub const RELEASE_MARGIN: f64 = 6.0;
    pub const RAISE_STEP: i64 = 100;
    pub const LOWER_STEP: i64 = 300;
    pub const LOWER_INTERVAL: f64 = 20.0;

    /// The changes this reading calls for, recorded as made; the caller undoes the record of a
    /// change the helper did not take (`undo`).
    pub fn step(&mut self, hottest: Option<f64>, pressure: bool, fans: &[Fan], settings: &CoolingSettings, now: f64) -> Vec<FanChange> {
        if !settings.enabled || !(pressure || hottest.is_some()) {
            return self.release_all();
        }
        let start = settings.start_celsius as f64;
        let full = settings.full_celsius.max(settings.start_celsius + 1) as f64;
        let celsius = hottest.unwrap_or(full);
        if self.engaged && !pressure && celsius <= start - Self::RELEASE_MARGIN {
            return self.release_all();
        }
        if !self.engaged {
            if !(pressure || celsius >= start) {
                return Vec::new();
            }
            self.engaged = true;
            self.baselines.clear();
            for fan in fans {
                self.baselines.entry(fan.id).or_insert(fan.rpm.unwrap_or(0.0) as i64);
            }
        }
        let share = if pressure { 1.0 } else { ((celsius - start) / (full - start)).clamp(0.0, 1.0) };
        let mut changes = Vec::new();
        for fan in fans {
            let Some((low, high)) = fan.control_range() else { continue };
            let curve = low + (high - low) * share;
            let floor = self.baselines.get(&fan.id).copied().unwrap_or(0) as f64;
            let want = ((curve.max(floor) / 100.0).round() * 100.0).clamp(low, high) as i64;
            // At full share, exactly the maximum: rounding must not leave it short.
            let rpm = if share >= 1.0 { high as i64 } else { want };
            let current = self.targets.get(&fan.id).copied();
            let raise = current.is_none_or(|current| rpm >= current + Self::RAISE_STEP);
            let lower = current.is_some_and(|current| {
                rpm <= current - Self::LOWER_STEP
                    && now - self.last_change.get(&fan.id).copied().unwrap_or(f64::NEG_INFINITY) >= Self::LOWER_INTERVAL
            });
            if raise || lower {
                self.targets.insert(fan.id, rpm);
                self.last_change.insert(fan.id, now);
                changes.push(FanChange { fan: fan.id, rpm: Some(rpm) });
            }
        }
        changes
    }

    /// Every held fan back to macOS.
    pub fn release_all(&mut self) -> Vec<FanChange> {
        let changes = self.targets.keys().map(|fan| FanChange { fan: *fan, rpm: None }).collect();
        *self = CoolingCurve::default();
        changes
    }

    /// A change the helper did not take: forget it, so the next reading asks again.
    pub fn undo(&mut self, change: FanChange) {
        if change.rpm.is_none() {
            return;
        }
        self.targets.remove(&change.fan);
        self.last_change.remove(&change.fan);
        if self.targets.is_empty() {
            self.engaged = false;
            self.baselines.clear();
        }
    }
}

// MARK: In the state file

impl crate::engine::Engine {
    fn setting(&self, key: &str) -> Option<&Value> {
        self.state.extra.get("settings").and_then(|settings| settings.get(key)).filter(|written| written.is_object())
    }

    fn write_setting(&mut self, key: &str, value: Value) {
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            // Keys this build does not know stay as they were written.
            match (settings.get_mut(key).and_then(Value::as_object_mut), value) {
                (Some(stored), Value::Object(fresh)) => {
                    if !fresh.contains_key("clockTimeZoneID") {
                        stored.remove("clockTimeZoneID");
                    }
                    stored.extend(fresh);
                }
                (_, value) => {
                    settings.insert(key.to_string(), value);
                }
            }
        }
        self.save_quietly();
    }

    pub fn pulse_deck_settings(&self) -> Settings {
        self.setting("pulseDeck").map(Settings::from_json).unwrap_or_default()
    }

    /// Changes the deck's settings; nothing is written when nothing changed.
    pub fn update_pulse_deck_settings(&mut self, change: impl FnOnce(&mut Settings)) -> bool {
        let before = self.pulse_deck_settings();
        let mut after = before.clone();
        change(&mut after);
        after.cooling.normalize();
        if after == before {
            return false;
        }
        self.write_setting("pulseDeck", after.to_json());
        true
    }

    /// Keep Awake's settings. A state file with no block at all is a fresh one's.
    pub fn awake_settings(&self) -> AwakeSettings {
        self.setting("awake").map(AwakeSettings::from_json).unwrap_or_default()
    }

    pub fn update_awake_settings(&mut self, change: impl FnOnce(&mut AwakeSettings)) -> bool {
        let before = self.awake_settings();
        let mut after = before.clone();
        change(&mut after);
        after.battery_floor = after.battery_floor.clamp(0, 100);
        after.duration_minutes = after.duration_minutes.clamp(0, 10_080);
        if after == before {
            return false;
        }
        self.write_setting("awake", after.to_json());
        true
    }

    /// Keep Awake became a launch default after the old one had been written into every state
    /// file in use, so the new one reaches nobody unless it is handed over: once per state
    /// file, recorded in the file itself, so someone who then turns it off is not overruled at
    /// the next launch. True when this launch is the one that wrote it. A file with no block,
    /// or one that could not be read and loaded fresh, already holds the default and is never
    /// written from here.
    pub fn hand_over_awake_default(&mut self) -> bool {
        if self.awake_settings().launch_default_applied {
            return false;
        }
        self.update_awake_settings(|awake| {
            awake.activate_on_launch = true;
            awake.launch_default_applied = true;
        })
    }
}

#[cfg(test)]
mod tests;
