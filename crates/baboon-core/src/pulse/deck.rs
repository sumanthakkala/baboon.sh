//! The Pulse Deck's runtime: one paced reader shared by every surface that shows it, Keep
//! Awake, the speed test, and automatic cooling's loop.
//!
//! Nothing here exists until the deck is enabled in Settings. Sampling follows visibility: a
//! surface says when it is on screen and how often it wants a reading, the fastest wins, and
//! when the last one leaves the worker ends and the reader's baselines are forgotten. History
//! is 90 samples, lives only for this process, and is cleared after a pause so a chart line
//! never bridges a gap.

use super::{AwakeSettings, CoolingCurve, CoolingSettings, Fan, FanChange, NetworkSpeed, PowerReading, Snapshot};
use crate::pulse::thermal::Sensor;
use crate::system::{AwakeDriving, CoolingSample, Reading};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// One point of the charts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub id: u64,
    pub cpu: Option<f64>,
    pub memory: Option<f64>,
    pub download: Option<f64>,
}

pub const HISTORY: usize = 90;

/// What the page reads. `revision` moves only when something a view shows changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeckState {
    pub snapshot: Snapshot,
    pub history: VecDeque<Sample>,
    pub monitoring: bool,
    pub has_sample: bool,
    pub revision: u64,
}

#[derive(Default)]
struct Inner {
    public: DeckState,
    consumers: HashMap<String, i64>,
    thermal_consumers: HashSet<String>,
    sample_request: u64,
    generation: u64,
    sequence: u64,
    stopped: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    wake: Condvar,
    /// Held for a whole read, so a reset always lands after any sample already under way.
    reader: Mutex<Box<dyn Reading>>,
    changed: Box<dyn Fn() + Send + Sync>,
}

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone)]
pub struct Deck {
    shared: Arc<Shared>,
}

impl Deck {
    pub fn new(reader: Box<dyn Reading>) -> Deck {
        Deck::observed(reader, || {})
    }

    /// `changed` is called, off the main thread, after each publication a view would redraw for.
    pub fn observed(reader: Box<dyn Reading>, changed: impl Fn() + Send + Sync + 'static) -> Deck {
        Deck {
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner::default()),
                wake: Condvar::new(),
                reader: Mutex::new(reader),
                changed: Box::new(changed),
            }),
        }
    }

    pub fn state(&self) -> DeckState {
        lock(&self.shared.inner).public.clone()
    }

    pub fn monitoring(&self) -> bool {
        lock(&self.shared.inner).public.monitoring
    }

    /// A surface came on screen or left it, or changed what it wants. Hidden or occluded pages
    /// say `false`: opacity is not a lifecycle.
    pub fn set_visible(&self, visible: bool, consumer: &str, interval: i64, thermal_details: bool) {
        let mut inner = lock(&self.shared.inner);
        if inner.stopped {
            return;
        }
        let had_details = !inner.thermal_consumers.is_empty();
        let previous = inner.consumers.values().copied().min().unwrap_or(5);
        if visible && thermal_details {
            inner.thermal_consumers.insert(consumer.to_string());
        } else {
            inner.thermal_consumers.remove(consumer);
        }
        if visible {
            inner.consumers.insert(consumer.to_string(), if [1, 2, 5].contains(&interval) { interval } else { 2 });
        } else {
            inner.consumers.remove(consumer);
        }
        let active = !inner.consumers.is_empty();
        if active
            && ((!had_details && !inner.thermal_consumers.is_empty()) || inner.consumers.values().copied().min().unwrap_or(5) < previous)
        {
            // Wake the existing worker, keeping one trailing sample if a read is under way:
            // expanding an accordion must not wait through a five-second sleep.
            inner.sample_request += 1;
            self.shared.wake.notify_all();
        }
        if active == inner.public.monitoring {
            return;
        }
        inner.public.monitoring = active;
        inner.public.revision += 1;
        inner.generation += 1;
        self.shared.wake.notify_all();
        if !active {
            // The worker forgets the reader's baselines on its way out.
            return;
        }
        inner.public.history.clear();
        let request = inner.generation;
        drop(inner);
        let shared = self.shared.clone();
        std::thread::spawn(move || work(&shared, request));
    }

    /// The deck was switched off: nothing samples again, whatever a stale view asks.
    pub fn shutdown(&self) {
        let mut inner = lock(&self.shared.inner);
        inner.stopped = true;
        inner.generation += 1;
        inner.consumers.clear();
        inner.thermal_consumers.clear();
        inner.public.monitoring = false;
        inner.public.history.clear();
        inner.public.revision += 1;
        self.shared.wake.notify_all();
    }
}

