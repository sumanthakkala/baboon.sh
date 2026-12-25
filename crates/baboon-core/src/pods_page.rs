//! The Pods page's order and scope: this project's pods or every project's under its own
//! header, review pods apart from your own, pinned ones first, the rest sorted; and a tile's
//! one-line picture of what is going on in a pod. Pure, so what goes where is a test.

use crate::engine::Engine;
use crate::models::{Pod, Project};
use serde_json::{json, Value};
use std::cmp::Ordering;

/// Whether Pods and Repositories list the selected project alone or every project at once,
/// each under its own header. One setting for both; persisted, because it is a way of working
/// rather than a passing filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProjectScope {
    #[default]
    Current,
    All,
}

impl ProjectScope {
    pub const ALL: [ProjectScope; 2] = [ProjectScope::Current, ProjectScope::All];

    pub fn raw(self) -> &'static str {
        match self {
            ProjectScope::Current => "current",
            ProjectScope::All => "all",
        }
    }

    pub fn from_raw(raw: &str) -> ProjectScope {
        if raw == "all" {
            ProjectScope::All
        } else {
            ProjectScope::Current
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ProjectScope::Current => "This project",
            ProjectScope::All => "All projects",
        }
    }
}

/// The kinds the Pods view keeps apart: the pods you work in, the ones Git Ops made to review
/// somebody's pull request, and — not pods at all — the project's routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PodKind {
    #[default]
    Work,
    Reviews,
    Routines,
}

impl PodKind {
    pub const ALL: [PodKind; 3] = [PodKind::Work, PodKind::Reviews, PodKind::Routines];

    pub fn raw(self) -> &'static str {
        match self {
            PodKind::Work => "work",
            PodKind::Reviews => "reviews",
            PodKind::Routines => "routines",
        }
    }

    /// A value this build does not know reads back as your own pods.
    pub fn from_raw(raw: &str) -> PodKind {
        match raw {
            "reviews" => PodKind::Reviews,
            "routines" => PodKind::Routines,
            _ => PodKind::Work,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PodKind::Work => "Pods",
            PodKind::Reviews => "Reviews",
            PodKind::Routines => "Routines",
        }
    }
}

/// How unpinned pods are ordered. Pinned ones always lead, in the same order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PodSort {
    /// Newest first — the order a scan gives.
    #[default]
    Newest,
    /// A to Z by name, for finding one you know the name of.
    Name,
    /// Where an agent is working or waiting first, then newest: where you were just now.
    Active,
}

impl PodSort {
    pub const ALL: [PodSort; 3] = [PodSort::Newest, PodSort::Name, PodSort::Active];

    pub fn raw(self) -> &'static str {
        match self {
            PodSort::Newest => "newest",
            PodSort::Name => "name",
            PodSort::Active => "active",
        }
    }

    /// A value from a newer build falls back rather than failing the file.
    pub fn from_raw(raw: &str) -> PodSort {
        match raw {
            "name" => PodSort::Name,
            "active" => PodSort::Active,
            _ => PodSort::Newest,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PodSort::Newest => "Newest first",
            PodSort::Name => "Name A–Z",
            PodSort::Active => "Agents at work first",
        }
    }
}

/// A pod Git Ops made to review a pull request.
pub fn is_review(pod: &Pod) -> bool {
    pod.record.as_ref().is_some_and(|record| record.extra.get("review").is_some_and(|review| !review.is_null()))
}

/// A project's pods as the Pods view lays them out: the pinned ones, then the rest in the
/// chosen order, of the one kind showing.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrangement {
    pub pinned: Vec<Pod>,
    pub rest: Vec<Pod>,
}

impl Arrangement {
    /// Rows of the unpinned pods shown before "Show more".
    pub const FOLDED_ROWS: usize = 2;

