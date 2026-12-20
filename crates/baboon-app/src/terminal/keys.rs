//! A key press as the bytes a program in a terminal expects.

/// The modifier keys held with a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Held {
    /// xterm's number for a set of modifiers: 1 plus shift 1, alt 2, control 4.
    fn parameter(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.control as u8
    }

    fn any(self) -> bool {
        self.control || self.alt || self.shift
    }
}

/// The bytes for a key. `key` is the key's name ("a", "enter", "up"), `typed` what the
/// press would type, `application_cursor` whether the program asked for application cursor
/// keys. `None` is a key a terminal has no bytes for.
/// The bytes a ⌘-key stands for at a line editor — zsh's, Claude Code's input box, Codex's —
/// or none for one that is not line editing. ⌘ alone: with another modifier the key is
/// someone else's.
pub fn command(key: &str, held: Held) -> Option<&'static [u8]> {
    if held.control || held.alt || held.shift {
        return None;
    }
    match key {
        // ⌘⌫: kill the line (^U).
        "backspace" => Some(b"\x15"),
        // ⌘⌦: kill to the end of the line (^K).
        "delete" => Some(b"\x0b"),
        // ⌘←: start of the line (^A).
        "left" => Some(b"\x01"),
        // ⌘→: end of the line (^E).
        "right" => Some(b"\x05"),
        _ => None,
    }
}

pub fn encode(key: &str, typed: Option<&str>, held: Held, application_cursor: bool) -> Option<Vec<u8>> {
    let escape = |rest: &str| Some(format!("\x1b{rest}").into_bytes());
    // Arrows, Home and End: `ESC [ A`, `ESC O A` in application mode, `ESC [ 1 ; m A` with modifiers.
    let cursor = |letter: char| {
        if held.any() {
            escape(&format!("[1;{}{letter}", held.parameter()))
        } else if application_cursor {
            escape(&format!("O{letter}"))
        } else {
            escape(&format!("[{letter}"))
        }
    };
    // The numbered keys: `ESC [ n ~`, `ESC [ n ; m ~` with modifiers.
    let numbered = |number: u8| {
        if held.any() {
            escape(&format!("[{number};{}~", held.parameter()))
        } else {
            escape(&format!("[{number}~"))
        }
    };
    match key {
        "enter" => Some(if held.alt || held.shift { b"\x1b\r".to_vec() } else { b"\r".to_vec() }),
        "backspace" => Some(if held.alt {
            b"\x1b\x7f".to_vec()
        } else if held.control {
            vec![0x08]
        } else {
            vec![0x7f]
        }),
        "tab" => Some(if held.shift { b"\x1b[Z".to_vec() } else { b"\t".to_vec() }),
        "escape" => Some(vec![0x1b]),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" if held.alt && !held.control && !held.shift => escape("f"),
        "left" if held.alt && !held.control && !held.shift => escape("b"),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => numbered(2),
        "delete" => numbered(3),
        "pageup" => numbered(5),
        "pagedown" => numbered(6),
        "f1" | "f2" | "f3" | "f4" => {
            let letter = (b'P' + key.as_bytes()[1] - b'1') as char;
            if held.any() {
                escape(&format!("[1;{}{letter}", held.parameter()))
            } else {
                escape(&format!("O{letter}"))
            }
        }
        "f5" => numbered(15),
        "f6" => numbered(17),
        "f7" => numbered(18),
        "f8" => numbered(19),
        "f9" => numbered(20),
        "f10" => numbered(21),
        "f11" => numbered(23),
        "f12" => numbered(24),
        "space" if held.control => Some(vec![0]),
        _ => {
            let mut characters = key.chars();
            let single = characters.next().filter(|_| characters.next().is_none());
            if held.control {
                // Control with a letter or one of `@ [ \ ] ^ _ ?` is that character's control code.
                let code = match single? {
                    letter @ 'a'..='z' => letter as u8 - b'a' + 1,
                    '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '-' | '7' | '/' => 0x1f,
                    '?' | '8' => 0x7f,
                    _ => return None,
                };
                return Some(if held.alt { vec![0x1b, code] } else { vec![code] });
            }
            if held.alt {
                // Option is Meta, as a terminal's users expect: the key itself after an escape.
                let text = if key == "space" {
                    " ".to_string()
                } else {
                    single.map(|character| if held.shift { character.to_uppercase().to_string() } else { character.to_string() })?
                };
                return escape(&text);
            }
            // What the press types; a press that reports no text is still its key.
            let text = typed.map(str::to_string).or_else(|| (key == "space").then(|| " ".to_string())).or_else(|| {
                single.map(|character| if held.shift { character.to_uppercase().to_string() } else { character.to_string() })
            })?;
            (!text.is_empty()).then(|| text.into_bytes())
        }
    }
}

