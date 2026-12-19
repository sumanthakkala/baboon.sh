//! Path identity for presentation only. A view may ask for the same worktree hundreds of times
//! during layout; resolving symlinks performs filesystem calls for every path component.
//! Refreshed on workspace scans. Destructive filesystem operations do not use this cache: a
//! presentation cache is not authorization or evidence that a worktree still exists.

use std::collections::HashMap;

/// Entries kept before the cache starts over.
pub const LIMIT: usize = 2048;

#[derive(Default)]
pub struct DisplayPaths {
    paths: HashMap<String, String>,
}

impl DisplayPaths {
    pub fn canonical(&mut self, path: &str) -> String {
        if let Some(cached) = self.paths.get(path) {
            return cached.clone();
        }
        let resolved = crate::canonical_path(path);
        if self.paths.len() >= LIMIT {
            self.paths.clear();
        }
        self.paths.insert(path.to_string(), resolved.clone());
        resolved
    }

    pub fn remove_all(&mut self) {
        self.paths.clear();
    }

    pub fn count(&self) -> usize {
        self.paths.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_resolved_once_until_the_next_scan() {
        let root = std::env::temp_dir().join(format!("baboon-display-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
        let link = root.join("link").to_string_lossy().into_owned();
        let real = crate::canonical_path(&root.join("real").to_string_lossy());

        let mut paths = DisplayPaths::default();
        assert_eq!(paths.canonical(&link), real);
        // The link now points elsewhere: the presentation keeps what it had until a scan.
        std::fs::remove_file(root.join("link")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::os::unix::fs::symlink(root.join("other"), root.join("link")).unwrap();
        assert_eq!(paths.canonical(&link), real);
        paths.remove_all();
        assert_eq!(paths.canonical(&link), crate::canonical_path(&root.join("other").to_string_lossy()));

        for index in 0..LIMIT + 10 {
            paths.canonical(&format!("/nowhere/{index}"));
        }
        assert!(paths.count() <= LIMIT, "bounded: it starts over rather than growing");
        let _ = std::fs::remove_dir_all(&root);
    }
}
