//! Fan control as the Fans card and automatic cooling drive it: whether the privileged helper
//! is there, a speed set by hand, handing fans back to macOS, and the repair of a registration
//! that reads "enabled" while its helper cannot answer.
//!
//! The helper is a separate signed process behind an authenticated connection with a lease
//! that expires: nothing here can leave a fan held after the app is gone. This type is driven
//! by one owner off the main thread (every call here can wait on the helper or on the
//! registration daemon), so a click is never lost behind a background check.

use super::deck::FanControlling;
use super::Fan;
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Ping,
    Set(i64, i64),
    Automatic(i64),
    Restore,
}

/// A replied rejection is different from a broken connection: after a rejected setting the
/// controls stay usable once the helper confirms it restored automatic cooling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    Rejected(String),
    Failed(String),
}

impl SendError {
    pub fn message(&self) -> &str {
        match self {
            SendError::Rejected(message) | SendError::Failed(message) => message,
        }
    }
}

/// The connection to the helper.
pub trait Sending {
    fn send(&mut self, command: Command) -> Result<(), SendError>;
    fn disconnect(&mut self);
    fn shutdown(&mut self) {
        self.disconnect();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Enabled,
    RequiresApproval,
    NotRegistered,
    NotFound,
}

/// Where the helper's registration lives. No status at all means this copy of the app cannot
/// use fan control (an unsigned or renamed build), which is different from "not registered".
pub trait Registering {
    fn status(&mut self) -> Option<Status>;
    /// The failure to show, or nothing for success.
    fn register(&mut self) -> Option<String>;
    fn unregister(&mut self) -> Result<(), String>;
    /// Whether the helper's launchd plist is in the app's bundle. macOS answers `NotFound` both
    /// for a plist that is missing and for one that is there but was never registered (measured
    /// on a fresh install, 2026-12-22), so this is what tells "not set up yet" from "gone".
    fn bundled(&self) -> bool {
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Availability {
    #[default]
    NotEnabled,
    NeedsApproval,
    Ready,
    Unavailable,
    UnsupportedBuild,
}

/// Seconds a background check's answer stands: the helper's own lease already reports a lost
/// connection, and the check is a blocking round trip.
pub const FRESHNESS: f64 = 30.0;
/// Seconds between the pings that keep the lease alive while a fan is held.
pub const HEARTBEAT: f64 = 10.0;

pub struct FanControl {
    pub availability: Availability,
    pub error: Option<String>,
    /// The speeds this app holds fans at, by fan.
    pub manual_targets: BTreeMap<i64, i64>,
    client: Box<dyn Sending + Send>,
    service: Box<dyn Registering + Send>,
    stopped: bool,
    last_probe: Option<f64>,
    /// Whether this launch has already rewritten a registration that would not answer.
    repaired: bool,
    next_heartbeat: Option<f64>,
    /// The wait between looks at a registration being written; a test waits no time.
    pub settle_pause: Duration,
}

const UNREACHABLE: &str = "Baboon couldn’t reach the fan helper. Reconnect installs it again; if that doesn’t take, allow Baboon.sh in System Settings → General → Login Items & Extensions.";

impl FanControl {
    pub fn new(client: Box<dyn Sending + Send>, service: Box<dyn Registering + Send>, availability: Availability) -> FanControl {
        FanControl {
            availability,
            error: None,
            manual_targets: BTreeMap::new(),
            client,
            service,
            stopped: false,
            last_probe: None,
            repaired: false,
            next_heartbeat: None,
            settle_pause: Duration::from_millis(250),
        }
    }

    /// Whether the helper is still there. `force` is the user asking (Reconnect, Check again);
    /// everything else respects the freshness window. `now` is the uptime clock.
    pub fn refresh_availability(&mut self, force: bool, now: f64) {
        if self.stopped || (!force && self.last_probe.is_some_and(|at| now - at <= FRESHNESS)) {
            return;
        }
        self.last_probe = Some(now);
        let Some(status) = self.service.status() else {
            self.availability = Availability::UnsupportedBuild;
            return;
        };
        match status {
            Status::Enabled => match self.client.send(Command::Ping) {
                Ok(()) => {
                    self.availability = Availability::Ready;
                    self.error = None;
                    if self.manual_targets.is_empty() {
                        self.client.disconnect();
                    }
                }
                Err(_) => {
                    if self.repair_registration(force) {
                        return;
                    }
                    self.error = Some(UNREACHABLE.into());
                    self.abandon_control();
                }
            },
            Status::RequiresApproval => self.availability = Availability::NeedsApproval,
            Status::NotRegistered => self.availability = Availability::NotEnabled,
            // A first install reads as NotFound until Enable registers it: that is "not set up",
            // and saying "disconnected by an update" there sent people to Reconnect, which
            // registers nothing.
            Status::NotFound if self.service.bundled() => self.availability = Availability::NotEnabled,
            Status::NotFound => self.availability = Availability::Unavailable,
        }
    }

    /// A registration that is enabled and unreachable.
    ///
    /// Replacing the app's bundle leaves the record macOS keeps for the helper describing the
    /// bundle that used to be there, so launchd kills the new helper the moment it starts while
    /// the registration still reads as enabled. Writing the record again for the bundle that is
    /// actually here is the repair: once per launch on a background check, and always when the
    /// user asks. True when it settled the state itself.
    fn repair_registration(&mut self, force: bool) -> bool {
        if !force && self.repaired {
            return false;
        }
        self.repaired = true;
        self.client.disconnect();
        if self.reachable() {
            return true;
        }
        // Register first: it keeps the approval the user already gave. Only when the record
        // survives that unchanged is it worth taking it down and putting it back.
        let _ = self.service.register();
        self.settled(|status| status != Some(Status::NotRegistered));
        if self.reachable() {
            return true;
        }
        let _ = self.service.unregister();
        // The daemon answers before it has finished: let each half settle, then say where it
        // ended up.
        self.settled(|status| status == Some(Status::NotRegistered));
        if let Some(failure) = self.service.register() {
            self.error = Some(failure);
            self.abandon_control();
            return true;
        }
        self.settled(|status| status != Some(Status::NotRegistered));
        if self.reachable() {
            return true;
        }
        // Two different endings. The record went and would not come back: a setup the user can
        // redo, so say which button. Or the record is there and the helper still will not
        // answer, which is the caller's sentence to write.
        if self.service.status() != Some(Status::NotRegistered) {
            return false;
        }
        self.availability = Availability::NotEnabled;
        self.error = Some("Fan control was set up by the copy of Baboon this one replaced, so macOS stopped its helper and its registration has been cleared. Choose Enable fan control to set it up again.".into());
        self.manual_targets.clear();
        self.next_heartbeat = None;
        true
    }

    /// Looks at the registration until it reads the way `matches` wants: bounded to twelve
    /// looks, a daemon record being written and not a person waiting.
    fn settled(&mut self, matches: impl Fn(Option<Status>) -> bool) -> bool {
        for _ in 0..12 {
            if self.stopped {
                return false;
            }
            if matches(self.service.status()) {
                return true;
            }
            std::thread::sleep(self.settle_pause);
        }
        false
    }

    /// Where the registration stands and, if it claims to be enabled, whether the helper
    /// answers. Publishes what it found; false means still out of reach.
    fn reachable(&mut self) -> bool {
        let Some(status) = self.service.status() else {
            self.availability = Availability::UnsupportedBuild;
            return true;
        };
        match status {
            Status::Enabled => match self.client.send(Command::Ping) {
                Ok(()) => {
                    self.availability = Availability::Ready;
                    self.error = None;
                    if self.manual_targets.is_empty() {
                        self.client.disconnect();
                    }
                    true
                }
                Err(_) => {
                    self.client.disconnect();
                    false
                }
            },
            Status::RequiresApproval => {
                self.availability = Availability::NeedsApproval;
                self.error = None;
                true
            }
            Status::NotRegistered | Status::NotFound => false,
        }
    }

    /// Enable fan control: registers the helper. True when the user must now approve it in
    /// System Settings, which the caller opens.
    pub fn enable(&mut self, now: f64) -> bool {
        if self.stopped {
            return false;
        }
        self.error = self.service.register();
        let failure = self.error.clone();
        self.refresh_availability(true, now);
        if self.error.is_none() {
            self.error = failure;
        }
        self.availability == Availability::NeedsApproval
    }

    /// A speed set by hand.
    pub fn apply(&mut self, fan: &Fan, rpm: i64, now: f64) {
        if self.stopped {
            return;
        }
        // A click is never thrown away in silence: if the helper is not there, say so.
        if self.availability != Availability::Ready {
            self.error = Some("Fan control isn’t connected. Enable it below, then set a speed.".into());
            return;
        }
        if let Err(invalid) = fan.validate(rpm) {
            self.error = Some(invalid);
            return;
        }
        self.error = None;
        match self.client.send(Command::Set(fan.id, rpm)) {
            Ok(()) => {
                self.manual_targets.insert(fan.id, rpm);
                self.keep_lease_alive(now);
            }
            Err(SendError::Rejected(message)) => {
                self.error = Some(message);
                match self.client.send(Command::Restore) {
                    Ok(()) => {
                        // A rejected setting does not mean registering the helper again: the
                        // controls stay, ready to retry.
                        self.manual_targets.clear();
                        self.next_heartbeat = None;
                        self.client.disconnect();
                    }
                    Err(_) => self.abandon_control(),
                }
            }
            Err(SendError::Failed(message)) => {
                self.error = Some(message);
                self.abandon_control();
            }
        }
    }

    /// Hands one fan, or all of them, back to macOS. Always the safe direction, so allowed
    /// whenever this app still holds one.
    pub fn automatic(&mut self, fan: Option<i64>) {
        if self.stopped {
            return;
        }
        if self.availability != Availability::Ready && self.manual_targets.is_empty() {
            self.error = Some("Fan control isn’t connected. These fans are already on macOS’s automatic cooling.".into());
            return;
        }
        self.error = None;
        match self.client.send(fan.map_or(Command::Restore, Command::Automatic)) {
            Ok(()) => {
                match fan {
                    Some(fan) => drop(self.manual_targets.remove(&fan)),
                    None => self.manual_targets.clear(),
                }
                if self.manual_targets.is_empty() {
                    self.next_heartbeat = None;
                    self.client.disconnect();
                }
            }
            Err(error) => {
                self.error = Some(error.message().to_string());
                self.abandon_control();
            }
        }
    }

    /// Remove fan control. The process responsible for restoring cooling is never unloaded
    /// while it holds a fan until its reply confirms success; holding none, there is nothing
    /// left to restore, and a helper that cannot answer is exactly the one to be rid of.
    pub fn disable(&mut self) {
        if self.stopped {
            return;
        }
        self.error = None;
        let holding = !self.manual_targets.is_empty();
        if let Err(error) = self.client.send(Command::Restore) {
            if holding {
                self.error =
                    Some(format!("The helper was kept installed because automatic cooling could not be confirmed. {}", error.message()));
                return;
            }
        }
        self.manual_targets.clear();
        self.next_heartbeat = None;
        self.client.disconnect();
        match self.service.unregister() {
            Ok(()) => {
                self.availability = Availability::NotEnabled;
                self.repaired = false;
            }
            Err(error) => self.error = Some(error),
        }
    }

    /// Holds a fan at `rpm` for automatic cooling, without the card's error line for a
    /// rejection. False when it was not done (asked again later).
    pub fn cooling_set(&mut self, fan: &Fan, rpm: i64, now: f64) -> bool {
        if self.stopped || self.availability != Availability::Ready || fan.validate(rpm).is_err() {
            return false;
        }
        match self.client.send(Command::Set(fan.id, rpm)) {
            Ok(()) => {
                self.manual_targets.insert(fan.id, rpm);
                self.keep_lease_alive(now);
                true
            }
            Err(SendError::Rejected(_)) => {
                // The helper restored automatic cooling itself; the connection is still good.
                self.manual_targets.remove(&fan.id);
                false
            }
            Err(SendError::Failed(message)) => {
                self.error = Some(message);
                self.abandon_control();
                false
            }
        }
    }

    /// Hands a fan held by automatic cooling back to macOS. False when it was not done.
    pub fn cooling_release(&mut self, fan: i64) -> bool {
        if self.stopped || !self.manual_targets.contains_key(&fan) {
            return !self.manual_targets.contains_key(&fan);
        }
        match self.client.send(Command::Automatic(fan)) {
            Ok(()) => {
                self.manual_targets.remove(&fan);
                if self.manual_targets.is_empty() {
                    self.next_heartbeat = None;
                    self.client.disconnect();
                }
                true
            }
            Err(error) => {
                self.error = Some(error.message().to_string());
                self.abandon_control();
                false
            }
        }
    }

    /// After sleep the helper has already given every fan back to macOS.
    pub fn forget_held(&mut self) {
        if self.manual_targets.is_empty() {
            return;
        }
        self.manual_targets.clear();
        self.next_heartbeat = None;
        self.client.disconnect();
    }

    /// The ping that renews the lease, when one is due. The owner calls this as time passes.
    pub fn heartbeat(&mut self, now: f64) {
        let Some(due) = self.next_heartbeat else { return };
        if self.stopped || now < due {
            return;
        }
        match self.client.send(Command::Ping) {
            Ok(()) => self.next_heartbeat = Some(now + HEARTBEAT),
            Err(_) => {
                self.error = Some("Fan control disconnected; automatic cooling was requested.".into());
                self.abandon_control();
            }
        }
    }

    /// When `heartbeat` next has something to do.
    pub fn next_heartbeat(&self) -> Option<f64> {
        self.next_heartbeat
    }

    pub fn shutdown(&mut self) {
        self.stopped = true;
        self.next_heartbeat = None;
        self.manual_targets.clear();
        self.availability = Availability::NotEnabled;
        self.client.shutdown();
    }

    fn abandon_control(&mut self) {
        self.next_heartbeat = None;
        self.manual_targets.clear();
        // The helper restores at once when its connection goes, with expiry as the fallback.
        self.client.disconnect();
        self.availability = Availability::Unavailable;
    }

    fn keep_lease_alive(&mut self, now: f64) {
        if self.next_heartbeat.is_none() {
            self.next_heartbeat = Some(now + HEARTBEAT);
        }
    }
}

/// Automatic cooling writes through the same helper, lease and heartbeat as a speed set by hand.
pub struct CoolingFans<'a> {
    pub control: &'a mut FanControl,
    pub now: f64,
}

impl FanControlling for CoolingFans<'_> {
    fn ready(&mut self) -> bool {
        if self.control.availability != Availability::Ready {
            self.control.refresh_availability(false, self.now);
        }
        self.control.availability == Availability::Ready
    }

