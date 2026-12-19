//! The main tabs' icons, drawn rather than picked: each still while its tab is not the one
//! chosen, and doing the thing it depicts for a moment when it is — a parcel picked up, a book
//! going onto the shelf, a flag waving, a pearl rolling into the den, a pin pressed or pulled,
//! the rider revving. The Pulse Deck's trace pulses for as long as its page shows, and while a
//! review's agent is at work the Git Ops flag gives way to a glowing orb.
//!
//! Each is vector in a unit box (one tall, `aspect` wide), drawn with `Pen` into whatever the
//! icon's frame turns out to be. Big shapes only: nothing that would land on half a pixel at
//! 13 points. What moves is read from the one motion clock (`crate::motion`); still, every
//! glyph draws its rest pose.

use crate::motion::Motion;
use crate::shell::Shell;
use crate::theme::pt;
use baboon_core::window::MainView;
use gpui::{canvas, point, prelude::*, px, Bounds, Hsla, LineCap, LineJoin, PathBuilder, PathStyle, Pixels, StrokeOptions, Window};
use std::f32::consts::PI;

/// An affine map, `x' = a·x + c·y + e`, `y' = b·x + d·y + f`, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn apply(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// This map after `local`: what drawing in `local`'s space lands on.
    fn then(&self, local: Affine) -> Affine {
        Affine {
            a: self.a * local.a + self.c * local.b,
            b: self.b * local.a + self.d * local.b,
            c: self.a * local.c + self.c * local.d,
            d: self.b * local.c + self.d * local.d,
            e: self.a * local.e + self.c * local.f + self.e,
            f: self.b * local.e + self.d * local.f + self.f,
        }
    }

    fn scale_factor(&self) -> f32 {
        (self.a * self.d - self.b * self.c).abs().sqrt()
    }
}

/// An outline in the unit box.
#[derive(Clone, Debug, Default)]
pub struct Shape(Vec<Seg>);

#[derive(Clone, Copy, Debug)]
enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    Quad((f32, f32), (f32, f32)),
    Cubic((f32, f32), (f32, f32), (f32, f32)),
    Close,
}

/// The cubic Bézier circle constant: a quarter arc's control points sit this far along the
/// tangents.
const KAPPA: f32 = 0.552_284_8;

