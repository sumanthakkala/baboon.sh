//! The app's own art, drawn from shapes: there is no source picture.
//!
//! The mascot is a baboon's face in a big soft mane, on a 1024-unit square whose origin is its
//! top-left corner. It comes in three looks (`Look`), each on a tile of its own colour; `icon`
//! draws one at any size and `glyph` is the face as a template (black and alpha) for the menu
//! bar, which macOS tints for light and dark bars. Both are drawn at the size asked for rather
//! than scaled down from a large one, so the 16-pixel icon keeps its edges.

use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LineCap, LinearGradient, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Point, Rect, Shader,
    SpreadMode, Stroke, Transform,
};

/// The icons there are, by the id the app's setting keeps. The first is the bundle's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Shades,
    Silver,
    Golden,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::Shades, Look::Silver, Look::Golden];

    pub fn id(self) -> &'static str {
        match self {
            Look::Shades => "shades",
            Look::Silver => "silver",
            Look::Golden => "golden",
        }
    }

    fn colours(self) -> Colours {
        let silver = Colours {
            tile: (0x5B6CFF, 0x2B2A8C),
            mane: (0xFFFFFF, 0xC9D0E4),
            crown: (0xD5DBEC, 0xAEB7D3),
            skin: (0xFF9E8F, 0xF27A78),
            muzzle: (0xFFC2B2, 0xFF9F95),
            ink: 0x2A1530,
        };
        match self {
            Look::Silver => silver,
            Look::Shades => Colours { tile: (0xFF8F6B, 0xE8375F), skin: (0xFFB59B, 0xF58F80), muzzle: (0xFFD2BC, 0xFFB19F), ..silver },
            Look::Golden => Colours {
                tile: (0xFFD35C, 0xFF9838),
                mane: (0x94603F, 0x5E3824),
                crown: (0x7A4C31, 0x6B4029),
                skin: (0xFFDDB8, 0xF5BC8E),
                muzzle: (0xFFEAD0, 0xFFD2A8),
                ink: 0x2C1710,
            },
        }
    }
}

/// Each part's colour at its top and at its foot.
#[derive(Clone, Copy)]
struct Colours {
    tile: (u32, u32),
    mane: (u32, u32),
    crown: (u32, u32),
    skin: (u32, u32),
    muzzle: (u32, u32),
    ink: u32,
}

const MANE: &str = "M 512 182 C 640 182 748 226 790 318 C 846 342 872 404 852 456 C 892 504 890 574 846 612 C 850 676 806 726 744 736 \
                    C 704 806 616 846 512 846 C 408 846 320 806 280 736 C 218 726 174 676 178 612 C 134 574 132 504 172 456 \
                    C 152 404 178 342 234 318 C 276 226 384 182 512 182 Z";
const CROWN: &str = "M 512 230 C 620 230 700 280 712 372 C 640 322 566 330 512 366 C 458 330 384 322 312 372 C 324 280 404 230 512 230 Z";
const FACE: &str = "M 512 356 C 452 312 352 326 326 402 C 306 470 336 538 392 562 C 396 660 392 800 512 800 C 632 800 628 660 632 562 \
                    C 688 538 718 470 698 402 C 672 326 572 312 512 356 Z";
const MUZZLE: &str = "M 512 552 C 586 552 634 620 634 690 C 634 766 584 806 512 806 C 440 806 390 766 390 690 C 390 620 438 552 512 552 Z";
const BROW: &str = "M 352 404 Q 418 364 486 404";
const SMILE: &str = "M 448 736 Q 512 778 576 736";
const SMIRK: &str = "M 462 748 Q 540 768 584 722";
const SHADES: &str = "M 300 408 L 724 408 C 738 408 742 420 738 434 C 726 520 690 548 636 548 C 576 548 552 512 538 460 Q 512 442 486 460 \
                      C 472 512 448 548 388 548 C 334 548 298 520 286 434 C 282 420 286 408 300 408 Z";
const GLINTS: &str = "M 340 428 L 396 428 L 356 510 C 336 496 324 470 320 428 Z M 594 428 L 650 428 L 610 526 C 586 514 574 480 570 428 Z";

fn rgb(hex: u32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, 255)
}

/// An outline written as SVG writes one: absolute M, L, C, Q and Z, spaces between everything.
fn outline(drawn: &str) -> Option<Path> {
    let mut words = drawn.split_whitespace();
    let mut path = PathBuilder::new();
    while let Some(word) = words.next() {
        let mut next = || words.next()?.parse::<f32>().ok();
        match word {
            "M" => path.move_to(next()?, next()?),
            "L" => path.line_to(next()?, next()?),
            "Q" => path.quad_to(next()?, next()?, next()?, next()?),
            "C" => path.cubic_to(next()?, next()?, next()?, next()?, next()?, next()?),
            "Z" => path.close(),
            _ => return None,
        }
    }
    path.finish()
}

