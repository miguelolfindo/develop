//! What the server's page shows beyond the copies themselves: how many photos each folder holds
//! and a picture from it, the photos that arrived last, which computers are paused, and how much
//! of the work this machine does. All of it is kept in the data folder.
//!
//! Folders are counted in the background, one at a time, when the page is opened and the last
//! count is over a day old; nothing is read when nobody looks at the page.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Condvar, Mutex};

use develop_engine::files;

use crate::phones::now;

/// A folder is counted again when its last count is older than this (seconds).
const COUNT_AGAIN: u64 = 24 * 3600;
/// Photos tried as a folder's picture before it goes without one.
const PICTURES_TRIED: usize = 5;
/// Uploads remembered.
pub const SENT_KEPT: usize = 500;
/// Uploads from one device less than this apart (seconds) arrived together.
const SAME_BATCH: u64 = 3600;

/// How much of the copying this machine does itself.
/// While its processor isn't busy with other programs (the default).
pub const OWN_IDLE: u8 = 0;
/// Whenever there is something to make.
pub const OWN_ALWAYS: u8 = 1;
/// None of it: only the computers that help.
pub const OWN_NEVER: u8 = 2;

pub fn own_from(name: &str) -> Option<u8> {
    match name {
        "idle" => Some(OWN_IDLE),
        "always" => Some(OWN_ALWAYS),
        "never" => Some(OWN_NEVER),
        _ => None,
    }
}

pub fn own_name(own: u8) -> &'static str {
    match own {
        OWN_ALWAYS => "always",
        OWN_NEVER => "never",
        _ => "idle",
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Folder {
    pub photos: u32,
    /// A photo in it whose picture stands for the folder.
    pub picture: Option<String>,
    counted: u64,
}

/// A photo that arrived.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Sent {
    pub path: String,
    pub by: String,
    pub at: u64,
}

/// The photos that arrived last, together.
#[derive(Debug, PartialEq)]
pub struct Batch {
    pub by: String,
    pub at: u64,
    pub count: usize,
    /// The newest first.
    pub paths: Vec<String>,
}

pub struct Overview {
    data: PathBuf,
    folders: Mutex<BTreeMap<String, Folder>>,
    /// Folders to count, and whether the folders inside them count too.
    wanted: Mutex<VecDeque<(String, bool)>>,
    signal: Condvar,
    counting: AtomicBool,
    sent: Mutex<Vec<Sent>>,
    /// Computers asked on the page not to make copies.
    paused: Mutex<BTreeSet<String>>,
    pub own: AtomicU8,
    /// Other programs are keeping the processor busy, so this machine leaves copies for now.
    pub busy: AtomicBool,
    /// Threads this machine's own work uses.
    pub threads: usize,
}

