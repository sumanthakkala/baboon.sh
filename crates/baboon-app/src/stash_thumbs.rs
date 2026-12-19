//! Decoded thumbnails of stashed pictures.
//!
//! **Owner** the Grotto's view, on the interface's thread, shared by every stash surface.
//! **Key** the attachment's id: an attachment's bytes never change (an edit changes a message's
//! text only), and every surface asks for the one size. **Limit** 160 entries and 96 MiB of
//! decoded pixels; the least recently drawn goes first, and a picture drawn in the frame just
//! painted is never the one to go — past the limit with nothing to let go of, the new one is
//! simply not kept and its box stays a placeholder until there is room. **Work** the decode is
//! off the interface's thread, scaled to at most `MAX_SIDE` pixels on the long side as it is
//! kept, from a file of at most `MAX_FILE` bytes. A decode two rows ask for at once is done
//! once; a failure (a file that is not a picture after all, a format not read here) is
//! remembered so it is not retried on every frame. **Asked for** only by a box that is in view:
//! the thread is long and a picture nobody has scrolled to is never decoded.
//!
//! An image let go of is also taken out of the window's atlas, by whoever calls `landed`.

use gpui::RenderImage;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

pub const MAX_ENTRIES: usize = 160;
pub const MAX_BYTES: usize = 96 * 1024 * 1024;
/// The long side of a thumbnail, in pixels: a picture in the thread is at most 360 points wide.
pub const MAX_SIDE: u32 = 720;
/// A picture file larger than this is not opened for a thumbnail.
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

struct Entry {
    image: Arc<RenderImage>,
    cost: usize,
    used: u64,
}

pub struct Thumbnails {
    entries: HashMap<Uuid, Entry>,
    in_flight: HashSet<Uuid>,
    failed: HashSet<Uuid>,
    cost: usize,
    /// Counts frames: what was drawn in the latest one is in use.
    frame: u64,
    pub max_entries: usize,
    pub max_bytes: usize,
}

impl Default for Thumbnails {
    fn default() -> Thumbnails {
        Thumbnails::new()
    }
}

impl Thumbnails {
    pub fn new() -> Thumbnails {
        Thumbnails {
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            cost: 0,
            frame: 0,
            max_entries: MAX_ENTRIES,
            max_bytes: MAX_BYTES,
        }
    }

    /// A new frame is being drawn.
    pub fn tick(&mut self) {
        self.frame += 1;
    }

    /// The thumbnail, if it is here. Marks it drawn in this frame when `in_view`.
    pub fn get(&mut self, id: &Uuid, in_view: bool) -> Option<Arc<RenderImage>> {
        let entry = self.entries.get_mut(id)?;
        if in_view {
            entry.used = self.frame;
        }
        Some(entry.image.clone())
    }

    pub fn holds(&self, id: &Uuid) -> bool {
        self.entries.contains_key(id)
    }

    pub fn failed(&self, id: &Uuid) -> bool {
        self.failed.contains(id)
    }

    /// Whether a decode should start now: not here, not known to fail, not already under way.
    /// True marks it under way.
    pub fn begin(&mut self, id: Uuid) -> bool {
        if self.entries.contains_key(&id) || self.failed.contains(&id) || self.in_flight.contains(&id) {
            return false;
        }
        self.in_flight.insert(id);
        true
    }

    /// A decode finished. Returns the images let go of to make room — the new one itself when
    /// there was no room to make.
    pub fn landed(&mut self, id: Uuid, image: Option<RenderImage>) -> Vec<Arc<RenderImage>> {
        self.in_flight.remove(&id);
        let Some(image) = image else {
            self.failed.insert(id);
            return Vec::new();
        };
        let cost = image.as_bytes(0).map_or(0, <[u8]>::len);
        let image = Arc::new(image);
        let mut dropped = Vec::new();
        while self.entries.len() + 1 > self.max_entries || self.cost + cost > self.max_bytes {
            // The least recently drawn, unless it is on screen now.
            let oldest =
                self.entries.iter().filter(|(_, entry)| entry.used + 1 < self.frame).min_by_key(|(_, entry)| entry.used).map(|(id, _)| *id);
            let Some(oldest) = oldest else {
                dropped.push(image);
                return dropped;
            };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.cost -= entry.cost;
                dropped.push(entry.image);
            }
        }
        self.cost += cost;
        self.entries.insert(id, Entry { image, cost, used: self.frame });
        dropped
    }

    /// Forgets an attachment that is gone (its message deleted): the image is handed back to be
    /// taken out of the atlas, and a failure is forgotten with it.
    pub fn forget(&mut self, id: &Uuid) -> Option<Arc<RenderImage>> {
        self.failed.remove(id);
        let entry = self.entries.remove(id)?;
        self.cost -= entry.cost;
        Some(entry.image)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The bytes of decoded pixels held.
    pub fn cost(&self) -> usize {
        self.cost
    }
}

