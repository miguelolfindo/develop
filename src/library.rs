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
/// Set while a slider (or anything else beside the photo) is being dragged: finding faces and
/// reading content wait, so the picture keeps up on a basic machine.
pub static DRAGGING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set while the window is busy with something the user waits on (loading a photo, exporting,
/// moving photos): sharing in the background waits meanwhile.
pub static USER_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set while library folders are being shared in the background. The library in the window is
/// not saved meanwhile (the sharing writes all of it), and no pass over the photos starts.
pub static SHARING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How many files the sharing will write, once worked out (for its progress bar; 0 before).
pub static SHARE_PLANNED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
thread_local! {
    /// Set on the thread doing the sharing.
    static SHARE_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether saving the library's data has to wait: sharing is under way, on another thread.
pub fn saving_held() -> bool {
    SHARING.load(std::sync::atomic::Ordering::Relaxed) && !SHARE_THREAD.with(|c| c.get())
}

/// On the sharing thread, between files: wait while the user drags a slider or waits on the
/// window, so the photo keeps up.
pub fn share_wait() {
    if !SHARE_THREAD.with(|c| c.get()) {
        return;
    }
    let busy = || DRAGGING.load(std::sync::atomic::Ordering::Relaxed) || USER_BUSY.load(std::sync::atomic::Ordering::Relaxed);
    let since = Instant::now();
    // At most a minute at a time, so sharing still gets on during long work.
    while busy() && since.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }    // DEVELOP_TEST_SHARE_SLOW=<ms>: wait that long before each file (to see sharing's progress
    // on a small test library).
    if let Some(ms) = std::env::var("DEVELOP_TEST_SHARE_SLOW").ok().and_then(|v| v.parse::<u64>().ok()) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
}

/// The folders still being shared when Develop last closed (sharing carries on next time).
fn pending_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("sharing-pending.tsv"))
}

/// Run the sharing on this thread at low priority (the disk and processor go to the window first).
fn share_quietly() {
    SHARE_THREAD.with(|c| c.set(true));
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}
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
    user_paused() || PAUSED.load(std::sync::atomic::Ordering::Relaxed) || DRAGGING.load(std::sync::atomic::Ordering::Relaxed)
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
    /// The shared places this library's data was read from.
    loaded: Vec<crate::store::Place>,
    /// Sharing to do, or shared libraries to take in, once nothing else is at the library (see
    /// `take_work`).
    work: Option<Work>,
    /// Tells a pass under way to stop after the photo it is at.
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// Looking (in the background) for shared libraries that appeared, and when last.
    looking: Option<std::sync::mpsc::Receiver<Appeared>>,
    looked: Option<Instant>,
    /// How many unnamed groups were split when it was opened (see `sort_groups_once`).
    pub sorted: usize,
}

/// How often to look for libraries shared on another computer.
const LOOK: Duration = Duration::from_secs(2 * 60);

/// Shared libraries that appeared: folders holding some that are not in the library yet, and
/// folders of the library that another computer shared.
struct Appeared {
    tops: Vec<PathBuf>,
    shared: Vec<PathBuf>,
}

/// Changes of where the library's data is kept. Done with the library put away (the start-up box
/// showing), then everything is read again.
#[derive(Default)]
pub struct Work {
    /// Library folders to share from here.
    pub make: Vec<PathBuf>,
    /// The folder they are in, to list them in.
    pub top: Option<PathBuf>,
    /// Folders shared already, by another computer: their data is the one to go by.
    pub join: Vec<PathBuf>,
    /// Asked for with Share this library…: say how it went.
    pub tell: bool,
}

fn faces_in(people: &crate::people::People, folders: &[PathBuf]) -> usize {
    people.faces.iter().filter(|f| folders.iter().any(|m| crate::mover::relocated(&f.photo, m, m).is_some())).count()
}

fn shared_places() -> Vec<crate::store::Place> {
    crate::store::places().into_iter().filter(|p| p.shared()).collect()
}