fn oval(x: f32, y: f32, w: f32, h: f32) -> Option<Path> {
    PathBuilder::from_oval(Rect::from_xywh(x - w / 2.0, y - h / 2.0, w, h)?)
}

/// A nostril: an oval leaning in at its foot.
fn nostril() -> Option<Path> {
    oval(476.0, 640.0, 34.0, 52.0)?.transform(Transform::from_rotate_at(26.0, 476.0, 640.0))
}

fn mirrored(path: Path) -> Option<Path> {
    path.transform(Transform::from_row(-1.0, 0.0, 0.0, 1.0, 1024.0, 0.0))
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
    fn shade(&mut self, path: Option<Path>, shader: Shader) {
        let Some(path) = path else { return };
        let paint = Paint { shader, anti_alias: true, blend_mode: self.blend, ..Paint::default() };
        self.pixmap.fill_path(&path, &paint, FillRule::Winding, self.transform, None);
    }

    fn fill(&mut self, path: Option<Path>, color: Color) {
        self.shade(path, Shader::SolidColor(color));
    }

    /// Filled from one colour at the shape's top to another at its foot.
    fn fade(&mut self, path: Option<Path>, (top, foot): (u32, u32)) {
        let Some(bounds) = path.as_ref().map(|path| path.bounds()) else { return };
        let stops = vec![GradientStop::new(0.0, rgb(top)), GradientStop::new(1.0, rgb(foot))];
        let (from, to) = (Point::from_xy(0.0, bounds.top()), Point::from_xy(0.0, bounds.bottom()));
        if let Some(shader) = LinearGradient::new(from, to, stops, SpreadMode::Pad, Transform::identity()) {
            self.shade(path, shader);
        }
    }

    fn both(&mut self, path: Option<Path>, color: Color) {
        self.fill(path.clone(), color);
        self.fill(path.and_then(mirrored), color);
    }

    fn line(&mut self, path: Option<Path>, width: f32, color: Color) {
        let Some(path) = path else { return };
        let paint = Paint { shader: Shader::SolidColor(color), anti_alias: true, ..Paint::default() };
        let stroke = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
        self.pixmap.stroke_path(&path, &paint, &stroke, self.transform, None);
    }
}

