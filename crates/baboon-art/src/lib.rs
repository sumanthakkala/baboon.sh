//! The app's own art, drawn from shapes: there is no source picture.
//!
//! The mascot is a hamadryas baboon's face — silver mane, pink face, long muzzle — on a
//! 512-unit square whose origin is its bottom-left corner. `icon` puts it on a rounded,
//! macOS-style tile at any size; `glyph` is the same face as a template (black and alpha) for
//! the menu bar, which macOS tints for light and dark bars. Both are drawn at the size asked
//! for rather than scaled down from a large one, so the 16-pixel icon keeps its edges.

use tiny_skia::{BlendMode, Color, FillRule, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};

fn rgb(hex: u32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255)
}

fn oval_path(x: f32, y: f32, w: f32, h: f32) -> Option<Path> {
    PathBuilder::from_oval(Rect::from_xywh(x - w / 2.0, y - h / 2.0, w, h)?)
}

/// A rectangle with round corners, centred on a point.
fn pill_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let (left, top, right, bottom) = (x - w / 2.0, y - h / 2.0, x + w / 2.0, y + h / 2.0);
    let r = r.min(w / 2.0).min(h / 2.0);
    // How far a cubic's handle sits from a corner to draw a quarter circle.
    let k = r * 0.552_284_8;
    let mut path = PathBuilder::new();
    path.move_to(left + r, top);
    path.line_to(right - r, top);
    path.cubic_to(right - r + k, top, right, top + r - k, right, top + r);
    path.line_to(right, bottom - r);
    path.cubic_to(right, bottom - r + k, right - r + k, bottom, right - r, bottom);
    path.line_to(left + r, bottom);
    path.cubic_to(left + r - k, bottom, left, bottom - r + k, left, bottom - r);
    path.line_to(left, top + r);
    path.cubic_to(left, top + r - k, left + r - k, top, left + r, top);
    path.close();
    path.finish()
}

/// A brush on one picture: shapes in the mascot's own square, placed by `transform`.
struct Brush<'a> {
    pixmap: &'a mut Pixmap,
    transform: Transform,
    blend: BlendMode,
}

impl Brush<'_> {
    fn fill(&mut self, path: Option<Path>, color: Color) {
        let Some(path) = path else { return };
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        paint.blend_mode = self.blend;
        self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, None);
    }

    fn oval(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.fill(oval_path(x, y, w, h), color);
    }

    fn pill(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
        self.fill(pill_path(x, y, w, h, r), color);
    }
}

/// The 512-unit square, origin bottom-left, onto a square of `side` pixels whose top-left
/// corner is at (`x`, `y`).
fn placed(x: f32, y: f32, side: f32) -> Transform {
    let scale = side / 512.0;
    Transform::from_row(scale, 0.0, 0.0, -scale, x, y + side)
}

/// The mascot in colour.
pub fn mascot(pixmap: &mut Pixmap, x: f32, y: f32, side: f32) {
    use std::f32::consts::PI;
    let mut brush = Brush { pixmap, transform: placed(x, y, side), blend: BlendMode::SourceOver };
    let (mane, mane_deep, face, muzzle) = (rgb(0xBDB5AA), rgb(0x9F968B), rgb(0xEE9C86), rgb(0xE07F6B));
    let (brow, dark, ear, white) = (rgb(0x8C8379), rgb(0x2B2623), rgb(0xE9A692), Color::WHITE);
    // Mane: a ring of tufts round a big cape of fur, wider at the cheeks.
    for i in 0..16 {
        let a = i as f32 / 16.0 * 2.0 * PI;
        brush.oval(256.0 + a.cos() * 168.0, 262.0 + a.sin() * 150.0, 132.0, 132.0, if i % 2 == 0 { mane } else { mane_deep });
    }
    brush.oval(256.0, 262.0, 400.0, 372.0, mane);
    // The shadow of the cape under the chin.
    brush.oval(256.0, 200.0, 330.0, 250.0, mane_deep);
    // Ears, tucked into the mane.
    brush.oval(118.0, 312.0, 62.0, 74.0, ear);
    brush.oval(394.0, 312.0, 62.0, 74.0, ear);
    // Face: a heart of bare skin, then the long muzzle down the middle.
    brush.oval(256.0, 300.0, 236.0, 214.0, face);
    brush.pill(256.0, 214.0, 150.0, 250.0, 72.0, face);
    brush.pill(256.0, 196.0, 112.0, 214.0, 54.0, muzzle);
    // Brow ridge, heavy and low, as a baboon's is; the fringe over it.
    brush.pill(256.0, 352.0, 214.0, 46.0, 23.0, brow);
    brush.oval(256.0, 392.0, 190.0, 96.0, mane);
    // Eyes: close set, under the ridge.
    brush.oval(212.0, 318.0, 40.0, 44.0, dark);
    brush.oval(300.0, 318.0, 40.0, 44.0, dark);
    brush.oval(219.0, 327.0, 12.0, 12.0, white);
    brush.oval(307.0, 327.0, 12.0, 12.0, white);
    // Ridges down the muzzle, nostrils at its end, and the line of the mouth.
    brush.pill(232.0, 232.0, 12.0, 104.0, 6.0, face);
    brush.pill(280.0, 232.0, 12.0, 104.0, 6.0, face);
    brush.oval(238.0, 128.0, 22.0, 16.0, dark);
    brush.oval(274.0, 128.0, 22.0, 16.0, dark);
    brush.pill(256.0, 100.0, 62.0, 9.0, 4.5, dark);
}

