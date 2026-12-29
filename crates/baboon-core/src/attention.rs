//! When an agent deserves the user's attention, worked out from what the scan said last time
//! and what it says now — and the marks that stand until the user has seen what they are about.
//!
//! The rules are pure, so they are tested without a scan: the caller hands in the sessions.
//! `Attention` is the state between scans; what it returns from `notice` is what to sound and
//! what to post, which is the app's to do (a sound and a notification are outside the window, so
//! both are optional, and both are kept quiet when the user is already looking at that session).

use crate::engine::Engine;
use crate::models::Worktree;
use crate::process::Provider;
use crate::sessions::{canonical, Host, Session, State};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It was working and now waits for a reply.
    Finished,
    /// It was running and is not running any more.
    Ended,
}

impl Kind {
    pub fn sentence(self) -> &'static str {
        match self {
            Kind::Finished => "finished and is waiting for you",
            Kind::Ended => "stopped",
        }
    }
}

/// One thing an agent did that the user has not seen yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub session_id: String,
    pub kind: Kind,
    pub provider: Provider,
    pub title: String,
    pub worktree_path: String,
    pub at: f64,
}

/// How long a session must stay waiting before it counts as finished.
///
/// A session's state is read from the *tail* of its log, and mid-turn that tail can look exactly
/// like the end of one: the window can close on an assistant message that carries `end_turn`, or
/// miss the `task_started` at the head of a two-megabyte Codex line, and the scan says "waiting"
/// for a moment while the agent is still working. So a finish has to hold: the session is still
/// waiting on a later scan, a couple of seconds on, and its log has stopped growing.
///
/// The activity scan runs about every 1.5 seconds, so this is two or three of them — a chime
/// that arrives a beat late and is right, instead of one that is early and wrong.
pub const SETTLE: f64 = 3.5;

/// The log must have been quiet this long too: an agent that wrote a line half a second ago is
/// mid-stream whatever the tail parsed to.
pub const QUIET: f64 = 1.2;

fn event(id: &str, kind: Kind, session: &Session, now: f64) -> Event {
    Event {
        session_id: id.to_string(),
        kind,
        provider: session.provider,
        title: session.title.clone(),
        worktree_path: session.cwd.clone(),
        at: now,
    }
}

/// What changed, as it happens: a process that has gone is gone — nothing about that can flap,
/// so it is told at once. A finish is only *proposed* (`proposed_finishes`) and `settled` turns
/// the proposals into events.
pub fn events(before: &HashMap<String, Session>, after: &HashMap<String, Session>, now: f64) -> Vec<Event> {
    let mut out: Vec<Event> = after
        .iter()
        // A session seen for the first time is not a change: at launch every session would
        // otherwise arrive as news.
        .filter(|(id, new)| before.get(*id).is_some_and(|old| old.state.is_live()) && new.state == State::Ended)
        .map(|(id, new)| event(id, Kind::Ended, new, now))
        .collect();
    out.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    out
}

/// Sessions that have just stopped working, to be watched rather than announced.
pub fn proposed_finishes(before: &HashMap<String, Session>, after: &HashMap<String, Session>) -> HashSet<String> {
    after
        .iter()
        .filter(|(id, new)| new.state == State::Waiting && before.get(*id).is_some_and(|old| old.state == State::Working))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The proposals that have held: still waiting, and the log quiet for long enough. Returns the
/// events to announce and the proposals to keep waiting on.
pub fn settled(pending: &HashMap<String, f64>, sessions: &HashMap<String, Session>, now: f64) -> (Vec<Event>, HashMap<String, f64>) {
    let mut events = Vec::new();
    let mut keep = HashMap::new();
    for (id, since) in pending {
        // Gone from the scan, or back at work: there is nothing to announce.
        let Some(session) = sessions.get(id).filter(|s| s.state == State::Waiting) else { continue };
        if now - since >= SETTLE && now - session.last_activity >= QUIET {
            events.push(event(id, Kind::Finished, session, now));
        } else {
            keep.insert(id.clone(), *since);
        }
    }
    events.sort_by(|a, b| a.session_id.cmp(&b.session_id));
    (events, keep)
}

/// Which bell: one rising for an answer, one falling for a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Finished,
    Stopped,
}

