//! Filmstrip: thumbnails of the raw files in the open file's folder.
//!
//! Thumbnails come from the preview JPEG every raw file (ARW, NEF, DNG) carries, so nothing is demosaiced here.
//! They are decoded on a few background threads, and only for the items scrolled into view.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui;

use crate::settings::Store;
pub use develop_engine::files::*;

/// Height thumbnails are decoded to, in pixels (enough for a high-DPI screen).
const THUMB_PX: u32 = 200;
/// Height thumbnails are drawn at, and the room for the file name under each.
/// Side of the square thumbnail cards, and the room for the file name under each.
const CARD: f32 = 96.0;
const LABEL_HEIGHT: f32 = 20.0;
/// Height of the whole panel: header line, thumbnails, names, scroll bar.
pub const PANEL_HEIGHT: f32 = 1.0 + 8.0 + CARD + LABEL_HEIGHT + 8.0;
/// The filmstrip's height can be dragged between these; the thumbnails follow it.
pub const MIN_HEIGHT: f32 = 1.0 + 8.0 + 56.0 + LABEL_HEIGHT + 8.0;
pub const MAX_HEIGHT: f32 = 1.0 + 8.0 + 320.0 + LABEL_HEIGHT + 8.0;
/// Thumbnail sizes in the grid view.
pub const GRID_MIN: f32 = 80.0;
pub const GRID_MAX: f32 = 320.0;
/// Room left above or below a grid card scrolled just into view.
const GRID_MARGIN: f32 = 6.0;

/// How often a card waiting for its picture is drawn again (its shimmer).
const LOADING_FRAME: std::time::Duration = std::time::Duration::from_millis(50);
/// How long one pulse of the shimmer and the rest after it take, in seconds.
const LOADING_SWEEP: f64 = 1.4;

/// A card whose picture is still coming: a soft light that pulses slowly in the empty well, so
/// it is clear something will be there. One filled rectangle a card, and the window is drawn
/// again only while such a card is on screen; it stops when the picture arrives. Cards further
/// along pulse a little later, so the cards read as one wave.
fn loading(ui: &egui::Ui, painter: &egui::Painter, inner: egui::Rect) {
    let time = ui.input(|i| i.time);
    let phase = ((time / LOADING_SWEEP) - (inner.min.x + inner.min.y) as f64 / 2000.0).rem_euclid(1.0) as f32;
    let glow = shimmer(phase);
    if glow > 0.0 {
        painter.rect_filled(inner, 4.0, egui::Color32::from_white_alpha((glow * 14.0) as u8));
    }
    ui.ctx().request_repaint_after(LOADING_FRAME);
}

/// The shimmer's brightness (0 to 1) at `phase` (0 to 1 over one sweep): it rises and falls
/// once in the first half, then rests, so it reads as a pulse and never flickers.
fn shimmer(phase: f32) -> f32 {
    if phase >= 0.5 {
        return 0.0;
    }
    (phase * 2.0 * std::f32::consts::PI).sin().max(0.0)
}

/// The scroll position that shows the span `top..bottom` (in the content) whole, moving from
/// `offset` as little as possible; `None` when it is already in view. A span taller than the
/// view is shown from its top.
fn reveal(top: f32, bottom: f32, offset: f32, view: f32, margin: f32) -> Option<f32> {
    let (top, bottom) = (top - margin, bottom + margin);
    if top < offset {
        Some(top.max(0.0))
    } else if bottom > offset + view {
        Some((bottom - view).min(top).max(0.0))
    } else {
        None
    }
}

/// What one pass of drawing the thumbnails needs to know.
struct Draw<'a> {
    current_index: Option<usize>,
    scroll_to_current: bool,
    generation: u64,
    selection_paths: &'a [PathBuf],
    shown: &'a [usize],
    can_paste: bool,
    /// Side of a photo card.
    card: f32,
    grid: bool,
}

enum Thumb {
    /// Not asked for yet (never scrolled into view).
    None,
    Pending,
    Ready(egui::TextureHandle),
    Failed,
}

/// Small thumbnails from the Develop server for the cards on screen, a screenful at a time, so a
/// folder on a file server fills in at once while this computer makes its own.
struct Small {
    ask: mpsc::Sender<(u64, Vec<(usize, PathBuf)>)>,
    answers: Receiver<SmallAnswer>,
    /// A request is on its way: the next goes when it is answered.
    busy: bool,
    /// Cards drawn this frame that have no picture yet.
    wanted: Vec<(usize, PathBuf)>,
    /// Photos not to ask for (again), by position, at this `generation` of the folder.
    settled: std::collections::HashSet<usize>,
    generation: u64,
}

struct SmallAnswer {
    generation: u64,
    pictures: Vec<(usize, egui::ColorImage)>,
    /// Photos the server is still making: asked for again if still on screen.
    later: Vec<usize>,
}

/// How long the server may take over thumbnails it hasn't made yet, before it sends what it has.
const SMALL_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
/// Most photos in one request.
const SMALL_BATCH: usize = 120;
/// After a server that can't be reached or is too old, no asking for this long.
const SMALL_REST: std::time::Duration = std::time::Duration::from_secs(60);

impl Small {
    fn new(ctx: &egui::Context) -> Self {
        let (ask, asked) = mpsc::channel::<(u64, Vec<(usize, PathBuf)>)>();
        let (tell, answers) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            crate::workers::lower_priority();
            let mut rest: Option<std::time::Instant> = None;
            while let Ok((generation, photos)) = asked.recv() {
                let mut answer = SmallAnswer { generation, pictures: Vec::new(), later: Vec::new() };
                let mut no_server = true;
                if rest.is_none_or(|t| t.elapsed() > SMALL_REST) {
                    rest = None;
                    let asked_at = std::time::Instant::now();
                    let paths: Vec<PathBuf> = photos.iter().map(|p| p.1.clone()).collect();
                    match crate::phone_helper::small_thumbnails(&paths, SMALL_WAIT) {
                        Some(Ok(found)) => {
                            no_server = false;
                            for ((index, _), (state, jpeg)) in photos.iter().zip(found) {
                                match state {
                                    develop_engine::thumbs::ThumbnailState::Later => answer.later.push(*index),
                                    develop_engine::thumbs::ThumbnailState::Unavailable => {}
                                    develop_engine::thumbs::ThumbnailState::Ready => {
                                        if let Ok(p) = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg) {
                                            let p = p.to_rgb8();
                                            answer.pictures.push((*index, egui::ColorImage::from_rgb([p.width() as usize, p.height() as usize], p.as_raw())));
                                        }
                                    }
                                }
                            }
                            crate::timing(&format!("small thumbnails from the server: {} of {}", answer.pictures.len(), photos.len()), asked_at);
                        }
                        Some(Err(e)) => {
                            crate::timing(&format!("small thumbnails: {e}"), asked_at);
                            rest = Some(std::time::Instant::now());
                        }
                        None => {}
                    }
                }
                if no_server {
                    // It may be joined in a moment (Develop looks for it as it starts).
                    std::thread::sleep(SMALL_WAIT);
                    answer.later = photos.iter().map(|p| p.0).collect();
                }
                if tell.send(answer).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { ask, answers, busy: false, wanted: Vec::new(), settled: Default::default(), generation: 0 }
    }
}

struct Item {
    path: PathBuf,
    name: String,
    /// File type, lower case ("arw", "jpg"...).
    ext: String,
    /// Capture date as sortable text; read only when sorting by date, in the background.
    date: Option<String>,
    /// Size and modified time, from the folder listing (free): to tell whether a remembered
    /// capture date still applies, and to sort by until the real dates are read.
    size: u64,
    modified: i64,
    thumb: Thumb,
    /// The Develop server's small thumbnail, shown until this computer's own is ready.
    small: Option<egui::TextureHandle>,
}

/// Capture dates read for a folder's photos, remembered per folder (`dates/` in the settings
/// folder) so a folder opens in order at once next time: file name -> (size, modified, date).
type Dates = std::collections::HashMap<String, (u64, i64, String)>;

fn dates_file(dir: &Path) -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("dates").join(crate::store::folder_file(dir)))
}

fn load_dates(dir: &Path) -> Dates {
    let text = dates_file(dir).and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            (f.len() == 4).then(|| (f[0].to_owned(), (f[1].parse().unwrap_or(0), f[2].parse().unwrap_or(0), f[3].to_owned())))
        })
        .collect()
}

fn save_dates(dir: &Path, dates: &Dates) {
    let Some(file) = dates_file(dir) else { return };
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut lines: Vec<String> = dates.iter().map(|(n, (s, m, d))| format!("{n}\t{s}\t{m}\t{d}\n")).collect();
    lines.sort();
    let _ = std::fs::write(file, lines.concat());
}


/// How the filmstrip is ordered.
#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    CaptureDate,
    FileName,
    FileType,
}

impl Sort {
    pub const ALL: [Sort; 3] = [Sort::CaptureDate, Sort::FileName, Sort::FileType];

    pub fn label(self) -> &'static str {
        match self {
            Sort::CaptureDate => "Capture Date",
            Sort::FileName => "File Name",
            Sort::FileType => "File Type",
        }
    }
}

struct Job {
    generation: u64,
    index: usize,
    path: PathBuf,
    /// Saved thumbnail of the edited photo, used instead of the camera's preview if present.
    cache: Option<PathBuf>,
    /// For a version's thumbnail, its key (see settings::version_key); only `cache` is read.
    version: Option<String>,
}

type Done = (u64, usize, Option<String>, Option<egui::ColorImage>);

/// Thumbnails waiting for a worker, each with the frame it was asked in, in the order asked:
/// the newest frame's are made first, top card first (see pictures::next), so after a long
/// scroll what is on screen comes before what was scrolled past.
#[derive(Default)]
struct JobQueue {
    waiting: Vec<(u64, Job)>,
    closed: bool,
}

impl Drop for Filmstrip {
    fn drop(&mut self) {
        let (lock, wake) = &*self.jobs;
        if let Ok(mut q) = lock.lock() {
            q.closed = true;
        }
        wake.notify_all();
        self.gate.close();
    }
}

/// A thumbnail asked for but not drawn for this long (its card was scrolled away) is dropped if
/// not started, and asked for again if its card comes back.
const STALE: std::time::Duration = std::time::Duration::from_millis(400);

/// Version cards are a little narrower than photo cards and sit this far apart inside their
/// photo's group.
const VERSION_CARD: f32 = 80.0;
const GROUP_GAP: f32 = 4.0;

