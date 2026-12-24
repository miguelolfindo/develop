//! The time, as Develop server has it. When the same photo's stars were changed in two places the
//! newest change counts, so the times must come from one clock, not from each device's own, which
//! can be wrong. A device that has talked to the server goes by the server's; one that never did
//! goes by its own.

use std::sync::atomic::{AtomicI64, Ordering};

/// How much to add to this device's clock to get the server's, in seconds.
static OFF_BY: AtomicI64 = AtomicI64::new(0);

/// Less than this is the time the answer took to arrive, not a wrong clock.
const CLOSE: i64 = 3;

fn difference(server: u64, here: u64) -> i64 {
    let d = server as i64 - here as i64;
    if server == 0 || d.abs() < CLOSE { 0 } else { d }
}

/// The time now, in seconds since 1970, put right by the server's clock where that is known.
pub fn now() -> u64 {
    crate::dvlp::now_seconds().saturating_add_signed(OFF_BY.load(Ordering::Relaxed))
}

/// The server just said what time it is. Returns the difference, to be kept for next time
/// (`set_difference`).
pub fn server_says(now: u64) -> i64 {
    let d = difference(now, crate::dvlp::now_seconds());
    set_difference(d);
    d
}

pub fn set_difference(seconds: i64) {
    OFF_BY.store(seconds, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_clock_is_put_right_and_a_slow_answer_is_not_one() {
        assert_eq!(difference(1_000_000, 1_000_002), 0);
        assert_eq!(difference(1_000_000, 1_086_400), -86_400);
        assert_eq!(difference(1_003_600, 1_000_000), 3_600);
        assert_eq!(difference(0, 1_000_000), 0, "a server that doesn't say");
    }
}
