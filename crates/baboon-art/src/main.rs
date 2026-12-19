//! Draws the app's icon and menu bar glyph into `resources/` and packs the icon with
//! `iconutil`: `cargo run -p baboon-art` (or `make icon`). `baboon-art <folder>` writes
//! somewhere else; `--no-icns` stops before `iconutil`, leaving the iconset's pictures.

fn main() {
    let mut folder = std::path::PathBuf::from("resources");
    let mut pack = true;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--no-icns" => pack = false,
            other => folder = other.into(),
        }
    }
    let iconset = match baboon_art::write_all(&folder) {
        Ok(iconset) => iconset,
        Err(problem) => {
            eprintln!("{problem}");
            std::process::exit(1);
        }
    };
    if !pack {
        println!("wrote {}", iconset.display());
        return;
    }
    let icns = folder.join("AppIcon.icns");
    let packed = std::process::Command::new("/usr/bin/iconutil").args(["-c", "icns"]).arg(&iconset).arg("-o").arg(&icns).status();
    let _ = std::fs::remove_dir_all(&iconset);
    match packed {
        Ok(status) if status.success() => println!("wrote {}", icns.display()),
        _ => {
            eprintln!("iconutil failed");
            std::process::exit(1);
        }
    }
}
