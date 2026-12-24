//! Finding photos for phones: by the people and keywords in them, by date, camera, lens and more.
//! Develop on a computer writes names and keywords into the edit file beside each photo
//! (`.dvlp`), so that is all the server reads for them: no face data, only the names someone gave.
//! The date, camera and lens come from the photo itself, read once. What was read is kept in the
//! data folder; files that haven't changed are not read again. The list itself, its counts and the
//! matching are the ones every Develop app uses (develop-core's library.rs and search.rs).
//!
//! - `GET /v1/tags`: what there is to choose from: `{people, keywords, cameras, lenses, folders,
//!   first, last, updating}`. The first five are lists of `{name, photos, cover}` (how many photos, and
//!   the newest of them to show), most photos first; folders by name, each with what is inside it; `first` and `last` are the dates of the oldest and newest photo.
//! - `GET /v1/search?...`: `{total, photos, updating}`. A photo must fit everything asked:
//!   - `q`: typed words, each the start of a word of a name or keyword, or part of the file name (a
//!     name in quotes is matched whole): the computer's own rules (develop-core's search.rs)
//!   - `person`, `keyword`: picked from `/v1/tags`; given more than once, the photo has them all
//!   - `camera`, `lens`: picked from `/v1/tags`; given more than once, any of them
//!   - `from`, `to`: days, as `2026-12-24`, both included
//!   - `stars`: at least this many; `type`: `raw` or `picture`; `edited`: `yes` or `no`
//!   - `folder`: only in this folder and those inside it
//!   - `order`: `newest` (when not given) or `oldest` first; `offset`, `limit`: a part of the list
//!
//!   The photos are as in `/v1/list`, each with its whole `path` and when it was `taken`
//!   (`2026:12:24 18:30:00`; the file's own date for a photo that doesn't say).
//! - `updating`: the library is being looked through, so there may be more to find shortly. Names
//!   and keywords come first; dates, cameras and lenses can take a while the first time.
//!
//! The library is looked through when the server starts and, when a phone searches, again if the
//! last time was a while ago.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use develop_engine::library::{Choices, Library, Photo, Stamp, Tag, Words};
use develop_engine::search::Asked;
use develop_engine::{dvlp, files};

/// A search looks through the library again when the last time ended longer ago than this.
const LOOK_AGAIN: Duration = Duration::from_secs(300);
/// Photos in one answer, unless fewer are asked for.
pub const MOST_FOUND: usize = 500;
/// While photos themselves are read, what is known is kept this often, for when the server stops.
const KEEP_EVERY: Duration = Duration::from_secs(120);

/// Photos by their whole path in the library ("photos/2026/a.ARW").
type Index = Library<String>;

pub struct Hit {
    pub path: String,
    pub taken: String,
}

pub struct Search {
    file: PathBuf,
    index: Mutex<Index>,
    /// When the library was last looked through.
    looked: Mutex<Option<Instant>>,
    wanted: Mutex<bool>,
    signal: Condvar,
    updating: AtomicBool,
}

impl Search {
    pub fn new(data: &Path) -> Search {
        let file = data.join("search-index.tsv");
        let index = std::fs::read_to_string(&file).map(|text| Index::read(&text)).unwrap_or_default();
        Search { file, index: Mutex::new(index), looked: Mutex::new(None), wanted: Mutex::new(true), signal: Condvar::new(), updating: AtomicBool::new(true) }
    }

    /// Someone is searching: look through the library again if the last time is a while ago.
    fn freshen(&self) {
        if self.looked.lock().unwrap().is_some_and(|t| t.elapsed() > LOOK_AGAIN) {
            self.look_again();
        }
    }

    /// Look through the library again now (the folders phones may see have changed, for one).
    pub fn look_again(&self) {
        self.updating.store(true, Ordering::Relaxed);
        *self.wanted.lock().unwrap() = true;
        self.signal.notify_all();
    }

    pub fn updating(&self) -> bool {
        self.updating.load(Ordering::Relaxed)
    }

