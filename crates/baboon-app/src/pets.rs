//! Pets in the window: the stage they live on, the paw in the corner, and their room.
//!
//! The window has two layers of one stage, sharing one coordinate space: backstage sits behind
//! the content and the front over it. A click lands on a pet only where the pet's body is;
//! everywhere else the stage takes nothing, so everything around the pets stays clickable.
//! The engine (`baboon_core::pets::engine`) decides what each pet does; the drawings are the
//! core's too (`pets::art`), and this file places and paints them.
//!
//! The clock that moves them runs only where it is asked for (`PetsView::runs`, set by the app
//! itself): thirty steps a second while pets are on, someone is adopted and the window is the
//! one in use. Under test nothing ticks unless the test steps the engine.

use crate::controls::{icon_button, pill_button};
use crate::icons::icon;
use crate::shell::{Act, Shell};
use crate::theme::{pt, Palette};
use crate::tip::Tipped;
use baboon_core::pets::art::{self, Paint, Seg, Shape};
use baboon_core::pets::engine::{Actor, Layer, ParticleKind, Pets, Point, SoundCue};
use baboon_core::pets::voice::{Gate, Playing};
use baboon_core::pets::{Motion, Settings, Size, Species, CATALOG};
use gpui::{
    canvas, deferred, div, point, prelude::*, px, AnyElement, Context, Div, FontWeight, Hsla, PathBuilder, PathStyle, Pixels, SharedString,
    StrokeOptions, Window,
};
use std::cell::Cell;
use std::rc::Rc;

/// What a click, a key or a menu can ask about the pets.
#[derive(Debug, Clone, PartialEq)]
pub enum PetAct {
    ToggleRoom,
    CloseRoom,
    SetEnabled(bool),
    SetSounds(bool),
    Adopt(String, bool),
    Backstage(String, bool),
    /// ⇧⌘P: everyone out when anyone is backstage, else everyone backstage.
    ToggleStage,
    /// ⇧⌘M.
    ToggleSounds,
    CallOver,
    Treat,
    Nap(String),
    Wake(String),
    SetSize(Size),
    SetReact(bool),
    SetShowDock(bool),
    SetVolume(f64),
    /// Hear one pet.
    Preview(&'static str),
}

/// The paw's glyph, and the circle it sits in: the same proportion the icon buttons keep.
const PAW_GLYPH: f32 = 15.0;
const PAW: f32 = 32.0;
/// The dock's full footprint, open, with the room it keeps from the window's corner: nobody
/// wanders into it whether or not it is open.
const DOCK_FOOTPRINT: (f64, f64) = (158.0, 44.0);
const DOCK_RIGHT: f32 = 14.0;
const DOCK_BOTTOM: f32 = 12.0;

pub struct PetsView {
    pub engine: Pets,
    /// The settings the engine was last told.
    pub settings: Settings,
    /// The room is open.
    pub room: bool,
    dock_hover: bool,
    /// The clock may run: the app's own window, or a test that asks.
    pub runs: bool,
    /// What may be heard, and when.
    pub gate: Gate,
    /// Cues held back until their moment, with when that is on the pets' clock.
    held: Vec<(f64, SoundCue)>,
    /// What would have been played, counted: a test hears nothing and reads this.
    pub played: usize,
    ticking: bool,
    /// Where the pointer is on the stage, in points, as the last frame saw it; none while the
    /// window is not the one in use.
    pointer: Rc<Cell<Option<(f32, f32)>>>,
}

impl Default for PetsView {
    fn default() -> PetsView {
        PetsView::new(&Settings::default(), 7)
    }
}

impl PetsView {
    pub fn new(settings: &Settings, seed: u64) -> PetsView {
        let mut engine = Pets::new(seed);
        engine.set_dock_footprint(DOCK_FOOTPRINT.0, DOCK_FOOTPRINT.1);
        engine.configure(settings);
        let mut gate = Gate::new(seed ^ 0x9E37_79B9);
        gate.configure(settings);
        PetsView {
            engine,
            settings: settings.clone(),
            room: false,
            dock_hover: false,
            runs: false,
            gate,
            held: Vec::new(),
            played: 0,
            ticking: false,
            pointer: Rc::default(),
        }
    }
}

impl Shell {
    /// The settings changed (here, or in the engine's file): the cast follows them.
    pub(crate) fn sync_pets(&mut self, cx: &mut Context<Self>) {
        if self.pets.settings != self.snapshot.pets {
            self.pets.settings = self.snapshot.pets.clone();
            self.pets.engine.configure(&self.pets.settings);
            if self.pets.gate.configure(&self.pets.settings) {
                self.pets.held.clear();
            }
        }
        self.keep_pets_moving(cx);
        self.sync_menus(cx);
    }

    /// The menu bar says what its items would do now, and lists the pages that are switched
    /// on. Written only when something it shows has changed.
    pub(crate) fn sync_menus(&mut self, cx: &mut Context<Self>) {
        use baboon_core::window::MainView;
        let has = |view: MainView| self.snapshot.available.contains(&view);
        let menu = crate::app_menu::MenuState {
            any_backstage: self.pets.settings.any_backstage(),
            sounds: self.pets.settings.sounds,
            pulse_deck: has(MainView::PulseDeck),
            grotto: has(MainView::Grotto),
            docked: has(MainView::DockedApps),
            awake: self.pulse.awake.is_active,
        };
        if menu != self.menu_state {
            self.menu_state = menu;
            if self.sets_menus {
                cx.set_menus(crate::app_menu::menus_with(menu));
            }
        }
    }

