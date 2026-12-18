fn main() {
    println!("cargo:rerun-if-changed=csrc/ports.c");
    cc::Build::new().file("csrc/ports.c").warnings(true).compile("baboon_ports");
    // The system's SQLite, for Crush's sessions (read-only).
    println!("cargo:rustc-link-lib=sqlite3");
}
