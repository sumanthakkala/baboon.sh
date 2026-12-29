//! The docked area divided among apps: the tree, its resolution into panes and dividers, what
//! the settings do with it, and the arithmetic that places a window.

use super::*;

const A: &str = "app.a";
const B: &str = "app.b";
const C: &str = "app.c";

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect::new(x, y, width, height)
}

fn entry(id: &str, name: &str) -> Entry {
    Entry::new(Some(id), name, &format!("/Applications/{name}.app"))
}

#[test]
fn splitting_placing_and_removing_keep_the_tree_tidy() {
    let one = Layout::app(A);
    assert_eq!(one.leaves(), [Some(A)]);
    assert!(!one.is_split());
    // Dropped on the right edge: a side-by-side split, the newcomer on the right.
    let two = one.splitting(&[], B, Edge::Right);
    assert_eq!(two.leaves(), [Some(A), Some(B)]);
    assert!(matches!(&two, Layout::Split(split) if !split.stacked && split.ratio == 0.5));
    assert!(!two.top_level_stacked());
    // Dropped on the top of the right pane: that pane becomes a stack, the newcomer above.
    let three = two.splitting(&[1], C, Edge::Top);
    assert_eq!(three.leaves(), [Some(A), Some(C), Some(B)]);
    assert_eq!((three.path_of(C), three.path_of(B), three.path_of("nobody")), (Some(vec![1, 0]), Some(vec![1, 1]), None));
    assert_eq!(three.at(&[1, 1]), Some(&Layout::app(B)));
    assert_eq!(three.at(&[0, 0]), None);
    // Placing an app already in a pane moves it: its old pane is left empty, not closed.
    let moved = three.placing(A, &[1, 1]);
    assert_eq!(moved.leaves(), [None, Some(C), Some(A)], "b was replaced, a's old pane emptied");
    assert_eq!(moved.first_empty_path(), Some(vec![0]));
    // Removing closes the pane and gives the room to its sibling.
    let fewer = three.removing(C, true);
    assert_eq!(fewer.leaves(), [Some(A), Some(B)]);
    assert_eq!(fewer.removing(B, true), Layout::app(A));
    assert_eq!(Layout::app(A).removing(A, true), Layout::App(None));
    // Keeping only known apps closes the rest.
    assert_eq!(three.keeping(&HashSet::from([A.to_string(), B.to_string()])).leaves(), [Some(A), Some(B)]);
    assert_eq!(three.keeping(&HashSet::from([C.to_string()])), Layout::app(C));
    // An empty pane closed by hand.
    assert_eq!(moved.removing_empty_pane(&[0]).leaves(), [Some(C), Some(A)]);
    assert_eq!(moved.removing_empty_pane(&[]), moved);
    // The ratio is held between 0.15 and 0.85.
    assert!(matches!(two.with_ratio(0.95, &[]), Layout::Split(split) if split.ratio == 0.85));
    assert!(matches!(two.with_ratio(0.3, &[]), Layout::Split(split) if split.ratio == 0.3));
    assert_eq!(two.with_ratio(0.3, &[0]), two, "a pane has no ratio");
    assert!(two.splitting(&[1], C, Edge::Bottom).at(&[1]).unwrap().top_level_stacked());
    assert_eq!(two.splitting(&[0], C, Edge::Left).leaves(), [Some(C), Some(A), Some(B)]);
}

