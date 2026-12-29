//! Keywords of the whole library: counted, and changed on every photo that has them.
//!
//! A word can be on thousands of photos in hundreds of folders, so the edit files are changed in
//! the background. Only the photos of folders that are open are changed in the window's own
//! memory, as any edit is: something changed there a moment ago may not be written yet.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

pub use develop_engine::keywords::WordChange;
pub use develop_engine::library::{WordCounts, WordPhotos};

use eframe::egui;

use crate::library::Library;
use crate::settings::{write_keywords, Store, WordsWritten};

/// What is to become of a photo's keywords.
#[derive(Clone)]
enum Want {
    Change(Arc<WordChange>),
    /// One word more: an automatic one that becomes the photo's own.
    Add(Arc<String>),
    /// Back to `to`, if they are still as the change left them.
    Back { from: Vec<String>, to: Vec<String> },
}

impl Want {
    fn of(&self, have: &[String]) -> Option<Vec<String>> {
        match self {
            Want::Change(change) => change.applied(have),
            Want::Add(word) => (!have.iter().any(|w| w.to_lowercase() == word.to_lowercase())).then(|| [have, &[word.to_string()]].concat()),
            Want::Back { from, to } => (from == have && from != to).then(|| to.clone()),
        }
    }
}

/// A photo whose keywords were changed: from what, to what.
struct Changed {
    photo: PathBuf,
    before: Vec<String>,
    after: Vec<String>,
}

/// How a change went.
pub struct WordsDone {
    /// Photos changed.
    pub changed: usize,
    /// Photos that could not be reached (or written), counted by folder: they still have the word.
    pub missed: Vec<(PathBuf, usize)>,
    /// Undo only: photos whose keywords were changed since, which stay as they are.
    pub left: usize,
    /// Takes this change back. None when nothing changed.
    pub undo: Option<WordsUndo>,
    /// Does it on the photos that were missed. None when none were.
    pub again: Option<WordsAgain>,
}

pub struct WordsUndo(Vec<Changed>);

pub struct WordsAgain(Vec<(PathBuf, Want)>);

/// What the background did.
#[derive(Default)]
struct Outcome {
    changed: Vec<Changed>,
    /// In folders that are open: for the window to do.
    open: Vec<(PathBuf, Want)>,
    missed: Vec<(PathBuf, Want)>,
    left: usize,
}

/// A change on its way. `poll` it on every frame until it is done.
pub struct WordsJob {
    rx: Receiver<Outcome>,
    progress: Arc<(AtomicUsize, AtomicUsize)>,
    ctx: egui::Context,
    /// The words that must not come back as automatic ones where they were taken away.
    gone: Vec<String>,
}

impl WordsJob {
    /// Photos done, and in all (0 while they are being looked for).
    pub fn progress(&self) -> (usize, usize) {
        (self.progress.0.load(Relaxed), self.progress.1.load(Relaxed))
    }

    /// How it went, once it is done (then the job is over).
    pub fn poll(&mut self, store: &mut Store, library: &Library) -> Option<WordsDone> {
        let mut out = match self.rx.try_recv() {
            Ok(out) => out,
            Err(TryRecvError::Empty) => {
                self.ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return None;
            }
            Err(TryRecvError::Disconnected) => Outcome::default(),
        };
        for (photo, want) in std::mem::take(&mut out.open) {
            let before = store.keywords(&photo).to_vec();
            match want.of(&before) {
                Some(after) => {
                    store.set_keywords(&photo, after);
                    out.changed.push(Changed { before, after: store.keywords(&photo).to_vec(), photo });
                }
                None => out.left += matches!(want, Want::Back { .. }) as usize,
            }
        }
        // A folder that was opened meanwhile may have been read just before its file was changed.
        for c in &out.changed {
            let open = c.photo.parent().is_some_and(|d| store.has_folder(d));
            if open && store.keywords(&c.photo) == c.before.as_slice() {
                store.set_keywords(&c.photo, c.after.clone());
            }
        }
        library.note_keywords(out.changed.iter().map(|c| (&c.photo, &c.after)));
        if !self.gone.is_empty() {
            let photos: Vec<PathBuf> = out.changed.iter().map(|c| c.photo.clone()).collect();
            self.gone.iter().for_each(|w| library.refuse(&photos, w));
        }
        let mut folders: BTreeMap<PathBuf, usize> = BTreeMap::new();
        for (photo, _) in &out.missed {
            *folders.entry(photo.parent().unwrap_or(Path::new("")).to_path_buf()).or_default() += 1;
        }
        Some(WordsDone {
            changed: out.changed.len(),
            missed: folders.into_iter().collect(),
            left: out.left,
            undo: (!out.changed.is_empty()).then_some(WordsUndo(out.changed)),
            again: (!out.missed.is_empty()).then_some(WordsAgain(out.missed)),
        })
    }
}