    /// Changes the pets' settings: the window agrees at once, and the engine writes them down.
    fn change_pets(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        let mut next = self.snapshot.pets.clone();
        change(&mut next);
        next.volume = next.volume.clamp(0.0, 1.0);
        if next == self.snapshot.pets {
            return;
        }
        self.edit(|snapshot| snapshot.pets = next.clone());
        self.ask(move |api| {
            api.engine.update_pet_settings(|settings| *settings = next);
        });
        self.sync_pets(cx);
    }

    pub(crate) fn pets_act(&mut self, act: PetAct, cx: &mut Context<Self>) {
        match act {
            PetAct::ToggleRoom => self.pets.room = !self.pets.room,
            PetAct::CloseRoom => self.pets.room = false,
            PetAct::SetEnabled(on) => self.change_pets(cx, |settings| settings.set_enabled(on)),
            PetAct::SetSounds(on) => self.change_pets(cx, |settings| settings.set_sounds(on)),
            PetAct::ToggleSounds => self.change_pets(cx, |settings| settings.set_sounds(!settings.sounds)),
            PetAct::Adopt(id, adopted) => self.change_pets(cx, |settings| settings.adopt(&id, adopted)),
            PetAct::Backstage(id, backstage) => self.change_pets(cx, |settings| settings.set_backstage(&id, backstage)),
            PetAct::ToggleStage => self.change_pets(cx, Settings::toggle_stage),
            PetAct::CallOver => self.pets.engine.call_over(),
            PetAct::Treat => self.pets.engine.give_treat(),
            PetAct::Nap(id) => self.pets.engine.nap(&id),
            PetAct::Wake(id) => self.pets.engine.wake(&id),
            PetAct::SetSize(size) => self.change_pets(cx, |settings| settings.size = size),
            PetAct::SetReact(on) => self.change_pets(cx, |settings| settings.react_to_pointer = on),
            PetAct::SetShowDock(on) => self.change_pets(cx, |settings| settings.show_dock = on),
            PetAct::SetVolume(volume) => {
                self.change_pets(cx, |settings| settings.volume = volume);
                // Let go of the volume and you hear what you have chosen.
                if let Some(someone) = self.pets.engine.actors.first().map(|actor| actor.id()) {
                    self.preview_pet(someone);
                }
            }
            PetAct::Preview(species) => self.preview_pet(species),
        }
        self.keep_pets_moving(cx);
        cx.notify();
    }

    /// One step of the pets' clock, by hand: what the timer does thirty times a second.
    pub fn step_pets(&mut self, dt: f64) {
        self.pets.engine.pointer = self.pets.pointer.get().map(|(x, y)| Point::new(x as f64, y as f64));
        self.pets.engine.step(dt);
        // What there is to hear is taken each step, heard or not, so it never piles up.
        let now = self.pets.engine.time;
        let cues = self.pets.engine.take_cues();
        self.pets.held.extend(cues.into_iter().map(|cue| (now + cue.delay, cue)));
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pets.held).into_iter().partition(|(at, _)| *at <= now);
        self.pets.held = later;
        for (_, cue) in due {
            let active = self.pets.engine.visible;
            if let Some(playing) = self.pets.gate.admit(&cue, active, now) {
                self.hear(playing);
            }
        }
    }

    /// A sound the gate let through. Only the app itself is heard; a test counts.
    fn hear(&mut self, playing: Playing) {
        self.pets.played += 1;
        if self.sounds {
            play(playing, self.pets.played);
        }
    }

    /// What one pet sounds like, on demand.
    pub(crate) fn preview_pet(&mut self, species: &'static str) {
        let (active, now) = (self.pets.engine.visible, self.pets.engine.time);
        if let Some(playing) = self.pets.gate.preview(species, active, now) {
            self.hear(playing);
        }
    }

