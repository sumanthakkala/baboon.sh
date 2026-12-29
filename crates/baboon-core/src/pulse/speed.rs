//! The speed test where the system has none of its own: a few connections at once fetch, then
//! send, pieces of nothing for a few seconds, and what went through is divided by the time.

use super::NetworkSpeed;
use crate::http::{self, Request};
use std::time::{Duration, Instant};

const CONNECTIONS: usize = 4;
const EACH_WAY: Duration = Duration::from_secs(8);
/// The first piece, and the largest: pieces grow while they go through quickly, so a slow
/// connection is not still busy with a large one long after the time is up.
const DOWN_PIECES: (usize, usize) = (250_000, 10_000_000);
const UP_PIECES: (usize, usize) = (100_000, 5_000_000);
const QUICK: Duration = Duration::from_millis(700);
/// A piece that takes longer is stuck, and is not waited for.
const STUCK: Duration = Duration::from_secs(10);

fn unreachable_server<T>(_: T) -> String {
    "The speed test could not reach its server. Check your connection and try again.".to_string()
}

/// One request, and how many bytes of it count.
fn piece(url: &str, sends: Option<usize>) -> Result<usize, String> {
    let mut request = match sends {
        Some(size) => Request::post(url, vec![0; size]).header("Content-Type", "application/octet-stream"),
        None => Request::get(url),
    };
    request.timeout = STUCK;
    let answer = http::send(&request).map_err(unreachable_server)?;
    if !answer.is_success() {
        return Err(unreachable_server(()));
    }
    Ok(sends.unwrap_or(answer.body.len()))
}

/// Bits a second, over every connection, until the time is up. A piece begun in time is
/// finished, and the time counted ends with the last one that went through.
fn throughput(ask: impl Fn(usize) -> Result<usize, String> + Sync, pieces: (usize, usize), lasting: Duration) -> Result<f64, String> {
    let begun = Instant::now();
    let ask = &ask;
    let totals: Vec<Result<(usize, Duration), String>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..CONNECTIONS)
            .map(|_| {
                scope.spawn(move || {
                    let (mut total, mut size, mut last) = (0, pieces.0, Duration::ZERO);
                    while begun.elapsed() < lasting {
                        let asked = Instant::now();
                        match ask(size) {
                            Ok(bytes) => {
                                (total, last) = (total + bytes, begun.elapsed());
                                if asked.elapsed() < QUICK {
                                    size = (size * 2).min(pieces.1);
                                }
                            }
                            // What has gone through still counts when a later piece is refused.
                            Err(_) if total > 0 => break,
                            Err(why) => return Err(why),
                        }
                    }
                    Ok((total, last))
                })
            })
            .collect();
        workers.into_iter().map(|worker| worker.join().unwrap_or_else(|_| Err(unreachable_server(())))).collect()
    });
    let went = || totals.iter().filter_map(|total| total.as_ref().ok());
    let took = went().map(|(_, last)| last.as_secs_f64()).fold(0.001, f64::max);
    let through: usize = went().map(|(total, _)| total).sum();
    if through == 0 {
        return Err(totals.into_iter().find_map(Result::err).unwrap_or_else(|| unreachable_server(())));
    }
    Ok(through as f64 * 8.0 / took)
}

pub fn measure(server: &str) -> Result<NetworkSpeed, String> {
    measure_for(server, EACH_WAY)
}

fn measure_for(server: &str, each_way: Duration) -> Result<NetworkSpeed, String> {
    // The connection is made by the first; the best of the rest is the way there and back.
    let nothing = format!("{server}/__down?bytes=0");
    piece(&nothing, None)?;
    let latency = (0..5)
        .filter_map(|_| {
            let asked = Instant::now();
            piece(&nothing, None).ok().map(|_| asked.elapsed().as_secs_f64() * 1000.0)
        })
        .reduce(f64::min);
    let down = throughput(|size| piece(&format!("{server}/__down?bytes={size}"), None), DOWN_PIECES, each_way)?;
    let up = throughput(|size| piece(&format!("{server}/__up"), Some(size)), UP_PIECES, each_way)?;
    Ok(NetworkSpeed { download_mbps: down / 1e6, upload_mbps: up / 1e6, idle_latency_ms: latency, responsiveness: None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::standin::StandIn;

    #[test]
    fn both_ways_and_the_latency_are_measured_and_a_server_that_refuses_is_said_plainly() {
        let server = StandIn::serve(|asked| {
            (
                200,
                "application/octet-stream",
                if asked.method == "GET" && !asked.target.ends_with("bytes=0") { "x".repeat(50_000) } else { String::new() },
            )
        });
        let speed = measure_for(&server.url, Duration::from_millis(100)).unwrap();
        assert!(speed.download_mbps > 0.0 && speed.upload_mbps > 0.0);
        assert!(speed.idle_latency_ms.is_some() && speed.responsiveness.is_none());
        // A piece that gets stuck at the end is neither counted nor held against the rest.
        let (begun, sent) = (Instant::now(), std::sync::atomic::AtomicUsize::new(0));
        let stuck = |size: usize| {
            if begun.elapsed() < Duration::from_millis(100) {
                std::thread::sleep(Duration::from_millis(5));
                sent.fetch_add(size, std::sync::atomic::Ordering::SeqCst);
                return Ok(size);
            }
            std::thread::sleep(Duration::from_millis(1500));
            Err("stuck".to_string())
        };
        let bits = throughput(stuck, (1000, 1000), Duration::from_millis(150)).unwrap();
        let with_the_wait = sent.into_inner() as f64 * 8.0 / begun.elapsed().as_secs_f64();
        assert!(bits > with_the_wait * 2.0, "{bits} against {with_the_wait}");
        let shut = StandIn::serve(|_| (503, "text/plain", String::new()));
        assert!(measure_for(&shut.url, Duration::from_millis(50)).unwrap_err().contains("could not reach"));
    }
}