pub struct Filmstrip {
    /// How many thumbnails are made at once (measured again for each folder).
    gate: Arc<crate::workers::Gate>,
    dir: Option<PathBuf>,
    items: Vec<Item>,
    /// The automatic keywords of the folder's photos, for searching it: read again when the library
    /// (its revision) or the folder (its first photo and how many) changed.
    automatic: std::collections::HashMap<PathBuf, Vec<String>>,
    automatic_of: Option<(u64, PathBuf, usize)>,
    /// Bumped whenever the folder changes, so results for the old folder are dropped.
    generation: Arc<AtomicU64>,
    jobs: Arc<(Mutex<JobQueue>, Condvar)>,
    done: Receiver<Done>,
    /// Counts frames (`poll` runs once a frame), to tag each thumbnail asked for.
    frame: u64,
    /// Thumbnails asked for and not made yet (photo index, version key), with when their card
    /// was last drawn.
    asked: std::collections::HashMap<(usize, Option<String>), std::time::Instant>,
    /// File name last highlighted; when it changes the strip scrolls to the new one.
    shown_current: Option<std::ffi::OsString>,
    /// Photos picked with Ctrl-click or Shift-click (indices into `items`).
    selected: std::collections::BTreeSet<usize>,
    /// Filter: show only photos with at least this many stars (0 = all).
    min_stars: u8,
    /// Search: every word must appear in the file name, a keyword or a person's name.
    search: String,
    /// Names and keywords matching what is being typed in the search box (set by the caller each
    /// frame from `search_typing`), the one picked with the arrow keys, and where they were last
    /// shown: a click on one takes the focus off the box before it lands, so the list stays up
    /// while the pointer is over it.
    pub suggestions: Vec<crate::library::Suggestion>,
    suggest_index: Option<usize>,
    search_focused: bool,
    popup_rect: Option<egui::Rect>,
    /// Search the whole library instead of the folder.
    library_scope: bool,
    /// The search last sent to the library (see `library_query`).
    query_sent: Option<String>,
    /// Showing library search results (photos from many folders) instead of `dir`.
    results: bool,
    /// Bumped each time other results are shown.
    results_serial: u64,
    /// Work going on in the background that the strip should say is happening ("Searching the
    /// library…"), shown with a spinner so a slow step never looks like a hang.
    pub busy: Option<String>,
    /// What the results are ("Library: “dinner”", "People: Talia").
    results_label: String,
    sort: Sort,
    ascending: bool,
    /// Thumbnails of saved versions, by version key. A version without a rendered thumbnail
    /// yet shows its photo's thumbnail until the photo is opened.
    version_thumbs: std::collections::HashMap<String, Thumb>,
    /// The version being edited (photo, version name): its card is framed in teal and the
    /// photo's own card is no longer the one the sliders change.
    pub editing: Option<(PathBuf, String)>,
    /// Thumbnails fill the main window instead of a strip under the picture.
    grid: bool,
    /// Capture dates being read in the background, for this folder.
    dates_job: Option<(PathBuf, Receiver<Vec<(PathBuf, String)>>)>,
    dates_wanted: bool,
    /// Thumbnail size in the grid view.
    pub grid_card: f32,
    /// Bringing the open photo into view: where its card was drawn (on screen), then the scroll
    /// position that centres it, applied next frame. Done by hand rather than with
    /// `scroll_to_rect`, which would also scroll the other panels' lists.
    scroll_want: Option<egui::Rect>,
    scroll_goal: Option<f32>,
    /// The grid card last clicked to open its photo. When that photo becomes the open one, the
    /// grid only scrolls as far as needed to show its card whole (usually not at all), rather
    /// than centring it: centring moved the card from under the pointer, so the second click of
    /// a double-click landed on another photo.
    clicked: Option<PathBuf>,
    /// The folders inside a folder that has no photos of its own, to go on to (read once).
    inside: Option<Vec<PathBuf>>,
    /// Bring the open photo's card just into view, not to the middle (see `clicked`).
    scroll_reveal: bool,
    /// Pick every photo shown, the next time they are drawn.
    want_all: bool,
    small: Small,
}

impl Filmstrip {
    pub fn grid(&self) -> bool {
        self.grid
    }

    /// What is being typed in the search box, while suggestions for it should show.
    pub fn search_typing(&self) -> Option<&str> {
        // `popup_rect` is kept only while the pointer is over the list.
        (self.search_focused || self.popup_rect.is_some()).then_some(self.search.as_str()).filter(|s| !s.trim().is_empty())
    }

    /// Thumbnails in the main window (true), or in a strip under the photo.
    pub fn set_grid(&mut self, on: bool) {
        if self.grid != on {
            self.grid = on;
            // Bring the open photo into view in whichever layout is now showing.
            self.shown_current = None;
            self.scroll_goal = None;
        }
    }

    pub fn new(ctx: &egui::Context) -> Self {
        let jobs: Arc<(Mutex<JobQueue>, Condvar)> = Arc::default();
        let (done_tx, done) = mpsc::channel::<Done>();
        let generation = Arc::new(AtomicU64::new(0));
        // As many at once as the folder's drive keeps up with, measured for each folder (see
        // workers::Gate), below the window's priority.
        let gate = crate::workers::Gate::new("thumbnails");
        for _ in 0..crate::workers::picture_threads() {
            let queue = jobs.clone();
            let done_tx = done_tx.clone();
            let generation = generation.clone();
            let ctx = ctx.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                crate::workers::lower_priority();
                loop {
                    if !gate.enter() {
                        return;
                    }
                    let waiting;
                    let job = {
                        let (lock, wake) = &*queue;
                        let Ok(mut q) = lock.lock() else { return };
                        loop {
                            if q.closed {
                                return;
                            }
                            if let Some(job) = crate::pictures::next(&mut q.waiting) {
                                waiting = !q.waiting.is_empty();
                                break job;
                            }
                            q = match wake.wait(q) {
                                Ok(q) => q,
                                Err(_) => return,
                            };
                        }
                    };
                    if job.generation != generation.load(Ordering::Relaxed) {
                        gate.leave(false, waiting);
                        continue;
                    }
                    let image = std::panic::catch_unwind(|| match job.version {
                        Some(_) => job.cache.as_deref().and_then(cached_thumbnail),
                        None => job.cache.as_deref().and_then(cached_thumbnail).or_else(|| thumbnail(&job.path)),
                    })
                    .ok()
                    .flatten();
                    gate.leave(true, waiting);
                    if done_tx.send((job.generation, job.index, job.version, image)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { dir: None, items: Vec::new(), automatic: Default::default(), automatic_of: None, generation, jobs, done, frame: 0, asked: Default::default(), shown_current: None, selected: Default::default(), min_stars: 0, search: String::new(), suggestions: Vec::new(), suggest_index: None, search_focused: false, popup_rect: None, library_scope: false, query_sent: None, results: false, results_serial: 0, busy: None, results_label: String::new(), sort: Sort::CaptureDate, ascending: true, version_thumbs: Default::default(), editing: None, grid: false, grid_card: 160.0, scroll_want: None, scroll_goal: None, clicked: None, inside: None, scroll_reveal: false,
            want_all: false, dates_job: None, dates_wanted: false, gate, small: Small::new(ctx) }
    }

    /// Start with this search (`--search` on the command line).
    /// (`library:<words>` searches the library.)
    pub fn set_search(&mut self, text: &str) {
        match text.strip_prefix("library:") {
            Some(words) => {
                self.search = words.to_owned();
                self.library_scope = true;
            }
            None => self.search = text.to_owned(),
        }
    }

    /// Show `dir`'s raw files. Does nothing if that folder is already showing.
    pub fn set_folder(&mut self, dir: Option<&Path>) {
        let Some(dir) = dir else { return };
        let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
        if self.dir.as_deref() != Some(dir) || self.results {
            // Another folder may be on another drive: how many thumbnails at once is measured again.
            if self.dir.as_deref() != Some(dir) {
                self.gate.restart();
            }
            self.dir = Some(dir.to_path_buf());
            self.results = false;
            self.library_scope = false;
            self.query_sent = None;
            self.rescan();
        }
    }

    /// The search to run on the library, when it changed since last asked (None otherwise).
    /// An empty search means: back to the folder.
    pub fn library_query(&mut self) -> Option<String> {
        if !self.library_scope {
            if self.results {
                self.results = false;
                self.query_sent = None;
                self.rescan();
            }
            return None;
        }
        let q = self.search.trim().to_owned();
        if self.query_sent.as_deref() == Some(q.as_str()) {
            return None;
        }
        self.query_sent = Some(q.clone());
        if q.is_empty() && self.results {
            self.results = false;
            self.rescan();
            return None;
        }
        (!q.is_empty()).then_some(q)
    }

    /// Whether a library search for `query` should still be shown (it is still the one typed,
    /// and the library is still being searched).
    pub fn wants_results_for(&self, query: &str) -> bool {
        self.library_scope && self.query_sent.as_deref() == Some(query) && self.search.trim() == query
    }

    /// Whether exactly these photos are showing as results (in any order).
    pub fn shows_exactly(&self, photos: &[PathBuf]) -> bool {
        if !self.results || self.items.len() != photos.len() {
            return false;
        }
        let showing: std::collections::HashSet<&Path> = self.items.iter().map(|i| i.path.as_path()).collect();
        photos.iter().all(|p| showing.contains(p.as_path()))
    }

    /// Ask for the library search again (the index changed).
    pub fn requery(&mut self) {
        self.query_sent = None;
    }

    /// Whether library search results are showing.
    pub fn showing_results(&self) -> bool {
        self.results
    }

    /// Whether `photo` can be seen: one of the photos here, and not hidden by the filter or search.
    pub fn in_sight(&self, photo: &Path, store: &Store) -> bool {
        self.items.iter().position(|i| i.path == photo).is_some_and(|i| self.passes(i, store))
    }

    /// Whether `photo` is one of the photos showing.
    pub fn shows(&self, photo: &Path) -> bool {
        self.items.iter().any(|i| i.path == photo)
    }

    /// The star filter.
    pub fn min_stars(&self) -> u8 {
        self.min_stars
    }

    /// Show library search results, or a person's photos, under `label`.
    pub fn show_results(&mut self, paths: Vec<PathBuf>, label: String) {
        self.results = true;
        self.results_serial += 1;
        self.results_label = label;
        // Stays until the scope is switched back to the folder or the search changes.
        self.library_scope = true;
        self.query_sent = Some(self.search.trim().to_owned());
        // No look at the files themselves: results can be thousands of photos on a network
        // drive, and asking each one's size and time took over a minute. Their capture dates
        // come from the library's index (`know_dates`); size and time are only used to
        // remember a folder's own dates, which results never do.
        self.items = paths
            .into_iter()
            .map(|path| Item { name: path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), ext: extension_of(&path), date: None, size: 0, modified: 0, path, thumb: Thumb::None, small: None })
            .collect();
        self.selected.clear();
        self.arrange();
    }

    /// Folders of the photos showing (for reading their sidecars).
    pub fn result_dirs(&self) -> Vec<PathBuf> {
        if !self.results {
            return Vec::new();
        }
        self.result_dirs_unchecked()
    }

    /// Which results are showing: changes each time other results are shown (0: none yet).
    pub fn results_serial(&self) -> u64 {
        if self.results { self.results_serial } else { 0 }
    }

    fn result_dirs_unchecked(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self.items.iter().filter_map(|i| i.path.parent().map(Path::to_path_buf)).collect();
        dirs.sort();
        dirs.dedup();
        dirs
    }

    /// What is typed in the search box.
    pub fn search_text(&self) -> &str {
        self.search.trim()
    }

    /// The folder being shown.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Read the open folder again, when it is showing (photos added or removed outside Develop).
    pub fn refresh(&mut self) {
        if !self.results {
            self.rescan();
        }
    }

    /// Read the folder again (new or deleted files).
    fn rescan(&mut self) {
        self.inside = None;
        let Some(dir) = &self.dir else { return };
        let t = std::time::Instant::now();
        // One listing: the system returns each file's type, size and time with it, so there is
        // no question per file (which over the network is what made big folders slow).
        let mut found: Vec<(PathBuf, u64, i64)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| {
                let meta = e.metadata().ok();
                let size = meta.as_ref().map_or(0, |m| m.len());
                let modified = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                (e.path(), size, modified)
            })
            .filter(|(p, ..)| is_supported(p))
            .collect();
        found.sort();
        let known = load_dates(dir);
        self.items = found
            .into_iter()
            .map(|(path, size, modified)| {
                let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                // A remembered date still applies if the file is unchanged.
                let date = known.get(&file).filter(|(s, m, _)| *s == size && *m == modified).map(|(.., d)| d.clone());
                Item { name: path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), ext: extension_of(&path), date, size, modified, path, thumb: Thumb::None, small: None }
            })
            .collect();
        self.dates_job = None;
        crate::timing(&format!("folder listed ({} photos)", self.items.len()), t);
        self.selected.clear();
        let t = std::time::Instant::now();
        self.arrange();
        crate::timing("sorted (capture dates read)", t);
    }

