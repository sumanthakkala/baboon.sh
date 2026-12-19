//! GitHub avatars for the people on a pull request (its author and its reviewers), drawn
//! inline in the Git Ops table beside their logins.
//!
//! **Owner and key.** One store for the app, keyed by login, lower-cased. What is kept is the
//! downloaded picture, bounded at 1 MiB; the window cuts it to a circle at the two sizes the
//! table draws it and keeps nothing else of it.
//!
//! **Work.** A row never fetches: the page asks for the logins it lists (`prefetch`), once per
//! change of that list, and at most four downloads run at a time, off the interface's thread.
//! Arrivals are published together (`flush`, a quarter of a second after the first of a
//! burst) so a page of forty reviewers invalidates the table a handful of times, not forty.
//!
//! **Lifetime and failure.** At most 400 people are kept; past that the oldest go. A login
//! GitHub has no picture for (a bot, a team, a deleted account, no network) is not asked again
//! for thirty minutes, and its row keeps the glyph it had.

use crate::http;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub const LIMIT: usize = 400;
pub const CONCURRENT: usize = 4;
pub const RETRY_AFTER: f64 = 30.0 * 60.0;
/// A picture larger than this is not kept.
pub const BYTE_LIMIT: usize = 1 << 20;
/// How long after the first arrival of a burst the arrivals are published.
pub const FLUSH_DELAY: f64 = 0.25;
/// The two sizes the table draws: beside the author, and beside each reviewer on the smaller line.
pub const REGULAR_POINTS: f64 = 16.0;
pub const SMALL_POINTS: f64 = 13.0;
/// The pixels a picture is asked for and cut at.
pub const PIXELS: u32 = 64;

