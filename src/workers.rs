//! Background threads for the window's picture work (thumbnails, face close-ups): how many, and
//! running them below the window's priority so scrolling and sliders stay smooth while they
//! work. The number comes from the machine (see `develop_engine::threads`) or the user's choice
//! in Settings; work suited to the graphics card (drawing the photo, AI) is not run here.

/// Pictures in the making at once that a picture queue starts with (the number Develop used
/// before it measured): enough to hide a disk's or network share's delay.
const IN_FLIGHT: usize = 4;
/// The fewest a measured queue goes down to.
const IN_FLIGHT_LEAST: usize = 2;
/// The most a picture queue goes up to: past twice the processor's threads the processor can't
/// help, and past 32 a file server is only sent more than it can answer (each picture in the
/// making also holds a decoded preview in memory).
pub fn in_flight_most() -> usize {
    (2 * develop_engine::threads::available()).clamp(IN_FLIGHT, 32)
}

/// Threads made for a picture queue: room for the most a measured queue may use, or for any
/// number chosen in Settings (only as many as its `Gate` allows work at once; the rest wait).
pub fn picture_threads() -> usize {
    in_flight_most().max(develop_engine::threads::available())
}

/// How often waiting threads look again at the number chosen in Settings, so a change there
/// applies while Develop runs.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_millis(250);

/// The number chosen in Settings changed (0: back to Automatic): used at once by every picture
/// queue and by reading ahead, with no restart.
pub fn choose(threads: usize) {
    develop_engine::threads::choose(threads);
}

/// How many pictures a queue makes at once. Making a thumbnail is mostly waiting on the disk or
/// network share, and how many requests at once a drive answers fastest only measuring can tell
/// (a busy NAS over the network gets slower with too many, a fast local disk wants more), so it
/// is measured as the queue works, like `read_measured`: from `IN_FLIGHT`, doubling while the
/// pictures come clearly faster, back to the best number when they don't. Measured again for
/// each folder opened (so for each drive or share). With a number chosen in Settings, that
/// number is used as it is.
pub struct Gate {
    state: std::sync::Mutex<GateState>,
    wake: std::sync::Condvar,
}

struct GateState {
    allowed: usize,
    running: usize,
    /// Chosen in Settings: not measured.
    fixed: bool,
    settled: bool,
    best: f64,
    /// The step being measured: pictures finished, since when, and whether the queue had work
    /// waiting all along (a step with idle moments measures the scrolling, not the drive).
    done: usize,
    since: std::time::Instant,
    busy: bool,
    closed: bool,
    name: &'static str,
}

impl Gate {
    pub fn new(name: &'static str) -> std::sync::Arc<Gate> {
        let chosen = develop_engine::threads::chosen();
        let state = GateState {
            allowed: chosen.unwrap_or(IN_FLIGHT),
            running: 0,
            fixed: chosen.is_some(),
            settled: chosen.is_some(),
            best: 0.0,
            done: 0,
            since: std::time::Instant::now(),
            busy: true,
            closed: false,
            name,
        };
        std::sync::Arc::new(Gate { state: std::sync::Mutex::new(state), wake: std::sync::Condvar::new() })
    }

    /// Wait for a turn to make a picture. False once the queue is closed.
    pub fn enter(&self) -> bool {
        let Ok(mut s) = self.state.lock() else { return false };
        loop {
            Self::follow_choice(&mut s);
            if s.closed || s.running < s.allowed {
                break;
            }
            s = match self.wake.wait_timeout(s, LOOK_AGAIN) {
                Ok((s, _)) => s,
                Err(_) => return false,
            };
        }
        s.running += 1;
        !s.closed
    }

    /// Take up a change of the number chosen in Settings: a number is used as it is; back to
    /// Automatic, measuring starts again.
    fn follow_choice(s: &mut GateState) {
        match develop_engine::threads::chosen() {
            Some(n) if !s.fixed || s.allowed != n => {
                s.fixed = true;
                s.settled = true;
                s.allowed = n;
            }
            None if s.fixed => {
                s.fixed = false;
                s.settled = false;
                s.allowed = IN_FLIGHT;
                s.best = 0.0;
                s.done = 0;
            }
            _ => {}
        }
    }