#[test]
fn resolving_lays_panes_with_a_seam_between_them_and_a_divider_in_it() {
    let two = Layout::split(false, 0.25, Layout::app(A), Layout::app(B));
    let room = rect(0.0, 0.0, 1010.0, 600.0);
    let (panes, dividers) = two.resolve(room, 10.0);
    assert_eq!(panes.iter().map(|pane| pane.rect).collect::<Vec<_>>(), [rect(0.0, 0.0, 250.0, 600.0), rect(260.0, 0.0, 750.0, 600.0)]);
    assert_eq!(panes.iter().map(|pane| pane.app.as_deref()).collect::<Vec<_>>(), [Some(A), Some(B)]);
    assert_eq!(dividers, [Divider { path: vec![], stacked: false, rect: rect(250.0, 0.0, 10.0, 600.0) }]);
    // Stacked inside the second pane: its divider runs across.
    let three = two.splitting(&[1], C, Edge::Bottom);
    let (panes, dividers) = three.resolve(room, 10.0);
    assert_eq!(panes.iter().map(|pane| pane.app.as_deref()).collect::<Vec<_>>(), [Some(A), Some(B), Some(C)]);
    assert_eq!((panes[1].rect, panes[2].rect), (rect(260.0, 0.0, 750.0, 295.0), rect(260.0, 305.0, 750.0, 295.0)));
    assert_eq!(panes.iter().map(|pane| pane.path.clone()).collect::<Vec<_>>(), [vec![0], vec![1, 0], vec![1, 1]]);
    assert_eq!(dividers.iter().map(|divider| divider.path.clone()).collect::<Vec<_>>(), [vec![], vec![1]]);
    assert_eq!(dividers[1], Divider { path: vec![1], stacked: true, rect: rect(260.0, 295.0, 750.0, 10.0) });
    // A drag of the outer divider to x=500 asks for that share of the span.
    let ratio = three.ratio_for_divider(&[], (505.0, 100.0), room, 10.0).unwrap();
    assert!((ratio - 0.5).abs() < 0.001);
    // And of the inner one, within its own pane's room.
    let inner = three.ratio_for_divider(&[1], (600.0, 5.0 + 590.0 * 0.3), room, 10.0).unwrap();
    assert!((inner - 0.3).abs() < 0.01);
    assert_eq!(three.ratio_for_divider(&[0], (0.0, 0.0), room, 10.0), None, "a pane is no divider");
    assert_eq!(three.ratio_for_divider(&[], (5000.0, 0.0), room, 10.0), Some(0.85));

    // Each app's window: its pane, inset, the bottom two more for the shadow.
    let frames = targets(&Layout::split(false, 0.5, Layout::app(A), Layout::App(None)), rect(0.0, 0.0, 816.0, 300.0));
    assert_eq!(frames, [(A.to_string(), rect(4.0, 4.0, 392.0, 290.0))], "an empty pane has no window");
}

#[test]
fn a_drags_zone_is_the_pane_under_the_pointer_and_which_part_of_it() {
    let panes = [(vec![0], rect(0.0, 0.0, 400.0, 300.0)), (vec![1], rect(416.0, 0.0, 400.0, 300.0))];
    let drop = |path: usize, edge: Option<Edge>| Some(Drop { path: vec![path], edge });
    assert_eq!(zone((200.0, 150.0), &panes), drop(0, None), "the middle replaces");
    assert_eq!(zone((20.0, 150.0), &panes), drop(0, Some(Edge::Left)));
    assert_eq!(zone((390.0, 150.0), &panes), drop(0, Some(Edge::Right)));
    assert_eq!(zone((200.0, 10.0), &panes), drop(0, Some(Edge::Top)));
    assert_eq!(zone((600.0, 290.0), &panes), drop(1, Some(Edge::Bottom)));
    assert_eq!(zone((408.0, 150.0), &panes), None, "the seam is nobody's");
    assert_eq!(zone((-5.0, 150.0), &panes), None);
    assert_eq!(zone_rect(Some(Edge::Right), (400.0, 300.0)), rect(200.0, 0.0, 200.0, 300.0));
    assert_eq!(zone_rect(Some(Edge::Bottom), (400.0, 300.0)), rect(0.0, 150.0, 400.0, 150.0));
    assert_eq!(zone_rect(None, (400.0, 300.0)), rect(0.0, 0.0, 400.0, 300.0));

    // Along the row the drag reorders: the slot follows the pointer.
    let tiles = [("a", rect(100.0, 500.0, 64.0, 60.0)), ("b", rect(170.0, 500.0, 64.0, 60.0)), ("c", rect(240.0, 500.0, 64.0, 60.0))];
    assert_eq!(row_slot("a", (150.0, 530.0), &tiles), Some(0));
    assert_eq!(row_slot("a", (210.0, 530.0), &tiles), Some(1));
    assert_eq!(row_slot("a", (280.0, 530.0), &tiles), Some(2));
    assert_eq!(row_slot("a", (900.0, 530.0), &tiles), Some(2), "past the end: last");
    assert_eq!(row_slot("c", (10.0, 505.0), &tiles), Some(0), "before the start: first");
    // Off the row, above or below it: no slot (below is the area, where a drop places a pane).
    assert_eq!(row_slot("a", (210.0, 400.0), &tiles), None);
    assert_eq!(row_slot("a", (210.0, 700.0), &tiles), None);
    assert_eq!(row_slot("a", (210.0, 530.0), &[]), None);
}

