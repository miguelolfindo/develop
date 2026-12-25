//! Finding photos for phones: by the people and keywords in them, by date, camera, lens and more.
//! Develop on a computer writes names and keywords into the edit file beside each photo
//! (`.dvlp`), so that is all the server reads for them: no face data, only the names someone gave.
//! The date, camera and lens come from the photo itself, read once. What was read is kept in the
//! data folder; files that haven't changed are not read again. The list itself, its counts and the
//! matching are the ones every Develop app uses (develop-core's library.rs and search.rs), and so
//! is its file (list_file.rs).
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
//! - `GET /v1/library?since=...`: the list itself, for the copy each phone and computer keeps: what
//!   changed since that copy's last page (its `at`), or all of it, a part at a time
//!   (list_file.rs has how it is written). `look=1`: someone is searching, so look for photos just
//!   added first. Asking without it leaves the disks alone.
//! - `POST /v1/library`, from computers: `{"look": [folders], "all": true, "read": [{path, size,
//!   changed, taken, camera, lens}]}`: folders where something changed, and what the computer has
//!   read from photos already, so the server need not read them itself. `changed` is in seconds.
//!   Only photos the server knows and hasn't read, and only when they are the same file.
//!   `words=1`: with the photos' automatic keywords (see auto_words.rs).
//! - `updating`: the library is being looked through, so there may be more to find shortly. Names
//!   and keywords come first; dates, cameras and lenses can take a while the first time.
//!
//! The library is looked through when the server starts and, when a phone searches, again if the
//! last time was a while ago. Every search first looks into the folders whose own date changed, so
//! photos that were just added are found. An edit from a phone counts from when it arrives, before
//! a computer has put it into the photo's edit file.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use develop_engine::folders::{self, Dates, Listed};
use develop_engine::library::{Choices, Library, Photo, Stamp, Tag, Words};
use develop_engine::list_file::ListFile;
use develop_engine::search::Asked;
use develop_engine::{dvlp, files};

use crate::auto_words::{AutoWords, FoundThere};

/// A search looks through the library again when the last time ended longer ago than this.
const LOOK_AGAIN: Duration = Duration::from_secs(300);
/// Photos in one answer, unless fewer are asked for.
pub const MOST_FOUND: usize = 500;
/// How long an answer waits for photos just added to be looked at; past that it says `updating`.
const WAIT_FOR_NEW: Duration = Duration::from_secs(1);
/// While photos themselves are read, what is known is kept this often, for when the server stops.
const KEEP_EVERY: Duration = Duration::from_secs(30);
/// Photos in one page of the list, for the copies devices keep: about 2 MB before it is
/// compressed, so a slow connection still gets a page through.
const PAGE: usize = 10_000;

/// Photos by their whole path in the library ("photos/2026/a.ARW").
type Index = Library<String>;

pub struct Hit {
    pub path: String,
    pub taken: String,
}

/// What the thread that looks through the library is to do.
#[derive(Default)]
struct Asks {
    /// All of it.
    all: bool,
    /// The folders that changed.
    changed: bool,
    /// These folders: a computer says something in them changed.
    told: HashSet<String>,
}

/// What a computer read from a photo.
pub struct ReadElsewhere {
    pub path: String,
    pub size: u64,
    /// In seconds.
    pub changed: u64,
    pub taken: String,
    pub camera: String,
    pub lens: String,
}

/// What the server knows that searching needs.
pub struct Around<'a> {
    /// The folders to look in.
    pub tops: &'a dyn Fn() -> Vec<String>,
    /// Where a folder is.
    pub real: &'a (dyn Fn(&str) -> PathBuf + Sync),
    /// Whether phones may see a folder.
    pub shown: &'a dyn Fn(&str) -> bool,
    /// What a phone's edit of this photo says that isn't in its edit file yet; of every photo
    /// that has one, without a path.
    pub waiting: &'a dyn Fn(Option<&str>) -> HashMap<String, Words>,
    /// Leave the photos themselves for now.
    pub wait: &'a dyn Fn() -> bool,
}