/// What the app can be heard with: its own chime first, then the system sounds, for anyone who
/// would rather have one they already know.
pub const BABOON_CHIME: &str = "Baboon chime";
#[cfg(target_os = "macos")]
pub const SOUND_NAMES: [&str; 9] = [BABOON_CHIME, "Glass", "Ping", "Submarine", "Hero", "Purr", "Tink", "Sosumi", "Bottle"];
/// The freedesktop sound theme's, which every desktop comes with.
#[cfg(not(target_os = "macos"))]
pub const SOUND_NAMES: [&str; 5] = [BABOON_CHIME, "complete", "bell", "message", "window-attention"];

/// Where one of the system's own sounds is.
pub fn system_sound(name: &str) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        format!("/System/Library/Sounds/{name}.aiff").into()
    } else {
        format!("/usr/share/sounds/freedesktop/stereo/{name}.oga").into()
    }
}

/// The user's choices about being told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertSettings {
    pub sound: bool,
    pub sound_name: String,
    pub notify: bool,
}

/// What the app should do about an event it has just recorded.
#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub event: Event,
    /// The sound to play and which bell, when sounds are on.
    pub sound: Option<(String, Tone)>,
    /// A notification's title and body, identified by the session, when notifications are on.
    pub notification: Option<(String, String)>,
    /// Where the session's row is, for the sidebar to unfold: a mark behind a fold is no mark.
    pub place: Place,
}

/// The band of the worktree's section a session sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In a terminal the app hosts.
    Hosted,
    /// Live, somewhere else.
    Elsewhere,
    /// Stopped: a past session, and those are folded by default.
    History,
}

/// What `notice` found: what to tell the user, and the notifications to take back.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Noticed {
    pub alerts: Vec<Alert>,
    pub withdrawn: Vec<String>,
}

/// The marks standing, and what is needed between scans to decide the next ones.
#[derive(Debug, Default)]
pub struct Attention {
    marks: HashMap<String, Event>,
    pending_finishes: HashMap<String, f64>,
    recorded_at: HashMap<String, f64>,
    suppressed: HashMap<String, f64>,
}

impl Attention {
    /// Compares the scan's sessions with the last set and records what the user should know.
    ///
    /// `watching` says whether the user is looking at a session right now with the app in front
    /// (its conversation or its terminal is on screen): they are watching it happen, and nothing
    /// is recorded. `worktree` settles a session's folder to the scan's own path for it.
    pub fn notice(
        &mut self,
        before: &HashMap<String, Vec<Session>>,
        after: &HashMap<String, Vec<Session>>,
        now: f64,
        settings: &AlertSettings,
        watching: impl Fn(&str) -> bool,
        worktree: impl Fn(&str) -> Option<Worktree>,
    ) -> Noticed {
        let flat = |sets: &HashMap<String, Vec<Session>>| {
            let mut out: HashMap<String, Session> = HashMap::new();
            let mut paths: Vec<&String> = sets.keys().collect();
            paths.sort();
            for session in paths.into_iter().flat_map(|path| &sets[path]) {
                out.entry(session.id()).or_insert_with(|| session.clone());
            }
            out
        };
        let (old, new) = (flat(before), flat(after));
        let mut noticed = Noticed::default();
        // A session that stopped altogether is told at once; one that merely stopped *working*
        // has to hold that for a few seconds first (see `SETTLE`).
        let mut found = events(&old, &new, now);
        for id in proposed_finishes(&old, &new) {
            self.pending_finishes.entry(id).or_insert(now);
        }
        let (finished, keep) = settled(&self.pending_finishes, &new, now);
        self.pending_finishes = keep;
        found.extend(finished);
        for event in found {
            if let Some(alert) = self.record(event, &new, now, settings, &watching, &worktree) {
                noticed.alerts.push(alert);
            }
        }
        // A session the scan no longer lists at all (its log went) has nothing left to open.
        let mut gone: Vec<String> = self.marks.keys().filter(|id| !new.contains_key(*id)).cloned().collect();
        gone.sort();
        for id in gone {
            if self.clear(&id) {
                noticed.withdrawn.push(id);
            }
        }
        noticed
    }

