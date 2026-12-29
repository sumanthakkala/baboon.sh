//! Launch at login: a file in the desktop's autostart folder, which every desktop reads.

use std::path::{Path, PathBuf};

const FILE: &str = "sh.baboon.Baboon.desktop";

fn folder() -> Option<PathBuf> {
    let set = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    Some(set.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?.join("autostart"))
}

/// What starts the app: the AppImage itself when it runs from one, whose inside is mounted
/// somewhere else every time.
fn program() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok())
}

fn write(folder: &Path, program: &Path, enabled: bool) -> Result<(), String> {
    let file = folder.join(FILE);
    if !enabled {
        return match std::fs::remove_file(&file) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    // Inside quotes, these four are the ones the format has escaped.
    let quoted: String =
        program.to_string_lossy().chars().flat_map(|c| "\"`$\\".contains(c).then_some('\\').into_iter().chain([c])).collect();
    let entry =
        format!("[Desktop Entry]\nType=Application\nName=Baboon.sh\nExec=\"{quoted}\"\nIcon=baboon\nX-GNOME-Autostart-enabled=true\n");
    std::fs::write(&file, entry).map_err(|error| error.to_string())
}

pub fn set(enabled: bool) -> Result<(), String> {
    let folder = folder().ok_or("there is no home folder")?;
    write(&folder, &program().ok_or("the app does not know where it is")?, enabled)
}

pub fn for_this_app() -> Option<crate::shell::LoginItem> {
    Some(std::sync::Arc::new(set))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_autostart_file_comes_and_goes() {
        let folder = std::env::temp_dir().join(format!("baboon-autostart-{}", std::process::id()));
        write(&folder, Path::new("/opt/A \"b\"/baboon-app"), true).unwrap();
        let text = std::fs::read_to_string(folder.join(FILE)).unwrap();
        assert!(text.contains("Exec=\"/opt/A \\\"b\\\"/baboon-app\"\n"), "{text}");
        write(&folder, Path::new("/x"), false).unwrap();
        assert!(!folder.join(FILE).exists());
        write(&folder, Path::new("/x"), false).expect("already gone is off");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
