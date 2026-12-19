//! Time zones, read from the zone database macOS ships (`/usr/share/zoneinfo`): what a clock
//! pinned to another city shows, and where a weather service's local times fall.
//!
//! A zone is its compiled file: the transitions it lists, and after the last of them the rule
//! in the file's footer (`EST5EDT,M3.2.0,M11.1.0`). Nothing here touches the process's own
//! `TZ`, which is shared by every thread.

use crate::time::{civil_from_days, days_from_civil};
use std::path::{Path, PathBuf};

pub const DATABASE: &str = "/usr/share/zoneinfo";

/// A moment as a zone's own calendar and clock have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    /// Sunday is 0.
    pub weekday: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Zone {
    pub id: String,
    transitions: Vec<i64>,
    /// The type in force from each transition.
    indexes: Vec<u8>,
    /// Seconds east of UTC, and whether it is summer time.
    types: Vec<(i32, bool)>,
    /// What each type is called in the file: "PST", "CEST", or "+0530" where it has no name.
    names: Vec<String>,
    rule: Option<Rule>,
}

/// The footer's rule: standard time, and summer time with the days it starts and ends.
#[derive(Debug, Clone, PartialEq)]
struct Rule {
    standard: i32,
    summer: Option<(i32, Day, Day)>,
}

/// A day of the year and the local time on it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Day {
    /// Month, week (5 is the last), weekday (Sunday 0).
    Month(i64, i64, i64, i64),
    /// 1...365, February 29 never counted.
    Julian(i64, i64),
    /// 0...365, February 29 counted.
    Zero(i64, i64),
}

/// Whether the database has a zone by this name.
pub fn is_valid(id: &str) -> bool {
    Zone::load(id).is_some()
}

/// The Mac's own zone: where `/etc/localtime` points.
pub fn local_id() -> String {
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|target| target.to_string_lossy().split_once("zoneinfo/").map(|(_, id)| id.to_string()))
        .filter(|id| is_valid(id))
        .unwrap_or_else(|| "UTC".into())
}

/// "GMT", "GMT+5:30", "GMT-8": seconds east of Greenwich as a clock's small print has them.
pub fn gmt_label(offset: i32) -> String {
    if offset == 0 {
        return "GMT".into();
    }
    let (sign, minutes) = (if offset < 0 { '-' } else { '+' }, offset.abs() / 60);
    match minutes % 60 {
        0 => format!("GMT{sign}{}", minutes / 60),
        rest => format!("GMT{sign}{}:{rest:02}", minutes / 60),
    }
}

/// Every zone a clock can be set to: the database's own table of them, by city.
pub fn catalog() -> Vec<String> {
    catalog_from(Path::new(DATABASE))
}

pub fn catalog_from(root: &Path) -> Vec<String> {
    let table = std::fs::read_to_string(root.join("zone.tab")).unwrap_or_default();
    let mut ids: Vec<String> = table
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split('\t').nth(2))
        .map(str::to_string)
        .collect();
    ids.sort_by_key(|id| (city(id).to_lowercase(), id.clone()));
    ids.dedup();
    ids
}

/// The part of a zone's name before its city: "America / Argentina" for
/// `America/Argentina/Salta`.
pub fn region(id: &str) -> String {
    let mut parts: Vec<&str> = id.split('/').collect();
    parts.pop();
    parts.join(" / ").replace('_', " ")
}

/// A zone's city, as every clock names it: the last part of the identifier, spaces for
/// underscores.
pub fn city(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).replace('_', " ")
}

impl Zone {
    pub fn load(id: &str) -> Option<Zone> {
        Zone::load_from(Path::new(DATABASE), id)
    }

    pub fn load_from(root: &Path, id: &str) -> Option<Zone> {
        // A name, never a path out of the database.
        if id.is_empty() || id.starts_with('/') || id.split('/').any(|part| part.is_empty() || part.starts_with('.')) {
            return None;
        }
        let file: PathBuf = root.join(id);
        if !file.is_file() {
            return None;
        }
        Zone::parse(id, &std::fs::read(file).ok()?)
    }