/// Change the edit files of these photos, several at once (on a network drive the time goes on
/// waiting for it). `open`: the folders the window holds the edits of.
fn write_all(items: Vec<(PathBuf, Want)>, open: &HashSet<PathBuf>, done: &AtomicUsize) -> Outcome {
    let (next, out) = (AtomicUsize::new(0), Mutex::new(Outcome::default()));
    let reached: Mutex<HashMap<PathBuf, bool>> = Mutex::default();
    let one = |(photo, want): &(PathBuf, Want)| {
        let folder = photo.parent().unwrap_or(Path::new(""));
        let known = reached.lock().unwrap().get(folder).copied();
        let there = known.unwrap_or_else(|| {
            let there = folder.is_dir();
            reached.lock().unwrap().insert(folder.to_path_buf(), there);
            there
        });
        let item = || (photo.clone(), want.clone());
        if there && open.contains(folder) {
            out.lock().unwrap().open.push(item());
            return;
        }
        let mut after = Vec::new();
        let written = if there { write_keywords(photo, |have| want.of(have).inspect(|words| after = words.clone())) } else { WordsWritten::NotReached };
        let mut out = out.lock().unwrap();
        match written {
            WordsWritten::Was(before) => out.changed.push(Changed { photo: photo.clone(), before, after }),
            WordsWritten::Stay(_) => out.left += matches!(want, Want::Back { .. }) as usize,
            WordsWritten::NotReached => out.missed.push(item()),
        }
    };
    std::thread::scope(|s| {
        for _ in 0..crate::workers::in_flight_most().min(items.len()) {
            s.spawn(|| {
                crate::workers::lower_priority();
                while let Some(item) = items.get(next.fetch_add(1, Relaxed)) {
                    one(item);
                    done.fetch_add(1, Relaxed);
                }
            });
        }
    });
    out.into_inner().unwrap()
}

impl Library {
    /// Rename, join or remove keywords on every photo of the library that has them.
    pub fn change_words(&self, change: WordChange, store: &Store, ctx: &egui::Context) -> WordsJob {
        let which = change.take.iter().cloned().map(WordPhotos::Own).collect();
        let gone = change.gone().cloned().collect();
        self.words_job(which, Want::Change(Arc::new(change)), gone, store, ctx)
    }

    /// Make an automatic keyword the photos' own, wherever it was found.
    pub fn make_word_mine(&self, word: &str, store: &Store, ctx: &egui::Context) -> WordsJob {
        self.words_job(vec![WordPhotos::Automatic(word.to_owned())], Want::Add(Arc::new(word.to_owned())), Vec::new(), store, ctx)
    }

    /// Take a change back, on the photos that are still as it left them.
    pub fn undo_words(&self, undo: WordsUndo, store: &Store, ctx: &egui::Context) -> WordsJob {
        let items = undo.0.into_iter().map(|c| (c.photo, Want::Back { from: c.after, to: c.before })).collect();
        start(move || items, Vec::new(), store, ctx)
    }

    /// Try the photos that were missed again.
    pub fn words_again(&self, again: WordsAgain, store: &Store, ctx: &egui::Context) -> WordsJob {
        let gone = match again.0.first() {
            Some((_, Want::Change(change))) => change.gone().cloned().collect(),
            _ => Vec::new(),
        };
        start(move || again.0, gone, store, ctx)
    }

    fn words_job(&self, which: Vec<WordPhotos>, want: Want, gone: Vec<String>, store: &Store, ctx: &egui::Context) -> WordsJob {
        let photos = self.photos_finder();
        let find = move || {
            let mut seen = HashSet::new();
            let all = which.iter().flat_map(photos).filter(|p| seen.insert(p.clone())).collect::<Vec<_>>();
            all.into_iter().map(|p| (p, want.clone())).collect()
        };
        start(find, gone, store, ctx)
    }
}