    /// Starts the clock when there is someone to move and none is running. It stops by itself
    /// when the pets are switched off, let go, or the window is no longer the one in use.
    pub(crate) fn keep_pets_moving(&mut self, cx: &mut Context<Self>) {
        if !self.pets.runs || self.pets.ticking || !self.pets.engine.should_run() {
            return;
        }
        self.pets.ticking = true;
        cx.spawn(async move |this, cx| {
            const STEP: f64 = 1.0 / 30.0;
            let mut last = std::time::Instant::now();
            let mut steps = 0u32;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs_f64(STEP)).await;
                let now = std::time::Instant::now();
                // A step never covers more than a tenth of a second: a stalled window does not
                // send everyone flying when it comes back.
                let dt = now.duration_since(last).as_secs_f64().min(0.1);
                last = now;
                let going = this.update(cx, |shell, cx| {
                    if !shell.pets.runs || !shell.pets.engine.should_run() {
                        shell.pets.ticking = false;
                        return false;
                    }
                    // Reduce Motion is the user's to change at any time: looked at every two
                    // seconds, and only by the running clock (never under test).
                    if steps.is_multiple_of(60) {
                        shell.pets.engine.reduce_motion = baboon_core::system::reduce_motion();
                    }
                    steps = steps.wrapping_add(1);
                    shell.step_pets(dt);
                    cx.notify();
                    true
                });
                if !matches!(going, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// What the stage needs before a frame: its size in points, and whether the window is the
    /// one in use. A window in the background keeps its pets still and costs nothing.
    pub(crate) fn prepare_pets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let zoom = window.rem_size() / px(16.0);
        let size = window.viewport_size();
        self.pets.engine.set_stage_size((size.width / px(zoom)) as f64, (size.height / px(zoom)) as f64);
        self.pets.engine.visible = window.is_window_active();
        if !self.pets.engine.visible {
            self.pets.pointer.set(None);
        }
        self.keep_pets_moving(cx);
    }

    /// A press on the stage: a pet's when it lands on one's body, nobody's otherwise.
    fn press_pets(&mut self, at: gpui::Point<Pixels>, window: &Window) -> bool {
        let zoom = window.rem_size() / px(16.0);
        self.pets.engine.click(Point::new((at.x / px(zoom)) as f64, (at.y / px(zoom)) as f64))
    }
}

/// Plays a sound without waiting for it: written out as a file, handed to the system's player,
/// and removed when it has been heard.
fn play(playing: Playing, count: usize) {
    let _ = std::thread::Builder::new().name("sh.baboon.app.pets".into()).spawn(move || {
        let file = std::env::temp_dir().join(format!("baboon-pet-{}-{count}.wav", std::process::id()));
        if std::fs::write(&file, playing.wav()).is_ok() {
            let _ = std::process::Command::new("/usr/bin/afplay").arg(&file).status();
        }
        let _ = std::fs::remove_file(&file);
    });
}

fn tint(color: art::Rgba, alpha: f32) -> Hsla {
    gpui::Rgba { r: color.r, g: color.g, b: color.b, a: color.a * alpha }.into()
}

/// Paints shapes whose points `place` puts in the window; lines are `grow` times as wide.
fn paint(window: &mut Window, shapes: &[Shape], place: impl Fn(Point) -> gpui::Point<Pixels>, grow: f32, alpha: f32) {
    for shape in shapes {
        let mut path = match shape.paint {
            Paint::Fill => PathBuilder::fill(),
            Paint::Stroke(width) => PathBuilder::fill().with_style(PathStyle::Stroke(StrokeOptions {
                line_width: (width as f32 * grow).max(0.5),
                line_cap: gpui::LineCap::Round,
                line_join: gpui::LineJoin::Round,
                ..Default::default()
            })),
        };
        for seg in &shape.segs {
            match *seg {
                Seg::Move(to) => path.move_to(place(to)),
                Seg::Line(to) => path.line_to(place(to)),
                Seg::Quad { ctrl, to } => path.curve_to(place(to), place(ctrl)),
                Seg::Cubic { c1, c2, to } => path.cubic_bezier_to(place(to), place(c1), place(c2)),
                Seg::Close => path.close(),
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, tint(shape.color, alpha));
        }
    }
}

/// A drawing in a box of its own, `width` by `height` points: a face, a cookie, a heart.
fn drawing(shapes: Vec<Shape>, width: f64, height: f64, alpha: f32) -> Div {
    div().flex_none().w(pt(width as f32)).h(pt(height as f32)).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let zoom = window.rem_size() / px(16.0);
                let origin = bounds.origin;
                paint(window, &shapes, |p| point(origin.x + px(p.x as f32 * zoom), origin.y + px(p.y as f32 * zoom)), zoom, alpha);
            },
        )
        .size_full(),
    )
}

/// A pet's face at control size, still.
pub fn face(species: &'static Species, size: f64) -> Div {
    let (width, height) = art::canvas_size(size);
    drawing(art::draw(species, &Default::default(), 1.0, size), width, height, 1.0)
}