#[test]
fn settings_keep_the_pick_and_the_layout_agreed() {
    let mut settings = Settings::default();
    for (id, name) in [(A, "A"), (B, "B"), (C, "C")] {
        settings.add(entry(id, name));
    }
    let names = |settings: &Settings| settings.showing().iter().map(|app| app.name.clone()).collect::<Vec<_>>();
    assert_eq!(settings.effective_layout(), Layout::app(C), "one pane: the pick");
    assert_eq!(names(&settings), ["C"]);
    // A split: both show; the pick is one of them.
    settings.apply(&Layout::split(false, 0.5, Layout::app(A), Layout::app(B)));
    assert_eq!(names(&settings), ["A", "B"]);
    assert_eq!(settings.selected_id.as_deref(), Some(A), "the pick moved into the layout");
    // Picking an app outside the layout puts it in the pick's pane.
    settings.select(C);
    assert_eq!(settings.layout.leaves(), [Some(C), Some(B)]);
    assert_eq!(settings.selected_id.as_deref(), Some(C));
    settings.select("never.docked");
    assert_eq!(settings.selected_id.as_deref(), Some(C));
    // An empty pane is filled first.
    settings.apply(&Layout::split(true, 0.5, Layout::app(A), Layout::App(None)));
    settings.select(B);
    assert_eq!(settings.layout.leaves(), [Some(A), Some(B)]);
    // Removing an app closes its pane; the last pane standing is one pane again.
    settings.remove(B);
    assert_eq!(settings.layout, Layout::App(None));
    assert_eq!(settings.effective_layout(), Layout::app(A));
    // A layout naming an app not docked here loses that pane.
    settings.apply(&Layout::split(false, 0.5, Layout::app(A), Layout::app("gone")));
    assert_eq!(settings.layout, Layout::App(None));
    // Presets round-trip through the state file, layout and all.
    settings.apply(&Layout::split(false, 0.35, Layout::app(A), Layout::app(C)));
    settings.presets.push(Preset { id: Uuid::from_u128(1), name: "Pair".into(), layout: settings.layout.clone() });
    let written = settings.to_json();
    assert_eq!(
        written["layout"],
        json!({ "split": { "_0": { "stacked": false, "ratio": 0.35, "first": { "app": { "_0": A } }, "second": { "app": { "_0": C } } } } }),
        "the stored form"
    );
    assert_eq!(written["presets"][0]["id"], "00000000-0000-0000-0000-000000000001");
    assert_eq!(Layout::App(None).to_json(), json!({ "app": {} }));
    let back = Settings::from_json(&written);
    assert_eq!(back, settings);
    assert_eq!(back.selected_id.as_deref(), Some(A));
    // An older file without a layout decodes to one pane; a part that does not read is its default.
    let older = Settings::from_json(&json!({ "apps": [] }));
    assert_eq!((older.layout.clone(), older.presets.len(), older.show_tab, older.locked), (Layout::App(None), 0, true, true));
    let damaged = Settings::from_json(
        &json!({ "apps": [{ "name": "A", "path": "/Applications/A.app" }], "layout": "nonsense", "presets": [{ "id": "x" }], "selectedID": "gone" }),
    );
    assert_eq!((damaged.apps.len(), damaged.layout.clone(), damaged.presets.len()), (1, Layout::App(None), 0));
    assert_eq!(damaged.selected_id.as_deref(), Some("/Applications/A.app"), "a pick that is no longer docked falls to the first");
}

