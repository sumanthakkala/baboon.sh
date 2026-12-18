//! Builds the pod view of a project from what `git worktree list` says in each repository.

use crate::models::{Pod, PodMember, PodRecord, Project, Worktree};
use crate::{canonical_path, git, naming};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub project_id: Uuid,
    /// All worktrees per repository name (including the main checkout).
    pub worktrees: BTreeMap<String, Vec<Worktree>>,
    pub pods: Vec<Pod>,
    /// Canonical worktree path -> slug of the pod it belongs to.
    pub pod_slug_by_worktree_path: HashMap<String, String>,
    /// Repositories with no `origin` at all: made here and never published.
    pub local_only: HashSet<String>,
    /// Repository name -> `origin`'s URL, for those that have one.
    pub remotes: HashMap<String, String>,
    pub errors: Vec<String>,
}

pub fn scan(project: &Project, records: &[PodRecord]) -> ScanResult {
    let mut result = ScanResult { project_id: project.id, ..Default::default() };

    // One thread per repository; the process gate in `shell` bounds what actually runs at once.
    type Listed = (String, Result<Vec<Worktree>, String>, Option<String>);
    let listed: Vec<Listed> = std::thread::scope(|scope| {
        let handles: Vec<_> = project
            .repos
            .iter()
            .map(|repo| {
                let path = project.repo_path(&repo.name);
                let name = repo.name.clone();
                scope.spawn(move || {
                    let list = git::list_worktrees(&path, &name).map_err(|e| e.to_string());
                    let remote = git::remote_url(&path);
                    (name, list, remote)
                })
            })
            .collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    for (name, list, remote) in listed {
        match list {
            Ok(list) => {
                result.worktrees.insert(name.clone(), list);
            }
            Err(error) => result.errors.push(format!("{name}: {error}")),
        }
        match remote {
            Some(url) => {
                result.remotes.insert(name, url);
            }
            None => {
                result.local_only.insert(name);
            }
        }
    }

    let mut members_by_slug: BTreeMap<String, Vec<PodMember>> = BTreeMap::new();
    for repo in &project.repos {
        let Some(list) = result.worktrees.get(&repo.name) else { continue };
        let pods_dir = canonical_path(&project.worktrees_dir(&repo.name));
        for worktree in list.iter().filter(|w| !w.is_main) {
            let path = Path::new(&worktree.path);
            let parent = path.parent().map(|p| canonical_path(&p.to_string_lossy())).unwrap_or_default();
            if parent != pods_dir {
                continue;
            }
            let slug = naming::slug_from_folder(&worktree.folder_name(), &repo.name);
            // Members arrive in the project's repository order, since that is the loop's.
            members_by_slug.entry(slug.clone()).or_default().push(PodMember { repo_name: repo.name.clone(), worktree: worktree.clone() });
            result.pod_slug_by_worktree_path.insert(canonical_path(&worktree.path), slug);
        }
    }

    let mut records_by_slug: BTreeMap<&str, &PodRecord> = BTreeMap::new();
    for record in records.iter().filter(|r| r.project_id == project.id) {
        records_by_slug.entry(record.slug.as_str()).or_insert(record);
    }
    let mut pods: Vec<Pod> = Vec::new();
    for (slug, members) in &members_by_slug {
        pods.push(Pod {
            slug: slug.clone(),
            project_id: project.id,
            record: records_by_slug.get(slug.as_str()).map(|r| (*r).clone()),
            members: members.clone(),
        });
    }
    // Records whose worktrees vanished still show up so they can be cleaned up.
    for (slug, record) in &records_by_slug {
        if !members_by_slug.contains_key(*slug) {
            pods.push(Pod { slug: slug.to_string(), project_id: project.id, record: Some((*record).clone()), members: Vec::new() });
        }
    }
    // Newest first. Creation times are saved to the second, so two pods made in one second tie:
    // records are appended as pods are made, so the later record is the newer pod. Then by slug.
    let position = |pod: &Pod| records.iter().position(|r| r.project_id == pod.project_id && r.slug == pod.slug);
    let mut keyed: Vec<(String, Option<usize>, Pod)> = pods.into_iter().map(|p| (p.created_at(), position(&p), p)).collect();
    keyed.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.slug.cmp(&b.2.slug)));
    result.pods = keyed.into_iter().map(|(_, _, p)| p).collect();
    result
}
