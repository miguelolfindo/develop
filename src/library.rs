//! The library: folders the user adds, indexed in the background so photos can be found by
//! keyword, person or file name wherever they are.
//!
//! The index lives in the settings folder (`library-index.tsv`) and only mirrors what is in the
//! photos and their `.dvlp` files: deleting it loses nothing, it is simply built again. Each
//! photo's entry is kept while the photo file and its sidecar are unchanged (size and time), so
//! a re-index after start-up only reads what changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui;

/// Set while a folder is being moved: finding faces and reading content wait, so the move
/// (which reads the same photos) goes faster alone.
pub static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Paused by the user (remembered: a `faces-paused` file in the settings folder), until they
/// resume it.
static USER_PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn paused_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("faces-paused"))
}

/// Whether finding faces is paused by the user.
pub fn user_paused() -> bool {
    USER_PAUSED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Pause or resume finding faces and reading content, and remember it for the next start.
pub fn set_user_paused(paused: bool) {
    USER_PAUSED.store(paused, std::sync::atomic::Ordering::Relaxed);
    if let Some(file) = paused_file() {
        if paused {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&file, "");
        } else {
            let _ = std::fs::remove_file(&file);
        }
    }
}

/// Whether reading waits now (the user paused it, or a folder is being moved).
pub fn waiting() -> bool {
    user_paused() || PAUSED.load(std::sync::atomic::Ordering::Relaxed)
}

/// How often the library is checked for changes while Develop is open.
const RECHECK: Duration = Duration::from_secs(10 * 60);
/// While reading faces and content, save what is done this often.
const SAVE_EVERY: Duration = Duration::from_secs(20);
/// Separates keywords inside one field of the index file (they cannot contain it).
const SEP: char = '\u{1f}';

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    /// What the entry was read from: the photo's size and time, and its sidecar's time.
    stamp: (u64, u64, u64),
    /// Capture date as sortable text.
    pub taken: String,
    pub rating: u8,
    pub keywords: Vec<String>,
    pub people: Vec<String>,
}

#[derive(Default)]
struct Shared {
    entries: HashMap<PathBuf, Entry>,
    indexing: bool,
    /// Photos looked at so far in the current pass, and found in total.
    seen: usize,
    found: usize,
    /// Photos in this pass whose faces and content have not been read before, and how many of
    /// them are done (the slow part: about a fifth of a second each).
    to_read: usize,
    read: usize,
    /// When reading the new photos started, for the time left.
    read_started: Option<Instant>,
    /// Photos whose people's names in their `.dvlp` differ from what the faces say (to be
    /// written by the app, which owns the sidecars).
    names_due: Vec<(PathBuf, Vec<String>)>,
    /// Counts changes to the entries' people and keywords (for the search suggestions).
    revision: u64,
}

/// A name or keyword for the search suggestions, with how many photos have it.
#[derive(Clone, Debug)]
pub struct Tag {
    pub text: String,
    pub photos: usize,
    pub person: bool,
}

/// A suggestion for what is being typed in the search box: picking it puts `text` in quotes in
/// place of the last `replaces` words typed.
#[derive(Clone, Debug)]
pub struct Suggestion {
    pub tag: Tag,
    pub replaces: usize,
}

/// The names and keywords of the library, counted (in the background) for the revision of the
/// entries they were counted from.
#[derive(Default)]
struct Tags {
    revision: Option<u64>,
    list: Arc<Vec<Tag>>,
    job: Option<std::sync::mpsc::Receiver<(u64, Vec<Tag>)>>,
}

pub struct Library {
    folders: Vec<PathBuf>,
    shared: Arc<Mutex<Shared>>,
    /// Faces and people found in the library's photos.
    pub people: Arc<Mutex<crate::people::People>>,
    /// Each photo's CLIP numbers (content search and keyword suggestions).
    pub pictures: Arc<Mutex<crate::clip::Pictures>>,
    last_pass: Option<Instant>,
    /// Shared libraries: what other computers change, as it happens (see store::watch_changes),
    /// the shared places being watched, and when a change last came in.
    changes: (std::sync::mpsc::Sender<crate::store::Change>, std::sync::mpsc::Receiver<crate::store::Change>),
    watched: Vec<PathBuf>,
    pub changed_elsewhere: Option<Instant>,
    tags: Mutex<Tags>,
}

fn seconds(t: std::io::Result<SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// What an entry depends on: the photo file and its sidecar.
fn stamp(photo: &Path) -> (u64, u64, u64) {
    let (size, time) = std::fs::metadata(photo).map(|m| (m.len(), seconds(m.modified()))).unwrap_or((0, 0));
    let side = std::fs::metadata(crate::settings::sidecar_path(photo)).map(|m| seconds(m.modified())).unwrap_or(0);
    (size, time, side)
}

fn folders_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("library.txt"))
}

/// The library's folders, as saved.
pub fn folder_list() -> Vec<PathBuf> {
    folders_file()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .map(|t| t.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

fn index_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("library-index.tsv"))
}

/// Every photo Develop opens under `dir`, in subfolders too (hidden folders skipped).
/// The content key of each photo in the library's own index (see people::key), with where it was.
pub fn index_paths() -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    if let Some(text) = index_file().and_then(|f| std::fs::read_to_string(f).ok()) {
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() >= 2 {
                let path = PathBuf::from(f[0]);
                if let Some(name) = path.file_name() {
                    out.insert(format!("{}|{}", name.to_string_lossy(), f[1]), path.clone());
                }
            }
        }
    }
    out
}

/// A photo found in a library folder, with what its folder's listing says about it and its
/// sidecar: its content key (see people::key) and its stamp (see `stamp`).
struct Listed {
    path: PathBuf,
    key: String,
    stamp: (u64, u64, u64),
}