/// A mouse press, release or wheel turn as an SGR report: `ESC [ < button ; column ; row M`
/// (`m` for a release), both counted from one.
pub fn mouse_report(button: u8, column: usize, row: usize, held: Held, pressed: bool) -> Vec<u8> {
    let code = button + 4 * held.shift as u8 + 8 * held.alt as u8 + 16 * held.control as u8;
    format!("\x1b[<{code};{};{}{}", column + 1, row + 1, if pressed { 'M' } else { 'm' }).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Held = Held { control: false, alt: false, shift: false };

    #[test]
    fn command_keys_edit_the_line_and_nothing_else() {
        assert_eq!(command("backspace", NONE), Some(&[0x15][..]));
        assert_eq!(command("delete", NONE), Some(&[0x0b][..]));
        assert_eq!(command("left", NONE), Some(&[0x01][..]));
        assert_eq!(command("right", NONE), Some(&[0x05][..]));
        // Not line editing: the menu's, or nobody's.
        assert_eq!(command("up", NONE), None);
        assert_eq!(command("w", NONE), None);
        assert_eq!((command("c", NONE), command("v", NONE)), (None, None), "⌘C copies and ⌘V pastes: the menu's");
        assert_eq!(command("backspace", SHIFT), None);
        // With another modifier the key is not this one.
        assert_eq!(command("left", Held { shift: true, ..NONE }), None);
        assert_eq!(command("backspace", Held { alt: true, ..NONE }), None);
    }
    const CONTROL: Held = Held { control: true, alt: false, shift: false };
    const ALT: Held = Held { control: false, alt: true, shift: false };
    const SHIFT: Held = Held { control: false, alt: false, shift: true };

    fn bytes(key: &str, typed: Option<&str>, held: Held) -> Option<String> {
        encode(key, typed, held, false).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn typing_and_the_editing_keys() {
        assert_eq!(bytes("a", Some("a"), NONE).as_deref(), Some("a"));
        assert_eq!(bytes("a", Some("A"), SHIFT).as_deref(), Some("A"));
        assert_eq!(bytes("space", Some(" "), NONE).as_deref(), Some(" "));
        assert_eq!(bytes("x", None, NONE).as_deref(), Some("x"), "a press that reports no text is still its key");
        assert_eq!(bytes("shift", None, SHIFT), None, "a modifier by itself types nothing");
        assert_eq!(bytes("é", Some("é"), NONE).as_deref(), Some("é"));
        assert_eq!(bytes("enter", None, NONE).as_deref(), Some("\r"));
        assert_eq!(bytes("enter", None, SHIFT).as_deref(), Some("\x1b\r"), "a new line without sending");
        assert_eq!(bytes("backspace", None, NONE).as_deref(), Some("\x7f"));
        assert_eq!(bytes("backspace", None, ALT).as_deref(), Some("\x1b\x7f"), "delete a word");
        assert_eq!(bytes("tab", None, NONE).as_deref(), Some("\t"));
        assert_eq!(bytes("tab", None, SHIFT).as_deref(), Some("\x1b[Z"));
        assert_eq!(bytes("escape", None, NONE).as_deref(), Some("\x1b"));
        assert_eq!(bytes("delete", None, NONE).as_deref(), Some("\x1b[3~"));
        assert_eq!(bytes("pageup", None, NONE).as_deref(), Some("\x1b[5~"));
    }

    #[test]
    fn control_and_option() {
        assert_eq!(bytes("c", None, CONTROL).as_deref(), Some("\x03"));
        assert_eq!(bytes("d", None, CONTROL).as_deref(), Some("\x04"));
        assert_eq!(bytes("space", None, CONTROL).as_deref(), Some("\0"));
        assert_eq!(bytes("[", None, CONTROL).as_deref(), Some("\x1b"));
        assert_eq!(bytes("b", Some("∫"), ALT).as_deref(), Some("\x1bb"), "Option is Meta, not the character macOS would type");
        assert_eq!(bytes("left", None, ALT).as_deref(), Some("\x1bb"), "back a word");
        assert_eq!(bytes("right", None, ALT).as_deref(), Some("\x1bf"));
        assert_eq!(bytes("1", None, CONTROL), None);
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_carry_modifiers() {
        assert_eq!(bytes("up", None, NONE).as_deref(), Some("\x1b[A"));
        assert_eq!(encode("up", None, NONE, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(bytes("left", None, SHIFT).as_deref(), Some("\x1b[1;2D"));
        assert_eq!(bytes("right", None, CONTROL).as_deref(), Some("\x1b[1;5C"));
        assert_eq!(bytes("home", None, NONE).as_deref(), Some("\x1b[H"));
        assert_eq!(bytes("f1", None, NONE).as_deref(), Some("\x1bOP"));
        assert_eq!(bytes("f5", None, NONE).as_deref(), Some("\x1b[15~"));
        assert_eq!(bytes("f12", None, SHIFT).as_deref(), Some("\x1b[24;2~"));
    }

    #[test]
    fn mouse_reports_count_from_one() {
        assert_eq!(mouse_report(0, 4, 2, NONE, true), b"\x1b[<0;5;3M");
        assert_eq!(mouse_report(0, 4, 2, NONE, false), b"\x1b[<0;5;3m");
        assert_eq!(mouse_report(64, 0, 0, CONTROL, true), b"\x1b[<80;1;1M");
    }
}