impl Shape {
    pub fn new() -> Shape {
        Shape(Vec::new())
    }
    pub fn move_to(mut self, x: f32, y: f32) -> Shape {
        self.0.push(Seg::Move(x, y));
        self
    }
    pub fn line_to(mut self, x: f32, y: f32) -> Shape {
        self.0.push(Seg::Line(x, y));
        self
    }
    pub fn quad_to(mut self, x: f32, y: f32, cx: f32, cy: f32) -> Shape {
        self.0.push(Seg::Quad((x, y), (cx, cy)));
        self
    }
    pub fn cubic_to(mut self, x: f32, y: f32, c1: (f32, f32), c2: (f32, f32)) -> Shape {
        self.0.push(Seg::Cubic((x, y), c1, c2));
        self
    }
    pub fn close(mut self) -> Shape {
        self.0.push(Seg::Close);
        self
    }
    /// An SVG elliptical arc from the current point to (`x`, `y`), as cubic pieces of at most a
    /// quarter turn (the endpoint parameterisation of SVG 1.1, appendix F.6).
    #[allow(clippy::too_many_arguments)]
    pub fn arc_to(mut self, x: f32, y: f32, rx: f32, ry: f32, rotation_degrees: f32, large: bool, sweep: bool) -> Shape {
        let (x1, y1) = self.current();
        if (x1 - x).abs() < 1e-6 && (y1 - y).abs() < 1e-6 {
            return self;
        }
        if rx == 0.0 || ry == 0.0 {
            return self.line_to(x, y);
        }
        let (sin, cos) = rotation_degrees.to_radians().sin_cos();
        let (dx, dy) = ((x1 - x) / 2.0, (y1 - y) / 2.0);
        let (x1p, y1p) = (cos * dx + sin * dy, -sin * dx + cos * dy);
        let (mut rx, mut ry) = (rx, ry);
        let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
        if lambda > 1.0 {
            rx *= lambda.sqrt();
            ry *= lambda.sqrt();
        }
        let numerator = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
        let denominator = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
        let mut root = if denominator > 0.0 { (numerator / denominator).sqrt() } else { 0.0 };
        if large == sweep {
            root = -root;
        }
        let (cxp, cyp) = (root * rx * y1p / ry, -root * ry * x1p / rx);
        let (cx, cy) = (cos * cxp - sin * cyp + (x1 + x) / 2.0, sin * cxp + cos * cyp + (y1 + y) / 2.0);
        let angle = |ux: f32, uy: f32, vx: f32, vy: f32| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
        let start = angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
        let mut delta = angle((x1p - cxp) / rx, (y1p - cyp) / ry, (-x1p - cxp) / rx, (-y1p - cyp) / ry);
        if !sweep && delta > 0.0 {
            delta -= std::f32::consts::TAU;
        } else if sweep && delta < 0.0 {
            delta += std::f32::consts::TAU;
        }
        let pieces = (delta.abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
        let step = delta / pieces as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let at = |t: f32| {
            let (s, c) = t.sin_cos();
            (cx + rx * c * cos - ry * s * sin, cy + rx * c * sin + ry * s * cos)
        };
        let tangent = |t: f32| {
            let (s, c) = t.sin_cos();
            (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
        };
        for piece in 0..pieces {
            let (t0, t1) = (start + step * piece as f32, start + step * (piece + 1) as f32);
            let (p0, p1) = (at(t0), at(t1));
            let (d0, d1) = (tangent(t0), tangent(t1));
            let end = if piece + 1 == pieces { (x, y) } else { p1 };
            self = self.cubic_to(end.0, end.1, (p0.0 + k * d0.0, p0.1 + k * d0.1), (p1.0 - k * d1.0, p1.1 - k * d1.1));
        }
        self
    }

    /// Where the outline's pen stands: the end of its last piece, or the start of the contour
    /// a close returned to.
    fn current(&self) -> (f32, f32) {
        let mut start = (0.0, 0.0);
        let mut at = (0.0, 0.0);
        for seg in &self.0 {
            match *seg {
                Seg::Move(x, y) => {
                    start = (x, y);
                    at = start;
                }
                Seg::Line(x, y) => at = (x, y),
                Seg::Quad(to, _) | Seg::Cubic(to, _, _) => at = to,
                Seg::Close => at = start,
            }
        }
        at
    }

    /// The number of pieces in the outline.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The smallest and largest corner of the points the outline passes through or is pulled by.
    pub fn extent(&self) -> ((f32, f32), (f32, f32)) {
        let mut min = (f32::MAX, f32::MAX);
        let mut max = (f32::MIN, f32::MIN);
        let mut take = |(x, y): (f32, f32)| {
            min = (min.0.min(x), min.1.min(y));
            max = (max.0.max(x), max.1.max(y));
        };
        for seg in &self.0 {
            match *seg {
                Seg::Move(x, y) | Seg::Line(x, y) => take((x, y)),
                Seg::Quad(to, c) => {
                    take(to);
                    take(c);
                }
                Seg::Cubic(to, c1, c2) => {
                    take(to);
                    take(c1);
                    take(c2);
                }
                Seg::Close => {}
            }
        }
        (min, max)
    }

    pub fn polygon(mut self, points: &[(f32, f32)]) -> Shape {
        for (index, (x, y)) in points.iter().copied().enumerate() {
            self = if index == 0 { self.move_to(x, y) } else { self.line_to(x, y) };
        }
        self.close()
    }
    /// An ellipse in the box `x, y, w, h`; `reversed` winds it the other way, for a hole cut by
    /// the non-zero rule.
    pub fn ellipse(self, x: f32, y: f32, w: f32, h: f32, reversed: bool) -> Shape {
        let (cx, cy, rx, ry) = (x + w / 2.0, y + h / 2.0, w / 2.0, h / 2.0);
        let (kx, ky) = (rx * KAPPA, ry * KAPPA);
        let shape = self.move_to(cx + rx, cy);
        if !reversed {
            shape
                .cubic_to(cx, cy + ry, (cx + rx, cy + ky), (cx + kx, cy + ry))
                .cubic_to(cx - rx, cy, (cx - kx, cy + ry), (cx - rx, cy + ky))
                .cubic_to(cx, cy - ry, (cx - rx, cy - ky), (cx - kx, cy - ry))
                .cubic_to(cx + rx, cy, (cx + kx, cy - ry), (cx + rx, cy - ky))
                .close()
        } else {
            shape
                .cubic_to(cx, cy - ry, (cx + rx, cy - ky), (cx + kx, cy - ry))
                .cubic_to(cx - rx, cy, (cx - kx, cy - ry), (cx - rx, cy - ky))
                .cubic_to(cx, cy + ry, (cx - rx, cy + ky), (cx - kx, cy + ry))
                .cubic_to(cx + rx, cy, (cx + kx, cy + ry), (cx + rx, cy + ky))
                .close()
        }
    }
    pub fn circle(self, cx: f32, cy: f32, r: f32) -> Shape {
        self.ellipse(cx - r, cy - r, r * 2.0, r * 2.0, false)
    }
    /// A rectangle, wound the other way when `reversed`.
    pub fn rect(self, x: f32, y: f32, w: f32, h: f32, reversed: bool) -> Shape {
        if reversed {
            self.polygon(&[(x, y), (x, y + h), (x + w, y + h), (x + w, y)])
        } else {
            self.polygon(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h)])
        }
    }
    /// A rounded rectangle; `top_only` squares the two bottom corners.
    pub fn rounded(self, x: f32, y: f32, w: f32, h: f32, r: f32, top_only: bool) -> Shape {
        let r = r.min(w / 2.0).min(h / 2.0);
        let k = r * (1.0 - KAPPA);
        let (right, bottom) = (x + w, y + h);
        let mut shape = self.move_to(x + r, y).line_to(right - r, y).cubic_to(right, y + r, (right - k, y), (right, y + k));
        if top_only {
            shape = shape.line_to(right, bottom).line_to(x, bottom);
        } else {
            shape = shape
                .line_to(right, bottom - r)
                .cubic_to(right - r, bottom, (right, bottom - k), (right - k, bottom))
                .line_to(x + r, bottom)
                .cubic_to(x, bottom - r, (x + k, bottom), (x, bottom - k));
        }
        shape.line_to(x, y + r).cubic_to(x + r, y, (x, y + k), (x + k, y)).close()
    }
}