    /// Capture dates known elsewhere (the library's index), for photos of this folder whose
    /// dates are not known yet: used at once, and remembered, instead of being read again.
    pub fn know_dates(&mut self, known: &std::collections::HashMap<PathBuf, String>) {
        let mut any = false;
        for item in self.items.iter_mut().filter(|i| i.date.is_none()) {
            if let Some(d) = known.get(&item.path) {
                item.date = Some(d.clone());
                any = true;
            }
        }
        if any {
            if let (Some(dir), false) = (self.dir.clone(), self.results) {
                let mut remembered = load_dates(&dir);
                for item in &self.items {
                    if let (Some(d), Some(name)) = (&item.date, item.path.file_name()) {
                        remembered.insert(name.to_string_lossy().into_owned(), (item.size, item.modified, d.clone()));
                    }
                }
                save_dates(&dir, &remembered);
            }
            if self.sort == Sort::CaptureDate {
                self.arrange();
            }
        }
    }

    /// Whether some photos' capture dates are not known yet.
    pub fn missing_dates(&self) -> bool {
        self.items.iter().any(|i| i.date.is_none())
    }

    /// Read the capture dates not known yet, in the background (opening each photo, slow over
    /// the network); `poll` puts them in and sorts again.
    fn read_dates(&mut self) {
        let Some(dir) = self.dir.clone() else { return };
        let missing: Vec<PathBuf> = self.items.iter().filter(|i| i.date.is_none()).map(|i| i.path.clone()).collect();
        if missing.is_empty() || self.dates_job.is_some() {
            return;
        }
        crate::timing(&format!("reading capture dates of {} photos: started", missing.len()), std::time::Instant::now());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            let count = missing.len();
            // As many at a time as this folder's disk or network share keeps up with, found by
            // measuring (see workers::read_measured): enough to hide a network's delay without
            // flooding it (the folder listing and thumbnails share the same connection).
            let dates = crate::workers::read_measured(missing, |p| capture_date(p));
            crate::timing(&format!("capture dates of {count} photos read (in the background)"), t);
            let _ = tx.send(dates);
        });
        self.dates_job = Some((dir, rx));
    }

    /// Put the photos in the chosen order. Thumbnails already loaded are kept.
    fn arrange(&mut self) {
        let selected = self.selected_paths();
        if self.sort == Sort::CaptureDate {
            // Started from `poll`, once the folder's edits have been read.
            self.dates_wanted = true;
        }
        let by_name = |a: &Item, b: &Item| natural_cmp(&a.name, &b.name).then_with(|| a.ext.cmp(&b.ext));
        // Until a photo's capture date is read, its file time stands in for it.
        let when = |i: &Item| i.date.clone().unwrap_or_else(|| date_text(i.modified));
        match self.sort {
            Sort::CaptureDate => self.items.sort_by(|a, b| when(a).cmp(&when(b)).then_with(|| by_name(a, b))),
            Sort::FileName => self.items.sort_by(by_name),
            Sort::FileType => self.items.sort_by(|a, b| a.ext.cmp(&b.ext).then_with(|| by_name(a, b))),
        }
        if !self.ascending {
            self.items.reverse();
        }
        // Thumbnail jobs in flight name photos by position, which has just changed.
        self.generation.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut q) = self.jobs.0.lock() {
            q.waiting.retain(|(_, job)| job.version.is_some());
        }
        self.asked.retain(|(_, version), _| version.is_some());
        for item in &mut self.items {
            if matches!(item.thumb, Thumb::Pending) {
                item.thumb = Thumb::None;
            }
        }
        self.selected = selected.iter().filter_map(|p| self.items.iter().position(|item| item.path == *p)).collect();
        self.shown_current = None;
    }

    /// Turn finished thumbnails into textures.
    pub fn poll(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.dates_wanted) {
            self.read_dates();
        }
        // Capture dates read in the background: put them in, remember them, sort again.
        let arrived = match &self.dates_job {
            Some((dir, rx)) => rx.try_recv().ok().map(|d| (dir.clone(), d)),
            None => None,
        };
        if let Some((dir, dates)) = arrived {
            self.dates_job = None;
            if self.dir.as_deref() == Some(dir.as_path()) {
                let found: std::collections::HashMap<PathBuf, String> = dates.into_iter().collect();
                let mut remembered = load_dates(&dir);
                for item in &mut self.items {
                    if let Some(d) = found.get(&item.path) {
                        item.date = Some(d.clone());
                    }
                    if let (Some(d), Some(name)) = (&item.date, item.path.file_name()) {
                        remembered.insert(name.to_string_lossy().into_owned(), (item.size, item.modified, d.clone()));
                    }
                }
                // Search results come from many folders: only a folder's own dates are kept.
                if !self.results {
                    save_dates(&dir, &remembered);
                }
                if self.sort == Sort::CaptureDate {
                    self.arrange();
                }
            }
        }
        if self.dates_job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        self.frame += 1;
        if self.drop_scrolled_past() {
            // Cards still on screen ask again when drawn (a frame with nothing else to do
            // would otherwise never come).
            ctx.request_repaint();
        }
        let generation = self.generation.load(Ordering::Relaxed);
        self.poll_small(ctx, generation);
        while let Ok((job_generation, index, version, image)) = self.done.try_recv() {
            if job_generation == generation || version.is_some() {
                self.asked.remove(&(index, version.clone()));
            }
            if let Some(key) = version {
                let thumb = match image {
                    Some(image) => Thumb::Ready(ctx.load_texture(format!("version {key}"), image, egui::TextureOptions::LINEAR)),
                    None => Thumb::Failed,
                };
                self.version_thumbs.insert(key, thumb);
                continue;
            }
            if job_generation != generation {
                continue;
            }
            if let Some(item) = self.items.get_mut(index) {
                item.thumb = match image {
                    Some(image) => {
                        Thumb::Ready(ctx.load_texture(format!("thumb{index}"), image, egui::TextureOptions::LINEAR))
                    }
                    None => Thumb::Failed,
                };
                item.small = None;
            }
        }
    }

    /// Take in the server's small thumbnails, and ask for those of the cards drawn without one.
    fn poll_small(&mut self, ctx: &egui::Context, generation: u64) {
        let small = &mut self.small;
        // Positions change with the folder and its order.
        if small.generation != generation {
            small.generation = generation;
            small.settled.clear();
            small.wanted.clear();
        }
        while let Ok(answer) = small.answers.try_recv() {
            small.busy = false;
            if answer.generation != generation {
                continue;
            }
            for index in answer.later {
                small.settled.remove(&index);
            }
            for (index, picture) in answer.pictures {
                if let Some(item) = self.items.get_mut(index).filter(|i| matches!(i.thumb, Thumb::None | Thumb::Pending)) {
                    item.small = Some(ctx.load_texture(format!("small{index}"), picture, egui::TextureOptions::LINEAR));
                }
            }
        }
        let mut wanted = std::mem::take(&mut small.wanted);
        if small.busy {
            return;
        }
        wanted.retain(|(index, _)| !small.settled.contains(index));
        wanted.truncate(SMALL_BATCH);
        if !wanted.is_empty() {
            small.settled.extend(wanted.iter().map(|w| w.0));
            small.busy = small.ask.send((generation, wanted)).is_ok();
        }
    }

    /// Ask a worker for a thumbnail (made in the order of `JobQueue`).
    /// (On the fields, so a card can ask while it holds its photo.)
    fn ask(jobs: &(Mutex<JobQueue>, Condvar), asked: &mut std::collections::HashMap<(usize, Option<String>), std::time::Instant>, frame: u64, job: Job) {
        let (lock, wake) = jobs;
        if let Ok(mut q) = lock.lock() {
            asked.insert((job.index, job.version.clone()), std::time::Instant::now());
            q.waiting.push((frame, job));
            wake.notify_one();
        }
    }

    /// A card still waiting for its thumbnail was drawn: it is still wanted.
    fn still_wanted(asked: &mut std::collections::HashMap<(usize, Option<String>), std::time::Instant>, index: usize, version: Option<&str>) {
        if let Some(t) = asked.get_mut(&(index, version.map(str::to_owned))) {
            *t = std::time::Instant::now();
        }
    }

    /// Thumbnails asked for whose cards were scrolled away: dropped if not started yet, and
    /// asked for again if the card comes back (a long scroll through thousands of photos
    /// otherwise left every card passed on the way to be made before those on screen).
    fn drop_scrolled_past(&mut self) -> bool {
        let now = std::time::Instant::now();
        if !self.asked.values().any(|t| now.duration_since(*t) > STALE) {
            return false;
        }
        let Ok(mut q) = self.jobs.0.lock() else { return false };
        let asked = &mut self.asked;
        let mut dropped = Vec::new();
        q.waiting.retain(|(_, job)| {
            let k = (job.index, job.version.clone());
            let stale = asked.get(&k).is_some_and(|t| now.duration_since(*t) > STALE);
            if stale {
                asked.remove(&k);
                dropped.push(k);
            }
            !stale
        });
        drop(q);
        let dropped_any = !dropped.is_empty();
        for (index, version) in dropped {
            match version {
                Some(key) => {
                    self.version_thumbs.remove(&key);
                }
                None => {
                    if let Some(item) = self.items.get_mut(index) {
                        if matches!(item.thumb, Thumb::Pending) {
                            item.thumb = Thumb::None;
                        }
                    }
                }
            }
        }
        // Being made already: let them finish.
        for t in self.asked.values_mut() {
            if now.duration_since(*t) > STALE {
                *t = now;
            }
        }
        dropped_any
    }

    /// Replace a photo's thumbnail with a rendering of its current edit.
    pub fn set_thumb(&mut self, ctx: &egui::Context, photo: &Path, image: egui::ColorImage) {
        if let Some(index) = self.position(Some(photo)) {
            let texture = ctx.load_texture(format!("thumb{index}"), image, egui::TextureOptions::LINEAR);
            self.items[index].thumb = Thumb::Ready(texture);
        }
    }

    /// Use a freshly rendered thumbnail for a version.
    pub fn set_version_thumb(&mut self, ctx: &egui::Context, key: &str, image: egui::ColorImage) {
        let texture = ctx.load_texture(format!("version {key}"), image, egui::TextureOptions::LINEAR);
        self.version_thumbs.insert(key.to_owned(), Thumb::Ready(texture));
    }

    /// True when a version's thumbnail has been rendered (or is being read from disk).
    pub fn has_version_thumb(&self, key: &str) -> bool {
        matches!(self.version_thumbs.get(key), Some(Thumb::Ready(_)) | Some(Thumb::Pending))
    }

    /// Load a photo's thumbnail again (after its edit was reset).
    pub fn reload(&mut self, photo: &Path) {
        if let Some(index) = self.position(Some(photo)) {
            self.items[index].thumb = Thumb::None;
        }
    }

    fn position(&self, current: Option<&Path>) -> Option<usize> {
        // Library results come from many folders, where file names repeat.
        if self.results {
            let current = current?;
            return self.items.iter().position(|item| item.path == current);
        }
        let name = current?.file_name()?;
        self.items.iter().position(|item| item.path.file_name() == Some(name))
    }

    fn passes(&self, index: usize, store: &Store) -> bool {
        let path = &self.items[index].path;
        // Library results already match the search.
        (self.min_stars == 0 || store.rating(path) >= self.min_stars) && (self.results || self.library_scope || matches_search(&self.search, path, store, self.automatic.get(path).map_or(&[], |a| a)))
    }

    /// Know the automatic keywords of the folder's photos while it is being searched.
    fn read_automatic(&mut self) {
        if self.results || self.library_scope || self.search.trim().is_empty() {
            return;
        }
        let (Some(first), Some(list)) = (self.items.first(), crate::library::ServerList::current()) else { return };
        let now = Some((list.revision(), first.path.clone(), self.items.len()));
        if self.automatic_of != now {
            self.automatic = list.automatic_words(self.items.iter().map(|i| i.path.as_path()));
            self.automatic_of = now;
        }
    }

    /// The file `step` places after (or before) `current`, among the photos the filter shows.
    pub fn neighbour(&self, current: Option<&Path>, step: isize, store: &Store) -> Option<PathBuf> {
        let mut index = self.position(current)? as isize;
        loop {
            index += step;
            let i = usize::try_from(index).ok().filter(|&i| i < self.items.len())?;
            if self.passes(i, store) {
                return Some(self.items[i].path.clone());
            }
        }
    }

    fn selected_paths(&self) -> Vec<PathBuf> {
        self.selected.iter().filter_map(|&i| self.items.get(i)).map(|item| item.path.clone()).collect()
    }

    /// The photos a keyboard command applies to: the selection, or else the open photo.
    pub fn targets(&self, current: Option<&Path>) -> Vec<PathBuf> {
        if self.selected.is_empty() {
            current.map(Path::to_path_buf).into_iter().collect()
        } else {
            self.selected_paths()
        }
    }

    /// The photos a right-click on `photo` applies to: the whole selection when `photo` is
    /// part of a selection of several, otherwise just `photo`.
    pub fn targets_for(&self, photo: &Path) -> Vec<PathBuf> {
        match self.position(Some(photo)) {
            Some(index) if self.selected.len() > 1 && self.selected.contains(&index) => self.selected_paths(),
            _ => vec![photo.to_path_buf()],
        }
    }

    /// The search box and where it searches, for the top bar.
    pub fn search_box(&mut self, ui: &mut egui::Ui, width: f32) {
        use crate::theme;
        use crate::ui::{self, Look};
        // A fixed id: the × beside it appears with the first letter typed, and an id counted
        // from the widgets before it would change then, dropping the typing focus.
        let search_id = egui::Id::new("filmstrip_search");
        let focused = ui.memory(|m| m.has_focus(search_id));
        let mut picked = None;
        if focused && !self.suggestions.is_empty() {
            // Arrow keys move through the suggestions; Enter or Tab takes the one marked
            // (before the box sees the key).
            let count = self.suggestions.len();
            ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    self.suggest_index = Some(self.suggest_index.map_or(0, |n| (n + 1) % count));
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    self.suggest_index = Some(self.suggest_index.map_or(count - 1, |n| (n + count - 1) % count));
                }
                if let Some(n) = self.suggest_index.filter(|&n| n < count) {
                    if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) {
                        picked = Some(n);
                    }
                }
                if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                    self.suggestions.clear();
                }
            });
        }
        let before = self.search.clone();
        let field = ui
            .add(egui::TextEdit::singleline(&mut self.search).id(search_id).hint_text("Search keywords, people, file names").desired_width(width))
            .on_hover_text("Shows the photos whose keywords, people or file name contain every word you type. Pick a name from the list to search for exactly that person or keyword.");
        if self.search != before {
            self.suggest_index = None;
        }
        self.search_focused = field.has_focus();
        // The list opens under the box in the grid (the box is at the top), above it in
        // the strip at the bottom of the window.
        let upward = field.rect.center().y > ui.ctx().screen_rect().center().y;
        let (pivot, at) = if upward {
            (egui::Align2::LEFT_BOTTOM, egui::pos2(field.rect.left(), field.rect.top() - 2.0))
        } else {
            (egui::Align2::LEFT_TOP, egui::pos2(field.rect.left(), field.rect.bottom() + 2.0))
        };
        if !self.suggestions.is_empty() && (self.search_focused || picked.is_some() || self.popup_rect.is_some()) {
            let area = egui::Area::new(search_id.with("suggestions")).order(egui::Order::Foreground).pivot(pivot).fixed_pos(at).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_min_width(field.rect.width().max(220.0));
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for (n, s) in self.suggestions.iter().enumerate() {
                        let marked = self.suggest_index == Some(n);
                        let row = ui
                            .horizontal(|ui| {
                                let name = egui::RichText::new(&s.tag.text).font(theme::font(12.5));
                                let clicked = ui.selectable_label(marked, if s.tag.person { name.strong() } else { name }).clicked();
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let what = if s.tag.person { "person" } else { "keyword" };
                                    ui.label(egui::RichText::new(format!("{}  ·  {what}", s.tag.photos)).font(theme::font(11.0)).color(theme::FADED));
                                });
                                clicked
                            })
                            .inner;
                        if row {
                            picked = Some(n);
                        }
                    }
                });
            });
            let over_popup = ui.ctx().pointer_hover_pos().is_some_and(|p| area.response.rect.contains(p));
            self.popup_rect = over_popup.then_some(area.response.rect);
        } else {
            self.popup_rect = None;
        }
        if let Some(s) = picked.and_then(|n| self.suggestions.get(n)) {
            self.search = crate::library::pick(&self.search, s);
            self.suggest_index = None;
            self.popup_rect = None;
            self.suggestions.clear();
            ui.memory_mut(|m| m.request_focus(search_id));
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), search_id) {
                let end = egui::text::CCursor::new(self.search.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), search_id);
            }
        }
        if !self.search.is_empty() && ui::button(ui, "×", egui::vec2(22.0, 22.0), Look::ghost(), theme::font(13.0), None).on_hover_text("Clear the search").clicked() {
            self.search.clear();
        }
        let scope = if self.library_scope { "Library" } else { "This folder" };
        if ui::button(ui, scope, egui::vec2(0.0, 22.0), if self.library_scope { Look::teal() } else { Look::bordered() }, theme::font(11.5), None)
            .on_hover_text("Search this folder, or every folder in the library (add folders to the library in the left panel)")
            .clicked()
        {
            self.library_scope = !self.library_scope;
            self.query_sent = None;
        }
    }

    /// Where the open photo is among those shown, and how many are shown.
    pub fn place(&self, current: Option<&Path>, store: &Store) -> (Option<usize>, usize) {
        let current = self.position(current);
        let (mut at, mut count) = (None, 0);
        for i in (0..self.items.len()).filter(|&i| self.passes(i, store)) {
            count += 1;
            if Some(i) == current {
                at = Some(count);
            }
        }
        (at, count)
    }

    /// In place of the photos of a folder that has none: the folders inside it. Returns one clicked.
    fn folders_inside(&mut self, ui: &mut egui::Ui) -> Option<PathBuf> {
        use crate::{theme, ui};
        let dir = self.dir.clone()?;
        let inside = self.inside.get_or_insert_with(|| crate::explorer::subfolders(&dir));
        ui.label(ui::dim(if inside.is_empty() { "There are no photos in this folder." } else { "There are no photos in this folder itself. The folders inside it:" }, 12.5));
        ui.add_space(8.0);
        let mut clicked = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
            for folder in inside {
                let name = folder.file_name().map_or_else(|| folder.display().to_string(), |n| n.to_string_lossy().into_owned());
                if ui::button(ui, &name, egui::vec2(0.0, 30.0), ui::Look::bordered(), theme::font(12.5), Some(ui::Icon::Folder)).on_hover_text(folder.display().to_string()).clicked() {
                    clicked = Some(folder.clone());
                }
            }
        });
        clicked
    }

    /// Pick only the open photo again.
    pub fn clear_picked(&mut self, current: Option<&Path>) {
        self.selected = self.position(current).into_iter().collect();
    }

    /// The bar above the photos: which photos these are on the left; sorting, the filter and the
    /// thumbnails' size on the right. `list`, `details` and `one` are the panels at the sides
    /// and the large photo, which it switches on and off.
    pub fn header(&mut self, ui: &mut egui::Ui, current: Option<&Path>, store: &Store, list: &mut bool, details: &mut bool, mut one: Option<&mut bool>) {
        use crate::theme;
        use crate::ui::{self, Icon, Look};
        self.read_automatic();
        let shown: Vec<usize> = (0..self.items.len()).filter(|&i| self.passes(i, store)).collect();
        let current_index = self.position(current);
        let wide = ui.available_width();
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.spacing_mut().interact_size.y = 24.0;
            let count = shown.len();
            let mut place = match current_index.and_then(|c| shown.iter().position(|&i| i == c)) {
                Some(i) => format!("{} of {count}", i + 1),
                None => format!("{count} photo{}", if count == 1 { "" } else { "s" }),
            };
            if self.min_stars > 0 || !self.search.trim().is_empty() {
                place.push_str(&format!(" (of {})", self.items.len()));
            }
            if self.selected.len() > 1 {
                place.push_str(&format!("  •  {} picked", self.selected.len()));
            }
            if self.dates_job.is_some() && self.sort == Sort::CaptureDate {
                place.push_str("  •  reading dates…");
            }
            let look = |on: bool| if on { Look::teal() } else { Look::bordered() };
            if ui::icon_button(ui, Icon::Folder, 24.0, look(*list)).on_hover_text("The library, people and folders on the left  ([)").clicked() {
                *list = !*list;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::button(ui, "Details", egui::vec2(0.0, 24.0), look(*details), theme::font(11.5), None).on_hover_text("How the photo was taken, its keywords and the people in it  (])").clicked() {
                    *details = !*details;
                }
                // (Not where the photo shows beside these.)
                if let Some(one) = &mut one {
                    if ui::button(ui, "One photo", egui::vec2(0.0, 24.0), look(**one), theme::font(11.5), None).on_hover_text("Look at one photo at a time, large, and go on with the arrow keys  (Space)").clicked() {
                        **one = !**one;
                    }
                }
                if ui::icon_button(ui, Icon::Refresh, 22.0, Look::ghost()).on_hover_text("Read the folder again").clicked() {
                    self.rescan();
                }
                if !one.as_ref().is_some_and(|o| **o) && wide > 640.0 {
                    ui.spacing_mut().slider_width = 90.0;
                    ui.scope(|ui| {
                        theme::amber_slider(ui);
                        ui.add(egui::Slider::new(&mut self.grid_card, GRID_MIN..=GRID_MAX).show_value(false)).on_hover_text("Thumbnail size");
                    });
                }
                let label = match self.min_stars {
                    0 => "Filter: All".to_owned(),
                    5 => format!("Filter: {}", stars(5)),
                    n => format!("Filter: {}+", stars(n)),
                };
                ui.menu_button(label, |ui| {
                    let mut pick = |ui: &mut egui::Ui, value: u8, text: String| {
                        if ui.radio_value(&mut self.min_stars, value, text).clicked() {
                            ui.close_menu();
                        }
                    };
                    pick(ui, 0, "All photos".to_owned());
                    pick(ui, 1, format!("Rated only ({} and up)", stars(1)));
                    for n in 2..=4 {
                        pick(ui, n, format!("{} and up", stars(n)));
                    }
                    pick(ui, 5, format!("{} only", stars(5)));
                })
                .response
                .on_hover_text("Show only rated photos");
                let arrow = if self.ascending { Icon::Ascending } else { Icon::Descending };
                if ui::icon_button(ui, arrow, 24.0, Look::bordered()).on_hover_text(if self.ascending { "Ascending: click for descending" } else { "Descending: click for ascending" }).clicked() {
                    self.ascending = !self.ascending;
                    self.arrange();
                }
                let before = self.sort;
                egui::ComboBox::from_id_source("filmstrip_sort").selected_text(self.sort.label()).width(104.0).show_ui(ui, |ui| {
                    for sort in Sort::ALL {
                        ui.selectable_value(&mut self.sort, sort, sort.label());
                    }
                });
                if self.sort != before {
                    self.arrange();
                }
                // Whatever room is left goes to the name, cut at the left edge of the controls.
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if shown.len() > 1 && wide > 760.0 {
                        let all = self.selected.len() == shown.len() && shown.iter().all(|i| self.selected.contains(i));
                        let (label, tip) = if all { ("Clear selection", "Pick only the open photo") } else { ("Select all", "Pick every photo shown here (Ctrl+A)") };
                        if ui::button(ui, label, egui::vec2(0.0, 22.0), Look::ghost(), theme::font(11.5), None).on_hover_text(tip).clicked() {
                            if all {
                                self.selected = current_index.into_iter().collect();
                            } else {
                                self.want_all = true;
                            }
                        }
                    }
                    // Work in the background (a library search, edits being read): said first,
                    // with a spinner, so a wait never looks like a hang.
                    if let Some(busy) = &self.busy {
                        ui.add(egui::Spinner::new().size(12.0).color(theme::TEAL));
                        ui.label(egui::RichText::new(busy).font(theme::font(12.0)).color(theme::TEAL));
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                    }
                    let Some(dir) = &self.dir else { return };
                    let name = if self.results { self.results_label.clone() } else { dir.file_name().map_or_else(|| dir.display().to_string(), |n| n.to_string_lossy().into_owned()) };
                    let mut job = egui::text::LayoutJob::default();
                    let part = |font, color| egui::TextFormat { font_id: font, color, valign: egui::Align::Center, ..Default::default() };
                    job.append(&name, 0.0, part(theme::bold(13.5), theme::TEXT_BRIGHT));
                    job.append(&place, 10.0, part(theme::font(12.0), theme::TEXT_HEADER));
                    ui.add(egui::Label::new(job).truncate(true)).on_hover_text(dir.display().to_string());
                });
            });
        });
    }

    /// Draw the strip and report what the user asked for.
    /// `can_paste` says whether there are copied settings to paste.
    pub fn show(&mut self, ui: &mut egui::Ui, current: Option<&Path>, store: &Store, can_paste: bool) -> Option<Action> {
        use crate::ui;
        ui.spacing_mut().item_spacing.y = 0.0;
        if self.dir.is_none() {
            ui.centered_and_justified(|ui| ui.label(ui::dim("The photos of the folder you choose will appear here.", 12.5)));
            return None;
        }
        let current_index = self.position(current);
        let current_name = current.and_then(|p| p.file_name()).map(|n| n.to_os_string());
        let scroll_to_current = current_name != self.shown_current;
        if scroll_to_current {
            // Opened by a click on its card in the grid: the card is where the pointer is.
            self.scroll_reveal = self.grid && self.clicked.as_deref().is_some_and(|p| Some(p) == current);
            self.clicked = None;
        }
        self.shown_current = current_name;
        // Moving to another photo (arrow keys, Open) makes it the selection, so rating keys
        // and paste act on the photo being looked at, not on one clicked earlier.
        if scroll_to_current {
            if let Some(index) = current_index.filter(|i| !self.selected.contains(i)) {
                self.selected = std::iter::once(index).collect();
            }
        }
        self.read_automatic();
        let shown: Vec<usize> = (0..self.items.len()).filter(|&i| self.passes(i, store)).collect();
        let select_all = std::mem::take(&mut self.want_all) || !shown.is_empty() && !ui.ctx().wants_keyboard_input() && ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A));
        if select_all {
            self.selected = shown.iter().copied().collect();
        }
        // A photo the filter or the search now hides (its stars may have changed too) is no longer
        // selected: what is done to the selection is only done to photos in sight.
        let mut kept = std::mem::take(&mut self.selected);
        kept.retain(|&i| i < self.items.len() && self.passes(i, store));
        self.selected = kept;
        // (In the grid the open photo counts as picked when no other is: it shows its check mark.)
        if self.grid && self.selected.is_empty() {
            self.selected.extend(current_index.filter(|i| shown.contains(i)));
        }
        if !self.grid {
            ui::hairline(ui);
        }
        ui.add_space(8.0);

        let mut action = None;
        let mut go_on = None;
        let generation = self.generation.load(Ordering::Relaxed);
        let selection_paths = self.selected_paths();
        if self.grid {
            // Grid: rows of thumbnails filling the window.
            let room = ui.available_size();
            ui.allocate_ui(room, |ui| {
                let mut area = egui::ScrollArea::vertical().id_source("grid").auto_shrink([false, false]);
                if let Some(y) = self.scroll_goal.take() {
                    area = area.vertical_scroll_offset(y);
                }
                let out = area.show(ui, |ui| {
                    let origin = ui.max_rect().min;
                    // The slider sets about how big the thumbnails are; each row then stretches
                    // them a little so it runs from the left edge to the right edge. With fewer
                    // photos than fit in a row they keep the slider's size.
                    const GAP: f32 = 10.0;
                    let wish = self.grid_card.clamp(GRID_MIN, GRID_MAX);
                    let width = ui.available_width();
                    let columns = (((width + GAP) / (wish + GAP)).floor() as usize).max(1);
                    let card = if shown.len() >= columns {
                        // A hair under the exact size, so rounding never pushes the last one
                        // onto the next row.
                        ((width - GAP * (columns - 1) as f32) / columns as f32 - 0.05).max(GRID_MIN.min(width))
                    } else {
                        wish
                    };
                    let d = Draw { current_index, scroll_to_current, generation, selection_paths: &selection_paths, shown: &shown, can_paste, card, grid: true };
                    if self.items.is_empty() && !self.results {
                        go_on = self.folders_inside(ui);
                        return origin;
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(GAP, 12.0);
                        if shown.is_empty() {
                            ui.label(ui::dim("No photos match the filter.", 12.5));
                        }
                        for &index in &shown {
                            if index >= self.items.len() {
                                break; // the folder was just read again
                            }
                            self.draw_group(ui, index, &d, store, &mut action);
                        }
                    });
                    origin
                });
                if let Some(rect) = self.scroll_want.take() {
                    let view = out.inner_rect.height();
                    if std::mem::take(&mut self.scroll_reveal) {
                        self.scroll_goal = reveal(rect.top() - out.inner.y, rect.bottom() - out.inner.y, out.state.offset.y, view, GRID_MARGIN);
                    } else {
                        self.scroll_goal = Some((rect.center().y - out.inner.y - view * 0.5).max(0.0));
                    }
                    ui.ctx().request_repaint();
                }
            });
            return go_on.map(Action::Folder).or(action);
        }
        // Strip: one row, as tall as the panel allows.
        let card = (ui.available_height() - LABEL_HEIGHT - 8.0).clamp(48.0, 400.0);
        let d = Draw { current_index, scroll_to_current, generation, selection_paths: &selection_paths, shown: &shown, can_paste, card, grid: false };
        // The mouse wheel scrolls the strip sideways.
        ui.style_mut().always_scroll_the_only_direction = true;
        let mut area = egui::ScrollArea::horizontal().id_source("strip").auto_shrink([false, false]);
        if let Some(x) = self.scroll_goal.take() {
            area = area.horizontal_scroll_offset(x);
        }
        let out = area.show(ui, |ui| {
            let origin = ui.max_rect().min;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if shown.is_empty() {
                    ui.label(ui::dim("No photos match the filter.", 12.5));
                }
                for &index in &shown {
                    if index >= self.items.len() {
                        break; // the folder was just read again
                    }
                    self.draw_group(ui, index, &d, store, &mut action);
                }
            });
            origin
        });
        if let Some(rect) = self.scroll_want.take() {
            self.scroll_goal = Some((rect.center().x - out.inner.x - out.inner_rect.width() * 0.5).max(0.0));
            ui.ctx().request_repaint();
        }
        action
    }

    /// One photo's card, and its versions' cards beside it, kept together on one row.
    fn draw_group(&mut self, ui: &mut egui::Ui, index: usize, d: &Draw, store: &Store, action: &mut Option<Action>) {
        let versions = if d.grid { 0 } else { store.versions(&self.items[index].path).len() };
        let vw = d.card * VERSION_CARD / CARD;
        let width = d.card + versions as f32 * (GROUP_GAP + vw);
        ui.allocate_ui_with_layout(egui::vec2(width, d.card + LABEL_HEIGHT), egui::Layout::left_to_right(egui::Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.draw_cards(ui, index, d, store, action, vw);
        });
    }

    fn draw_cards(&mut self, ui: &mut egui::Ui, index: usize, d: &Draw, store: &Store, action: &mut Option<Action>, vw: f32) {
        use crate::{theme, ui};
        let versions: Vec<crate::settings::Version> = store.versions(&self.items[index].path).to_vec();
        // A photo with versions and its version cards share one frame, drawn
        // behind them once their positions are known.
        let group_back = (!versions.is_empty() && !d.grid).then(|| ui.painter().add(egui::Shape::Noop));
        let item = &mut self.items[index];
        let (rect, response) = ui.allocate_exact_size(egui::vec2(d.card, d.card + LABEL_HEIGHT), egui::Sense::click());
        let card = egui::Rect::from_min_size(rect.min, egui::Vec2::splat(d.card));
        let is_current = d.current_index == Some(index);
        let is_selected = self.selected.contains(&index);
        let is_edited = store.contains(&item.path);
        // In the grid each card has a check mark at its bottom right, to pick several photos with.
        let check = egui::Rect::from_center_size(card.right_bottom() + egui::vec2(-14.0, -14.0), egui::vec2(18.0, 18.0));
        let on_check = d.grid && response.hover_pos().or(response.interact_pointer_pos()).is_some_and(|p| check.expand(4.0).contains(p));
        if is_current && d.scroll_to_current {
            self.scroll_want = Some(rect);
        }
        if ui.is_rect_visible(rect) {
            if matches!(item.thumb, Thumb::None) {
                let cache = if is_edited { crate::settings::thumb_file(&item.path) } else { None };
                let job = Job { generation: d.generation, index, path: item.path.clone(), cache, version: None };
                item.thumb = Thumb::Pending;
                Self::ask(&self.jobs, &mut self.asked, self.frame, job);
            } else if matches!(item.thumb, Thumb::Pending) {
                Self::still_wanted(&mut self.asked, index, None);
                if item.small.is_none() && !self.small.settled.contains(&index) {
                    self.small.wanted.push((index, item.path.clone()));
                }
            }
            let painter = ui.painter().with_clip_rect(rect.expand(2.0).intersect(ui.clip_rect()));
            // The card: a well with a hairline, amber when it is the open photo.
            let on_version = self.editing.as_ref().is_some_and(|(p, _)| *p == item.path);
            let (fill, border) = if is_current && on_version {
                (egui::Color32::from_rgb(0x1C, 0x1F, 0x26), egui::Stroke::new(1.0_f32, theme::tint(theme::ACCENT, 0.7)))
            } else if is_current {
                (egui::Color32::from_rgb(0x1C, 0x1F, 0x26), egui::Stroke::new(2.0_f32, theme::ACCENT))
            } else if is_selected {
                (egui::Color32::from_rgb(0x1C, 0x1F, 0x26), egui::Stroke::new(1.0_f32, theme::tint(theme::ACCENT, 0.7)))
            } else if response.hovered() {
                (egui::Color32::from_rgb(0x17, 0x1A, 0x20), egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(40)))
            } else {
                (theme::WELL, theme::hairline())
            };
            painter.rect(card, 6.0, fill, border);
            // The picture, whole, inside the same margin on every side.
            let inner = card.shrink(6.0);
            let ready = match &item.thumb {
                Thumb::Ready(texture) => Some(texture),
                Thumb::None | Thumb::Pending => item.small.as_ref(),
                Thumb::Failed => None,
            };
            match (&item.thumb, ready) {
                (_, Some(texture)) => {
                    let size = texture.size_vec2();
                    let scale = (inner.width() / size.x).min(inner.height() / size.y);
                    let picture = egui::Rect::from_center_size(inner.center(), size * scale);
                    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    painter.image(texture.id(), picture, uv, egui::Color32::WHITE);
                }
                (Thumb::Failed, _) => {
                    // Still, so it doesn't look as if it were still coming.
                    painter.text(inner.center(), egui::Align2::CENTER_CENTER, "no preview", theme::font(11.0), theme::FADED);
                }
                _ => loading(ui, &painter, inner),
            }
            // File type, top left of the card.
            let badge = if item.ext == "jpeg" { "JPG" } else if item.ext == "tiff" { "TIF" } else { item.ext.as_str() };
            let badge_color = if item.ext != "dng" && is_raw(&item.path) { theme::ACCENT } else { theme::TEAL };
            let label = painter.layout_no_wrap(badge.to_uppercase(), theme::bold(9.0), badge_color);
            let back = egui::Rect::from_min_size(card.min + egui::vec2(5.0, 5.0), label.size() + egui::vec2(8.0, 3.0));
            painter.rect(back, 3.0, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0), egui::Stroke::new(1.0_f32, theme::tint(badge_color, 0.45)));
            painter.galley(back.min + egui::vec2(4.0, 1.5), label, badge_color);
            // Beside it, as icons: where the photo is, once there is a server, and that it was edited on
            // a phone and not since here. One with no room before the "edited" mark goes on the next row.
            let mut at = egui::pos2(back.max.x + 4.0, back.min.y);
            let mut mark = |icons: &[ui::Icon], color: egui::Color32| {
                let size = egui::vec2(icons.len() as f32 * 13.0 + 4.0, back.height());
                if at.x + size.x > card.right() - 22.0 {
                    at = egui::pos2(back.min.x, at.y + back.height() + 3.0);
                }
                let pill = egui::Rect::from_min_size(at, size);
                painter.rect(pill, 3.0, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0), egui::Stroke::new(1.0_f32, theme::tint(color, 0.45)));
                for (i, icon) in icons.iter().enumerate() {
                    let middle = egui::pos2(pill.min.x + 8.5 + i as f32 * 13.0, pill.center().y);
                    ui::draw_icon(&painter, *icon, egui::Rect::from_center_size(middle, egui::vec2(9.0, 9.0)), color);
                }
                at.x = pill.max.x + 4.0;
            };
            if d.card >= 80.0 {
                match crate::uploads::place(&item.path) {
                    Some(crate::uploads::Place::ThisPc) => mark(&[ui::Icon::Computer], theme::FADED),
                    Some(crate::uploads::Place::Server) => mark(&[ui::Icon::Server], theme::TEAL),
                    Some(crate::uploads::Place::Both) => mark(&[ui::Icon::Computer, ui::Icon::Server], theme::TEAL),
                    None => {}
                }
            }
            if store.edited_on_phone(&item.path).is_some() {
                mark(&[ui::Icon::Phone], theme::TEAL);
            }
            if is_edited {
                // "Edited" mark, top right: a dark disc with two little sliders.
                let c = card.right_top() + egui::vec2(-13.0, 13.0);
                painter.circle(c, 7.5, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0), egui::Stroke::new(1.0_f32, theme::tint(theme::ACCENT, 0.7)));
                for (dy, knob) in [(-2.2_f32, 1.8_f32), (2.2, -1.8)] {
                    let y = c.y + dy;
                    painter.line_segment([egui::pos2(c.x - 4.0, y), egui::pos2(c.x + 4.0, y)], egui::Stroke::new(1.1_f32, theme::ACCENT));
                    painter.circle_filled(egui::pos2(c.x + knob, y), 1.7, theme::ACCENT);
                }
            }
            if d.grid && (is_selected || response.hovered()) {
                let border = if on_check { theme::TEXT_BRIGHT } else { egui::Color32::from_white_alpha(130) };
                if is_selected {
                    painter.rect(check, 4.0, theme::SELECTED, egui::Stroke::new(1.2_f32, if on_check { border } else { theme::TEAL }));
                    let c = check.center();
                    painter.add(egui::Shape::line(vec![c + egui::vec2(-4.0, 0.3), c + egui::vec2(-1.2, 3.2), c + egui::vec2(4.2, -3.2)], egui::Stroke::new(1.8_f32, theme::TEXT_BRIGHT)));
                } else {
                    painter.rect(check, 4.0, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0), egui::Stroke::new(1.2_f32, border));
                }
            }
            if !versions.is_empty() {
                // Versions mark, bottom right: two stacked frames and the count.
                let galley = painter.layout_no_wrap(format!("{}", versions.len() + 1), theme::bold(9.5), theme::TEAL);
                let size = egui::vec2(galley.size().x + 20.0, galley.size().y + 4.0);
                let back = egui::Rect::from_min_size(card.right_bottom() - size - egui::vec2(if d.grid { 28.0 } else { 5.0 }, 5.0), size);
                painter.rect(back, 3.0, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0), egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.5)));
                let icon = egui::Rect::from_min_size(back.min + egui::vec2(4.0, 3.5), egui::vec2(8.0, 6.0));
                painter.rect_stroke(icon.translate(egui::vec2(2.5, -1.5)), 1.0, egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.6)));
                painter.rect(icon, 1.0, egui::Color32::from_rgb(0x11, 0x13, 0x17), egui::Stroke::new(1.0_f32, theme::TEAL));
                painter.galley(egui::pos2(back.min.x + 15.0, back.min.y + 2.0), galley, theme::TEAL);
            }
            let rating = store.rating(&item.path);
            if rating > 0 {
                // Stars Quick rating added are the last ones, in teal.
                let quick = store.checks(&item.path).stars.min(rating);
                let mut job = egui::text::LayoutJob::default();
                let format = |color| egui::TextFormat { font_id: theme::font(10.0), color, ..Default::default() };
                job.append(&stars(rating - quick), 0.0, format(theme::ACCENT));
                job.append(&stars(quick), 0.0, format(theme::TEAL));
                let galley = painter.layout_job(job);
                let back = egui::Rect::from_min_size(card.left_bottom() + egui::vec2(5.0, -5.0 - galley.size().y - 2.0), galley.size() + egui::vec2(6.0, 2.0));
                painter.rect_filled(back, 3.0, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0));
                painter.galley(back.min + egui::vec2(3.0, 1.0), galley, theme::ACCENT);
            }
            // Name under the card, never wider than the card.
            let color = if is_current { theme::TEXT_BRIGHT } else if is_selected { theme::TEXT } else { theme::FADED };
            let mut job = egui::text::LayoutJob::single_section(item.name.clone(), egui::TextFormat { font_id: theme::font(11.0), color, ..Default::default() });
            job.wrap = egui::text::TextWrapping { max_width: d.card, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            let galley = ui.fonts(|f| f.layout_job(job));
            painter.galley(egui::pos2(card.center().x - galley.size().x * 0.5, card.bottom() + 4.0), galley, color);
        }

        // Click opens; Ctrl-click adds or removes from the selection; Shift-click
        // selects everything from the open photo to here.
        if response.clicked() {
            let modifiers = ui.input(|i| i.modifiers);
            if modifiers.command || on_check {
                if self.selected.is_empty() {
                    self.selected.extend(d.current_index);
                }
                if !self.selected.remove(&index) {
                    self.selected.insert(index);
                }
            } else if modifiers.shift {
                let anchor = d.current_index.or_else(|| self.selected.iter().next().copied()).unwrap_or(index);
                let (from, to) = (anchor.min(index), anchor.max(index));
                self.selected = d.shown.iter().copied().filter(|i| (from..=to).contains(i)).collect();
            } else {
                self.selected = std::iter::once(index).collect();
                // The open photo's own card while one of its versions is edited: back to its
                // main edit, as "Main edit" in the Versions panel does.
                let on_version = self.editing.as_ref().is_some_and(|(p, _)| *p == item.path);
                if !is_current || on_version {
                    *action = Some(Action::Open(item.path.clone()));
                    if d.grid {
                        self.clicked = Some(item.path.clone());
                    }
                }
            }
        }
        if d.grid && response.double_clicked() && !on_check && !ui.input(|i| i.modifiers.any()) {
            *action = Some(Action::Edit(self.items[index].path.clone()));
        }
        let path = &self.items[index].path;
        let mut hover = match versions.len() {
            0 => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            n => format!("{}  ·  the current edit, and {n} saved version{}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), if n == 1 { "" } else { "s" }),
        };
        // What the icons on the card mean, for this photo.
        if d.card >= 80.0 {
            hover.push_str(match crate::uploads::place(path) {
                Some(crate::uploads::Place::ThisPc) => "\nOn this computer only",
                Some(crate::uploads::Place::Server) => "\nOn the server",
                Some(crate::uploads::Place::Both) => "\nOn this computer and on the server",
                None => "",
            });
        }
        if let Some((phone, _)) = store.edited_on_phone(path) {
            hover.push_str(&format!("\nEdited on {phone}"));
        }
        response.on_hover_text(hover).context_menu(|ui| {
            let targets = if is_selected && d.selection_paths.len() > 1 { d.selection_paths.to_vec() } else { vec![path.clone()] };
            if let Some(picked) = edit_menu(ui, path, &targets, d.grid, is_current || is_edited, d.can_paste, targets.iter().any(|t| store.checks(t).stars > 0)) {
                *action = Some(picked);
            }
        });

        // The photo's saved versions, as smaller cards linked to it in one frame.
        if let Some(back) = group_back {
            let photo = self.items[index].path.clone();
            let main_thumb = match &self.items[index].thumb {
                Thumb::Ready(t) => Some(t.clone()),
                _ => None,
            };
            let mut group = rect;
            for (vi, version) in versions.iter().enumerate() {
                ui.add_space(GROUP_GAP - ui.spacing().item_spacing.x);
                let (vrect, vresponse) = ui.allocate_exact_size(egui::vec2(vw, d.card + LABEL_HEIGHT), egui::Sense::click());
                group = group.union(vrect);
                if !ui.is_rect_visible(vrect) {
                    continue;
                }
                let key = crate::settings::version_key(&photo, version);
                if !self.version_thumbs.contains_key(&key) {
                    // Read a thumbnail rendered earlier; there is none until the
                    // photo has been opened once since the version was saved.
                    let file = crate::settings::version_thumb_file(&key).filter(|f| f.is_file());
                    let state = match file {
                        Some(file) => {
                            let job = Job { generation: d.generation, index, path: photo.clone(), cache: Some(file), version: Some(key.clone()) };
                            Self::ask(&self.jobs, &mut self.asked, self.frame, job);
                            Thumb::Pending
                        }
                        None => Thumb::Failed,
                    };
                    self.version_thumbs.insert(key.clone(), state);
                }
                if matches!(self.version_thumbs.get(&key), Some(Thumb::Pending)) {
                    Self::still_wanted(&mut self.asked, index, Some(&key));
                }
                let texture = match self.version_thumbs.get(&key) {
                    Some(Thumb::Ready(t)) => Some((t.clone(), true)),
                    _ => main_thumb.clone().map(|t| (t, false)),
                };
                let painter = ui.painter().with_clip_rect(vrect.expand(2.0).intersect(ui.clip_rect()));
                let vcard = egui::Rect::from_min_size(vrect.min + egui::vec2(0.0, 6.0), egui::vec2(vw, d.card - 12.0));
                let editing = self.editing.as_ref().is_some_and(|(p, n)| *p == photo && *n == version.name);
                let (fill, border) = if editing {
                    (egui::Color32::from_rgb(0x1C, 0x1F, 0x26), egui::Stroke::new(2.0_f32, theme::TEAL))
                } else if vresponse.hovered() {
                    (egui::Color32::from_rgb(0x17, 0x1A, 0x20), egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.8)))
                } else {
                    (theme::WELL, egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.35)))
                };
                painter.rect(vcard, 5.0, fill, border);
                let inner = vcard.shrink(5.0);
                if let Some((texture, rendered)) = texture {
                    let size = texture.size_vec2();
                    let scale = (inner.width() / size.x).min(inner.height() / size.y);
                    let picture = egui::Rect::from_center_size(inner.center(), size * scale);
                    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    // Not rendered yet: the photo's own thumbnail, dimmed.
                    let tint = if rendered { egui::Color32::WHITE } else { egui::Color32::from_gray(110) };
                    painter.image(texture.id(), picture, uv, tint);
                } else if !matches!(self.items[index].thumb, Thumb::Failed) {
                    loading(ui, &painter, inner);
                }
                // "V1", "V2"... top left, in the versions' colour.
                let label = painter.layout_no_wrap(format!("V{}", vi + 1), theme::bold(9.0), theme::TEAL);
                let badge = egui::Rect::from_min_size(vcard.min + egui::vec2(4.0, 4.0), label.size() + egui::vec2(8.0, 3.0));
                painter.rect(badge, 3.0, egui::Color32::from_rgba_unmultiplied(0x11, 0x13, 0x17, 0xE0), egui::Stroke::new(1.0_f32, theme::tint(theme::TEAL, 0.45)));
                painter.galley(badge.min + egui::vec2(4.0, 1.5), label, theme::TEAL);
                // The version's name under it.
                let mut job = egui::text::LayoutJob::single_section(version.name.clone(), egui::TextFormat { font_id: theme::font(10.5), color: theme::tint(theme::TEAL, 0.9), ..Default::default() });
                job.wrap = egui::text::TextWrapping { max_width: vw, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let galley = ui.fonts(|f| f.layout_job(job));
                painter.galley(egui::pos2(vcard.center().x - galley.size().x * 0.5, vrect.min.y + d.card + 4.0), galley, theme::TEAL);
                if vresponse.clicked() {
                    *action = Some(Action::OpenVersion(photo.clone(), vi));
                }
                vresponse.on_hover_text(format!("{}  ·  version {} of {}: {}\nClick to open the photo at this version", photo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), vi + 1, versions.len(), version.name)).context_menu(|ui| {
                    if let Some(picked) = version_menu(ui, &photo, vi, d.can_paste) {
                        *action = Some(picked);
                    }
                });
            }
            // The shared frame: a tinted panel behind the photo and its versions,
            // with a line along the bottom joining them.
            let frame = group.expand2(egui::vec2(3.0, 2.0));
            ui.painter().set(back, egui::Shape::rect_filled(frame, 8.0, egui::Color32::from_rgba_unmultiplied(0x2A, 0x9D, 0x8F, 18)));
            let y = rect.min.y + d.card + 1.5;
            ui.painter().line_segment([egui::pos2(rect.center().x, y), egui::pos2(group.max.x - vw * 0.5, y)], egui::Stroke::new(1.5_f32, theme::tint(theme::TEAL, 0.5)));
        }
    }
}

