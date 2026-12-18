//! What the Mac has room for, against the limits in Settings → Headroom.
//!
//! Two review runs once started eleven seconds apart while the disk had 2 GB free: swap, which
//! is written to that same disk, could not grow, the system ran out of application memory, and
//! every app was paused. The disk is what ran out, and whole checkouts are what the app spends
//! it on. So:
//! - **a new worktree** — a pod, a repository added to one, a review pod — is not made while
//!   the disk has less free than the minimum (`worktree_shortage`);
//! - **a review loop's run** waits while memory pressure is at or past the chosen level
//!   (`run_shortage`), and, when its review pod would have to be made again, for the disk too.
//!   A loop in a pod that is already there needs no new disk, so the disk alone never holds it.
//!
//! There is no limit on how many runs are at work at once: each start reads the Mac afresh.

use crate::engine::Engine;
use serde_json::Value;
use std::ffi::CString;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    Normal = 1,
    Elevated = 2,
    Critical = 4,
}

impl Pressure {
    fn from_level(level: i32) -> Pressure {
        match level {
            2 => Pressure::Elevated,
            4 => Pressure::Critical,
            _ => Pressure::Normal,
        }
    }
}

/// Where review loops stop starting runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PauseAt {
    #[default]
    Critical,
    Elevated,
    Never,
}

impl PauseAt {
    pub const ALL: [PauseAt; 3] = [PauseAt::Critical, PauseAt::Elevated, PauseAt::Never];

    pub fn raw(self) -> &'static str {
        match self {
            PauseAt::Critical => "critical",
            PauseAt::Elevated => "elevated",
            PauseAt::Never => "never",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            PauseAt::Critical => "Critical",
            PauseAt::Elevated => "Elevated or worse",
            PauseAt::Never => "Never",
        }
    }

    pub fn level(self) -> Option<Pressure> {
        match self {
            PauseAt::Critical => Some(Pressure::Critical),
            PauseAt::Elevated => Some(Pressure::Elevated),
            PauseAt::Never => None,
        }
    }
}

/// Settings → Headroom: how much of the Mac the app leaves alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Gigabytes kept free on disk; 0 turns the check off.
    pub minimum_free_disk_gb: u64,
    pub pause_at: PauseAt,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits { minimum_free_disk_gb: 10, pause_at: PauseAt::Critical }
    }
}

impl Limits {
    pub const DISK_CHOICES: [u64; 7] = [0, 5, 10, 15, 20, 30, 50];

    pub fn minimum_free_bytes(&self) -> u64 {
        self.minimum_free_disk_gb << 30
    }

