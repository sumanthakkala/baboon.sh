//! The top bar's one idea of how much room it has.
//!
//! **Density** is not a fixed breakpoint but a fit. The bar's parts are measured — the project's
//! name, each clock, each tab's title, the readings, the filter, the zoom pill and the buttons —
//! and the densest layout whose parts fit is the one used: *wide* (everything), *regular* (the
//! titled switcher and the buttons, with as many clocks and readings as each side has room for),
//! *snug* (the right-hand buttons folded into one More menu that names every one of them, and a
//! narrower filter), *close* (the filter a glyph too), *compact* (the switcher's glyphs alone,
//! with the narrower filter back) and *tight* (no clock strip, the filter a glyph). The pages'
//! names are the last thing to go but the project's: they are how a new user learns what there
//! is, so the buttons and the clocks give way before them. The switcher sits in the middle of the bar, so what must fit is each side in its half
//! of the window. A fixed breakpoint could not know whether there were three clocks or five, or
//! how long the project's name was.
//!
//! Everything here is in points at actual size: the caller divides the window's width by the
//! zoom, and the one part the zoom does not scale — the window's own buttons — is divided too.

/// How much the bar shows, sparsest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Density {
    Tight,
    Compact,
    Close,
    Snug,
    Regular,
    Wide,
}

/// What is in the bar, for measuring.
#[derive(Debug, Clone, PartialEq)]
pub struct Inventory {
    pub project_name: String,
    /// Each clock's width as the strip draws it (`clock_width`), in the strip's order.
    pub clocks: Vec<f32>,
    /// Each chosen reading's width at its widest value (`stat_width`).
    pub stats: Vec<f32>,
    /// A tab drawn as its glyph alone whatever the density has an empty title.
    pub tab_titles: Vec<String>,
    /// The docked apps chosen for the bar, after the switcher.
    pub top_bar_apps: usize,
    /// Git Ops' count of review requests not looked at, beside its title.
    pub tab_badge: Option<usize>,
    pub has_filter: bool,
    /// The filter is typed in or holding words: its field shows at every density, and what gives
    /// way for it is the rest of the bar.
    pub filter_open: bool,
    /// The terminal button, there with a project.
    pub has_terminal: bool,
    /// The Activity button, while an operation is listed. Never folded.
    pub has_activity: bool,
    pub zoom_percent: String,
}

/// A docked app's launcher in the bar: its icon, the ring around it and the gap either side, all
/// of it the target.
pub const BAR_APP: f32 = 38.0;

/// A page's tab: its drawn glyph's height, the padding at its ends with its title, without it
/// and where every point counts, and the gap to the next.
pub const TAB_GLYPH: f32 = 18.0;
const TAB_INSET: f32 = 14.0;
const TAB_INSET_FOLDED: f32 = 10.0;
const TAB_INSET_TIGHT: f32 = 3.0;
pub const TAB_GAP: f32 = 4.0;
/// What a tab adds beyond those: the gap before its title, its hairline, and a wide glyph.
const TAB_TITLE_GAP: f32 = 5.0;
const TAB_EDGE: f32 = 2.0;
const TAB_GLYPH_EXTRA: f32 = 4.0;

/// The Keep Awake cup.
pub const CUP: f32 = 22.0;

/// What each part of the bar needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Needs {
    pub leading: f32,
    pub principal: f32,
    pub trailing: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub density: Density,
    /// How many of the chosen readings the right-hand side has room for; the rest are behind
    /// the strip's "+N" and, when the bar folds, in the More menu.
    pub stats: usize,
    /// How many clocks the left-hand side has room for.
    pub clocks: usize,
}

