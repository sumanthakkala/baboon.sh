//! The sky beside each clock: where a zone is (from the zone database, no geocoder), what
//! Open-Meteo says of it, what a weather code and the sun make of the day, and the readings
//! the page keeps per pinned zone.
//!
//! Weather is the one thing on the Pulse Deck that leaves the Mac: a latitude, a longitude and
//! a time zone go out; a temperature, a weather code and today's sunrise and sunset come back.
//! A setting turns it off entirely, readings are cached fifteen minutes per zone, and the page
//! asks only while it is in front of someone.

use crate::http::{self, Request};
use crate::zones::Zone;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where a place is in its own day. The sun decides it where sunrise and sunset are known, and
/// the clock decides it where they are not, so a pinned city still reads "Evening" before the
/// first reading arrives, and keeps reading it if the network never comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayPhase {
    Morning,
    Afternoon,
    Evening,
    Night,
}

impl DayPhase {
    pub fn title(self) -> &'static str {
        match self {
            DayPhase::Morning => "Morning",
            DayPhase::Afternoon => "Afternoon",
            DayPhase::Evening => "Evening",
            DayPhase::Night => "Night",
        }
    }

    /// The sun where it is at that hour, and the moon when it has gone.
    pub fn symbol(self) -> &'static str {
        match self {
            DayPhase::Morning => "sunrise.fill",
            DayPhase::Afternoon => "sun.max.fill",
            DayPhase::Evening => "sunset.fill",
            DayPhase::Night => "moon.stars.fill",
        }
    }

    pub fn at(unix: i64, zone: &Zone, sunrise: Option<i64>, sunset: Option<i64>) -> DayPhase {
        let hour = zone.civil(unix).hour;
        // Yesterday's sunrise says nothing about today: a reading that has gone stale falls
        // back to the clock rather than calling a bright morning "night".
        let today = |moment: Option<i64>| moment.filter(|moment| zone.same_day(*moment, unix));
        if let (Some(sunrise), Some(sunset)) = (today(sunrise), today(sunset)) {
            if sunrise < sunset {
                return if unix < sunrise || unix >= sunset {
                    DayPhase::Night
                } else if hour < 12 {
                    DayPhase::Morning
                } else if hour < 17 {
                    DayPhase::Afternoon
                } else {
                    DayPhase::Evening
                };
            }
        }
        match hour {
            5..=11 => DayPhase::Morning,
            12..=16 => DayPhase::Afternoon,
            17..=20 => DayPhase::Evening,
            _ => DayPhase::Night,
        }
    }
}

/// What the sky is doing, in a couple of words and a symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Condition {
    pub title: &'static str,
    pub symbol: &'static str,
}

/// The WMO present-weather codes Open-Meteo reports, in the groups a person distinguishes.
/// Anything unrecognised is described honestly rather than guessed at.
pub fn condition(code: i64, is_day: bool) -> Condition {
    let by_light = |day: &'static str, night: &'static str| if is_day { day } else { night };
    let (title, symbol) = match code {
        0 => ("Clear", by_light("sun.max", "moon.stars")),
        1 => ("Mostly clear", by_light("sun.min", "moon")),
        2 => ("Partly cloudy", by_light("cloud.sun", "cloud.moon")),
        3 => ("Overcast", "cloud"),
        45 | 48 => ("Fog", "cloud.fog"),
        51 | 53 | 55 => ("Drizzle", "cloud.drizzle"),
        56 | 57 => ("Freezing drizzle", "cloud.sleet"),
        61 | 63 => ("Rain", "cloud.rain"),
        65 => ("Heavy rain", "cloud.heavyrain"),
        66 | 67 => ("Freezing rain", "cloud.sleet"),
        71 | 73 => ("Snow", "cloud.snow"),
        75 | 77 => ("Heavy snow", "snowflake"),
        80 | 81 => ("Showers", by_light("cloud.sun.rain", "cloud.moon.rain")),
        82 => ("Heavy showers", "cloud.heavyrain"),
        85 | 86 => ("Snow showers", "cloud.snow"),
        95 => ("Thunderstorm", "cloud.bolt.rain"),
        96 | 99 => ("Thunderstorm, hail", "cloud.bolt.rain.fill"),
        _ => ("Weather unavailable", "thermometer.medium"),
    };
    Condition { title, symbol }
}