/// Every photo under `dir`; folders that could not be read go into `failed`.
///
/// Sizes and times come with the folder's listing (on Windows at no cost; asking each file
/// separately meant three trips to a network drive per photo, 600,000 for a library of
/// 200,000 photos, on every pass).
fn photos_under(dir: &Path, out: &mut Vec<Listed>, failed: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        failed.push(dir.to_path_buf());
        return;
    };
    let mut photos: Vec<(PathBuf, u64, u64)> = Vec::new();
    let mut sidecars: HashMap<std::ffi::OsString, u64> = HashMap::new();
    for entry in read.flatten() {
        let path = entry.path();
        let hidden = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        match entry.file_type() {
            Ok(t) if t.is_dir() && !hidden => photos_under(&path, out, failed),
            Ok(t) if t.is_file() => {
                let meta = entry.metadata().ok();
                let (size, time) = meta.map(|m| (m.len(), seconds(m.modified()))).unwrap_or((0, 0));
                if crate::filmstrip::is_supported(&path) {
                    photos.push((path, size, time));
                } else if path.extension().is_some_and(|x| x.eq_ignore_ascii_case(crate::settings::SIDECAR_EXTENSION)) {
                    if let Some(name) = path.file_name() {
                        sidecars.insert(name.to_os_string(), time);
                    }
                }
            }
            _ => {}
        }
    }
    for (path, size, time) in photos {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let side = crate::settings::sidecar_path(&path).file_name().and_then(|n| sidecars.get(n)).copied().unwrap_or(0);
        out.push(Listed { key: crate::people::key_of(&name, size, time), stamp: (size, time, side), path });
    }
}

/// One part of a search: a name or keyword picked from the suggestions (written in quotes),
/// or a word typed.
#[derive(Debug, PartialEq)]
pub enum Term {
    /// Must be one of the photo's people or keywords, whole (ignoring case).
    Exact(String),
    /// Must start a word of one of its people or keywords, or be part of its file name.
    Word(String),
}

/// The parts of a search: "quoted names" and words.
pub fn terms(query: &str) -> Vec<Term> {
    let mut out = Vec::new();
    for (i, part) in query.split('"').enumerate() {
        if i % 2 == 1 {
            let phrase = part.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
            if !phrase.is_empty() {
                out.push(Term::Exact(phrase));
            }
        } else {
            out.extend(part.split_whitespace().map(|w| Term::Word(w.to_lowercase())));
        }
    }
    out
}

/// Whether a photo with this file name and these people and keywords has every part of a
/// search. A typed word matches from the start of a word ("tal" finds Talia, "talia" does not
/// find Natalia or Italian); a picked name matches only that name.
pub fn has_all(terms: &[Term], file_name: &str, tags: &[&String]) -> bool {
    if terms.is_empty() {
        return false;
    }
    let name = file_name.to_lowercase();
    let tags: Vec<String> = tags.iter().map(|t| t.to_lowercase()).collect();
    terms.iter().all(|t| match t {
        Term::Exact(phrase) => tags.iter().any(|tag| tag.split_whitespace().collect::<Vec<_>>().join(" ") == *phrase),
        Term::Word(w) => name.contains(w.as_str()) || tags.iter().any(|tag| tag.split(|c: char| c.is_whitespace() || c == '-').any(|part| part.starts_with(w.as_str()))),
    })
}

/// Whether the entry has every part of `query` (see `has_all`).
pub fn matches(query: &str, e: &Entry) -> bool {
    let name = e.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tags: Vec<&String> = e.keywords.iter().chain(&e.people).collect();
    has_all(&terms(query), &name, &tags)
}

/// What a library search found: the photos (those matching by words first, oldest first, then
/// those whose content fits, best first), how many matched by words, the query and star filter
/// it was for, and each photo's capture date where the index knows it.
pub struct Found {
    pub query: String,
    pub min_stars: u8,
    pub photos: Vec<PathBuf>,
    pub by_words: usize,
    pub dates: HashMap<PathBuf, String>,
    /// Every word was part of a person's name: only photos with all of them were looked for.
    pub people_only: bool,
}

/// The search itself. Each lock is held only as long as needed, so the window (which takes the
/// index lock on most frames) is never held up by the content search.
fn search_in(shared: &Mutex<Shared>, pictures: &Mutex<crate::clip::Pictures>, query: &str, min_stars: u8) -> Found {
    let mut found = Found { query: query.to_owned(), min_stars, photos: Vec::new(), by_words: 0, dates: HashMap::new(), people_only: false };
    // Photos the star filter leaves out (only worked out when there is a filter).
    let mut too_few_stars: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    {
        let Ok(s) = crate::freeze::lock(shared, "the library index") else { return found };
        let mut hits: Vec<&Entry> = s.entries.values().filter(|e| e.rating >= min_stars && matches(query, e)).collect();
        hits.sort_by(|a, b| a.taken.cmp(&b.taken).then_with(|| a.path.cmp(&b.path)));
        found.photos = hits.iter().map(|e| e.path.clone()).collect();
        found.dates = hits.iter().filter(|e| !e.taken.is_empty()).map(|e| (e.path.clone(), e.taken.clone())).collect();
        // A search for people ("Talia Kaye": every word part of someone's name) shows only the
        // photos with all of them, without photos that merely look like the words.
        let terms = terms(query);
        found.people_only = !hits.is_empty()
            && terms.iter().all(|t| {
                hits.iter().any(|e| {
                    e.people.iter().any(|p| {
                        let p = p.to_lowercase();
                        match t {
                            Term::Exact(phrase) => p == *phrase,
                            Term::Word(w) => p.split_whitespace().any(|part| part.starts_with(w.as_str())),
                        }
                    })
                })
            });
        if min_stars > 0 {
            too_few_stars = s.entries.values().filter(|e| e.rating < min_stars).map(|e| e.path.clone()).collect();
        }
    }
    found.by_words = found.photos.len();
    if crate::clip::available() && !found.people_only {
        if let Ok(phrase) = crate::clip::text_embedding(&query.replace('"', " ")) {
            let ranked = pictures.lock().map(|p| p.rank_where(&phrase, |photo| !too_few_stars.contains(photo))).unwrap_or_default();
            // (A set, not a look through the list each time: a name can match 15,000 photos.)
            let mut have: std::collections::HashSet<PathBuf> = found.photos.iter().cloned().collect();
            for (p, _) in ranked {
                if have.insert(p.clone()) {
                    found.photos.push(p);
                }
            }
        }
    }
    // Content matches: only photos in the library's index (with their dates).
    if found.photos.len() > found.by_words {
        if let Ok(s) = crate::freeze::lock(shared, "the library index") {
            let by_content = found.photos.split_off(found.by_words);
            for p in by_content {
                let Some(e) = s.entries.get(&p) else { continue };
                if !e.taken.is_empty() {
                    found.dates.insert(p.clone(), e.taken.clone());
                }
                found.photos.push(p);
            }
        }
    }
    found
}

