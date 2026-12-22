//! The fan helper's connection — the privileged process's end and the app's — and the
//! helper's registration with macOS.
//!
//! Three integers go one way (an operation, a fan, a speed) and an error's text or nothing
//! comes back. The helper takes a connection only from the app itself, signed with the very
//! certificates the helper was (`csrc/fans.m`), and one at a time (`Helper::accept`).
//!
//! Under test the listener is anonymous, in this process, over a recording stand-in for the
//! fans: no launchd service, no signature, no SMC write. The registration (`SystemService`)
//! and the real service's client are made only by the app's `main`.

use super::fans::{Command, Registering, SendError, Sending, Status};
use super::helper::{Hardware, Helper, TICK};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::Mutex;

/// The launchd service the app's helper answers on (`resources/LaunchDaemons`).
pub const SERVICE: &str = "sh.baboon.app.rust.fans";
pub const PLIST: &str = "sh.baboon.app.rust.fans.plist";
/// The one identifier whose signed process the helper answers.
pub const APP_IDENTIFIER: &str = "sh.baboon.app.rust";
/// Seconds a command waits for its answer: a change is confirmed by readback on the helper,
/// which can take most of ten seconds a fan.
pub const REPLY_TIMEOUT: f64 = 45.0;

#[repr(C)]
struct Server {
    context: *mut c_void,
    accept: extern "C" fn(*mut c_void, u64) -> c_int,
    closed: extern "C" fn(*mut c_void, u64),
    handle: extern "C" fn(*mut c_void, u64, c_int, i64, i64) -> *mut c_char,
    will_sleep: extern "C" fn(*mut c_void),
    tick: extern "C" fn(*mut c_void),
}

extern "C" {
    fn bbn_fan_listen(service: *const c_char, server: *const Server, identifier: *const c_char, trust_any: c_int) -> *mut c_void;
    fn bbn_fan_listener_cancel(listener: *mut c_void);
    fn bbn_fan_start_clock(server: *const Server, seconds: f64);
    fn bbn_fan_hear_sleep(server: *const Server) -> c_int;
    fn bbn_fan_run_forever() -> !;
    fn bbn_fan_connect(service: *const c_char) -> *mut c_void;
    fn bbn_fan_connect_listener(listener: *mut c_void) -> *mut c_void;
    fn bbn_fan_send(client: *mut c_void, operation: c_int, fan: i64, rpm: i64, timeout: f64, message: *mut *mut c_char) -> c_int;
    fn bbn_fan_disconnect(client: *mut c_void);
    fn bbn_fan_free(text: *mut c_char);
    fn bbn_fan_service_status(plist: *const c_char, identifier: *const c_char) -> c_int;
    fn bbn_fan_service_register(plist: *const c_char, identifier: *const c_char) -> *mut c_char;
    fn bbn_fan_service_unregister(plist: *const c_char, identifier: *const c_char) -> *mut c_char;
    fn bbn_fan_open_approval();
}

/// What the callbacks reach: the helper, and how this process reads the Mac's state.
pub struct Served<H: Hardware> {
    pub helper: Mutex<Helper<H>>,
    now: fn() -> f64,
    under_pressure: fn() -> bool,
    /// The privileged process leaves when idle; a test's does not.
    exits: bool,
}