fn load<T: serde::de::DeserializeOwned + Default>(file: &Path) -> T {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save<T: serde::Serialize>(file: &Path, value: &T) {
    let part = file.with_extension("part");
    if std::fs::write(&part, serde_json::to_vec(value).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(&part, file);
    }
}

impl Overview {
    pub fn new(data: &Path, own: u8, threads: usize) -> Overview {
        Overview {
            folders: Mutex::new(load(&data.join("folder-counts.json"))),
            sent: Mutex::new(load(&data.join("recent-uploads.json"))),
            paused: Mutex::new(load(&data.join("paused-computers.json"))),
            data: data.to_path_buf(),
            wanted: Mutex::default(),
            signal: Condvar::new(),
            counting: AtomicBool::new(false),
            own: AtomicU8::new(own),
            busy: AtomicBool::new(false),
            threads,
        }
    }

    /// Count these folders if their last count is old (with true, everything inside too).
    pub fn want(&self, folders: Vec<(String, bool)>) {
        let known = self.folders.lock().unwrap();
        let old = |f: &str| known.get(f).map_or(true, |k| now().saturating_sub(k.counted) > COUNT_AGAIN);
        let mut wanted = self.wanted.lock().unwrap();
        for f in folders {
            if old(&f.0) && !wanted.contains(&f) {
                wanted.push_back(f);
            }
        }
        self.signal.notify_all();
    }

    /// Count for as long as the server runs. `real`: where a folder is; `shown`: whether phones
    /// may see it; `works`: whether a photo has a picture to show; `wait`: not now.
    pub fn work(&self, real: &dyn Fn(&str) -> PathBuf, shown: &dyn Fn(&str) -> bool, works: &dyn Fn(&str) -> bool, wait: &dyn Fn() -> bool) {
        loop {
            let (rel, deep) = {
                let mut w = self.wanted.lock().unwrap();
                loop {
                    if let Some(f) = w.pop_front() {
                        self.counting.store(true, Ordering::Relaxed);
                        break f;
                    }
                    self.counting.store(false, Ordering::Relaxed);
                    w = self.signal.wait(w).unwrap();
                }
            };
            while wait() {
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            if !shown(&rel) {
                continue;
            }
            let (photos, candidates) = count(&real(&rel), &rel, deep, shown);
            let picture = candidates.into_iter().find(|p| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| works(p))).unwrap_or(false));
            let mut folders = self.folders.lock().unwrap();
            folders.insert(rel, Folder { photos, picture, counted: now() });
            save(&self.data.join("folder-counts.json"), &*folders);
        }
    }

    /// Forget the folders phones no longer see.
    pub fn keep_folders(&self, shown: &dyn Fn(&str) -> bool) {
        let mut folders = self.folders.lock().unwrap();
        folders.retain(|f, _| shown(f));
        save(&self.data.join("folder-counts.json"), &*folders);
    }

    /// The folders counted so far, and whether more are being counted.
    pub fn folders(&self, shown: &dyn Fn(&str) -> bool) -> (BTreeMap<String, Folder>, bool) {
        let folders = self.folders.lock().unwrap().iter().filter(|(f, _)| shown(f)).map(|(f, v)| (f.clone(), v.clone())).collect();
        (folders, self.counting.load(Ordering::Relaxed) || !self.wanted.lock().unwrap().is_empty())
    }

    /// Whether the page shows this photo: the only ones it can ask a picture of.
    pub fn on_page(&self, path: &str) -> bool {
        self.sent.lock().unwrap().iter().any(|s| s.path == path) || self.folders.lock().unwrap().values().any(|f| f.picture.as_deref() == Some(path))
    }

    pub fn arrived(&self, path: &str, by: &str) {
        let mut sent = self.sent.lock().unwrap();
        sent.push(Sent { path: path.to_owned(), by: by.to_owned(), at: now() });
        let extra = sent.len().saturating_sub(SENT_KEPT);
        sent.drain(..extra);
        save(&self.data.join("recent-uploads.json"), &*sent);
    }

    pub fn last_batch(&self, pictures: usize) -> Option<Batch> {
        batch(&self.sent.lock().unwrap(), pictures)
    }

    /// When each device last sent a photo.
    pub fn last_sent(&self) -> BTreeMap<String, u64> {
        self.sent.lock().unwrap().iter().map(|s| (s.by.clone(), s.at)).collect()
    }

    pub fn pause_computer(&self, name: &str, pause: bool) {
        let mut paused = self.paused.lock().unwrap();
        if pause {
            paused.insert(name.to_owned());
        } else {
            paused.remove(name);
        }
        save(&self.data.join("paused-computers.json"), &*paused);
    }

    pub fn is_paused(&self, name: &str) -> bool {
        self.paused.lock().unwrap().contains(name)
    }
}

