//! Sending photos to Develop server: one photo, the selected photos or a whole folder, into the
//! upload folder chosen on the server's page, filed by the rules the user set (shared with
//! Develop on the phone). Everything talks to the server on one background thread; the window
//! only reads the state here.
//!
//! The link to the server is either the one this computer already has as a helper (its library
//! is on the file server), or a pairing made with a code from the server's page, like a phone,
//! with an optional second address for away from home (for example the server's name on Tailscale; a VPN into the home network needs none).
//!
//! Which photos were sent is kept in the settings folder (`sent-to-server.txt`), so each card
//! can show where the photo is: only on this computer, on the server, or both.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Where a photo is, for the badge on its card.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    ThisPc,
    Server,
    Both,
}

/// What a send is doing, for the window.
#[derive(Clone, Default)]
pub struct Progress {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    pub saved: usize,
    pub already: usize,
    pub skipped: usize,
    pub failed: usize,
    pub problem: Option<String>,
}

/// The server's upload settings, as it answered.
#[derive(Clone, Default)]
pub struct Rules {
    pub folder: Option<String>,
    pub writable: bool,
    pub pattern: Option<String>,
    /// None: photos with no date are skipped; Some: they go into this folder.
    pub no_date_folder: Option<String>,
    /// Filed straight into the library, not into a folder for uploads.
    pub library: bool,
    /// These are this computer's own rules; None when the server is too old to have such.
    pub own: Option<bool>,
}

#[derive(Default)]
struct State {
    /// As a helper: the server, its key, and the library folders here that are on it.
    joined: Option<(String, String, Vec<PathBuf>)>,
    /// Paired with a code: the server, the key, and an address for away from home.
    paired: Option<(String, String, String)>,
    sent: HashSet<PathBuf>,
    rules: Option<Rules>,
    /// The last answer to "where would this go", and what it was for.
    preview: Option<(String, String)>,
    /// The last problem talking to the server about settings (not sending).
    note: Option<String>,
    progress: Progress,
}

enum Job {
    Send(Vec<PathBuf>, String),
    Rules,
    SaveRules(Option<String>, Option<String>, Option<bool>),
    Preview(String, PathBuf),
    Pair(String, String, String),
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let mut s = State::default();
        if let Some(f) = sent_file() {
            s.sent = std::fs::read_to_string(f).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
        }
        if let Some(text) = link_file().and_then(|f| std::fs::read_to_string(f).ok()) {
            let mut lines = text.lines().map(str::trim);
            if let (Some(server), Some(key)) = (lines.next().filter(|l| !l.is_empty()), lines.next().filter(|l| !l.is_empty())) {
                s.paired = Some((server.to_owned(), key.to_owned(), lines.next().unwrap_or("").to_owned()));
            }
        }
        Mutex::new(s)
    })
}

fn sent_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("sent-to-server.txt"))
}

fn link_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("server-link.txt"))
}

fn worker() -> Sender<Job> {
    static TX: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let _ = std::thread::Builder::new().name("uploads".into()).spawn(move || {
            while let Ok(job) = rx.recv() {
                run(job);
            }
        });
        Mutex::new(tx)
    })
    .lock()
    .unwrap()
    .clone()
}

/// Called by the helper when it joins a server: photos in these folders are already on it.
pub fn set_joined(server: &str, key: &str, folders: Vec<PathBuf>) {
    state().lock().unwrap().joined = Some((server.to_owned(), key.to_owned(), folders));
}

/// Whether there is a server to send to.
pub fn available() -> bool {
    let s = state().lock().unwrap();
    s.joined.is_some() || s.paired.is_some()
}

/// The badge for a photo, or None when no server is known (no badges then).
pub fn place(path: &Path) -> Option<Place> {
    let s = state().try_lock().ok()?;
    if s.joined.is_none() && s.paired.is_none() {
        return None;
    }
    if s.joined.as_ref().is_some_and(|(_, _, folders)| folders.iter().any(|f| path.starts_with(f))) {
        return Some(Place::Server);
    }
    Some(if s.sent.contains(path) { Place::Both } else { Place::ThisPc })
}

/// Whether this photo is on the server already because its folder is.
pub fn on_server(path: &Path) -> bool {
    state().lock().unwrap().joined.as_ref().is_some_and(|(_, _, folders)| folders.iter().any(|f| path.starts_with(f)))
}

pub fn progress() -> Progress {
    state().lock().unwrap().progress.clone()
}

pub fn rules() -> Option<Rules> {
    state().lock().unwrap().rules.clone()
}

pub fn note() -> Option<String> {
    state().lock().unwrap().note.clone()
}

