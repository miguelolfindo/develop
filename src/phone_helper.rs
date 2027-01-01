//! Helping the Develop server make working copies for the phone, in the background: when the
//! library is on a file server that runs Develop server, this computer takes jobs from its
//! queue while the user is not busy in Develop. Nothing to set up: it finds the server by
//! itself, and the server checks that this computer can read the library. It can be paused
//! (remembered: a `phone-helper-paused` file in the settings folder).
//!
//! It also fetches the edits made on the phone, into the settings folder's `phone-edits`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::settings::TakenIn;
use develop_engine::helper::{self, Controls, PhoneEdit};
use develop_engine::list_file::Change;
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

/// Which server is helped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum To {
    /// One on the network, such as a file server's.
    Others,
    /// The one on this computer (see background.rs).
    Here,
}

/// What is done for it.
#[derive(Clone, Copy)]
pub struct Duties {
    /// Make working copies. (The server on this computer makes its own.)
    pub copies: bool,
    /// Do the Quick ratings phones ask for.
    pub quick: bool,
    /// What the window needs: the phones' edits, and the library's list.
    pub rest: bool,
}

pub struct PhoneHelper {
    pub to: To,
    controls: Controls,
    pub status: Arc<Mutex<Status>>,
    /// The library folders, kept up to date: they are sent to the server each time it is joined.
    folders: Arc<Mutex<Vec<PathBuf>>>,
}

impl PhoneHelper {
    /// Start looking for a server for these library folders (in the background).
    pub fn start(folders: Vec<PathBuf>, to: To, duties: Duties) -> Self {
        USER_PAUSED.store(paused_file().is_some_and(|f| f.exists()), Ordering::Relaxed);
        let controls = Controls::default();
        let status = Arc::new(Mutex::new(Status::default()));
        let folders = Arc::new(Mutex::new(folders));
        let (c, st, f) = (controls.clone(), status.clone(), folders.clone());
        let _ = std::thread::Builder::new().name("phone helper".into()).spawn(move || run(f, c, st, to, duties));
        Self { to, controls, status, folders }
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

/// The servers this computer has joined, while joined: one on the network, and its own.
static JOINED: Mutex<[Option<helper::Joined>; 2]> = Mutex::new([None, None]);

/// The server the window uses: one on the network if there is one, else this computer's own.
fn joined() -> Option<helper::Joined> {
    let j = JOINED.lock().unwrap_or_else(|e| e.into_inner());
    j[0].clone().or_else(|| j[1].clone())
}

/// The key for this server now: joining again, which happens every so often, may change it.
pub fn joined_now(server: &str) -> Option<helper::Joined> {
    JOINED.lock().unwrap_or_else(|e| e.into_inner()).iter().flatten().find(|j| j.server == server).cloned()
}

/// Note that a server was joined, or (None) that it no longer is.
fn set_joined(to: To, now: Option<helper::Joined>) {
    let came = now.is_some();
    JOINED.lock().unwrap_or_else(|e| e.into_inner())[(to == To::Here) as usize] = now;
    if came {
        if let Some(j) = joined() {
            crate::uploads::set_joined(&j.server, &j.key, j.folders.into_iter().map(|f| f.1).collect());
        }
    }
}

/// The server's working copy of `photo`, when this computer has joined a server that has one
/// ready (see helper::working_copy). Waits at most `wait` for it.
pub fn working_copy(photo: &std::path::Path, wait: Duration) -> Option<Vec<u8>> {
    let joined = joined()?;
    helper::working_copy(&joined, photo, &computer_name(), wait)
}

/// The picture that fills a removed place, when this computer has joined a server that has it.
pub fn fill(photo: &Path, name: &str) -> Option<Vec<u8>> {
    helper::fill(&joined()?, photo, name)
}

/// The server's small thumbnails of `photos` (see helper::small_thumbnails). None when this
/// computer has not joined a server.
pub fn small_thumbnails(photos: &[PathBuf], wait: Duration) -> Option<Result<Vec<(develop_engine::thumbs::ThumbnailState, Vec<u8>)>, String>> {
    let joined = joined()?;
    Some(helper::small_thumbnails(&joined, photos, wait))
}

/// How long a server stays joined before it is told again what this computer has.
const JOIN_AGAIN: Duration = Duration::from_secs(15 * 60);

fn computer_name() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "Develop".into())
}