/// A pet: its contact shadow and its sprite, hopping and popping about its feet.
fn sprite(actor: &Actor, size: f64) -> AnyElement {
    let (width, height) = art::canvas_size(size);
    let shapes = art::draw(actor.species, &actor.pose, actor.facing, size);
    let (lift, pop, alpha) = (actor.pose.lift, actor.pop_scale, actor.pose.opacity as f32);
    let on_floor = matches!(actor.species.motion, Motion::Floor | Motion::Still);
    div()
        .absolute()
        .left(pt((actor.position.x - width / 2.0) as f32))
        .top(pt((actor.position.y - height) as f32))
        .w(pt(width as f32))
        .h(pt(height as f32))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let zoom = window.rem_size() / px(16.0);
                    let origin = bounds.origin;
                    if on_floor {
                        // The shadow stays on the floor and shrinks as the pet leaves it.
                        let shrink = (1.0 - lift / size).max(0.4);
                        let (w, h) = ((size * 0.8 * shrink) as f32 * zoom, (size * 0.12 * shrink) as f32 * zoom);
                        let centre = origin.x + bounds.size.width / 2.0;
                        let floor = origin.y + bounds.size.height - px(zoom);
                        let shadow = gpui::Bounds::new(point(centre - px(w / 2.0), floor - px(h)), gpui::size(px(w), px(h)));
                        window
                            .paint_quad(gpui::fill(shadow, gpui::black().opacity(0.14 * shrink as f32 * alpha)).corner_radii(px(h / 2.0)));
                    }
                    let place = |p: Point| {
                        let x = width / 2.0 + (p.x - width / 2.0) * pop;
                        let y = height + (p.y - height) * pop - lift;
                        point(origin.x + px(x as f32 * zoom), origin.y + px(y as f32 * zoom))
                    };
                    paint(window, &shapes, place, zoom * pop as f32, alpha);
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// What a pet is saying, over its head.
fn bubble(palette: &Palette, actor: &Actor, size: f64) -> Option<AnyElement> {
    let text = actor.bubble.clone()?;
    let (_, height) = art::canvas_size(size);
    let top = actor.position.y - height - actor.pose.lift - 22.0;
    Some(
        div()
            .absolute()
            .left(pt((actor.position.x - 120.0) as f32))
            .top(pt(top as f32))
            .w(pt(240.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .px(pt(6.0))
                    .py(pt(2.0))
                    .rounded_full()
                    .bg(palette.surface.opacity(0.94))
                    .border_1()
                    .border_color(palette.primary(0.12))
                    .text_size(pt(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text())
                    .whitespace_nowrap()
                    .child(text),
            )
            .into_any_element(),
    )
}

/// Hearts, ink, a snail's trail, sleepy z's: small things of their own, so nothing the size
/// of the window is drawn for them.
fn particles(palette: &Palette, actor: &Actor) -> Vec<AnyElement> {
    let colors = actor.species.palette;
    let (detail, accent) = (art::Rgba::hex(colors.detail), art::Rgba::hex(colors.accent));
    actor
        .particles
        .iter()
        .map(|particle| {
            let (alpha, scale) = (particle.alpha as f32, particle.scale as f32);
            let dot = |w: f32, h: f32, color: Hsla| div().w(pt(w * scale)).h(pt(h * scale)).rounded_full().bg(color);
            let (half, body): (f32, AnyElement) = match particle.kind {
                ParticleKind::Heart => {
                    (4.5, drawing(art::heart(9.0 * scale as f64), 9.0 * scale as f64, 9.0 * scale as f64, alpha).into_any_element())
                }
                ParticleKind::Ink => (5.0, dot(10.0, 10.0, tint(detail, 0.3 * alpha)).into_any_element()),
                ParticleKind::Trail => (3.5, dot(7.0, 3.0, tint(accent, 0.45 * alpha)).into_any_element()),
                ParticleKind::Z => (
                    3.0,
                    div()
                        .text_size(pt(9.0 * scale))
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.secondary().opacity(alpha))
                        .child("z")
                        .into_any_element(),
                ),
                ParticleKind::Spore => (1.5, dot(3.0, 3.0, tint(accent, 0.8 * alpha)).into_any_element()),
                ParticleKind::Crumb => (1.25, dot(2.5, 2.5, tint(detail, 0.8 * alpha)).into_any_element()),
                // Each pet throws its own colour, so a crowd of them is a crowd of colours.
                ParticleKind::Confetti => {
                    (2.5, div().w(pt(5.0 * scale)).h(pt(3.0 * scale)).rounded(pt(1.0)).bg(tint(accent, alpha)).into_any_element())
                }
            };
            div()
                .absolute()
                .left(pt(particle.position.x as f32 - half * scale))
                .top(pt(particle.position.y as f32 - half * scale))
                .child(body)
                .into_any_element()
        })
        .collect()
}

/// One layer of the stage: everyone who lives on it, what they give off and what they say.
/// The front layer also carries the treat, hears where the pointer is, and takes the presses
/// that land on a pet's body — and no others.
pub fn stage(shell: &Shell, layer: Layer, cx: &mut Context<Shell>) -> Option<AnyElement> {
    if !shell.pets.settings.active() {
        return None;
    }
    let palette = &shell.palette;
    let engine = &shell.pets.engine;
    let size = engine.size.points();
    let mut stage = div().absolute().top_0().left_0().size_full().overflow_hidden();
    for actor in engine.actors.iter().filter(|actor| actor.layer == layer) {
        stage = stage.children(particles(palette, actor)).child(sprite(actor, size)).children(bubble(palette, actor, size));
    }
    if layer == Layer::Front {
        if let Some(treat) = engine.treat {
            stage = stage.child(
                div().absolute().left(pt(treat.position.x as f32 - 7.0)).top(pt(treat.position.y as f32 - 14.0)).child(drawing(
                    art::treat(14.0),
                    14.0,
                    14.0,
                    1.0,
                )),
            );
        }
        // Where the pointer is, read as the frame is painted: nothing is asked of the system
        // and no event is taken.
        let pointer = shell.pets.pointer.clone();
        stage = stage.child(
            canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let zoom = window.rem_size() / px(16.0);
                    let at = window.mouse_position();
                    pointer.set(window.is_window_active().then(|| (at.x / px(zoom), at.y / px(zoom))));
                },
            )
            .absolute()
            .size_0(),
        );
        // A body's box takes a press only when the press is on the body itself; the engine
        // says which, and a press it does not take goes on to what is under the stage.
        for (index, actor) in engine.actors.iter().enumerate().filter(|(_, actor)| actor.layer == Layer::Front) {
            let (half_w, half_h) = (size * 0.6, size * 0.58);
            let centre_y = actor.position.y - actor.pose.lift - size * 0.5;
            stage = stage.child(
                div()
                    .id(("pet-body", index))
                    .absolute()
                    .left(pt((actor.position.x - half_w) as f32))
                    .top(pt((centre_y - half_h) as f32))
                    .w(pt((half_w * 2.0) as f32))
                    .h(pt((half_h * 2.0) as f32))
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            if this.press_pets(event.position, window) {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }),
                    ),
            );
        }
    }
    Some(stage.into_any_element())
}

