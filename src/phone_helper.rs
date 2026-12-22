//! Helping the Develop server make working copies for the phone, in the background: when the
//! library is on a file server that runs Develop server, this computer takes jobs from its
//! queue while the user is not busy in Develop. Nothing to set up: it finds the server by
//! itself, and the server checks that this computer can read the library. It can be paused
//! (remembered: a `phone-helper-paused` file in the settings folder).
//!
//! It also fetches the edits made on the phone, into the settings folder's `phone-edits`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::settings::TakenIn;
use develop_engine::helper::{self, Controls, PhoneEdit};
use develop_engine::workcopy;

static USER_PAUSED: AtomicBool = AtomicBool::new(false);

fn paused_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("phone-helper-paused"))
}

/// The first-photo choice between the GPU and the processor, kept between starts.
fn choice_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("phone-helper-gpu.txt"))
}

pub fn user_paused() -> bool {
    USER_PAUSED.load(Ordering::Relaxed)
}

pub fn set_user_paused(paused: bool) {
    USER_PAUSED.store(paused, Ordering::Relaxed);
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

#[derive(Default)]
pub struct Status {
    /// Set once a server was found.
    pub server: bool,
    pub made: u32,
    /// Phone edits fetched this session.
    pub phone_edits: u32,
    pub problem: Option<String>,
}

pub struct PhoneHelper {
    controls: Controls,
    pub status: Arc<Mutex<Status>>,
    /// The library folders, kept up to date: they are sent to the server each time it is joined.
    folders: Arc<Mutex<Vec<PathBuf>>>,
}

impl PhoneHelper {
    /// Start looking for a server for these library folders (in the background).
    pub fn start(folders: Vec<PathBuf>) -> Self {
        USER_PAUSED.store(paused_file().is_some_and(|f| f.exists()), Ordering::Relaxed);
        let controls = Controls::default();
        let status = Arc::new(Mutex::new(Status::default()));
        let folders = Arc::new(Mutex::new(folders));
        let (c, st, f) = (controls.clone(), status.clone(), folders.clone());
        let _ = std::thread::Builder::new().name("phone helper".into()).spawn(move || run(f, c, st));
        Self { controls, status, folders }
    }

    /// The library's folders now (called every frame; cheap when nothing changed).
    pub fn set_folders(&self, now: &[PathBuf]) {
        // Never waits: if the helper has the list just now, the next frame updates it.
        let Ok(mut f) = self.folders.try_lock() else { return };
        if f.as_slice() != now {
            *f = now.to_vec();
        }
    }

    /// Called every frame: the helper takes no new job while the user is busy or paused it.
    pub fn set_busy(&self, busy: bool) {
        self.controls.busy.store(busy || user_paused(), Ordering::Relaxed);
    }
}

impl Drop for PhoneHelper {
    fn drop(&mut self) {
        self.controls.stop.store(true, Ordering::Relaxed);
    }
}

/// The server this computer has joined, while joined.
static JOINED: std::sync::Mutex<Option<helper::Joined>> = std::sync::Mutex::new(None);

/// The server's working copy of `photo`, when this computer has joined a server that has one
/// ready (see helper::working_copy). Waits at most `wait` for it.
pub fn working_copy(photo: &std::path::Path, wait: Duration) -> Option<Vec<u8>> {
    let joined = JOINED.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    helper::working_copy(&joined, photo, &computer_name(), wait)
}

/// The server's small thumbnails of `photos` (see helper::small_thumbnails). None when this
/// computer has not joined a server.
pub fn small_thumbnails(photos: &[PathBuf], wait: Duration) -> Option<Result<Vec<(develop_engine::thumbs::ThumbnailState, Vec<u8>)>, String>> {
    let joined = JOINED.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    Some(helper::small_thumbnails(&joined, photos, wait))
}

fn computer_name() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "Develop".into())
}