#[cfg(target_os = "macos")]
#[test]
fn nothing_is_docked_until_chosen_and_the_row_reorders() {
    let calculator = entry("com.apple.calculator", "Calculator");
    let notes = entry("com.apple.Notes", "Notes");
    let mut settings = Settings::default();
    assert!(settings.show_tab && settings.locked && settings.available(), "the tab stands without an app: its page is where one is added");
    assert_eq!(settings.selected(), None);
    settings.add(calculator.clone());
    settings.add(notes.clone());
    settings.add(calculator.clone());
    let names = |settings: &Settings| settings.apps.iter().map(|app| app.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&settings), ["Calculator", "Notes"], "an app is added once");
    assert_eq!(settings.selected(), Some(&calculator), "adding an app is asking for it: the last added shows");
    assert!(settings.available());
    assert_eq!(Settings::from_json(&settings.to_json()), settings);

    // Reordering: beside another, before or after; a list's move; a slot.
    settings.move_beside(notes.id(), calculator.id(), false);
    assert_eq!(names(&settings), ["Notes", "Calculator"]);
    settings.move_beside(notes.id(), calculator.id(), true);
    assert_eq!(names(&settings), ["Calculator", "Notes"]);
    settings.move_offsets(&[1], 0);
    assert_eq!(names(&settings), ["Notes", "Calculator"]);
    settings.move_offsets(&[0], 2);
    assert_eq!(names(&settings), ["Calculator", "Notes"]);
    settings.move_beside(notes.id(), notes.id(), true);
    assert_eq!(names(&settings), ["Calculator", "Notes"], "beside itself is no move");
    settings.add(entry("x.c", "C"));
    let ids: Vec<String> = settings.apps.iter().map(|app| app.id().to_string()).collect();
    assert_eq!(settings.order_moving(&ids[0], 2), [ids[1].clone(), ids[2].clone(), ids[0].clone()]);
    assert_eq!(settings.order_moving("unknown", 0), ids);
    settings.move_to(&ids[0], 2);
    assert_eq!(names(&settings), ["Notes", "C", "Calculator"]);
    settings.move_to(&ids[0], 0);
    settings.move_to(&ids[1], 99);
    assert_eq!(names(&settings), ["Calculator", "C", "Notes"]);

    // The top bar: only docked apps, in the row's order, and only while the tab is in the bar.
    settings.set_in_top_bar(notes.id(), true);
    settings.set_in_top_bar(calculator.id(), true);
    settings.set_in_top_bar("never.docked", true);
    assert_eq!(settings.top_bar_apps().iter().map(|app| app.name.as_str()).collect::<Vec<_>>(), ["Calculator", "Notes"]);
    settings.show_tab = false;
    assert!(settings.top_bar_apps().is_empty());
    settings.show_tab = true;
    settings.set_in_top_bar(notes.id(), false);
    assert!(!settings.is_in_top_bar(notes.id()));

    settings.selected_id = Some(notes.id().to_string());
    settings.remove(notes.id());
    assert_eq!(settings.selected(), Some(&calculator), "removing the one showing falls back to the first");
    settings.remove(calculator.id());
    assert!(!settings.is_in_top_bar(calculator.id()), "and leaves the top bar");
    settings.remove("x.c");
    assert!(settings.available() && settings.selected().is_none(), "the tab stays when the last app goes");
    // An app without an identifier is known by its path.
    assert_eq!(Entry::new(None, "Bare", "/Applications/Bare.app").id(), "/Applications/Bare.app");

    // Kept in the settings; the tab is in the bar from the start, until it is put away.
    let (mut engine, _home) = crate::board::tests::engine("docked", false);
    assert_eq!(engine.available_main_views(), crate::window::MainView::ALL, "a new user sees every page there is");
    assert!(!engine.update_docked_apps_settings(|_| {}), "nothing changed, nothing written");
    assert!(engine.update_docked_apps_settings(|settings| settings.add(calculator.clone())));
    assert_eq!(engine.available_main_views().last(), Some(&crate::window::MainView::DockedApps), "after the app's own pages");
    let again = crate::engine::Engine::open(engine.data_dir()).unwrap();
    assert_eq!(again.docked_apps_settings().selected(), Some(&calculator));
    engine.update_docked_apps_settings(|settings| settings.show_tab = false);
    assert!(!engine.available_main_views().contains(&crate::window::MainView::DockedApps), "putting the tab away leaves the bar");
}

