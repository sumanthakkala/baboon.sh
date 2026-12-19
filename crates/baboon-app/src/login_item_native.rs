//! Launch at login: the app registered with the system as its own login item
//! (`SMAppService.mainAppService`). Only an app bundle has an identity
//! to register, and only `main.rs` hands this to the window; a test never reaches it.

use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_foundation::NSError;

#[link(name = "ServiceManagement", kind = "framework")]
extern "C" {}

/// Registers the app to open at login, or takes it off. A blocking call to the system's
/// service manager: run it off the window's thread.
pub fn set(enabled: bool) -> Result<(), String> {
    let class = AnyClass::get(c"SMAppService").ok_or_else(|| "the system's service manager is not available".to_string())?;
    // SAFETY: `mainAppService` is a class method returning the app's service, never nil on a
    // system that has the class; the register methods take an out-pointer for an NSError.
    unsafe {
        let service: *mut AnyObject = msg_send![class, mainAppService];
        if service.is_null() {
            return Err("this app has no login item to register".into());
        }
        let mut error: *mut NSError = std::ptr::null_mut();
        let done: Bool = if enabled {
            msg_send![service, registerAndReturnError: &mut error]
        } else {
            msg_send![service, unregisterAndReturnError: &mut error]
        };
        if done.as_bool() {
            return Ok(());
        }
        Err(error.as_ref().map(|error| error.localizedDescription().to_string()).unwrap_or_else(|| "the system refused".into()))
    }
}

/// The login item, for an app run from its bundle; `None` for a bare binary, which has no
/// identity the service manager would register.
pub fn for_this_app() -> Option<crate::shell::LoginItem> {
    let executable = std::env::current_exe().ok()?;
    baboon_core::update::bundle_of(&executable)?;
    Some(std::sync::Arc::new(set))
}
