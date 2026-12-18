//! The layout tree, where a click opens a page, what a tab strip remembers, and what a relaunch
//! brings back.

use super::*;

fn f(path: &str) -> Page {
    Page::file(path)
}

fn terminal() -> Page {
    Page::Terminal { id: Uuid::new_v4() }
}

fn pages(layout: &Layout) -> Vec<Page> {
    layout.panes().iter().map(|pane| pane.page.clone()).collect()
}

fn ids(layout: &Layout) -> Vec<Uuid> {
    layout.panes().iter().map(|pane| pane.id).collect()
}

fn tabs(layout: &Layout, pane: Uuid) -> Vec<Page> {
    layout.root.pane(pane).map(|pane| pane.tabs.clone()).unwrap_or_default()
}

fn row(layout: &Layout) -> (usize, Vec<f64>) {
    match &layout.root {
        PaneLayout::Split { axis: Axis::Horizontal, children, shares, .. } => (children.len(), shares.clone()),
        other => panic!("not a row: {other:?}"),
    }
}

/// A pod's tab as it opens: the Overview.
fn opened() -> Layout {
    Layout::default()
}

// MARK: The pane's own rules

#[test]
fn opening_adds_a_tab_after_the_one_showing_and_closing_shows_the_neighbour() {
    let mut pane = Pane::new(f("/a"));
    pane.open(f("/b"), false, None);
    pane.open(f("/c"), false, None);
    assert_eq!(pane.tabs, [f("/a"), f("/b"), f("/c")]);
    pane.page = f("/a");
    pane.open(f("/d"), false, None);
    assert_eq!(pane.tabs, [f("/a"), f("/d"), f("/b"), f("/c")], "after the tab showing, as an editor does");
    pane.open(f("/b"), false, None);
    assert_eq!((pane.tabs.len(), &pane.page), (4, &f("/b")), "a page the strip has is shown, not added again");

    assert!(pane.close(&f("/b")));
    assert_eq!(pane.page, f("/c"), "the tab to the right shows");
    assert!(pane.close(&f("/c")));
    assert_eq!(pane.page, f("/d"), "at the end, the tab to the left");
    assert!(pane.close(&f("/a")));
    assert!(!pane.close(&f("/d")), "the last tab is the layout's to close");

    // A preview is replaced by the next until it is kept.
    let mut pane = Pane::new(Page::Overview);
    pane.open(f("/a"), true, None);
    pane.open(f("/b"), true, None);
    assert_eq!(
        (pane.tabs.clone(), pane.preview.clone()),
        (vec![Page::Overview, f("/b")], Some(f("/b"))),
        "the second glance took the first one's tab"
    );
    pane.pin(&f("/b"));
    pane.open(f("/c"), true, None);
    assert_eq!(pane.tabs, [Page::Overview, f("/b"), f("/c")], "a kept tab stays when the next file is glanced at");
    pane.open(f("/c"), false, None);
    assert_eq!(pane.preview, None, "opened for good, the preview is kept");

    // Moving along the strip: an index counts the strip as if the tab were not in it.
    let mut pane = Pane::new(f("/a"));
    pane.open(f("/b"), false, None);
    pane.open(f("/c"), false, None);
    pane.move_tab(&f("/c"), 0);
    assert_eq!(pane.tabs, [f("/c"), f("/a"), f("/b")]);
    pane.move_tab(&f("/c"), 3);
    assert_eq!(pane.tabs, [f("/a"), f("/b"), f("/c")]);
    pane.move_tab(&f("/a"), 2);
    assert_eq!(pane.tabs, [f("/b"), f("/a"), f("/c")]);
    pane.move_tab(&f("/nowhere"), 0);
    pane.open(f("/z"), false, Some(99));
    assert_eq!(pane.tabs.last(), Some(&f("/z")), "a place past the end is the end");
}