/// Draws in the unit box mapped onto a frame, with a stack of transforms like a graphics context's.
pub struct Pen<'w> {
    window: &'w mut Window,
    map: Affine,
    /// Multiplies every colour's alpha: a layer's opacity.
    pub alpha: f32,
}

impl<'w> Pen<'w> {
    /// The unit box (`aspect` wide, one tall), as large as fits the frame and centred in it.
    pub fn new(window: &'w mut Window, bounds: Bounds<Pixels>, aspect: f32) -> Pen<'w> {
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let unit = (width / aspect).min(height);
        let e = f32::from(bounds.origin.x) + (width - unit * aspect) / 2.0;
        let f = f32::from(bounds.origin.y) + (height - unit) / 2.0;
        Pen { window, map: Affine { a: unit, b: 0.0, c: 0.0, d: unit, e, f }, alpha: 1.0 }
    }

    pub fn translate(&mut self, x: f32, y: f32) {
        self.map = self.map.then(Affine { e: x, f: y, ..Affine::IDENTITY });
    }
    pub fn scale(&mut self, x: f32, y: f32) {
        self.map = self.map.then(Affine { a: x, d: y, ..Affine::IDENTITY });
    }
    pub fn rotate(&mut self, radians: f32) {
        let (sin, cos) = radians.sin_cos();
        self.map = self.map.then(Affine { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 });
    }
    /// Turns about a point.
    pub fn rotate_about(&mut self, x: f32, y: f32, radians: f32) {
        self.translate(x, y);
        self.rotate(radians);
        self.translate(-x, -y);
    }

    /// Runs `draw` with the transforms and opacity it sets kept to itself.
    pub fn layer(&mut self, draw: impl FnOnce(&mut Pen)) {
        let (map, alpha) = (self.map, self.alpha);
        draw(self);
        self.map = map;
        self.alpha = alpha;
    }

    fn build(&self, mut builder: PathBuilder, shape: &Shape) -> Option<gpui::Path> {
        let at = |p: (f32, f32)| {
            let (x, y) = self.map.apply(p);
            point(px(x), px(y))
        };
        for seg in &shape.0 {
            match *seg {
                Seg::Move(x, y) => builder.move_to(at((x, y))),
                Seg::Line(x, y) => builder.line_to(at((x, y))),
                Seg::Quad(to, ctrl) => builder.curve_to(at(to), at(ctrl)),
                Seg::Cubic(to, c1, c2) => builder.cubic_bezier_to(at(to), at(c1), at(c2)),
                Seg::Close => builder.close(),
            }
        }
        builder.build().ok()
    }

    /// Fills by the even-odd rule: a contour inside another cuts it.
    pub fn fill(&mut self, colour: Hsla, shape: &Shape) {
        if let Some(path) = self.build(PathBuilder::fill(), shape) {
            self.window.paint_path(path, colour.opacity(self.alpha));
        }
    }

    /// Fills by the non-zero rule: overlapping contours join; one wound the other way cuts.
    pub fn fill_joined(&mut self, colour: Hsla, shape: &Shape) {
        let builder = PathBuilder::fill().with_style(PathStyle::Fill(gpui::FillOptions { fill_rule: gpui::FillRule::NonZero }));
        if let Some(path) = self.build(builder, shape) {
            self.window.paint_path(path, colour.opacity(self.alpha));
        }
    }

    /// Strokes `width` units wide, rounded or butt at its ends.
    pub fn stroke(&mut self, colour: Hsla, width: f32, round: bool, shape: &Shape) {
        let line_width = (width * self.map.scale_factor()).max(0.5);
        let style = StrokeOptions {
            line_width,
            line_cap: if round { LineCap::Round } else { LineCap::Butt },
            line_join: LineJoin::Round,
            ..Default::default()
        };
        let builder = PathBuilder::stroke(px(line_width)).with_style(PathStyle::Stroke(style));
        if let Some(path) = self.build(builder, shape) {
            self.window.paint_path(path, colour.opacity(self.alpha));
        }
    }

    /// A soft glow round a circle in the unit box.
    pub fn glow(&mut self, colour: Hsla, cx: f32, cy: f32, r: f32, blur: f32) {
        let (x, y) = self.map.apply((cx, cy));
        let scale = self.map.scale_factor();
        let (radius, blur) = (r * scale, blur * scale);
        let bounds = Bounds::new(point(px(x - radius), px(y - radius)), gpui::size(px(radius * 2.0), px(radius * 2.0)));
        let shadow = gpui::BoxShadow {
            color: colour.opacity(self.alpha),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(blur),
            spread_radius: px(0.0),
            inset: false,
        };
        self.window.paint_drop_shadows(bounds, gpui::Corners::all(px(radius)), &[shadow]);
    }
}

/// The ember-to-white-hot palette of the review orb.
fn ember() -> Hsla {
    gpui::rgb(0xff7314).into()
}
fn amber() -> Hsla {
    gpui::rgb(0xff9e33).into()
}
fn white_hot() -> Hsla {
    gpui::rgb(0xfff2db).into()
}

/// What one tab's icon draws: which glyph, how far it has run, and its colours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub view: MainView,
    /// Its tab is the one chosen.
    pub active: bool,
    /// The loop's phase, 0…1, for a glyph that cycles while it plays.
    pub phase: f32,
    /// How far the flourish has run, 0…1; 0 when it is not playing.
    pub progress: f32,
    /// The flourish (or the trace's pulse) is playing now.
    pub playing: bool,
    /// Git Ops: a review's agent is at work.
    pub working: bool,
    /// Docked Apps: the windows are held in place.
    pub locked: bool,
    /// Seconds on the clock, for the orb's several rhythms.
    pub seconds: f32,
    pub tint: Hsla,
    /// The rider's fire: orange off the chosen chip, pale on it.
    pub fire: Hsla,
}

