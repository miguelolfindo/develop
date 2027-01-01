//! Per-photo settings, remembered between photos and between runs.
//!
//! Each edited or rated photo has a small sidecar file next to it (`DSC01234.ARW.dvlp`), so
//! its settings travel with it when the photo is moved or copied together with the sidecar.
//! A folder's sidecars are read when the folder is first shown. Only photos whose settings
//! differ from their defaults, or that have a rating, get a sidecar.
//!
//! `photo-settings.tsv` in the settings folder (see `settings_dir`) is the older
//! central store, keyed by path. It is still read; its entries are moved into sidecars as
//! their folders are opened, and it keeps only photos in folders that cannot be written.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use develop_engine::dvlp::*;

/// How long after the last change the file is written.
const WRITE_DELAY: Duration = Duration::from_millis(1500);

pub struct Store {
    /// The central file. It only holds photos whose folder cannot take a sidecar, and
    /// photos saved by earlier versions that have not been moved to sidecars yet.
    file: Option<PathBuf>,
    photos: HashMap<PathBuf, Saved>,
    /// Star ratings, 1 to 5 (unrated photos are absent).
    ratings: HashMap<PathBuf, u8>,
    /// When a person gave those stars, where known (the `rated` line, see `Sidecar::stars_time`).
    rated: HashMap<PathBuf, u64>,
    /// Saved versions of each photo's edit (photos without any are absent).
    versions: HashMap<PathBuf, Vec<Version>>,
    /// Keywords and people's names per photo (photos without any are absent).
    keywords: HashMap<PathBuf, Vec<String>>,
    people: HashMap<PathBuf, Vec<String>>,
    /// Photos whose current edit was made on a phone: its name and when (see dvlp::Sidecar).
    phone: HashMap<PathBuf, (String, u64)>,
    /// The `star` line (the version Develop mobile shows), kept as read.
    star: HashMap<PathBuf, String>,
    /// What Quick rating did to each photo (the `checks` line, see `dvlp::Checks`).
    checks: HashMap<PathBuf, develop_engine::dvlp::Checks>,
    /// Lines of the sidecar this version doesn't know, kept as they are.
    other: HashMap<PathBuf, Vec<String>>,
    /// Photos whose data is in the central file rather than a sidecar.
    central: HashSet<PathBuf>,
    central_changed: bool,
    /// Folders whose sidecars have been read.
    folders: HashSet<PathBuf>,
    /// Photos with changes not yet written.
    dirty: HashSet<PathBuf>,
    changed: Option<Instant>,
    /// Each sidecar's text as Develop last wrote or read it ("" = no sidecar), so a change
    /// to the file can be told apart from Develop's own saves.
    known: HashMap<PathBuf, String>,
    /// Writes sidecars on its own thread, so the window never waits on the disk or network.
    writer: Writer,
    /// Sidecars of a folder still being read in the background (see `take_early`), for the
    /// filmstrip's stars and marks only. Gone once the whole folder is taken in.
    early: HashMap<PathBuf, develop_engine::dvlp::Sidecar>,
    /// See `take_kept_aside`.
    kept_aside: Vec<PathBuf>,
    late: Late,
}

/// What is on the disk and not here yet (see `Store::to_read_again`).
#[derive(Default)]
struct Late {
    /// Photos whose file had something this store didn't know when it was written.
    photos: HashSet<PathBuf>,
    /// Folders that could not be read, or not all of their edit files.
    folders: HashSet<PathBuf>,
    looking: Option<std::sync::mpsc::Receiver<FolderRead>>,
    looked: Option<Instant>,
}

impl Late {
    fn add(&mut self, folder: PathBuf) {
        // (A look at it begun before this says nothing about now.)
        self.looking = None;
        self.folders.insert(folder);
    }
}

/// How often a folder that can't be read is tried again.
const LOOK_AGAIN: std::time::Duration = std::time::Duration::from_secs(if cfg!(test) { 1 } else { 5 });

/// A sidecar to write (or, with no text, to remove) on the writer's thread.
struct WriteJob {
    photo: PathBuf,
    sidecar: PathBuf,
    legacy: PathBuf,
    text: Option<String>,
    /// What `known` held before, put back if the write fails.
    before: Option<String>,
}

/// What came of a `WriteJob`.
struct Wrote {
    ok: bool,
    /// There was an edit file Develop can't read: what it is called now.
    kept: Option<PathBuf>,
    /// The file had something new in it, which is in there still.
    more: bool,
}

impl WriteJob {
    /// Write or remove the sidecar. One that can't be read (damaged, or from a newer Develop) is
    /// never lost: it is given another name first, or left alone when there is nothing to write.
    fn write(&self) -> Wrote {
        let _turn = turn(&self.photo);
        let unreadable = |file: &Path| develop_engine::dvlp::read_file(file).is_err();
        // One that won't open just now (a network drive's hiccup, another device writing it).
        for _ in 0..5 {
            match std::fs::File::open(&self.sidecar) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(std::time::Duration::from_millis(200)),
                _ => break,
            }
        }
        // What was put in the file since it was last read here stays in it.
        let nothing = format!("{SIDECAR_HEADER}\n");
        let there = develop_engine::dvlp::read_file(&self.sidecar).ok().flatten().unwrap_or_default();
        let whole = develop_engine::dvlp::with_changes_since(self.before.as_deref().unwrap_or(""), self.text.as_deref().unwrap_or(&nothing), &there);
        let more = whole.is_some();
        let mut kept = None;
        let ok = match whole.as_ref().or(self.text.as_ref()) {
            Some(text) => {
                if unreadable(&self.sidecar) {
                    let Some(name) = keep_aside(&self.sidecar) else { return Wrote { ok: false, kept: None, more: false } };
                    kept = Some(name);
                }
                write_whole(&self.sidecar, text)
            }
            // Kept apart, the photo's real edit would be copied here again: an empty one stays.
            None if develop_engine::apart::on() => write_whole(&self.sidecar, &format!("{SIDECAR_HEADER}\n")),
            None => {
                if !unreadable(&self.sidecar) {
                    let _ = std::fs::remove_file(&self.sidecar);
                }
                true
            }
        };
        if ok && !unreadable(&self.legacy) {
            let _ = std::fs::remove_file(&self.legacy);
        }
        Wrote { ok, kept, more }
    }
}

/// Give a file the first free name of `<name>.unreadable`, `<name>.unreadable-2`...
fn keep_aside(file: &Path) -> Option<PathBuf> {
    let name = file.file_name()?.to_string_lossy().into_owned();
    let free = (1..1000).map(|n| file.with_file_name(if n == 1 { format!("{name}.unreadable") } else { format!("{name}.unreadable-{n}") })).find(|f| !f.exists())?;
    std::fs::rename(file, &free).ok()?;
    Some(free)
}

/// One thread writing sidecars in the order they were handed over (a later change to the
/// same photo always lands last), and the results coming back.
#[derive(Default)]
struct Writer {
    jobs: Option<std::sync::mpsc::Sender<WriteJob>>,
    done: Option<std::sync::mpsc::Receiver<(WriteJob, Wrote)>>,
    in_flight: usize,
    /// Photos with a write handed over and not yet done (how many).
    busy: HashMap<PathBuf, usize>,
}

impl Writer {
    fn send(&mut self, job: WriteJob) {
        if self.jobs.is_none() {
            let (tx, rx) = std::sync::mpsc::channel::<WriteJob>();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for job in rx {
                    let wrote = job.write();
                    if done_tx.send((job, wrote)).is_err() {
                        break;
                    }
                }
            });
            self.jobs = Some(tx);
            self.done = Some(done_rx);
        }
        let photo = job.photo.clone();
        let job = match self.jobs.as_ref() {
            Some(tx) => match tx.send(job) {
                Ok(()) => {
                    self.in_flight += 1;
                    *self.busy.entry(photo).or_default() += 1;
                    return;
                }
                Err(std::sync::mpsc::SendError(job)) => job,
            },
            None => job,
        };
        // The thread is gone (it never stops on its own): write here instead.
        job.write();
    }
}

/// The app's settings folder: `%APPDATA%\Develop` on Windows,
/// `~/Library/Application Support/Develop` on macOS, `~/.config/develop` elsewhere.
pub fn settings_dir() -> Option<PathBuf> {
    if let Some(own) = develop_engine::apart::dir() {
        return Some(own.join("settings"));
    }
    if cfg!(windows) {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Develop"))
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support/Develop"))
    } else if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        Some(PathBuf::from(dir).join("develop"))
    } else {
        Some(PathBuf::from(std::env::var_os("HOME")?).join(".config/develop"))
    }
}

/// Where earlier versions kept their settings (`SonyRawProcessor`).
fn legacy_settings_dir() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(dir)
    } else {
        PathBuf::from(std::env::var_os("HOME")?).join(".config")
    };
    Some(base.join("SonyRawProcessor"))
}

/// Copy settings from the folder earlier versions used into the current one, once: only
/// files the new folder does not have yet. The old folder is left as it was.
pub fn migrate_legacy_settings() {
    if develop_engine::apart::on() {
        return;
    }
    let (Some(old), Some(new)) = (legacy_settings_dir(), settings_dir()) else { return };
    if !old.is_dir() || new.join("photo-settings.tsv").exists() {
        return;
    }
    fn copy_missing(from: &Path, to: &Path) {
        let _ = std::fs::create_dir_all(to);
        for entry in std::fs::read_dir(from).into_iter().flatten().filter_map(|e| e.ok()) {
            let (src, dst) = (entry.path(), to.join(entry.file_name()));
            if src.is_dir() {
                copy_missing(&src, &dst);
            } else if !dst.exists() {
                let _ = std::fs::copy(&src, &dst);
            }
        }
    }
    copy_missing(&old, &new);
}

fn store_file() -> Option<PathBuf> {
    Some(settings_dir()?.join("photo-settings.tsv"))
}

/// Where the export settings and presets are kept.
pub fn export_file() -> Option<PathBuf> {
    Some(store_file()?.parent()?.join("export-settings.tsv"))
}

