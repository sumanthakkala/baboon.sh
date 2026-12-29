//! Checks the app's GitHub Releases and installs a newer build in place.
//!
//! The releases are public, so no GitHub account is needed: a token, when there is one, only
//! raises GitHub's rate limit. The download is checked against the release's own `.sha256` file;
//! the archive must hold this app at the version the release names, its signature must be whole,
//! and it must be signed as the running copy is. The bundle being replaced is parked beside the
//! new one and then moved to the Trash, never deleted.

use crate::github::GitHub;
use crate::http::{self, Request};
use crate::shell;
use crate::time;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub id: u64,
    pub name: String,
    pub size: u64,
    /// API URL. A private repository's assets download through this with an octet-stream
    /// Accept header; the public download URL needs a browser session.
    pub api_url: String,
}

/// A published GitHub release of this app.
#[derive(Debug, Clone, PartialEq)]
pub struct AppRelease {
    pub tag: String,
    pub version: String,
    pub name: String,
    /// Release notes, GitHub-flavoured markdown.
    pub notes: String,
    pub published_at: Option<f64>,
    pub html_url: Option<String>,
    pub zip: Option<ReleaseAsset>,
    pub checksums: Option<ReleaseAsset>,
}

impl AppRelease {
    /// One release object as returned by the GitHub API.
    pub fn parse(json: &Value) -> Option<AppRelease> {
        let tag = json["tag_name"].as_str()?.to_string();
        let assets: Vec<ReleaseAsset> = json["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(ReleaseAsset {
                    id: a["id"].as_u64()?,
                    name: a["name"].as_str()?.to_string(),
                    size: a["size"].as_u64().unwrap_or(0),
                    api_url: a["url"].as_str().filter(|u| !u.is_empty())?.to_string(),
                })
            })
            .collect();
        Some(AppRelease {
            version: version_from_tag(&tag).to_string(),
            name: json["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&tag).to_string(),
            notes: json["body"].as_str().unwrap_or("").to_string(),
            published_at: json["published_at"].as_str().and_then(time::parse_iso),
            html_url: json["html_url"].as_str().map(str::to_string),
            zip: assets.iter().find(|a| a.name.ends_with(".zip")).cloned(),
            checksums: assets.iter().find(|a| a.name.ends_with(".sha256")).cloned(),
            tag,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    Downloading(f64),
    Verifying,
    Installing,
    Restarting,
    Failed(String),
}

impl Phase {
    pub fn is_busy(&self) -> bool {
        !matches!(self, Phase::Idle | Phase::Failed(_))
    }
}

pub fn version_from_tag(tag: &str) -> &str {
    tag.strip_prefix(['v', 'V']).unwrap_or(tag)
}

/// Numeric, component-wise: "0.10.0" is newer than "0.9.2"; a "v" prefix and a "-beta" style
/// suffix are ignored.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, b) = (components(candidate), components(current));
    for index in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(index).copied().unwrap_or(0), b.get(index).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn components(version: &str) -> Vec<u64> {
    let core = version_from_tag(version).split('-').find(|part| !part.is_empty()).unwrap_or("");
    core.split('.')
        .filter(|part| !part.is_empty())
        .map(|part| part.chars().take_while(|c| c.is_numeric()).collect::<String>().parse().unwrap_or(0))
        .collect()
}

/// What is known about updates between checks: what the Updates pane and `baboon update` show.
#[derive(Debug, Clone)]
pub struct Updates {
    /// Shared with the thread an install runs on.
    pub phase: Arc<Mutex<Phase>>,
    pub available: Option<AppRelease>,
    /// The last check in a sentence, or why it failed.
    pub status: Option<String>,
    pub last_check: Option<f64>,
    /// The banner about `available` was closed; a different release brings it back.
    pub banner_dismissed: bool,
}

impl Default for Updates {
    fn default() -> Updates {
        Updates { phase: Arc::new(Mutex::new(Phase::Idle)), available: None, status: None, last_check: None, banner_dismissed: false }
    }
}

impl Updates {
    pub fn phase(&self) -> Phase {
        self.phase.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    pub fn set(&self, to: Phase) {
        Updates::set_phase(&self.phase, to);
    }

    fn set_phase(phase: &Mutex<Phase>, to: Phase) {
        *phase.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = to;
    }

    /// Asks for the latest release and takes the answer. Nothing happens while an update is
    /// being checked for or installed.
    pub fn check(&mut self, current: &str, now: f64, latest: impl FnOnce() -> Result<AppRelease, String>) {
        if self.phase().is_busy() {
            return;
        }
        Updates::set_phase(&self.phase, Phase::Checking);
        match latest() {
            Ok(release) => {
                self.last_check = Some(now);
                if is_newer(&release.version, current) {
                    if self.available.as_ref().map(|r| &r.tag) != Some(&release.tag) {
                        self.banner_dismissed = false;
                    }
                    self.status = Some(format!("{} is available.", release.name));
                    self.available = Some(release);
                } else {
                    self.available = None;
                    self.status = Some(if release.version == current {
                        format!("Up to date ({current}).")
                    } else {
                        format!("Up to date: {current} is newer than the latest release, {}.", release.version)
                    });
                }
            }
            Err(error) => self.status = Some(error),
        }
        Updates::set_phase(&self.phase, Phase::Idle);
    }

    /// Why an install cannot start now, in the words the socket answers with.
    pub fn refusal(&self) -> Option<String> {
        if self.available.is_none() {
            return Some(format!("No update available ({}).", self.status.as_deref().unwrap_or("not checked yet")));
        }
        self.phase().is_busy().then(|| "An update is already in progress.".to_string())
    }

    /// Downloads, verifies and installs `available` over `target`, the phase moving as it goes;
    /// `Restarting` is where the caller relaunches. Runs on whatever thread calls it — an
    /// install takes as long as the download does.
    pub fn install(phase: &Mutex<Phase>, release: &AppRelease, updater: &Updater, github: &GitHub, target: &Path) -> Result<(), String> {
        let outcome = (|| {
            let zip = release.zip.as_ref().ok_or_else(|| format!("{} has no .zip asset to install.", release.name))?;
            let sums =
                release.checksums.as_ref().ok_or_else(|| format!("{} has no checksum file, so it was not installed.", release.name))?;
            Updates::set_phase(phase, Phase::Downloading(0.0));
            let file = updater.download(github, zip, |fraction| Updates::set_phase(phase, Phase::Downloading(fraction)))?;
            Updates::set_phase(phase, Phase::Verifying);
            let sums_file = updater.download(github, sums, |_| {})?;
            verify(&file, &std::fs::read_to_string(&sums_file).map_err(|e| e.to_string())?)?;
            Updates::set_phase(phase, Phase::Installing);
            updater.install(&file, &release.version, target, |old| {
                let _ = trash(old);
            })
        })();
        Updates::set_phase(
            phase,
            match &outcome {
                Ok(()) => Phase::Restarting,
                Err(error) => Phase::Failed(error.clone()),
            },
        );
        outcome
    }
}

/// The app bundle an executable is inside, if it is inside one.
pub fn bundle_of(executable: &Path) -> Option<PathBuf> {
    executable.ancestors().find(|folder| folder.extension().is_some_and(|ext| ext == "app")).map(Path::to_path_buf)
}

/// Which app this is, and where its releases are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updater {
    pub repo: String,
    pub bundle_identifier: String,
    /// What the app is called in a sentence.
    pub app_name: String,
}

impl Default for Updater {
    fn default() -> Updater {
        Updater { repo: "sumanthakkala/baboon.sh".into(), bundle_identifier: "sh.baboon.app.rust".into(), app_name: "Baboon.sh".into() }
    }
}

impl Updater {
    pub fn releases_page(&self) -> String {
        format!("https://github.com/{}/releases", self.repo)
    }

    /// The latest non-draft, non-prerelease release. A token GitHub refuses, or one that may not
    /// see the repository, is left out and the question asked again without it.
    pub fn latest_release(&self, github: &GitHub) -> Result<AppRelease, String> {
        let ask = |github: &GitHub| {
            let url = format!("{}/repos/{}/releases/latest", github.api_base(), self.repo);
            http::send(&github.request(Request::get(url), "application/vnd.github+json"))
        };
        let mut response = ask(github)?;
        if matches!(response.status, 401 | 403 | 404) && !github.token.is_empty() {
            response = ask(&github.anonymous())?;
        }
        match response.status {
            200 => {}
            404 => return Err("No release has been published yet.".into()),
            403 | 429 => return Err("GitHub is limiting requests from this network. Try again in an hour.".into()),
            status => return Err(format!("GitHub answered HTTP {status} while checking for updates.")),
        }
        response
            .json()
            .as_ref()
            .and_then(AppRelease::parse)
            .ok_or_else(|| "Could not read the release information from GitHub.".to_string())
    }

    /// Downloads an asset into a folder of its own under the temporary folder, reporting
    /// progress in 0...1. The file, named as the asset is.
    pub fn download(&self, github: &GitHub, asset: &ReleaseAsset, progress: impl FnMut(f64)) -> Result<PathBuf, String> {
        let folder = std::env::temp_dir().join(format!("baboon-sh-update-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        // Only the name's last part: an asset's name is GitHub's, but it is never a path here.
        let name = Path::new(&asset.name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download".into());
        let file = folder.join(name);
        let mut progress = progress;
        let mut fetch = |github: &GitHub| {
            let mut request = github.request(Request::get(asset.api_url.clone()), "application/octet-stream");
            request.timeout = Duration::from_secs(600);
            http::download(&request, &file, asset.size, &mut progress)
        };
        let mut status = fetch(github)?;
        if matches!(status, 401 | 403 | 404) && !github.token.is_empty() {
            status = fetch(&github.anonymous())?;
        }
        match status {
            200 => Ok(file),
            status => Err(format!("Downloading {} failed (HTTP {status}).", asset.name)),
        }
    }

    /// Unpacks the zip, checks that the app inside is this app at the expected version, and
    /// swaps it into `target` (normally the running bundle's location). The previous bundle is
    /// handed to `dispose_old`, which should move it to the Trash (`trash`).
    pub fn install(&self, zip: &Path, expected_version: &str, target: &Path, dispose_old: impl FnOnce(&Path)) -> Result<(), String> {
        let parent_of = |path: &Path| path.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
        // A fresh folder per attempt, so a retry can never pick up a stale app from an earlier one.
        let folder = parent_of(zip).join(format!("extracted-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        let unpack = tool("/usr/bin/ditto", &["-x", "-k", &zip.to_string_lossy(), &folder.to_string_lossy()], 120)?;
        if !unpack.ok() {
            return Err(format!("Could not unpack the update: {}", unpack.output()));
        }
        let mut found: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "app"))
            .collect();
        found.sort();
        let Some(app) = found.into_iter().next() else { return Err("The update archive does not contain an app.".into()) };

        let info = info_dictionary(&app);
        if info["CFBundleIdentifier"].as_str() != Some(self.bundle_identifier.as_str()) {
            return Err(format!("The archive does not contain {}.", self.app_name));
        }
        let version = info["CFBundleShortVersionString"].as_str().unwrap_or("?");
        if version != expected_version {
            return Err(format!("The archive contains version {version}, not {expected_version}."));
        }
        let (old_requirement, new_requirement) = (designated_requirement(target), designated_requirement(&app));
        may_replace(old_requirement.as_deref(), new_requirement.as_deref())?;
        if new_requirement.is_some() {
            let whole = tool("/usr/bin/codesign", &["--verify", "--strict", "--deep", &app.to_string_lossy()], 120)?;
            if !whole.ok() {
                return Err(format!("The update's signature is broken, so it was not installed: {}", whole.output()));
            }
        }
        let parent = parent_of(target);
        if !is_writable(&parent) {
            return Err(format!("Cannot write to {}. Move the app to a folder you own, or install the update by hand.", parent.display()));
        }

        put_in_place(&app, target, dispose_old)?;
        if old_requirement != new_requirement {
            // A new signing requirement makes macOS's stored Accessibility grant stale, so clear
            // it and let the new build ask again.
            let _ = tool("/usr/bin/tccutil", &["reset", "Accessibility", &self.bundle_identifier], 20);
        }
        Ok(())
    }
}

/// Copies the bundle `app` to `target`. It is copied beside the target first and renamed into
/// place, so a copy that fails half way, or one from another disk, leaves what was there as it
/// was. What was there is parked under a name that reads well in the Trash ("Baboon.sh
/// 0.2.1.app") and handed to `dispose_old`.
pub(crate) fn put_in_place(app: &Path, target: &Path, dispose_old: impl FnOnce(&Path)) -> Result<(), String> {
    let parent = target.parent().unwrap_or(Path::new("/"));
    let short_id = || uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    let arriving = parent.join(format!(".baboon-arriving-{}.app", short_id()));
    let copied = tool("/usr/bin/ditto", &[&app.to_string_lossy(), &arriving.to_string_lossy()], 120)?;
    let gone_on_failure = |problem: String| {
        let _ = std::fs::remove_dir_all(&arriving);
        Err(problem)
    };
    if !copied.ok() {
        return gone_on_failure(format!("Could not copy the app into {}: {}", parent.display(), copied.output()));
    }
    // A download carries the quarantine flag, which Gatekeeper would refuse an unnotarized app
    // for. Whoever is running this has let the app in already.
    let _ = tool("/usr/bin/xattr", &["-dr", "com.apple.quarantine", &arriving.to_string_lossy()], 30);

    let had_old = target.exists();
    let old_info = if had_old { info_dictionary(target) } else { Value::Null };
    let old_version = old_info["CFBundleShortVersionString"].as_str().filter(|v| !v.is_empty()).unwrap_or("previous");
    let base = target.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut parked = parent.join(format!("{base} {old_version}.app"));
    if parked.exists() {
        parked = parent.join(format!("{base} {old_version} {}.app", short_id()));
    }
    if had_old {
        if let Err(error) = std::fs::rename(target, &parked) {
            return gone_on_failure(format!("Could not move the old app aside: {error}"));
        }
    }
    if let Err(error) = std::fs::rename(&arriving, target) {
        if had_old {
            let _ = std::fs::rename(&parked, target);
        }
        return gone_on_failure(format!("Could not move the new app into place: {error}"));
    }
    if had_old {
        dispose_old(&parked);
    }
    Ok(())
}

/// Checks a downloaded file against the release's `.sha256` file (shasum format).
pub fn verify(file: &Path, checksums: &str) -> Result<(), String> {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let expected = checksums.split('\n').find_map(|line| {
        let mut parts = line.split(' ').filter(|p| !p.is_empty());
        let (sum, listed) = (parts.next()?, parts.next()?);
        (listed.strip_prefix('*').unwrap_or(listed) == name).then(|| sum.to_lowercase())
    });
    let Some(expected) = expected else { return Err(format!("The release's checksum file has no entry for {name}.")) };
    let data = std::fs::read(file).map_err(|e| e.to_string())?;
    if sha256_hex(&data) != expected {
        return Err(format!("Checksum mismatch for {name}: the download is corrupt or not what was published."));
    }
    Ok(())
}

/// SHA-256 through the system's own library.
#[cfg(target_os = "linux")]
pub fn sha256_hex(data: &[u8]) -> String {
    openssl::sha::sha256(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// SHA-256 through the system's own library.
#[cfg(target_os = "macos")]
pub fn sha256_hex(data: &[u8]) -> String {
    extern "C" {
        fn CC_SHA256(data: *const libc::c_void, len: u32, md: *mut u8) -> *mut u8;
    }
    // CommonCrypto takes a 32-bit length; feed it in pieces through the streaming calls would be
    // the alternative, but nothing the app hashes is near 4 GiB (a download stops at 2).
    assert!(data.len() <= u32::MAX as usize, "more than CC_SHA256 takes at once");
    let mut digest = [0u8; 32];
    // SAFETY: `data` is a valid buffer of the length given, and `digest` has the 32 bytes
    // CC_SHA256 writes.
    unsafe { CC_SHA256(data.as_ptr().cast(), data.len() as u32, digest.as_mut_ptr()) };
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Info.plist of a bundle on disk, read fresh (binary or XML): an empty object when unreadable.
pub fn info_dictionary(app: &Path) -> Value {
    let plist = app.join("Contents/Info.plist");
    tool("/usr/bin/plutil", &["-convert", "json", "-o", "-", &plist.to_string_lossy()], 20)
        .ok()
        .filter(|r| r.ok())
        .and_then(|r| serde_json::from_str(&r.stdout).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

/// Moves a file or folder to the user's Trash, under another name when one is already there.
pub fn trash(path: &Path) -> Result<(), String> {
    let home = std::env::var("HOME").map_err(|_| "no home folder".to_string())?;
    let bin = Path::new(&home).join(".Trash");
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut destination = bin.join(&name);
    if destination.exists() {
        let (stem, extension) = match name.rsplit_once('.') {
            Some((stem, extension)) if !stem.is_empty() => (stem.to_string(), format!(".{extension}")),
            _ => (name.clone(), String::new()),
        };
        destination = bin.join(format!("{stem} {}{extension}", &uuid::Uuid::new_v4().simple().to_string()[..6]));
    }
    std::fs::rename(path, destination).map_err(|e| e.to_string())
}

/// The shell line that reopens the app at `bundle` once process `pid` is gone. The pause after
/// the old process is gone gives securityd a moment to drop its session; launching immediately
/// has left the new process's first keychain read hanging.
pub fn relaunch_script(pid: u32, bundle: &Path) -> String {
    let path = bundle.to_string_lossy().replace('"', "\\\"");
    format!("while /bin/kill -0 {pid} 2>/dev/null; do /bin/sleep 0.2; done; /bin/sleep 1; /usr/bin/open \"{path}\"")
}

/// Starts the relauncher; the caller then quits.
pub fn relaunch(bundle: &Path) -> std::io::Result<()> {
    std::process::Command::new("/bin/sh")
        .args(["-c", &relaunch_script(std::process::id(), bundle)])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

fn tool(program: &str, args: &[&str], seconds: u64) -> Result<shell::ShellResult, String> {
    shell::run(program, args, None, Duration::from_secs(seconds)).map_err(|e| e.to_string())
}

pub(crate) fn is_writable(folder: &Path) -> bool {
    let Ok(path) = std::ffi::CString::new(folder.to_string_lossy().as_bytes()) else { return false };
    // SAFETY: `path` is a valid C string for the length of the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK) == 0 }
}

pub(crate) fn designated_requirement(app: &Path) -> Option<String> {
    let result = tool("/usr/bin/codesign", &["-d", "-r-", &app.to_string_lossy()], 20).ok()?;
    requirement_in(&result.output())
}

/// The requirement in what `codesign -d -r-` printed. An ad-hoc signature's is a comment there:
/// "# designated => cdhash …".
fn requirement_in(printed: &str) -> Option<String> {
    printed.split('\n').map(|line| line.trim_start_matches(['#', ' '])).find(|line| line.starts_with("designated")).map(str::to_string)
}

/// Whether a copy signed as `old` may be replaced by one signed as `new`. The checksum comes from
/// the same place as the download, so it proves nothing about who made it; the certificate does.
/// A copy with no certificate (built here, signed ad-hoc) has nothing to hold an update to.
fn may_replace(old: Option<&str>, new: Option<&str>) -> Result<(), String> {
    match old.filter(|requirement| requirement.contains("certificate")) {
        Some(old) if new != Some(old) => Err("The update is not signed with the certificate this copy is, so it was not installed. \
             If the project changed its certificate, its releases page says so: download it from there."
            .into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;
    use serde_json::json;

    #[test]
    fn a_check_says_what_it_found_and_an_install_needs_something_to_install() {
        let release =
            |tag: &str| AppRelease::parse(&serde_json::json!({ "tag_name": tag, "name": format!("Baboon.sh {}", &tag[1..]) })).unwrap();
        let mut updates = Updates::default();
        assert_eq!(updates.refusal().as_deref(), Some("No update available (not checked yet)."));
        updates.check("0.8.3", 100.0, || Ok(release("v0.8.3")));
        assert_eq!(
            (updates.status.as_deref(), updates.available.is_some(), updates.last_check),
            (Some("Up to date (0.8.3)."), false, Some(100.0))
        );
        assert_eq!(updates.refusal().as_deref(), Some("No update available (Up to date (0.8.3).)."));
        updates.check("0.8.3", 101.0, || Ok(release("v0.8.1")));
        assert_eq!(updates.status.as_deref(), Some("Up to date: 0.8.3 is newer than the latest release, 0.8.1."));

        updates.banner_dismissed = true;
        updates.check("0.8.3", 102.0, || Ok(release("v0.9.0")));
        assert_eq!(
            (updates.status.as_deref(), updates.available.as_ref().map(|r| r.version.as_str())),
            (Some("Baboon.sh 0.9.0 is available."), Some("0.9.0"))
        );
        assert!(!updates.banner_dismissed && updates.refusal().is_none(), "a new release brings the banner back");
        updates.banner_dismissed = true;
        updates.check("0.8.3", 103.0, || Ok(release("v0.9.0")));
        assert!(updates.banner_dismissed, "the same release again does not");

        // A failed check says why and keeps what was known; a busy updater is not asked again.
        updates.check("0.8.3", 104.0, || Err("GitHub answered HTTP 500 while checking for updates.".into()));
        assert_eq!(
            (updates.status.as_deref(), updates.available.is_some(), updates.last_check),
            (Some("GitHub answered HTTP 500 while checking for updates."), true, Some(103.0))
        );
        Updates::set_phase(&updates.phase, Phase::Installing);
        updates.check("0.8.3", 105.0, || panic!("not asked while installing"));
        assert_eq!(updates.refusal().as_deref(), Some("An update is already in progress."));

        // No zip to install: failed, in words.
        let github = GitHub::new("http://127.0.0.1:1", "t");
        let phase = Mutex::new(Phase::Idle);
        let error =
            Updates::install(&phase, &release("v0.9.0"), &Updater::default(), &github, Path::new("/nowhere/Baboon.sh.app")).unwrap_err();
        assert_eq!(error, "Baboon.sh 0.9.0 has no .zip asset to install.");
        assert_eq!(*phase.lock().unwrap(), Phase::Failed(error));

        assert_eq!(
            bundle_of(Path::new("/Applications/Baboon.sh.app/Contents/MacOS/baboond")),
            Some(PathBuf::from("/Applications/Baboon.sh.app"))
        );
        assert_eq!(bundle_of(Path::new("/p/target/debug/baboond")), None);
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(is_newer("0.10.0", "0.9.2"));
        assert!(is_newer("v0.3.0", "0.2.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.2.1", "0.2"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.2", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("0.3.0-beta", "0.3.0"));
        assert!(is_newer("0.3.1-beta", "0.3.0"));
        assert_eq!((version_from_tag("v1.2.3"), version_from_tag("V2"), version_from_tag("1.0")), ("1.2.3", "2", "1.0"));
        assert!(Phase::Downloading(0.5).is_busy() && !Phase::Failed("x".into()).is_busy() && !Phase::Idle.is_busy());
    }

    fn release_json(base: &str) -> Value {
        json!({
            "tag_name": "v0.3.0", "name": "", "body": "## New\n- things", "published_at": "2026-05-01T10:00:00Z",
            "html_url": "https://github.com/acme/app/releases/tag/v0.3.0",
            "assets": [
                { "id": 1, "name": "App-0.3.0.dmg", "size": 9, "url": format!("{base}/assets/1") },
                { "id": 2, "name": "App-0.3.0.zip", "size": 5, "url": format!("{base}/assets/2") },
                { "id": 3, "name": "App-0.3.0.zip.sha256", "size": 80, "url": format!("{base}/assets/3") },
                { "id": 4, "name": "broken" }
            ]
        })
    }

    #[test]
    fn a_release_is_read_with_its_zip_and_checksums() {
        let release = AppRelease::parse(&release_json("https://api.github.com")).unwrap();
        assert_eq!((release.tag.as_str(), release.version.as_str(), release.name.as_str()), ("v0.3.0", "0.3.0", "v0.3.0"));
        assert_eq!(release.notes, "## New\n- things");
        assert_eq!(release.published_at, time::parse_iso("2026-05-01T10:00:00Z"));
        assert_eq!(release.zip.as_ref().map(|a| (a.id, a.size)), Some((2, 5)));
        assert_eq!(release.checksums.as_ref().map(|a| a.name.as_str()), Some("App-0.3.0.zip.sha256"));
        assert_eq!(AppRelease::parse(&json!({ "name": "no tag" })), None);
    }

    #[test]
    fn a_download_is_checked_against_the_published_sum() {
        let folder = std::env::temp_dir().join(format!("baboon-update-sum-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("App.zip");
        std::fs::write(&file, b"hello").unwrap();
        let sum = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        assert_eq!(sha256_hex(b"hello"), sum);
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(verify(&file, &format!("abc  Other.zip\n{}  *App.zip\n", sum.to_uppercase())), Ok(()));
        assert_eq!(verify(&file, &format!("{sum}  App.zip")), Ok(()));
        assert!(verify(&file, "0000  App.zip").unwrap_err().starts_with("Checksum mismatch for App.zip"));
        assert_eq!(verify(&file, "abc  Other.zip").unwrap_err(), "The release's checksum file has no entry for App.zip.");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_latest_release_is_asked_for_and_downloaded_from_a_stand_in() {
        let server = StandIn::serve(|asked| match asked.path() {
            "/repos/acme/app/releases/latest" => (200, "application/json", String::new()),
            "/assets/2" => (200, "application/octet-stream", "hello".into()),
            "/repos/acme/gone/releases/latest" => (404, "application/json", "{}".into()),
            "/repos/acme/odd/releases/latest" => (200, "application/json", "[]".into()),
            "/repos/acme/busy/releases/latest" => (403, "application/json", "{}".into()),
            // A stale token is refused where nobody at all is let in.
            "/repos/acme/open/releases/latest" if asked.header("authorization").is_some() => (401, "application/json", "{}".into()),
            "/repos/acme/open/releases/latest" => (200, "application/json", r#"{"tag_name":"v1.0.0"}"#.into()),
            _ => (401, "application/json", "{}".into()),
        });
        let github = GitHub::new(&server.url, "token");
        let updater = |repo: &str| Updater { repo: repo.into(), ..Updater::default() };
        // The stand-in's answer is fixed text; the release itself is parsed above.
        assert_eq!(updater("acme/odd").latest_release(&github).unwrap_err(), "Could not read the release information from GitHub.");
        assert_eq!(updater("acme/gone").latest_release(&github).unwrap_err(), "No release has been published yet.");
        assert_eq!(
            updater("acme/busy").latest_release(&github).unwrap_err(),
            "GitHub is limiting requests from this network. Try again in an hour."
        );
        assert_eq!(updater("acme/open").latest_release(&github).unwrap().version, "1.0.0", "a refused token is left out");
        assert_eq!(updater("acme/open").latest_release(&github.anonymous()).unwrap().version, "1.0.0", "and none is needed");
        assert_eq!(updater("acme/app").releases_page(), "https://github.com/acme/app/releases");

        let asset = ReleaseAsset { id: 2, name: "../App.zip".into(), size: 5, api_url: format!("{}/assets/2", server.url) };
        let mut seen = Vec::new();
        let file = updater("acme/app").download(&github, &asset, |p| seen.push(p)).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"hello");
        assert_eq!(file.file_name().unwrap(), "App.zip", "an asset's name is never a path");
        assert_eq!(seen.last(), Some(&1.0));
        let asked = server.asked();
        let last = asked.last().unwrap();
        assert!(
            last.headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("accept") && v == "application/octet-stream"),
            "{:?}",
            last.headers
        );
        let missing = ReleaseAsset { api_url: format!("{}/assets/9", server.url), ..asset };
        assert_eq!(updater("acme/app").download(&github, &missing, |_| {}).unwrap_err(), "Downloading ../App.zip failed (HTTP 401).");
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn an_update_must_be_signed_as_the_copy_it_replaces_is() {
        let printed = |line: &str| requirement_in(&format!("Executable=/Applications/App.app/Contents/MacOS/app\n{line}"));
        let ours = printed("designated => identifier \"a.b\" and certificate leaf = H\"aa\"");
        let theirs = printed("designated => identifier \"a.b\" and certificate leaf = H\"bb\"");
        let adhoc = printed("# designated => cdhash H\"cc\"");
        assert_eq!(adhoc.as_deref(), Some("designated => cdhash H\"cc\""));
        assert_eq!(may_replace(ours.as_deref(), ours.as_deref()), Ok(()));
        for other in [&theirs, &adhoc, &None] {
            assert!(may_replace(ours.as_deref(), other.as_deref())
                .unwrap_err()
                .starts_with("The update is not signed with the certificate"));
        }
        assert_eq!(may_replace(adhoc.as_deref(), ours.as_deref()), Ok(()));
    }

    #[cfg(target_os = "macos")]
    fn bundle(at: &Path, identifier: &str, version: &str, marker: &str) {
        std::fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{identifier}</string><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
        );
        std::fs::write(at.join("Contents/Info.plist"), plist).unwrap();
        std::fs::write(at.join("Contents/MacOS/marker"), marker).unwrap();
    }

    #[cfg(target_os = "macos")]
    fn zipped(app: &Path, zip: &Path) {
        let result = tool("/usr/bin/ditto", &["-c", "-k", "--keepParent", &app.to_string_lossy(), &zip.to_string_lossy()], 60).unwrap();
        assert!(result.ok(), "{}", result.output());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_install_swaps_the_bundle_in_place_and_refuses_what_is_not_this_app() {
        let root = std::env::temp_dir().join(format!("baboon-update-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (staging, apps, downloads) = (root.join("staging"), root.join("Applications"), root.join("dl"));
        for folder in [&staging, &apps, &downloads] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let updater = Updater::default();
        let target = apps.join("Baboon.sh.app");
        bundle(&target, &updater.bundle_identifier, "0.2.1", "old");
        bundle(&staging.join("Baboon.sh.app"), &updater.bundle_identifier, "0.3.0", "new");
        let zip = downloads.join("Baboon.sh-0.3.0.zip");
        zipped(&staging.join("Baboon.sh.app"), &zip);
        assert_eq!(info_dictionary(&target)["CFBundleShortVersionString"], "0.2.1");
        assert_eq!(info_dictionary(&root.join("nothing.app")), json!({}));

        // The wrong version: refused, the old app untouched.
        let wrong = updater.install(&zip, "0.4.0", &target, |_| panic!("nothing was replaced"));
        assert_eq!(wrong.unwrap_err(), "The archive contains version 0.3.0, not 0.4.0.");
        assert_eq!(std::fs::read_to_string(target.join("Contents/MacOS/marker")).unwrap(), "old");

        // Another app in the archive: refused.
        bundle(&staging.join("Other.app"), "com.example.other", "0.3.0", "other");
        let other_zip = downloads.join("Other.zip");
        zipped(&staging.join("Other.app"), &other_zip);
        assert_eq!(updater.install(&other_zip, "0.3.0", &target, |_| {}).unwrap_err(), "The archive does not contain Baboon.sh.");

        // No app at all.
        std::fs::write(staging.join("note.txt"), "x").unwrap();
        let empty_zip = downloads.join("Empty.zip");
        let made =
            tool("/usr/bin/ditto", &["-c", "-k", &staging.join("note.txt").to_string_lossy(), &empty_zip.to_string_lossy()], 60).unwrap();
        assert!(made.ok());
        assert_eq!(updater.install(&empty_zip, "0.3.0", &target, |_| {}).unwrap_err(), "The update archive does not contain an app.");

        // The real thing: the new app is in place, the old one handed over under a name that reads well.
        let mut disposed = None;
        updater.install(&zip, "0.3.0", &target, |old| disposed = Some(old.to_path_buf())).unwrap();
        assert_eq!(std::fs::read_to_string(target.join("Contents/MacOS/marker")).unwrap(), "new");
        let parked = disposed.expect("the old bundle is handed over");
        assert_eq!(parked, apps.join("Baboon.sh 0.2.1.app"));
        assert_eq!(std::fs::read_to_string(parked.join("Contents/MacOS/marker")).unwrap(), "old");

        // A first install, nothing there before.
        let fresh = apps.join("Elsewhere.app");
        updater.install(&zip, "0.3.0", &fresh, |_| panic!("there was no old bundle")).unwrap();
        assert_eq!(info_dictionary(&fresh)["CFBundleShortVersionString"], "0.3.0");

        assert_eq!(
            relaunch_script(42, Path::new("/Applications/My \"App\".app")),
            "while /bin/kill -0 42 2>/dev/null; do /bin/sleep 0.2; done; /bin/sleep 1; /usr/bin/open \"/Applications/My \\\"App\\\".app\""
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