fn work(shared: &Shared, request: u64) {
    let mut reader = lock(&shared.reader);
    reader.reset();
    loop {
        let (asked, details) = {
            let inner = lock(&shared.inner);
            if inner.generation != request {
                break;
            }
            (inner.sample_request, !inner.thermal_consumers.is_empty())
        };
        let value = reader.sample(details);
        let mut inner = lock(&shared.inner);
        if inner.generation != request || !inner.public.monitoring {
            // Obsolete data from a read that outlived its page is never published.
            break;
        }
        inner.sequence += 1;
        let sample = Sample { id: inner.sequence, cpu: value.cpu, memory: value.memory_percent(), download: value.download_bytes };
        // Publish changed values, not equivalent ones.
        if inner.public.snapshot != value {
            inner.public.snapshot = value;
        }
        inner.public.has_sample = true;
        inner.public.history.push_back(sample);
        while inner.public.history.len() > HISTORY {
            inner.public.history.pop_front();
        }
        inner.public.revision += 1;
        drop(inner);
        (shared.changed)();
        let mut inner = lock(&shared.inner);
        let deadline = std::time::Instant::now() + Duration::from_secs(inner.consumers.values().copied().min().unwrap_or(2).max(1) as u64);
        // Asking for a sample cuts the wait short; ending the worker's ownership ends it.
        while inner.generation == request && inner.sample_request == asked {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            inner = shared.wake.wait_timeout(inner, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
    }
    if !lock(&shared.inner).public.monitoring {
        reader.reset();
    }
}

// MARK: Keep Awake

/// What a run of Keep Awake has come to: when it started, and how busy the Mac was while it was
/// held. The load is the kernel's own average, sampled once a minute, so it covers the whole
/// session rather than only the stretches when the page was on screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AwakeSession {
    pub started_at: f64,
    pub samples: u64,
    total: f64,
    pub peak: f64,
    sampled_at: f64,
}

impl AwakeSession {
    pub fn elapsed(&self, now: f64) -> f64 {
        (now - self.started_at).max(0.0)
    }

    /// 1.0 means every core busy, on average, for as long as this has been running.
    pub fn load(&self) -> Option<f64> {
        (self.samples > 0).then_some(self.total / self.samples as f64)
    }

    fn record(&mut self, load: f64, now: f64) {
        self.samples += 1;
        self.total += load;
        self.peak = self.peak.max(load);
        self.sampled_at = now;
    }
}

/// Keep Awake: the cup in the toolbar. `requested` is what was asked for; `is_active` is
/// whether the Mac is actually held, which a low battery or a refusal from macOS can deny.
///
/// One owner drives it from one thread, so a newer tap is simply the next call: nothing an
/// older one started can publish a filled cup after it. `now` is wall-clock seconds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Awake {
    pub is_active: bool,
    pub requested: bool,
    pub expires_at: Option<f64>,
    pub message: Option<String>,
    /// The run in progress, or none when the Mac is on its normal sleep settings.
    pub session: Option<AwakeSession>,
    settings: AwakeSettings,
}

impl Awake {
    /// At launch: holds the Mac when the setting says so. Every launch, not the first one;
    /// emptying the cup is for this run only.
    pub fn start(&mut self, settings: &AwakeSettings, driver: &mut dyn AwakeDriving, now: f64, load: f64) {
        self.settings = settings.clone();
        if settings.activate_on_launch {
            self.set_enabled(true, None, driver, now, load);
        }
    }

    pub fn configure(&mut self, settings: &AwakeSettings, driver: &mut dyn AwakeDriving, now: f64, load: f64) {
        if self.settings == *settings {
            return;
        }
        self.settings = settings.clone();
        if self.requested {
            self.apply(driver, now, load);
        }
    }