/// The room at the bar's start, in pixels the zoom does not scale: the window's own close,
/// minimize and zoom buttons on a Mac, the edge alone on Linux.
pub const TRAFFIC_LIGHTS: f32 = if cfg!(target_os = "macos") { 78.0 } else { 10.0 };
/// One of the window's buttons where the app draws them, and the room they take at the bar's end.
pub const WINDOW_BUTTON: f32 = 38.0;
pub const WINDOW_BUTTONS: f32 = if cfg!(target_os = "macos") { 0.0 } else { 3.0 * WINDOW_BUTTON };
/// The filter's field where the bar folds it to a glyph, while it is in use.
pub const FILTER_OPEN: f32 = 120.0;
/// A little for what rounding adds; folding early is fine, overlapping is not.
const SLACK: f32 = 1.02;
/// The bar's padding at its right edge, the gap between its three groups, between the right-hand
/// controls, and between the project and the clocks.
const EDGE: f32 = 12.0;
const GROUP_GAP: f32 = 10.0;
const ITEM_GAP: f32 = 6.0;
const CLOCK_GAP: f32 = 8.0;
/// What a strip's capsule adds around its clocks or readings, and its "+N".
const STRIP: f32 = 26.0;
const MORE_COUNT: f32 = 24.0;

/// A text's width as the bar's type draws it, a little generous.
pub fn text(string: &str, size: f32) -> f32 {
    (string.chars().count() as f32 * size * 0.585).ceil()
}

/// A clock in the strip: its glyph, its time, the gap, its city (which truncates).
pub fn clock_width(time: &str, city: &str) -> f32 {
    21.0 + time.chars().count() as f32 * 7.8 + 6.0 + (city.chars().count() as f32 * 6.5).min(110.0)
}

/// A reading in the strip: its glyph and the widest value it can show.
pub fn stat_width(widest: &str) -> f32 {
    22.0 + widest.chars().count() as f32 * 7.4
}

/// A reading drawn as a chip per device (the Bluetooth batteries): each measured as a reading,
/// a dash (one chip) while none reports.
pub fn chips_width(widest: &str, chips: usize) -> f32 {
    stat_width(widest) * chips.max(1) as f32
}

/// An icon button: its glyph and the ring around it.
fn icon_button(glyph: f32) -> f32 {
    glyph + 12.0
}

impl Layout {
    pub fn new(density: Density) -> Layout {
        Layout { density, stats: usize::MAX, clocks: usize::MAX }
    }

    /// Tight or compact: the switcher shows glyphs.
    pub fn folds(&self) -> bool {
        self.density <= Density::Compact
    }

    /// Sparser than regular: the buttons fold into the More menu.
    pub fn folds_buttons(&self) -> bool {
        self.density < Density::Regular
    }

    /// The padding at a tab's ends, `alone` when it is drawn as its glyph without a title.
    pub fn tab_inset(&self, alone: bool) -> f32 {
        match (alone, self.density) {
            (_, Density::Tight) => TAB_INSET_TIGHT,
            (true, _) => TAB_INSET_FOLDED,
            (false, _) => TAB_INSET,
        }
    }

    /// A tab of the switcher; its glyph alone without a title.
    fn tab_width(&self, title: &str) -> f32 {
        let alone = self.folds() || title.is_empty();
        let title = if alone { 0.0 } else { TAB_TITLE_GAP + text(title, 13.0) };
        TAB_GLYPH + TAB_GLYPH_EXTRA + TAB_EDGE + TAB_GAP + 2.0 * self.tab_inset(alone) + title
    }

    /// How many clocks the strip shows: what the fit left room for; none, and no strip, when tight.
    pub fn clock_limit(&self) -> usize {
        if self.density == Density::Tight {
            0
        } else {
            self.clocks
        }
    }

    pub fn stat_limit(&self, count: usize) -> usize {
        count.min(self.stats)
    }

    /// The filter field's width; none when tight, where it is a glyph.
    pub fn filter_width(&self) -> Option<f32> {
        match self.density {
            Density::Tight | Density::Close => None,
            Density::Compact | Density::Snug => Some(120.0),
            Density::Regular | Density::Wide => Some(180.0),
        }
    }

