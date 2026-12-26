//! The app's own art, drawn from shapes: there is no source picture.
//!
//! The mascot is a mandrill's mask — a sunburst of a mane, blue cheeks, a red stripe of a nose —
//! on a 512-unit square whose origin is its top-left corner. `icon` puts it on a dark, rounded,
//! macOS-style tile at any size; `glyph` is the same mask as a template (black and alpha) for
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
}

/// The 512-unit square onto a square of `side` pixels whose top-left corner is at (`x`, `y`).
fn placed(x: f32, y: f32, side: f32) -> Transform {
    let scale = side / 512.0;
    Transform::from_row(scale, 0.0, 0.0, scale, x, y)
}

/// A step of an outline: a straight line to a point, or a curve through a handle to one.
enum To {
    Line(f32, f32),
    Curve(f32, f32, f32, f32),
}

/// A closed outline on the left of the face, or its reflection on the right.
fn outline(from: (f32, f32), steps: &[To], mirrored: bool) -> Option<Path> {
    let x = |x: f32| if mirrored { 512.0 - x } else { x };
    let mut path = PathBuilder::new();
    path.move_to(x(from.0), from.1);
    for step in steps {
        match *step {
            To::Line(to, y) => path.line_to(x(to), y),
            To::Curve(by, by_y, to, y) => path.quad_to(x(by), by_y, x(to), y),
        }
    }
    path.close();
    path.finish()
}

/// One blade of the mane, its tip `reach` from the middle of the face at `turn` degrees from up.
fn blade(turn: f32, reach: f32) -> Option<Path> {
    let at = |reach: f32, turn: f32| {
        let turn = turn.to_radians();
        (256.0 + reach * turn.sin(), 246.0 - reach * turn.cos())
    };
    let (tip, right, root, left) = (at(reach, turn), at(128.0, turn + 17.0), at(60.0, turn), at(128.0, turn - 17.0));
    outline(tip, &[To::Line(right.0, right.1), To::Line(root.0, root.1), To::Line(left.0, left.1)], false)
}

/// How far apart the blades stand, in degrees.
const STEP: f32 = 26.0;

impl Brush<'_> {
    fn both(&mut self, from: (f32, f32), steps: &[To], color: Color) {
        self.fill(outline(from, steps, false), color);
        self.fill(outline(from, steps, true), color);
    }

    /// The mane: short blades behind, long ones over them, open under the chin.
    fn mane(&mut self, long: Color, short: Color) {
        for (turns, reach, color) in
            [(&[-5.0, -3.0, -1.0, 1.0, 3.0, 5.0][..], 196.0, short), (&[-4.0, -2.0, 0.0, 2.0, 4.0][..], 212.0, long)]
        {
            for turn in turns {
                self.fill(blade(turn * STEP, reach), color);
            }
        }
    }

    fn head(&mut self, color: Color) {
        use To::{Curve, Line};
        // Each half a hair past the middle, so no seam shows between them.
        let half =
            [Curve(200.0, 140.0, 166.0, 166.0), Curve(136.0, 194.0, 144.0, 246.0), Curve(152.0, 296.0, 182.0, 330.0), Line(192.0, 404.0)];
        let chin = [Curve(206.0, 448.0, 256.0, 448.0), Line(257.0, 448.0), Line(257.0, 140.0)];
        self.both((256.0, 140.0), &half.into_iter().chain(chin).collect::<Vec<_>>(), color);
    }

    fn cheeks(&mut self, color: Color) {
        use To::{Curve, Line};
        self.both((230.0, 268.0), &[Curve(194.0, 262.0, 172.0, 284.0), Curve(166.0, 336.0, 196.0, 392.0), Line(228.0, 396.0)], color);
    }

    fn eyes(&mut self, color: Color) {
        use To::{Curve, Line};
        self.both((162.0, 226.0), &[Line(234.0, 246.0), Curve(228.0, 286.0, 196.0, 284.0), Curve(164.0, 278.0, 162.0, 226.0)], color);
    }

    fn nose(&mut self, color: Color) {
        use To::{Curve, Line};
        let stripe = [
            Line(234.0, 210.0),
            Line(229.0, 346.0),
            Curve(188.0, 366.0, 198.0, 404.0),
            Curve(214.0, 430.0, 256.0, 426.0),
            Curve(298.0, 430.0, 314.0, 404.0),
            Curve(324.0, 366.0, 283.0, 346.0),
            Line(278.0, 210.0),
        ];
        self.fill(outline((256.0, 178.0), &stripe, false), color);
    }

    fn nostrils(&mut self, color: Color) {
        use To::Curve;
        self.both((242.0, 396.0), &[Curve(222.0, 376.0, 210.0, 392.0), Curve(214.0, 410.0, 238.0, 410.0)], color);
    }
}

