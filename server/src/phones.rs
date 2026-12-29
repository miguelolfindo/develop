//! Phones: pairing Develop mobile with the server, and the edits made on the phone.
//!
//! Pairing: the setup page shows a 6-digit code for 10 minutes; Develop mobile sends it with
//! the phone's name and gets its own key back, which it sends with every request. The setup
//! page lists paired phones and can remove one.
//!
//! Edits made on the phone are kept in the data folder's `phone-edits`, under the photo's path
//! with `.dvlp` added. Develop on the computers that share the library fetches them from here.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rand::Rng;

const CODE_LIFETIME: Duration = Duration::from_secs(600);
/// A phone's edit of one photo is small; anything bigger is refused.
const MAX_EDIT_BYTES: usize = 1 << 20;

#[derive(Clone)]
pub struct Phone {
    pub name: String,
    pub key: String,
    pub paired: u64,
    pub last_seen: u64,
}

pub struct Phones {
    file: PathBuf,
    list: Mutex<Vec<Phone>>,
    code: Mutex<Option<(String, Instant)>>,
    /// Too many wrong codes: pairing waits until this time.
    locked_until: Mutex<Option<Instant>>,
    wrong: Mutex<u32>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn hex(n: usize) -> String {
    (0..n).map(|_| format!("{:02x}", rand::thread_rng().gen::<u8>())).collect()
}

impl Phones {
    pub fn load(data: &Path) -> Self {
        let file = data.join("phones.json");
        let list = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| {
                Some(Phone {
                    name: p["name"].as_str()?.to_string(),
                    key: p["key"].as_str()?.to_string(),
                    paired: p["paired"].as_u64().unwrap_or(0),
                    last_seen: p["last_seen"].as_u64().unwrap_or(0),
                })
            })
            .collect();
        Self { file, list: Mutex::new(list), code: Mutex::new(None), locked_until: Mutex::new(None), wrong: Mutex::new(0) }
    }

    fn save(&self, list: &[Phone]) {
        let v: Vec<_> = list.iter().map(|p| serde_json::json!({ "name": p.name, "key": p.key, "paired": p.paired, "last_seen": p.last_seen })).collect();
        let temp = self.file.with_extension("part");
        if std::fs::write(&temp, serde_json::to_vec_pretty(&v).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&temp, &self.file);
        }
    }

    /// A new pairing code (replacing any earlier one), shown on the setup page.
    pub fn new_code(&self) -> String {
        let code = format!("{:06}", rand::thread_rng().gen_range(0..1_000_000));
        *self.code.lock().unwrap() = Some((code.clone(), Instant::now()));
        *self.wrong.lock().unwrap() = 0;
        code
    }

    /// The code on show and the seconds it has left.
    pub fn current_code(&self) -> Option<(String, u64)> {
        let c = self.code.lock().unwrap();
        let (code, at) = c.as_ref()?;
        let left = CODE_LIFETIME.checked_sub(at.elapsed())?;
        Some((code.clone(), left.as_secs()))
    }

    /// A phone sends the code: its key, or why not. The code works once.
    pub fn pair(&self, code: &str, name: &str) -> Result<String, String> {
        if let Some(until) = *self.locked_until.lock().unwrap() {
            if Instant::now() < until {
                return Err("too many wrong codes; try again in a minute".into());
            }
        }
        let mut c = self.code.lock().unwrap();
        let ok = matches!(c.as_ref(), Some((want, at)) if want == code.trim() && at.elapsed() < CODE_LIFETIME);
        if !ok {
            let mut wrong = self.wrong.lock().unwrap();
            *wrong += 1;
            if *wrong >= 5 {
                *self.locked_until.lock().unwrap() = Some(Instant::now() + Duration::from_secs(60));
                *wrong = 0;
                *c = None;
            }
            return Err("wrong or expired code: make a new one on the server's page".into());
        }
        *c = None;
        let name: String = name.trim().chars().filter(|ch| !ch.is_control()).take(60).collect();
        let phone = Phone { name: if name.is_empty() { "Phone".into() } else { name }, key: hex(24), paired: now(), last_seen: now() };
        let mut list = self.list.lock().unwrap();
        list.push(phone.clone());
        self.save(&list);
        Ok(phone.key)
    }

    /// The phone with this key, noting that it was seen.
    pub fn check(&self, key: &str) -> Option<String> {
        let mut list = self.list.lock().unwrap();
        let p = list.iter_mut().find(|p| p.key == key)?;
        let name = p.name.clone();
        if now().saturating_sub(p.last_seen) > 300 {
            p.last_seen = now();
            let copy = list.clone();
            self.save(&copy);
        }
        Some(name)
    }

    pub fn list(&self) -> Vec<Phone> {
        self.list.lock().unwrap().clone()
    }

    /// Remove a phone (by its position in `list`, as shown on the page).
    pub fn remove(&self, index: usize) {
        let mut list = self.list.lock().unwrap();
        if index < list.len() {
            list.remove(index);
            self.save(&list);
        }
    }
}

