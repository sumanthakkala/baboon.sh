//! The app's own icon: the looks it comes in (drawn by `baboon-art`), and the one chosen in
//! Settings → Appearance.
//!
//! The bundle carries the first look, which the Finder shows always and the Dock while the app
//! is not running: changing it there would mean writing into the signed bundle. The look chosen
//! is worn by the running app (`dock_icon_native`), and in its own panels.

use crate::shell::Shell;
use baboon_core::Engine;
use std::sync::{Arc, OnceLock};

/// The setting's key.
const KEY: &str = "appIcon";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppIcon {
    /// The bundle's own.
    #[default]
    Shades,
    Silver,
    Golden,
}

/// Puts a look on the app's tile in the Dock; `None` is the bundle's own icon.
pub type DockIcon = std::rc::Rc<dyn Fn(Option<&'static [u8]>)>;

impl AppIcon {
    pub const ALL: [AppIcon; 3] = [AppIcon::Shades, AppIcon::Silver, AppIcon::Golden];

    pub fn id(self) -> &'static str {
        match self {
            AppIcon::Shades => "shades",
            AppIcon::Silver => "silver",
            AppIcon::Golden => "golden",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            AppIcon::Shades => "Shades",
            AppIcon::Silver => "Silver",
            AppIcon::Golden => "Golden",
        }
    }

    /// The look the settings name, or the bundle's for none and for one this build does not know.
    pub fn chosen(engine: &Engine) -> AppIcon {
        let id = engine.setting_at(&[KEY]).and_then(|value| value.as_str());
        AppIcon::ALL.into_iter().find(|icon| Some(icon.id()) == id).unwrap_or_default()
    }

    /// The picture for the app's own panels, twice the largest size they draw it at.
    pub fn small(self) -> Arc<gpui::Image> {
        static IMAGES: OnceLock<[Arc<gpui::Image>; 3]> = OnceLock::new();
        let images = IMAGES.get_or_init(|| {
            AppIcon::ALL.map(|icon| {
                let bytes: &[u8] = match icon {
                    AppIcon::Shades => include_bytes!("../../../resources/icons/shades-128.png"),
                    AppIcon::Silver => include_bytes!("../../../resources/icons/silver-128.png"),
                    AppIcon::Golden => include_bytes!("../../../resources/icons/golden-128.png"),
                };
                Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.to_vec()))
            })
        });
        images[self as usize].clone()
    }

    /// What the Dock is handed: nothing for the bundle's own icon, which it has already.
    fn for_dock(self) -> Option<&'static [u8]> {
        match self {
            AppIcon::Shades => None,
            AppIcon::Silver => Some(include_bytes!("../../../resources/icons/silver-512.png")),
            AppIcon::Golden => Some(include_bytes!("../../../resources/icons/golden-512.png")),
        }
    }
}

impl Shell {
    /// The Dock shows the look the snapshot names.
    pub fn wear_icon(&self) {
        if let Some(dock) = &self.dock_icon {
            dock(self.snapshot.app_icon.for_dock());
        }
    }

    pub(crate) fn choose_icon(&mut self, icon: AppIcon) {
        if self.snapshot.app_icon == icon {
            return;
        }
        self.edit(|snapshot| snapshot.app_icon = icon);
        self.wear_icon();
        self.ask(move |api| {
            api.engine.set_setting(&[KEY], icon.id().into());
        });
    }
}
