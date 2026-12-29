//! The library: folders the user adds, indexed in the background so photos can be found by
//! keyword, person or file name wherever they are.
//!
//! The index lives in the settings folder (`library.db`) and only mirrors what is in the
//! photos and their `.dvlp` files: deleting it loses nothing, it is simply built again. Each
//! photo's entry is kept while the photo file and its sidecar are unchanged (size and time), so
//! a re-index after start-up only reads what changed.
//!
//! When the library is on Develop server, what the server's list says comes in too, every few
//! seconds (see `ServerList`): photos and edits from other devices are found without waiting for
//! this computer to come across them, and need not be read a second time.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use develop_engine::folders::{self, Dates};
use develop_engine::library::{Photo, Stamp};
use develop_engine::list_file::{Change, ListFile, Page};
use develop_engine::search::{has_word, Asked};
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
/// The library's photos and what each can be found by: the list every Develop app keeps (see
/// develop-core's library.rs).
type Photos = develop_engine::library::Library<PathBuf>;
type Tag = develop_engine::library::Tag<PathBuf>;
pub type Suggestion = develop_engine::library::Suggestion<PathBuf>;

#[derive(Default)]
struct Shared {
    list: Photos,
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
    /// The library's folders with their dates when they were listed.
    dates: Dates<PathBuf>,
    /// Photos noted, added or gone since the current pass listed the folders: what the list says of
    /// them is newer than what the pass read.
    noted: std::collections::HashSet<PathBuf>,
    /// Folders that changed are being looked at for a search.
    catching_up: bool,
    /// That found something: a pass is due, for the faces.
    pass_due: bool,
    /// It took longer than the search waited: search again.
    late: bool,
    /// Folders where something changed here, to tell Develop server about.
    news: std::collections::HashSet<PathBuf>,
}

impl Shared {
    /// Something about this photo changed on this computer.
    fn tell(&mut self, photo: &Path) {
        self.news.extend(photo.parent().map(Path::to_path_buf));
    }
}

/// The names and keywords of the library, counted (in the background) for the revision of the
/// entries they were counted from.
#[derive(Default)]
struct Tags {
    revision: Option<u64>,
    list: Arc<Vec<Tag>>,
    job: Option<std::sync::mpsc::Receiver<(u64, Vec<Tag>)>>,
}

/// Everyone found in the library, named or not, with the facts about them.
pub struct Groups {
    /// Another one each time they are worked out again.
    pub number: u64,
    /// The named first, then those in most photos.
    pub list: Vec<Group>,
    /// What `Group::folders` counts from.
    pub folders: Vec<PathBuf>,
    /// Faces without a name that are in one photo only: not in `list`.
    pub alone: usize,
    places: HashMap<u32, usize>,
}

#[derive(Default)]
pub struct Group {
    pub id: u32,
    pub name: Option<String>,
    pub photos: u32,
    /// Different days they were photographed on (0: no date is known), the first and the last:
    /// 20261229 is December 29, 2026.
    pub days: u32,
    pub first: Option<u32>,
    pub last: Option<u32>,
    /// The most of a picture that one of the faces fills (0..1).
    pub largest: f32,
    /// The named people in the same photos (id, photos), most first.
    pub with: Vec<(u32, u32)>,
    /// The folders their photos are in (place in `Groups::folders`, photos), most first.
    pub folders: Vec<(u32, u32)>,
    /// Set aside, as nobody to name.
    pub aside: bool,
    /// Their best faces, as places among the faces when this was worked out.
    best: Vec<u32>,
}

/// How alike two groups' average faces must be to be suggested as one person.
/// (Measured on 77 people taken apart into their days: at 0.65, 99 sets in 100 were one person, and
/// nine in ten groups were in a set; at 0.60, 97 in 100.)
const LOOK_ALIKE: f32 = 0.65;

/// Everyone's sets being checked for faces that may be someone else's, one person after another.
pub struct CheckJob {
    rx: std::sync::mpsc::Receiver<Checked>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// People checked, and in all (0 until that is known).
    progress: Arc<(std::sync::atomic::AtomicUsize, std::sync::atomic::AtomicUsize)>,
    pub over: bool,
}

/// A person whose set was checked: the doubtful ones, most doubtful first.
pub struct Checked {
    pub id: u32,
    pub doubts: Vec<crate::people::Doubt>,
}

impl CheckJob {
    pub fn progress(&self) -> (usize, usize) {
        let of = std::sync::atomic::Ordering::Relaxed;
        (self.progress.0.load(of), self.progress.1.load(of))
    }

    /// Those checked since this was last asked. `over` says when there are no more to come.
    pub fn poll(&mut self) -> Vec<Checked> {
        let mut found = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(one) => found.push(one),
                Err(e) => {
                    self.over |= e == std::sync::mpsc::TryRecvError::Disconnected;
                    return found;
                }
            }
        }
    }

    /// Stop; what was found so far stays.
    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Drop for CheckJob {
    fn drop(&mut self) {
        self.stop();
    }
}

/// A face to show for a group.
#[derive(Clone)]
pub struct GroupFace {
    pub key: String,
    pub n: u8,
    pub photo: PathBuf,
    pub area: [f32; 4],
}

impl Groups {
    pub fn get(&self, id: u32) -> Option<&Group> {
        self.places.get(&id).map(|&i| &self.list[i])
    }
}

/// The counts of the keywords shown now (and the list's revision they were counted from), and the
/// next ones being counted.
#[derive(Default)]
struct WordsKept {
    shown: Option<(u64, Arc<develop_engine::library::WordCounts>)>,
    job: Option<std::sync::mpsc::Receiver<(u64, develop_engine::library::WordCounts)>>,
    started: Option<Instant>,
}

/// The groups shown now, and the next ones being worked out.
#[derive(Default)]
struct GroupsKept {
    shown: Option<Arc<Groups>>,
    /// The people, how many faces, and the list these were worked out from.
    from: Option<(u64, usize, (usize, bool))>,
    job: Option<std::sync::mpsc::Receiver<Groups>>,
    made: Option<Instant>,
    looked: Option<Instant>,
}

/// Look for changes in the people this often, and while new faces are being found, work the
/// groups out again only this often.
const LOOK_AT_GROUPS: Duration = Duration::from_millis(500);
const GROUPS_WHILE_FINDING: Duration = Duration::from_secs(10);

fn photo_number(photo: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    photo.hash(&mut h);
    h.finish()
}

/// Work out the groups anew: on a thread of its own, with the people and the list each locked
/// only while they are copied from.
fn make_groups(number: u64, people: &Mutex<crate::people::People>, shared: &Mutex<Shared>) -> Option<Groups> {
    use develop_engine::groups;
    let (faces, mut names) = people.lock().ok()?.in_short(photo_number);
    let (mut folders, mut known): (Vec<PathBuf>, HashMap<PathBuf, u32>) = Default::default();
    let mut photos: HashMap<u64, groups::Taken> = HashMap::new();
    let wanted: std::collections::HashSet<u64> = faces.iter().map(|f| f.photo).collect();
    for (photo, p) in shared.lock().ok()?.list.photos() {
        let number = photo_number(photo);
        if !wanted.contains(&number) {
            continue;
        }
        let folder = photo.parent().map(|f| match known.get(f) {
            Some(&i) => i,
            None => {
                let i = folders.len() as u32;
                folders.push(f.to_path_buf());
                known.insert(f.to_path_buf(), i);
                i
            }
        });
        photos.insert(number, groups::Taken { day: groups::day(&p.taken), folder });
    }
    let facts = groups::facts(&faces, &names.keys().copied().collect(), &photos);
    let mut alone = 0;
    let mut list: Vec<Group> = Vec::new();
    for f in facts {
        let name = names.remove(&f.id);
        if name.is_none() && f.photos < 2 {
            alone += 1;
            continue;
        }
        list.push(Group { id: f.id, name, photos: f.photos, days: f.days, first: f.first, last: f.last, largest: f.largest, with: f.with, folders: f.folders, aside: f.aside, best: f.best });
    }
    // Named people with no photo left are still people.
    list.extend(names.into_iter().map(|(id, name)| Group { id, name: Some(name), photos: 0, days: 0, first: None, last: None, largest: 0.0, with: Vec::new(), folders: Vec::new(), aside: false, best: Vec::new() }));
    list.sort_by(|a, b| b.name.is_some().cmp(&a.name.is_some()).then(b.photos.cmp(&a.photos)).then(a.id.cmp(&b.id)));
    let places = list.iter().enumerate().map(|(i, g)| (g.id, i)).collect();
    Some(Groups { number, list, folders, alone, places })
}

