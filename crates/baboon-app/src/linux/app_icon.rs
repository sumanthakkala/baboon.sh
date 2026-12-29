//! An application's icon, found as the desktop finds it: the `.desktop` file that starts the
//! program names an icon, and the icon theme's folders hold the picture.
//!
//! Called off the main thread and once per app, as on a Mac.

use std::path::{Path, PathBuf};

/// The folders applications describe themselves in, the user's own first.
fn shares() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let mut all = vec![home.join(".local/share"), home.join(".local/share/flatpak/exports/share")];
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    all.extend(system.split(':').filter(|path| !path.is_empty()).map(PathBuf::from));
    all.extend(["/usr/share", "/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"].map(PathBuf::from));
    all.dedup();
    all
}

/// The icon of the program at `path`, as PNG or SVG. None when nothing says.
pub fn png(path: &str) -> Option<Vec<u8>> {
    find(path, &shares())
}

fn find(path: &str, shares: &[PathBuf]) -> Option<Vec<u8>> {
    let program = Path::new(path).file_name()?.to_string_lossy().into_owned();
    let named = shares.iter().find_map(|share| {
        let entries = std::fs::read_dir(share.join("applications")).ok()?;
        entries.flatten().find_map(|entry| {
            let file = entry.path();
            (file.extension()? == "desktop").then_some(())?;
            icon_of(&std::fs::read_to_string(&file).ok()?, &program)
        })
    });
    let icon = named.unwrap_or(program);
    if icon.starts_with('/') {
        return picture(Path::new(&icon));
    }
    // The smallest that is sharp on a tile at twice the size, then larger ones, then a drawing.
    let sizes = ["64x64", "96x96", "128x128", "256x256", "512x512", "48x48"];
    for share in shares {
        for theme in ["icons/hicolor", "icons/Yaru", "icons/Adwaita"] {
            let theme = share.join(theme);
            let sized = sizes.iter().map(|size| theme.join(size).join("apps").join(format!("{icon}.png")));
            let drawn = std::iter::once(theme.join("scalable/apps").join(format!("{icon}.svg")));
            if let Some(found) = sized.chain(drawn).find_map(|file| picture(&file)) {
                return Some(found);
            }
        }
        if let Some(found) = picture(&share.join("pixmaps").join(format!("{icon}.png"))) {
            return Some(found);
        }
    }
    None
}

fn picture(file: &Path) -> Option<Vec<u8>> {
    let size = std::fs::metadata(file).ok()?.len();
    (size < 2 << 20).then(|| std::fs::read(file).ok()).flatten()
}

/// The icon a `.desktop` file names, when `program` is what it starts.
fn icon_of(text: &str, program: &str) -> Option<String> {
    // Only the application's own section: the ones after it are its menu's actions.
    let section = text.split("[Desktop Entry]").nth(1)?.split("\n[").next()?;
    let value = |key: &str| section.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix('=').map(str::trim));
    let starts = |command: &str| {
        let word = command.split_whitespace().find(|word| *word != "env" && !word.contains('='));
        word.is_some_and(|word| word.trim_matches('"').rsplit('/').next() == Some(program))
    };
    let matches = value("TryExec").is_some_and(starts) || value("Exec").is_some_and(starts);
    matches.then(|| value("Icon").map(str::to_string)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_apps_icon_is_the_one_its_desktop_file_names() {
        let entry =
            "[Desktop Entry]\nName=Acme Edit\nExec=env ONE=1 /opt/acme/acme-edit --new %F\nIcon=acme\n\n[Desktop Action new]\nIcon=other\n";
        assert_eq!(icon_of(entry, "acme-edit").as_deref(), Some("acme"));
        assert_eq!(icon_of(entry, "edit"), None);

        let base = std::env::temp_dir().join(format!("baboon-icons-{}", std::process::id()));
        std::fs::create_dir_all(base.join("applications")).unwrap();
        std::fs::create_dir_all(base.join("icons/hicolor/128x128/apps")).unwrap();
        std::fs::write(base.join("applications/acme.desktop"), entry).unwrap();
        std::fs::write(base.join("icons/hicolor/128x128/apps/acme.png"), b"picture").unwrap();
        assert_eq!(find("/usr/bin/acme-edit", std::slice::from_ref(&base)), Some(b"picture".to_vec()));
        assert_eq!(find("/usr/bin/nothing", std::slice::from_ref(&base)), None);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