/// Seconds per cycle while a glyph plays: packing is deliberate, a flag is quick.
pub fn period(view: MainView) -> f64 {
    match view {
        MainView::Pods | MainView::Repos => 2.2,
        MainView::GitOps => 1.5,
        MainView::SiliconBurn | MainView::Grotto | MainView::DockedApps => 1.6,
        MainView::PulseDeck => 2.4,
    }
}

/// Width over height of the icon's box. Every tab gets the rider's width, so the icons share
/// one column whatever they draw.
pub const ASPECT: f32 = 1.62;

fn aspect(view: MainView) -> f32 {
    match view {
        MainView::Pods => 1.05,
        MainView::Repos => 1.1,
        MainView::GitOps | MainView::Grotto | MainView::DockedApps => 1.15,
        MainView::SiliconBurn => 1.62,
        MainView::PulseDeck => 1.4,
    }
}

/// The pose a tab's icon is in now.
pub fn pose(motion: &Motion, view: MainView, active: bool, working: bool, locked: bool, tint: Hsla, fire: Hsla) -> Pose {
    let progress = if active { motion.flourish() } else { None };
    // The trace pulses for as long as its page shows, the orb turns for as long as a review works.
    let looping = (view == MainView::PulseDeck && active) || (view == MainView::GitOps && working);
    let playing = (progress.is_some() || looping) && motion.moving();
    Pose {
        view,
        active,
        phase: if playing { motion.phase(period(view)) as f32 } else { 0.0 },
        progress: progress.unwrap_or(0.0) as f32,
        playing,
        working,
        locked,
        seconds: if motion.moving() { motion.now() as f32 } else { 0.0 },
        tint,
        fire,
    }
}

/// A tab's icon at `size` points tall, drawn in its pose.
pub fn tab_icon(pose: Pose, size: f32) -> gpui::Canvas<()> {
    canvas(|_, _, _| {}, move |bounds, _, window, _| draw(window, bounds, pose)).w(pt(size * ASPECT)).h(pt(size))
}

/// The icon for a page, wherever it is shown (the top bar, the menu bar's panel).
pub fn page_icon(shell: &Shell, view: MainView, active: bool, tint: Hsla, size: f32) -> gpui::Canvas<()> {
    let fire = if active { tint } else { shell.palette.orange() };
    let working = view == MainView::GitOps && shell.snapshot.reviews_at_work > 0;
    tab_icon(pose(&shell.motion, view, active, working, shell.docked.settings.locked, tint, fire), size)
}

pub fn draw(window: &mut Window, bounds: Bounds<Pixels>, pose: Pose) {
    if pose.view == MainView::GitOps && pose.working {
        let mut pen = Pen::new(window, bounds, 1.0);
        orb(&mut pen, pose);
        return;
    }
    let mut pen = Pen::new(window, bounds, aspect(pose.view));
    let play = pose.active && pose.playing;
    match pose.view {
        MainView::Pods => parcel(&mut pen, pose.tint, play.then_some(pose.phase)),
        MainView::Repos => shelf(&mut pen, pose.tint, play.then_some(pose.phase)),
        MainView::GitOps => flag(&mut pen, pose.tint, pose.active && pose.playing, pose.phase),
        MainView::Grotto => den(&mut pen, pose.tint, play.then_some(pose.phase)),
        MainView::DockedApps => pinned(&mut pen, pose.tint, if play { pose.progress } else { 0.0 }, pose.locked),
        MainView::SiliconBurn => rider(&mut pen, if play { pose.phase } else { 0.15 }, pose.active && pose.playing, pose.tint, pose.fire),
        MainView::PulseDeck => trace(&mut pen, pose.tint, if play { pose.phase } else { 0.0 }),
    }
}

/// Pods: a carton seen from above and in front, picked up and set down.
fn parcel(pen: &mut Pen, tint: Hsla, phase: Option<f32>) {
    let (mut lift, mut squash) = (0.0, 1.0);
    if let Some(p) = phase {
        if p < 0.30 {
            lift = (p / 0.30 * PI).sin() * 0.055;
        } else if p < 0.42 {
            squash = 1.0 - ((p - 0.30) / 0.12 * PI).sin() * 0.09;
        }
    }
    let (top, mid, bottom, left, right) = (0.20, 0.42, 0.86, 0.10, 0.95);
    let centre = (left + right) / 2.0;
    let shoulder = (top + mid) / 2.0;
    pen.layer(|pen| {
        // Lifted about the base, and squashed about it too, so the parcel keeps its footprint.
        pen.translate(0.0, -lift);
        pen.translate(centre, bottom);
        pen.scale(1.0 + (1.0 - squash) * 0.5, squash);
        pen.translate(-centre, -bottom);
        pen.fill(tint.opacity(0.55), &Shape::new().polygon(&[(centre, top), (right, shoulder), (centre, mid), (left, shoulder)]));
        let foot = bottom - (mid - shoulder);
        pen.fill(tint, &Shape::new().polygon(&[(left, shoulder), (centre, mid), (centre, bottom), (left, foot)]));
        pen.fill(tint.opacity(0.78), &Shape::new().polygon(&[(right, shoulder), (centre, mid), (centre, bottom), (right, foot)]));
        // The tape down the front corner: a parcel, not a crate.
        pen.stroke(tint.opacity(0.32), 0.055, true, &Shape::new().move_to(centre, top).line_to(centre, bottom));
    });
}

