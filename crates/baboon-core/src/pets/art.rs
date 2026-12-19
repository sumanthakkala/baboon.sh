//! Draws the pets. Everything is vector, in a unit box whose bottom edge is the feet line and
//! whose centre is x = 0.5, so one drawing serves every size. Parts that move (tails,
//! tentacles, wings, hems) take their motion from the pose.
//!
//! What comes out is a list of shapes in the canvas's own points, in the order they are
//! painted: the window fills and strokes them and knows nothing about pets. Nothing here
//! touches a window, so every species can be drawn and looked at in a test.

use super::engine::{Eyes, Mouth, Point, Pose};
use super::Species;
use std::f64::consts::PI;

/// Canvas proportions relative to the pet size: room for tentacles, wings and ears.
pub const CANVAS_WIDTH_FACTOR: f64 = 1.7;
pub const CANVAS_HEIGHT_FACTOR: f64 = 1.35;

/// The canvas a pet of `pet_size` points is drawn in: width, height.
pub fn canvas_size(pet_size: f64) -> (f64, f64) {
    (pet_size * CANVAS_WIDTH_FACTOR, pet_size * CANVAS_HEIGHT_FACTOR)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const WHITE: Rgba = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    pub const INK: Rgba = Rgba { r: 0.13, g: 0.12, b: 0.16, a: 1.0 };
    pub const BLUSH: Rgba = Rgba { r: 0.98, g: 0.62, b: 0.66, a: 1.0 };

    /// `#rrggbb`; anything else is the ink.
    pub fn hex(value: &str) -> Rgba {
        let digits = value.trim_start_matches('#');
        let channel = |at: usize| digits.get(at..at + 2).and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match (channel(0), channel(2), channel(4)) {
            (Some(r), Some(g), Some(b)) => Rgba { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a: 1.0 },
            _ => Rgba::INK,
        }
    }

    pub fn opacity(self, alpha: f32) -> Rgba {
        Rgba { a: self.a * alpha, ..self }
    }

    /// The colour with some of its colour taken out: 1 leaves it, 0 is its grey.
    pub fn saturated(self, amount: f32) -> Rgba {
        let grey = 0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b;
        let mix = |channel: f32| grey + (channel - grey) * amount;
        Rgba { r: mix(self.r), g: mix(self.g), b: mix(self.b), a: self.a }
    }
}

/// One step of an outline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    Move(Point),
    Line(Point),
    Quad { ctrl: Point, to: Point },
    Cubic { c1: Point, c2: Point, to: Point },
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Paint {
    Fill,
    /// A line this many points wide, with round ends.
    Stroke(f64),
}

/// One thing to paint: an outline in canvas points, filled or stroked in one colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub segs: Vec<Seg>,
    pub paint: Paint,
    pub color: Rgba,
}

impl Shape {
    /// Every point the outline names, control points included: a box around them holds the shape.
    pub fn points(&self) -> impl Iterator<Item = Point> + '_ {
        self.segs.iter().flat_map(|seg| match *seg {
            Seg::Move(p) | Seg::Line(p) => vec![p],
            Seg::Quad { ctrl, to } => vec![ctrl, to],
            Seg::Cubic { c1, c2, to } => vec![c1, c2, to],
            Seg::Close => Vec::new(),
        })
    }
}

/// A turn, a stretch and a move, as one: `x' = a·x + c·y + e`, `y' = b·x + d·y + f`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Affine {
    const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn apply(&self, p: Point) -> Point {
        Point::new(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f)
    }

    /// This transform with `inner` done first, as a drawing context's calls stack up.
    fn then(&self, inner: Affine) -> Affine {
        Affine {
            a: self.a * inner.a + self.c * inner.b,
            b: self.b * inner.a + self.d * inner.b,
            c: self.a * inner.c + self.c * inner.d,
            d: self.b * inner.c + self.d * inner.d,
            e: self.a * inner.e + self.c * inner.f + self.e,
            f: self.b * inner.e + self.d * inner.f + self.f,
        }
    }

    fn translate(&self, x: f64, y: f64) -> Affine {
        self.then(Affine { e: x, f: y, ..Affine::IDENTITY })
    }

    fn scale(&self, x: f64, y: f64) -> Affine {
        self.then(Affine { a: x, d: y, ..Affine::IDENTITY })
    }

    fn rotate(&self, degrees: f64) -> Affine {
        let (sin, cos) = degrees.to_radians().sin_cos();
        self.then(Affine { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 })
    }

    /// How much a length grows under it, about: a line's width follows the drawing's size.
    fn growth(&self) -> f64 {
        (self.a * self.d - self.b * self.c).abs().sqrt()
    }
}

/// An outline in the unit box, before it is placed.
#[derive(Debug, Clone, Default)]
struct Path(Vec<Seg>);

impl Path {
    fn new() -> Path {
        Path::default()
    }
    fn move_to(&mut self, x: f64, y: f64) -> &mut Path {
        self.0.push(Seg::Move(Point::new(x, y)));
        self
    }
    fn line_to(&mut self, x: f64, y: f64) -> &mut Path {
        self.0.push(Seg::Line(Point::new(x, y)));
        self
    }
    fn quad_to(&mut self, x: f64, y: f64, cx: f64, cy: f64) -> &mut Path {
        self.0.push(Seg::Quad { ctrl: Point::new(cx, cy), to: Point::new(x, y) });
        self
    }
    fn close(&mut self) -> &mut Path {
        self.0.push(Seg::Close);
        self
    }
}

/// How far a quarter circle's control points sit along its tangents.
const KAPPA: f64 = 0.552_284_749_8;

fn ellipse(cx: f64, cy: f64, rx: f64, ry: f64) -> Path {
    let (kx, ky) = (rx * KAPPA, ry * KAPPA);
    let p = Point::new;
    Path(vec![
        Seg::Move(p(cx + rx, cy)),
        Seg::Cubic { c1: p(cx + rx, cy + ky), c2: p(cx + kx, cy + ry), to: p(cx, cy + ry) },
        Seg::Cubic { c1: p(cx - kx, cy + ry), c2: p(cx - rx, cy + ky), to: p(cx - rx, cy) },
        Seg::Cubic { c1: p(cx - rx, cy - ky), c2: p(cx - kx, cy - ry), to: p(cx, cy - ry) },
        Seg::Cubic { c1: p(cx + kx, cy - ry), c2: p(cx + rx, cy - ky), to: p(cx + rx, cy) },
        Seg::Close,
    ])
}