/// The menu bar glyph: the same face as a template (black and alpha), drawn for 18 points —
/// the mane solid, the face cut out of it, and the eyes and muzzle put back.
pub fn glyph(pixels: u32) -> Option<Pixmap> {
    use std::f32::consts::PI;
    let mut pixmap = Pixmap::new(pixels, pixels)?;
    let ink = Color::BLACK;
    let mut brush = Brush { pixmap: &mut pixmap, transform: placed(0.0, 0.0, pixels as f32), blend: BlendMode::SourceOver };
    for i in 0..12 {
        let a = i as f32 / 12.0 * 2.0 * PI;
        brush.oval(256.0 + a.cos() * 170.0, 256.0 + a.sin() * 160.0, 150.0, 150.0, ink);
    }
    brush.oval(256.0, 256.0, 400.0, 380.0, ink);
    brush.blend = BlendMode::Clear;
    brush.oval(256.0, 300.0, 262.0, 220.0, ink);
    brush.pill(256.0, 196.0, 176.0, 250.0, 86.0, ink);
    brush.blend = BlendMode::SourceOver;
    brush.oval(196.0, 318.0, 62.0, 66.0, ink);
    brush.oval(316.0, 318.0, 62.0, 66.0, ink);
    brush.pill(256.0, 176.0, 104.0, 200.0, 52.0, ink);
    brush.blend = BlendMode::Clear;
    brush.oval(232.0, 112.0, 30.0, 24.0, ink);
    brush.oval(280.0, 112.0, 30.0, 24.0, ink);
    Some(pixmap)
}

/// One pass of a box blur over a single channel, along rows then columns.
fn box_blur(values: &mut [f32], width: usize, height: usize, radius: usize) {
    if radius == 0 {
        return;
    }
    let window = (2 * radius + 1) as f32;
    let mut line = vec![0.0f32; width.max(height)];
    let mut pass = |values: &mut [f32], count: usize, step: usize, start: usize| {
        let at = |values: &[f32], i: isize| if i < 0 || i as usize >= count { 0.0 } else { values[start + i as usize * step] };
        let mut sum: f32 = (-(radius as isize)..=radius as isize).map(|i| at(values, i)).sum();
        for (i, slot) in line.iter_mut().enumerate().take(count) {
            *slot = sum / window;
            sum += at(values, i as isize + radius as isize + 1) - at(values, i as isize - radius as isize);
        }
        for (i, value) in line.iter().enumerate().take(count) {
            values[start + i * step] = *value;
        }
    };
    for row in 0..height {
        pass(values, width, 1, row * width);
    }
    for column in 0..width {
        pass(values, height, width, column);
    }
}

/// A soft shadow of what a picture holds: its alpha blurred, moved down, in black at `opacity`.
fn shadow(of: &Pixmap, blur: f32, down: f32, opacity: f32) -> Option<Pixmap> {
    let (width, height) = (of.width() as usize, of.height() as usize);
    let mut alpha: Vec<f32> = of.pixels().iter().map(|pixel| pixel.alpha() as f32 / 255.0).collect();
    // Three passes of a box are near enough a Gaussian of the radius asked for.
    let radius = (blur / 2.0).round() as usize;
    for _ in 0..3 {
        box_blur(&mut alpha, width, height, radius);
    }
    let mut out = Pixmap::new(of.width(), of.height())?;
    let shift = down.round() as usize;
    let data = out.data_mut();
    for row in shift..height {
        for column in 0..width {
            let a = (alpha[(row - shift) * width + column] * opacity * 255.0).round().clamp(0.0, 255.0) as u8;
            // Black, premultiplied: only the alpha is set.
            data[(row * width + column) * 4 + 3] = a;
        }
    }
    Some(out)
}

