use super::thermal::{self, Group};
use super::*;
use crate::time::parse_iso;

fn fans(rpm: f64) -> Vec<Fan> {
    ["Left", "Right"]
        .iter()
        .enumerate()
        .map(|(id, name)| Fan {
            id: id as i64,
            name: name.to_string(),
            rpm: Some(rpm),
            minimum: Some(1200.0),
            maximum: Some(6000.0),
            target: None,
            manual: Some(false),
        })
        .collect()
}

fn on() -> CoolingSettings {
    CoolingSettings { enabled: true, start_celsius: 75, full_celsius: 95 }
}

fn speeds(changes: &[FanChange]) -> Vec<Option<i64>> {
    changes.iter().map(|change| change.rpm).collect()
}

#[test]
fn a_city_is_pinned_beside_the_main_clock_up_to_four() {
    let mut settings = Settings::default();
    for id in ["Asia/Kolkata", "Europe/Berlin", "Asia/Tokyo", "America/New_York", "Australia/Sydney"] {
        settings.toggle_world_clock(id);
    }
    assert_eq!(settings.world_time_zone_ids, ["Asia/Kolkata", "Europe/Berlin", "Asia/Tokyo", "America/New_York"]);
    settings.toggle_world_clock("Europe/Berlin");
    settings.toggle_world_clock("Australia/Sydney");
    assert_eq!(settings.world_time_zone_ids, ["Asia/Kolkata", "Asia/Tokyo", "America/New_York", "Australia/Sydney"]);
}

#[test]
fn the_curve_takes_the_fans_at_the_start_and_runs_them_to_full() {
    let mut curve = CoolingCurve::default();
    assert_eq!(curve.step(Some(70.0), false, &fans(1200.0), &on(), 0.0), []);
    assert!(!curve.engaged, "below the start macOS cools");
    // At the start: the bottom of the range. Halfway: halfway up. At and past full: the maximum.
    assert_eq!(speeds(&curve.step(Some(75.0), false, &fans(1200.0), &on(), 0.0)), [Some(1200), Some(1200)]);
    assert_eq!(speeds(&curve.step(Some(85.0), false, &fans(1200.0), &on(), 3.0)), [Some(3600), Some(3600)]);
    assert_eq!(speeds(&curve.step(Some(99.0), false, &fans(1200.0), &on(), 6.0)), [Some(6000), Some(6000)]);

    // macOS was already at 3000 when the start was reached: held there, not cut to 1200.
    let mut curve = CoolingCurve::default();
    assert_eq!(speeds(&curve.step(Some(76.0), false, &fans(3000.0), &on(), 0.0)), [Some(3000), Some(3000)]);

    // Thermal pressure is full speed at once, and held while it lasts whatever the reading.
    let mut curve = CoolingCurve::default();
    assert_eq!(speeds(&curve.step(Some(70.0), true, &fans(1200.0), &on(), 0.0)), [Some(6000), Some(6000)]);
    assert_eq!(curve.step(Some(60.0), true, &fans(1200.0), &on(), 30.0), []);
    assert!(curve.engaged);
    // Pressure with no sensor at all is still full speed; no sensor and no pressure holds nothing.
    let mut blind = CoolingCurve::default();
    assert_eq!(speeds(&blind.step(None, true, &fans(1200.0), &on(), 0.0)), [Some(6000), Some(6000)]);
    assert_eq!(speeds(&blind.step(None, false, &fans(1200.0), &on(), 3.0)), [None, None]);
    // A fan whose limits make no sense is left alone.
    let odd = [Fan { id: 0, name: "Odd".into(), rpm: Some(900.0), minimum: Some(0.0), maximum: Some(800.0), target: None, manual: None }];
    assert_eq!(CoolingCurve::default().step(Some(99.0), false, &odd, &on(), 0.0), []);
}