fn start(items: impl FnOnce() -> Vec<(PathBuf, Want)> + Send + 'static, gone: Vec<String>, store: &Store, ctx: &egui::Context) -> WordsJob {
    let (tx, rx) = std::sync::mpsc::channel();
    let progress: Arc<(AtomicUsize, AtomicUsize)> = Default::default();
    let (told, open, repaint) = (progress.clone(), store.open_folders().clone(), ctx.clone());
    std::thread::spawn(move || {
        let items = items();
        told.1.store(items.len(), Relaxed);
        let _ = tx.send(write_all(items, &open, &told.0));
        repaint.request_repaint();
    });
    WordsJob { rx, progress, ctx: ctx.clone(), gone }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(mut job: WordsJob, store: &mut Store, library: &Library) -> WordsDone {
        for _ in 0..500 {
            if let Some(done) = job.poll(store, library) {
                return done;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the change never finished");
    }

    #[test]
    fn a_word_is_changed_in_open_and_other_folders_and_back() {
        let top = std::env::temp_dir().join(format!("develop-words-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let photo = |folder: &str, name: &str| top.join(folder).join(name);
        let edit = |p: &Path, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(crate::settings::sidecar_path(p), format!("{}\n{text}", develop_engine::dvlp::SIDECAR_HEADER)).unwrap();
        };
        let (open, other, touched, without, away) = (photo("open", "a.jpg"), photo("other", "b.jpg"), photo("other", "c.jpg"), photo("other", "d.jpg"), photo("away", "e.jpg"));
        for p in [&open, &other, &touched, &away] {
            edit(p, "rating\t3\nkeywords\tsnow\txmas\n");
        }
        edit(&without, "rating\t2\nkeywords\tsea\n");
        let before = std::fs::read_to_string(crate::settings::sidecar_path(&without)).unwrap();
        std::fs::rename(top.join("away"), top.join("gone")).unwrap();
        let entry = |words: &[&str]| develop_engine::library::Photo { keywords: words.iter().map(|w| w.to_string()).collect(), ..Default::default() };
        let library = Library::with_photos([(&open, &["snow", "xmas"][..]), (&other, &["snow", "xmas"]), (&touched, &["snow", "xmas"]), (&without, &["sea"]), (&away, &["snow", "xmas"])].map(|(p, w)| (p.clone(), entry(w))));
        let mut store = Store::kept_nowhere();
        store.load_folder(&top.join("open"));
        // Stars given a moment ago, not written yet, stay.
        store.set_rating(&open, 5);
        let ctx = egui::Context::default();
        let read = |p: &Path| crate::settings::read_tags(p);

        let change = WordChange::new(vec!["xmas".into()], Some("Christmas")).unwrap();
        let done = finish(library.change_words(change, &store, &ctx), &mut store, &library);
        store.flush(true);
        assert_eq!((done.changed, done.left, &done.missed[..]), (3, 0, &[(top.join("away"), 1)][..]));
        for p in [&open, &other, &touched] {
            assert_eq!(read(p).keywords, ["snow", "Christmas"]);
        }
        assert_eq!((read(&open).rating, read(&other).rating), (5, 3));
        assert_eq!(std::fs::read_to_string(crate::settings::sidecar_path(&without)).unwrap(), before, "a photo without the word is left alone");
        assert!(!top.join("away").exists(), "nothing is made where the folder can't be reached");

        // The folder is back: only its photo is left to do.
        std::fs::rename(top.join("gone"), top.join("away")).unwrap();
        let again = finish(library.words_again(done.again.unwrap(), &store, &ctx), &mut store, &library);
        assert_eq!((again.changed, again.missed.len(), read(&away).keywords), (1, 0, vec!["snow".to_owned(), "Christmas".to_owned()]));

        // Taken back, except where the keywords were changed since.
        assert_eq!(write_keywords(&touched, |_| Some(vec!["Christmas".into(), "tree".into()])), WordsWritten::Was(vec!["snow".into(), "Christmas".into()]));
        let back = finish(library.undo_words(done.undo.unwrap(), &store, &ctx), &mut store, &library);
        store.flush(true);
        assert_eq!((back.changed, back.left, back.missed.len()), (2, 1, 0));
        assert_eq!((read(&open).keywords, read(&other).keywords), (vec!["snow".to_owned(), "xmas".into()], vec!["snow".to_owned(), "xmas".into()]));
        assert_eq!(read(&touched).keywords, ["Christmas", "tree"]);
        assert_eq!(library.photos_finder()(&WordPhotos::Own("xmas".into())).len(), 2, "the library's list follows");
        let _ = std::fs::remove_dir_all(&top);
    }
}
