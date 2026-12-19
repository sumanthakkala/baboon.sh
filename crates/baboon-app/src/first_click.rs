//! The click that brings this app forward acts only on a launcher.
//!
//! macOS spends the first click on an inactive app's window on activating it: the control under
//! the pointer never hears it. GPUI accepts that click everywhere and marks it `first_mouse`, so
//! left alone, any button would act on a click that was only meant to bring the window forward.
//! This app keeps the macOS rule and makes one exception: a launcher — a
//! docked app's tile in its row, a docked app's icon in the top bar — where the click is meant
//! for the other app, so a second click would be a speed bump. Launchers mark where they
//! were drawn each frame, and the window swallows a first click anywhere else.

use crate::shell::Shell;
use gpui::{canvas, prelude::*, Bounds, MouseDownEvent, Pixels, Window};
use std::cell::RefCell;
use std::rc::Rc;

/// Where this frame's launchers were drawn, in window coordinates.
#[derive(Clone, Default)]
pub struct Launchers(Rc<RefCell<Vec<Bounds<Pixels>>>>);

impl Launchers {
    /// Forgets the last frame's places: called as a frame is built.
    pub fn clear(&self) {
        self.0.borrow_mut().clear();
    }

    pub fn contains(&self, point: gpui::Point<Pixels>) -> bool {
        self.0.borrow().iter().any(|bounds| bounds.contains(&point))
    }

    /// Where they were drawn.
    pub fn places(&self) -> Vec<Bounds<Pixels>> {
        self.0.borrow().clone()
    }
}

/// Marks `element` (positioned, so the marker can cover it) as a launcher.
pub fn launcher<E: ParentElement + Styled>(shell: &Shell, element: E) -> E {
    let places = shell.launchers.0.clone();
    element
        .relative()
        .child(canvas(move |bounds, _, _| places.borrow_mut().push(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
}

/// Whether a press should be swallowed: the first click on an inactive window, off a launcher.
pub fn swallows(launchers: &Launchers, event: &MouseDownEvent) -> bool {
    event.first_mouse && !launchers.contains(event.position)
}

/// The guard, painted first at the root so its capture-phase listener runs ahead of every
/// other handler. It listens window-wide: a root listener would hear only where the root's own
/// hitbox is not covered, and the top bar's controls cover it.
pub fn guard(shell: &Shell) -> impl IntoElement {
    let launchers = shell.launchers.clone();
    canvas(
        |_, _, _| {},
        move |_, _, window: &mut Window, _| {
            let launchers = launchers.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture && swallows(&launchers, event) {
                    cx.stop_propagation();
                }
            });
        },
    )
    .absolute()
    .size_0()
}
