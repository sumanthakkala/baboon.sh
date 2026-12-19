//! Runs the pets: a tick (30 Hz while the window is visible, driven by the window) that moves
//! each pet along, decides what it does next, and keeps the drawing state (`Pose`) and mood up
//! to date.
//!
//! Time is the engine's own clock, advanced by `step`, so behaviour is deterministic given a
//! seed (tests) and pauses cleanly with the window. Each pet has the simulation's own copies of
//! where it is and how it stands, published to what a sprite reads at a rate a view can afford.

use super::{species, Motion, Settings, Size, Species, WakeStyle, CHEERS};
use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Point = Point { x: 0.0, y: 0.0 };

    pub fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn min_x(&self) -> f64 {
        self.x
    }

    pub fn max_x(&self) -> f64 {
        self.x + self.width
    }

    pub fn max_y(&self) -> f64 {
        self.y + self.height
    }

    pub fn mid(&self) -> Point {
        Point::new(self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.max_x() && p.y >= self.y && p.y < self.max_y()
    }
}

/// Where a pet lives. Out front it roams over the window's content (and never takes a click
/// that is not on its body); backstage it lives behind the content, seen through gaps and
/// frosted glass, and is lonely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    Front,
    Backstage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Eyes {
    Open,
    Blink,
    Happy,
    Sleepy,
    Closed,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mouth {
    Smile,
    Flat,
    Open,
    Frown,
    Tongue,
}

/// Everything the drawing needs to know about a pet at this instant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Limb, wobble or wing cycle, advancing while moving (radians).
    pub phase: f64,
    /// Slow idle cycle: breathing, bobbing (radians).
    pub breath: f64,
    /// Points above the resting line (hops, flight).
    pub lift: f64,
    /// Vertical stretch: above 1 tall, below 1 flat.
    pub squash: f64,
    /// Degrees; a waddle, a shake, a curious head-tilt.
    pub tilt: f64,
    pub eyes: Eyes,
    /// Where the pupils point, each axis −1…1.
    pub look: Point,
    pub mouth: Mouth,
    pub moving: bool,
    pub lonely: bool,
    /// Upside down, from the ceiling.
    pub hanging: bool,
    pub opacity: f64,
}

impl Default for Pose {
    fn default() -> Pose {
        Pose {
            phase: 0.0,
            breath: 0.0,
            lift: 0.0,
            squash: 1.0,
            tilt: 0.0,
            eyes: Eyes::Open,
            look: Point::ZERO,
            mouth: Mouth::Smile,
            moving: false,
            lonely: false,
            hanging: false,
            opacity: 1.0,
        }
    }
}

/// The mood line the dock and the room show. Coarse on purpose, so it only changes when
/// something worth saying changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mood {
    Content,
    Wandering,
    Curious,
    Shy,
    Happy,
    Napping,
    Startled,
    Eating,
    ComingOver,
    Lonely,
    Knocking,
    BeingARock,
    /// Just up from a nap, in the way this pet gets up.
    Waking(WakeStyle),
    /// Fallen in with the others after a call, hopping and shouting.
    Cheering,
}

impl Mood {
    pub fn label(self, backstage: bool) -> String {
        let place = if backstage { " backstage" } else { "" };
        match self {
            Mood::Content => if backstage { "lonely backstage" } else { "content" }.to_string(),
            Mood::Wandering => if backstage { "pacing backstage" } else { "wandering" }.to_string(),
            Mood::Curious => "curious about the pointer".into(),
            Mood::Shy => "keeping a distance".into(),
            Mood::Happy => "loving the attention".into(),
            Mood::Napping => format!("napping{place}"),
            Mood::Startled => "startled!".into(),
            Mood::Eating => "nom nom".into(),
            Mood::ComingOver => "coming over".into(),
            Mood::Lonely => "lonely backstage".into(),
            Mood::Knocking => "knocking on the glass".into(),
            Mood::BeingARock => format!("being a rock{place}"),
            Mood::Cheering => "cheering you on".into(),
            Mood::Waking(WakeStyle::Gentle) => "yawning".into(),
            Mood::Waking(WakeStyle::Grumpy) => "woken up, and not happy about it".into(),
            Mood::Waking(WakeStyle::Startled) => "wha— who's there?".into(),
            Mood::Waking(WakeStyle::Groggy) => "still half asleep".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParticleKind {
    Heart,
    Ink,
    Trail,
    Z,
    Spore,
    Crumb,
    Confetti,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particle {
    pub id: u64,
    pub kind: ParticleKind,
    pub position: Point,
    pub velocity: Point,
    pub born: f64,
    pub life: f64,
    pub scale: f64,
    /// Fades over the particle's life; the engine keeps it up to date.
    pub alpha: f64,
}

/// A treat on the floor. Whoever is out front and awake heads for it; the first to arrive eats it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Treat {
    pub position: Point,
    pub placed: f64,
}

/// Why a pet is walking somewhere, so arriving means the right thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Intent {
    Wander,
    LookAtPointer,
    Flee,
    Treat,
    Called,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Activity {
    Idle {
        until: f64,
    },
    Walking {
        to: Point,
        then: Intent,
    },
    Sleeping {
        until: f64,
    },
    /// Up from a nap, in whatever way this pet gets up.
    Waking {
        style: WakeStyle,
        until: f64,
    },
    Startled {
        until: f64,
    },
    Petted,
    Eating {
        until: f64,
    },
    /// Backstage only: tapping on the glass, hoping to be let out.
    Knocking {
        until: f64,
    },
    /// In formation after a call, cheering.
    Cheering {
        until: f64,
    },
}

/// What can be heard. Only ever for something you did to a pet: pet it, click it, feed it,
/// call it, let it out. They chatter, knock and snore in bubbles, silently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sound {
    /// The pet's own call: its answer to being called over.
    Chirp,
    Happy,
    Startle,
    Nom,
    Wake(WakeStyle),
    Cheer,
    /// Let out (two notes up) or sent backstage (two notes down).
    Pop {
        up: bool,
    },
    /// The room's sound, not a pet's: the treat landing.
    TreatDrop,
}

/// One thing to be heard: which pet, doing what, and where in the window it is standing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundCue {
    /// None for a sound the room makes.
    pub species: Option<&'static str>,
    pub sound: Sound,
    /// The pet is backstage, behind the content and the frosted glass.
    pub muffled: bool,
    /// Where it is across the window, −1 hard left … 1 hard right.
    pub pan: f32,
    /// Held back this long before it is heard, so a chorus arrives one pet at a time.
    pub delay: f64,
}

/// A pet on stage.
#[derive(Debug, Clone, PartialEq)]
pub struct Actor {
    pub species: &'static Species,
    pub layer: Layer,
    /// Bottom-centre of the pet (its feet), in stage points, origin top-left. What the sprite
    /// draws; follows `loc` at the publish rate.
    pub position: Point,
    /// 1 faces right, −1 faces left.
    pub facing: f64,
    pub pose: Pose,
    pub bubble: Option<String>,
    pub particles: Vec<Particle>,
    pub mood: Mood,
    /// A bounce when the pet changes layer.
    pub pop_scale: f64,
    pub activity: Activity,