    fn record(
        &mut self,
        mut event: Event,
        sessions: &HashMap<String, Session>,
        now: f64,
        settings: &AlertSettings,
        watching: &impl Fn(&str) -> bool,
        worktree: &impl Fn(&str) -> Option<Worktree>,
    ) -> Option<Alert> {
        // The user stopped it themselves — closed its terminal, handed it to a terminal app,
        // moved it here — so there is nothing to tell them.
        if event.kind == Kind::Ended && self.suppressed.get(&event.session_id).is_some_and(|until| *until > now) {
            return None;
        }
        // The scan's state can flap; one ping per session per ten seconds.
        if self.recorded_at.get(&event.session_id).is_some_and(|last| event.at - last < 10.0) {
            return None;
        }
        self.recorded_at.insert(event.session_id.clone(), event.at);
        // Already on screen with the app in front: they are watching it happen.
        if watching(&event.session_id) {
            return None;
        }
        // The log's idea of the folder and the scan's can differ by a symlink (`/private/tmp`
        // against `/tmp`), and every mark is looked up by the scan's path, so it is settled here.
        let found = worktree(&event.worktree_path);
        if let Some(found) = &found {
            event.worktree_path = found.path.clone();
        }
        self.marks.insert(event.session_id.clone(), event.clone());
        let session = sessions.get(&event.session_id);
        let place = match session {
            Some(Session { host: Some(Host::Baboon { .. }), .. }) => Place::Hosted,
            Some(session) if session.state.is_live() => Place::Elsewhere,
            _ => Place::History,
        };
        let sound = settings
            .sound
            .then(|| (settings.sound_name.clone(), if event.kind == Kind::Finished { Tone::Finished } else { Tone::Stopped }));
        let notification = settings.notify.then(|| {
            let repo = found.map(|w| w.repo_name).unwrap_or_else(|| {
                Path::new(&event.worktree_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            });
            (format!("{} {}", event.provider.title(), event.kind.sentence()), format!("{} · {repo}", event.title))
        });
        Some(Alert { event, sound, notification, place })
    }

    /// Keeps the app from pinging about sessions the user is stopping on purpose.
    pub fn suppress(&mut self, session_ids: &[String], now: f64, seconds: f64) {
        for id in session_ids {
            self.suppressed.insert(id.clone(), now + seconds);
        }
        self.suppressed.retain(|_, until| *until > now);
    }

    /// The user has seen it. True when there was a mark: its notification is to be taken back.
    pub fn clear(&mut self, session_id: &str) -> bool {
        self.marks.remove(session_id).is_some()
    }

    /// Everything waiting, newest first.
    pub fn events(&self) -> Vec<Event> {
        let mut out: Vec<Event> = self.marks.values().cloned().collect();
        out.sort_by(|a, b| b.at.total_cmp(&a.at).then_with(|| a.session_id.cmp(&b.session_id)));
        out
    }

    pub fn count(&self) -> usize {
        self.marks.len()
    }

    pub fn event(&self, session_id: &str) -> Option<&Event> {
        self.marks.get(session_id)
    }

    /// Whether anything in a worktree wants the user.
    pub fn in_worktree(&self, path: &str) -> bool {
        self.marks.values().any(|event| event.worktree_path == path)
    }

    /// Whether anything in a pod, or any set of folders shown together, wants the user.
    pub fn in_any(&self, paths: &[String]) -> bool {
        self.marks.values().any(|event| paths.contains(&event.worktree_path))
    }
}

impl Engine {
    /// Sound and notification, as Settings has them; both on until switched off.
    pub fn alert_settings(&self) -> AlertSettings {
        let settings = self.state.extra.get("settings");
        let flag = |key: &str| settings.and_then(|s| s[key].as_bool()).unwrap_or(true);
        AlertSettings {
            sound: flag("agentAlertSound"),
            sound_name: settings.and_then(|s| s["agentAlertSoundName"].as_str()).unwrap_or(BABOON_CHIME).to_string(),
            notify: flag("agentAlertNotify"),
        }
    }