/// Where the edited thumbnail of `photo` is kept (a small JPEG named after the path).
pub fn thumb_file(photo: &Path) -> Option<PathBuf> {
    // FNV-1a: stable between builds, unlike the standard library's hasher.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in photo.to_string_lossy().to_lowercase().bytes() {
        hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(store_file()?.parent()?.join("thumbs").join(format!("{hash:016x}.jpg")))
}

/// What identifies a version's thumbnail: the photo, the version's name and when it was saved
/// (updating a version gives it a new time, so its thumbnail is drawn again).
pub fn version_key(photo: &Path, version: &Version) -> String {
    format!("{}|{}|{}", photo.display(), version.name, version.time)
}

/// Where a version's thumbnail is kept (beside the photos' own thumbnails).
pub fn version_thumb_file(key: &str) -> Option<PathBuf> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.to_lowercase().bytes() {
        hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(store_file()?.parent()?.join("thumbs").join(format!("v{hash:016x}.jpg")))
}

/// What a photo can be found by from its sidecar, read directly (for the library index). A photo
/// without a sidecar has none.
pub fn read_tags(photo: &Path) -> develop_engine::library::Words {
    std::fs::read_to_string(sidecar_path(photo)).map(|text| develop_engine::library::Words::of(parse_sidecar(&text))).unwrap_or_default()
}

/// Write a file by writing a temporary one and swapping it in, so a crash mid-write cannot
/// leave half a file.
pub fn write_whole(file: &Path, text: &str) -> bool {
    if let (true, Some(folder)) = (develop_engine::apart::on(), file.parent()) {
        let _ = std::fs::create_dir_all(folder);
    }
    let mut temp_name = file.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    temp_name.push(".tmp");
    let temp = file.with_file_name(temp_name);
    if std::fs::write(&temp, text).is_err() {
        return false;
    }
    if std::fs::rename(&temp, file).is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    true
}

/// The photo's edit file as it is on the disk, an old-style one when it has no other ("" when it
/// has neither). An error when it has one that can't be read: that one must not be written over.
fn edit_file_text(photo: &Path) -> Result<String, String> {
    let read = develop_engine::dvlp::read_file;
    Ok(match read(&sidecar_path(photo))? {
        Some(text) => text,
        None => read(&sidecar_with(photo, LEGACY_SIDECAR_EXTENSION))?.unwrap_or_default(),
    })
}

/// A turn at a photo's edit file, for reading and writing it with no other thread of Develop in
/// between.
fn turn(photo: &Path) -> std::sync::MutexGuard<'static, ()> {
    use std::hash::{Hash, Hasher};
    static TURNS: [std::sync::Mutex<()>; 64] = [const { std::sync::Mutex::new(()) }; 64];
    let mut h = std::collections::hash_map::DefaultHasher::new();
    photo.hash(&mut h);
    TURNS[h.finish() as usize % TURNS.len()].lock().unwrap_or_else(|e| e.into_inner())
}

/// What became of the keywords in a photo's edit file.
#[derive(Debug, PartialEq)]
pub enum WordsWritten {
    /// They were these, and are what was asked for now.
    Was(Vec<String>),
    /// There was nothing to change: they are these.
    Stay(Vec<String>),
    /// The file could not be read or written: it is as it was.
    NotReached,
}

/// Change the keywords in the photo's `.dvlp`, and nothing else in it (for photos whose folder
/// isn't open). `change` gets those it has, and says what they are to be, or None to leave them.
pub fn write_keywords(photo: &Path, change: impl FnOnce(&[String]) -> Option<Vec<String>>) -> WordsWritten {
    let _turn = turn(photo);
    let Ok(old) = edit_file_text(photo) else { return WordsWritten::NotReached };
    // (No edit file: or its folder can't be reached just now.)
    if old.is_empty() && !photo.parent().is_some_and(Path::is_dir) {
        return WordsWritten::NotReached;
    }
    let had = parse_sidecar(&old).keywords;
    let Some(words) = change(&had) else { return WordsWritten::Stay(had) };
    if !write_whole(&sidecar_path(photo), &develop_engine::keywords::with_keywords(&old, &clean_words(words))) {
        return WordsWritten::NotReached;
    }
    let _ = std::fs::remove_file(sidecar_with(photo, LEGACY_SIDECAR_EXTENSION));
    WordsWritten::Was(had)
}

/// Put these names in the photo's `.dvlp`, changing only its `people` line (for photos whose
/// folder isn't open: no need to read the whole folder). An old-style sidecar is carried over.
/// Returns whether the file now says so.
pub fn write_people_line(photo: &Path, names: &[String]) -> bool {
    let _turn = turn(photo);
    let sidecar = sidecar_path(photo);
    let legacy = sidecar_with(photo, LEGACY_SIDECAR_EXTENSION);
    let Ok(old) = edit_file_text(photo) else { return false };
    let names = clean_words(names.iter().cloned());
    let mut lines: Vec<String> = old.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("people	")).map(str::to_owned).collect();
    if lines.first().map(String::as_str) != Some(SIDECAR_HEADER) {
        lines.retain(|l| l != SIDECAR_HEADER);
        lines.insert(0, SIDECAR_HEADER.to_owned());
    }
    if !names.is_empty() {
        lines.push(format!("people	{}", names.join("	")));
    }
    if lines.len() == 1 {
        // Nothing left to remember.
        if develop_engine::apart::on() {
            return write_whole(&sidecar, &format!("{SIDECAR_HEADER}\n"));
        }
        let _ = std::fs::remove_file(&sidecar);
        return true;
    }
    let text = lines.join("
") + "
";
    if text == old {
        return true;
    }
    let ok = write_whole(&sidecar, &text);
    if ok {
        let _ = std::fs::remove_file(&legacy);
    }
    ok
}

/// What became of an edit made on a phone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TakenIn {
    Now,
    /// The photo's file has it, or a newer one from that phone.
    Already,
    /// The photo's edit file can't be read, or not be written: it was left as it is, and the
    /// phone's edit is to be tried again later.
    NotYet,
}

/// Take an edit made on a phone into the photo's `.dvlp` (see `dvlp::with_phone_edit`: the
/// photo's earlier edit is kept as a version). Runs off the window's thread; the window sees the
/// changed file as it sees any outside change.
pub fn apply_phone_edit(photo: &Path, phone_text: &str, phone: &str, saved_at: u64) -> TakenIn {
    let _turn = turn(photo);
    let sidecar = sidecar_path(photo);
    let legacy = sidecar_with(photo, LEGACY_SIDECAR_EXTENSION);
    let Ok(ours) = edit_file_text(photo) else { return TakenIn::NotYet };
    let here = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "This computer".into());
    let Some(text) = develop_engine::dvlp::with_phone_edit(&ours, phone_text, phone, saved_at, &here) else { return TakenIn::Already };
    if !write_whole(&sidecar, &text) {
        return TakenIn::NotYet;
    }
    let _ = std::fs::remove_file(&legacy);
    TakenIn::Now
}

/// A folder's sidecars as read from the disk, not yet taken into a `Store`.
pub struct FolderRead {
    pub dir: PathBuf,
    /// Each photo with a sidecar: what it says, and whether it is an old-style one.
    sidecars: Vec<(PathBuf, String, bool)>,
    /// Every file in the folder.
    files: HashSet<PathBuf>,
    /// The folder could not be read; or the photos in it whose edit file could not.
    failed: bool,
    unread: Vec<PathBuf>,
}

/// Read a folder's sidecars. Only reads the disk, so it can run on any thread.
pub fn read_folder(dir: &Path) -> FolderRead {
    read_folder_in_parts(dir, |_| {})
}

/// How many sidecars `read_folder_in_parts` hands over at once, at most.
const PART: usize = 64;
/// How long it waits to hand over a part that isn't full yet.
const PART_WAIT: std::time::Duration = std::time::Duration::from_millis(150);

/// Read a folder's sidecars, several at once (each is a small file, so on a network drive the
/// time goes on waiting for the drive, not on reading), handing over what has been read every
/// so often to `part` (photo, text), in name order, so the filmstrip can show stars and marks
/// while the rest is read. The whole folder comes back at the end, to be taken in as before.
pub fn read_folder_in_parts(dir: &Path, mut part: impl FnMut(Vec<(PathBuf, String)>)) -> FolderRead {
    let listed = std::fs::read_dir(dir);
    let (failed, mut unread) = (listed.is_err(), Vec::new());
    let mut files: HashSet<PathBuf> = listed.into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())).collect();
    if let Some(own) = develop_engine::apart::dir() {
        // Edits kept apart count as if they were beside the photos.
        files.extend(std::fs::read_dir(develop_engine::apart::edits_of(own, dir)).into_iter().flatten().filter_map(|e| Some(dir.join(e.ok()?.file_name()))));
    }
    let mut wanted: Vec<(PathBuf, PathBuf, bool)> = Vec::new();
    for path in &files {
        let extension = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
        let legacy = extension == LEGACY_SIDECAR_EXTENSION;
        if extension != SIDECAR_EXTENSION && !legacy {
            continue;
        }
        let photo = path.with_extension(""); // DSC01234.ARW.dvlp -> DSC01234.ARW
        // An old-style sidecar is only used when there is no current one.
        if legacy && files.contains(&path.with_extension(SIDECAR_EXTENSION)) {
            continue;
        }
        let file = if develop_engine::apart::on() { sidecar_with(&photo, if legacy { LEGACY_SIDECAR_EXTENSION } else { SIDECAR_EXTENSION }) } else { path.clone() };
        wanted.push((photo, file, legacy));
    }
    wanted.sort();
    let mut sidecars = Vec::with_capacity(wanted.len());
    let mut waiting: Vec<(PathBuf, String)> = Vec::new();
    let mut handed = Instant::now();
    let reads: Vec<PathBuf> = wanted.iter().map(|w| w.1.clone()).collect();
    let mut ahead = crate::workers::Ahead::new(reads, crate::workers::in_flight_most(), |path: PathBuf| std::fs::read_to_string(path).map_err(|e| e.kind()));
    for (photo, path, legacy) in wanted {
        // A read the threads could not do is done here.
        let text = match ahead.next() {
            Some(Some(Ok(text))) => Ok(text),
            _ => std::fs::read_to_string(&path).map_err(|e| e.kind()),
        };
        let text = match text {
            Ok(text) => text,
            Err(why) => {
                // (A damaged one never can be.)
                if why != std::io::ErrorKind::InvalidData {
                    unread.push(photo);
                }
                continue;
            }
        };
        if !legacy {
            waiting.push((photo.clone(), text.clone()));
        }
        sidecars.push((photo, text, legacy));
        if waiting.len() >= PART || (!waiting.is_empty() && handed.elapsed() >= PART_WAIT) {
            part(std::mem::take(&mut waiting));
            handed = Instant::now();
        }
    }
    FolderRead { dir: dir.to_path_buf(), sidecars, files, failed, unread }
}