// ---- edits made on the phone ----------------------------------------------------------------

/// Where the phone's edit of the photo at `rel` is kept.
fn edit_path(edits: &Path, rel: &str) -> PathBuf {
    edits.join(format!("{}.dvlp", rel.trim_start_matches(['/', '\\'])))
}

/// Keep the phone's edit of a photo: a Develop edit file (`.dvlp`, the same one Develop writes
/// beside each photo), kept as it is, with which phone sent it and when beside it (`.dvlp.json`).
/// `from`: which phone that is, whatever it is called (see `sent_by`).
pub fn save_edit(edits: &Path, rel: &str, body: &[u8], phone: &str, from: Option<&str>) -> Result<u64, String> {
    if body.len() > MAX_EDIT_BYTES {
        return Err("edit too big".into());
    }
    let text = std::str::from_utf8(body).map_err(|_| "not a Develop edit file (.dvlp)".to_string())?;
    if !develop_engine::dvlp::is_edit_file(text) {
        return Err("not a Develop edit file (.dvlp)".into());
    }
    let path = edit_path(edits, rel);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| format!("could not keep the edit: {e}"))?;
    let saved = now();
    let about = serde_json::json!({ "photo": rel, "saved": saved, "by": phone, "from": from });
    let keep = |path: &Path, bytes: &[u8]| -> Result<(), String> {
        let temp = path.with_extension("part");
        std::fs::write(&temp, bytes).and_then(|_| std::fs::rename(&temp, path)).map_err(|e| format!("could not keep the edit: {e}"))
    };
    keep(&path, text.as_bytes())?;
    keep(&about_path(&path), &serde_json::to_vec_pretty(&about).unwrap_or_default())?;
    Ok(saved)
}

/// Keep a fill a phone made, which the edit it sends next names. One that is here already stays.
pub fn save_fill(fills: &Path, name: &str, body: &[u8]) -> Result<(), (u16, String)> {
    use develop_engine::remove::{keep, Fill, MOST_BYTES};
    if body.len() > MOST_BYTES {
        return Err((413, "fill too big".into()));
    }
    if !develop_engine::removals::is_name(name) || Fill::from_bytes(body).is_none() {
        return Err((400, "not a fill".into()));
    }
    keep(fills, name, body).map_err(|e| (500, e))
}

/// Where the note of which phone sent an edit, and when, is kept.
fn about_path(edit: &Path) -> PathBuf {
    let mut name = edit.as_os_str().to_owned();
    name.push(".json");
    PathBuf::from(name)
}

/// A new photo got this place. An edit still here is of the one that was there before and is gone: it
/// must not count for the new one. Kept beside, under another name, as it may be the only copy.
pub fn set_aside(edits: &Path, rel: &str) {
    let path = edit_path(edits, rel);
    let about = about_path(&path);
    if !path.exists() && !about.exists() {
        return;
    }
    let other = |p: &Path, n: u32| {
        let mut name = p.as_os_str().to_owned();
        name.push(format!(".before-{n}"));
        PathBuf::from(name)
    };
    let n = (1..).find(|n| !other(&path, *n).exists() && !other(&about, *n).exists()).unwrap_or(1);
    // (The note first: without it the edit isn't used.)
    let _ = std::fs::rename(&about, other(&about, n));
    let _ = std::fs::rename(&path, other(&path, n));
}

/// Whether the photo's edit here is one this phone sent.
pub fn sent_by(edits: &Path, rel: &str, from: &str) -> bool {
    let about = std::fs::read(about_path(&edit_path(edits, rel))).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    about.is_some_and(|a| a["from"].as_str() == Some(from))
}

/// The phone's edit file of a photo, with which phone sent it and when (seconds since 1970).
pub fn load_edit_with(edits: &Path, rel: &str) -> Option<(Vec<u8>, String, u64)> {
    let path = edit_path(edits, rel);
    let bytes = std::fs::read(&path).ok()?;
    let about: serde_json::Value = std::fs::read(about_path(&path)).ok().and_then(|b| serde_json::from_slice(&b).ok())?;
    Some((bytes, about["by"].as_str().unwrap_or("a phone").to_owned(), about["saved"].as_u64().unwrap_or(0)))
}


/// The photos whose phone edits changed after `since` (seconds since 1970), for a phone or a
/// computer catching up.
pub fn changed_since(edits: &Path, since: u64) -> Vec<serde_json::Value> {
    fn walk(dir: &Path, since: u64, out: &mut Vec<serde_json::Value>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if meta.is_dir() {
                walk(&path, since, out);
            } else if path.to_string_lossy().ends_with(".dvlp.json") {
                // The note beside each edit: which photo, which phone, when.
                if let Some(v) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) {
                    if v["saved"].as_u64().is_some_and(|t| t > since) {
                        out.push(serde_json::json!({ "photo": v["photo"], "saved": v["saved"], "by": v["by"] }));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(edits, since, &mut out);
    out
}
