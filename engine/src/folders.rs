//! Looking through folders for photos: the desktop's library and Develop server find the same
//! photos, and notice new ones the same way.
//!
//! A folder's own date changes when something in it is added, taken away or renamed (an edit file
//! is written under another name first, so that counts too). Asking only for those dates is quick,
//! over a network as well, so it can be done for every search.

use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// A photo as its folder lists it. Times are in thousandths of a second since 1970.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub size: u64,
    pub changed: u64,
    /// When its edit file was changed; 0 without one.
    pub beside: u64,
}

/// What is in a folder: the photos and the folders.
#[derive(Default)]
pub struct Folder {
    pub photos: Vec<Listed>,
    pub inside: Vec<String>,
}

/// Each folder listed, with its date then (0: look again next time).
pub type Dates<F> = HashMap<F, u64>;

/// A folder changed this shortly before it was listed may change again within the same tick of
/// the disk's clock (two seconds on some memory cards).
const TOO_FRESH: u64 = 3000;

pub fn thousandths(time: std::io::Result<SystemTime>) -> u64 {
    time.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// Whether a subfolder called `name` is left out of a library: hidden ones, and the recycle
/// bins, snapshots and thumbnails that computers and file servers keep among the photos. Only
/// these names, not everything starting with # or @, which can be someone's own folder.
pub fn left_out(name: &str) -> bool {
    const NAMES: [&str; 11] = [
        "#recycle",
        "#snapshot",
        "@eaDir",
        "@tmp",
        "@Recycle",
        "@Recently-Snapshot",
        "$RECYCLE.BIN",
        "RECYCLER",
        "System Volume Information",
        "Network Trash Folder",
        "lost+found",
    ];
    name.starts_with('.') || NAMES.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// The photos and folders in `dir`. Links are not followed, so a link back up can't go round for
/// ever. Sizes and times come with the folder's listing (on Windows at no cost; asking for each
/// file by itself takes three trips to a network drive per photo).
pub fn list(dir: &Path) -> std::io::Result<Folder> {
    let mut out = Folder::default();
    let mut sidecars: HashMap<String, u64> = HashMap::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        match e.file_type() {
            Ok(t) if t.is_dir() => {
                if !left_out(&name) {
                    out.inside.push(name);
                }
            }
            Ok(t) if t.is_file() => {
                let photo = crate::files::is_supported(Path::new(&name));
                if photo || name.to_lowercase().ends_with(".dvlp") {
                    let (size, changed) = e.metadata().map(|m| (m.len(), thousandths(m.modified()))).unwrap_or((0, 0));
                    if photo {
                        out.photos.push(Listed { name, size, changed, beside: 0 });
                    } else {
                        sidecars.insert(name, changed.max(1));
                    }
                }
            }
            _ => {}
        }
    }
    for p in &mut out.photos {
        let beside = crate::dvlp::sidecar_path(Path::new(&p.name));
        p.beside = beside.to_str().and_then(|b| sidecars.get(b)).copied().unwrap_or(0);
    }
    Ok(out)
}

/// The date of a folder, for `Dates`.
fn date(dir: &Path) -> std::io::Result<u64> {
    std::fs::metadata(dir).map(|m| thousandths(m.modified()))
}

/// List the folders `start` and those inside them, and give each to `each`. With `only_new`, a
/// folder inside is listed only when it isn't in `dates` yet. `real`: where a folder is; `inside`:
/// the folder of this name in a folder, or none to leave it out. Returns the folders that could
/// not be read (a drive that is off, a network that sleeps).
pub fn walk<F: Clone + Eq + Hash>(start: Vec<F>, real: &dyn Fn(&F) -> PathBuf, inside: &dyn Fn(&F, &str) -> Option<F>, dates: &mut Dates<F>, only_new: bool, each: &mut dyn FnMut(&F, Vec<Listed>)) -> Vec<F> {
    let mut away = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut left = start;
    while let Some(folder) = left.pop() {
        if !seen.insert(folder.clone()) {
            continue;
        }
        let dir = real(&folder);
        // Its date first: what changes while it is listed is seen next time.
        let changed = date(&dir).unwrap_or(0);
        let Ok(found) = list(&dir) else {
            dates.remove(&folder);
            away.push(folder);
            continue;
        };
        let now = thousandths(Ok(SystemTime::now()));
        dates.insert(folder.clone(), if changed + TOO_FRESH > now { 0 } else { changed });
        left.extend(found.inside.iter().filter_map(|name| inside(&folder, name)).filter(|f| !only_new || !dates.contains_key(f)));
        each(&folder, found.photos);
    }
    away
}

/// The folders whose date is another than when they were listed. One that can't be reached
/// counts as unchanged: what is known of it stays.
pub fn changed<F: Clone + Eq + Hash + Sync + Send>(dates: &Dates<F>, real: &(dyn Fn(&F) -> PathBuf + Sync)) -> Vec<F> {
    let all: Vec<(&F, &u64)> = dates.iter().collect();
    let (next, out) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    // Several at once: over a network each answer takes a moment.
    std::thread::scope(|s| {
        for _ in 0..crate::threads::available().min(all.len()) {
            s.spawn(|| {
                while let Some((folder, was)) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if date(&real(folder)).is_ok_and(|now| now != **was) {
                        out.lock().unwrap().push((*folder).clone());
                    }
                }
            });
        }
    });
    out.into_inner().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_photos_and_folders_are_noticed() {
        let top = std::env::temp_dir().join(format!("develop-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let long_ago = SystemTime::now() - std::time::Duration::from_secs(3600);
        let put = |f: &str| {
            std::fs::create_dir_all(top.join(f).parent().unwrap()).unwrap();
            std::fs::write(top.join(f), b"x").unwrap();
        };
        for f in ["2023/a.jpg", "2023/a.jpg.dvlp", "#recycle/b.jpg", "2024/x/c.jpg", "2024/notes.txt"] {
            put(f);
        }
        let real = |f: &PathBuf| f.clone();
        let inside = |f: &PathBuf, name: &str| Some(f.join(name));
        let mut dates = Dates::new();
        let look = |start: Vec<PathBuf>, dates: &mut Dates<PathBuf>, only_new: bool| {
            let mut found = Vec::new();
            let away = walk(start, &real, &inside, dates, only_new, &mut |f, photos| found.extend(photos.into_iter().map(|p| (f.join(&p.name).strip_prefix(&top).unwrap().to_string_lossy().replace('\\', "/"), p.beside > 0))));
            found.sort();
            (found, away.len())
        };
        assert_eq!(look(vec![top.clone(), top.join("gone")], &mut dates, false), (vec![("2023/a.jpg".into(), true), ("2024/x/c.jpg".into(), false)], 1));
        assert_eq!(dates.len(), 4);
        // Just made, so not relied on yet; as if they were listed long after.
        assert_eq!(changed(&dates, &real).len(), 4);
        for (f, d) in &mut dates {
            *d = date(f).unwrap();
        }
        assert!(changed(&dates, &real).is_empty());
        *dates.get_mut(&top.join("2023")).unwrap() = thousandths(Ok(long_ago));
        *dates.get_mut(&top.join("2024")).unwrap() = thousandths(Ok(long_ago));
        put("2023/new.jpg");
        put("2024/y/z/d.jpg");
        let again = changed(&dates, &real);
        assert_eq!(again.len(), 2);
        assert_eq!(look(again, &mut dates, true).0.into_iter().map(|f| f.0).collect::<Vec<_>>(), ["2023/a.jpg", "2023/new.jpg", "2024/y/z/d.jpg"], "2024/x is as it was");
        std::fs::remove_dir_all(&top).unwrap();
    }
}
