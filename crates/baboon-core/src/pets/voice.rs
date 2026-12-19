//! The pets' voices. Nothing here is a recording: a pet is drawn in code, so it is heard in
//! code too. Every sound is a short tune (a few clean notes with a slide into each, a little
//! vibrato, a touch of room) the way a cartoon does it. Nothing buzzes and nothing hisses:
//! only sine and triangle waves, no noise, and everything sits in the register of something
//! small.
//!
//! The accent is sing-song and nasal, in syllables that almost mean something, with a little
//! babble in every take so nothing is ever said quite the same way twice.
//!
//! This is pure arithmetic, so the voices are tested without a sound card. `Gate` decides
//! what is heard and keeps the rendered takes; handing the samples to an output device is the
//! window's job.

use super::engine::{Sound, SoundCue, SplitMix64};
use super::{Settings, WakeStyle};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::Arc;

impl Sound {
    /// How long the same sound has to wait before it may be heard again.
    pub fn cooldown(self) -> f64 {
        match self {
            Sound::Chirp => 0.25,
            Sound::Happy => 2.5,
            Sound::Startle => 0.4,
            Sound::Nom => 0.3,
            Sound::Wake(_) => 0.5,
            Sound::Cheer => 1.2,
            Sound::Pop { .. } => 0.3,
            Sound::TreatDrop => 0.3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wave {
    /// Round and soft.
    Sine,
    /// A shade brighter, still smooth.
    Triangle,
}

/// A pet's voice, as a recipe: where it sits, the little tune it sings, and how it sings it.
/// The defaults are a plain round "boop"; each species bends a few of these into something
/// that could only be it.
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub wave: Wave,
    /// Where the voice sits, in Hz. Small things are high.
    pub hz: f64,
    /// The tune: one syllable per entry, as a multiple of `hz`.
    pub notes: Vec<f64>,
    /// How a note is sung: it starts at `glide` times its pitch and slides in. Below 1 scoops
    /// up into the note, above 1 falls down onto it, 1 lands on it square.
    pub glide: f64,
    /// The note goes there and back: slides up to the pitch, then away again. A mew, an ooo.
    pub arc: bool,
    /// Seconds per note, and the silence between notes.
    pub duration: f64,
    pub gap: f64,
    /// Share of a note spent rising to full volume; the rest rings down.
    pub attack: f64,
    /// A little singing wobble: depth as a share of the pitch, and how fast.
    pub vibrato: f64,
    pub vibrato_hz: f64,
    /// A spring: the wobble starts this deep and dies away over the note. What a boing is.
    pub wobble: f64,
    /// Volume flutter, which is what makes a quack a quack.
    pub tremolo: f64,
    pub tremolo_hz: f64,
    /// The same voice an octave up, quietly underneath: warmth without any edge.
    pub warmth: f64,
    /// And an octave and a fifth up, quieter still: the nasal edge.
    pub nasal: f64,
    /// How far each syllable strays from the tune, in pitch and in length, and whether it
    /// slides the other way.
    pub babble: f64,
    /// How much longer the last syllable is held than the others: "ba-ba-ba-BAAA".
    pub finale: f64,
    /// How much of the little room it is in you hear.
    pub echo: f64,
    /// How far the pitch drifts from call to call.
    pub jitter: f64,
    /// Loudness against the other pets, 0…1.
    pub level: f64,
}

impl Voice {
    fn plain(hz: f64, duration: f64) -> Voice {
        Voice {
            wave: Wave::Sine,
            hz,
            notes: vec![1.0],
            glide: 1.0,
            arc: false,
            duration,
            gap: 0.03,
            attack: 0.05,
            vibrato: 0.02,
            vibrato_hz: 6.0,
            wobble: 0.0,
            tremolo: 0.0,
            tremolo_hz: 20.0,
            warmth: 0.25,
            nasal: 0.0,
            babble: 0.0,
            finale: 1.0,
            echo: 0.3,
            jitter: 0.03,
            level: 0.7,
        }
    }

    /// A pet with no voice of its own gets a plain one rather than silence.
    pub fn fallback() -> Voice {
        Voice { glide: 0.85, ..Voice::plain(500.0, 0.14) }
    }

    /// The room's own sound: a small chime as the cookie lands.
    pub fn treat_drop() -> Voice {
        Voice { attack: 0.01, vibrato: 0.0, warmth: 0.18, echo: 0.5, jitter: 0.02, level: 0.5, ..Voice::plain(1320.0, 0.22) }
    }

    pub fn of(species: &str) -> Voice {
        let plain = Voice::plain;
        match species {
            // A small "mew": up to the note and back down, with a singer's vibrato.
            "cat" => Voice {
                glide: 0.8,
                arc: true,
                attack: 0.12,
                vibrato: 0.035,
                vibrato_hz: 5.5,
                warmth: 0.3,
                nasal: 0.15,
                ..plain(640.0, 0.28)
            },
            // "bee-do bee-do": the fire alarm, as a duck.
            "duck" => Voice {
                wave: Wave::Triangle,
                notes: vec![1.25, 1.0, 1.25, 1.0],
                gap: 0.03,
                attack: 0.03,
                tremolo: 0.2,
                tremolo_hz: 28.0,
                warmth: 0.4,
                nasal: 0.35,
                babble: 0.03,
                level: 0.75,
                ..plain(520.0, 0.11)
            },
            // "papoy!": two syllables up, in a wet room.
            "axolotl" => Voice {
                notes: vec![0.9, 1.3],
                glide: 0.75,
                gap: 0.03,
                attack: 0.04,
                warmth: 0.25,
                nasal: 0.2,
                echo: 0.45,
                level: 0.6,
                ..plain(560.0, 0.11)
            },
            // "po-ta-to", wobbling.
            "blob" => Voice {
                notes: vec![0.95, 1.1, 0.85],
                glide: 1.3,
                gap: 0.03,
                vibrato: 0.05,
                vibrato_hz: 7.0,
                wobble: 0.08,
                warmth: 0.3,
                nasal: 0.25,
                babble: 0.06,
                echo: 0.35,
                ..plain(360.0, 0.14)
            },
            // Pebble is a rock. It manages a "tup", once, and that is the joke.
            "rock" => Voice { attack: 0.15, vibrato: 0.0, warmth: 0.0, echo: 0.1, level: 0.3, ..plain(220.0, 0.04) },
            // "bello!"
            "toast" => Voice {
                wave: Wave::Triangle,
                notes: vec![0.9, 1.35],
                glide: 0.8,
                gap: 0.02,
                attack: 0.02,
                warmth: 0.3,
                nasal: 0.3,
                echo: 0.25,
                level: 0.65,
                ..plain(900.0, 0.09)
            },
            // "ba-NA?": a question, the second syllable up.
            "shroom" => Voice {
                notes: vec![1.0, 1.4],
                glide: 0.7,
                gap: 0.04,
                attack: 0.06,
                nasal: 0.2,
                echo: 0.35,
                level: 0.6,
                ..plain(620.0, 0.12)
            },
            // "baaa-naaa": low, slow, unbothered.
            "snail" => Voice {
                notes: vec![1.0, 0.9],
                glide: 0.9,
                gap: 0.06,
                attack: 0.3,
                vibrato: 0.02,
                vibrato_hz: 3.0,
                warmth: 0.15,
                nasal: 0.2,
                level: 0.55,
                ..plain(250.0, 0.36)
            },
            // "ba-na-na".
            "octo" => Voice {
                notes: vec![1.0, 1.15, 0.92],
                glide: 0.8,
                gap: 0.03,
                attack: 0.03,
                warmth: 0.25,
                nasal: 0.3,
                babble: 0.05,
                echo: 0.45,
                level: 0.65,
                ..plain(470.0, 0.1)
            },
            // "poo-pa-yeee": three syllables with a slow wobble, in the biggest room of all.
            "ghost" => Voice {
                notes: vec![1.0, 1.2, 0.85],
                glide: 0.85,
                gap: 0.02,
                attack: 0.25,
                vibrato: 0.045,
                vibrato_hz: 4.5,
                warmth: 0.1,
                nasal: 0.1,
                echo: 0.6,
                level: 0.55,
                ..plain(380.0, 0.22)
            },
            // "ge-la-to": three low notes stepping down, with a croak's flutter.
            "frog" => Voice {
                wave: Wave::Triangle,
                notes: vec![1.0, 0.9, 0.84],
                glide: 1.1,
                gap: 0.04,
                attack: 0.03,
                tremolo: 0.3,
                tremolo_hz: 30.0,
                warmth: 0.45,
                nasal: 0.3,
                ..plain(280.0, 0.1)
            },
            // "bee-do bee-do", tiny and high.
            "bat" => Voice {
                notes: vec![1.25, 1.0, 1.25, 1.0],
                glide: 1.05,
                gap: 0.03,
                attack: 0.15,
                warmth: 0.1,
                nasal: 0.15,
                echo: 0.4,
                level: 0.45,
                ..plain(1300.0, 0.05)
            },
            _ => Voice::fallback(),
        }
    }

    /// The voice bent for what is happening to the pet. The chirp *is* the voice; the rest are
    /// the same cartoon gestures for everyone, sung in that pet's register and wave, so a frog
    /// and a bat being petted are the same happy run, one low and one high.
    pub fn shaped(&self, sound: Sound) -> Voice {
        let mut v = self.clone();
        v.arc = false;
        v.wobble = 0.0;
        let (hz, level) = (self.hz, self.level);
        match sound {
            Sound::Chirp => return self.clone(),
            Sound::TreatDrop => return Voice::treat_drop(),
            Sound::Happy => {
                // A giggle: a run of little notes up and back, fluttered.
                v.hz = (hz * 1.1).min(1100.0);
                v.notes = vec![1.0, 1.12, 1.26, 1.41, 1.26];
                v.glide = 0.92;
                v.duration = 0.065;
                v.gap = 0.015;
                v.attack = 0.05;
                v.vibrato = 0.02;
                v.vibrato_hz = 6.0;
                v.tremolo = 0.3;
                v.tremolo_hz = 18.0;
                v.warmth = self.warmth.max(0.25);
                v.nasal = self.nasal.max(0.25);
                v.babble = 0.06;
                v.finale = 1.0;
                v.echo = self.echo.max(0.3);
                v.level = level * 0.8;
            }
            Sound::Startle => {
                // "WHAAA?!": one long note scooping up from low, wobbling all the way.
                v.wave = Wave::Triangle;
                v.hz = (hz * 1.3).clamp(350.0, 1100.0);
                v.notes = vec![1.0];
                v.glide = 0.6;
                v.duration = 0.32;
                v.attack = 0.05;
                v.vibrato = 0.06;
                v.vibrato_hz = 9.0;
                v.wobble = 0.1;
                v.tremolo = 0.0;
                v.warmth = 0.35;
                v.nasal = 0.35;
                v.babble = 0.0;
                v.finale = 1.0;
                v.echo = 0.3;
                v.level = level * 0.85;
            }
            Sound::Nom => {
                // "nom nom nom": three soft nasal notes stepping down.
                v.wave = Wave::Triangle;
                v.hz = (hz * 0.9).clamp(250.0, 900.0);
                v.notes = vec![1.12, 1.0, 0.9];
                v.glide = 1.1;
                v.duration = 0.06;
                v.gap = 0.05;
                v.attack = 0.1;
                v.vibrato = 0.0;
                v.tremolo = 0.0;
                v.warmth = 0.4;
                v.nasal = 0.4;
                v.babble = 0.04;
                v.finale = 1.0;
                v.echo = 0.2;
                v.level = level * 0.65;
            }
            Sound::Cheer => {
                // "ba-ba-ba-BAAA!": three quick ones and a long one up top, with some babble.
                v.hz = (hz * 1.05).min(1000.0);
                v.notes = vec![1.0, 1.0, 1.12, 1.5];
                v.glide = 0.9;
                v.duration = 0.075;
                v.gap = 0.025;
                v.finale = 3.5;
                v.attack = 0.04;
                v.vibrato = 0.04;
                v.vibrato_hz = 6.5;
                v.tremolo = 0.0;
                v.warmth = 0.3;
                v.nasal = 0.35;
                v.babble = 0.08;
                v.echo = 0.4;
                v.level = level * 0.85;
            }
            Sound::Wake(WakeStyle::Grumpy) => {
                // "hmmph… bah": two low notes, the second lower, with a grumble in them.
                v.wave = Wave::Triangle;
                v.hz = (hz * 0.8).clamp(160.0, 700.0);
                v.notes = vec![1.0, 0.8];
                v.glide = 1.08;
                v.duration = 0.13;
                v.gap = 0.05;
                v.attack = 0.08;
                v.vibrato = 0.01;
                v.tremolo = 0.35;
                v.tremolo_hz = 24.0;
                v.warmth = 0.4;
                v.nasal = 0.35;
                v.babble = 0.0;
                v.finale = 1.0;
                v.echo = 0.2;
                v.level = level * 0.75;
            }
            Sound::Wake(WakeStyle::Startled) => {
                // "WHA?!": two quick notes up, with a wobble of alarm.
                v.hz = (hz * 1.15).min(1300.0);
                v.notes = vec![1.0, 1.4];
                v.glide = 0.85;
                v.duration = 0.08;
                v.gap = 0.02;
                v.attack = 0.03;
                v.vibrato = 0.0;
                v.vibrato_hz = 14.0;
                v.wobble = 0.06;
                v.tremolo = 0.0;
                v.warmth = 0.3;
                v.nasal = 0.3;
                v.babble = 0.0;
                v.finale = 1.0;
                v.echo = 0.3;
                v.level = level * 0.8;
            }
            Sound::Wake(WakeStyle::Groggy | WakeStyle::Gentle) => {
                // A yawn: one long note up and back down, slow to arrive.
                v.hz = (hz * 0.8).clamp(150.0, 800.0);
                v.notes = vec![1.0];
                v.glide = 0.75;
                v.arc = true;
                v.duration = 0.55;
                v.attack = 0.35;
                v.vibrato = 0.03;
                v.vibrato_hz = 4.0;
                v.tremolo = 0.0;
                v.warmth = 0.2;
                v.nasal = 0.15;
                v.babble = 0.0;
                v.finale = 1.0;
                v.echo = 0.35;
                v.level = level * 0.7;
            }
            Sound::Pop { up } => {
                // "bello!" on the way out; "poo-pa-ye" on the way backstage.
                v.hz = hz.min(900.0);
                v.notes = if up { vec![0.9, 1.4] } else { vec![1.1, 1.3, 0.8] };
                v.glide = if up { 0.9 } else { 1.05 };
                v.duration = 0.09;
                v.gap = 0.02;
                v.attack = 0.04;
                v.vibrato = 0.02;
                v.tremolo = 0.0;
                v.warmth = 0.25;
                v.nasal = 0.3;
                v.babble = 0.03;
                v.finale = 1.0;
                v.echo = 0.35;
                v.level = level * 0.7;
            }
        }
        v
    }
}

// MARK: Rendering

pub const SAMPLE_RATE: f64 = 44_100.0;
/// The loudest any single sound is allowed to be before the volume setting is applied.
pub const HEADROOM: f64 = 0.6;
/// How long the room rings after the last note.
const ROOM_TAIL: f64 = 0.28;
/// Fade at the very end, so the room's ring is cut off silently.
const FADE: f64 = 0.01;

impl Voice {
    /// One call, as mono samples in −1…1. `variant` picks one of a few takes, so the same pet
    /// saying the same thing twice does not sound like a sample being replayed; `muffled` is
    /// the pet being backstage, behind the content and the frosted glass.
    pub fn samples(&self, sound: Sound, variant: u64, muffled: bool) -> Vec<f32> {
        let v = self.shaped(sound);
        let sr = SAMPLE_RATE;
        // Each take has its own seed, so a variant is stable: rendered once, kept, reused.
        let mut rng = SplitMix64::new(variant.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);

        let notes: &[f64] = if v.notes.is_empty() { &[1.0] } else { &v.notes };
        let base_frames = ((v.duration * sr) as usize).max(1);
        let gap_frames = (v.gap * sr).max(0.0) as usize;
        let mut out: Vec<f32> = Vec::with_capacity(
            ((notes.len() * (base_frames + gap_frames)) as f64 * v.finale.max(1.0)) as usize + (ROOM_TAIL * sr) as usize,
        );

        // A pitch drift for the whole call, so it is a different take rather than a different pet.
        let drift = 1.0 + rng.range(-v.jitter, v.jitter);
        // The phase carries across notes so nothing restarts mid-cycle and clicks.
        let mut phase = 0.0f64;

        for (n, note) in notes.iter().enumerate() {
            let mut pitch = v.hz * note * drift;
            let mut glide = v.glide;
            let mut frames = base_frames;
            if v.babble > 0.0 {
                // Each syllable strays a little, and may slide in the other way.
                pitch *= 1.0 + rng.range(-v.babble, v.babble);
                if rng.range(0.0, 1.0) < 0.5 {
                    glide = 1.0 / glide;
                }
                frames = ((frames as f64 * (1.0 + rng.range(-1.2, 1.2) * v.babble)) as usize).max(1);
            }
            if n == notes.len() - 1 {
                frames = ((frames as f64 * v.finale) as usize).max(1);
            }
            for i in 0..frames {
                let t = i as f64 / sr;
                let u = i as f64 / frames as f64;

                // The slide into the note and, for an arc, out of it again.
                let shape = if v.arc { glide + (1.0 - glide) * (PI * u).sin() } else { glide + (1.0 - glide) * u };
                let mut f = pitch * shape;
                let depth = v.vibrato + v.wobble * (-6.0 * u).exp();
                if depth > 0.0 {
                    f *= 1.0 + depth * (2.0 * PI * v.vibrato_hz * t).sin();
                }
                // Never ask for a pitch that cannot be drawn.
                f = f.min(sr / 2.2);
                phase += 2.0 * PI * f / sr;

                let mut s = wave(v.wave, phase);
                if v.warmth > 0.0 || v.nasal > 0.0 {
                    s = (s + wave(v.wave, phase * 2.0) * v.warmth + wave(v.wave, phase * 3.0) * v.nasal) / (1.0 + v.warmth + v.nasal);
                }

                let mut amp = envelope(u, v.attack);
                if v.tremolo > 0.0 {
                    amp *= 1.0 - v.tremolo * (0.5 - 0.5 * (2.0 * PI * v.tremolo_hz * t).cos());
                }
                out.push((s * amp) as f32);
            }
            if n < notes.len() - 1 {
                out.resize(out.len() + gap_frames, 0.0);
            }
        }

        room(&mut out, v.echo);
        // Normalise rather than hand-tune a gain for each of twelve voices: the recipe decides
        // the shape, `level` decides how loud it sits next to the others.
        normalise(&mut out, (v.level * HEADROOM) as f32);
        if muffled {
            muffle(&mut out);
        }
        fade_out(&mut out);
        out
    }
}

fn wave(kind: Wave, phase: f64) -> f64 {
    match kind {
        Wave::Sine => phase.sin(),
        Wave::Triangle => 2.0 / PI * phase.sin().asin(),
    }
}

/// Rise over the attack, then ring down, reaching exactly zero at the end so a note never
/// stops mid-air.
fn envelope(u: f64, attack: f64) -> f64 {
    let a = attack.clamp(0.002, 0.9);
    if u < a {
        return u / a;
    }
    let f = (u - a) / (1.0 - a);
    (-4.0 * f).exp() * (1.0 - f)
}

/// A small room: two short echoes feeding back on themselves, each a little darker every
/// time round. Appends the tail the room needs to ring out.
fn room(samples: &mut Vec<f32>, amount: f64) {
    if amount <= 0.0 {
        return;
    }
    samples.resize(samples.len() + (ROOM_TAIL * SAMPLE_RATE) as usize, 0.0);
    let taps = [((0.031 * SAMPLE_RATE) as usize, 0.42f32), ((0.053 * SAMPLE_RATE) as usize, 0.38f32)];
    let dark = (2.0 * PI * 2500.0 / SAMPLE_RATE).min(1.0) as f32;
    let mut wet = vec![0.0f32; samples.len()];
    for (delay, feedback) in taps {
        let mut line = vec![0.0f32; samples.len()];
        let mut tone = 0.0f32;
        for i in 0..samples.len() {
            let back = if i >= delay { line[i - delay] } else { 0.0 };
            tone += dark * (back - tone);
            line[i] = samples[i] + tone * feedback;
            wet[i] += tone * feedback;
        }
    }
    let mix = amount as f32 * 0.7;
    for (sample, wet) in samples.iter_mut().zip(wet) {
        *sample += wet * mix;
    }
}

fn normalise(samples: &mut [f32], peak: f32) {
    let loudest = samples.iter().fold(0.0f32, |loudest, sample| loudest.max(sample.abs()));
    if loudest <= 0.0001 {
        return;
    }
    let gain = peak / loudest;
    for sample in samples {
        *sample *= gain;
    }
}

/// Behind the glass: the top taken off it, and quieter.
fn muffle(samples: &mut [f32]) {
    let k = (2.0 * PI * 700.0 / SAMPLE_RATE).min(1.0) as f32;
    let mut z = 0.0f32;
    for sample in samples {
        z += k * (*sample - z);
        *sample = z * 0.5;
    }
}

fn fade_out(samples: &mut [f32]) {
    let n = ((FADE * SAMPLE_RATE) as usize).min(samples.len() / 4);
    let count = samples.len();
    for i in 0..n {
        samples[count - 1 - i] *= i as f32 / n as f32;
    }
}

// MARK: What is let through

/// Takes rendered per sound, picked between at random so a call is never a replayed sample.
pub const VARIANTS: usize = 3;
/// The shortest gap between any two sounds. Two pets talking over each other is noise.
pub const MINIMUM_GAP: f64 = 0.09;
/// Output voices. Enough that a chorus overlaps; few enough to be free when idle.
pub const VOICES: usize = 6;

/// One sound on its way to the output: the samples, where across the window, how loud.
#[derive(Debug, Clone)]
pub struct Playing {
    pub samples: Arc<Vec<f32>>,
    /// Kept in from the hard edges: a pet at the window's side is still in the room.
    pub pan: f32,
    pub volume: f32,
    /// Which of the output voices takes it, round robin.
    pub voice: usize,
}

impl Playing {
    /// The sound as a file's bytes: 16-bit stereo PCM in a WAV wrapper, the pet's place across
    /// the window and the volume already in the samples (equal power, so a pet walking across
    /// is no louder in the middle).
    pub fn wav(&self) -> Vec<u8> {
        let angle = (self.pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
        let (left, right) = (angle.cos() * self.volume, angle.sin() * self.volume);
        let bytes = (self.samples.len() * 4) as u32;
        let rate = SAMPLE_RATE as u32;
        let mut data = Vec::with_capacity(44 + bytes as usize);
        data.extend(b"RIFF");
        data.extend((36 + bytes).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(rate.to_le_bytes());
        data.extend((rate * 4).to_le_bytes());
        data.extend(4u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend(bytes.to_le_bytes());
        for sample in self.samples.iter() {
            for gain in [left, right] {
                data.extend((((sample * gain).clamp(-1.0, 1.0) * 32_767.0).round() as i16).to_le_bytes());
            }
        }
        data
    }
}

/// Decides what is heard. The rules that keep the pets a pleasure rather than a nuisance:
///  - silent when switched off and at zero volume;
///  - nothing while the app is not the active one: the pets live in the window, and you are
///    somewhere else;
///  - a floor between any two sounds, and a cooldown per sound, so a stuck pet cannot chatter;
///  - a take is rendered the first time it is wanted and kept; switching the sounds off lets
///    them all go.
pub struct Gate {
    enabled: bool,
    volume: f32,
    takes: HashMap<(String, Sound, bool, usize), Arc<Vec<f32>>>,
    last_heard: HashMap<(String, Sound), f64>,
    last_anything: f64,
    next_voice: usize,
    /// Its own generator: which take is heard is never the pets' business.
    rng: SplitMix64,
}

impl Gate {
    pub fn new(seed: u64) -> Gate {
        Gate {
            enabled: false,
            volume: 0.45,
            takes: HashMap::new(),
            last_heard: HashMap::new(),
            last_anything: f64::NEG_INFINITY,
            next_voice: 0,
            rng: SplitMix64::new(seed),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Follows the settings. True when the sounds were just switched off: the output is to be
    /// given back, and the next cue builds it again.
    pub fn configure(&mut self, settings: &Settings) -> bool {
        self.volume = settings.volume.clamp(0.0, 1.0) as f32;
        let wanted = settings.audible();
        if wanted == self.enabled {
            return false;
        }
        self.enabled = wanted;
        if !wanted {
            self.takes.clear();
            self.next_voice = 0;
        }
        !wanted
    }

    /// One cue whose delay has run out, at `clock` seconds on a steady clock: what to play, or
    /// nothing when it would be rude or redundant. A cue with a delay is held back by the
    /// caller and handed in when it is due.
    pub fn admit(&mut self, cue: &SoundCue, app_active: bool, clock: f64) -> Option<Playing> {
        if !self.enabled || self.volume <= 0.0 || !app_active {
            return None;
        }
        if clock - self.last_anything < MINIMUM_GAP {
            return None;
        }
        let species = cue.species.unwrap_or("").to_string();
        let recent = (species.clone(), cue.sound);
        if self.last_heard.get(&recent).is_some_and(|last| clock - last < cue.sound.cooldown()) {
            return None;
        }
        let variant = self.rng.below(VARIANTS);
        let samples = self
            .takes
            .entry((species.clone(), cue.sound, cue.muffled, variant))
            .or_insert_with(|| {
                let voice = if species.is_empty() { Voice::treat_drop() } else { Voice::of(&species) };
                Arc::new(voice.samples(cue.sound, variant as u64, cue.muffled))
            })
            .clone();
        if samples.is_empty() {
            return None;
        }
        self.last_anything = clock;
        self.last_heard.insert(recent, clock);
        let voice = self.next_voice % VOICES;
        self.next_voice = (self.next_voice + 1) % VOICES;
        Some(Playing { samples, pan: cue.pan.clamp(-0.85, 0.85), volume: self.volume, voice })
    }

    /// What one pet sounds like, on demand: the button beside a pet in its room and on the
    /// shelf. Answers the only question a list of names cannot.
    pub fn preview(&mut self, species: &'static str, app_active: bool, clock: f64) -> Option<Playing> {
        self.admit(&SoundCue { species: Some(species), sound: Sound::Chirp, muffled: false, pan: 0.0, delay: 0.0 }, app_active, clock)
    }

    pub fn takes_kept(&self) -> usize {
        self.takes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pets::CATALOG;

    #[test]
    fn a_sound_is_written_as_stereo_with_its_place_and_its_volume_in_the_samples() {
        let playing = |pan: f32, volume: f32| Playing { samples: Arc::new(vec![1.0, -1.0, 0.5]), pan, volume, voice: 0 };
        let pair = |data: &[u8], frame: usize| {
            let at = 44 + frame * 4;
            (i16::from_le_bytes([data[at], data[at + 1]]), i16::from_le_bytes([data[at + 2], data[at + 3]]))
        };
        let middle = playing(0.0, 1.0).wav();
        assert_eq!(middle.len(), 44 + 3 * 4);
        assert_eq!((&middle[0..4], &middle[8..12], u16::from_le_bytes([middle[22], middle[23]])), (&b"RIFF"[..], &b"WAVE"[..], 2));
        let (left, right) = pair(&middle, 0);
        assert_eq!(left, right);
        assert!((left as f32 - 32_767.0 * std::f32::consts::FRAC_1_SQRT_2).abs() < 2.0, "{left}");
        // Hard left is all in the left ear; half as loud is half the samples.
        assert_eq!(pair(&playing(-1.0, 1.0).wav(), 0), (32_767, 0));
        assert_eq!(pair(&playing(-1.0, 0.5).wav(), 1).0, -16_384);
    }

    const SOUNDS: [Sound; 11] = [
        Sound::Chirp,
        Sound::Happy,
        Sound::Startle,
        Sound::Nom,
        Sound::Wake(WakeStyle::Grumpy),
        Sound::Wake(WakeStyle::Startled),
        Sound::Wake(WakeStyle::Groggy),
        Sound::Cheer,
        Sound::Pop { up: true },
        Sound::Pop { up: false },
        Sound::TreatDrop,
    ];

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn every_pet_has_a_voice_of_its_own() {
        let mut heard: Vec<Voice> = Vec::new();
        for species in &CATALOG {
            let voice = Voice::of(species.id);
            assert_ne!(voice, Voice::fallback(), "{} has a voice of its own", species.name);
            assert!(!heard.contains(&voice), "{} does not sound like someone else", species.name);
            assert!(voice.hz > 0.0 && voice.duration > 0.0 && !voice.notes.is_empty() && voice.level > 0.0 && voice.level <= 1.0);
            heard.push(voice);
        }
        assert_eq!(Voice::of("unicorn"), Voice::fallback(), "a pet added without a voice gets a plain one rather than silence");
    }

    /// Cute lives in a register: nothing rumbles, nothing shrieks, whatever the pet is doing.
    #[test]
    fn everything_sits_where_something_small_would() {
        for species in &CATALOG {
            let voice = Voice::of(species.id);
            for sound in SOUNDS {
                let v = voice.shaped(sound);
                // Babble may slide a syllable the other way and stray a little in pitch.
                let slide = if v.babble > 0.0 { v.glide.max(1.0 / v.glide) } else { v.glide };
                let low = v.notes.iter().copied().fold(f64::INFINITY, f64::min);
                let high = v.notes.iter().copied().fold(0.0, f64::max);
                let lowest = v.hz * low * slide.min(1.0 / slide).min(1.0) * (1.0 - v.babble);
                let highest = v.hz * high * slide.max(1.0) * (1.0 + v.vibrato + v.wobble + v.babble);
                assert!(lowest >= 120.0, "{} {sound:?} never rumbles: {lowest}", species.name);
                assert!(highest <= 3200.0, "{} {sound:?} never shrieks: {highest}", species.name);
            }
        }
    }

    #[test]
    fn every_sound_is_audible_and_clean() {
        for species in &CATALOG {
            let voice = Voice::of(species.id);
            for sound in SOUNDS {
                let what = format!("{} {sound:?}", species.name);
                let samples = voice.samples(sound, 0, false);
                assert!(!samples.is_empty(), "{what} makes a sound");
                assert!(samples.iter().all(|sample| sample.is_finite()), "{what} is all real numbers");
                let peak = peak(&samples);
                assert!(peak > 0.05 && peak < 1.0, "{what} can be heard and never clips: {peak}");
                // Normalised to the voice's own level, so no pet is twice as loud as another
                // because its recipe happened to add up higher.
                assert!((peak as f64 - voice.shaped(sound).level * HEADROOM).abs() < 0.02, "{what} sits where its level puts it");
                assert!(samples[0].abs() < 0.0001, "{what} starts from silence");
                assert!(samples[samples.len() - 1].abs() < 0.0001, "{what} ends in silence");
            }
        }
    }

    #[test]
    fn the_same_call_is_never_quite_the_same_twice() {
        let voice = Voice::of("duck");
        let takes: Vec<Vec<f32>> = (0..3).map(|variant| voice.samples(Sound::Chirp, variant, false)).collect();
        assert_eq!(takes[0], voice.samples(Sound::Chirp, 0, false), "a take is stable, so it can be rendered once and kept");
        assert_ne!(takes[0], takes[1], "and the next one is a different take");
        assert_ne!(takes[1], takes[2]);
    }

    #[test]
    fn backstage_is_heard_through_the_glass() {
        for species in &CATALOG {
            let voice = Voice::of(species.id);
            let out = voice.samples(Sound::Chirp, 0, false);
            let behind = voice.samples(Sound::Chirp, 0, true);
            assert_eq!(out.len(), behind.len(), "{} takes as long to say it either way", species.name);
            assert!(peak(&behind) < peak(&out), "{} is quieter backstage", species.name);
        }
    }

    #[test]
    fn the_gestures_are_shared_and_the_voices_are_not() {
        // Being petted is the same happy run for everyone, sung in each pet's own register;
        // the chirp is the one thing that is that pet's alone.
        let (frog, bat) = (Voice::of("frog"), Voice::of("bat"));
        assert_eq!(frog.shaped(Sound::Happy).notes, bat.shaped(Sound::Happy).notes);
        assert!(frog.shaped(Sound::Happy).hz < bat.shaped(Sound::Happy).hz);
        assert_ne!(frog.shaped(Sound::Chirp), bat.shaped(Sound::Chirp));
        assert_eq!(frog.shaped(Sound::Chirp), frog);
        assert!(frog.shaped(Sound::Startle).glide < 1.0, "\"WHAAA?!\" scoops up");
        let (up, down) = (frog.shaped(Sound::Pop { up: true }).notes, frog.shaped(Sound::Pop { up: false }).notes);
        assert!(up.last() > up.first(), "bello! goes up");
        assert!(down.last() < down.first(), "poopaye goes down");
        let cheer = frog.shaped(Sound::Cheer);
        assert!(cheer.finale > 2.0, "ba-ba-ba-BAAA holds the last one");
        assert!(cheer.babble > 0.0, "and no two cheers babble alike");
        assert_ne!(frog.samples(Sound::Cheer, 0, false), frog.samples(Sound::Cheer, 1, false));
        // Being woken sounds like the pet takes it: a grumble goes down, a yelp goes up, a yawn arcs.
        assert!(*frog.shaped(Sound::Wake(WakeStyle::Grumpy)).notes.last().unwrap() < 1.0);
        assert!(*bat.shaped(Sound::Wake(WakeStyle::Startled)).notes.last().unwrap() > 1.0);
        assert!(Voice::of("snail").shaped(Sound::Wake(WakeStyle::Groggy)).arc);
        assert_eq!(frog.shaped(Sound::TreatDrop), Voice::treat_drop(), "the cookie landing is the room's sound, whoever is asked");
    }

    fn cue(species: &'static str, sound: Sound) -> SoundCue {
        SoundCue { species: Some(species), sound, muffled: false, pan: 0.0, delay: 0.0 }
    }

    #[test]
    fn the_gate_keeps_the_pets_a_pleasure() {
        let mut settings = Settings::default();
        let mut gate = Gate::new(3);
        assert!(!gate.configure(&settings));
        assert!(gate.admit(&cue("duck", Sound::Chirp), true, 10.0).is_none(), "nobody adopted, nothing heard");

        settings.adopt("duck", true);
        assert!(!gate.configure(&settings) && gate.enabled());
        assert!(gate.admit(&cue("duck", Sound::Chirp), false, 10.0).is_none(), "in another app, they keep it down");
        let first = gate.admit(&cue("duck", Sound::Chirp), true, 10.0).expect("heard");
        assert_eq!((first.volume, first.voice), (0.45, 0));
        assert!(!first.samples.is_empty());

        // A floor between any two sounds, and a cooldown per sound.
        assert!(gate.admit(&cue("frog", Sound::Chirp), true, 10.05).is_none(), "two pets talking over each other is noise");
        assert!(gate.admit(&cue("duck", Sound::Chirp), true, 10.2).is_none(), "the same call waits its cooldown");
        assert_eq!(gate.admit(&cue("frog", Sound::Chirp), true, 10.2).unwrap().voice, 1, "another pet may answer");
        assert!(gate.admit(&cue("duck", Sound::Chirp), true, 10.3).is_some());
        assert!(gate.admit(&cue("duck", Sound::Happy), true, 10.4).is_some());
        assert!(gate.admit(&cue("duck", Sound::Happy), true, 12.0).is_none(), "pleased again only after a while");
        assert!(gate.admit(&cue("duck", Sound::Happy), true, 13.0).is_some());

        // Kept in from the hard edges, and the room's sound needs no pet.
        let edge = gate.admit(&SoundCue { pan: 1.0, ..cue("frog", Sound::Startle) }, true, 20.0).unwrap();
        assert_eq!(edge.pan, 0.85);
        assert!(gate
            .admit(&SoundCue { species: None, sound: Sound::TreatDrop, muffled: false, pan: -1.0, delay: 0.0 }, true, 21.0)
            .is_some());
        assert!(gate.preview("bat", true, 22.0).is_some());

        // A take is rendered once: the same one comes back as the same buffer.
        let kept = gate.takes_kept();
        let mut again = Vec::new();
        for turn in 0..12 {
            again.push(gate.admit(&cue("cat", Sound::Chirp), true, 30.0 + turn as f64).unwrap().samples);
        }
        assert!(gate.takes_kept() - kept <= VARIANTS && gate.takes_kept() - kept >= 2, "a few takes, not twelve");
        assert!(again.iter().skip(1).any(|take| Arc::ptr_eq(take, &again[0])));
        assert!((0..12)
            .map(|turn| gate.admit(&cue("cat", Sound::Nom), true, 50.0 + turn as f64).unwrap().voice)
            .all(|voice| voice < VOICES));

        // Turned down to nothing or switched off: silent, and the takes are let go.
        settings.volume = 0.0;
        assert!(gate.configure(&settings), "the output is given back");
        assert_eq!(gate.takes_kept(), 0);
        assert!(gate.admit(&cue("duck", Sound::Chirp), true, 90.0).is_none());
        settings.set_sounds(true);
        assert!(!gate.configure(&settings));
        assert_eq!(gate.admit(&cue("duck", Sound::Chirp), true, 91.0).unwrap().voice, 0);
        settings.set_sounds(false);
        assert!(gate.configure(&settings));
        assert!(!gate.configure(&settings), "only the once");
    }
}