fn circle(cx: f64, cy: f64, r: f64) -> Path {
    ellipse(cx, cy, r, r)
}

fn rounded_rect(x: f64, y: f64, w: f64, h: f64, radius: f64) -> Path {
    let r = radius.min(w / 2.0).min(h / 2.0);
    let k = r * (1.0 - KAPPA);
    let p = Point::new;
    Path(vec![
        Seg::Move(p(x + r, y)),
        Seg::Line(p(x + w - r, y)),
        Seg::Cubic { c1: p(x + w - k, y), c2: p(x + w, y + k), to: p(x + w, y + r) },
        Seg::Line(p(x + w, y + h - r)),
        Seg::Cubic { c1: p(x + w, y + h - k), c2: p(x + w - k, y + h), to: p(x + w - r, y + h) },
        Seg::Line(p(x + r, y + h)),
        Seg::Cubic { c1: p(x + k, y + h), c2: p(x, y + h - k), to: p(x, y + h - r) },
        Seg::Line(p(x, y + r)),
        Seg::Cubic { c1: p(x, y + k), c2: p(x + k, y), to: p(x + r, y) },
        Seg::Close,
    ])
}

fn triangle(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> Path {
    let mut path = Path::new();
    path.move_to(a.0, a.1).line_to(b.0, b.1).line_to(c.0, c.1).close();
    path
}

/// A closed, smooth blob through `points` (quadratic curves through the midpoints).
fn smooth(points: &[(f64, f64)]) -> Path {
    let mut path = Path::new();
    let n = points.len();
    if n < 3 {
        return path;
    }
    let mid = |a: (f64, f64), b: (f64, f64)| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let start = mid(points[0], points[1]);
    path.move_to(start.0, start.1);
    for i in 1..=n {
        let (p, next) = (points[i % n], points[(i + 1) % n]);
        let to = mid(p, next);
        path.quad_to(to.0, to.1, p.0, p.1);
    }
    path.close();
    path
}

/// The part of an ellipse between two heights, as an outline: what a band clipped out of it leaves.
fn ellipse_band(cx: f64, cy: f64, rx: f64, ry: f64, top: f64, bottom: f64) -> Path {
    const STEPS: usize = 12;
    let (top, bottom) = (top.max(cy - ry), bottom.min(cy + ry));
    let mut path = Path::new();
    if bottom <= top {
        return path;
    }
    let half = |y: f64| rx * (1.0 - ((y - cy) / ry).powi(2)).max(0.0).sqrt();
    let height = |step: usize| top + (bottom - top) * step as f64 / STEPS as f64;
    path.move_to(cx - half(top), top);
    for step in 1..=STEPS {
        path.line_to(cx - half(height(step)), height(step));
    }
    for step in (0..=STEPS).rev() {
        path.line_to(cx + half(height(step)), height(step));
    }
    path.close();
    path
}

#[derive(Clone, Copy, PartialEq)]
enum EyeStyle {
    White,
    Dot,
}

struct Painter<'a> {
    out: Vec<Shape>,
    at: Affine,
    /// What every colour's alpha is multiplied by.
    opacity: f32,
    /// A lonely pet's colours are paler.
    saturation: f32,
    pose: &'a Pose,
    body: Rgba,
    detail: Rgba,
    accent: Rgba,
}