    pub fn local() -> Zone {
        Zone::load(&local_id()).unwrap_or_else(Zone::utc)
    }

    pub fn utc() -> Zone {
        Zone {
            id: "UTC".into(),
            transitions: Vec::new(),
            indexes: Vec::new(),
            types: vec![(0, false)],
            names: vec!["UTC".into()],
            rule: None,
        }
    }

    /// A compiled zone file (RFC 8536): the 64-bit block of a version 2 file, else the 32-bit.
    pub fn parse(id: &str, bytes: &[u8]) -> Option<Zone> {
        let header = |at: usize| -> Option<[usize; 6]> {
            let head = bytes.get(at..at + 44)?;
            if &head[..4] != b"TZif" {
                return None;
            }
            let mut counts = [0usize; 6];
            for (index, count) in counts.iter_mut().enumerate() {
                *count = u32::from_be_bytes(head[20 + index * 4..24 + index * 4].try_into().ok()?) as usize;
            }
            Some(counts)
        };
        let first = header(0)?;
        let [utc, standard, leap, times, kinds, characters] = first;
        let (at, counts, wide) = if bytes[4] >= b'2' {
            let second = 44 + times * 5 + kinds * 6 + characters + leap * 8 + standard + utc;
            (second, header(second)?, 8)
        } else {
            (0, first, 4)
        };
        let [utc, standard, leap, times, kinds, characters] = counts;
        let mut at = at + 44;
        let mut take = |length: usize| -> Option<&[u8]> {
            let slice = bytes.get(at..at + length)?;
            at += length;
            Some(slice)
        };
        let transitions: Vec<i64> = take(times * wide)?
            .chunks(wide)
            .map(|chunk| {
                if wide == 8 {
                    i64::from_be_bytes(chunk.try_into().unwrap_or([0; 8]))
                } else {
                    i32::from_be_bytes(chunk.try_into().unwrap_or([0; 4])) as i64
                }
            })
            .collect();
        let indexes = take(times)?.to_vec();
        let kinds_block = take(kinds * 6)?;
        let types: Vec<(i32, bool)> =
            kinds_block.chunks(6).map(|chunk| (i32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]), chunk[4] != 0)).collect();
        // Each type's name starts at its own place in one block of NUL-ended strings.
        let named: Vec<usize> = kinds_block.chunks(6).map(|chunk| chunk[5] as usize).collect();
        let letters = take(characters)?;
        let names: Vec<String> = named
            .iter()
            .map(|start| {
                let rest = letters.get(*start..).unwrap_or_default();
                let end = rest.iter().position(|byte| *byte == 0).unwrap_or(rest.len());
                String::from_utf8_lossy(&rest[..end]).into_owned()
            })
            .collect();
        take(leap * (wide + 4) + standard + utc)?;
        if types.is_empty() || indexes.iter().any(|index| *index as usize >= types.len()) {
            return None;
        }
        let footer = if wide == 8 { bytes.get(at..).and_then(|rest| std::str::from_utf8(rest).ok()).map(str::trim) } else { None };
        let rule = footer.filter(|text| !text.is_empty()).and_then(Rule::parse);
        Some(Zone { id: id.to_string(), transitions, indexes, types, names, rule })
    }

    /// What the zone's time is called at a moment: its own name where it has one ("PST",
    /// "CEST"), else its distance from Greenwich ("GMT+5:30").
    pub fn abbreviation(&self, unix: i64) -> String {
        let offset = self.offset_at(unix);
        let after = self.transitions.partition_point(|at| *at <= unix);
        let kind = if after == 0 || after == self.transitions.len() {
            // Outside the listed transitions: the type used last that has this offset.
            self.indexes
                .iter()
                .rev()
                .map(|index| *index as usize)
                .find(|index| self.types[*index].0 == offset)
                .or_else(|| self.types.iter().position(|kind| kind.0 == offset))
        } else {
            Some(self.indexes[after - 1] as usize)
        };
        match kind
            .and_then(|index| self.names.get(index))
            .filter(|name| !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_alphabetic()))
        {
            Some(name) => name.clone(),
            None => gmt_label(offset),
        }
    }

    /// Seconds east of UTC at a moment.
    pub fn offset_at(&self, unix: i64) -> i32 {
        let after = self.transitions.partition_point(|at| *at <= unix);
        if after == 0 {
            // Before the first transition: the first standard time the file knows.
            return self.types.iter().find(|kind| !kind.1).or(self.types.first()).map_or(0, |kind| kind.0);
        }
        if after == self.transitions.len() {
            if let Some(rule) = &self.rule {
                return rule.offset_at(unix);
            }
        }
        self.types[self.indexes[after - 1] as usize].0
    }

    /// The zone's calendar and clock at a moment.
    pub fn civil(&self, unix: i64) -> Civil {
        civil(unix + self.offset_at(unix) as i64)
    }

    /// The moment a zone's clock reads this. A time the clock skips in spring is taken as the
    /// hour after; one it shows twice in autumn, as the first.
    pub fn unix(&self, year: i64, month: i64, day: i64, hour: i64, minute: i64, second: i64) -> i64 {
        let naive = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second;
        let earlier = naive - self.offset_at(naive - 86_400) as i64;
        let later = naive - self.offset_at(naive + 86_400) as i64;
        for guess in [earlier.min(later), earlier.max(later)] {
            if guess + self.offset_at(guess) as i64 == naive {
                return guess;
            }
        }
        earlier.min(later)
    }

    /// Whether two moments fall on the same day of this zone's calendar.
    pub fn same_day(&self, a: i64, b: i64) -> bool {
        let (a, b) = (self.civil(a), self.civil(b));
        (a.year, a.month, a.day) == (b.year, b.month, b.day)
    }

    /// Hour and minute as a clock face writes them: "13:05", or "1:05 PM".
    pub fn hour_minute(&self, unix: i64, twenty_four: bool) -> String {
        let at = self.civil(unix);
        if twenty_four {
            return format!("{:02}:{:02}", at.hour, at.minute);
        }
        let hour = if at.hour % 12 == 0 { 12 } else { at.hour % 12 };
        format!("{hour}:{:02} {}", at.minute, if at.hour < 12 { "AM" } else { "PM" })
    }

    /// The same with seconds: "13:05:09", or "1:05:09 PM".
    pub fn hour_minute_second(&self, unix: i64, twenty_four: bool) -> String {
        let at = self.civil(unix);
        if twenty_four {
            return format!("{:02}:{:02}:{:02}", at.hour, at.minute, at.second);
        }
        let hour = if at.hour % 12 == 0 { 12 } else { at.hour % 12 };
        format!("{hour}:{:02}:{:02} {}", at.minute, at.second, if at.hour < 12 { "AM" } else { "PM" })
    }
}