impl Store {
    /// A store with no central file (for tests).
    #[cfg(test)]
    pub fn kept_nowhere() -> Self {
        Self { file: None, photos: HashMap::new(), ratings: HashMap::new(), rated: HashMap::new(), versions: HashMap::new(), keywords: HashMap::new(), people: HashMap::new(), phone: HashMap::new(), star: HashMap::new(), checks: HashMap::new(), other: HashMap::new(), central: Default::default(), central_changed: false, folders: HashSet::new(), dirty: HashSet::new(), changed: None, known: HashMap::new(), writer: Writer::default(), early: HashMap::new(), kept_aside: Vec::new(), late: Late::default() }
    }

    /// The folders whose sidecars have been read.
    pub fn open_folders(&self) -> &HashSet<PathBuf> {
        &self.folders
    }

    /// Whether this folder's sidecars have been read (its photos' settings are held here).
    pub fn has_folder(&self, dir: &Path) -> bool {
        self.folders.contains(dir)
    }

    pub fn load() -> Self {
        let file = store_file();
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let mut photos = HashMap::new();
        let mut ratings = HashMap::new();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("*rating\t") {
                if let Some((path, stars)) = rest.rsplit_once('\t') {
                    if let Ok(stars @ 1..=5) = stars.parse::<u8>() {
                        ratings.insert(PathBuf::from(path), stars);
                    }
                }
            } else if let Some((path, saved)) = parse_line(line) {
                photos.insert(path, saved);
            }
        }
        let central = photos.keys().chain(ratings.keys()).cloned().collect();
        Self { file, photos, ratings, rated: HashMap::new(), versions: HashMap::new(), keywords: HashMap::new(), people: HashMap::new(), phone: HashMap::new(), star: HashMap::new(), checks: HashMap::new(), other: HashMap::new(), central, central_changed: false, folders: HashSet::new(), dirty: HashSet::new(), changed: None, known: HashMap::new(), writer: Writer::default(), early: HashMap::new(), kept_aside: Vec::new(), late: Late::default() }
    }

    /// Read the sidecars of a folder (once), and move any settings the central file still
    /// holds for its photos into sidecars.
    pub fn load_folder(&mut self, dir: &Path) {
        if self.folders.contains(dir) {
            return;
        }
        let t = std::time::Instant::now();
        self.load_folder_inner(dir);
        crate::timing("edits (.dvlp) read", t);
    }

    fn load_folder_inner(&mut self, dir: &Path) {
        crate::freeze::step(format!("reading the .dvlp files in {}", dir.display()));
        let read = read_folder(dir);
        self.take_folder(read);
    }

    /// Take in a folder's sidecars read by `read_folder` (on another thread: reading a big
    /// folder on a network drive takes seconds). Nothing happens if the folder was read here
    /// meanwhile: what this store holds for it may be newer.
    pub fn take_folder(&mut self, read: FolderRead) {
        if self.folders.contains(&read.dir) {
            return;
        }
        let dir = read.dir;
        self.folders.insert(dir.clone());
        if read.failed || !read.unread.is_empty() {
            self.late.add(dir.clone());
        }
        self.early.retain(|p, _| p.parent() != Some(dir.as_path()));
        for (photo, text, legacy) in read.sidecars {
            // An old-style sidecar is written out as `.dvlp` (and removed) on the next save.
            if legacy {
                self.touch(&photo);
            } else {
                self.known.insert(photo.clone(), text.clone());
            }
            self.take_sidecar(&photo, parse_sidecar(&text));
            // The sidecar is the truth; a central entry for the same photo is dropped.
            if self.central.remove(&photo) {
                self.central_changed = true;
                self.changed = Some(Instant::now());
            }
        }
        let to_move: Vec<PathBuf> = self.central.iter().filter(|p| p.parent() == Some(dir.as_path()) && read.files.contains(*p)).cloned().collect();
        for photo in to_move {
            self.touch(&photo);
        }
    }

    /// Part of a folder's sidecars, read while the rest of the folder is still being read, so
    /// the filmstrip can show stars, versions and the edited mark before the thumbnails
    /// arrive. Only shown: nothing is changed or saved from it, and once the whole folder is
    /// taken in (`take_folder`), that is what counts.
    pub fn take_early(&mut self, dir: &Path, part: Vec<(PathBuf, String)>) {
        if self.folders.contains(dir) {
            return;
        }
        for (photo, text) in part {
            self.early.insert(photo, parse_sidecar(&text));
        }
    }

    /// What a sidecar read early says about `photo`, while its folder is not yet taken in.
    fn early(&self, photo: &Path) -> Option<&develop_engine::dvlp::Sidecar> {
        if self.early.is_empty() || photo.parent().is_some_and(|d| self.folders.contains(d)) {
            return None;
        }
        self.early.get(photo)
    }

    /// Read `photo`'s sidecar again after another program changed it (an AI assistant through
    /// the MCP server, another copy of Develop). Its settings, rating and versions replace what
    /// is remembered, even changes not yet written: the newer change wins. Returns true when
    /// anything changed; Develop's own saves and unchanged files return false.
    pub fn reload_sidecar(&mut self, photo: &Path) -> bool {
        // Develop's own save of it is still on its way: what is on disk is older.
        self.collect();
        if self.writer.busy.contains_key(photo) {
            return false;
        }
        let text = match std::fs::read_to_string(sidecar_path(photo)) {
            Ok(text) => text,
            // Gone, with the folder still there: it was removed.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && (!self.known.contains_key(photo) || photo.parent().is_some_and(Path::is_dir)) => String::new(),
            // Damaged, or out of reach for now: what is known stays.
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => return false,
            Err(_) => {
                if let Some(dir) = photo.parent() {
                    self.late.add(dir.to_path_buf());
                }
                return false;
            }
        };
        // No sidecar and none known: nothing was removed (a photo kept in the central file
        // because its folder cannot be written has none).
        if self.known.get(photo) == Some(&text) || (text.is_empty() && !self.known.contains_key(photo)) {
            return false;
        }
        self.known.insert(photo.to_path_buf(), text.clone());
        let mut side = parse_sidecar(&text);
        side.other.retain(|l| !is_removed_line(l));
        let changed = self.photos.get(photo) != side.saved.as_ref()
            || self.rating(photo) != side.rating
            || self.rated.get(photo).copied() != side.stars_time()
            || self.versions(photo) != side.versions.as_slice()
            || self.keywords(photo) != side.keywords.as_slice()
            || self.people(photo) != side.people.as_slice()
            || self.phone.get(photo) != side.phone.as_ref()
            || self.star.get(photo) != side.star.as_ref()
            || self.checks.get(photo).cloned().unwrap_or_default() != side.checks
            || self.other.get(photo).map_or(&[][..], |v| v.as_slice()) != side.other.as_slice();
        self.take_sidecar(photo, side);
        self.dirty.remove(photo);
        if !text.is_empty() && self.central.remove(photo) {
            self.central_changed = true;
            self.changed = Some(Instant::now());
        }
        changed
    }

    /// Whether `photo`'s folder can't be read just now.
    pub fn out_of_reach(&self, photo: &Path) -> bool {
        !self.late.folders.is_empty() && photo.parent().is_some_and(|d| self.late.folders.contains(d))
    }

    /// Photos to read again (`reload_sidecar`): their file had something new when it was written,
    /// or their folder could not be read and now can. Called often; a folder is tried every few
    /// seconds, on another thread.
    pub fn to_read_again(&mut self) -> Vec<PathBuf> {
        // (A change made here since goes first; the file's own is still in there after it.)
        let (wait, mut photos): (Vec<PathBuf>, Vec<PathBuf>) = std::mem::take(&mut self.late.photos).into_iter().partition(|p| self.dirty.contains(p) || self.writer.busy.contains_key(p));
        self.late.photos.extend(wait);
        if let Some(rx) = &self.late.looking {
            match rx.try_recv() {
                Ok(read) => {
                    self.late.looking = None;
                    if !read.failed {
                        if read.unread.is_empty() {
                            self.late.folders.remove(&read.dir);
                        }
                        let there: HashMap<PathBuf, String> = read.sidecars.into_iter().map(|(p, text, _)| (p, text)).collect();
                        photos.extend(there.iter().filter(|(p, text)| self.known.get(*p) != Some(*text)).map(|(p, _)| p.clone()));
                        photos.extend(self.known.iter().filter(|(p, text)| !text.is_empty() && p.parent() == Some(read.dir.as_path()) && !there.contains_key(*p) && !read.unread.contains(p)).map(|(p, _)| p.clone()));
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.late.looking = None,
            }
        } else if self.late.looked.map_or(true, |at| at.elapsed() >= LOOK_AGAIN) {
            if let Some(dir) = self.late.folders.iter().next().cloned() {
                self.late.looked = Some(Instant::now());
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tx.send(read_folder(&dir));
                });
                self.late.looking = Some(rx);
            }
        }
        photos
    }

    /// Whether `to_read_again` has more to do in a moment.
    pub fn reading_again(&self) -> bool {
        !self.late.photos.is_empty() || !self.late.folders.is_empty()
    }

    /// Read a folder's sidecars, and read again any that changed since (for the MCP server,
    /// which runs beside the app: edits made in the app must not be written over).
    pub fn load_folder_fresh(&mut self, dir: &Path) {
        if self.folders.contains(dir) {
            for photo in self.photos_in(dir) {
                self.reload_sidecar(&photo);
            }
        } else {
            self.load_folder(dir);
        }
    }

    /// Every photo of `dir` that has a sidecar or that Develop remembers something for: the
    /// ones to read again when too much changed in the folder to be told which.
    pub fn photos_in(&self, dir: &Path) -> Vec<PathBuf> {
        let mut photos: HashSet<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case(SIDECAR_EXTENSION)))
            .map(|p| p.with_extension(""))
            .collect();
        let remembered = self.photos.keys().chain(self.ratings.keys()).chain(self.versions.keys()).chain(self.keywords.keys()).chain(self.people.keys()).chain(self.known.keys());
        photos.extend(remembered.filter(|p| p.parent() == Some(dir)).cloned());
        photos.into_iter().collect()
    }

    /// Remember what a sidecar holds for `photo`.
    fn take_sidecar(&mut self, photo: &Path, mut side: Sidecar) {
        // (These are held with the edits, and written from them.)
        side.other.retain(|l| !is_removed_line(l));
        let photo = photo.to_path_buf();
        match side.stars_time() {
            Some(time) => self.rated.insert(photo.clone(), time),
            None => self.rated.remove(&photo),
        };
        match side.versions.is_empty() {
            true => self.versions.remove(&photo),
            false => self.versions.insert(photo.clone(), side.versions),
        };
        match side.saved {
            Some(saved) => self.photos.insert(photo.clone(), saved),
            None => self.photos.remove(&photo),
        };
        match side.rating {
            0 => self.ratings.remove(&photo),
            stars => self.ratings.insert(photo.clone(), stars),
        };
        match side.keywords.is_empty() {
            true => self.keywords.remove(&photo),
            false => self.keywords.insert(photo.clone(), side.keywords),
        };
        match side.phone {
            Some(p) => self.phone.insert(photo.clone(), p),
            None => self.phone.remove(&photo),
        };
        match side.star {
            Some(s) => self.star.insert(photo.clone(), s),
            None => self.star.remove(&photo),
        };
        match side.checks.is_empty() {
            true => self.checks.remove(&photo),
            false => self.checks.insert(photo.clone(), side.checks),
        };
        match side.other.is_empty() {
            true => self.other.remove(&photo),
            false => self.other.insert(photo.clone(), side.other),
        };
        match side.people.is_empty() {
            true => self.people.remove(&photo),
            false => self.people.insert(photo, side.people),
        };
    }

    /// The photo's keywords, in the order added.
    pub fn keywords(&self, photo: &Path) -> &[String] {
        self.keywords.get(photo).map_or(&[], |v| v.as_slice())
    }

    /// Replace the photo's keywords.
    pub fn set_keywords(&mut self, photo: &Path, words: Vec<String>) {
        self.read_folder_of(photo);
        let words = clean_words(words);
        if words.as_slice() == self.keywords(photo) {
            return;
        }
        // (When each was added or taken off, so phones that had it go by that.)
        let mut lines = self.other.remove(photo).unwrap_or_default();
        develop_engine::keywords::note_change(&mut lines, self.keywords(photo), &words);
        if !lines.is_empty() {
            self.other.insert(photo.to_path_buf(), lines);
        }
        match words.is_empty() {
            true => self.keywords.remove(photo),
            false => self.keywords.insert(photo.to_path_buf(), words),
        };
        self.touch(photo);
    }

    /// Names of the people in the photo.
    pub fn people(&self, photo: &Path) -> &[String] {
        self.people.get(photo).map_or(&[], |v| v.as_slice())
    }

    /// Replace the names of the people in the photo.
    pub fn set_people(&mut self, photo: &Path, names: Vec<String>) {
        self.read_folder_of(photo);
        let names = clean_words(names);
        if names.as_slice() == self.people(photo) {
            return;
        }
        match names.is_empty() {
            true => self.people.remove(photo),
            false => self.people.insert(photo.to_path_buf(), names),
        };
        self.touch(photo);
    }

    /// Before a photo's edit, rating, keywords or names change: its folder's sidecars must have
    /// been read (folders are read in the background), or the photo's sidecar would be written
    /// without what it already says. Read at once if not yet.
    pub fn read_folder_of(&mut self, photo: &Path) {
        if let Some(dir) = photo.parent() {
            if !self.folders.contains(dir) {
                self.load_folder(dir);
            }
        }
    }

    fn touch(&mut self, photo: &Path) {
        self.dirty.insert(photo.to_path_buf());
        self.changed = Some(Instant::now());
    }

    pub fn get(&self, photo: &Path) -> Option<&Saved> {
        self.photos.get(photo)
    }

    /// Store settings for a photo that is not open (pasted settings).
    pub fn put(&mut self, photo: &Path, saved: Saved) {
        self.read_folder_of(photo);
        self.photos.insert(photo.to_path_buf(), saved);
        self.touch(photo);
    }

    /// Star rating, 0 = unrated.
    pub fn rating(&self, photo: &Path) -> u8 {
        self.ratings.get(photo).copied().or_else(|| self.early(photo).map(|e| e.rating)).unwrap_or(0)
    }

    pub fn set_rating(&mut self, photo: &Path, stars: u8) {
        self.read_folder_of(photo);
        let seen = self.rated.get(photo).copied();
        let mut changed = self.put_rating(photo, stars);
        // Stars set by hand are the user's own: none are Quick rating's any more, while the
        // checks it counted stay counted (each check gives a star once, ever).
        if let Some(c) = self.checks.get_mut(photo) {
            if c.stars > 0 {
                c.stars = 0;
                if c.is_empty() {
                    self.checks.remove(photo);
                }
                changed = true;
            }
        }
        if changed {
            self.rated.insert(photo.to_path_buf(), stars_changed_now(seen));
            self.touch(photo);
        }
    }

    /// Stars changed by Quick rating: when a person last gave the photo stars stays noted, so
    /// that person's stars are never taken for older ones.
    fn put_quick_rating(&mut self, photo: &Path, stars: u8) {
        let before = self.rating(photo);
        match quick_stars_time(self.rated.get(photo).copied(), before).filter(|t| *t > 0 || stars > 0) {
            Some(time) => self.rated.insert(photo.to_path_buf(), time),
            None => self.rated.remove(photo),
        };
        self.put_rating(photo, stars);
    }

    fn put_rating(&mut self, photo: &Path, stars: u8) -> bool {
        if stars == 0 {
            self.ratings.remove(photo).is_some()
        } else {
            self.ratings.insert(photo.to_path_buf(), stars.min(5)) != Some(stars.min(5))
        }
    }

    /// What Quick rating has done to the photo.
    pub fn checks(&self, photo: &Path) -> develop_engine::dvlp::Checks {
        self.checks.get(photo).or_else(|| self.early(photo).map(|e| &e.checks)).cloned().unwrap_or_default()
    }

    /// Quick rating: the photo passed `new` checks (none counted for it before). They are
    /// counted, and one star is added on top of the photo's stars unless it has 5 already.
    /// Returns whether a star was added.
    pub fn add_quick_star(&mut self, photo: &Path, new: &[String]) -> u8 {
        self.read_folder_of(photo);
        let rating = self.rating(photo);
        let mut c = self.checks(photo);
        let mut passed = 0u8;
        for n in new {
            if !c.counted.contains(n) {
                c.counted.push(n.clone());
                passed += 1;
            }
        }
        // One star per newly passed check, 5 stars at most.
        let added = passed.min(5u8.saturating_sub(rating));
        if added > 0 {
            c.stars += added;
            self.put_quick_rating(photo, rating + added);
        }
        self.checks.insert(photo.to_path_buf(), c);
        self.touch(photo);
        added
    }

    /// Take back what one Quick rating run did to the photo: its star (if the photo still has
    /// stars from Quick rating) and the checks it counted, so they may count again.
    pub fn undo_quick_star(&mut self, photo: &Path, run: &[String], added: u8) {
        self.read_folder_of(photo);
        let mut c = self.checks(photo);
        c.counted.retain(|n| !run.contains(n));
        let back = added.min(c.stars);
        if back > 0 {
            c.stars -= back;
            let rating = self.rating(photo);
            self.put_quick_rating(photo, rating.saturating_sub(back));
        }
        match c.is_empty() {
            true => self.checks.remove(photo),
            false => self.checks.insert(photo.to_path_buf(), c),
        };
        self.touch(photo);
    }

    /// Take off every star Quick rating gave the photo, and let its checks count again.
    pub fn remove_quick_stars(&mut self, photo: &Path) {
        self.read_folder_of(photo);
        let c = self.checks(photo);
        if c.is_empty() {
            return;
        }
        let rating = self.rating(photo);
        self.put_quick_rating(photo, rating.saturating_sub(c.stars));
        self.checks.remove(photo);
        self.touch(photo);
    }

    /// The photo's saved versions, oldest first.
    pub fn versions(&self, photo: &Path) -> &[Version] {
        match self.versions.get(photo) {
            Some(v) => v.as_slice(),
            None => self.early(photo).map_or(&[], |e| e.versions.as_slice()),
        }
    }

    /// Replace the photo's saved versions.
    pub fn set_versions(&mut self, photo: &Path, versions: Vec<Version>) {
        self.read_folder_of(photo);
        if versions.as_slice() == self.versions(photo) {
            return;
        }
        match versions.is_empty() {
            true => self.versions.remove(photo),
            false => self.versions.insert(photo.to_path_buf(), versions),
        };
        self.touch(photo);
    }

    pub fn contains(&self, photo: &Path) -> bool {
        self.photos.contains_key(photo) || self.early(photo).is_some_and(|e| e.saved.is_some())
    }

    /// Record `photo`'s current settings; a photo back at its defaults is forgotten.
    pub fn update(&mut self, photo: &Path, current: &Saved, defaults: &Saved) {
        self.read_folder_of(photo);
        if current == defaults {
            if self.photos.remove(photo).is_some() {
                self.phone.remove(photo);
                self.touch(photo);
            }
        } else if self.photos.get(photo) != Some(current) {
            self.photos.insert(photo.to_path_buf(), current.clone());
            // Edited here now: no longer the phone's edit.
            self.phone.remove(photo);
            self.touch(photo);
        }
    }

    /// The phone that made the photo's current edit, and when (seconds since 1970).
    pub fn edited_on_phone(&self, photo: &Path) -> Option<&(String, u64)> {
        self.phone.get(photo).or_else(|| self.early(photo).and_then(|e| e.phone.as_ref()))
    }

    /// True while there are changes not yet written (or still being written).
    pub fn pending(&self) -> bool {
        self.changed.is_some() || self.writer.in_flight > 0
    }

    /// Write changed photos' sidecars once changes have settled, or at once with `now`. The
    /// writing happens on the writer's thread; with `now` this waits until it is done (for
    /// quitting, and before sidecars are copied or moved).
    pub fn flush(&mut self, now: bool) {
        self.send(now);
        if now {
            self.wait();
        }
        self.collect();
        self.write_central();
    }

    /// Hand every change to the writer at once, without waiting for it (opening another photo).
    pub fn save_soon(&mut self) {
        self.send(true);
        self.collect();
        self.write_central();
    }

    fn send(&mut self, now: bool) {
        let Some(changed) = self.changed else { return };
        if !now && changed.elapsed() < WRITE_DELAY {
            return;
        }
        self.changed = None;
        let dirty = std::mem::take(&mut self.dirty);
        let count = dirty.len();
        for (i, photo) in dirty.into_iter().enumerate() {
            let sidecar = sidecar_path(&photo);
            crate::freeze::step(format!("handing .dvlp file {} of {count} to the writer: {}", i + 1, sidecar.display()));
            let (saved, rating) = (self.photos.get(&photo), self.rating(&photo));
            let legacy = sidecar_with(&photo, LEGACY_SIDECAR_EXTENSION);
            let versions = self.versions(&photo);
            let (keywords, people) = (self.keywords(&photo), self.people(&photo));
            if saved.is_none() && rating == 0 && versions.is_empty() && keywords.is_empty() && people.is_empty() && !self.rated.contains_key(&photo) && !self.checks.contains_key(&photo) && !self.other.contains_key(&photo) {
                // Nothing left to remember: no sidecar, no central entry.
                self.central_changed |= self.central.remove(&photo);
                let before = self.known.insert(photo.clone(), String::new());
                self.writer.send(WriteJob { photo, sidecar, legacy, text: None, before });
                continue;
            }
            let mut text = format!("{SIDECAR_HEADER}\n");
            // The settings by name beside them (version 2, off until every app reads it; see
            // dvlp::named_line): written fresh, in place of the one read from the file.
            let named = develop_engine::dvlp::write_named();
            if let Some(saved) = saved {
                text.push_str(&format!("settings\t{}\n", saved_fields(saved)));
                if named {
                    let extra = develop_engine::dvlp::parse_sidecar(&self.other.get(&photo).map(|l| l.join("\n")).unwrap_or_default()).named_extra;
                    text.push_str(&develop_engine::dvlp::named_line(saved, &extra));
                    text.push('\n');
                }
            }
            if rating > 0 {
                text.push_str(&format!("rating\t{rating}\n"));
            }
            if let Some(time) = self.rated.get(&photo) {
                text.push_str(&rated_line(*time, rating));
                text.push('\n');
            }
            if let Some(line) = self.checks.get(&photo).and_then(|c| c.line()) {
                text.push_str(&line);
                text.push('\n');
            }
            if !keywords.is_empty() {
                text.push_str(&format!("keywords\t{}\n", keywords.join("\t")));
            }
            if !people.is_empty() {
                text.push_str(&format!("people\t{}\n", people.join("\t")));
            }
            for v in versions {
                text.push_str(&format!("version\t{}\t{}\t{}\n", clean_name(&v.name), v.time, saved_fields(&v.saved)));
            }
            if let Some(star) = self.star.get(&photo) {
                text.push_str(&format!("star\t{}\n", clean_name(star)));
            }
            if let Some((name, time)) = self.phone.get(&photo) {
                text.push_str(&format!("phone\t{}\t{time}\n", clean_name(name)));
            }
            for line in removed_lines(saved, versions) {
                text.push_str(&line);
                text.push('\n');
            }
            for line in self.other.get(&photo).into_iter().flatten().filter(|l| !(named && l.starts_with("named\t"))) {
                text.push_str(line);
                text.push('\n');
            }
            // Known now, so the folder watcher doesn't take Develop's own save for a change.
            let before = self.known.insert(photo.clone(), text.clone());
            self.writer.send(WriteJob { photo, sidecar, legacy, text: Some(text), before });
        }
    }

    /// Edit files Develop couldn't read that were given another name since last asked, to tell
    /// the user about.
    pub fn take_kept_aside(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.kept_aside)
    }

    /// Wait until the writer has written everything handed to it.
    fn wait(&mut self) {
        while self.writer.in_flight > 0 {
            crate::freeze::step(format!("waiting for {} .dvlp files to be written", self.writer.in_flight));
            let Some(result) = self.writer.done.as_ref().and_then(|rx| rx.recv().ok()) else {
                self.writer.in_flight = 0;
                break;
            };
            self.writer.in_flight -= 1;
            self.written(result);
        }
    }

    /// Take in what the writer has finished.
    fn collect(&mut self) {
        while let Some(result) = self.writer.done.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.writer.in_flight = self.writer.in_flight.saturating_sub(1);
            self.written(result);
        }
    }

    fn written(&mut self, (job, Wrote { ok, kept, more }): (WriteJob, Wrote)) {
        self.kept_aside.extend(kept);
        if ok && more {
            self.late.photos.insert(job.photo.clone());
        }
        if let Some(n) = self.writer.busy.get_mut(&job.photo) {
            *n -= 1;
            if *n == 0 {
                self.writer.busy.remove(&job.photo);
            }
        }
        if job.text.is_none() {
            return;
        }
        if ok {
            self.central_changed |= self.central.remove(&job.photo);
        } else {
            // The folder cannot be written (a card, a read-only disk): keep it centrally, and
            // the file still says what it said before.
            match job.before {
                Some(before) => self.known.insert(job.photo.clone(), before),
                None => self.known.remove(&job.photo),
            };
            self.central.insert(job.photo);
            self.central_changed = true;
        }
    }

    fn write_central(&mut self) {
        if !self.central_changed {
            return;
        }
        self.central_changed = false;
        let Some(file) = &self.file else { return };
        let mut lines: Vec<String> = Vec::new();
        for photo in &self.central {
            if let Some(saved) = self.photos.get(photo) {
                lines.push(format!("{}\t{}\n", photo.display(), saved_fields(saved)));
            }
            if let Some(stars) = self.ratings.get(photo) {
                lines.push(format!("*rating\t{}\t{stars}\n", photo.display()));
            }
        }
        lines.sort();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        write_whole(file, &lines.concat());
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.flush(true);
    }
}

