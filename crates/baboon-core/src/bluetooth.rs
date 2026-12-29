//! The batteries of the Bluetooth devices connected to this Mac, for the Pulse Deck's card and
//! the top bar's readout.
//!
//! Two places tell: macOS itself, for what it keeps a level of (AirPods and their case, Apple's
//! keyboards, mice and trackpads, game controllers: `system_profiler SPBluetoothDataType`), and
//! the device, for a Bluetooth LE keyboard or mouse of anyone's that carries the standard
//! Battery Service (0x180F): macOS keeps no level for those, so it is asked. `merge` makes one
//! list of the two, one row per device.

use crate::pulse::Level;
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mouse,
    Keyboard,
    Trackpad,
    Headphones,
    Gamepad,
    Speaker,
    Pencil,
    Other,
}

/// One battery of a device: the device's own (`label` none), or a bud or case of a pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub label: Option<String>,
    pub percent: i64,
}

impl Part {
    pub fn new(label: Option<&str>, percent: i64) -> Part {
        Part { label: label.map(str::to_string), percent }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Battery {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Empty for a device connected but reporting no battery.
    pub parts: Vec<Part>,
    /// Read from the device itself (Battery Service) rather than reported by macOS.
    pub live: bool,
}

impl Battery {
    /// The one figure for the device: its own battery, else the lower bud (the case says when
    /// the buds can be charged, not how long they last), else the case.
    pub fn percent(&self) -> Option<i64> {
        if let Some(main) = self.parts.iter().find(|part| part.label.is_none()) {
            return Some(main.percent);
        }
        let buds = self.parts.iter().filter(|part| part.label.as_deref() != Some("Case")).map(|part| part.percent).min();
        buds.or(self.parts.first().map(|part| part.percent))
    }

    pub fn level(&self) -> Level {
        level(self.percent())
    }

    /// The SF Symbol for what the device is.
    pub fn symbol(&self) -> &'static str {
        let lower = self.name.to_lowercase();
        match self.kind {
            Kind::Headphones if lower.contains("airpods max") => "airpodsmax",
            Kind::Headphones if lower.contains("airpods pro") => "airpodspro",
            Kind::Headphones if lower.contains("airpods") => "airpods",
            Kind::Headphones if lower.contains("beats") => "beats.headphones",
            Kind::Headphones => "headphones",
            Kind::Mouse if lower.contains("magic mouse") => "magicmouse.fill",
            Kind::Mouse => "computermouse.fill",
            Kind::Keyboard => "keyboard.fill",
            Kind::Trackpad => "rectangle.and.hand.point.up.left.fill",
            Kind::Gamepad => "gamecontroller.fill",
            Kind::Speaker => "hifispeaker.fill",
            Kind::Pencil => "applepencil",
            Kind::Other => "dot.radiowaves.left.and.right",
        }
    }

    /// The parts as a line: "L 90% · R 85% · Case 48%"; nothing for a single battery.
    pub fn parts_line(&self) -> Option<String> {
        if self.parts.len() <= 1 && self.parts.first().is_none_or(|part| part.label.is_none()) {
            return None;
        }
        let part = |part: &Part| match part.label.as_deref() {
            Some("Left") => format!("L {}%", part.percent),
            Some("Right") => format!("R {}%", part.percent),
            Some(label) if !label.is_empty() => format!("{label} {}%", part.percent),
            _ => format!("{}%", part.percent),
        };
        Some(self.parts.iter().map(part).collect::<Vec<_>>().join(" · "))
    }
}

impl Battery {
    /// What the row says on hover: the figure, where it came from, and whether to charge.
    pub fn help(&self) -> String {
        let Some(percent) = self.percent() else { return format!("{} is connected but reports no battery level.", self.name) };
        let source = if self.live { "read from the device" } else { "as macOS reports it" };
        let word = match self.level() {
            Level::Alert => " — charge it soon",
            Level::Warn => " — getting low",
            _ => "",
        };
        format!("{}: {}, {source}{word}", self.name, self.parts_line().unwrap_or_else(|| format!("{percent}%")))
    }
}

/// Red at a tenth or less, amber at a fifth or less: where macOS starts warning about a
/// keyboard or mouse running down.
pub fn level(percent: Option<i64>) -> Level {
    match percent {
        None => Level::Unknown,
        Some(percent) if percent <= 10 => Level::Alert,
        Some(percent) if percent <= 20 => Level::Warn,
        Some(_) => Level::Ok,
    }
}

/// What a device is, from the class macOS reports, else from its name.
pub fn kind(minor_type: Option<&str>, name: &str) -> Kind {
    match minor_type.map(str::to_lowercase).as_deref() {
        Some("mouse") => return Kind::Mouse,
        Some("keyboard") => return Kind::Keyboard,
        Some("trackpad") => return Kind::Trackpad,
        Some("headphones" | "headset" | "earbuds" | "handsfree") => return Kind::Headphones,
        Some("gamepad" | "joystick" | "game controller") => return Kind::Gamepad,
        Some("speaker" | "loudspeaker" | "portable audio") => return Kind::Speaker,
        _ => {}
    }
    let lower = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if has(&["airpods", "headphone", "buds", "beats"]) {
        Kind::Headphones
    } else if has(&["trackpad"]) {
        Kind::Trackpad
    } else if has(&["mouse", "mx master", "mx anywhere"]) {
        Kind::Mouse
    } else if has(&["keyboard", "keys"]) {
        Kind::Keyboard
    } else if has(&["controller", "dualsense", "gamepad"]) {
        Kind::Gamepad
    } else if has(&["pencil"]) {
        Kind::Pencil
    } else if has(&["speaker"]) {
        Kind::Speaker
    } else {
        Kind::Other
    }
}

/// One device of macOS's list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub address: Option<String>,
    pub minor_type: Option<String>,
    pub parts: Vec<Part>,
}

