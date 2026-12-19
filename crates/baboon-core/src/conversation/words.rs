//! What a turn and a step say when they are copied or searched, and which steps open unasked.

use super::*;

/// A diff's lines as text: `+`, `-` or a space before each.
pub fn diff_text(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|line| {
            let mark = match line.kind {
                LineKind::Added => "+",
                LineKind::Removed => "-",
                _ => " ",
            };
            format!("{mark}{}", line.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn first_line(text: &str) -> &str {
    text.lines().find(|line| !line.is_empty()).unwrap_or(text)
}

fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

impl Step {
    /// Open unasked: a failure, the step running now, a small diff, a plan and a question; the
    /// rest on a click. `running_last` says this is the last step of a turn still at work.
    pub fn opens_unasked(&self, running_last: bool) -> bool {
        match self.status {
            StepStatus::Failed => true,
            StepStatus::Running => running_last,
            StepStatus::Interrupted => false,
            StepStatus::Done => match self.detail() {
                Some(ToolDetail::Edit { diff, .. }) => diff.len() <= SMALL_DIFF,
                Some(ToolDetail::Write { lines, .. }) => lines.len() <= SMALL_DIFF,
                Some(ToolDetail::Patch(files)) => {
                    files.iter().map(|file| file.diff.hunks.iter().map(|hunk| hunk.lines.len()).sum::<usize>()).sum::<usize>() <= SMALL_DIFF
                }
                Some(ToolDetail::Plan(_) | ToolDetail::Question(_)) => true,
                _ => false,
            },
        }
    }

    /// The diff a step made, as text to copy: one file's lines, or every file of a patch under
    /// its path.
    pub fn diff_text(&self) -> Option<String> {
        match self.detail()? {
            ToolDetail::Edit { diff: lines, .. } | ToolDetail::Write { lines, .. } => Some(diff_text(lines)),
            ToolDetail::Patch(files) => Some(
                files
                    .iter()
                    .map(|file| {
                        let lines: Vec<Line> = file.diff.hunks.iter().flat_map(|hunk| hunk.lines.iter().cloned()).collect();
                        format!("{}\n{}", file.path, diff_text(&lines))
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            ),
            _ => None,
        }
    }

    /// The step as one line of Markdown.
    pub fn markdown(&self) -> String {
        let mut line = String::from("- ");
        match self.detail() {
            Some(ToolDetail::Command { command, .. }) => line += &format!("`{}`", first_line(command)),
            Some(ToolDetail::Script { title, .. }) => line += title.as_deref().unwrap_or("script"),
            Some(ToolDetail::Read { path, .. }) => line += &format!("Read `{path}`"),
            Some(ToolDetail::List { path }) => line += &format!("List `{path}`"),
            Some(ToolDetail::Edit { path, .. }) => line += &format!("Edit `{path}`"),
            Some(ToolDetail::Write { path, .. }) => line += &format!("Write `{path}`"),
            Some(ToolDetail::Patch(files)) => {
                line += &format!("Patch {}", files.iter().map(|file| format!("`{}`", file.path)).collect::<Vec<_>>().join(", "))
            }
            Some(ToolDetail::Search { pattern, path, .. }) => {
                line += &format!("Search `{pattern}`{}", path.as_ref().map(|path| format!(" in `{path}`")).unwrap_or_default())
            }
            Some(ToolDetail::Web(what)) => line += &format!("Web: {what}"),
            Some(ToolDetail::Agent { description, .. }) => line += &format!("Sub-agent: {description}"),
            Some(ToolDetail::Plan(steps)) => {
                let steps: Vec<String> =
                    steps.iter().map(|step| format!("{}{}", if step.status == "completed" { "[x] " } else { "[ ] " }, step.text)).collect();
                line += &format!("Plan: {}", steps.join("; "))
            }
            Some(ToolDetail::Question(questions)) => line += &format!("Asked: {}", questions.join(" / ")),
            None => {
                line += self.name();
                if !self.summary().is_empty() {
                    line += &format!(" {}", self.summary());
                }
            }
        }
        match self.status {
            StepStatus::Failed => {
                line += " — failed";
                if let Some(code) = self.exit_code() {
                    line += &format!(" (exit {code})");
                }
            }
            StepStatus::Interrupted => line += " — interrupted",
            StepStatus::Running => line += " — running",
            StepStatus::Done => {}
        }
        line
    }
}

/// A diff this long or shorter is shown without being asked for.
pub const SMALL_DIFF: usize = 40;

impl Turn {
    /// The block as Markdown: the prompt, each step as a line with its command or path, the
    /// replies as they were written.
    pub fn markdown(&self) -> String {
        let mut out: Vec<String> = Vec::new();
        if let Some(prompt) = &self.prompt {
            out.push(format!("**You:** {}", prompt.text));
        }
        for item in &self.items {
            match item {
                Item::Step(step) => out.push(step.markdown()),
                Item::Reply(entry) => {
                    out.push(String::new());
                    out.push(entry.text.clone());
                    out.push(String::new());
                }
                Item::Thinking(_) | Item::Note(_) | Item::Queued(_) => {}
            }
        }
        out.join("\n")
    }

    /// Whether the block has `query` anywhere a reader would look: the prompt, the replies, the
    /// steps' lines, their output. Case is not minded.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        if query.is_empty() {
            return true;
        }
        if self.prompt.as_ref().is_some_and(|prompt| contains(&prompt.text, &query)) {
            return true;
        }
        self.items.iter().any(|item| match item {
            Item::Step(step) => {
                contains(step.summary(), &query)
                    || contains(step.name(), &query)
                    || step.path().is_some_and(|path| contains(path, &query))
                    || contains(&step.call.text, &query)
                    || step.result.as_ref().is_some_and(|result| contains(&result.text, &query))
            }
            Item::Thinking(entry) | Item::Reply(entry) | Item::Note(entry) | Item::Queued(entry) => contains(&entry.text, &query),
        })
    }
}
