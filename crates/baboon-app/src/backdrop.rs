//! What is behind everything: the theme's gradient and its art, drawn here from the theme's
//! description (no images, any size).

use crate::theme::Palette;
use baboon_core::themes::Art;
use gpui::{canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, size, Bounds, Div, Hsla, PathBuilder, Pixels, Window};

pub fn backdrop(palette: &Palette) -> Div {
    backdrop_in(palette, gpui::rems(0.0))
}

/// The same with its corners rounded, for a small picture of a theme.
pub fn backdrop_in(palette: &Palette, radius: gpui::Rems) -> Div {
    let fill = match palette.background.as_slice() {
        [] => gpui::Background::from(gpui::black()),
        [only] => gpui::Background::from(*only),
        [first, middle, _] => linear_gradient(135.0, linear_color_stop(*first, 0.0), linear_color_stop(*middle, 0.5)),
        [first, .., last] => linear_gradient(135.0, linear_color_stop(*first, 0.0), linear_color_stop(*last, 1.0)),
    };
    let mut ground = div().absolute().top_0().left_0().size_full().overflow_hidden().rounded(radius).bg(fill);
    // A gradient here has two stops. One that turns through a third colour is two of them: the
    // first reaches that colour half way and stays there, and the last fades in over it.
    if let [_, _, last] = palette.background.as_slice() {
        ground = ground.child(div().absolute().top_0().left_0().size_full().rounded(radius).bg(linear_gradient(
            135.0,
            linear_color_stop(last.opacity(0.0), 0.5),
            linear_color_stop(*last, 1.0),
        )));
    }
    for art in palette.art {
        ground = match *art {
            Art::Blobs(blobs) => blobs.iter().fold(ground, |ground, blob| match tint(blob.color, 0.9) {
                // A soft spot: a point with a very wide, blurred shadow of the blob's colour.
                Some(colour) => {
                    let radius = blob.size as f32 / 2.0;
                    ground.child(
                        div()
                            .absolute()
                            .left(gpui::relative(blob.x as f32))
                            .top(gpui::relative(blob.y as f32))
                            .size(px(2.0))
                            .rounded_full()
                            .shadow(vec![glow(colour, radius, radius * 0.45)]),
                    )
                }
                None => ground,
            }),
            // Long ribbons across the upper half, each lower and further right than the last:
            // a wide, flat ellipse blurred until it has no edge. A tilt of a few
            // degrees would be lost under that much blur, and is not drawn.
            Art::Aurora(colours) => {
                let colours: Vec<Hsla> = colours.iter().filter_map(|colour| tint(*colour, 1.0)).collect();
                ground.child(painted(move |bounds, window| {
                    let (wide, tall) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    for (index, colour) in colours.iter().enumerate() {
                        let step = index as f32;
                        let (width, height) = (wide * 1.3, tall * 0.3);
                        let (x, y) = (wide * (0.3 + 0.22 * step), tall * (0.2 + 0.18 * step));
                        // The blur spreads the shape by about its own radius either way, so the
                        // shape handed over is that much smaller than the ribbon drawn.
                        let blur = 70.0_f32.min(height / 2.0 - 1.0).max(1.0);
                        let shape = Bounds::new(
                            point(bounds.origin.x + px(x - width / 2.0 + blur), bounds.origin.y + px(y - height / 2.0 + blur)),
                            size(px(width - blur * 2.0), px((height - blur * 2.0).max(2.0))),
                        );
                        window.paint_drop_shadows(
                            shape,
                            gpui::Corners::all(px((height - blur * 2.0).max(2.0) / 2.0)),
                            &[glow(*colour, blur, 0.0)],
                        );
                    }
                }))
            }
            Art::Synthwave => ground.child(painted(synthwave)),
            Art::Scanlines(colour) => match tint(colour, 1.0) {
                Some(colour) => ground.child(painted(move |bounds, window| {
                    let mut y = 0.0;
                    while y < f32::from(bounds.size.height) {
                        window.paint_quad(gpui::fill(
                            Bounds::new(point(bounds.origin.x, bounds.origin.y + px(y)), size(bounds.size.width, px(1.0))),
                            colour,
                        ));
                        y += 3.0;
                    }
                })),
                None => ground,
            },
            Art::Dots(colour) => match tint(colour, 1.0) {
                Some(colour) => ground.child(painted(move |bounds, window| {
                    let (wide, tall) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let mut x = 12.0;
                    while x < wide {
                        let mut y = 12.0;
                        while y < tall {
                            let dot = Bounds::new(point(bounds.origin.x + px(x), bounds.origin.y + px(y)), size(px(1.6), px(1.6)));
                            window.paint_quad(gpui::fill(dot, colour).corner_radii(px(0.8)));
                            y += 24.0;
                        }
                        x += 24.0;
                    }
                })),
                None => ground,
            },
        };
    }
    ground
}

