//! An application's icon, as the Finder shows it, read through AppKit as PNG bytes.
//!
//! `NSWorkspace` knows every kind of icon an app can carry (an `.icns`, an asset catalogue, a
//! document's), which reading the bundle by hand does not. Reading one draws nothing, opens no
//! window and takes no focus. Called off the main thread and once per app (`Shell::docked_icons`):
//! icon discovery is never a view's work.

use objc2::rc::Retained;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
use objc2_foundation::{NSDictionary, NSString};

/// How wide, in pixels, the picture kept is at least: a tile at 2x and a little to spare.
const WANTED: isize = 64;

/// The icon of what is at `path`, as PNG. None when the system has no bitmap for it.
pub fn png(path: &str) -> Option<Vec<u8>> {
    let image = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(path));
    let tiff = image.TIFFRepresentation()?;
    // An icon holds one picture per size. The smallest that is wide enough is kept, else the
    // widest there is: the full 1024-pixel one would be megabytes a tile for nothing.
    let mut chosen: Option<Retained<NSBitmapImageRep>> = None;
    for rep in NSBitmapImageRep::imageRepsWithData(&tiff).iter() {
        let Ok(bitmap) = rep.downcast::<NSBitmapImageRep>() else { continue };
        let wide = bitmap.pixelsWide();
        let better = match chosen.as_ref().map(|kept| kept.pixelsWide()) {
            None => true,
            Some(kept) if kept < WANTED => wide > kept,
            Some(kept) => wide >= WANTED && wide < kept,
        };
        if better {
            chosen = Some(bitmap);
        }
    }
    // SAFETY: an empty dictionary carries no property of a wrong type.
    let data = unsafe { chosen?.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(data.to_vec())
}

#[cfg(test)]
mod tests {
    /// The Finder is on every Mac: its icon comes back as a PNG of a tile's size, not the
    /// full-size picture. Reading it shows nothing on screen.
    #[test]
    fn an_apps_icon_is_read_as_a_small_png() {
        let bytes = super::png("/System/Library/CoreServices/Finder.app").expect("the Finder's icon");
        assert_eq!(bytes[..8], [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let wide = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        assert!((64..=256).contains(&wide), "{wide} pixels wide");
        // A path with nothing at it still has the system's generic icon; it never fails loudly.
        assert!(super::png("/nonexistent/Nothing.app").is_some_and(|bytes| bytes.starts_with(&[0x89, b'P'])));
    }
}