/// Repositories: three books on a shelf, and a fourth coming down into the gap.
fn shelf(pen: &mut Pen, tint: Hsla, phase: Option<f32>) {
    let shelf_y = 0.9;
    pen.fill(tint, &Shape::new().rounded(0.06, shelf_y, 1.02, 0.075, 0.035, false));
    let mut x = 0.1;
    for (index, (height, width)) in [(0.5, 0.17), (0.66, 0.14), (0.58, 0.19)].into_iter().enumerate() {
        pen.fill(tint.opacity(if index == 1 { 0.8 } else { 1.0 }), &Shape::new().rounded(x, shelf_y - height, width, height, 0.028, false));
        x += width + 0.035;
    }
    let (slot_x, slot_w, slot_h) = (x, 0.16, 0.62);
    match phase {
        Some(p) => {
            let drop = (p / 0.55).min(1.0);
            let eased = 1.0 - (1.0 - drop) * (1.0 - drop);
            let lift = (1.0 - eased) * 0.55;
            let tilt = (1.0 - eased) * -0.5;
            let fade = if p > 0.86 { (1.0 - p) / 0.14 } else { 1.0 };
            pen.layer(|pen| {
                pen.alpha *= fade;
                let (mid_x, base) = (slot_x + slot_w / 2.0, shelf_y);
                pen.translate(mid_x, base - lift);
                pen.rotate(tilt);
                pen.translate(-mid_x, -base);
                pen.fill(tint.opacity(0.9), &Shape::new().rounded(slot_x, shelf_y - slot_h - lift, slot_w, slot_h, 0.028, false));
            });
        }
        // Idle the row is full, so the shelf does not look as if it is missing one.
        None => pen.fill(tint.opacity(0.9), &Shape::new().rounded(slot_x, shelf_y - slot_h, slot_w, slot_h, 0.028, false)),
    }
}

/// Git Ops: a chequered flag; a wave travels out along it while it plays.
fn flag(pen: &mut Pen, tint: Hsla, playing: bool, phase: f32) {
    let pole_x = 0.17;
    pen.fill(tint, &Shape::new().rounded(pole_x - 0.04, 0.06, 0.08, 0.88, 0.04, false));
    let (cols, rows) = (4, 3);
    let (flag_w, flag_h, top) = (0.78, 0.46, 0.14);
    let (cell_w, cell_h) = (flag_w / cols as f32, flag_h / rows as f32);
    let amp = if playing { 0.055 } else { 0.018 };
    // Anchored at the pole and growing outwards, the way cloth moves.
    let wave = |t: f32| amp * t * (t * 4.4 - phase * PI * 2.0).sin();
    for row in 0..rows {
        for col in (0..cols).filter(|col| (row + col) % 2 == 0) {
            let x0 = pole_x + col as f32 * cell_w;
            let (t0, t1) = (col as f32 / cols as f32, (col + 1) as f32 / cols as f32);
            let y0 = top + row as f32 * cell_h;
            pen.fill(
                tint,
                &Shape::new().polygon(&[
                    (x0, y0 + wave(t0)),
                    (x0 + cell_w, y0 + wave(t1)),
                    (x0 + cell_w, y0 + cell_h + wave(t1)),
                    (x0, y0 + cell_h + wave(t0)),
                ]),
            );
        }
    }
    let mut edge = Vec::new();
    for step in 0..=12 {
        let t = step as f32 / 12.0;
        edge.push((pole_x + t * flag_w, top + wave(t)));
    }
    for step in (0..=12).rev() {
        let t = step as f32 / 12.0;
        edge.push((pole_x + t * flag_w, top + flag_h + wave(t)));
    }
    pen.stroke(tint.opacity(0.85), 0.05, false, &Shape::new().polygon(&edge));
}

