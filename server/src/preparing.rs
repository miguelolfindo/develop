//! Keeps the making of working copies going by itself: photos that make the raw reader stop are
//! skipped, a computer that never finishes loses its photo, and this machine's own worker is
//! started again when it ends or hangs. Only when that didn't help do the page and the phones
//! show "stuck", with a button that starts the work over (`restart`). The server's program, the
//! photos, their edits and the paired phones are never touched by any of it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{Queue, Server, LEASE, MAX_TRIES, SELF};

/// How often it looks.
const LOOK: Duration = Duration::from_secs(5);
/// Making one copy may always take this long, on any machine and for any photo: it takes
/// seconds to a few minutes, also on a slow one that has to fetch the raw first.
const PATIENCE: Duration = Duration::from_secs(15 * 60);
/// On machines where copies usually take long: this many times the usual time.
const TIMES_USUAL: f32 = 20.0;
/// A computer that asked for work this recently is helping.
const ASKED_LATELY: Duration = Duration::from_secs(90);

/// A photo that couldn't be made, and why.
pub struct Failed {
    pub rel: String,
    pub why: String,
}

/// This machine's own worker (kept in the queue, under its lock).
#[derive(Default)]
pub struct Own {
    /// Which worker is the current one; an older one stops as soon as it can.
    pub generation: u64,
    /// When the current one last began a round (looking for work, or making one copy).
    beat: Option<Instant>,
    /// Restarts because it hung, since a copy was last made.
    restarts: u32,
    /// It hung again after being restarted: a person has to look.
    gave_up: bool,
}

impl Own {
    /// Worker `generation` begins a round. False when another has taken its place.
    pub fn begins(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.beat = Some(Instant::now());
        self.gave_up = false;
        true
    }

    /// A copy was made (by anyone).
    pub fn made(&mut self) {
        self.restarts = 0;
        self.gave_up = false;
    }
}

/// The longest one copy may take here before its maker is taken to hang.
fn patience(q: &Queue) -> Duration {
    PATIENCE.max(Duration::from_secs_f32((q.per_copy * TIMES_USUAL).clamp(0.0, 1.0e6)))
}

/// Free the photos of computers that went quiet, and of those that say they are still busy but
/// have had one for too long.
pub fn free(q: &mut Queue) {
    let patience = patience(q);
    let mut dropped = Vec::new();
    for j in q.jobs.iter_mut() {
        let Some((holder, at)) = &j.held else { continue };
        // This machine's own worker is looked after by `look`.
        if holder == SELF {
            continue;
        }
        let quiet = at.elapsed() > LEASE;
        if !quiet && !j.started.is_some_and(|t| t.elapsed() > patience) {
            continue;
        }
        eprintln!("{holder} {} {}; back on the queue", if quiet { "went quiet on" } else { "never finished" }, j.rel);
        j.held = None;
        j.started = None;
        j.tries += 1;
        if j.tries >= MAX_TRIES {
            dropped.push((j.key.clone(), j.rel.clone(), if quiet { "every computer that tried it stopped answering" } else { "it takes too long to make" }));
        }
    }
    for (key, rel, why) in dropped {
        q.jobs.retain(|j| j.key != key);
        q.failed.insert(key, Failed { rel, why: why.into() });
    }
}

/// Put another worker in the place of this machine's own, and skip the photo it was on.
fn replace_own(q: &mut Queue, why: &str) {
    while let Some(i) = q.jobs.iter().position(|j| j.held.as_ref().is_some_and(|(h, _)| h == SELF)) {
        let j = q.jobs.remove(i);
        eprintln!("server: skipped {}: {why}", j.rel);
        q.failed.insert(j.key, Failed { rel: j.rel, why: why.into() });
    }
    q.own.generation += 1;
    q.own.beat = Some(Instant::now());
}

/// One look at the work: free what hangs, and start this machine's worker over when it hangs.
/// Once: if the next one hangs too before anything was made, something else is wrong (a folder
/// that stopped answering, say), and more of them wouldn't help.
fn look(q: &mut Queue) {
    free(q);
    if q.own.beat.is_some_and(|b| b.elapsed() > patience(q)) && !q.own.gave_up {
        if q.own.restarts == 0 {
            eprintln!("server: making copies hung; starting it again");
            replace_own(q, "it takes too long to make");
            q.own.restarts = 1;
        } else {
            eprintln!("server: making copies hung again after it was started again");
            q.own.gave_up = true;
        }
    }
}

/// Photos wait, starting over by itself didn't help, and no computer is helping either.
pub fn stuck(q: &Queue) -> bool {
    q.own.gave_up && !q.jobs.is_empty() && !q.helpers.iter().any(|(name, h)| name != SELF && h.asked.is_some_and(|t| t.elapsed() < ASKED_LATELY))
}

/// The last resort, asked for by a person: skip what is stuck and start over. The other waiting
/// photos stay queued. Does nothing (false) when nothing is stuck.
pub fn restart(s: &Server) -> bool {
    let mut q = s.queue();
    if !q.own.gave_up {
        return false;
    }
    println!("making copies is started over, as asked");
    replace_own(&mut q, "it takes too long to make");
    q.own.gave_up = false;
    true
}

