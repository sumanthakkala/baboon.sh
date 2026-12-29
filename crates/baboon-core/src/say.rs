//! What the app says about the computer it is on. Its words and keys are written once, as a Mac
//! has them; elsewhere the same text is told in that desktop's words: ⌘P is Ctrl+P, the Finder
//! is Files. The key bindings go through the same table, so a key and what is said of it agree.

/// `text` as it is said on this system.
pub fn said(text: &str) -> String {
    if cfg!(target_os = "macos") {
        text.to_string()
    } else {
        on_linux(text)
    }
}

/// A binding as this system has it: "cmd-shift-p" is "ctrl-alt-p" on Linux. None is a binding
/// that system does not have.
pub fn binding(chord: &str) -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some(chord.to_string());
    }
    let steps: Option<Vec<String>> = chord.split(' ').map(|step| linux_chord(step).map(|step| typed(&step))).collect();
    Some(steps?.join(" "))
}

/// One Mac chord in Linux's keys, modifiers in one order: ctrl, alt, shift. Mostly Command is
/// Control; the exceptions are what Linux's own editors and desktops use, or have taken.
fn linux_chord(chord: &str) -> Option<String> {
    let (mut held, mut key) = (Vec::new(), chord);
    while let Some((modifier, rest)) = key.split_once('-').filter(|(modifier, _)| ["cmd", "ctrl", "alt", "shift"].contains(modifier)) {
        held.push(modifier);
        key = rest;
    }
    let has = |modifier: &str| held.contains(&modifier);
    let (cmd, ctrl, alt, shift) = (has("cmd"), has("ctrl"), has("alt"), has("shift"));
    let with_shift = |chord: &str| match chord.rsplit_once('-') {
        _ if !shift => chord.to_string(),
        Some((held, key)) => format!("{held}-shift-{key}"),
        None => format!("shift-{chord}"),
    };
    let own = match (cmd, ctrl, alt, key) {
        // The two ways a Mac's text fields know from Emacs; Ctrl+A is Select All here.
        (false, true, false, "a") => with_shift("home"),
        (false, true, false, "e") => with_shift("end"),
        // Hiding an app is a Mac's.
        (true, false, _, "h") => return None,
        // By words with Control, to a line's ends with Home and End.
        (false, false, true, "left" | "right" | "backspace") => with_shift(&format!("ctrl-{key}")),
        (true, false, false, "left") => with_shift("home"),
        (true, false, false, "right") => with_shift("end"),
        (true, false, false, "up") => with_shift("ctrl-home"),
        (true, false, false, "down") => with_shift("ctrl-end"),
        (true, false, false, "backspace") => "ctrl-shift-backspace".into(),
        (true, false, false, "g") => with_shift("f3"),
        // Ctrl+Alt with an arrow changes the workspace, and with T opens a terminal.
        (true, false, true, "left") => "ctrl-pageup".into(),
        (true, false, true, "right") => "ctrl-pagedown".into(),
        (true, false, true, "t") => "ctrl-alt-shift-t".into(),
        (true, true, false, "w") => "ctrl-alt-w".into(),
        (true, false, false, "]") if shift => "ctrl-tab".into(),
        (true, false, false, "[") if shift => "ctrl-shift-tab".into(),
        // Ctrl+Shift+P is the palette's, in a terminal as well.
        (true, false, false, "p") if shift => "ctrl-alt-p".into(),
        _ => {
            let mut out = String::new();
            for (held, name) in [(cmd || ctrl, "ctrl-"), (alt, "alt-"), (shift, "shift-")] {
                if held {
                    out.push_str(name);
                }
            }
            out + key
        }
    };
    Some(own)
}

/// A chord as the window system reports it: with Shift held, a digit's or a mark's key is the
/// other thing printed on it.
fn typed(chord: &str) -> String {
    let Some((held, key)) = chord.split_once("shift-") else { return chord.to_string() };
    let shifted = match key {
        "7" => "&",
        "8" => "*",
        "9" => "(",
        _ => return chord.to_string(),
    };
    format!("{held}{shifted}")
}

fn named(key: &str) -> String {
    match key {
        "left" => "←".into(),
        "right" => "→".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        one if one.chars().count() == 1 => one.to_uppercase(),
        word => word[..1].to_uppercase() + &word[1..],
    }
}

/// "ctrl-alt-p" as "Ctrl+Alt+P".
fn shown(chord: &str) -> String {
    let (mut out, mut key) = (String::new(), chord);
    while let Some((modifier, rest)) = key.split_once('-').filter(|(modifier, _)| ["ctrl", "alt", "shift"].contains(modifier)) {
        out += &(named(modifier) + "+");
        key = rest;
    }
    out + &named(key)
}

/// The words that differ, longest first where one is inside another.
const WORDS: &[(&str, &str)] = &[
    ("the main window only, never the menu bar", "the main window only"),
    ("Shift-Return", "Shift+Enter"),
    ("Return renames", "Enter renames"),
    ("Return keeps", "Enter keeps"),
    ("Return sends", "Enter sends"),
    ("Return to save", "Enter to save"),
    ("(Return", "(Enter"),
    ("your Macs", "your computers"),
    ("Your Macs", "Your computers"),
    ("Macs", "computers"),
    ("Mac's", "computer's"),
    ("Mac’s", "computer’s"),
    ("this Mac", "this computer"),
    ("This Mac", "This computer"),
    ("the Mac", "the computer"),
    ("The Mac", "The computer"),
    ("your Mac", "your computer"),
    ("Your Mac", "Your computer"),
    ("a Mac", "a computer"),
    ("Mac is", "This computer is"),
    ("Mac Accessibility", "Accessibility"),
    ("Follows macOS light or dark", "Follows the desktop"),
    ("Reveal in Finder", "Show in Files"),
    ("reveal ", "show "),
    ("Reveal ", "Show "),
    ("Show in Finder", "Show in Files"),
    ("the Finder", "Files"),
    ("The Finder", "Files"),
    ("Finder", "Files"),
    ("your login Keychain", "your keyring"),
    ("the login Keychain", "the keyring"),
    ("login Keychain", "keyring"),
    ("macOS Keychain", "keyring"),
    ("Keychain", "keyring"),
    ("keychain", "keyring"),
    ("macOS’s", "the system’s"),
    ("macOS light", "Plain light"),
    ("macOS dark", "Plain dark"),
    ("macOS", "the system"),
];

