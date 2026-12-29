//! Evidence for a frozen window. A thread pings the interface's thread every quarter second;
//! when a ping goes unanswered for a second, the app samples itself (`/usr/bin/sample`, two
//! seconds, the main thread's stack included) into `hangs/` in its data folder and notes the
//! hang's length once the main thread comes back. A hang that cannot be reproduced on demand
//! can still be read afterwards.
//!
//! `Watch` is the reckoning, on a clock handed in; `Watchdog` is the thread. The window gives
//! it the way to reach its own thread.

use crate::zones::Zone;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// How long a ping may go unanswered before it is a hang.
pub const THRESHOLD: f64 = 1.0;
/// How often the main thread is pinged.
pub const INTERVAL: f64 = 0.25;
/// Samples kept; older ones are pruned.
pub const KEEP: usize = 12;
/// The least time between two samples: one long hang, or a run of them, is sampled once.
pub const SAMPLE_GAP: f64 = 30.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Watch {
    last_pong: f64,
    hang_start: Option<f64>,
    sampling: bool,
    last_sample: f64,
}

impl Watch {
    pub fn new(now: f64) -> Watch {
        Watch { last_pong: now, hang_start: None, sampling: false, last_sample: f64::NEG_INFINITY }
    }

    /// The main thread answered. When it had been silent past the threshold, how long for.
    pub fn pong(&mut self, now: f64) -> Option<f64> {
        self.last_pong = now;
        self.hang_start.take().map(|start| now - start)
    }

    /// The watching thread's look, each interval. True when this is the moment to sample.
    pub fn tick(&mut self, now: f64) -> bool {
        let silence = now - self.last_pong;
        if silence <= THRESHOLD {
            return false;
        }
        if self.hang_start.is_none() {
            self.hang_start = Some(now - silence);
        }
        if self.sampling || now - self.last_sample <= SAMPLE_GAP {
            return false;
        }
        self.sampling = true;
        self.last_sample = now;
        true
    }

    pub fn sampled(&mut self) {
        self.sampling = false;
    }
}

pub fn directory(data_dir: &Path) -> PathBuf {
    data_dir.join("hangs")
}

/// A moment as a file's name: `2026-12-18-093005`, in the Mac's own zone.
pub fn stamp(unix: i64, zone: &Zone) -> String {
    let at = zone.civil(unix);
    format!("{:04}-{:02}-{:02}-{:02}{:02}{:02}", at.year, at.month, at.day, at.hour, at.minute, at.second)
}

/// The line the log gets once the main thread is back.
pub fn log_line(stamp: &str, seconds: f64) -> String {
    format!("{stamp} main thread unresponsive for {seconds:.1} s\n")
}

pub fn append(directory: &Path, line: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(directory);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(directory.join("hangs.log")) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Keeps the newest few samples.
pub fn prune(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else { return };
    let mut samples: Vec<PathBuf> =
        entries.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|extension| extension == "txt")).collect();
    samples.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    for old in samples.into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(old);
    }
}

/// The command that samples a process for two seconds into a file; the main thread is the
/// first thread in the file.
pub fn sample_command(pid: u32, file: &Path) -> (String, Vec<String>) {
    (
        "/usr/bin/sample".to_string(),
        vec![pid.to_string(), "2".into(), "1".into(), "-mayDie".into(), "-file".into(), file.to_string_lossy().into_owned()],
    )
}

/// Samples this process into `hangs/<stamp>.txt` and prunes old samples. The file's path, when
/// the sampler could be run.
pub fn sample(directory: &Path, stamp: &str) -> Option<PathBuf> {
    // The sampler is macOS's; elsewhere the log's line is what there is.
    if !cfg!(target_os = "macos") {
        return None;
    }
    let _ = std::fs::create_dir_all(directory);
    let file = directory.join(format!("{stamp}.txt"));
    let (program, arguments) = sample_command(std::process::id(), &file);
    let ran = std::process::Command::new(program)
        .args(arguments)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok();
    prune(directory);
    ran.then_some(file)
}

/// The watching thread. `ping` is handed a closure to run on the interface's own thread; the
/// closure is the pong.
pub struct Watchdog {
    stop: Arc<Mutex<bool>>,
}