pub struct Search {
    /// (Locked before `index` where both are.)
    file: Mutex<ListFile>,
    index: Mutex<Index>,
    /// Edits from phones that aren't in the photos' edit files yet.
    newer: Mutex<HashMap<String, Words>>,
    dates: Mutex<Dates<String>>,
    /// When the whole library was last looked through.
    looked: Mutex<Option<Instant>>,
    asks: Mutex<Asks>,
    signal: Condvar,
    updating: AtomicBool,
    /// Words found by looking at the photos. (Never locked while it waits for `file` or `index`.)
    pub words: AutoWords,
}

impl Search {
    pub fn new(data: &Path) -> Search {
        let mut file = ListFile::open(&data.join("library.db"));
        if !file.kept() {
            println!("note: the list of photos can't be kept in the data folder; it is made again each time the server starts");
        }
        let mut index = file.read().unwrap_or_default();
        // The list as it was kept before 0.6.6.
        let before = data.join("search-index.tsv");
        if let Ok(text) = std::fs::read_to_string(&before) {
            if index.photos().is_empty() {
                index = Index::read(&text);
            }
            if file.write(&index.changes()).is_ok() {
                let _ = std::fs::remove_file(before);
            } else {
                index.touch_all();
            }
        }
        let asks = Asks { all: true, ..Default::default() };
        Search { file: Mutex::new(file), index: Mutex::new(index), newer: Default::default(), dates: Default::default(), looked: Mutex::new(None), asks: Mutex::new(asks), signal: Condvar::new(), updating: AtomicBool::new(true), words: AutoWords::new(data) }
    }

    /// Someone is searching: have the folders that changed looked at, and the whole library if
    /// the last time is a while ago.
    fn freshen(&self) {
        // (The first time through, everything is looked at already.)
        let Some(looked) = *self.looked.lock().unwrap() else { return };
        if looked.elapsed() > LOOK_AGAIN {
            self.look_again();
        }
        let mut asks = self.asks.lock().unwrap();
        asks.changed = true;
        self.signal.notify_all();
        drop(self.signal.wait_timeout_while(asks, WAIT_FOR_NEW, |a| a.changed).unwrap());
    }

    /// Computers say that something changed in these folders. Those outside the library are left out
    /// when they are looked at.
    pub fn told(&self, folders: impl IntoIterator<Item = String>) {
        let mut asks = self.asks.lock().unwrap();
        // (Not before the first time through, which looks at everything.)
        if self.looked.lock().unwrap().is_some() {
            asks.told.extend(folders);
            self.signal.notify_all();
        }
    }

    /// What a computer read from photos: date, camera and lens, where the server hasn't yet.
    pub fn read_elsewhere(&self, photos: Vec<ReadElsewhere>) {
        let mut index = self.index.lock().unwrap();
        for r in photos {
            let same = |p: &Photo| !p.shot_read && (p.stamp.0, p.stamp.1 / 1000) == (r.size, r.changed);
            if index.photos().get(&r.path).is_some_and(same) {
                index.change(&r.path, |p| {
                    p.shot_read = true;
                    (p.camera, p.lens) = (short(&r.camera), short(&r.lens));
                    if a_date(&r.taken) {
                        p.taken = r.taken;
                    }
                });
            }
        }
        drop(index);
        self.keep();
    }

    /// Go through the whole list for what the automatic keywords are now (they were turned on or
    /// off, say).
    pub fn apply_words(&self) {
        // (One after the other: the last one goes by the settings as they are then.)
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock();
        let photos: Vec<(String, Photo)> = self.index.lock().unwrap().photos().iter().map(|(k, p)| (k.clone(), Photo { stamp: p.stamp, ..Default::default() })).collect();
        for part in photos.chunks(1000) {
            let words: Vec<_> = part.iter().map(|(k, p)| (k, p.stamp, self.words.of(k, p))).collect();
            let mut index = self.index.lock().unwrap();
            for (k, stamp, words) in words {
                if index.photos().get(k).is_some_and(|p| p.stamp == stamp && p.automatic != words) {
                    index.change(k, |p| p.automatic = words);
                }
            }
        }
        self.keep();
    }