fn on_linux(text: &str) -> String {
    let mut out = keys_on_linux(text);
    for (mac, linux) in WORDS {
        if out.contains(mac) {
            // Capitals where the word begins a sentence.
            let mut upper = linux.to_string();
            upper[..1].make_ascii_uppercase();
            if out.starts_with(mac) {
                out = out.replacen(mac, &upper, 1);
            }
            out = out.replace(&format!(". {mac}"), &format!(". {upper}")).replace(mac, linux);
        }
    }
    out
}

fn keys_on_linux(text: &str) -> String {
    if !text.contains(['⌘', '⌥', '⇧', '⌃', '↩', '⎋', '⌫']) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text.chars().peekable();
    while let Some(character) = rest.next() {
        let alone = |character| match character {
            '↩' => Some("enter"),
            '⎋' => Some("escape"),
            '⌫' => Some("backspace"),
            _ => None,
        };
        let modifier = |character| match character {
            '⌘' => Some("cmd"),
            '⌃' => Some("ctrl"),
            '⌥' => Some("alt"),
            '⇧' => Some("shift"),
            _ => None,
        };
        let Some(first) = modifier(character) else {
            match alone(character) {
                Some(key) => out += &named(key),
                None => out.push(character),
            }
            continue;
        };
        let mut held = vec![first];
        while let Some(next) = rest.peek().copied().and_then(modifier) {
            held.push(next);
            rest.next();
        }
        // "⌥-click", "⌥ click", or a modifier spoken of by itself.
        let key = match rest.peek().copied() {
            None | Some('-' | ' ' | '.' | ')') => None,
            Some(_) => rest.next(),
        };
        match key {
            None => {
                let mut names: Vec<&str> = Vec::new();
                for (name, any) in [("Ctrl", ["cmd", "ctrl"]), ("Alt", ["alt"; 2]), ("Shift", ["shift"; 2])] {
                    if held.iter().any(|held| any.contains(held)) {
                        names.push(name);
                    }
                }
                out += &names.join("+");
            }
            Some(key) => {
                let key = match key {
                    '−' => "-".to_string(),
                    '←' => "left".into(),
                    '→' => "right".into(),
                    '↑' => "up".into(),
                    '↓' => "down".into(),
                    key => alone(key).map(str::to_string).unwrap_or_else(|| key.to_lowercase().to_string()),
                };
                let chord = held.iter().map(|held| format!("{held}-")).collect::<String>() + &key;
                out += &linux_chord(&chord).map_or_else(|| named(&key), |chord| shown(&chord));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_said_as_linux_has_them() {
        for (mac, linux) in [
            ("Filter this page\n⌘F", "Filter this page\nCtrl+F"),
            ("Quit (⌥⌘Q)", "Quit (Ctrl+Alt+Q)"),
            ("⇧⌘] and ⇧⌘[", "Ctrl+Tab and Ctrl+Shift+Tab"),
            ("⌥⌘→ ⌥⌘←", "Ctrl+PgDn Ctrl+PgUp"),
            ("⌘+ and ⌘− step it, ⌘0 is actual size", "Ctrl++ and Ctrl+- step it, Ctrl+0 is actual size"),
            ("⌘⇧7", "Ctrl+Shift+7"),
            ("⌥-click opens it; ⌘-click a tile", "Alt-click opens it; Ctrl-click a tile"),
            ("↩ runs, ⎋ closes, ⇧↩ a new line", "Enter runs, Escape closes, Shift+Enter a new line"),
            ("⌥⌘\\", "Ctrl+Alt+\\"),
            ("nothing here", "nothing here"),
        ] {
            assert_eq!(on_linux(mac), linux);
        }
    }

    #[test]
    fn the_computer_is_named_as_what_it_is() {
        assert_eq!(on_linux("Reveal in Finder"), "Show in Files");
        assert_eq!(on_linux("Kept in this Mac’s Keychain"), "Kept in this computer’s keyring");
    }

    #[test]
    fn bindings_and_what_is_said_of_them_agree() {
        let chord = |mac: &str| linux_chord(mac).map(|chord| typed(&chord));
        for (mac, linux) in [
            ("cmd-p", "ctrl-p"),
            ("cmd--", "ctrl--"),
            ("alt-cmd-f", "ctrl-alt-f"),
            ("cmd-ctrl-w", "ctrl-alt-w"),
            ("alt-shift-left", "ctrl-shift-left"),
            ("cmd-shift-left", "shift-home"),
            ("cmd-shift-up", "ctrl-shift-home"),
            ("ctrl-a", "home"),
            ("cmd-a", "ctrl-a"),
            ("cmd-shift-7", "ctrl-&"),
            ("cmd-shift-g", "shift-f3"),
            ("shift-tab", "shift-tab"),
            ("pageup", "pageup"),
        ] {
            assert_eq!(chord(mac).as_deref(), Some(linux), "{mac}");
        }
        assert_eq!(chord("cmd-alt-h"), None);
    }
}