    pub fn arrange(pods: &[Pod], kind: PodKind, sort: PodSort, active: impl Fn(&Pod) -> bool) -> Arrangement {
        let mut of_kind: Vec<(Pod, String, bool)> = pods
            .iter()
            .filter(|pod| is_review(pod) == (kind == PodKind::Reviews))
            .map(|pod| (pod.clone(), pod.created_at(), false))
            .collect();
        fn newer(a: &(Pod, String, bool), b: &(Pod, String, bool)) -> Ordering {
            b.1.cmp(&a.1).then_with(|| a.0.slug.cmp(&b.0.slug))
        }
        match sort {
            PodSort::Newest => of_kind.sort_by(newer),
            PodSort::Name => of_kind.sort_by(|a, b| crate::files::natural_compare(&a.0.name(), &b.0.name()).then_with(|| newer(a, b))),
            PodSort::Active => {
                for entry in &mut of_kind {
                    entry.2 = active(&entry.0);
                }
                of_kind.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| newer(a, b)));
            }
        }
        let (pinned, rest): (Vec<_>, Vec<_>) = of_kind.into_iter().map(|entry| entry.0).partition(Pod::is_pinned);
        Arrangement { pinned, rest }
    }

    /// The unpinned pods on show: two rows of them unless expanded or searching, and how many
    /// are behind "Show more" (none when nothing folds).
    pub fn visible_rest(&self, columns: usize, expanded: bool, searching: bool) -> (&[Pod], Option<usize>) {
        let limit = Self::FOLDED_ROWS * columns.max(1);
        let folding = !searching && self.rest.len() > limit;
        if folding && !expanded {
            (&self.rest[..limit], Some(self.rest.len() - limit))
        } else {
            (&self.rest, folding.then(|| self.rest.len() - limit))
        }
    }
}

/// How many tiles a row holds, from the width: the adaptive grid's arithmetic.
pub fn columns(width: f64, tile_minimum: f64, spacing: f64) -> usize {
    let fit = ((width + spacing) / (tile_minimum + spacing)).floor();
    if fit.is_finite() && fit >= 1.0 {
        fit as usize
    } else {
        1
    }
}

/// Whether a pod answers the filter typed in the top bar: its name, slug, branch, tickets or
/// repositories. `query` is trimmed and lower-cased by the caller.
pub fn matches(pod: &Pod, query: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(query);
    has(&pod.name())
        || has(&pod.slug)
        || pod.branch().is_some_and(|branch| has(&branch))
        || pod.issues().iter().any(|issue| has(&issue.identifier) || has(&issue.title))
        || pod.members.iter().any(|member| has(&member.repo_name))
}

/// One project's pods, for the Pods view when it shows every project under its own header.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub project: Project,
    pub pods: Vec<Pod>,
}

/// The groups to draw: every one, each filtered by the search. While a search is on, a project
/// with nothing matching drops out; otherwise an empty project keeps its header.
pub fn filtered(groups: &[Group], search: &str) -> Vec<Group> {
    let query = search.trim().to_lowercase();
    if query.is_empty() {
        return groups.to_vec();
    }
    groups
        .iter()
        .filter_map(|group| {
            let pods: Vec<Pod> = group.pods.iter().filter(|pod| matches(pod, &query)).cloned().collect();
            (!pods.is_empty()).then(|| Group { project: group.project.clone(), pods })
        })
        .collect()
}

/// A tile's one-line picture of a pod: how many agents are working or waiting, how many
/// servers are up, how many shells are open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct LiveSummary {
    pub working_agents: usize,
    pub waiting_agents: usize,
    pub servers: usize,
    pub shells: usize,
}

impl LiveSummary {
    pub fn agents(&self) -> usize {
        self.working_agents + self.waiting_agents
    }

    pub fn is_empty(&self) -> bool {
        self.agents() == 0 && self.servers == 0 && self.shells == 0
    }

    pub fn add(&mut self, other: &LiveSummary) {
        self.working_agents += other.working_agents;
        self.waiting_agents += other.waiting_agents;
        self.servers += other.servers;
        self.shells += other.shells;
    }

