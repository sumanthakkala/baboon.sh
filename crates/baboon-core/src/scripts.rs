//! The `package.json` scripts a repository offers, found without running anything.
//!
//! An editor's "NPM Scripts" view, for a pod: every package in the worktree that has scripts,
//! each script one click from running. A repository may hold many packages, so the walk goes
//! down from the root — but never into dependency or build output folders, which hold
//! thousands of `package.json` files that are not the repository's own, and never deep.

use crate::files::natural_compare;
use std::collections::VecDeque;
use std::path::Path;

/// The program that runs a package's scripts, chosen from its lockfile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Runner {
    Npm,
    Pnpm,
    Yarn,
    Bun,
    Deno,
}

impl Runner {
    pub fn title(self) -> &'static str {
        match self {
            Runner::Npm => "npm",
            Runner::Pnpm => "pnpm",
            Runner::Yarn => "yarn",
            Runner::Bun => "bun",
            Runner::Deno => "deno",
        }
    }

    /// What is typed to run `script`. Every runner's own short form, so the line in the
    /// terminal is the one a developer would have typed.
    pub fn command(self, script: &str) -> String {
        match self {
            Runner::Npm => format!("npm run {script}"),
            Runner::Pnpm => format!("pnpm run {script}"),
            Runner::Yarn => format!("yarn {script}"),
            Runner::Bun => format!("bun run {script}"),
            Runner::Deno => format!("deno task {script}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Script {
    pub name: String,
    /// The command line the script runs, as written in the file. Shown, never parsed.
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Package {
    /// The folder holding the `package.json`.
    pub directory: String,
    /// The folder relative to the worktree; empty for the root.
    pub relative_path: String,
    /// `name` from the file, when it has one.
    pub name: Option<String>,
    pub runner: Runner,
    pub scripts: Vec<Script>,
}

impl Package {
    /// What the sidebar calls it: the path for a nested package, the name for the root.
    pub fn label(&self) -> &str {
        if !self.relative_path.is_empty() {
            return &self.relative_path;
        }
        self.name.as_deref().unwrap_or("this repository")
    }
}

/// Folders never searched: dependency trees, build output, caches and version control.
pub const SKIPPED: [&str; 25] = [
    "node_modules",
    ".git",
    ".jj",
    ".hg",
    ".svn",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".cache",
    "coverage",
    ".venv",
    "venv",
    "vendor",
    "target",
    "DerivedData",
    ".build",
    "Pods",
    ".yarn",
    ".pnpm-store",
    "tmp",
    ".terraform",
];

/// How far below the worktree a package may sit and still be listed.
pub const MAX_DEPTH: usize = 4;
/// A hard stop, so a pathological repository cannot make the walk long.
pub const MAX_PACKAGES: usize = 40;

/// Every package with scripts under `worktree_path`, the root first, then by path.
pub fn scan(worktree_path: &str) -> Vec<Package> {
    let mut found = Vec::new();
    let mut queue: VecDeque<(String, usize)> = [(worktree_path.to_string(), 0)].into();
    while let Some((directory, depth)) = queue.pop_front() {
        if found.len() >= MAX_PACKAGES {
            break;
        }
        let manifest = format!("{directory}/package.json");
        if Path::new(&manifest).exists() {
            found.extend(read(&manifest, &directory, worktree_path));
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        let mut entries: Vec<String> = std::fs::read_dir(&directory)
            .map(|children| children.flatten().map(|child| child.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        entries.sort();
        for entry in entries {
            if (entry.starts_with('.') && entry != ".github") || SKIPPED.contains(&entry.as_str()) {
                continue;
            }
            let child = format!("{directory}/{entry}");
            // A symlink into a dependency tree is the same trap as the tree itself.
            if std::fs::symlink_metadata(&child).is_ok_and(|info| info.is_dir()) {
                queue.push_back((child, depth + 1));
            }
        }
    }
    found.sort_by(|a, b| {
        b.relative_path.is_empty().cmp(&a.relative_path.is_empty()).then_with(|| natural_compare(&a.relative_path, &b.relative_path))
    });
    found
}

/// One `package.json`, or nothing when it has no scripts or cannot be read as JSON.
pub fn read(manifest: &str, directory: &str, worktree_path: &str) -> Option<Package> {
    let data = std::fs::read(manifest).ok()?;
    let object: serde_json::Value = serde_json::from_slice(&data).ok()?;
    let scripts = object.get("scripts")?.as_object().filter(|scripts| !scripts.is_empty())?;
    // The parsed object has lost the file's order, so the names are read from the text to keep
    // it — `dev` before `build` before `test` is how the author meant it to read.
    let mut listed: Vec<Script> = Vec::new();
    for name in order_of_keys(&String::from_utf8_lossy(&data), "\"scripts\"") {
        if let Some(body) = scripts.get(&name).and_then(|body| body.as_str()) {
            listed.push(Script { name, body: body.to_string() });
        }
    }
    for (name, body) in scripts {
        if let (false, Some(body)) = (listed.iter().any(|script| &script.name == name), body.as_str()) {
            listed.push(Script { name: name.clone(), body: body.to_string() });
        }
    }
    if listed.is_empty() {
        return None;
    }
    let relative_path =
        if directory == worktree_path { String::new() } else { directory.chars().skip(worktree_path.chars().count() + 1).collect() };
    Some(Package {
        directory: directory.to_string(),
        relative_path,
        name: object.get("name").and_then(|name| name.as_str()).filter(|name| !name.is_empty()).map(str::to_string),
        runner: runner(directory, object.get("packageManager").and_then(|declared| declared.as_str()), worktree_path),
        scripts: listed,
    })
}

/// The keys of the first object after `marker`, in the order the text has them.
pub fn order_of_keys(text: &str, marker: &str) -> Vec<String> {
    let Some(found) = text.find(marker) else { return Vec::new() };
    let characters: Vec<char> = text[found + marker.len()..].chars().collect();
    let (mut depth, mut keys, mut index, mut awaiting_key) = (0i64, Vec::new(), 0, false);
    while index < characters.len() {
        let character = characters[index];
        if character == '{' {
            depth += 1;
            if depth == 1 {
                awaiting_key = true;
            }
        } else if character == '}' {
            depth -= 1;
            if depth == 0 {
                break;
            }
        } else if character == '"' && depth == 1 && awaiting_key {
            // A key: read to the closing quote, honouring escapes.
            let mut name = String::new();
            let mut cursor = index + 1;
            while cursor < characters.len() && characters[cursor] != '"' {
                if characters[cursor] == '\\' {
                    cursor += 1;
                    if cursor >= characters.len() {
                        break;
                    }
                }
                name.push(characters[cursor]);
                cursor += 1;
            }
            keys.push(name);
            awaiting_key = false;
            index = cursor;
        } else if character == ',' && depth == 1 {
            awaiting_key = true;
        }
        index += 1;
    }
    keys
}

/// The runner for a package: the lockfile beside it, else the one at the worktree's root
/// (a monorepo keeps one lockfile at the top), else what `packageManager` declares, else npm.
pub fn runner(directory: &str, declared: Option<&str>, worktree_path: &str) -> Runner {
    const BY_LOCKFILE: [(&str, Runner); 6] = [
        ("pnpm-lock.yaml", Runner::Pnpm),
        ("bun.lockb", Runner::Bun),
        ("bun.lock", Runner::Bun),
        ("yarn.lock", Runner::Yarn),
        ("package-lock.json", Runner::Npm),
        ("deno.lock", Runner::Deno),
    ];
    for folder in [directory, worktree_path] {
        if let Some((_, runner)) = BY_LOCKFILE.iter().find(|(file, _)| Path::new(&format!("{folder}/{file}")).exists()) {
            return *runner;
        }
    }
    let declared = declared.map(str::to_lowercase).unwrap_or_default();
    [Runner::Pnpm, Runner::Yarn, Runner::Bun, Runner::Npm, Runner::Deno]
        .into_iter()
        .find(|runner| declared.starts_with(runner.title()))
        .unwrap_or(Runner::Npm)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Root(String);

    impl Root {
        fn new(name: &str) -> Root {
            let folder = std::env::temp_dir().join(format!("baboon-scripts-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Root(folder.to_string_lossy().into_owned())
        }

        fn write(&self, text: &str, relative: &str) {
            let path = Path::new(&self.0).join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn paths(&self) -> Vec<String> {
            scan(&self.0).into_iter().map(|package| package.relative_path).collect()
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn every_package_with_scripts_is_found_and_dependencies_are_not() {
        let root = Root::new("monorepo");
        root.write(r#"{ "name": "root", "scripts": { "dev": "turbo dev", "build": "turbo build" } }"#, "package.json");
        root.write(r#"{ "name": "@acme/api", "scripts": { "test": "vitest" } }"#, "packages/api/package.json");
        root.write(r#"{ "name": "@acme/web", "scripts": { "dev": "next dev" } }"#, "apps/web/package.json");
        // Things that must not be walked into or listed.
        root.write(r#"{ "name": "left-pad", "scripts": { "x": "y" } }"#, "node_modules/left-pad/package.json");
        root.write(r#"{ "name": "built", "scripts": { "x": "y" } }"#, "dist/package.json");
        root.write(r#"{ "name": "hidden", "scripts": { "x": "y" } }"#, ".hidden/package.json");
        root.write(r#"{ "name": "no-scripts" }"#, "packages/types/package.json");
        root.write(r#"{ "scripts": { "lint": "actionlint" } }"#, ".github/package.json");
        std::os::unix::fs::symlink(format!("{}/node_modules", root.0), format!("{}/linked", root.0)).unwrap();
        let found = scan(&root.0);
        assert_eq!(
            found.iter().map(|p| p.relative_path.as_str()).collect::<Vec<_>>(),
            ["", ".github", "apps/web", "packages/api"],
            "the repository itself first, then its packages by path"
        );
        assert_eq!((found[0].label(), found[2].label(), found[0].name.as_deref()), ("root", "apps/web", Some("root")));
        assert_eq!(found[0].directory, root.0);
    }

    #[test]
    fn scripts_keep_the_files_order_and_awkward_json_is_read() {
        let root = Root::new("order");
        root.write("{\n  \"name\": \"\",\n  \"scripts\": {\n    \"dev\": \"vite\",\n    \"build\": \"vite build\",\n    \"test\": \"vitest run\",\n    \"lint\": \"eslint .\",\n    \"n\": 3\n  }\n}", "package.json");
        let found = scan(&root.0);
        assert_eq!(
            found[0].scripts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ["dev", "build", "test", "lint"],
            "a script that is not a line of text is not one"
        );
        assert_eq!(found[0].scripts[0].body, "vite", "and the line it runs comes with it");
        assert_eq!((found[0].name.as_deref(), found[0].label()), (None, "this repository"));
        let text = r#"{ "name": "x", "scripts": { "a:b": "echo \"hi\"", "c": "node -e 'x'" }, "dependencies": { "z": "1" } }"#;
        assert_eq!(order_of_keys(text, "\"scripts\""), ["a:b", "c"], "the scripts' keys only, quotes inside values not mistaken for keys");
        assert!(order_of_keys(text, "\"nothing\"").is_empty());
    }

    #[test]
    fn the_runner_follows_the_lockfile_then_the_declaration_then_npm() {
        let root = Root::new("runner");
        root.write(r#"{ "scripts": { "dev": "x" } }"#, "package.json");
        root.write(r#"{ "scripts": { "build": "tsc" } }"#, "packages/api/package.json");
        assert_eq!(scan(&root.0)[0].runner, Runner::Npm, "nothing to go on");
        root.write("lockfileVersion: 9\n", "pnpm-lock.yaml");
        assert_eq!(
            scan(&root.0).iter().map(|p| p.runner).collect::<Vec<_>>(),
            [Runner::Pnpm, Runner::Pnpm],
            "a package with no lockfile of its own uses the repository's"
        );
        std::fs::remove_file(format!("{}/pnpm-lock.yaml", root.0)).unwrap();
        root.write(r#"{ "packageManager": "Yarn@4.1.0", "scripts": { "dev": "x" } }"#, "package.json");
        assert_eq!(scan(&root.0)[0].runner, Runner::Yarn);
        let typed: Vec<String> =
            [Runner::Npm, Runner::Pnpm, Runner::Yarn, Runner::Bun, Runner::Deno].iter().map(|runner| runner.command("build")).collect();
        assert_eq!(typed, ["npm run build", "pnpm run build", "yarn build", "bun run build", "deno task build"]);
    }

    #[test]
    fn unreadable_manifests_are_skipped_and_the_walk_is_bounded() {
        let root = Root::new("bounds");
        root.write("print('hello')\n", "main.py");
        assert!(scan(&root.0).is_empty(), "a repository with nothing to run finds nothing");
        root.write("{ this is not json", "package.json");
        root.write(r#"{ "scripts": { "ok": "true" } }"#, "packages/fine/package.json");
        root.write(r#"{ "scripts": { "deep": "x" } }"#, "a/b/c/d/e/f/package.json");
        assert_eq!(root.paths(), ["packages/fine"], "broken JSON is simply not a package, and one past the depth is not looked for");
        for index in 0..50 {
            root.write(r#"{ "scripts": { "x": "y" } }"#, &format!("many/p{index}/package.json"));
        }
        assert_eq!(scan(&root.0).len(), MAX_PACKAGES);
        assert_eq!((MAX_DEPTH, MAX_PACKAGES), (4, 40));
    }
}
