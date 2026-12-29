//! Fan control's one owner. Every call on `FanControl` can wait on the helper or on the
//! registration daemon, and automatic cooling has to go on while the page is hidden, so a
//! thread of its own holds both: it takes what the Fans card asks, keeps the helper's lease
//! alive, reads the chip every three seconds while automatic cooling is on, and publishes a
//! value the card draws from. Nothing here is ever on the window's thread.
//!
//! A click shows at once: `ask` marks the state busy (and which fan) before the thread has
//! even woken, and the thread clears it with whatever the helper decided.
//!
//! Sleep is noticed without an observer: the uptime clock stops while the Mac sleeps and the
//! wall clock does not, so a turn of the loop where the two disagree by more than a few
//! seconds came after a wake — the helper gave every fan back on the way down.

use super::deck::Cooling;
use super::fans::{Availability, CoolingFans, FanControl};
use super::thermal::Sensor;
use super::{CoolingSettings, Fan};
use crate::system::CoolingSample;
use std::collections::BTreeMap;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// Whether the helper is still there; `force` is the user asking.
    Refresh {
        force: bool,
    },
    Enable,
    Apply(Fan, i64),
    /// One fan, or all of them, back to macOS.
    Automatic(Option<i64>),
    Disable,
    /// Opens System Settings where the helper is allowed.
    OpenApproval,
    Cooling(CoolingSettings),
}

/// What automatic cooling is doing, for the card.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoolingView {
    pub running: bool,
    pub engaged: bool,
    pub pressure: bool,
    pub hottest: Option<Sensor>,
    pub blocked: Option<String>,
    /// The speed it holds each fan at.
    pub targets: BTreeMap<i64, i64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FansState {
    pub availability: Availability,
    pub error: Option<String>,
    /// The speeds held by hand, by fan.
    pub manual_targets: BTreeMap<i64, i64>,
    /// A change is with the helper; the controls wait.
    pub busy: bool,
    /// The fan being changed, when it is one fan.
    pub changing_fan: Option<i64>,
    /// A look at the registration is under way.
    pub probing: bool,
    pub cooling: CoolingView,
    /// Moves whenever anything above did.
    pub revision: u64,
}

/// How the thread reads this Mac. Real clocks and sensors in the app; made up under test.
pub struct Senses {
    /// Seconds that stop while the Mac sleeps: what leases and intervals are measured on.
    pub uptime: fn() -> f64,
    /// Seconds that do not.
    pub wall: fn() -> f64,
    pub under_pressure: fn() -> bool,
    /// The hottest chip sensor and the fans; asked only while automatic cooling is on.
    pub sample: Box<dyn FnMut() -> CoolingSample + Send>,
    /// Opens System Settings for the approval. Nothing under test.
    pub open_approval: Option<fn()>,
}