    /// A picture is made (`made`: one was taken from the queue, `waiting`: others were waiting
    /// when it was taken); after enough, judge the step.
    pub fn leave(&self, made: bool, waiting: bool) {
        let Ok(mut s) = self.state.lock() else { return };
        s.running = s.running.saturating_sub(1);
        if made && !s.fixed && !s.settled {
            if s.done == 0 {
                s.since = std::time::Instant::now();
                s.busy = true;
            }
            s.done += 1;
            s.busy &= waiting;
            let step = (s.allowed * 4).max(16);
            if s.done >= step {
                if s.busy {
                    let rate = s.done as f64 / s.since.elapsed().as_secs_f64().max(1e-6);
                    let (next, settled) = step_reads(s.allowed, rate, s.best, IN_FLIGHT_LEAST, in_flight_most());
                    crate::timing(&format!("{}: {} made {} at a time, {rate:.1} a second; next {next}", s.name, s.done, s.allowed), s.since);
                    s.best = s.best.max(rate);
                    s.allowed = next;
                    s.settled = settled;
                }
                s.done = 0;
            }
        }
        self.wake.notify_all();
    }

    /// Measure again (another folder, maybe on another drive).
    pub fn restart(&self) {
        if let Ok(mut s) = self.state.lock() {
            if !s.fixed {
                s.allowed = IN_FLIGHT;
                s.settled = false;
                s.best = 0.0;
                s.done = 0;
            }
        }
        self.wake.notify_all();
    }

    pub fn close(&self) {
        if let Ok(mut s) = self.state.lock() {
            s.closed = true;
        }
        self.wake.notify_all();
    }

    #[cfg(test)]
    fn allowed(&self) -> usize {
        self.state.lock().map_or(0, |s| s.allowed)
    }
}

/// Take the user's choice from Settings (0 or none: work it out). Called once at start, before
/// any worker is made; a change applies from the next start.
pub fn load_choice() {
    develop_engine::threads::choose(crate::prefs::number("threads", 0) as usize);
}

