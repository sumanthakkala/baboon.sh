//! Renders the window's views offscreen, with real text and the real renderer, into PNGs:
//! what a view looks like is checked by looking at it. No window is opened on the desktop.

use gpui::{prelude::*, px, size, HeadlessAppContext};
use std::sync::Arc;

fn context() -> HeadlessAppContext {
    let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
    HeadlessAppContext::with_platform(text, Arc::new(()), gpui_platform::current_headless_renderer)
}

fn out(name: &str) -> std::path::PathBuf {
    let dir = std::env::var_os("BABOON_RENDER_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("baboon-render"));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(format!("{name}.png"))
}

#[test]
fn hello_renders() {
    let mut cx = context();
    let window = cx.open_window(size(px(600.0), px(300.0)), |_, cx| cx.new(|_| baboon_app::Hello)).unwrap();
    cx.run_until_parked();
    let image = cx.capture_screenshot(window.into()).unwrap();
    assert!(image.width() >= 600);
    image.save(out("hello")).unwrap();
}