pub struct FanWorker {
    asks: Option<Sender<Ask>>,
    state: Arc<Mutex<FansState>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Seconds the two clocks may drift apart in one turn before it counts as a sleep.
const SLEPT: f64 = 5.0;

impl FanWorker {
    pub fn start(control: FanControl, senses: Senses) -> FanWorker {
        let state = Arc::new(Mutex::new(FansState { availability: control.availability, ..FansState::default() }));
        let (asks, incoming) = channel::<Ask>();
        let shared = state.clone();
        let thread = std::thread::Builder::new()
            .name("baboon-fans".into())
            .spawn(move || {
                let mut owner = Owner { control, cooling: Cooling::default(), senses, state: shared, next_cooling: 0.0 };
                let mut seen = ((owner.senses.uptime)(), (owner.senses.wall)());
                loop {
                    let now = (owner.senses.uptime)();
                    let cooling_due = owner.cooling.running.then_some(owner.next_cooling);
                    let due = [owner.control.next_heartbeat(), cooling_due].into_iter().flatten().fold(f64::INFINITY, f64::min);
                    // With nothing due the thread sleeps until it is asked something.
                    let wait =
                        if due.is_finite() { Duration::from_secs_f64((due - now).clamp(0.0, 30.0)) } else { Duration::from_secs(3600) };
                    let asked = match incoming.recv_timeout(wait) {
                        Ok(ask) => Some(ask),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                    let turn = ((owner.senses.uptime)(), (owner.senses.wall)());
                    if (turn.1 - seen.1) - (turn.0 - seen.0) > SLEPT {
                        owner.woke();
                    }
                    seen = turn;
                    if let Some(ask) = asked {
                        owner.answer(ask);
                    }
                    owner.pass();
                    owner.publish(true);
                }
                // The app is leaving: the helper restores at once when its connection goes.
                owner.control.shutdown();
            })
            .ok();
        FanWorker { asks: Some(asks), state, thread }
    }

    pub fn state(&self) -> FansState {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    pub fn revision(&self) -> u64 {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).revision
    }

    /// Hands a request to the owner, and says how the state stands with it asked: "busy", even if
    /// the helper has answered by the time the caller looks.
    pub fn ask(&self, ask: Ask) -> FansState {
        let asked = {
            let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            match &ask {
                Ask::Refresh { .. } => state.probing = true,
                Ask::Apply(fan, _) => {
                    state.busy = true;
                    state.changing_fan = Some(fan.id);
                }
                Ask::Automatic(fan) => {
                    state.busy = true;
                    state.changing_fan = *fan;
                }
                Ask::Enable | Ask::Disable => {
                    state.busy = true;
                    state.changing_fan = None;
                }
                Ask::OpenApproval | Ask::Cooling(_) => {}
            }
            state.revision += 1;
            state.clone()
        };
        if let Some(asks) = &self.asks {
            let _ = asks.send(ask);
        }
        asked
    }

    /// Stops the thread: fan control is shut down before the app is gone.
    pub fn shutdown(&mut self) {
        self.asks = None;
        let Some(thread) = self.thread.take() else { return };
        // An idle owner leaves at once. One still waiting on the helper is not waited for
        // beyond a moment: the process ending closes the connection, and the helper gives the
        // fans back on that alone.
        for _ in 0..200 {
            if thread.is_finished() {
                let _ = thread.join();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for FanWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Owner {
    control: FanControl,
    cooling: Cooling,
    senses: Senses,
    state: Arc<Mutex<FansState>>,
    next_cooling: f64,
}

impl Owner {
    fn answer(&mut self, ask: Ask) {
        let now = (self.senses.uptime)();
        match ask {
            Ask::Refresh { force } => self.control.refresh_availability(force, now),
            Ask::Enable => {
                if self.control.enable(now) {
                    if let Some(open) = self.senses.open_approval {
                        open();
                    }
                }
            }
            Ask::Apply(fan, rpm) => {
                // While automatic cooling is on, it owns the fans.
                if !self.cooling.running {
                    self.control.apply(&fan, rpm, now);
                }
            }
            Ask::Automatic(fan) => self.control.automatic(fan),
            Ask::Disable => {
                let mut fans = CoolingFans { control: &mut self.control, now };
                self.cooling.stop(&mut fans);
                self.control.disable();
            }
            Ask::OpenApproval => {
                if let Some(open) = self.senses.open_approval {
                    open();
                }
            }
            Ask::Cooling(settings) => {
                let was = self.cooling.running;
                let mut fans = CoolingFans { control: &mut self.control, now };
                self.cooling.configure(settings, &mut fans);
                if self.cooling.running && !was {
                    // Starting takes over: what was held by hand goes back first.
                    if !self.control.manual_targets.is_empty() {
                        self.control.automatic(None);
                    }
                    self.next_cooling = now;
                }
            }
        }
    }

    /// What time alone calls for: the lease's ping, and automatic cooling's reading.
    fn pass(&mut self) {
        let now = (self.senses.uptime)();
        self.control.heartbeat(now);
        if self.cooling.running && now >= self.next_cooling {
            let sample = (self.senses.sample)();
            let pressure = (self.senses.under_pressure)();
            let mut fans = CoolingFans { control: &mut self.control, now };
            self.cooling.tick(&sample, pressure, &mut fans, now);
            self.next_cooling = now + Cooling::INTERVAL;
        }
    }

    fn woke(&mut self) {
        let now = (self.senses.uptime)();
        let mut fans = CoolingFans { control: &mut self.control, now };
        self.cooling.woke(&mut fans);
        self.next_cooling = now;
    }

    fn publish(&mut self, settled: bool) {
        let fans = (0..10).filter_map(|fan| self.cooling.target(fan).map(|rpm| (fan, rpm))).collect();
        let cooling = CoolingView {
            running: self.cooling.running,
            engaged: self.cooling.engaged,
            pressure: self.cooling.pressure,
            hottest: self.cooling.hottest.clone(),
            blocked: self.cooling.blocked.clone(),
            targets: fans,
        };
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let next = FansState {
            availability: self.control.availability,
            error: self.control.error.clone(),
            manual_targets: self.control.manual_targets.clone(),
            busy: state.busy && !settled,
            changing_fan: if settled { None } else { state.changing_fan },
            probing: state.probing && !settled,
            cooling,
            revision: state.revision,
        };
        // Publish changed values only: nothing redraws for an identical turn.
        if next != *state {
            *state = FansState { revision: state.revision + 1, ..next };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pulse::fans::{Command, Registering, SendError, Sending, Status};
    use crate::pulse::thermal::Group;

    /// A helper that only writes down what it was sent.
    #[derive(Clone, Default)]
    struct Sent(Arc<Mutex<Vec<Command>>>);

    impl Sending for Sent {
        fn send(&mut self, command: Command) -> Result<(), SendError> {
            self.0.lock().unwrap().push(command);
            match command {
                Command::Set(_, 1234) => {
                    Err(SendError::Rejected("Your Mac is under thermal pressure. Keep automatic cooling enabled.".into()))
                }
                _ => Ok(()),
            }
        }

        fn disconnect(&mut self) {}
    }

    struct Registered;

    impl Registering for Registered {
        fn status(&mut self) -> Option<Status> {
            Some(Status::Enabled)
        }

        fn register(&mut self) -> Option<String> {
            None
        }

        fn unregister(&mut self) -> Result<(), String> {
            Ok(())
        }
    }

    fn fan(id: i64) -> Fan {
        Fan {
            id,
            name: format!("Fan {}", id + 1),
            rpm: Some(2000.0),
            minimum: Some(1200.0),
            maximum: Some(6000.0),
            target: None,
            manual: Some(false),
        }
    }

    fn calm() -> bool {
        false
    }

    fn worker(sent: &Sent, celsius: f64) -> FanWorker {
        let mut control = FanControl::new(Box::new(sent.clone()), Box::new(Registered), Availability::NotEnabled);
        control.settle_pause = Duration::ZERO;
        let sample = move || CoolingSample {
            hottest: Some(Sensor {
                id: "Tp01".into(),
                name: "Performance core".into(),
                group: Group::Cpu,
                celsius,
                included_in_average: true,
            }),
            fans: Some(vec![fan(0), fan(1)]),
        };
        FanWorker::start(
            control,
            Senses {
                uptime: crate::system::uptime,
                wall: crate::time::now_seconds,
                under_pressure: calm,
                sample: Box::new(sample),
                open_approval: None,
            },
        )
    }

    fn until(worker: &FanWorker, what: &str, done: impl Fn(&FansState) -> bool) -> FansState {
        for _ in 0..600 {
            let state = worker.state();
            if done(&state) {
                return state;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("waited for {what}: {:?}", worker.state());
    }

    #[test]
    fn a_click_reads_busy_at_once_and_settles_on_what_the_helper_decided() {
        let sent = Sent::default();
        let mut worker = worker(&sent, 40.0);
        assert!(worker.ask(Ask::Refresh { force: true }).probing, "before the thread has answered");
        until(&worker, "the helper", |state| state.availability == Availability::Ready && !state.probing);

        let at_once = worker.ask(Ask::Apply(fan(1), 3000));
        assert!(at_once.busy && at_once.changing_fan == Some(1));
        let held = until(&worker, "the speed", |state| !state.busy);
        assert_eq!((held.manual_targets.get(&1), held.changing_fan, held.error.clone()), (Some(&3000), None, None));

        // A refusal: the helper's words on the card, the controls ready again, nothing held.
        worker.ask(Ask::Apply(fan(0), 1234));
        let refused = until(&worker, "the refusal", |state| !state.busy && state.error.is_some());
        assert!(refused.error.as_deref().is_some_and(|error| error.contains("thermal pressure")), "{refused:?}");
        assert_eq!(refused.availability, Availability::Ready);

        worker.ask(Ask::Apply(fan(0), 2500));
        until(&worker, "the second speed", |state| !state.busy && state.manual_targets.contains_key(&0));
        worker.ask(Ask::Automatic(None));
        until(&worker, "auto", |state| !state.busy && state.manual_targets.is_empty());
        let revision = worker.revision();
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(worker.revision(), revision, "an idle owner publishes nothing");
        worker.shutdown();
        assert!(sent.0.lock().unwrap().contains(&Command::Set(1, 3000)));
    }

    #[test]
    fn automatic_cooling_runs_on_the_owner_and_takes_the_fans_from_the_hand() {
        let sent = Sent::default();
        let mut worker = worker(&sent, 96.0);
        worker.ask(Ask::Refresh { force: true });
        until(&worker, "the helper", |state| state.availability == Availability::Ready && !state.probing);
        worker.ask(Ask::Apply(fan(0), 2000));
        until(&worker, "the hand's speed", |state| state.manual_targets.contains_key(&0) && !state.busy);

        // On, with the chip past the full-speed temperature: the hand's speed goes back and
        // both fans are held at their maximum.
        worker.ask(Ask::Cooling(CoolingSettings { enabled: true, start_celsius: 75, full_celsius: 92 }));
        let cooling = until(&worker, "cooling to engage", |state| state.cooling.engaged && state.cooling.targets.len() == 2);
        assert!(cooling.cooling.running && cooling.cooling.blocked.is_none());
        assert_eq!(cooling.cooling.targets, BTreeMap::from([(0, 6000), (1, 6000)]));
        assert_eq!(cooling.cooling.hottest.as_ref().map(|sensor| sensor.celsius), Some(96.0));
        // A speed by hand is not taken while it runs.
        worker.ask(Ask::Apply(fan(0), 2000));
        until(&worker, "the refusal to settle", |state| !state.busy);
        assert!(!sent.0.lock().unwrap().iter().skip(3).any(|command| *command == Command::Set(0, 2000)));

        // Off: everything it held goes back to macOS.
        worker.ask(Ask::Cooling(CoolingSettings { enabled: false, start_celsius: 75, full_celsius: 92 }));
        let stopped = until(&worker, "cooling to stop", |state| !state.cooling.running && state.cooling.targets.is_empty());
        assert!(!stopped.cooling.engaged);
        worker.shutdown();
        let commands = sent.0.lock().unwrap().clone();
        assert!(commands.contains(&Command::Set(0, 6000)) && commands.contains(&Command::Set(1, 6000)), "{commands:?}");
        assert!(commands.iter().filter(|command| matches!(command, Command::Automatic(_) | Command::Restore)).count() >= 2, "{commands:?}");
    }
}