impl<H: Hardware> Served<H> {
    fn helper(&self) -> std::sync::MutexGuard<'_, Helper<H>> {
        self.helper.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

extern "C" fn accept<H: Hardware>(context: *mut c_void, connection: u64) -> c_int {
    let served = unsafe { &*(context as *const Served<H>) };
    served.helper().accept(connection, (served.now)()) as c_int
}

extern "C" fn closed<H: Hardware>(context: *mut c_void, connection: u64) {
    let served = unsafe { &*(context as *const Served<H>) };
    served.helper().disconnected(connection);
}

extern "C" fn handle<H: Hardware>(context: *mut c_void, connection: u64, operation: c_int, fan: i64, rpm: i64) -> *mut c_char {
    let served = unsafe { &*(context as *const Served<H>) };
    let mut helper = served.helper();
    let answer = if !helper.is_client(connection) {
        Some("The fan helper is unavailable.".to_string())
    } else {
        match operation {
            0 => helper.ping((served.now)()),
            1 => helper.set_fan(fan, rpm, (served.now)(), (served.under_pressure)()),
            2 => helper.automatic(fan),
            3 => helper.restore_all(),
            _ => Some("Unknown request.".into()),
        }
    };
    match answer.and_then(|text| CString::new(text.replace('\0', " ")).ok()) {
        // The other side frees it with `free`.
        Some(text) => unsafe { libc::strdup(text.as_ptr()) },
        None => std::ptr::null_mut(),
    }
}

extern "C" fn will_sleep<H: Hardware>(context: *mut c_void) {
    let served = unsafe { &*(context as *const Served<H>) };
    served.helper().will_sleep();
}

extern "C" fn tick<H: Hardware>(context: *mut c_void) {
    let served = unsafe { &*(context as *const Served<H>) };
    let leave = served.helper().tick((served.now)(), (served.under_pressure)());
    if leave && served.exits {
        std::process::exit(0);
    }
}

fn server<H: Hardware>(served: &'static Served<H>) -> Server {
    Server {
        context: served as *const Served<H> as *mut c_void,
        accept: accept::<H>,
        closed: closed::<H>,
        handle: handle::<H>,
        will_sleep: will_sleep::<H>,
        tick: tick::<H>,
    }
}

/// A listener nothing else can find: for a test, which reaches it with `Client::of`.
pub struct Listener<H: Hardware + 'static> {
    raw: *mut c_void,
    pub served: &'static Served<H>,
}

impl<H: Hardware + Send + 'static> Listener<H> {
    /// Listens anonymously in this process and trusts whoever holds the listener. The
    /// helper's state outlives the listener (a late callback may still be on its way).
    pub fn anonymous(helper: Helper<H>, now: fn() -> f64, under_pressure: fn() -> bool) -> Listener<H> {
        let served: &'static Served<H> = Box::leak(Box::new(Served { helper: Mutex::new(helper), now, under_pressure, exits: false }));
        let raw = unsafe { bbn_fan_listen(std::ptr::null(), &server(served), std::ptr::null(), 1) };
        Listener { raw, served }
    }
}

impl<H: Hardware> Drop for Listener<H> {
    fn drop(&mut self) {
        unsafe { bbn_fan_listener_cancel(self.raw) };
    }
}

/// The privileged process: the SMC behind the helper's rules, on the launchd service, for as
/// long as launchd keeps it. Never returns, and never run by a test.
pub fn run_helper() -> ! {
    let now = crate::system::uptime;
    let helper = Helper::new(crate::system::Smc::open(), now());
    let served: &'static Served<crate::system::Smc> =
        Box::leak(Box::new(Served { helper: Mutex::new(helper), now, under_pressure: crate::system::under_thermal_pressure, exits: true }));
    let callbacks = server(served);
    let (service, identifier) = (CString::new(SERVICE).expect("a constant"), CString::new(APP_IDENTIFIER).expect("a constant"));
    unsafe {
        served.helper().hears_sleep = bbn_fan_hear_sleep(&callbacks) != 0;
        bbn_fan_start_clock(&callbacks, TICK);
        if bbn_fan_listen(service.as_ptr(), &callbacks, identifier.as_ptr(), 0).is_null() {
            std::process::exit(1);
        }
        bbn_fan_run_forever()
    }
}

/// The app's end of the connection, made at the first command and again after a disconnect.
pub struct Client {
    raw: *mut c_void,
    connect: Box<dyn Fn() -> *mut c_void + Send>,
    stopped: bool,
    pub timeout: f64,
}

// The connection is the system's and is made for use from any thread; one owner drives it.
unsafe impl Send for Client {}