/// Run the calling thread below the window's priority for the processor (its disk and network
/// reads keep their normal priority, so thumbnails on screen still come quickly).
pub fn lower_priority() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    #[cfg(target_os = "linux")]
    unsafe {
        // On Linux a thread's nice value is its own: raising it affects this thread only.
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        let _ = libc::setpriority(libc::PRIO_PROCESS as _, tid, 5);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        // "Utility": work the user started but isn't waiting on each moment of.
        let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// Reads in flight that `read_measured` starts with, and the most it goes to: a ceiling so a
/// slow file server is never sent hundreds of requests at once. The number used lies between,
/// found by measuring.
const MEASURE_FROM: usize = 2;
const MEASURE_CEILING: usize = 64;
/// How much faster a step must get through its files for doubling the reads to count as helping.
const MEASURE_GAIN: f64 = 1.15;

/// After a step read at `rate` files a second with `threads` reads in flight, and the best step
/// so far managed `best` with half as many: the number for the next step, and whether that
/// number is settled. Doubling goes on while it clearly helps; when it doesn't, the number goes
/// back to the one that was best and stays.
pub fn next_reads(threads: usize, rate: f64, best: f64) -> (usize, bool) {
    step_reads(threads, rate, best, MEASURE_FROM, MEASURE_CEILING)
}

/// `next_reads` between `least` and `most`.
pub fn step_reads(threads: usize, rate: f64, best: f64, least: usize, most: usize) -> (usize, bool) {
    if rate >= best * MEASURE_GAIN && threads < most {
        ((threads * 2).min(most), false)
    } else if rate >= best * MEASURE_GAIN || threads <= least {
        (threads, true)
    } else {
        ((threads / 2).max(least), true)
    }
}

/// `read` on every file, several at a time, in order of `files`. How many at a time suits the
/// files' place, which only measuring can tell: a local disk keeps up with a few, a network
/// share needs more in flight to hide each request's round trip, and too many crowd out the
/// thumbnails sharing the same connection. So the files are read in steps, starting with
/// `MEASURE_FROM` at a time and doubling while each step gets through clearly faster.
pub fn read_measured<T: Send>(files: Vec<std::path::PathBuf>, read: impl Fn(&std::path::Path) -> T + Sync) -> Vec<(std::path::PathBuf, T)> {
    use rayon::prelude::*;
    let mut out = Vec::with_capacity(files.len());
    let mut rest = files.into_iter();
    let (mut threads, mut settled, mut best) = (MEASURE_FROM, false, 0.0f64);
    loop {
        // Enough files per step that its time is more than noise.
        let step: Vec<std::path::PathBuf> = if settled { rest.by_ref().collect() } else { rest.by_ref().take((threads * 8).max(32)).collect() };
        if step.is_empty() {
            break;
        }
        let t = std::time::Instant::now();
        let count = step.len();
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).start_handler(|_| lower_priority()).build();
        let job = || step.into_par_iter().map(|p| {
            let v = read(&p);
            (p, v)
        }).collect::<Vec<_>>();
        out.extend(match pool {
            Ok(pool) => pool.install(job),
            Err(_) => job(),
        });
        if !settled {
            let rate = count as f64 / t.elapsed().as_secs_f64().max(1e-6);
            let (next, done) = next_reads(threads, rate, best);
            crate::timing(&format!("{count} files read {threads} at a time: {rate:.0} a second; next {next}"), t);
            best = best.max(rate);
            threads = next;
            settled = done;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_double_while_it_helps_and_go_back_when_it_doesnt() {
        // Each doubling a clear gain: keep doubling.
        assert_eq!(next_reads(2, 100.0, 0.0), (4, false));
        assert_eq!(next_reads(4, 190.0, 100.0), (8, false));
        // Hardly faster with 16 than with 8: back to 8, settled.
        assert_eq!(next_reads(16, 200.0, 190.0), (8, true));
        // Never below the start, never past the ceiling.
        assert_eq!(next_reads(2, 50.0, 100.0), (2, true));
        assert_eq!(next_reads(MEASURE_CEILING, 1e9, 1.0), (MEASURE_CEILING, true));
    }

    #[test]
    fn every_file_is_read_once_in_order() {
        let files: Vec<std::path::PathBuf> = (0..500).map(|i| format!("f{i}").into()).collect();
        let out = read_measured(files.clone(), |p| p.to_string_lossy().len());
        assert_eq!(out.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>(), files);
    }
}

/// Work done on spare threads a few items ahead of the thread that uses it, handed over in the
/// items' order. For a loop whose every step needs something slow to read first (a photo's
/// preview over the network) and then does work that can't be shared out (the graphics card's
/// face and search models): the reading for the next steps happens while this one is worked on.
/// At most two items per working thread are done ahead, so memory stays small however long the
/// list.
pub struct Ahead<T> {
    shared: std::sync::Arc<(std::sync::Mutex<AheadState<T>>, std::sync::Condvar)>,
    next: usize,
    total: usize,
    threads: usize,
}

struct AheadState<T> {
    done: std::collections::HashMap<usize, std::thread::Result<T>>,
    /// The item the user of the results waits for next.
    wanted: usize,
    closed: bool,
    /// Threads at work now, and how many may be: as few as keep the user of the results fed.
    /// It starts at one and grows by one each time the user had to wait for an item, so reading
    /// ahead never takes more of the processor than the work it feeds needs.
    active: usize,
    allowed: usize,
}

impl<T: Send + 'static> Ahead<T> {
    /// Start `work` on `items` with `threads` threads, below the window's priority.
    pub fn new<I: Send + 'static>(items: Vec<I>, threads: usize, work: impl Fn(I) -> T + Send + Sync + 'static) -> Self {
        use std::sync::{Arc, Condvar, Mutex};
        let total = items.len();
        let threads = threads.max(1).min(total.max(1));
        let queue = Arc::new(Mutex::new(items.into_iter().enumerate()));
        let shared = Arc::new((Mutex::new(AheadState { done: Default::default(), wanted: 0, closed: false, active: 0, allowed: 1 }), Condvar::new()));
        let work = Arc::new(work);
        for _ in 0..threads.min(total) {
            let (queue, shared, work) = (queue.clone(), shared.clone(), work.clone());
            std::thread::spawn(move || {
                lower_priority();
                loop {
                    // Items are taken in order, so the one waited for is always taken or done.
                    let Some((i, item)) = queue.lock().ok().and_then(|mut q| q.next()) else { return };
                    {
                        let (lock, wake) = &*shared;
                        let Ok(mut s) = lock.lock() else { return };
                        // The item waited for next always goes ahead, so it can't be held up.
                        // A number chosen in Settings is used as it is, from the moment it is chosen.
                        let limit = |s: &AheadState<T>| develop_engine::threads::chosen().unwrap_or(s.allowed);
                        while !s.closed && (i >= s.wanted + 2 * limit(&s).max(1) || (s.active >= limit(&s) && i != s.wanted)) {
                            s = match wake.wait_timeout(s, LOOK_AGAIN) {
                                Ok((s, _)) => s,
                                Err(_) => return,
                            };
                        }
                        if s.closed {
                            return;
                        }
                        s.active += 1;
                    }
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(item)));
                    let (lock, wake) = &*shared;
                    let Ok(mut s) = lock.lock() else { return };
                    s.active -= 1;
                    s.done.insert(i, result);
                    wake.notify_all();
                }
            });
        }
        Self { shared, next: 0, total, threads }
    }

    /// The next item's result, in order. None after the last item (or if the threads could not
    /// carry on); Some(None) when the work on this item failed, so the caller does it itself.
    pub fn next(&mut self) -> Option<Option<T>> {
        if self.next >= self.total {
            return None;
        }
        let (lock, wake) = &*self.shared;
        let mut s = lock.lock().ok()?;
        if !s.done.contains_key(&self.next) {
            // Waiting: reading ahead isn't keeping up, so one more thread may work.
            s.allowed = (s.allowed + 1).min(self.threads);
            wake.notify_all();
        }
        loop {
            if let Some(result) = s.done.remove(&self.next) {
                self.next += 1;
                s.wanted = self.next;
                wake.notify_all();
                return Some(result.ok());
            }
            s = wake.wait(s).ok()?;
        }
    }
}