    pub fn toggle(&mut self, driver: &mut dyn AwakeDriving, now: f64, load: f64) {
        self.set_enabled(!self.requested, None, driver, now, load);
    }

    pub fn set_enabled(&mut self, enabled: bool, minutes: Option<i64>, driver: &mut dyn AwakeDriving, now: f64, load: f64) {
        self.requested = enabled;
        self.message = None;
        let duration = minutes.unwrap_or(self.settings.duration_minutes).clamp(0, 10_080);
        self.expires_at = (enabled && duration > 0).then(|| now + (duration * 60) as f64);
        self.apply(driver, now, load);
    }

    /// The power source changed, the Mac woke, or a minute passed: the limit is checked again,
    /// a run that reached its end is finished, and the session's load is sampled.
    pub fn tick(&mut self, driver: &mut dyn AwakeDriving, now: f64, load: f64) {
        if !self.requested {
            return;
        }
        if self.expires_at.is_some_and(|expires| expires <= now) {
            self.set_enabled(false, None, driver, now, load);
            self.message = Some("Awake session finished.".into());
            return;
        }
        self.apply(driver, now, load);
        if let Some(session) = self.session.as_mut().filter(|session| now - session.sampled_at >= 60.0) {
            session.record(load, now);
        }
    }

    /// When `tick` next has something to do by the clock.
    pub fn next_tick(&self, now: f64) -> Option<f64> {
        let minute = self.session.map(|session| session.sampled_at + 60.0);
        [self.expires_at, minute].into_iter().flatten().reduce(f64::min).map(|at| at.max(now))
    }

    /// The app is quitting: the Mac is let go.
    pub fn shutdown(&mut self, driver: &mut dyn AwakeDriving, now: f64) {
        self.set_enabled(false, None, driver, now, 0.0);
    }

    fn apply(&mut self, driver: &mut dyn AwakeDriving, now: f64, load: f64) {
        let power = if self.requested { driver.power() } else { PowerReading::default() };
        let blocked = if self.requested { power.prevents_awake(&self.settings) } else { None };
        let hold = self.requested && blocked.is_none();
        match driver.replace(hold.then_some(self.settings.keep_display_awake), self.expires_at.map(|expires| expires - now)) {
            Ok(()) => {
                self.is_active = hold;
                if let Some(blocked) = blocked {
                    self.requested = false;
                    self.expires_at = None;
                    self.message = Some(blocked);
                }
            }
            Err(error) => {
                self.is_active = false;
                self.requested = false;
                self.expires_at = None;
                self.message = Some(error);
            }
        }
        // A session is the stretch the Mac was actually held awake: it starts when the
        // assertion took and survives every settings change and renewal until the Mac is let
        // go. A changed duration is the same run, not a new one.
        if !self.is_active {
            self.session = None;
        } else if self.session.is_none() {
            let mut session = AwakeSession { started_at: now, samples: 0, total: 0.0, peak: 0.0, sampled_at: now };
            session.record(load, now);
            self.session = Some(session);
        }
    }
}

// MARK: The speed test

/// `networkQuality`, run when asked and never by the page appearing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpeedTest {
    pub running: bool,
    pub result: Option<NetworkSpeed>,
    pub error: Option<String>,
    pub cancelled: bool,
    /// On the uptime clock.
    pub started_at: Option<f64>,
    generation: u64,
    stopped: bool,
}

impl SpeedTest {
    /// The ticket a run's answer must carry, or nothing when one is running or the deck is off.
    pub fn start(&mut self) -> Option<u64> {
        if self.running || self.stopped {
            return None;
        }
        self.running = true;
        self.error = None;
        self.cancelled = false;
        // The clock the readings carry, so the dial can tell the ones taken since.
        self.started_at = Some(crate::system::uptime());
        self.generation += 1;
        Some(self.generation)
    }

    pub fn finish(&mut self, ticket: u64, outcome: Result<NetworkSpeed, String>) {
        if ticket != self.generation || !self.running {
            return;
        }
        self.running = false;
        match outcome {
            Ok(result) => self.result = Some(result),
            Err(error) => self.error = Some(error),
        }
    }

