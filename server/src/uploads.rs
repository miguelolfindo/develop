//! Photos sent to the server, from phones and from computers, into the one upload folder the
//! user picks on the setup page. That folder is the only place the server writes in the
//! library. The filing rules (a pattern such as "{year}/{month}") are the user's own and shared
//! by every device; the server does all the filing, so the rules live in one place.
//!
//! Safety: nothing is ever overwritten. A file is written beside its target as a hidden
//! temporary file and renamed once complete, so nobody sees half a photo. The same name with
//! the same bytes is "already" there; the same name with other bytes is saved as "name (2)".

use std::io::Read;
use std::path::{Path, PathBuf};

use develop_engine::files;

/// The tokens a pattern may use.
pub const TOKENS: [&str; 4] = ["{year}", "{month}", "{day}", "{name}"];
/// Where the upload settings are kept, in the server's data folder.
const FILE: &str = "uploads.json";
/// The hidden folder, inside the upload folder, where files are written before they are renamed.
const PARTS: &str = ".develop-uploads";

/// What happens to a photo with no capture date.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NoDate {
    /// "skip" or "folder".
    pub action: String,
    /// With "folder": where in the upload folder they go.
    pub folder: Option<String>,
}

impl Default for NoDate {
    fn default() -> Self {
        Self { action: "skip".into(), folder: None }
    }
}

/// The upload settings: the folder (a path in the library, chosen on the setup page) and the
/// filing rules (set from the apps).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub folder: Option<String>,
    pub pattern: Option<String>,
    #[serde(default)]
    pub no_date: NoDate,
}

pub fn load(data: &Path) -> Settings {
    std::fs::read(data.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(data: &Path, settings: &Settings) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    let tmp = data.join(format!("{FILE}.tmp"));
    std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, data.join(FILE))).map_err(|e| e.to_string())
}

/// Whether the folder can be written: by trying (a read-only mount says yes to every other check).
pub fn writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".develop-write-check-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// A pattern is the user's own text: tokens, folder names and "/". It must stay inside the
/// upload folder.
pub fn check_pattern(pattern: &str) -> Result<(), String> {
    if pattern.starts_with(['/', '\\']) || pattern.contains(':') {
        return Err("the pattern must be a path inside the upload folder".into());
    }
    if pattern.split(['/', '\\']).any(|p| p.trim() == ".." || p.trim() == "." || p.starts_with('.')) {
        return Err("the pattern can't use \"..\", \".\" or hidden folders".into());
    }
    // Only known tokens.
    let mut rest = pattern;
    while let Some(i) = rest.find('{') {
        let tail = &rest[i..];
        let Some(token) = TOKENS.iter().find(|t| tail.starts_with(**t)) else {
            return Err(format!("unknown token in the pattern; use {}", TOKENS.join(" ")));
        };
        rest = &tail[token.len()..];
    }
    Ok(())
}

/// Text that becomes one folder or file name: no path characters, no leading dots, not too long.
pub fn clean(text: &str) -> String {
    let cleaned: String = text.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']);
    cleaned.chars().take(80).collect()
}

