//! The fan helper: the one privileged process of Baboon.sh. launchd starts it when the app
//! connects (`resources/LaunchDaemons`), and it leaves by itself a minute after the last
//! client with nothing held.
//!
//! Everything it will do is in `baboon_core::pulse::helper`; whom it answers is in
//! `baboon_core::pulse::fan_wire`. It takes no arguments and reads no file.

#[cfg(target_os = "macos")]
fn main() {
    baboon_core::pulse::fan_wire::run_helper()
}

/// Only a Mac's fans are the app's to set.
#[cfg(not(target_os = "macos"))]
fn main() {}
