//! The running app's icon in the Dock, set through AppKit. It lasts while the app runs.

use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSImage};
use objc2_foundation::NSData;

/// Shows `picture` (a PNG) as the app's icon, or the bundle's own icon for `None`.
pub fn set(picture: Option<&'static [u8]>) {
    let Some(main) = MainThreadMarker::new() else { return };
    let image = picture.and_then(|bytes| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes)));
    // SAFETY: on the main thread, with an image or nil, both of which the property takes.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(image.as_deref()) };
}