/// What the user asked for in the filmstrip or in a right-click menu.
pub enum Action {
    /// Show another folder.
    Folder(PathBuf),
    Open(PathBuf),
    /// Open this photo in the Edit room.
    Edit(PathBuf),
    /// Copy this photo's settings.
    Copy(PathBuf),
    /// Paste the copied settings onto these photos.
    Paste(Vec<PathBuf>),
    /// Give these photos this many stars (0 removes the rating).
    Rate(Vec<PathBuf>, u8),
    /// Export these photos, each with its own settings.
    Export(Vec<PathBuf>),
    /// Convert these raw photos to DNG; `true` also embeds the original raw file.
    ToDng(Vec<PathBuf>, bool),
    /// Open this photo at its saved version number n (0-based).
    OpenVersion(PathBuf, usize),
    /// Delete this photo's saved version number n.
    DeleteVersion(PathBuf, usize),
    /// Copy the settings of this photo's version number n.
    CopyVersion(PathBuf, usize),
    /// Paste the copied settings onto this photo's version number n.
    PasteVersion(PathBuf, usize),
    /// Export this photo at its version number n.
    ExportVersion(PathBuf, usize),
    /// Send these photos to Develop server.
    Send(Vec<PathBuf>),
    /// Quick rating for these photos.
    QuickRate(Vec<PathBuf>),
    /// Take off the stars Quick rating gave these photos.
    RemoveQuick(Vec<PathBuf>),
    /// Move these photos to the Recycle Bin or Trash (asked first).
    Delete(Vec<PathBuf>),
}