/// The server's answer for this batch name and photo, if it has come.
pub fn preview(name: &str, photo: &Path) -> Option<String> {
    let asked = format!("{name}\n{}", photo.display());
    state().lock().unwrap().preview.as_ref().filter(|(a, _)| *a == asked).map(|(_, p)| p.clone())
}

fn taken(path: &Path) -> Option<String> {
    develop_engine::files::date_from_head(path).or_else(|| develop_engine::files::tiff_info(path).and_then(|i| i.date)).and_then(|d| iso(&d))
}

/// The pairing made with a code: (server, away-from-home address).
pub fn paired() -> Option<(String, String)> {
    state().lock().unwrap().paired.as_ref().map(|(s, _, a)| (s.clone(), a.clone()))
}

/// The server this computer helps, if any.
pub fn joined_server() -> Option<String> {
    state().lock().unwrap().joined.as_ref().map(|j| j.0.clone())
}

pub fn send(paths: Vec<PathBuf>, name: String) {
    let _ = worker().send(Job::Send(paths, name));
}

/// Ask the server for its settings; `rules` has none until it answers, so that old ones are never
/// shown, or saved, as if they were the server's.
pub fn refresh_rules() {
    {
        let mut s = state().lock().unwrap();
        (s.rules, s.note) = (None, None);
    }
    let _ = worker().send(Job::Rules);
}

/// `own`: only for this computer, or for everyone (None: an older server, where all share them).
pub fn save_rules(pattern: Option<String>, no_date_folder: Option<String>, own: Option<bool>) {
    let _ = worker().send(Job::SaveRules(pattern, no_date_folder, own));
}

/// Ask the server where this photo would go with this batch name (answer in `preview`).
pub fn ask_preview(name: &str, photo: &Path) {
    let _ = worker().send(Job::Preview(name.to_owned(), photo.to_path_buf()));
}

pub fn pair(server: &str, code: &str, away: &str) {
    let _ = worker().send(Job::Pair(server.trim().trim_end_matches('/').to_owned(), code.trim().to_owned(), away.trim().trim_end_matches('/').to_owned()));
}

/// Forget the pairing made with a code.
pub fn unpair() {
    state().lock().unwrap().paired = None;
    if let Some(f) = link_file() {
        let _ = std::fs::remove_file(f);
    }
}

/// An address as typed: "name:8740" or "http://name:8740".
pub fn address(typed: &str) -> String {
    let t = typed.trim().trim_end_matches('/');
    if t.is_empty() || t.contains("://") { t.to_owned() } else { format!("http://{t}") }
}

fn agent(timeout: u64) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(timeout))).timeout_connect(Some(Duration::from_secs(5))).http_status_as_error(false).build().into()
}

/// The ways to reach the server, best first: (address, key header, key).
fn links() -> Vec<(String, &'static str, String)> {
    let s = state().lock().unwrap();
    let mut out = Vec::new();
    if let Some((server, key, _)) = &s.joined {
        out.push((server.clone(), "X-Develop-Key", key.clone()));
    }
    if let Some((server, key, away)) = &s.paired {
        out.push((server.clone(), "X-Develop-Device", key.clone()));
        if !away.is_empty() {
            out.push((away.clone(), "X-Develop-Device", key.clone()));
        }
    }
    out
}

