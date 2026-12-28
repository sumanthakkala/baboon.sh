//! What moves in the window, and the one clock that moves it.
//!
//! GPUI draws the window whole, so a moving thing costs a frame of the window:
//! measured at about half a millisecond on the Pods page and in a busy pod
//! (`a_frame_of_the_window_costs_probe`, release build). The clock is therefore one clock for
//! everything, at 30 frames a second, and it runs only while there is something to move *and*
//! the window is the one in use *and* Reduce Motion is off. Everything else draws its still pose.
//!
//! What moves:
//! - the attention mark breathes (`mark`) and a marked tab or row's outline breathes with it;
//! - a tab's drawn glyph plays a 1.6 s flourish when its tab is chosen (`glyphs`), and the
//!   Docked Apps pin plays again when the lock changes;
//! - the Pulse Deck's trace pulses while its page is the one on screen, and the Git Ops orb
//!   turns while a review's agent is at work;
//! - a theme arrives as a wash from the brush (`Splash`), the theme changing under it.
//!
//! The clock runs only where `runs` is set (main.rs); under test nothing ticks and a picture
//! is drawn at `frozen`, so the same frame is the same picture every time.

use crate::shell::Shell;
use crate::theme::{pt, Palette};
use baboon_core::window::MainView;
use gpui::{div, prelude::*, Context, Div, Hsla, Pixels, Point, Window};
use std::time::{Duration, Instant};

/// Frames a second while something moves.
pub const FPS: f64 = 30.0;
/// The pace of what loops for as long as it lasts — a breath, a spinner, a trace — which may
/// be hours: half the frames, since each one redraws the window.
pub const LOOP_FPS: f64 = 15.0;
/// Frames a second while only a clock on screen counts seconds.
pub const CLOCK_FPS: f64 = 1.0;
/// How long a tab's glyph plays after its tab is chosen.
pub const FLOURISH: f64 = 1.6;
/// The attention mark's breath, one way.
pub const MARK_BREATH: f64 = 1.15;
/// A marked outline's breath, one way: slower, a mark to notice, not an alarm.
pub const HALO_BREATH: f64 = 1.9;

/// A theme on its way in: where the brush was, which theme, and when it set off.
#[derive(Clone, Debug, PartialEq)]
pub struct Splash {
    pub origin: Point<Pixels>,
    pub theme: String,
    pub started: f64,
    /// Whether the app has become the theme yet (a little past halfway).
    pub swapped: bool,
}

impl Splash {
    /// The wash's travel, then its clearing.
    pub const TRAVEL: f64 = 0.52;
    pub const SWAP_AT: f64 = 0.3;
    pub const CLEARING: f64 = 0.34;

    /// How far the wash has spread (0…1) and how much colour is on the glass (0…1), `at`
    /// seconds after it set off; None once it has cleared.
    pub fn state(&self, at: f64) -> Option<(f64, f64)> {
        let t = (at - self.started).max(0.0);
        if t > Self::SWAP_AT + Self::CLEARING + 0.05 {
            return None;
        }
        let travel = (t / Self::TRAVEL).min(1.0);
        // A wash slows as it arrives: ease out.
        let spread = 1.0 - (1.0 - travel).powi(3);
        let rise = (t / (Self::TRAVEL * 0.45)).min(1.0);
        let wash = if t < Self::SWAP_AT {
            1.0 - (1.0 - rise).powi(2)
        } else {
            let clearing = ((t - Self::SWAP_AT) / Self::CLEARING).min(1.0);
            (1.0 - ease_in_out(clearing)) * (1.0 - (1.0 - rise).powi(2))
        };
        Some((spread, wash))
    }
}

/// A segmented control's selection: one capsule that travels to the chosen segment rather than
/// a background appearing on one as it leaves another (which cross-fades however it is timed).
/// The segments' frames are read as they are laid out, each frame; the capsule is drawn from
/// where it was towards where it goes.
#[derive(Debug, Default)]
pub struct Slide {
    children: Vec<gpui::Bounds<Pixels>>,
    to: Option<usize>,
    from: Option<gpui::Bounds<Pixels>>,
    drawn: Option<gpui::Bounds<Pixels>>,
    started: f64,
    /// The selection the last frame built asked for, before its paint has moved towards it.
    asked: Option<usize>,
}