/// What `system_profiler SPBluetoothDataType -json` says of the devices connected now.
///
/// It also lists devices *not* connected, some with the level they had when last seen; those
/// are left out: a figure from last week is not a battery reading.
pub fn connected(data: &[u8]) -> Vec<Entry> {
    let Ok(root) = serde_json::from_slice::<Value>(data) else { return Vec::new() };
    let mut out = Vec::new();
    for controller in root.get("SPBluetoothDataType").and_then(Value::as_array).into_iter().flatten() {
        for device in controller.get("device_connected").and_then(Value::as_array).into_iter().flatten() {
            for (name, props) in device.as_object().into_iter().flatten().filter(|(_, props)| props.is_object()) {
                let text = |key: &str| props.get(key).and_then(Value::as_str).map(str::to_string);
                out.push(Entry {
                    name: name.clone(),
                    address: text("device_address"),
                    minor_type: text("device_minorType"),
                    parts: parts(props),
                });
            }
        }
    }
    out
}

/// `device_batteryLevelMain` / `Left` / `Right` / `Case` (and a bare `device_batteryLevel`),
/// each "48%", in that order.
pub fn parts(props: &Value) -> Vec<Part> {
    let order = [
        ("device_batteryLevel", None),
        ("device_batteryLevelMain", None),
        ("device_batteryLevelLeft", Some("Left")),
        ("device_batteryLevelRight", Some("Right")),
        ("device_batteryLevelCase", Some("Case")),
    ];
    let mut out: Vec<Part> = Vec::new();
    for (key, label) in order {
        let Some(percent) = props.get(key).and_then(percent) else { continue };
        if label.is_none() && out.iter().any(|part| part.label.is_none()) {
            continue;
        }
        out.push(Part::new(label, percent));
    }
    out
}