    pub fn cancel(&mut self) {
        if self.running {
            self.generation += 1;
            self.running = false;
            self.cancelled = true;
        }
    }

    pub fn shutdown(&mut self) {
        self.stopped = true;
        self.cancel();
    }

    /// The measurement itself: up to a minute and a half, on the caller's worker.
    #[cfg(target_os = "macos")]
    pub fn measure() -> Result<NetworkSpeed, String> {
        let result = crate::shell::run("/usr/bin/networkQuality", &["-c"], None, Duration::from_secs(90))
            .map_err(|_| "The speed test could not reach its server. Check your connection and try again.".to_string())?;
        if !result.ok() {
            return Err(if result.timed_out {
                "The speed test timed out. Try again on a stable connection."
            } else {
                "The speed test could not reach its server. Check your connection and try again."
            }
            .into());
        }
        if result.stdout.len() > 128 * 1024 {
            return Err("The speed test returned an oversized result.".into());
        }
        NetworkSpeed::decode(result.stdout.as_bytes())
    }

    /// The same, timed here: how fast a file comes from, and goes to, Cloudflare's public speed
    /// test over a few connections at once, each way for a few seconds.
    #[cfg(not(target_os = "macos"))]
    pub fn measure() -> Result<NetworkSpeed, String> {
        super::speed::measure("https://speed.cloudflare.com")
    }
}

// MARK: Automatic cooling

/// The fan helper, as automatic cooling uses it.
pub trait FanControlling {
    /// Whether the helper is installed and answering; asked again when it was not.
    fn ready(&mut self) -> bool;
    fn set(&mut self, fan: &Fan, rpm: i64) -> bool;
    fn release(&mut self, fan: i64) -> bool;
    /// The helper gave every fan back on the way to sleep: nothing is held any more.
    fn forget_held(&mut self);
}

/// Automatic cooling, running while it is on: every few seconds the hottest processor or
/// graphics sensor, then the curve, then the helper. It is the one part of the deck that runs
/// while its page is hidden, by design. The helper's lease means a quit or a crash hands the
/// fans back to macOS within thirty seconds even when nothing here gets to say so.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cooling {
    pub running: bool,
    pub hottest: Option<Sensor>,
    pub engaged: bool,
    pub pressure: bool,
    /// Why it cannot act right now, if it cannot.
    pub blocked: Option<String>,
    settings: CoolingSettings,
    curve: CoolingCurve,
}

impl Cooling {
    /// Seconds between readings.
    pub const INTERVAL: f64 = 3.0;

    /// Settings → Pulse Deck's choice, applied: started, retuned or stopped.
    pub fn configure(&mut self, settings: CoolingSettings, fans: &mut dyn FanControlling) {
        self.settings = settings;
        if settings.enabled {
            self.running = true;
        } else {
            self.stop(fans);
        }
    }

    /// Stops, handing back to macOS whatever it holds.
    pub fn stop(&mut self, fans: &mut dyn FanControlling) {
        self.running = false;
        self.engaged = false;
        for change in self.curve.release_all() {
            fans.release(change.fan);
        }
    }

    /// The Mac woke: the helper restored every fan for sleep, so begin again.
    pub fn woke(&mut self, fans: &mut dyn FanControlling) {
        self.curve = CoolingCurve::default();
        self.engaged = false;
        fans.forget_held();
    }

    /// One reading acted on. `now` is the uptime clock.
    pub fn tick(&mut self, sample: &CoolingSample, pressure: bool, fans: &mut dyn FanControlling, now: f64) -> Vec<FanChange> {
        if !self.settings.enabled {
            return Vec::new();
        }
        if !fans.ready() {
            self.blocked = Some("Fan control isn’t enabled. Enable it in the Fans card for Baboon to turn the fans up.".into());
            return Vec::new();
        }
        if self.hottest != sample.hottest {
            self.hottest = sample.hottest.clone();
        }
        self.pressure = pressure;
        let Some(readings) = sample.fans.as_ref().filter(|fans| !fans.is_empty()) else {
            self.blocked = Some("This Mac has no fans to turn up.".into());
            return Vec::new();
        };
        self.blocked = None;
        let changes = self.curve.step(sample.hottest.as_ref().map(|sensor| sensor.celsius), pressure, readings, &self.settings, now);
        let mut made = Vec::new();
        for change in changes {
            let done = match (change.rpm, readings.iter().find(|fan| fan.id == change.fan)) {
                (Some(rpm), Some(fan)) => fans.set(fan, rpm),
                _ => fans.release(change.fan),
            };
            if done {
                made.push(change);
            } else {
                self.curve.undo(change);
            }
        }
        self.engaged = self.curve.engaged;
        made
    }

