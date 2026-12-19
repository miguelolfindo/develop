//! Helpers shared by Quick rating (quick.rs): what a photo's measurement depends on, and
//! capture times as seconds.

use std::hash::{Hash, Hasher};
use std::path::Path;

/// What a photo's measurement depends on: the file (size and time) and its edit settings.
pub fn key(photo: &Path) -> String {
    let (size, time) = std::fs::metadata(photo)
        .map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())))
        .unwrap_or((0, 0));
    let sidecar = std::fs::read_to_string(crate::settings::sidecar_path(photo)).unwrap_or_default();
    let settings = sidecar.lines().find(|l| l.starts_with("settings\t")).unwrap_or("");
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    settings.hash(&mut hasher);
    format!("{size}-{time}-{:016x}", hasher.finish())
}

/// Seconds since year 0 of a capture time `YYYY:MM:DD HH:MM:SS` (only differences matter).
pub fn seconds(taken: &str) -> Option<i64> {
    let n: Vec<i64> = taken.split([':', ' ', '-', 'T']).filter(|s| !s.is_empty()).take(6).map(|s| s.trim().parse().ok()).collect::<Option<Vec<_>>>()?;
    if n.len() < 6 {
        return None;
    }
    // Days from a civil date (proleptic Gregorian).
    let (y, m, d) = (n[0] - if n[1] <= 2 { 1 } else { 0 }, n[1], n[2]);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe;
    Some(days * 86_400 + n[3] * 3600 + n[4] * 60 + n[5])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_times_are_comparable() {
        let a = seconds("2026:09:01 23:59:50").unwrap();
        let b = seconds("2026:09:02 00:00:10").unwrap();
        assert_eq!(b - a, 20);
        assert_eq!(seconds("2026:03:01 00:00:00").unwrap() - seconds("2026:02:28 00:00:00").unwrap(), 86_400);
        assert_eq!(seconds("not a date"), None);
    }
}