/// What was showing when the app was last closed: the folder in the filmstrip and the open
/// photo. Kept in `session.tsv`.
pub struct Session {
    file: Option<PathBuf>,
    pub folder: Option<PathBuf>,
    pub photo: Option<PathBuf>,
}

impl Session {
    pub fn load() -> Self {
        let file = store_file().and_then(|f| Some(f.parent()?.join("session.tsv")));
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).filter(|v| !v.is_empty()).map(PathBuf::from);
        Self { folder: value("folder\t"), photo: value("photo\t"), file }
    }

    /// Record the current folder and photo, writing the file when either changed.
    pub fn remember(&mut self, folder: Option<&Path>, photo: Option<&Path>) {
        if self.folder.as_deref() == folder && self.photo.as_deref() == photo {
            return;
        }
        self.folder = folder.map(Path::to_path_buf);
        self.photo = photo.map(Path::to_path_buf);
        let Some(file) = &self.file else { return };
        let show = |p: &Option<PathBuf>| p.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, format!("folder\t{}\nphoto\t{}\n", show(&self.folder), show(&self.photo)));
    }
}
/// What the Tag room remembers: its place, view and size of faces, sorting and least number of
/// photos (see `Tag::kept`), and what they are the first time.
pub const TAG_KEPT: usize = 11;
pub const TAG_FIRST: [f32; TAG_KEPT] = [0.0, 0.0, 0.0, 120.0, 132.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0];

