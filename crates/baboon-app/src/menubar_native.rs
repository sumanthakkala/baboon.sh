//! The item in the macOS menu bar, and the window the panel is shown in under it.
//!
//! GPUI has no status items, so this is AppKit's `NSStatusItem` reached through objc2: an
//! icon whose click is sent down a channel to the app's own thread, where a borderless GPUI
//! window is opened under the icon with `menubar::Root` in it, or closed if it was open. The
//! window goes when it stops being the active one, as a popover does.
//!
//! Only `main` calls `install`. Nothing here runs under test: a test must not put an icon in
//! the user's menu bar or open a window on their desktop. The panel's content is tested where
//! it is drawn, in `menubar`.

use crate::menubar::{Root, WIDTH};
use crate::shell::Shell;
use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::StreamExt;
use gpui::{point, px, size, App, AppContext, Bounds, Entity, WindowBounds, WindowHandle, WindowKind, WindowOptions};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSImage, NSStatusBar, NSStatusItem, NSVariableStatusItemLength};
use objc2_foundation::{NSObject, NSSize, NSString};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How tall the panel's window is: the head, the buttons, a list at its tallest, the foot.
const HEIGHT: f32 = 640.0;
/// A click this soon after the panel closed is the click that closed it (the panel goes when
/// it stops being active, and pressing the icon is what took that away): not one to open it.
const REOPEN_GUARD: Duration = Duration::from_millis(350);

struct Ivars {
    clicks: UnboundedSender<()>,
}

define_class!(
    // The object the status item's button sends its action to.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BaboonStatusItemTarget"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        #[unsafe(method(clicked:))]
        fn clicked(&self, _sender: Option<&AnyObject>) {
            let _ = self.ivars().clicks.unbounded_send(());
        }
    }
);

impl Target {
    fn new(clicks: UnboundedSender<()>, mtm: MainThreadMarker) -> Retained<Target> {
        let this = Target::alloc(mtm).set_ivars(Ivars { clicks });
        unsafe { msg_send![super(this), init] }
    }
}

/// What stays alive for as long as the item is in the menu bar.
struct Installed {
    item: Retained<NSStatusItem>,
    _target: Retained<Target>,
    panel: Option<WindowHandle<Root>>,
    closed: Option<Instant>,
}

thread_local! {
    /// The item while it is in the menu bar: one at most.
    static INSTALLED: RefCell<Option<Rc<RefCell<Installed>>>> = const { RefCell::new(None) };
}

/// Takes the item out of the menu bar, its panel with it: the setting was turned off. Closing
/// the window ends the app again, as it does with no item.
pub fn uninstall(shell: Entity<Shell>, cx: &mut App) {
    let Some(installed) = INSTALLED.with(|kept| kept.borrow_mut().take()) else { return };
    close(&installed, cx);
    NSStatusBar::systemStatusBar().removeStatusItem(&installed.borrow().item);
    shell.update(cx, |shell, cx| {
        shell.menu_bar.installed = false;
        shell.menu_bar.dismiss = None;
        cx.notify();
    });
}

/// Where the panel goes: under the item, centred on it, kept inside its screen. In the
/// coordinates GPUI places a window in — points from the top left of the item's own screen —
/// with that screen's size, to find GPUI's display by.
fn place(item: &NSStatusItem, mtm: MainThreadMarker) -> Option<(Bounds<gpui::Pixels>, (f64, f64))> {
    let window = item.button(mtm)?.window()?;
    let frame = window.frame();
    let screen = window.screen()?.frame();
    let middle = frame.origin.x + frame.size.width / 2.0 - screen.origin.x;
    let left = (middle - WIDTH as f64 / 2.0).clamp(8.0, (screen.size.width - WIDTH as f64 - 8.0).max(8.0));
    // AppKit counts up from the bottom of the screen; the window's top is under the item.
    let top = screen.origin.y + screen.size.height - frame.origin.y + 4.0;
    let height = (HEIGHT as f64).min(screen.size.height - top - 12.0).max(240.0);
    Some((Bounds::new(point(px(left as f32), px(top as f32)), size(px(WIDTH), px(height as f32))), (screen.size.width, screen.size.height)))
}