/// "48%", " 7%" or a bare number; out of range is no reading.
pub fn percent(value: &Value) -> Option<i64> {
    let number = match value {
        Value::Number(number) => number.as_i64().or(number.as_f64().map(|value| value as i64)),
        Value::String(text) => text.trim().replace('%', "").parse().ok(),
        _ => None,
    };
    number.filter(|value| (0..=100).contains(value))
}

/// A level read from a device's Battery Service: its advertised name and the byte it sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveReading {
    pub name: String,
    pub percent: i64,
}

fn key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// One row per connected device. A device's own reading, when there is one, wins over what
/// macOS reported for its main battery; one only the device reported is still listed. Those
/// with a battery come first, then the rest, each by name, so rows do not trade places as the
/// levels move.
pub fn merge(profile: &[Entry], live: &[LiveReading]) -> Vec<Battery> {
    let mut remaining: Vec<&LiveReading> = live.iter().collect();
    let mut out: Vec<Battery> = Vec::new();
    for entry in profile {
        let mut parts = entry.parts.clone();
        let mut is_live = false;
        if let Some(index) = remaining.iter().position(|reading| key(&reading.name) == key(&entry.name)) {
            let reading = remaining.remove(index);
            parts.retain(|part| part.label.is_some());
            parts.insert(0, Part::new(None, reading.percent));
            is_live = true;
        }
        let id = entry
            .address
            .as_ref()
            .map(|address| format!("bt:{}", address.to_lowercase()))
            .unwrap_or_else(|| format!("name:{}", key(&entry.name)));
        out.push(Battery { id, name: entry.name.clone(), kind: kind(entry.minor_type.as_deref(), &entry.name), parts, live: is_live });
    }
    for reading in remaining {
        if !out.iter().any(|battery| key(&battery.name) == key(&reading.name)) {
            out.push(Battery {
                id: format!("le:{}", key(&reading.name)),
                name: reading.name.clone(),
                kind: kind(None, &reading.name),
                parts: vec![Part::new(None, reading.percent)],
                live: true,
            });
        }
    }
    out.sort_by(|a, b| b.percent().is_some().cmp(&a.percent().is_some()).then_with(|| crate::files::natural_compare(&a.name, &b.name)));
    out
}

/// BlueZ's connected devices, read now. None where the computer has no Bluetooth or no BlueZ;
/// nothing when the read failed.
#[cfg(target_os = "linux")]
pub fn system_profile() -> Option<Vec<Entry>> {
    let adapters = std::fs::read_dir("/sys/class/bluetooth").map(|all| all.count()).unwrap_or(0);
    if adapters == 0 || crate::shell::find_tool("bluetoothctl").is_none() {
        return Some(Vec::new());
    }
    let ask = |arguments: &[&str]| crate::shell::run("bluetoothctl", arguments, None, Duration::from_secs(10)).ok();
    let known = ask(&["devices"]).filter(|listed| listed.ok())?;
    // Every known device is asked: listing the connected ones needs a newer BlueZ than Ubuntu
    // 22.04 has.
    let devices = known.stdout.lines().filter_map(|line| line.trim().strip_prefix("Device ")?.split_once(' '));
    Some(devices.filter_map(|(address, name)| bluez_entry(address, name, &ask(&["info", address])?.stdout)).collect())
}

/// One device as `bluetoothctl info` tells it: "Icon: input-mouse", "Battery Percentage: 0x50 (80)".
/// Nothing for one that is not connected.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn bluez_entry(address: &str, name: &str, info: &str) -> Option<Entry> {
    let value =
        |key: &str| info.lines().find_map(|line| line.trim().strip_prefix(key)?.strip_prefix(':').map(|value| value.trim().to_string()));
    if value("Connected").as_deref() != Some("yes") {
        return None;
    }
    let percent = value("Battery Percentage").and_then(|text| text.split(['(', ')']).nth(1)?.parse().ok());
    let kind = value("Icon").map(|icon| {
        match icon.as_str() {
            "input-mouse" => "Mouse",
            "input-keyboard" => "Keyboard",
            "input-gaming" => "Gamepad",
            "audio-headset" | "audio-headphones" => "Headphones",
            "audio-card" => "Speaker",
            _ => "Other",
        }
        .to_string()
    });
    Some(Entry {
        name: name.to_string(),
        address: Some(address.to_string()),
        minor_type: kind,
        parts: percent.map(|percent| Part::new(None, percent)).into_iter().collect(),
    })
}