fn run(folders: Arc<Mutex<Vec<PathBuf>>>, controls: Controls, status: Arc<Mutex<Status>>) {
    // The GPU or the processor: decided on the first photo, then kept (redone when the engine
    // or the graphics chip changes).
    let mut maker = workcopy::Maker::new(true);
    let tag = format!("{}|{}", workcopy::version(), maker.gpu_name().unwrap_or("none"));
    let saved = choice_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.strip_prefix(&format!("{tag}|")).map(|v| v.trim() == "gpu"));
    if let Some(use_gpu) = saved {
        maker = maker.with_choice(use_gpu);
    }
    let maker = Arc::new(maker);
    let saved_choice = AtomicBool::new(saved.is_some());
    let speed = helper::rate();
    let started = std::time::Instant::now();

    // Whichever starts first, Develop or the server: keep looking for the server (often at first,
    // then once a minute), join it when it appears, and join again whenever it restarts or goes
    // away and comes back, and every quarter of an hour (which also tells it about any change in
    // the library's folders).
    while !controls.stop.load(Ordering::Relaxed) {
        // Copied out first: a lock taken in the `match` line would be held until the match ends,
        // which is the whole time the server is joined, and the window waits on it every frame.
        let list = folders.lock().unwrap().clone();
        let wait = match helper::find_and_join(&list, &computer_name()) {
            Ok(joined) => {
                {
                    let mut st = status.lock().unwrap();
                    st.server = true;
                    st.problem = None;
                }
                crate::timing(&format!("phone helper: joined the server at {}", joined.server), std::time::Instant::now());
                crate::uploads::set_joined(&joined.server, &joined.key, joined.folders.iter().map(|f| f.1.clone()).collect());
                *JOINED.lock().unwrap_or_else(|e| e.into_inner()) = Some(joined.clone());
                let edits_stop = Arc::new(AtomicBool::new(false));
                {
                    let (joined, controls, status, edits_stop) = (joined.clone(), controls.clone(), status.clone(), edits_stop.clone());
                    let _ = std::thread::Builder::new().name("phone edits".into()).spawn(move || fetch_phone_edits(&joined, &controls, &edits_stop, &status));
                }
                {
                    let (joined, controls, edits_stop) = (joined.clone(), controls.clone(), edits_stop.clone());
                    let _ = std::thread::Builder::new().name("quick rating".into()).spawn(move || take_quick_ratings(&joined, &controls, &edits_stop));
                }
                let settings = helper::Settings {
                    folders: joined.folders,
                    server: joined.server,
                    key: joined.key,
                    name: computer_name(),
                    speed,
                    temp: std::env::temp_dir().join("develop-helper"),
                    maker: maker.clone(),
                };
                // Whatever goes wrong in there, helping goes on: join again in a moment.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| helper::run(&settings, &controls, &|msg| {
                    let mut st = status.lock().unwrap();
                    if msg.starts_with("made ") {
                        st.made += 1;
                        st.problem = None;
                    } else {
                        st.problem = Some(msg.trim_start_matches("helper: ").to_string());
                    }
                    drop(st);
                    if !saved_choice.load(Ordering::Relaxed) {
                        if let (Some(use_gpu), Some(file)) = (settings.maker.choice(), choice_file()) {
                            let _ = std::fs::write(file, format!("{tag}|{}\n", if use_gpu { "gpu" } else { "processor" }));
                            crate::timing(&format!("phone helper: {}", settings.maker.note.lock().unwrap()), std::time::Instant::now());
                            saved_choice.store(true, Ordering::Relaxed);
                        }
                    }
                }, Duration::from_secs(15 * 60))));
                edits_stop.store(true, Ordering::Relaxed);
                *JOINED.lock().unwrap_or_else(|e| e.into_inner()) = None;
                Duration::from_secs(2)
            }
            Err(e) => {
                // A server that answered but couldn't match this computer's folders is worth showing.
                if !e.contains("no Develop server") {
                    let mut st = status.lock().unwrap();
                    if st.server {
                        st.problem = Some(e);
                    }
                }
                if started.elapsed() < Duration::from_secs(10 * 60) { Duration::from_secs(20) } else { Duration::from_secs(60) }
            }
        };
        let until = std::time::Instant::now() + wait;
        while std::time::Instant::now() < until {
            if controls.stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

/// The edits still waiting with the ones that just came: for each photo, each phone's newest.
fn newest_of_each(waiting: Vec<PhoneEdit>, came: Vec<PhoneEdit>) -> Vec<PhoneEdit> {
    let mut out: Vec<PhoneEdit> = Vec::new();
    for edit in waiting.into_iter().chain(came) {
        match out.iter_mut().find(|e| e.photo == edit.photo && e.by == edit.by) {
            Some(e) if edit.saved >= e.saved => *e = edit,
            Some(_) => {}
            None => out.push(edit),
        }
    }
    out.sort_by_key(|e| e.saved);
    out
}

fn waiting_text(edits: &[PhoneEdit]) -> String {
    let list: Vec<_> = edits.iter().map(|e| serde_json::json!({ "photo": e.photo, "text": e.text, "by": e.by, "saved": e.saved })).collect();
    serde_json::Value::from(list).to_string()
}

fn read_waiting(text: &str) -> Vec<PhoneEdit> {
    let list: Vec<serde_json::Value> = serde_json::from_str(text).unwrap_or_default();
    let words = |v: &serde_json::Value| v.as_str().map(str::to_owned);
    list.iter().filter_map(|e| Some(PhoneEdit { photo: words(&e["photo"])?, text: words(&e["text"])?, by: words(&e["by"])?, saved: e["saved"].as_u64()? })).collect()
}

/// Fetch the edits made on the phone, every minute, into the settings folder's `phone-edits`
/// (one folder per server, under each photo's path in the library). Using them in the library
/// waits for the phone's edit format to be settled.
fn fetch_phone_edits(joined: &helper::Joined, controls: &Controls, own_stop: &AtomicBool, status: &Arc<Mutex<Status>>) {
    let Some(dir) = crate::settings::settings_dir().map(|d| d.join("phone-edits").join(&joined.library_id)) else { return };
    let since_file = dir.join("since.txt");
    // Phone edits that couldn't be taken in yet (the photo's own edit file can't be read, say):
    // tried again each time round, and kept over a restart.
    let waiting_file = dir.join("waiting.json");
    let mut waiting = std::fs::read_to_string(&waiting_file).map(|t| read_waiting(&t)).unwrap_or_default();
    let mut since: u64 = std::fs::read_to_string(&since_file).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    let stopped = || controls.stop.load(Ordering::Relaxed) || own_stop.load(Ordering::Relaxed);
    while !stopped() {
        if let Ok((now, edits)) = helper::phone_edits_since(joined, since) {
            let mut applied = 0;
            let before = std::mem::take(&mut waiting);
            let had = before.len();
            for edit in newest_of_each(before, edits) {
                if edit.photo.split(['/', '\\']).any(|p| p == ".." || p.is_empty() || p.contains(':')) {
                    continue;
                }
                // The photo here: the server's path through the folders matched when joining.
                let Some(photo) = local_photo(joined, &edit.photo) else { continue };
                if !photo.is_file() {
                    continue;
                }
                match crate::settings::apply_phone_edit(&photo, &edit.text, &edit.by, edit.saved) {
                    TakenIn::Now => applied += 1,
                    TakenIn::Already => {}
                    TakenIn::NotYet => waiting.push(edit),
                }
            }
            status.lock().unwrap().phone_edits += applied;
            since = now;
            let _ = std::fs::create_dir_all(&dir);
            // Before `since` moves on, or a crash between the two would lose them.
            if !waiting.is_empty() {
                let _ = std::fs::write(&waiting_file, waiting_text(&waiting));
            } else if had > 0 {
                let _ = std::fs::remove_file(&waiting_file);
            }
            let _ = std::fs::write(&since_file, since.to_string());
        }
        // Every 20 seconds: a phone edit shows here soon after it is saved.
        for _ in 0..20 {
            if stopped() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// Take the Quick ratings phones ask for through the server, one at a time, and hand each to
/// the window (quick::remote_step), which does it with its own photos and settings.
fn take_quick_ratings(joined: &helper::Joined, controls: &Controls, own_stop: &AtomicBool) {
    let stopped = || controls.stop.load(Ordering::Relaxed) || own_stop.load(Ordering::Relaxed);
    while !stopped() {
        if crate::quick::REMOTE.lock().unwrap().is_some() {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }
        match helper::cull_next(joined, &computer_name(), &crate::quick::CHECKS.iter().map(|c| c.0).filter(|c| crate::quick::available(c)).collect::<Vec<_>>().join(","), Duration::from_secs(25)) {
            Ok(Some(v)) => {
                let photos: Vec<PathBuf> = v["paths"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|p| p.as_str())
                    .filter(|rel| !rel.split(['/', '\\']).any(|p| p == ".." || p.contains(':')))
                    .filter_map(|rel| local_photo(joined, rel))
                    .filter(|p| p.is_file())
                    .collect();
                *crate::quick::REMOTE.lock().unwrap() = Some(crate::quick::Remote::new(joined.clone(), &v, photos));
                crate::quick::wake();
            }
            Ok(None) => {}
            // An older server: ask again now and then, in case it is updated.
            Err(_) => {
                for _ in 0..60 {
                    if stopped() {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
}

/// Where a photo on the server (its path there) is on this computer: through the longest
/// matching folder of those matched when joining.
fn local_photo(joined: &helper::Joined, rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    joined
        .folders
        .iter()
        .filter_map(|(server, local)| {
            let server = server.trim_matches('/');
            let rest = if server.is_empty() { Some(rel.as_str()) } else { rel.strip_prefix(server).and_then(|r| r.strip_prefix('/')) }?;
            Some((server.len(), rest.split('/').fold(local.clone(), |p, part| p.join(part))))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_phone_edits_are_kept_and_replaced_by_newer_ones() {
        let edit = |photo: &str, by: &str, saved: u64| PhoneEdit { photo: photo.into(), text: format!("Develop settings\t1\nrating\t{saved}\n"), by: by.into(), saved };
        let kept = read_waiting(&waiting_text(&[edit("a/1.ARW", "Pixel", 5), edit("a/2.ARW", "Pixel", 3)]));
        assert_eq!(kept[0].text, "Develop settings\t1\nrating\t5\n");
        let all = newest_of_each(kept, vec![edit("a/1.ARW", "Pixel", 9), edit("a/1.ARW", "iPhone", 7)]);
        assert_eq!(all.iter().map(|e| (e.photo.as_str(), e.by.as_str(), e.saved)).collect::<Vec<_>>(), [("a/2.ARW", "Pixel", 3), ("a/1.ARW", "iPhone", 7), ("a/1.ARW", "Pixel", 9)]);
        assert!(read_waiting("damaged").is_empty());
    }
}