impl Library {
    pub fn load() -> Self {
        Self::load_with(&|_, _| {})
    }

    /// Nothing yet: what the window has while the library is read at start.
    pub fn empty() -> Self {
        Self { folders: Vec::new(), shared: Default::default(), people: Default::default(), pictures: Default::default(), last_pass: None, changes: std::sync::mpsc::channel(), watched: Vec::new(), changed_elsewhere: None, tags: Default::default() }
    }

    /// Read the library, saying how far along it is (0..1) and what it is reading.
    pub fn load_with(report: &dyn Fn(f32, &str)) -> Self {
        report(0.0, "the photo index");
        USER_PAUSED.store(paused_file().is_some_and(|f| f.is_file()), std::sync::atomic::Ordering::Relaxed);
        let folders: Vec<PathBuf> = folders_file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .map(|t| t.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect())
            .unwrap_or_default();
        let t = Instant::now();
        let mut entries = HashMap::new();
        if let Some(text) = index_file().and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                let f: Vec<&str> = line.split('\t').collect();
                if f.len() != 9 {
                    continue;
                }
                let num = |s: &str| s.parse::<u64>().unwrap_or(0);
                let words = |s: &str| s.split(SEP).filter(|w| !w.is_empty()).map(str::to_owned).collect::<Vec<_>>();
                let path = PathBuf::from(f[0]);
                entries.insert(path.clone(), Entry { path, stamp: (num(f[1]), num(f[2]), num(f[3])), taken: f[4].to_owned(), rating: f[5].parse().unwrap_or(0), keywords: words(f[6]), people: words(f[7]) });
                let _ = f[8];
            }
        }
        crate::timing("start: library index read", t);
        // (How long each part takes in a big library sets how far along each one is.)
        report(0.05, "people");
        let t = Instant::now();
        let people = crate::people::People::load();
        crate::timing("start: people read", t);
        report(0.5, "keywords and search");
        let t = Instant::now();
        let pictures = crate::clip::Pictures::load();
        report(1.0, "done");
        crate::timing("start: content (search) read", t);
        Self { folders, shared: Arc::new(Mutex::new(Shared { entries, ..Default::default() })), people: Arc::new(Mutex::new(people)), pictures: Arc::new(Mutex::new(pictures)), last_pass: None, changes: std::sync::mpsc::channel(), watched: Vec::new(), changed_elsewhere: None, tags: Default::default() }
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    fn save_folders(&self) {
        let Some(file) = folders_file() else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self.folders.iter().map(|f| format!("{}\n", f.display())).collect();
        let _ = std::fs::write(file, text);
    }

    /// Whether `folder` (a library folder) is shared with other computers, as used here.
    pub fn is_shared(&self, folder: &Path) -> bool {
        crate::store::shared_here(folder)
    }

    /// Whether `folder` is a shared library this computer stopped sharing (it keeps its own copy).
    pub fn stopped_here(&self, folder: &Path) -> bool {
        crate::store::is_shared(folder) && !crate::store::shared_here(folder)
    }

    /// Stop sharing `folder`: this computer copies the library's data to itself and goes back to
    /// a local library. With `everyone`, the shared folder's `.develop` is also renamed (kept as
    /// a backup), so no computer uses it any more. Returns what to tell the user.
    pub fn stop_sharing(&mut self, folder: &Path, everyone: bool, ctx: &egui::Context) -> Result<String, String> {
        if self.status().0 {
            return Err("Wait until the library has finished reading its photos, then try again.".into());
        }
        crate::store::set_not_shared_here(folder, true);
        let places = crate::store::places();
        if let Ok(mut p) = crate::freeze::lock(&self.people, "the people data") {
            p.use_places(&places);
        }
        if let Ok(mut p) = crate::freeze::lock(&self.pictures, "the photo descriptions") {
            p.use_places(&places);
        }
        let text = if everyone {
            let kept = crate::store::retire_shared(folder)?;
            crate::store::set_not_shared_here(folder, false);
            format!("{} is no longer shared. Its people and search data are on this computer now; the shared data was kept as {}.", folder.display(), kept.display())
        } else {
            format!("This computer no longer shares {}: it keeps its own copy of the people and search data. The other computers still share it.", folder.display())
        };
        self.reindex(ctx);
        Ok(text)
    }

    /// Use a shared library again on this computer (after Stop sharing on this computer only):
    /// the shared data is the one to go by; this computer's own copy for it is set aside.
    pub fn share_again(&mut self, folder: &Path, ctx: &egui::Context) -> Result<(), String> {
        if self.status().0 {
            return Err("Wait until the library has finished reading its photos, then try again.".into());
        }
        crate::store::set_not_shared_here(folder, false);
        crate::store::drop_local_under(folder);
        self.people = Arc::new(Mutex::new(crate::people::People::load()));
        self.pictures = Arc::new(Mutex::new(crate::clip::Pictures::load()));
        self.reindex(ctx);
        Ok(())
    }

    /// Share the library folder `folder`: its faces, people and content data move into
    /// `folder/.develop`, where other computers that add `folder` to their library use them.
    pub fn share(&mut self, folder: &Path, ctx: &egui::Context) -> Result<(), String> {
        if self.status().0 {
            return Err("Wait until the library has finished reading its photos, then try again.".into());
        }
        crate::store::make_shared(folder)?;
        // Read again with the new place, and write everything: what belongs to the shared
        // folder goes there (and leaves this computer's own files).
        let mut people = crate::people::People::load();
        people.save_all();
        let mut pictures = crate::clip::Pictures::load();
        pictures.save_all();
        self.people = Arc::new(Mutex::new(people));
        self.pictures = Arc::new(Mutex::new(pictures));
        self.reindex(ctx);
        Ok(())
    }

    /// Capture dates the index knows for photos in `dir` (unchanged since they were indexed).
    pub fn dates_in(&self, dir: &Path) -> HashMap<PathBuf, String> {
        let Ok(s) = crate::freeze::lock(&self.shared, "the library index") else { return HashMap::new() };
        s.entries.values().filter(|e| e.path.parent() == Some(dir) && !e.taken.is_empty()).map(|e| (e.path.clone(), e.taken.clone())).collect()
    }

    /// A folder was moved from `from` to `to` (Move to…): faces, content and the index follow it
    /// at once. A library folder that was moved is replaced by its new place; a folder moved out
    /// of the library into a place outside it adds that place. Returns whether `to` was added.
    pub fn relocate(&mut self, from: &Path, to: &Path, ctx: &egui::Context) -> bool {
        if let Ok(mut p) = crate::freeze::lock(&self.people, "the people data") {
            p.relocate(from, to);
            p.save();
        }
        if let Ok(mut p) = crate::freeze::lock(&self.pictures, "the photo descriptions") {
            p.relocate(from, to);
            p.save();
        }
        if let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") {
            let moved: Vec<PathBuf> = s.entries.keys().filter(|p| crate::mover::relocated(p, from, to).is_some()).cloned().collect();
            for old in moved {
                if let (Some(mut e), Some(new)) = (s.entries.remove(&old), crate::mover::relocated(&old, from, to)) {
                    e.path = new.clone();
                    s.entries.insert(new, e);
                }
            }
        }
        let was_in = self.folders.iter().any(|f| crate::mover::relocated(from, f, f).is_some());
        let mut added = false;
        let mut changed = false;
        for f in &mut self.folders {
            if let Some(new) = crate::mover::relocated(f, from, to) {
                *f = new;
                changed = true;
            }
        }
        if was_in && !self.folders.iter().any(|f| crate::mover::relocated(to, f, f).is_some()) {
            self.folders.push(to.to_path_buf());
            added = true;
            changed = true;
        }
        if changed {
            self.folders.sort();
            self.save_folders();
        }
        self.reindex(ctx);
        added
    }

    pub fn add_folder(&mut self, folder: PathBuf, ctx: &egui::Context) {
        // A folder inside one already in the library adds nothing.
        if self.folders.iter().any(|f| folder.starts_with(f)) {
            return;
        }
        // One that contains folders already in the library replaces them.
        self.folders.retain(|f| !f.starts_with(&folder));
        self.folders.push(folder);
        self.folders.sort();
        self.save_folders();
        self.reindex(ctx);
    }

    pub fn remove_folder(&mut self, folder: &Path, ctx: &egui::Context) {
        self.folders.retain(|f| f != folder);
        self.save_folders();
        self.reindex(ctx);
    }

    /// Whether `photo` is in one of the library's folders.
    pub fn contains(&self, photo: &Path) -> bool {
        self.folders.iter().any(|f| photo.starts_with(f))
    }

    /// The slow part of a pass under way: (new photos read, new photos to read, seconds left),
    /// while faces and content are being read for photos not seen before.
    pub fn reading(&self) -> Option<(usize, usize, f32)> {
        let s = crate::freeze::lock(&self.shared, "the library index").ok()?;
        if !(s.indexing && s.to_read > s.read) {
            return None;
        }
        // At the speed so far, once a few are done; about half a second each before that.
        let each = match s.read_started {
            Some(t) if s.read >= 3 => t.elapsed().as_secs_f32() / s.read as f32,
            _ => 0.5,
        };
        Some((s.read, s.to_read, each * (s.to_read - s.read) as f32))
    }

    /// Save the faces and content read so far (when quitting in the middle of a pass); the rest
    /// is read on the next pass.
    pub fn save_progress(&self) {
        if let Ok(mut p) = crate::freeze::lock(&self.people, "the people data") {
            p.save();
        }
        if let Ok(mut p) = crate::freeze::lock(&self.pictures, "the photo descriptions") {
            p.save();
        }
    }

    /// Indexing state: (running, photos looked at, photos found, photos indexed).
    pub fn status(&self) -> (bool, usize, usize, usize) {
        let s = crate::freeze::lock(&self.shared, "the library index").map(|s| (s.indexing, s.seen, s.found, s.entries.len()));
        s.unwrap_or((false, 0, 0, 0))
    }

    /// Start a pass over the library in the background, unless one is running.
    pub fn reindex(&mut self, ctx: &egui::Context) {
        {
            let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") else { return };
            if s.indexing {
                return;
            }
            s.indexing = true;
            s.seen = 0;
            s.found = 0;
            s.to_read = 0;
            s.read = 0;
        }
        self.last_pass = Some(Instant::now());
        let (shared, folders, ctx, people, pictures) = (self.shared.clone(), self.folders.clone(), ctx.clone(), self.people.clone(), self.pictures.clone());
        let use_clip = crate::clip::available();
        std::thread::spawn(move || {
            let mut photos = Vec::new();
            // Folders that could not be read (a network drive asleep, a disk unplugged): their
            // photos are kept as they are, not forgotten.
            let mut unreachable = Vec::new();
            let t = Instant::now();
            for folder in &folders {
                photos_under(folder, &mut photos, &mut unreachable);
            }
            crate::timing(&format!("library pass: {} photos listed", photos.len()), t);
            // Which photos are new (faces or content not read yet): counted first, for progress.
            // (Each lock taken once for all the photos, not once per photo: the window needs
            // them too, and 200,000 turns at them kept it waiting.)
            let t = Instant::now();
            // Keys noted in a folder that could not be read this time are left as they are.
            let readable = |folder: &Path| !unreachable.iter().any(|u| folder.starts_with(u));
            let pairs: Vec<(&Path, &str)> = photos.iter().map(|l| (l.path.as_path(), l.key.as_str())).collect();
            let (faces_known, moved) = people.lock().map(|mut x| x.known_all(pairs.iter().copied(), readable)).unwrap_or_else(|_| (vec![true; photos.len()], 0));
            crate::timing(&format!("library pass: faces known (people lock held; {moved} photos found elsewhere than noted)"), t);
            let t = Instant::now();
            let listed: std::collections::HashSet<&Path> = photos.iter().map(|l| l.path.as_path()).collect();
            let clip_known: Vec<bool> = if use_clip { pictures.lock().map(|mut x| { x.rekey(&pairs, readable); x }).map(|mut x| photos.iter().map(|l| x.known(&l.path, &l.key, |p| listed.contains(p))).collect()).unwrap_or_else(|_| vec![true; photos.len()]) } else { vec![true; photos.len()] };
            drop(listed);
            drop(pairs);
            crate::timing("library pass: content known", t);
            let new = faces_known.iter().zip(&clip_known).filter(|(f, c)| !**f || !**c).count();
            if let Ok(mut s) = shared.lock() {
                s.found = photos.len();
                s.to_read = new;
                s.read_started = Some(Instant::now());
            }
            let mut read = 0;
            let mut saved = Instant::now();
            let known: HashMap<PathBuf, Entry> = shared.lock().map(|s| s.entries.clone()).unwrap_or_default();
            let mut fresh = HashMap::with_capacity(photos.len());
            let mut keys = std::collections::HashSet::new();
            // In a shared library, a folder is read by one computer at a time (see store::claim).
            let places = crate::store::places();
            let mut claims: HashMap<PathBuf, (bool, Instant)> = HashMap::new();
            for (n, ((listed, faces_known), clip_known)) in photos.into_iter().zip(faces_known).zip(clip_known).enumerate() {
                let Listed { path: photo, key: k, stamp: st } = listed;
                // Faces: found once per photo content (moving a photo keeps them).
                keys.insert(k.clone());
                let dir = photo.parent().map(Path::to_path_buf).unwrap_or_default();
                let mine = if faces_known && clip_known {
                    true
                } else {
                    let place = &places[crate::store::place_of(&places, &dir)];
                    let entry = claims.entry(dir.clone()).or_insert_with(|| (crate::store::claim(place, &dir), Instant::now()));
                    // Renew a claim held for a long read.
                    if entry.0 && entry.1.elapsed() > Duration::from_secs(5 * 60) {
                        *entry = (crate::store::claim(place, &dir), Instant::now());
                    }
                    entry.0
                };
                if !mine {
                    // Another computer is reading this folder: its results come through the
                    // shared library's change log.
                    if let Ok(mut s) = shared.lock() {
                        s.to_read = s.to_read.saturating_sub(1);
                    }
                }
                if (!faces_known || !clip_known) && mine {
                    // Wait while paused (by the user, or while a folder is moved); the time spent
                    // waiting doesn't count towards the estimate of the time left.
                    if waiting() {
                        let since = Instant::now();
                        while waiting() {
                            std::thread::sleep(Duration::from_millis(500));
                        }
                        if let Ok(mut s) = shared.lock() {
                            s.read_started = s.read_started.map(|t| t + since.elapsed());
                        }
                    }
                    // One preview for both.
                    let pic = crate::filmstrip::preview(&photo, 1600);
                    if !faces_known {
                        let found = pic.as_ref().map(|p| crate::people::find_faces_in(p, &k)).unwrap_or_default();
                        if let Ok(mut p) = people.lock() {
                            p.add_faces(&photo, &k, found);
                        }
                    }
                    if !clip_known {
                        match pic.as_ref().map(crate::clip::image_embedding) {
                            Some(Ok(e)) => {
                                if let Ok(mut p) = pictures.lock() {
                                    p.insert(&photo, &k, e);
                                }
                            }
                            // No preview to read (a format Develop can't open): noted, so it
                            // isn't read again on every pass (246 such photos in one library
                            // kept "Finding faces" going for good).
                            None => {
                                if let Ok(mut p) = pictures.lock() {
                                    p.insert_unreadable(&photo, &k);
                                }
                            }
                            // CLIP itself failed: tried again next time.
                            Some(Err(_)) => {}
                        }
                    }
                    read += 1;
                    if let Ok(mut s) = shared.lock() {
                        s.read = read;
                    }
                    ctx.request_repaint();
                    // Keep what is done, so quitting part-way loses little.
                    if saved.elapsed() >= SAVE_EVERY {
                        let t = Instant::now();
                        if let Ok(mut p) = people.lock() {
                            p.save();
                        }
                        crate::timing("library pass: faces saved (people lock held)", t);
                        if let Ok(mut p) = pictures.lock() {
                            p.save();
                        }
                        saved = Instant::now();
                    }
                }
                let entry = match known.get(&photo) {
                    Some(e) if e.stamp == st => e.clone(),
                    // Only its .dvlp changed (a name or keyword written): the photo itself is the
                    // same, so its capture date stands (reading it means opening the photo, over
                    // the network for most libraries; a name given to 20,000 photos made the next
                    // pass take most of an hour).
                    Some(e) if (e.stamp.0, e.stamp.1) == (st.0, st.1) && !e.taken.is_empty() => {
                        let (rating, keywords, people) = crate::settings::read_tags(&photo);
                        Entry { taken: e.taken.clone(), path: photo.clone(), stamp: st, rating, keywords, people }
                    }
                    _ => {
                        let (rating, keywords, people) = crate::settings::read_tags(&photo);
                        Entry { taken: crate::filmstrip::capture_date(&photo), path: photo.clone(), stamp: st, rating, keywords, people }
                    }
                };
                fresh.insert(photo, entry);
                if n % 200 == 0 {
                    if let Ok(mut s) = shared.lock() {
                        s.seen = n;
                    }
                    ctx.request_repaint();
                }
            }
            let mut lines: Vec<String> = fresh
                .values()
                .map(|e| {
                    let j = |w: &[String]| w.join(&SEP.to_string());
                    format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t\n", e.path.display(), e.stamp.0, e.stamp.1, e.stamp.2, e.taken, e.rating, j(&e.keywords), j(&e.people))
                })
                .collect();
            lines.sort();
            if let Some(file) = index_file() {
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(file, lines.concat());
            }
            // Named people found in photos whose .dvlp does not say so yet (or no longer).
            let mut due = Vec::new();
            for place in places.iter().filter(|p| p.shared()) {
                crate::store::release_claims(place);
            }
            if let Ok(mut p) = pictures.lock() {
                p.prune(&keys, &unreachable);
                p.save();
            }
            // Names worked out for every photo in one pass over the faces (photo by photo it
            // would hold the people store for minutes in a big library, freezing the window).
            let all: Vec<PathBuf> = fresh.keys().cloned().collect();
            let t = Instant::now();
            let names = people.lock().map(|mut p| {
                p.prune(&keys, &unreachable);
                crate::timing("library pass end: faces pruned", t);
                p.save();
                crate::timing("library pass end: faces saved", t);
                p.named_faces()
            });
            crate::timing("library pass end: named faces copied (people lock held)", t);
            let names = names.map(|named| crate::people::People::names_from(named, &all));
            crate::timing("library pass end: names worked out", t);
            for (photo, names) in names.unwrap_or_default() {
                if let Some(e) = fresh.get(&photo) {
                    let mut have = e.people.clone();
                    have.sort();
                    have.dedup();
                    if names != have {
                        due.push((photo, names));
                    }
                }
            }
            if let Ok(mut s) = shared.lock() {
                s.entries = fresh;
                s.revision += 1;
                s.indexing = false;
                s.names_due = due;
            }
            ctx.request_repaint();
        });
    }

    /// Re-index at start-up and every `RECHECK` while open.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.folders.is_empty() {
            return;
        }
        // Shared libraries: watch each for other computers' changes, and take them in.
        for place in crate::store::places().into_iter().filter(|p| p.shared()) {
            if !self.watched.contains(&place.data) {
                let c = ctx.clone();
                crate::store::watch_changes(&place, self.changes.0.clone(), move || c.request_repaint());
                self.watched.push(place.data.clone());
            }
        }
        let mut any = false;
        while let Ok(change) = self.changes.1.try_recv() {
            any = true;
            match change {
                crate::store::Change::File(data, kind, name) => match kind.as_str() {
                    "content" => {
                        if let Ok(mut p) = crate::freeze::lock(&self.pictures, "the photo descriptions") {
                            p.reload(&data, &name);
                        }
                    }
                    _ => {
                        if let Ok(mut p) = crate::freeze::lock(&self.people, "the people data") {
                            p.reload(&data, &kind, &name);
                        }
                    }
                },
                crate::store::Change::All(data) => {
                    if let Ok(mut p) = crate::freeze::lock(&self.people, "the people data") {
                        p.reload_all(&data);
                    }
                    if let Ok(mut p) = crate::freeze::lock(&self.pictures, "the photo descriptions") {
                        p.reload_all(&data);
                    }
                }
            }
        }
        if any {
            self.changed_elsewhere = Some(Instant::now());
            ctx.request_repaint();
        }
        if self.last_pass.map_or(true, |t| t.elapsed() >= RECHECK) {
            self.reindex(ctx);
        }
        ctx.request_repaint_after(RECHECK);
    }

    /// Update one photo's entry from what Develop has just remembered for it (a keyword added
    /// in the app shows in library searches straight away, before the next pass).
    pub fn note(&self, photo: &Path, rating: u8, keywords: &[String], people: &[String]) {
        if !self.contains(photo) {
            return;
        }
        if let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") {
            let entry = s.entries.entry(photo.to_path_buf()).or_insert_with(|| Entry {
                path: photo.to_path_buf(),
                stamp: (0, 0, 0),
                taken: crate::filmstrip::capture_date(photo),
                rating: 0,
                keywords: Vec::new(),
                people: Vec::new(),
            });
            entry.rating = rating;
            entry.keywords = keywords.to_vec();
            entry.people = people.to_vec();
            entry.stamp = (0, 0, 0); // read it again on the next pass
            s.revision += 1;
        }
    }

    /// Note the names of the people in a photo in the index (its other tags as they were).
    pub fn note_people(&self, photo: &Path, people: &[String]) {
        if let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") {
            if let Some(entry) = s.entries.get_mut(photo) {
                entry.people = people.to_vec();
                entry.stamp = (0, 0, 0); // read it again on the next pass
                s.revision += 1;
            }
        }
    }

    /// Suggestions for what is being typed in the search box (`query`, whose last words are
    /// still being typed): names and keywords with a word starting with them, people first,
    /// then the most used. The names and keywords are counted in the background when the
    /// library changed; until then the last count is used.
    pub fn suggest(&self, query: &str, ctx: &egui::Context) -> Vec<Suggestion> {
        let list = {
            let Ok(mut tags) = self.tags.lock() else { return Vec::new() };
            if let Some(Ok((revision, list))) = tags.job.as_ref().map(|j| j.try_recv()) {
                tags.revision = Some(revision);
                tags.list = Arc::new(list);
                tags.job = None;
            }
            let now = self.shared.lock().map(|s| s.revision).unwrap_or(0);
            if tags.job.is_none() && tags.revision != Some(now) {
                let (tx, rx) = std::sync::mpsc::channel();
                let (shared, ctx) = (self.shared.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let counted = count_tags(&shared);
                    let _ = tx.send(counted);
                    ctx.request_repaint();
                });
                tags.job = Some(rx);
            }
            tags.list.clone()
        };
        suggestions(&list, query)
    }

    /// People's names the app should write into photos' `.dvlp` files (taken once).
    pub fn take_names_due(&self) -> Vec<(PathBuf, Vec<String>)> {
        crate::freeze::lock(&self.shared, "the library index").map(|mut s| std::mem::take(&mut s.names_due)).unwrap_or_default()
    }

    /// The photos showing a person, oldest first (from the index's capture dates).
    pub fn photos_of(&self, id: u32) -> Vec<PathBuf> {
        let photos = crate::freeze::lock(&self.people, "the people data").map(|p| p.photos_of(id)).unwrap_or_default();
        let Ok(s) = crate::freeze::lock(&self.shared, "the library index") else { return photos };
        let mut dated: Vec<(String, PathBuf)> = photos.into_iter().map(|p| (s.entries.get(&p).map(|e| e.taken.clone()).unwrap_or_default(), p)).collect();
        dated.sort();
        dated.into_iter().map(|(_, p)| p).collect()
    }

    /// Photos matching `query`: those whose keywords, people or file name contain every word
    /// (oldest first), then those whose content fits the description best (by CLIP, best
    /// first). Returns the photos and how many matched by words.
    pub fn search(&self, query: &str, min_stars: u8) -> (Vec<PathBuf>, usize) {
        let found = search_in(&self.shared, &self.pictures, query, min_stars);
        (found.photos, found.by_words)
    }

    /// `search`, on another thread: the window carries on while it runs (on a big library it
    /// takes seconds). The result comes on the receiver.
    pub fn search_later(&self, query: String, min_stars: u8, ctx: &egui::Context) -> std::sync::mpsc::Receiver<Found> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (shared, pictures, ctx) = (self.shared.clone(), self.pictures.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(search_in(&shared, &pictures, &query, min_stars));
            ctx.request_repaint();
        });
        rx
    }

    /// Suggested keywords for a photo (from the cached CLIP numbers, or worked out now), without
    /// the ones it already has.
    pub fn suggestions(&self, photo: &Path, have: &[String]) -> Vec<(String, f32)> {
        if !crate::clip::available() {
            return Vec::new();
        }
        let k = crate::people::key(photo);
        let cached = crate::freeze::lock(&self.pictures, "the photo descriptions").ok().and_then(|p| p.get(&k).cloned());
        let Some(e) = cached.or_else(|| crate::clip::embed_photo(photo).ok()) else { return Vec::new() };
        crate::clip::suggest(&e).unwrap_or_default().into_iter().filter(|(w, _)| !have.iter().any(|h| h.eq_ignore_ascii_case(w))).collect()
    }

    /// Bring entries up to date with their sidecars now (ratings, keywords, people), without
    /// a full pass: for the MCP server, which reads the index written by the app.
    pub fn refresh_tags(&self) {
        let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") else { return };
        for e in s.entries.values_mut() {
            let st = stamp(&e.path);
            if st != e.stamp {
                let (rating, keywords, people) = crate::settings::read_tags(&e.path);
                e.rating = rating;
                e.keywords = keywords;
                e.people = people;
                e.stamp = st;
            }
        }
    }
}