#[test]
fn the_slot_is_flipped_into_accessibility_coordinates_and_follows_the_zoom() {
    // The window's root view sits 100 points in and 200 up from a 1,000-point-high primary
    // display, 800 wide and 600 tall; the tab's area begins 120 points down the root.
    let root = rect(100.0, 200.0, 800.0, 600.0);
    let plain = SlotOptions::default();
    let area_in_root = rect(0.0, 120.0, 800.0, 480.0);
    let placed = slot(area_in_root, 1.0, root, 1000.0, plain);
    assert_eq!(placed, rect(100.0, 1000.0 - 800.0 + 120.0, 800.0, 480.0));
    // At 125% the content is laid out at 640×480 and drawn at 800×600: the same screen area.
    assert_eq!(slot(rect(0.0, 96.0, 640.0, 384.0), 1.25, root, 1000.0, plain), placed);
    // A second display to the left and above the primary gives negative x and y.
    assert_eq!(
        slot(rect(0.0, 0.0, 400.0, 300.0), 1.0, rect(-1200.0, 1100.0, 400.0, 300.0), 1000.0, plain),
        rect(-1200.0, -400.0, 400.0, 300.0)
    );
    // Fractions are rounded: a window on a half point is drawn blurred.
    assert_eq!(slot(rect(0.4, 10.6, 333.3, 200.7), 1.0, rect(0.0, 0.0, 400.0, 400.0), 400.0, plain), rect(0.0, 11.0, 333.0, 200.0));
    // The page's place in the window and the area's place in the page add up.
    assert_eq!(frame_in_root(rect(0.0, 120.0, 800.0, 480.0), rect(0.0, 44.0, 800.0, 436.0)), rect(0.0, 164.0, 800.0, 436.0));
    // The inset keeps the docked window the same distance inside the area on every side.
    let inside = slot(area_in_root, 1.0, root, 1000.0, SlotOptions { inset: 4.0, ..plain });
    assert_eq!(inside, rect(104.0, 324.0, 792.0, 472.0));
    // A window hanging off the bottom of its display: the area is cut to the display first.
    let display = screen_frame(rect(0.0, 0.0, 1600.0, 1000.0), 1000.0);
    assert_eq!(display, rect(0.0, 0.0, 1600.0, 1000.0));
    let on_display = SlotOptions { screen: Some(display), inset: 4.0, ..plain };
    let hanging = slot(area_in_root, 1.0, rect(100.0, -5.0, 800.0, 600.0), 1000.0, on_display);
    assert_eq!(hanging, rect(104.0, 529.0, 792.0, 467.0), "bottom 4 above the screen's edge, not 1 below it");
    assert_eq!(slot(area_in_root, 1.0, root, 1000.0, on_display), inside, "a window wholly on its display is unchanged by the cut");
    let shadowed = slot(area_in_root, 1.0, root, 1000.0, SlotOptions { inset: 4.0, bottom_inset: Some(6.0), ..plain });
    assert_eq!(shadowed, rect(104.0, 324.0, 792.0, 470.0), "two more at the bottom, under the shadow");
    // The toolbar under which the root reaches is the window's own chrome: it does not scale.
    let under_toolbar = rect(0.0, 52.0 + 120.0, 800.0, 480.0);
    let anchored = slot(under_toolbar, 1.1, root, 1000.0, SlotOptions { anchor: (0.0, 52.0), ..plain });
    assert_eq!(anchored, rect(100.0, 384.0, 880.0, 528.0));
    // The drawn rectangle itself, screen coordinates in, Accessibility coordinates out.
    assert_eq!(
        frame(rect(100.0, 200.0, 800.0, 480.0), 1000.0, Some(display), EDGE_INSET, Some(BOTTOM_INSET)),
        rect(104.0, 324.0, 792.0, 470.0)
    );
    let unanchored = slot(under_toolbar, 1.1, root, 1000.0, plain);
    assert_eq!(unanchored.y - anchored.y, 5.0, "what scaling the toolbar's height too would have cost");
}