    // The simulation's own copies, worked on every tick.
    pub loc: Point,
    pub live_pose: Pose,
    pub live_particles: Vec<Particle>,
    next_blink: f64,
    blink_until: f64,
    next_chatter: f64,
    next_knock: f64,
    bubble_until: f64,
    next_particle: f64,
    startled_at: f64,
    woken_at: f64,
    /// Place in the line after a call; the wave of hops runs along it.
    slot: usize,
    next_cheer: f64,
    /// When this pet may sound pleased again while it is still being petted.
    next_happy: f64,
}

impl Actor {
    fn new(species: &'static Species, layer: Layer) -> Actor {
        Actor {
            species,
            layer,
            position: Point::ZERO,
            facing: 1.0,
            pose: Pose::default(),
            bubble: None,
            particles: Vec::new(),
            mood: Mood::Content,
            pop_scale: 1.0,
            activity: Activity::Idle { until: 0.0 },
            loc: Point::ZERO,
            live_pose: Pose::default(),
            live_particles: Vec::new(),
            next_blink: 0.0,
            blink_until: 0.0,
            next_chatter: 0.0,
            next_knock: 0.0,
            bubble_until: 0.0,
            next_particle: 0.0,
            startled_at: 0.0,
            woken_at: 0.0,
            slot: 0,
            next_cheer: 0.0,
            next_happy: 0.0,
        }
    }

    pub fn id(&self) -> &'static str {
        self.species.id
    }

    pub fn is_sleeping(&self) -> bool {
        matches!(self.activity, Activity::Sleeping { .. })
    }

    fn is_startled(&self) -> bool {
        matches!(self.activity, Activity::Startled { .. })
    }
}

/// A small, fast, seedable generator, so the pets' whims can be replayed in tests.
#[derive(Debug, Clone)]
pub struct SplitMix64(u64);