/// How the window was laid out: the room, the panels and their widths, the filmstrip's height
/// and the thumbnail size. Kept in `layout.tsv`.
pub struct Layout {
    file: Option<PathBuf>,
    pub left_width: f32,
    pub right_width: f32,
    pub strip_height: f32,
    /// The Choose room (the grid view, up to 0.6.8), else Edit.
    pub grid: bool,
    pub grid_card: f32,
    /// The filmstrip in Edit, and the details in Choose.
    pub strip: bool,
    pub details: bool,
    pub details_width: f32,
    /// How the Tag room was left (see `Tag::kept`).
    pub tag: [f32; TAG_KEPT],
    /// One room at a time, two side by side, or two windows; how wide the photos are beside
    /// Edit (0: not dragged yet), and where the two windows were.
    pub displays: crate::displays::Displays,
    pub library_width: f32,
    pub main_place: crate::displays::Place,
    pub library_place: crate::displays::Place,
    written: String,
}

impl Layout {
    pub fn load() -> Self {
        let file = store_file().and_then(|f| Some(f.parent()?.join("layout.tsv")));
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let value = |key: &str, default: f32| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('\t')?.trim().parse::<f32>().ok()).unwrap_or(default);
        let mut l = Self {
            left_width: value("left_width", 240.0),
            right_width: value("right_width", 300.0),
            strip_height: value("strip_height", 0.0),
            // (Nothing remembered yet: photos are chosen first.)
            grid: value("grid", 1.0) > 0.5,
            grid_card: value("grid_card", 160.0),
            strip: value("strip", 1.0) > 0.5,
            details: value("details", 1.0) > 0.5,
            details_width: value("details_width", 262.0),
            tag: std::array::from_fn(|i| value(&format!("tag_{i}"), TAG_FIRST[i])),
            displays: crate::displays::Displays::from_kept(value("displays", 0.0)),
            library_width: value("library_width", 0.0),
            main_place: std::array::from_fn(|i| value(&format!("main_place_{i}"), 0.0)),
            library_place: std::array::from_fn(|i| value(&format!("library_place_{i}"), 0.0)),
            written: String::new(),
            file,
        };
        l.written = l.text();
        l
    }

    fn text(&self) -> String {
        let mut text = format!(
            "left_width\t{:.0}\nright_width\t{:.0}\nstrip_height\t{:.0}\ngrid\t{}\ngrid_card\t{:.0}\nstrip\t{}\ndetails\t{}\ndetails_width\t{:.0}\n",
            self.left_width, self.right_width, self.strip_height, self.grid as u8, self.grid_card, self.strip as u8, self.details as u8, self.details_width
        );
        for (i, v) in self.tag.iter().enumerate() {
            text += &format!("tag_{i}\t{v}\n");
        }
        text += &format!("displays\t{}\nlibrary_width\t{:.0}\n", self.displays as u8, self.library_width);
        for (name, place) in [("main_place", self.main_place), ("library_place", self.library_place)] {
            for (i, v) in place.iter().enumerate() {
                text += &format!("{name}_{i}\t{v:.0}\n");
            }
        }
        text
    }

    /// Write the file if anything changed since it was last written.
    pub fn save_if_changed(&mut self) {
        let text = self.text();
        if text == self.written {
            return;
        }
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if std::fs::write(file, &text).is_ok() {
            self.written = text;
        }
    }
}