/// macOS's list, read now: one bounded subprocess, a few hundred milliseconds. Nothing when
/// the read failed.
#[cfg(target_os = "macos")]
pub fn system_profile() -> Option<Vec<Entry>> {
    let result = crate::shell::run("/usr/sbin/system_profiler", &["SPBluetoothDataType", "-json"], None, Duration::from_secs(20)).ok()?;
    (result.ok() && !result.stdout.trim().is_empty()).then(|| connected(result.stdout.as_bytes()))
}

/// Whether the app may ask devices themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// macOS has not asked yet; only what macOS reports is shown.
    NotAsked,
    Allowed,
    Denied,
    /// Bluetooth is switched off.
    Off,
    Unavailable,
}

/// What the card and the bar show, and when the next read is due.
///
/// Read only while a consumer is on screen: macOS's list once a minute, and each device's own
/// reading as it arrives. Hidden, the minute's read stops; what was read is kept across a pause
/// so the top bar does not lose and regain its chips at every activation, and the next pass
/// drops a device that went away meanwhile. A read that fails keeps the last good list and
/// says so. The worker that owns the subprocess asks `due`, reads off the main thread, and
/// hands the answer to `take` with the ticket `begin` gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    pub devices: Vec<Battery>,
    pub access: Access,
    pub has_read: bool,
    pub error: Option<String>,
    consumers: HashSet<String>,
    profile: Vec<Entry>,
    live: Vec<LiveReading>,
    last_read: Option<f64>,
    generation: u64,
    stopped: bool,
}

impl Default for Monitor {
    fn default() -> Monitor {
        Monitor {
            devices: Vec::new(),
            access: Access::NotAsked,
            has_read: false,
            error: None,
            consumers: HashSet::new(),
            profile: Vec::new(),
            live: Vec::new(),
            last_read: None,
            generation: 0,
            stopped: false,
        }
    }
}

impl Monitor {
    /// Every minute: AirPods and Apple's own devices report about as often, and a keyboard's
    /// level moves a percent in hours.
    pub const INTERVAL: f64 = 60.0;

    pub fn is_active(&self) -> bool {
        !self.consumers.is_empty()
    }

    /// The devices the top bar shows: those with a figure.
    pub fn reporting(&self) -> Vec<&Battery> {
        self.devices.iter().filter(|device| device.percent().is_some()).collect()
    }

    /// The lowest standing among them, for the bar's "+N" and the More menu.
    pub fn worst_level(&self) -> Level {
        self.reporting().iter().map(|device| device.level()).max().unwrap_or(Level::Unknown)
    }

    /// A surface came on screen or left it. True when reading should start now.
    pub fn set_visible(&mut self, visible: bool, consumer: &str) -> bool {
        if self.stopped {
            return false;
        }
        let was = self.is_active();
        if visible {
            self.consumers.insert(consumer.to_string());
        } else {
            self.consumers.remove(consumer);
        }
        if was && !self.is_active() {
            // A read under way is not published once hidden. The devices' own readings stay,
            // as the list does, so the bar keeps its chips; the next pass drops one gone.
            self.generation += 1;
        }
        !was && self.is_active()
    }

    /// Read now rather than at the minute.
    pub fn refresh(&mut self) {
        self.last_read = None;
    }

    /// Whether macOS's list should be read now.
    pub fn due(&self, now: f64) -> bool {
        self.is_active() && !self.stopped && self.last_read.is_none_or(|last| now - last >= Self::INTERVAL)
    }