impl SplitMix64 {
    pub fn new(seed: u64) -> SplitMix64 {
        SplitMix64(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `low...high`.
    pub fn range(&mut self, low: f64, high: f64) -> f64 {
        let unit = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
        low + unit * (high - low)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }
}

fn distance(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

fn approach(value: f64, target: f64, rate: f64, dt: f64) -> f64 {
    let k = (rate * dt).min(1.0);
    let next = value + (target - value) * k;
    if (next - target).abs() < 0.002 {
        target
    } else {
        next
    }
}

pub struct Pets {
    pub actors: Vec<Actor>,
    pub treat: Option<Treat>,
    /// Size of the stage both layers share; positions are clamped into it.
    stage: (f64, f64),
    /// The pointer in stage coordinates, none when it is not over the stage. Set by the window
    /// before each step.
    pub pointer: Option<Point>,
    pub visible: bool,
    enabled: bool,
    pub size: Size,
    react_to_pointer: bool,
    pub reduce_motion: bool,
    /// The dock's footprint (the paw and its quick actions, padding included) as the view
    /// reports it. That corner is yours: nobody wanders into it, rests in it, lines up in it or
    /// drops a treat there, and a pointer over it is you reaching for a button, not for a pet.
    dock: (f64, f64),
    /// Cheering lasts until here after a call; whoever arrives in time joins in.
    cheer_until: f64,
    /// What there is to hear since the window last took it. Nothing on this path may draw
    /// from the generator: the pets' choices are seeded and replayable, and being heard must
    /// not change what they decide to do.
    cues: Vec<SoundCue>,
    pub time: f64,
    rng: SplitMix64,
    particle_ids: u64,
    last_pointer: Option<Point>,
    pointer_still_since: f64,
    tick_count: u64,
}

impl Pets {
    /// A fixed seed makes the pets' choices repeatable (tests); the app passes a random one.
    pub fn new(seed: u64) -> Pets {
        Pets {
            actors: Vec::new(),
            treat: None,
            stage: (0.0, 0.0),
            pointer: None,
            visible: false,
            enabled: false,
            size: Size::Medium,
            react_to_pointer: true,
            reduce_motion: false,
            dock: (0.0, 0.0),
            cheer_until: 0.0,
            cues: Vec::new(),
            time: 0.0,
            rng: SplitMix64::new(seed),
            particle_ids: 0,
            last_pointer: None,
            pointer_still_since: 0.0,
            tick_count: 0,
        }
    }

    /// Whether the window should be ticking: pets on, the window visible, someone on a stage
    /// that has a size.
    pub fn should_run(&self) -> bool {
        self.enabled && self.visible && !self.actors.is_empty() && self.stage.0 > 0.0
    }

    pub fn stage_size(&self) -> (f64, f64) {
        self.stage
    }

    pub fn set_stage_size(&mut self, width: f64, height: f64) {
        if self.stage == (width, height) {
            return;
        }
        self.stage = (width, height);
        self.settle_all();
    }

    pub fn set_dock_footprint(&mut self, width: f64, height: f64) {
        if self.dock == (width, height) {
            return;
        }
        self.dock = (width, height);
        self.settle_all();
    }

    /// What there is to hear since the last look.
    pub fn take_cues(&mut self) -> Vec<SoundCue> {
        std::mem::take(&mut self.cues)
    }

    pub fn actor(&self, id: &str) -> Option<&Actor> {
        self.actors.iter().find(|actor| actor.id() == id)
    }

    // MARK: Configuration

    /// Brings the cast in line with the settings: who is adopted, who is backstage, how big.
    pub fn configure(&mut self, settings: &Settings) {
        self.size = settings.size;
        self.react_to_pointer = settings.react_to_pointer;
        self.enabled = settings.active();
        let wanted: &[String] = if settings.enabled { &settings.adopted } else { &[] };
        let mut old = std::mem::take(&mut self.actors);
        let mut cast = Vec::new();
        for id in wanted {
            let Some(species) = species(id) else { continue };
            if cast.iter().any(|actor: &Actor| actor.id() == species.id) {
                continue;
            }
            let layer = if settings.backstage.contains(id) { Layer::Backstage } else { Layer::Front };
            match old.iter().position(|actor| actor.id() == species.id) {
                Some(index) => {
                    let mut existing = old.remove(index);
                    if existing.layer != layer {
                        self.move_layer(&mut existing, layer);
                    }
                    cast.push(existing);
                }
                None => {
                    let mut actor = Actor::new(species, layer);
                    self.place(&mut actor);
                    cast.push(actor);
                }
            }
        }
        self.actors = cast;
    }

    // MARK: Actions

    /// The pet out front whose body is under `point` (stage coordinates), the topmost one when
    /// they overlap. The body is the one-pet-size box the sprite is drawn in (feet at `loc`,
    /// lifted with the pose) taken as an ellipse with a little slack for ears and wings, so a
    /// click lands on the pet and not on the empty corners of its canvas or on what it stands on.
    pub fn front_actor_at(&self, point: Point) -> Option<usize> {
        let s = self.size.points();
        self.actors.iter().rposition(|actor| {
            if actor.layer != Layer::Front {
                return false;
            }
            let centre = Point::new(actor.loc.x, actor.loc.y - actor.live_pose.lift - s * 0.5);
            let (dx, dy) = ((point.x - centre.x) / (s * 0.6), (point.y - centre.y) / (s * 0.58));
            dx * dx + dy * dy <= 1.0
        })
    }

    /// A click on a pet: wakes a sleeper, startles anyone else. Answers whether a pet took it;
    /// a click anywhere else is none of the pets' business and goes to what is under it.
    pub fn click(&mut self, point: Point) -> bool {
        let Some(index) = self.front_actor_at(point) else { return false };
        self.with_actor(index, |pets, actor| {
            if actor.is_sleeping() {
                pets.rouse(actor, actor.species.wake_style);
            } else if !actor.is_startled() {
                pets.startle(actor);
            }
        });
        true
    }

    /// Drops a treat somewhere along the floor, clear of the dock, so the pets have to go and
    /// find it and it never ends up under your buttons. Front pets that are awake come for it.
    pub fn give_treat(&mut self) {
        if self.stage.0 <= 0.0 {
            return;
        }
        let x = self.rng.range(self.margin_x(), (self.margin_x() + 1.0).max(self.free_floor_right()));
        let floor = self.floor_y();
        self.treat = Some(Treat { position: Point::new(x, floor), placed: self.time });
        self.push_cue(SoundCue {
            species: None,
            sound: Sound::TreatDrop,
            muffled: false,
            pan: (x / self.stage.0.max(1.0) * 2.0 - 1.0).clamp(-1.0, 1.0) as f32,
            delay: 0.0,
        });
        let mut actors = std::mem::take(&mut self.actors);
        for actor in actors.iter_mut().filter(|actor| actor.layer == Layer::Front && actor.species.motion != Motion::Still) {
            if actor.is_sleeping() {
                self.wake_now(actor);
            }
            actor.activity = Activity::Walking { to: self.target(actor, Point::new(x, floor)), then: Intent::Treat };
        }
        self.actors = actors;
    }

    /// Everyone out front falls in: a row along the floor, centred on the free part of it, the
    /// floaters and the bat hovering behind as a back rank. Once there, they cheer.
    pub fn call_over(&mut self) {
        if self.stage.0 <= 0.0 {
            return;
        }
        let s = self.size.points();
        let mut actors = std::mem::take(&mut self.actors);
        let troop = |actor: &Actor| actor.layer == Layer::Front && actor.species.motion != Motion::Still;
        if !actors.iter().any(troop) {
            self.actors = actors;
            return;
        }
        let (left, right) = (self.margin_x(), self.free_floor_right());
        let centre = (left + right) / 2.0;
        let floor = self.floor_y();
        // Two ranks, each centred on the same spot: the walkers along the floor, and the
        // floaters and the bat hovering just behind them.
        let ranks = [(true, floor), (false, floor - s * 1.05)];
        // The cheer runs for a while after the slowest of them gets there (a snail from the far
        // side, a bat all the way down from the ceiling of a tall window) so nobody arrives to
        // find it over.
        let mut slowest: f64 = 0.0;
        let mut turn = 0;
        for (walkers, y) in ranks {
            let members: Vec<usize> = actors
                .iter()
                .enumerate()
                .filter(|(_, actor)| troop(actor) && (actor.species.motion == Motion::Floor) == walkers)
                .map(|(index, _)| index)
                .collect();
            if members.is_empty() {
                continue;
            }
            let spacing = (s * 1.15).min((right - left) / members.len() as f64);
            let start = centre - spacing * (members.len() - 1) as f64 / 2.0;
            for (i, index) in members.into_iter().enumerate() {
                let actor = &mut actors[index];
                if actor.is_sleeping() {
                    self.wake_now(actor);
                }
                actor.slot = i;
                let spot = self.target(actor, Point::new(start + spacing * i as f64, y));
                let pace = (actor.species.speed * (s / 44.0)).max(1.0);
                slowest = slowest.max(distance(actor.loc, spot) / pace);
                actor.activity = Activity::Walking { to: spot, then: Intent::Called };
                actor.mood = Mood::ComingOver;
                // Answering one at a time is a chorus; answering together is a noise.
                self.emit(Sound::Chirp, actor, turn as f64 * 0.16);
                turn += 1;
            }
        }
        self.actors = actors;
        self.cheer_until = self.time + slowest.min(20.0) + 8.0;
    }

    /// A rock cannot be put to bed: it is already doing nothing.
    pub fn nap(&mut self, id: &str) {
        let Some(index) =
            self.actors.iter().position(|actor| actor.id() == id && !actor.is_sleeping() && actor.species.motion != Motion::Still)
        else {
            return;
        };
        self.with_actor(index, |pets, actor| pets.sleep(actor, 90.0, 240.0));
    }

    pub fn wake(&mut self, id: &str) {
        let Some(index) = self.actors.iter().position(|actor| actor.id() == id && actor.is_sleeping()) else { return };
        self.with_actor(index, |pets, actor| pets.rouse(actor, actor.species.wake_style));
    }

    fn with_actor(&mut self, index: usize, change: impl FnOnce(&mut Pets, &mut Actor)) {
        let mut actors = std::mem::take(&mut self.actors);
        change(self, &mut actors[index]);
        self.actors = actors;
    }

    fn settle_all(&mut self) {
        let mut actors = std::mem::take(&mut self.actors);
        for actor in &mut actors {
            self.settle(actor);
        }
        self.actors = actors;
    }

    // MARK: Stepping

    /// Advances the world by `dt` seconds. A long gap (the window was hidden) is not a long
    /// step: the window passes at most a tenth of a second, so pets do not teleport.
    pub fn step(&mut self, dt: f64) {
        self.time += dt;
        self.tick_count += 1;
        let mut pointer = if self.react_to_pointer { self.pointer } else { None };
        if pointer.is_some_and(|p| self.keep_out().is_some_and(|zone| zone.contains(p))) {
            pointer = None;
        }
        let still = matches!((pointer, self.last_pointer), (Some(p), Some(last)) if distance(p, last) < 3.0);
        if !still {
            self.pointer_still_since = self.time;
        }
        self.last_pointer = pointer;
        let pointer_still = pointer.is_some() && self.time - self.pointer_still_since > 2.0;

        let mut actors = std::mem::take(&mut self.actors);
        for (turn, actor) in actors.iter_mut().enumerate() {
            self.step_actor(actor, turn, dt, pointer, pointer_still);
        }
        self.actors = actors;
        if self.treat.is_some_and(|treat| self.time - treat.placed > 60.0) {
            // Nobody came; it goes stale rather than lying there forever.
            self.treat = None;
        }
    }

    fn step_actor(&mut self, actor: &mut Actor, turn: usize, dt: f64, pointer: Option<Point>, pointer_still: bool) {
        let mut pose = actor.live_pose;
        let sp = actor.species;
        let s = self.size.points();
        let time = self.time;
        let front = actor.layer == Layer::Front;
        let still = sp.motion == Motion::Still || self.reduce_motion;

        pose.breath += dt * 2.4;
        pose.lonely = !front;
        pose.hanging = false;
        pose.moving = false;
        pose.squash = approach(pose.squash, 1.0, 8.0, dt);
        pose.tilt = approach(pose.tilt, 0.0, 8.0, dt);
        if actor.pop_scale != 1.0 {
            actor.pop_scale = approach(actor.pop_scale, 1.0, 6.0, dt);
        }

        // Blink now and then; sleeping and squinting override it below.
        if time >= actor.next_blink {
            actor.blink_until = time + 0.13;
            actor.next_blink = time + self.rng.range(2.5, 6.5);
        }
        let mut eyes = if time < actor.blink_until { Eyes::Blink } else { Eyes::Open };
        let mut mouth = Mouth::Smile;
        let mut opacity = 1.0;

        // The pointer, when it is out front with the pet.
        let centre = Point::new(actor.loc.x, actor.loc.y - s * 0.5);
        let pointer_distance = match pointer {
            Some(p) if front => distance(centre, p),
            _ => f64::INFINITY,
        };
        let being_petted = front && pointer_distance < s * 0.75 && !actor.is_sleeping();

        // Where to look: the pointer when near, else ahead.
        match pointer {
            Some(p) if front && pointer_distance < 320.0 => {
                pose.look = Point::new(((p.x - centre.x) / 160.0).clamp(-1.0, 1.0), ((p.y - centre.y) / 160.0).clamp(-1.0, 1.0));
                if matches!(actor.activity, Activity::Idle { .. }) {
                    if p.x < centre.x - 8.0 {
                        actor.facing = -1.0;
                    }
                    if p.x > centre.x + 8.0 {
                        actor.facing = 1.0;
                    }
                }
            }
            _ => pose.look = Point::new(approach(pose.look.x, 0.0, 3.0, dt), approach(pose.look.y, 0.0, 3.0, dt)),
        }

        // Shy pets keep their distance; ghosts fade while they do it.
        if front && sp.curiosity < -0.2 && pointer_distance < 130.0 && !actor.is_sleeping() && !actor.is_startled() {
            if !matches!(actor.activity, Activity::Walking { then: Intent::Flee, .. }) && !still {
                let away = if centre.x < pointer.map_or(centre.x, |p| p.x) { -1.0 } else { 1.0 };
                let reach = self.rng.range(180.0, 300.0);
                let x = self.clamp_x(actor.loc.x + away * reach);
                let to = self.away_from_dock(Point::new(x, self.resting_y(actor)));
                actor.activity = Activity::Walking { to, then: Intent::Flee };
            }
            if sp.id == "ghost" {
                opacity = 0.4;
            }
        }

        // Petting: the pointer resting on the pet. Hearts, a squint, and the pet goes
        // translucent so what is under it stays readable.
        if being_petted && !actor.is_startled() {
            if actor.activity != Activity::Petted {
                actor.activity = Activity::Petted;
                actor.next_happy = 0.0;
            }
        } else if actor.activity == Activity::Petted {
            actor.activity = Activity::Idle { until: time + self.rng.range(0.6, 2.0) };
        }

        let mut mood = if front { Mood::Content } else { Mood::Lonely };
        if sp.motion == Motion::Still {
            mood = Mood::BeingARock;
        }

        match actor.activity {
            Activity::Idle { until } => {
                if !still && !front && eyes != Eyes::Blink {
                    eyes = Eyes::Sleepy;
                }
                mouth = if front { Mouth::Smile } else { Mouth::Flat };
                if front && !still && self.keep_out().is_some_and(|zone| zone.contains(actor.loc)) {
                    // Caught standing where the buttons are: move along.
                    actor.activity = Activity::Walking { to: self.wander_target(actor), then: Intent::Wander };
                } else if time >= until && !still {
                    actor.activity = self.choose_next(actor, pointer, pointer_still);
                } else if time >= until && sp.motion == Motion::Still {
                    actor.activity = Activity::Idle { until: time + self.rng.range(5.0, 15.0) };
                }
                if !front && sp.motion != Motion::Still {
                    mood = Mood::Lonely;
                }
            }

            Activity::Walking { to, then: intent } => {
                pose.moving = true;
                let speed = sp.speed * (s / 44.0) * if front { 1.0 } else { 0.6 } * if intent == Intent::Flee { 1.6 } else { 1.0 };
                let (dx, dy) = (to.x - actor.loc.x, to.y - actor.loc.y);
                let dist = dx.hypot(dy);
                let step_length = dist.min(speed * dt);
                if dist > 0.5 {
                    actor.loc.x += dx / dist * step_length;
                    actor.loc.y += dy / dist * step_length;
                    if dx.abs() > 2.0 {
                        actor.facing = if dx > 0.0 { 1.0 } else { -1.0 };
                    }
                }
                if sp.hops {
                    // A hop covers a fixed distance; the arc is a sine over it.
                    pose.phase += step_length / (s * 1.1) * PI;
                    pose.lift = pose.phase.sin().abs() * s * 0.55;
                    pose.squash = 1.0 + pose.phase.sin() * 0.12;
                } else {
                    pose.phase += step_length / s * 5.5;
                    match sp.motion {
                        Motion::Floor => pose.tilt = pose.phase.sin() * 4.0,
                        Motion::Float | Motion::Ceiling => pose.lift = (pose.breath.sin() * 0.5 + 0.5) * s * 0.18,
                        Motion::Still => {}
                    }
                }
                if sp.id == "snail" && time >= actor.next_particle {
                    actor.next_particle = time + 0.35;
                    self.add_particle(
                        ParticleKind::Trail,
                        Point::new(actor.loc.x - actor.facing * s * 0.25, actor.loc.y - 1.0),
                        Point::ZERO,
                        6.0,
                        actor,
                    );
                }
                mood = match intent {
                    Intent::Treat | Intent::Called => Mood::ComingOver,
                    Intent::LookAtPointer => Mood::Curious,
                    Intent::Flee => Mood::Shy,
                    Intent::Wander => {
                        if front {
                            Mood::Wandering
                        } else {
                            Mood::Lonely
                        }
                    }
                };
                if dist <= 0.5 || (intent == Intent::Treat && self.treat.is_none()) {
                    self.arrived(actor, intent, pointer);
                }
            }

            Activity::Sleeping { until } => {
                eyes = Eyes::Closed;
                mouth = Mouth::Flat;
                mood = Mood::Napping;
                pose.squash = 0.92 + (pose.breath * 0.5).sin() * 0.02;
                if time >= actor.next_particle {
                    actor.next_particle = time + 1.6;
                    self.add_particle(
                        ParticleKind::Z,
                        Point::new(actor.loc.x + actor.facing * s * 0.35, actor.loc.y - s * 0.9),
                        Point::new(actor.facing * 6.0, -14.0),
                        2.2,
                        actor,
                    );
                }
                if time >= until {
                    self.rouse(actor, WakeStyle::Gentle);
                }
            }

            Activity::Waking { style, until } => {
                mood = Mood::Waking(style);
                let t = time - actor.woken_at;
                let span = (until - actor.woken_at).max(0.1);
                match style {
                    WakeStyle::Gentle => {
                        // A yawn, then a stretch up onto the toes.
                        let yawning = t < 0.9;
                        if yawning {
                            eyes = Eyes::Sleepy;
                        }
                        mouth = if yawning { Mouth::Open } else { Mouth::Smile };
                        pose.squash = if yawning { 1.0 + (t / 0.9 * PI).sin() * 0.08 } else { 1.05 };
                        pose.tilt = (t * 2.0).sin() * 3.0;
                    }
                    WakeStyle::Grumpy => {
                        // Narrowed eyes, a frown, a slow shake of the head that dies down, and
                        // a sulk: looking down and away from whoever did it.
                        eyes = if t < 1.0 { Eyes::Sleepy } else { Eyes::Open };
                        mouth = Mouth::Frown;
                        pose.tilt = (t * 5.0).sin() * 9.0 * (1.0 - t / 3.0).max(0.0);
                        pose.squash = 0.94;
                        let away = pointer.map_or(0.0, |p| if p.x < centre.x { 1.0 } else { -1.0 });
                        pose.look = Point::new(away * 0.7, 0.5);
                    }
                    WakeStyle::Startled => {
                        if t < 0.5 {
                            // Bolt upright.
                            eyes = Eyes::Wide;
                            mouth = Mouth::Open;
                            pose.lift = (t / 0.5 * PI).sin() * s * if sp.motion == Motion::Ceiling { 0.2 } else { 0.45 };
                            pose.squash = 1.0 + (t / 0.5 * PI).sin() * 0.18;
                        } else {
                            // Then shake the sleep off.
                            eyes = if (t * 6.0) as i64 % 2 == 0 { Eyes::Open } else { Eyes::Sleepy };
                            mouth = Mouth::Flat;
                            pose.tilt = (t * 18.0).sin() * 6.0 * (1.0 - (t - 0.5) / 1.4).max(0.0);
                        }
                        if sp.id == "ghost" {
                            opacity = 0.5;
                        }
                    }
                    WakeStyle::Groggy => {
                        // Heavy lids, the head lolling, and a long yawn somewhere in the middle.
                        // The last few Z's drift off, slower each time.
                        eyes = Eyes::Sleepy;
                        let (yawn_start, yawn_end) = (span * 0.3, span * 0.55);
                        let yawning = t > yawn_start && t < yawn_end;
                        mouth = if yawning { Mouth::Open } else { Mouth::Flat };
                        pose.squash = if yawning { 1.0 + ((t - yawn_start) / (yawn_end - yawn_start) * PI).sin() * 0.07 } else { 0.97 };
                        pose.tilt = (t * 1.6).sin() * 7.0;
                        pose.look = Point::new(0.0, 0.5);
                        if t < span * 0.5 && time >= actor.next_particle {
                            actor.next_particle = time + 1.2 + t * 0.6;
                            self.add_particle(
                                ParticleKind::Z,
                                Point::new(actor.loc.x + actor.facing * s * 0.35, actor.loc.y - s * 0.9),
                                Point::new(actor.facing * 5.0, -10.0),
                                2.4,
                                actor,
                            );
                        }
                    }
                }
                if time >= until {
                    // Up. Unless it was grumpy about it and naps for a living, in which case
                    // the answer to being woken is to go straight back to sleep.
                    if style == WakeStyle::Grumpy && self.rng.range(0.0, 1.0) < sp.sleepiness * 0.6 {
                        self.sleep(actor, 20.0, 60.0);
                    } else {
                        actor.activity = Activity::Idle { until: time + self.rng.range(0.8, 2.5) };
                    }
                }
            }

            Activity::Startled { until } => {
                eyes = Eyes::Wide;
                mouth = Mouth::Open;
                mood = Mood::Startled;
                let t = time - actor.startled_at;
                if sp.motion == Motion::Still {
                    // Googly eyes.
                    pose.look = Point::new((t * 40.0).sin() * 0.9, (t * 37.0).cos() * 0.9);
                } else {
                    pose.lift = (t * 6.0).min(PI).sin().max(0.0) * s * 0.4;
                    pose.squash = 1.0 + (t * 6.0).min(PI).sin() * 0.15;
                }
                if time >= until {
                    actor.activity = if sp.curiosity < -0.2 && !still {
                        let x = self.clamp_x(actor.loc.x - actor.facing * 160.0);
                        Activity::Walking { to: self.away_from_dock(Point::new(x, self.resting_y(actor))), then: Intent::Flee }
                    } else {
                        Activity::Idle { until: time + self.rng.range(1.0, 3.0) }
                    };
                }
            }

            Activity::Petted => {
                eyes = Eyes::Happy;
                mouth = Mouth::Smile;
                mood = Mood::Happy;
                opacity = 0.5;
                pose.squash = 1.0 + (pose.breath * 2.0).sin() * 0.04;
                pose.tilt = (pose.breath * 1.5).sin() * 5.0;
                if time >= actor.next_happy {
                    actor.next_happy = time + 3.5;
                    self.emit(Sound::Happy, actor, 0.0);
                }
                if time >= actor.next_particle {
                    actor.next_particle = time + 0.55;
                    let at = Point::new(actor.loc.x + self.rng.range(-12.0, 12.0), actor.loc.y - s * 0.9);
                    let velocity = Point::new(self.rng.range(-8.0, 8.0), -22.0);
                    self.add_particle(ParticleKind::Heart, at, velocity, 1.6, actor);
                }
            }

            Activity::Eating { until } => {
                mood = Mood::Eating;
                mouth = if (time * 6.0).round() as i64 % 2 == 0 { Mouth::Open } else { Mouth::Smile };
                eyes = Eyes::Happy;
                if time >= actor.next_particle {
                    actor.next_particle = time + 0.3;
                    self.add_particle(
                        ParticleKind::Crumb,
                        Point::new(actor.loc.x + actor.facing * s * 0.3, actor.loc.y - s * 0.3),
                        Point::new(actor.facing * 10.0, 18.0),
                        0.8,
                        actor,
                    );
                }
                if time >= until {
                    actor.activity = Activity::Idle { until: time + self.rng.range(1.0, 3.0) };
                }
            }

            Activity::Cheering { until } => {
                mood = Mood::Cheering;
                eyes = Eyes::Happy;
                mouth = Mouth::Open;
                actor.facing = 1.0;
                // A stadium wave: each one hops a beat after the one beside it.
                let beat = time * 4.5 - actor.slot as f64 * 0.7;
                let hop = beat.sin().max(0.0);
                pose.lift = hop * s * if sp.motion == Motion::Floor { 0.38 } else { 0.18 };
                pose.squash = 1.0 + hop * 0.1;
                pose.tilt = (beat * 0.5).sin() * 6.0;
                if actor.bubble.is_none() && time >= actor.next_cheer {
                    let cheer = CHEERS[self.rng.below(CHEERS.len())];
                    self.say(cheer, actor, 2.2);
                    actor.next_cheer = time + self.rng.range(2.5, 5.0);
                    self.emit(Sound::Cheer, actor, 0.0);
                }
                if time >= actor.next_particle {
                    actor.next_particle = time + 0.5;
                    let at = Point::new(actor.loc.x + self.rng.range(-14.0, 14.0), actor.loc.y - s * 1.1);
                    let velocity = Point::new(self.rng.range(-20.0, 20.0), -40.0);
                    self.add_particle(ParticleKind::Confetti, at, velocity, 1.4, actor);
                }
                if time >= until {
                    actor.activity = Activity::Idle { until: time + self.rng.range(2.0, 6.0) };
                }
            }

            Activity::Knocking { until } => {
                mood = Mood::Knocking;
                eyes = Eyes::Wide;
                mouth = Mouth::Frown;
                pose.tilt = (time * 22.0).sin() * 6.0;
                if time >= until {
                    actor.activity = Activity::Idle { until: time + self.rng.range(2.0, 5.0) };
                }
            }
        }

        // Motion styles settle to their line when nothing else moves them. Anything that
        // animates the lift itself (a walk, a startled jump, a wake, a cheer) is left alone;
        // the bat also holds its place in a rank rather than drifting back up to the ceiling.
        let animates_lift = matches!(
            actor.activity,
            Activity::Walking { .. } | Activity::Startled { .. } | Activity::Waking { .. } | Activity::Cheering { .. }
        );
        match sp.motion {
            Motion::Float => {
                if !animates_lift {
                    pose.lift = ((pose.breath * 0.7).sin() * 0.5 + 0.5) * s * 0.14;
                }
            }
            Motion::Ceiling => {
                pose.hanging = (actor.loc.y - self.ceiling_y()).abs() < 2.0;
                if !animates_lift {
                    actor.loc.y = approach(actor.loc.y, self.ceiling_y(), 4.0, dt);
                    pose.lift = 0.0;
                }
                if !pose.hanging {
                    pose.phase += dt * 26.0;
                    pose.moving = true;
                }
            }
            Motion::Floor | Motion::Still => {
                if !animates_lift {
                    pose.lift = if sp.hops { approach(pose.lift, 0.0, 10.0, dt) } else { 0.0 };
                }
            }
        }

        // Something to say, now and then. Backstage it is what a lonely pet says.
        if actor.bubble.is_some() && time >= actor.bubble_until {
            actor.bubble = None;
        }
        if actor.bubble.is_none() && time >= actor.next_chatter && !actor.is_sleeping() && !actor.is_startled() {
            let phrases = if front { sp.phrases } else { sp.lonely_phrases };
            if !phrases.is_empty() && self.rng.range(0.0, 1.0) < sp.chatter {
                let phrase = phrases[self.rng.below(phrases.len())];
                self.say(phrase, actor, 2.6);
            }
            actor.next_chatter = time + if front { self.rng.range(20.0, 75.0) } else { self.rng.range(45.0, 150.0) };
        }
        // Backstage: a knock on the glass every few minutes. Rare on purpose.
        if !front && sp.motion != Motion::Still && !actor.is_sleeping() && time >= actor.next_knock {
            if matches!(actor.activity, Activity::Idle { .. }) && !still {
                actor.activity = Activity::Knocking { until: time + 1.4 };
                self.say("let me out?", actor, 2.4);
            }
            actor.next_knock = time + self.rng.range(150.0, 320.0);
        }

        pose.eyes = eyes;
        pose.mouth = mouth;
        pose.opacity = opacity;
        actor.live_pose = pose;
        self.age_particles(actor, dt);
        self.publish(actor, turn, mood);
    }

    /// Hands the simulation's state to what the sprite reads. Updating a view is the expensive
    /// part of a pet, not the drawing, so this is rationed: 15 Hz while the pet is up to
    /// something out front, 10 Hz when it is idle or asleep (its breathing is slow), 7.5 Hz
    /// backstage, where each change also makes the frosted glass over it blur again. Pets take
    /// turns, so no tick publishes everyone.
    fn publish(&self, actor: &mut Actor, turn: usize, mood: Mood) {
        let calm = matches!(actor.activity, Activity::Idle { .. } | Activity::Sleeping { .. })
            && !actor.live_pose.moving
            && actor.live_particles.is_empty();
        let every = if actor.layer == Layer::Backstage {
            4
        } else if calm {
            3
        } else {
            2
        };
        if !(self.tick_count + turn as u64).is_multiple_of(every) {
            return;
        }
        actor.position = actor.loc;
        actor.pose = actor.live_pose;
        actor.mood = mood;
        if actor.particles != actor.live_particles {
            actor.particles.clone_from(&actor.live_particles);
        }
    }

    /// What to do once an idle spell ends.
    fn choose_next(&mut self, actor: &Actor, pointer: Option<Point>, pointer_still: bool) -> Activity {
        let sp = actor.species;
        let s = self.size.points();
        let front = actor.layer == Layer::Front;
        let roll = self.rng.range(0.0, 1.0);

        if roll < sp.sleepiness * 0.35 {
            return Activity::Sleeping { until: self.time + self.rng.range(35.0, 140.0) };
        }
        // Curious pets go and look at a pointer that has stopped nearby.
        if let Some(p) = pointer.filter(|_| front && sp.curiosity > 0.3 && pointer_still) {
            let centre = Point::new(actor.loc.x, actor.loc.y - s * 0.5);
            let d = distance(centre, p);
            if d > s * 1.4 && d < 360.0 && self.rng.range(0.0, 1.0) < sp.curiosity {
                let side = if p.x < actor.loc.x { 1.0 } else { -1.0 };
                let y =
                    if matches!(sp.motion, Motion::Floor | Motion::Still) { self.floor_y() } else { self.clamp_y(p.y + s * 0.6, actor) };
                let spot = Point::new(self.clamp_x(p.x + side * s * 1.2), y);
                return Activity::Walking { to: self.target(actor, spot), then: Intent::LookAtPointer };
            }
        }
        if roll < 0.62 {
            return Activity::Walking { to: self.wander_target(actor), then: Intent::Wander };
        }
        Activity::Idle { until: self.time + self.rng.range(1.5, 6.0) }
    }

    fn arrived(&mut self, actor: &mut Actor, intent: Intent, pointer: Option<Point>) {
        let time = self.time;
        match intent {
            Intent::Treat => match self.treat {
                Some(treat) if distance(actor.loc, treat.position) < self.size.points() * 0.6 => {
                    self.treat = None;
                    actor.activity = Activity::Eating { until: time + 2.4 };
                    self.say("nom", actor, 1.6);
                    self.emit(Sound::Nom, actor, 0.0);
                }
                _ => actor.activity = Activity::Idle { until: time + self.rng.range(1.0, 3.0) },
            },
            Intent::Called => {
                actor.facing = 1.0;
                if time < self.cheer_until {
                    actor.activity = Activity::Cheering { until: self.cheer_until };
                    // Each pipes up in turn.
                    actor.next_cheer = time + actor.slot as f64 * 0.6 + 0.3;
                    actor.next_particle = time;
                } else {
                    actor.activity = Activity::Idle { until: time + self.rng.range(4.0, 8.0) };
                }
            }
            Intent::LookAtPointer => {
                if let Some(p) = pointer {
                    actor.facing = if p.x < actor.loc.x { -1.0 } else { 1.0 };
                }
                actor.activity = Activity::Idle { until: time + self.rng.range(2.0, 5.0) };
                if self.rng.range(0.0, 1.0) < 0.5 {
                    let phrase = actor.species.phrases.first().copied().unwrap_or("!");
                    self.say(phrase, actor, 1.5);
                }
            }
            Intent::Flee | Intent::Wander => actor.activity = Activity::Idle { until: time + self.rng.range(1.0, 5.0) },
        }
    }

    fn sleep(&mut self, actor: &mut Actor, shortest: f64, longest: f64) {
        actor.activity = Activity::Sleeping { until: self.time + self.rng.range(shortest, longest) };
        actor.bubble = None;
    }

    /// Straight up and on with it: for a treat or a call, which are worth waking for.
    fn wake_now(&mut self, actor: &mut Actor) {
        actor.activity = Activity::Idle { until: self.time + self.rng.range(0.8, 2.5) };
        actor.next_particle = 0.0;
    }

    /// Up from a nap the slow way. On its own (`Gentle`) that is a yawn and a stretch,
    /// silently; woken by you it is however this pet takes that, with something to say about
    /// it and a sound, because you did it.
    fn rouse(&mut self, actor: &mut Actor, style: WakeStyle) {
        let sp = actor.species;
        actor.woken_at = self.time;
        actor.next_particle = self.time + 0.4;
        let mut seconds = match style {
            WakeStyle::Gentle => 1.6,
            WakeStyle::Grumpy => self.rng.range(3.0, 4.5),
            WakeStyle::Startled => self.rng.range(1.8, 2.6),
            WakeStyle::Groggy => self.rng.range(4.0, 6.0),
        };
        if sp.id == "snail" {
            // It takes Turbo a while to get anywhere, awake included.
            seconds *= 1.6;
        }
        actor.activity = Activity::Waking { style, until: self.time + seconds };
        actor.next_chatter = actor.next_chatter.max(self.time + seconds + 3.0);
        if style == WakeStyle::Gentle {
            return;
        }
        if !sp.wake_phrases.is_empty() {
            let phrase = sp.wake_phrases[self.rng.below(sp.wake_phrases.len())];
            self.say(phrase, actor, 2.4);
        }
        self.emit(Sound::Wake(style), actor, 0.0);
        if sp.id == "shroom" && style == WakeStyle::Startled {
            self.spores(actor, 4);
        }
    }

    fn spores(&mut self, actor: &mut Actor, count: usize) {
        let s = self.size.points();
        for _ in 0..count {
            let at = Point::new(actor.loc.x + self.rng.range(-10.0, 10.0), actor.loc.y - s * 0.8);
            let velocity = Point::new(self.rng.range(-18.0, 18.0), self.rng.range(-30.0, -8.0));
            self.add_particle(ParticleKind::Spore, at, velocity, 2.0, actor);
        }
    }

    fn startle(&mut self, actor: &mut Actor) {
        actor.startled_at = self.time;
        actor.activity = Activity::Startled { until: self.time + 0.9 };
        self.emit(Sound::Startle, actor, 0.0);
        actor.bubble = None;
        actor.next_chatter = actor.next_chatter.max(self.time + 3.0);
        let s = self.size.points();
        if actor.species.id == "octo" {
            for _ in 0..3 {
                let velocity = Point::new(-actor.facing * self.rng.range(20.0, 45.0), self.rng.range(-10.0, 10.0));
                self.add_particle(
                    ParticleKind::Ink,
                    Point::new(actor.loc.x - actor.facing * s * 0.3, actor.loc.y - s * 0.35),
                    velocity,
                    1.4,
                    actor,
                );
            }
        }
        if actor.species.id == "shroom" {
            self.spores(actor, 5);
        }
    }

    fn say(&self, text: &str, actor: &mut Actor, seconds: f64) {
        actor.bubble = Some(text.to_string());
        actor.bubble_until = self.time + seconds;
    }

    /// Hands one sound to whoever is listening, placed where the pet is standing. Backstage
    /// pets are heard through the glass.
    fn emit(&mut self, sound: Sound, actor: &Actor, delay: f64) {
        let width = self.stage.0.max(1.0);
        self.push_cue(SoundCue {
            species: Some(actor.species.id),
            sound,
            muffled: actor.layer == Layer::Backstage,
            pan: (actor.loc.x / width * 2.0 - 1.0).clamp(-1.0, 1.0) as f32,
            delay,
        });
    }

    fn push_cue(&mut self, cue: SoundCue) {
        // Nobody listening is no reason to keep everything that was ever said.
        if self.cues.len() >= 64 {
            self.cues.remove(0);
        }
        self.cues.push(cue);
    }

    // MARK: Layers

    fn move_layer(&mut self, actor: &mut Actor, layer: Layer) {
        actor.layer = layer;
        actor.pop_scale = 1.35;
        actor.activity = Activity::Idle { until: self.time + 1.2 };
        actor.next_knock = self.time + self.rng.range(90.0, 200.0);
        let said = if layer == Layer::Front { ["yay!", "free!", "hi!"] } else { ["aw…", "…", "ok…"] }[self.rng.below(3)];
        self.say(said, actor, 2.0);
        self.emit(Sound::Pop { up: layer == Layer::Front }, actor, 0.0);
    }

    // MARK: Geometry

    fn floor_y(&self) -> f64 {
        self.stage.1 - 6.0
    }

    fn ceiling_y(&self) -> f64 {
        self.size.points() + 4.0
    }

    fn margin_x(&self) -> f64 {
        self.size.points() * 0.7
    }

    /// The bottom-right corner the dock owns, a little larger than the dock itself; nothing
    /// until the dock has reported its size.
    pub fn keep_out(&self) -> Option<Rect> {
        if self.dock == (0.0, 0.0) || self.stage.0 <= 0.0 {
            return None;
        }
        let pad = self.size.points() * 0.6;
        Some(Rect {
            x: self.stage.0 - self.dock.0 - pad,
            y: self.stage.1 - self.dock.1 - pad,
            width: self.dock.0 + pad,
            height: self.dock.1 + pad,
        })
    }

    /// The rightmost point of the floor a pet may stand on.
    fn free_floor_right(&self) -> f64 {
        let edge = self.stage.0 - self.margin_x();
        self.keep_out().map_or(edge, |zone| edge.min(zone.min_x() - self.size.points() * 0.5))
    }

    /// The same spot, moved left of the dock if it was in the corner the dock owns.
    fn away_from_dock(&self, p: Point) -> Point {
        match self.keep_out() {
            Some(zone) if zone.contains(p) => Point::new(self.margin_x().max(zone.min_x() - self.size.points() * 0.6), p.y),
            _ => p,
        }
    }

    fn clamp_x(&self, x: f64) -> f64 {
        if self.stage.0 <= self.margin_x() * 2.0 {
            return x;
        }
        x.clamp(self.margin_x(), self.stage.0 - self.margin_x())
    }

    fn clamp_y(&self, y: f64, actor: &Actor) -> f64 {
        // A stage shorter than a pet has no room to choose in: the lower bound wins.
        let within = |low: f64, high: f64| y.max(low).min(high.max(low));
        match actor.species.motion {
            Motion::Floor | Motion::Still => self.floor_y(),
            Motion::Ceiling => within(self.ceiling_y(), self.floor_y()),
            Motion::Float => within(self.ceiling_y().max(self.stage.1 * 0.4), self.floor_y() - self.size.points() * 0.2),
        }
    }

    fn resting_y(&self, actor: &Actor) -> f64 {
        match actor.species.motion {
            Motion::Floor | Motion::Still => self.floor_y(),
            Motion::Ceiling => self.ceiling_y(),
            Motion::Float => self.clamp_y(actor.loc.y, actor),
        }
    }

    /// Where a pet aiming for `spot` actually goes, given how it moves.
    fn target(&self, actor: &Actor, spot: Point) -> Point {
        let p = self.away_from_dock(spot);
        Point::new(self.clamp_x(p.x), self.clamp_y(p.y, actor))
    }

    fn wander_target(&mut self, actor: &Actor) -> Point {
        let s = self.size.points();
        let reach = self.rng.range(s * 1.5, s * 6.0);
        let dir = if self.rng.range(0.0, 1.0) < 0.5 { -1.0 } else { 1.0 };
        let mut x = actor.loc.x + dir * reach;
        if x < self.margin_x() || x > self.stage.0 - self.margin_x() {
            x = actor.loc.x - dir * reach;
        }
        let x = self.clamp_x(x);
        match actor.species.motion {
            Motion::Floor | Motion::Still => self.away_from_dock(Point::new(x, self.floor_y())),
            Motion::Float => {
                let drift = self.rng.range(-80.0, 80.0);
                let y = self.clamp_y(actor.loc.y + drift, actor);
                self.away_from_dock(Point::new(x, y))
            }
            Motion::Ceiling => {
                // Mostly shuffles along the ceiling; sometimes swoops down for a loop.
                let swoop = self.rng.range(0.0, 1.0) < 0.3;
                let y = if swoop {
                    let depth = self.rng.range(0.35, 0.75);
                    self.clamp_y(self.stage.1 * depth, actor)
                } else {
                    self.ceiling_y()
                };
                self.away_from_dock(Point::new(x, y))
            }
        }
    }

    /// A newcomer appears somewhere sensible on its line.
    fn place(&mut self, actor: &mut Actor) {
        if self.stage.0 <= 0.0 {
            return;
        }
        let across = self.rng.range(0.15, 0.85);
        actor.loc = Point::new(self.clamp_x(across * self.stage.0), self.resting_y(actor));
        if actor.species.motion == Motion::Float {
            let depth = self.rng.range(0.5, 0.9);
            actor.loc.y = self.clamp_y(self.stage.1 * depth, actor);
        }
        actor.loc = self.away_from_dock(actor.loc);
        actor.position = actor.loc;
        actor.facing = if self.rng.range(0.0, 1.0) < 0.5 { -1.0 } else { 1.0 };
        actor.next_blink = self.time + self.rng.range(1.0, 4.0);
        actor.next_chatter = self.time + self.rng.range(8.0, 30.0);
        actor.next_knock = self.time + self.rng.range(120.0, 240.0);
        actor.activity = Activity::Idle { until: self.time + self.rng.range(1.0, 3.0) };
    }

    /// After a resize (or the first size), keeps everyone on the stage.
    fn settle(&mut self, actor: &mut Actor) {
        if actor.loc == Point::ZERO {
            self.place(actor);
            return;
        }
        actor.loc.x = self.clamp_x(actor.loc.x);
        actor.loc.y = self.clamp_y(actor.loc.y, actor);
        actor.loc = self.away_from_dock(actor.loc);
        actor.position = actor.loc;
        if let Activity::Walking { to, then } = actor.activity {
            actor.activity = Activity::Walking { to: self.target(actor, to), then };
        }
    }

    // MARK: Particles

    fn add_particle(&mut self, kind: ParticleKind, at: Point, velocity: Point, life: f64, actor: &mut Actor) {
        self.particle_ids += 1;
        actor.live_particles.push(Particle {
            id: self.particle_ids,
            kind,
            position: at,
            velocity,
            born: self.time,
            life,
            scale: 1.0,
            alpha: 1.0,
        });
        if actor.live_particles.len() > 24 {
            let extra = actor.live_particles.len() - 24;
            actor.live_particles.drain(..extra);
        }
    }

    fn age_particles(&self, actor: &mut Actor, dt: f64) {
        let time = self.time;
        actor.live_particles.retain(|particle| time - particle.born <= particle.life);
        for particle in &mut actor.live_particles {
            particle.position.x += particle.velocity.x * dt;
            particle.position.y += particle.velocity.y * dt;
            let age = (time - particle.born) / particle.life;
            match particle.kind {
                ParticleKind::Ink => particle.scale = 1.0 + age * 2.2,
                ParticleKind::Heart => particle.scale = 1.0 + age * 0.4,
                ParticleKind::Z => particle.scale = 0.8 + age * 0.9,
                _ => {}
            }
            particle.alpha = if age < 0.5 { 1.0 } else { ((1.0 - age) * 2.0).max(0.0) };
        }
    }
}

#[cfg(test)]
mod tests;
