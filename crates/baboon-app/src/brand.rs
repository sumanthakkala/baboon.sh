//! The coding agents' own marks — Anthropic's starburst for Claude Code, OpenAI's knot for
//! Codex — drawn from their SVG outlines so they scale to any size and take any
//! colour; Droid wears a chip and Crush a heart with a bolt through it.
//! While an agent works its mark moves the way the CLI's own spinner does: Claude's starburst
//! turns and breathes, Codex's knot turns, Droid's chip and Crush's heart dim and brighten —
//! read from the one motion clock, so only while the window is in use and never under Reduce
//! Motion.
//!
//! Outlines from Simple Icons (CC0); the marks themselves belong to their owners.

use crate::glyphs::{Pen, Shape};
use crate::motion::Motion;
use crate::theme::pt;
use baboon_core::process::Provider;
use gpui::{canvas, div, prelude::*, Div, Hsla};
use std::sync::OnceLock;

const CLAUDE: &str = "m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z";
const OPENAI: &str = "M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z";
/// A heart with a bolt cut through it, in the same 24-point box.
const HEART: &str = "M12 21.35l-1.45-1.32C5.4 15.36 2 12.28 2 8.5 2 5.42 4.42 3 7.5 3c1.74 0 3.41.81 4.5 2.09C13.09 3.81 14.76 3 16.5 3 19.58 3 22 5.42 22 8.5c0 3.78-3.4 6.86-8.55 11.54L12 21.35zM13.2 6.2 9 12.6h2.9l-1.1 4.9 4.2-6.6h-2.9l1.1-4.7z";
/// A chip: a die with its pins, and a hole in the middle.
const CHIP: &str = "M7 5h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM9.5 9.5v5h5v-5zM9 1.5h1.6V5H9zM13.4 1.5H15V5h-1.6zM9 19h1.6v3.5H9zM13.4 19H15v3.5h-1.6zM1.5 9H5v1.6H1.5zM1.5 13.4H5V15H1.5zM19 9h3.5v1.6H19zM19 13.4h3.5V15H19z";

fn parsed(which: usize) -> &'static Shape {
    static SHAPES: OnceLock<[Shape; 4]> = OnceLock::new();
    &SHAPES.get_or_init(|| [svg(CLAUDE), svg(OPENAI), svg(HEART), svg(CHIP)])[which]
}

/// A provider's outline in its 24-point box.
pub fn outline(provider: Provider) -> &'static Shape {
    parsed(match provider {
        Provider::ClaudeCode => 0,
        Provider::Codex => 1,
        Provider::Crush => 2,
        Provider::Droid => 3,
    })
}

/// A provider's mark in its colour filling most of a `size`-point box, the same everywhere a
/// session or a provider is listed. `working`, it moves (by `motion`; none, it is still).
pub fn mark(provider: Provider, size: f32, working: bool, motion: Option<&Motion>, tint: Hsla) -> Div {
    let motion = motion.filter(|_| working);
    let moving = motion.is_some_and(Motion::moving);
    let now = motion.map_or(0.0, Motion::now) as f32;
    let (spin, breath, fade) = match provider {
        Provider::ClaudeCode => (9.0, 0.82, 0.7),
        Provider::Codex => (6.0, 0.92, 0.7),
        Provider::Droid | Provider::Crush => (0.0, 1.0, 0.6),
    };
    let half = if provider == Provider::ClaudeCode { 1.1 } else { 1.4 };
    let (turn, scale, alpha) = if moving {
        let cycle = (now / half) % 2.0;
        let t = if cycle < 1.0 { cycle } else { 2.0 - cycle };
        let eased = 0.5 - 0.5 * (t * std::f32::consts::PI).cos();
        let turn = if spin > 0.0 { (now / spin).fract() * std::f32::consts::TAU } else { 0.0 };
        (turn, 1.0 - (1.0 - breath) * eased, 1.0 - (1.0 - fade) * eased)
    } else {
        (0.0, 1.0, 1.0)
    };
    div().flex().flex_none().items_center().justify_center().size(pt(size)).child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let mut pen = Pen::new(window, bounds, 1.0);
                pen.scale(1.0 / 24.0, 1.0 / 24.0);
                pen.translate(12.0, 12.0);
                pen.rotate(turn);
                pen.scale(scale, scale);
                pen.translate(-12.0, -12.0);
                pen.alpha = alpha;
                pen.fill_joined(tint, outline(provider));
            },
        )
        .size(pt(size * 0.8)),
    )
}