#[test]
fn a_pane_reads_what_was_stored_and_drops_what_it_cannot() {
    let old = json!({ "id": "00000000-0000-0000-0000-000000000001", "page": { "file": { "path": "/a" } } });
    assert_eq!(Pane::from_json(&old).unwrap().tabs, [f("/a")], "a pane from before tabs is one tab");
    let newer = json!({ "id": "00000000-0000-0000-0000-000000000001", "page": { "file": { "path": "/a" } },
        "tabs": [{ "hologram": {} }, { "file": { "path": "/a" } }, { "graph": { "path": "/r" } }, { "file": { "path": "/a" } }], "preview": { "file": { "path": "/gone" } } });
    let lenient = Pane::from_json(&newer).unwrap();
    assert_eq!(
        (lenient.tabs.clone(), lenient.preview.clone()),
        (vec![f("/a"), Page::graph("/r")], None),
        "an unreadable tab is dropped, a repeated one kept once"
    );
    assert_eq!(Pane::from_json(&lenient.to_json()).unwrap(), lenient);
    assert_eq!(Pane::from_json(&json!({ "page": { "overview": {} } })), None, "a pane with no identity is not a pane");

    // Every page and target, in the stored encoding, upper-case identifiers included.
    let id = Uuid::parse_str("0a0b0c0d-0000-4000-8000-00000000abcd").unwrap();
    let all = [
        (Page::Overview, json!({ "overview": {} })),
        (Page::agent("claudeCode:s1"), json!({ "agent": { "id": "claudeCode:s1" } })),
        (Page::Terminal { id }, json!({ "terminal": { "id": "0A0B0C0D-0000-4000-8000-00000000ABCD" } })),
        (Page::changes("/w"), json!({ "changes": { "path": "/w" } })),
        (f("/w/a.rs"), json!({ "file": { "path": "/w/a.rs" } })),
        (Page::Process { pid: 412 }, json!({ "process": { "pid": 412 } })),
        (Page::Output { pid: 413 }, json!({ "output": { "pid": 413 } })),
        (Page::graph("/w"), json!({ "graph": { "path": "/w" } })),
    ];
    for (page, written) in &all {
        assert_eq!(&page.to_json(), written);
        assert_eq!(Page::from_json(written).as_ref(), Some(page));
    }
    assert_eq!(all.iter().map(|(page, _)| page.family()).filter(|family| *family == Family::Live).count(), 4);
    assert!(Page::from_json(&json!({ "file": {} })).is_none() && Page::from_json(&json!("overview")).is_none());
    let targets = [
        (
            Target::Pod { project_id: id, slug: "demo-1".into() },
            json!({ "pod": { "projectID": "0A0B0C0D-0000-4000-8000-00000000ABCD", "slug": "demo-1" } }),
        ),
        (Target::Worktree { path: "/w".into() }, json!({ "worktree": { "path": "/w" } })),
        (Target::Space { id }, json!({ "space": { "id": "0A0B0C0D-0000-4000-8000-00000000ABCD" } })),
    ];
    for (target, written) in &targets {
        assert_eq!(&target.to_json(), written);
        assert_eq!(Target::from_json(written).as_ref(), Some(target));
    }
    assert_eq!(targets.iter().map(|(target, _)| target.is_legacy_readable()).collect::<Vec<_>>(), [true, true, false]);

    // What a page is called, with and without something running to name it.
    let nothing = |_: &Page| None;
    let named = |_: &Page| Some("npm run dev".to_string());
    assert_eq!(
        all.iter().map(|(page, _)| page.title(nothing)).collect::<Vec<_>>(),
        ["Overview", "Conversation", "Terminal", "Changes", "a.rs", "Process", "Output", "Commit Graph"]
    );
    assert_eq!(
        (Page::Output { pid: 1 }.title(named), Page::Process { pid: 1 }.title(named), f("/w/a.rs").title(named)),
        ("Output · npm run dev".into(), "npm run dev".into(), "a.rs".into())
    );
    assert_eq!((f("/w/a.rs").path(), Page::Overview.path(), Page::Process { pid: 1 }.path()), (Some("/w/a.rs"), None, None));
}

// MARK: The tree

#[test]
fn splitting_joins_a_row_and_closing_keeps_the_tree_shallow() {
    let mut layout = Layout::new(f("/a"));
    let first = layout.focused;
    let second = layout.split(first, Axis::Horizontal, &f("/b"), false);
    assert_eq!(pages(&layout), [f("/a"), f("/b")]);
    assert_eq!(layout.focused, second, "the new pane is focused");

    let third = layout.split(second, Axis::Horizontal, &f("/c"), false);
    assert_eq!(row(&layout), (3, vec![0.5, 0.25, 0.25]), "a sibling taking half of the pane it came from, not a split inside a split");

    let fourth = layout.split(third, Axis::Vertical, &Page::graph("/r"), false);
    assert_eq!(ids(&layout), [first, second, third, fourth], "reading order: left to right, top to bottom");
    assert_eq!(layout.root.pane_count(), 4);

    assert!(layout.close(fourth));
    assert_eq!(ids(&layout), [first, second, third]);
    assert_eq!(layout.focused, third, "closing the focused pane goes back to the one used before it");
    assert_eq!(row(&layout).0, 3, "the column with one child left gave way to that child");

    assert!(layout.close(second));
    assert!(layout.close(third));
    assert!(!layout.close(first), "the last pane stays");
    assert!(!layout.is_split());
    assert_eq!(layout.focused, first);

    // a | (b / (c | d)): closing b leaves a column of one row, which is a row — and a row inside
    // a row is the same row.
    let mut layout = Layout::new(f("/a"));
    let a = layout.focused;
    let b = layout.split(a, Axis::Horizontal, &f("/b"), false);
    let c = layout.split(b, Axis::Vertical, &f("/c"), false);
    layout.split(c, Axis::Horizontal, &f("/d"), false);
    assert!(layout.close(b));
    assert_eq!(row(&layout), (3, vec![0.5, 0.25, 0.25]));
    assert_eq!(pages(&layout), [f("/a"), f("/c"), f("/d")]);

    let mut pair = Layout::default();
    let left = pair.focused;
    let right = pair.split(left, Axis::Horizontal, &f("/x"), false);
    pair.set_shares(&[0.3, 0.7], pair.root.id());
    assert_eq!(row(&pair).1, [0.3, 0.7], "a divider's drag is kept by the split it belongs to");
    pair.set_shares(&[1.0], pair.root.id());
    pair.set_shares(&[0.5, 0.5], Uuid::new_v4());
    assert_eq!(row(&pair).1, [0.3, 0.7], "shares that are not the split's are not taken");
    assert_eq!((pair.root.pane_right_of(left), pair.root.pane_right_of(right)), (Some(right), None));
    let before = pair.split(left, Axis::Horizontal, &f("/w"), true);
    assert_eq!(ids(&pair), [before, left, right], "before: to the left of the pane it came from");

    // a | (b / c): to the right of a is b, the top of the column; to the right of b or c is
    // nothing — a page opened beside either splits it, rather than landing below.
    let mut column = Layout::new(f("/a"));
    let top = column.split(column.focused, Axis::Horizontal, &f("/b"), false);
    let bottom = column.split(top, Axis::Vertical, &f("/c"), false);
    assert_eq!(column.root.pane_right_of(ids(&column)[0]), Some(top));
    assert_eq!((column.root.pane_right_of(top), column.root.pane_right_of(bottom)), (None, None));
}