#[test]
fn the_curve_comes_down_in_steps_lets_go_under_the_margin_and_asks_again_when_refused() {
    let mut curve = CoolingCurve::default();
    curve.step(Some(95.0), false, &fans(1200.0), &on(), 0.0);
    assert_eq!(curve.targets.get(&0), Some(&6000));
    assert_eq!(curve.step(Some(85.0), false, &fans(1200.0), &on(), 5.0), [], "cooler a moment later: not lowered yet");
    assert_eq!(speeds(&curve.step(Some(85.0), false, &fans(1200.0), &on(), 25.0)), [Some(3600), Some(3600)]);
    assert_eq!(
        speeds(&curve.step(Some(72.0), false, &fans(1200.0), &on(), 50.0)),
        [Some(1200), Some(1200)],
        "just under the start: still held"
    );
    assert!(curve.engaged);
    assert_eq!(
        curve.step(Some(69.0), false, &fans(1200.0), &on(), 53.0),
        [FanChange { fan: 0, rpm: None }, FanChange { fan: 1, rpm: None }]
    );
    assert!(!curve.engaged && curve.targets.is_empty());

    // Turning it off hands the fans back.
    let mut curve = CoolingCurve::default();
    curve.step(Some(90.0), false, &fans(1200.0), &on(), 0.0);
    assert_eq!(speeds(&curve.step(Some(90.0), false, &fans(1200.0), &CoolingSettings { enabled: false, ..on() }, 3.0)), [None, None]);

    // A change the helper refused is asked again.
    let mut curve = CoolingCurve::default();
    for change in curve.step(Some(90.0), false, &fans(1200.0), &on(), 0.0) {
        curve.undo(change);
    }
    assert!(!curve.engaged);
    assert_eq!(curve.step(Some(90.0), false, &fans(1200.0), &on(), 3.0).len(), 2);

    assert!(pressure_policy::is_full_cooling(6000, Some(6000.0)) && pressure_policy::is_full_cooling(5100, Some(6000.0)));
    assert!(!pressure_policy::is_full_cooling(3000, Some(6000.0)) && !pressure_policy::is_full_cooling(6000, None));
}

#[test]
fn settings_decode_validate_and_stay_in_range() {
    let old = Settings::from_json(&json!({"enabled": true}));
    assert!(old.enabled && !old.cooling.enabled && old.cooling.start_celsius == 75 && old.show_clocks_in_toolbar);
    let odd = CoolingSettings::from_json(&json!({"enabled": true, "startCelsius": 88, "fullCelsius": 80}));
    assert_eq!((odd.start_celsius, odd.full_celsius), (88, 93), "full speed at least five degrees over the start");

    // Saved clock zones validate, deduplicate and stay bounded.
    let raw = json!({"clockTimeZoneID": "invalid/zone", "worldTimeZoneIDs": ["Europe/London", "Europe/London", "invalid/zone", "Asia/Tokyo", "America/New_York", "Australia/Sydney", "Asia/Kolkata"]});
    let mut settings = Settings::from_json(&raw);
    assert_eq!(settings.clock_time_zone_id, None);
    assert_eq!(settings.world_time_zone_ids, ["Europe/London", "Asia/Tokyo", "America/New_York", "Australia/Sydney"]);
    settings.clock_time_zone_id = Some("Asia/Kolkata".into());
    assert_eq!(Settings::from_json(&settings.to_json()), settings);
    assert_eq!(Settings::from_json(&json!({})), Settings::default());
    assert!(Settings::default().enabled && !Settings::from_json(&json!({ "enabled": false })).enabled, "on until it is switched off");
    assert!(Settings::default().to_json().get("clockTimeZoneID").is_none());

    // The top bar's readings: kept in the list's own order, unknown names dropped, none at first.
    let mut deck = Settings::default();
    assert!(deck.toolbar_stats.is_empty());
    deck.toolbar_stats = vec![Stat::Memory, Stat::Storage];
    assert_eq!(Settings::from_json(&deck.to_json()).toolbar_stats, [Stat::Memory, Stat::Storage]);
    assert_eq!(Settings::from_json(&json!({"toolbarStats": ["gpu", "nonsense", "cpu"]})).toolbar_stats, [Stat::Cpu, Stat::Gpu]);
    assert_eq!(Settings::from_json(&json!({"toolbarStats": ["bluetooth", "cpu"]})).toolbar_stats, [Stat::Cpu, Stat::Bluetooth]);
    assert_eq!(Settings::from_json(&json!({"toolbarStats": "cpu"})).toolbar_stats, []);
    assert_eq!(
        (Settings::from_json(&json!({"refreshSeconds": 3})).interval(), Settings::from_json(&json!({"refreshSeconds": 5})).interval()),
        (2, 5)
    );
    assert_eq!(
        (Stat::Storage.widest(), Stat::Bluetooth.title(), Stat::Gpu.icon()),
        ("999 GB", "Bluetooth batteries", "square.3.layers.3d")
    );

    // Keep Awake: an old file's values as written, bounded.
    let awake = AwakeSettings::from_json(&json!({"activateOnLaunch": false, "batteryFloor": 140, "durationMinutes": -5}));
    assert_eq!(
        (awake.activate_on_launch, awake.launch_default_applied, awake.battery_floor, awake.duration_minutes),
        (false, false, 100, 0)
    );
    assert_eq!(AwakeSettings::from_json(&AwakeSettings::default().to_json()), AwakeSettings::default());
}