/// One place's sky, as of `fetched_at`.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub temperature: f64,
    /// As the service labelled it: "°C" or "°F", never assumed.
    pub unit: String,
    pub code: i64,
    pub is_day: bool,
    pub sunrise: Option<i64>,
    pub sunset: Option<i64>,
    pub fetched_at: f64,
}

impl Reading {
    pub fn condition(&self) -> Condition {
        condition(self.code, self.is_day)
    }

    pub fn temperature_label(&self) -> String {
        format!("{}{}", self.temperature.round() as i64, self.unit)
    }

    pub fn phase(&self, unix: i64, zone: &Zone) -> DayPhase {
        DayPhase::at(unix, zone, self.sunrise, self.sunset)
    }
}

/// Degrees the way this Mac is set to read them: its own temperature setting when it has one,
/// else the region's habit.
pub fn fahrenheit(temperature_unit: Option<&str>, locale: Option<&str>) -> bool {
    match temperature_unit.map(str::trim) {
        Some("Fahrenheit") => true,
        Some("Celsius") => false,
        _ => {
            let region = locale.unwrap_or("").split('@').next().unwrap_or("").rsplit(['_', '-']).next().unwrap_or("");
            ["US", "BS", "BZ", "KY", "PW", "LR", "FM", "MH"].contains(&region)
        }
    }
}