#[test]
fn split_math_keeps_every_pane_at_least_the_minimum() {
    use split_math::{dragged, sizes};
    assert_eq!(sizes(&[0.5, 0.5], 1000.0, 200.0), [500.0, 500.0]);
    assert_eq!(sizes(&[0.9, 0.1], 1000.0, 200.0), [800.0, 200.0]);
    assert_eq!(sizes(&[0.8, 0.1, 0.1], 1000.0, 200.0), [600.0, 200.0, 200.0]);
    assert_eq!(sizes(&[0.5, 0.5], 300.0, 200.0), [150.0, 150.0], "too narrow for both at the minimum: shared evenly");
    assert_eq!(sizes(&[0.5, 0.5], f64::INFINITY, 200.0), [0.0, 0.0], "an unbounded proposal is answered, not trapped on");
    assert_eq!(sizes(&[0.0, 0.0], 400.0, 100.0), [200.0, 200.0], "no shares at all: evenly");
    assert!(sizes(&[], 500.0, 200.0).is_empty());
    let points = |shares: Vec<f64>| shares.iter().map(|share| (share * 1000.0).round()).collect::<Vec<_>>();
    assert_eq!(points(dragged(&[0.5, 0.5], 0, 100.0, 1000.0, 200.0)), [600.0, 400.0]);
    assert_eq!(
        points(dragged(&[0.5, 0.5], 0, -900.0, 1000.0, 200.0)),
        [200.0, 800.0],
        "the divider stops where a pane would go under the minimum"
    );
    assert_eq!(
        points(dragged(&[0.5, 0.25, 0.25], 1, 50.0, 1000.0, 100.0)),
        [500.0, 300.0, 200.0],
        "only the two panes beside the divider move"
    );
    assert_eq!(dragged(&[0.5, 0.5], 1, 50.0, 1000.0, 100.0), [0.5, 0.5], "no divider there");
}

#[test]
fn geometry_resolves_the_tree_to_frames_and_dividers() {
    let mut layout = Layout::new(f("/a"));
    let a = layout.focused;
    let b = layout.split(a, Axis::Horizontal, &f("/b"), false);
    let c = layout.split(b, Axis::Vertical, &f("/c"), false);
    let area = Rect::new(0.0, 0.0, 1001.0, 501.0);
    let geometry = Geometry::resolve(&layout.root, area, 100.0, 1.0, &HashMap::new());
    assert_eq!(geometry.panes.iter().map(|p| p.pane.id).collect::<Vec<_>>(), [a, b, c], "reading order");
    assert_eq!(
        geometry.panes.iter().map(|p| p.rect).collect::<Vec<_>>(),
        [Rect::new(0.0, 0.0, 500.0, 501.0), Rect::new(501.0, 0.0, 500.0, 250.0), Rect::new(501.0, 251.0, 500.0, 250.0)]
    );
    assert_eq!(geometry.dividers.len(), 2);
    assert_eq!(
        (geometry.dividers[0].rect, geometry.dividers[0].room),
        (Rect::new(500.0, 0.0, 1.0, 501.0), 1000.0),
        "the row's divider stands between its children"
    );
    assert_eq!(
        (geometry.dividers[1].rect, geometry.dividers[1].axis, geometry.dividers[1].index),
        (Rect::new(501.0, 250.0, 500.0, 1.0), Axis::Vertical, 0),
        "the column's divider spans only the column"
    );
    assert_eq!(
        geometry.panes.iter().map(PanePlacement::stable_key).collect::<Vec<_>>(),
        [Geometry::FIRST_PANE_KEY, b, c],
        "the first pane keeps one identity across layouts"
    );
    assert_eq!(Geometry::FIRST_PANE_KEY.to_string(), "00000000-0000-0000-0000-00000000f157");

    // A drag in progress overrides the split's shares without touching the layout.
    let dragged = Geometry::resolve(&layout.root, area, 100.0, 1.0, &HashMap::from([(layout.root.id(), vec![0.7, 0.3])]));
    assert_eq!(dragged.panes[0].rect.width, 700.0);
    assert_eq!(dragged.dividers[0].shares, [0.5, 0.5], "the divider still knows where the drag started from");
    let ignored = Geometry::resolve(&layout.root, area, 100.0, 1.0, &HashMap::from([(layout.root.id(), vec![1.0])]));
    assert_eq!(ignored, geometry, "an override that is not the split's is not used");
}

// MARK: Where a click opens