#[test]
fn an_app_is_found_where_it_was_chosen_then_by_identifier_and_the_applications_folder_wins() {
    let home = "/Users/me";
    let copies = [
        "/Volumes/Build/Claude.app",
        "/Users/me/Applications/Claude.app",
        "/Users/me/Library/Application Support/Claude/claude-code/2.1.0/claude.app",
        "/Applications/Claude.app",
    ];
    assert_eq!(preferred(&copies, home), Some("/Applications/Claude.app"));
    assert_eq!(preferred(&copies[..3], home), Some("/Users/me/Applications/Claude.app"));
    assert_eq!(preferred(&[copies[2]], home), None, "a copy nested in another app's support folder is not the app");
    assert_eq!(preferred(&[], home), None);

    // A stand-in bundle on disk: read, found where it is, and found again once moved.
    let folder = std::env::temp_dir().join(format!("baboon-docked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let bundle = folder.join("Stand In.app");
    std::fs::create_dir_all(bundle.join("Contents")).unwrap();
    let plist = "<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict>\n<key>CFBundleIdentifier</key>\n<string>sh.baboon.test.standin</string>\n<key>CFBundleName</key>\n<string>Stand &amp; In</string>\n</dict></plist>\n";
    std::fs::write(bundle.join("Contents/Info.plist"), plist).unwrap();
    let path = bundle.to_string_lossy().to_string();
    let read = Entry::from_bundle(&format!("{path}/")).unwrap();
    assert_eq!(
        (read.bundle_id.as_deref(), read.name.as_str(), read.path.as_str()),
        (Some("sh.baboon.test.standin"), "Stand & In", path.as_str())
    );
    assert_eq!(Entry::from_bundle(&folder.to_string_lossy()), None, "a folder that is no app");
    assert_eq!(Entry::from_json(&read.to_json()), Some(read.clone()));
    assert_eq!(locate(&read, home, |_| panic!("still where it was: nothing is looked up")), Some(path.clone()));
    let moved = Entry::new(Some("sh.baboon.test.standin"), "Stand In", "/Applications/Old/Stand In.app");
    assert_eq!(
        locate(&moved, home, |id| vec![format!("/Volumes/Else/{id}.app"), "/Applications/Stand In.app".into()]).as_deref(),
        Some("/Applications/Stand In.app"),
        "found again by identifier"
    );
    assert_eq!(locate(&moved, home, |_| Vec::new()), None);
    assert_eq!(locate(&Entry::new(None, "Bare", "/Applications/Gone.app"), home, |_| panic!("no identifier to look up")), None);
    let _ = std::fs::remove_dir_all(&folder);
}