#[test]
fn the_clocks_are_the_main_one_then_the_pinned_cities_never_the_main_one_twice() {
    let mut settings = Settings {
        clock_time_zone_id: Some("Asia/Kolkata".into()),
        world_time_zone_ids: vec!["America/Los_Angeles".into(), "Asia/Kolkata".into(), "Europe/London".into()],
        ..Default::default()
    };
    let faces = ClockFace::faces(&settings);
    assert_eq!(faces.iter().map(ClockFace::id).collect::<Vec<_>>(), ["Asia/Kolkata", "America/Los_Angeles", "Europe/London"]);
    assert_eq!(faces.iter().map(|face| face.city.as_str()).collect::<Vec<_>>(), ["Kolkata", "Los Angeles", "London"]);
    assert_eq!(faces[0].title, "Kolkata", "a chosen main clock is named by its city alone");

    settings.clock_time_zone_id = None;
    let local = ClockFace::faces(&settings);
    assert_eq!(local[0].id(), crate::zones::local_id());
    assert!(local[0].title.starts_with("Local time · "));

    // Hour and minute in the deck's own form, and never seconds, whatever the deck shows.
    let noon = parse_iso("2026-09-15T07:35:09Z").unwrap() as i64;
    settings.show_seconds = true;
    settings.use_24_hour_clock = false;
    let kolkata = Zone::load("Asia/Kolkata").unwrap();
    let twelve = ClockFace::new(kolkata.clone(), false, &settings);
    assert_eq!((twelve.hour_minute(noon), twelve.time(noon)), ("1:05 PM".into(), "1:05:09 PM".into()));
    settings.use_24_hour_clock = true;
    settings.show_seconds = false;
    let twenty_four = ClockFace::new(kolkata, false, &settings);
    assert_eq!((twenty_four.hour_minute(noon), twenty_four.time(noon)), ("13:05".into(), "13:05".into()));
}