/// Grotto: a rock arch with a pearl at its mouth, rolling to the back of the den as it plays.
fn den(pen: &mut Pen, tint: Hsla, phase: Option<f32>) {
    // Drawn in the full box, then set into the span the other glyphs take.
    pen.translate(0.575, 0.88);
    pen.scale(0.76, 0.76);
    pen.translate(-0.575, -0.97);
    let floor = 0.9;
    let rock = Shape::new()
        .move_to(0.04, floor)
        .cubic_to(0.575, 0.1, (0.04, 0.42), (0.25, 0.1))
        .cubic_to(1.11, floor, (0.9, 0.1), (1.11, 0.42))
        .close()
        .move_to(0.3, floor)
        .cubic_to(0.575, 0.4, (0.3, 0.58), (0.42, 0.4))
        .cubic_to(0.85, floor, (0.73, 0.4), (0.85, 0.58))
        .close();
    pen.fill(tint, &rock);
    pen.fill(tint, &Shape::new().rounded(0.0, floor, 1.15, 0.07, 0.035, false));
    let p = phase.unwrap_or(0.0);
    let travel = (p / 0.6).min(1.0);
    let eased = travel * travel * (3.0 - 2.0 * travel);
    let radius = 0.11 * (1.0 - eased * 0.28);
    let (x, y) = (0.575 - radius, floor - 2.0 * radius - 0.005);
    pen.fill(tint.opacity(0.95 - eased * 0.35), &Shape::new().ellipse(x, y, radius * 2.0, radius * 2.0, false));
    if phase.is_some() {
        // A glint crossing the pearl's face.
        let glint = (p * PI).sin();
        let side = radius * 2.0;
        pen.fill(
            gpui::white().opacity(0.75 * glint),
            &Shape::new().ellipse(x + side * (0.25 + 0.35 * glint), y + side * 0.22, side * 0.28, side * 0.28, false),
        );
    }
}

/// Docked Apps: a window card and the pin that holds it — pressed in while locked, pulled
/// while not. The flourish starts and ends at the still pose.
fn pinned(pen: &mut Pen, tint: Hsla, progress: f32, locked: bool) {
    let t = progress.clamp(0.0, 1.0);
    let (card_x, card_y, card_w, card_h, corner, band) = (0.13, 0.3, 0.9, 0.6, 0.09, 0.15);
    let press = if locked && t < 0.4 { (t / 0.4 * PI).sin() } else { 0.0 };
    let dip = 0.025 * press;
    let tilt = if locked { 0.0 } else { (-9.0 + 5.0 * (t * PI * 3.0).sin() * (1.0 - t)).to_radians() };
    pen.layer(|pen| {
        pen.translate(0.0, dip);
        pen.rotate_about(card_x + card_w - 0.1, card_y, tilt);
        let card = Shape::new().rounded(card_x, card_y, card_w, card_h, corner, false);
        if locked {
            pen.fill(tint.opacity(0.34), &card);
        } else {
            pen.fill(tint.opacity(0.14), &card);
            pen.stroke(tint.opacity(0.9), 0.06, false, &card);
        }
        // The title band, inside the card's own top corners.
        pen.fill(tint.opacity(if locked { 0.62 } else { 1.0 }), &Shape::new().rounded(card_x, card_y, card_w, band, corner, true));
    });
    let head_radius = 0.14;
    let (head_x, head_y) = (card_x + card_w / 2.0, card_y + 0.02);
    let glint = |pen: &mut Pen, x: f32, y: f32, r: f32| {
        let g = r * 0.34;
        pen.fill(gpui::white().opacity(0.55), &Shape::new().ellipse(x - r * 0.35 - g / 2.0, y - r * 0.35 - g / 2.0, g, g, false));
    };
    if locked {
        let radius = head_radius * (1.0 - 0.12 * press);
        let seat = radius + 0.035;
        pen.fill(tint.opacity(0.18), &Shape::new().circle(head_x, head_y + dip, seat));
        pen.fill(tint, &Shape::new().circle(head_x, head_y + dip, radius));
        glint(pen, head_x, head_y + dip, radius);
        // The ring of the press, spreading and fading after it.
        if t > 0.3 && t < 0.95 {
            let spread = (t - 0.3) / 0.65;
            pen.stroke(tint.opacity(0.55 * (1.0 - spread)), 0.045, false, &Shape::new().circle(head_x, head_y, head_radius + 0.3 * spread));
        }
    } else {
        let bob = (t * PI * 3.0).sin() * (1.0 - t) * 0.03;
        let (x, y) = (head_x + 0.1, 0.12 + bob);
        pen.layer(|pen| {
            pen.rotate_about(x, y, (-28.0_f32).to_radians());
            let root = y + head_radius * 0.6;
            pen.fill(tint, &Shape::new().polygon(&[(x - 0.035, root), (x + 0.035, root), (x, root + 0.3)]));
            pen.fill(tint, &Shape::new().circle(x, y, head_radius));
            glint(pen, x, y, head_radius);
        });
    }
}