/// The release the user chose to skip in the update dialog, kept in `update-skip.txt`.
pub fn skipped_update() -> Option<String> {
    let file = store_file()?.parent()?.join("update-skip.txt");
    std::fs::read_to_string(file).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

pub fn skip_update(version: &str) {
    if let Some(file) = store_file().and_then(|f| Some(f.parent()?.join("update-skip.txt"))) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, version);
    }
}

/// Network computers and shares the user added or opened photos from, kept in
/// `network.tsv` (one address per line, such as `\\server` or `\\server\photos`).
pub struct NetworkPlaces {
    file: Option<PathBuf>,
    pub list: Vec<String>,
}

impl NetworkPlaces {
    pub fn load() -> Self {
        let file = store_file().and_then(|f| Some(f.parent()?.join("network.tsv")));
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let list = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
        Self { file, list }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, self.list.iter().map(|l| format!("{l}\n")).collect::<String>());
    }

    /// Add an address (ignoring case for duplicates). Returns true when it was new.
    pub fn add(&mut self, address: &str) -> bool {
        let address = address.trim();
        if address.is_empty() || self.list.iter().any(|l| l.eq_ignore_ascii_case(address)) {
            return false;
        }
        self.list.push(address.to_owned());
        self.save();
        true
    }

    /// Forget every address for `host`.
    pub fn remove_host(&mut self, host: &str) {
        self.list.retain(|l| crate::network::parse_address(l).map_or(true, |(h, _)| !h.eq_ignore_ascii_case(host)));
        self.save();
    }
}

/// Crop ratios the user saved, kept in `crop-presets.tsv` (name, width, height per line).
pub struct CropPresets {
    file: Option<PathBuf>,
    pub list: Vec<(String, f32, f32)>,
}

impl CropPresets {
    pub fn load() -> Self {
        let file = store_file().and_then(|f| Some(f.parent()?.join("crop-presets.tsv")));
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let list = text
            .lines()
            .filter_map(|line| {
                let mut f = line.split('\t');
                let name = f.next().filter(|n| !n.is_empty())?.to_owned();
                let w = f.next()?.parse::<f32>().ok().filter(|v| *v > 0.0)?;
                let h = f.next()?.parse::<f32>().ok().filter(|v| *v > 0.0)?;
                Some((name, w, h))
            })
            .collect();
        Self { file, list }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self.list.iter().map(|(n, w, h)| format!("{}\t{w}\t{h}\n", n.replace(['\t', '\n'], " "))).collect();
        let _ = std::fs::write(file, text);
    }

    /// Add a ratio, replacing one of the same name.
    pub fn add(&mut self, name: &str, w: f32, h: f32) {
        let name = name.trim();
        if name.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        match self.list.iter_mut().find(|(n, _, _)| n == name) {
            Some(entry) => *entry = (name.to_owned(), w, h),
            None => self.list.push((name.to_owned(), w, h)),
        }
        self.save();
    }

    pub fn remove(&mut self, name: &str) {
        self.list.retain(|(n, _, _)| n != name);
        self.save();
    }
}

/// A develop preset: a name, whether it carries white balance, and the settings it applies.
#[derive(Clone, PartialEq, Debug)]
pub struct Preset {
    pub name: String,
    /// Apply the preset's white balance (temperature and tint) too.
    pub white_balance: bool,
    pub saved: Saved,
}

/// The user's develop presets, kept in `develop-presets.tsv` in the settings folder.
pub struct Presets {
    file: Option<PathBuf>,
    pub list: Vec<Preset>,
}

impl Presets {
    pub fn load() -> Self {
        let file = settings_dir().map(|d| d.join("develop-presets.tsv"));
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        let list = text
            .lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let (name, wb, fields) = (parts.next()?, parts.next()?, parts.next()?);
                let (_, saved) = parse_line(&format!("photo\t{fields}"))?;
                Some(Preset { name: clean_name(name), white_balance: wb == "1", saved })
            })
            .collect();
        Self { file, list }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text: String = self.list.iter().map(|p| format!("{}\t{}\t{}\n", clean_name(&p.name), p.white_balance as u8, saved_fields(&p.saved))).collect();
        write_whole(file, &text);
    }

    /// Add a preset, replacing one with the same name.
    pub fn add(&mut self, preset: Preset) {
        self.list.retain(|p| !p.name.eq_ignore_ascii_case(&preset.name));
        self.list.push(preset);
        self.list.sort_by_key(|p| p.name.to_lowercase());
        self.save();
    }

    pub fn remove(&mut self, name: &str) {
        self.list.retain(|p| p.name != name);
        self.save();
    }

    pub fn get(&self, name: &str) -> Option<&Preset> {
        self.list.iter().find(|p| p.name.eq_ignore_ascii_case(name))
    }
}