fn run(folders: Arc<Mutex<Vec<PathBuf>>>, controls: Controls, status: Arc<Mutex<Status>>, to: To, duties: Duties) {
    if duties.rest {
        // The window's: whatever helped while it was closed finishes first.
        crate::background::wait_for_turn(&|| !controls.stop.load(Ordering::Relaxed));
    }
    // The GPU or the processor: decided on the first photo, then kept (redone when the engine
    // or the graphics chip changes).
    let mut maker = workcopy::Maker::new(duties.copies);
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
        let own = crate::background::here();
        let answer = match (to, &own) {
            (To::Others, _) => helper::find_and_join_but(&list, &computer_name(), &crate::background::own_id),
            (To::Here, Some(own)) => helper::join(&own.address, &list, &computer_name()),
            (To::Here, None) => Err("no Develop server on this computer yet".into()),
        };
        let wait = match answer {
            Ok(joined) => {
                {
                    let mut st = status.lock().unwrap();
                    st.server = true;
                    st.problem = None;
                }
                crate::timing(&format!("phone helper: joined the server at {}", joined.server), std::time::Instant::now());
                set_joined(to, Some(joined.clone()));
                let edits_stop = Arc::new(AtomicBool::new(false));
                if duties.rest {
                    let (joined, controls, status, edits_stop) = (joined.clone(), controls.clone(), status.clone(), edits_stop.clone());
                    let _ = std::thread::Builder::new().name("phone edits".into()).spawn(move || fetch_phone_edits(&joined, &controls, &edits_stop, &status));
                }
                if duties.quick {
                    let (joined, controls, edits_stop) = (joined.clone(), controls.clone(), edits_stop.clone());
                    let _ = std::thread::Builder::new().name("quick rating".into()).spawn(move || take_quick_ratings(&joined, &controls, &edits_stop, duties.rest));
                }
                if duties.rest {
                    let (joined, controls, edits_stop) = (joined.clone(), controls.clone(), edits_stop.clone());
                    let pictures = (joined.clone(), controls.clone(), edits_stop.clone());
                    let _ = std::thread::Builder::new().name("library list".into()).spawn(move || follow_list(&joined, &controls, &edits_stop));
                    let (joined, controls, edits_stop) = (pictures.0, pictures.1, pictures.2);
                    let _ = std::thread::Builder::new().name("pictures for server".into()).spawn(move || send_pictures(&joined, &controls, &edits_stop));
                }
                if !duties.copies {
                    // Until it is time to join again, or the server went away or started anew.
                    let until = std::time::Instant::now() + JOIN_AGAIN;
                    while std::time::Instant::now() < until && !controls.stop.load(Ordering::Relaxed) && crate::background::here() == own {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    edits_stop.store(true, Ordering::Relaxed);
                    set_joined(to, None);
                    continue;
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
                }, JOIN_AGAIN)));
                edits_stop.store(true, Ordering::Relaxed);
                set_joined(to, None);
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
                if to == To::Here { Duration::from_secs(2) } else if started.elapsed() < Duration::from_secs(10 * 60) { Duration::from_secs(20) } else { Duration::from_secs(60) }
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

/// Whether a photo that can't be found is so because its folder can't be either.
fn out_of_reach(photo: &Path) -> bool {
    !photo.is_file() && !photo.parent().is_some_and(Path::is_dir)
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
                    // Out of reach just now (its drive is off): later. Else it is gone.
                    if out_of_reach(&photo) {
                        waiting.push(edit);
                    }
                    continue;
                }
                match crate::settings::apply_phone_edit(&photo, &edit.text, &edit.by, edit.saved) {
                    TakenIn::Now => {
                        applied += 1;
                        // What fills the places removed on the phone comes along, into the library.
                        for removal in &develop_engine::dvlp::parse_sidecar(&edit.text).saved.map(|s| s.removals).unwrap_or_default() {
                            let _ = crate::fills::find(&photo, removal.fill());
                        }
                    }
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

/// Keep the library here in step with the server's list, every 20 seconds: what changed there
/// comes in, and the server is told where something changed here and what was read here already.
fn follow_list(joined: &helper::Joined, controls: &Controls, own_stop: &AtomicBool) {
    let stopped = || controls.stop.load(Ordering::Relaxed) || own_stop.load(Ordering::Relaxed);
    // How far this computer is counts for this library through these folders.
    let mut folders: Vec<String> = joined.folders.iter().map(|(server, local)| format!("{server}={}", local.display())).collect();
    folders.sort();
    let server = format!("{}|{}", joined.library_id, folders.join("|"));
    // Folders to tell about: one round later, when the edit files are surely written.
    let mut news: Vec<PathBuf> = Vec::new();
    // Photos the server hasn't read yet: its path of each, and where it is here.
    let mut unread: HashMap<String, PathBuf> = HashMap::new();
    // When to find words for automatic keywords next.
    let mut words_again = Instant::now();
    let mut words_wait = WORDS_AGAIN;
    while !stopped() {
        if let Some(list) = crate::library::ServerList::current() {
            loop {
                let page = match helper::library_page(joined, &list.at(&server)) {
                    Ok(Some(page)) => page,
                    // An older server.
                    Ok(None) => return,
                    // (Not reached, or cut off: again next time.)
                    Err(_) => break,
                };
                for change in &page.changes {
                    let (Change::Photo(rel, _) | Change::Gone(rel)) = change;
                    unread.remove(rel);
                }
                unread.extend(list.take(&server, &page, &|rel| safe_photo(joined, rel)).into_iter().map(|(path, rel)| (rel, path)));
                if !page.more || stopped() {
                    break;
                }
            }
            let look: Vec<String> = news.iter().filter_map(|f| server_place(joined, f)).collect();
            let read: Vec<(String, develop_engine::library::Photo)> = unread.iter().filter_map(|(rel, path)| Some((rel.clone(), list.read_here(path)?))).collect();
            if !look.is_empty() {
                // (Most of the library, after a first pass here: it looks at everything once.)
                let told = if look.len() > MANY_FOLDERS { serde_json::json!({ "all": true }) } else { serde_json::json!({ "look": look }) };
                if helper::library_tell(joined, &told).is_ok() {
                    news.clear();
                }
            } else {
                news.clear();
            }
            for part in read.chunks(2000) {
                let rows: Vec<_> = part.iter().map(|(rel, p)| serde_json::json!({ "path": rel, "size": p.stamp.0, "changed": p.stamp.1, "taken": p.taken, "camera": p.camera, "lens": p.lens })).collect();
                if stopped() || helper::library_tell(joined, &serde_json::json!({ "read": rows })).is_err() {
                    break;
                }
                part.iter().for_each(|(rel, _)| drop(unread.remove(rel)));
            }
            news.extend(list.news());
            let refused = list.refused();
            if !refused.is_empty() {
                // (One in a folder the server doesn't have is nothing to it.)
                let there = refused.iter().filter_map(|(p, w)| Some((server_place(joined, Path::new(p))?, w.clone()))).collect();
                if helper::words_tell(joined, true, &develop_engine::phone_search::refused_text(&there)).is_ok() {
                    list.refused_sent(&refused);
                }
            }
            if words_again <= Instant::now() && !stopped() {
                // (Longer each time while photos wait to be looked at here and none were.)
                words_wait = if find_words(joined, &list, &stopped) { WORDS_AGAIN } else { (words_wait * 2).min(WORDS_AGAIN * 16) };
                words_again = Instant::now() + words_wait;
            }
        }
        for _ in 0..20 {
            if stopped() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// How long until the server is next asked which pictures it needs, and at most.
const PICTURES_AGAIN: Duration = Duration::from_secs(20);
const PICTURES_SELDOM: Duration = Duration::from_secs(320);

/// Make the pictures the server asks for: of photos it can't open and this computer can, such as
/// HEIC on a server without a system codec. One at a time, and none while someone is working.
fn send_pictures(joined: &helper::Joined, controls: &Controls, own_stop: &AtomicBool) {
    let stopped = || controls.stop.load(Ordering::Relaxed) || own_stop.load(Ordering::Relaxed);
    let mut wait = PICTURES_AGAIN / 2;
    // (Until one could be opened here, it may be this computer that can't.)
    let mut able = false;
    while !stopped() {
        let (mut after, mut some) = (String::new(), false);
        // (Off the list when the server is an older one, or not reached.)
        while let Ok(Some(asked)) = helper::pictures_asked(joined, &computer_name(), &after) {
            let side = asked["side"].as_u64().unwrap_or(1024).clamp(64, 4096) as u32;
            for p in asked["photos"].as_array().into_iter().flatten() {
                let (Some(path), Some(size), Some(changed)) = (p["path"].as_str(), p["size"].as_u64(), p["changed"].as_u64()) else { continue };
                after = path.to_owned();
                while controls.busy.load(Ordering::Relaxed) && !stopped() {
                    std::thread::sleep(Duration::from_millis(500));
                }
                if stopped() {
                    return;
                }
                let Some(here) = safe_photo(joined, path).filter(|h| std::fs::metadata(h).is_ok_and(|m| m.len() == size)) else { continue };
                let made = std::panic::catch_unwind(|| develop_engine::files::preview_jpeg(&here, side)).ok().flatten();
                able |= made.is_some();
                // Still there: it isn't the network drive that failed.
                if made.is_none() && !(able && std::fs::read(&here).is_ok()) {
                    continue;
                }
                some = true;
                if helper::picture_tell(joined, path, size, changed, &made.unwrap_or_default()).is_err() {
                    break;
                }
            }
            if asked["more"] != true {
                break;
            }
        }
        wait = if some { PICTURES_AGAIN } else { (wait * 2).min(PICTURES_SELDOM) };
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if stopped() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// How long until photos are next asked about for automatic keywords.
const WORDS_AGAIN: Duration = Duration::from_secs(20);

/// Find the words for the server's automatic keywords, where someone turned them on, in photos
/// this computer has looked at already for searching by description. False when it could do
/// nothing for those that wait.
fn find_words(joined: &helper::Joined, list: &crate::library::ServerList, stopped: &dyn Fn() -> bool) -> bool {
    if !crate::clip::available() {
        return false;
    }
    let texts = |v: &serde_json::Value| v.as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_owned)).collect::<Vec<_>>();
    let (mut after, mut left, mut some) = (String::new(), false, false);
    loop {
        let asked = match helper::words_asked(joined, &after) {
            Ok(Some(asked)) if asked["on"] == true => asked,
            // Off, an older server, or not reached.
            _ => return true,
        };
        let words = match &asked["own"] {
            serde_json::Value::Null => Ok(develop_engine::auto_words::built_in().to_vec()),
            own => crate::clip::with_numbers(&texts(own)),
        };
        let Ok(words) = words else { return false };
        // Someone's own words, for the server's own looking.
        let unknown = texts(&asked["unknown"]);
        if !unknown.is_empty() {
            let numbers: serde_json::Map<_, _> = words.iter().filter(|w| unknown.contains(&w.text)).map(|w| (w.text.clone(), serde_json::json!(w.numbers))).collect();
            if helper::words_tell(joined, false, &serde_json::json!({ "numbers": numbers }).to_string()).is_err() {
                return true;
            }
        }
        let photos: Vec<(String, u64, u64)> = asked["photos"].as_array().into_iter().flatten().filter_map(|p| Some((p["path"].as_str()?.to_owned(), p["size"].as_u64()?, p["changed"].as_u64()?))).collect();
        let Some(last) = photos.last().map(|p| p.0.clone()) else { break };
        let by_name: Vec<_> = photos.iter().map(|(p, size, changed)| (p.rsplit('/').next().unwrap_or("").to_owned(), *size, *changed)).collect();
        let mut found = Vec::new();
        for ((path, size, changed), numbers) in photos.iter().zip(list.numbers(&by_name)) {
            match numbers {
                Some(n) => {
                    let words: Vec<_> = develop_engine::auto_words::find(&n, &words).into_iter().map(|a| serde_json::json!([a.word, a.sure])).collect();
                    found.push(serde_json::json!({ "path": path, "size": size, "changed": changed, "words": words }));
                }
                None => left = true,
            }
        }
        some |= !found.is_empty();
        if !found.is_empty() && helper::words_tell(joined, false, &serde_json::json!({ "list": asked["list"], "found": found }).to_string()).is_err() {
            return true;
        }
        if asked["more"] != true || stopped() {
            break;
        }
        after = last;
    }
    some || !left
}

/// More changed folders than this, and the server looks through the whole library instead.
const MANY_FOLDERS: usize = 200;

/// Take the Quick ratings phones ask for through the server, one at a time, and hand each to
/// the window (quick::remote_frame), which does it with its own photos and settings. `window`: this is
/// the window's program; it is done all the same while the window isn't drawn.
fn take_quick_ratings(joined: &helper::Joined, controls: &Controls, own_stop: &AtomicBool, window: bool) {
    let stopped = || controls.stop.load(Ordering::Relaxed) || own_stop.load(Ordering::Relaxed);
    while !stopped() {
        if crate::quick::remote_busy() {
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
                if window && crate::quick::see_through() {
                    // (Reads the photos' files again when it is drawn next.)
                    crate::quick::wake();
                }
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

/// The same, for a path in the server's list: none for one that would lead out of the library.
fn safe_photo(joined: &helper::Joined, rel: &str) -> Option<PathBuf> {
    if rel.split(['/', '\\']).any(|p| p == ".." || p.is_empty() || p.contains(':')) { None } else { local_photo(joined, rel) }
}

/// Where a folder on this computer is on the server: the other way round.
fn server_place(joined: &helper::Joined, folder: &Path) -> Option<String> {
    joined
        .folders
        .iter()
        .filter_map(|(server, local)| {
            let rest = folder.strip_prefix(local).ok()?;
            let parts = std::iter::once(server.trim_matches('/').to_owned()).chain(rest.iter().map(|p| p.to_string_lossy().into_owned()));
            Some((local.as_os_str().len(), parts.filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")))
        })
        .max_by_key(|(n, _)| *n)
        .map(|(_, place)| place)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_is_out_of_reach_only_with_its_folder() {
        let here = std::env::current_exe().unwrap();
        assert!(!out_of_reach(&here));
        assert!(!out_of_reach(&here.with_file_name("no such photo.ARW")));
        assert!(out_of_reach(&here.parent().unwrap().join("no such folder").join("a.ARW")));
    }

    #[test]
    fn places_here_and_on_the_server() {
        let top = std::env::temp_dir();
        let j = helper::Joined { server: String::new(), key: String::new(), library_id: String::new(), folders: vec![("photos".into(), top.join("P")), ("photos/Old".into(), top.join("Q"))] };
        for (rel, here) in [("photos/2026/x", top.join("P").join("2026").join("x")), ("photos/Old/y", top.join("Q").join("y"))] {
            assert_eq!(safe_photo(&j, rel), Some(here.clone()));
            assert_eq!(server_place(&j, &here).as_deref(), Some(rel));
        }
        assert_eq!(server_place(&j, &top.join("P")).as_deref(), Some("photos"));
        assert_eq!((safe_photo(&j, "photos/../x"), safe_photo(&j, "photos//x"), safe_photo(&j, "elsewhere/x")), (None, None, None));
        assert_eq!(server_place(&j, &top.join("R")), None);
    }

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