#[test]
fn each_reading_stands_green_amber_or_red() {
    let gb = (1u64 << 30) as f64;
    let limits = Limits::default();
    let mut s = Snapshot::default();
    assert_eq!(s.level(Stat::Cpu, &limits), Level::Unknown, "no reading is no colour");
    assert_eq!(s.value(Stat::Cpu), None);
    s.cpu = Some(30.4);
    assert_eq!((s.level(Stat::Cpu, &limits), s.value(Stat::Cpu)), (Level::Ok, Some("30%".into())));
    s.cpu = Some(75.0);
    assert_eq!(s.level(Stat::Cpu, &limits), Level::Warn);
    s.cpu = Some(95.0);
    assert_eq!(s.level(Stat::Cpu, &limits), Level::Alert);
    s.temperature = Some(96.0);
    assert_eq!((s.level(Stat::Temperature, &limits), s.value(Stat::Temperature)), (Level::Alert, Some("96°".into())));
    s.memory_used = Some(31.0 * gb);
    s.memory_total = 32.0 * gb;
    s.memory_pressure = "Normal".into();
    assert_eq!(s.level(Stat::Memory, &limits), Level::Ok, "memory full of cache is fine: the pressure says so, not the percentage");
    assert_eq!((s.value(Stat::Memory), s.memory_comfort()), (Some("97%".into()), "Comfortable"));
    s.memory_pressure = "Critical".into();
    assert_eq!(s.level(Stat::Memory, &limits), Level::Alert);

    // Storage stands against the headroom kept free and counts nothing reclaimable.
    s.disk_available = Some(40.0 * gb);
    s.disk_free = Some(8.0 * gb);
    assert_eq!(s.level(Stat::Storage, &limits), Level::Alert);
    assert_eq!(s.value(Stat::Storage), Some(crate::headroom::bytes((8.0 * gb) as u64)));
    s.disk_free = Some(15.0 * gb);
    assert_eq!(s.level(Stat::Storage, &limits), Level::Warn);
    s.disk_free = Some(25.0 * gb);
    assert_eq!(s.level(Stat::Storage, &limits), Level::Ok);
    s.disk_free = Some(4.0 * gb);
    assert_eq!(s.level(Stat::Storage, &Limits { minimum_free_disk_gb: 0, ..limits }), Level::Alert, "no headroom kept: 5 GB is still red");
    assert_eq!(
        (s.value(Stat::Bluetooth), s.level(Stat::Bluetooth, &limits)),
        (None, Level::Unknown),
        "the figures are the monitor's, not the snapshot's"
    );
    assert!(Level::Alert > Level::Warn && Level::Warn > Level::Ok && Level::Ok > Level::Unknown);
    s.thermal_state = "Serious".into();
    assert_eq!(
        (s.cooling_description(), Snapshot::default().cooling_description()),
        ("Performance is being limited", "Heat assessment unavailable")
    );
}