impl Client {
    /// The launchd service's client. Only the app's `main` makes one.
    pub fn privileged() -> Client {
        let service = CString::new(SERVICE).expect("a constant");
        Client {
            raw: std::ptr::null_mut(),
            connect: Box::new(move || unsafe { bbn_fan_connect(service.as_ptr()) }),
            stopped: false,
            timeout: REPLY_TIMEOUT,
        }
    }

    /// A client of an anonymous listener in this process.
    pub fn of<H: Hardware + 'static>(listener: &Listener<H>) -> Client {
        let raw = listener.raw as usize;
        Client {
            raw: std::ptr::null_mut(),
            connect: Box::new(move || unsafe { bbn_fan_connect_listener(raw as *mut c_void) }),
            stopped: false,
            timeout: 5.0,
        }
    }
}

impl Sending for Client {
    fn send(&mut self, command: Command) -> Result<(), SendError> {
        if self.stopped {
            return Err(SendError::Failed("Fan control has shut down.".into()));
        }
        if self.raw.is_null() {
            self.raw = (self.connect)();
        }
        if self.raw.is_null() {
            return Err(SendError::Failed("The fan helper is unavailable.".into()));
        }
        let (operation, fan, rpm) = match command {
            Command::Ping => (0, 0, 0),
            Command::Set(fan, rpm) => (1, fan, rpm),
            Command::Automatic(fan) => (2, fan, 0),
            Command::Restore => (3, 0, 0),
        };
        let mut message: *mut c_char = std::ptr::null_mut();
        let status = unsafe { bbn_fan_send(self.raw, operation, fan, rpm, self.timeout, &mut message) };
        let text = taken(message).unwrap_or_default();
        match status {
            0 => Ok(()),
            1 => Err(SendError::Rejected(text)),
            _ => Err(SendError::Failed(text)),
        }
    }

    fn disconnect(&mut self) {
        if !self.raw.is_null() {
            unsafe { bbn_fan_disconnect(self.raw) };
            self.raw = std::ptr::null_mut();
        }
    }