impl Painter<'_> {
    fn put(&mut self, path: &Path, paint: Paint, color: Rgba) {
        if path.0.is_empty() {
            return;
        }
        let at = self.at;
        let segs = path
            .0
            .iter()
            .map(|seg| match *seg {
                Seg::Move(p) => Seg::Move(at.apply(p)),
                Seg::Line(p) => Seg::Line(at.apply(p)),
                Seg::Quad { ctrl, to } => Seg::Quad { ctrl: at.apply(ctrl), to: at.apply(to) },
                Seg::Cubic { c1, c2, to } => Seg::Cubic { c1: at.apply(c1), c2: at.apply(c2), to: at.apply(to) },
                Seg::Close => Seg::Close,
            })
            .collect();
        let color = if self.saturation < 1.0 { color.saturated(self.saturation) } else { color };
        self.out.push(Shape { segs, paint, color: color.opacity(self.opacity) });
    }

    fn fill(&mut self, path: &Path, color: Rgba) {
        self.put(path, Paint::Fill, color);
    }

    fn stroke(&mut self, path: &Path, color: Rgba, width: f64) {
        let width = width * self.at.growth();
        self.put(path, Paint::Stroke(width), color);
    }

    // MARK: Faces

    /// An eye at `(cx, cy)` of radius `r`, in the pose's state, pupils following the pose's look.
    fn eye(&mut self, cx: f64, cy: f64, r: f64, style: EyeStyle, iris: Option<Rgba>) {
        let look = self.pose.look;
        match self.pose.eyes {
            Eyes::Blink | Eyes::Closed => {
                let mut line = Path::new();
                line.move_to(cx - r, cy).quad_to(cx + r, cy, cx, cy + r * 0.5);
                self.stroke(&line, Rgba::INK, (r * 0.28).max(0.02));
            }
            Eyes::Happy => {
                let mut arc = Path::new();
                arc.move_to(cx - r, cy + r * 0.2).quad_to(cx + r, cy + r * 0.2, cx, cy - r * 1.1);
                self.stroke(&arc, Rgba::INK, (r * 0.28).max(0.02));
            }
            Eyes::Open | Eyes::Wide | Eyes::Sleepy => {
                let wide = self.pose.eyes == Eyes::Wide;
                let rr = if wide { r * 1.2 } else { r };
                let pupil = if wide { rr * 0.42 } else { rr * 0.55 };
                let (ox, oy) = (look.x * rr * 0.35, look.y * rr * 0.3);
                match style {
                    EyeStyle::White => {
                        self.fill(&circle(cx, cy, rr), Rgba::WHITE);
                        if let Some(iris) = iris {
                            self.fill(&circle(cx + ox, cy + oy, pupil * 1.25), iris);
                        }
                        self.fill(&circle(cx + ox, cy + oy, pupil), Rgba::INK);
                        self.fill(&circle(cx + ox - pupil * 0.35, cy + oy - pupil * 0.35, pupil * 0.3), Rgba::WHITE);
                    }
                    EyeStyle::Dot => {
                        self.fill(&circle(cx + ox * 0.6, cy + oy * 0.6, rr), Rgba::INK);
                        self.fill(&circle(cx + ox * 0.6 - rr * 0.3, cy + oy * 0.6 - rr * 0.3, rr * 0.3), Rgba::WHITE);
                    }
                }
                if self.pose.eyes == Eyes::Sleepy {
                    // A heavy lid over the upper half: the part of the eye above its middle.
                    let lid = ellipse_band(cx, cy, rr * 1.02, rr * 1.02, cy - rr * 1.1, cy - rr * 0.05);
                    self.fill(&lid, self.body);
                    let mut line = Path::new();
                    line.move_to(cx - rr, cy - rr * 0.05).line_to(cx + rr, cy - rr * 0.05);
                    self.stroke(&line, Rgba::INK.opacity(0.7), (rr * 0.18).max(0.015));
                }
            }
        }
    }

    fn mouth(&mut self, cx: f64, cy: f64, w: f64, color: Rgba, width: f64) {
        let mut path = Path::new();
        match self.pose.mouth {
            Mouth::Smile | Mouth::Tongue => {
                path.move_to(cx - w / 2.0, cy).quad_to(cx + w / 2.0, cy, cx, cy + w * 0.7);
                self.stroke(&path, color, width);
                if self.pose.mouth == Mouth::Tongue {
                    self.fill(&ellipse(cx + w * 0.15, cy + w * 0.3, w * 0.22, w * 0.3), Rgba::BLUSH);
                }
            }
            Mouth::Flat => {
                path.move_to(cx - w / 2.0, cy).line_to(cx + w / 2.0, cy);
                self.stroke(&path, color, width);
            }
            Mouth::Open => self.fill(&ellipse(cx, cy + w * 0.15, w * 0.32, w * 0.4), color),
            Mouth::Frown => {
                path.move_to(cx - w / 2.0, cy + w * 0.3).quad_to(cx + w / 2.0, cy + w * 0.3, cx, cy - w * 0.4);
                self.stroke(&path, color, width);
            }
        }
    }

    fn blush(&mut self, cx: f64, cy: f64, r: f64) {
        if !self.pose.lonely {
            self.fill(&ellipse(cx, cy, r, r * 0.7), Rgba::BLUSH.opacity(0.55));
        }
    }

    /// Two stick legs that swing while walking.
    fn legs(&mut self, left: f64, right: f64, top: f64, color: Rgba, width: f64) {
        let swing = if self.pose.moving { self.pose.phase.sin() * 0.08 } else { 0.0 };
        for (x, dir) in [(left, 1.0), (right, -1.0)] {
            let mut leg = Path::new();
            leg.move_to(x, top).line_to(x + swing * dir, 0.985);
            self.stroke(&leg, color, width);
            self.fill(&ellipse(x + swing * dir + 0.02, 0.985, 0.055, 0.02), color);
        }
    }

    // MARK: Species

    fn cat(&mut self) {
        let (body, detail, pose) = (self.body, self.detail, *self.pose);
        // Tail, swishing.
        let sway = (pose.breath * 1.3).sin() * 0.08 + if pose.moving { pose.phase.sin() * 0.05 } else { 0.0 };
        let mut tail = Path::new();
        tail.move_to(0.16, 0.86).quad_to(-0.06, 0.5 + sway, -0.14, 0.86 + sway);
        self.stroke(&tail, body, 0.11);
        // Loaf.
        self.fill(&rounded_rect(0.08, 0.5, 0.84, 0.5, 0.24), body);
        // Head and ears.
        self.fill(&circle(0.62, 0.42, 0.3), body);
        for (a, b, c) in [((0.4, 0.26), (0.44, 0.02), (0.6, 0.18)), ((0.66, 0.18), (0.8, 0.02), (0.86, 0.26))] {
            self.fill(&triangle(a, b, c), body);
            let inner = triangle(
                (a.0 * 0.4 + b.0 * 0.6, a.1 * 0.4 + b.1 * 0.6),
                (b.0 * 0.85 + c.0 * 0.15, b.1 * 0.7 + c.1 * 0.3),
                (b.0 * 0.4 + c.0 * 0.6, b.1 * 0.4 + c.1 * 0.6),
            );
            self.fill(&inner, Rgba::BLUSH.opacity(0.7));
        }
        // Stripes.
        for dx in [-0.09, 0.0, 0.09] {
            let mut stripe = Path::new();
            stripe.move_to(0.62 + dx, 0.14).line_to(0.62 + dx * 1.3, 0.24);
            self.stroke(&stripe, detail, 0.035);
        }
        self.eye(0.52, 0.42, 0.052, EyeStyle::White, None);
        self.eye(0.72, 0.42, 0.052, EyeStyle::White, None);
        self.fill(&triangle((0.59, 0.5), (0.65, 0.5), (0.62, 0.54)), Rgba::BLUSH);
        self.mouth(0.62, 0.56, 0.1, Rgba::INK, 0.022);
        for (x0, x1, dy) in [(0.3, 0.44, -0.02), (0.3, 0.44, 0.04), (0.8, 0.94, -0.02), (0.8, 0.94, 0.04)] {
            let mut whisker = Path::new();
            whisker.move_to(x0, 0.5 + dy).line_to(x1, 0.5 + dy * 0.5);
            self.stroke(&whisker, detail.opacity(0.8), 0.014);
        }
        self.blush(0.45, 0.52, 0.04);
        self.blush(0.8, 0.52, 0.04);
        // Front paws.
        self.fill(&ellipse(0.55, 0.97, 0.1, 0.045), detail.opacity(0.55));
        self.fill(&ellipse(0.74, 0.97, 0.1, 0.045), detail.opacity(0.55));
    }

    fn duck(&mut self) {
        let (body, detail, pose) = (self.body, self.detail, *self.pose);
        // Feet first, so the body sits on them.
        let swing = if pose.moving { pose.phase.sin() * 0.1 } else { 0.0 };
        for (x, dir) in [(0.4, 1.0), (0.56, -1.0)] {
            let mut leg = Path::new();
            leg.move_to(x, 0.9).line_to(x + swing * dir, 0.985);
            self.stroke(&leg, detail, 0.045);
            self.fill(&ellipse(x + swing * dir + 0.04, 0.985, 0.08, 0.022), detail);
        }
        // Tail, body, wing.
        self.fill(&triangle((0.14, 0.66), (-0.02, 0.5), (0.16, 0.5)), body);
        self.fill(&ellipse(0.45, 0.72, 0.38, 0.25), body);
        self.fill(&ellipse(0.42, 0.74, 0.19, 0.11), detail.opacity(0.28));
        // Head and bill.
        self.fill(&circle(0.72, 0.38, 0.21), body);
        self.fill(&ellipse(0.94, 0.42, 0.14, 0.06), detail);
        let mut bill = Path::new();
        bill.move_to(0.82, 0.42).line_to(1.06, 0.42);
        self.stroke(&bill, detail.opacity(0.5), 0.012);
        self.eye(0.77, 0.33, 0.05, EyeStyle::White, None);
        self.blush(0.86, 0.5, 0.035);
        // A little tuft.
        let mut tuft = Path::new();
        tuft.move_to(0.7, 0.18).quad_to(0.78, 0.1, 0.7, 0.1);
        self.stroke(&tuft, body, 0.05);
    }

    fn axolotl(&mut self) {
        let (body, detail, accent, pose) = (self.body, self.detail, self.accent, *self.pose);
        let wig = (pose.breath * 1.6).sin() * 0.05;
        // Tail and body.
        self.fill(&ellipse(0.06, 0.62, 0.22, 0.11), accent);
        self.fill(&ellipse(0.45, 0.62, 0.42, 0.22), body);
        // Stubby legs.
        for x in [0.28, 0.42, 0.6] {
            self.fill(&ellipse(x, 0.85, 0.05, 0.045), body);
        }
        // Head.
        self.fill(&circle(0.76, 0.54, 0.25), body);
        // Gills: three fronds behind the head.
        for (i, angle) in [-0.9_f64, -0.5, -0.1].into_iter().enumerate() {
            let a = angle + wig * if i % 2 == 0 { 1.0 } else { -1.0 };
            let (sx, sy) = (0.62, 0.4);
            let (ex, ey) = (sx - 0.24 * a.cos() * 0.9, sy + 0.24 * a.sin());
            let mut frond = Path::new();
            frond.move_to(sx, sy).quad_to(ex, ey, sx - 0.12, sy + 0.24 * a.sin() * 0.4);
            self.stroke(&frond, detail, 0.05);
            self.fill(&circle(ex, ey, 0.04), detail);
            self.fill(&circle(ex + 0.02, ey - 0.02, 0.018), accent);
        }
        self.eye(0.7, 0.5, 0.035, EyeStyle::Dot, None);
        self.eye(0.86, 0.5, 0.035, EyeStyle::Dot, None);
        self.mouth(0.79, 0.62, 0.2, Rgba::INK, 0.024);
        self.blush(0.66, 0.62, 0.045);
        self.blush(0.92, 0.62, 0.045);
    }

    fn blob(&mut self) {
        let (body, detail, pose) = (self.body, self.detail, *self.pose);
        let mut points = Vec::with_capacity(12);
        for i in 0..12 {
            let i = i as f64;
            let t = i / 12.0 * PI * 2.0;
            let w = 1.0 + 0.05 * (pose.breath * 1.7 + i * 1.3).sin() + if pose.moving { 0.04 * (pose.phase + i).sin() } else { 0.0 };
            // Flattened at the bottom, onto the floor.
            points.push((0.5 + 0.42 * w * t.cos(), (0.6 + 0.4 * w * t.sin()).min(0.99)));
        }
        let whole = self.opacity;
        self.opacity = whole * 0.94;
        self.fill(&smooth(&points), body);
        self.fill(&ellipse(0.34, 0.34, 0.1, 0.06), Rgba::WHITE.opacity(0.45));
        self.opacity = whole;
        self.eye(0.38, 0.56, 0.05, EyeStyle::Dot, None);
        self.eye(0.62, 0.56, 0.05, EyeStyle::Dot, None);
        self.mouth(0.5, 0.7, 0.12, detail, 0.028);
        self.blush(0.3, 0.68, 0.045);
        self.blush(0.7, 0.68, 0.045);
    }

    fn rock(&mut self) {
        let (body, detail, accent, pose) = (self.body, self.detail, self.accent, *self.pose);
        let outline = smooth(&[(0.12, 0.98), (0.04, 0.62), (0.22, 0.3), (0.52, 0.2), (0.84, 0.34), (0.96, 0.7), (0.86, 0.98)]);
        self.fill(&outline, body);
        for (x, y, r) in [(0.26, 0.5, 0.03), (0.72, 0.8, 0.025), (0.8, 0.5, 0.02), (0.4, 0.86, 0.02)] {
            self.fill(&circle(x, y, r), detail.opacity(0.5));
        }
        self.fill(&ellipse(0.35, 0.34, 0.14, 0.06), accent.opacity(0.5));
        // Googly eyes: big whites with a rim, and pupils that roll.
        for (cx, cy) in [(0.38, 0.52), (0.64, 0.5)] {
            self.fill(&circle(cx, cy, 0.115), Rgba::WHITE);
            self.stroke(&circle(cx, cy, 0.115), Rgba::INK.opacity(0.5), 0.012);
            let (px, py) = (cx + pose.look.x * 0.055, cy + pose.look.y * 0.055 + 0.01);
            if matches!(pose.eyes, Eyes::Blink | Eyes::Closed) {
                let mut line = Path::new();
                line.move_to(cx - 0.1, cy).line_to(cx + 0.1, cy);
                self.stroke(&line, Rgba::INK, 0.03);
            } else {
                self.fill(&circle(px, py, 0.05), Rgba::INK);
                self.fill(&circle(px - 0.015, py - 0.015, 0.014), Rgba::WHITE);
            }
        }
        self.mouth(0.5, 0.74, 0.09, Rgba::INK, 0.022);
    }

    fn toast(&mut self) {
        let (body, detail, accent) = (self.body, self.detail, self.accent);
        self.legs(0.36, 0.64, 0.88, detail, 0.05);
        // Crust, then the soft inside: a slice and its two rounded shoulders.
        self.fill(&rounded_rect(0.14, 0.26, 0.72, 0.64, 0.1), detail);
        self.fill(&circle(0.32, 0.28, 0.18), detail);
        self.fill(&circle(0.68, 0.28, 0.18), detail);
        self.fill(&rounded_rect(0.2, 0.32, 0.6, 0.52, 0.08), body);
        self.fill(&circle(0.34, 0.31, 0.14), body);
        self.fill(&circle(0.66, 0.31, 0.14), body);
        // Butter, melting a little.
        let flat = self.at;
        self.at = flat.translate(0.52, 0.32).rotate(-8.0);
        self.fill(&rounded_rect(-0.11, -0.07, 0.22, 0.14, 0.03), accent);
        self.fill(&ellipse(0.045, 0.09, 0.025, 0.05), accent);
        self.at = flat;
        self.eye(0.38, 0.55, 0.045, EyeStyle::Dot, None);
        self.eye(0.62, 0.55, 0.045, EyeStyle::Dot, None);
        self.mouth(0.5, 0.67, 0.14, detail, 0.028);
        self.blush(0.28, 0.65, 0.045);
        self.blush(0.72, 0.65, 0.045);
    }

    fn shroom(&mut self) {
        let (body, detail, accent) = (self.body, self.detail, self.accent);
        // Feet and stem.
        self.fill(&ellipse(0.4, 0.97, 0.09, 0.03), detail);
        self.fill(&ellipse(0.6, 0.97, 0.09, 0.03), detail);
        self.fill(&rounded_rect(0.33, 0.42, 0.34, 0.56, 0.12), detail);
        // Cap with spots, and the brim under it.
        self.fill(&ellipse(0.5, 0.42, 0.5, 0.3), body);
        self.fill(&ellipse_band(0.5, 0.44, 0.5, 0.1, 0.42, 0.52), body);
        for (x, y, r) in [(0.28, 0.32, 0.055), (0.55, 0.2, 0.05), (0.74, 0.38, 0.045), (0.42, 0.45, 0.03)] {
            self.fill(&circle(x, y, r), accent.opacity(0.9));
        }
        // The one eye.
        self.eye(0.5, 0.66, 0.1, EyeStyle::White, None);
        self.mouth(0.5, 0.86, 0.09, Rgba::INK, 0.022);
        self.blush(0.36, 0.78, 0.035);
        self.blush(0.64, 0.78, 0.035);
    }

    fn snail(&mut self) {
        let (body, detail, pose) = (self.body, self.detail, *self.pose);
        let stretch = if pose.moving { (pose.phase * 0.5).sin() * 0.03 } else { 0.0 };
        // Foot and head.
        self.fill(&ellipse(0.5, 0.9, 0.5 + stretch, 0.1), body);
        self.fill(&circle(0.9, 0.8, 0.14), body);
        // Shell with a spiral.
        self.fill(&circle(0.4, 0.62, 0.34), detail);
        let mut spiral = Path::new();
        const STEPS: usize = 60;
        for i in 0..=STEPS {
            let t = i as f64 / STEPS as f64;
            let angle = t * 2.2 * PI * 2.0;
            let r = 0.02 + t * 0.29;
            let (x, y) = (0.4 + r * angle.cos(), 0.62 + r * angle.sin());
            if i == 0 {
                spiral.move_to(x, y);
            } else {
                spiral.line_to(x, y);
            }
        }
        self.stroke(&spiral, Rgba::INK.opacity(0.28), 0.035);
        self.fill(&ellipse(0.28, 0.42, 0.08, 0.05), Rgba::WHITE.opacity(0.35));
        // Eye stalks.
        for (dx, tip_x, tip_y) in [(0.0, 0.94, 0.42), (0.06, 1.04, 0.5)] {
            let mut stalk = Path::new();
            stalk.move_to(0.9 + dx, 0.7).quad_to(tip_x, tip_y, 0.9 + dx + 0.02, 0.5);
            self.stroke(&stalk, body, 0.04);
            self.eye(tip_x, tip_y - 0.03, 0.048, EyeStyle::White, None);
        }
        self.mouth(0.96, 0.84, 0.06, Rgba::INK, 0.02);
        self.blush(0.86, 0.86, 0.03);
    }

    fn octo(&mut self) {
        let (body, detail, accent, pose) = (self.body, self.detail, self.accent, *self.pose);
        // Tentacles, six of them, each on its own wave.
        for i in 0..6 {
            let i = i as f64;
            let x = 0.18 + i * 0.128;
            let wave = (pose.breath * 1.3 + i * 0.9).sin() * 0.07 + if pose.moving { (pose.phase + i).sin() * 0.06 } else { 0.0 };
            let mut tentacle = Path::new();
            tentacle.move_to(x, 0.6).quad_to(x + wave * 1.4, 0.98, x - wave * 1.2, 0.84);
            self.stroke(&tentacle, body, 0.085);
            self.fill(&circle(x + wave * 1.4, 0.97, 0.03), accent.opacity(0.7));
        }
        // Head with a couple of pale spots.
        self.fill(&ellipse(0.5, 0.42, 0.42, 0.37), body);
        self.fill(&ellipse(0.3, 0.2, 0.07, 0.045), accent.opacity(0.45));
        self.fill(&circle(0.7, 0.16, 0.035), accent.opacity(0.45));
        self.fill(&circle(0.82, 0.3, 0.025), accent.opacity(0.45));
        self.eye(0.37, 0.44, 0.085, EyeStyle::White, None);
        self.eye(0.63, 0.44, 0.085, EyeStyle::White, None);
        self.mouth(0.5, 0.6, 0.1, detail, 0.024);
        self.blush(0.22, 0.56, 0.045);
        self.blush(0.78, 0.56, 0.045);
    }

    fn ghost(&mut self) {
        let (body, detail, pose) = (self.body, self.detail, *self.pose);
        // Body with a wavy hem: over the top in two quarter turns, down the side, back along the hem.
        let (cx, cy, r) = (0.5, 0.42, 0.36);
        let k = r * KAPPA;
        let p = Point::new;
        let mut path = Path(vec![
            Seg::Move(p(cx - r, cy)),
            Seg::Cubic { c1: p(cx - r, cy - k), c2: p(cx - k, cy - r), to: p(cx, cy - r) },
            Seg::Cubic { c1: p(cx + k, cy - r), c2: p(cx + r, cy - k), to: p(cx + r, cy) },
        ]);
        path.line_to(0.86, 0.86);
        const SCALLOPS: usize = 4;
        for i in 0..SCALLOPS {
            let x0 = 0.86 - i as f64 * 0.72 / SCALLOPS as f64;
            let x1 = x0 - 0.72 / SCALLOPS as f64;
            let dip = 0.86 + 0.09 + (pose.breath * 2.0 + i as f64).sin() * 0.03;
            path.quad_to(x1, 0.86, (x0 + x1) / 2.0, dip);
        }
        path.close();
        let whole = self.opacity;
        self.opacity = whole * 0.88;
        self.fill(&path, body);
        self.stroke(&path, detail.opacity(0.12), 0.012);
        // Little arms.
        self.fill(&ellipse(0.1, 0.62, 0.07, 0.05), body);
        self.fill(&ellipse(0.9, 0.62, 0.07, 0.05), body);
        self.opacity = whole;
        self.eye(0.4, 0.44, 0.055, EyeStyle::Dot, None);
        self.eye(0.6, 0.44, 0.055, EyeStyle::Dot, None);
        if pose.mouth == Mouth::Smile {
            self.fill(&ellipse(0.5, 0.6, 0.04, 0.05), detail);
        } else {
            self.mouth(0.5, 0.6, 0.1, detail, 0.028);
        }
        self.blush(0.3, 0.56, 0.045);
        self.blush(0.7, 0.56, 0.045);
    }

    fn frog(&mut self) {
        let (body, detail, pose) = (self.body, self.detail, *self.pose);
        // Folded back legs.
        self.fill(&ellipse(0.16, 0.9, 0.17, 0.09), detail.opacity(0.9));
        self.fill(&ellipse(0.84, 0.9, 0.17, 0.09), detail.opacity(0.9));
        // Body and belly.
        self.fill(&ellipse(0.5, 0.7, 0.42, 0.29), body);
        self.fill(&ellipse(0.5, 0.8, 0.28, 0.15), Rgba::WHITE.opacity(0.35));
        // Eye bumps.
        self.fill(&circle(0.32, 0.4, 0.14), body);
        self.fill(&circle(0.68, 0.4, 0.14), body);
        self.eye(0.32, 0.4, 0.105, EyeStyle::White, None);
        self.eye(0.68, 0.4, 0.105, EyeStyle::White, None);
        // Wide mouth.
        let mut mouth = Path::new();
        mouth.move_to(0.24, 0.62);
        match pose.mouth {
            Mouth::Open => self.fill(&ellipse(0.5, 0.66, 0.12, 0.07), detail),
            Mouth::Frown => {
                mouth.quad_to(0.76, 0.62, 0.5, 0.52);
                self.stroke(&mouth, detail, 0.028);
            }
            _ => {
                mouth.quad_to(0.76, 0.62, 0.5, 0.74);
                self.stroke(&mouth, detail, 0.028);
            }
        }
        self.blush(0.2, 0.62, 0.04);
        self.blush(0.8, 0.62, 0.04);
        // Front feet.
        self.fill(&ellipse(0.38, 0.975, 0.09, 0.03), detail.opacity(0.9));
        self.fill(&ellipse(0.62, 0.975, 0.09, 0.03), detail.opacity(0.9));
    }

    fn bat(&mut self) {
        let (body, detail, accent, pose) = (self.body, self.detail, self.accent, *self.pose);
        let hanging = pose.hanging;
        let flap = if hanging {
            -0.1
        } else if pose.moving {
            pose.phase.sin() * 0.22
        } else {
            pose.breath.sin() * 0.03
        };
        // Wings.
        for dir in [-1.0, 1.0] {
            let mut wing = Path::new();
            wing.move_to(0.5 + dir * 0.16, 0.5);
            if hanging {
                // Folded around the body.
                wing.quad_to(0.5 + dir * 0.3, 0.86, 0.5 + dir * 0.4, 0.5);
                wing.quad_to(0.5 + dir * 0.14, 0.84, 0.5 + dir * 0.22, 0.92);
            } else {
                wing.quad_to(0.5 + dir * 0.66, 0.28 - flap, 0.5 + dir * 0.4, 0.2 - flap);
                wing.quad_to(0.5 + dir * 0.44, 0.66, 0.5 + dir * 0.6, 0.56);
                wing.quad_to(0.5 + dir * 0.2, 0.74, 0.5 + dir * 0.34, 0.62);
            }
            wing.close();
            self.fill(&wing, detail);
        }
        // Body, head, ears.
        self.fill(&ellipse(0.5, 0.62, 0.2, 0.28), body);
        self.fill(&circle(0.5, 0.34, 0.2), body);
        for dir in [-1.0, 1.0] {
            self.fill(&triangle((0.5 + dir * 0.08, 0.2), (0.5 + dir * 0.2, 0.02), (0.5 + dir * 0.2, 0.24)), body);
        }
        self.eye(0.43, 0.33, 0.045, EyeStyle::White, Some(accent));
        self.eye(0.57, 0.33, 0.045, EyeStyle::White, Some(accent));
        self.mouth(0.5, 0.45, 0.08, Rgba::INK, 0.02);
        for x in [0.47, 0.53] {
            self.fill(&triangle((x - 0.012, 0.45), (x + 0.012, 0.45), (x, 0.5)), Rgba::WHITE);
        }
        // Feet: claws that grip the ceiling when hanging.
        for x in [0.44, 0.56] {
            let mut foot = Path::new();
            foot.move_to(x, 0.86).line_to(x, 0.98);
            self.stroke(&foot, detail, 0.035);
        }
    }
}