impl Slide {
    /// Seconds a move takes.
    pub const TIME: f64 = 0.38;

    fn in_flight(&self, now: f64) -> bool {
        self.asked != self.to || (self.from.is_some() && now - self.started < Self::TIME)
    }

    /// Where the capsule is drawn at `now` (moving when it may), the selection being `selected`.
    fn place(&mut self, selected: Option<usize>, now: f64, moving: bool) -> Option<gpui::Bounds<Pixels>> {
        // Child 0 is the capsule's own canvas; the segments follow it.
        let target = selected.and_then(|index| self.children.get(index + 1)).copied();
        if selected != self.to {
            self.from = if moving { self.drawn } else { None };
            self.to = selected;
            self.started = now;
        }
        let target = target?;
        let drawn = match self.from {
            Some(from) if moving => {
                let t = ((now - self.started) / Self::TIME).clamp(0.0, 1.0) as f32;
                // A little past and back: a liquid settle.
                let (c1, c3) = (1.2_f32, 2.2_f32);
                let eased = 1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2);
                let lerp = |a: Pixels, b: Pixels| a + (b - a) * eased;
                gpui::Bounds::new(
                    gpui::point(lerp(from.origin.x, target.origin.x), lerp(from.origin.y, target.origin.y)),
                    gpui::size(lerp(from.size.width, target.size.width), lerp(from.size.height, target.size.height)),
                )
            }
            _ => target,
        };
        self.drawn = Some(drawn);
        Some(drawn)
    }
}

pub struct Motion {
    /// The clock ticks (main.rs only).
    pub runs: bool,
    /// Under test: the time every frame is drawn at.
    pub frozen: Option<f64>,
    /// Reduce Motion, read by the running clock every two seconds.
    pub reduce: bool,
    /// The window is the one in use, as the last frame saw it.
    pub active: bool,
    origin: Instant,
    ticking: bool,
    /// The page whose glyph last played, the lock it played for, and when.
    played: Option<(MainView, bool)>,
    flourish_started: Option<f64>,
    pub splash: Option<Splash>,
    /// When the brush was last pressed: it dips and springs back.
    pub dipped: Option<f64>,
    slides: std::cell::RefCell<std::collections::HashMap<&'static str, std::rc::Rc<std::cell::RefCell<Slide>>>>,
    /// The Keep Awake cup's fill: whether it is full, where it set off from and when.
    cup: std::cell::Cell<Option<(bool, f64, f64)>>,
}

impl Default for Motion {
    fn default() -> Self {
        Motion {
            runs: false,
            frozen: None,
            reduce: false,
            active: true,
            origin: Instant::now(),
            ticking: false,
            played: None,
            flourish_started: None,
            splash: None,
            dipped: None,
            slides: Default::default(),
            cup: Default::default(),
        }
    }
}

fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(2)
}

fn ease_in_out(t: f64) -> f64 {
    0.5 - 0.5 * (t.clamp(0.0, 1.0) * std::f64::consts::PI).cos()
}

impl Motion {
    /// A clock stopped at `seconds`, as a test draws with.
    pub fn frozen_at(seconds: f64) -> Motion {
        Motion { frozen: Some(seconds), ..Motion::default() }
    }

    /// Seconds on the clock.
    pub fn now(&self) -> f64 {
        self.frozen.unwrap_or_else(|| self.origin.elapsed().as_secs_f64())
    }

    /// Whether things may move at all right now. Under test a frozen clock counts as moving
    /// (an offscreen window is never the active one), so a picture can show a pose mid-flight.
    pub fn moving(&self) -> bool {
        !self.reduce && (self.frozen.is_some() || (self.runs && self.active))
    }

    fn slide(&self, key: &'static str) -> std::rc::Rc<std::cell::RefCell<Slide>> {
        self.slides.borrow_mut().entry(key).or_default().clone()
    }

