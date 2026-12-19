//! The Bluetooth batteries other makers' devices tell only when asked: a CoreBluetooth central
//! asks each connected LE device with the Battery Service, once Baboon may use Bluetooth.
//!
//! macOS asks the user before an app may use Bluetooth, so the central is made only when that
//! is already allowed or the user asks on the card (`PulseAct::AllowBluetooth`) — never by
//! opening the page — and never in a process whose bundle has no usage string (macOS would end
//! it). Under test there is no central at all, or a recording one; only main.rs installs the
//! native one and listens for its news.

use crate::shell::Shell;
use baboon_core::bluetooth::{Access, LiveReading};
use baboon_core::bt::Authorization;
use gpui::{AsyncApp, Context, WeakEntity};
use std::rc::Rc;
use std::sync::Mutex;

/// What asks the devices: CoreBluetooth in the app, a stand-in under test.
pub trait Central {
    /// Whether this process may make a central at all (its bundle says why).
    fn usage_described(&self) -> bool;
    fn authorization(&self) -> Authorization;
    /// Makes the central; macOS asks the user then if it has not.
    fn start(&self);
    fn resume(&self);
    /// Lets go of the app's links to the devices (the system's stay); readings are kept.
    fn pause(&self);
    fn rescan(&self);
    fn readings(&self) -> Vec<LiveReading>;
}

pub struct NativeCentral;

impl Central for NativeCentral {
    fn usage_described(&self) -> bool {
        baboon_core::bt::usage_described()
    }
    fn authorization(&self) -> Authorization {
        baboon_core::bt::authorization()
    }
    fn start(&self) {
        baboon_core::bt::start(heard_state, heard_change);
    }
    fn resume(&self) {
        baboon_core::bt::resume()
    }
    fn pause(&self) {
        baboon_core::bt::pause()
    }
    fn rescan(&self) {
        baboon_core::bt::rescan()
    }
    fn readings(&self) -> Vec<LiveReading> {
        baboon_core::bt::readings()
    }
}

/// What the central says: its state changed, or a reading came or went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CentralNews {
    State(i32),
    Changed,
}

static NEWS: Mutex<Option<futures::channel::mpsc::UnboundedSender<CentralNews>>> = Mutex::new(None);

fn send(news: CentralNews) {
    if let Ok(sender) = NEWS.lock() {
        if let Some(sender) = sender.as_ref() {
            let _ = sender.unbounded_send(news);
        }
    }
}

extern "C" fn heard_state(state: std::ffi::c_int) {
    send(CentralNews::State(state));
}

extern "C" fn heard_change() {
    send(CentralNews::Changed);
}

/// The native central's news, from now on.
pub fn native_news() -> futures::channel::mpsc::UnboundedReceiver<CentralNews> {
    let (sender, receiver) = futures::channel::mpsc::unbounded();
    if let Ok(mut kept) = NEWS.lock() {
        *kept = Some(sender);
    }
    receiver
}

#[derive(Default)]
pub struct CentralState {
    pub central: Option<Rc<dyn Central>>,
    /// The central has been made.
    pub started: bool,
}

impl Shell {
    /// Reading starts: whether devices may be asked, and asking them if so.
    pub(crate) fn pulse_bluetooth_resume(&mut self) {
        self.pulse_bluetooth_check_access();
        if self.pulse.central.started {
            if let Some(central) = &self.pulse.central.central {
                central.resume();
            }
        }
    }

    /// Reading stops: the app's links to the devices go; what was read stays.
    pub(crate) fn pulse_bluetooth_pause(&mut self) {
        if self.pulse.central.started {
            if let Some(central) = &self.pulse.central.central {
                central.pause();
            }
        }
    }

    fn pulse_bluetooth_check_access(&mut self) {
        let Some(central) = self.pulse.central.central.clone().filter(|central| central.usage_described()) else {
            self.pulse.bluetooth.set_access(Access::Unavailable);
            return;
        };
        match central.authorization() {
            Authorization::Allowed => {
                if !self.pulse.central.started {
                    self.pulse.bluetooth.set_access(Access::Allowed);
                }
                self.pulse_bluetooth_start();
            }
            Authorization::NotDetermined => self.pulse.bluetooth.set_access(Access::NotAsked),
            Authorization::Denied => self.pulse.bluetooth.set_access(Access::Denied),
        }
    }

    fn pulse_bluetooth_start(&mut self) {
        if self.pulse.central.started {
            return;
        }
        if let Some(central) = &self.pulse.central.central {
            central.start();
            self.pulse.central.started = true;
        }
    }

    /// The user's click on the card: makes the central, which is what has macOS ask.
    pub(crate) fn pulse_bluetooth_allow(&mut self, cx: &mut Context<Self>) {
        let Some(central) = self.pulse.central.central.clone().filter(|central| central.usage_described()) else { return };
        self.pulse_bluetooth_start();
        if self.pulse.bluetooth.is_active() {
            central.resume();
        }
        cx.notify();
    }

    /// After macOS's list is read: the devices are asked again too.
    pub(crate) fn pulse_bluetooth_rescan(&mut self) {
        if self.pulse.central.started {
            if let Some(central) = &self.pulse.central.central {
                central.rescan();
            }
        }
        self.pulse_bluetooth_take();
    }

    fn pulse_bluetooth_take(&mut self) {
        if !self.pulse.central.started {
            return;
        }
        if let Some(central) = &self.pulse.central.central {
            self.pulse.bluetooth.take_live(central.readings());
        }
    }

    /// The central's news.
    pub fn pulse_bluetooth_news(&mut self, news: CentralNews, cx: &mut Context<Self>) {
        if let CentralNews::State(state) = news {
            if let Some(access) = baboon_core::bt::access_of_state(state) {
                self.pulse.bluetooth.set_access(access);
            }
        }
        self.pulse_bluetooth_take();
        cx.notify();
    }

    /// Listens to the native central. Only the app does.
    pub fn pulse_bluetooth_listen(&mut self, mut news: futures::channel::mpsc::UnboundedReceiver<CentralNews>, cx: &mut Context<Self>) {
        use futures::StreamExt;
        cx.spawn(async move |this: WeakEntity<Shell>, cx: &mut AsyncApp| {
            while let Some(heard) = news.next().await {
                if this.update(cx, |shell, cx| shell.pulse_bluetooth_news(heard, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }
}