/// Whether the photo has every part of `search` in its file name, keywords, people or automatic
/// keywords (see library::has_all). An empty search matches everything.
pub fn matches_search(search: &str, path: &Path, store: &Store, automatic: &[String]) -> bool {
    let terms = crate::library::terms(search);
    if terms.is_empty() {
        return true;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tags: Vec<&String> = store.keywords(path).iter().chain(store.people(path)).chain(automatic).collect();
    crate::library::has_all(&terms, &name, &tags)
}

pub fn stars(count: u8) -> String {
    "★".repeat(count as usize)
}

/// The right-click menu shared by the filmstrip and the main picture.
/// "Show in File Explorer" / "Show in Finder": the photo's folder, with the photo selected.
pub const REVEAL: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else if cfg!(windows) {
    "Show in File Explorer"
} else {
    "Show in folder"
};

/// The right-click menu of a saved version's card: what the main edit's menu offers that
/// belongs to one edit (export, copy, paste), for this version, and opening or deleting it.
pub fn version_menu(ui: &mut egui::Ui, photo: &Path, n: usize, can_paste: bool) -> Option<Action> {
    let mut action = None;
    let mut item = |ui: &mut egui::Ui, enabled: bool, label: &str, hint: &str, picked: Action| {
        if ui.add_enabled(enabled, egui::Button::new(label)).on_hover_text(hint).clicked() {
            action = Some(picked);
            ui.close_menu();
        }
    };
    item(ui, true, "Open this version", "Edit the photo at this version", Action::OpenVersion(photo.to_path_buf(), n));
    item(ui, true, "Export this version…", "Export the photo with this version's settings", Action::ExportVersion(photo.to_path_buf(), n));
    ui.separator();
    item(ui, true, "Copy settings", "Copy this version's settings, to paste onto other photos or versions", Action::CopyVersion(photo.to_path_buf(), n));
    item(ui, can_paste, "Paste settings", "Put the copied settings on this version (its crop and rotation stay)", Action::PasteVersion(photo.to_path_buf(), n));
    ui.separator();
    if ui.button(REVEAL).on_hover_text(photo.display().to_string()).clicked() {
        crate::reveal_in_folder(photo);
        ui.close_menu();
    }
    ui.separator();
    item(ui, true, "Delete this version", "The photo and its main edit stay", Action::DeleteVersion(photo.to_path_buf(), n));
    action
}

/// The short list: what is done to one photo most often. Everything else is under More, which
/// the bar for picked photos also has.
pub fn edit_menu(ui: &mut egui::Ui, photo: &Path, targets: &[PathBuf], choosing: bool, can_copy: bool, can_paste: bool, has_quick: bool) -> Option<Action> {
    let mut action = None;
    if choosing {
        if ui.button("Edit").on_hover_text("Open it in the Edit room (or double-click it)").clicked() {
            action = Some(Action::Edit(photo.to_path_buf()));
            ui.close_menu();
        }
        ui.separator();
    }
    copy_paste(ui, photo, targets, can_copy, can_paste, &mut action);
    ui.separator();
    let export = if targets.len() > 1 { format!("Export {} photos…", targets.len()) } else { "Export…".to_owned() };
    if ui.button(export).clicked() {
        action = Some(Action::Export(targets.to_vec()));
        ui.close_menu();
    }
    let rate = if targets.len() > 1 { format!("Rate {} photos", targets.len()) } else { "Rating".to_owned() };
    ui.menu_button(rate, |ui| {
        for n in (0..=5u8).rev() {
            let label = if n == 0 { "No rating".to_owned() } else { stars(n) };
            if ui.button(label).clicked() {
                action = Some(Action::Rate(targets.to_vec(), n));
                ui.close_menu();
            }
        }
    });
    ui.menu_button("More", |ui| {
        quick_item(ui, targets, &mut action);
        send_item(ui, targets, &mut action);
        more_items(ui, targets, has_quick, &mut action);
    });
    ui.separator();
    show_and_delete(ui, photo, targets, &mut action);
    action
}

pub fn copy_paste(ui: &mut egui::Ui, photo: &Path, targets: &[PathBuf], can_copy: bool, can_paste: bool, action: &mut Option<Action>) {
    if ui.add_enabled(can_copy, egui::Button::new("Copy settings")).on_disabled_hover_text("This photo has no edits to copy").clicked() {
        *action = Some(Action::Copy(photo.to_path_buf()));
        ui.close_menu();
    }
    let paste = if targets.len() > 1 { format!("Paste settings to {} photos", targets.len()) } else { "Paste settings".to_owned() };
    if ui.add_enabled(can_paste, egui::Button::new(paste)).on_disabled_hover_text("Copy a photo's settings first").clicked() {
        *action = Some(Action::Paste(targets.to_vec()));
        ui.close_menu();
    }
}

pub const QUICK_HINT: &str = "Add a star to photos that pass the checks you choose (sharp, well exposed…), on top of their stars";
pub const SEND_HINT: &str = "Copy into the upload folder on Develop server, filed as set under Library";

pub fn quick_item(ui: &mut egui::Ui, targets: &[PathBuf], action: &mut Option<Action>) {
    if ui.button("Quick rating…").on_hover_text(QUICK_HINT).clicked() {
        *action = Some(Action::QuickRate(targets.to_vec()));
        ui.close_menu();
    }
}

pub fn send_item(ui: &mut egui::Ui, targets: &[PathBuf], action: &mut Option<Action>) {
    if crate::uploads::available() && ui.button("Send to the server…").on_hover_text(SEND_HINT).clicked() {
        *action = Some(Action::Send(targets.to_vec()));
        ui.close_menu();
    }
}

/// What is needed now and then: DNG copies, and taking off Quick rating's stars.
pub fn more_items(ui: &mut egui::Ui, targets: &[PathBuf], has_quick: bool, action: &mut Option<Action>) {
    if has_quick && ui.button("Remove Quick rating stars").on_hover_text("Take off only the stars Quick rating added (shown in teal)").clicked() {
        *action = Some(Action::RemoveQuick(targets.to_vec()));
        ui.close_menu();
    }
    let any_raw = targets.iter().any(|p| is_raw(p) && extension_of(p) != "dng");
    for (text, hint, embed) in [
        ("Convert to DNG…", "The original raw data in the open DNG format, losslessly compressed. Develop's edits come along in a .dvlp file beside it.", false),
        ("Convert to DNG, embedding the original…", "As Convert to DNG, with the original raw file stored inside the DNG so it can be extracted again (larger files)", true),
    ] {
        if ui.add_enabled(any_raw, egui::Button::new(text)).on_hover_text(hint).on_disabled_hover_text("Only camera raw files can be converted").clicked() {
            *action = Some(Action::ToDng(targets.to_vec(), embed));
            ui.close_menu();
        }
    }
}

pub fn show_and_delete(ui: &mut egui::Ui, photo: &Path, targets: &[PathBuf], action: &mut Option<Action>) {
    if ui.button(REVEAL).on_hover_text(photo.display().to_string()).clicked() {
        crate::reveal_in_folder(photo);
        ui.close_menu();
    }
    let delete = if targets.len() > 1 { format!("Delete {} photos…", targets.len()) } else { "Delete…".to_owned() };
    if ui.button(delete).on_hover_text(format!("Move to the {} with their edits (asked first); they can be put back from there. Key: Delete", crate::trash::BIN)).clicked() {
        *action = Some(Action::Delete(targets.to_vec()));
        ui.close_menu();
    }
}

/// A thumbnail saved earlier for an edited photo.
fn cached_thumbnail(file: &Path) -> Option<egui::ColorImage> {
    let rgb = image::open(file).ok()?.to_rgb8();
    Some(egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw()))
}