impl<T> Drop for Ahead<T> {
    /// Stopped part-way: the threads finish the item in hand and end.
    fn drop(&mut self) {
        let (lock, wake) = &*self.shared;
        if let Ok(mut s) = lock.lock() {
            s.closed = true;
        }
        wake.notify_all();
    }
}

#[cfg(test)]
mod ahead_tests {
    use super::Ahead;

    #[test]
    fn results_come_in_order_and_a_failed_item_is_left_to_the_caller() {
        let mut ahead = Ahead::new((0..300u32).collect(), 4, |i| {
            if i == 7 {
                panic!("cannot read this one");
            }
            // Later items finish sooner, to mix up the order they are done in.
            std::thread::sleep(std::time::Duration::from_micros(u64::from(300 - i)));
            i * 2
        });
        let mut got = Vec::new();
        while let Some(r) = ahead.next() {
            got.push(r);
        }
        assert_eq!(got.len(), 300);
        assert_eq!(got[7], None);
        assert!(got.iter().enumerate().filter(|(i, _)| *i != 7).all(|(i, r)| *r == Some(i as u32 * 2)));
    }

    #[test]
    fn reading_ahead_takes_no_more_threads_than_the_work_it_feeds_needs() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (now, most) = (std::sync::Arc::new(AtomicUsize::new(0)), std::sync::Arc::new(AtomicUsize::new(0)));
        let (n, m) = (now.clone(), most.clone());
        let mut ahead = Ahead::new((0..60u32).collect(), 8, move |i| {
            let at = n.fetch_add(1, Ordering::SeqCst) + 1;
            m.fetch_max(at, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(2));
            n.fetch_sub(1, Ordering::SeqCst);
            i
        });
        // A slow user of the results: reading ahead one at a time keeps up with it.
        while let Some(r) = ahead.next() {
            assert!(r.is_some());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(most.load(Ordering::SeqCst) <= 3, "{} threads at once", most.load(Ordering::SeqCst));
    }