/// The logins a user's picture can be asked for: a user's login, not a team (`org/slug`) or a
/// bot (`name[bot]`), which have no picture at that address.
pub fn is_user_login(login: &str) -> bool {
    !login.is_empty() && login.len() <= 39 && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn address(login: &str) -> String {
    format!("https://github.com/{login}.png?size={PIXELS}")
}

/// One login's picture from `base` (GitHub, or a test's stand-in); none for anything but a
/// picture of a sensible size.
pub fn download(base: &str, login: &str) -> Option<Vec<u8>> {
    let response = http::send(&http::Request::get(format!("{base}/{login}.png?size={PIXELS}"))).ok()?;
    (response.status == 200 && !response.body.is_empty() && response.body.len() <= BYTE_LIMIT).then_some(response.body)
}

#[derive(Default)]
pub struct Avatars {
    /// Published: what the rows read.
    kept: HashMap<String, Arc<Vec<u8>>>,
    order: VecDeque<String>,
    in_flight: HashSet<String>,
    queued: VecDeque<String>,
    failed: HashMap<String, f64>,
    arrived: Vec<(String, Arc<Vec<u8>>)>,
    flush_scheduled: bool,
}

impl Avatars {
    pub fn avatar(&self, login: &str) -> Option<Arc<Vec<u8>>> {
        self.kept.get(&login.to_lowercase()).cloned()
    }

    pub fn count(&self) -> usize {
        self.kept.len()
    }

    /// Nothing is on its way and nothing waits: a burst has landed whole, and what arrived can
    /// be published without waiting out the delay.
    pub fn is_idle(&self) -> bool {
        self.in_flight.is_empty() && self.queued.is_empty()
    }

    /// Puts a picture in place without fetching it: for a test, or a render of the table.
    pub fn store(&mut self, picture: Vec<u8>, login: &str) {
        let key = login.to_lowercase();
        if !self.kept.contains_key(&key) {
            self.order.push_back(key.clone());
        }
        self.kept.insert(key, Arc::new(picture));
    }

    /// Asks for the pictures of `logins` that are neither kept, on their way, nor recently
    /// missing. Answers the downloads to start now.
    pub fn prefetch<'a>(&mut self, logins: impl IntoIterator<Item = &'a str>, now: f64) -> Vec<String> {
        for raw in logins {
            let login = raw.to_lowercase();
            if !is_user_login(&login)
                || self.kept.contains_key(&login)
                || self.arrived.iter().any(|(each, _)| *each == login)
                || self.in_flight.contains(&login)
                || self.queued.contains(&login)
                || self.failed.get(&login).is_some_and(|when| now - when < RETRY_AFTER)
            {
                continue;
            }
            self.queued.push_back(login);
        }
        self.pump()
    }

    /// The queued logins there is room to start, now on their way.
    fn pump(&mut self) -> Vec<String> {
        let mut start = Vec::new();
        while self.in_flight.len() < CONCURRENT {
            let Some(login) = self.queued.pop_front() else { break };
            self.in_flight.insert(login.clone());
            start.push(login);
        }
        start
    }

    /// A download ended, with its picture or without. Answers the downloads to start in the
    /// room it left, and whether a flush is to be scheduled `FLUSH_DELAY` from now.
    pub fn finished(&mut self, login: &str, picture: Option<Vec<u8>>, now: f64) -> (Vec<String>, bool) {
        self.in_flight.remove(login);
        let mut schedule = false;
        match picture.filter(|picture| !picture.is_empty() && picture.len() <= BYTE_LIMIT) {
            Some(picture) => {
                self.arrived.push((login.to_string(), Arc::new(picture)));
                self.failed.remove(login);
                schedule = !self.flush_scheduled;
                self.flush_scheduled = true;
            }
            None => {
                self.failed.insert(login.to_string(), now);
            }
        }
        (self.pump(), schedule)
    }

    /// Publishes what arrived, together. True when the rows have something new to read.
    pub fn flush(&mut self) -> bool {
        self.flush_scheduled = false;
        if self.arrived.is_empty() {
            return false;
        }
        for (login, picture) in std::mem::take(&mut self.arrived) {
            if !self.kept.contains_key(&login) {
                self.order.push_back(login.clone());
            }
            self.kept.insert(login, picture);
        }
        while self.order.len() > LIMIT {
            if let Some(oldest) = self.order.pop_front() {
                self.kept.remove(&oldest);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;

    #[test]
    fn only_a_users_login_has_a_picture() {
        for login in ["octocat", "some-one", "A1"] {
            assert!(is_user_login(login), "{login}");
        }
        for login in ["", "acme/reviewers", "dependabot[bot]", "né", "spaced out", &"x".repeat(40)] {
            assert!(!is_user_login(login), "{login}");
        }
        assert_eq!(address("octocat"), "https://github.com/octocat.png?size=64");
    }

    #[test]
    fn four_at_a_time_published_together_and_a_miss_waits_half_an_hour() {
        let mut avatars = Avatars::default();
        let logins = ["Ann", "bob", "cy", "dee", "eve", "fay", "acme/team", "ci[bot]", "ann"];
        let started = avatars.prefetch(logins, 0.0);
        assert_eq!(started, ["ann", "bob", "cy", "dee"], "lower-cased, once each, four at a time, teams and bots never asked");
        assert!(avatars.prefetch(logins, 1.0).is_empty(), "asking again starts nothing twice");

        let (next, schedule) = avatars.finished("ann", Some(vec![1, 2, 3]), 2.0);
        assert_eq!((next, schedule), (vec!["eve".to_string()], true), "room for the next; a flush a moment from now");
        assert!(avatars.avatar("Ann").is_none(), "not published until the burst is");
        let (next, schedule) = avatars.finished("bob", Some(vec![4]), 2.1);
        assert_eq!((next, schedule), (vec!["fay".to_string()], false), "the burst shares one flush");
        let (next, schedule) = avatars.finished("cy", None, 2.2);
        assert!(next.is_empty() && !schedule);
        assert!(avatars.prefetch(["ann"], 2.2).is_empty(), "arrived is as good as kept");
        assert!(avatars.flush());
        assert_eq!(avatars.avatar("ANN").as_deref(), Some(&vec![1, 2, 3]));
        assert_eq!(avatars.count(), 2);
        assert!(!avatars.flush(), "nothing new, nothing to redraw");

        // No picture: not asked again for thirty minutes, then asked once more.
        assert!(avatars.prefetch(["cy"], 600.0).is_empty());
        assert_eq!(avatars.prefetch(["cy"], 2.2 + RETRY_AFTER + 1.0), ["cy"]);
        // A picture too large is a miss too.
        let (_, schedule) = avatars.finished("dee", Some(vec![0; BYTE_LIMIT + 1]), 5.0);
        assert!(!schedule && avatars.avatar("dee").is_none());
        assert!(avatars.prefetch(["dee"], 6.0).is_empty());
    }

    #[test]
    fn at_most_four_hundred_are_kept_and_the_oldest_go() {
        let mut avatars = Avatars::default();
        avatars.store(vec![9], "first");
        avatars.store(vec![8], "First");
        assert_eq!((avatars.count(), avatars.avatar("first").as_deref()), (1, Some(&vec![8])));
        for index in 0..LIMIT + 5 {
            let login = format!("user-{index}");
            avatars.prefetch([login.as_str()], 0.0);
            avatars.finished(&login, Some(vec![1]), 0.0);
        }
        assert!(avatars.flush());
        assert_eq!(avatars.count(), LIMIT);
        assert!(avatars.avatar("first").is_none() && avatars.avatar("user-0").is_none(), "the oldest went");
        assert!(avatars.avatar("user-5").is_some() && avatars.avatar(&format!("user-{}", LIMIT + 4)).is_some());
    }

    #[test]
    fn a_picture_is_downloaded_from_a_stand_in_never_from_github() {
        let server = StandIn::serve(|asked| match asked.path() {
            "/octocat.png" => (200, "image/png", "PNGDATA".to_string()),
            "/empty.png" => (200, "image/png", String::new()),
            _ => (404, "text/plain", "Not Found".to_string()),
        });
        assert_eq!(download(&server.url, "octocat").as_deref(), Some("PNGDATA".as_bytes()));
        assert_eq!(download(&server.url, "ghost"), None);
        assert_eq!(download(&server.url, "empty"), None);
        assert_eq!(server.asked()[0].query("size").as_deref(), Some("64"));
    }
}
