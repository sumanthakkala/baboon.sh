//! How a diff is shown: whole, or only what changed; and for the latter, which rows show and
//! where the bands go: every changed row, a few rows either side of it, and one band standing
//! for each long run of unchanged rows between. Shared by the plain diff views (the bundled
//! Monaco editor folds its own).

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Whole,
    Changed,
}

impl Scope {
    pub const ALL: [Scope; 2] = [Scope::Whole, Scope::Changed];
    /// Where the choice is remembered once made.
    pub const STORAGE_KEY: &'static str = "workbench.diffScope";
    /// What a diff opens as. Only what changed: it is what you came to a diff for, and on a
    /// file of two thousand lines the alternative is a scroll bar and a hunt. The whole file
    /// is one click away, and the choice sticks once made.
    pub const STANDARD: Scope = Scope::Changed;
    /// Lines kept either side of a change, and the shortest gap worth folding.
    pub const CONTEXT: usize = 3;
    pub const MINIMUM_FOLD: usize = 4;

    pub fn raw(self) -> &'static str {
        match self {
            Scope::Whole => "whole",
            Scope::Changed => "changed",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Scope> {
        Scope::ALL.into_iter().find(|scope| scope.raw() == raw)
    }

    pub fn title(self) -> &'static str {
        match self {
            Scope::Whole => "Whole file",
            Scope::Changed => "Changed parts",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Scope::Whole => "rectangle.arrowtriangle.2.outward",
            Scope::Changed => "rectangle.arrowtriangle.2.inward",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Scope::Whole => "Show the whole file, changed lines in place",
            Scope::Changed => "Show only what changed, with a few lines around it — click a band to open the lines between",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item {
    /// A row of the diff, by its index.
    Row(usize),
    /// The rows `start...end` are folded away; the band says how many and opens them.
    Gap { start: usize, end: usize },
}

impl Item {
    pub fn id(self) -> String {
        match self {
            Item::Row(index) => format!("r{index}"),
            Item::Gap { start, end } => format!("g{start}-{end}"),
        }
    }
}

/// The rows and bands of a diff of `count` rows. `expanded` holds the first row of each gap
/// the reader has opened.
pub fn items(
    count: usize,
    is_changed: impl Fn(usize) -> bool,
    context: usize,
    minimum_fold: usize,
    expanded: &HashSet<usize>,
) -> Vec<Item> {
    if count == 0 {
        return Vec::new();
    }
    let mut keep = vec![false; count];
    for index in (0..count).filter(|index| is_changed(*index)) {
        for near in &mut keep[index.saturating_sub(context)..=(index + context).min(count - 1)] {
            *near = true;
        }
    }
    let mut out = Vec::new();
    let mut index = 0;
    while index < count {
        if keep[index] {
            out.push(Item::Row(index));
            index += 1;
            continue;
        }
        let mut end = index;
        while end + 1 < count && !keep[end + 1] {
            end += 1;
        }
        // A gap too short to be worth a band, or one the reader has opened, is just rows.
        if end - index + 1 >= minimum_fold && !expanded.contains(&index) {
            out.push(Item::Gap { start: index, end });
        } else {
            out.extend((index..=end).map(Item::Row));
        }
        index = end + 1;
    }
    out
}

/// `items` with the app's own context and shortest fold.
pub fn standard_items(count: usize, is_changed: impl Fn(usize) -> bool, expanded: &HashSet<usize>) -> Vec<Item> {
    items(count, is_changed, Scope::CONTEXT, Scope::MINIMUM_FOLD, expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(items: Vec<Item>) -> String {
        let shown: Vec<String> = items
            .into_iter()
            .map(|item| match item {
                Item::Row(index) => index.to_string(),
                Item::Gap { start, end } => format!("[{start}-{end}]"),
            })
            .collect();
        shown.join(" ")
    }

    #[test]
    fn keeps_the_context_around_each_change_and_folds_the_rest() {
        let none = HashSet::new();
        // 20 rows, one change at 10: rows 7...13 stay, the runs either side fold.
        assert_eq!(render(items(20, |row| row == 10, 3, 4, &none)), "[0-6] 7 8 9 10 11 12 13 [14-19]");
        // Changes at 0 and 8 with three lines of context leave one row between: too short to
        // be worth a band, so it is shown.
        assert_eq!(render(items(9, |row| row == 0 || row == 8, 3, 4, &none)), "0 1 2 3 4 5 6 7 8");
        assert_eq!(
            render(items(20, |row| row == 10, 3, 4, &HashSet::from([0]))),
            "0 1 2 3 4 5 6 7 8 9 10 11 12 13 [14-19]",
            "an opened gap is shown in full"
        );
        assert_eq!(render(standard_items(5, |_| true, &none)), "0 1 2 3 4", "every row changed means no bands");
        assert_eq!(render(standard_items(12, |_| false, &none)), "[0-11]", "nothing changed folds to one band");
        assert!(standard_items(0, |_| true, &none).is_empty());
        assert_eq!((Item::Row(3).id(), Item::Gap { start: 0, end: 6 }.id()), ("r3".to_string(), "g0-6".to_string()));
    }

    #[test]
    fn changed_parts_is_what_a_diff_opens_as() {
        assert_eq!(Scope::STANDARD, Scope::Changed);
        assert_eq!(
            (Scope::from_raw("whole"), Scope::from_raw("changed"), Scope::from_raw("other")),
            (Some(Scope::Whole), Some(Scope::Changed), None)
        );
        assert_eq!((Scope::Whole.title(), Scope::Changed.title()), ("Whole file", "Changed parts"));
        assert!(Scope::ALL.iter().all(|scope| !scope.icon().is_empty() && !scope.help().is_empty()));
    }
}