pub struct Library {
    folders: Vec<PathBuf>,
    shared: Arc<Mutex<Shared>>,
    /// Where the list is kept. (Locked before `shared` where both are.)
    file: Arc<Mutex<ListFile>>,
    /// Faces and people found in the library's photos.
    pub people: Arc<Mutex<crate::people::People>>,
    /// Each photo's CLIP numbers (content search and keyword suggestions).
    pub pictures: Arc<Mutex<crate::clip::Pictures>>,
    last_pass: Option<Instant>,
    /// Shared libraries: what other computers change, as it happens (see store::watch_changes),
    /// the shared places being watched, and when a change last came in.
    changes: (std::sync::mpsc::Sender<crate::store::Change>, std::sync::mpsc::Receiver<crate::store::Change>),
    watched: Vec<PathBuf>,
    /// Changes to take in, and the thread that is taking some in now.
    waiting: Waiting,
    taking: Option<std::sync::mpsc::Receiver<Waiting>>,
    pub changed_elsewhere: Option<Instant>,
    tags: Mutex<Tags>,
    groups: Mutex<GroupsKept>,
    words: Mutex<WordsKept>,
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

/// At least this long between taking in other computers' changes.
const TAKE_AGAIN: Duration = Duration::from_secs(3);

/// Files that other computers changed, by shared place and kind; None: any of them may have.
type Waiting = HashMap<(PathBuf, String), Option<std::collections::BTreeSet<String>>>;

/// Take in what other computers changed, on a thread of its own: each file is read and compared
/// with nothing locked, and only what is new goes in, in one go. Returns what has to wait, as this
/// computer's own changes are still being written.
fn take_in(waiting: Waiting, people: &Mutex<crate::people::People>, pictures: &Mutex<crate::clip::Pictures>) -> Waiting {
    let mut later = Waiting::new();
    // (Names before faces, so that faces find the people they belong to.)
    let mut all: Vec<_> = waiting.into_iter().collect();
    all.sort_by_key(|((_, kind), _)| kind != "people");
    for ((data, kind), names) in all {
        if kind == crate::strangers::KIND {
            let theirs = crate::strangers::read(&data);
            let _ = people.lock().map(|mut p| p.strangers.take(theirs));
            continue;
        }
        if kind == "content" {
            let Some(known) = pictures.lock().ok().and_then(|p| p.known_files(&data)) else { continue };
            let found = crate::store::changed_since(&known, names.as_ref());
            if !found.is_empty() {
                let _ = pictures.lock().map(|mut p| p.take_changes(&data, found));
            }
            continue;
        }
        let Some(known) = people.lock().ok().and_then(|mut p| p.known_files(&data, &kind)) else {
            later.insert((data, kind), names);
            continue;
        };
        let found = crate::store::changed_since(&known, names.as_ref());
        if !found.is_empty() {
            let _ = people.lock().map(|mut p| p.take_changes(&data, &kind, found));
        }
    }
    later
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

/// A photo as the list has it: what is known, if the photo and its sidecar are unchanged; else
/// read again from them (see `Photo::renewed`).
fn entry_for(known: &Photos, photo: &Path, st: Stamp) -> Photo {
    let mut opened = false;
    let mut p = Photo::renewed(known.photos().get(photo), st, || crate::settings::read_tags(photo), || {
        opened = true;
        crate::filmstrip::capture_date(photo)
    });
    p.raw = develop_engine::files::is_raw(photo);
    if opened {
        // Camera and lens while the photo is being read anyway.
        let i = std::panic::catch_unwind(|| develop_engine::files::shot_info(photo)).ok().flatten().unwrap_or_default();
        p.set_shot(i.make.as_deref().unwrap_or(""), i.model.as_deref().unwrap_or(""), i.lens_model.as_deref().unwrap_or(""));
    }
    p
}

/// Write what changed in the list to its file.
fn save_list(file: &Mutex<ListFile>, shared: &Mutex<Shared>) {
    let Ok(mut file) = file.lock() else { return };
    let changes = shared.lock().map(|mut s| s.list.changes()).unwrap_or_default();
    if !changes.is_empty() && file.write(&changes).is_err() {
        // (The disk is full, say: all of it another time.)
        if let Ok(mut s) = shared.lock() {
            s.list.touch_all();
        }
    }
}

fn seconds(t: std::io::Result<SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// What an entry depends on: the photo file and its sidecar.
fn stamp(photo: &Path) -> Stamp {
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

/// Open the list's file and read it. The one from before 0.6.6 is taken over.
fn open_list() -> (ListFile, Photos) {
    let Some(dir) = crate::settings::settings_dir() else { return (ListFile::in_memory(), Photos::default()) };
    let _ = std::fs::create_dir_all(&dir);
    let mut file = ListFile::open(&dir.join("library.db"));
    let mut list: Photos = file.read().unwrap_or_default();
    let before = dir.join("library-index.tsv");
    if let Ok(text) = std::fs::read_to_string(&before) {
        if list.photos().is_empty() {
            list = Photos::read(&text);
        }
        if file.write(&list.changes()).is_err() {
            list.touch_all();
        } else if file.kept() {
            let _ = std::fs::remove_file(before);
        }
    }
    if let Some(d) = file.note("clock").and_then(|d| d.parse().ok()) {
        develop_engine::clock::set_difference(d);
    }
    (file, list)
}

/// Each photo in the library's own index, with the size and time of its file.
pub fn index_stamps() -> Vec<(PathBuf, u64, u64)> {
    open_list().1.photos().iter().map(|(p, e)| (p.clone(), e.stamp.0, e.stamp.1)).collect()
}

/// The content key of each photo in the library's own index (see people::key), with where it was.
pub fn index_paths() -> HashMap<String, PathBuf> {
    index_stamps().into_iter().filter_map(|(path, size, _)| Some((format!("{}|{size}", path.file_name()?.to_string_lossy()), path))).collect()
}

/// A photo found in a library folder, with what its folder's listing says about it and its
/// sidecar: its content key (see people::key) and its stamp (see `stamp`).
struct Listed {
    path: PathBuf,
    key: String,
    stamp: Stamp,
}

/// Every photo in `start` and the folders inside (see develop-engine's folders.rs), with the
/// folders' dates; the folders that could not be read go into `failed`.
fn photos_under(start: Vec<PathBuf>, dates: &mut Dates<PathBuf>, only_new: bool, failed: &mut Vec<PathBuf>) -> Vec<Listed> {
    let mut out = Vec::new();
    failed.extend(folders::walk(start, &|f: &PathBuf| f.clone(), &|f, name| Some(f.join(name)), dates, only_new, &mut |folder, photos| {
        out.extend(photos.into_iter().map(|p| {
            let time = p.changed / 1000;
            Listed { key: crate::people::key_of(&p.name, p.size, time), stamp: (p.size, time, p.beside / 1000), path: folder.join(&p.name) }
        }));
    }));
    out
}

/// Add what is known of the photos in folders that could not be read to a new list: they are not
/// gone, their drive is off or asleep.
fn keep_unreachable(fresh: &mut HashMap<PathBuf, Photo>, list: &Photos, unreachable: &[PathBuf]) {
    if unreachable.is_empty() {
        return;
    }
    for (path, photo) in list.photos().iter().filter(|(p, _)| unreachable.iter().any(|u| p.starts_with(u))) {
        fresh.entry(path.clone()).or_insert_with(|| photo.clone());
    }
}

/// Look at the folders that changed since they were listed: photos just added are in the list at
/// once, before the pass that finds their faces. Whether anything was different.
fn catch_up(shared: &Mutex<Shared>) -> bool {
    let dates = shared.lock().map(|s| s.dates.clone()).unwrap_or_default();
    look_in(shared, folders::changed(&dates, &|f: &PathBuf| f.clone()))
}

/// Look at these folders, and new ones inside them, now.
fn look_in(shared: &Mutex<Shared>, changed: Vec<PathBuf>) -> bool {
    if changed.is_empty() {
        return false;
    }
    let mut dates = shared.lock().map(|s| s.dates.clone()).unwrap_or_default();
    let (mut looked, before) = (changed.clone(), dates.len());
    let found = photos_under(changed, &mut dates, true, &mut Vec::new());
    if dates.len() > before {
        looked.extend(found.iter().filter_map(|l| l.path.parent().map(Path::to_path_buf)));
    }
    let looked: std::collections::HashSet<PathBuf> = looked.into_iter().filter(|f| dates.contains_key(f)).collect();
    let mut different = false;
    let mut present = std::collections::HashSet::new();
    for l in found {
        let known = shared.lock().ok().and_then(|s| s.list.photos().get(&l.path).cloned());
        if known.as_ref().is_none_or(|k| k.stamp != l.stamp) {
            let one = Photos::of(known.map(|k| (l.path.clone(), k)));
            let photo = entry_for(&one, &l.path, l.stamp);
            if let Ok(mut s) = shared.lock() {
                s.list.put(l.path.clone(), photo);
                s.noted.insert(l.path.clone());
                s.tell(&l.path);
                different = true;
            }
        }
        present.insert(l.path);
    }
    if let Ok(mut s) = shared.lock() {
        let gone: Vec<PathBuf> = s.list.photos().keys().filter(|p| p.parent().is_some_and(|f| looked.contains(f)) && !present.contains(*p)).cloned().collect();
        for p in gone {
            s.list.take(&p);
            s.tell(&p);
            s.noted.insert(p);
            different = true;
        }
        s.dates.extend(dates);
        s.revision += different as u64;
    }
    different
}

/// The library in the window, for what comes from Develop server and goes to it.
#[derive(Clone)]
pub struct ServerList {
    shared: Arc<Mutex<Shared>>,
    file: Arc<Mutex<ListFile>>,
    pictures: Arc<Mutex<crate::clip::Pictures>>,
}

static SERVER_LIST: Mutex<Option<ServerList>> = Mutex::new(None);


impl ServerList {
    pub fn current() -> Option<ServerList> {
        SERVER_LIST.lock().ok()?.clone()
    }

    /// How far this computer is with the list of `server` (the library and the folders of it that
    /// are here: with others it begins again).
    pub fn at(&self, server: &str) -> String {
        let Ok(file) = self.file.lock() else { return String::new() };
        if file.note("server").as_deref() == Some(server) { file.note("at").unwrap_or_default() } else { String::new() }
    }

    /// Take in a page of the server's list. `here`: where a photo on the server is on this
    /// computer. Gives the photos the server hasn't read itself yet.
    pub fn take(&self, server: &str, page: &Page, here: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<(PathBuf, String)> {
        let clock = develop_engine::clock::server_says(page.now);
        let mut unread = Vec::new();
        let mut look: std::collections::HashSet<PathBuf> = Default::default();
        // Automatic keywords taken off here that the server doesn't know of yet stay off.
        let refused = self.file.lock().map(|f| f.refused()).unwrap_or_default();
        // (A thousand at a time, so the window never waits long for the list.)
        for part in page.changes.chunks(1000) {
            let Ok(mut s) = self.shared.lock() else { return unread };
            let mut different = false;
            for change in part {
                match change {
                    Change::Photo(rel, theirs) => {
                        let Some(path) = here(rel) else { continue };
                        let mut theirs = develop_engine::list_file::without(theirs, refused.get(&path.display().to_string()));
                        // Times are in seconds here.
                        (theirs.stamp.1, theirs.stamp.2) = (theirs.stamp.1 / 1000, theirs.stamp.2 / 1000);
                        if !theirs.shot_read {
                            unread.push((path.clone(), rel.clone()));
                        }
                        // One just taken away here stays away.
                        if !s.list.photos().contains_key(&path) && s.noted.contains(&path) {
                            continue;
                        }
                        if let Some(p) = Photo::with_server(s.list.photos().get(&path), &theirs) {
                            if s.indexing {
                                s.noted.insert(path.clone());
                            }
                            s.list.put(path, p);
                            different = true;
                        }
                    }
                    // Gone, or no longer shown to phones: looked at here to know which.
                    Change::Gone(rel) => look.extend(here(rel).filter(|p| s.list.photos().contains_key(p)).and_then(|p| p.parent().map(Path::to_path_buf))),
                }
            }
            s.revision += different as u64;
        }
        look_in(&self.shared, look.into_iter().filter(|f| f.is_dir()).collect());
        save_list(&self.file, &self.shared);
        if let Ok(mut file) = self.file.lock() {
            // (Last: a page that was only half taken in comes again.)
            let _ = file.set_note("server", server).and_then(|()| file.set_note("at", &page.at)).and_then(|()| file.set_note("clock", &clock.to_string()));
        }
        unread
    }

    pub fn revision(&self) -> u64 {
        crate::freeze::lock(&self.shared, "the library index").map(|s| s.revision).unwrap_or(0)
    }

    /// The automatic keywords of those of these photos that have some.
    pub fn automatic_words<'a>(&self, photos: impl Iterator<Item = &'a Path>) -> HashMap<PathBuf, Vec<String>> {
        let Ok(s) = crate::freeze::lock(&self.shared, "the library index") else { return HashMap::new() };
        let words = |p: &Path| s.list.photos().get(p).filter(|x| !x.automatic.is_empty()).map(|x| x.automatic.iter().map(|a| a.word.clone()).collect());
        photos.filter_map(|p| Some((p.to_path_buf(), words(p)?))).collect()
    }

    /// The automatic keywords taken off photos here that the server is to be told of, by where the
    /// photo is on this computer.
    pub fn refused(&self) -> HashMap<String, Vec<String>> {
        self.file.lock().map(|f| f.refused()).unwrap_or_default()
    }

    pub fn refused_sent(&self, sent: &HashMap<String, Vec<String>>) {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.refused_sent(sent);
        }
    }

    /// The numbers this computer has of these photos, looked at for searching by description
    /// (empty for one that can't be opened, none for one not looked at yet). By name, size and
    /// date.
    pub fn numbers(&self, photos: &[(String, u64, u64)]) -> Vec<Option<Vec<f32>>> {
        let Ok(pictures) = self.pictures.lock() else { return vec![None; photos.len()] };
        photos
            .iter()
            .map(|(name, size, changed)| {
                let key = crate::people::key_of(name, *size, *changed);
                pictures.get(&key).cloned().or_else(|| pictures.is_unreadable(&key).then(Vec::new))
            })
            .collect()
    }

    /// Folders where something changed on this computer since this was last asked.
    pub fn news(&self) -> Vec<PathBuf> {
        self.shared.lock().map(|mut s| std::mem::take(&mut s.news)).unwrap_or_default().into_iter().collect()
    }

    /// What this computer has read of a photo.
    pub fn read_here(&self, photo: &Path) -> Option<Photo> {
        self.shared.lock().ok()?.list.photos().get(photo).filter(|p| p.shot_read && p.stamp.1 > 0).cloned()
    }
}

/// How long a search waits for photos just added; past that they come when they are read.
const WAIT_FOR_NEW: Duration = Duration::from_secs(1);

pub use develop_engine::library::pick;
pub use develop_engine::search::{has_all, terms, Term};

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
        // (Words asked for: without any, stars alone are not a search here.)
        let terms = terms(query);
        let asked = Asked { words: query.to_owned(), stars: min_stars, oldest_first: true, ..Default::default() };
        let hits = if terms.is_empty() { Vec::new() } else { s.list.find(&asked, &HashMap::new(), &|_| true) };
        // A search for people ("Talia Jane": every word part of someone's name) shows only the
        // photos with all of them, without photos that merely look like the words.
        found.people_only = !hits.is_empty()
            && terms.iter().all(|t| {
                hits.iter().filter_map(|(p, _)| s.list.photos().get(p)).any(|e| {
                    e.people.iter().any(|p| {
                        let p = p.to_lowercase();
                        match t {
                            Term::Exact(phrase) => p == *phrase,
                            Term::Word(w) => has_word(&p, w),
                        }
                    })
                })
            });
        found.photos = hits.iter().map(|(p, _)| p.clone()).collect();
        found.dates = hits.into_iter().filter(|(_, taken)| !taken.is_empty()).collect();
        if min_stars > 0 {
            too_few_stars = s.list.photos().iter().filter(|(_, e)| e.rating < min_stars).map(|(p, _)| p.clone()).collect();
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
                let Some(e) = s.list.photos().get(&p) else { continue };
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
        Self { folders: Vec::new(), shared: Default::default(), file: Arc::new(Mutex::new(ListFile::in_memory())), people: Default::default(), pictures: Default::default(), last_pass: None, changes: std::sync::mpsc::channel(), watched: Vec::new(), waiting: Default::default(), taking: None, changed_elsewhere: None, tags: Default::default(), groups: Default::default(), words: Default::default(), loaded: Vec::new(), work: None, stop: Default::default(), looking: None, looked: None, sorted: 0 }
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
        let (file, list) = open_list();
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
        Self { folders, shared: Arc::new(Mutex::new(Shared { list, ..Default::default() })), file: Arc::new(Mutex::new(file)), people: Arc::new(Mutex::new(people)), pictures: Arc::new(Mutex::new(pictures)), last_pass: None, changes: std::sync::mpsc::channel(), watched: Vec::new(), waiting: Default::default(), taking: None, changed_elsewhere: None, tags: Default::default(), groups: Default::default(), words: Default::default(), loaded, work, stop: Default::default(), looking: None, looked: None, sorted }
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// This is the library in the window: what Develop server knows goes into it.
    pub fn follow_server(&self) {
        if let Ok(mut current) = SERVER_LIST.lock() {
            *current = Some(ServerList { shared: self.shared.clone(), file: self.file.clone(), pictures: self.pictures.clone() });
        }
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
        s.list.photos().iter().filter(|(p, e)| p.parent() == Some(dir) && !e.taken.is_empty()).map(|(p, e)| (p.clone(), e.taken.clone())).collect()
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
            let moved: Vec<PathBuf> = s.list.photos().keys().filter(|p| crate::mover::relocated(p, from, to).is_some()).cloned().collect();
            for old in moved {
                if let (Some(e), Some(new)) = (s.list.take(&old), crate::mover::relocated(&old, from, to)) {
                    s.tell(&old);
                    s.tell(&new);
                    s.list.put(new, e);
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
        // Shared libraries that moved: those this computer stopped sharing stay so, and the others
        // are used from their new place at once, so nothing changed from now on is only kept here.
        for old in crate::store::not_shared_here() {
            if let Some(new) = crate::mover::relocated(&old, from, to) {
                crate::store::set_not_shared_here(&old, false);
                crate::store::set_not_shared_here(&new, true);
            }
        }
        let join: Vec<PathBuf> = self.folders.iter().filter(|f| crate::mover::relocated(f, to, to).is_some() && crate::store::shared_here(f) && !self.is_shared(f)).cloned().collect();
        if join.is_empty() {
            self.reindex(ctx);
        } else {
            self.work.get_or_insert_with(Work::default).join.extend(join);
            ctx.request_repaint();
        }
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
        let s = crate::freeze::lock(&self.shared, "the library index").map(|s| (s.indexing, s.seen, s.found, s.list.photos().len()));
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
        let file = self.file.clone();
        let (shared, folders, ctx, people, pictures) = (self.shared.clone(), self.folders.clone(), ctx.clone(), self.people.clone(), self.pictures.clone());
        let use_clip = crate::clip::available();
        let stop = self.stop.clone();
        std::thread::spawn(move || {
            // Folders that could not be read (a network drive asleep, a disk unplugged): their
            // photos are kept as they are, not forgotten.
            let mut unreachable = Vec::new();
            let t = Instant::now();
            if let Ok(mut s) = shared.lock() {
                s.noted.clear();
            }
            let mut dates = Dates::new();
            let photos = photos_under(folders, &mut dates, false, &mut unreachable);
            if let Ok(mut s) = shared.lock() {
                s.dates = dates;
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
            let known: Arc<Photos> = Arc::new(shared.lock().map(|s| s.list.clone()).unwrap_or_default());
            let mut fresh: HashMap<PathBuf, Photo> = HashMap::with_capacity(photos.len());
            let mut keys = std::collections::HashSet::new();
            // In a shared library, a folder is read by one computer at a time (see store::claim).
            let places = crate::store::places();
            let mut claims: HashMap<PathBuf, (bool, Instant)> = HashMap::new();
            // Read ahead on the spare processor threads, in order and a few photos ahead of the
            // faces and search work below (which runs one photo at a time, on the graphics card
            // where it can): each photo's index entry, and the preview of each photo to be read.
            // A photo in a shared library's folder has its preview read below as before, once
            // this computer holds the folder, so no preview is read for another computer's.
            let jobs: Vec<(PathBuf, Stamp, bool)> = photos
                .iter()
                .zip(faces_known.iter().zip(&clip_known))
                .map(|(l, (f, c))| {
                    let dir = l.path.parent().unwrap_or(Path::new(""));
                    let preview = !(*f && *c) && !places[crate::store::place_of(&places, dir)].shared();
                    (l.path.clone(), l.stamp, preview)
                })
                .collect();
            let known_ahead = known.clone();
            let mut ahead = crate::workers::Ahead::new(jobs, develop_engine::threads::available(), move |(photo, st, preview): (PathBuf, Stamp, bool)| {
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
                    for (path, photo) in fresh {
                        if !s.noted.contains(&path) {
                            s.list.put(path, photo);
                        }
                    }
                    s.revision += 1;
                    s.indexing = false;
                }
                save_list(&file, &shared);
                ctx.request_repaint();
                return;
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
                for p in std::mem::take(&mut s.noted) {
                    match s.list.photos().get(&p) {
                        Some(newer) => fresh.insert(p, newer.clone()),
                        None => fresh.remove(&p),
                    };
                }
                keep_unreachable(&mut fresh, &s.list, &unreachable);
                s.list.replace(fresh);
                let changed: Vec<PathBuf> = s.list.changed().iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
                s.news.extend(changed);
                s.revision += 1;
                s.indexing = false;
                s.names_due = due;
            }
            save_list(&file, &shared);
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
        while let Ok(change) = self.changes.1.try_recv() {
            match change {
                crate::store::Change::File(data, kind, name) => {
                    if let Some(names) = self.waiting.entry((data, kind)).or_insert_with(|| Some(Default::default())) {
                        names.insert(name);
                    }
                }
                crate::store::Change::All(data) => {
                    for kind in ["people", "faces", "content", crate::strangers::KIND] {
                        self.waiting.insert((data.clone(), kind.to_owned()), None);
                    }
                }
            }
        }
        if let Some(rx) = &self.taking {
            match rx.try_recv() {
                Ok(later) => {
                    self.taking = None;
                    for (what, names) in later {
                        match (self.waiting.entry(what).or_insert_with(|| Some(Default::default())), names) {
                            (Some(have), Some(names)) => have.extend(names),
                            (all, _) => *all = None,
                        }
                    }
                    self.changed_elsewhere = Some(Instant::now());
                    ctx.request_repaint();
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.taking = None,
                Err(_) => {}
            }
        }
        // (A few seconds apart, so that many small changes come in together.)
        if self.taking.is_none() && !self.waiting.is_empty() && !saving_held() {
            if self.changed_elsewhere.is_some_and(|t| t.elapsed() < TAKE_AGAIN) {
                ctx.request_repaint_after(TAKE_AGAIN);
            } else {
                let (tx, rx) = std::sync::mpsc::channel();
                let (waiting, people, pictures, ctx) = (std::mem::take(&mut self.waiting), self.people.clone(), self.pictures.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(take_in(waiting, &people, &pictures));
                    ctx.request_repaint();
                });
                self.taking = Some(rx);
            }
        }
        if !self.status().0 && self.shared.lock().is_ok_and(|mut s| std::mem::take(&mut s.pass_due)) {
            self.last_pass = None;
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
            let mut entry = s.list.photos().get(photo).cloned().unwrap_or_else(|| Photo {
                taken: crate::filmstrip::capture_date(photo),
                raw: develop_engine::files::is_raw(photo),
                ..Default::default()
            });
            entry.rating = rating;
            entry.keywords = keywords.to_vec();
            entry.people = people.to_vec();
            entry.stamp = (0, 0, 0); // read it again on the next pass
            s.list.put(photo.to_path_buf(), entry);
            s.noted.insert(photo.to_path_buf());
            s.tell(photo);
            s.revision += 1;
        }
    }

    /// Note the keywords of many photos at once (what else is known of them as it was).
    pub fn note_keywords<'a>(&self, photos: impl Iterator<Item = (&'a PathBuf, &'a Vec<String>)>) {
        let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") else { return };
        for (photo, words) in photos {
            let changed = s.list.change(photo, |entry| {
                entry.keywords = words.clone();
                entry.stamp = (0, 0, 0); // read it again on the next pass
            });
            if changed {
                s.noted.insert(photo.clone());
                s.tell(photo);
                s.revision += 1;
            }
        }
    }

    /// Lists the photos with a keyword, oldest first, from any thread.
    pub fn photos_finder(&self) -> impl Fn(&develop_engine::library::WordPhotos) -> Vec<PathBuf> + Send + 'static {
        let shared = self.shared.clone();
        move |which| shared.lock().map(|s| develop_engine::library::photos_with(&s.list, which)).unwrap_or_default()
    }

    /// The photos with a keyword, oldest first, found in the background.
    pub fn word_photos(&self, which: develop_engine::library::WordPhotos, ctx: &egui::Context) -> std::sync::mpsc::Receiver<Vec<PathBuf>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (find, ctx) = (self.photos_finder(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(find(&which));
            ctx.request_repaint();
        });
        rx
    }

    /// The library's keywords with their counts, and a number that changes with them; None until
    /// they were counted once. To be asked on every frame they are shown: they are counted again
    /// in the background when something changed, and the last counts stay until then.
    pub fn word_counts(&self, ctx: &egui::Context) -> Option<(u64, Arc<develop_engine::library::WordCounts>)> {
        let mut kept = self.words.lock().ok()?;
        match kept.job.as_ref().map(|j| j.try_recv()) {
            Some(Ok((revision, counts))) => {
                kept.shown = Some((revision, Arc::new(counts)));
                kept.job = None;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => kept.job = None,
            _ => {}
        }
        let rested = kept.started.map_or(true, |t| t.elapsed() >= Duration::from_secs(1));
        let now = self.shared.try_lock().ok().map(|s| s.revision);
        if kept.job.is_none() && rested && now.is_some_and(|now| kept.shown.as_ref().map_or(true, |s| s.0 != now)) {
            kept.started = Some(Instant::now());
            let (tx, rx) = std::sync::mpsc::channel();
            let (shared, ctx) = (self.shared.clone(), ctx.clone());
            std::thread::spawn(move || {
                if let Ok(s) = shared.lock() {
                    let _ = tx.send((s.revision, develop_engine::library::word_counts(&s.list)));
                }
                ctx.request_repaint();
            });
            kept.job = Some(rx);
        }
        ctx.request_repaint_after(Duration::from_secs(1));
        kept.shown.clone()
    }

    #[cfg(test)]
    pub fn with_photos(photos: impl IntoIterator<Item = (PathBuf, Photo)>) -> Library {
        let library = Library::empty();
        library.shared.lock().unwrap().list = Photos::of(photos);
        library
    }

    /// Goes up when something in the list changes.
    pub fn revision(&self) -> u64 {
        crate::freeze::lock(&self.shared, "the library index").map(|s| s.revision).unwrap_or(0)
    }

    /// The automatic keywords of a photo (see Develop server), without those among its own.
    pub fn automatic(&self, photo: &Path) -> Vec<develop_engine::library::Automatic> {
        self.automatic_of(std::slice::from_ref(&photo.to_path_buf())).pop().unwrap_or_default()
    }

    pub fn automatic_of(&self, photos: &[PathBuf]) -> Vec<Vec<develop_engine::library::Automatic>> {
        let Ok(s) = crate::freeze::lock(&self.shared, "the library index") else { return Vec::new() };
        let of = |p: &Photo| develop_engine::library::besides(&p.automatic, &p.keywords).cloned().collect();
        photos.iter().map(|p| s.list.photos().get(p).map(of).unwrap_or_default()).collect()
    }

    /// Take an automatic keyword off these photos for good, where they have it. Develop server is
    /// told when it can be.
    pub fn refuse(&self, photos: &[PathBuf], word: &str) {
        let mut off = Vec::new();
        if let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") {
            for p in photos {
                if s.list.photos().get(p).is_some_and(|x| x.automatic.iter().any(|a| a.word.eq_ignore_ascii_case(word))) {
                    s.list.change(p, |x| x.automatic.retain(|a| !a.word.eq_ignore_ascii_case(word)));
                    off.push(p.display().to_string());
                }
            }
            s.revision += !off.is_empty() as u64;
        }
        if !off.is_empty() {
            // (The list's file may be busy for a moment, and the window doesn't wait for it.)
            let (file, word) = (self.file.clone(), word.to_owned());
            std::thread::spawn(move || {
                if let Ok(mut file) = file.lock() {
                    off.iter().for_each(|p| drop(file.refuse(p, &word)));
                }
            });
        }
    }

    /// Note the names of the people in a photo in the index (its other tags as they were).
    pub fn note_people(&self, photo: &Path, people: &[String]) {
        if let Ok(mut s) = crate::freeze::lock(&self.shared, "the library index") {
            let changed = s.list.change(&photo.to_path_buf(), |entry| {
                entry.people = people.to_vec();
                entry.stamp = (0, 0, 0); // read it again on the next pass
            });
            if changed {
                s.noted.insert(photo.to_path_buf());
                s.tell(photo);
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
        develop_engine::library::suggestions(&list, query)
    }

    /// Everyone found, with the facts about them; None until they were worked out once. To be asked
    /// on every frame they are shown: when the people changed, they are worked out again in the
    /// background, and the last ones stay until then.
    pub fn groups(&self, ctx: &egui::Context) -> Option<Arc<Groups>> {
        let mut kept = self.groups.lock().ok()?;
        match kept.job.as_ref().map(|j| j.try_recv()) {
            Some(Ok(groups)) => {
                kept.shown = Some(Arc::new(groups));
                kept.made = Some(Instant::now());
                kept.job = None;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                kept.job = None;
                kept.from = None;
            }
            _ => {}
        }
        if kept.job.is_none() && kept.looked.map_or(true, |t| t.elapsed() >= LOOK_AT_GROUPS) {
            kept.looked = Some(Instant::now());
            // (When either is busy, the next look will do.)
            let now = self.people.try_lock().ok().map(|p| (p.generation() ^ p.strangers.version.rotate_right(20), p.faces.len())).zip(self.shared.try_lock().ok().map(|s| (s.list.photos().len(), s.indexing)));
            let due = now.filter(|&((people, faces), list)| match kept.from {
                Some(from) if from == (people, faces, list) => false,
                Some((_, before, _)) if faces > before => kept.made.map_or(true, |t| t.elapsed() >= GROUPS_WHILE_FINDING),
                _ => true,
            });
            if let Some(((generation, faces), list)) = due {
                kept.from = Some((generation, faces, list));
                let number = kept.shown.as_ref().map_or(0, |g| g.number) + 1;
                let (tx, rx) = std::sync::mpsc::channel();
                let (people, shared, ctx) = (self.people.clone(), self.shared.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let t = Instant::now();
                    if let Some(groups) = make_groups(number, &people, &shared) {
                        crate::timing(&format!("groups: {}", groups.list.len()), t);
                        let _ = tx.send(groups);
                    }
                    ctx.request_repaint();
                });
                kept.job = Some(rx);
            }
        }
        ctx.request_repaint_after(LOOK_AT_GROUPS * 2);
        kept.shown.clone()
    }

    /// Change something about the people (name groups, move photos, take that back) without the
    /// window waiting. Changes are made one after another, in the order they were asked for, and
    /// saved. `act` answers with what the caller wants back and the photos whose people changed;
    /// back come the first, and those photos with the names that are in each now (for their edit
    /// files).
    pub fn change_people<T: Send + 'static>(&self, act: impl FnOnce(&mut crate::people::People) -> (T, Vec<PathBuf>) + Send + 'static, ctx: &egui::Context) -> std::sync::mpsc::Receiver<(T, Vec<(PathBuf, Vec<String>)>)> {
        use std::sync::atomic::Ordering::AcqRel;
        type Act = Box<dyn FnOnce() + Send>;
        static QUEUE: std::sync::OnceLock<std::sync::mpsc::Sender<Act>> = std::sync::OnceLock::new();
        let queue = QUEUE.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Act>();
            std::thread::spawn(move || {
                for act in rx {
                    // (One that fails doesn't take the others with it.)
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(act));
                    crate::people::CHANGES.fetch_sub(1, AcqRel);
                }
            });
            tx
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let (people, ctx) = (self.people.clone(), ctx.clone());
        crate::people::CHANGES.fetch_add(1, AcqRel);
        let sent = queue.send(Box::new(move || {
            let mut p = people.lock().unwrap_or_else(|e| e.into_inner());
            let (done, touched) = act(&mut p);
            let names = p.names_for(&touched);
            let _ = tx.send((done, names));
            // The last of those asked for together saves for all of them.
            if crate::people::CHANGES.load(std::sync::atomic::Ordering::Acquire) == 1 {
                p.save();
            }
            drop(p);
            ctx.request_repaint();
        }));
        if sent.is_err() {
            crate::people::CHANGES.fetch_sub(1, AcqRel);
        }
        rx
    }

    /// Sets of groups that may each be one person, among `ids` (those shown). Only suggestions.
    pub fn look_alikes(&self, ids: std::collections::HashSet<u32>, ctx: &egui::Context) -> std::sync::mpsc::Receiver<Vec<Vec<u32>>> {
        self.about_groups(ids, false, |all| develop_engine::alike::sets(&all, LOOK_ALIKE), ctx)
    }

    /// For each of these groups without a name, the named person it is most like, if any, and how
    /// much (0..1).
    pub fn most_like(&self, ids: std::collections::HashSet<u32>, ctx: &egui::Context) -> std::sync::mpsc::Receiver<HashMap<u32, (u32, f32)>> {
        self.about_groups(ids, true, |all| develop_engine::alike::most_like(&all, crate::faces::MAYBE_SAME_PERSON), ctx)
    }

    fn about_groups<T: Send + 'static>(&self, ids: std::collections::HashSet<u32>, named: bool, ask: impl FnOnce(Vec<develop_engine::alike::One>) -> T + Send + 'static, ctx: &egui::Context) -> std::sync::mpsc::Receiver<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        let (people, ctx) = (self.people.clone(), ctx.clone());
        std::thread::spawn(move || {
            // (Copied out, so that the window can have the people while this is worked out.)
            let copied = people.lock().map(|p| p.with_groups(&ids, named, |all| all.into_iter().map(|o| (o.id, o.named, o.centre.to_vec(), o.photos, o.not)).collect::<Vec<_>>(), photo_number));
            if let Ok(mut copied) = copied {
                let all = copied.iter_mut().map(|(id, named, centre, photos, not)| develop_engine::alike::One { id: *id, named: *named, centre, photos: std::mem::take(photos), not: std::mem::take(not) }).collect();
                let _ = tx.send(ask(all));
            }
            ctx.request_repaint();
        });
        rx
    }

    /// Check the set of everyone with a name, those with most photos first.
    pub fn check_everyone(&self, ctx: &egui::Context) -> CheckJob {
        let (tx, rx) = std::sync::mpsc::channel();
        let job = CheckJob { rx, stop: Default::default(), progress: Default::default(), over: false };
        let (people, stop, progress, ctx) = (self.people.clone(), job.stop.clone(), job.progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            use std::sync::atomic::Ordering::Relaxed;
            let Ok(input) = people.lock().map(|p| p.recheck_everyone()) else { return };
            progress.1.store(input.ids().len(), Relaxed);
            // (Threads of its own, below the window's: this can take minutes.)
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1).max(1));
            let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(threads).start_handler(|_| crate::workers::lower_priority()).build() else { return };
            for &id in input.ids() {
                let doubts = pool.install(|| input.check(id, &stop));
                // (Stopped halfway through a set: that one wasn't checked.)
                if stop.load(Relaxed) || tx.send(Checked { id, doubts }).is_err() {
                    break;
                }
                progress.0.fetch_add(1, Relaxed);
                ctx.request_repaint();
            }
            drop(tx);
            ctx.request_repaint();
        });
        job
    }

    /// The best faces of a group, each from another photo: for the groups that are in view. None
    /// while the people are busy: ask again on the next frame.
    pub fn group_faces(&self, groups: &Groups, id: u32) -> Option<Vec<GroupFace>> {
        let Some(group) = groups.get(id) else { return Some(Vec::new()) };
        let p = self.people.try_lock().ok()?;
        // (One that was moved or taken away since isn't theirs any more.)
        let theirs = group.best.iter().filter_map(|&i| p.faces.get(i as usize)).filter(|f| f.person == id);
        Some(theirs.map(|f| GroupFace { key: f.key.clone(), n: f.n, photo: f.photo.clone(), area: f.area }).collect())
    }

    /// People's names the app should write into photos' `.dvlp` files (taken once).
    pub fn take_names_due(&self) -> Vec<(PathBuf, Vec<String>)> {
        crate::freeze::lock(&self.shared, "the library index").map(|mut s| std::mem::take(&mut s.names_due)).unwrap_or_default()
    }

    /// The photos showing a person, oldest first (from the index's capture dates).
    pub fn photos_of(&self, id: u32) -> Vec<PathBuf> {
        let photos = crate::freeze::lock(&self.people, "the people data").map(|p| p.photos_of(id)).unwrap_or_default();
        let Ok(s) = crate::freeze::lock(&self.shared, "the library index") else { return photos };
        let mut dated: Vec<(String, PathBuf)> = photos.into_iter().map(|p| (s.list.photos().get(&p).map(|e| e.taken.clone()).unwrap_or_default(), p)).collect();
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
            // Photos just added are looked at first, but a drive that sleeps, or many new photos,
            // must not hold the answer up.
            if shared.lock().is_ok_and(|mut s| !std::mem::replace(&mut s.catching_up, true)) {
                let (done, wait) = std::sync::mpsc::channel::<()>();
                let (shared, ctx) = (shared.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let different = catch_up(&shared);
                    if let Ok(mut s) = shared.lock() {
                        s.catching_up = false;
                        s.pass_due |= different;
                        // Nobody waits any more (told and noted together, so none is missed).
                        s.late |= done.send(()).is_err() && different;
                    }
                    ctx.request_repaint();
                });
                let _ = wait.recv_timeout(WAIT_FOR_NEW);
            }
            let _ = tx.send(search_in(&shared, &pictures, &query, min_stars));
            ctx.request_repaint();
        });
        rx
    }

    /// Whether photos were found too late for the last search, so it is to be done again.
    pub fn take_late(&self) -> bool {
        self.shared.lock().is_ok_and(|mut s| std::mem::take(&mut s.late))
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
        let all: Vec<(PathBuf, Stamp)> = s.list.photos().iter().map(|(path, e)| (path.clone(), e.stamp)).collect();
        for (path, known) in all {
            let st = stamp(&path);
            if st != known {
                s.list.change(&path, |e| {
                    e.set_words(crate::settings::read_tags(&path));
                    e.stamp = st;
                });
            }
        }
    }
}