/// The app icon at one size: the mascot on a warm off-white tile, with the margin macOS icons
/// leave round the tile.
pub fn icon(pixels: u32) -> Option<Pixmap> {
    let s = pixels as f32;
    let mut pixmap = Pixmap::new(pixels, pixels)?;
    let inset = s * 0.09;
    let tile = s - inset * 2.0;
    let path = pill_path(s / 2.0, s / 2.0, tile, tile, s * 0.2)?;
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    paint.set_color(rgb(0xF7F4EF));
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    // A hairline edge, so the light tile still reads on a white ground.
    paint.set_color(rgb(0xE1D6C7));
    let stroke = Stroke { width: (s * 0.006).max(1.0), ..Stroke::default() };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    // The mascot, centred a touch low, slightly larger than the tile's safe area.
    let side = tile * 0.86;
    let mut face = Pixmap::new(pixels, pixels)?;
    mascot(&mut face, s / 2.0 - side / 2.0, s / 2.0 - side / 2.0 + tile * 0.02, side);
    if let Some(shade) = shadow(&face, s * 0.03, s * 0.015, 0.18) {
        pixmap.draw_pixmap(0, 0, shade.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    }
    pixmap.draw_pixmap(0, 0, face.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    Some(pixmap)
}

/// The pictures an `.iconset` holds, by name and pixel size.
pub const ICONSET: [(&str, u32); 10] = [
    ("icon_16x16", 16),
    ("icon_16x16@2x", 32),
    ("icon_32x32", 32),
    ("icon_32x32@2x", 64),
    ("icon_128x128", 128),
    ("icon_128x128@2x", 256),
    ("icon_256x256", 256),
    ("icon_256x256@2x", 512),
    ("icon_512x512", 512),
    ("icon_512x512@2x", 1024),
];

/// Writes the menu bar pictures, the previews and the iconset's pictures into `folder`, and
/// returns the iconset's folder for `iconutil`.
pub fn write_all(folder: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let save = |pixmap: Option<Pixmap>, path: std::path::PathBuf| {
        let pixmap = pixmap.ok_or_else(|| format!("{} could not be drawn", path.display()))?;
        pixmap.save_png(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let iconset = folder.join("AppIcon.iconset");
    let previews = folder.join("art");
    let _ = std::fs::remove_dir_all(&iconset);
    for made in [&iconset, &previews] {
        std::fs::create_dir_all(made).map_err(|error| format!("{}: {error}", made.display()))?;
    }
    for (name, pixels) in ICONSET {
        save(icon(pixels), iconset.join(format!("{name}.png")))?;
    }
    save(glyph(18), folder.join("MenuBarIcon.png"))?;
    save(glyph(36), folder.join("MenuBarIcon@2x.png"))?;
    // Kept for the documents and the disk image; outside the names the bundle copies.
    save(glyph(144), previews.join("MenuBarIcon-preview.png"))?;
    save(icon(1024), previews.join("AppIcon-1024.png"))?;
    Ok(iconset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(pixmap: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
        let pixel = pixmap.pixel(x, y).unwrap().demultiply();
        (pixel.red(), pixel.green(), pixel.blue(), pixel.alpha())
    }

    #[test]
    fn the_icon_is_the_mascot_on_a_tile_with_a_margin() {
        let icon = icon(256).unwrap();
        assert_eq!(at(&icon, 2, 2).3, 0, "the corner is outside the tile");
        assert_eq!(at(&icon, 128, 8).3, 0, "and so is the margin");
        assert_eq!(at(&icon, 60, 128), (0xBD, 0xB5, 0xAA, 255), "the mane reaches the cheek");
        // The muzzle runs down the middle, below the eyes.
        assert_eq!(at(&icon, 128, 150), (0xE0, 0x7F, 0x6B, 255));
        // The tile shows above the mane, near the top edge.
        assert_eq!(at(&icon, 128, 27), (0xF7, 0xF4, 0xEF, 255));
        // Every size of the set draws, down to the smallest.
        assert!(ICONSET.iter().all(|(_, pixels)| super::icon(*pixels).is_some_and(|icon| icon.width() == *pixels)));
    }

    #[test]
    fn the_glyph_is_black_and_alpha_with_the_face_cut_out() {
        let glyph = glyph(144).unwrap();
        assert!(glyph.pixels().iter().all(|pixel| pixel.red() == 0 && pixel.green() == 0 && pixel.blue() == 0), "a template: black only");
        assert_eq!(at(&glyph, 2, 2).3, 0);
        assert_eq!(at(&glyph, 14, 72).3, 255, "the mane is solid");
        assert_eq!(at(&glyph, 72, 40).3, 0, "the brow of the face is cut out");
        assert_eq!(at(&glyph, 55, 54).3, 255, "an eye is put back");
        assert_eq!(at(&glyph, 72, 90).3, 255, "and the muzzle");
        assert_eq!(at(&glyph, 65, 112).3, 0, "with a nostril cut out of it");
    }

    #[test]
    fn a_shadow_is_soft_and_falls_below() {
        let mut dot = Pixmap::new(40, 40).unwrap();
        let mut paint = Paint::default();
        paint.set_color(Color::WHITE);
        dot.fill_rect(Rect::from_xywh(15.0, 10.0, 10.0, 10.0).unwrap(), &paint, Transform::identity(), None);
        let shade = shadow(&dot, 4.0, 5.0, 0.5).unwrap();
        let alpha = |x: u32, y: u32| shade.pixel(x, y).unwrap().alpha();
        assert!(alpha(20, 20) > 100, "under the shape, moved down");
        assert!(alpha(20, 28) > 0 && alpha(20, 28) < alpha(20, 20), "fading past its edge");
        assert_eq!(alpha(20, 2), 0, "nothing above it");
    }
}
