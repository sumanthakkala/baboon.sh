//! The chip's temperature sensors: which SMC keys to ask for on which chip, and what the
//! answers make. Sensor keys and names adapted from Stats, Copyright (c) 2019 Serhiy
//! Mytrovtsiy, MIT. The probes are bounded by the detected chip family.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Cpu,
    Gpu,
    Battery,
    System,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sensor {
    /// The key that answered.
    pub id: String,
    pub name: String,
    pub group: Group,
    pub celsius: f64,
    pub included_in_average: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Readings {
    pub sensors: Vec<Sensor>,
}

impl Readings {
    fn counted(&self, group: Group) -> impl Iterator<Item = &Sensor> {
        self.sensors.iter().filter(move |sensor| sensor.group == group && sensor.included_in_average)
    }

    pub fn average(&self, group: Group) -> Option<f64> {
        let values: Vec<f64> = self.counted(group).map(|sensor| sensor.celsius).collect();
        (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
    }

    /// The hottest of a group; the first of two equally hot.
    pub fn hottest(&self, group: Group) -> Option<&Sensor> {
        self.counted(group).fold(None, |best: Option<&Sensor>, sensor| match best {
            Some(best) if best.celsius >= sensor.celsius => Some(best),
            _ => Some(sensor),
        })
    }

    /// The hottest processor or graphics sensor: what automatic cooling follows.
    pub fn hottest_chip(&self) -> Option<&Sensor> {
        match (self.hottest(Group::Cpu), self.hottest(Group::Gpu)) {
            (Some(cpu), Some(gpu)) => Some(if gpu.celsius > cpu.celsius { gpu } else { cpu }),
            (cpu, gpu) => cpu.or(gpu),
        }
    }
}

/// One sensor to look for: the keys it may answer to (aliases of one sensor, never two).
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub keys: Vec<String>,
    pub name: String,
    pub group: Group,
    pub average: bool,
}

pub fn probes(chip: &str) -> Vec<Probe> {
    let mut result = Vec::new();
    let mut add = |keys: &[&str], name: &str, group: Group, average: bool| {
        result.push(Probe { keys: keys.iter().map(|key| key.to_string()).collect(), name: name.to_string(), group, average })
    };
    add(&["TCAD", "TC0D"], "CPU package", Group::Cpu, false);
    add(&["TC0P"], "CPU proximity", Group::Cpu, false);
    let mut cores = |keys: &[&str], label: &str, group: Group| {
        for (index, key) in keys.iter().enumerate() {
            add(&[key], &format!("{label} {}", index + 1), group, true);
        }
    };
    if chip.contains("Apple M1") {
        cores(&["Tp01", "Tp05", "Tp0D", "Tp0H", "Tp0L", "Tp0P", "Tp0X", "Tp0b"], "Performance core", Group::Cpu);
        cores(&["Tp09", "Tp0T"], "Efficiency core", Group::Cpu);
        cores(&["Tg05", "Tg0D", "Tg0L", "Tg0T"], "Integrated GPU sensor", Group::Gpu);
    } else if chip.contains("Apple M2") {
        cores(&["Tp01", "Tp05", "Tp09", "Tp0D", "Tp0X", "Tp0b", "Tp0f", "Tp0j"], "Performance core", Group::Cpu);
        cores(&["Tp1h", "Tp1t", "Tp1p", "Tp1l"], "Efficiency core", Group::Cpu);
        cores(&["Tg0f", "Tg0j"], "Integrated GPU sensor", Group::Gpu);
    } else if chip.contains("Apple M3") {
        cores(
            &["Tf04", "Tf09", "Tf0A", "Tf0B", "Tf0D", "Tf0E", "Tf44", "Tf49", "Tf4A", "Tf4B", "Tf4D", "Tf4E"],
            "Performance core",
            Group::Cpu,
        );
        cores(&["Te05", "Te0L", "Te0P", "Te0S"], "Efficiency core", Group::Cpu);
        cores(&["Tf14", "Tf18", "Tf19", "Tf1A", "Tf24", "Tf28", "Tf29", "Tf2A"], "Integrated GPU sensor", Group::Gpu);
    } else if chip.contains("Apple M4") {
        cores(&["Tp01", "Tp05", "Tp09", "Tp0D", "Tp0V", "Tp0Y", "Tp0b", "Tp0e"], "Performance core", Group::Cpu);
        cores(&["Te05", "Te0S", "Te09", "Te0H"], "Efficiency core", Group::Cpu);
        let larger = chip.contains("Pro") || chip.contains("Max") || chip.contains("Ultra");
        let mut graphics: Vec<&str> = if larger { vec!["Tg1U", "Tg1k"] } else { vec!["Tg0G", "Tg0H"] };
        graphics.extend(["Tg0K", "Tg0L", "Tg0d", "Tg0e", "Tg0j", "Tg0k"]);
        cores(&graphics, "Integrated GPU sensor", Group::Gpu);
    } else if chip.contains("Apple M5") {
        cores(&["Tp00", "Tp04", "Tp08", "Tp0C", "Tp0G", "Tp0K"], "Super core", Group::Cpu);
        cores(
            &["Tp0O", "Tp0R", "Tp0U", "Tp0X", "Tp0a", "Tp0d", "Tp0g", "Tp0j", "Tp0m", "Tp0p", "Tp0u", "Tp0y"],
            "Performance core",
            Group::Cpu,
        );
        cores(&["Tg0U", "Tg0X", "Tg0d", "Tg0g", "Tg0j", "Tg1Y", "Tg1c", "Tg1g"], "Integrated GPU sensor", Group::Gpu);
    }
    drop(cores);
    if !chip.contains("Apple") {
        for id in 0..16 {
            add(&[&format!("TC{id:X}c"), &format!("TC{id:X}C")], &format!("CPU core {}", id + 1), Group::Cpu, true);
        }
        add(&["TCGC"], "Integrated GPU", Group::Gpu, true);
        add(&["TG0D", "TGDD"], "Discrete GPU", Group::Gpu, true);
    }
    add(&["TB1T"], "Battery sensor 1", Group::Battery, true);
    add(&["TB2T"], "Battery sensor 2", Group::Battery, true);
    add(&["Tm0P"], "Mainboard", Group::System, false);
    add(&["TH0x"], "Storage", Group::System, false);
    add(&["TaLP"], "Left airflow", Group::System, false);
    add(&["TaRF"], "Right airflow", Group::System, false);
    result
}

/// Only the processor's and the graphics' probes: what automatic cooling reads while the page
/// is hidden.
pub fn chip_probes(chip: &str) -> Vec<Probe> {
    probes(chip).into_iter().filter(|probe| probe.average && matches!(probe.group, Group::Cpu | Group::Gpu)).collect()
}

/// Asks for each probe's keys in turn; the first that answers with a temperature a chip can
/// have is the sensor.
pub fn read(probes: &[Probe], mut read: impl FnMut(&str) -> Option<f64>) -> Readings {
    let mut sensors = Vec::new();
    for probe in probes {
        for key in &probe.keys {
            if let Some(value) = read(key).filter(|value| value.is_finite() && *value > 0.0 && *value < 130.0) {
                sensors.push(Sensor {
                    id: key.clone(),
                    name: probe.name.clone(),
                    group: probe.group,
                    celsius: value,
                    included_in_average: probe.average,
                });
                break;
            }
        }
    }
    Readings { sensors }
}

/// A value as the SMC stores it, by its four-character type.
pub fn decode_smc(kind: &str, bytes: &[u8]) -> Option<f64> {
    let pair = |bytes: &[u8]| u16::from_be_bytes([bytes[0], bytes[1]]);
    let value = match kind {
        "ui8 " if !bytes.is_empty() => bytes[0] as f64,
        "ui16" if bytes.len() >= 2 => pair(bytes) as f64,
        "ui32" if bytes.len() >= 4 => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
        "fpe2" if bytes.len() >= 2 => pair(bytes) as f64 / 4.0,
        "sp78" if bytes.len() >= 2 => pair(bytes) as i16 as f64 / 256.0,
        "flt " if bytes.len() >= 4 => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64,
        _ => return None,
    };
    value.is_finite().then_some(value)
}