/// Silicon Burn: a flaming skull hunched over a motorcycle; riding, the flames lick, the speed
/// lines stream and the exhaust puffs.
fn rider(pen: &mut Pen, phase: f32, riding: bool, tint: Hsla, fire: Hsla) {
    let ground = 0.93;
    let wheel = 0.155;
    let rear = (0.28, ground - wheel);
    let front = (1.30, ground - wheel);
    if riding {
        for i in 0..3 {
            let lane = ground - 0.13 - i as f32 * 0.26;
            let travel = (phase * 2.0 + i as f32 * 0.37).fract();
            let x = 0.20 - travel * 0.30;
            pen.stroke(fire.opacity(0.5 - i as f32 * 0.12), 0.05, true, &Shape::new().move_to(x, lane).line_to(x - 0.17, lane));
        }
    }
    for (x, y) in [rear, front] {
        pen.stroke(tint, 0.075, false, &Shape::new().circle(x, y, wheel));
    }
    let frame = Shape::new()
        .move_to(rear.0, rear.1)
        .line_to(0.52, ground - 0.34)
        .line_to(0.92, ground - 0.34)
        .line_to(1.06, ground - 0.44)
        .line_to(front.0, front.1);
    pen.stroke(tint, 0.075, true, &frame);
    pen.stroke(tint, 0.06, true, &Shape::new().move_to(0.99, ground - 0.50).line_to(1.14, ground - 0.47));
    pen.stroke(tint, 0.10, true, &Shape::new().move_to(0.68, ground - 0.34).quad_to(0.77, ground - 0.50, 0.68, ground - 0.45));
    pen.stroke(tint, 0.07, true, &Shape::new().move_to(0.76, ground - 0.46).line_to(1.02, ground - 0.49));
    // The fire, streaming back off the skull, drawn behind it.
    let heat = if riding { 1.0 } else { 0.66 };
    let (sx, sy, r) = (0.82, ground - 0.60, 0.20);
    for i in 0..3 {
        let t = (phase * if riding { 2.2 } else { 0.9 } + i as f32 * 0.31).fract();
        let flicker = (t * PI * 2.0).sin();
        let reach = (0.26 + heat * (0.20 + 0.09 * flicker)) * if i == 1 { 1.15 } else { 0.9 };
        let lift = i as f32 * 0.13 - 0.15;
        let (rx, ry) = (sx - r * 0.5, sy + lift);
        let tongue = Shape::new()
            .move_to(rx, ry - 0.07)
            .quad_to(rx - reach, ry - 0.10 - flicker * 0.06, rx - reach * 0.5, ry + 0.10)
            .quad_to(rx, ry + 0.09, rx - reach * 0.45, ry + 0.12)
            .close();
        pen.fill(fire.opacity(if i == 1 { 1.0 } else { 0.62 }), &tongue);
    }
    // The skull: the cranium with its sockets and nose cut out (wound the other way), and the
    // jaw with two gaps for teeth — cut, not painted, so they read on every background.
    let mut cranium = Shape::new().ellipse(sx - r, sy - r, r * 2.0, r * 1.75, false);
    for dx in [-r * 0.40, r * 0.40] {
        cranium = cranium.ellipse(sx + dx - r * 0.30, sy - r * 0.32, r * 0.60, r * 0.66, true);
    }
    cranium = cranium.polygon(&[(sx, sy + r * 0.18), (sx + r * 0.15, sy + r * 0.46), (sx - r * 0.15, sy + r * 0.46)]);
    for dx in [-r * 0.16, r * 0.16] {
        cranium = cranium.rect(sx + dx - r * 0.045, sy + r * 0.52, r * 0.09, r * 0.2, true);
    }
    pen.fill_joined(tint, &cranium);
    let mut jaw = Shape::new().rounded(sx - r * 0.46, sy + r * 0.45, r * 0.92, r * 0.7, r * 0.18, false);
    for dx in [-r * 0.16, r * 0.16] {
        jaw = jaw.rect(sx + dx - r * 0.045, sy + r * 0.52, r * 0.09, r * 0.6, true);
    }
    pen.fill_joined(tint, &jaw);
    if riding {
        let puff = 0.10 + 0.05 * (phase * PI * 4.0).sin();
        let (mx, my) = (rear.0 - wheel * 0.85, rear.1 + wheel * 0.62);
        let plume = Shape::new()
            .move_to(mx, my - 0.055)
            .quad_to(mx - puff * 2.6, my - 0.02, mx - puff * 1.2, my - 0.09)
            .quad_to(mx, my + 0.055, mx - puff * 1.2, my + 0.07)
            .close();
        pen.fill(fire.opacity(0.8), &plume);
    }
}

/// Pulse Deck: a heartbeat trace; while its page shows it beats, twice in each cycle.
fn trace(pen: &mut Pen, tint: Hsla, phase: f32) {
    let width = 1.4;
    let points = [(0.04, 0.45), (0.25, 0.45), (0.36, 0.8), (0.51, 0.16), (0.65, 0.62), (0.74, 0.45), (0.96, 0.45)];
    let mut line = Shape::new();
    for (index, (x, y)) in points.into_iter().enumerate() {
        line = if index == 0 { line.move_to(x * width, y) } else { line.line_to(x * width, y) };
    }
    // The pulse's keyframes: dim, back, half dim, back, then rest.
    let keys = [(0.0, 1.0), (0.18, 0.45), (0.3, 1.0), (0.42, 0.7), (0.56, 1.0), (1.0, 1.0)];
    let mut opacity = 1.0;
    for pair in keys.windows(2) {
        let ((t0, v0), (t1, v1)) = (pair[0], pair[1]);
        if (t0..=t1).contains(&phase) {
            opacity = v0 + (v1 - v0) * (phase - t0) / (t1 - t0);
            break;
        }
    }
    pen.stroke(tint.opacity(opacity), 0.12, true, &line);
}

