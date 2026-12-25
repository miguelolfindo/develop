//! How many threads background work may use, worked out from the machine it runs on, so the
//! same build suits a 4-thread laptop and a 32-thread workstation. One rule for the desktop app
//! and the file server.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Threads chosen by the user (0: not chosen, work it out).
static CHOSEN: AtomicUsize = AtomicUsize::new(0);

/// Processor threads this program may use: what the system reports, which already counts
/// limits set on it (a container's CPU limit, an affinity mask).
pub fn available() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Threads for background work when nobody chose a number: all but one, which is left for the
/// window (or, on a file server, for serving files). At least one.
pub fn spare() -> usize {
    available().saturating_sub(1).max(1)
}

/// The number the user chose (Settings), or 0 to go back to working it out.
pub fn choose(threads: usize) {
    CHOSEN.store(threads, Ordering::Relaxed);
}

/// The user's choice: from Settings (`choose`), else the `DEVELOP_THREADS` environment
/// variable, else none.
pub fn chosen() -> Option<usize> {
    let set = CHOSEN.load(Ordering::Relaxed);
    let set = if set > 0 { Some(set) } else { std::env::var("DEVELOP_THREADS").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|&n| n > 0) };
    set.map(|n| n.min(available()))
}

/// Threads for background processor work (decoding previews, thumbnails, reading files): the
/// user's choice, else `spare()`.
pub fn background() -> usize {
    chosen().unwrap_or_else(spare)
}

/// Let the computer's other programs come before this one, for as long as it runs. (Develop's own
/// work without a window; a file server's setup starts the server this way already.)
pub fn step_back() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS};
        // SAFETY: this process's own handle.
        let _ = unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
    }
    #[cfg(unix)]
    {
        // SAFETY: lowers this process's own priority.
        unsafe { libc::nice(10) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_kept_within_the_machine_and_can_be_taken_back() {
        assert!(spare() >= 1 && spare() <= available());
        choose(available() + 100);
        assert_eq!(background(), available(), "never more threads than the machine has");
        choose(1);
        assert_eq!(background(), 1);
        choose(0);
        if std::env::var_os("DEVELOP_THREADS").is_none() {
            assert_eq!(background(), spare());
        }
    }
}
