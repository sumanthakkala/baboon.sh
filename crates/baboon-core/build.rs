fn main() {
    // The system's SQLite, for Crush's sessions (read-only).
    println!("cargo:rustc-link-lib=sqlite3");
    // Everything below is macOS's; what stands in for it on Linux is Rust (`src/linux`).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=csrc/ports.c");
    println!("cargo:rerun-if-changed=csrc/watch.c");
    cc::Build::new().file("csrc/ports.c").file("csrc/watch.c").warnings(true).compile("baboon_ports");
    // File-system events, for the worktree watcher.
    println!("cargo:rustc-link-lib=framework=CoreServices");
    // Other applications' windows, through Accessibility.
    println!("cargo:rerun-if-changed=csrc/ax.m");
    cc::Build::new().file("csrc/ax.m").flag("-fobjc-arc").warnings(true).compile("baboon_ax");
    // What the Pulse Deck reads of the Mac, and Keep Awake's power assertions.
    println!("cargo:rerun-if-changed=csrc/system.m");
    cc::Build::new().file("csrc/system.m").flag("-fobjc-arc").warnings(true).compile("baboon_system");
    // Other makers' Bluetooth batteries, through CoreBluetooth.
    println!("cargo:rerun-if-changed=csrc/bt.m");
    cc::Build::new().file("csrc/bt.m").flag("-fobjc-arc").warnings(true).compile("baboon_bt");
    println!("cargo:rustc-link-lib=framework=CoreBluetooth");
    // The fan helper's connection and its registration with macOS.
    println!("cargo:rerun-if-changed=csrc/fans.m");
    cc::Build::new().file("csrc/fans.m").flag("-fobjc-arc").warnings(true).compile("baboon_fans");
    println!("cargo:rustc-link-lib=framework=Security");
    println!("cargo:rustc-link-lib=framework=ServiceManagement");
    println!("cargo:rustc-link-lib=bsm");
    println!("cargo:rustc-link-lib=framework=IOKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=ApplicationServices");
}