/// A single paw in the window's corner: the one visible control of the feature. It is there
/// before any pet is adopted, as the way in; once pets live here it opens their room, and
/// resting the pointer on it grows its capsule leftward to hold the things done most —
/// everyone out or backstage, call over, a treat, mute — one click away.
pub fn dock(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let settings = &shell.pets.settings;
    if !settings.show_dock {
        return None;
    }
    let palette = &shell.palette;
    let active = settings.active();
    let out_front = settings.any_out_front();
    let revealed = (shell.pets.dock_hover || shell.pets.room) && active;
    let quick = |id: &'static str, glyph: &'static str, help: &'static str, enabled: bool, act: PetAct, cx: &mut Context<Shell>| {
        icon_button(palette, id, glyph, 12.0).when(!enabled, |this| this.opacity(0.35)).tip(palette, help).on_click(cx.listener(
            move |this, _, window, cx| {
                if enabled {
                    this.run(Act::Pets(act.clone()), window, cx)
                }
            },
        ))
    };
    let backstage = settings.any_backstage();
    let actions = revealed.then(|| {
        div()
            .flex()
            .items_center()
            .gap(pt(2.0))
            .pl(pt(4.0))
            .child(quick(
                "pets-stage",
                "layers",
                if backstage { "Let everyone out (⇧⌘P)" } else { "Send everyone backstage (⇧⌘P)" },
                active,
                PetAct::ToggleStage,
                cx,
            ))
            .child(quick("pets-call", "megaphone", "Call everyone over: they fall in, and cheer", out_front, PetAct::CallOver, cx))
            .child(quick("pets-treat", "cookie", "Drop a treat somewhere along the floor", out_front, PetAct::Treat, cx))
            .child(quick(
                "pets-mute",
                if settings.sounds { "speaker" } else { "speaker-off" },
                if settings.sounds { "Mute the pets (⇧⌘M)" } else { "Let the pets be heard (⇧⌘M)" },
                active,
                PetAct::ToggleSounds,
                cx,
            ))
    });
    let paw = div()
        .id("pets-paw")
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(PAW))
        .rounded_full()
        .cursor_pointer()
        .child(icon("paw").size(pt(PAW_GLYPH)).text_color(if active && out_front { palette.accent } else { palette.secondary() }))
        .tip(
            palette,
            if active {
                "Pets: let them out, send them backstage, treats, naps, adopt more"
            } else {
                "Pets: adopt a small creature that lives in this window"
            },
        )
        .on_click(cx.listener(|this, _, window, cx| this.run(Act::Pets(PetAct::ToggleRoom), window, cx)));
    let capsule = div()
        .id("pets-dock")
        .occlude()
        .flex()
        .items_center()
        .gap(pt(2.0))
        .rounded_full()
        .bg(palette.surface.opacity(0.92))
        .border_1()
        .border_color(palette.primary(0.12))
        .opacity(if revealed {
            1.0
        } else if active {
            0.85
        } else {
            0.6
        })
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if this.pets.dock_hover != *hovered {
                this.pets.dock_hover = *hovered;
                cx.notify();
            }
        }))
        .children(actions)
        .child(paw);
    Some(
        div()
            .absolute()
            .right(pt(DOCK_RIGHT))
            .bottom(pt(DOCK_BOTTOM))
            .child(capsule)
            .children(shell.pets.room.then(|| room(shell, cx)))
            .into_any_element(),
    )
}

/// One pet on the shelf: its face and name, tinted when it lives here. Click adopts or lets go.
fn adopt_chip(palette: &Palette, species: &'static Species, adopted: bool, cx: &mut Context<Shell>) -> AnyElement {
    let ink = if adopted { palette.accent } else { palette.secondary() };
    let id = species.id.to_string();
    div()
        .id(SharedString::from(format!("pet-adopt-{}", species.id)))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(4.0))
        .h(pt(24.0))
        .pl(pt(4.0))
        .pr(pt(8.0))
        .rounded_full()
        .bg(ink.opacity(0.12))
        .border_1()
        .border_color(ink.opacity(0.35))
        .text_size(pt(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .cursor_pointer()
        .hover(|style| style.opacity(0.85))
        .child(face(species, 12.0))
        .child(species.name)
        .children(adopted.then(|| icon("check").size(pt(8.0)).text_color(ink)))
        .tip(
            palette,
            if adopted {
                format!("{0} lives here — click to let {0} go", species.name)
            } else {
                format!("{}: {}. Click to adopt.", species.name, species.tagline)
            },
        )
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::Adopt(id.clone(), !adopted)), window, cx)))
        .into_any_element()
}