/// Git Ops while a review is at work: a glowing membrane with a light running round its rim
/// and a burst of petals, ember to white-hot, turning and breathing inside it.
fn orb(pen: &mut Pen, pose: Pose) {
    let s = pose.seconds;
    let (c, radius) = (0.5, 0.46);
    let pulse = 0.5 - 0.5 * (s / 0.9 * PI).cos();
    pen.glow(ember().opacity(0.35 + 0.3 * pulse), c, c, radius * 0.9, 0.22);
    let blob = |wobble: f32, phase: f32| {
        let mut points = Vec::with_capacity(49);
        for i in 0..48 {
            let t = i as f32 / 48.0 * 2.0 * PI;
            let r = radius * (1.0 + wobble * (3.0 * t + phase).sin() + wobble * 0.5 * (5.0 * t - phase * 1.3).sin());
            points.push((c + r * t.cos(), c + r * t.sin()));
        }
        Shape::new().polygon(&points)
    };
    let membrane = blob(0.07, s / 3.2 * 2.0 * PI);
    pen.fill(ember().opacity(0.12), &membrane);
    pen.stroke(amber().opacity(0.85), 0.04, false, &membrane);
    // A petal burst: each petal reaching out and drawing back on its own rhythm.
    let flower = |r: f32, petals: usize, jag: f32, phase: f32, curl: f32, turn: f32| {
        let steps = petals * 24;
        let span = 2.0 * PI / petals as f32;
        let mut points = Vec::with_capacity(steps);
        for i in 0..steps {
            let t = i as f32 / steps as f32 * 2.0 * PI;
            let k = ((t / span) as usize).min(petals - 1);
            let within = (t - k as f32 * span) / span;
            let shape = (within * PI).sin().max(0.0).powf(0.9);
            let reach = 1.0 - jag * 0.5 * (1.0 + (phase + k as f32 * 2.4).sin());
            let rr = r * (0.2 + 0.8 * shape * reach);
            let angle = t + turn + curl * (rr / r) * if k.is_multiple_of(2) { 1.0 } else { -0.6 };
            points.push((c + rr * angle.cos(), c + rr * angle.sin()));
        }
        Shape::new().polygon(&points)
    };
    let breathe = 0.82 + 0.26 * (0.5 - 0.5 * (s / 1.1 * PI).cos());
    let outer = flower(radius * 0.92 * breathe, 7, 0.6, s / 2.6 * 2.0 * PI, 0.35, s / 7.0 * 2.0 * PI);
    pen.fill(ember().opacity(0.85), &outer);
    let middle = flower(radius * 0.7 * breathe, 7, 0.6, s / 2.6 * 2.0 * PI + 0.4, 0.35, s / 7.0 * 2.0 * PI);
    pen.fill(amber(), &middle);
    let inner = flower(radius * 0.58, 5, 0.45 + 0.15 * (s * 3.3).sin(), s / 1.9 * 2.0 * PI + 1.1, -0.5, -s / 4.5 * 2.0 * PI);
    pen.fill(white_hot().opacity(0.8), &inner);
    // The core and its glow pulse together.
    pen.glow(white_hot().opacity(0.65 + 0.35 * pulse), c, c, radius * 0.18, 0.12);
    pen.fill(white_hot().opacity(0.65 + 0.35 * pulse), &Shape::new().circle(c, c, radius * 0.16));
    // The rim light: an arc a seventh of the way round, running backwards.
    let start = -s / 1.8 * 2.0 * PI;
    let mut arc = Shape::new();
    for i in 0..=10 {
        let t = start + i as f32 / 10.0 * 0.14 * 2.0 * PI;
        let (x, y) = (c + radius * t.cos(), c + radius * t.sin());
        arc = if i == 0 { arc.move_to(x, y) } else { arc.line_to(x, y) };
    }
    pen.stroke(white_hot(), 0.045, true, &arc);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_composes_like_a_graphics_context() {
        let base = Affine { a: 10.0, b: 0.0, c: 0.0, d: 10.0, e: 5.0, f: 7.0 };
        let moved = base.then(Affine { e: 1.0, f: 2.0, ..Affine::IDENTITY });
        assert_eq!(moved.apply((0.0, 0.0)), (15.0, 27.0));
        let (sin, cos) = (PI / 2.0).sin_cos();
        let turned = base.then(Affine { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 });
        let (x, y) = turned.apply((1.0, 0.0));
        assert!((x - 5.0).abs() < 1e-4 && (y - 17.0).abs() < 1e-4, "a quarter turn takes x to y, y down: {x} {y}");
        assert!((turned.scale_factor() - 10.0).abs() < 1e-4);
    }

    #[test]
    fn a_tab_plays_only_while_chosen_and_the_clock_moves() {
        let tint = gpui::black();
        let mut motion = Motion::default();
        let still = pose(&motion, MainView::Pods, true, false, true, tint, tint);
        assert!(!still.playing && still.phase == 0.0);
        motion.frozen = Some(100.0);
        motion.note_page(Some((MainView::Repos, true)));
        motion.note_page(Some((MainView::Pods, true)));
        motion.frozen = Some(100.5);
        let playing = pose(&motion, MainView::Pods, true, false, true, tint, tint);
        assert!(playing.playing && playing.progress > 0.0);
        assert!(!pose(&motion, MainView::Repos, false, false, true, tint, tint).playing, "another tab holds still");
        // The trace beats for as long as its page shows; the orb for as long as a review works.
        motion.frozen = Some(200.0);
        assert!(pose(&motion, MainView::PulseDeck, true, false, true, tint, tint).playing);
        assert!(pose(&motion, MainView::GitOps, false, true, true, tint, tint).playing);
        assert!(!pose(&motion, MainView::GitOps, false, false, true, tint, tint).playing);
    }
}