/// The Mac's own setting, read from its preferences.
pub fn mac_reads_fahrenheit() -> bool {
    if !cfg!(target_os = "macos") {
        let locale = ["LC_ALL", "LC_MEASUREMENT", "LANG"].iter().find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
        // "en_US.UTF-8": the region is what counts.
        return fahrenheit(None, locale.as_deref().map(|locale| locale.split('.').next().unwrap_or("")));
    }
    let read = |key: &str| {
        crate::shell::run("/usr/bin/defaults", &["read", "-g", key], None, std::time::Duration::from_secs(5))
            .ok()
            .filter(|result| result.ok())
            .map(|result| result.stdout.trim().to_string())
    };
    fahrenheit(read("AppleTemperatureUnit").as_deref(), read("AppleLocale").as_deref())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    UnknownPlace(String),
    BadResponse(u16),
    Malformed,
    /// No answer at all: the network's own words.
    Unreachable(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::UnknownPlace(zone) => write!(f, "Baboon doesn’t know where {zone} is on the map."),
            Failure::BadResponse(code) => write!(f, "The weather service answered {code}."),
            Failure::Malformed => write!(f, "The weather service sent something Baboon couldn’t read."),
            Failure::Unreachable(reason) => write!(f, "{reason}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
}

/// Where each time zone is, according to the zone database macOS already ships.
///
/// `zone.tab` carries a representative latitude and longitude for every canonical zone, so a
/// pinned clock needs no geocoding request, no API key, and no guessing from a city name;
/// which matters, because the identifier a person pins can be a legacy alias: geocoding
/// "Calcutta" returns a town in South Africa, and never Kolkata. Aliases are resolved the way
/// the database itself relates them, by the zone file being the very same bytes.
#[derive(Debug, Clone)]
pub struct Atlas {
    root: PathBuf,
    table: HashMap<String, Place>,
    resolved: HashMap<String, Place>,
}

impl Default for Atlas {
    fn default() -> Atlas {
        Atlas::new(Path::new(crate::zones::DATABASE))
    }
}

impl Atlas {
    pub fn new(root: &Path) -> Atlas {
        let table = std::fs::read_to_string(root.join("zone.tab")).map(|text| Atlas::parse(&text)).unwrap_or_default();
        Atlas { root: root.to_path_buf(), table, resolved: HashMap::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    /// `CC<tab>±DDMM±DDDMM<tab>Area/Location<tab>comments`, ISO 6709 with optional seconds.
    pub fn parse(text: &str) -> HashMap<String, Place> {
        let mut places = HashMap::new();
        for line in text.lines().filter(|line| !line.is_empty() && !line.starts_with('#')) {
            let fields: Vec<&str> = line.split('\t').collect();
            if let Some(point) = fields.get(1).and_then(|pair| Atlas::coordinates(pair)).filter(|_| fields.len() >= 3) {
                places.insert(fields[2].to_string(), point);
            }
        }
        places
    }

    pub fn coordinates(text: &str) -> Option<Place> {
        let split = 1 + text.get(1..)?.find(['+', '-'])?;
        let (latitude, longitude) = (degrees(&text[..split])?, degrees(&text[split..])?);
        (latitude.abs() <= 90.0 && longitude.abs() <= 180.0).then_some(Place { latitude, longitude })
    }

    /// The zone's own entry, or the canonical zone whose database file it is a copy of.
    pub fn place(&mut self, zone: &str) -> Option<Place> {
        if let Some(known) = self.table.get(zone).or(self.resolved.get(zone)) {
            return Some(*known);
        }
        // A name, never a path out of the database.
        Zone::load_from(&self.root, zone)?;
        let bytes = std::fs::read(self.root.join(zone)).ok().filter(|bytes| !bytes.is_empty())?;
        let mut candidates: Vec<(&String, &Place)> = self.table.iter().collect();
        candidates.sort_by(|a, b| a.0.cmp(b.0));
        let place = candidates
            .into_iter()
            .find(|(candidate, _)| std::fs::read(self.root.join(candidate)).is_ok_and(|other| other == bytes))
            .map(|(_, place)| *place)?;
        self.resolved.insert(zone.to_string(), place);
        Some(place)
    }
}

/// ±DDMM[SS] and ±DDDMM[SS] both appear in the table.
fn degrees(text: &str) -> Option<f64> {
    let sign = match text.chars().next()? {
        '+' => 1.0,
        '-' => -1.0,
        _ => return None,
    };
    let digits = &text[1..];
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let whole = if digits.len() % 2 == 1 { 3 } else { 2 };
    if digits.len() < whole + 2 {
        return None;
    }
    let number = |from: usize, to: usize| digits.get(from..to).and_then(|part| part.parse::<f64>().ok());
    let magnitude = number(0, whole)? + number(whole, whole + 2)? / 60.0 + number(whole + 2, whole + 4).unwrap_or(0.0) / 3600.0;
    Some(sign * magnitude)
}

/// What answers for a zone's sky. Implementations are free to answer from a cache.
pub trait Fetching {
    fn reading(&mut self, zone: &str, fahrenheit: bool) -> Result<Reading, Failure>;
}

/// Open-Meteo: no key, no account, and nothing about the user in the request. Free for
/// non-commercial use, which is what this is.
///
/// The cache is keyed by zone and unit, holds one reading each, and goes stale after fifteen
/// minutes: the interval the service itself publishes on.
pub struct OpenMeteo {
    pub endpoint: String,
    /// Loaded the first time a place is wanted, on whichever thread asks: never at
    /// construction, which may be the main one.
    atlas: Option<Atlas>,
    cache: HashMap<(String, bool), Reading>,
    now: Box<dyn Fn() -> f64 + Send>,
}

pub const FRESHNESS: f64 = 15.0 * 60.0;

impl Default for OpenMeteo {
    fn default() -> OpenMeteo {
        OpenMeteo::at("https://api.open-meteo.com/v1/forecast")
    }
}

impl OpenMeteo {
    pub fn at(endpoint: &str) -> OpenMeteo {
        OpenMeteo { endpoint: endpoint.to_string(), atlas: None, cache: HashMap::new(), now: Box::new(crate::time::now_seconds) }
    }

    /// The same with a clock of the caller's, for a test of what goes stale when.
    pub fn with_clock(endpoint: &str, now: impl Fn() -> f64 + Send + 'static) -> OpenMeteo {
        OpenMeteo { now: Box::new(now), ..OpenMeteo::at(endpoint) }
    }

    pub fn url(&self, place: Place, zone: &str, fahrenheit: bool) -> String {
        format!(
            "{}?latitude={:.4}&longitude={:.4}&current=temperature_2m,weather_code,is_day&daily=sunrise,sunset&forecast_days=1&timezone={}&temperature_unit={}",
            self.endpoint,
            place.latitude,
            place.longitude,
            http::escape(zone),
            if fahrenheit { "fahrenheit" } else { "celsius" }
        )
    }

    /// The service's own times come back without an offset because they are already local to
    /// the requested zone, so they are read in that zone rather than in this Mac's.
    pub fn decode(data: &[u8], zone: &str, now: f64) -> Result<Reading, Failure> {
        let payload: Value = serde_json::from_slice(data).map_err(|_| Failure::Malformed)?;
        let current = payload.get("current").filter(|current| current.is_object()).ok_or(Failure::Malformed)?;
        let temperature =
            current.get("temperature_2m").and_then(Value::as_f64).filter(|value| value.is_finite()).ok_or(Failure::Malformed)?;
        let clock = Zone::load(zone).unwrap_or_else(Zone::local);
        let moment = |key: &str| {
            payload
                .get("daily")
                .and_then(|daily| daily.get(key))
                .and_then(|list| list.get(0))
                .and_then(Value::as_str)
                .and_then(|text| local_minute(text, &clock))
        };
        Ok(Reading {
            temperature,
            unit: payload
                .get("current_units")
                .and_then(|units| units.get("temperature_2m"))
                .and_then(Value::as_str)
                .unwrap_or("°")
                .to_string(),
            code: current.get("weather_code").and_then(Value::as_i64).unwrap_or(-1),
            is_day: current.get("is_day").and_then(Value::as_i64).unwrap_or(1) == 1,
            sunrise: moment("sunrise"),
            sunset: moment("sunset"),
            fetched_at: now,
        })
    }
}

/// `yyyy-MM-ddTHH:mm` on a zone's own clock.
fn local_minute(text: &str, zone: &Zone) -> Option<i64> {
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(|part| part.parse::<i64>().ok());
    let mut time = time.split(':').map(|part| part.parse::<i64>().ok());
    let (year, month, day, hour, minute) = (date.next()??, date.next()??, date.next()??, time.next()??, time.next()??);
    ((1..=12).contains(&month) && (1..=31).contains(&day) && (0..24).contains(&hour) && (0..60).contains(&minute))
        .then(|| zone.unix(year, month, day, hour, minute, 0))
}

impl Fetching for OpenMeteo {
    fn reading(&mut self, zone: &str, fahrenheit: bool) -> Result<Reading, Failure> {
        let key = (zone.to_string(), fahrenheit);
        let now = (self.now)();
        if let Some(cached) = self.cache.get(&key).filter(|cached| now - cached.fetched_at < FRESHNESS) {
            return Ok(cached.clone());
        }
        let place = self.atlas.get_or_insert_with(Atlas::default).place(zone).ok_or_else(|| Failure::UnknownPlace(zone.to_string()))?;
        let request = Request::get(self.url(place, zone, fahrenheit)).header("User-Agent", "Baboon.sh");
        let response = http::send(&request).map_err(Failure::Unreachable)?;
        if !response.is_success() {
            return Err(Failure::BadResponse(response.status));
        }
        let reading = OpenMeteo::decode(&response.body, zone, now)?;
        self.cache.insert(key, reading.clone());
        Ok(reading)
    }
}

/// The sky beside each clock: one reading per pinned zone. A zone that is dropped takes its
/// reading with it, so nothing accumulates for cities nobody is looking at any more, and a
/// failure is remembered in one line rather than blanking the card.
///
/// The page's worker calls `update` as the clocks appear, as the page is shown or hidden and
/// whenever the pinned zones change; when it answers true (and then every `FRESHNESS` while
/// active) the worker takes a `plan`, asks the service off the main thread, and hands each
/// answer to `take`, which drops what the page no longer wants.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Weather {
    pub readings: HashMap<String, Reading>,
    /// Why the last attempt for some zone came to nothing.
    pub failure: Option<String>,
    pub refreshing: bool,
    zones: Vec<String>,
    active: bool,
    fahrenheit: bool,
    stopped: bool,
    generation: u64,
}

/// What one refresh asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub zones: Vec<String>,
    pub fahrenheit: bool,
    generation: u64,
}

impl Weather {
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// True when a refresh should start now: the page came in front, or what it shows changed.
    pub fn update(&mut self, zones: &[String], active: bool, fahrenheit: bool) -> bool {
        if self.stopped {
            return false;
        }
        let changed = zones != self.zones.as_slice();
        self.zones = zones.to_vec();
        self.readings.retain(|zone, _| zones.contains(zone));
        let unit_changed = fahrenheit != self.fahrenheit;
        self.fahrenheit = fahrenheit;
        if !active {
            // A hidden page asks the internet nothing; a refresh under way is ignored.
            self.active = false;
            self.refreshing = false;
            self.generation += 1;
            return false;
        }
        if self.active && !changed && !unit_changed {
            return false;
        }
        self.active = true;
        self.generation += 1;
        true
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        self.active = false;
        self.refreshing = false;
        self.generation += 1;
    }

    /// The refresh to run now, or nothing while hidden or with no clocks.
    pub fn plan(&mut self) -> Option<Plan> {
        if !self.active || self.stopped {
            return None;
        }
        if self.zones.is_empty() {
            self.failure = None;
            return None;
        }
        self.refreshing = true;
        Some(Plan { zones: self.zones.clone(), fahrenheit: self.fahrenheit, generation: self.generation })
    }

    /// What a refresh found. A reading for a city that is no longer on the page does not put
    /// it back, and one from before the page was hidden or changed is dropped whole.
    pub fn take(&mut self, plan: &Plan, results: Vec<(String, Result<Reading, Failure>)>) {
        if plan.generation != self.generation || self.stopped {
            return;
        }
        self.refreshing = false;
        let mut problem = None;
        for (zone, result) in results {
            match result {
                Ok(reading) if self.zones.contains(&zone) => {
                    self.readings.insert(zone, reading);
                }
                Ok(_) => {}
                Err(failure) => problem = problem.or(Some(failure.to_string())),
            }
        }
        self.failure = problem;
    }

    /// One whole refresh, for a caller already off the main thread with the store to itself.
    pub fn refresh(&mut self, service: &mut dyn Fetching) {
        let Some(plan) = self.plan() else { return };
        let results = plan.zones.iter().map(|zone| (zone.clone(), service.reading(zone, plan.fahrenheit))).collect();
        self.take(&plan, results);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;
    use crate::time::parse_iso;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    fn close(a: f64, b: f64, within: f64) -> bool {
        (a - b).abs() <= within
    }

    #[test]
    fn zone_tab_coordinates_are_read_in_both_degree_widths() {
        let table = Atlas::parse("# comment line\nCA\t+4339-07923\tAmerica/Toronto\tEastern - ON & QC (most areas)\nIN\t+2232+08822\tAsia/Kolkata\nNZ\t-3652+17446\tPacific/Auckland\tNew Zealand (most areas)\nAQ\t-6736+06253\tAntarctica/Mawson\tMawson\nXX\tgarbage\tNowhere/Nothing\n");
        assert!(close(table["America/Toronto"].latitude, 43.65, 0.01) && close(table["America/Toronto"].longitude, -79.38, 0.01));
        assert!(close(table["Asia/Kolkata"].latitude, 22.53, 0.01) && close(table["Asia/Kolkata"].longitude, 88.37, 0.01));
        assert!(close(table["Pacific/Auckland"].latitude, -36.87, 0.01), "the southern hemisphere is a sign, not a different format");
        assert!(!table.contains_key("Nowhere/Nothing"), "an unparseable pair is skipped, not guessed at");
        assert!(
            close(Atlas::coordinates("+404251-0740023").unwrap().latitude, 40.714, 0.001),
            "seconds are optional and must not shift the degrees"
        );
        assert_eq!((Atlas::coordinates("+9939-07923"), Atlas::coordinates("4339-07923"), Atlas::coordinates("+43")), (None, None, None));
    }

    /// The identifier someone pins can be a legacy alias, and the zone table only lists
    /// canonical names. Geocoding the city name is not a way out.
    #[test]
    fn a_legacy_zone_finds_its_canonical_place_through_the_database() {
        let mut atlas = Atlas::default();
        if atlas.is_empty() {
            eprintln!("skipped: this Mac has no zone.tab");
            return;
        }
        let kolkata = atlas.place("Asia/Kolkata").unwrap();
        assert_eq!(atlas.place("Asia/Calcutta"), Some(kolkata), "the alias must resolve");
        assert_eq!(atlas.place("US/Pacific"), atlas.place("America/Los_Angeles"));
        assert!(atlas.place("US/Pacific").is_some());
        assert_eq!(atlas.place("Mars/Olympus_Mons"), None);
        assert_eq!(atlas.place("../zoneinfo/Asia/Kolkata"), None);
    }

    #[test]
    fn weather_codes_are_described_and_unknown_ones_say_so() {
        assert_eq!(condition(0, true).symbol, "sun.max");
        assert_eq!(condition(0, false).symbol, "moon.stars", "a clear night is not a sunny one");
        assert_eq!(
            (condition(3, true).title, condition(95, true).title, condition(81, false).symbol),
            ("Overcast", "Thunderstorm", "cloud.moon.rain")
        );
        assert_eq!((condition(-1, true).title, condition(404, true).title), ("Weather unavailable", "Weather unavailable"));
        assert!(fahrenheit(None, Some("en_US")) && !fahrenheit(None, Some("en_CA")) && !fahrenheit(None, None));
        assert!(
            fahrenheit(Some("Fahrenheit\n"), Some("en_CA"))
                && !fahrenheit(Some("Celsius"), Some("en_US"))
                && fahrenheit(None, Some("en_US@rg=cazzzz"))
        );
    }

    #[test]
    fn the_day_is_divided_by_the_sun_where_it_is_known_and_by_the_clock_where_not() {
        let zone = Zone::load("America/Toronto").unwrap();
        let moment = |hour: i64, minute: i64| zone.unix(2026, 9, 12, hour, minute, 0);
        let (sunrise, sunset) = (Some(moment(6, 53)), Some(moment(19, 33)));
        assert_eq!(
            DayPhase::at(moment(5, 0), &zone, sunrise, sunset),
            DayPhase::Night,
            "before the sun is up it is still night, whatever the clock says"
        );
        assert_eq!(DayPhase::at(moment(8, 0), &zone, sunrise, sunset), DayPhase::Morning);
        assert_eq!(DayPhase::at(moment(13, 0), &zone, sunrise, sunset), DayPhase::Afternoon);
        assert_eq!(DayPhase::at(moment(18, 0), &zone, sunrise, sunset), DayPhase::Evening);
        assert_eq!(DayPhase::at(moment(20, 0), &zone, sunrise, sunset), DayPhase::Night);
        // A winter sunset at half past four leaves no evening at all, and says so.
        assert_eq!(DayPhase::at(moment(17, 0), &zone, sunrise, Some(moment(16, 30))), DayPhase::Night);

        let kolkata = Zone::load("Asia/Kolkata").unwrap();
        let now = kolkata.unix(2026, 9, 12, 9, 0, 0);
        assert_eq!(DayPhase::at(now, &kolkata, None, None), DayPhase::Morning);
        assert_eq!(DayPhase::at(kolkata.unix(2026, 9, 12, 23, 0, 0), &kolkata, None, None), DayPhase::Night);
        let (stale_rise, stale_set) = (kolkata.unix(2026, 9, 11, 5, 30, 0), kolkata.unix(2026, 9, 11, 18, 10, 0));
        assert_eq!(
            DayPhase::at(now, &kolkata, Some(stale_rise), Some(stale_set)),
            DayPhase::Morning,
            "a reading from yesterday must not call this morning night"
        );
        assert_eq!((DayPhase::Evening.title(), DayPhase::Night.symbol()), ("Evening", "moon.stars.fill"));
    }

    const PAYLOAD: &str = r#"{"current_units":{"temperature_2m":"°C"},
        "current":{"time":"2026-09-12T19:45","temperature_2m":20.3,"weather_code":3,"is_day":0},
        "daily":{"time":["2026-09-12"],"sunrise":["2026-09-12T06:53"],"sunset":["2026-09-12T19:33"]}}"#;

    #[test]
    fn a_reading_is_built_from_the_services_own_units_and_local_times() {
        let reading = OpenMeteo::decode(PAYLOAD.as_bytes(), "America/Toronto", 7.0).unwrap();
        assert!(close(reading.temperature, 20.3, 0.001));
        assert_eq!(
            (reading.temperature_label().as_str(), reading.is_day, reading.condition().title, reading.fetched_at),
            ("20°C", false, "Overcast", 7.0)
        );
        assert_eq!(
            reading.sunset,
            Some(parse_iso("2026-09-12T23:33:00Z").unwrap() as i64),
            "the service's times are already local to the zone"
        );
        let toronto = Zone::load("America/Toronto").unwrap();
        assert_eq!(reading.phase(toronto.unix(2026, 9, 12, 18, 0, 0), &toronto), DayPhase::Evening);
        assert_eq!(OpenMeteo::decode(b"{}", "America/Toronto", 0.0), Err(Failure::Malformed));
        assert_eq!(OpenMeteo::decode(b"not json", "America/Toronto", 0.0), Err(Failure::Malformed));
        let no_temperature = br#"{"current":{"time":"2026-09-12T19:45","weather_code":3,"is_day":0}}"#;
        assert_eq!(
            OpenMeteo::decode(no_temperature, "America/Toronto", 0.0),
            Err(Failure::Malformed),
            "a reading with no temperature in it is not a reading"
        );
        let bare = OpenMeteo::decode(br#"{"current":{"temperature_2m":-3.6}}"#, "Asia/Kolkata", 0.0).unwrap();
        assert_eq!((bare.temperature_label().as_str(), bare.code, bare.is_day, bare.sunrise), ("-4°", -1, true, None));
        assert_eq!(
            Failure::UnknownPlace("Mars/Olympus_Mons".into()).to_string(),
            "Baboon doesn’t know where Mars/Olympus_Mons is on the map."
        );
    }

    /// Against a stand-in on this Mac: the real service is never asked by a test.
    #[test]
    fn the_service_is_asked_for_a_place_and_answers_from_its_cache_while_fresh() {
        let server = StandIn::serve(|asked| {
            if asked.query("timezone").as_deref() == Some("Europe/London") {
                (503, "text/plain", "busy".into())
            } else {
                (200, "application/json", PAYLOAD.into())
            }
        });
        let clock = Arc::new(AtomicU64::new(1_000));
        let ticking = clock.clone();
        let mut service = OpenMeteo::with_clock(&format!("{}/v1/forecast", server.url), move || ticking.load(Ordering::SeqCst) as f64);
        let first = service.reading("America/Toronto", false).unwrap();
        assert_eq!(first.temperature_label(), "20°C");
        let asked = server.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!((asked[0].path(), asked[0].header("user-agent")), ("/v1/forecast", Some("Baboon.sh")));
        assert_eq!((asked[0].query("latitude").as_deref(), asked[0].query("longitude").as_deref()), (Some("43.6500"), Some("-79.3833")));
        assert_eq!(
            (
                asked[0].query("timezone").as_deref(),
                asked[0].query("temperature_unit").as_deref(),
                asked[0].query("forecast_days").as_deref()
            ),
            (Some("America/Toronto"), Some("celsius"), Some("1"))
        );
        // Fresh: answered from the cache. The other unit is another reading. Stale: asked again.
        clock.store(1_000 + 14 * 60, Ordering::SeqCst);
        assert_eq!(service.reading("America/Toronto", false).unwrap(), first);
        assert_eq!(server.asked().len(), 1);
        service.reading("America/Toronto", true).unwrap();
        assert_eq!(server.asked()[1].query("temperature_unit").as_deref(), Some("fahrenheit"));
        clock.store(1_000 + 16 * 60, Ordering::SeqCst);
        assert_eq!(service.reading("America/Toronto", false).unwrap().fetched_at, (1_000 + 16 * 60) as f64);
        assert_eq!(server.asked().len(), 3);
        // A place off the map never reaches the network; a refusal is told with its number.
        assert_eq!(service.reading("Mars/Olympus_Mons", false), Err(Failure::UnknownPlace("Mars/Olympus_Mons".into())));
        assert_eq!(server.asked().len(), 3);
        assert_eq!(service.reading("Europe/London", false), Err(Failure::BadResponse(503)));
        assert_eq!(Failure::BadResponse(503).to_string(), "The weather service answered 503.");
    }

    struct Counting {
        failing: Vec<&'static str>,
        asked: Vec<String>,
    }

    impl Fetching for Counting {
        fn reading(&mut self, zone: &str, _: bool) -> Result<Reading, Failure> {
            self.asked.push(zone.to_string());
            if self.failing.contains(&zone) {
                return Err(Failure::UnknownPlace(zone.to_string()));
            }
            Ok(Reading { temperature: 20.0, unit: "°C".into(), code: 3, is_day: true, sunrise: None, sunset: None, fetched_at: 0.0 })
        }
    }

    #[test]
    fn weather_follows_the_pinned_zones_and_stops_with_the_page() {
        let zones = |list: &[&str]| list.iter().map(|zone| zone.to_string()).collect::<Vec<_>>();
        let mut service = Counting { failing: vec![], asked: vec![] };
        let mut weather = Weather::default();
        assert_eq!(weather.plan(), None, "nothing is asked before the page is in front of someone");
        assert!(weather.update(&zones(&["America/Toronto", "Asia/Kolkata"]), true, false));
        assert!(!weather.update(&zones(&["America/Toronto", "Asia/Kolkata"]), true, false), "the same clocks again start nothing");
        weather.refresh(&mut service);
        assert_eq!(
            (weather.readings.len(), service.asked.clone(), weather.refreshing),
            (2, zones(&["America/Toronto", "Asia/Kolkata"]), false)
        );

        // Unpinning a city takes its reading with it rather than leaving it on the page.
        assert!(weather.update(&zones(&["America/Toronto"]), true, false));
        assert_eq!(weather.readings.keys().collect::<Vec<_>>(), ["America/Toronto"]);
        // A refresh under way when the pins change does not put the dropped city back.
        let old = Plan { zones: zones(&["America/Toronto", "Asia/Kolkata"]), fahrenheit: false, generation: 0 };
        weather.take(&old, vec![("Asia/Kolkata".into(), service.reading("Asia/Kolkata", false))]);
        assert!(!weather.readings.contains_key("Asia/Kolkata"));
        // The unit changing asks again.
        assert!(weather.update(&zones(&["America/Toronto"]), true, true));
        assert_eq!(weather.plan().map(|plan| plan.fahrenheit), Some(true));

        // Hidden: nothing more is asked, and what was under way is ignored.
        let under_way = weather.plan().unwrap();
        assert!(!weather.update(&zones(&["America/Toronto"]), false, true));
        service.asked.clear();
        weather.refresh(&mut service);
        weather.take(&under_way, vec![("America/Toronto".into(), Err(Failure::Malformed))]);
        assert!(service.asked.is_empty() && weather.failure.is_none() && !weather.refreshing, "a hidden page asks the internet nothing");
        assert_eq!(weather.readings.len(), 1, "what it had is kept for the next showing");
        assert!(weather.update(&zones(&["America/Toronto"]), true, true), "shown again: asked again");
        weather.stop();
        assert!(!weather.update(&zones(&["America/Toronto"]), true, true) && weather.plan().is_none());

        // A failure is reported once and does not erase the readings that worked.
        let mut service = Counting { failing: vec!["Europe/Nowhere"], asked: vec![] };
        let mut weather = Weather::default();
        weather.update(&zones(&["America/Toronto", "Europe/Nowhere"]), true, false);
        weather.refresh(&mut service);
        assert_eq!(weather.failure.as_deref(), Some("Baboon doesn’t know where Europe/Nowhere is on the map."));
        assert!(
            weather.readings.contains_key("America/Toronto") && !weather.readings.contains_key("Europe/Nowhere"),
            "one city's failure is not the card's"
        );
        // No clocks: nothing to ask, and no failure left standing.
        weather.update(&[], true, false);
        assert!(weather.plan().is_none() && weather.failure.is_none() && weather.readings.is_empty());
    }
}