/// A pet that lives here, in the room: its face, its mood and the things done with it.
fn room_row(palette: &Palette, actor: &Actor, audible: bool, cx: &mut Context<Shell>) -> AnyElement {
    let backstage = actor.layer == Layer::Backstage;
    let is_rock = actor.species.motion == Motion::Still;
    let sleeping = actor.is_sleeping();
    let name = actor.species.name;
    let id = actor.id().to_string();
    let (stage_id, nap_id) = (id.clone(), id.clone());
    div()
        .flex()
        .items_center()
        .gap(pt(8.0))
        .w_full()
        .py(pt(2.0))
        .child(face(actor.species, 22.0))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().text_size(pt(12.5)).font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().truncate().text_size(pt(11.0)).text_color(palette.secondary()).child(actor.mood.label(backstage))),
        )
        .child(
            pill_button(
                palette,
                SharedString::from(format!("pet-stage-{id}")),
                None,
                if backstage { "Let out" } else { "Send backstage" },
                false,
            )
            .tip(
                palette,
                if backstage {
                    format!("Bring {name} out front, over the content")
                } else {
                    format!("Put {name} behind the content, where it will be lonely")
                },
            )
            .on_click(
                cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::Backstage(stage_id.clone(), !backstage)), window, cx)),
            ),
        )
        .child({
            let species = actor.species.id;
            icon_button(palette, SharedString::from(format!("pet-room-hear-{id}")), "speaker", 12.0)
                .when(!audible, |this| this.opacity(0.35))
                .tip(palette, if audible { format!("Hear {name}") } else { format!("Switch the sounds on to hear {name}") })
                .when(audible, |this| {
                    this.on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::Preview(species)), window, cx)))
                })
        })
        .child(
            icon_button(palette, SharedString::from(format!("pet-nap-{id}")), if sleeping { "sun" } else { "moon" }, 12.0)
                .when(is_rock, |this| this.opacity(0.35))
                .tip(
                    palette,
                    if is_rock {
                        format!("{name} is a rock.")
                    } else if sleeping {
                        format!("Wake {name}")
                    } else {
                        format!("Put {name} to bed")
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !is_rock {
                        let act = if sleeping { PetAct::Wake(nap_id.clone()) } else { PetAct::Nap(nap_id.clone()) };
                        this.run(Act::Pets(act), window, cx)
                    }
                })),
        )
        .into_any_element()
}

