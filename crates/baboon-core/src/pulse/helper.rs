//! The fan helper's own rules, as the privileged process runs them: one client at a time, a
//! short lease it must keep renewing, and macOS's cooling given back on disconnect, sleep,
//! expiry or thermal pressure. launchd owns the process; `fan_wire` is its connection.
//!
//! No arbitrary SMC key, path, command or argument crosses the privilege boundary: a client
//! can ask for four things — ping, a fan to a speed in its own range, a fan back to macOS, all
//! of them back — and nothing else is decoded.
//!
//! Only the fans this process changed are ever restored, and a restore that failed stays
//! queued (`restore_pending`) until it succeeds; while it is, no new client is taken.

use super::{pressure_policy, Fan, FanLease};
use std::collections::BTreeMap;

/// The fans as the helper reaches them. The SMC in the helper; a recording stand-in under
/// test, where no fan is ever written.
pub trait Hardware {
    fn fans(&self) -> Option<Vec<Fan>>;
    fn set_fan(&mut self, id: i64, rpm: i64) -> Result<(), String>;
    fn automatic(&mut self, id: i64) -> Result<(), String>;
    /// Gives up whatever unlocked manual control, once no fan is held.
    fn finish_control(&mut self) -> Result<(), String>;
}

impl Hardware for crate::system::Smc {
    fn fans(&self) -> Option<Vec<Fan>> {
        crate::system::Smc::fans(self)
    }

    fn set_fan(&mut self, id: i64, rpm: i64) -> Result<(), String> {
        crate::system::Smc::set_fan(self, id, rpm)
    }

    fn automatic(&mut self, id: i64) -> Result<(), String> {
        crate::system::Smc::automatic(self, id)
    }

    fn finish_control(&mut self) -> Result<(), String> {
        crate::system::Smc::finish_control(self)
    }
}

/// Seconds with no client, no held fan and nothing to restore before the process leaves;
/// launchd starts it again at the next connection.
pub const IDLE_EXIT: f64 = 60.0;
/// Seconds between the helper's own looks at its lease and at thermal pressure.
pub const TICK: f64 = 5.0;

pub const ENDED_BY_SLEEP: &str = "Manual fan control ended when your Mac went to sleep.";
pub const ENDED_BY_HEARTBEAT: &str = "Manual fan control ended. Automatic cooling was requested after a lost heartbeat.";
pub const ENDED_BY_PRESSURE: &str = "Manual fan control ended. Automatic cooling was requested after thermal pressure.";
pub const EXPIRED: &str = "Fan control expired. Automatic cooling was requested.";
pub const UNDER_PRESSURE: &str = "Your Mac is under thermal pressure. Keep automatic cooling enabled.";

pub struct Helper<H: Hardware> {
    pub hardware: H,
    pub lease: FanLease,
    /// The speed each held fan was set to, for the thermal-pressure check.
    pub targets: BTreeMap<i64, i64>,
    /// The one client, by the number its connection was given.
    pub client: Option<u64>,
    pub last_contact: f64,
    /// Why control ended, told to the client at its next ping instead of renewing its lease.
    pub recovery_message: Option<String>,
    pub restore_pending: bool,
    /// Whether the process hears the Mac going to sleep; without that no fan is taken.
    pub hears_sleep: bool,
}

impl<H: Hardware> Helper<H> {
    pub fn new(hardware: H, now: f64) -> Helper<H> {
        Helper {
            hardware,
            lease: FanLease::default(),
            targets: BTreeMap::new(),
            client: None,
            last_contact: now,
            recovery_message: None,
            restore_pending: false,
            hears_sleep: true,
        }
    }

    /// A connection that passed the signature check asks to be the client. One at a time, and
    /// none while a fan is still held or a restore is owed.
    pub fn accept(&mut self, connection: u64, now: f64) -> bool {
        if self.client.is_some() || !self.lease.fans.is_empty() || self.restore_pending {
            return false;
        }
        self.client = Some(connection);
        self.recovery_message = None;
        self.last_contact = now;
        true
    }