    fn shutdown(&mut self) {
        self.stopped = true;
        self.disconnect();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn taken(text: *mut c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let out = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
    unsafe { bbn_fan_free(text) };
    Some(out)
}

/// The helper's registration with macOS (`SMAppService`). Every call reaches the registration
/// daemon and blocks for tens of milliseconds: never on the window's thread, never by a test.
pub struct SystemService;

impl SystemService {
    fn names() -> (CString, CString) {
        (CString::new(PLIST).expect("a constant"), CString::new(APP_IDENTIFIER).expect("a constant"))
    }
}

impl Registering for SystemService {
    fn status(&mut self) -> Option<Status> {
        let (plist, identifier) = Self::names();
        match unsafe { bbn_fan_service_status(plist.as_ptr(), identifier.as_ptr()) } {
            0 => Some(Status::NotRegistered),
            1 => Some(Status::Enabled),
            2 => Some(Status::RequiresApproval),
            3 => Some(Status::NotFound),
            _ => None,
        }
    }

    fn register(&mut self) -> Option<String> {
        let (plist, identifier) = Self::names();
        taken(unsafe { bbn_fan_service_register(plist.as_ptr(), identifier.as_ptr()) })
    }

    fn bundled(&self) -> bool {
        let exe = std::env::current_exe().ok();
        let contents = exe.as_deref().and_then(|exe| exe.parent()?.parent());
        contents.is_some_and(|contents| contents.join("Library/LaunchDaemons").join(PLIST).is_file())
    }

    fn unregister(&mut self) -> Result<(), String> {
        let (plist, identifier) = Self::names();
        match taken(unsafe { bbn_fan_service_unregister(plist.as_ptr(), identifier.as_ptr()) }) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

/// Opens System Settings where a helper is allowed. Only from a click in the app.
pub fn open_approval() {
    unsafe { bbn_fan_open_approval() };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pulse::Fan;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    /// Fans that are only written down, shared with the test that asks what was asked.
    #[derive(Clone, Default)]
    struct Recorded(Arc<Mutex<Held>>);

    /// The speeds held, and everything asked, in order.
    type Held = (BTreeMap<i64, i64>, Vec<String>);

    impl Hardware for Recorded {
        fn fans(&self) -> Option<Vec<Fan>> {
            let held = self.0.lock().unwrap();
            Some(
                (0..2)
                    .map(|id| Fan {
                        id,
                        name: format!("Fan {}", id + 1),
                        rpm: Some(2000.0),
                        minimum: Some(1200.0),
                        maximum: Some(6000.0),
                        target: held.0.get(&id).map(|rpm| *rpm as f64),
                        manual: Some(held.0.contains_key(&id)),
                    })
                    .collect(),
            )
        }

        fn set_fan(&mut self, id: i64, rpm: i64) -> Result<(), String> {
            let mut held = self.0.lock().unwrap();
            held.0.insert(id, rpm);
            held.1.push(format!("set {id} {rpm}"));
            Ok(())
        }

        fn automatic(&mut self, id: i64) -> Result<(), String> {
            let mut held = self.0.lock().unwrap();
            held.0.remove(&id);
            held.1.push(format!("auto {id}"));
            Ok(())
        }

        fn finish_control(&mut self) -> Result<(), String> {
            self.0.lock().unwrap().1.push("finish".into());
            Ok(())
        }
    }

    fn clock() -> f64 {
        100.0
    }

    fn calm() -> bool {
        false
    }

    fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..400 {
            if done() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("waited for {what}");
    }

    /// The four requests cross the connection and come back as done, refused or unanswered;
    /// a second client is not taken while the first is there; the client leaving gives the
    /// fans back. All in this process, over fans that are only written down.
    #[test]
    fn commands_cross_the_connection_and_the_clients_leaving_restores_the_fans() {
        let fans = Recorded::default();
        let listener = Listener::anonymous(Helper::new(fans.clone(), 0.0), clock, calm);
        let mut client = Client::of(&listener);
        assert_eq!(client.send(Command::Ping), Ok(()));
        assert_eq!(client.send(Command::Set(0, 3000)), Ok(()));
        assert_eq!(client.send(Command::Set(1, 4500)), Ok(()));
        assert_eq!(fans.0.lock().unwrap().0, BTreeMap::from([(0, 3000), (1, 4500)]));
        // The helper's own words come back as a refusal, not as a broken connection.
        match client.send(Command::Set(0, 90_000)) {
            Err(SendError::Rejected(message)) => assert!(message.contains("outside this fan"), "{message}"),
            other => panic!("{other:?}"),
        }
        assert!(fans.0.lock().unwrap().0.is_empty(), "the refusal restored macOS's cooling");
        assert_eq!(client.send(Command::Set(1, 2500)), Ok(()));
        assert_eq!(client.send(Command::Automatic(1)), Ok(()));
        assert_eq!(client.send(Command::Set(0, 2000)), Ok(()));

        // One client at a time: a second connection gets no answer.
        let mut second = Client::of(&listener);
        second.timeout = 1.0;
        assert!(matches!(second.send(Command::Set(1, 5000)), Err(SendError::Failed(_))));
        assert_eq!(fans.0.lock().unwrap().0, BTreeMap::from([(0, 2000)]));
        second.disconnect();

        // The first goes away with a fan held: the helper gives it back by itself.
        client.disconnect();
        until("the fan to go back", || fans.0.lock().unwrap().0.is_empty());
        until("the client to be forgotten", || listener.served.helper().client.is_none());
        assert_eq!(fans.0.lock().unwrap().1.last().map(String::as_str), Some("finish"));
        // And now another connection is taken; a shut-down client sends nothing more.
        assert_eq!(second.send(Command::Ping), Ok(()));
        assert_eq!(second.send(Command::Restore), Ok(()));
        second.shutdown();
        assert_eq!(second.send(Command::Ping), Err(SendError::Failed("Fan control has shut down.".into())));
    }
}
