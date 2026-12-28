//! Names: a pod's slug, a worktree's folder, a repository's folder.

use unicode_normalization::UnicodeNormalization;

/// Letters without their accents: "é" is "e". What Foundation's diacritic-insensitive folding
/// does, by decomposing and dropping the combining marks.
fn fold_diacritics(input: &str) -> String {
    input.nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect()
}

/// "Fix login flow (DEMO-12)" -> "fix-login-flow-demo-12"
pub fn slug(input: &str) -> String {
    slug_with_limit(input, 48)
}

pub fn slug_with_limit(input: &str, max_length: usize) -> String {
    let lowered = fold_diacritics(&input.to_lowercase());
    let mut out = String::new();
    let mut last_dash = true;
    for ch in lowered.chars() {
        if ch.is_alphabetic() || ch.is_numeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.chars().count() > max_length {
        out = out.chars().take(max_length).collect();
        while out.ends_with('-') {
            out.pop();
        }
    }
    out
}

/// Matches `DEMO-123`-style identifiers: Linear's, and Jira's `PROJ-123` keys, which have the
/// same shape. The team is the prefix uppercased.
pub fn ticket_identifier(text: &str) -> Option<(String, u64)> {
    let trimmed = text.trim();
    let (team, number) = trimmed.rsplit_once('-')?;
    let mut chars = team.chars();
    if !chars.next()?.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if number.is_empty() || !number.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((team.to_uppercase(), number.parse().ok()?))
}

/// What a pod found on disk is called until it is renamed: only its folder's name is known.
/// "fix-login-flow" is "Fix Login Flow", and a ticket's identifier is written as its tracker
/// does, "DEMO-123". A name with capitals of its own is somebody's spelling and stays.
pub fn title_from_slug(slug: &str) -> String {
    if ticket_identifier(slug).is_some() {
        return slug.to_uppercase();
    }
    if slug.chars().any(char::is_uppercase) {
        return slug.to_string();
    }
    let words = slug.split(['-', '_']).filter(|word| !word.is_empty()).map(|word| {
        let mut chars = word.chars();
        chars.next().map(|first| first.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
    });
    let title = words.collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        slug.to_string()
    } else {
        title
    }
}

/// Worktree folders are named `<repo>.<slug>` (`web.demo-50`): an editor's window title only
/// shows the folder name, so this is what tells two windows of one pod apart.
pub fn worktree_folder(repo: &str, slug: &str) -> String {
    format!("{repo}.{slug}")
}

/// The pod slug a worktree folder stands for, with or without the repo prefix. Folders named
/// with the bare slug (made by hand, or by older versions) are still recognised.
pub fn slug_from_folder(folder: &str, repo: &str) -> String {
    let prefix = format!("{repo}.");
    match folder.strip_prefix(&prefix) {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        _ => folder.to_string(),
    }
}

/// "My Service!" -> "My-Service"; spaces become dashes, anything else is dropped, and runs of
/// dashes collapse. Case is kept: GitHub keeps it too. Empty when nothing usable is left.
pub fn sanitize_repo_name(input: &str) -> String {
    let mut out = String::new();
    let mut pending_dash = false;
    for ch in fold_diacritics(input).chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            if pending_dash && !out.is_empty() && ch != '-' {
                out.push('-');
            }
            pending_dash = false;
            out.push(ch);
        } else {
            pending_dash = true;
        }
    }
    let mut out = out.trim_matches(|c| c == '-' || c == '.').to_string();
    while out.contains("--") {
        out = out.replace("--", "-");
    }
    if out.to_lowercase().ends_with(".git") {
        out.truncate(out.len() - 4);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("Fix login flow (DEMO-12)"), "fix-login-flow-demo-12");
        assert_eq!(slug("  Crème brûlée!! "), "creme-brulee");
        assert_eq!(slug("---"), "");
        assert_eq!(slug_with_limit("abc def ghi", 8), "abc-def");
        assert_eq!(slug("Try the rename"), "try-the-rename");
    }

    #[test]
    fn ticket_identifiers() {
        assert_eq!(ticket_identifier("DEMO-123"), Some(("DEMO".into(), 123)));
        assert_eq!(ticket_identifier(" proj2-42 \n"), Some(("PROJ2".into(), 42)));
        assert_eq!(ticket_identifier("fix-login"), None);
        assert_eq!(ticket_identifier("DEMO-"), None);
        assert_eq!(ticket_identifier("1A-2"), None);
        assert_eq!(ticket_identifier("a-b-3"), None);
    }

    #[test]
    fn a_found_pods_title() {
        assert_eq!(title_from_slug("fix-login-flow"), "Fix Login Flow");
        assert_eq!(title_from_slug("try_it--2"), "Try It 2");
        assert_eq!(title_from_slug("demo-123"), "DEMO-123");
        assert_eq!(title_from_slug("élan"), "Élan");
        assert_eq!(title_from_slug("iOS-build"), "iOS-build");
        assert_eq!(title_from_slug("--"), "--");
    }

    #[test]
    fn worktree_folders() {
        assert_eq!(worktree_folder("web", "demo-1"), "web.demo-1");
        assert_eq!(slug_from_folder("web.demo-1", "web"), "demo-1");
        assert_eq!(slug_from_folder("demo-1", "web"), "demo-1");
        assert_eq!(slug_from_folder("web.", "web"), "web.");
        // A repository whose name another's begins with must not be taken for it.
        assert_eq!(slug_from_folder("web-admin.demo-1", "web"), "web-admin.demo-1");
    }

    #[test]
    fn repo_names() {
        assert_eq!(sanitize_repo_name("My Service!"), "My-Service");
        assert_eq!(sanitize_repo_name("  baboon--desktop  "), "baboon-desktop");
        assert_eq!(sanitize_repo_name("thing.git"), "thing");
        assert_eq!(sanitize_repo_name(".hidden-"), "hidden");
        assert_eq!(sanitize_repo_name("!!!"), "");
    }
}