impl Work {
    /// Do it and read the library again; with what to tell the user (and whether it went well).
    pub fn run(self, report: &dyn Fn(f32, &str)) -> (Library, Option<(String, bool)>) {
        let pending = pending_file().filter(|_| !self.make.is_empty());
        if let Some(f) = &pending {
            share_quietly();
            // Remembered until done: if Develop is closed meanwhile, it carries on next time
            // (what was written already is not written again).
            let mut text: String = self.make.iter().map(|m| format!("make\t{}\n", m.display())).collect();
            if let Some(top) = &self.top {
                text += &format!("top\t{}\n", top.display());
            }
            if let Some(dir) = f.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(f, text);
        }
        let outcome = self.share(report);
        if let Some(f) = &pending {
            let _ = std::fs::remove_file(f);
        }
        let library = Library::load_with(report);
        let before = match outcome {
            Ok(n) => n,
            Err(e) => return (library, Some((e, false))),
        };
        if self.make.is_empty() {
            return (library, None);
        }
        // Read back from the shared folders: everything must be there.
        let after = library.people.lock().map(|p| faces_in(&p, &self.make)).unwrap_or(0);
        if after < before {
            let kept = crate::store::back_up_local().map(|p| p.display().to_string()).unwrap_or_default();
            return (library, Some((format!("Only {after} of {before} faces could be read back from the shared folder. The library data from before sharing is kept in {kept}."), false)));
        }
        let what = match (self.make.as_slice(), &self.top) {
            ([one], _) => one.display().to_string(),
            (many, Some(top)) => format!("{} folders in {}", many.len(), crate::store::folder_name(top)),
            (many, None) => format!("{} folders", many.len()),
        };
        let add = self.top.as_ref().map_or_else(|| "the same folder".to_owned(), |t| format!("{} (all its shared folders come with it)", crate::store::folder_name(t)));
        let text = format!("Shared: {what}. On the other computer, add {add} to the library (on a Mac, it is under /Volumes): the people and names will be there.");
        (library, self.tell.then_some((text, true)))
    }

    /// Returns how many faces were known in the folders shared.
    fn share(&self, report: &dyn Fn(f32, &str)) -> Result<usize, String> {
        if self.make.is_empty() && self.join.is_empty() {
            return Ok(0);
        }
        report(0.0, "making a backup first");
        crate::store::back_up_local()?;
        // This computer's own data for a folder shared by another gives way to the shared data.
        for folder in &self.join {
            crate::store::drop_local_under(folder);
        }
        if self.make.is_empty() {
            return Ok(0);
        }
        let mut made: Vec<&PathBuf> = Vec::new();
        for folder in &self.make {
            if crate::store::is_shared(folder) {
                continue;
            }
            if let Err(e) = crate::store::make_shared(folder) {
                // All or none: nothing was moved there yet.
                for m in made {
                    let _ = std::fs::remove_file(m.join(crate::store::SHARED_DIR).join("library.tsv"));
                }
                return Err(e);
            }
            made.push(folder);
        }
        // Read with the new places, and write everything: what belongs to the shared folders goes
        // there, and leaves this computer's own files.
        report(0.0, "people and faces");
        let mut people = crate::people::People::load();
        let count = faces_in(&people, &self.make);
        people.save_all_counted(&|n| SHARE_PLANNED.store(n, std::sync::atomic::Ordering::Relaxed));
        drop(people);
        report(0.0, "search data");
        crate::clip::Pictures::load().save_all();
        if let Some(top) = &self.top {
            crate::store::change_group(top, &self.make, &[])?;
        }
        Ok(count)
    }
}

/// Versions before 0.5.5 grouped faces too easily, so some unnamed groups hold many different
/// people. Once on each computer, with a backup first, those are split up (see
/// `People::sort_groups`). Returns how many groups were.
fn sort_groups_once(people: &mut crate::people::People) -> usize {
    let Some(done) = crate::settings::settings_dir().map(|d| d.join("groups-sorted.txt")) else { return 0 };
    if done.exists() {
        return 0;
    }
    let mut split = 0;
    if people.has_groups() {
        if crate::store::back_up("library-before-sorting", &["faces", "people"]).is_err() {
            return 0;
        }
        split = people.sort_groups();
        people.save();
    }
    if let Some(dir) = done.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&done, "The unnamed groups made by versions before 0.5.5 were sorted again.\n");
    split
}