    /// What each part of the bar measures in this layout, at `zoom`.
    pub fn needs(&self, zoom: f64, content: &Inventory) -> Needs {
        let inset = TRAFFIC_LIGHTS / zoom.max(0.1) as f32;
        // The project: its glyph, its name, the chevron, inside the capsule's padding.
        let project = (11.0 + 13.0 + 6.0 + text(&content.project_name, 13.0) + 6.0 + 10.0 + 11.0).min(240.0);
        let mut leading = inset + project + GROUP_GAP;
        // The menus' button, where there is no menu bar.
        if !cfg!(target_os = "macos") {
            leading += icon_button(16.0) + CLOCK_GAP;
        }
        let clocks = &content.clocks[..content.clocks.len().min(self.clock_limit())];
        if !clocks.is_empty() {
            leading += CLOCK_GAP + clocks.iter().sum::<f32>() + STRIP;
        }
        // The switcher: a glyph a tab, and its title unless folded.
        let mut principal = 8.0 + content.tab_titles.iter().map(|title| self.tab_width(title)).sum::<f32>();
        if content.top_bar_apps > 0 {
            principal += 2.0 + content.top_bar_apps as f32 * BAR_APP;
        }
        if let Some(badge) = content.tab_badge.filter(|_| !self.folds()) {
            principal += 5.0 + text(&badge.min(99).to_string(), 10.0) + 12.0;
        }
        // The right-hand group: the readings, the filter, the zoom, Activity, the buttons.
        let mut items: Vec<f32> = Vec::new();
        let shown = self.stat_limit(content.stats.len());
        if shown > 0 || !content.stats.is_empty() && self.density > Density::Tight {
            let left_out = if shown < content.stats.len() { MORE_COUNT } else { 0.0 };
            items.push(STRIP + content.stats[..shown].iter().sum::<f32>() + left_out);
        }
        if content.has_filter {
            let folded = if content.filter_open { FILTER_OPEN } else { icon_button(15.0) };
            items.push(self.filter_width().unwrap_or(folded));
        }
        items.push(9.0 + 12.5 + 5.0 + text(&content.zoom_percent, 12.5) + 9.0);
        if content.has_activity {
            items.push(28.0);
        }
        // Refresh stays; the rest fold into More.
        items.push(icon_button(15.0));
        if self.folds_buttons() {
            items.push(icon_button(16.0));
        } else {
            if crate::platform::KEEPS_AWAKE {
                items.push(icon_button(CUP));
            }
            let buttons = if content.has_terminal { 4 } else { 3 };
            items.extend(std::iter::repeat_n(icon_button(16.0), buttons));
        }
        let trailing = EDGE
            + WINDOW_BUTTONS / zoom.max(0.1) as f32
            + items.iter().sum::<f32>()
            + items.len().saturating_sub(1) as f32 * ITEM_GAP
            + GROUP_GAP;
        Needs { leading: leading * SLACK, principal: principal * SLACK, trailing: trailing * SLACK }
    }

    /// Whether this layout's parts fit `width`: the switcher in the middle needs its half-width
    /// on each side, and each side's group must fit in what is left of that half.
    pub fn fits(&self, width: f32, zoom: f64, content: &Inventory) -> bool {
        let need = self.needs(zoom, content);
        width / 2.0 - need.principal / 2.0 >= need.leading.max(need.trailing)
    }

