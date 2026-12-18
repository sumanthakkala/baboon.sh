//! A file dragged into a hosted terminal from outside the app — the Finder, a browser's
//! download, another editor — types its path where the cursor is, which is what every terminal
//! on a Mac does with a dropped file, and what an agent's prompt wants: the path to the thing
//! you are pointing at.
//!
//! The path goes in **as it would have to be typed**: bare when every character is one a shell
//! reads literally, in single quotes otherwise (a space, a bracket, a `!`, a quote of its own).
//! Several files at once go in one after another, parted by a space, and the run ends with one,
//! so what is typed next does not run into the last path. Nothing is sent after it: a dropped
//! path is the start of a line, never the whole of it, and pressing Return is the user's.
//!
//! Reading the files off a drag is the window's (it holds the pasteboard); this is the text.

/// What those files read as at a prompt.
pub fn text(paths: &[&str]) -> String {
    let words: Vec<String> = paths.iter().map(|path| quoted(path)).filter(|word| !word.is_empty()).collect();
    if words.is_empty() {
        return String::new();
    }
    words.join(" ") + " "
}

/// The characters a shell takes at face value inside a word. Everything else — a space, a `!`
/// (bash's history), a `$`, a `*`, a bracket — means something, so a path holding one is quoted
/// whole.
fn bare(character: char) -> bool {
    character.is_ascii_alphanumeric() || "/._-+=,:@%".contains(character)
}

/// One path as a shell word: bare where it can be, else in single quotes — inside which nothing
/// at all is special, a single quote itself having to be let out and back in (`'it'\''s'`).
pub fn quoted(path: &str) -> String {
    if path.is_empty() || path.chars().all(bare) {
        return path.to_string();
    }
    format!("'{}'", path.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_typed_the_way_it_would_have_to_be_typed() {
        assert_eq!(quoted("/Users/me/src/main.swift"), "/Users/me/src/main.swift", "an ordinary path goes in bare");
        assert_eq!(quoted("/Users/me/My Notes/todo.md"), "'/Users/me/My Notes/todo.md'", "a space means quotes");
        assert_eq!(quoted("/tmp/it's here.txt"), "'/tmp/it'\\''s here.txt'", "a quote is let out and back in");
        assert_eq!(quoted("/tmp/what?.txt"), "'/tmp/what?.txt'", "a glob character is not left to the shell");
        assert_eq!(quoted("/tmp/hi!.txt"), "'/tmp/hi!.txt'", "bash's history character is not left to the shell");
        assert_eq!(quoted("/tmp/$HOME.txt"), "'/tmp/$HOME.txt'", "nothing is expanded");
        assert_eq!(quoted("/tmp/café.txt"), "'/tmp/café.txt'", "only what every shell reads literally goes in bare");
        assert_eq!(quoted(""), "");
    }

    #[test]
    fn several_files_go_in_as_several_words_with_room_after_them() {
        let typed = text(&["/tmp/a.txt", "/tmp/b c.txt"]);
        assert_eq!(typed, "/tmp/a.txt '/tmp/b c.txt' ");
        assert_eq!(text(&[]), "", "a drag of nothing types nothing");
        assert_eq!(text(&[""]), "");
        assert!(!typed.contains('\n'), "nothing is submitted: the line stays the user's to finish");
    }
}