/// The room: the switch, every adopted pet with its mood and the things you can do with it,
/// and the shelf to adopt from. Empty of pets, it is the invitation.
fn room(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    let palette = &shell.palette;
    let settings = &shell.pets.settings;
    let engine = &shell.pets.engine;
    let ground = if palette.dark { crate::theme::hex(0x262626) } else { crate::theme::hex(0xFDFDFD) };
    let (enabled, sounds) = (settings.enabled, settings.sounds);
    let head = div()
        .flex()
        .items_center()
        .gap(pt(10.0))
        .w_full()
        .child(div().text_size(pt(14.0)).font_weight(FontWeight::SEMIBOLD).child("Pets"))
        .child(div().flex_1())
        .child(
            icon_button(palette, "pet-room-sound", if sounds { "speaker" } else { "speaker-off" }, 12.0)
                .when(!settings.active(), |this| this.opacity(0.35))
                .tip(
                    palette,
                    if sounds {
                        "Mute the pets (⇧⌘M)"
                    } else {
                        "Let the pets be heard when you pet, click, feed or call them (⇧⌘M)"
                    },
                )
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::SetSounds(!sounds)), window, cx))),
        )
        .child(
            div()
                .id("pet-room-switch")
                .cursor_pointer()
                .child(crate::settings::switch(palette, enabled))
                .tip(palette, if enabled { "Switch the pets off (they keep their adoption)" } else { "Switch the pets on" })
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::SetEnabled(!enabled)), window, cx))),
        )
        .child(
            pill_button(palette, "pet-room-settings", None, "Settings…", false)
                .tip(palette, "Size, pointer reactions, and whether this paw shows")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.pets.room = false;
                    let tab = Some(baboon_core::settings_catalog::Tab::Pets);
                    this.run(Act::Settings(crate::settings::SettingsAct::Open(tab)), window, cx)
                })),
        );
    let cast: AnyElement = if engine.actors.is_empty() {
        div()
            .text_size(pt(12.5))
            .text_color(palette.secondary())
            .child(if enabled {
                "Nobody lives here yet. Adopt one or more below."
            } else {
                "Pets are off. Switch them on, then adopt one or more below."
            })
            .into_any_element()
    } else {
        let out_front = settings.any_out_front();
        let button = |id: &'static str, title: &'static str, help: &'static str, enabled: bool, act: PetAct, cx: &mut Context<Shell>| {
            pill_button(palette, id, None, title, false).when(!enabled, |this| this.opacity(0.4)).tip(palette, help).on_click(cx.listener(
                move |this, _, window, cx| {
                    if enabled {
                        this.run(Act::Pets(act.clone()), window, cx)
                    }
                },
            ))
        };
        let rows: Vec<AnyElement> = engine.actors.iter().map(|actor| room_row(palette, actor, sounds, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(pt(4.0))
            .w_full()
            // A full house still fits the window: the cast scrolls, the buttons stay.
            .child(div().id("pet-room-cast").flex().flex_col().gap(pt(4.0)).w_full().max_h(pt(260.0)).overflow_y_scroll().children(rows))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(8.0))
                    .pt(pt(6.0))
                    .child(button(
                        "pet-room-stage",
                        if settings.any_backstage() { "Everyone out" } else { "Everyone backstage" },
                        "⇧⌘P",
                        true,
                        PetAct::ToggleStage,
                        cx,
                    ))
                    .child(button("pet-room-call", "Call over", "Everyone out front comes to this corner", out_front, PetAct::CallOver, cx))
                    .child(button(
                        "pet-room-treat",
                        "Treat",
                        "Drops a cookie; the first pet to reach it eats it",
                        out_front,
                        PetAct::Treat,
                        cx,
                    )),
            )
            .into_any_element()
    };
    let shelf: Vec<AnyElement> =
        CATALOG.iter().map(|species| adopt_chip(palette, species, settings.adopted.iter().any(|id| id == species.id), cx)).collect();
    let card = div()
        .id("pet-room")
        .occlude()
        .flex()
        .flex_col()
        .gap(pt(10.0))
        .w(pt(380.0))
        .p(pt(14.0))
        .rounded(pt(11.0))
        .bg(ground)
        .border_1()
        .border_color(palette.primary(0.14))
        .shadow_lg()
        .text_size(pt(13.0))
        .text_color(palette.text())
        .on_mouse_down_out(cx.listener(|this, _, window, cx| this.run(Act::Pets(PetAct::CloseRoom), window, cx)))
        .child(head)
        .child(cast)
        .child(div().w_full().h(px(1.0)).bg(palette.primary(0.1)))
        .child(div().text_size(pt(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(palette.secondary()).child("Adopt"))
        .child(div().flex().flex_wrap().gap(pt(6.0)).w_full().children(shelf))
        .child(div().text_size(pt(11.0)).text_color(palette.secondary()).child(
            "Pets roam this window. A click on a pet is the pet's — it wakes a sleeper and startles the rest — and everything around them stays clickable. Rest the pointer on one to pet it. Backstage, a pet lives behind the content and gets lonely. With the speaker on they answer when you do something to them — pet, click, treat, call over — and never on their own.",
        ));
    // Over the paw, its right edge on the dock's.
    deferred(div().absolute().right_0().bottom(pt(PAW + 8.0)).child(card)).with_priority(8).into_any_element()
}

/// One row of the pets' settings: a title, what it means, and its control.
fn setting(palette: &Palette, title: &'static str, note: &'static str, control: AnyElement) -> AnyElement {
    crate::forms::line().child(crate::forms::titled(palette, title, (!note.is_empty()).then_some(note))).child(control).into_any_element()
}

fn flip(palette: &Palette, id: &'static str, on: bool, act: PetAct, cx: &mut Context<Shell>) -> AnyElement {
    div()
        .id(id)
        .cursor_pointer()
        .child(crate::settings::switch(palette, on))
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(act.clone()), window, cx)))
        .into_any_element()
}

/// How loud, as ten steps: a click on a step is that loud, and the first is silence.
pub const VOLUME_STEPS: usize = 10;

/// A pet on the adoption shelf of Settings: its face, its name and what it is like. Where
/// things may move (`at` is the clock), it breathes and blinks every 4.2 seconds, as it would
/// on the stage; otherwise it sits still.
fn card(
    palette: &Palette,
    species: &'static Species,
    adopted: bool,
    audible: bool,
    at: Option<f64>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let id = species.id.to_string();
    let mut pose = baboon_core::pets::engine::Pose { hanging: species.motion == Motion::Ceiling, ..Default::default() };
    if let Some(at) = at {
        pose.breath = at * 2.4;
        if at.rem_euclid(4.2) < 0.13 {
            pose.eyes = baboon_core::pets::engine::Eyes::Blink;
        }
    }
    let (width, height) = art::canvas_size(40.0);
    div()
        .id(SharedString::from(format!("pet-card-{}", species.id)))
        .relative()
        .flex()
        .flex_col()
        .gap(pt(6.0))
        .min_w_0()
        // The thicker edge takes its room from the padding: a card chosen does not move.
        .p(pt(if adopted { 7.0 } else { 8.0 }))
        .rounded(pt(10.0))
        .bg(if adopted { palette.accent.opacity(0.15) } else { palette.primary(0.03) })
        .border(pt(if adopted { 2.0 } else { 1.0 }))
        .border_color(if adopted { palette.accent } else { palette.primary(0.1) })
        .cursor_pointer()
        .hover(|style| style.opacity(0.9))
        .child(div().flex().justify_center().h(pt(58.0)).child(drawing(art::draw(species, &pose, 1.0, 40.0), width, height, 1.0)))
        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(species.name))
        .child(
            div()
                .h(pt(34.0))
                .line_clamp(2)
                .line_height(pt(16.0))
                .text_size(pt(11.0))
                .text_color(palette.secondary())
                .child(species.tagline),
        )
        .children(
            adopted.then(|| {
                div().absolute().top(pt(6.0)).right(pt(6.0)).child(icon("check-circle").size(pt(15.0)).text_color(palette.accent))
            }),
        )
        // A name and a face do not tell you what something sounds like.
        .children(audible.then(|| {
            let species_id = species.id;
            div().absolute().top(pt(2.0)).left(pt(2.0)).child(
                icon_button(palette, SharedString::from(format!("pet-hear-{species_id}")), "speaker", 10.0)
                    .tip(palette, format!("Hear {}", species.name))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(Act::Pets(PetAct::Preview(species_id)), window, cx)
                    })),
            )
        }))
        .tip(
            palette,
            if adopted { format!("{0} lives here. Click to let {0} go.", species.name) } else { format!("Adopt {}", species.name) },
        )
        .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::Adopt(id.clone(), !adopted)), window, cx)))
        .into_any_element()
}