/// SVG path data — `M L H V C S Q T A Z`, absolute and relative, with implicit repeats and
/// numbers run together the way minified paths write them — as a `Shape`. Enough for icon
/// outlines; not a full SVG renderer.
pub fn svg(data: &str) -> Shape {
    let mut shape = Shape::new();
    let mut reader = Reader { bytes: data.as_bytes(), at: 0 };
    let (mut current, mut start) = ((0.0_f32, 0.0_f32), (0.0_f32, 0.0_f32));
    let mut last_control: Option<(f32, f32)> = None;
    let mut command = b'M';
    loop {
        reader.skip();
        let Some(&next) = reader.bytes.get(reader.at) else { break };
        if next.is_ascii_alphabetic() {
            command = next;
            reader.at += 1;
        } else if command == b'M' {
            command = b'L';
        } else if command == b'm' {
            command = b'l';
        }
        let relative = command.is_ascii_lowercase();
        let upper = command.to_ascii_uppercase();
        let point = |reader: &mut Reader, current: (f32, f32)| -> Option<(f32, f32)> {
            let (x, y) = (reader.number()?, reader.number()?);
            Some(if relative { (current.0 + x, current.1 + y) } else { (x, y) })
        };
        let reflected = |current: (f32, f32), last: Option<(f32, f32)>| match last {
            Some(c) => (2.0 * current.0 - c.0, 2.0 * current.1 - c.1),
            None => current,
        };
        match upper {
            b'Z' => {
                shape = shape.close();
                current = start;
                last_control = None;
                // A number straight after Z belongs to no command: stop rather than loop.
                reader.skip();
                if reader.bytes.get(reader.at).is_some_and(|b| !b.is_ascii_alphabetic()) {
                    break;
                }
                continue;
            }
            b'M' => {
                let Some(p) = point(&mut reader, current) else { break };
                shape = shape.move_to(p.0, p.1);
                (current, start, last_control) = (p, p, None);
            }
            b'L' => {
                let Some(p) = point(&mut reader, current) else { break };
                shape = shape.line_to(p.0, p.1);
                (current, last_control) = (p, None);
            }
            b'H' => {
                let Some(x) = reader.number() else { break };
                current.0 = if relative { current.0 + x } else { x };
                shape = shape.line_to(current.0, current.1);
                last_control = None;
            }
            b'V' => {
                let Some(y) = reader.number() else { break };
                current.1 = if relative { current.1 + y } else { y };
                shape = shape.line_to(current.0, current.1);
                last_control = None;
            }
            b'C' => {
                let (Some(c1), Some(c2), Some(p)) = (point(&mut reader, current), point(&mut reader, current), point(&mut reader, current))
                else {
                    break;
                };
                shape = shape.cubic_to(p.0, p.1, c1, c2);
                (current, last_control) = (p, Some(c2));
            }
            b'S' => {
                let c1 = reflected(current, last_control);
                let (Some(c2), Some(p)) = (point(&mut reader, current), point(&mut reader, current)) else { break };
                shape = shape.cubic_to(p.0, p.1, c1, c2);
                (current, last_control) = (p, Some(c2));
            }
            b'Q' => {
                let (Some(c), Some(p)) = (point(&mut reader, current), point(&mut reader, current)) else { break };
                shape = shape.quad_to(p.0, p.1, c.0, c.1);
                (current, last_control) = (p, Some(c));
            }
            b'T' => {
                let c = reflected(current, last_control);
                let Some(p) = point(&mut reader, current) else { break };
                shape = shape.quad_to(p.0, p.1, c.0, c.1);
                (current, last_control) = (p, Some(c));
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rotation)) = (reader.number(), reader.number(), reader.number()) else { break };
                let (Some(large), Some(sweep)) = (reader.flag(), reader.flag()) else { break };
                let Some(p) = point(&mut reader, current) else { break };
                shape = shape.arc_to(p.0, p.1, rx.abs(), ry.abs(), rotation, large, sweep);
                (current, last_control) = (p, None);
            }
            _ => break,
        }
    }
    shape
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn skip(&mut self) {
        while self.bytes.get(self.at).is_some_and(|b| b.is_ascii_whitespace() || *b == b',') {
            self.at += 1;
        }
    }

    /// A number: a sign, digits, one point, an exponent; ".5.5" is two numbers.
    fn number(&mut self) -> Option<f32> {
        self.skip();
        let begin = self.at;
        let mut seen_point = false;
        let mut seen_digit = false;
        if matches!(self.bytes.get(self.at), Some(b'-' | b'+')) {
            self.at += 1;
        }
        while let Some(&b) = self.bytes.get(self.at) {
            match b {
                b'0'..=b'9' => seen_digit = true,
                b'.' if !seen_point => seen_point = true,
                b'e' | b'E' if seen_digit => {
                    self.at += 1;
                    if matches!(self.bytes.get(self.at), Some(b'-' | b'+')) {
                        self.at += 1;
                    }
                    continue;
                }
                _ => break,
            }
            self.at += 1;
        }
        if !seen_digit {
            self.at = begin;
            return None;
        }
        std::str::from_utf8(&self.bytes[begin..self.at]).ok()?.parse().ok()
    }

    /// An arc's flag: a single 0 or 1, which minified paths run into what follows.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let flag = match self.bytes.get(self.at)? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.at += 1;
        Some(flag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minified_path_data_reads_as_its_commands() {
        let mut reader = Reader { bytes: b"-.5.5-1e2,3", at: 0 };
        assert_eq!((reader.number(), reader.number(), reader.number(), reader.number()), (Some(-0.5), Some(0.5), Some(-100.0), Some(3.0)));
        let mut flags = Reader { bytes: b"0 011.5 2", at: 0 };
        assert_eq!((flags.flag(), flags.flag(), flags.flag(), flags.number()), (Some(false), Some(false), Some(true), Some(1.5)));
        // Every mark parses whole: the end of each outline lands back near where it began.
        for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Crush, Provider::Droid] {
            let shape = outline(provider);
            assert!(shape.len() > 10, "{provider:?} has an outline");
            let (min, max) = shape.extent();
            assert!(min.0 >= -0.5 && min.1 >= -0.5 && max.0 <= 24.5 && max.1 <= 24.5, "{provider:?} fits its box: {min:?} {max:?}");
        }
    }
}