    /// The fullest bar that fits `width` (points at actual size). Density decides the switcher
    /// (titles or glyphs) and whether the buttons fold; within it each side takes as much as it
    /// has room for — clocks on the left, readings on the right — rather than a fixed count per
    /// density. A density is kept while it leaves room for one clock and two readings (all of
    /// them, when fewer are chosen); the two that fold the buttons to keep the pages' names let
    /// the clocks go as well. Nothing fitting that, the tightest bar with what fits. It is
    /// *wide* when every clock and reading is showing too.
    pub fn resolve(width: f32, zoom: f64, content: &Inventory) -> Layout {
        // An unbounded or empty width is answered, not trapped on.
        if !width.is_finite() || width <= 0.0 {
            return Layout { density: Density::Regular, stats: content.stats.len(), clocks: content.clocks.len() };
        }
        let best = |density: Density| -> Option<(usize, usize)> {
            let probe = Layout { density, stats: 0, clocks: 0 };
            let half = width / 2.0 - probe.needs(zoom, content).principal / 2.0;
            let most = |total: usize, side: &dyn Fn(usize) -> f32| (0..=total).rev().find(|count| side(*count) <= half);
            let clocks = most(if density == Density::Tight { 0 } else { content.clocks.len() }, &|count| {
                Layout { density, stats: 0, clocks: count }.needs(zoom, content).leading
            })?;
            let stats = most(content.stats.len(), &|count| Layout { density, stats: count, clocks: 0 }.needs(zoom, content).trailing)?;
            Some((clocks, stats))
        };
        for density in [Density::Regular, Density::Snug, Density::Close, Density::Compact] {
            if let Some((clocks, stats)) = best(density) {
                let clock = if matches!(density, Density::Snug | Density::Close) { 0 } else { content.clocks.len().min(1) };
                if clocks >= clock && stats >= content.stats.len().min(2) {
                    let full = clocks == content.clocks.len() && stats == content.stats.len() && density == Density::Regular;
                    return Layout { density: if full { Density::Wide } else { density }, stats, clocks };
                }
            }
        }
        let stats = best(Density::Tight).map_or(0, |(_, stats)| stats);
        Layout { density: Density::Tight, stats, clocks: 0 }
    }
}

/// The narrowest window the bar fits in: wider where it also holds the window's own buttons.
pub const SMALLEST_WINDOW: f32 = if cfg!(target_os = "macos") { 720.0 } else { 880.0 };

#[cfg(test)]
mod tests {
    use super::*;

    fn clocks(cities: &[&str]) -> Vec<f32> {
        cities.iter().map(|city| clock_width("12:59 PM", city)).collect()
    }

    /// The narrowest window the app allows, with everything that never folds away on show.
    #[test]
    fn the_smallest_window_holds_the_bar_while_an_operation_runs() {
        let content = Inventory {
            project_name: "Demo".into(),
            clocks: Vec::new(),
            stats: Vec::new(),
            tab_titles: ["Pods", "Repositories", "Git Ops", "Silicon Burn", "Grotto"].map(String::from).into(),
            top_bar_apps: 0,
            tab_badge: None,
            has_filter: true,
            filter_open: false,
            has_terminal: true,
            has_activity: true,
            zoom_percent: "100%".into(),
        };
        let layout = Layout::resolve(SMALLEST_WINDOW, 1.0, &content);
        assert!(layout.fits(SMALLEST_WINDOW, 1.0, &content), "{layout:?} {:?}", layout.needs(1.0, &content));
    }

    fn sample() -> Inventory {
        Inventory {
            project_name: "Acme Lending".into(),
            clocks: clocks(&["Toronto", "Vancouver", "Kolkata"]),
            stats: Vec::new(),
            tab_titles: ["Pods", "Repositories", "Git Ops", "Silicon Burn", "Pulse Deck"].map(String::from).to_vec(),
            top_bar_apps: 0,
            tab_badge: None,
            has_filter: true,
            filter_open: false,
            has_terminal: true,
            has_activity: false,
            zoom_percent: "100%".into(),
        }
    }

    #[test]
    fn the_bluetooth_reading_is_measured_as_a_chip_per_device() {
        let layout = Layout::new(Density::Wide);
        let mut content = sample();
        content.stats = vec![stat_width("100%")];
        let without = layout.needs(1.0, &content).trailing;
        content.stats.push(chips_width("100%", 0));
        let none = layout.needs(1.0, &content).trailing;
        assert!(none > without, "no device is one dash, measured as one chip");
        content.stats[1] = chips_width("100%", 3);
        assert!(layout.needs(1.0, &content).trailing > none + 80.0, "two more chips");
    }