/// Settings → Pets: the switch, how big they are, what they notice, what is heard, and the
/// shelf to adopt from, by kind.
pub fn settings_pane(shell: &Shell, cx: &mut Context<Shell>) -> Div {
    let at = shell.motion.moving().then(|| shell.motion.now());
    let palette = &shell.palette;
    let settings = &shell.pets.settings;
    let sizes = Size::ALL.into_iter().fold(crate::controls::segmented_well(palette), |well, size| {
        let one = crate::controls::Segment {
            id: SharedString::from(format!("pet-size-{}", size.raw())),
            title: size.title().into(),
            icon: None,
            selected: settings.size == size,
        };
        well.child(
            crate::controls::segment(palette, &one, false, 22.0)
                .on_click(cx.listener(move |this, _, window, cx| this.run(Act::Pets(PetAct::SetSize(size)), window, cx))),
        )
    });
    let level = (settings.volume * VOLUME_STEPS as f64).round() as usize;
    let volume = (0..=VOLUME_STEPS).fold(div().flex().items_center().gap(pt(3.0)), |bar, step| {
        bar.child(
            div()
                .id(("pet-volume", step))
                .w(pt(if step == 0 { 10.0 } else { 14.0 }))
                .h(pt(if step == 0 { 10.0 } else { 16.0 }))
                .rounded(pt(3.0))
                .cursor_pointer()
                .bg(if step == 0 {
                    palette.primary(0.2)
                } else if step <= level {
                    palette.accent
                } else {
                    palette.primary(0.12)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.run(Act::Pets(PetAct::SetVolume(step as f64 / VOLUME_STEPS as f64)), window, cx)
                })),
        )
    });
    let living = vec![
        setting(
            palette,
            "Pets live in the window",
            "",
            flip(palette, "pet-set-enabled", settings.enabled, PetAct::SetEnabled(!settings.enabled), cx),
        ),
        setting(palette, "Size", "", sizes.into_any_element()),
        setting(
            palette,
            "Pets notice the pointer",
            "Curious pets come and look at a pointer that has stopped; shy ones keep away. Resting the pointer on a pet pets it.",
            flip(palette, "pet-set-react", settings.react_to_pointer, PetAct::SetReact(!settings.react_to_pointer), cx),
        ),
        setting(
            palette,
            "Show the paw in the window\u{2019}s corner",
            "The paw opens the pet room. The command palette has the same actions when it is hidden.",
            flip(palette, "pet-set-dock", settings.show_dock, PetAct::SetShowDock(!settings.show_dock), cx),
        ),
    ];
    let heard = vec![
        setting(
            palette,
            "Pets can be heard",
            "⇧⌘M. Only when you do something to a pet: pet it, click it, feed it, wake it, call it over.",
            flip(palette, "pet-set-sounds", settings.sounds, PetAct::SetSounds(!settings.sounds), cx),
        ),
        setting(palette, "Volume", "", volume.when(!settings.sounds, |this| this.opacity(0.4)).into_any_element()),
    ];
    let mut pane = crate::forms::form()
        .child(crate::forms::section(palette, Some("Living here"), living).child(crate::forms::footer(
            palette,
            "Pets live in the main window only, never the menu bar. A click on a pet goes to the pet and nowhere else; everything around them stays clickable. Out front they roam over the content; backstage they live behind it and get lonely. Rest the pointer on one to pet it; click one to startle it (or wake it).",
        )))
        .child(crate::forms::section(palette, Some("Sound"), heard));
    for group in baboon_core::pets::Group::ALL {
        let cards: Vec<AnyElement> = CATALOG
            .iter()
            .filter(|species| species.group == group)
            .map(|species| card(palette, species, settings.adopted.iter().any(|id| id == species.id), settings.sounds, at, cx))
            .collect();
        pane = pane.child(
            div()
                .flex()
                .flex_col()
                .gap(pt(8.0))
                .w_full()
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(pt(8.0))
                        .child(div().text_size(pt(13.0)).font_weight(FontWeight::SEMIBOLD).child(group.title()))
                        .child(div().text_size(pt(11.5)).text_color(palette.secondary()).child(group.blurb())),
                )
                .child(div().grid().grid_cols(3).gap(pt(10.0)).w_full().children(cards)),
        );
    }
    pane
}