    /// Words found in photos that are still as they were then.
    pub fn found_words(&self, list: &str, found: Vec<FoundThere>, by_computer: bool) -> bool {
        let there: Vec<(FoundThere, Photo)> = {
            let index = self.index.lock().unwrap();
            found.into_iter().filter_map(|f| index.photos().get(&f.path).filter(|p| (p.stamp.0, p.stamp.1 / 1000) == (f.size, f.changed)).cloned().map(|p| (f, p))).collect()
        };
        if !self.words.put(list, there.iter().map(|(f, p)| (f.path.as_str(), p, f.words.clone())).collect(), by_computer) {
            return false;
        }
        self.renew_words(there.into_iter().map(|(f, _)| f.path));
        true
    }

    fn renew_words(&self, paths: impl Iterator<Item = String>) {
        for path in paths {
            let Some(p) = self.photo(&path) else { continue };
            let words = self.words.of(&path, &p);
            self.index.lock().unwrap().change(&path, |now| if now.stamp == p.stamp { now.automatic = words });
        }
        self.keep();
    }

    /// Someone took these automatic keywords off photos.
    pub fn refuse_words(&self, refused: HashMap<String, Vec<String>>) {
        for (path, words) in &refused {
            if let Some(p) = self.photo(path) {
                self.words.refuse(path, &p, words);
            }
        }
        self.renew_words(refused.into_keys());
    }

    pub fn photo(&self, path: &str) -> Option<Photo> {
        self.index.lock().unwrap().photos().get(path).cloned()
    }

    /// Do something with all photos.
    pub fn with_photos<T>(&self, act: impl FnOnce(&HashMap<String, Photo>) -> T) -> T {
        act(self.index.lock().unwrap().photos())
    }

    /// Look through the library again now (the folders phones may see have changed, for one).
    pub fn look_again(&self) {
        self.updating.store(true, Ordering::Relaxed);
        self.asks.lock().unwrap().all = true;
        self.signal.notify_all();
    }

    /// The whole library is about to be looked through, or is.
    pub fn updating_all(&self) -> bool {
        self.looked.lock().unwrap().is_none()
    }

    pub fn updating(&self) -> bool {
        self.updating.load(Ordering::Relaxed) || self.asks.lock().unwrap().changed
    }

    /// A phone's edit of a photo arrived: what the photo says with it.
    pub fn phone_edit(&self, path: String, words: Option<Words>) {
        let before = match words.clone() {
            Some(w) => self.newer.lock().unwrap().insert(path.clone(), w),
            None => self.newer.lock().unwrap().remove(&path),
        };
        // Copies of the list are told.
        if before != words {
            let _ = self.file.lock().unwrap().renumber(&[path]);
        }
    }

