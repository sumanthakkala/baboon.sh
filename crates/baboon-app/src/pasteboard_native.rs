//! Files on the clipboard as files. GPUI's clipboard writes text and pictures; a stashed file
//! handed back has to arrive in the Finder or a chat as the file, so this writes AppKit's
//! pasteboard directly: the words, each file's URL, and — for a picture alone — the picture
//! itself, for apps that take pictures and not files.
//!
//! Only the app calls this (`GrottoView::native_clipboard`, set in `main`): under test the
//! user's real clipboard is never written.

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::{NSArray, NSString};
use std::path::PathBuf;

pub fn write(text: Option<&str>, files: &[PathBuf], picture: Option<&PathBuf>) {
    // SAFETY: plain AppKit calls on objects made here, on the interface's thread; every
    // selector is sent to the class or instance that declares it, with the types it takes.
    unsafe {
        let mut objects: Vec<Retained<AnyObject>> = Vec::new();
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            objects.push(Retained::cast_unchecked(NSString::from_str(text)));
        }
        if let Some(picture) = picture {
            let path = NSString::from_str(&picture.to_string_lossy());
            let allocated: Allocated<AnyObject> = msg_send![class!(NSImage), alloc];
            let image: Option<Retained<AnyObject>> = msg_send![allocated, initWithContentsOfFile: &*path];
            objects.extend(image);
        }
        for file in files {
            let path = NSString::from_str(&file.to_string_lossy());
            let url: Option<Retained<AnyObject>> = msg_send![class!(NSURL), fileURLWithPath: &*path];
            objects.extend(url);
        }
        if objects.is_empty() {
            return;
        }
        let board: Retained<AnyObject> = msg_send![class!(NSPasteboard), generalPasteboard];
        let _: isize = msg_send![&*board, clearContents];
        let array = NSArray::from_retained_slice(&objects);
        let _: bool = msg_send![&*board, writeObjects: &*array];
    }
}
