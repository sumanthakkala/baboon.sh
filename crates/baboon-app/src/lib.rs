//! Baboon.sh's window, in GPUI.

use gpui::{div, prelude::*, rgb, Context, Window};

pub struct Hello;

impl Render for Hello {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgb(0x141414)).text_color(rgb(0xffffff)).p_4().child("Baboon.sh")
    }
}