    /// Look through the library, whenever asked, for as long as the server runs.
    pub fn work(&self, around: &Around) {
        if self.words.on() {
            self.apply_words();
        }
        loop {
            let all = {
                let mut asks = self.asks.lock().unwrap();
                while !asks.all && !asks.changed && asks.told.is_empty() {
                    asks = self.signal.wait(asks).unwrap();
                }
                std::mem::take(&mut asks.all)
            };
            // A folder that goes wrong must not end searching until the server restarts.
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.look(around, all);
                self.read_photos(around);
            }));
            if done.is_err() {
                self.looked_at(all, true);
            }
            if !self.asks.lock().unwrap().all {
                self.updating.store(false, Ordering::Relaxed);
            }
        }
    }

    fn looked_at(&self, all: bool, changed: bool) {
        if all {
            *self.looked.lock().unwrap() = Some(Instant::now());
        }
        if all || changed {
            self.asks.lock().unwrap().changed = false;
        }
        self.signal.notify_all();
    }

    /// Look at the folders and edit files: `all`, or only the folders that changed.
    fn look(&self, around: &Around, all: bool) {
        let hidden = |name: &str| name.starts_with(['.', '@', '#']);
        let real = |f: &String| (around.real)(f);
        let inside_of = |f: &String, name: &str| Some(format!("{f}/{name}")).filter(|f| !hidden(name) && (around.shown)(f));
        let mut dates = if all { Dates::new() } else { self.dates.lock().unwrap().clone() };
        // (What is asked for while this goes on is for the next time.)
        let (told, changed) = {
            let mut asks = self.asks.lock().unwrap();
            (std::mem::take(&mut asks.told), asks.changed)
        };
        let start = if all {
            let waiting = (around.waiting)(None);
            let before = std::mem::replace(&mut *self.newer.lock().unwrap(), waiting.clone());
            let other: Vec<String> = before.keys().chain(waiting.keys()).filter(|k| before.get(*k) != waiting.get(*k)).cloned().collect();
            let _ = self.file.lock().unwrap().renumber(&other);
            (around.tops)().into_iter().filter(|f| (around.shown)(f)).collect()
        } else {
            let tops = (around.tops)();
            // Only folders of the library: known ones, or new ones inside those.
            let ours = |f: &String| (dates.contains_key(f) || (tops.iter().any(|t| inside(f, t)) && !f.split('/').any(|name| name.is_empty() || hidden(name)))) && (around.shown)(f);
            let mut start: Vec<String> = told.into_iter().filter(ours).collect();
            if changed {
                start.extend(folders::changed(&dates, &real));
            }
            start
        };
        let (mut listed, mut present): (HashSet<String>, HashSet<String>) = Default::default();
        // Folders that can't be read just now (a drive that is off): what is known of them stays.
        let away = folders::walk(start, &real, &inside_of, &mut dates, !all, &mut |folder, photos| {
            listed.insert(folder.clone());
            for photo in photos.into_iter().filter(|p| !hidden(&p.name)) {
                let path = format!("{folder}/{}", photo.name);
                self.look_at(around, &path, &photo);
                present.insert(path);
            }
        });
        *self.dates.lock().unwrap() = dates;
        if all || !listed.is_empty() {
            let shown = once_each(around.shown);
            self.index.lock().unwrap().retain(|k| {
                let folder = folder_of(k);
                if all {
                    shown(folder) && (present.contains(k) || away.iter().any(|a| inside(folder, a)))
                } else {
                    !listed.contains(folder) || present.contains(k)
                }
            });
            self.keep();
        }
        if all {
            self.with_photos(|p| self.words.tidy(p.iter()));
        }
        self.looked_at(all, changed);
    }

    /// Read a photo's edit file again if something about the photo changed.
    fn look_at(&self, around: &Around, path: &str, photo: &Listed) {
        let mut stamp: Stamp = (photo.size, photo.changed, photo.beside);
        let known = self.index.lock().unwrap().photos().get(path).cloned();
        if known.as_ref().is_some_and(|k| k.stamp == stamp) {
            return;
        }
        let beside = dvlp::sidecar_path(&(around.real)(folder_of(path)).join(&photo.name));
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
        let mut now = Photo::renewed(known.as_ref(), stamp, || words, || files::date_text((photo.changed / 1000) as i64));
        now.raw = files::is_raw(Path::new(&photo.name));
        // A keyword someone took off doesn't come back as an automatic one.
        if let Some(k) = known.as_ref().filter(|k| !k.automatic.is_empty()) {
            let off: Vec<String> = k.automatic.iter().map(|a| a.word.clone()).filter(|w| has(&k.keywords, w) && !has(&now.keywords, w)).collect();
            if !off.is_empty() {
                self.words.refuse(path, &now, &off);
            }
        }
        now.automatic = self.words.of(path, &now);
        self.index.lock().unwrap().put(path.to_owned(), now);
        // Perhaps a computer has taken a phone's edit in.
        if self.newer.lock().unwrap().contains_key(path) {
            self.phone_edit(path.to_owned(), (around.waiting)(Some(path)).remove(path));
        }
    }

    /// Date, camera and lens of the photos not read yet. Stops when the whole library is to be
    /// looked through again: the rest is read after that.
    fn read_photos(&self, around: &Around) {
        let mut left: Vec<String> = self.index.lock().unwrap().photos().iter().filter(|(_, p)| !p.shot_read).map(|(k, _)| k.clone()).collect();
        // The last folders by name first: often the newest.
        left.sort_by(|a, b| folder_of(b).cmp(folder_of(a)).then_with(|| a.cmp(b)));
        let mut kept = Instant::now();
        for key in &left {
            loop {
                // This can take hours the first time; searches go on meanwhile.
                let (all, changed) = { let a = self.asks.lock().unwrap(); (a.all, a.changed || !a.told.is_empty()) };
                if all {
                    return self.keep();
                }
                if changed {
                    self.look(around, false);
                }
                if !(around.wait)() {
                    break;
                }
                drop(self.signal.wait_timeout(self.asks.lock().unwrap(), Duration::from_secs(2)).unwrap());
            }
            // (Read on a computer meanwhile, or gone.)
            if self.index.lock().unwrap().photos().get(key).is_none_or(|p| p.shot_read) {
                continue;
            }
            let path = (around.real)(folder_of(key)).join(name_of(key));
            // A photo that crashes the reader is one without details, not the end of the rest.
            let info = std::panic::catch_unwind(|| files::shot_info(&path)).unwrap_or(None);
            if info.is_none() && std::fs::File::open(&path).is_err() {
                continue; // Not there just now; another time.
            }
            self.index.lock().unwrap().change(key, |p| {
                let i = info.unwrap_or_default();
                p.set_shot(i.make.as_deref().unwrap_or(""), i.model.as_deref().unwrap_or(""), i.lens_model.as_deref().unwrap_or(""));
                if let Some(d) = i.date.filter(|d| a_date(d)) {
                    p.taken = d;
                }
            });
            if kept.elapsed() > KEEP_EVERY {
                self.keep();
                kept = Instant::now();
            }
        }
        if !left.is_empty() {
            self.keep();
        }
    }

    /// Write what changed to the list's file, which gives it its numbers for the copies.
    fn keep(&self) {
        let mut file = self.file.lock().unwrap();
        let changes = self.index.lock().unwrap().changes();
        if !changes.is_empty() && file.write(&changes).is_err() {
            // (The disk is full, say: all of it another time.)
            self.index.lock().unwrap().touch_all();
        }
    }

    /// A page of the list, for the copy a phone or computer keeps (see `ListFile::page`). `look`:
    /// someone is searching there; `words`: it knows automatic keywords.
    pub fn page(&self, since: &str, view: &str, look: bool, words: bool, shown: &dyn Fn(&str) -> bool) -> Result<String, String> {
        if look {
            self.freshen();
        }
        let updating = self.updating();
        let shown = once_each(shown);
        let mut file = self.file.lock().unwrap();
        let newer = self.newer.lock().unwrap().clone();
        file.page(since, view, PAGE, &|p| shown(folder_of(p)), &|p| newer.get(p).cloned(), words, updating).map_err(|e| e.to_string())
    }

    /// What the photos phones may see offer to choose from, and their folders.
    pub fn tags(&self, shown: &dyn Fn(&str) -> bool) -> (Choices<String>, Vec<Tag<String>>) {
        self.freshen();
        let shown = once_each(shown);
        let index = self.index.lock().unwrap();
        (index.choices(&self.newer.lock().unwrap(), &|k| shown(folder_of(k))), index.folders(&|k| shown(folder_of(k))))
    }

    /// The photos that fit everything asked; none when nothing is.
    pub fn find(&self, asked: &Asked, shown: &dyn Fn(&str) -> bool) -> Vec<Hit> {
        self.freshen();
        let folder_only = asked.folder.trim_matches('/');
        let shown = once_each(shown);
        let here = |k: &String| (folder_only.is_empty() || inside(folder_of(k), folder_only)) && shown(folder_of(k));
        self.index.lock().unwrap().find(asked, &self.newer.lock().unwrap(), &here).into_iter().map(|(path, taken)| Hit { path, taken }).collect()
    }
}