/// The first link that answers, with the server's upload settings.
fn reach() -> Result<((String, &'static str, String), Rules), String> {
    let mut last = "no server: connect to one in the Library panel".to_owned();
    for link in links() {
        match agent(8).get(format!("{}/v1/uploads", link.0)).header(link.1, &link.2).call() {
            Ok(mut r) if r.status().as_u16() == 200 => {
                let v: serde_json::Value = serde_json::from_slice(&r.body_mut().read_to_vec().unwrap_or_default()).unwrap_or_default();
                let rules = Rules {
                    folder: v["folder"].as_str().map(str::to_owned),
                    writable: v["writable"].as_bool().unwrap_or(false),
                    pattern: v["pattern"].as_str().map(str::to_owned),
                    no_date_folder: (v["no_date"]["action"] == "folder").then(|| v["no_date"]["folder"].as_str().unwrap_or("").to_owned()),
                    library: v["library"].as_bool().unwrap_or(false),
                    own: v["own"].as_bool(),
                };
                state().lock().unwrap().rules = Some(rules.clone());
                return Ok((link, rules));
            }
            Ok(r) if r.status().as_u16() == 401 => last = "the server no longer knows this computer: connect again".into(),
            Ok(r) => last = format!("the server answered {}", r.status()),
            Err(_) => last = format!("can't reach the server at {}", link.0),
        }
    }
    Err(last)
}

fn answer(mut r: ureq::http::Response<ureq::Body>) -> (u16, serde_json::Value) {
    let code = r.status().as_u16();
    (code, serde_json::from_slice(&r.body_mut().read_to_vec().unwrap_or_default()).unwrap_or_default())
}

fn set_note(note: Option<String>) {
    state().lock().unwrap().note = note;
}

/// "2026:07:01 14:03:00" (EXIF) as "2026-07-01T14:03:00".
fn iso(date: &str) -> Option<String> {
    let d = date.get(0..19)?;
    Some(format!("{}-{}-{}T{}", &d[0..4], &d[5..7], &d[8..10], &d[11..19]))
}

fn run(job: Job) {
    match job {
        Job::Rules => set_note(reach().err()),
        Job::SaveRules(pattern, no_date_folder, own) => {
            let result = reach().and_then(|(link, _)| {
                let no_date = match &no_date_folder {
                    Some(f) => serde_json::json!({ "action": "folder", "folder": f }),
                    None => serde_json::json!({ "action": "skip" }),
                };
                let mut body = serde_json::json!({ "pattern": pattern, "no_date": no_date });
                if let Some(own) = own {
                    body["own"] = own.into();
                }
                let r = agent(15).put(format!("{}/v1/uploads/rules", link.0)).header(link.1, &link.2).send(serde_json::to_vec(&body).unwrap_or_default()).map_err(|e| e.to_string())?;
                match answer(r) {
                    (200, _) => Ok(()),
                    (_, v) => Err(v["error"].as_str().unwrap_or("the server refused the filing").to_owned()),
                }
            });
            set_note(result.err());
            let _ = reach();
        }
        Job::Preview(name, photo) => {
            let asked = format!("{name}\n{}", photo.display());
            let file = photo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let shown = match reach() {
                Ok((link, _)) => {
                    let body = serde_json::json!({ "name": name, "file": file, "taken": taken(&photo) });
                    match agent(8).post(format!("{}/v1/uploads/preview", link.0)).header(link.1, &link.2).send(serde_json::to_vec(&body).unwrap_or_default()).map(answer) {
                        Ok((200, v)) => v["path"].as_str().map_or_else(|| "skipped: no capture date".to_owned(), str::to_owned),
                        Ok((_, v)) => v["error"].as_str().unwrap_or("").to_owned(),
                        Err(e) => e.to_string(),
                    }
                }
                Err(e) => e,
            };
            state().lock().unwrap().preview = Some((asked, shown));
        }
        Job::Pair(server, code, away) => {
            let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "Develop".into());
            let body = serde_json::json!({ "code": code, "name": name });
            let result = agent(10).post(format!("{server}/v1/pair")).send(serde_json::to_vec(&body).unwrap_or_default()).map_err(|_| format!("can't reach the server at {server}")).map(answer);
            match result {
                Ok((200, v)) => {
                    let key = v["device_key"].as_str().unwrap_or("").to_owned();
                    if let Some(f) = link_file() {
                        if let Some(dir) = f.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let _ = std::fs::write(f, format!("{server}\n{key}\n{away}\n"));
                    }
                    state().lock().unwrap().paired = Some((server, key, away));
                    set_note(reach().err());
                }
                Ok((_, v)) => set_note(Some(v["error"].as_str().unwrap_or("the server refused the code").to_owned())),
                Err(e) => set_note(Some(e)),
            }
        }
        Job::Send(paths, name) => send_all(paths, &name),
    }
}