fn batch(sent: &[Sent], pictures: usize) -> Option<Batch> {
    let last = sent.last()?;
    let mut before = last.at;
    let mut paths = Vec::new();
    for s in sent.iter().rev().filter(|s| s.by == last.by) {
        if before.saturating_sub(s.at) > SAME_BATCH {
            break;
        }
        before = s.at;
        paths.push(s.path.clone());
    }
    let count = paths.len();
    paths.truncate(pictures);
    Some(Batch { by: last.by.clone(), at: last.at, count, paths })
}

/// The photos in a folder (`deep`: and in every folder inside it that phones may see), and a few
/// to try as its picture, from the last folders by name: often the newest.
fn count(dir: &Path, rel: &str, deep: bool, shown: &dyn Fn(&str) -> bool) -> (u32, Vec<String>) {
    let mut photos = 0;
    let mut candidates = Vec::new();
    let mut left = vec![(dir.to_path_buf(), rel.to_owned())];
    while let Some((dir, rel)) = left.pop() {
        let (mut dirs, mut names) = (Vec::new(), Vec::new());
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // Links are not followed, so a link back up can't go round for ever.
            let Ok(kind) = e.file_type() else { continue };
            if name.starts_with(['.', '@', '#']) {
                continue;
            }
            if kind.is_dir() {
                dirs.push(name);
            } else if files::is_supported(&e.path()) {
                names.push(name);
            }
        }
        photos += names.len() as u32;
        if candidates.len() < PICTURES_TRIED {
            names.sort_by(|a, b| files::natural_cmp(a, b));
            candidates.extend(names.iter().take(PICTURES_TRIED - candidates.len()).map(|n| format!("{rel}/{n}")));
        }
        if deep {
            dirs.sort_by(|a, b| files::natural_cmp(a, b));
            left.extend(dirs.into_iter().map(|d| (dir.join(&d), format!("{rel}/{d}"))).filter(|(_, r)| shown(r)));
        }
    }
    (photos, candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(path: &str, by: &str, at: u64) -> Sent {
        Sent { path: path.into(), by: by.into(), at }
    }

    #[test]
    fn photos_sent_together_are_one_batch() {
        assert_eq!(batch(&[], 8), None);
        let list = [sent("a", "Phone", 100), sent("b", "Phone", 10_000), sent("x", "Laptop", 10_050), sent("c", "Phone", 10_100), sent("d", "Phone", 13_000)];
        assert_eq!(batch(&list, 2), Some(Batch { by: "Phone".into(), at: 13_000, count: 3, paths: vec!["d".into(), "c".into()] }));
    }

    #[test]
    fn folders_are_counted_without_the_hidden_ones() {
        let dir = std::env::temp_dir().join(format!("develop-count-{}", std::process::id()));
        for f in ["a.jpg", "notes.txt", "Trip 9/b.ARW", "Trip 10/c.jpg", "Trip 10/d.jpg", "Private/e.jpg", "@eaDir/f.jpg"] {
            let f = dir.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b"x").unwrap();
        }
        let shown = |r: &str| r != "p/Private";
        assert_eq!(count(&dir, "p", false, &shown), (1, vec!["p/a.jpg".into()]));
        assert_eq!(count(&dir, "p", true, &shown), (4, vec!["p/a.jpg".into(), "p/Trip 10/c.jpg".into(), "p/Trip 10/d.jpg".into(), "p/Trip 9/b.ARW".into()]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_paused_computer_and_uploads_are_remembered() {
        let dir = std::env::temp_dir().join(format!("develop-overview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let o = Overview::new(&dir, OWN_IDLE, 1);
        o.pause_computer("Laptop", true);
        o.arrived("uploads/a.jpg", "Phone");
        let o = Overview::new(&dir, OWN_IDLE, 1);
        assert!(o.is_paused("Laptop") && !o.is_paused("Phone"));
        assert!(o.on_page("uploads/a.jpg") && !o.on_page("uploads/b.jpg"));
        o.pause_computer("Laptop", false);
        assert!(!Overview::new(&dir, OWN_IDLE, 1).is_paused("Laptop"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