/// Every name and keyword in the index, with its number of photos (most first).
fn count_tags(shared: &Mutex<Shared>) -> (u64, Vec<Tag>) {
    let mut counts: HashMap<String, Tag> = HashMap::new();
    let revision = {
        let Ok(s) = shared.lock() else { return (0, Vec::new()) };
        for e in s.entries.values() {
            for (list, person) in [(&e.people, true), (&e.keywords, false)] {
                for t in list {
                    let tag = counts.entry(t.to_lowercase()).or_insert_with(|| Tag { text: t.clone(), photos: 0, person });
                    tag.photos += 1;
                    tag.person |= person;
                }
            }
        }
        s.revision
    };
    let mut list: Vec<Tag> = counts.into_values().collect();
    list.sort_by(|a, b| b.photos.cmp(&a.photos).then_with(|| a.text.cmp(&b.text)));
    (revision, list)
}

/// How many suggestions show at once.
const SUGGESTIONS: usize = 8;

/// The names and keywords fitting the end of `query` (see `Library::suggest`). The last three
/// words typed are tried first, then two, then one, so "talia ol" suggests Talia Olfindo.
/// Names already picked (in quotes) are not suggested again.
pub fn suggestions(tags: &[Tag], query: &str) -> Vec<Suggestion> {
    if query.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    // What is being typed: after the last quote (inside an open one, everything typed in it).
    let quotes = query.matches('"').count();
    let tail = query.rsplit('"').next().unwrap_or("");
    let words: Vec<String> = tail.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let picked: Vec<String> = query.split('"').skip(1).step_by(2).take(quotes / 2).map(str::to_lowercase).collect();
    let most = if quotes % 2 == 1 { words.len() } else { words.len().min(3) };
    for k in (1..=most).rev() {
        let phrase = words[words.len() - k..].join(" ");
        let fits = |t: &&Tag| {
            let low = t.text.to_lowercase();
            (low.starts_with(&phrase) || low.contains(&format!(" {phrase}")) || low.contains(&format!("-{phrase}"))) && !picked.contains(&low)
        };
        let mut found: Vec<&Tag> = tags.iter().filter(fits).collect();
        if found.is_empty() {
            continue;
        }
        // People first; each list is already most used first.
        found.sort_by_key(|t| !t.person);
        return found.into_iter().take(SUGGESTIONS).map(|t| Suggestion { tag: t.clone(), replaces: if quotes % 2 == 1 { usize::MAX } else { k } }).collect();
    }
    Vec::new()
}