fn send_all(paths: Vec<PathBuf>, name: &str) {
    {
        let mut s = state().lock().unwrap();
        let p = &mut s.progress;
        if p.running {
            // Added to the send under way.
            p.total += paths.len();
        } else {
            *p = Progress { running: true, total: paths.len(), ..Default::default() };
        }
    }
    let bump = |f: &dyn Fn(&mut Progress)| f(&mut state().lock().unwrap().progress);
    let finish = |problem: Option<String>| {
        let mut s = state().lock().unwrap();
        s.progress.problem = problem;
        s.progress.running = false;
    };
    let (link, rules) = match reach() {
        Ok(x) => x,
        Err(e) => return finish(Some(e)),
    };
    if rules.folder.is_none() {
        return finish(Some("choose an upload folder on the server's page first".into()));
    }
    if !rules.writable {
        return finish(Some("the server can't write to its upload folder (see its page)".into()));
    }
    let agent = agent(1800);
    let mut stop = None;
    for path in paths {
        if stop.is_some() {
            bump(&|p| p.failed += 1);
            continue;
        }
        // Photos in a library folder on the server are there already.
        if on_server(&path) {
            bump(&|p| {
                p.already += 1;
                p.done += 1;
            });
            continue;
        }
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(bytes) = std::fs::read(&path) else {
            bump(&|p| {
                p.failed += 1;
                p.done += 1;
            });
            continue;
        };
        let taken = taken(&path);
        let mut url = format!("{}/v1/uploads/file?file={}", link.0, develop_engine::helper::percent_encode(&file));
        if !name.trim().is_empty() {
            url.push_str(&format!("&name={}", develop_engine::helper::percent_encode(name.trim())));
        }
        if let Some(t) = &taken {
            url.push_str(&format!("&taken={}", develop_engine::helper::percent_encode(t)));
        }
        let result = agent.put(url).header(link.1, &link.2).header("X-Develop-Size", bytes.len().to_string()).send(&bytes[..]).map(answer);
        match result {
            Ok((200, v)) => {
                let mut s = state().lock().unwrap();
                if s.sent.insert(path.clone()) {
                    if let Some(f) = sent_file() {
                        use std::io::Write;
                        if let Ok(mut out) = std::fs::OpenOptions::new().create(true).append(true).open(f) {
                            let _ = writeln!(out, "{}", path.display());
                        }
                    }
                }
                if v["already"].is_string() {
                    s.progress.already += 1;
                } else {
                    s.progress.saved += 1;
                }
                s.progress.done += 1;
            }
            Ok((422, _)) => bump(&|p| {
                p.skipped += 1;
                p.done += 1;
            }),
            Ok((409 | 507 | 401, v)) => {
                stop = Some(v["error"].as_str().unwrap_or("the server stopped taking photos").to_owned());
                bump(&|p| {
                    p.failed += 1;
                    p.done += 1;
                });
            }
            Ok((_, v)) => {
                let e = v["error"].as_str().unwrap_or("refused").to_owned();
                bump(&|p| {
                    p.failed += 1;
                    p.done += 1;
                    p.problem = Some(format!("{file}: {e}"));
                });
            }
            Err(e) => {
                let e = e.to_string();
                bump(&|p| {
                    p.failed += 1;
                    p.done += 1;
                    p.problem = Some(format!("{file}: {e}"));
                });
            }
        }
    }
    let mut s = state().lock().unwrap();
    if stop.is_some() {
        s.progress.problem = stop;
    }
    s.progress.running = false;
}

#[cfg(test)]
mod tests {
    /// Against a running test server: DEVELOP_UPLOAD_TEST="<address> <pairing code> <photo> <photo>..."
    /// with APPDATA pointing at a scratch folder. Ignored otherwise.
    #[test]
    #[ignore]
    fn sends_to_a_test_server() {
        let Ok(args) = std::env::var("DEVELOP_UPLOAD_TEST") else { return };
        let mut parts = args.split('|');
        let (server, code) = (parts.next().unwrap().to_owned(), parts.next().unwrap().to_owned());
        let photos: Vec<std::path::PathBuf> = parts.map(Into::into).collect();
        super::pair(&server, &code, "");
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            for _ in 0..600 {
                if done() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            panic!("timed out waiting for {what}");
        };
        wait("pairing", &|| super::paired().is_some() || super::note().is_some());
        assert!(super::paired().is_some(), "{:?}", super::note());
        wait("rules", &|| super::rules().is_some());
        super::ask_preview("Batch A", &photos[0]);
        wait("preview", &|| super::preview("Batch A", &photos[0]).is_some());
        println!("preview: {}", super::preview("Batch A", &photos[0]).unwrap());
        assert_eq!(super::place(&photos[0]).map(|p| p == super::Place::ThisPc), Some(true));
        super::send(photos.clone(), "Batch A".into());
        std::thread::sleep(std::time::Duration::from_millis(300));
        wait("sending", &|| !super::progress().running);
        let p = super::progress();
        println!("sent {} already {} skipped {} failed {} problem {:?}", p.saved, p.already, p.skipped, p.failed, p.problem);
        assert_eq!(p.failed, 0);
        assert!(super::place(&photos[0]) == Some(super::Place::Both));
        // Again: the server answers "already", and nothing is copied twice.
        super::send(photos.clone(), "Batch A".into());
        std::thread::sleep(std::time::Duration::from_millis(300));
        wait("sending again", &|| !super::progress().running);
        let p = super::progress();
        println!("again: sent {} already {} failed {}", p.saved, p.already, p.failed);
        assert_eq!((p.saved, p.already), (0, photos.len()));
    }

    #[test]
    fn exif_dates_become_iso() {
        assert_eq!(super::iso("2026:07:01 14:03:00").as_deref(), Some("2026-07-01T14:03:00"));
        assert_eq!(super::address("server:8740"), "http://server:8740");
        assert_eq!(super::address("https://x/"), "https://x");
    }
}