    /// Look through the library, whenever asked, for as long as the server runs. `tops`: the
    /// folders to look in; `real`: where a folder is; `shown`: whether phones may see it; `wait`:
    /// leave the photos themselves for now.
    pub fn work(&self, tops: &dyn Fn() -> Vec<String>, real: &dyn Fn(&str) -> PathBuf, shown: &dyn Fn(&str) -> bool, wait: &dyn Fn() -> bool) {
        loop {
            {
                let mut wanted = self.wanted.lock().unwrap();
                while !*wanted {
                    wanted = self.signal.wait(wanted).unwrap();
                }
                *wanted = false;
            }
            // A folder that goes wrong must not end searching until the server restarts.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.look(&tops(), real, shown);
                self.read_photos(real, wait);
            }));
            *self.looked.lock().unwrap() = Some(Instant::now());
            self.updating.store(*self.wanted.lock().unwrap(), Ordering::Relaxed);
        }
    }

    fn look(&self, tops: &[String], real: &dyn Fn(&str) -> PathBuf, shown: &dyn Fn(&str) -> bool) {
        let mut seen = HashSet::new();
        let mut present: HashSet<String> = HashSet::new();
        // Folders that can't be read just now (a drive that is off): what is known of them stays.
        let mut away: Vec<String> = Vec::new();
        let mut left: Vec<String> = tops.to_vec();
        while let Some(rel) = left.pop() {
            if !shown(&rel) || !seen.insert(rel.clone()) {
                continue;
            }
            let dir = real(&rel);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                away.push(rel);
                continue;
            };
            let (mut photos, mut sidecars): (Vec<(String, (u64, u64))>, HashMap<String, u64>) = Default::default();
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                // Links are not followed, so a link back up can't go round for ever.
                let Ok(kind) = e.file_type() else { continue };
                if name.starts_with(['.', '@', '#']) {
                    continue;
                }
                if kind.is_dir() {
                    left.push(format!("{rel}/{name}"));
                } else if files::is_supported(&e.path()) {
                    if let Ok(m) = e.metadata() {
                        photos.push((name, (m.len(), time(&m))));
                    }
                } else if name.ends_with(".dvlp") {
                    if let Ok(m) = e.metadata() {
                        sidecars.insert(name, time(&m).max(1));
                    }
                }
            }
            for (name, (size, changed)) in photos {
                let beside = dvlp::sidecar_path(&dir.join(&name));
                let mut stamp: Stamp = (size, changed, beside.file_name().and_then(|n| sidecars.get(&*n.to_string_lossy())).copied().unwrap_or(0));
                let key = format!("{rel}/{name}");
                present.insert(key.clone());
                let known = self.index.lock().unwrap().photos.get(&key).cloned();
                if known.as_ref().is_some_and(|k| k.stamp == stamp) {
                    continue;
                }
                let words = match (stamp.2 > 0).then(|| std::fs::read_to_string(&beside)) {
                    None => Words::default(),
                    Some(Ok(text)) => Words::of(dvlp::parse_sidecar(&text)),
                    // Being written, or not readable just now: as it was, and read next time.
                    Some(Err(_)) => {
                        stamp.2 = 1;
                        known.clone().map(|k| Words { rating: k.rating, edited: k.edited == Some(true), keywords: k.keywords, people: k.people }).unwrap_or_default()
                    }
                };
                // The file's date until the photo is read, or for good when it doesn't say.
                let mut photo = Photo::renewed(known.as_ref(), stamp, || words, || files::date_text((changed / 1000) as i64));
                photo.raw = files::is_raw(Path::new(&name));
                self.index.lock().unwrap().photos.insert(key, photo);
            }
        }
        let shown = once_each(shown);
        self.index.lock().unwrap().photos.retain(|k, _| {
            let folder = folder_of(k);
            shown(folder) && (present.contains(k) || away.iter().any(|a| inside(folder, a)))
        });
        self.keep();
    }

    /// Date, camera and lens of the photos not read yet.
    fn read_photos(&self, real: &dyn Fn(&str) -> PathBuf, wait: &dyn Fn() -> bool) {
        let mut left: Vec<String> = self.index.lock().unwrap().photos.iter().filter(|(_, p)| !p.shot_read).map(|(k, _)| k.clone()).collect();
        // The last folders by name first: often the newest.
        left.sort_by(|a, b| folder_of(b).cmp(folder_of(a)).then_with(|| a.cmp(b)));
        let mut kept = Instant::now();
        for key in &left {
            while wait() {
                std::thread::sleep(Duration::from_secs(2));
            }
            let path = real(folder_of(key)).join(name_of(key));
            // A photo that crashes the reader is one without details, not the end of the rest.
            let info = std::panic::catch_unwind(|| files::tiff_info(&path)).unwrap_or(None);
            if info.is_none() && std::fs::File::open(&path).is_err() {
                continue; // Not there just now; another time.
            }
            if let Some(p) = self.index.lock().unwrap().photos.get_mut(key) {
                let i = info.unwrap_or_default();
                p.set_shot(i.make.as_deref().unwrap_or(""), i.model.as_deref().unwrap_or(""), i.lens_model.as_deref().unwrap_or(""));
                if let Some(d) = i.date.filter(|d| d.len() >= 19 && d.is_ascii() && d.as_bytes()[0].is_ascii_digit() && !d.starts_with("0000")) {
                    p.taken = d;
                }
            }
            if kept.elapsed() > KEEP_EVERY {
                self.keep();
                kept = Instant::now();
            }
        }
        if !left.is_empty() {
            self.keep();
        }
    }

    fn keep(&self) {
        let bytes = self.index.lock().unwrap().write();
        let part = self.file.with_extension("part");
        if std::fs::write(&part, bytes).is_ok() {
            let _ = std::fs::rename(&part, &self.file);
        }
    }

    /// What the photos phones may see offer to choose from, and their folders.
    pub fn tags(&self, shown: &dyn Fn(&str) -> bool) -> (Choices<String>, Vec<Tag<String>>) {
        self.freshen();
        let shown = once_each(shown);
        let index = self.index.lock().unwrap();
        (index.choices(&|k| shown(folder_of(k))), index.folders(&|k| shown(folder_of(k))))
    }

    /// The photos that fit everything asked; none when nothing is. `newer`: the stars of a photo,
    /// and whether it is edited, from a phone's edit that waits on the server, by its path.
    pub fn find(&self, asked: &Asked, newer: &HashMap<String, (u8, bool)>, shown: &dyn Fn(&str) -> bool) -> Vec<Hit> {
        self.freshen();
        let folder_only = asked.folder.trim_matches('/');
        let shown = once_each(shown);
        let here = |k: &String| (folder_only.is_empty() || inside(folder_of(k), folder_only)) && shown(folder_of(k));
        self.index.lock().unwrap().find(asked, newer, &here).into_iter().map(|(path, taken)| Hit { path, taken }).collect()
    }
}

fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

pub fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

/// `shown`, asked once for each folder rather than for each photo in it.
fn once_each<'a>(shown: &'a dyn Fn(&str) -> bool) -> impl Fn(&str) -> bool + 'a {
    let asked: RefCell<HashMap<String, bool>> = Default::default();
    move |folder| {
        if let Some(yes) = asked.borrow().get(folder) {
            return *yes;
        }
        let yes = shown(folder);
        asked.borrow_mut().insert(folder.to_owned(), yes);
        yes
    }
}

/// Whether folder `f` is `top` or inside it.
fn inside(f: &str, top: &str) -> bool {
    f.strip_prefix(top).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// When a file was last changed, in thousandths of a second since 1970.
fn time(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_and_keywords_are_found() {
        let dir = std::env::temp_dir().join(format!("develop-search-{}", std::process::id()));
        let (library, data) = (dir.join("library"), dir.join("data"));
        std::fs::create_dir_all(&data).unwrap();
        let put = |file: &str, text: &str| {
            let f = library.join(file);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        let tags = |people: &str, keywords: &str| format!("{}\nrating\t2\nkeywords\t{keywords}\npeople\t{people}\n", dvlp::SIDECAR_HEADER);
        for (photo, side) in [("Trip 9/a.ARW", tags("Ana Maria\tBen", "beach")), ("Trip 10/b.jpg", tags("Ana Maria", "Beach\tsunset")), ("Private/c.jpg", tags("Ana Maria\tSecret", "beach"))] {
            put(photo, "x");
            put(&format!("{photo}.dvlp"), &side);
        }
        put("Trip 10/plain.jpg", "x");
        put("@eaDir/d.jpg", "x");
        let real = |rel: &str| library.join(rel.strip_prefix("p").unwrap().trim_start_matches('/'));
        let shown = |rel: &str| rel != "p/Private";
        let s = Search::new(&data);
        let look = |s: &Search| {
            s.look(&["p".into()], &real, &shown);
            s.read_photos(&real, &|| false);
        };
        look(&s);
        let names = |found: Vec<Hit>| {
            let mut v: Vec<String> = found.into_iter().map(|h| h.path).collect();
            v.sort_by(|a, b| files::natural_cmp(a, b));
            v
        };
        let words = |q: &str| Asked { words: q.into(), ..Default::default() };
        let none = HashMap::new();
        let find = |s: &Search, q: &str| names(s.find(&words(q), &none, &shown));
        assert_eq!(find(&s, "\"ana maria\""), ["p/Trip 9/a.ARW", "p/Trip 10/b.jpg"]);
        assert_eq!(find(&s, "ana sun"), ["p/Trip 10/b.jpg"]);
        assert_eq!(find(&s, "ben beach"), ["p/Trip 9/a.ARW"]);
        assert_eq!(find(&s, "plain"), ["p/Trip 10/plain.jpg"]);
        assert!(find(&s, "").is_empty() && find(&s, "secret").is_empty());
        let (Choices { people, keywords, .. }, folders) = s.tags(&shown);
        assert_eq!(folders.iter().map(|t| (t.text.as_str(), t.photos)).collect::<Vec<_>>(), [("p", 3), ("p/Trip 9", 1), ("p/Trip 10", 2)]);
        assert_eq!(people.iter().map(|t| (t.text.as_str(), t.photos)).collect::<Vec<_>>(), [("Ana Maria", 2), ("Ben", 1)]);
        assert_eq!(keywords.iter().map(|t| (t.text.to_lowercase(), t.photos)).collect::<Vec<_>>(), [("beach".into(), 2), ("sunset".into(), 1)]);
        assert_eq!(people[1].cover.as_deref(), Some("p/Trip 9/a.ARW"));
        assert_eq!(names(s.find(&Asked { stars: 1, folder: "p/Trip 1".into(), ..Default::default() }, &none, &shown)), Vec::<String>::new());
        assert_eq!(names(s.find(&Asked { stars: 1, folder: "p/Trip 10".into(), ..Default::default() }, &none, &shown)), ["p/Trip 10/b.jpg"]);
        // Hidden after it was read: gone at once, before the next look.
        assert_eq!(names(s.find(&words("ana"), &none, &|r| r != "p/Trip 9")), ["p/Trip 10/b.jpg"]);

        // A name taken off, a photo gone, and what was kept is there after a restart.
        put("Trip 9/a.ARW.dvlp", &tags("Ben", "beach"));
        std::fs::remove_file(library.join("Trip 10/plain.jpg")).unwrap();
        look(&s);
        let s = Search::new(&data);
        assert_eq!(find(&s, "ana"), ["p/Trip 10/b.jpg"]);
        assert!(find(&s, "plain").is_empty());

        // The drive is off: what is known stays until it is back.
        s.look(&["p".into()], &|_| dir.join("gone"), &shown);
        assert_eq!(find(&s, "ben"), ["p/Trip 9/a.ARW"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
