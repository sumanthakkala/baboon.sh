//! A sidebar and what stands beside it, with a divider between them that drags.
//!
//! The width is a stored setting per page. While the divider is held the width lives here, so
//! the setting is written once, on release; the drag is measured from where the pointer was
//! pressed, in the window's own space, which stands still while the divider moves.

use crate::shell::Shell;
use crate::theme::{pt, Palette};
use baboon_core::window::WindowPrefs;
use gpui::{div, prelude::*, px, Context, Div, MouseButton, Stateful};

/// The pages whose sidebar can be dragged wider or narrower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    Workbench,
    GitOps,
    Grotto,
    /// The Commit Graph: its commits, and the commit picked beside them.
    Graph,
}

impl Split {
    /// The narrowest and the widest the sidebar goes.
    pub fn range(self) -> (f32, f32) {
        match self {
            Split::Workbench => (260.0, 460.0),
            Split::GitOps => (240.0, 420.0),
            Split::Grotto => (220.0, 380.0),
            Split::Graph => (380.0, 2000.0),
        }
    }

    /// What the page beside the sidebar is always left.
    pub fn trailing_minimum(self) -> f32 {
        match self {
            Split::Workbench | Split::GitOps => 420.0,
            Split::Grotto => 460.0,
            Split::Graph => 320.0,
        }
    }

    fn keys(self) -> &'static [&'static str] {
        match self {
            Split::Workbench => &["workbenchSidebarWidth"],
            Split::GitOps => &["gitOpsSidebarWidth"],
            Split::Grotto => &["grotto", "sidebarWidth"],
            Split::Graph => &["graphListWidth"],
        }
    }

    pub fn stored(self, prefs: &WindowPrefs) -> f32 {
        match self {
            Split::Workbench => prefs.workbench_sidebar,
            Split::GitOps => prefs.git_ops_sidebar,
            Split::Grotto => prefs.grotto_sidebar,
            Split::Graph => prefs.graph_list,
        }
    }

    fn store(self, prefs: &mut WindowPrefs, width: f32) {
        match self {
            Split::Workbench => prefs.workbench_sidebar = width,
            Split::GitOps => prefs.git_ops_sidebar = width,
            Split::Grotto => prefs.grotto_sidebar = width,
            Split::Graph => prefs.graph_list = width,
        }
    }

    /// A width held to the range, and to what the page beside it must keep of `total`.
    pub fn clamped(self, width: f32, total: f32) -> f32 {
        let (least, most) = self.range();
        let most = most.min(total - self.trailing_minimum() - 1.0).max(least);
        width.clamp(least, most)
    }
}

/// A divider held: where the pointer was pressed, the width then, and the width now.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitDrag {
    pub split: Split,
    /// Along the window, in pixels.
    pub start: f32,
    pub from: f32,
    pub width: f32,
    pub total: f32,
}

impl Shell {
    /// How wide a page's sidebar is, of `total` points: under the pointer while its divider is
    /// held, otherwise as stored.
    pub fn split_width(&self, split: Split, total: f32) -> f32 {
        match &self.split_drag {
            Some(drag) if drag.split == split => drag.width,
            _ => split.clamped(split.stored(&self.snapshot.prefs), total),
        }
    }

    pub fn begin_split_drag(&mut self, split: Split, total: f32, position: f32, cx: &mut Context<Self>) {
        let from = self.split_width(split, total);
        self.split_drag = Some(SplitDrag { split, start: position, from, width: from, total });
        cx.notify();
    }

    /// The pointer moved with the divider held: the width is what it was plus the travel.
    pub fn drag_split(&mut self, position: f32, cx: &mut Context<Self>) {
        let zoom = (self.snapshot.zoom as f32).max(0.1);
        let Some(drag) = self.split_drag.as_mut() else { return };
        let width = drag.split.clamped(drag.from + (position - drag.start) / zoom, drag.total);
        if width != drag.width {
            drag.width = width;
            cx.notify();
        }
    }

    /// The divider was let go: the width under the pointer becomes the setting, written once.
    pub fn drop_split(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.split_drag.take() else { return };
        if drag.width != drag.from {
            let (split, width) = (drag.split, drag.width.round());
            split.store(&mut std::sync::Arc::make_mut(&mut self.snapshot).prefs, width);
            self.ask(move |api| {
                api.engine.set_setting(split.keys(), serde_json::json!(f64::from(width)));
            });
        }
        cx.notify();
    }
}

/// The hairline between a sidebar and its page, with a grab area a few points wide on either
/// side of it; in the accent while held.
pub fn divider(shell: &Shell, split: Split, total: f32, cx: &mut Context<Shell>) -> Stateful<Div> {
    let palette: &Palette = &shell.palette;
    let held = shell.split_drag.as_ref().is_some_and(|drag| drag.split == split);
    let name = match split {
        Split::Workbench => "split-workbench",
        Split::GitOps => "split-git-ops",
        Split::Grotto => "split-grotto",
        Split::Graph => "split-graph",
    };
    div()
        .id(name)
        .relative()
        .flex_none()
        .w(px(1.0))
        .h_full()
        .bg(if held { palette.accent.opacity(0.6) } else { palette.primary(0.12) })
        .hover(|style| style.bg(palette.accent.opacity(0.6)))
        .child(div().absolute().top_0().left(pt(-4.0)).w(pt(9.0)).h_full().cursor_col_resize().on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                this.begin_split_drag(split, total, event.position.x.into(), cx);
                cx.stop_propagation();
            }),
        ))
}

/// While a divider is held the whole window follows the pointer, wherever it goes.
pub fn overlay(shell: &Shell, cx: &mut Context<Shell>) -> Option<Div> {
    shell.split_drag.as_ref()?;
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .cursor_col_resize()
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    // Let go outside the window: the release never arrived.
                    this.drop_split(cx);
                    return;
                }
                this.drag_split(event.position.x.into(), cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_split(cx))),
    )
}