/// A small picture of a file for the filmstrip, turned upright: the preview JPEG inside a
/// raw file, or the picture itself scaled down for JPEG, PNG and TIFF.
fn thumbnail(path: &Path) -> Option<egui::ColorImage> {
    let info = tiff_info(path);
    let orientation = info.as_ref().map_or(1, |i| i.orientation);
    let finish = |decoded: image::DynamicImage| {
        let rgb = upright(decoded.thumbnail(THUMB_PX * 3, THUMB_PX), orientation).to_rgb8();
        egui::ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw())
    };
    if !is_raw(path) {
        return crate::heic::open_picture_in_turn(path).ok().map(finish);
    }
    let mut file = File::open(path).ok()?;
    for (offset, len) in info?.jpegs {
        let mut bytes = vec![0u8; len as usize];
        if file.seek(SeekFrom::Start(offset)).is_err() || file.read_exact(&mut bytes).is_err() {
            continue;
        }
        if let Ok(decoded) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) {
            return Some(finish(decoded));
        }
    }
    // Formats without a TIFF-style preview (Minolta MRW, Sigma X3F, old Canon CRW...): ask
    // the decoder for the preview it knows how to find.
    decoder_preview(path).map(finish)
}

#[cfg(test)]
mod tests {
    use super::{reveal, shimmer};

    #[test]
    fn the_loading_shimmer_rises_and_falls_then_rests() {
        assert_eq!(shimmer(0.0), 0.0);
        assert!((shimmer(0.25) - 1.0).abs() < 1e-5, "brightest half way through the pulse");
        assert!(shimmer(0.49) < 0.1);
        assert_eq!(shimmer(0.7), 0.0, "then it rests");
    }

    #[test]
    fn a_card_in_view_is_left_where_it_is_and_one_cut_off_moves_only_into_view() {
        // View 0..500 of the content.
        assert_eq!(reveal(10.0, 200.0, 0.0, 500.0, 6.0), None, "whole: no scroll");
        assert_eq!(reveal(300.0, 490.0, 0.0, 500.0, 6.0), None, "near the bottom but whole: no scroll");
        // Cut off at the bottom: just enough to show it.
        assert_eq!(reveal(400.0, 590.0, 0.0, 500.0, 6.0), Some(96.0));
        // Cut off at the top: just enough to show it.
        assert_eq!(reveal(90.0, 280.0, 100.0, 500.0, 6.0), Some(84.0));
        // Taller than the view: its top.
        assert_eq!(reveal(400.0, 1100.0, 0.0, 500.0, 6.0), Some(394.0));
    }
}