    /// The worktree the scan knows for a folder, whatever form it was given in: an agent's log
    /// says `/tmp/x`, `git worktree list` says `/private/tmp/x`, and they are the same place.
    pub fn scan_worktree(&self, path: &str) -> Option<Worktree> {
        let wanted = canonical(path);
        let all = || self.scans.values().flat_map(|scan| scan.worktrees.values().flatten());
        all().find(|w| w.path == path).or_else(|| all().find(|w| canonical(&w.path) == wanted)).cloned()
    }
}

// MARK: The chime

/// The app's own voice for "an agent wants you" — synthesized here rather than borrowed from
/// the system. Two bells, so the news can be heard apart without looking: **finished** rises
/// (A5 → E6, a bright fifth, the question answered), **stopped** falls (E6 → A5, duller, less
/// bright partials). Each is a struck bell — a fast attack, partials that decay faster than the
/// fundamental, and a soft tail.
pub mod chime {
    use super::Tone;
    use std::path::PathBuf;

    pub const SAMPLE_RATE: f64 = 44_100.0;
    /// Bumped when the waveform changes, so a file cached by an older build is not reused.
    const VERSION: u32 = 2;

    impl Tone {
        pub fn raw(self) -> &'static str {
            match self {
                Tone::Finished => "finished",
                Tone::Stopped => "stopped",
            }
        }

        /// Frequency and start time of each strike. The second is far enough behind the first to
        /// be heard as a second note rather than a chord.
        fn notes(self) -> [(f64, f64); 2] {
            match self {
                Tone::Finished => [(880.0, 0.0), (1318.51, 0.26)],
                Tone::Stopped => [(1318.51, 0.0), (880.0, 0.26)],
            }
        }

        /// How much of the brighter partials each strike keeps: the fall is a duller bell.
        fn brightness(self) -> f64 {
            if self == Tone::Finished {
                1.0
            } else {
                0.55
            }
        }
    }

    /// The bell itself. Each strike is a fundamental with two partials above it, every one
    /// decaying on its own (the higher, the faster — which is what makes it a bell rather than an
    /// organ), under a 4 ms attack so it starts without a click. Long enough to be a phrase: both
    /// strikes are left to ring down to nothing.
    pub fn render(tone: Tone) -> Vec<f32> {
        let count = (1.6 * SAMPLE_RATE) as usize;
        let mut samples = vec![0f32; count];
        let partials: [(f64, f64, f64); 3] = [(1.0, 1.0, 2.0), (2.01, 0.32, 3.6), (3.02, 0.11, 5.6)];
        for (frequency, at) in tone.notes() {
            let start = (at * SAMPLE_RATE) as usize;
            for (index, sample) in samples.iter_mut().enumerate().skip(start) {
                let t = (index - start) as f64 / SAMPLE_RATE;
                let attack = (t / 0.004).min(1.0);
                let mut value = 0.0;
                for (ratio, gain, decay) in partials {
                    let gain = gain * if ratio > 1.0 { tone.brightness() } else { 1.0 };
                    value += gain * (-t * decay).exp() * (2.0 * std::f64::consts::PI * frequency * ratio * t).sin();
                }
                *sample += (value * attack * 0.22) as f32;
            }
        }
        // The last 80 ms eased to silence: whatever is left of the tail ends rather than stops.
        let fade = (0.08 * SAMPLE_RATE) as usize;
        for (offset, sample) in samples[count.saturating_sub(fade)..].iter_mut().enumerate() {
            let position = offset as f64 / fade as f64;
            *sample *= (0.5 * (1.0 + (std::f64::consts::PI * position).cos())) as f32;
        }
        // Nothing may clip: the two strikes overlap in the middle.
        let peak = samples.iter().fold(0f32, |peak, s| peak.max(s.abs()));
        if peak > 0.95 {
            let scale = 0.95 / peak;
            samples.iter_mut().for_each(|s| *s *= scale);
        }
        samples
    }