/// A photo's index entry: the one known, if the photo and its sidecar are unchanged; else read
/// again from them.
fn entry_for(known: &HashMap<PathBuf, Entry>, photo: &Path, st: (u64, u64, u64)) -> Entry {
    match known.get(photo) {
        Some(e) if e.stamp == st => e.clone(),
        // Only its .dvlp changed (a name or keyword written): the photo itself is the same, so its
        // capture date stands (reading it means opening the photo, over the network for most
        // libraries; a name given to 20,000 photos made the next pass take most of an hour).
        Some(e) if (e.stamp.0, e.stamp.1) == (st.0, st.1) && !e.taken.is_empty() => {
            let (rating, keywords, people) = crate::settings::read_tags(photo);
            Entry { taken: e.taken.clone(), path: photo.to_path_buf(), stamp: st, rating, keywords, people }
        }
        _ => {
            let (rating, keywords, people) = crate::settings::read_tags(photo);
            Entry { taken: crate::filmstrip::capture_date(photo), path: photo.to_path_buf(), stamp: st, rating, keywords, people }
        }
    }
}

fn write_index(entries: &HashMap<PathBuf, Entry>) {
    let mut lines: Vec<String> = entries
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

/// Whether a subfolder called `name` is left out of the library: hidden ones, and the recycle
/// bins, snapshots and thumbnails that computers and file servers keep among the photos. Only
/// these names, not everything starting with # or @, which can be someone's own folder.
fn left_out(name: &str) -> bool {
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

/// Every photo under `dir` (subfolders too, but see `left_out`); folders that could not be read go into `failed`.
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
        match entry.file_type() {
            Ok(t) if t.is_dir() => {
                if !left_out(&entry.file_name().to_string_lossy()) {
                    photos_under(&path, out, failed);
                }
            }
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
        // A search for people ("Talia Jane": every word part of someone's name) shows only the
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
        Self { folders: Vec::new(), shared: Default::default(), people: Default::default(), pictures: Default::default(), last_pass: None, changes: std::sync::mpsc::channel(), watched: Vec::new(), changed_elsewhere: None, tags: Default::default(), loaded: Vec::new(), work: None, stop: Default::default(), looking: None, looked: None, sorted: 0 }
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
        let loaded = shared_places();
        let mut people = crate::people::People::load();
        crate::timing("start: people read", t);
        let t = Instant::now();
        let sorted = sort_groups_once(&mut people);
        crate::timing("start: unnamed groups sorted", t);
        report(0.5, "keywords and search");
        let t = Instant::now();
        let pictures = crate::clip::Pictures::load();
        report(1.0, "done");
        crate::timing("start: content (search) read", t);
        // Sharing that was under way when Develop closed carries on.
        let work = pending_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|text| {
            let mut w = Work { tell: true, ..Default::default() };
            for line in text.lines() {
                match line.split_once('\t') {
                    Some(("make", p)) if Path::new(p).is_dir() => w.make.push(PathBuf::from(p)),
                    Some(("top", p)) => w.top = Some(PathBuf::from(p)),
                    _ => {}
                }
            }
            (!w.make.is_empty()).then_some(w)
        });
        Self { folders, shared: Arc::new(Mutex::new(Shared { entries, ..Default::default() })), people: Arc::new(Mutex::new(people)), pictures: Arc::new(Mutex::new(pictures)), last_pass: None, changes: std::sync::mpsc::channel(), watched: Vec::new(), changed_elsewhere: None, tags: Default::default(), loaded, work, stop: Default::default(), looking: None, looked: None, sorted }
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
        self.loaded.iter().any(|p| p.photos.as_ref().is_some_and(|t| crate::store::same_folder(t, folder)))
    }

    /// Whether `folder` is a shared library this computer stopped sharing (it keeps its own copy).
    pub fn stopped_here(&self, folder: &Path) -> bool {
        !self.is_shared(folder) && crate::store::not_shared_here().iter().any(|f| crate::store::same_folder(f, folder)) && crate::store::is_shared(folder)
    }

    /// Stop sharing `folders`: this computer copies their data to itself and goes back to a local
    /// library for them. With `everyone`, each shared folder's `.develop` is also renamed (kept
    /// as a backup), so no computer uses it any more. Returns what to tell the user.
    pub fn stop_sharing(&mut self, folders: &[PathBuf], everyone: bool, ctx: &egui::Context) -> Result<String, String> {
        if self.status().0 || self.work.is_some() {
            return Err("Wait until the library has finished reading its photos, then try again.".into());
        }
        for f in folders {
            crate::store::set_not_shared_here(f, true);
        }
        let places = crate::store::places();
        if let Ok(mut p) = crate::freeze::lock(&self.people, "the people data") {
            p.use_places(&places);
        }
        if let Ok(mut p) = crate::freeze::lock(&self.pictures, "the photo descriptions") {
            p.use_places(&places);
        }
        self.loaded = places.into_iter().filter(|p| p.shared()).collect();
        let what = match folders {
            [one] => one.display().to_string(),
            many => format!("{} folders", many.len()),
        };
        let text = if everyone {
            for f in folders {
                crate::store::retire_shared(f)?;
                crate::store::set_not_shared_here(f, false);
                if let Some(top) = crate::store::Following::load().top_of(f) {
                    let _ = crate::store::change_group(top, &[], std::slice::from_ref(f));
                }
            }
            format!("No longer shared: {what}. The people and search data are on this computer now; the shared data was kept beside the photos, in hidden folders named .develop-stopped and the date.")
        } else {
            format!("This computer no longer shares {what}: it keeps its own copy of the people and search data. The other computers still share it.")
        };
        self.reindex(ctx);
        Ok(text)
    }

    /// Use shared libraries again on this computer (after Stop sharing on this computer only):
    /// the shared data is the one to go by; this computer's own copy for them is set aside.
    pub fn share_again(&mut self, folders: &[PathBuf]) {
        for f in folders {
            crate::store::set_not_shared_here(f, false);
        }
        self.work.get_or_insert_with(Work::default).join.extend(folders.iter().cloned());
    }

    /// The library folders in `top` (or `top` itself) that are not shared yet.
    pub fn to_share(&self, top: &Path) -> Vec<PathBuf> {
        self.folders.iter().filter(|f| crate::mover::relocated(f, top, top).is_some() && !self.is_shared(f) && !self.stopped_here(f)).cloned().collect()
    }

    /// The shared library folders that go together with `folder`: those in the same followed
    /// folder (`folder` too), or just `folder`.
    pub fn shared_with(&self, folder: &Path, stopped: bool) -> Vec<PathBuf> {
        let following = crate::store::Following::load();
        let is = |f: &Path| if stopped { self.stopped_here(f) } else { self.is_shared(f) };
        match following.top_of(folder) {
            Some(top) => self.folders.iter().filter(|f| crate::store::inside(f, top) && is(f)).cloned().collect(),
            None => vec![folder.to_path_buf()],
        }
    }

    /// Share library folders: their faces, people and content data move into each one's
    /// `.develop`, where other computers that add them use it. With `top`, they are listed in
    /// `top`, so adding it on another computer adds them all, and folders of it added to the
    /// library later are shared too. Done next time `take_work` is asked.
    pub fn share(&mut self, folders: Vec<PathBuf>, top: Option<PathBuf>) {
        if let Some(top) = &top {
            let mut following = crate::store::Following::load();
            following.follow(top);
            following.save();
        }
        let work = self.work.get_or_insert_with(Work::default);
        work.make.extend(folders);
        work.top = top;
        work.tell = true;
    }

    /// Work to do with the library put away. A pass under way is stopped first (it would write
    /// over it); ask again until it has.
    pub fn take_work(&mut self) -> Option<Work> {
        self.work.as_ref()?;
        if self.status().0 {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            return None;
        }
        self.save_progress();
        self.work.take()
    }

    /// Look now and then, in the background, for libraries shared by another computer since: new
    /// ones in a followed folder, and folders of this library.
    pub fn look_for_shared(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.looking {
            match rx.try_recv() {
                Ok(found) => {
                    self.looking = None;
                    for top in found.tops {
                        self.add_group(&top, false);
                    }
                    let new: Vec<PathBuf> = found.shared.into_iter().filter(|f| !self.is_shared(f) && self.folders.contains(f)).collect();
                    if !new.is_empty() {
                        self.work.get_or_insert_with(Work::default).join.extend(new);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.looking = None,
                Err(_) => {}
            }
            return;
        }
        if self.folders.is_empty() || self.work.is_some() || self.looked.is_some_and(|t| t.elapsed() < LOOK) {
            return;
        }
        self.looked = Some(Instant::now());
        ctx.request_repaint_after(LOOK);
        let (tx, rx) = std::sync::mpsc::channel();
        let (folders, loaded, ctx) = (self.folders.clone(), self.loaded.clone(), ctx.clone());
        std::thread::spawn(move || {
            let following = crate::store::Following::load();
            // A library folder that itself lists shared libraries (Photos, added before its years
            // were shared) gives way to them.
            let mut tops = following.tops.clone();
            tops.extend(folders.iter().filter(|f| crate::store::has_group_list(f) && !crate::store::is_shared(f)).cloned());
            tops.retain(|t| crate::store::group_folders(t).iter().any(|g| !following.has_left(g) && !folders.iter().any(|f| crate::store::same_folder(f, g))));
            let shared = shared_places().into_iter().filter(|p| !loaded.contains(p)).filter_map(|p| p.photos).collect::<Vec<_>>();
            let any = !tops.is_empty() || !shared.is_empty();
            let _ = tx.send(Appeared { tops, shared });
            if any {
                ctx.request_repaint();
            }
        });
        self.looking = Some(rx);
    }

    /// Add the shared libraries in `top`, each as a library folder of its own, and follow `top`:
    /// ones shared in it later are added too. False when there are none in it. `asked`: the user
    /// added it, so ones taken out here before come back.
    fn add_group(&mut self, top: &Path, asked: bool) -> bool {
        let group = crate::store::group_folders(top);
        if group.is_empty() {
            return false;
        }
        let mut following = crate::store::Following::load();
        following.follow(top);
        if asked {
            following.left.retain(|f| !crate::store::inside(f, top));
        }
        following.save();
        self.folders.retain(|f| !crate::store::same_folder(f, top));
        let mut join = Vec::new();
        for f in group {
            if following.has_left(&f) || self.folders.iter().any(|l| crate::mover::relocated(&f, l, l).is_some()) {
                continue;
            }
            self.folders.retain(|l| !crate::store::inside(l, &f));
            self.folders.push(f.clone());
            if crate::store::shared_here(&f) {
                join.push(f);
            }
        }
        self.folders.sort();
        self.save_folders();
        if !join.is_empty() {
            self.work.get_or_insert_with(Work::default).join.extend(join);
        }
        true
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

    /// Put `folder` in the library. One that holds shared libraries brings in each of them; one
    /// shared by another computer comes with its people; one in a followed folder is shared too.
    pub fn add_folder(&mut self, folder: PathBuf, ctx: &egui::Context) {
        if !crate::store::is_shared(&folder) && self.add_group(&folder, true) {
            if self.work.is_none() {
                self.reindex(ctx);
            }
            return;
        }
        // A folder inside one already in the library adds nothing.
        if self.folders.iter().any(|f| folder.starts_with(f)) {
            return;
        }
        // One that contains folders already in the library replaces them.
        self.folders.retain(|f| !f.starts_with(&folder));
        self.folders.push(folder.clone());
        self.folders.sort();
        self.save_folders();
        let mut following = crate::store::Following::load();
        let top = following.top_of(&folder).cloned();
        if top.is_some() {
            following.left.retain(|f| !crate::store::same_folder(f, &folder));
            following.save();
        }
        if crate::store::shared_here(&folder) {
            self.work.get_or_insert_with(Work::default).join.push(folder);
        } else if top.is_some() && !crate::store::is_shared(&folder) {
            let work = self.work.get_or_insert_with(Work::default);
            work.make.push(folder);
            work.top = top;
        } else {
            self.reindex(ctx);
        }
    }

    pub fn remove_folder(&mut self, folder: &Path, ctx: &egui::Context) {
        self.folders.retain(|f| f != folder);
        self.save_folders();
        // Taken out here: not brought back by the folder it is in (the others keep it).
        let mut following = crate::store::Following::load();
        if following.top_of(folder).is_some() && !following.has_left(folder) {
            following.left.push(folder.to_path_buf());
            following.save();
        }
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
        if SHARING.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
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
        let stop = self.stop.clone();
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
            let (mut faces_known, moved) = people.lock().map(|mut x| x.known_all(pairs.iter().copied(), readable)).unwrap_or_else(|_| (vec![true; photos.len()], 0));
            crate::timing(&format!("library pass: faces known (people lock held; {moved} photos found elsewhere than noted)"), t);
            let t = Instant::now();
            let listed: std::collections::HashSet<&Path> = photos.iter().map(|l| l.path.as_path()).collect();
            let mut clip_known: Vec<bool> = if use_clip { pictures.lock().map(|mut x| { x.rekey(&pairs, readable); x }).map(|mut x| photos.iter().map(|l| x.known(&l.path, &l.key, |p| listed.contains(p))).collect()).unwrap_or_else(|_| vec![true; photos.len()]) } else { vec![true; photos.len()] };
            drop(listed);
            drop(pairs);
            // TIFFs noted as unreadable are tried once more each time Develop starts: versions up
            // to 0.6.2 could not open big ones.
            if use_clip {
                static TRIED: std::sync::Mutex<Option<std::collections::HashSet<String>>> = std::sync::Mutex::new(None);
                if let (Ok(p), Ok(mut tried)) = (pictures.lock(), TRIED.lock()) {
                    let tried = tried.get_or_insert_default();
                    for (i, l) in photos.iter().enumerate() {
                        if matches!(develop_engine::files::extension_of(&l.path).as_str(), "tif" | "tiff") && p.is_unreadable(&l.key) && tried.insert(l.key.clone()) {
                            (faces_known[i], clip_known[i]) = (false, false);
                        }
                    }
                }
            }
            crate::timing("library pass: content known", t);
            let new = faces_known.iter().zip(&clip_known).filter(|(f, c)| !**f || !**c).count();
            if let Ok(mut s) = shared.lock() {
                s.found = photos.len();
                s.to_read = new;
                s.read_started = Some(Instant::now());
            }
            let mut read = 0;
            let mut saved = Instant::now();
            let known: Arc<HashMap<PathBuf, Entry>> = Arc::new(shared.lock().map(|s| s.entries.clone()).unwrap_or_default());
            let mut fresh = HashMap::with_capacity(photos.len());
            let mut keys = std::collections::HashSet::new();
            // In a shared library, a folder is read by one computer at a time (see store::claim).
            let places = crate::store::places();
            let mut claims: HashMap<PathBuf, (bool, Instant)> = HashMap::new();
            // Read ahead on the spare processor threads, in order and a few photos ahead of the
            // faces and search work below (which runs one photo at a time, on the graphics card
            // where it can): each photo's index entry, and the preview of each photo to be read.
            // A photo in a shared library's folder has its preview read below as before, once
            // this computer holds the folder, so no preview is read for another computer's.
            let jobs: Vec<(PathBuf, (u64, u64, u64), bool)> = photos
                .iter()
                .zip(faces_known.iter().zip(&clip_known))
                .map(|(l, (f, c))| {
                    let dir = l.path.parent().unwrap_or(Path::new(""));
                    let preview = !(*f && *c) && !places[crate::store::place_of(&places, dir)].shared();
                    (l.path.clone(), l.stamp, preview)
                })
                .collect();
            let known_ahead = known.clone();
            let mut ahead = crate::workers::Ahead::new(jobs, develop_engine::threads::available(), move |(photo, st, preview): (PathBuf, (u64, u64, u64), bool)| {
                let pic = preview.then(|| crate::filmstrip::preview(&photo, 1600));
                (pic, entry_for(&known_ahead, &photo, st))
            });
            for (n, ((listed, faces_known), clip_known)) in photos.into_iter().zip(faces_known).zip(clip_known).enumerate() {
                if stop.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                // What was read ahead for this photo (None: do it here, as before).
                let (pic_ahead, entry_ahead) = match ahead.next().flatten() {
                    Some((pic, entry)) => (pic, Some(entry)),
                    None => (None, None),
                };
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
                        while waiting() && !stop.load(std::sync::atomic::Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(500));
                        }
                        if stop.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        if let Ok(mut s) = shared.lock() {
                            s.read_started = s.read_started.map(|t| t + since.elapsed());
                        }
                    }
                    // One preview for both (read ahead, unless it wasn't).
                    let pic = pic_ahead.unwrap_or_else(|| crate::filmstrip::preview(&photo, 1600));
                    if !faces_known {
                        let found = pic.as_ref().map(|p| crate::people::find_faces_in(p, &k, &photo)).unwrap_or_default();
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
                let entry = entry_ahead.unwrap_or_else(|| entry_for(&known, &photo, st));
                fresh.insert(photo, entry);
                if n % 200 == 0 {
                    if let Ok(mut s) = shared.lock() {
                        s.seen = n;
                    }
                    ctx.request_repaint();
                }
            }
            if stop.load(std::sync::atomic::Ordering::Relaxed) {
                // Stopped part-way: what was read is kept, and nothing is forgotten.
                for place in places.iter().filter(|p| p.shared()) {
                    crate::store::release_claims(place);
                }
                if let Ok(mut p) = pictures.lock() {
                    p.save();
                }
                if let Ok(mut p) = people.lock() {
                    p.save();
                }
                if let Ok(mut s) = shared.lock() {
                    s.entries.extend(fresh);
                    write_index(&s.entries);
                    s.revision += 1;
                    s.indexing = false;
                }
                ctx.request_repaint();
                return;
            }
            write_index(&fresh);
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
        for place in self.loaded.clone() {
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
        if self.work.is_none() && self.last_pass.map_or(true, |t| t.elapsed() >= RECHECK) {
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
/// words typed are tried first, then two, then one, so "talia ol" suggests Talia Oliver.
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
    fn recycle_bins_are_left_out() {
        let top = std::env::temp_dir().join(format!("develop-bins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        for dir in ["2023/02", "#recycle/2023", "2023/@eaDir/a.jpg", "$RECYCLE.BIN", ".hidden", "#best", "@home"] {
            std::fs::create_dir_all(top.join(dir)).unwrap();
            std::fs::write(top.join(dir).join("a.jpg"), b"x").unwrap();
        }
        let (mut out, mut failed) = (Vec::new(), Vec::new());
        photos_under(&top, &mut out, &mut failed);
        let mut found: Vec<PathBuf> = out.iter().map(|l| l.path.strip_prefix(&top).unwrap().to_path_buf()).collect();
        found.sort();
        std::fs::remove_dir_all(&top).unwrap();
        let mut want: Vec<PathBuf> = ["2023/02", "#best", "@home"].iter().map(|d| Path::new(d).join("a.jpg")).collect();
        want.sort();
        assert_eq!(found, want);
        assert!(failed.is_empty());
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
        let both = entry(r"O:.JPG", &["Italian food"], &["Talia Reyes", "Erin Oliver"]);
        let talia = entry(r"O:.JPG", &[], &["Talia Oliver"]);
        // Typed words can come from different people.
        assert!(matches("talia oliver", &both));
        // A picked name is that person only.
        assert!(!matches("\"Talia Oliver\"", &both));
        assert!(matches("\"talia oliver\"", &talia));
        assert!(matches("\"Talia Oliver\" \"Erin Oliver\"", &entry(r"O:\c.JPG", &[], &["Talia Oliver", "Erin Oliver"])));
        // "talia" no longer finds "Italian".
        assert!(!matches("talia", &entry(r"O:\d.JPG", &["Italian food"], &[])));
        assert_eq!(terms("\"Talia  Oliver\" beach"), vec![Term::Exact("talia oliver".into()), Term::Word("beach".into())]);
    }

    #[test]
    fn suggestions_for_what_is_typed() {
        let tags = vec![
            Tag { text: "Talia Oliver".into(), photos: 15000, person: true },
            Tag { text: "Erin Oliver".into(), photos: 14000, person: true },
            Tag { text: "Talia Reyes".into(), photos: 20, person: true },
            Tag { text: "Italian".into(), photos: 5000, person: false },
            Tag { text: "olive".into(), photos: 9000, person: false },
        ];
        let names = |q: &str| suggestions(&tags, q).into_iter().map(|s| s.tag.text).collect::<Vec<_>>();
        assert_eq!(names("tal"), ["Talia Oliver", "Talia Reyes"], "word starts only, not Italian");
        assert_eq!(names("ol"), ["Talia Oliver", "Erin Oliver", "olive"], "people first");
        assert_eq!(names("talia ol"), ["Talia Oliver"], "the last words together");
        assert!(names("tal ").is_empty(), "nothing being typed");
        assert_eq!(names("\"Talia Oliver\" erin"), ["Erin Oliver"]);
        let s = &suggestions(&tags, "beach talia ol")[0];
        assert_eq!(pick("beach talia ol", s), "beach \"Talia Oliver\" ");
        let s = &suggestions(&tags, "\"Talia Oliver\" er")[0];
        assert_eq!(pick("\"Talia Oliver\" er", s), "\"Talia Oliver\" \"Erin Oliver\" ");
        let s = &suggestions(&tags, "\"tal")[0];
        assert_eq!(pick("\"tal", s), "\"Talia Oliver\" ");
    }
}