/// A count of seconds as a calendar and clock, no zone applied.
pub fn civil(seconds: i64) -> Civil {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    Civil { year, month, day, hour: rest / 3600, minute: rest / 60 % 60, second: rest % 60, weekday: (days + 4).rem_euclid(7) }
}

pub const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
pub const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

impl Civil {
    pub fn weekday_name(&self) -> &'static str {
        WEEKDAYS[self.weekday.rem_euclid(7) as usize]
    }

    /// "September 15, 2026".
    pub fn long_date(&self) -> String {
        format!("{} {}, {}", MONTHS[(self.month - 1).rem_euclid(12) as usize], self.day, self.year)
    }

    /// "Tue, Sep 15".
    pub fn short_date(&self) -> String {
        format!("{}, {} {}", &self.weekday_name()[..3], &MONTHS[(self.month - 1).rem_euclid(12) as usize][..3], self.day)
    }
}

impl Rule {
    /// `std offset [dst [offset] , start[/time] , end[/time]]`.
    fn parse(text: &str) -> Option<Rule> {
        let mut rest = text;
        name(&mut rest)?;
        let standard = -offset(&mut rest)?;
        if rest.is_empty() {
            return Some(Rule { standard, summer: None });
        }
        name(&mut rest)?;
        let summer = if rest.starts_with(',') || rest.is_empty() { standard + 3600 } else { -offset(&mut rest)? };
        let mut days = rest.strip_prefix(',')?.split(',');
        let (start, end) = (day(days.next()?)?, day(days.next()?)?);
        Some(Rule { standard, summer: Some((summer, start, end)) })
    }

