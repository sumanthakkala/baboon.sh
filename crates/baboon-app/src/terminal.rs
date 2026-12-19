//! A hosted terminal's page.

use crate::controls::empty_state;
use crate::shell::Shell;
use gpui::{prelude::*, AnyElement, Context};

pub fn page(shell: &Shell, _id: &str, _cx: &mut Context<Shell>) -> AnyElement {
    empty_state(
        &shell.palette,
        "terminal",
        "Terminal",
        "The terminal's screen is on its way in the Rust app; the shell itself is running.",
        None,
    )
    .size_full()
    .into_any_element()
}