impl Watchdog {
    pub fn start(data_dir: &Path, ping: impl Fn(Box<dyn FnOnce() + Send>) + Send + 'static) -> Watchdog {
        let began = std::time::Instant::now();
        let clock = move || began.elapsed().as_secs_f64();
        let unix = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_secs() as i64).unwrap_or(0);
        let watch = Arc::new(Mutex::new(Watch::new(0.0)));
        let stop = Arc::new(Mutex::new(false));
        let stopped = stop.clone();
        let hangs = directory(data_dir);
        let zone = Zone::local();
        let _ = std::thread::Builder::new().name("sh.baboon.app.hang-watchdog".into()).spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs_f64(INTERVAL));
            if *stopped.lock().unwrap() {
                return;
            }
            let (answer, folder, zone_for_pong) = (watch.clone(), hangs.clone(), zone.clone());
            ping(Box::new(move || {
                let hung = answer.lock().unwrap().pong(clock());
                if let Some(seconds) = hung {
                    eprintln!("Baboon.sh: main thread was unresponsive for {seconds:.1} s");
                    append(&folder, &log_line(&stamp(unix(), &zone_for_pong), seconds));
                }
            }));
            let should_sample = watch.lock().unwrap().tick(clock());
            if should_sample {
                match sample(&hangs, &stamp(unix(), &zone)) {
                    Some(file) => eprintln!("Baboon.sh: main thread unresponsive; sampled into {}", file.display()),
                    None => eprintln!("Baboon.sh: could not sample a hang"),
                }
                watch.lock().unwrap().sampled();
            }
        });
        Watchdog { stop }
    }

    pub fn stop(&self) {
        *self.stop.lock().unwrap() = true;
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silence_past_the_threshold_is_sampled_once_and_its_length_noted() {
        let mut watch = Watch::new(0.0);
        for step in 1..=4 {
            assert!(!watch.tick(step as f64 * 0.25));
            assert_eq!(watch.pong(step as f64 * 0.25), None, "answered in time: nothing to say");
        }
        // The main thread stops answering at 1.0.
        assert!(!watch.tick(1.75), "under a second is a busy moment, not a hang");
        assert!(watch.tick(2.25), "past it, sample");
        assert!(!watch.tick(2.5), "one sample at a time");
        watch.sampled();
        assert!(!watch.tick(4.5), "and not again for half a minute, however long it lasts");
        let silent = watch.pong(6.0).unwrap();
        assert!((silent - 5.0).abs() < 1e-9, "the hang began at the last answer: {silent}");
        assert_eq!(watch.pong(6.25), None);

        // A second hang soon after is noted but not sampled; a later one is.
        assert!(!watch.tick(8.0));
        assert!(watch.pong(9.0).is_some());
        assert!(watch.tick(40.0), "more than half a minute after the last sample, a new hang is sampled");
    }

    #[test]
    fn samples_are_named_by_the_moment_and_the_newest_twelve_kept() {
        let zone = Zone::utc();
        assert_eq!(stamp(1_797_586_205, &zone), "2026-12-18-093005");
        assert_eq!(log_line("2026-12-18-093005", 3.26), "2026-12-18-093005 main thread unresponsive for 3.3 s\n");
        let (program, arguments) = sample_command(4242, Path::new("/tmp/h/x.txt"));
        assert_eq!((program.as_str(), arguments.join(" ")), ("/usr/bin/sample", "4242 2 1 -mayDie -file /tmp/h/x.txt".to_string()));

        let data = std::env::temp_dir().join(format!("baboon-hangs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let hangs = directory(&data);
        assert!(hangs.ends_with("hangs"));
        append(&hangs, "one\n");
        append(&hangs, "two\n");
        assert_eq!(std::fs::read_to_string(hangs.join("hangs.log")).unwrap(), "one\ntwo\n");
        for day in 1..=15 {
            std::fs::write(hangs.join(format!("2026-12-{day:02}-120000.txt")), "sample").unwrap();
        }
        prune(&hangs);
        let mut left: Vec<String> =
            std::fs::read_dir(&hangs).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left.len(), KEEP + 1, "twelve samples and the log");
        assert_eq!(left[0], "2026-12-04-120000.txt", "the oldest three went");
        assert!(left.contains(&"hangs.log".to_string()));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn the_thread_pings_and_a_main_thread_that_answers_is_never_sampled() {
        let data = std::env::temp_dir().join(format!("baboon-hang-thread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let pings = Arc::new(Mutex::new(0));
        let counted = pings.clone();
        let watchdog = Watchdog::start(&data, move |pong| {
            *counted.lock().unwrap() += 1;
            pong();
        });
        std::thread::sleep(std::time::Duration::from_millis(900));
        watchdog.stop();
        assert!(*pings.lock().unwrap() >= 2);
        assert!(!directory(&data).exists(), "nothing hung, nothing written");
    }
}