#[test]
fn a_page_opens_in_the_pane_showing_its_kind_of_thing() {
    let mut layout = opened();
    let (t1, t2) = (terminal(), terminal());
    layout.display(&t1, false, false);
    assert!(!layout.is_split());
    layout.display(&f("/w/README.md"), true, false);
    assert_eq!(pages(&layout), [t1.clone(), f("/w/README.md")], "beside the only pane is a new pane to its right");
    let (terminal_pane, file_pane) = (ids(&layout)[0], ids(&layout)[1]);
    assert_eq!(layout.focused, file_pane, "opening to the side focuses the new pane");
    assert_eq!(layout.focused_page(), f("/w/README.md"), "the page is the focused pane's");

    layout.display(&t2, false, false);
    assert_eq!(
        pages(&layout),
        [t2.clone(), f("/w/README.md")],
        "a terminal goes to the pane showing a terminal, not over the file being read"
    );
    assert_eq!(layout.focused, terminal_pane);

    layout.display(&Page::graph("/w"), false, false);
    assert_eq!(pages(&layout), [t2.clone(), Page::graph("/w")], "and something to read goes to the pane showing something read");
    assert_eq!(layout.focused, file_pane);

    layout.display(&t2, false, false);
    assert_eq!((layout.focused, layout.panes().len()), (terminal_pane, 2), "a page already on screen is focused, never opened twice");
    assert!(!layout.change(|layout| layout.display(&t2, false, false)), "and shown where it shows, nothing changes");
    assert!(!layout.change(|layout| layout.focus(terminal_pane)), "nor does a click into the focused pane");

    layout.display(&f("/w/x.md"), true, false);
    assert_eq!(pages(&layout), [t2.clone(), f("/w/x.md")], "beside the left pane is the pane to its right");
    assert_eq!(layout.focused, file_pane);
    layout.display(&f("/w/y.md"), true, false);
    assert_eq!((layout.panes().len(), pages(&layout).last().cloned()), (3, Some(f("/w/y.md"))), "beside the rightmost pane is a new one");

    // A running thing opened to the side moves there: it is in one pane at most.
    layout.focus(file_pane);
    layout.display(&t2, true, false);
    assert_eq!(layout.panes().iter().filter(|pane| pane.tabs.contains(&t2)).count(), 1);
    assert_eq!(layout.pane_holding(&t2), Some(ids(&layout)[2]));
    assert_eq!(tabs(&layout, terminal_pane), [Page::Overview, t1], "gone from the pane it was in");

    // A click into a pane makes it the one the sidebar opens into.
    let mut layout = opened();
    layout.display(&f("/w/one"), false, false);
    layout.display(&f("/w/two"), true, false);
    let (left, right) = (ids(&layout)[0], ids(&layout)[1]);
    assert_eq!(layout.focused, right);
    layout.focus(left);
    assert_eq!(layout.focused_page(), f("/w/one"));
    layout.display(&Page::graph("/w"), false, false);
    assert_eq!(pages(&layout), [Page::graph("/w"), f("/w/two")], "a document opens in the focused pane when both show documents");
    layout.focus_offset(1);
    assert_eq!(layout.focused, right);
    layout.focus_offset(1);
    assert_eq!(layout.focused, left, "and around the end");
    layout.focus_offset(-1);
    assert_eq!(layout.focused, right);
    layout.focus(left);
    assert!(layout.close_pane(None));
    assert_eq!(pages(&layout), [f("/w/two")]);
    assert!(!layout.close_pane(None) && layout.panes().len() == 1, "the last pane cannot close");
    layout.focus(Uuid::new_v4());
    assert_eq!(layout.focused, right, "a pane that is not there is not focused");
}

#[test]
fn splitting_a_live_pane_shows_the_document_last_looked_at() {
    let mut layout = opened();
    layout.display(&f("/w/notes.md"), false, false);
    layout.display(&terminal(), false, false);
    assert!(!layout.is_split(), "with one pane, a terminal is a tab beside the file");
    layout.split_pane(None, Axis::Horizontal);
    assert_eq!(pages(&layout)[1], Page::Overview, "a terminal cannot show twice, and nothing else was on screen");
    layout.display(&f("/w/notes.md"), false, false);
    layout.focus(ids(&layout)[0]);
    layout.split_pane(None, Axis::Vertical);
    assert_eq!((layout.panes().len(), pages(&layout)[1].clone()), (3, f("/w/notes.md")), "beside a terminal, the file that was being read");
    let first = ids(&layout)[0];
    layout.close_other_panes(Some(first));
    assert!(!layout.is_split() && layout.focused == first);

    // A document splits into the same document, as an editor's split does.
    let mut layout = Layout::new(f("/w/a"));
    layout.split_pane(Some(Uuid::new_v4()), Axis::Horizontal);
    assert_eq!(pages(&layout), [f("/w/a"), f("/w/a")]);

    // The commit box follows the one Changes page, and never guesses between two.
    let mut layout = opened();
    let unfolded = ["/w/api".to_string()];
    assert_eq!(layout.commit_footer_path(&[]), None);
    assert_eq!(layout.commit_footer_path(&unfolded).as_deref(), Some("/w/api"), "no diff open: the one repository unfolded");
    assert_eq!(layout.commit_footer_path(&["/w/api".into(), "/w/web".into()]), None);
    layout.display(&Page::changes("/w/web"), false, false);
    layout.display(&f("/w/x"), true, false);
    assert_eq!(layout.commit_footer_path(&unfolded).as_deref(), Some("/w/web"), "the one Changes page on screen");
    layout.display(&Page::changes("/w/api"), true, false);
    assert_eq!(layout.commit_footer_path(&[]).as_deref(), Some("/w/api"), "the focused pane's");
    layout.focus(ids(&layout)[1]);
    assert_eq!(layout.commit_footer_path(&unfolded), None, "two on screen and neither focused");
}