    /// 16-bit mono PCM in a WAV wrapper — the one format every macOS sound reader takes.
    pub fn wav(samples: &[f32]) -> Option<Vec<u8>> {
        if samples.is_empty() {
            return None;
        }
        let bytes = (samples.len() * 2) as u32;
        let rate = SAMPLE_RATE as u32;
        let mut data = Vec::with_capacity(44 + bytes as usize);
        data.extend(b"RIFF");
        data.extend((36 + bytes).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(1u16.to_le_bytes());
        data.extend(rate.to_le_bytes());
        data.extend((rate * 2).to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend(bytes.to_le_bytes());
        for sample in samples {
            data.extend(((sample.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
        }
        Some(data)
    }

    /// The bell as a file in the temporary folder, rendered once: what a player is handed.
    pub fn file(tone: Tone) -> Option<PathBuf> {
        let path = std::env::temp_dir().join(format!("baboon-chime-{}-{VERSION}.wav", tone.raw()));
        if !path.exists() {
            let data = wav(&render(tone))?;
            let temporary = path.with_extension(format!("wav.{}", std::process::id()));
            std::fs::write(&temporary, data).and_then(|()| std::fs::rename(&temporary, &path)).ok()?;
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(id: &str, state: State, last_activity: f64) -> Session {
        Session { state, last_activity, title: format!("Fix {id}"), ..Session::bare(Provider::ClaudeCode, id, "/p/api.worktrees/api.work") }
    }

    fn set(sessions: &[Session]) -> HashMap<String, Session> {
        sessions.iter().map(|s| (s.id(), s.clone())).collect()
    }

    fn by_path(sessions: &[Session]) -> HashMap<String, Vec<Session>> {
        let mut out: HashMap<String, Vec<Session>> = HashMap::new();
        for session in sessions {
            out.entry(session.cwd.clone()).or_default().push(session.clone());
        }
        out
    }

    const NOBODY: fn(&str) -> bool = |_| false;
    const NOWHERE: fn(&str) -> Option<Worktree> = |_| None;

    fn quiet() -> AlertSettings {
        AlertSettings { sound: true, sound_name: BABOON_CHIME.into(), notify: true }
    }

    #[test]
    fn stopping_is_news_at_once_and_finishing_is_only_proposed() {
        let before = set(&[one("a", State::Working, 0.0), one("b", State::Waiting, 0.0), one("c", State::Working, 0.0)]);
        let after = set(&[
            one("a", State::Waiting, 0.0),
            one("b", State::Ended, 0.0),
            one("c", State::Working, 0.0),
            one("new", State::Ended, 0.0),
        ]);
        let found = events(&before, &after, 100.0);
        assert_eq!(found.iter().map(|e| (e.session_id.as_str(), e.kind)).collect::<Vec<_>>(), [("claudeCode:b", Kind::Ended)]);
        assert_eq!(proposed_finishes(&before, &after), HashSet::from(["claudeCode:a".to_string()]));
        // Nothing at all on the first scan.
        assert!(events(&HashMap::new(), &after, 100.0).is_empty() && proposed_finishes(&HashMap::new(), &after).is_empty());
        assert_eq!((Kind::Finished.sentence(), Kind::Ended.sentence()), ("finished and is waiting for you", "stopped"));
    }

    #[test]
    fn a_finish_must_hold_and_the_log_must_be_quiet() {
        let pending = HashMap::from([("claudeCode:a".to_string(), 100.0)]);
        let waiting = set(&[one("a", State::Waiting, 100.0)]);
        let (found, keep) = settled(&pending, &waiting, 102.0);
        assert!(found.is_empty() && keep == pending, "two seconds on: not yet");
        let (found, keep) = settled(&pending, &waiting, 104.0);
        assert_eq!(found.iter().map(|e| e.kind).collect::<Vec<_>>(), [Kind::Finished]);
        assert!(keep.is_empty());

        // A flap is forgotten rather than announced; so is a session that went.
        let (found, keep) = settled(&pending, &set(&[one("a", State::Working, 100.0)]), 104.0);
        assert!(found.is_empty() && keep.is_empty());
        assert!(settled(&pending, &HashMap::new(), 104.0).0.is_empty());
        // A log still being written is not finished, however long it has been "waiting".
        let (found, keep) = settled(&pending, &set(&[one("a", State::Waiting, 103.5)]), 104.0);
        assert!(found.is_empty() && keep == pending);
    }

    #[test]
    fn the_app_records_clears_and_keeps_quiet_when_the_user_stops_it_itself() {
        let mut attention = Attention::default();
        let working = by_path(&[one("a", State::Working, 90.0), one("b", State::Waiting, 90.0)]);
        let waiting = by_path(&[one("a", State::Waiting, 100.0), one("b", State::Waiting, 90.0)]);
        assert_eq!(attention.notice(&HashMap::new(), &working, 99.0, &quiet(), NOBODY, NOWHERE), Noticed::default());
        assert!(attention.notice(&working, &waiting, 100.0, &quiet(), NOBODY, NOWHERE).alerts.is_empty(), "proposed, not announced");
        assert!(attention.notice(&waiting, &waiting, 101.5, &quiet(), NOBODY, NOWHERE).alerts.is_empty());

        // Held: announced once, with the sound, the words and where its row is.
        let scan_path = |_: &str| {
            Some(Worktree {
                repo_name: "api".into(),
                path: "/private/p/api.work".into(),
                head: String::new(),
                branch: None,
                is_main: false,
                is_locked: false,
                is_prunable: false,
                is_repository: true,
            })
        };
        let noticed = attention.notice(&waiting, &waiting, 104.0, &quiet(), NOBODY, scan_path);
        assert_eq!(noticed.alerts.len(), 1);
        let alert = &noticed.alerts[0];
        assert_eq!(
            (alert.event.kind, alert.event.worktree_path.as_str(), alert.place),
            (Kind::Finished, "/private/p/api.work", Place::Elsewhere)
        );
        assert_eq!(alert.sound, Some((BABOON_CHIME.to_string(), Tone::Finished)));
        assert_eq!(alert.notification, Some(("Claude Code finished and is waiting for you".to_string(), "Fix a · api".to_string())));
        assert!(attention.notice(&waiting, &waiting, 106.0, &quiet(), NOBODY, NOWHERE).alerts.is_empty());
        assert_eq!(
            (attention.count(), attention.in_worktree("/private/p/api.work"), attention.in_worktree("/elsewhere")),
            (1, true, false)
        );
        assert!(attention.in_any(&["/x".into(), "/private/p/api.work".into()]) && attention.event("claudeCode:a").is_some());

        // Seen: cleared, once.
        assert!(attention.clear("claudeCode:a") && !attention.clear("claudeCode:a"));

        // It stops: told at once, by the falling bell, in words only when notifications are on.
        let ended = by_path(&[one("a", State::Waiting, 100.0), one("b", State::Ended, 90.0)]);
        let silent = AlertSettings { sound: false, sound_name: "Glass".into(), notify: false };
        let noticed = attention.notice(&waiting, &ended, 120.0, &silent, NOBODY, NOWHERE);
        assert_eq!(
            noticed.alerts.iter().map(|a| (a.event.kind, a.sound.clone(), a.notification.clone(), a.place)).collect::<Vec<_>>(),
            [(Kind::Ended, None, None, Place::History)]
        );
        assert_eq!(attention.events().iter().map(|e| e.session_id.as_str()).collect::<Vec<_>>(), ["claudeCode:b"]);

        // The scan no longer lists it: the mark goes and its notification is taken back.
        let gone = by_path(&[one("a", State::Waiting, 100.0)]);
        assert_eq!(attention.notice(&ended, &gone, 125.0, &quiet(), NOBODY, NOWHERE).withdrawn, ["claudeCode:b"]);
        assert_eq!(attention.count(), 0);

        // The user stops one themselves: nothing to tell them. Watched as it happens: nothing either.
        let live = by_path(&[one("c", State::Working, 0.0), one("d", State::Working, 0.0), one("e", State::Working, 0.0)]);
        let stopped = by_path(&[one("c", State::Ended, 0.0), one("d", State::Ended, 0.0), one("e", State::Ended, 0.0)]);
        attention.suppress(&["claudeCode:c".into()], 200.0, 25.0);
        let noticed = attention.notice(&live, &stopped, 201.0, &quiet(), |id| id == "claudeCode:d", NOWHERE);
        assert_eq!(noticed.alerts.iter().map(|a| a.event.session_id.as_str()).collect::<Vec<_>>(), ["claudeCode:e"]);
        // The suppression lapses, and a flap within ten seconds is one ping.
        let again = attention.notice(&live, &stopped, 205.0, &quiet(), NOBODY, NOWHERE);
        assert!(again.alerts.is_empty(), "c is still suppressed; d and e were recorded four seconds ago");
        let later = attention.notice(&live, &stopped, 230.0, &quiet(), NOBODY, NOWHERE);
        assert_eq!(later.alerts.len(), 3);
    }

    #[test]
    fn a_session_in_a_hosted_terminal_is_marked_in_the_hosted_band() {
        let mut attention = Attention::default();
        let hosted = |state| Session { host: Some(Host::Baboon { terminal_id: "T1".into(), pid: 7 }), ..one("h", state, 0.0) };
        let (working, waiting) = (by_path(&[hosted(State::Working)]), by_path(&[hosted(State::Waiting)]));
        attention.notice(&working, &waiting, 10.0, &quiet(), NOBODY, NOWHERE);
        let noticed = attention.notice(&waiting, &waiting, 14.0, &quiet(), NOBODY, NOWHERE);
        assert_eq!(noticed.alerts.iter().map(|a| a.place).collect::<Vec<_>>(), [Place::Hosted]);
        assert_eq!(noticed.alerts[0].notification.as_ref().unwrap().1, "Fix h · api.work", "no worktree known: the folder's own name");
    }

    #[test]
    fn the_scan_knows_a_folder_whatever_form_it_is_given_in() {
        let (engine, _home) = crate::board::tests::engine("attention", false);
        assert_eq!(engine.scan_worktree("/p/api").map(|w| w.branch), Some(Some("main".into())));
        assert_eq!(engine.scan_worktree("/nowhere"), None);
        let settings = engine.alert_settings();
        assert_eq!((settings.sound, settings.sound_name.as_str(), settings.notify), (true, BABOON_CHIME, true));
        assert!(SOUND_NAMES.contains(&if cfg!(target_os = "macos") { "Glass" } else { "complete" }));
    }

    #[test]
    fn both_bells_render_quietly_and_differently() {
        let (finished, stopped) = (chime::render(Tone::Finished), chime::render(Tone::Stopped));
        assert_eq!((finished.len(), stopped.len()), (70_560, 70_560));
        for samples in [&finished, &stopped] {
            let peak = samples.iter().fold(0f32, |p, s| p.max(s.abs()));
            assert!(peak > 0.1 && peak <= 0.95, "heard, and never clipped: {peak}");
            assert!(samples[samples.len() - 1].abs() < 0.001, "it ends rather than stops");
            assert_eq!(samples[0], 0.0, "it starts without a click");
        }
        assert_ne!(finished, stopped);

        let data = chime::wav(&finished).unwrap();
        assert_eq!((&data[0..4], &data[8..16], &data[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        let u32_at = |i: usize| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        assert_eq!(
            (u32_at(4) as usize, u32_at(24), u32_at(40) as usize, data.len()),
            (36 + finished.len() * 2, 44_100, finished.len() * 2, 44 + finished.len() * 2)
        );
        assert_eq!(chime::wav(&[]), None);
        assert_eq!(chime::wav(&[2.0, -2.0]).unwrap()[44..], [0xFF, 0x7F, 0x01, 0x80], "clamped to what sixteen bits hold");
        let file = chime::file(Tone::Stopped).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), chime::wav(&stopped).unwrap());
    }
}