/// The mascot in colour.
pub fn mascot(pixmap: &mut Pixmap, x: f32, y: f32, side: f32) {
    use To::{Curve, Line};
    let mut brush = Brush { pixmap, transform: placed(x, y, side), blend: BlendMode::SourceOver };
    let (gold, amber, skin, dark) = (rgb(0xFFC61A), rgb(0xFF8A00), rgb(0x43307A), rgb(0x120D22));
    brush.mane(gold, amber);
    brush.head(skin);
    brush.cheeks(rgb(0x36BEFF));
    // The groove down each cheek.
    let groove = [Curve(196.0, 294.0, 190.0, 304.0), Line(207.0, 368.0), Line(214.0, 368.0)];
    brush.both((210.0, 292.0), &groove, rgb(0x0B63DB));
    // The brow, heavy and low, and the eyes looking out from under it.
    let brow = [Line(182.0, 192.0), Curve(156.0, 190.0, 150.0, 222.0), Line(236.0, 246.0), Line(257.0, 246.0)];
    brush.both((257.0, 218.0), &brow, dark);
    brush.eyes(rgb(0xFFF6D8));
    brush.oval(205.0, 259.0, 26.0, 26.0, dark);
    brush.oval(307.0, 259.0, 26.0, 26.0, dark);
    brush.nose(rgb(0xFF3B45));
    brush.nostrils(dark);
}

/// The menu bar glyph: the same mask as a template (black and alpha), drawn for 18 points: the
/// mane and the head solid, the eyes, the cheeks and the nostrils cut out of them.
pub fn glyph(pixels: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(pixels, pixels)?;
    let ink = Color::BLACK;
    // Larger than in the icon: there is no tile round it.
    let (side, s) = (pixels as f32 * 1.16, pixels as f32);
    let mut brush = Brush { pixmap: &mut pixmap, transform: placed((s - side) / 2.0, s * -0.035, side), blend: BlendMode::SourceOver };
    brush.mane(ink, ink);
    brush.head(ink);
    brush.blend = BlendMode::Clear;
    brush.eyes(ink);
    brush.cheeks(ink);
    brush.blend = BlendMode::SourceOver;
    brush.nose(ink);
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

/// The app icon at one size: the mascot on a near-black tile, with the margin macOS icons leave
/// round the tile.
pub fn icon(pixels: u32) -> Option<Pixmap> {
    let s = pixels as f32;
    let mut pixmap = Pixmap::new(pixels, pixels)?;
    let inset = s * 0.09;
    let tile = s - inset * 2.0;
    let path = pill_path(s / 2.0, s / 2.0, tile, tile, s * 0.2)?;
    let mut paint = Paint { anti_alias: true, ..Paint::default() };
    paint.set_color(rgb(0x17122B));
    pixmap.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    // A hairline edge, so the dark tile still reads on a black ground.
    paint.set_color(rgb(0x3A2F66));
    let stroke = Stroke { width: (s * 0.005).max(1.0), ..Stroke::default() };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    // The mask nearly fills the tile: its blades reach for the edge.
    let side = s * 0.93;
    let mut face = Pixmap::new(pixels, pixels)?;
    mascot(&mut face, (s - side) / 2.0, s * 0.05, side);
    if let Some(shade) = shadow(&face, s * 0.03, s * 0.015, 0.4) {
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
    // The head of the menu bar's panel, at twice the size it is drawn.
    save(icon(88), folder.join("AppIcon-88.png"))?;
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
        assert_eq!(at(&icon, 128, 25), (0x17, 0x12, 0x2B, 255), "the tile shows above the mane");
        assert_eq!(at(&icon, 128, 40), (0xFF, 0xC6, 0x1A, 255), "the mane's first blade stands straight up");
        // Down the middle, the nose, with a cheek beside it.
        assert_eq!(at(&icon, 128, 150), (0xFF, 0x3B, 0x45, 255));
        assert_eq!(at(&icon, 95, 165), (0x36, 0xBE, 0xFF, 255));
        // Every size of the set draws, down to the smallest.
        assert!(ICONSET.iter().all(|(_, pixels)| super::icon(*pixels).is_some_and(|icon| icon.width() == *pixels)));
    }

    #[test]
    fn the_glyph_is_black_and_alpha_with_the_face_cut_out() {
        let glyph = glyph(144).unwrap();
        assert!(glyph.pixels().iter().all(|pixel| pixel.red() == 0 && pixel.green() == 0 && pixel.blue() == 0), "a template: black only");
        assert_eq!(at(&glyph, 2, 2).3, 0);
        assert_eq!(at(&glyph, 72, 20).3, 255, "the mane is solid");
        assert_eq!(at(&glyph, 56, 80).3, 0, "an eye and the cheek under it are cut out");
        assert_eq!(at(&glyph, 72, 75).3, 255, "with the nose left between them");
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