    fn offset_at(&self, unix: i64) -> i32 {
        let Some((summer, start, end)) = self.summer else { return self.standard };
        let year = civil(unix + self.standard as i64).year;
        // The start is told in standard time, the end in summer time.
        let begins = start.seconds(year) - self.standard as i64;
        let ends = end.seconds(year) - summer as i64;
        let in_summer = if begins < ends { unix >= begins && unix < ends } else { !(unix >= ends && unix < begins) };
        if in_summer {
            summer
        } else {
            self.standard
        }
    }
}

impl Day {
    /// The local second of the year this day and time is.
    fn seconds(self, year: i64) -> i64 {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let (days, time) = match self {
            Day::Zero(day, time) => (days_from_civil(year, 1, 1) + day, time),
            Day::Julian(day, time) => (days_from_civil(year, 1, 1) + day - 1 + i64::from(leap && day > 59), time),
            Day::Month(month, week, weekday, time) => {
                let first = days_from_civil(year, month, 1);
                let mut date = first + (weekday - (first + 4).rem_euclid(7)).rem_euclid(7) + (week - 1) * 7;
                let next = if month == 12 { days_from_civil(year + 1, 1, 1) } else { days_from_civil(year, month + 1, 1) };
                while date >= next {
                    date -= 7;
                }
                (date, time)
            }
        };
        days * 86_400 + time
    }
}

/// A zone's abbreviation: letters, or anything between angle brackets.
fn name(rest: &mut &str) -> Option<()> {
    let length = if let Some(quoted) = rest.strip_prefix('<') {
        quoted.find('>')? + 2
    } else {
        rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len())
    };
    if length < 3 {
        return None;
    }
    *rest = &rest[length..];
    Some(())
}

/// `[+-]hh[:mm[:ss]]`, in seconds.
fn offset(rest: &mut &str) -> Option<i32> {
    let length = rest.find(|c: char| !(c.is_ascii_digit() || c == ':' || c == '+' || c == '-')).unwrap_or(rest.len());
    let (text, after) = rest.split_at(length);
    *rest = after;
    clock(text).map(|seconds| seconds as i32)
}

fn clock(text: &str) -> Option<i64> {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(digits) => (-1, digits),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let mut parts = digits.split(':').map(|part| part.parse::<i64>().ok());
    let hours = parts.next()??;
    let minutes = parts.next().unwrap_or(Some(0))?;
    let seconds = parts.next().unwrap_or(Some(0))?;
    Some(sign * (hours * 3600 + minutes * 60 + seconds))
}