/// Why a photo couldn't be made, for people: what the raw reader itself says about a file it
/// can't read is for the log only.
pub fn in_words(why: &str) -> &str {
    if why.starts_with("Could not decode file") { workcopy_crashed() } else { why }
}

/// The photos that couldn't be made, for the phones and the page.
pub fn failed_photos(q: &Queue) -> Vec<serde_json::Value> {
    let mut list: Vec<&Failed> = q.failed.values().collect();
    list.sort_by(|a, b| a.rel.cmp(&b.rel));
    list.iter().map(|f| serde_json::json!({ "path": f.rel, "reason": f.why })).collect()
}

/// Run `worker` (this machine's own) and look after everything, for as long as the server runs.
pub fn watch(s: Arc<Server>, worker: impl Fn(&Server, u64) + Send + Sync + 'static) {
    let worker = Arc::new(worker);
    let mut running: Option<(u64, std::thread::JoinHandle<()>)> = None;
    loop {
        let wanted = {
            let mut q = s.queue();
            // It ended by itself, which it never should: whatever it was on is skipped.
            if running.as_ref().is_some_and(|(g, t)| *g == q.own.generation && t.is_finished()) {
                eprintln!("server: making copies ended unexpectedly; starting it again");
                replace_own(&mut q, workcopy_crashed());
            }
            q.own.generation
        };
        if running.as_ref().map(|r| r.0) != Some(wanted) {
            let (s, worker) = (s.clone(), worker.clone());
            running = std::thread::Builder::new().name("own copies".into()).spawn(move || worker(&s, wanted)).ok().map(|t| (wanted, t));
        }
        std::thread::sleep(LOOK);
        look(&mut s.queue());
    }
}

fn workcopy_crashed() -> &'static str {
    develop_engine::workcopy::CRASHED
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{enqueue, order, HelperInfo};

    fn ago(d: Duration) -> Instant {
        Instant::now().checked_sub(d).expect("the computer has been on for long enough")
    }

    fn queue(photos: &[&str]) -> Queue {
        let mut q = Queue { next_id: 1, ..Default::default() };
        for p in photos {
            enqueue(&mut q, p, format!("key {p}"), 1, false);
        }
        q
    }

    fn hold(q: &mut Queue, i: usize, who: &str, since: Duration, heard: Duration) {
        q.jobs[i].held = Some((who.into(), ago(heard)));
        q.jobs[i].started = Some(ago(since));
    }

    const LONG: Duration = Duration::from_secs(16 * 60);
    const SHORT: Duration = Duration::from_secs(60);

    #[test]
    fn a_computer_that_says_busy_for_ever_loses_its_photo() {
        let mut q = queue(&["a", "b"]);
        hold(&mut q, 0, "Old computer", LONG, Duration::ZERO);
        hold(&mut q, 1, "Computer", SHORT, Duration::ZERO);
        look(&mut q);
        assert!(q.jobs[0].held.is_none() && q.jobs[0].tries == 1);
        assert!(q.jobs[1].held.is_some());
        // Tried ones wait behind the others.
        q.jobs[1].held = None;
        assert!(order(&q.jobs[1]) < order(&q.jobs[0]));
    }

    #[test]
    fn a_slow_setup_gets_more_time() {
        let mut q = queue(&["a"]);
        q.per_copy = 120.0;
        hold(&mut q, 0, "Slow computer", LONG, Duration::ZERO);
        look(&mut q);
        assert!(q.jobs[0].held.is_some());
    }

    #[test]
    fn a_quiet_computer_loses_its_photo_and_the_third_time_it_is_skipped() {
        let mut q = queue(&["a"]);
        for _ in 0..3 {
            hold(&mut q, 0, "Computer", Duration::from_secs(130), Duration::from_secs(130));
            free(&mut q);
        }
        assert!(q.jobs.is_empty());
        assert_eq!(failed_photos(&q)[0]["path"], "a");
    }

    #[test]
    fn this_machine_starts_over_once_then_says_it_is_stuck() {
        let mut q = queue(&["a", "b", "c"]);
        assert!(q.own.begins(0));
        hold(&mut q, 0, SELF, LONG, LONG);
        look(&mut q);
        assert_eq!(q.jobs.len(), 3, "it may still be working");
        q.own.beat = Some(ago(LONG));
        look(&mut q);
        assert_eq!((q.jobs.len(), q.failed.len(), q.own.generation), (2, 1, 1));
        assert!(!stuck(&q) && !q.own.begins(0) && q.own.begins(1));
        // The next one hangs as well.
        hold(&mut q, 0, SELF, LONG, LONG);
        q.own.beat = Some(ago(LONG));
        look(&mut q);
        look(&mut q);
        assert!(stuck(&q));
        assert_eq!((q.jobs.len(), q.own.generation), (2, 1), "nothing more is dropped by itself");
        // A computer that helps gets it done anyway.
        q.helpers.insert("Computer".into(), HelperInfo { asked: Some(Instant::now()), ..Default::default() });
        assert!(!stuck(&q));
        q.helpers.clear();
        // It came back by itself.
        assert!(q.own.begins(1));
        assert!(!stuck(&q));
    }
}