/// Draws `species` with its feet on the bottom edge of its canvas, centred: the shapes to
/// paint, in order, in the canvas's points. `facing` below zero looks left.
pub fn draw(species: &Species, pose: &Pose, facing: f64, pet_size: f64) -> Vec<Shape> {
    let (width, height) = canvas_size(pet_size);
    let mut at = Affine::IDENTITY.translate((width - pet_size) / 2.0, height - pet_size).scale(pet_size, pet_size);
    // Face right by default; flip about the middle.
    if facing < 0.0 {
        at = at.translate(0.5, 0.0).scale(-1.0, 1.0).translate(-0.5, 0.0);
    }
    if pose.hanging {
        at = at.translate(0.5, 0.5).rotate(180.0).translate(-0.5, -0.5);
    }
    // Tilt about the feet; squash about the feet, keeping volume.
    if pose.tilt != 0.0 {
        at = at.translate(0.5, 1.0).rotate(pose.tilt).translate(-0.5, -1.0);
    }
    if pose.squash != 1.0 {
        at = at.translate(0.5, 1.0).scale(1.0 + (1.0 - pose.squash) * 0.6, pose.squash).translate(-0.5, -1.0);
    }
    let palette = species.palette;
    let mut painter = Painter {
        out: Vec::with_capacity(48),
        at,
        opacity: if pose.lonely { 0.9 } else { 1.0 },
        saturation: if pose.lonely { 0.55 } else { 1.0 },
        pose,
        body: Rgba::hex(palette.body),
        detail: Rgba::hex(palette.detail),
        accent: Rgba::hex(palette.accent),
    };
    match species.id {
        "cat" => painter.cat(),
        "duck" => painter.duck(),
        "axolotl" => painter.axolotl(),
        "rock" => painter.rock(),
        "toast" => painter.toast(),
        "shroom" => painter.shroom(),
        "snail" => painter.snail(),
        "octo" => painter.octo(),
        "ghost" => painter.ghost(),
        "frog" => painter.frog(),
        "bat" => painter.bat(),
        _ => painter.blob(),
    }
    painter.out
}