fn day(text: &str) -> Option<Day> {
    let (date, time) = match text.split_once('/') {
        Some((date, time)) => (date, clock(time)?),
        None => (text, 7200),
    };
    if let Some(month) = date.strip_prefix('M') {
        let mut parts = month.split('.').map(|part| part.parse::<i64>().ok());
        let (month, week, weekday) = (parts.next()??, parts.next()??, parts.next()??);
        if !(1..=12).contains(&month) || !(1..=5).contains(&week) || !(0..=6).contains(&weekday) {
            return None;
        }
        return Some(Day::Month(month, week, weekday, time));
    }
    if let Some(julian) = date.strip_prefix('J') {
        return julian.parse().ok().filter(|day| (1..=365).contains(day)).map(|day| Day::Julian(day, time));
    }
    date.parse().ok().filter(|day| (0..=365).contains(day)).map(|day| Day::Zero(day, time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::parse_iso;

    fn at(text: &str) -> i64 {
        parse_iso(text).unwrap() as i64
    }

    #[test]
    fn a_zone_is_called_by_its_own_name_or_by_its_distance_from_greenwich() {
        let pacific = Zone::load("America/Los_Angeles").unwrap();
        assert_eq!(pacific.abbreviation(at("2026-01-15T12:00:00Z")), "PST");
        assert_eq!(pacific.abbreviation(at("2026-07-15T12:00:00Z")), "PDT");
        // Past the file's listed transitions the footer's rule decides, and the name follows it.
        assert_eq!(pacific.abbreviation(at("2061-07-15T12:00:00Z")), "PDT");
        assert_eq!(Zone::load("Europe/Berlin").unwrap().abbreviation(at("2026-07-15T12:00:00Z")), "CEST");
        // A zone the database only numbers ("+0530" has no letters) is told from Greenwich.
        assert_eq!(Zone::load("Asia/Kolkata").unwrap().abbreviation(at("2026-07-15T12:00:00Z")), "IST");
        assert_eq!(Zone::load("America/Sao_Paulo").unwrap().abbreviation(at("2026-07-15T12:00:00Z")), "GMT-3");
        assert_eq!(Zone::utc().abbreviation(0), "UTC");
        assert_eq!(
            (gmt_label(0), gmt_label(19_800), gmt_label(-28_800), gmt_label(-12_600)),
            ("GMT".into(), "GMT+5:30".into(), "GMT-8".into(), "GMT-3:30".into())
        );
    }

    #[test]
    fn the_catalog_lists_the_databases_zones_by_city() {
        let all = catalog();
        assert!(all.len() > 300, "{}", all.len());
        assert!(all.iter().any(|id| id == "Asia/Kolkata") && all.iter().any(|id| id == "America/Argentina/Salta"));
        let cities: Vec<String> = all.iter().map(|id| city(id).to_lowercase()).collect();
        assert!(cities.windows(2).all(|pair| pair[0] <= pair[1]), "sorted by city");
        assert!(all.iter().all(|id| is_valid(id)), "every one can be loaded");
        assert_eq!(
            (region("America/Argentina/Salta"), region("Asia/Ho_Chi_Minh"), region("UTC")),
            ("America / Argentina".into(), "Asia".into(), String::new())
        );
        assert!(catalog_from(Path::new("/nowhere/at/all")).is_empty());
    }

    #[test]
    fn a_zone_reads_its_clock_from_the_database() {
        let kolkata = Zone::load("Asia/Kolkata").unwrap();
        assert_eq!(kolkata.offset_at(at("2026-09-15T07:35:00Z")), 19_800);
        assert_eq!(kolkata.hour_minute(at("2026-09-15T07:35:00Z"), true), "13:05");
        assert_eq!(kolkata.hour_minute(at("2026-09-15T07:35:00Z"), false), "1:05 PM");
        assert_eq!(kolkata.hour_minute_second(at("2026-09-14T18:30:09Z"), false), "12:00:09 AM");
        let civil = kolkata.civil(at("2026-09-15T07:35:00Z"));
        assert_eq!(
            (civil.weekday_name(), civil.long_date(), civil.short_date()),
            ("Tuesday", "September 15, 2026".into(), "Tue, Sep 15".into())
        );

        // Summer and winter, either side of a change, and the round trip from the clock.
        let toronto = Zone::load("America/Toronto").unwrap();
        assert_eq!(toronto.offset_at(at("2026-07-01T12:00:00Z")), -4 * 3600);
        assert_eq!(toronto.offset_at(at("2026-01-15T12:00:00Z")), -5 * 3600);
        assert_eq!(toronto.offset_at(at("2026-03-08T06:59:59Z")), -5 * 3600);
        assert_eq!(toronto.offset_at(at("2026-03-08T07:00:00Z")), -4 * 3600);
        assert_eq!(toronto.unix(2026, 9, 12, 19, 33, 0), at("2026-09-12T23:33:00Z"));
        assert_eq!(toronto.unix(2026, 1, 12, 19, 33, 0), at("2026-01-13T00:33:00Z"));
        assert!(toronto.same_day(at("2026-09-12T04:00:00Z"), at("2026-09-13T03:59:00Z")));
        assert!(!toronto.same_day(at("2026-09-12T03:59:00Z"), at("2026-09-12T04:00:00Z")));
        // The southern half of the world has its summer over the new year.
        let sydney = Zone::load("Australia/Sydney").unwrap();
        assert_eq!((sydney.offset_at(at("2026-01-15T00:00:00Z")), sydney.offset_at(at("2026-07-15T00:00:00Z"))), (11 * 3600, 10 * 3600));

        assert!(is_valid("Europe/London") && is_valid(&local_id()));
        assert!(!is_valid("invalid/zone") && !is_valid("") && !is_valid("../../etc/passwd") && !is_valid("Europe"));
        assert_eq!((city("America/Los_Angeles"), city("UTC")), ("Los Angeles".into(), "UTC".into()));
        assert_eq!(Zone::utc().hour_minute(at("2026-09-15T07:35:00Z"), true), "07:35");
    }

    #[test]
    fn past_the_last_listed_change_the_footer_rule_decides() {
        // The rule alone, as a file with no transitions would leave it.
        let rule = Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(rule.offset_at(at("2090-07-01T12:00:00Z")), -4 * 3600);
        assert_eq!(rule.offset_at(at("2090-12-01T12:00:00Z")), -5 * 3600);
        // 2090: the second Sunday of March is the 12th; the change is at 2:00 standard, 7:00 UTC.
        assert_eq!(rule.offset_at(at("2090-03-12T06:59:59Z")), -5 * 3600);
        assert_eq!(rule.offset_at(at("2090-03-12T07:00:00Z")), -4 * 3600);
        // The first Sunday of November is the 5th; 2:00 summer time is 6:00 UTC.
        assert_eq!(rule.offset_at(at("2090-11-05T05:59:59Z")), -4 * 3600);
        assert_eq!(rule.offset_at(at("2090-11-05T06:00:00Z")), -5 * 3600);
        let south = Rule::parse("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        assert_eq!((south.offset_at(at("2090-01-15T00:00:00Z")), south.offset_at(at("2090-07-15T00:00:00Z"))), (11 * 3600, 10 * 3600));
        assert_eq!(Rule::parse("IST-5:30").unwrap().offset_at(0), 19_800);
        assert_eq!(Rule::parse("<+0330>-3:30").unwrap().offset_at(0), 12_600);
        // The last week of a month, and a day counted without February 29.
        let europe = Rule::parse("GMT0BST,M3.5.0/1,M10.5.0").unwrap();
        assert_eq!(europe.offset_at(at("2090-03-26T00:59:59Z")), 0);
        assert_eq!(europe.offset_at(at("2090-03-26T01:00:00Z")), 3600);
        assert_eq!(Day::Julian(60, 0).seconds(2092), days_from_civil(2092, 3, 1) * 86_400);
        assert_eq!(Day::Zero(59, 0).seconds(2092), days_from_civil(2092, 2, 29) * 86_400);
        assert_eq!(Rule::parse("nonsense"), None);
        assert_eq!(Rule::parse("EST5EDT,M13.2.0,M11.1.0"), None);
        assert_eq!(Zone::parse("x", b"not a zone file at all, however long it happens to be"), None);
        // A real zone agrees with its own rule long after its list ends.
        let toronto = Zone::load("America/Toronto").unwrap();
        assert_eq!((toronto.offset_at(at("2090-07-01T12:00:00Z")), toronto.offset_at(at("2090-12-01T12:00:00Z"))), (-4 * 3600, -5 * 3600));
    }
}