/// Reads a picture file and scales it down, off the interface's thread. None when it is not a
/// picture this can read, or is too large to open for a row.
pub fn decode(path: &Path, max_side: u32) -> Option<RenderImage> {
    if std::fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    let decoder = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    bounded(decoder, max_side)
}

/// A picture already read into memory, as `decode` does a file: turned the way it was taken,
/// no longer than `max_side` on its longer side. Off the window's thread.
pub fn decode_bytes(bytes: &[u8], max_side: u32) -> Option<RenderImage> {
    let decoder = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    bounded(decoder, max_side)
}

fn bounded(mut decoder: impl image::ImageDecoder, max_side: u32) -> Option<RenderImage> {
    // A photograph says which way up it is; a thumbnail that ignored it would lie on its side.
    let orientation = decoder.orientation().ok()?;
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(orientation);
    if picture.width().max(picture.height()) > max_side {
        picture = picture.thumbnail(max_side, max_side);
    }
    let mut pixels = picture.into_rgba8();
    // The renderer takes blue first.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(RenderImage::new(vec![image::Frame::new(pixels)]))
}

/// Pasted picture bytes as a PNG, which is what the stash keeps a pasted picture as. None when
/// the bytes are not a picture this can read.
pub fn png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"\x89PNG") {
        return Some(bytes.to_vec());
    }
    let picture = image::load_from_memory(bytes).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> RenderImage {
        RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(width, height))])
    }

    #[test]
    fn the_cache_is_bounded_and_keeps_what_is_on_screen() {
        let mut cache = Thumbnails::new();
        cache.max_entries = 3;
        let ids: Vec<Uuid> = (0..5).map(|_| Uuid::new_v4()).collect();
        cache.tick();
        for id in &ids[..3] {
            assert!(cache.begin(*id));
            assert!(!cache.begin(*id), "a decode two rows ask for is done once");
            assert!(cache.landed(*id, Some(picture(10, 10))).is_empty());
        }
        assert_eq!((cache.len(), cache.cost()), (3, 3 * 400));
        // Everything was drawn in this frame: there is nothing to let go of, so the new one is.
        assert!(cache.begin(ids[3]));
        assert_eq!(cache.landed(ids[3], Some(picture(10, 10))).len(), 1);
        assert!(!cache.holds(&ids[3]) && cache.len() == 3);
        // Two frames on, only the second is still drawn: the least recently drawn goes.
        cache.tick();
        cache.tick();
        assert!(cache.get(&ids[1], true).is_some());
        assert!(cache.get(&ids[2], false).is_some(), "a look from out of view does not keep it");
        assert!(cache.begin(ids[3]));
        assert_eq!(cache.landed(ids[3], Some(picture(10, 10))).len(), 1);
        assert!(cache.holds(&ids[1]) && cache.holds(&ids[3]) && cache.len() == 3);
        // Bytes bound it too.
        cache.max_bytes = 1_000;
        cache.tick();
        cache.tick();
        cache.tick();
        assert!(cache.begin(ids[4]));
        let dropped = cache.landed(ids[4], Some(picture(10, 20)));
        assert_eq!((dropped.len(), cache.len(), cache.cost()), (3, 1, 800));
        // A failure is remembered, and forgotten with the attachment.
        let bad = Uuid::new_v4();
        assert!(cache.begin(bad));
        assert!(cache.landed(bad, None).is_empty());
        assert!(cache.failed(&bad) && !cache.begin(bad));
        assert!(cache.forget(&bad).is_none() && cache.begin(bad));
        assert!(cache.forget(&ids[4]).is_some() && cache.is_empty() && cache.cost() == 0);
    }

    #[test]
    fn a_picture_is_scaled_down_and_what_is_not_one_is_refused() {
        let folder = std::env::temp_dir().join(format!("baboon-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let wide = folder.join("wide.png");
        image::RgbaImage::from_pixel(1600, 400, image::Rgba([255, 0, 0, 255])).save(&wide).unwrap();
        let thumb = decode(&wide, MAX_SIDE).unwrap();
        let size = thumb.size(0);
        assert_eq!((size.width.0, size.height.0), (720, 180));
        assert_eq!(&thumb.as_bytes(0).unwrap()[..4], [0, 0, 255, 255], "blue first, as the renderer takes it");
        let small = folder.join("small.png");
        image::RgbaImage::new(40, 30).save(&small).unwrap();
        assert_eq!(decode(&small, MAX_SIDE).unwrap().size(0).width.0, 40, "a small picture is left its size");
        let words = folder.join("words.png");
        std::fs::write(&words, "not a picture").unwrap();
        assert!(decode(&words, MAX_SIDE).is_none() && decode(&folder.join("gone.png"), MAX_SIDE).is_none());
        // A pasted PNG is kept as it is; anything else that is a picture becomes one.
        let bytes = std::fs::read(&small).unwrap();
        assert_eq!(png(&bytes).unwrap(), bytes);
        assert!(png(b"words").is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