fn tint(colour: baboon_core::themes::Color, strength: f64) -> Option<Hsla> {
    let [r, g, b, a] = colour.rgba()?;
    Some(gpui::Rgba { r: r as f32, g: g as f32, b: b as f32, a: (a * strength) as f32 }.into())
}

fn glow(colour: Hsla, blur: f32, spread: f32) -> gpui::BoxShadow {
    gpui::BoxShadow { color: colour, offset: point(px(0.0), px(0.0)), blur_radius: px(blur), spread_radius: px(spread), inset: false }
}

/// A layer the size of the window, painted by hand.
fn painted(paint: impl Fn(Bounds<Pixels>, &mut Window) + 'static) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, (), window, _| paint(bounds, window)).absolute().top_0().left_0().size_full()
}

fn hex(value: u32, alpha: f32) -> Hsla {
    gpui::Rgba { a: alpha, ..gpui::rgb(value) }.into()
}

/// A striped sun on the horizon and a grid running to the edge.
fn synthwave(bounds: Bounds<Pixels>, window: &mut Window) {
    let (wide, tall) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
    // The sun, yellow at its top and pink at its foot, striped across its lower half.
    let radius = wide.min(tall) * 0.26;
    let (centre_x, centre_y) = (wide * 0.5, tall * 0.6);
    let sun = Bounds::new(at(centre_x - radius, centre_y - radius), size(px(radius * 2.0), px(radius * 2.0)));
    let mut disc = gpui::fill(sun, gpui::transparent_black()).corner_radii(px(radius));
    disc.background =
        gpui::linear_gradient(180.0, gpui::linear_color_stop(hex(0xFFD166, 1.0), 0.0), gpui::linear_color_stop(hex(0xFF5E9A, 1.0), 1.0));
    window.paint_quad(disc);
    let (mut y, mut gap) = (centre_y + 6.0, 5.0);
    while y < centre_y + radius {
        window.paint_quad(gpui::fill(Bounds::new(at(centre_x - radius, y), size(px(radius * 2.0), px(gap * 0.55))), hex(0x1F0A3C, 1.0)));
        y += gap;
        gap += 2.5;
    }
    // The grid under the horizon: lines out of one point, and rows that spread as they near.
    let horizon = tall * 0.64;
    let line = hex(0xFF7EDB, 0.35);
    for index in -14..=14 {
        let mut path = PathBuilder::stroke(px(1.0));
        path.move_to(at(wide / 2.0, horizon));
        path.line_to(at(wide / 2.0 + index as f32 * wide / 9.0, tall));
        if let Ok(path) = path.build() {
            window.paint_path(path, line);
        }
    }
    let (mut row, mut step) = (horizon, 4.0);
    while row < tall {
        window.paint_quad(gpui::fill(Bounds::new(at(0.0, row), size(px(wide), px(1.0))), line));
        row += step;
        step *= 1.4;
    }
    // The glow along the horizon.
    window.paint_quad(gpui::fill(Bounds::new(at(0.0, horizon - 1.0), size(px(wide), px(2.0))), hex(0xFF7EDB, 0.6)));
}