/// (year, month, day) from "2026:07:01 14:03:00" (EXIF) or "2026-07-01T14:03:00" (ISO).
pub fn ymd(date: &str) -> Option<(u32, u32, u32)> {
    let num = |r: std::ops::Range<usize>| date.get(r).and_then(|s| s.parse::<u32>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    (y > 1800 && (1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

/// Where a photo goes, inside the upload folder: the pattern filled in, then the file name.
/// Err(()) when it has no date and no-date photos are skipped.
pub fn target(settings: &Settings, date: Option<(u32, u32, u32)>, name: &str, file: &str) -> Result<String, ()> {
    let name = clean(name);
    let dir = match (date, &settings.pattern) {
        (_, None) => String::new(),
        (Some((y, m, d)), Some(p)) => {
            let filled = p.replace("{year}", &y.to_string()).replace("{month}", &format!("{m:02}")).replace("{day}", &format!("{d:02}")).replace("{name}", &name);
            // An empty {name} leaves its part out; each part is cleaned like a name.
            filled.split(['/', '\\']).map(clean).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
        }
        (None, Some(_)) => match (settings.no_date.action.as_str(), &settings.no_date.folder) {
            ("folder", Some(f)) => f.split(['/', '\\']).map(clean).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/"),
            ("folder", None) => String::new(),
            _ => return Err(()),
        },
    };
    Ok(if dir.is_empty() { file.to_owned() } else { format!("{dir}/{file}") })
}

/// The file name the photo is saved under: its own, without any folder.
pub fn file_name(file: &str) -> Option<String> {
    let name = clean(file.rsplit(['/', '\\']).next().unwrap_or(""));
    (!name.is_empty() && name.contains('.')).then_some(name)
}

/// Whether two files hold the same bytes.
fn same_bytes(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
    if ma.len() != mb.len() {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let (Ok(na), Ok(nb)) = (read_full(&mut fa, &mut ba), read_full(&mut fb, &mut bb)) else { return false };
        if na != nb || ba[..na] != bb[..nb] {
            return false;
        }
        if na == 0 {
            return true;
        }
    }
}

fn read_full(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// "IMG_1234.HEIC" -> "IMG_1234 (n).HEIC".
fn numbered(file: &str, n: u32) -> String {
    match file.rsplit_once('.') {
        Some((stem, ext)) => format!("{stem} ({n}).{ext}"),
        None => format!("{file} ({n})"),
    }
}

/// The result of saving one upload.
pub enum Saved {
    /// Saved at this path (inside the library).
    New(String),
    /// The same file was there already.
    Already(String),
    /// No capture date, and such photos are skipped.
    Skipped,
}

/// Save `bytes` as `file` into the upload folder (`root` is the upload folder on disk, `rel`
/// its path in the library), filed by the rules. `taken` is used only when the photo itself
/// records no capture date.
pub fn save_upload(settings: &Settings, root: &Path, rel: &str, file: &str, name: &str, taken: Option<&str>, bytes: &[u8]) -> Result<Saved, String> {
    let parts = root.join(PARTS);
    std::fs::create_dir_all(&parts).map_err(|e| e.to_string())?;
    // Written whole first, under the photo's own extension, so its date can be read.
    let ext = file.rsplit_once('.').map(|(_, e)| e).unwrap_or("bin");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let part = parts.join(format!("{stamp}-{}.{ext}", std::process::id()));
    std::fs::write(&part, bytes).map_err(|e| e.to_string())?;
    let date = files::date_from_head(&part).or_else(|| files::tiff_info(&part).and_then(|i| i.date)).and_then(|d| ymd(&d)).or_else(|| taken.and_then(ymd));
    let Ok(target_rel) = target(settings, date, name, file) else {
        let _ = std::fs::remove_file(&part);
        return Ok(Saved::Skipped);
    };
    let (dir_rel, base) = target_rel.rsplit_once('/').map_or((String::new(), target_rel.clone()), |(d, b)| (d.to_owned(), b.to_owned()));
    let dir = if dir_rel.is_empty() { root.to_path_buf() } else { root.join(&dir_rel) };
    let result = (|| {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let mut n = 1;
        loop {
            let candidate = if n == 1 { base.clone() } else { numbered(&base, n) };
            let path = dir.join(&candidate);
            let shown = if dir_rel.is_empty() { format!("{rel}/{candidate}") } else { format!("{rel}/{dir_rel}/{candidate}") };
            if path.exists() {
                if same_bytes(&path, &part) {
                    return Ok(Saved::Already(shown));
                }
                n += 1;
                continue;
            }
            // Rename never replaces here: the name was just checked, and on Windows rename
            // refuses an existing file anyway.
            std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
            return Ok(Saved::New(shown));
        }
    })();
    let _ = std::fs::remove_file(&part);
    result
}

/// Which of these files (name, size, capture time) are already in the upload folder where the
/// rules would put them: the same name, or a numbered copy of it, with the same size.
pub fn already_sent(settings: &Settings, root: &Path, files: &[(String, u64, Option<String>, String)]) -> Vec<usize> {
    let mut sent = Vec::new();
    for (i, (file, bytes, taken, name)) in files.iter().enumerate() {
        let Some(file) = file_name(file) else { continue };
        let Ok(target_rel) = target(settings, taken.as_deref().and_then(ymd), name, &file) else { continue };
        let path = root.join(&target_rel);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_else(|| root.to_path_buf());
        let found = (1..=20).map(|n| if n == 1 { path.clone() } else { dir.join(numbered(&file, n)) }).take_while(|p| p.exists()).any(|p| std::fs::metadata(&p).is_ok_and(|m| m.len() == *bytes));
        if found {
            sent.push(i);
        }
    }
    sent
}

/// Leftover temporary files (from an upload cut off by a restart): removed when older than a day.
pub fn tidy(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root.join(PARTS)) else { return };
    for e in entries.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 86_400);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The photo kinds that can be sent: finished pictures and every raw Develop reads.
pub fn is_photo(file: &str) -> bool {
    let p = PathBuf::from(file);
    files::is_supported(&p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(pattern: Option<&str>, action: &str, folder: Option<&str>) -> Settings {
        Settings { folder: Some("Photos/Uploads".into()), pattern: pattern.map(Into::into), no_date: NoDate { action: action.into(), folder: folder.map(Into::into) } }
    }

    #[test]
    fn filing() {
        let s = rules(Some("{year}/{month}/{name}"), "skip", None);
        assert_eq!(target(&s, ymd("2026:07:01 14:03:00"), "Beach trip", "IMG_1.HEIC"), Ok("2026/07/Beach trip/IMG_1.HEIC".into()));
        assert_eq!(target(&s, ymd("2026-07-01T14:03:00"), "", "IMG_1.HEIC"), Ok("2026/07/IMG_1.HEIC".into()));
        assert_eq!(target(&s, None, "x", "IMG_1.HEIC"), Err(()));
        let s = rules(Some("{year}"), "folder", Some("No date"));
        assert_eq!(target(&s, None, "", "a.jpg"), Ok("No date/a.jpg".into()));
        let s = rules(None, "skip", None);
        assert_eq!(target(&s, None, "", "a.jpg"), Ok("a.jpg".into()));
        // A name can't climb out or make hidden folders.
        let s = rules(Some("{name}"), "skip", None);
        assert_eq!(target(&s, ymd("2026:01:02 00:00:00"), "../..", "a.jpg"), Ok("a.jpg".into()));
    }

    #[test]
    fn patterns() {
        assert!(check_pattern("{year}/{month}").is_ok());
        assert!(check_pattern("Trips/{year}/{name}").is_ok());
        assert!(check_pattern("../{year}").is_err());
        assert!(check_pattern("/abs").is_err());
        assert!(check_pattern("{yaer}").is_err());
        assert!(check_pattern(".hidden/{year}").is_err());
    }

    #[test]
    fn saving_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("develop-upload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let s = rules(Some("{year}"), "folder", Some("No date"));
        let first = save_upload(&s, &dir, "Up", "a.jpg", "", Some("2026-03-04T05:06:07"), b"one").unwrap();
        assert!(matches!(first, Saved::New(ref p) if p == "Up/2026/a.jpg"));
        let again = save_upload(&s, &dir, "Up", "a.jpg", "", Some("2026-03-04T05:06:07"), b"one").unwrap();
        assert!(matches!(again, Saved::Already(ref p) if p == "Up/2026/a.jpg"));
        let other = save_upload(&s, &dir, "Up", "a.jpg", "", Some("2026-03-04T05:06:07"), b"two").unwrap();
        assert!(matches!(other, Saved::New(ref p) if p == "Up/2026/a (2).jpg"));
        assert_eq!(std::fs::read(dir.join("2026/a.jpg")).unwrap(), b"one");
        let checked = already_sent(&s, &dir, &[("a.jpg".into(), 3, Some("2026-03-04T05:06:07".into()), String::new()), ("b.jpg".into(), 3, Some("2026-03-04T05:06:07".into()), String::new())]);
        assert_eq!(checked, vec![0]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