    fn set(&mut self, fan: &Fan, rpm: i64) -> bool {
        self.control.cooling_set(fan, rpm, self.now)
    }

    fn release(&mut self, fan: i64) -> bool {
        self.control.cooling_release(fan)
    }

    fn forget_held(&mut self) {
        self.control.forget_held();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct ClientState {
        reject_next_set: bool,
        reject_restore: bool,
        fail_ping: bool,
        commands: Vec<Command>,
        disconnects: usize,
    }

    #[derive(Clone, Default)]
    struct Client(Arc<Mutex<ClientState>>);

    impl Sending for Client {
        fn send(&mut self, command: Command) -> Result<(), SendError> {
            let mut state = self.0.lock().unwrap();
            state.commands.push(command);
            if matches!(command, Command::Set(..)) && state.reject_next_set {
                state.reject_next_set = false;
                return Err(SendError::Rejected("The requested target was not accepted.".into()));
            }
            if command == Command::Restore && state.reject_restore {
                return Err(SendError::Rejected("Restore not confirmed.".into()));
            }
            if command == Command::Ping && state.fail_ping {
                return Err(SendError::Failed("The fan helper did not respond.".into()));
            }
            Ok(())
        }

        fn disconnect(&mut self) {
            self.0.lock().unwrap().disconnects += 1;
        }
    }

    #[derive(Default)]
    struct ServiceState {
        queries: usize,
        unregistrations: usize,
        /// The helper's plist is not in the bundle.
        missing: bool,
    }

    #[derive(Clone)]
    struct Service(Option<Status>, Arc<Mutex<ServiceState>>);

    impl Registering for Service {
        fn status(&mut self) -> Option<Status> {
            self.1.lock().unwrap().queries += 1;
            self.0
        }

        fn register(&mut self) -> Option<String> {
            None
        }

        fn unregister(&mut self) -> Result<(), String> {
            self.1.lock().unwrap().unregistrations += 1;
            Ok(())
        }

        fn bundled(&self) -> bool {
            !self.1.lock().unwrap().missing
        }
    }

    /// A helper registered against a bundle that is no longer there: enabled, and silent, until
    /// its record is written again.
    struct StaleState {
        needs_unregister: bool,
        never_answers: bool,
        /// The kind whose record will not be written again: `register` reports success and the
        /// daemon stays unregistered.
        registration_sticks: bool,
        answers: bool,
        registered: bool,
        registrations: usize,
        unregistrations: usize,
    }

    #[derive(Clone)]
    struct Stale(Arc<Mutex<StaleState>>);

    impl Stale {
        fn new(needs_unregister: bool, never_answers: bool, registration_sticks: bool) -> Stale {
            Stale(Arc::new(Mutex::new(StaleState {
                needs_unregister,
                never_answers,
                registration_sticks,
                answers: false,
                registered: true,
                registrations: 0,
                unregistrations: 0,
            })))
        }

        fn control(&self, availability: Availability) -> FanControl {
            let mut control = FanControl::new(Box::new(self.clone()), Box::new(self.clone()), availability);
            control.settle_pause = Duration::ZERO;
            control
        }

        fn counts(&self) -> (usize, usize) {
            let state = self.0.lock().unwrap();
            (state.registrations, state.unregistrations)
        }
    }

    impl Sending for Stale {
        fn send(&mut self, _: Command) -> Result<(), SendError> {
            if self.0.lock().unwrap().answers {
                Ok(())
            } else {
                Err(SendError::Failed("Couldn’t communicate with a helper application.".into()))
            }
        }

        fn disconnect(&mut self) {}
    }

    impl Registering for Stale {
        fn status(&mut self) -> Option<Status> {
            Some(if self.0.lock().unwrap().registered { Status::Enabled } else { Status::NotRegistered })
        }

        fn register(&mut self) -> Option<String> {
            let mut state = self.0.lock().unwrap();
            state.registrations += 1;
            if !state.registration_sticks {
                return None;
            }
            state.registered = true;
            if !state.never_answers && (!state.needs_unregister || state.unregistrations > 0) {
                state.answers = true;
            }
            None
        }

        fn unregister(&mut self) -> Result<(), String> {
            let mut state = self.0.lock().unwrap();
            state.unregistrations += 1;
            state.registered = false;
            state.answers = false;
            Ok(())
        }
    }

    fn fan() -> Fan {
        Fan {
            id: 0,
            name: "Fan 1".into(),
            rpm: Some(1800.0),
            minimum: Some(1350.0),
            maximum: Some(5300.0),
            target: Some(1800.0),
            manual: Some(false),
        }
    }

    fn control(client: &Client, status: Option<Status>, availability: Availability) -> (FanControl, Arc<Mutex<ServiceState>>) {
        let service = Arc::new(Mutex::new(ServiceState::default()));
        let mut control = FanControl::new(Box::new(client.clone()), Box::new(Service(status, service.clone())), availability);
        control.settle_pause = Duration::ZERO;
        (control, service)
    }

    fn commands(client: &Client) -> Vec<Command> {
        client.0.lock().unwrap().commands.clone()
    }

    #[test]
    fn a_rejected_change_restores_auto_and_leaves_the_controls_ready_to_retry() {
        let client = Client::default();
        client.0.lock().unwrap().reject_next_set = true;
        let (mut fans, _) = control(&client, Some(Status::Enabled), Availability::Ready);
        fans.apply(&fan(), 3000, 0.0);
        assert_eq!(
            (fans.availability, fans.manual_targets.is_empty(), fans.error.as_deref()),
            (Availability::Ready, true, Some("The requested target was not accepted."))
        );
        assert_eq!(commands(&client), [Command::Set(0, 3000), Command::Restore]);
        fans.apply(&fan(), 3000, 1.0);
        assert_eq!((fans.manual_targets.get(&0), fans.error.clone(), fans.next_heartbeat()), (Some(&3000), None, Some(1.0 + HEARTBEAT)));

        // An invalid draft does not reset an existing manual fan, and reaches no helper.
        let sent = commands(&client).len();
        fans.apply(&fan(), 0, 2.0);
        assert_eq!((fans.manual_targets.get(&0), fans.availability, commands(&client).len()), (Some(&3000), Availability::Ready, sent));
        assert_eq!(fans.error.as_deref(), Some("The requested speed is outside this fan’s supported range."));

        // The lease is renewed while a fan is held, and a ping that fails hands cooling back.
        fans.heartbeat(5.0);
        assert_eq!(commands(&client).len(), sent, "not due yet");
        fans.heartbeat(11.0);
        assert_eq!((commands(&client).last().copied(), fans.next_heartbeat()), (Some(Command::Ping), Some(21.0)));
        client.0.lock().unwrap().fail_ping = true;
        fans.heartbeat(21.0);
        assert_eq!((fans.availability, fans.manual_targets.is_empty(), fans.next_heartbeat()), (Availability::Unavailable, true, None));
        assert_eq!(fans.error.as_deref(), Some("Fan control disconnected; automatic cooling was requested."));
    }

    #[test]
    fn a_failed_restore_disconnects_and_does_not_claim_fan_control_is_ready() {
        let client = Client::default();
        {
            let mut state = client.0.lock().unwrap();
            state.reject_next_set = true;
            state.reject_restore = true;
        }
        let (mut fans, _) = control(&client, Some(Status::Enabled), Availability::Ready);
        fans.apply(&fan(), 3000, 0.0);
        assert_eq!((fans.availability, client.0.lock().unwrap().disconnects), (Availability::Unavailable, 1));
        // Switched off: a late call changes nothing.
        fans.shutdown();
        fans.apply(&fan(), 3000, 1.0);
        fans.automatic(None);
        assert!(fans.manual_targets.is_empty() && fans.availability == Availability::NotEnabled);
    }

    #[test]
    fn commands_say_why_nothing_happened_and_checks_respect_a_freshness_window() {
        let client = Client::default();
        let (mut fans, service) = control(&client, Some(Status::NotRegistered), Availability::NotEnabled);
        fans.apply(&fan(), 3000, 0.0);
        let set_failure = fans.error.clone();
        assert!(set_failure.is_some() && fans.manual_targets.is_empty(), "a press with no helper behind it must still answer");
        fans.automatic(Some(0));
        assert!(fans.error.is_some() && fans.error != set_failure, "Auto explains itself in its own words");
        assert!(commands(&client).is_empty(), "nothing reaches the helper when it is not connected");

        fans.refresh_availability(false, 100.0);
        fans.refresh_availability(false, 105.0);
        assert_eq!(service.lock().unwrap().queries, 1, "a second check moments later is the same answer");
        fans.refresh_availability(true, 106.0);
        assert_eq!(service.lock().unwrap().queries, 2, "Reconnect and Check again always ask");
        fans.refresh_availability(false, 106.0 + FRESHNESS + 1.0);
        assert_eq!(service.lock().unwrap().queries, 3);
        // Each registration state has its own answer; none at all is a build that cannot.
        for (status, expected) in [
            (Some(Status::RequiresApproval), Availability::NeedsApproval),
            (Some(Status::NotFound), Availability::NotEnabled),
            (None, Availability::UnsupportedBuild),
            (Some(Status::Enabled), Availability::Ready),
        ] {
            let (mut fans, _) = control(&client, status, Availability::NotEnabled);
            fans.refresh_availability(true, 0.0);
            assert_eq!(fans.availability, expected);
        }
        // NotFound is "never registered" while the helper is in the bundle, and gone without it.
        let (mut fans, service) = control(&client, Some(Status::NotFound), Availability::NotEnabled);
        service.lock().unwrap().missing = true;
        fans.refresh_availability(true, 0.0);
        assert_eq!(fans.availability, Availability::Unavailable);
        // Enabling says when the user must approve it in System Settings.
        let (mut fans, _) = control(&client, Some(Status::RequiresApproval), Availability::NotEnabled);
        assert!(fans.enable(0.0));
    }

    #[test]
    fn an_enabled_but_unreachable_helper_is_registered_again_rather_than_given_up_on() {
        let helper = Stale::new(false, false, true);
        let mut fans = helper.control(Availability::Ready);
        fans.refresh_availability(true, 0.0);
        assert_eq!((fans.availability, fans.error.clone()), (Availability::Ready, None));
        assert_eq!(helper.counts(), (1, 0), "writing the record again keeps the approval the user already gave");

        // A record that survives registration is taken down and put back.
        let helper = Stale::new(true, false, true);
        let mut fans = helper.control(Availability::Ready);
        fans.refresh_availability(true, 0.0);
        assert_eq!((fans.availability, helper.counts()), (Availability::Ready, (2, 1)));

        // A repair that did not take: said so, and Reconnect tries again every time, while a
        // background check repairs only once per launch.
        let helper = Stale::new(false, true, true);
        let mut fans = helper.control(Availability::Ready);
        fans.refresh_availability(true, 0.0);
        assert_eq!((fans.availability, fans.error.as_deref()), (Availability::Unavailable, Some(UNREACHABLE)));
        let first = helper.counts().0;
        assert!(first > 0);
        fans.refresh_availability(false, 100.0);
        assert_eq!(helper.counts().0, first, "a background check does not repair twice");
        fans.refresh_availability(true, 101.0);
        assert!(helper.counts().0 > first, "Reconnect is the user asking for the repair, every time");

        // A registration that will not come back lands on the button that fixes it.
        let helper = Stale::new(false, true, false);
        let mut fans = helper.control(Availability::Ready);
        fans.refresh_availability(true, 0.0);
        assert_eq!(fans.availability, Availability::NotEnabled, "Enable is the button that fixes this");
        assert!(fans.error.as_deref().unwrap().contains("Enable fan control"));
        assert_eq!(helper.counts().1, 1);
    }

    #[test]
    fn fan_control_is_removed_when_nothing_is_held_and_kept_while_a_fan_is() {
        // The helper cannot answer and holds nothing: it is exactly the one to be rid of.
        let helper = Stale::new(false, true, true);
        let mut fans = helper.control(Availability::Unavailable);
        fans.disable();
        assert_eq!((fans.availability, fans.error.clone(), helper.counts().1), (Availability::NotEnabled, None, 1));

        // Holding a fan, it stays until it confirms automatic cooling.
        let client = Client::default();
        client.0.lock().unwrap().reject_restore = true;
        let (mut fans, service) = control(&client, Some(Status::Enabled), Availability::Ready);
        fans.apply(&fan(), 3000, 0.0);
        assert_eq!(fans.manual_targets.get(&0), Some(&3000));
        fans.disable();
        assert_eq!(
            (fans.availability, service.lock().unwrap().unregistrations),
            (Availability::Ready, 0),
            "the helper stays while it is holding a fan"
        );
        assert_eq!(
            fans.error.as_deref(),
            Some("The helper was kept installed because automatic cooling could not be confirmed. Restore not confirmed.")
        );

        // One fan handed back keeps the lease for the other; the last one ends it.
        let client = Client::default();
        let (mut fans, _) = control(&client, Some(Status::Enabled), Availability::Ready);
        let second = Fan { id: 1, ..fan() };
        fans.apply(&fan(), 3000, 0.0);
        fans.apply(&second, 2500, 0.0);
        fans.automatic(Some(0));
        assert_eq!((fans.manual_targets.len(), fans.next_heartbeat().is_some(), client.0.lock().unwrap().disconnects), (1, true, 0));
        fans.automatic(None);
        assert_eq!((fans.manual_targets.len(), fans.next_heartbeat(), client.0.lock().unwrap().disconnects), (0, None, 1));
        assert_eq!(commands(&client), [Command::Set(0, 3000), Command::Set(1, 2500), Command::Automatic(0), Command::Restore]);
    }

    #[test]
    fn automatic_cooling_writes_through_the_same_helper_without_the_cards_error_line() {
        let client = Client::default();
        let (mut fans, _) = control(&client, Some(Status::Enabled), Availability::NotEnabled);
        {
            // Not known to be there yet: asked, and found.
            let mut cooling = CoolingFans { control: &mut fans, now: 0.0 };
            assert!(cooling.ready());
            assert!(cooling.set(&fan(), 4000));
            assert!(!cooling.set(&fan(), 99_999), "outside the fan's range: never sent");
        }
        assert_eq!((fans.manual_targets.get(&0), fans.next_heartbeat()), (Some(&4000), Some(HEARTBEAT)));
        // A rejection is the helper restoring Auto itself: no error line, still connected.
        client.0.lock().unwrap().reject_next_set = true;
        assert!(!fans.cooling_set(&fan(), 4500, 1.0));
        assert_eq!((fans.availability, fans.error.clone(), fans.manual_targets.is_empty()), (Availability::Ready, None, true));
        assert!(fans.cooling_release(0), "nothing held: already released");
        assert!(fans.cooling_set(&fan(), 4500, 2.0));
        assert!(fans.cooling_release(0));
        assert_eq!(commands(&client).last(), Some(&Command::Automatic(0)));
        // The Mac slept: the helper gave the fans back, so they are forgotten, not released.
        assert!(fans.cooling_set(&fan(), 4500, 3.0));
        let sent = commands(&client).len();
        CoolingFans { control: &mut fans, now: 4.0 }.forget_held();
        assert_eq!((fans.manual_targets.is_empty(), fans.next_heartbeat(), commands(&client).len()), (true, None, sent));
    }
}
