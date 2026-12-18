fn main() {
    println!("cargo:rerun-if-changed=csrc/ports.c");
    println!("cargo:rerun-if-changed=csrc/watch.c");
    cc::Build::new().file("csrc/ports.c").file("csrc/watch.c").warnings(true).compile("baboon_ports");
    // The system's SQLite, for Crush's sessions (read-only).
    println!("cargo:rustc-link-lib=sqlite3");
    // File-system events, for the worktree watcher.
    println!("cargo:rustc-link-lib=framework=CoreServices");
    // Other applications' windows, through Accessibility.
    println!("cargo:rerun-if-changed=csrc/ax.m");
    cc::Build::new().file("csrc/ax.m").flag("-fobjc-arc").warnings(true).compile("baboon_ax");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=ApplicationServices");
}