/// Puts the item in the menu bar. `icon` is a template picture (black with alpha) to draw it
/// with; without one the item is the app's initial.
pub fn install(shell: Entity<Shell>, main: gpui::AnyWindowHandle, icon: Option<std::path::PathBuf>, cx: &mut App) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    if INSTALLED.with(|kept| kept.borrow().is_some()) {
        return;
    }
    let (clicks, mut clicked) = unbounded();
    let target = Target::new(clicks, mtm);
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        let image = icon.and_then(|path| NSImage::initWithContentsOfFile(NSImage::alloc(), &NSString::from_str(&path.to_string_lossy())));
        match image {
            Some(image) => {
                image.setTemplate(true);
                image.setSize(NSSize::new(18.0, 18.0));
                button.setImage(Some(&image));
            }
            None => button.setTitle(&NSString::from_str("B")),
        }
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(clicked:)));
        }
    }
    let installed = Rc::new(RefCell::new(Installed { item, _target: target, panel: None, closed: None }));
    INSTALLED.with(|kept| *kept.borrow_mut() = Some(installed.clone()));

    // What the panel asks for happens in the app's window, and the panel is put away for it.
    let dismiss: crate::menubar::Dismiss = {
        let installed = installed.clone();
        Rc::new(move |cx: &mut App| close(&installed, cx))
    };
    shell.update(cx, |shell, _| {
        shell.menu_bar.main_window = Some(main);
        shell.menu_bar.dismiss = Some(dismiss);
        shell.menu_bar.installed = true;
    });

    cx.spawn(async move |cx| {
        while clicked.next().await.is_some() {
            let (installed, shell) = (installed.clone(), shell.clone());
            cx.update(move |cx| toggle(&installed, shell, cx));
        }
    })
    .detach();
}

fn close(installed: &Rc<RefCell<Installed>>, cx: &mut App) {
    let Some(panel) = installed.borrow_mut().panel.take() else { return };
    installed.borrow_mut().closed = Some(Instant::now());
    let _ = panel.update(cx, |root, window, cx| {
        root.shell().update(cx, |shell, _| shell.menu_bar.showing = false);
        window.remove_window()
    });
}

fn toggle(installed: &Rc<RefCell<Installed>>, shell: Entity<Shell>, cx: &mut App) {
    if installed.borrow().panel.is_some() {
        close(installed, cx);
        return;
    }
    if installed.borrow().closed.is_some_and(|closed| closed.elapsed() < REOPEN_GUARD) {
        return;
    }
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some((bounds, screen)) = place(&installed.borrow().item, mtm) else { return };
    // The display the item is on, by its size: GPUI places a window on a display.
    let display_id = cx
        .displays()
        .into_iter()
        .find(|display| {
            let size = display.bounds().size;
            (f64::from(f32::from(size.width)) - screen.0).abs() < 1.0 && (f64::from(f32::from(size.height)) - screen.1).abs() < 1.0
        })
        .map(|display| display.id());
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id,
        ..Default::default()
    };
    let opened = cx.open_window(options, {
        let installed = installed.clone();
        move |window, cx| {
            // A popover goes when something else is clicked: the panel, when it is no longer active.
            let closing = installed.clone();
            cx.new(|cx| {
                cx.observe_window_activation(window, move |_, window, cx| {
                    if !window.is_window_active() {
                        let closing = closing.clone();
                        cx.defer(move |cx| close(&closing, cx));
                    }
                })
                .detach();
                shell.update(cx, |shell, cx| {
                    shell.menu_bar.showing = true;
                    cx.notify();
                });
                Root::new(shell, cx)
            })
        }
    });
    let installed = installed.clone();
    cx.spawn(async move |cx| {
        if let Ok(panel) = opened.await {
            cx.update(|cx| {
                installed.borrow_mut().panel = Some(panel);
                cx.activate(true);
            });
        }
    })
    .detach();
}