    #[test]
    fn the_densest_layout_that_fits_is_chosen_and_never_a_wider_one_as_the_window_narrows() {
        // Five clocks, so that wide (every clock) and regular (fewer) differ.
        let mut full = sample();
        full.clocks = clocks(&["Toronto", "Vancouver", "Kolkata", "London", "Tokyo"]);
        let (mut last, mut last_clocks, mut seen) = (Density::Wide, usize::MAX, Vec::new());
        for width in (700..=3400).rev().step_by(10) {
            let layout = Layout::resolve(width as f32, 1.0, &full);
            assert!(layout.density <= last, "at {width} the bar got fuller as the window narrowed");
            assert!(
                layout.fits(width as f32, 1.0, &full) || layout.density == Density::Tight,
                "at {width} a layout was chosen that does not fit"
            );
            if layout.density == last {
                assert!(layout.clock_limit() <= last_clocks, "at {width} a clock came back as the window narrowed");
            }
            last_clocks = layout.clock_limit();
            if seen.last() != Some(&layout.density) {
                seen.push(layout.density);
            }
            last = layout.density;
        }
        let every = [Density::Wide, Density::Regular, Density::Snug, Density::Close, Density::Compact, Density::Tight];
        assert_eq!(seen, every, "every density has its range, in order");
        assert_eq!(Layout::resolve(2863.0, 1.0, &sample()).density, Density::Wide);
        assert_eq!(Layout::resolve(700.0, 1.0, &sample()).density, Density::Tight);
        // With every clock showing there is nothing between wide and regular to choose.
        assert_eq!(Layout::new(Density::Wide).needs(1.0, &sample()).leading, Layout::new(Density::Regular).needs(1.0, &sample()).leading);
    }

    /// Every page's tab is on for a new user, whose window is a laptop's: the names stay, and
    /// what gives way for them is the buttons.
    #[test]
    fn every_page_is_named_in_a_laptops_window() {
        let mut content = sample();
        content.project_name = "Acme".into();
        let pages = crate::window::MainView::ALL
            .iter()
            .filter(|view| crate::platform::DRIVES_WINDOWS || **view != crate::window::MainView::DockedApps);
        content.tab_titles = pages.map(|view| view.title().to_string()).collect();
        // The window's own buttons are in the bar on Linux, and the Docked Apps tab is not.
        let at = if cfg!(target_os = "macos") { [1400.0, 1512.0, 1728.0] } else { [1440.0, 1600.0, 1728.0] };
        for (width, density) in at.into_iter().zip([Density::Close, Density::Snug, Density::Snug]) {
            let layout = Layout::resolve(width, 1.0, &content);
            assert_eq!(layout.density, density, "at {width}");
            assert!(!layout.folds() && layout.folds_buttons() && layout.fits(width, 1.0, &content));
        }
    }

    #[test]
    fn a_fixed_breakpoint_could_not_have_known_what_the_bar_holds() {
        let content = sample();
        let narrowest = |inventory: &Inventory, density: Density| {
            (600..4000).find(|width| Layout::new(density).fits(*width as f32, 1.0, inventory)).unwrap_or(usize::MAX)
        };
        // Three clocks, five titled tabs and every button need a wide window; just under it the
        // bar folds rather than overlapping.
        let regular = narrowest(&content, Density::Regular);
        assert!(!Layout::new(Density::Regular).fits(regular as f32 - 1.0, 1.0, &content));
        assert!(Layout::resolve(regular as f32, 1.0, &content).density >= Density::Regular);
        // Lighter content — no clocks, four tabs, a short name — keeps the regular bar down to
        // a narrower window than the full content does.
        let mut lighter = content.clone();
        lighter.clocks.clear();
        lighter.tab_titles.truncate(4);
        lighter.project_name = "Baboon".into();
        assert!(narrowest(&lighter, Density::Regular) < regular);
        assert!(narrowest(&content, Density::Compact) < regular);
        assert!(narrowest(&content, Density::Tight) < narrowest(&content, Density::Compact));
    }

