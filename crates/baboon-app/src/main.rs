use gpui::{prelude::*, px, size, App, Bounds, WindowBounds, WindowOptions};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.0), px(600.0)), cx);
        cx.open_window(WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() }, |_, cx| cx.new(|_| baboon_app::Hello))
            .detach_and_log_err(cx);
        cx.activate(true);
    });
}