    #[test]
    fn stopping_part_way_lets_the_threads_end() {
        let mut ahead = Ahead::new((0..10_000u32).collect(), 3, |i| i);
        assert_eq!(ahead.next(), Some(Some(0)));
        drop(ahead);
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;

    /// The number chosen in Settings is one for the whole program: tests that change it or
    /// depend on it take turns.
    static CHOICE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Feed a gate pictures made at the rate a drive gives with `n` at once; the most it allowed.
    fn run(gate: &Gate, drive: impl Fn(usize) -> f64, steps: usize) -> usize {
        let mut most = 0;
        for _ in 0..steps {
            let n = gate.allowed();
            most = most.max(n);
            let count = (n * 4).max(16);
            for i in 0..count {
                gate.enter();
                gate.leave(true, true);
                if i == 0 {
                    // As if this step took as long as the drive would.
                    gate.state.lock().unwrap().since = std::time::Instant::now() - std::time::Duration::from_secs_f64(count as f64 / drive(n));
                }
            }
        }
        most
    }

    #[test]
    fn the_number_at_once_follows_what_the_drive_gives() {
        let _turn = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
        if develop_engine::threads::chosen().is_some() {
            return;
        }
        // A drive no faster with more than 4 at once: 8 is tried, then it goes back to 4.
        let gate = Gate::new("test");
        assert!(run(&gate, |n| 10.0 * n.min(4) as f64, 6) > IN_FLIGHT);
        assert_eq!(gate.allowed(), IN_FLIGHT);
        // A drive that keeps getting faster: up to the most allowed.
        gate.restart();
        run(&gate, |n| 10.0 * n as f64, 8);
        assert_eq!(gate.allowed(), in_flight_most());
        // Idle moments (scrolling stopped) measure nothing.
        gate.restart();
        for _ in 0..40 {
            gate.enter();
            gate.leave(true, false);
        }
        assert_eq!(gate.allowed(), IN_FLIGHT);
    }

    #[test]
    fn a_number_chosen_in_settings_applies_at_once() {
        let _turn = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
        if std::env::var_os("DEVELOP_THREADS").is_some() {
            return;
        }
        let gate = Gate::new("test");
        choose(3);
        gate.enter();
        gate.leave(false, false);
        assert_eq!(gate.allowed(), 3);
        // A waiting thread goes as soon as the number is raised.
        for _ in 0..3 {
            gate.enter();
        }
        let g = std::sync::Arc::clone(&gate);
        let waiting = std::thread::spawn(move || g.enter());
        std::thread::sleep(std::time::Duration::from_millis(50));
        choose(4);
        assert!(waiting.join().unwrap());
        for _ in 0..4 {
            gate.leave(false, false);
        }
        // Back to Automatic: measuring starts again.
        choose(0);
        gate.enter();
        assert_eq!(gate.allowed(), IN_FLIGHT);
    }

    #[test]
    fn a_closed_gate_lets_waiting_threads_go() {
        let _turn = CHOICE.lock().unwrap_or_else(|e| e.into_inner());
        let gate = Gate::new("test");
        let n = gate.allowed();
        for _ in 0..n {
            gate.enter();
        }
        let g = std::sync::Arc::clone(&gate);
        let waiting = std::thread::spawn(move || g.enter());
        std::thread::sleep(std::time::Duration::from_millis(20));
        gate.close();
        assert!(!waiting.join().unwrap());
    }
}