    #[test]
    fn each_side_must_fit_its_half_because_the_switcher_is_centred() {
        // Five clocks make the leading group far wider than the trailing one; the width that
        // fits is set by the wider side, not by the sum of both.
        let mut heavy_left = sample();
        heavy_left.clocks = clocks(&["Los Angeles 1", "Los Angeles 2", "Los Angeles 3", "Los Angeles 4", "Los Angeles 5"]);
        let wide = Layout::new(Density::Wide);
        let need = wide.needs(1.0, &heavy_left);
        assert!(need.leading > need.trailing);
        let just_fits = (need.leading + need.principal / 2.0) * 2.0;
        assert!(wide.fits(just_fits + 1.0, 1.0, &heavy_left));
        assert!(!wide.fits(just_fits - 2.0, 1.0, &heavy_left));
        assert!(just_fits > need.leading + need.principal + need.trailing, "the centred switcher wastes the lighter side");
    }

    #[test]
    fn a_zoomed_bar_folds_sooner() {
        let content = sample();
        for window in (1200..=2600).step_by(100) {
            // The window is so many pixels; zoomed in, the bar has fewer points to lay out in.
            let plain = Layout::resolve(window as f32, 1.0, &content);
            let big = Layout::resolve(window as f32 / 1.2, 1.2, &content);
            assert!(big.density <= plain.density, "at {window}, zoomed in, the bar holds no more than at 100%");
        }
        // The window's own buttons do not grow with the zoom, so they take fewer of its points.
        assert!(Layout::new(Density::Regular).needs(1.2, &content).leading < Layout::new(Density::Regular).needs(1.0, &content).leading);
    }

    #[test]
    fn what_each_density_shows() {
        let content = sample();
        let all = [Density::Tight, Density::Compact, Density::Regular, Density::Wide].map(Layout::new);
        assert_eq!(all.map(|layout| layout.folds()), [true, true, false, false]);
        assert_eq!(all[0].clock_limit(), 0, "no strip at all when tight");
        assert_eq!(Layout { density: Density::Compact, stats: 0, clocks: 2 }.clock_limit(), 2, "otherwise what the fit left room for");
        assert_eq!(Layout { density: Density::Regular, stats: 3, clocks: 0 }.stat_limit(5), 3);
        assert_eq!(all.map(|layout| layout.filter_width()), [None, Some(120.0), Some(180.0), Some(180.0)]);
        // A narrower window keeps the titled switcher longer by showing fewer clocks, not none.
        let layouts: Vec<Layout> = (1000..=3000).rev().step_by(20).map(|width| Layout::resolve(width as f32, 1.0, &content)).collect();
        assert!(layouts.iter().any(|layout| !layout.folds() && layout.clock_limit() < 3), "a titled bar with fewer clocks exists");
        assert_eq!(Layout::resolve(f32::INFINITY, 1.0, &content).density, Density::Regular, "an unbounded width is answered");
        assert_eq!(Layout::resolve(0.0, 1.0, &content).density, Density::Regular);
    }

    #[test]
    fn readings_take_what_the_right_hand_side_has_room_for() {
        let mut content = sample();
        content.clocks.clear();
        content.stats = ["100%", "64.0 GB", "999 GB", "100°", "100%"].iter().map(|widest| stat_width(widest)).collect();
        let mut last = (Density::Wide, usize::MAX);
        for width in (700..=3000).rev().step_by(10) {
            let layout = Layout::resolve(width as f32, 1.0, &content);
            if layout.density != Density::Tight {
                assert!(layout.stat_limit(5) >= 2, "at {width} a density was kept without room for two readings");
            }
            assert!(layout.density != last.0 || layout.stat_limit(5) <= last.1, "at {width} a reading came back in the same bar");
            last = (layout.density, layout.stat_limit(5));
        }
        assert_eq!(Layout::resolve(3000.0, 1.0, &content).stat_limit(5), 5);
        // Activity is never folded: it takes its room at every density.
        let mut busy = content.clone();
        busy.has_activity = true;
        for density in [Density::Tight, Density::Compact, Density::Regular] {
            assert!(Layout::new(density).needs(1.0, &busy).trailing > Layout::new(density).needs(1.0, &content).trailing);
        }
    }
}