// MARK: Tabs in the app

#[test]
fn tabs_open_close_and_walk_the_way_an_editors_do() {
    // Clicking files in the sidebar reuses one preview tab.
    let mut layout = opened();
    let only = layout.focused;
    layout.display(&f("/w/one"), false, true);
    layout.display(&f("/w/two"), false, true);
    assert_eq!(tabs(&layout, only), [Page::Overview, f("/w/two")]);
    layout.pin_page(&f("/w/two"));
    layout.display(&f("/w/three"), false, true);
    assert_eq!(tabs(&layout, only), [Page::Overview, f("/w/two"), f("/w/three")], "typed into, a preview is kept");
    layout.display(&Page::graph("/w"), false, false);
    assert_eq!(tabs(&layout, only).len(), 4, "a page opened for good adds its own tab");
    layout.display(&f("/w/three"), false, false);
    assert_eq!(layout.root.pane(only).unwrap().preview, None, "clicked for good where it already is, the preview is kept");

    // The last tab of a split pane closing closes it; of the only pane, leaves the Overview.
    let mut layout = opened();
    layout.display(&f("/w/one"), false, false);
    layout.display(&f("/w/two"), true, false);
    assert!(layout.is_split());
    assert!(layout.close_tab(&f("/w/two"), layout.focused), "the pane closed");
    assert!(!layout.is_split(), "the pane with nothing left in it goes");
    layout.close_all_tabs(layout.focused);
    assert_eq!(
        layout.panes().iter().map(|pane| pane.tabs.clone()).collect::<Vec<_>>(),
        [vec![Page::Overview]],
        "the only pane shows the Overview"
    );
    assert!(!layout.close_tab(&f("/w/absent"), layout.focused));

    // Close Others and Close to the Right.
    let mut layout = opened();
    for name in ["a", "b", "c", "d"] {
        layout.display(&f(&format!("/w/{name}")), false, false);
    }
    let id = layout.focused;
    layout.close_tabs_to_the_right(&f("/w/b"), id);
    assert_eq!(tabs(&layout, id), [Page::Overview, f("/w/a"), f("/w/b")]);
    layout.close_other_tabs(&f("/w/a"), id);
    assert_eq!((tabs(&layout, id), layout.focused_page()), (vec![f("/w/a")], f("/w/a")));

    // Next and previous walk the focused pane around the ends; ⌘W closes the tab showing.
    let mut layout = opened();
    layout.display(&f("/w/one"), false, false);
    layout.display(&f("/w/two"), false, false);
    layout.select_tab(1);
    assert_eq!(layout.focused_page(), Page::Overview, "around the end");
    layout.select_tab(-1);
    assert_eq!(layout.focused_page(), f("/w/two"));
    layout.close_focused_tab();
    assert_eq!(layout.focused_page(), f("/w/one"));
    layout.activate_tab(&Page::Overview, layout.focused);
    assert_eq!(layout.focused_page(), Page::Overview);
    layout.activate_tab(&f("/w/never-opened"), layout.focused);
    assert_eq!(layout.focused_page(), Page::Overview, "a tab the pane does not hold is not shown");

    // A face changes its tab rather than opening another.
    let mut layout = opened();
    let (shell, talk) = (terminal(), Page::agent("claudeCode:s1"));
    layout.display(&shell, false, false);
    layout.display(&f("/w/one"), false, false);
    layout.activate_tab(&shell, layout.focused);
    layout.show_face(&talk, &shell, Some(layout.focused));
    assert_eq!(tabs(&layout, layout.focused), [Page::Overview, talk.clone(), f("/w/one")], "in the terminal's place");
    assert_eq!(layout.focused_page(), talk);
    // Shown in another pane already: go there, as a click on it would.
    layout.display(&f("/w/side"), true, false);
    let side = layout.focused;
    layout.show_face(&talk, &f("/w/side"), Some(side));
    assert_eq!((layout.focused_page(), tabs(&layout, side)), (talk.clone(), vec![f("/w/side")]));
    // The face a pane already has beside the one replaced: the old tab goes, no second one comes.
    layout.display(&shell, false, false);
    let pane = layout.focused;
    let before = tabs(&layout, pane).len();
    layout.show_face(&talk, &shell, Some(pane));
    assert_eq!((tabs(&layout, pane).len(), layout.focused_page()), (before - 1, talk.clone()));

    // Split Right on a tab: a document shows in both; a running thing moves, and cannot when
    // it is its pane's only tab.
    let mut layout = Layout::new(f("/w/a"));
    let first = layout.focused;
    layout.split_tab(&f("/w/a"), first, Axis::Horizontal);
    assert_eq!(pages(&layout), [f("/w/a"), f("/w/a")]);
    let mut layout = Layout::new(shell.clone());
    let first = layout.focused;
    layout.split_tab(&shell, first, Axis::Vertical);
    assert!(!layout.is_split());
    layout.display(&talk, false, false);
    layout.split_tab(&shell, first, Axis::Vertical);
    assert_eq!(pages(&layout), [talk.clone(), shell.clone()]);
    assert_eq!(tabs(&layout, first), std::slice::from_ref(&talk));
}