    /// Where a segmented control's capsule was last drawn.
    pub fn slide_drawn(&self, key: &'static str) -> Option<gpui::Bounds<Pixels>> {
        self.slides.borrow().get(key).and_then(|slide| slide.borrow().drawn)
    }

    /// Whether a segmented control's capsule is on its way somewhere.
    pub fn sliding(&self) -> bool {
        let now = self.now();
        self.slides.borrow().values().any(|slide| slide.borrow().in_flight(now))
    }

    /// Seconds the Keep Awake cup takes to fill or empty.
    pub const CUP_TIME: f64 = 0.25;

    /// How full the Keep Awake cup is drawn (0…1) when it is to be `full`: rising from its foot
    /// over a quarter of a second, eased out, after it is switched; at once where nothing moves
    /// and the first time it is drawn.
    pub fn cup_fill(&self, full: bool) -> f64 {
        let target = if full { 1.0 } else { 0.0 };
        let now = self.now();
        let (from, started) = match self.cup.get() {
            None => {
                self.cup.set(Some((full, target, now - Self::CUP_TIME)));
                return target;
            }
            Some((was, from, started)) if was == full => (from, started),
            Some((was, from, started)) => {
                // Switched: set off from wherever the fill is now.
                let t = ((now - started) / Self::CUP_TIME).clamp(0.0, 1.0);
                let at = if was { from + (1.0 - from) * ease_out(t) } else { from * (1.0 - ease_out(t)) };
                self.cup.set(Some((full, at, now)));
                (at, now)
            }
        };
        if !self.moving() {
            return target;
        }
        let t = ((now - started) / Self::CUP_TIME).clamp(0.0, 1.0);
        from + (target - from) * ease_out(t)
    }

    /// Whether the cup is filling or emptying.
    pub fn cup_moving(&self) -> bool {
        self.moving() && self.cup.get().is_some_and(|(_, _, started)| self.now() - started < Self::CUP_TIME)
    }

    /// A breath of `half` seconds each way: 1 at full, 0 at the trough, eased; 1 when still.
    pub fn breath(&self, half: f64) -> f32 {
        if !self.moving() {
            return 1.0;
        }
        let cycle = (self.now() / half) % 2.0;
        let t = if cycle < 1.0 { cycle } else { 2.0 - cycle };
        (1.0 - ease_in_out(t)) as f32
    }

    /// A loop's phase, 0…1, for something that cycles every `period` seconds while it plays.
    pub fn phase(&self, period: f64) -> f64 {
        if !self.moving() {
            return 0.0;
        }
        (self.now() / period).fract()
    }

    /// How far the chosen tab's flourish has run (0…1), or None when it is not playing.
    /// How far the brush leans, 0 to 1 and a little past on the way back: a dip of a fifth of a
    /// second, then a spring. None once it has settled, or where nothing moves.
    pub fn dip(&self) -> Option<f32> {
        const DOWN: f64 = 0.2;
        const SETTLE: f64 = 0.65;
        let t = self.now() - self.dipped?;
        if !self.moving() || !(0.0..SETTLE).contains(&t) {
            return None;
        }
        Some(if t < DOWN {
            (t / DOWN * std::f64::consts::FRAC_PI_2).sin() as f32
        } else {
            let after = t - DOWN;
            ((-after * 9.0).exp() * (after * 16.0).cos()) as f32
        })
    }

    pub fn flourish(&self) -> Option<f64> {
        if !self.moving() {
            return None;
        }
        let progress = (self.now() - self.flourish_started?) / FLOURISH;
        (0.0..1.0).contains(&progress).then_some(progress)
    }

    /// Notes the page on screen: a new one (or a lock changed under Docked Apps) plays its
    /// glyph's flourish from now.
    pub fn note_page(&mut self, page: Option<(MainView, bool)>) {
        if page == self.played {
            return;
        }
        let first = self.played.is_none();
        self.played = page;
        // The first page the window opens on is not a choice; it does not play.
        if !first && page.is_some() {
            self.flourish_started = Some(self.now());
        }
    }
}

