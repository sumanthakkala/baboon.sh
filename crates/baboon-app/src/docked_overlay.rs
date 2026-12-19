//! What a tile dragged over the docked area shows above the docked windows.
//!
//! The docked windows belong to other apps and sit over this window's area, so anything this
//! window draws there is under them. While a tile is dragged, a borderless pop-up of its own —
//! above every app's windows, letting every click through — draws the layout as it is (a pane
//! per app with its icon and name, an empty pane dashed), the part of a pane the drop would take,
//! and the icon under the pointer with a word on what would happen. The drag itself stays this
//! window's: GPUI keeps a drag with the window it began in, so the drop lands in the area
//! whatever is drawn over it, and the layout changes only then.

use crate::docked::DraggedApp;
use crate::shell::Shell;
use crate::theme::pt;
use baboon_core::docked::{Drop, Edge, Path, PANE_GAP};
use baboon_core::windows::Rect;
use gpui::{
    div, point, prelude::*, px, size, Bounds, Context, Hsla, Image, Pixels, Point, Window, WindowBackgroundAppearance, WindowBounds,
    WindowHandle, WindowKind, WindowOptions,
};
use std::sync::Arc;

/// A pane as the overlay draws it, in the overlay's own space.
#[derive(Clone)]
pub struct OverlayPane {
    pub path: Path,
    pub name: Option<String>,
    pub icon: Option<Arc<Image>>,
    pub rect: Bounds<Pixels>,
}

pub struct Overlay {
    pub panes: Vec<OverlayPane>,
    pub zone: Option<Drop>,
    pub pointer: Point<Pixels>,
    pub name: String,
    pub icon: Option<Arc<Image>>,
    /// Over the row: the drop would move the tile there.
    pub over_row: bool,
    accent: Hsla,
}

impl Overlay {
    /// What letting go would do.
    pub fn caption(&self) -> String {
        if self.over_row {
            return "Move in the row".into();
        }
        let name = &self.name;
        match self.zone.as_ref().map(|zone| zone.edge) {
            None => name.clone(),
            Some(None) => format!("Put {name} here"),
            Some(Some(Edge::Left)) => format!("{name} on the left"),
            Some(Some(Edge::Right)) => format!("{name} on the right"),
            Some(Some(Edge::Top)) => format!("{name} above"),
            Some(Some(Edge::Bottom)) => format!("{name} below"),
        }
    }
}

fn icon_face(icon: Option<&Arc<Image>>, side: f32, fallback: &str) -> gpui::AnyElement {
    match icon {
        Some(image) => gpui::img(image.clone()).size(pt(side)).into_any_element(),
        None => crate::icons::icon(fallback).size(pt(side * 0.65)).text_color(gpui::white()).into_any_element(),
    }
}

impl Render for Overlay {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let white = gpui::white();
        let mut layer = div().relative().size_full().bg(gpui::black().opacity(0.28));
        for pane in &self.panes {
            let zone = self.zone.as_ref().filter(|zone| zone.path == pane.path).map(|zone| {
                let part = baboon_core::docked::zone_rect(zone.edge, (1.0, 1.0));
                div()
                    .absolute()
                    .left(gpui::relative(part.x as f32))
                    .top(gpui::relative(part.y as f32))
                    .w(gpui::relative(part.width as f32))
                    .h(gpui::relative(part.height as f32))
                    .rounded(px(10.0))
                    .bg(self.accent.opacity(0.35))
                    .border_2()
                    .border_color(self.accent)
            });
            let mut frame = div()
                .absolute()
                .left(pane.rect.origin.x + px(4.0))
                .top(pane.rect.origin.y + px(4.0))
                .w(pane.rect.size.width - px(8.0))
                .h(pane.rect.size.height - px(8.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(white.opacity(0.55))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(icon_face(pane.icon.as_ref(), 48.0, "plus"))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(white)
                        .child(pane.name.clone().unwrap_or_else(|| "Empty".into())),
                )
                .children(zone);
            if pane.name.is_none() {
                frame = frame.border_dashed();
            }
            layer = layer.child(frame);
        }
        // The icon rides under the pointer; a small label says what would happen.
        layer.child(
            div()
                .absolute()
                .left(self.pointer.x - px(22.0))
                .top(self.pointer.y - px(22.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(icon_face(self.icon.as_ref(), 44.0, "dock"))
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded_full()
                        .whitespace_nowrap()
                        .bg(gpui::black().opacity(0.7))
                        .text_size(px(11.0))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(white)
                        .child(self.caption()),
                ),
        )
    }
}

impl Shell {
    /// The overlay as it would be drawn now: the panes in the area's own space.
    fn docked_overlay_panes(&self, size: (f64, f64)) -> Vec<OverlayPane> {
        let (panes, _) = self.docked_layout().resolve(Rect::new(0.0, 0.0, size.0, size.1), PANE_GAP);
        panes
            .into_iter()
            .map(|pane| {
                let app = pane.app.as_deref().and_then(|id| self.docked.settings.apps.iter().find(|app| app.id() == id));
                OverlayPane {
                    path: pane.path,
                    name: app.map(|app| app.name.clone()),
                    icon: app.and_then(|app| self.app_icons.image(&app.path)),
                    rect: Bounds::new(point(px(pane.rect.x as f32), px(pane.rect.y as f32)), size_of(pane.rect.width, pane.rect.height)),
                }
            })
            .collect()
    }