    /// A connection went away. Only the client's own leaving restores anything.
    pub fn disconnected(&mut self, connection: u64) {
        if self.client == Some(connection) {
            self.client = None;
            self.restore();
        }
    }

    pub fn is_client(&self, connection: u64) -> bool {
        self.client == Some(connection)
    }

    pub fn ping(&mut self, now: f64) -> Option<String> {
        if let Some(message) = &self.recovery_message {
            return Some(message.clone());
        }
        if self.lease.expired(now) {
            self.restore();
            return Some(EXPIRED.into());
        }
        self.last_contact = now;
        self.lease.renew(now);
        None
    }

    pub fn set_fan(&mut self, id: i64, rpm: i64, now: f64, under_pressure: bool) -> Option<String> {
        match self.try_set(id, rpm, now, under_pressure) {
            Ok(()) => None,
            Err(message) => {
                let restore = self.restore();
                Some(message + &restore.map(|error| format!(" Restore: {error}")).unwrap_or_default())
            }
        }
    }

    fn try_set(&mut self, id: i64, rpm: i64, now: f64, under_pressure: bool) -> Result<(), String> {
        if !self.hears_sleep {
            return Err("The fan helper could not monitor system sleep.".into());
        }
        let fan = self.hardware.fans().and_then(|fans| fans.into_iter().find(|fan| fan.id == id)).ok_or("Fan is unavailable.")?;
        // Under thermal pressure only full cooling is taken: more than macOS would ask.
        if under_pressure && !pressure_policy::is_full_cooling(rpm, fan.maximum) {
            return Err(UNDER_PRESSURE.into());
        }
        fan.validate(rpm)?;
        if fan.manual == Some(true) && !self.lease.fans.contains(&id) {
            return Err("Another application controls this fan. Return it to automatic first.".into());
        }
        self.lease.claim(id, now);
        self.hardware.set_fan(id, rpm)?;
        self.targets.insert(id, rpm);
        self.last_contact = now;
        self.lease.renew(now);
        Ok(())
    }

    pub fn automatic(&mut self, id: i64) -> Option<String> {
        if !self.lease.fans.contains(&id) {
            return None;
        }
        let done = self.hardware.automatic(id).and_then(|()| {
            self.lease.release(id);
            self.targets.remove(&id);
            if self.lease.fans.is_empty() {
                self.hardware.finish_control()
            } else {
                Ok(())
            }
        });
        done.err()
    }

    pub fn restore_all(&mut self) -> Option<String> {
        self.restore()
    }

    /// The Mac is about to sleep: whatever is held goes back before it does.
    pub fn will_sleep(&mut self) {
        if !self.lease.fans.is_empty() {
            self.recovery_message = Some(ENDED_BY_SLEEP.into());
            self.restore();
        }
    }

    /// The helper's own look, every `TICK` seconds. True when the process should leave.
    pub fn tick(&mut self, now: f64, under_pressure: bool) -> bool {
        if self.restore_pending || self.lease.expired(now) {
            if !self.lease.fans.is_empty() {
                self.recovery_message = Some(ENDED_BY_HEARTBEAT.into());
            }
            self.restore();
        } else if under_pressure && !self.lease.fans.is_empty() {
            // Under pressure, a fan held at full cooling stays: macOS would ask for less. Any
            // slower held speed goes back to macOS, as it always has.
            let maxima: BTreeMap<i64, Option<f64>> =
                self.hardware.fans().unwrap_or_default().into_iter().map(|fan| (fan.id, fan.maximum)).collect();
            let slower =
                self.lease.fans.iter().any(|id| {
                    !pressure_policy::is_full_cooling(self.targets.get(id).copied().unwrap_or(0), maxima.get(id).copied().flatten())
                });
            if slower {
                self.recovery_message = Some(ENDED_BY_PRESSURE.into());
                self.restore();
            }
        }
        self.client.is_none() && self.lease.fans.is_empty() && !self.restore_pending && now - self.last_contact > IDLE_EXIT
    }