    /// The speed automatic cooling holds a fan at, if it holds it.
    pub fn target(&self, fan: i64) -> Option<i64> {
        self.curve.targets.get(&fan).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pulse::thermal::Group;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A reader that takes 80 ms and cannot be interrupted, as a native call under way cannot.
    struct Delayed {
        count: Arc<AtomicUsize>,
        details: Arc<Mutex<Vec<bool>>>,
        resets: Arc<AtomicUsize>,
    }

    impl Reading for Delayed {
        fn reset(&mut self) {
            self.resets.fetch_add(1, Ordering::SeqCst);
        }

        fn sample(&mut self, include_thermal_details: bool) -> Snapshot {
            self.count.fetch_add(1, Ordering::SeqCst);
            lock(&self.details).push(include_thermal_details);
            std::thread::sleep(Duration::from_millis(80));
            Snapshot { cpu: Some(42.0), ..Default::default() }
        }

        fn cooling_sample(&mut self) -> CoolingSample {
            CoolingSample::default()
        }
    }

    struct Probe {
        count: Arc<AtomicUsize>,
        details: Arc<Mutex<Vec<bool>>>,
        resets: Arc<AtomicUsize>,
        published: Arc<AtomicUsize>,
    }

    fn deck() -> (Deck, Probe) {
        let probe = Probe { count: Arc::default(), details: Arc::default(), resets: Arc::default(), published: Arc::default() };
        let published = probe.published.clone();
        let reader = Delayed { count: probe.count.clone(), details: probe.details.clone(), resets: probe.resets.clone() };
        (
            Deck::observed(Box::new(reader), move || {
                published.fetch_add(1, Ordering::SeqCst);
            }),
            probe,
        )
    }

    fn pause(milliseconds: u64) {
        std::thread::sleep(Duration::from_millis(milliseconds));
    }

    /// Waits for what a busy machine may take its time over.
    fn until(what: &str, done: impl Fn() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(30), "waited for {what}");
            pause(5);
        }
    }

    #[test]
    fn monitoring_shares_one_reader_and_discards_results_after_hiding() {
        let (deck, probe) = deck();
        assert!(!deck.monitoring(), "enabling alone does not start sampling");
        deck.set_visible(true, "window", 1, false);
        deck.set_visible(true, "menu", 2, false);
        until("the first reading", || probe.published.load(Ordering::SeqCst) == 1);
        assert_eq!(probe.count.load(Ordering::SeqCst), 1, "two surfaces share the first read");
        let state = deck.state();
        assert_eq!(
            (state.history.len(), state.has_sample, state.snapshot.cpu, probe.published.load(Ordering::SeqCst)),
            (1, true, Some(42.0), 1)
        );
        deck.set_visible(false, "window", 1, false);
        assert!(deck.monitoring());
        deck.set_visible(false, "menu", 2, false);
        assert!(!deck.monitoring());
        until("the baselines to go", || probe.resets.load(Ordering::SeqCst) == 2);
        pause(1100);
        assert_eq!(probe.count.load(Ordering::SeqCst), 1, "hidden pages do no sampling");
        assert_eq!(probe.resets.load(Ordering::SeqCst), 2, "baselines forgotten on the way in and on the way out");
        // Shown and hidden within one read: what that read found is never published.
        deck.set_visible(true, "window", 1, false);
        pause(10);
        deck.set_visible(false, "window", 1, false);
        pause(180);
        assert!(deck.state().history.is_empty(), "obsolete in-flight data cannot publish after detaching");
        // Switched off: a stale retained view cannot restart it.
        deck.shutdown();
        deck.set_visible(true, "window", 1, false);
        assert!(!deck.monitoring());
    }

    #[test]
    fn expanding_temperatures_wakes_a_slow_sampler_at_once() {
        let (deck, probe) = deck();
        deck.set_visible(true, "window", 5, false);
        until("the first reading", || deck.state().history.len() == 1);
        let expanded = std::time::Instant::now();
        deck.set_visible(true, "window", 5, true);
        until("the second reading", || deck.state().history.len() == 2);
        assert!(expanded.elapsed() < Duration::from_secs(4), "at once, not at the next turn");
        assert_eq!(*lock(&probe.details), [false, true], "expansion wakes the existing worker instead of waiting five seconds");
        assert_eq!(deck.state().history.len(), 2, "waking does not discard chart history");
        assert_eq!(probe.resets.load(Ordering::SeqCst), 1, "nor the reader's baselines");
        deck.shutdown();
    }

    #[test]
    fn detailed_thermals_only_follow_an_expanded_visible_consumer() {
        let (deck, probe) = deck();
        deck.set_visible(true, "window", 1, false);
        deck.set_visible(true, "menu", 1, false);
        until("the first reading", || lock(&probe.details).len() == 1 && deck.state().history.len() == 1);
        deck.set_visible(true, "window", 1, true);
        until("the detailed reading", || lock(&probe.details).len() == 2);
        deck.set_visible(false, "window", 1, true);
        until("the menu's reading", || lock(&probe.details).len() == 3);
        assert_eq!(*lock(&probe.details), [false, true, false], "the remaining menu consumer does not keep hidden detailed sensor work");
        deck.shutdown();
    }

    #[derive(Default)]
    struct Driver {
        enabled: bool,
        display: Option<bool>,
        timeout: Option<f64>,
        reading: PowerReading,
        refuse: bool,
    }

    impl AwakeDriving for Driver {
        fn replace(&mut self, display: Option<bool>, timeout: Option<f64>) -> Result<(), String> {
            if self.refuse && display.is_some() {
                return Err("macOS could not enable Keep Awake (-536870212).".into());
            }
            (self.enabled, self.display, self.timeout) = (display.is_some(), display, timeout);
            Ok(())
        }

        fn power(&mut self) -> PowerReading {
            self.reading
        }
    }

    #[test]
    fn every_launch_holds_the_mac_awake_until_the_box_is_unchecked() {
        let mut settings = AwakeSettings::default();
        let launch = |settings: &AwakeSettings| {
            let (mut awake, mut driver) = (Awake::default(), Driver::default());
            awake.start(settings, &mut driver, 0.0, 0.2);
            (awake, driver)
        };
        let (mut first, mut driver) = launch(&settings);
        assert!(first.is_active && driver.enabled && driver.display == Some(true), "the first launch holds it, display included");
        // Emptied by hand: this run only. Tapped again straight away, the last tap is what holds.
        first.toggle(&mut driver, 1.0, 0.2);
        assert!(!first.is_active && !first.requested && !driver.enabled);
        first.toggle(&mut driver, 1.1, 0.2);
        first.toggle(&mut driver, 1.2, 0.2);
        assert!(!first.is_active && !driver.enabled, "fast taps cannot leave an obsolete filled cup");
        assert!(launch(&settings).0.is_active, "and the next launch holds it again");
        settings.activate_on_launch = false;
        assert!(!launch(&settings).0.is_active, "the one way to keep it off");
        // The display is let sleep when the setting says so, and a settings change re-applies.
        settings.activate_on_launch = true;
        let (mut awake, mut driver) = launch(&settings);
        awake.configure(&AwakeSettings { keep_display_awake: false, ..settings.clone() }, &mut driver, 5.0, 0.2);
        assert_eq!(driver.display, Some(false));
        awake.shutdown(&mut driver, 6.0);
        assert!(!driver.enabled && !awake.is_active);
    }

    #[test]
    fn a_battery_refusal_does_not_claim_active_and_a_session_spans_the_whole_run() {
        let mut driver =
            Driver { reading: PowerReading { battery_percent: Some(10), on_battery: true, ..Default::default() }, ..Default::default() };
        let mut awake = Awake::default();
        awake.start(&AwakeSettings { activate_on_launch: false, ..Default::default() }, &mut driver, 0.0, 0.0);
        awake.set_enabled(true, None, &mut driver, 0.0, 0.1);
        assert!(!awake.is_active && !awake.requested && !driver.enabled);
        assert_eq!(awake.message.as_deref(), Some("Awake stopped at the battery limit (10%)."));
        assert_eq!(awake.session, None);
        driver.reading = PowerReading::default();
        awake.set_enabled(true, None, &mut driver, 10.0, 0.5);
        assert!(awake.is_active && awake.message.is_none());
        let started = awake.session.unwrap();
        assert_eq!(
            (started.started_at, started.samples, started.load()),
            (10.0, 1, Some(0.5)),
            "the load is sampled as the session opens, not a minute later"
        );

        // A new duration is the same run; macOS is told when to let go.
        awake.set_enabled(true, Some(120), &mut driver, 20.0, 0.5);
        assert_eq!(awake.session.map(|session| session.started_at), Some(10.0), "a new duration does not restart the stopwatch");
        assert_eq!((awake.expires_at, driver.timeout), (Some(20.0 + 7200.0), Some(7200.0)));
        // A minute on: the load is sampled again, and not before.
        awake.tick(&mut driver, 40.0, 0.9);
        assert_eq!(awake.session.map(|session| session.samples), Some(1));
        assert_eq!(awake.next_tick(40.0), Some(70.0));
        awake.tick(&mut driver, 71.0, 0.9);
        let session = awake.session.unwrap();
        assert_eq!((session.samples, session.load(), session.peak, session.elapsed(71.0)), (2, Some(0.7), 0.9, 61.0));
        // The battery runs down mid-run: let go, and said so.
        driver.reading = PowerReading { battery_percent: Some(20), on_battery: true, ..Default::default() };
        awake.tick(&mut driver, 100.0, 0.9);
        assert!(!awake.is_active && !driver.enabled && awake.session.is_none());
        assert_eq!(awake.message.as_deref(), Some("Awake stopped at the battery limit (20%)."));
        // A run that reaches its end finishes by itself.
        driver.reading = PowerReading::default();
        awake.set_enabled(true, Some(1), &mut driver, 200.0, 0.1);
        awake.tick(&mut driver, 259.0, 0.1);
        assert!(awake.is_active);
        awake.tick(&mut driver, 260.0, 0.1);
        assert!(!awake.is_active && !awake.requested && awake.session.is_none());
        assert_eq!(awake.message.as_deref(), Some("Awake session finished."));
        assert_eq!(awake.next_tick(261.0), None);
        // macOS refusing is told in its own words and claims nothing.
        driver.refuse = true;
        awake.set_enabled(true, None, &mut driver, 300.0, 0.1);
        assert!(!awake.is_active && !awake.requested);
        assert_eq!(awake.message.as_deref(), Some("macOS could not enable Keep Awake (-536870212)."));
    }

    #[test]
    fn a_speed_test_answers_only_the_run_that_is_current() {
        let mut test = SpeedTest::default();
        let first = test.start().unwrap();
        assert_eq!(test.start(), None, "one at a time");
        test.cancel();
        assert!(test.cancelled && !test.running);
        let speed = NetworkSpeed { download_mbps: 150.0, upload_mbps: 42.0, idle_latency_ms: None, responsiveness: None };
        test.finish(first, Ok(speed));
        assert_eq!(test.result, None, "a cancelled run's answer is dropped");
        let second = test.start().unwrap();
        assert!(!test.cancelled && test.running);
        test.finish(second, Ok(speed));
        assert_eq!((test.result, test.running), (Some(speed), false));
        let third = test.start().unwrap();
        test.finish(third, Err("The speed test timed out. Try again on a stable connection.".into()));
        assert_eq!(
            (test.error.as_deref(), test.result),
            (Some("The speed test timed out. Try again on a stable connection."), Some(speed))
        );
        test.shutdown();
        assert_eq!(test.start(), None);
        let mut timed = SpeedTest::default();
        timed.start();
        let since = crate::system::uptime() - timed.started_at.unwrap();
        assert!((0.0..60.0).contains(&since), "a reading taken now is one taken after the test began: {since}");
    }

    #[derive(Default)]
    struct Helper {
        ready: bool,
        refuse: bool,
        set: Vec<(i64, i64)>,
        released: Vec<i64>,
        forgotten: usize,
    }

    impl FanControlling for Helper {
        fn ready(&mut self) -> bool {
            self.ready
        }

        fn set(&mut self, fan: &Fan, rpm: i64) -> bool {
            self.set.push((fan.id, rpm));
            !self.refuse
        }

        fn release(&mut self, fan: i64) -> bool {
            self.released.push(fan);
            true
        }

        fn forget_held(&mut self) {
            self.forgotten += 1;
        }
    }

    #[test]
    fn automatic_cooling_follows_the_hottest_sensor_through_the_helper() {
        let fans: Vec<Fan> = (0..2)
            .map(|id| Fan {
                id,
                name: format!("Fan {id}"),
                rpm: Some(1200.0),
                minimum: Some(1200.0),
                maximum: Some(6000.0),
                target: None,
                manual: Some(false),
            })
            .collect();
        let at = |celsius: f64| CoolingSample {
            hottest: Some(Sensor {
                id: "Tp01".into(),
                name: "Performance core 1".into(),
                group: Group::Cpu,
                celsius,
                included_in_average: true,
            }),
            fans: Some(fans.clone()),
        };
        let on = CoolingSettings { enabled: true, start_celsius: 75, full_celsius: 95 };
        let mut helper = Helper::default();
        let mut cooling = Cooling::default();
        assert_eq!(cooling.tick(&at(99.0), false, &mut helper, 0.0), [], "off: nothing is read into it");
        cooling.configure(on, &mut helper);
        assert!(cooling.running);
        // The helper is not there: said so, and no fan is asked for.
        assert_eq!(cooling.tick(&at(99.0), false, &mut helper, 0.0), []);
        assert_eq!(
            cooling.blocked.as_deref(),
            Some("Fan control isn’t enabled. Enable it in the Fans card for Baboon to turn the fans up.")
        );
        helper.ready = true;
        assert_eq!(cooling.tick(&CoolingSample::default(), false, &mut helper, 0.0), []);
        assert_eq!(cooling.blocked.as_deref(), Some("This Mac has no fans to turn up."));

        assert_eq!(cooling.tick(&at(70.0), false, &mut helper, 3.0), []);
        assert!(cooling.blocked.is_none() && !cooling.engaged && cooling.hottest.as_ref().map(|sensor| sensor.celsius) == Some(70.0));
        assert_eq!(cooling.tick(&at(85.0), false, &mut helper, 6.0).len(), 2);
        assert_eq!((helper.set.clone(), cooling.engaged, cooling.target(0)), (vec![(0, 3600), (1, 3600)], true, Some(3600)));
        // Thermal pressure: full speed at once.
        cooling.tick(&at(85.0), true, &mut helper, 9.0);
        assert_eq!((cooling.target(1), cooling.pressure), (Some(6000), true));
        // The Mac slept and woke: the helper gave the fans back, so they are asked for again.
        cooling.woke(&mut helper);
        assert_eq!((helper.forgotten, cooling.engaged, cooling.target(0)), (1, false, None));
        assert_eq!(cooling.tick(&at(85.0), false, &mut helper, 12.0).len(), 2);
        // A change the helper refuses is not recorded, and is asked again at the next reading.
        helper.refuse = true;
        helper.set.clear();
        assert_eq!(cooling.tick(&at(95.0), false, &mut helper, 15.0), []);
        assert_eq!(cooling.target(0), None);
        helper.refuse = false;
        assert_eq!(cooling.tick(&at(95.0), false, &mut helper, 18.0).len(), 2);
        assert_eq!(cooling.target(0), Some(6000));
        // Turned off in Settings: every held fan goes back to macOS.
        cooling.configure(CoolingSettings { enabled: false, ..on }, &mut helper);
        assert_eq!((helper.released.clone(), cooling.running, cooling.engaged, cooling.target(0)), (vec![0, 1], false, false, None));
    }
}