    /// "1 agent working · 2 servers" and the like; none when nothing is going on.
    pub fn summary(&self) -> Option<String> {
        let plural = |count: usize| if count == 1 { "" } else { "s" };
        let mut parts = Vec::new();
        if self.working_agents > 0 {
            parts.push(format!("{} agent{} working", self.working_agents, plural(self.working_agents)));
        }
        if self.waiting_agents > 0 {
            parts.push(format!("{} waiting", self.waiting_agents));
        }
        if self.servers > 0 {
            parts.push(format!("{} server{}", self.servers, plural(self.servers)));
        }
        if self.shells > 0 {
            parts.push(format!("{} shell{}", self.shells, plural(self.shells)));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// "3 projects · 12 pods", or "12 pods" for one project: the scope bar's count.
pub fn scope_caption(scope: ProjectScope, projects: usize, count: usize, noun: &str) -> String {
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    match scope {
        ProjectScope::All => format!("{projects} project{} · {count} {noun}{}", plural(projects), plural(count)),
        ProjectScope::Current => format!("{count} {noun}{}", plural(count)),
    }
}

impl Engine {
    fn page_setting(&self, key: &str) -> Option<&str> {
        self.state.extra.get("settings").and_then(|settings| settings.get(key)).and_then(Value::as_str)
    }

    fn write_page_setting(&mut self, key: &str, value: &str) -> bool {
        if self.page_setting(key) == Some(value) {
            return false;
        }
        let settings = self.state.extra.entry("settings".to_string()).or_insert_with(|| json!({}));
        if let Some(settings) = settings.as_object_mut() {
            settings.insert(key.to_string(), json!(value));
        }
        self.save_quietly();
        true
    }

    pub fn project_scope(&self) -> ProjectScope {
        ProjectScope::from_raw(self.page_setting("podsScope").unwrap_or(""))
    }

    pub fn set_project_scope(&mut self, scope: ProjectScope) -> bool {
        self.write_page_setting("podsScope", scope.raw())
    }

    pub fn pods_kind(&self) -> PodKind {
        PodKind::from_raw(self.page_setting("podsKind").unwrap_or(""))
    }

    pub fn set_pods_kind(&mut self, kind: PodKind) -> bool {
        self.write_page_setting("podsKind", kind.raw())
    }

    pub fn pods_sort(&self) -> PodSort {
        PodSort::from_raw(self.page_setting("podsSort").unwrap_or(""))
    }

    pub fn set_pods_sort(&mut self, sort: PodSort) -> bool {
        self.write_page_setting("podsSort", sort.raw())
    }

    /// Every worktree of every project scanned, main checkouts included.
    pub fn all_worktrees(&self) -> Vec<&crate::models::Worktree> {
        let mut ids: Vec<&uuid::Uuid> = self.scans.keys().collect();
        ids.sort();
        ids.into_iter().flat_map(|id| self.scans[id].worktrees.values().flatten()).collect()
    }

    /// Their paths, in order, each once.
    pub fn all_worktree_paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.all_worktrees().into_iter().map(|worktree| worktree.path.clone()).collect();
        paths.sort();
        paths.dedup();
        paths
    }

    /// Pins a pod to the top of the Pods view, or lets it go. A pod with no record yet (found
    /// on disk, never named here) gets one. The scans in hand take the change at once.
    pub fn set_pod_pinned(&mut self, project: uuid::Uuid, slug: &str, pinned: bool) -> bool {
        let found = self.scans.get(&project).and_then(|scan| scan.pods.iter().find(|pod| pod.slug == slug)).cloned();
        match self.state.pods.iter_mut().find(|record| record.project_id == project && record.slug == slug) {
            Some(record) if record.pinned == pinned => return false,
            Some(record) => record.pinned = pinned,
            None => {
                let Some(pod) = found else { return false };
                let mut record = crate::models::PodRecord::new(project, slug, &pod.name(), &pod.branch().unwrap_or_default(), Vec::new());
                record.pinned = pinned;
                self.state.pods.push(record);
            }
        }
        self.save_quietly();
        let record = self.state.pods.iter().find(|record| record.project_id == project && record.slug == slug).cloned();
        if let Some(pod) = self.scans.get_mut(&project).and_then(|scan| scan.pods.iter_mut().find(|pod| pod.slug == slug)) {
            pod.record = record;
        }
        true
    }

    /// Renames a pod: its record's name, the slug again when the name is cleared.
    pub fn rename_pod(&mut self, project: uuid::Uuid, slug: &str, name: &str) -> bool {
        let Some(record) = self.state.pods.iter_mut().find(|record| record.project_id == project && record.slug == slug) else {
            return false;
        };
        let name = if name.trim().is_empty() { slug } else { name.trim() };
        if record.name == name {
            return false;
        }
        record.name = name.to_string();
        let record = record.clone();
        self.save_quietly();
        if let Some(pod) = self.scans.get_mut(&project).and_then(|scan| scan.pods.iter_mut().find(|pod| pod.slug == slug)) {
            pod.record = Some(record);
        }
        true
    }

    /// Forgets a pod whose folders are gone: its record leaves the file, and the pod with no
    /// folder leaves the scan in hand. False when there was no record to forget.
    pub fn forget_pod_record(&mut self, project: uuid::Uuid, slug: &str) -> bool {
        let before = self.state.pods.len();
        self.state.pods.retain(|record| !(record.project_id == project && record.slug == slug));
        if self.state.pods.len() == before {
            return false;
        }
        self.save_quietly();
        if let Some(scan) = self.scans.get_mut(&project) {
            scan.pods.retain(|pod| !(pod.slug == slug && pod.is_missing_on_disk()));
            for pod in scan.pods.iter_mut().filter(|pod| pod.slug == slug) {
                pod.record = None;
            }
        }
        true
    }

    /// The projects the Pods and Repositories views list: the selected one alone, or every
    /// project when the scope is "All projects".
    pub fn projects_in_scope(&self) -> Vec<&Project> {
        let Some(current) = self.selected_project() else { return Vec::new() };
        match self.project_scope() {
            ProjectScope::All => self.state.projects.iter().collect(),
            ProjectScope::Current => vec![current],
        }
    }

    /// The Pods view's groups, one per project in scope, each in the order the scan gave. A
    /// project not scanned yet has an empty group.
    pub fn pod_groups(&self) -> Vec<Group> {
        self.projects_in_scope().into_iter().map(|project| self.pod_group(project)).collect()
    }

    /// The scanned projects the Pods view is not listing now. A tab of the strip stays open
    /// whichever project is selected, so what it shows is found here when it is not above.
    pub fn pod_groups_elsewhere(&self) -> Vec<Group> {
        let listed: Vec<uuid::Uuid> = self.projects_in_scope().iter().map(|project| project.id).collect();
        self.state
            .projects
            .iter()
            .filter(|project| !listed.contains(&project.id) && self.scans.contains_key(&project.id))
            .map(|project| self.pod_group(project))
            .collect()
    }

    fn pod_group(&self, project: &Project) -> Group {
        Group { project: project.clone(), pods: self.scans.get(&project.id).map(|scan| scan.pods.clone()).unwrap_or_default() }
    }

    /// The projects the open tabs belong to, whichever is selected: a pod's own, and the one a
    /// worktree's folder is under.
    pub fn projects_with_tabs(&self) -> Vec<uuid::Uuid> {
        use crate::panes::Target;
        let open = self.window().open;
        let holds = |project: &Project| {
            open.iter().any(|target| match target {
                Target::Pod { project_id, .. } => *project_id == project.id,
                Target::Worktree { path } => std::path::Path::new(path).starts_with(project.root()),
                Target::Space { .. } => false,
            })
        };
        self.state.projects.iter().filter(|project| holds(project)).map(|project| project.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PodRecord;
    use uuid::Uuid;

    fn pod(project: Uuid, slug: &str, name: Option<&str>, age: i64, pinned: bool, review: bool) -> Pod {
        let mut record = PodRecord::new(project, slug, name.unwrap_or(slug), slug, vec![]);
        record.created_at = crate::time::from_unix(1_000_000 - age);
        record.pinned = pinned;
        if review {
            record.extra.insert("review".into(), json!({ "repo": "o/r", "number": 1 }));
        }
        Pod { slug: slug.into(), project_id: project, record: Some(record), members: vec![] }
    }

    fn slugs(pods: &[Pod]) -> Vec<&str> {
        pods.iter().map(|pod| pod.slug.as_str()).collect()
    }

    #[test]
    fn review_pods_are_kept_apart_and_pinned_ones_lead() {
        let p = Uuid::new_v4();
        let pods = [
            pod(p, "old", None, 300, false, false),
            pod(p, "new", None, 10, false, false),
            pod(p, "pin", None, 500, true, false),
            pod(p, "pr-1", None, 1, false, true),
            pod(p, "pr-2", None, 2, true, true),
        ];
        let work = Arrangement::arrange(&pods, PodKind::Work, PodSort::Newest, |_| false);
        assert_eq!(slugs(&work.pinned), ["pin"]);
        assert_eq!(slugs(&work.rest), ["new", "old"], "no review pod among your own");
        let reviews = Arrangement::arrange(&pods, PodKind::Reviews, PodSort::Newest, |_| false);
        assert_eq!(slugs(&reviews.pinned), ["pr-2"]);
        assert_eq!(slugs(&reviews.rest), ["pr-1"]);
    }

    #[test]
    fn the_sort_orders() {
        let p = Uuid::new_v4();
        let pods = [
            pod(p, "b", Some("Billing fix"), 1, false, false),
            pod(p, "a", Some("auth rework"), 3, false, false),
            pod(p, "c", Some("Checkout 10"), 2, false, false),
            pod(p, "d", Some("Checkout 9"), 4, false, false),
        ];
        assert_eq!(slugs(&Arrangement::arrange(&pods, PodKind::Work, PodSort::Newest, |_| false).rest), ["b", "c", "a", "d"]);
        assert_eq!(
            slugs(&Arrangement::arrange(&pods, PodKind::Work, PodSort::Name, |_| false).rest),
            ["a", "b", "d", "c"],
            "case-blind, and numbers in names read as numbers"
        );
        assert_eq!(
            slugs(&Arrangement::arrange(&pods, PodKind::Work, PodSort::Active, |pod| pod.slug == "d" || pod.slug == "a").rest),
            ["a", "d", "b", "c"],
            "where agents are at work first, newest within each"
        );
    }

    #[test]
    fn two_rows_show_and_the_rest_fold_unless_searching() {
        let p = Uuid::new_v4();
        let pods: Vec<Pod> = (0..9).map(|index| pod(p, &format!("p{index}"), None, index, false, false)).collect();
        let arrangement = Arrangement::arrange(&pods, PodKind::Work, PodSort::Newest, |_| false);
        let (shown, hidden) = arrangement.visible_rest(3, false, false);
        assert_eq!((shown.len(), hidden), (6, Some(3)));
        assert_eq!(arrangement.visible_rest(3, true, false), (&arrangement.rest[..], Some(3)), "open: all, and the bar stays to fold back");
        assert_eq!(arrangement.visible_rest(3, false, true), (&arrangement.rest[..], None), "a search shows everything that matches");
        assert_eq!(arrangement.visible_rest(5, false, false).1, None, "nothing to fold");
        assert_eq!((columns(1100.0, 340.0, 16.0), columns(300.0, 340.0, 16.0), columns(f64::INFINITY, 340.0, 16.0)), (3, 1, 1));
    }

    #[test]
    fn the_filter_reads_names_branches_tickets_and_repositories() {
        let p = Uuid::new_v4();
        let mut one = pod(p, "fix-login", Some("Fix Login"), 1, false, false);
        one.record.as_mut().unwrap().branch = Some("feature/ENG-12-login".into());
        one.record.as_mut().unwrap().issues = vec![serde_json::from_value(json!({ "id": "1", "identifier": "ENG-12", "title": "Login loops forever", "url": "", "branchName": "", "stateName": "", "stateType": "" })).unwrap()];
        for query in ["login", "eng-12", "feature/", "loops"] {
            assert!(matches(&one, query), "{query}");
        }
        assert!(!matches(&one, "billing"));
        let project = Project::new("T", "/t");
        let groups = [
            Group { project: project.clone(), pods: vec![one.clone(), pod(p, "other", None, 2, false, false)] },
            Group { project, pods: vec![] },
        ];
        assert_eq!(filtered(&groups, "  ").len(), 2, "no search: an empty project keeps its header");
        let found = filtered(&groups, " LOGIN ");
        assert_eq!((found.len(), slugs(&found[0].pods)), (1, vec!["fix-login"]));
    }

    #[test]
    fn refresh_scans_every_project_in_scope() {
        let (mut engine, _home) = crate::board::tests::engine("pods-scope", false);
        let other = Uuid::parse_str(crate::board::tests::OTHER).unwrap();
        engine.refresh();
        assert!(!engine.scans.contains_key(&other), "the current project alone");
        engine.set_project_scope(ProjectScope::All);
        engine.refresh();
        assert!(engine.scans.contains_key(&other), "with All projects on, the others are scanned too, not left as empty groups");
    }

    #[test]
    fn a_project_with_a_tab_open_is_scanned_whichever_is_selected() {
        use crate::panes::Target;
        let (mut engine, _home) = crate::board::tests::engine("pods-tabs", false);
        let other = Uuid::parse_str(crate::board::tests::OTHER).unwrap();
        let mut window = engine.window();
        window.open = vec![Target::Pod { project_id: other, slug: "spike".into() }];
        engine.set_window(&window);
        assert_eq!(engine.projects_with_tabs(), [other]);
        engine.refresh();
        assert!(engine.scans.contains_key(&other), "its tab has a name and worktrees to show");
        assert_eq!(engine.pod_groups().len(), 1, "the page still lists the selected project alone");
        assert_eq!(engine.pod_groups_elsewhere().iter().map(|group| group.project.id).collect::<Vec<_>>(), [other]);
    }

    #[test]
    fn the_choices_are_remembered_and_an_older_file_reads() {
        let (mut engine, home) = crate::board::tests::engine("pods-page", true);
        assert_eq!(
            (engine.project_scope(), engine.pods_kind(), engine.pods_sort()),
            (ProjectScope::Current, PodKind::Work, PodSort::Newest)
        );
        assert_eq!(engine.pod_groups().len(), 1);
        assert!(engine.set_project_scope(ProjectScope::All) && !engine.set_project_scope(ProjectScope::All));
        assert!(engine.set_pods_kind(PodKind::Reviews) && engine.set_pods_sort(PodSort::Name));
        let back = Engine::open(engine.data_dir()).unwrap();
        assert_eq!((back.project_scope(), back.pods_kind(), back.pods_sort()), (ProjectScope::All, PodKind::Reviews, PodSort::Name));
        assert_eq!(engine.pod_groups().len(), engine.state.projects.len(), "every project, each under its own header");
        // Pinning and renaming reach the scan in hand at once, and the file.
        let project = engine.state.projects[0].id;
        if let Some(slug) = engine.pods().first().map(|pod| pod.slug.clone()) {
            assert!(engine.set_pod_pinned(project, &slug, true) && !engine.set_pod_pinned(project, &slug, true));
            assert!(engine.pod(&slug).unwrap().is_pinned());
            assert!(engine.rename_pod(project, &slug, "  Renamed  ") && !engine.rename_pod(project, &slug, "Renamed"));
            assert_eq!(engine.pod(&slug).unwrap().name(), "Renamed");
            assert!(engine.rename_pod(project, &slug, " "));
            assert_eq!(engine.pod(&slug).unwrap().name(), slug, "cleared: the slug again");
            assert!(Engine::open(engine.data_dir()).unwrap().state.pods.iter().any(|record| record.slug == slug && record.pinned));
            // Forgetting takes the record out of the file; a pod with folders is still a pod.
            assert!(engine.forget_pod_record(project, &slug) && !engine.forget_pod_record(project, &slug));
            assert!(!Engine::open(engine.data_dir()).unwrap().state.pods.iter().any(|record| record.slug == slug));
            assert!(engine.pod(&slug).is_some_and(|pod| !pod.is_pinned()));
        }
        assert!(!engine.set_pod_pinned(project, "no-such-pod", true));
        assert_eq!(
            (PodSort::from_raw("someday"), PodKind::from_raw("later")),
            (PodSort::Newest, PodKind::Work),
            "a value from a newer build falls back"
        );
        drop(home);
    }

    #[test]
    fn a_tile_says_what_is_going_on_in_one_line() {
        let mut summary = LiveSummary::default();
        assert!(summary.is_empty() && summary.summary().is_none());
        summary.add(&LiveSummary { working_agents: 1, waiting_agents: 0, servers: 2, shells: 0 });
        assert_eq!(summary.summary().as_deref(), Some("1 agent working · 2 servers"));
        summary.add(&LiveSummary { working_agents: 1, waiting_agents: 3, servers: 0, shells: 1 });
        assert_eq!(summary.summary().as_deref(), Some("2 agents working · 3 waiting · 2 servers · 1 shell"));
        assert_eq!(summary.agents(), 5);
        assert_eq!(scope_caption(ProjectScope::All, 3, 1, "pod"), "3 projects · 1 pod");
        assert_eq!(scope_caption(ProjectScope::Current, 3, 12, "routine"), "12 routines");
    }
}