#[test]
fn power_fans_network_and_rest() {
    // The battery guard and power-only are independent.
    let mut settings = AwakeSettings::default();
    let low = PowerReading { battery_percent: Some(19), on_battery: true, ..Default::default() };
    assert_eq!(low.prevents_awake(&settings).as_deref(), Some("Awake stopped at the battery limit (19%)."));
    assert_eq!(PowerReading { battery_percent: Some(19), charging: true, ..Default::default() }.prevents_awake(&settings), None);
    settings.battery_floor = 0;
    assert_eq!(PowerReading { battery_percent: Some(0), on_battery: true, ..Default::default() }.prevents_awake(&settings), None);
    settings.only_on_power = true;
    assert!(PowerReading { battery_percent: Some(100), on_battery: true, ..Default::default() }.prevents_awake(&settings).is_some());
    assert!(PowerReading::unavailable().prevents_awake(&settings).is_some());
    assert_eq!(
        (low.label(), PowerReading::default().label(), PowerReading::unavailable().label()),
        ("On battery", "AC power", "Power unavailable")
    );

    // Fan targets must use the live hardware limits, and the lease expires.
    let fan = Fan {
        id: 0,
        name: "Left fan".into(),
        rpm: Some(2500.0),
        minimum: Some(1300.0),
        maximum: Some(5000.0),
        target: Some(2500.0),
        manual: Some(false),
    };
    assert_eq!(fan.percentage(), Some(50.0));
    assert!(fan.validate(2500).is_ok() && fan.validate(0).is_err() && fan.validate(6000).is_err());
    assert!(Fan { id: 12, ..fan.clone() }.validate(2500).is_err());
    let mut lease = FanLease::default();
    lease.claim(0, 100.0);
    lease.claim(1, 101.0);
    assert!(!lease.expired(130.0) && lease.expired(131.0));
    lease.renew(120.0);
    assert!(!lease.expired(149.0));
    lease.release(0);
    assert_eq!(lease.fans.iter().copied().collect::<Vec<_>>(), [1]);
    lease.release(1);
    assert!(lease.deadline.is_none() && !lease.expired(1000.0));

    // Network rates do not spike after a reset or a replaced interface.
    let one = |name: &str, received: u64, sent: u64| HashMap::from([(name.to_string(), (received, sent))]);
    let mut counter = NetworkRateCounter::default();
    assert_eq!(counter.sample(&one("en0", 1000, 500), 10.0), (None, None));
    assert_eq!(counter.sample(&one("en0", 3000, 1500), 12.0), (Some(1000.0), Some(500.0)));
    assert_eq!(counter.sample(&one("en0", 2, 2), 14.0).0, None);
    assert_eq!(counter.sample(&one("en1", 999_999, 999_999), 16.0).0, None);
    assert_eq!(counter.sample(&one("en1", 999_999, 999_999), 16.0).0, None);

    // networkQuality: bits to megabits, and a partial test is no result.
    let result =
        NetworkSpeed::decode(br#"{"dl_throughput":150000000,"ul_throughput":42000000,"base_rtt":12.5,"responsiveness":900}"#).unwrap();
    assert_eq!(result, NetworkSpeed { download_mbps: 150.0, upload_mbps: 42.0, idle_latency_ms: Some(12.5), responsiveness: Some(900.0) });
    assert!(NetworkSpeed::decode(br#"{"dl_throughput":2000}"#).is_err());
    assert!(NetworkSpeed::decode(br#"{"dl_throughput":2000,"ul_throughput":0}"#).is_err());
    assert_eq!(NetworkSpeed::decode(b"not JSON"), Err("The speed test returned an unreadable result.".into()));

    // Rest is suggested only after a long enough stretch and grows with the load.
    assert_eq!(rest_minutes(90.0 * 60.0, Some(0.9)), None, "an hour and a half is not a marathon");
    let (idle, busy) = (rest_minutes(6.0 * 3600.0, Some(0.05)).unwrap(), rest_minutes(6.0 * 3600.0, Some(0.9)).unwrap());
    assert!(busy > idle, "the same hours spent working earns a longer break");
    for hours in [2.0, 5.0, 12.0, 48.0] {
        for load in [0.0, 0.3, 1.0, 4.0] {
            let minutes = rest_minutes(hours * 3600.0, Some(load)).unwrap();
            assert!((15..=60).contains(&minutes) && minutes % 15 == 0, "{hours}h at {load}: {minutes}");
        }
    }
    assert_eq!(rest_minutes(4.0 * 3600.0, None), rest_minutes(4.0 * 3600.0, Some(0.3)));
    assert_eq!(
        [duration(0.0), duration(45.0 * 60.0), duration(2.0 * 3600.0 + 300.0), duration(26.0 * 3600.0), duration(-5.0)],
        ["0m", "45m", "2h 05m", "1d 2h", "0m"]
    );
}

#[test]
fn thermal_averages_use_valid_core_sensors_and_do_not_double_count_aliases() {
    let values: HashMap<&str, f64> = HashMap::from([
        ("TCAD", 95.0),
        ("TC0D", 94.0),
        ("Tp01", 60.0),
        ("Tp05", 80.0),
        ("Tp1h", 70.0),
        ("Tg0f", 85.0),
        ("Tg0j", 75.0),
        ("TB1T", 35.0),
        ("TB2T", f64::NAN),
        ("TH0x", -1.0),
    ]);
    let readings = thermal::read(&thermal::probes("Apple M2 Max"), |key| values.get(key).copied());
    assert_eq!(
        (readings.average(Group::Cpu), readings.average(Group::Gpu), readings.average(Group::Battery)),
        (Some(70.0), Some(80.0), Some(35.0))
    );
    assert_eq!(readings.hottest(Group::Cpu).map(|sensor| sensor.name.as_str()), Some("Performance core 2"));
    assert_eq!(readings.hottest_chip().map(|sensor| sensor.id.as_str()), Some("Tg0f"), "graphics hotter than any core");
    assert_eq!(readings.sensors.iter().filter(|sensor| sensor.name == "CPU package").count(), 1);
    assert!(!readings.sensors.iter().any(|sensor| ["TC0D", "TB2T", "TH0x"].contains(&sensor.id.as_str())));
    for chip in ["Intel Core i9", "Apple M1", "Apple M2 Max", "Apple M3 Max", "Apple M4 Pro", "Apple M5", "Apple M9"] {
        assert!(thermal::probes(chip).iter().map(|probe| probe.keys.len()).sum::<usize>() <= 64, "{chip}");
        assert!(thermal::chip_probes(chip).iter().all(|probe| probe.group != Group::Battery && probe.group != Group::System));
    }
    assert_eq!(thermal::probes("Intel Core i9")[2].keys, ["TC0c", "TC0C"]);
    assert_eq!(thermal::probes("Intel Core i9")[12].keys, ["TCAc", "TCAC"]);
    assert_eq!(thermal::read(&thermal::probes("Apple M2 Max"), |_| None).average(Group::Cpu), None);

    // SMC formats include zero RPM and reject unknown or invalid numbers.
    assert_eq!(thermal::decode_smc("fpe2", &[0x1f, 0x40]), Some(2000.0));
    assert_eq!(thermal::decode_smc("fpe2", &[0, 0]), Some(0.0));
    assert_eq!(thermal::decode_smc("sp78", &[0xff, 0x80]), Some(-0.5));
    assert_eq!(thermal::decode_smc("flt ", &[0, 0, 0xfa, 0x44]), Some(2000.0));
    assert_eq!(thermal::decode_smc("flt ", &[0, 0, 0xc0, 0x7f]), None);
    assert_eq!(thermal::decode_smc("sp78", &[0]), None);
    assert_eq!(thermal::decode_smc("nope", &[1, 2, 3, 4]), None);
    assert_eq!(
        (thermal::decode_smc("ui8 ", &[7]), thermal::decode_smc("ui16", &[1, 0]), thermal::decode_smc("ui32", &[0, 0, 1, 0])),
        (Some(7.0), Some(256.0), Some(256.0))
    );
}

#[test]
fn the_keep_awake_launch_default_is_handed_over_once_and_then_left_alone() {
    let (mut engine, _home) = crate::board::tests::engine("awake-default", false);
    // A fresh state, or a file too old to hold an awake block at all: already the default,
    // nothing to hand over, nothing written.
    assert!(engine.awake_settings().activate_on_launch);
    assert!(!engine.hand_over_awake_default());
    assert!(engine.state.extra.get("settings").and_then(|settings| settings.get("awake")).is_none());

    // A file from before the change: the old default written out, no marker.
    engine.state.extra.insert("settings".into(), json!({"awake": {"activateOnLaunch": false, "keepDisplayAwake": true, "later": "kept"}}));
    assert!(!engine.awake_settings().activate_on_launch && !engine.awake_settings().launch_default_applied, "read as written");
    assert!(engine.hand_over_awake_default(), "this launch is the one that writes it back");
    let awake = engine.awake_settings();
    assert!(awake.activate_on_launch && awake.launch_default_applied);
    assert_eq!(engine.state.extra["settings"]["awake"]["later"], "kept", "a key a newer build wrote stays");

    // What that launch saved, read again: no second hand-over.
    let mut again = Engine::open(engine.data_dir()).unwrap();
    assert!(again.awake_settings().activate_on_launch);
    assert!(!again.hand_over_awake_default(), "once per state file");
    // Turned off afterwards: that is a choice, and every later launch honours it.
    assert!(again.update_awake_settings(|awake| awake.activate_on_launch = false));
    let mut later = Engine::open(engine.data_dir()).unwrap();
    assert!(!later.hand_over_awake_default());
    assert!(!later.awake_settings().activate_on_launch, "unchecking the box is not overruled at the next launch");

    // The deck's settings round trip through the state file too, and a main clock put back to
    // the Mac's own is not left written.
    assert!(later.update_pulse_deck_settings(|deck| {
        deck.enabled = true;
        deck.clock_time_zone_id = Some("Asia/Tokyo".into());
        deck.cooling = CoolingSettings { enabled: true, start_celsius: 40, full_celsius: 41 };
    }));
    assert!(!later.update_pulse_deck_settings(|deck| deck.enabled = true), "nothing changed, nothing written");
    let reopened = Engine::open(engine.data_dir()).unwrap();
    let deck = reopened.pulse_deck_settings();
    assert_eq!(
        (deck.enabled, deck.clock_time_zone_id.as_deref(), deck.cooling.start_celsius, deck.cooling.full_celsius),
        (true, Some("Asia/Tokyo"), 55, 70)
    );
    assert!(reopened.available_main_views().contains(&crate::window::MainView::PulseDeck));
    assert!(later.update_pulse_deck_settings(|deck| deck.clock_time_zone_id = None));
    assert_eq!(Engine::open(engine.data_dir()).unwrap().pulse_deck_settings().clock_time_zone_id, None);
}

use crate::engine::Engine;
