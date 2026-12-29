//! Where the window was: its size, its place and its display, kept in `window.json` in the data
//! folder and used the next time the app opens, after a quit, an update or a reinstall alike.
//!
//! It is written a moment after the window last moved or changed size, not only as the app
//! quits: `app.quit` over the socket, a kill or a crash ends the process with no goodbye. A file
//! that cannot be read costs only the place; the window opens in the middle, as on a first launch.

use gpui::{point, px, size, App, Bounds, Context, DisplayId, Pixels, Size, Window, WindowBounds};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const FILE: &str = "window.json";
/// The smallest the window goes.
pub const SMALLEST: Size<Pixels> = size(px(baboon_core::toolbar::SMALLEST_WINDOW), px(480.0));
/// What it opens at the first time.
const FIRST: Size<Pixels> = size(px(1320.0), px(860.0));
/// How long the window has been still before its place is written: a drag is one write.
pub const STILL: Duration = Duration::from_millis(400);
/// How much of the window's top bar is always left on the screen, to take hold of.
const HOLD: Size<Pixels> = size(px(160.0), px(40.0));

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// The display's own identifier, the same from one start of the Mac to the next.
    pub display: Option<String>,
    /// From the display's top left corner. In full screen, what the window goes back to.
    pub bounds: Bounds<Pixels>,
    pub full_screen: bool,
}

impl Place {
    /// Where the window is, or none when the system cannot say.
    pub fn of(window: &Window, cx: &App) -> Option<Place> {
        let (bounds, full_screen) = match window.window_bounds() {
            WindowBounds::Fullscreen(bounds) => (bounds, true),
            WindowBounds::Windowed(bounds) | WindowBounds::Maximized(bounds) => (bounds, false),
        };
        // What GPUI answers for a window on no screen (the app hidden, its display just gone).
        let nowhere = Bounds::new(point(px(0.0), px(0.0)), gpui::DEFAULT_WINDOW_SIZE);
        if bounds == nowhere || bounds.size.width < px(100.0) || bounds.size.height < px(100.0) {
            return None;
        }
        let display = window.display(cx).and_then(|display| display.uuid().ok()).map(|id| id.to_string());
        Some(Place { display, bounds, full_screen })
    }

    fn to_json(&self) -> Value {
        json!({
            "display": self.display,
            "x": f32::from(self.bounds.origin.x),
            "y": f32::from(self.bounds.origin.y),
            "width": f32::from(self.bounds.size.width),
            "height": f32::from(self.bounds.size.height),
            "fullScreen": self.full_screen,
        })
    }

    fn from_json(value: &Value) -> Option<Place> {
        let number = |key: &str| value.get(key)?.as_f64().map(|number| px(number as f32));
        Some(Place {
            display: value.get("display").and_then(Value::as_str).map(str::to_string),
            bounds: Bounds::new(point(number("x")?, number("y")?), size(number("width")?, number("height")?)),
            full_screen: value.get("fullScreen").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    pub fn load(path: &Path) -> Option<Place> {
        Place::from_json(&serde_json::from_slice(&std::fs::read(path).ok()?).ok()?)
    }

    /// The whole file beside the old one, then in its place.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let beside = path.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&beside, self.to_json().to_string())?;
        std::fs::rename(&beside, path)
    }
}

/// The kept place on the screen there is now, `room` being what the menu bar and the Dock leave.
/// Exactly where it was if it still fits and can be taken hold of; no bigger than the room, and
/// brought back within reach, if the display is another or has changed.
fn fitted(kept: Bounds<Pixels>, room: Bounds<Pixels>) -> Bounds<Pixels> {
    let within = |length: Pixels, least: Pixels, most: Pixels| length.min(most).max(least);
    let width = within(kept.size.width, SMALLEST.width, room.size.width);
    let height = within(kept.size.height, SMALLEST.height, room.size.height);
    let x = within(kept.origin.x, room.left() + HOLD.width - width, room.right() - HOLD.width);
    let y = within(kept.origin.y, room.top(), room.bottom() - HOLD.height);
    Bounds::new(point(x, y), size(width, height))
}

/// What to open the window with: where it was, or the middle of the main display.
pub fn opening(path: &Path, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let Some(place) = Place::load(path) else {
        return (WindowBounds::Windowed(Bounds::centered(None, FIRST, cx)), None);
    };
    let named = |display: &std::rc::Rc<dyn gpui::PlatformDisplay>| display.uuid().ok().map(|id| id.to_string());
    let same = cx.displays().into_iter().find(|display| place.display.is_some() && named(display) == place.display);
    let bounds = match &same {
        Some(display) => fitted(place.bounds, display.visible_bounds()),
        // Its display is not connected: the same size, in the middle of the main one.
        None => {
            let room = cx.primary_display().map_or(place.bounds, |display| display.visible_bounds());
            let size = fitted(place.bounds, room).size;
            Bounds::centered(None, size, cx)
        }
    };
    let bounds = if place.full_screen { WindowBounds::Fullscreen(bounds) } else { WindowBounds::Windowed(bounds) };
    (bounds, same.map(|display| display.id()))
}

/// Keeps `path` up to date with the window, from now until it closes.
pub fn watch<T: 'static>(path: PathBuf, window: &mut Window, cx: &mut Context<T>) {
    let mut waiting: Option<gpui::Task<()>> = None;
    cx.observe_window_bounds(window, move |_, window, cx| {
        let path = path.clone();
        // The wait before this one is dropped with its write: only the last of a drag is kept.
        drop(waiting.replace(cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(STILL).await;
            let Ok(Some(place)) = cx.update(|window, cx| Place::of(window, cx)) else { return };
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = place.save(&path) {
                        eprintln!("Baboon.sh: the window's place was not kept: {error}");
                    }
                })
                .await;
        })));
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn a_window_opens_where_it_was_as_long_as_it_can_be_reached() {
        let room = at(0.0, 30.0, 1500.0, 900.0);
        for same in [at(100.0, 80.0, 1200.0, 700.0), at(0.0, 30.0, 1500.0, 900.0), at(-400.0, 500.0, 1200.0, 800.0)] {
            assert_eq!(fitted(same, room), same);
        }
        assert_eq!(fitted(at(0.0, 30.0, 2500.0, 1400.0), room), at(0.0, 30.0, 1500.0, 900.0), "no bigger than the display");
        assert_eq!(fitted(at(2000.0, 1200.0, 900.0, 600.0), room), at(1340.0, 890.0, 900.0, 600.0), "back within reach");
        assert_eq!(fitted(at(-3000.0, -50.0, 900.0, 600.0), room), at(-740.0, 30.0, 900.0, 600.0));
        assert_eq!(fitted(at(10.0, 40.0, 5.0, 5.0), room).size, SMALLEST);
    }

    #[test]
    fn a_place_is_read_back_as_it_was_written() {
        let path = std::env::temp_dir().join(format!("baboon-window-{}.json", std::process::id()));
        let place = Place { display: Some("DEMO-123".into()), bounds: at(-12.5, 40.0, 1111.0, 777.0), full_screen: true };
        place.save(&path).unwrap();
        assert_eq!(Place::load(&path), Some(place));
        std::fs::write(&path, "{ not a place").unwrap();
        assert_eq!(Place::load(&path), None);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(Place::load(&path), None);
    }
}