/// A cookie on the floor, in a box `size` points across: the shapes, in order.
pub fn treat(size: f64) -> Vec<Shape> {
    let at = Affine::IDENTITY.scale(size / 14.0, size / 14.0);
    let pose = Pose::default();
    let mut painter =
        Painter { out: Vec::new(), at, opacity: 1.0, saturation: 1.0, pose: &pose, body: Rgba::INK, detail: Rgba::INK, accent: Rgba::INK };
    painter.fill(&circle(7.0, 7.0, 7.0), Rgba { r: 0.86, g: 0.64, b: 0.36, a: 1.0 });
    painter.stroke(&circle(7.0, 7.0, 6.5), Rgba { r: 0.62, g: 0.42, b: 0.2, a: 1.0 }, 1.0);
    for (x, y) in [(3.0, -3.0), (-3.5, 1.0), (1.0, 3.5), (-1.0, -1.0)] {
        painter.fill(&circle(7.0 + x, 7.0 + y, 1.25), Rgba { r: 0.36, g: 0.2, b: 0.1, a: 1.0 });
    }
    painter.out
}

/// A heart, in a box `size` points across: what a petted pet gives off.
pub fn heart(size: f64) -> Vec<Shape> {
    let at = Affine::IDENTITY.scale(size, size);
    let pose = Pose::default();
    let mut painter =
        Painter { out: Vec::new(), at, opacity: 1.0, saturation: 1.0, pose: &pose, body: Rgba::INK, detail: Rgba::INK, accent: Rgba::INK };
    let p = Point::new;
    let path = Path(vec![
        Seg::Move(p(0.5, 0.92)),
        Seg::Cubic { c1: p(0.1, 0.62), c2: p(0.0, 0.4), to: p(0.0, 0.3) },
        Seg::Cubic { c1: p(0.0, 0.02), c2: p(0.4, 0.0), to: p(0.5, 0.26) },
        Seg::Cubic { c1: p(0.6, 0.0), c2: p(1.0, 0.02), to: p(1.0, 0.3) },
        Seg::Cubic { c1: p(1.0, 0.4), c2: p(0.9, 0.62), to: p(0.5, 0.92) },
        Seg::Close,
    ]);
    painter.fill(&path, Rgba { r: 0.98, g: 0.45, b: 0.55, a: 1.0 });
    painter.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pets;

    fn bounds(shapes: &[Shape]) -> (f64, f64, f64, f64) {
        let points: Vec<Point> = shapes.iter().flat_map(Shape::points).collect();
        let fold = |pick: fn(&Point) -> f64, start: f64, most: bool| {
            points.iter().map(pick).fold(start, |a, b| if most { a.max(b) } else { a.min(b) })
        };
        (
            fold(|p| p.x, f64::INFINITY, false),
            fold(|p| p.y, f64::INFINITY, false),
            fold(|p| p.x, f64::NEG_INFINITY, true),
            fold(|p| p.y, f64::NEG_INFINITY, true),
        )
    }

    #[test]
    fn every_pet_on_the_shelf_has_a_drawing_that_fits_its_canvas() {
        let size = 40.0;
        let (width, height) = canvas_size(size);
        let mut drawings = std::collections::HashSet::new();
        for species in &pets::CATALOG {
            let shapes = draw(species, &Pose::default(), 1.0, size);
            assert!(shapes.len() >= 8, "{} is {} shapes", species.id, shapes.len());
            let (left, top, right, bottom) = bounds(&shapes);
            assert!(left >= -1.0 && right <= width + 1.0, "{}: {left}..{right} of {width}", species.id);
            assert!(top >= -1.0 && bottom <= height + 1.0, "{}: {top}..{bottom} of {height}", species.id);
            // On its feet: something of it reaches the floor, the canvas's bottom edge (the
            // axolotl's stubby legs stop a little short of it, as they were drawn).
            assert!(bottom > height - size * 0.12, "{} floats: {bottom} of {height}", species.id);
            for shape in &shapes {
                assert!(matches!(shape.segs.first(), Some(Seg::Move(_))), "{}: an outline starts somewhere", species.id);
                assert!(shape.color.a > 0.0 && shape.color.a <= 1.0);
                if let Paint::Stroke(width) = shape.paint {
                    assert!(width > 0.0 && width < size * 0.2, "{}: a line {width} wide", species.id);
                }
            }
            // Its own drawing, not the fallback: no two species paint the same thing.
            let key = format!("{:?}", shapes.iter().map(|shape| shape.segs.len()).collect::<Vec<_>>());
            assert!(drawings.insert(key), "{} is drawn as another pet is", species.id);
        }
    }

    #[test]
    fn facing_left_is_the_mirror_image() {
        let species = pets::species("duck").unwrap();
        let (width, _) = canvas_size(40.0);
        let right = draw(species, &Pose::default(), 1.0, 40.0);
        let left = draw(species, &Pose::default(), -1.0, 40.0);
        assert_eq!(right.len(), left.len());
        for (a, b) in right.iter().zip(&left) {
            for (p, q) in a.points().zip(b.points()) {
                assert!((p.x + q.x - width).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9);
            }
        }
        // The bill is on the side it looks to.
        let reach = |shapes: &[Shape]| bounds(shapes);
        assert!(reach(&right).2 > width - 14.0 && reach(&left).0 < 14.0);
    }

    #[test]
    fn a_pose_changes_the_drawing() {
        let cat = pets::species("cat").unwrap();
        let still = draw(cat, &Pose::default(), 1.0, 40.0);
        // Eyes shut: two lines where there were whites, pupils and glints.
        let asleep = draw(cat, &Pose { eyes: Eyes::Closed, ..Pose::default() }, 1.0, 40.0);
        assert_eq!(asleep.len(), still.len() - 4);
        // Lonely: paler, a little see-through, and no blush.
        let lonely = draw(cat, &Pose { lonely: true, ..Pose::default() }, 1.0, 40.0);
        assert_eq!(lonely.len(), still.len() - 2);
        assert!(lonely.iter().all(|shape| shape.color.a <= 0.9 + 1e-6));
        let spread = |c: Rgba| c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b);
        assert!(spread(lonely[1].color) < spread(still[1].color));
        // Squashed flat, it is lower and wider; the feet stay on the floor.
        let flat = draw(cat, &Pose { squash: 0.6, ..Pose::default() }, 1.0, 40.0);
        let (a, b) = (bounds(&still), bounds(&flat));
        assert!(b.1 > a.1 + 4.0 && (b.3 - a.3).abs() < 0.5 && b.2 - b.0 > a.2 - a.0);
        // A bat hanging is upside down: its feet are at the top of the box.
        let bat = pets::species("bat").unwrap();
        let hanging = draw(bat, &Pose { hanging: true, ..Pose::default() }, 1.0, 40.0);
        let feet = hanging.last().unwrap().points().map(|p| p.y).fold(f64::INFINITY, f64::min);
        assert!(feet < canvas_size(40.0).1 - 40.0 + 4.0, "{feet}");
        // Walking moves the legs: the same shapes, somewhere else.
        let toast = pets::species("toast").unwrap();
        let (stood, walking) =
            (draw(toast, &Pose::default(), 1.0, 40.0), draw(toast, &Pose { moving: true, phase: 1.2, ..Pose::default() }, 1.0, 40.0));
        assert_eq!(stood.len(), walking.len());
        assert_ne!(stood[0], walking[0]);
    }

    #[test]
    fn colours_read_from_hex_and_lose_colour_when_asked() {
        assert_eq!(Rgba::hex("#ff8000"), Rgba { r: 1.0, g: 128.0 / 255.0, b: 0.0, a: 1.0 });
        assert_eq!(Rgba::hex("nonsense"), Rgba::INK);
        let grey = Rgba::hex("#ff0000").saturated(0.0);
        assert!((grey.r - grey.g).abs() < 1e-6 && (grey.g - grey.b).abs() < 1e-6);
        assert_eq!(Rgba::hex("#336699").saturated(1.0), Rgba::hex("#336699"));
        assert_eq!(Rgba::WHITE.opacity(0.5).opacity(0.5).a, 0.25);
    }

    #[test]
    fn a_band_of_an_ellipse_is_what_a_clip_would_leave() {
        let band = ellipse_band(0.5, 0.5, 0.4, 0.2, 0.0, 0.5);
        let ys: Vec<f64> = band.0.iter().filter_map(|seg| if let Seg::Move(p) | Seg::Line(p) = seg { Some(p.y) } else { None }).collect();
        assert!(ys.iter().all(|y| (0.3 - 1e-9..=0.5 + 1e-9).contains(y)), "the top half only");
        // Widest at the ellipse's middle, a point at its top.
        let xs: Vec<f64> = band.0.iter().filter_map(|seg| if let Seg::Move(p) | Seg::Line(p) = seg { Some(p.x) } else { None }).collect();
        assert!((xs.iter().cloned().fold(f64::INFINITY, f64::min) - 0.1).abs() < 1e-9);
        assert!((xs[0] - 0.5).abs() < 1e-9);
        assert!(ellipse_band(0.5, 0.5, 0.4, 0.2, 0.8, 0.9).0.is_empty(), "a band that misses it is nothing");
    }

    #[test]
    fn the_small_things_are_drawn_too() {
        assert_eq!(treat(14.0).len(), 6);
        let heart = heart(9.0);
        let (left, top, right, bottom) = bounds(&heart);
        assert!(left >= 0.0 && top >= 0.0 && right <= 9.0 && bottom <= 9.0);
    }
}