/// Every name and keyword in the index, with its number of photos (most first).
fn count_tags(shared: &Mutex<Shared>) -> (u64, Vec<Tag>) {
    let Ok(s) = shared.lock() else { return (0, Vec::new()) };
    let (revision, choices) = (s.revision, s.list.choices(&HashMap::new(), &|_| true));
    drop(s);
    (revision, choices.names())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a library with just this photo finds it.
    fn matches(query: &str, e: &(PathBuf, Photo)) -> bool {
        let shared = Mutex::new(Shared { list: Photos::of([e.clone()]), ..Default::default() });
        let s = shared.lock().unwrap();
        !s.list.find(&Asked { words: query.into(), ..Default::default() }, &HashMap::new(), &|_| true).is_empty()
    }

    fn entry(path: &str, keywords: &[&str], people: &[&str]) -> (PathBuf, Photo) {
        (PathBuf::from(path), Photo { keywords: keywords.iter().map(|s| s.to_string()).collect(), people: people.iter().map(|s| s.to_string()).collect(), ..Default::default() })
    }

    /// How long the Tag page's lists take in a big library, and how often look-alikes are right:
    /// DEVELOP_BIG names a copy of a shared library's folder.
    #[test]
    fn people_are_changed_in_the_order_asked() {
        let library = Library::empty();
        let ctx = egui::Context::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let all: Vec<_> = (0..50).map(|i| { let tx = tx.clone(); library.change_people(move |_| { tx.send(i).unwrap(); (i, Vec::new()) }, &ctx) }).collect();
        assert_eq!(all.into_iter().map(|r| r.recv().unwrap().0).collect::<Vec<_>>(), (0..50).collect::<Vec<_>>());
        assert_eq!(rx.try_iter().collect::<Vec<i32>>(), (0..50).collect::<Vec<_>>());
    }

    #[test]
    #[ignore]
    fn time_the_groups_of_a_big_library() {
        use develop_engine::alike;
        let top = PathBuf::from(std::env::var_os("DEVELOP_BIG").unwrap());
        let place = crate::store::Place { data: top.join(crate::store::SHARED_DIR), photos: Some(top) };
        let library = Library::empty();
        *library.people.lock().unwrap() = crate::people::People::read_from(&place);
        let time = |what: String, t: Instant| println!("{:>8.0} ms  {what}", t.elapsed().as_secs_f64() * 1000.0);
        {
            // The dates are not in the copy: the time of each photo's file stands in.
            let p = library.people.lock().unwrap();
            let day = |key: &str| key.rsplit_once("|t").and_then(|(_, t)| t.parse::<u64>().ok()).map(|t| { let d = t / 86_400; format!("{:04}:{:02}:{:02} 00:00:00", 1970 + d / 372, d % 372 / 31 + 1, d % 31 + 1) });
            library.shared.lock().unwrap().list = Photos::of(p.seen.iter().map(|(k, (photo, _))| (photo.clone(), Photo { taken: day(k).unwrap_or_default(), keywords: vec![format!("word {}", k.len() % 50)], ..Default::default() })));
        }
        let t = Instant::now();
        let (faces, _) = library.people.lock().unwrap().in_short(photo_number);
        time(format!("{} faces copied (people locked)", faces.len()), t);
        let t = Instant::now();
        let groups = make_groups(1, &library.people, &library.shared).unwrap();
        time(format!("all groups worked out: {} listed, {} alone, {} with a name", groups.list.len(), groups.alone, groups.list.iter().filter(|g| g.name.is_some()).count()), t);
        let t = Instant::now();
        let shown = groups.list.iter().take(200).map(|g| library.group_faces(&groups, g.id).unwrap().len()).sum::<usize>();
        time(format!("{shown} faces of 200 groups"), t);
        let t = Instant::now();
        let counts = develop_engine::library::word_counts(&library.shared.lock().unwrap().list);
        time(format!("{} keywords counted (list locked)", counts.own.len()), t);
        let unnamed: std::collections::HashSet<u32> = groups.list.iter().filter(|g| g.name.is_none()).take(5000).map(|g| g.id).collect();
        let ctx = egui::Context::default();
        let t = Instant::now();
        let sets = library.look_alikes(unnamed.clone(), &ctx).recv().unwrap();
        time(format!("look-alikes among {}: {} sets, the largest of {}", unnamed.len(), sets.len(), sets.first().map_or(0, Vec::len)), t);
        let t = Instant::now();
        time(format!("{} of them like someone with a name", library.most_like(unnamed.clone(), &ctx).recv().unwrap().len()), t);
        let t = Instant::now();
        library.people.lock().unwrap().set_strangers(&unnamed, true);
        time("5,000 groups set aside (people locked)".into(), t);

        {
            let mut p = library.people.lock().unwrap();
            let t = Instant::now();
            let done = p.name_groups(&unnamed.iter().copied().take(5).collect::<Vec<_>>(), "Somebody New");
            time("5 groups named (people locked)".into(), t);
            let t = Instant::now();
            p.save();
            time("and saved, all of it".into(), t);
            let t = Instant::now();
            p.changed_for_test();
            time("a save planned (people locked)".into(), t);
            let t = Instant::now();
            p.undo_name_groups(done);
            time("taken back".into(), t);
        }

        // Named people taken apart into groups of a day each, as if nobody had named them: how
        // often is a set one person?
        let mut p = library.people.lock().unwrap();
        let mut by_day: HashMap<(u32, u64), Vec<&crate::people::Face>> = HashMap::new();
        let named: std::collections::HashSet<u32> = p.people.iter().filter(|x| x.name.is_some()).map(|x| x.id).collect();
        for f in p.faces.iter().filter(|f| named.contains(&f.person)) {
            let Some(t) = f.key.rsplit_once("|t").and_then(|(_, t)| t.parse::<u64>().ok()) else { continue };
            by_day.entry((f.person, t / 86_400)).or_default().push(f);
        }
        let mut days: Vec<_> = by_day.into_iter().filter(|(_, f)| f.len() >= 3).collect();
        days.sort_by_key(|(k, _)| (photo_number(Path::new(&format!("{k:?}"))), *k));
        let mut each: HashMap<u32, usize> = HashMap::new();
        days.retain(|(k, _)| { let n = each.entry(k.0).or_default(); *n += 1; *n <= 60 });
        let centres: Vec<Vec<f32>> = days.iter().map(|(_, faces)| {
            let mut c = vec![0.0f32; faces[0].print.len()];
            faces.iter().for_each(|f| c.iter_mut().zip(&f.print).for_each(|(a, b)| *a += b));
            let long = c.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
            c.iter().map(|x| x / long).collect()
        }).collect();
        for least in [0.5, 0.55, 0.6, 0.65, 0.7, 0.75] {
            let all: Vec<alike::One> = days.iter().zip(&centres).enumerate().map(|(i, ((_, faces), c))| alike::One { id: i as u32, named: false, centre: c, photos: faces.iter().map(|f| photo_number(&f.photo)).collect(), not: Default::default() }).collect();
            let sets = alike::sets(&all, least);
            let one_person = sets.iter().filter(|s| s.iter().all(|&i| days[i as usize].0.0 == days[s[0] as usize].0.0)).count();
            println!("at {least}: {} groups of {} people make {} sets, {:.1}% of them one person; {} groups are in a set", all.len(), each.len(), sets.len(), one_person as f32 * 100.0 / sets.len().max(1) as f32, sets.iter().map(Vec::len).sum::<usize>());
        }
        let t = Instant::now();
        let input = p.recheck_everyone();
        time("faces copied for To check (people locked)".into(), t);
        // Faces filed under the wrong person on purpose: are they found, and are the right ones
        // left alone?
        let ids = input.ids();
        for (from, to) in [(6, 9), (12, 7), (15, 20), (22, 14), (25, 30)] {
            let Some((&from, &to)) = ids.get(from).zip(ids.get(to)) else { continue };
            let wrong = p.misfile(from, to, 4);
            let after = p.recheck_everyone();
            let stop = Default::default();
            let found = |d: Vec<crate::people::Doubt>| d.iter().filter(|d| wrong.contains(&d.photo)).count();
            println!("4 filed wrong: {} doubts of the right person before, {} with every face counting, {} now; found {} of 4, then {} (of {} doubts, then {})",
                input.check_one_by_one(from, false, &stop).len(), after.check_one_by_one(from, false, &stop).len(), after.check(from, &stop).len(),
                found(after.check_one_by_one(to, false, &stop)), found(after.check(to, &stop)), after.check_one_by_one(to, false, &stop).len(), after.check(to, &stop).len());
        }
        drop(p);
        let (t, mut n) = (Instant::now(), 0);
        for &id in input.ids().iter().skip(3) {
            input.check(id, &Default::default());
            n += 1;
            if t.elapsed() > Duration::from_secs(15) {
                break;
            }
        }
        time(format!("{n} of {} people checked, from the fourth biggest on", input.ids().len()), t);
        let t = Instant::now();
        input.check(input.ids()[0], &Default::default());
        time("the biggest checked".into(), t);
        // The same answers as face by face.
        let some = input.ids()[input.ids().len() / 3];
        let as_text = |d: Vec<crate::people::Doubt>| d.into_iter().map(|d| format!("{} {:.4} {:?}", d.photo.display(), d.own, d.like.map(|l| (l.0, (l.1 * 1e4).round())))).collect::<Vec<_>>();
        let (new, old) = (as_text(input.check(some, &Default::default())), as_text(input.check_one_by_one(some, true, &Default::default())));
        println!("{} doubts for someone in the middle, by both ways the same: {}", new.len(), new == old);
        assert_eq!(new, old);
    }

    #[test]
    fn photos_on_a_drive_that_is_off_stay_in_the_list() {
        let top = std::env::temp_dir().join(format!("develop-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        for f in ["on", "off/in"] {
            std::fs::create_dir_all(top.join(f)).unwrap();
        }
        for f in ["on/a.jpg", "on/b.jpg", "off/in/c.jpg"] {
            std::fs::write(top.join(f), b"x").unwrap();
        }
        let look = |list: &Photos| {
            let mut failed = Vec::new();
            let photos = photos_under(vec![top.join("on"), top.join("off")], &mut Dates::new(), false, &mut failed);
            let mut fresh: HashMap<PathBuf, Photo> = photos.iter().map(|l| (l.path.clone(), entry_for(list, &l.path, l.stamp))).collect();
            keep_unreachable(&mut fresh, list, &failed);
            fresh
        };
        let mut list = Photos::default();
        list.replace(look(&list));
        assert_eq!(list.photos().len(), 3);
        list.change(&top.join("off/in/c.jpg"), |p| p.keywords = vec!["beach".into()]);
        // The drive goes off, and a photo is deleted on the other one.
        std::fs::rename(top.join("off"), top.join("elsewhere")).unwrap();
        std::fs::remove_file(top.join("on/b.jpg")).unwrap();
        list.replace(look(&list));
        let mut left: Vec<_> = list.photos().keys().cloned().collect();
        left.sort();
        assert_eq!(left, [top.join("off/in/c.jpg"), top.join("on/a.jpg")]);
        assert_eq!(list.photos()[&top.join("off/in/c.jpg")].keywords, ["beach"]);
        // Back on, with that photo deleted: now it is gone.
        std::fs::create_dir_all(top.join("off/in")).unwrap();
        list.replace(look(&list));
        assert_eq!(list.photos().len(), 1);
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn photos_just_added_are_in_the_list() {
        let top = std::env::temp_dir().join(format!("develop-catch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("a")).unwrap();
        std::fs::write(top.join("a/old.jpg"), b"x").unwrap();
        let mut shared = Shared::default();
        let photos = photos_under(vec![top.clone()], &mut shared.dates, false, &mut Vec::new());
        shared.list = Photos::of(photos.iter().map(|l| (l.path.clone(), entry_for(&Photos::default(), &l.path, l.stamp))));
        let shared = Mutex::new(shared);
        assert!(!catch_up(&shared), "nothing is new");
        std::fs::create_dir_all(top.join("b/c")).unwrap();
        std::fs::write(top.join("b/c/new.jpg"), b"x").unwrap();
        std::fs::rename(top.join("a/old.jpg"), top.join("a/other.jpg")).unwrap();
        assert!(catch_up(&shared));
        let mut names: Vec<String> = shared.lock().unwrap().list.photos().keys().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["new.jpg", "other.jpg"]);
        assert_eq!(shared.lock().unwrap().noted.len(), 3);
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn what_the_server_knows_comes_into_the_library() {
        let top = std::env::temp_dir().join(format!("develop-server-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("a")).unwrap();
        std::fs::create_dir_all(top.join("c")).unwrap();
        for name in ["a/kept.jpg", "c/hidden.jpg"] {
            std::fs::write(top.join(name), b"x").unwrap();
        }
        let mut shared = Shared::default();
        let photos = photos_under(vec![top.clone()], &mut shared.dates, false, &mut Vec::new());
        shared.list = Photos::of(photos.iter().map(|l| (l.path.clone(), entry_for(&Photos::default(), &l.path, l.stamp))));
        let (size, time, _) = photos.iter().find(|l| l.path.ends_with("kept.jpg")).unwrap().stamp;
        shared.list.put(top.join("c/gone.jpg"), Photo::default());
        shared.list.changes();
        let l = ServerList { shared: Arc::new(Mutex::new(shared)), file: Arc::new(Mutex::new(ListFile::in_memory())), pictures: Default::default() };
        let here = |rel: &str| rel.strip_prefix("photos/").map(|r| r.split('/').fold(top.clone(), |p, part| p.join(part)));
        let theirs = |stamp: Stamp, shot_read: bool| Photo { stamp, taken: "2026:01:01 10:00:00".into(), rating: 4, edited: Some(true), people: vec!["Ana".into()], shot_read, camera: "SONY A".into(), ..Default::default() };
        let page = Page {
            at: "x.y.5.0".into(),
            now: develop_engine::dvlp::now_seconds(),
            changes: vec![
                Change::Photo("photos/a/kept.jpg".into(), theirs((size, time * 1000 + 5, 7_000_000), true)),
                Change::Photo("photos/b/elsewhere.jpg".into(), theirs((3, 4000, 0), false)),
                Change::Photo("other/c.jpg".into(), theirs((3, 4000, 0), true)),
                Change::Gone("photos/c/gone.jpg".into()),
                Change::Gone("photos/c/hidden.jpg".into()),
            ],
            ..Default::default()
        };
        assert_eq!(l.at("one"), "");
        assert_eq!(l.take("one", &page, &here), [(top.join("b/elsewhere.jpg"), "photos/b/elsewhere.jpg".to_owned())]);
        assert_eq!((l.at("one").as_str(), l.at("two").as_str()), ("x.y.5.0", ""));
        let known = |name: &str| l.shared.lock().unwrap().list.photos().get(&top.join(name)).cloned();
        let kept = known("a/kept.jpg").unwrap();
        assert_eq!((kept.rating, kept.stamp, kept.camera.as_str()), (4, (size, time, 7000), "SONY A"));
        assert!(known("b/elsewhere.jpg").is_some() && known("c/gone.jpg").is_none() && known("c/hidden.jpg").is_some(), "one no longer shown to phones is still in the library here");
        assert_eq!(l.file.lock().unwrap().len(), 2, "only what changed was written");
        assert_eq!(l.shared.lock().unwrap().list.photos().len(), 3);
        // What was changed here just now is not undone by what the server still has.
        l.shared.lock().unwrap().list.change(&top.join("a/kept.jpg"), |p| (p.rating, p.stamp) = (1, (0, 0, 0)));
        l.take("one", &page, &here);
        assert_eq!(known("a/kept.jpg").unwrap().rating, 1);
        std::fs::remove_dir_all(&top).unwrap();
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
}