#[test]
fn the_menus_offer_what_can_be_done() {
    let mut layout = opened();
    let pane = layout.focused;
    let shell = terminal();
    let titles = |menu: &[MenuLine]| {
        menu.iter()
            .map(|line| {
                if let MenuLine::Item { title, disabled, .. } = line {
                    format!("{title}{}", if *disabled { " (off)" } else { "" })
                } else {
                    "—".to_string()
                }
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        titles(&layout.tab_menu(&Page::Overview, pane)),
        ["Close", "Close Others (off)", "Close to the Right (off)", "Close All", "—", "Split Right", "Split Down"]
    );
    assert_eq!(
        titles(&layout.pane_menu()),
        ["Split Right", "Split Down", "—", "Close All Tabs", "Close Pane (off)", "Close Other Panes (off)"]
    );

    layout.display(&f("/w/a"), false, true);
    assert_eq!(
        titles(&layout.tab_menu(&f("/w/a"), pane)),
        ["Close", "Close Others", "Close to the Right (off)", "Close All", "—", "Keep Open", "—", "Split Right", "Split Down"]
    );
    assert_eq!(titles(&layout.tab_menu(&Page::Overview, pane))[2], "Close to the Right");
    let lone = layout.split(pane, Axis::Horizontal, &shell, false);
    assert_eq!(
        titles(&layout.tab_menu(&shell, lone))[5..],
        ["Split Right (off)", "Split Down (off)"],
        "a running thing alone in its pane has nowhere to be split from"
    );
    assert_eq!(titles(&layout.pane_menu())[4..], ["Close Pane", "Close Other Panes"]);
    assert!(layout.tab_menu(&shell, Uuid::new_v4()).is_empty());
    let keep = layout.tab_menu(&f("/w/a"), pane).into_iter().find_map(|line| {
        if let MenuLine::Item { title: "Keep Open", action, .. } = line {
            Some(action)
        } else {
            None
        }
    });
    assert_eq!(keep, Some(PaneAction::KeepOpen));
}

// MARK: Drops

#[test]
fn a_drop_splits_on_an_edge_adds_a_tab_in_the_middle_and_moves_a_page() {
    let mut layout = opened();
    let shell = terminal();
    layout.display(&shell, false, false);
    layout.display(&f("/w/one"), true, false);
    let (terminal_pane, file_pane) = (ids(&layout)[0], ids(&layout)[1]);

    // From the sidebar onto the left edge of the terminal: a new pane before it.
    assert!(layout.drop_page(&DragPayload::of(Page::graph("/w")), terminal_pane, DropZone::Left));
    assert_eq!(pages(&layout), [Page::graph("/w"), shell.clone(), f("/w/one")]);
    assert_eq!(layout.focused_page(), Page::graph("/w"), "the new pane is focused");
    let graph_pane = ids(&layout)[0];

    // A running thing another pane shows, dropped in the middle: it becomes a tab there and
    // leaves the pane it was in — a move, never two of one terminal. That pane still has the
    // pod's Overview, the tab every pod opens on.
    assert!(layout.drop_page(&DragPayload::of(shell.clone()), file_pane, DropZone::Center));
    assert_eq!(pages(&layout), [Page::graph("/w"), Page::Overview, shell.clone()]);
    assert_eq!((tabs(&layout, file_pane), layout.focused), (vec![f("/w/one"), shell.clone()], file_pane));

    // A pane's only tab dragged onto another pane's bottom edge: the page moves under it, and
    // the pane it came from, empty, closes.
    assert!(layout.drop_page(&DragPayload::from_pane(Page::graph("/w"), graph_pane), terminal_pane, DropZone::Bottom));
    assert_eq!(pages(&layout), [Page::Overview, Page::graph("/w"), shell.clone()]);
    assert!(!layout.root.contains(graph_pane) && layout.panes().len() == 3, "the pane the page came from is gone");

    // A pane's only tab onto its own pane: nowhere to go. A pane that is not there: nothing.
    let lone = ids(&layout)[1];
    let before = layout.clone();
    assert!(!layout.drop_page(&DragPayload::from_pane(Page::graph("/w"), lone), lone, DropZone::Right));
    assert!(!layout.drop_page(&DragPayload::from_pane(Page::graph("/w"), lone), lone, DropZone::Tab(0)));
    assert!(!layout.drop_page(&DragPayload::of(f("/w/z")), Uuid::new_v4(), DropZone::Center));
    assert_eq!(layout, before);

    // A tab dropped on another strip moves there, where it was let go.
    let mut layout = opened();
    layout.display(&shell, false, false);
    layout.display(&f("/w/one"), true, false);
    let (left, right) = (ids(&layout)[0], ids(&layout)[1]);
    layout.drop_page(&DragPayload::from_pane(shell.clone(), left), right, DropZone::Tab(0));
    assert_eq!(tabs(&layout, right), [shell.clone(), f("/w/one")], "at the place it was let go");
    assert_eq!((tabs(&layout, left), layout.focused), (vec![Page::Overview], right), "and gone from the pane it came from");
    // Along its own strip: it moves.
    layout.drop_page(&DragPayload::from_pane(shell.clone(), right), right, DropZone::Tab(2));
    assert_eq!(tabs(&layout, right), [f("/w/one"), shell.clone()]);
    // A document dragged from the sidebar onto a strip opens there too, and may be in two.
    layout.drop_page(&DragPayload::of(f("/w/one")), left, DropZone::Tab(1));
    assert_eq!(tabs(&layout, left), [Page::Overview, f("/w/one")]);
    assert!(tabs(&layout, right).contains(&f("/w/one")));
    // A dropped preview is kept.
    layout.display(&f("/w/glance"), false, true);
    layout.drop_page(&DragPayload::from_pane(f("/w/glance"), left), right, DropZone::Center);
    assert_eq!(layout.root.pane(right).unwrap().preview, None);

    // A tab dragged to its own pane's edge splits it off.
    let mut layout = opened();
    layout.display(&f("/w/one"), false, false);
    let id = layout.focused;
    layout.drop_page(&DragPayload::from_pane(f("/w/one"), id), id, DropZone::Right);
    assert_eq!(layout.panes().iter().map(|pane| pane.tabs.clone()).collect::<Vec<_>>(), [vec![Page::Overview], vec![f("/w/one")]]);

    // The zones: the outer quarters and the middle; in a corner, the nearer edge.
    let zone = |x: f64, y: f64| DropZone::at(x, y, 400.0, 300.0);
    assert_eq!(
        [
            zone(200.0, 150.0),
            zone(20.0, 150.0),
            zone(380.0, 150.0),
            zone(200.0, 10.0),
            zone(200.0, 290.0),
            zone(5.0, 40.0),
            zone(100.0, 3.0)
        ],
        [DropZone::Center, DropZone::Left, DropZone::Right, DropZone::Top, DropZone::Bottom, DropZone::Left, DropZone::Top]
    );
    assert_eq!(DropZone::at(5.0, 5.0, 0.0, 300.0), DropZone::Center);
    assert_eq!(
        (DropZone::Left.rect(400.0, 300.0), DropZone::Bottom.rect(400.0, 300.0)),
        (Rect::new(0.0, 0.0, 200.0, 300.0), Rect::new(0.0, 150.0, 400.0, 150.0))
    );
    assert_eq!((DropZone::Center.rect(400.0, 300.0), DropZone::Tab(1).rect(400.0, 300.0).width), (Rect::new(6.0, 6.0, 388.0, 288.0), 0.0));
    assert_eq!(
        (
            DropZone::Top.split_axis(),
            DropZone::Top.before(),
            DropZone::Right.before(),
            DropZone::Center.split_axis(),
            DropZone::Tab(0).split_axis()
        ),
        (Some(Axis::Vertical), true, false, None, None)
    );
}

// MARK: A page whose subject has gone, and a relaunch

#[test]
fn a_page_whose_subject_has_gone_leaves_every_pane() {
    // A closed terminal's tab goes and the rest stay; the neighbour of the tab that went shows.
    let mut layout = opened();
    let shell = terminal();
    layout.display(&f("/w/one"), false, false);
    layout.display(&shell, false, false);
    let gone = |page: &Page| if *page == shell { Page::Overview } else { page.clone() };
    layout.map_pages(gone);
    assert_eq!((tabs(&layout, layout.focused), layout.focused_page()), (vec![Page::Overview, f("/w/one")], f("/w/one")));

    // The pane's only tab: there is nothing left to read, so it shows the Overview.
    let mut layout = Layout::new(shell.clone());
    layout.display(&f("/w/README.md"), true, false);
    layout.map_pages(gone);
    assert_eq!(pages(&layout), [Page::Overview, f("/w/README.md")]);

    // A session's page follows the session under its new id, merging with a tab already there.
    let (old, new) = (Page::agent("claudeCode:old"), Page::agent("claudeCode:new"));
    let mut layout = Layout::new(old.clone());
    layout.display(&new, false, false);
    layout.display(&f("/w/x"), false, true);
    layout.map_pages(|page| if *page == old { new.clone() } else { page.clone() });
    assert_eq!(tabs(&layout, layout.focused), [new.clone(), f("/w/x")]);
    assert_eq!(layout.root.pane(layout.focused).unwrap().preview, Some(f("/w/x")), "a preview that is still a tab stays one");

    // In every tab's remembered layout at once.
    let (a, b) = (Target::Worktree { path: "/w/a".into() }, Target::Worktree { path: "/w/b".into() });
    let mut strip = Tabs {
        open: vec![a.clone(), b.clone()],
        active: Some(a.clone()),
        layouts: vec![(a, Layout::new(shell.clone())), (b, Layout::new(f("/w/b/x")))],
    };
    assert!(strip.replace_pages(gone));
    assert_eq!(strip.layouts.iter().map(|(_, layout)| pages(layout)).collect::<Vec<_>>(), [vec![Page::Overview], vec![f("/w/b/x")]]);
    assert!(!strip.replace_pages(gone), "nothing left to replace, nothing changed");
}

#[test]
fn layouts_persist_and_come_back_without_what_died_with_the_app() {
    let (mut engine, _home) = crate::board::tests::engine("panes", false);
    assert_eq!(engine.tabs(), Tabs::default(), "a state file from before tabs has none");

    let space = Uuid::new_v4();
    let (a, b, grotto) = (Target::Worktree { path: "/w/a".into() }, Target::Worktree { path: "/w/b".into() }, Target::Space { id: space });
    let mut first = opened();
    first.display(&terminal(), false, false);
    first.display(&f("/w/a/f"), true, false);
    let mut second = opened();
    second.display(&Page::graph("/w/b"), false, false);
    let closed = Target::Worktree { path: "/w/closed".into() };
    let strip = Tabs {
        open: vec![a.clone(), grotto.clone(), b.clone()],
        active: Some(grotto.clone()),
        layouts: vec![(a.clone(), first.clone()), (b.clone(), second.clone()), (grotto.clone(), opened()), (closed, opened())],
    };
    assert!(engine.set_tabs(&strip));
    assert!(!engine.set_tabs(&strip), "the same strip again saves nothing");

    // The old keys carry only what a build from before spaces can read; the new ones everything.
    let extra = &engine.state.extra;
    assert_eq!(extra["openWorkbenches"], json!([a.to_json(), b.to_json()]));
    assert!(extra.get("activeWorkbench").is_none(), "a space's tab showing is no tab an old build knows");
    assert_eq!(extra["workbenchLayouts"].as_array().unwrap().len(), 2);
    assert_eq!(extra["tabs"], json!([a.to_json(), grotto.to_json(), b.to_json()]));
    assert_eq!(extra["activeTab"], grotto.to_json());
    assert_eq!(extra["tabLayouts"].as_array().unwrap().len(), 3, "an open tab's layout only: a closed tab forgets its panes");
    assert_eq!(extra["tabLayouts"][0]["layout"]["root"]["split"]["axis"], "horizontal");
    assert_eq!(extra["tabLayouts"][1]["layout"]["root"]["pane"]["_0"]["page"], json!({ "overview": {} }));

    // Read back from disk as it was; restored, without what died with the app.
    let reopened = crate::Engine::open(engine.data_dir()).unwrap();
    let back = reopened.tabs();
    assert_eq!((back.open.clone(), back.active.clone()), (strip.open.clone(), strip.active.clone()));
    assert_eq!(back.layouts.iter().map(|(target, _)| target.clone()).collect::<Vec<_>>(), [a.clone(), grotto.clone(), b.clone()]);
    assert_eq!(back.layouts[0].1, first);
    let restored = back.restorable();
    assert_eq!(pages(&restored.layouts[0].1), [Page::Overview, f("/w/a/f")], "the terminal died with the app; the file is still there");
    assert!(restored.layouts[0].1.is_split());
    assert_eq!(pages(&restored.layouts[2].1), [Page::graph("/w/b")]);

    // A file with only the old keys is read from them.
    let mut old = serde_json::Map::new();
    old.insert("openWorkbenches".into(), json!([a.to_json(), { "hologram": {} }]));
    old.insert("activeWorkbench".into(), a.to_json());
    old.insert("workbenchLayouts".into(), json!([{ "target": a.to_json(), "layout": second.to_json() }, { "target": "nonsense" }]));
    let from_old = Tabs::from_state(&old);
    assert_eq!((from_old.open, from_old.active, from_old.layouts), (vec![a.clone()], Some(a.clone()), vec![(a.clone(), second)]));

    // Tabs survive a relaunch without what died with the app.
    let mut layout = opened();
    layout.display(&f("/w/one"), false, false);
    layout.display(&terminal(), false, false);
    layout.display(&Page::graph("/w"), false, false);
    let back = Layout::from_json(&layout.to_json());
    assert_eq!(back, layout);
    let back = back.restorable();
    assert_eq!(
        (back.panes()[0].tabs.clone(), back.panes()[0].page.clone()),
        (vec![Page::Overview, f("/w/one"), Page::graph("/w")], Page::graph("/w"))
    );

    let mut only_live = Layout::new(terminal());
    only_live.split(only_live.focused, Axis::Horizontal, &Page::Process { pid: 1 }, false);
    assert!(!only_live.restorable().is_split(), "a split of nothing that outlives the app is one pane again");

    // A page from a newer build is the Overview, not a failed state file; a tree that cannot be
    // read is one Overview pane; a focus that names no pane moves to the first.
    let unknown = json!({ "root": { "pane": { "_0": { "id": "00000000-0000-0000-0000-000000000001", "page": { "hologram": {} } } } }, "focused": "00000000-0000-0000-0000-000000000009", "recent": ["00000000-0000-0000-0000-000000000007"] });
    let lenient = Layout::from_json(&unknown);
    assert_eq!(pages(&lenient), [Page::Overview]);
    assert_eq!((lenient.focused, lenient.recent.clone()), (lenient.panes()[0].id, vec![lenient.panes()[0].id]));
    for broken in [
        json!({}),
        json!({ "root": { "split": { "id": "00000000-0000-0000-0000-000000000002", "axis": "diagonal", "children": [], "shares": [] } } }),
        json!({ "root": { "split": { "id": "00000000-0000-0000-0000-000000000002", "axis": "vertical", "children": [{ "pane": { "_0": {} } }], "shares": [1.0] } } }),
    ] {
        let layout = Layout::from_json(&broken);
        assert_eq!((pages(&layout), layout.is_split(), layout.focused), (vec![Page::Overview], false, layout.panes()[0].id));
    }
}