    /// As stored: a count below nothing is nothing, a level this build does not know is the
    /// default.
    pub fn from_json(value: &Value) -> Limits {
        let gigabytes = value.get("minimumFreeDiskGB").and_then(Value::as_i64).unwrap_or(10).max(0) as u64;
        let pause_at = value.get("pauseAt").and_then(Value::as_str).and_then(|raw| PauseAt::ALL.into_iter().find(|p| p.raw() == raw));
        Limits { minimum_free_disk_gb: gigabytes, pause_at: pause_at.unwrap_or_default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Headroom {
    pub pressure: Pressure,
    /// Bytes free on the home volume, purgeable space not counted; `None` when unread.
    pub free_disk: Option<u64>,
}

impl Headroom {
    /// Why a new worktree cannot be made now, or `None` when it can.
    pub fn worktree_shortage(&self, limits: &Limits) -> Option<String> {
        let free = self.free_disk.filter(|free| limits.minimum_free_disk_gb > 0 && *free < limits.minimum_free_bytes())?;
        Some(format!("only {} is free on disk, and Settings → Headroom keeps {} GB free", bytes(free), limits.minimum_free_disk_gb))
    }

    /// Why a review loop's run must wait now, or `None` when it can start. `new_worktree` is a
    /// run whose review pod has to be made first.
    pub fn run_shortage(&self, limits: &Limits, new_worktree: bool) -> Option<String> {
        if limits.pause_at.level().is_some_and(|level| self.pressure >= level) {
            return Some(
                if self.pressure == Pressure::Critical { "memory is critically low" } else { "memory is under pressure" }.to_string(),
            );
        }
        new_worktree.then(|| self.worktree_shortage(limits)).flatten()
    }

    /// Reads both: a filesystem call, so never where a window is waiting.
    pub fn read(path: &str) -> Headroom {
        let mut level: i32 = 1;
        let mut size = std::mem::size_of::<i32>();
        let name = c"kern.memorystatus_vm_pressure_level";
        // SAFETY: the name is a C string and both pointers are to values that live for the call.
        let failed = unsafe { libc::sysctlbyname(name.as_ptr(), (&mut level as *mut i32).cast(), &mut size, std::ptr::null_mut(), 0) } != 0;
        if failed {
            level = 1;
        }
        let free_disk = CString::new(path).ok().and_then(|path| {
            let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
            // SAFETY: the path is a C string and the buffer is a zeroed statfs of this call's own.
            (unsafe { libc::statfs(path.as_ptr(), &mut stats) } == 0).then(|| stats.f_bavail * u64::from(stats.f_bsize))
        });
        Headroom { pressure: Pressure::from_level(level), free_disk }
    }

    /// `read` for the signed-in user's home volume.
    pub fn current() -> Headroom {
        Headroom::read(&std::env::var("HOME").unwrap_or_else(|_| "/".into()))
    }
}

/// A size as the Finder writes it: decimal units, whole kilobytes, a place for megabytes, two
/// for gigabytes, and no trailing zeros.
pub fn bytes(count: u64) -> String {
    if count == 0 {
        return "Zero KB".into();
    }
    if count < 1000 {
        return format!("{count} {}", if count == 1 { "byte" } else { "bytes" });
    }
    let (value, unit, places) = match count as f64 {
        n if n < 1e6 => (n / 1e3, "KB", 0),
        n if n < 1e9 => (n / 1e6, "MB", 1),
        n if n < 1e12 => (n / 1e9, "GB", 2),
        n => (n / 1e12, "TB", 2),
    };
    let text = format!("{value:.places$}");
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{text} {unit}")
}

impl Engine {
    /// The headroom limits as the settings hold them.
    pub fn headroom_limits(&self) -> Limits {
        self.state.extra.get("settings").and_then(|s| s.get("headroom")).map(Limits::from_json).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_disk_holds_a_new_worktree_and_memory_holds_a_run() {
        let limits = Limits::default();
        let tight = Headroom { pressure: Pressure::Normal, free_disk: Some(2_050_000_000) };
        assert_eq!(
            tight.worktree_shortage(&limits).as_deref(),
            Some("only 2.05 GB is free on disk, and Settings → Headroom keeps 10 GB free")
        );
        assert_eq!(tight.run_shortage(&limits, false), None, "a run in a pod already there needs no new disk");
        assert!(tight.run_shortage(&limits, true).is_some());
        assert_eq!(tight.worktree_shortage(&Limits { minimum_free_disk_gb: 0, ..limits }), None, "0 turns the check off");
        assert_eq!(Headroom { pressure: Pressure::Normal, free_disk: None }.worktree_shortage(&limits), None, "unread is not short");
        assert_eq!(Headroom { pressure: Pressure::Normal, free_disk: Some(11 << 30) }.worktree_shortage(&limits), None);

        let elevated = Headroom { pressure: Pressure::Elevated, free_disk: Some(100 << 30) };
        let critical = Headroom { pressure: Pressure::Critical, ..elevated };
        assert_eq!(elevated.run_shortage(&limits, true), None, "the default waits only when critical");
        assert_eq!(critical.run_shortage(&limits, false).as_deref(), Some("memory is critically low"));
        let sooner = Limits { pause_at: PauseAt::Elevated, ..limits };
        assert_eq!(elevated.run_shortage(&sooner, false).as_deref(), Some("memory is under pressure"));
        assert_eq!(critical.run_shortage(&Limits { pause_at: PauseAt::Never, ..limits }, false), None);
    }

    #[test]
    fn limits_read_with_their_defaults() {
        assert_eq!(Limits::from_json(&json!({})), Limits::default());
        assert_eq!(
            Limits::from_json(&json!({ "minimumFreeDiskGB": -3, "pauseAt": "sideways" })),
            Limits { minimum_free_disk_gb: 0, pause_at: PauseAt::Critical }
        );
        assert_eq!(
            Limits::from_json(&json!({ "minimumFreeDiskGB": 30, "pauseAt": "never" })),
            Limits { minimum_free_disk_gb: 30, pause_at: PauseAt::Never }
        );
        assert_eq!(Limits::default().minimum_free_bytes(), 10 << 30);
    }

    #[test]
    fn sizes_read_as_the_finder_writes_them() {
        assert_eq!(bytes(0), "Zero KB");
        assert_eq!(bytes(999), "999 bytes");
        assert_eq!(bytes(1_500), "2 KB");
        assert_eq!(bytes(1_500_000), "1.5 MB");
        assert_eq!(bytes(2_000_000_000), "2 GB");
        assert_eq!(bytes(2_400_000_000), "2.4 GB");
    }

    #[test]
    fn this_mac_can_be_read() {
        let now = Headroom::read("/");
        assert!(now.free_disk.is_some_and(|free| free > 0));
        assert_eq!(Headroom::read("/no/such/place/at/all").free_disk, None);
    }
}