fn has(keywords: &[String], word: &str) -> bool {
    keywords.iter().any(|k| k.to_lowercase() == word.to_lowercase())
}

/// A camera's or lens's name as another computer read it: one line, and not endless.
fn short(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(120).collect()
}

/// Whether `d` is when a photo was taken ("2026:12:24 18:30:00"), not one of the things cameras
/// write when they don't know.
fn a_date(d: &str) -> bool {
    d.len() >= 19 && d.len() < 40 && d.bytes().all(|b| b.is_ascii_graphic() || b == b' ') && d.as_bytes()[0].is_ascii_digit() && !d.starts_with("0000")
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
            // As Develop writes: another file first, put in its place.
            let part = f.with_extension("tmp");
            std::fs::write(&part, text).unwrap();
            std::fs::rename(part, f).unwrap();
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
        let phone: RefCell<HashMap<String, Words>> = Default::default();
        let waiting = |path: Option<&str>| phone.borrow().iter().filter(|(k, _)| path.is_none_or(|p| p == *k)).map(|(k, w)| (k.clone(), w.clone())).collect();
        let around = Around { tops: &|| vec!["p".into()], real: &real, shown: &shown, waiting: &waiting, wait: &|| false };
        let look = |s: &Search, all: bool| {
            *s.asks.lock().unwrap() = Asks { changed: !all, ..Default::default() };
            s.look(&around, all);
            s.read_photos(&around);
            // Nobody looks at what is asked for here, so nothing to wait for.
            *s.looked.lock().unwrap() = None;
        };
        look(&s, true);
        let names = |found: Vec<Hit>| {
            let mut v: Vec<String> = found.into_iter().map(|h| h.path).collect();
            v.sort_by(|a, b| files::natural_cmp(a, b));
            v
        };
        let words = |q: &str| Asked { words: q.into(), ..Default::default() };
        let find = |s: &Search, q: &str| names(s.find(&words(q), &shown));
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
        assert_eq!(names(s.find(&Asked { stars: 1, folder: "p/Trip 1".into(), ..Default::default() }, &shown)), Vec::<String>::new());
        assert_eq!(names(s.find(&Asked { stars: 1, folder: "p/Trip 10".into(), ..Default::default() }, &shown)), ["p/Trip 10/b.jpg"]);
        // Hidden after it was read: gone at once, before the next look.
        assert_eq!(names(s.find(&words("ana"), &|r| r != "p/Trip 9")), ["p/Trip 10/b.jpg"]);

        // A name taken off, a photo gone, and what was kept is there after a restart.
        put("Trip 9/a.ARW.dvlp", &tags("Ben", "beach"));
        std::fs::remove_file(library.join("Trip 10/plain.jpg")).unwrap();
        look(&s, true);
        drop(s);
        let s = Search::new(&data);
        assert_eq!(find(&s, "ana"), ["p/Trip 10/b.jpg"]);
        assert!(find(&s, "plain").is_empty());

        // Photos just added are found by a look at the folders that changed.
        look(&s, true);
        put("Trip 10/new.jpg", "x");
        put("Trip 11/deep/newer.jpg", "x");
        look(&s, false);
        assert_eq!(find(&s, "new"), ["p/Trip 10/new.jpg", "p/Trip 11/deep/newer.jpg"]);

        // A phone's keyword counts at once, and until the computer has written it.
        let words = Words { keywords: vec!["Café".into()], people: vec!["Ben".into()], ..Default::default() };
        phone.borrow_mut().insert("p/Trip 9/a.ARW".into(), words.clone());
        s.phone_edit("p/Trip 9/a.ARW".into(), Some(words));
        assert_eq!(find(&s, "cafe ben"), ["p/Trip 9/a.ARW"]);
        assert!(s.tags(&shown).0.keywords.iter().any(|t| t.text == "Café"));
        phone.borrow_mut().clear();
        // (The disk's clock must have moved on since the edit file was last written.)
        std::thread::sleep(Duration::from_millis(50));
        put("Trip 9/a.ARW.dvlp", &tags("Ben", "Café\tharbour"));
        look(&s, false);
        assert_eq!(find(&s, "cafe harbour"), ["p/Trip 9/a.ARW"]);
        assert!(s.newer.lock().unwrap().is_empty());

        // The copies devices keep are told what changed, phones' edits included, and only of
        // photos they may see. A page is for one view of the library.
        look(&s, true);
        let copy = develop_engine::phone_search::ServerCopy::new(String::new());
        let words = |q: &str| Asked { words: q.into(), ..Default::default() };
        let ask = |shown: &dyn Fn(&str) -> bool, view: &str| copy.take(s.page(copy.request(false).split_once("since=").unwrap().1, view, false, true, shown).unwrap()).unwrap();
        let found = |q: &str| copy.find(&words(q)).into_iter().map(|f| (f.place, f.rating)).collect::<Vec<_>>();
        assert!(ask(&shown, "a").changed && !ask(&shown, "a").changed);
        assert_eq!(found("ben"), [("p/Trip 9/a.ARW".to_owned(), 2)]);
        assert!(found("secret").is_empty());
        s.phone_edit("p/Trip 9/a.ARW".into(), Some(Words { rating: 5, people: vec!["Ben".into()], ..Default::default() }));
        assert!(ask(&shown, "a").changed);
        assert_eq!(found("ben"), [("p/Trip 9/a.ARW".to_owned(), 5)]);
        s.phone_edit("p/Trip 9/a.ARW".into(), None);
        assert!(ask(&|r| r != "p/Trip 9" && shown(r), "b").changed);
        assert!(found("ben").is_empty() && copy.photos() == 3);
        // A computer says where something changed, and what it read; not outside the library.
        *s.looked.lock().unwrap() = Some(Instant::now());
        std::thread::sleep(Duration::from_millis(50));
        put("Trip 10/told.jpg", "x");
        s.told(["p/Trip 10".to_owned(), "p/../data".into(), "elsewhere".into(), "p/Private".into(), "p/@eaDir".into()]);
        s.look(&around, false);
        assert_eq!(names(s.find(&words("told"), &shown)), ["p/Trip 10/told.jpg"]);
        assert!(find(&s, "secret").is_empty() && s.dates.lock().unwrap().keys().all(|f| f == "p" || f.starts_with("p/Trip")));
        s.index.lock().unwrap().change(&"p/Trip 10/told.jpg".to_owned(), |p| p.shot_read = false);
        let changed = s.index.lock().unwrap().photos()["p/Trip 10/told.jpg"].stamp.1 / 1000;
        let read = |changed: u64, camera: &str| vec![ReadElsewhere { path: "p/Trip 10/told.jpg".into(), size: 1, changed, taken: "2020:01:02 03:04:05".into(), camera: camera.into(), lens: "50mm\n".into() }];
        s.read_elsewhere(read(changed - 5, "Another file"));
        s.read_elsewhere(read(changed, "Acme One"));
        s.read_elsewhere(read(changed, "Too late"));
        let p = s.index.lock().unwrap().photos()["p/Trip 10/told.jpg"].clone();
        assert_eq!((p.taken.as_str(), p.camera.as_str(), p.lens.as_str()), ("2020:01:02 03:04:05", "Acme One", "50mm"));
        *s.looked.lock().unwrap() = None;

        // The drive is off: what is known stays until it is back.
        let off = |_: &str| dir.join("gone");
        s.look(&Around { real: &off, ..around }, true);
        assert_eq!(find(&s, "ben"), ["p/Trip 9/a.ARW"]);
        // (Windows removes no file that is open.)
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn automatic_words() {
        use develop_engine::auto_words::{list_name, BUILT_IN};
        let dir = std::env::temp_dir().join(format!("develop-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (library, data) = (dir.join("library"), dir.join("data"));
        std::fs::create_dir_all(library.join("a")).unwrap();
        std::fs::create_dir_all(library.join("b")).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        for n in 0..3 {
            std::fs::write(library.join(format!("a/{n}.jpg")), vec![b'x'; n + 1]).unwrap();
        }
        let real = |rel: &str| library.join(rel.strip_prefix("p").unwrap().trim_start_matches('/'));
        let around = Around { tops: &|| vec!["p".into()], real: &real, shown: &|_| true, waiting: &|_| HashMap::new(), wait: &|| false };
        let word = |w: &str, sure| develop_engine::library::Automatic { word: w.into(), sure };
        let s = Search::new(&data);
        s.look(&around, true);
        let waiting = |s: &Search, after: &str| s.with_photos(|p| s.words.waiting(p.iter(), after)).0;
        let of = |s: &Search, path: &str| s.photo(path).unwrap().automatic.into_iter().map(|a| a.word).collect::<Vec<_>>();
        let found = |s: &Search, path: &str, words: &[(&str, u8)]| {
            let (path, size, changed) = waiting(s, "").into_iter().find(|w| w.0 == path).unwrap();
            FoundThere { path, size, changed, words: words.iter().map(|(w, sure)| word(w, *sure)).collect() }
        };
        let list = list_name(&BUILT_IN.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        // Not turned on: nothing is asked for or taken.
        assert_eq!((s.words.settings().on, s.words.asked()["on"].clone()), (None, serde_json::json!(false)));
        assert!(!s.found_words(&list, vec![found(&s, "p/a/0.jpg", &[("beach", 2)])], true));
        s.words.set(crate::auto_words::Settings { on: Some(true), ..Default::default() });
        s.apply_words();
        assert_eq!(s.words.asked()["list"], list);
        assert_eq!(waiting(&s, "p/a/0.jpg").len(), 2);
        // Another list, or a photo that isn't as it was then.
        assert!(!s.found_words("other", vec![found(&s, "p/a/0.jpg", &[("beach", 2)])], true));
        let mut old = found(&s, "p/a/0.jpg", &[("beach", 2)]);
        old.size += 1;
        assert!(s.found_words(&list, vec![old], true));
        assert_eq!(waiting(&s, "").len(), 3);
        assert!(s.found_words(&list, vec![found(&s, "p/a/0.jpg", &[("beach", 2), ("sea", 1), ("nonsense", 2)]), found(&s, "p/a/1.jpg", &[])], true));
        assert_eq!(waiting(&s, "").iter().map(|w| w.0.as_str()).collect::<Vec<_>>(), ["p/a/2.jpg"]);
        assert_eq!(of(&s, "p/a/0.jpg"), ["beach"], "only the surest, and only words of the list");
        s.words.set(crate::auto_words::Settings { on: Some(true), likely_too: true, ..Default::default() });
        s.apply_words();
        assert_eq!(of(&s, "p/a/0.jpg"), ["beach", "sea"]);
        // Phones and computers are told.
        assert!(s.page("", "v", false, true, &|_| true).unwrap().contains("beach"));
        // It moves to another folder: its words go along, and what was taken off stays off.
        s.refuse_words(HashMap::from([("p/a/0.jpg".to_owned(), vec!["sea".to_owned()])]));
        assert_eq!(of(&s, "p/a/0.jpg"), ["beach"]);
        std::fs::rename(library.join("a/0.jpg"), library.join("b/0.jpg")).unwrap();
        s.look(&around, true);
        assert_eq!(of(&s, "p/b/0.jpg"), ["beach"]);
        // Made a keyword, then taken off: not back as an automatic one.
        let beside = library.join("b/0.jpg.dvlp");
        std::fs::write(&beside, format!("{}\nkeywords\tBeach\n", dvlp::SIDECAR_HEADER)).unwrap();
        s.look(&around, true);
        assert_eq!(of(&s, "p/b/0.jpg"), ["beach"]);
        std::fs::write(&beside, format!("{}\nkeywords\tnight and day\n", dvlp::SIDECAR_HEADER)).unwrap();
        s.look(&around, true);
        assert!(of(&s, "p/b/0.jpg").is_empty());
        // Started again: all as it was (settings are the page's to keep).
        std::fs::write(data.join("settings.json"), r#"{"auto_words":true,"auto_words_likely":true}"#).unwrap();
        drop(s);
        let s = Search::new(&data);
        assert_eq!((waiting(&s, "").len(), s.words.on()), (1, true));
        // Someone's own words: everything is looked at again, and this machine waits for their numbers.
        s.words.set(crate::auto_words::Settings { on: Some(true), own: Some(vec!["beach".into(), "scuba diving".into()]), ..Default::default() });
        assert_eq!(waiting(&s, "").len(), 3);
        assert_eq!(s.words.asked()["unknown"], serde_json::json!(["scuba diving"]));
        assert!(s.words.words().is_none());
        s.words.take_numbers(&serde_json::json!({ "scuba diving": vec![0.5; 512], "other": vec![0.5; 512], "beach": [1.0] }));
        assert_eq!(s.words.words().unwrap().1.len(), 2);
        // Off again: gone from every list, but known when it is turned on again.
        s.words.set(crate::auto_words::Settings { on: Some(false), ..Default::default() });
        s.apply_words();
        assert!(!s.page("", "v", false, true, &|_| true).unwrap().contains("beach"));
        drop(s);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