    fn restore(&mut self) -> Option<String> {
        let mut errors: Vec<String> = Vec::new();
        for id in self.lease.fans.clone() {
            match self.hardware.automatic(id) {
                Ok(()) => {
                    self.lease.release(id);
                    self.targets.remove(&id);
                }
                Err(error) => errors.push(error),
            }
        }
        if let Err(error) = self.hardware.finish_control() {
            errors.push(error);
        }
        self.restore_pending = !errors.is_empty();
        (!errors.is_empty()).then(|| errors.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pulse::FAN_LEASE_SECONDS;

    /// Two fans that are only written down: what was asked of them, in order.
    #[derive(Default)]
    struct Recorded {
        manual: BTreeMap<i64, i64>,
        asked: Vec<String>,
        /// A fan whose return to macOS fails until this is cleared.
        stuck: Option<i64>,
        /// A fan some other application already holds.
        foreign: Option<i64>,
    }

    impl Hardware for Recorded {
        fn fans(&self) -> Option<Vec<Fan>> {
            Some(
                (0..2)
                    .map(|id| Fan {
                        id,
                        name: format!("Fan {}", id + 1),
                        rpm: Some(2000.0),
                        minimum: Some(1200.0),
                        maximum: Some(6000.0),
                        target: self.manual.get(&id).map(|rpm| *rpm as f64),
                        manual: Some(self.manual.contains_key(&id) || self.foreign == Some(id)),
                    })
                    .collect(),
            )
        }

        fn set_fan(&mut self, id: i64, rpm: i64) -> Result<(), String> {
            self.asked.push(format!("set {id} {rpm}"));
            self.manual.insert(id, rpm);
            Ok(())
        }

        fn automatic(&mut self, id: i64) -> Result<(), String> {
            self.asked.push(format!("auto {id}"));
            if self.stuck == Some(id) {
                return Err("macOS has not confirmed automatic cooling yet.".into());
            }
            self.manual.remove(&id);
            Ok(())
        }

        fn finish_control(&mut self) -> Result<(), String> {
            self.asked.push("finish".into());
            Ok(())
        }
    }

    fn helper() -> Helper<Recorded> {
        let mut helper = Helper::new(Recorded::default(), 0.0);
        assert!(helper.accept(1, 0.0));
        helper
    }

    #[test]
    fn one_client_holds_fans_on_a_lease_and_its_leaving_gives_them_back() {
        let mut helper = helper();
        // A second connection is not taken while the first is there.
        assert!(!helper.accept(2, 1.0));
        assert_eq!(helper.set_fan(0, 3000, 1.0, false), None);
        assert_eq!(helper.set_fan(1, 4000, 2.0, false), None);
        assert_eq!(helper.lease.deadline, Some(2.0 + FAN_LEASE_SECONDS));
        assert_eq!(helper.ping(20.0), None);
        assert_eq!(helper.lease.deadline, Some(20.0 + FAN_LEASE_SECONDS));
        // Out of the fan's range, and a fan that is not there.
        assert!(helper.set_fan(0, 90_000, 21.0, false).is_some_and(|error| error.contains("outside this fan")));
        // The refusal restored what was held.
        assert!(helper.lease.fans.is_empty() && helper.hardware.manual.is_empty());
        assert_eq!(helper.set_fan(7, 3000, 22.0, false).as_deref(), Some("Fan is unavailable."));
        assert_eq!(helper.set_fan(0, 3000, 23.0, false), None);
        // A stranger's disconnect changes nothing; the client's own gives the fan back.
        helper.disconnected(2);
        assert_eq!(helper.hardware.manual.get(&0), Some(&3000));
        helper.disconnected(1);
        assert!(helper.hardware.manual.is_empty() && helper.client.is_none() && !helper.restore_pending);
        assert_eq!(helper.hardware.asked.last().map(String::as_str), Some("finish"));
        assert!(helper.accept(2, 30.0));
    }

    #[test]
    fn one_fan_goes_back_alone_and_control_is_finished_with_the_last() {
        let mut helper = helper();
        helper.set_fan(0, 3000, 1.0, false);
        helper.set_fan(1, 3000, 1.0, false);
        helper.hardware.asked.clear();
        assert_eq!(helper.automatic(0), None);
        assert_eq!(helper.hardware.asked, ["auto 0"]);
        // A fan this process never took is not touched.
        assert_eq!(helper.automatic(0), None);
        assert_eq!(helper.hardware.asked, ["auto 0"]);
        assert_eq!(helper.automatic(1), None);
        assert_eq!(helper.hardware.asked, ["auto 0", "auto 1", "finish"]);
        assert_eq!(helper.lease.deadline, None);
    }

    #[test]
    fn a_fan_another_application_holds_is_not_taken() {
        let mut helper = helper();
        helper.hardware.foreign = Some(1);
        assert!(helper.set_fan(1, 3000, 1.0, false).is_some_and(|error| error.starts_with("Another application controls this fan.")));
        assert!(helper.hardware.asked.iter().all(|asked| !asked.starts_with("set")), "nothing was written");
        // Nor is any fan, by a helper that cannot hear the Mac going to sleep.
        helper.hears_sleep = false;
        assert!(helper.set_fan(0, 3000, 1.0, false).is_some_and(|error| error.contains("could not monitor system sleep")));
    }

    #[test]
    fn a_lost_heartbeat_and_sleep_end_control_and_say_so_at_the_next_ping() {
        let mut helper = helper();
        helper.set_fan(0, 3000, 1.0, false);
        assert!(!helper.tick(20.0, false));
        assert_eq!(helper.hardware.manual.len(), 1);
        assert!(!helper.tick(1.0 + FAN_LEASE_SECONDS, false));
        assert!(helper.hardware.manual.is_empty());
        assert_eq!(helper.ping(40.0).as_deref(), Some(ENDED_BY_HEARTBEAT));
        // The message stands until a new connection is taken.
        assert_eq!(helper.ping(41.0).as_deref(), Some(ENDED_BY_HEARTBEAT));
        helper.disconnected(1);
        assert!(helper.accept(2, 50.0));
        assert_eq!(helper.ping(51.0), None);

        helper.set_fan(1, 5000, 52.0, false);
        helper.will_sleep();
        assert!(helper.hardware.manual.is_empty());
        assert_eq!(helper.ping(53.0).as_deref(), Some(ENDED_BY_SLEEP));
        // Sleep with nothing held says nothing.
        let mut idle = super::Helper::new(Recorded::default(), 0.0);
        idle.will_sleep();
        assert_eq!(idle.recovery_message, None);
    }

    #[test]
    fn thermal_pressure_hands_back_a_slower_fan_and_keeps_one_at_full_cooling() {
        let mut helper = helper();
        // Under pressure a slower speed is refused, full cooling is taken.
        assert!(helper.set_fan(0, 3000, 1.0, true).is_some_and(|error| error.starts_with(UNDER_PRESSURE)));
        assert_eq!(helper.set_fan(0, 5400, 1.0, true), None);
        assert!(!helper.tick(2.0, true));
        assert_eq!(helper.hardware.manual.get(&0), Some(&5400), "85% of the maximum is more than macOS asks for");
        // A second fan held slower: pressure arriving gives everything back.
        helper.set_fan(1, 3000, 3.0, false);
        assert!(!helper.tick(4.0, true));
        assert!(helper.hardware.manual.is_empty());
        assert_eq!(helper.ping(5.0).as_deref(), Some(ENDED_BY_PRESSURE));
    }

    #[test]
    fn a_restore_that_failed_stays_owed_and_no_client_is_taken_until_it_is_done() {
        let mut helper = helper();
        helper.set_fan(0, 3000, 1.0, false);
        helper.hardware.stuck = Some(0);
        helper.disconnected(1);
        assert!(helper.restore_pending && helper.lease.fans.contains(&0));
        assert!(!helper.accept(2, 2.0), "a fan is still held");
        // The process does not leave while a restore is owed, however long nobody calls.
        assert!(!helper.tick(500.0, false));
        helper.hardware.stuck = None;
        // The restore goes through, and with nothing held and nobody heard from for a
        // minute the process may leave: launchd starts it again at the next connection.
        assert!(helper.tick(505.0, false));
        assert!(!helper.restore_pending && helper.hardware.manual.is_empty());
        assert!(helper.accept(2, 506.0));
        assert!(!helper.tick(600.0, false), "a client is connected");
    }
}
