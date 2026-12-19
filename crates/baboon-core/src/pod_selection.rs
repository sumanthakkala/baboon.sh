//! Pods chosen on the Pods page to delete together: the page owns it, each tile reads whether
//! it is chosen. A pod is its project and its slug — a slug alone is not unique across projects.

use crate::models::Pod;
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PodSelection {
    active: bool,
    keys: HashSet<(Uuid, String)>,
}

fn key(pod: &Pod) -> (Uuid, String) {
    (pod.project_id, pod.slug.clone())
}

impl PodSelection {
    /// Whether pods are being chosen: a click on a tile ticks it rather than opening it.
    pub fn active(&self) -> bool {
        self.active
    }

    /// Starts choosing, with `pod` already chosen when the choosing began on it.
    pub fn begin(&mut self, with: Option<&Pod>) {
        self.active = true;
        self.keys = with.map(key).into_iter().collect();
    }

    /// Stops choosing and forgets what was chosen. False when there was nothing to end.
    pub fn end(&mut self) -> bool {
        if !self.active && self.keys.is_empty() {
            return false;
        }
        self.active = false;
        self.keys.clear();
        true
    }

    pub fn contains(&self, pod: &Pod) -> bool {
        self.keys.contains(&key(pod))
    }

    pub fn toggle(&mut self, pod: &Pod) {
        let key = key(pod);
        if !self.keys.remove(&key) {
            self.keys.insert(key);
        }
    }

    pub fn select<'a>(&mut self, pods: impl IntoIterator<Item = &'a Pod>) {
        self.keys = pods.into_iter().map(key).collect();
    }

    /// The chosen pods among those still on screen: one deleted meanwhile, or filtered out by
    /// a search, is not taken along unseen.
    pub fn chosen<'a>(&self, pods: impl IntoIterator<Item = &'a Pod>) -> Vec<&'a Pod> {
        pods.into_iter().filter(|pod| self.keys.contains(&key(pod))).collect()
    }

    /// What the bar says while choosing.
    pub fn caption(chosen: usize, selectable: usize) -> String {
        if chosen == 0 {
            "Click pods to choose them".to_string()
        } else {
            format!("{chosen} of {selectable} chosen")
        }
    }

    /// What the bar's delete button says.
    pub fn delete_title(chosen: usize) -> String {
        if chosen > 1 {
            format!("Delete {chosen} Pods…")
        } else {
            "Delete Pod…".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pod(slug: &str, project: Uuid) -> Pod {
        Pod { slug: slug.to_string(), project_id: project, record: None, members: Vec::new() }
    }

    #[test]
    fn a_selection_keeps_only_what_is_still_on_screen() {
        let project = Uuid::new_v4();
        let (a, b) = (pod("a", project), pod("b", project));
        let elsewhere = pod("a", Uuid::new_v4());
        let mut selection = PodSelection::default();
        assert!(!selection.end(), "nothing to end before choosing began");
        selection.begin(Some(&a));
        selection.toggle(&b);
        assert!(selection.active() && selection.contains(&a));
        assert!(!selection.contains(&elsewhere), "the same slug in another project is another pod");
        assert_eq!(selection.chosen([&b]).iter().map(|pod| pod.slug.as_str()).collect::<Vec<_>>(), ["b"]);
        selection.toggle(&b);
        assert_eq!(selection.chosen([&a, &b]).len(), 1, "a second click lets a pod go");
        selection.select([&a, &b, &elsewhere]);
        assert_eq!(selection.chosen([&a, &b]).len(), 2);
        selection.select([]);
        assert!(selection.active() && selection.chosen([&a, &b]).is_empty(), "none chosen is still choosing");
        selection.begin(None);
        selection.toggle(&a);
        assert!(selection.end());
        assert!(!selection.active());
        assert!(selection.chosen([&a, &b]).is_empty());
    }

    #[test]
    fn the_bar_says_how_many_and_what_delete_would_take() {
        assert_eq!(PodSelection::caption(0, 9), "Click pods to choose them");
        assert_eq!(PodSelection::caption(3, 9), "3 of 9 chosen");
        assert_eq!((PodSelection::delete_title(0), PodSelection::delete_title(1)), ("Delete Pod…".to_string(), "Delete Pod…".to_string()));
        assert_eq!(PodSelection::delete_title(4), "Delete 4 Pods…");
    }
}