impl Preset {
    /// `target` with this preset applied: the tone, presence, colour, curve, mixer, detail and
    /// profile settings (and white balance if the preset carries it). Crop, rotation, lens
    /// correction, retouching and AI denoise stay as they are.
    pub fn apply_to(&self, target: &Saved) -> Saved {
        let p = &self.saved;
        let mut out = target.clone();
        for i in 1..VALUES {
            out.values[i] = p.values[i];
        }
        if self.white_balance {
            out.values[0] = p.values[0];
            out.tint = p.tint;
        }
        if !p.profile.is_empty() {
            out.profile = p.profile.clone();
            out.shadow_fade = p.shadow_fade;
        }
        out.sharpen = p.sharpen;
        out.presence = p.presence;
        out.curve = p.curve.clone();
        out.regions = p.regions;
        out.hsl = p.hsl;
        out.mono = p.mono;
        out.mono_mix = p.mono_mix;
        out
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_people_line_changes_alone() {
        let dir = std::env::temp_dir().join(format!("develop-people-line-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        // A sidecar with a rating and keywords, and someone already named.
        std::fs::write(sidecar_path(&photo), "Develop settings	1
rating	4
keywords	beach
people	Jane
").unwrap();
        assert!(write_people_line(&photo, &["Talia".to_owned(), "Jane".to_owned()]));
        let develop_engine::library::Words { rating, keywords, people, .. } = read_tags(&photo);
        assert_eq!((rating, keywords), (4, vec!["beach".to_owned()]));
        let mut people = people;
        people.sort();
        assert_eq!(people, vec!["Jane".to_owned(), "Talia".to_owned()]);
        // No sidecar yet: one is made with just the names.
        let other = dir.join("DSC00002.ARW");
        assert!(write_people_line(&other, &["Talia".to_owned()]));
        assert_eq!(read_tags(&other).people, vec!["Talia".to_owned()]);
        // No names and nothing else: no sidecar.
        assert!(write_people_line(&other, &[]));
        assert!(!sidecar_path(&other).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn when_the_stars_were_given_is_kept() {
        let dir = std::env::temp_dir().join(format!("develop-rated-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        let mut store = Store::load();
        store.file = None;
        let said = |store: &mut Store| {
            store.flush(true);
            let side = parse_sidecar(&std::fs::read_to_string(sidecar_path(&photo)).unwrap_or_default());
            (side.rating, side.stars_time())
        };
        // Quick rating's star is nobody's; a person's has its time, which a later quick star keeps.
        store.add_quick_star(&photo, &["focus".to_owned()]);
        assert_eq!(said(&mut store), (1, Some(0)));
        store.set_rating(&photo, 3);
        let (stars, time) = said(&mut store);
        assert!(stars == 3 && time.unwrap() + 60 > now_seconds());
        store.add_quick_star(&photo, &["eyes".to_owned()]);
        assert_eq!(said(&mut store), (4, time));
        // Taken off: that is remembered too, also by a Develop that reads the file afresh.
        store.set_rating(&photo, 0);
        assert!(said(&mut store).1 > time);
        let mut again = Store::load();
        again.file = None;
        again.load_folder(&dir);
        again.set_keywords(&photo, vec!["beach".into()]);
        assert!(said(&mut again).1 > time);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A keyword taken off is remembered in the photo's file, also when nothing else is left in
    /// it, so a phone that still has it doesn't bring it back.
    #[test]
    fn a_keyword_taken_off_is_remembered() {
        let dir = std::env::temp_dir().join(format!("develop-keyword-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        std::fs::write(&photo, b"raw").unwrap();
        let mut store = Store::load();
        store.file = None;
        store.load_folder(&dir);
        store.set_keywords(&photo, vec!["beach".into()]);
        store.flush(true);
        let phone = std::fs::read_to_string(sidecar_path(&photo)).unwrap();
        store.set_keywords(&photo, vec![]);
        store.flush(true);
        assert_eq!(apply_phone_edit(&photo, &phone, "Phone", now_seconds() + 10), TakenIn::Now);
        assert!(store.reload_sidecar(&photo));
        assert!(store.keywords(&photo).is_empty());
        // Added here again: that is newer than the phone's.
        store.set_keywords(&photo, vec!["Beach".into()]);
        store.flush(true);
        assert_eq!(apply_phone_edit(&photo, &phone, "Phone", now_seconds() + 20), TakenIn::Now);
        store.reload_sidecar(&photo);
        assert_eq!(store.keywords(&photo), ["Beach".to_owned()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn sample() -> Saved {
        let line = format!("photo\t{}", "5500\t0.5\t1\t0\t0\t0\t0\t0\t0\t0\tStandard");
        parse_line(&line).map(|(_, s)| s).expect("sample settings")
    }

    #[test]
    fn what_was_removed_is_saved_and_taken_off_again() {
        let dir = std::env::temp_dir().join(format!("develop-removed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("a.ARW");
        std::fs::write(&photo, "x").unwrap();
        let one = develop_engine::removals::from_field("0,ab,|0,0.05,0.5,0.5");
        let read = || parse_sidecar(&std::fs::read_to_string(sidecar_path(&photo)).unwrap());
        let mut store = Store::load();
        store.load_folder(&dir);
        store.put(&photo, Saved { removals: one.clone(), ..sample() });
        store.flush(true);
        assert_eq!(read().saved.unwrap().removals, one);
        // Another copy of Develop reads it, puts the thing back and saves: no line is left over.
        let mut again = Store::load();
        again.load_folder(&dir);
        assert_eq!(again.get(&photo).unwrap().removals, one);
        again.put(&photo, sample());
        again.flush(true);
        assert!(read().saved.unwrap().removals.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keywords_and_people_round_trip() {
        let text = format!("{SIDECAR_HEADER}
rating	3
keywords	wedding	Wedding	car	 
people	Talia	Miguel
");
        let side = parse_sidecar(&text);
        assert_eq!(side.rating, 3);
        assert_eq!(side.keywords, vec!["wedding".to_owned(), "car".to_owned()], "repeats and blanks dropped");
        assert_eq!(side.people, vec!["Talia".to_owned(), "Miguel".to_owned()]);
        assert!(side.saved.is_none());
    }

    #[test]
    fn masks_round_trip() {
        let mut a = sample();
        let mut m = crate::masks::Mask::new("Sky".into());
        m.values[crate::masks::EXPOSURE] = -1.0;
        m.strokes.push(crate::masks::Stroke { points: vec![[0.2, 0.1], [0.6, 0.12]], radius: 0.1, feather: 0.5, flow: 1.0, erase: false, auto: true, shape: Default::default() });
        a.masks.push(m);
        a.transform = [-25.5, 10.0, 5.0, 90.0, -3.0, 4.0];
        let (_, back) = parse_line(&format!("photo	{}", saved_fields(&a))).expect("parses");
        assert_eq!(back.masks, a.masks);
        assert_eq!(back.transform, a.transform);
        assert_eq!(sample().transform, crate::transform::DEFAULT, "older lines have no perspective");
        assert_eq!(back.sharpen, a.sharpen, "fields before the masks still read");
        // A line from before masks has none.
        assert!(sample().masks.is_empty());
    }

    #[test]
    fn versions_round_trip() {
        let mut a = sample();
        a.values[1] = 1.25;
        a.mono = true;
        a.mono_mix[2] = 40.0;
        let text = format!("{SIDECAR_HEADER}\nsettings\t{}\nversion\tWarm look\t1700000000\t{}\n", saved_fields(&a), saved_fields(&a));
        let side = parse_sidecar(&text);
        let (saved, versions) = (side.saved, side.versions);
        assert_eq!(saved.as_ref(), Some(&a));
        assert_eq!(versions.len(), 1);
        assert_eq!(versions[0].name, "Warm look");
        assert_eq!(versions[0].time, 1_700_000_000);
        assert_eq!(versions[0].saved, a);
    }

    #[test]
    fn preset_keeps_crop_and_spots() {
        let mut look = sample();
        look.values[1] = 2.0;
        look.crop = [0.1, 0.1, 0.9, 0.9];
        let preset = Preset { name: "Look".into(), white_balance: false, saved: look };
        let mut target = sample();
        target.crop = [0.0, 0.2, 1.0, 0.8];
        target.values[0] = 3200.0;
        let out = preset.apply_to(&target);
        assert_eq!(out.values[1], 2.0);
        assert_eq!(out.crop, [0.0, 0.2, 1.0, 0.8]);
        assert_eq!(out.values[0], 3200.0, "white balance only when the preset carries it");
    }

    /// A sidecar changed by another program is taken in, Develop's own saves are not, and a
    /// photo kept only in the central file is not wiped for having no sidecar.
    #[test]
    fn outside_changes_are_taken_in() {
        let dir = std::env::temp_dir().join(format!("develop-test-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        let central = dir.join("DSC00002.ARW");
        let mut store = Store {
            file: None,
            photos: HashMap::from([(central.clone(), sample())]),
            ratings: HashMap::new(),
            rated: HashMap::new(),
            phone: HashMap::new(),
            star: HashMap::new(),
            checks: HashMap::new(),
            other: HashMap::new(),
            versions: HashMap::new(),
            keywords: HashMap::new(),
            people: HashMap::new(),
            central: HashSet::from([central.clone()]),
            central_changed: false,
            folders: HashSet::new(),
            dirty: HashSet::new(),
            changed: None,
            known: HashMap::new(),
            writer: Writer::default(),
            early: HashMap::new(),
            kept_aside: Vec::new(),
            late: Late::default(),
        };
        // Develop's own save is not a change.
        let mut mine = sample();
        mine.values[1] = 0.5;
        store.put(&photo, mine.clone());
        store.set_rating(&photo, 2);
        store.flush(true);
        assert!(!store.reload_sidecar(&photo));
        // Another program's save wins, even over a change not yet written.
        let mut theirs = sample();
        theirs.values[1] = -0.3;
        store.put(&photo, mine.clone());
        let text = format!("{SIDECAR_HEADER}
settings	{}
rating	4
", saved_fields(&theirs));
        std::fs::write(sidecar_path(&photo), text).unwrap();
        assert!(store.reload_sidecar(&photo));
        assert_eq!(store.get(&photo), Some(&theirs));
        assert_eq!(store.rating(&photo), 4);
        assert!(!store.dirty.contains(&photo));
        assert!(!store.reload_sidecar(&photo), "read once");
        // Removed by the other program: back to nothing.
        std::fs::remove_file(sidecar_path(&photo)).unwrap();
        assert!(store.reload_sidecar(&photo));
        assert_eq!(store.get(&photo), None);
        assert_eq!(store.rating(&photo), 0);
        // The central-only photo keeps its settings.
        assert!(store.photos_in(&dir).contains(&central));
        assert!(!store.reload_sidecar(&central));
        assert!(store.contains(&central));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sidecars_are_written_off_the_window_thread() {
        let dir = std::env::temp_dir().join(format!("develop-test-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = Store {
            file: None,
            phone: HashMap::new(),
            star: HashMap::new(),
            checks: HashMap::new(),
            other: HashMap::new(),
            photos: HashMap::new(),
            ratings: HashMap::new(),
            rated: HashMap::new(),
            versions: HashMap::new(),
            keywords: HashMap::new(),
            people: HashMap::new(),
            central: HashSet::new(),
            central_changed: false,
            folders: HashSet::new(),
            dirty: HashSet::new(),
            changed: None,
            known: HashMap::new(),
            writer: Writer::default(),
            early: HashMap::new(),
            kept_aside: Vec::new(),
            late: Late::default(),
        };
        // Naming someone in 800 photos: the window only hands the files over.
        let photos: Vec<PathBuf> = (0..800).map(|i| dir.join(format!("DSC{i:05}.ARW"))).collect();
        for photo in &photos {
            store.set_people(photo, vec!["Ana".to_owned()]);
        }
        store.save_soon();
        // Develop's own saves, even those still being written, are not outside changes.
        assert!(!store.reload_sidecar(&photos[799]));
        store.flush(true);
        assert!(!store.pending());
        for photo in &photos {
            let text = std::fs::read_to_string(sidecar_path(photo)).unwrap();
            assert!(text.contains("people\tAna"), "{}", photo.display());
            assert!(!store.reload_sidecar(photo));
        }
        // A later change to the same photo lands last.
        store.set_people(&photos[0], vec!["Ben".to_owned()]);
        store.save_soon();
        store.set_people(&photos[0], vec!["Cy".to_owned()]);
        store.flush(true);
        assert!(std::fs::read_to_string(sidecar_path(&photos[0])).unwrap().contains("people\tCy"));
        // A folder that cannot be written keeps the photo centrally.
        let gone = dir.join("not-there").join("DSC99999.ARW");
        store.set_rating(&gone, 3);
        store.flush(true);
        assert!(store.central.contains(&gone));
        assert!(!store.known.contains_key(&gone));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_change_before_the_folder_is_read_keeps_the_sidecar() {
        let dir = std::env::temp_dir().join(format!("develop-test-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        std::fs::write(&photo, b"").unwrap();
        let mut edit = sample();
        edit.values[1] = 0.7;
        std::fs::write(sidecar_path(&photo), format!("{SIDECAR_HEADER}\nsettings\t{}\n", saved_fields(&edit))).unwrap();
        let mut store = Store {
            file: None,
            phone: HashMap::new(),
            star: HashMap::new(),
            checks: HashMap::new(),
            other: HashMap::new(),
            photos: HashMap::new(),
            ratings: HashMap::new(),
            rated: HashMap::new(),
            versions: HashMap::new(),
            keywords: HashMap::new(),
            people: HashMap::new(),
            central: HashSet::new(),
            central_changed: false,
            folders: HashSet::new(),
            dirty: HashSet::new(),
            changed: None,
            known: HashMap::new(),
            writer: Writer::default(),
            early: HashMap::new(),
            kept_aside: Vec::new(),
            late: Late::default(),
        };
        // Rated while its folder is still being read in the background.
        store.set_rating(&photo, 4);
        store.flush(true);
        let text = std::fs::read_to_string(sidecar_path(&photo)).unwrap();
        assert!(text.contains("rating\t4"));
        assert_eq!(parse_sidecar(&text).saved, Some(edit));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edit_file_that_cant_be_read_is_never_replaced() {
        let dir = std::env::temp_dir().join(format!("develop-test-unreadable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        let phone = format!("{SIDECAR_HEADER}\nsettings\t{}\n", saved_fields(&sample()));
        let newer = b"Develop settings\t9\nsettings\tin a way made later\n".to_vec();
        let damaged = format!("{SIDECAR_HEADER}\nsettings\t5200\t0.").into_bytes();
        let not_text = vec![0xff, 0xfe, 0x00, 0x9f, 0x41];
        for bytes in [newer, damaged, not_text] {
            std::fs::write(sidecar_path(&photo), &bytes).unwrap();
            assert_eq!(apply_phone_edit(&photo, &phone, "Pixel", 10), TakenIn::NotYet);
            assert_eq!(std::fs::read(sidecar_path(&photo)).unwrap(), bytes, "a phone edit");
            assert!(!write_people_line(&photo, &["Talia".to_owned()]));
            assert_eq!(std::fs::read(sidecar_path(&photo)).unwrap(), bytes, "names of people");
        }
        // An empty file holds nothing to lose.
        std::fs::write(sidecar_path(&photo), b"").unwrap();
        assert_eq!(apply_phone_edit(&photo, &phone, "Pixel", 10), TakenIn::Now);
        assert_eq!(apply_phone_edit(&photo, &phone, "Pixel", 10), TakenIn::Already);
        assert_eq!(parse_sidecar(&std::fs::read_to_string(sidecar_path(&photo)).unwrap()).phone, Some(("Pixel".to_owned(), 10)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_edit_made_here_never_loses_a_file_that_cant_be_read() {
        let dir = std::env::temp_dir().join(format!("develop-test-aside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        std::fs::write(&photo, b"").unwrap();
        let newer = b"Develop settings\t9\nsettings\tin a way made later\n";
        let everything = || std::fs::read_dir(&dir).unwrap().flatten().filter(|e| std::fs::read(e.path()).is_ok_and(|b| b == newer)).count();
        let mut store = Store {
            file: None,
            phone: HashMap::new(),
            star: HashMap::new(),
            checks: HashMap::new(),
            other: HashMap::new(),
            photos: HashMap::new(),
            ratings: HashMap::new(),
            rated: HashMap::new(),
            versions: HashMap::new(),
            keywords: HashMap::new(),
            people: HashMap::new(),
            central: HashSet::new(),
            central_changed: false,
            folders: HashSet::new(),
            dirty: HashSet::new(),
            changed: None,
            known: HashMap::new(),
            writer: Writer::default(),
            early: HashMap::new(),
            kept_aside: Vec::new(),
            late: Late::default(),
        };
        std::fs::write(sidecar_path(&photo), newer).unwrap();
        // Nothing to save: the file is not removed.
        store.load_folder(&dir);
        store.set_rating(&photo, 3);
        store.set_rating(&photo, 0);
        store.flush(true);
        assert_eq!(everything(), 1, "after a save with nothing in it");
        // Something to save: it is saved, and the file kept under another name.
        for (stars, kept) in [(3, 1), (4, 1)] {
            store.set_rating(&photo, stars);
            store.flush(true);
            assert_eq!(everything(), kept, "after a save");
            assert_eq!(read_tags(&photo).rating, stars);
        }
        // Again, with one already kept.
        std::fs::write(sidecar_path(&photo), newer).unwrap();
        store.reload_sidecar(&photo);
        store.set_rating(&photo, 5);
        store.flush(true);
        assert_eq!((everything(), read_tags(&photo).rating), (2, 5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_phones_star_line_survives_a_save_here() {
        let dir = std::env::temp_dir().join(format!("develop-test-star-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00002.ARW");
        std::fs::write(&photo, b"").unwrap();
        let edit = sample();
        let fields = saved_fields(&edit);
        std::fs::write(sidecar_path(&photo), format!("{SIDECAR_HEADER}\nsettings\t{fields}\nversion\tPixel\t5\t{fields}\nstar\tPixel\n")).unwrap();
        let mut store = Store {
            file: None,
            phone: HashMap::new(),
            star: HashMap::new(),
            checks: HashMap::new(),
            other: HashMap::new(),
            photos: HashMap::new(),
            ratings: HashMap::new(),
            rated: HashMap::new(),
            versions: HashMap::new(),
            keywords: HashMap::new(),
            people: HashMap::new(),
            central: HashSet::new(),
            central_changed: false,
            folders: HashSet::new(),
            dirty: HashSet::new(),
            changed: None,
            known: HashMap::new(),
            writer: Writer::default(),
            early: HashMap::new(),
            kept_aside: Vec::new(),
            late: Late::default(),
        };
        store.take_folder(read_folder(&dir));
        store.set_rating(&photo, 2);
        store.flush(true);
        let text = std::fs::read_to_string(sidecar_path(&photo)).unwrap();
        assert!(text.contains("rating\t2") && text.ends_with("star\tPixel\n"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_read_in_parts_shows_stars_early_and_the_whole_folder_counts_once_in() {
        let dir = std::env::temp_dir().join(format!("develop-early-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photos: Vec<PathBuf> = (0..150).map(|i| dir.join(format!("P{i:03}.JPG"))).collect();
        for (i, p) in photos.iter().enumerate() {
            std::fs::write(p, b"").unwrap();
            std::fs::write(sidecar_path(p), format!("{SIDECAR_HEADER}\nrating\t{}\n", i % 5 + 1)).unwrap();
        }
        let mut parts = Vec::new();
        let read = read_folder_in_parts(&dir, |part| parts.push(part));
        assert!(parts.len() >= 2, "handed over in parts");
        assert!(parts.iter().all(|p| p.len() <= PART));
        let mut store = Store {
            file: None,
            photos: HashMap::new(),
            ratings: HashMap::new(),
            rated: HashMap::new(),
            phone: HashMap::new(),
            star: HashMap::new(),
            checks: HashMap::new(),
            other: HashMap::new(),
            versions: HashMap::new(),
            keywords: HashMap::new(),
            people: HashMap::new(),
            central: HashSet::new(),
            central_changed: false,
            folders: HashSet::new(),
            dirty: HashSet::new(),
            changed: None,
            known: HashMap::new(),
            writer: Writer::default(),
            early: HashMap::new(),
            kept_aside: Vec::new(),
            late: Late::default(),
        };
        for part in parts {
            store.take_early(&dir, part);
        }
        assert_eq!(store.rating(&photos[3]), 4, "shown before the folder is taken in");
        store.take_folder(read);
        assert!(store.early.is_empty());
        assert_eq!(store.rating(&photos[3]), 4);
        assert_eq!(store.rating(&photos[149]), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }


    #[test]
    fn an_edit_that_could_not_be_read_is_not_written_over() {
        let dir = std::env::temp_dir().join(format!("develop-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC00001.ARW");
        let side = sidecar_path(&photo);
        let edit = "Develop settings\t1\nrating\t3\nkeywords\tbeach\nversion\tV1\t5\t1\t2\n";
        // The folder can't be reached when it is looked at, then it comes back; stars are given.
        let mut store = Store::kept_nowhere();
        let gone = dir.with_extension("gone");
        std::fs::rename(&dir, &gone).unwrap();
        store.load_folder(&dir);
        assert_eq!(store.rating(&photo), 0);
        std::fs::rename(&gone, &dir).unwrap();
        std::fs::write(&side, edit).unwrap();
        store.set_rating(&photo, 5);
        store.flush(true);
        let now = parse_sidecar(&std::fs::read_to_string(&side).unwrap());
        assert_eq!((now.rating, now.keywords), (5, vec!["beach".to_owned()]));
        assert!(std::fs::read_to_string(&side).unwrap().contains("version\tV1"));
        // What the file had is taken in by itself.
        let again = store.to_read_again();
        assert_eq!(again, vec![photo.clone()]);
        assert!(store.reload_sidecar(&photo));
        assert_eq!(store.keywords(&photo), ["beach".to_owned()]);
        // Seen, then out of reach: what is known stays, and nothing counts as taken off.
        std::fs::rename(&dir, &gone).unwrap();
        assert!(!store.reload_sidecar(&photo));
        assert_eq!((store.rating(&photo), store.keywords(&photo).len()), (5, 1));
        std::fs::rename(&gone, &dir).unwrap();
        // The folder is looked at again until it can be read, and what differs comes in.
        std::fs::write(&side, edit).unwrap();
        let started = Instant::now();
        let again = loop {
            let again = store.to_read_again();
            if !again.is_empty() || started.elapsed().as_secs() > 20 {
                break again;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        assert_eq!(again, vec![photo.clone()]);
        // Really removed: gone here too.
        std::fs::remove_file(&side).unwrap();
        assert!(store.reload_sidecar(&photo));
        assert_eq!(store.rating(&photo), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