/// One look's icon at one size: the face on its tile, with the margin macOS icons leave round it.
pub fn icon(look: Look, pixels: u32) -> Option<Pixmap> {
    let scale = pixels as f32 / 1024.0;
    let transform = Transform::from_scale(scale, scale);
    let colours = look.colours();
    let ink = rgb(colours.ink);
    let mut picture = Pixmap::new(pixels, pixels)?;
    Brush { pixmap: &mut picture, transform, blend: BlendMode::SourceOver }
        .fade(pill_path(512.0, 512.0, 840.0, 840.0, 200.0), colours.tile);
    // The mane and the face each lie on what is behind them, with a shadow of their own.
    for (drawn, colour, blur, down, opacity) in [(MANE, colours.mane, 44.0, 16.0, 0.3), (FACE, colours.skin, 20.0, 8.0, 0.18)] {
        let mut part = Pixmap::new(pixels, pixels)?;
        Brush { pixmap: &mut part, transform, blend: BlendMode::SourceOver }.fade(outline(drawn), colour);
        for layer in [shadow(&part, blur * scale, down * scale, opacity)?, part] {
            picture.draw_pixmap(0, 0, layer.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
    let mut brush = Brush { pixmap: &mut picture, transform, blend: BlendMode::SourceOver };
    brush.fade(outline(CROWN), colours.crown);
    brush.fade(outline(MUZZLE), colours.muzzle);
    if look == Look::Shades {
        brush.fill(outline(SHADES), rgb(0x15131F));
        brush.fill(outline(GLINTS), Color::from_rgba(1.0, 1.0, 1.0, 0.28)?);
        brush.line(outline(SMIRK), 18.0, ink);
    } else {
        brush.both(oval(424.0, 456.0, 66.0, 78.0), ink);
        brush.both(oval(436.0, 441.0, 24.0, 24.0), Color::WHITE);
        brush.line(outline(BROW), 30.0, rgb(colours.crown.1));
        brush.line(outline(BROW).and_then(mirrored), 30.0, rgb(colours.crown.1));
        brush.line(outline(SMILE), 18.0, ink);
    }
    brush.both(nostril(), ink);
    Some(picture)
}

/// The menu bar glyph: the mane solid, the face cut out of it, the shades and the nostrils left
/// in, drawn for 18 points.
pub fn glyph(pixels: u32) -> Option<Pixmap> {
    let mut pixmap = Pixmap::new(pixels, pixels)?;
    // Larger than in the icon: there is no tile round it.
    let scale = pixels as f32 / 780.0;
    let transform = Transform::from_row(scale, 0.0, 0.0, scale, (390.0 - 512.0) * scale, (390.0 - 514.0) * scale);
    let ink = Color::BLACK;
    let mut brush = Brush { pixmap: &mut pixmap, transform, blend: BlendMode::SourceOver };
    brush.fill(outline(MANE), ink);
    brush.blend = BlendMode::Clear;
    brush.fill(outline(FACE), ink);
    brush.blend = BlendMode::SourceOver;
    brush.fill(outline(SHADES), ink);
    brush.both(oval(470.0, 676.0, 48.0, 66.0), ink);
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

/// How large the pictures the app carries of each look are: the Dock's, and the small one of
/// Settings and the menu bar's panel.
pub const CARRIED: [u32; 2] = [512, 128];

/// Writes the menu bar pictures, the looks, the previews and the iconset's pictures into
/// `folder`, and returns the iconset's folder for `iconutil`.
pub fn write_all(folder: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let save = |pixmap: Option<Pixmap>, path: std::path::PathBuf| {
        let pixmap = pixmap.ok_or_else(|| format!("{} could not be drawn", path.display()))?;
        pixmap.save_png(&path).map_err(|error| format!("{}: {error}", path.display()))
    };
    let iconset = folder.join("AppIcon.iconset");
    let looks = folder.join("icons");
    let previews = folder.join("art");
    let _ = std::fs::remove_dir_all(&iconset);
    for made in [&iconset, &looks, &previews] {
        std::fs::create_dir_all(made).map_err(|error| format!("{}: {error}", made.display()))?;
    }
    for (name, pixels) in ICONSET {
        save(icon(Look::ALL[0], pixels), iconset.join(format!("{name}.png")))?;
    }
    for look in Look::ALL {
        for pixels in CARRIED {
            save(icon(look, pixels), looks.join(format!("{}-{pixels}.png", look.id())))?;
        }
    }
    save(glyph(18), folder.join("MenuBarIcon.png"))?;
    save(glyph(36), folder.join("MenuBarIcon@2x.png"))?;
    // Kept for the documents and the disk image; outside the names the bundle copies.
    save(glyph(144), previews.join("MenuBarIcon-preview.png"))?;
    save(icon(Look::ALL[0], 1024), previews.join("AppIcon-1024.png"))?;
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
    fn every_look_is_a_face_on_a_tile_with_a_margin() {
        let pictures = Look::ALL.map(|look| icon(look, 256).unwrap());
        for picture in &pictures {
            assert_eq!(at(picture, 2, 2).3, 0, "the corner is outside the tile");
            assert_eq!(at(picture, 128, 8).3, 0, "and so is the margin");
            assert_eq!(at(picture, 128, 30).3, 255, "the tile shows above the mane");
        }
        // The first wears its shades over the eyes; the others look out, each on its own tile.
        let [shades, silver, golden] = &pictures;
        assert_eq!(at(shades, 106, 128), (0x15, 0x13, 0x1F, 255));
        assert_eq!(at(silver, 106, 118), (0x2A, 0x15, 0x30, 255));
        assert_eq!(at(golden, 106, 118), (0x2C, 0x17, 0x10, 255));
        let tiles = pictures.each_ref().map(|picture| at(picture, 128, 30));
        assert!(tiles[0] != tiles[1] && tiles[1] != tiles[2] && tiles[0] != tiles[2], "{tiles:?}");
        // Every size of the set draws, down to the smallest.
        assert!(ICONSET.iter().all(|(_, pixels)| icon(Look::Shades, *pixels).is_some_and(|icon| icon.width() == *pixels)));
    }

    #[test]
    fn the_glyph_is_black_and_alpha_with_the_face_cut_out() {
        let glyph = glyph(156).unwrap();
        assert!(glyph.pixels().iter().all(|pixel| pixel.red() == 0 && pixel.green() == 0 && pixel.blue() == 0), "a template: black only");
        assert_eq!(at(&glyph, 2, 2).3, 0);
        // A fifth of the drawing's units a pixel, from (122, 124).
        assert_eq!(at(&glyph, 78, 24).3, 255, "the mane is solid");
        assert_eq!(at(&glyph, 78, 87).3, 0, "the nose is cut out");
        assert_eq!(at(&glyph, 56, 68).3, 255, "and the shades are left in");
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
