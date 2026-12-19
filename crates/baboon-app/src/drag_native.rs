//! Files dragged out of the app to anywhere that takes a file: the Finder, a chat, a mail.
//!
//! GPUI's drags stay inside its own windows, so a file kept in the stash is handed to AppKit's
//! own dragging session, begun from the mouse-dragged event being handled: one dragging item per
//! file, its URL on the pasteboard, the file's own icon under the pointer, offered as a copy.
//! The stash's copy is never moved.
//!
//! Only the app calls this (`GrottoView::drag_out`, set in `main`): under test no real drag is
//! started, and the press that would start one is read by a stand-in.

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{class, define_class, msg_send, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSDragOperation, NSDraggingContext, NSDraggingSession, NSDraggingSource};
use objc2_foundation::{NSArray, NSObject, NSPoint, NSRect, NSSize, NSString};
use std::cell::RefCell;
use std::path::PathBuf;

define_class!(
    // What AppKit asks, while the drag goes on, what may be done with the files: a copy.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "BaboonFileDragSource"]
    struct Source;

    unsafe impl NSObjectProtocol for Source {}

    unsafe impl NSDraggingSource for Source {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(&self, _session: &NSDraggingSession, _context: NSDraggingContext) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

thread_local! {
    /// The one source, kept for as long as the app runs: a session outlives the call that
    /// begins it, and AppKit does not promise to hold its source.
    static SOURCE: RefCell<Option<Retained<Source>>> = const { RefCell::new(None) };
}

/// The icon's side under the pointer, and how far each further file stands off the one before.
const ICON: f64 = 32.0;
const FAN: f64 = 6.0;

/// Begins a drag of `files` from the event being handled. False when there is no such event
/// (not inside a mouse handler), no window under it, or no file to drag.
pub fn begin(files: &[PathBuf]) -> bool {
    let Some(mtm) = MainThreadMarker::new() else { return false };
    if files.is_empty() {
        return false;
    }
    let source = SOURCE.with(|kept| {
        kept.borrow_mut()
            .get_or_insert_with(|| {
                let this = Source::alloc(mtm).set_ivars(());
                // SAFETY: NSObject's own initialiser on a fresh instance of a subclass of it.
                unsafe { msg_send![super(this), init] }
            })
            .clone()
    });
    // SAFETY: AppKit calls on the interface's thread; each selector goes to the class or
    // instance that declares it, with the argument types it takes. Nothing made here is kept
    // past the call but the source above.
    unsafe {
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let event: Option<Retained<AnyObject>> = msg_send![&*app, currentEvent];
        let Some(event) = event else { return false };
        let window: Option<Retained<AnyObject>> = msg_send![&*event, window];
        let Some(window) = window else { return false };
        let view: Option<Retained<AnyObject>> = msg_send![&*window, contentView];
        let Some(view) = view else { return false };
        let in_window: NSPoint = msg_send![&*event, locationInWindow];
        let nothing: Option<&AnyObject> = None;
        let at: NSPoint = msg_send![&*view, convertPoint: in_window, fromView: nothing];
        let workspace: Retained<AnyObject> = msg_send![class!(NSWorkspace), sharedWorkspace];
        let mut items: Vec<Retained<AnyObject>> = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let path = NSString::from_str(&file.to_string_lossy());
            let url: Option<Retained<AnyObject>> = msg_send![class!(NSURL), fileURLWithPath: &*path];
            let Some(url) = url else { continue };
            let allocated: Allocated<AnyObject> = msg_send![class!(NSDraggingItem), alloc];
            let item: Retained<AnyObject> = msg_send![allocated, initWithPasteboardWriter: &*url];
            let icon: Retained<AnyObject> = msg_send![&*workspace, iconForFile: &*path];
            let offset = FAN * index as f64;
            let frame = NSRect::new(NSPoint::new(at.x - ICON / 2.0 + offset, at.y - ICON / 2.0 + offset), NSSize::new(ICON, ICON));
            let _: () = msg_send![&*item, setDraggingFrame: frame, contents: &*icon];
            items.push(item);
        }
        if items.is_empty() {
            return false;
        }
        let items = NSArray::from_retained_slice(&items);
        let session: Option<Retained<AnyObject>> =
            msg_send![&*view, beginDraggingSessionWithItems: &*items, event: &*event, source: &*source];
        session.is_some()
    }
}