/// `query` with the words a suggestion replaces taken off and its name put in, in quotes.
pub fn pick(query: &str, s: &Suggestion) -> String {
    let mut out = query.to_owned();
    if s.replaces == usize::MAX {
        // Typed inside an open quote: everything from it.
        out.truncate(out.rfind('"').unwrap_or(0));
    } else {
        for _ in 0..s.replaces {
            let trimmed = out.trim_end().len();
            out.truncate(trimmed);
            let cut = out.rfind(char::is_whitespace).map_or(0, |i| i + 1);
            out.truncate(cut);
        }
    }
    let lead = if out.is_empty() || out.ends_with(char::is_whitespace) { "" } else { " " };
    format!("{out}{lead}\"{}\" ", s.tag.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, keywords: &[&str], people: &[&str]) -> Entry {
        Entry { path: PathBuf::from(path), stamp: (0, 0, 0), taken: String::new(), rating: 0, keywords: keywords.iter().map(|s| s.to_string()).collect(), people: people.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn every_word_must_match_somewhere() {
        let e = entry(r"O:\Photos\2026\DSC05166.JPG", &["dinner", "Restaurant"], &["Talia"]);
        assert!(matches("dinner", &e));
        assert!(matches("DINNER talia", &e), "case and people");
        assert!(matches("rest", &e), "start of a word");
        assert!(!matches("aurant", &e), "not the middle of a word");
        assert!(matches("dsc0516", &e), "file name");
        assert!(!matches("dinner beach", &e));
        assert!(!matches("", &e));
    }

    #[test]
    fn picked_names_match_whole() {
        let both = entry(r"O:.JPG", &["Italian food"], &["Talia Reyes", "Erin Olfindo"]);
        let talia = entry(r"O:.JPG", &[], &["Talia Olfindo"]);
        // Typed words can come from different people.
        assert!(matches("talia olfindo", &both));
        // A picked name is that person only.
        assert!(!matches("\"Talia Olfindo\"", &both));
        assert!(matches("\"talia olfindo\"", &talia));
        assert!(matches("\"Talia Olfindo\" \"Erin Olfindo\"", &entry(r"O:\c.JPG", &[], &["Talia Olfindo", "Erin Olfindo"])));
        // "talia" no longer finds "Italian".
        assert!(!matches("talia", &entry(r"O:\d.JPG", &["Italian food"], &[])));
        assert_eq!(terms("\"Talia  Olfindo\" beach"), vec![Term::Exact("talia olfindo".into()), Term::Word("beach".into())]);
    }

    #[test]
    fn suggestions_for_what_is_typed() {
        let tags = vec![
            Tag { text: "Talia Olfindo".into(), photos: 15000, person: true },
            Tag { text: "Erin Olfindo".into(), photos: 14000, person: true },
            Tag { text: "Talia Reyes".into(), photos: 20, person: true },
            Tag { text: "Italian".into(), photos: 5000, person: false },
            Tag { text: "olive".into(), photos: 9000, person: false },
        ];
        let names = |q: &str| suggestions(&tags, q).into_iter().map(|s| s.tag.text).collect::<Vec<_>>();
        assert_eq!(names("tal"), ["Talia Olfindo", "Talia Reyes"], "word starts only, not Italian");
        assert_eq!(names("ol"), ["Talia Olfindo", "Erin Olfindo", "olive"], "people first");
        assert_eq!(names("talia ol"), ["Talia Olfindo"], "the last words together");
        assert!(names("tal ").is_empty(), "nothing being typed");
        assert_eq!(names("\"Talia Olfindo\" erin"), ["Erin Olfindo"]);
        let s = &suggestions(&tags, "beach talia ol")[0];
        assert_eq!(pick("beach talia ol", s), "beach \"Talia Olfindo\" ");
        let s = &suggestions(&tags, "\"Talia Olfindo\" er")[0];
        assert_eq!(pick("\"Talia Olfindo\" er", s), "\"Talia Olfindo\" \"Erin Olfindo\" ");
        let s = &suggestions(&tags, "\"tal")[0];
        assert_eq!(pick("\"tal", s), "\"Talia Olfindo\" ");
    }
}