    /// A tile dragged anywhere while the tab shows: the overlay opens over the area the first
    /// time, and follows the pointer after.
    pub(crate) fn docked_overlay_follow(
        &mut self,
        dragged: &DraggedApp,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.docked.showing || self.docked.windowing.is_none() {
            return;
        }
        let Some(area) = self.docked_area_bounds() else { return };
        let local = pointer - area.origin;
        let over_row = self.docked_slot(&dragged.id, pointer).is_some();
        let zone = if over_row { None } else { self.docked.drop_zone.clone() };
        match self.docked.overlay {
            Some(handle) => {
                let _ = handle.update(cx, |overlay, _, cx| {
                    if overlay.pointer != local || overlay.zone != zone || overlay.over_row != over_row {
                        overlay.pointer = local;
                        overlay.zone = zone;
                        overlay.over_row = over_row;
                        cx.notify();
                    }
                });
            }
            None if !self.docked.overlay_opening => {
                self.docked.overlay_opening = true;
                let entry = self.docked.settings.apps.iter().find(|app| app.id() == dragged.id).cloned();
                let overlay = Overlay {
                    panes: self.docked_overlay_panes((f64::from(f32::from(area.size.width)), f64::from(f32::from(area.size.height)))),
                    zone,
                    pointer: local,
                    name: dragged.name.clone(),
                    icon: entry.and_then(|entry| self.app_icons.image(&entry.path)),
                    over_row,
                    accent: self.palette.accent,
                };
                // In GPUI's own coordinates, which it reads back the same way: the window's
                // display, and the area's place in the window added to the window's.
                let origin = window.bounds().origin + area.origin;
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(origin, area.size))),
                    titlebar: None,
                    focus: false,
                    show: true,
                    kind: WindowKind::PopUp,
                    is_movable: false,
                    is_resizable: false,
                    is_minimizable: false,
                    display_id: window.display(cx).map(|display| display.id()),
                    window_background: WindowBackgroundAppearance::Transparent,
                    ..Default::default()
                };
                let opened = cx.open_window(options, move |_, cx| cx.new(|_| overlay));
                cx.spawn(async move |this, cx| {
                    let opened = opened.await.ok();
                    let _ = this.update(cx, |shell: &mut Shell, cx| {
                        shell.docked.overlay_opening = false;
                        let Some(handle) = opened else { return };
                        // The drag ended while the window was opening: it goes at once.
                        if shell.docked.overlay_closing {
                            shell.docked.overlay_closing = false;
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                            return;
                        }
                        let windowing = shell.docked.windowing.clone();
                        let _ = handle.update(cx, |_, window, _| {
                            if let Some(windowing) = windowing {
                                windowing.pass_through(window);
                            }
                        });
                        shell.docked.overlay = Some(handle);
                    });
                })
                .detach();
            }
            None => {}
        }
    }

    /// The drag is over — dropped or given up: the overlay goes.
    pub(crate) fn docked_overlay_close(&mut self, cx: &mut Context<Self>) {
        if self.docked.overlay_opening {
            self.docked.overlay_closing = true;
        }
        if let Some(handle) = self.docked.overlay.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// Whether the overlay is up, or on its way.
    pub fn docked_overlay_up(&self) -> bool {
        self.docked.overlay.is_some() || self.docked.overlay_opening
    }

    /// The overlay's window, once open.
    pub fn docked_overlay_window(&self) -> Option<gpui::AnyWindowHandle> {
        self.docked.overlay.map(Into::into)
    }

    /// What the overlay shows now: its caption and the zone, for a test.
    pub fn docked_overlay_state(&self, cx: &gpui::App) -> Option<(String, Option<Drop>)> {
        let handle: WindowHandle<Overlay> = self.docked.overlay?;
        handle.read(cx).ok().map(|overlay| (overlay.caption(), overlay.zone.clone()))
    }
}

fn size_of(width: f64, height: f64) -> gpui::Size<Pixels> {
    size(px(width as f32), px(height as f32))
}
