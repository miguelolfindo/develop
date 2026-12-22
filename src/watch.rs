//! Watching the open folder for sidecars changed by another program (an AI assistant editing
//! through the MCP server, or another copy of Develop), and for photos added or removed outside
//! Develop, so the filmstrip shows them without a refresh.
//!
//! The system tells Develop when a file in the folder changes (on Windows through
//! `ReadDirectoryChangesW`), so nothing is checked while nothing changes. A save often arrives
//! as several notices in a row, so a sidecar is only read again once its notices have stopped
//! for `SETTLE`. When the system reports that too much changed at once to list, the whole
//! folder is read again. Shared folders on another computer can miss notices, so there the
//! folder is checked every few seconds instead.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use eframe::egui;
use notify::Watcher;

/// How long a sidecar's notices must have stopped before it is read.
const SETTLE: Duration = Duration::from_millis(250);
/// How long photo files must have stopped changing before the folder is listed again (a big
/// raw being copied in sends many notices).
const FILES_SETTLE: Duration = Duration::from_millis(1000);
/// How often a shared folder on another computer is checked.
const NETWORK_CHECK: Duration = Duration::from_secs(3);

enum Notice {
    Changed(PathBuf),
    /// Too much changed to list: read the whole folder again.
    Everything,
    /// A photo was added, removed or renamed.
    Files,
}

pub struct FolderWatch {
    dir: PathBuf,
    /// Kept so the watching goes on; dropping it stops it. Filled in by a background thread,
    /// since starting to watch a network folder means looking at every file in it first.
    _watcher: std::sync::Arc<std::sync::Mutex<Option<Box<dyn Watcher + Send>>>>,
    notices: Receiver<Notice>,
    /// Photos whose sidecar changed, with the time of the latest notice.
    waiting: HashMap<PathBuf, Instant>,
    everything: Option<Instant>,
    /// When a photo was last added, removed or renamed (until the folder is listed again).
    files: Option<Instant>,
}

/// What has settled since the last call: photos whose sidecar changed, and whether the whole
/// folder should be read again.
pub struct Settled {
    pub photos: Vec<PathBuf>,
    pub everything: bool,
    /// Photos were added or removed: list the folder again.
    pub files: bool,
}

fn is_sidecar(path: &Path) -> bool {
    path.extension().is_some_and(|x| x.eq_ignore_ascii_case(crate::settings::SIDECAR_EXTENSION))
}

impl FolderWatch {
    /// Start watching `dir` (not its subfolders). None when the folder cannot be watched.
    pub fn new(dir: &Path, ctx: &egui::Context) -> Option<Self> {
        let (tx, notices) = mpsc::channel();
        let ctx = ctx.clone();
        let handler = move |result: notify::Result<notify::Event>| {
            let mut wake = false;
            match result {
                Ok(event) => {
                    if event.need_rescan() {
                        wake |= tx.send(Notice::Everything).is_ok();
                    }
                    let listing = matches!(event.kind, notify::EventKind::Create(_) | notify::EventKind::Remove(_) | notify::EventKind::Modify(notify::event::ModifyKind::Name(_)));
                    if listing && event.paths.iter().any(|p| develop_engine::files::is_supported(p) && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))) {
                        wake |= tx.send(Notice::Files).is_ok();
                    }
                    for path in event.paths.into_iter().filter(|p| is_sidecar(p)) {
                        wake |= tx.send(Notice::Changed(path)).is_ok();
                    }
                }
                Err(_) => wake = tx.send(Notice::Everything).is_ok(),
            }
            // Only sidecars, and photos coming or going, wake the app (not a photo being read).
            if wake {
                ctx.request_repaint_after(SETTLE + Duration::from_millis(20));
            }
        };
        let network = dir.to_string_lossy().starts_with(r"\\");
        let slot: std::sync::Arc<std::sync::Mutex<Option<Box<dyn Watcher + Send>>>> = Default::default();
        let (keep, folder) = (slot.clone(), dir.to_path_buf());
        std::thread::spawn(move || {
            let made: Option<Box<dyn Watcher + Send>> = match network {
                false => match notify::recommended_watcher(handler.clone()) {
                    Ok(w) => Some(Box::new(w)),
                    Err(_) => notify::PollWatcher::new(handler, notify::Config::default().with_poll_interval(NETWORK_CHECK)).ok().map(|w| Box::new(w) as Box<dyn Watcher + Send>),
                },
                true => notify::PollWatcher::new(handler, notify::Config::default().with_poll_interval(NETWORK_CHECK)).ok().map(|w| Box::new(w) as Box<dyn Watcher + Send>),
            };
            if let Some(mut w) = made {
                if w.watch(&folder, notify::RecursiveMode::NonRecursive).is_ok() {
                    if let Ok(mut s) = keep.lock() {
                        *s = Some(w);
                    }
                }
            }
        });
        Some(Self { dir: dir.to_path_buf(), _watcher: slot, notices, waiting: HashMap::new(), everything: None, files: None })
    }

    /// The folder being watched.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Changes whose notices have stopped for `SETTLE`. Asks for another look when some are
    /// still settling.
    pub fn settled(&mut self, ctx: &egui::Context) -> Settled {
        let now = Instant::now();
        while let Ok(notice) = self.notices.try_recv() {
            match notice {
                Notice::Changed(path) => {
                    // The photo is the sidecar's name without `.dvlp`, in the folder as Develop
                    // names it (the system may spell the folder differently).
                    if let Some(name) = path.file_name() {
                        let photo = self.dir.join(name).with_extension("");
                        self.waiting.insert(photo, now);
                    }
                }
                Notice::Everything => self.everything = Some(now),
                Notice::Files => self.files = Some(now),
            }
        }
        let mut photos = Vec::new();
        self.waiting.retain(|photo, at| {
            let done = now.duration_since(*at) >= SETTLE;
            if done {
                photos.push(photo.clone());
            }
            !done
        });
        let everything = self.everything.is_some_and(|at| now.duration_since(at) >= SETTLE);
        if everything {
            self.everything = None;
        }
        let files = self.files.is_some_and(|at| now.duration_since(at) >= FILES_SETTLE);
        if files {
            self.files = None;
        }
        if !self.waiting.is_empty() || self.everything.is_some() {
            ctx.request_repaint_after(SETTLE);
        }
        if self.files.is_some() {
            ctx.request_repaint_after(FILES_SETTLE);
        }
        Settled { photos, everything, files }
    }
}
