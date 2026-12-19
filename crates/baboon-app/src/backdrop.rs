//! What is behind everything: the theme's gradient and its art, drawn here from the theme's
//! description (no images, any size).

use crate::theme::Palette;
use baboon_core::themes::Art;
use gpui::{div, linear_color_stop, linear_gradient, prelude::*, Div};

pub fn backdrop(palette: &Palette) -> Div {
    let fill = match palette.background.as_slice() {
        [] => gpui::Background::from(gpui::black()),
        [only] => gpui::Background::from(*only),
        [first, .., last] => linear_gradient(135.0, linear_color_stop(*first, 0.0), linear_color_stop(*last, 1.0)),
    };
    let mut ground = div().absolute().top_0().left_0().size_full().overflow_hidden().bg(fill);
    for art in palette.art {
        if let Art::Blobs(blobs) = art {
            for blob in blobs.iter() {
                let Some([r, g, b, a]) = blob.color.rgba() else { continue };
                let colour: gpui::Hsla = gpui::Rgba { r: r as f32, g: g as f32, b: b as f32, a: (a * 0.9) as f32 }.into();
                // A soft spot: a point with a very wide, blurred shadow of the blob's colour.
                let radius = blob.size as f32 / 2.0;
                ground = ground.child(
                    div()
                        .absolute()
                        .left(gpui::relative(blob.x as f32))
                        .top(gpui::relative(blob.y as f32))
                        .size(gpui::px(2.0))
                        .rounded_full()
                        .shadow(vec![gpui::BoxShadow {
                            color: colour,
                            offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                            blur_radius: gpui::px(radius),
                            spread_radius: gpui::px(radius * 0.45),
                            inset: false,
                        }]),
                );
            }
        }
    }
    ground
}
