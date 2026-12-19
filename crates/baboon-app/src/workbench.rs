//! A pod's Workbench: its agents, terminals, servers, changes, files and history.

use crate::controls::empty_state;
use crate::shell::Shell;
use baboon_core::panes::Target;
use gpui::{prelude::*, Context, Div, Window};

pub fn page(shell: &Shell, target: &Target, _window: &mut Window, _cx: &mut Context<Shell>) -> Div {
    empty_state(&shell.palette, "sidebar", &shell.tab_title(target), "The Workbench is on its way in the Rust app.", None).size_full()
}