impl Shell {
    /// Looked at as every frame is built: what is on screen, whether anything moves, and the
    /// clock started when it should run and is not running.
    pub(crate) fn motion_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.motion.active = window.is_window_active();
        let page = (self.selection.workbench.is_none() && !self.settings_cover())
            .then_some((self.selection.main_view, self.docked.settings.locked));
        self.motion.note_page(page);
        self.motion_splash_step();
        if !self.motion.runs || self.motion.ticking || !self.motion_wanted() {
            return;
        }
        self.motion.ticking = true;
        cx.spawn_in(window, async move |this, cx| {
            let mut frames = 0u32;
            let mut fps = FPS;
            loop {
                cx.background_executor().timer(Duration::from_secs_f64(1.0 / fps)).await;
                let going = this.update_in(cx, |shell, window, cx| {
                    shell.motion.active = window.is_window_active();
                    // Reduce Motion is the user's to change at any time: looked at every few
                    // seconds, and only by the running clock.
                    if frames.is_multiple_of(60) {
                        shell.motion.reduce = baboon_core::system::reduce_motion();
                    }
                    frames = frames.wrapping_add(1);
                    shell.motion_splash_step();
                    let pace = shell.motion_fps();
                    let wanted = pace.is_some();
                    fps = pace.unwrap_or(FPS);
                    if !wanted {
                        shell.motion.ticking = false;
                    }
                    // The last frame draws the still pose.
                    cx.notify();
                    wanted
                });
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether anything on screen moves now.
    pub fn motion_wanted(&self) -> bool {
        self.motion_fps().is_some()
    }

    /// The frames a second what moves now needs: something in flight wants every frame,
    /// something that only loops half of them; none, nothing moves.
    pub fn motion_fps(&self) -> Option<f64> {
        let motion = &self.motion;
        // A theme on its way finishes arriving whatever else is true: it has a swap to make.
        if motion.splash.is_some() {
            return Some(FPS);
        }
        // A deploy's clock on the Git Ops page counts seconds: one frame a second, whatever
        // Reduce Motion says, since it is a reading and not an animation.
        let clock = (self.selection.workbench.is_none()
            && !self.settings_cover()
            && !self.menu_bar.alone
            && self.selection.main_view == MainView::GitOps
            && self.gitops.ticking())
        .then_some(CLOCK_FPS);
        if !motion.moving() {
            return clock;
        }
        if motion.flourish().is_some() || motion.sliding() || motion.dip().is_some() || motion.cup_moving() {
            return Some(FPS);
        }
        let on_page = |view: MainView| {
            self.selection.workbench.is_none() && !self.settings_cover() && self.selection.main_view == view && !self.menu_bar.alone
        };
        let looping = !self.snapshot.attention.is_empty()
            || on_page(MainView::PulseDeck)
            // The pets on the adoption shelf breathe while Settings shows them.
            || (self.settings.open && self.settings.tab == Some(baboon_core::settings_catalog::Tab::Pets))
            || (self.snapshot.reviews_at_work > 0 && self.selection.available.contains(&MainView::GitOps))
            || self.agent_working_in_view()
            // A file on its way into the stash's draft turns its mark.
            || (self.grotto.importing > 0 && on_page(MainView::Grotto));
        looping.then_some(LOOP_FPS).or(clock)
    }

    /// An agent at work in any open tab: its dot breathes on the strip, and its mark spins in
    /// the rows and heads of the tab showing.
    fn agent_working_in_view(&self) -> bool {
        !self.menu_bar.alone
            && self.selection.open.iter().chain(self.selection.workbench.as_ref()).any(|target| {
                crate::workbench::worktrees(&self.snapshot, target)
                    .iter()
                    .any(|worktree| self.snapshot.live.get(&worktree.path).is_some_and(|live| live.working_agents > 0))
            })
    }

    /// A theme asked for from the brush, the menu or its key: arriving as a wash where the
    /// window can show one, at once where it cannot (under test, Reduce Motion, in the back).
    pub(crate) fn theme_with_splash(&mut self, id: String, origin: Point<Pixels>) {
        if baboon_core::themes::find(&id).is_none() || id == self.snapshot.theme_id {
            return;
        }
        if !self.motion.runs || self.motion.reduce || !self.motion.active {
            self.set_theme_now(id);
            return;
        }
        let started = self.motion.now();
        self.motion.splash = Some(Splash { origin, theme: id, started, swapped: false });
    }

    /// The wash's clock: the theme changes while the colour is over the app, and the wash goes
    /// once it has cleared.
    pub(crate) fn motion_splash_step(&mut self) {
        let Some(splash) = self.motion.splash.clone() else { return };
        let at = self.motion.now();
        if !splash.swapped && at - splash.started >= Splash::SWAP_AT {
            self.set_theme_now(splash.theme.clone());
            if let Some(splash) = self.motion.splash.as_mut() {
                splash.swapped = true;
            }
        }
        if splash.state(at).is_none() {
            if !splash.swapped {
                self.set_theme_now(splash.theme);
            }
            self.motion.splash = None;
        }
    }
}

/// A row of segments whose selection is one travelling capsule. `segments` are in order, drawing
/// no selected ground of their own; `selected` is the chosen one, if any. A segment is the whole
/// of its target; the capsule stands `inset` inside it.
pub fn sliding_well(
    shell: &Shell,
    key: &'static str,
    well: Div,
    inset: gpui::Size<gpui::Rems>,
    selected: Option<usize>,
    segments: Vec<gpui::AnyElement>,
) -> Div {
    let slide = shell.motion.slide(key);
    slide.borrow_mut().asked = selected;
    let (now, moving) = (shell.motion.now(), shell.motion.moving());
    let palette = &shell.palette;
    let (fill, edge) = crate::controls::bar_selection(palette);
    let painter = slide.clone();
    well.relative()
        .child(
            gpui::canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let Some(at) = painter.borrow_mut().place(selected, now, moving) else { return };
                    let radius = at.size.height / 2.0;
                    window.paint_quad(gpui::fill(at, fill).corner_radii(radius).border_widths(gpui::px(1.0)).border_color(edge));
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .children(segments)
        .on_children_prepainted(move |mut bounds, window, _| {
            let inset = inset.map(|side| side.to_pixels(window.rem_size()));
            for target in &mut bounds {
                target.origin += gpui::point(inset.width, inset.height);
                target.size = target.size - gpui::size(inset.width * 2.0, inset.height * 2.0);
            }
            slide.borrow_mut().children = bounds;
        })
}

/// The wash of a theme arriving, over the whole window; it takes no clicks.
pub fn splash_overlay(shell: &Shell) -> Option<gpui::AnyElement> {
    let splash = shell.motion.splash.as_ref()?;
    let (spread, wash) = splash.state(shell.motion.now())?;
    let theme = baboon_core::themes::named(&splash.theme);
    let accent = Palette::of(theme, shell.system_dark).accent;
    let origin = splash.origin;
    Some(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let corners = [
                    bounds.origin,
                    gpui::point(bounds.right(), bounds.top()),
                    gpui::point(bounds.left(), bounds.bottom()),
                    gpui::point(bounds.right(), bounds.bottom()),
                ];
                let reach = corners
                    .iter()
                    .map(|corner| {
                        let (dx, dy) = (f32::from(corner.x - origin.x), f32::from(corner.y - origin.y));
                        (dx * dx + dy * dy).sqrt()
                    })
                    .fold(0.0_f32, f32::max);
                // Area grows as the square of the radius: squaring the spread spends the first
                // half of the time on the first quarter of the reach, as a wash travels.
                let radius = (reach * (spread * spread) as f32).max(1.0);
                let disc = gpui::Bounds::new(
                    origin - gpui::point(gpui::px(radius), gpui::px(radius)),
                    gpui::size(gpui::px(radius * 2.0), gpui::px(radius * 2.0)),
                );
                let alpha = wash as f32;
                // Thin, heaviest at the leading edge: colour passing over the surface.
                window.paint_quad(gpui::fill(disc, accent.opacity(0.12 * alpha)).corner_radii(gpui::px(radius)));
                let inner = radius * 0.72;
                let core = gpui::Bounds::new(
                    origin - gpui::point(gpui::px(inner), gpui::px(inner)),
                    gpui::size(gpui::px(inner * 2.0), gpui::px(inner * 2.0)),
                );
                window.paint_quad(gpui::fill(core, accent.opacity(0.04 * alpha)).corner_radii(gpui::px(inner)));
                // The wet edge, a hair ahead of it.
                window
                    .paint_quad(gpui::outline(disc, accent.opacity(0.5 * alpha), gpui::BorderStyle::Solid).corner_radii(gpui::px(radius)));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element(),
    )
}

/// The one mark that says "an agent here wants you": a disc in the accent, breathing down to
/// half its size and a fifth of its strength and back. Still, it is a plain dot.
pub fn mark(shell: &Shell) -> Div {
    mark_in(&shell.palette, &shell.motion, 7.0)
}

pub fn mark_in(palette: &Palette, motion: &Motion, size: f32) -> Div {
    let breath = motion.breath(MARK_BREATH);
    let scale = 0.5 + 0.5 * breath;
    let opacity = 0.2 + 0.8 * breath;
    div()
        .flex_none()
        .size(pt(size))
        .flex()
        .items_center()
        .justify_center()
        .child(div().size(pt(size * scale)).rounded_full().bg(palette.accent).opacity(opacity))
}

/// How an agent stands, as a dot: green and breathing while it works, orange and still while it
/// waits for the user.
pub fn agent_dot(shell: &Shell, working: bool, size: f32) -> Div {
    let palette = &shell.palette;
    let strength = if working && shell.motion.moving() { 0.35 + 0.65 * shell.motion.breath(0.9) } else { 1.0 };
    div().flex_none().size(pt(size)).rounded_full().bg(if working { palette.green() } else { palette.orange() }).opacity(strength)
}

/// A marked tab or row's light: the wash under it and the outline's strength, breathing.
pub fn halo(palette: &Palette, motion: &Motion) -> (Hsla, Hsla) {
    // Still, the outline sits between the breath's two ends rather than at its brightest.
    let strength = if motion.moving() { 0.45 + 0.55 * motion.breath(HALO_BREATH) } else { 0.8 };
    (palette.accent.opacity(0.09), palette.accent.opacity(strength))
}

/// A marked row's light: a wash under it and a breathing outline round it, laid over the row
/// so nothing in it moves and the row keeps every click.
pub fn row_halo<E: Styled + ParentElement>(element: E, shell: &Shell, radius: f32) -> E {
    let (wash, outline) = halo(&shell.palette, &shell.motion);
    element
        .relative()
        .bg(wash)
        .child(div().absolute().top_0().left_0().size_full().rounded(pt(radius)).border(gpui::px(1.5)).border_color(outline))
}

/// A marked tab's light: its own shoulders lit, open along its foot where it joins the page.
/// `shoulder` is the well left above the tab.
pub fn tab_halo<E: Styled + ParentElement>(element: E, shell: &Shell, shoulder: f32, radius: f32) -> E {
    let (wash, outline) = halo(&shell.palette, &shell.motion);
    element.child(
        div()
            .absolute()
            .top(pt(shoulder))
            .left_0()
            .right_0()
            .bottom_0()
            .bg(wash)
            .rounded_t(pt(radius))
            .border_t(gpui::px(1.5))
            .border_l(gpui::px(1.5))
            .border_r(gpui::px(1.5))
            .border_color(outline),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_still_clock_draws_still_poses_and_a_frozen_one_draws_the_frame_asked_for() {
        let mut motion = Motion::default();
        assert_eq!(motion.breath(1.0), 1.0);
        assert_eq!(motion.phase(2.0), 0.0);
        motion.frozen = Some(1.0);
        assert!(motion.breath(1.0) < 0.01, "a breath is at its trough after one half");
        assert!((motion.breath(1.0 / 2.0 * 4.0) - 0.5).abs() < 0.01);
        motion.frozen = Some(3.0);
        assert!((motion.phase(2.0) - 0.5).abs() < 1e-9);
        // Reduce Motion and a window in the back stand everything still.
        motion.reduce = true;
        assert_eq!(motion.breath(1.0), 1.0);
        motion.reduce = false;
        motion.frozen = None;
        motion.runs = true;
        motion.active = false;
        assert_eq!(motion.phase(2.0), 0.0);
    }

    #[test]
    fn a_tab_chosen_plays_its_flourish_once_and_the_first_page_does_not() {
        let mut motion = Motion { frozen: Some(10.0), ..Motion::default() };
        motion.note_page(Some((MainView::Pods, true)));
        assert_eq!(motion.flourish(), None, "the page the window opens on is not a choice");
        motion.note_page(Some((MainView::Repos, true)));
        assert_eq!(motion.flourish(), Some(0.0));
        motion.frozen = Some(10.8);
        assert!((motion.flourish().unwrap() - 0.5).abs() < 1e-9);
        motion.frozen = Some(11.7);
        assert_eq!(motion.flourish(), None, "it holds once played");
        // The same page again is no news; the lock changing under Docked Apps is.
        motion.note_page(Some((MainView::Repos, true)));
        assert_eq!(motion.flourish(), None);
        motion.note_page(Some((MainView::DockedApps, true)));
        motion.frozen = Some(14.0);
        motion.note_page(Some((MainView::DockedApps, false)));
        assert_eq!(motion.flourish(), Some(0.0));
    }

    #[test]
    fn a_theme_arrives_under_its_wash_and_the_wash_clears() {
        let splash = Splash { origin: gpui::point(gpui::px(0.0), gpui::px(0.0)), theme: "ember".into(), started: 5.0, swapped: false };
        let (spread, wash) = splash.state(5.0).unwrap();
        assert_eq!((spread, wash), (0.0, 0.0));
        let (spread, wash) = splash.state(5.0 + Splash::SWAP_AT).unwrap();
        assert!(spread > 0.8 && wash > 0.99, "{spread} {wash}");
        let (_, wash) = splash.state(5.0 + Splash::SWAP_AT + Splash::CLEARING).unwrap();
        assert!(wash < 0.01);
        assert_eq!(splash.state(5.0 + 1.0), None);
    }
}

#[cfg(test)]
mod cup_tests {
    use super::Motion;

    #[test]
    fn the_cup_fills_from_its_foot_in_a_quarter_second_and_at_once_when_nothing_moves() {
        let mut motion = Motion::frozen_at(0.0);
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // The first sight is drawn as it stands.
        assert_eq!(motion.cup_fill(false), 0.0);
        motion.frozen = Some(1.0);
        assert!(!motion.cup_moving());
        // Switched on: it rises, eased out, and is full a quarter second later.
        assert_eq!(motion.cup_fill(true), 0.0);
        assert!(motion.cup_moving());
        motion.frozen = Some(1.125);
        assert!(close(motion.cup_fill(true), 0.75), "{}", motion.cup_fill(true));
        motion.frozen = Some(1.3);
        assert_eq!(motion.cup_fill(true), 1.0);
        assert!(!motion.cup_moving());
        // Switched off halfway through filling again: it empties from where it was.
        motion.frozen = Some(2.0);
        assert_eq!(motion.cup_fill(false), 1.0);
        motion.frozen = Some(2.125);
        assert!(close(motion.cup_fill(false), 0.25));
        assert!(close(motion.cup_fill(true), 0.25), "turned back at a quarter full");
        motion.frozen = Some(2.25);
        assert!(close(motion.cup_fill(true), 0.25 + 0.75 * 0.75));
        // Reduce Motion: the cup is simply full or empty.
        motion.reduce = true;
        assert_eq!(motion.cup_fill(false), 0.0);
        assert_eq!(motion.cup_fill(true), 1.0);
    }
}