    /// A read is starting: the ticket its answer must carry.
    pub fn begin(&mut self, now: f64) -> u64 {
        self.last_read = Some(now);
        self.generation
    }

    /// macOS's list, or nothing when the read failed.
    pub fn take(&mut self, ticket: u64, profile: Option<Vec<Entry>>) {
        if ticket != self.generation || self.stopped || !self.is_active() {
            return;
        }
        match profile {
            Some(profile) => {
                self.profile = profile;
                self.error = None;
                self.has_read = true;
                self.publish();
            }
            None => self.error = Some("Couldn’t read the Bluetooth devices just now.".into()),
        }
    }

    /// The devices' own readings, whenever one arrives or leaves.
    pub fn take_live(&mut self, live: Vec<LiveReading>) {
        if self.stopped || !self.is_active() {
            return;
        }
        self.live = live;
        self.publish();
    }

    pub fn set_access(&mut self, access: Access) {
        self.access = access;
    }

    fn publish(&mut self) {
        let devices = merge(&self.profile, &self.live);
        if devices != self.devices {
            self.devices = devices;
        }
    }

    pub fn shutdown(&mut self) {
        self.stopped = true;
        self.consumers.clear();
        self.generation += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape `system_profiler SPBluetoothDataType -json` writes, with made-up devices.
    const PROFILE: &str = r#"{"SPBluetoothDataType":[{
      "controller_properties":{"controller_state":"attrib_on"},
      "device_connected":[
        {"Test Mouse":{"device_address":"AA:BB:CC:00:00:01","device_minorType":"Mouse","device_services":"0x400020 < HID BLE >"}},
        {"Test Pods Pro":{"device_address":"AA:BB:CC:00:00:02","device_minorType":"Headphones",
                          "device_batteryLevelLeft":"80%","device_batteryLevelRight":"64%","device_batteryLevelCase":"12%"}},
        {"Pad":{"device_address":"AA:BB:CC:00:00:03","device_minorType":"Gamepad","device_batteryLevelMain":"9%"}}
      ],
      "device_not_connected":[
        {"Old Pods":{"device_address":"AA:BB:CC:00:00:04","device_batteryLevelLeft":"100%","device_minorType":"Headphones"}}
      ]
    }]}"#;

    fn names(devices: &[Battery]) -> Vec<&str> {
        devices.iter().map(|device| device.name.as_str()).collect()
    }

    fn battery(name: &str, kind: Kind, parts: Vec<Part>) -> Battery {
        Battery { id: name.into(), name: name.into(), kind, parts, live: false }
    }

    #[test]
    fn a_linux_device_is_read_from_bluetoothctl() {
        let info = "Device AA:BB:CC:00:00:01 (public)\n\tName: Test Mouse\n\tIcon: input-mouse\n\tConnected: yes\n\tBattery Percentage: 0x50 (80)\n";
        let entry = bluez_entry("AA:BB:CC:00:00:01", "Test Mouse", info).unwrap();
        assert_eq!((entry.minor_type.as_deref(), entry.parts), (Some("Mouse"), vec![Part::new(None, 80)]));
        assert!(bluez_entry("x", "Pad", "Icon: input-gaming\nConnected: yes").unwrap().parts.is_empty(), "no level is no reading");
        assert_eq!(bluez_entry("x", "Pad", "Icon: input-gaming\nConnected: no"), None, "known, and not here");
    }

    #[test]
    fn a_rows_help_says_where_its_figure_came_from() {
        let device = |percent: Option<i64>, live: bool| Battery {
            id: "le:x".into(),
            name: "Test Mouse".into(),
            kind: Kind::Mouse,
            parts: percent.map(|percent| vec![Part::new(None, percent)]).unwrap_or_default(),
            live,
        };
        assert_eq!(device(Some(64), true).help(), "Test Mouse: 64%, read from the device");
        assert_eq!(device(Some(9), false).help(), "Test Mouse: 9%, as macOS reports it — charge it soon");
        assert_eq!(device(None, false).help(), "Test Mouse is connected but reports no battery level.");
    }

    #[test]
    fn only_connected_devices_are_read_with_their_parts_in_order() {
        let entries = connected(PROFILE.as_bytes());
        let mut found: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        found.sort();
        assert_eq!(found, ["Pad", "Test Mouse", "Test Pods Pro"], "a level from a device not connected is last week's");
        let of = |name: &str| entries.iter().find(|entry| entry.name == name).unwrap().parts.clone();
        assert_eq!(of("Test Pods Pro"), [Part::new(Some("Left"), 80), Part::new(Some("Right"), 64), Part::new(Some("Case"), 12)]);
        assert_eq!(of("Pad"), [Part::new(None, 9)]);
        assert_eq!(of("Test Mouse"), [], "connected, no battery reported");
        assert_eq!((connected(b"not json"), connected(b"{}")), (vec![], vec![]));
        assert_eq!(percent(&serde_json::json!("140%")), None, "out of range is no reading");
        assert_eq!(
            (percent(&serde_json::json!(" 7%")), percent(&serde_json::json!(55)), percent(&serde_json::json!(true))),
            (Some(7), Some(55), None)
        );
        assert_eq!(
            parts(&serde_json::json!({"device_batteryLevel": "30%", "device_batteryLevelMain": "31%"})),
            [Part::new(None, 30)],
            "one main battery, not two"
        );
    }

    #[test]
    fn a_devices_own_reading_joins_its_row_and_one_macos_does_not_list_still_shows() {
        let profile = connected(PROFILE.as_bytes());
        let live = [LiveReading { name: "test mouse".into(), percent: 10 }, LiveReading { name: "Board 75".into(), percent: 60 }];
        let merged = merge(&profile, &live);
        assert_eq!(
            names(&merged),
            ["Board 75", "Pad", "Test Mouse", "Test Pods Pro"],
            "by name, so rows do not trade places as levels move"
        );
        let mouse = merged.iter().find(|device| device.name == "Test Mouse").unwrap();
        assert_eq!((mouse.percent(), mouse.live, mouse.kind, mouse.id.as_str()), (Some(10), true, Kind::Mouse, "bt:aa:bb:cc:00:00:01"));
        let board = merged.iter().find(|device| device.name == "Board 75").unwrap();
        assert_eq!((board.kind, board.live, board.id.as_str()), (Kind::Other, true, "le:board 75"));

        let unread = merge(&profile, &[]);
        assert_eq!(
            unread.last().map(|device| (device.name.as_str(), device.percent())),
            Some(("Test Mouse", None)),
            "a device with no figure goes after those with one"
        );
    }

    #[test]
    fn the_headline_is_the_lower_bud_and_each_level_stands() {
        let pods = battery(
            "Test Pods Pro",
            Kind::Headphones,
            vec![Part::new(Some("Left"), 80), Part::new(Some("Right"), 64), Part::new(Some("Case"), 12)],
        );
        assert_eq!(pods.percent(), Some(64), "the case says when the buds can charge, not how long they last");
        assert_eq!(
            (pods.level(), pods.parts_line().as_deref(), pods.symbol()),
            (Level::Ok, Some("L 80% · R 64% · Case 12%"), "headphones")
        );
        assert_eq!(battery("Someone’s AirPods Pro", Kind::Headphones, vec![]).symbol(), "airpodspro");
        assert_eq!(battery("AirPods Max", Kind::Headphones, vec![]).symbol(), "airpodsmax");
        assert_eq!(battery("Pods", Kind::Headphones, vec![Part::new(Some("Case"), 40)]).percent(), Some(40));
        assert_eq!(battery("Pods", Kind::Headphones, vec![Part::new(Some("Case"), 40)]).parts_line().as_deref(), Some("Case 40%"));
        assert_eq!(battery("Keys", Kind::Keyboard, vec![Part::new(None, 50)]).parts_line(), None);
        assert_eq!(battery("Keys", Kind::Keyboard, vec![]).parts_line(), None);
        assert_eq!(
            [level(None), level(Some(10)), level(Some(11)), level(Some(20)), level(Some(21))],
            [Level::Unknown, Level::Alert, Level::Warn, Level::Warn, Level::Ok]
        );
        assert_eq!(
            (
                kind(None, "MX Master 4"),
                kind(Some("Keyboard"), "Anything"),
                kind(None, "Magic Trackpad"),
                kind(None, "DualSense"),
                kind(Some("Headset"), "x")
            ),
            (Kind::Mouse, Kind::Keyboard, Kind::Trackpad, Kind::Gamepad, Kind::Headphones)
        );
        assert_eq!(
            (battery("Magic Mouse", Kind::Mouse, vec![]).symbol(), battery("x", Kind::Other, vec![]).symbol()),
            ("magicmouse.fill", "dot.radiowaves.left.and.right")
        );
    }

    #[test]
    fn it_reads_only_while_on_screen_and_keeps_the_last_list_when_a_read_fails() {
        let profile = connected(PROFILE.as_bytes());
        let mut monitor = Monitor::default();
        assert!(!monitor.due(0.0), "nothing is read before anything is on screen");
        assert!(monitor.set_visible(true, "deck"));
        assert!(!monitor.set_visible(true, "bar"), "a second surface starts nothing new");
        assert!(monitor.due(0.0));
        let ticket = monitor.begin(0.0);
        assert!(!monitor.due(30.0), "once a minute");
        monitor.take(ticket, Some(profile.clone()));
        assert!(monitor.has_read);
        assert_eq!(monitor.devices.len(), 3);
        assert_eq!(monitor.reporting().iter().map(|device| device.name.as_str()).collect::<Vec<_>>(), ["Pad", "Test Pods Pro"]);
        assert_eq!(monitor.worst_level(), Level::Alert, "the pad is at 9%");
        assert_eq!(monitor.access, Access::NotAsked);
        // A device's own reading lands between the minutes.
        monitor.take_live(vec![LiveReading { name: "Test Mouse".into(), percent: 55 }]);
        assert_eq!(monitor.reporting().len(), 3);

        // A failed read keeps the last good list and says so; asked for by hand, it is due at once.
        assert!(monitor.due(60.0));
        monitor.refresh();
        assert!(monitor.due(1.0));
        let ticket = monitor.begin(61.0);
        monitor.take(ticket, None);
        assert_eq!((monitor.devices.len(), monitor.error.as_deref()), (3, Some("Couldn’t read the Bluetooth devices just now.")));

        // Hidden: nothing more is read, a read under way is not published, the list is kept.
        let under_way = monitor.begin(130.0);
        monitor.set_visible(false, "deck");
        assert!(monitor.is_active(), "the bar still shows it");
        monitor.set_visible(false, "bar");
        monitor.refresh();
        assert!(!monitor.due(500.0), "hidden, nothing more is read");
        monitor.take(under_way, Some(vec![]));
        assert_eq!(monitor.devices.len(), 3, "kept for the next showing, so the bar does not lose its chips");
        assert_eq!(monitor.reporting().len(), 3, "the mouse's own reading is kept too");

        // Shown again: read again, the error cleared, a device that went away dropped.
        assert!(monitor.set_visible(true, "deck"));
        assert!(monitor.due(500.0));
        let ticket = monitor.begin(500.0);
        monitor.take(ticket, Some(profile[1..].to_vec()));
        // The central asked again finds the mouse gone too.
        monitor.take_live(vec![]);
        assert_eq!((monitor.error.clone(), monitor.devices.len()), (None, 2));
        monitor.shutdown();
        assert!(!monitor.set_visible(true, "deck") && !monitor.due(9_999.0));
    }
}
