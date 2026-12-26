//! Photos sent to the server, from phones and from computers, into the one folder the user picks
//! on the setup page: a folder just for uploads, or (`library`) a folder of the library itself, so
//! that new photos land among the others. That folder is the only place the server writes in the
//! library. The filing rules (a pattern such as "{year}/{month}") are the user's own and shared
//! by every device, except those given a rule of their own; the server does all the filing, so the
//! rules live in one place.
//!
//! Safety: the server only adds photos. Nothing is ever overwritten, changed or moved. A file is written beside its target as a hidden
//! temporary file and renamed once complete, so nobody sees half a photo. The same name with
//! the same bytes is "already" there; the same name with other bytes is saved as "name (2)", and
//! the raw and the JPEG of one shot get the same number. Filed into the library, a photo that is
//! already anywhere in it is not saved again.

use std::collections::BTreeMap;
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
    /// `folder` is the user's library rather than a folder for uploads: a photo that is already
    /// anywhere in the library is not saved again.
    #[serde(default)]
    pub library: bool,
    /// Rules of their own, by device.
    #[serde(default)]
    pub own: BTreeMap<String, Own>,
}

/// One device's own rules, in place of the shared ones.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Own {
    /// The device's name, to show.
    pub name: String,
    pub pattern: Option<String>,
    #[serde(default)]
    pub no_date: NoDate,
}

impl Settings {
    /// The settings as they are for this device.
    pub fn of(&self, device: &str) -> Settings {
        let mut s = self.clone();
        if let Some(own) = self.own.get(device) {
            (s.pattern, s.no_date) = (own.pattern.clone(), own.no_date.clone());
        }
        s
    }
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

/// When the photo was taken, as its file says.
fn date_of(path: &Path) -> Option<String> {
    files::date_from_head(path).or_else(|| files::tiff_info(path).and_then(|i| i.date))
}

/// A time to the second, however it is written ("2026:07:01 14:03:00", "2026-07-01T14:03:00").
pub fn second(date: &str) -> Option<String> {
    let digits: String = date.chars().filter(char::is_ascii_digit).take(14).collect();
    (digits.len() == 14 && ymd(date).is_some()).then_some(digits)
}

/// What the library's list knows of a photo, to find one that is already there.
pub struct Known<'a> {
    pub path: &'a str,
    pub bytes: u64,
    pub taken: &'a str,
}

/// Where in the library this photo may already be: the same size, and the same time or, when that
/// isn't known, the same name. (Many cameras make every raw the same size.)
pub fn alike<'a>(photos: impl Iterator<Item = Known<'a>>, file: &str, bytes: u64, taken: Option<&str>) -> Vec<String> {
    let taken = taken.and_then(second);
    photos
        .filter(|p| p.bytes == bytes)
        .filter(|p| match (second(p.taken), &taken) {
            (Some(a), Some(b)) => a == *b,
            _ => p.path.rsplit('/').next().is_some_and(|n| n.eq_ignore_ascii_case(file)),
        })
        .map(|p| p.path.to_owned())
        .collect()
}

/// The names in a folder that a photo saved as `file` would clash with: the photo itself, written
/// with other capitals too, and an edit file left behind by another photo, whose edits it would get.
/// `others`: photos of the same name but another kind (the raw beside a JPEG).
struct Beside {
    same: Vec<String>,
    edits: bool,
    others: Vec<String>,
}

fn beside(names: &[String], file: &str) -> Beside {
    let stem = |f: &str| f.rsplit_once('.').map_or(f, |(s, _)| s).to_lowercase();
    let (lower, ours) = (file.to_lowercase(), stem(file));
    let edits = develop_engine::dvlp::sidecar_path(Path::new(file)).to_string_lossy().to_lowercase();
    Beside {
        same: names.iter().filter(|n| n.to_lowercase() == lower).cloned().collect(),
        edits: names.iter().any(|n| n.to_lowercase() == edits),
        others: names.iter().filter(|n| n.to_lowercase() != lower && stem(n) == ours && is_photo(n)).cloned().collect(),
    }
}

/// What the server makes belongs to whoever owns the folder it is in, not to the server (which
/// often runs as the system's administrator): the user can go on changing it.
fn hand_over(path: &Path, like: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(m) = std::fs::metadata(like) {
            let _ = std::os::unix::fs::chown(path, Some(m.uid()), Some(m.gid()));
        }
    }
    #[cfg(not(unix))]
    let _ = (path, like);
}

/// Make the folder `rel` inside `root`, whose existing folders are used whatever their capitals.
fn make_folder(root: &Path, rel: &str) -> std::io::Result<(PathBuf, String)> {
    let (mut dir, mut shown) = (root.to_path_buf(), Vec::new());
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let there = std::fs::read_dir(&dir)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.eq_ignore_ascii_case(part)).collect::<Vec<_>>();
        let name = if there.iter().any(|n| n == part) { part.to_owned() } else { there.into_iter().next().unwrap_or_else(|| part.to_owned()) };
        let next = dir.join(&name);
        if !next.is_dir() {
            std::fs::create_dir(&next).or_else(|e| if next.is_dir() { Ok(()) } else { Err(e) })?;
            hand_over(&next, &dir);
        }
        dir = next;
        shown.push(name);
    }
    Ok((dir, shown.join("/")))
}

/// Give the finished file its name, unless something has it: false then.
fn put(part: &Path, path: &Path) -> std::io::Result<bool> {
    // (A second name for the same file is refused when the name is taken; a rename would replace it.)
    match std::fs::hard_link(part, path) {
        Ok(()) => return Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        // This disk can't do that.
        Err(_) => {}
    }
    if path.exists() {
        return Ok(false);
    }
    std::fs::rename(part, path).map(|_| true)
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
/// records no capture date. `find`: where in the library the photo may already be (its time, then
/// each place's path in the library and on disk); asked only when filing into the library.
pub fn save_upload(settings: &Settings, root: &Path, rel: &str, file: &str, name: &str, taken: Option<&str>, bytes: &[u8], find: &dyn Fn(Option<&str>) -> Vec<(String, PathBuf)>) -> Result<Saved, String> {
    let parts = root.join(PARTS);
    std::fs::create_dir_all(&parts).map_err(|e| e.to_string())?;
    hand_over(&parts, root);
    // Written whole first, under the photo's own extension, so its date can be read.
    let ext = file.rsplit_once('.').map(|(_, e)| e).unwrap_or("bin");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let part = parts.join(format!("{stamp}-{}.{ext}", std::process::id()));
    std::fs::write(&part, bytes).map_err(|e| e.to_string())?;
    let when = date_of(&part).filter(|d| ymd(d).is_some()).or_else(|| taken.map(str::to_owned));
    if settings.library {
        if let Some((there, _)) = find(when.as_deref()).into_iter().find(|(_, path)| same_bytes(path, &part)) {
            let _ = std::fs::remove_file(&part);
            return Ok(Saved::Already(there));
        }
    }
    let Ok(target_rel) = target(settings, when.as_deref().and_then(ymd), name, file) else {
        let _ = std::fs::remove_file(&part);
        return Ok(Saved::Skipped);
    };
    let (dir_rel, base) = target_rel.rsplit_once('/').map_or((String::new(), target_rel.clone()), |(d, b)| (d.to_owned(), b.to_owned()));
    let result = (|| {
        let (dir, dir_rel) = make_folder(root, &dir_rel).map_err(|e| e.to_string())?;
        hand_over(&part, &dir);
        let names: Vec<String> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let shown = |f: &str| if dir_rel.is_empty() { format!("{rel}/{f}") } else { format!("{rel}/{dir_rel}/{f}") };
        let ours = when.as_deref().and_then(second);
        for n in 1.. {
            let candidate = if n == 1 { base.clone() } else { numbered(&base, n) };
            let there = beside(&names, &candidate);
            if let Some(same) = there.same.iter().find(|f| same_bytes(&dir.join(f), &part)) {
                return Ok(Saved::Already(shown(same)));
            }
            // The raw or JPEG of another shot has this number: this photo isn't part of it.
            let another = || there.others.iter().any(|f| matches!((date_of(&dir.join(f)).and_then(|d| second(&d)), &ours), (Some(a), Some(b)) if a != *b));
            if !there.same.is_empty() || there.edits || another() {
                continue;
            }
            if put(&part, &dir.join(&candidate)).map_err(|e| e.to_string())? {
                return Ok(Saved::New(shown(&candidate)));
            }
        }
        unreachable!("numbers don't run out")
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
        Settings { folder: Some("Photos/Uploads".into()), pattern: pattern.map(Into::into), no_date: NoDate { action: action.into(), folder: folder.map(Into::into) }, ..Default::default() }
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
        let first = save_upload(&s, &dir, "Up", "a.jpg", "", Some("2026-03-04T05:06:07"), b"one", &|_| vec![]).unwrap();
        assert!(matches!(first, Saved::New(ref p) if p == "Up/2026/a.jpg"));
        let again = save_upload(&s, &dir, "Up", "a.jpg", "", Some("2026-03-04T05:06:07"), b"one", &|_| vec![]).unwrap();
        assert!(matches!(again, Saved::Already(ref p) if p == "Up/2026/a.jpg"));
        let other = save_upload(&s, &dir, "Up", "a.jpg", "", Some("2026-03-04T05:06:07"), b"two", &|_| vec![]).unwrap();
        assert!(matches!(other, Saved::New(ref p) if p == "Up/2026/a (2).jpg"));
        assert_eq!(std::fs::read(dir.join("2026/a.jpg")).unwrap(), b"one");
        let checked = already_sent(&s, &dir, &[("a.jpg".into(), 3, Some("2026-03-04T05:06:07".into()), String::new()), ("b.jpg".into(), 3, Some("2026-03-04T05:06:07".into()), String::new())]);
        assert_eq!(checked, vec![0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("develop-upload-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A small JPEG that says when it was taken.
    fn jpeg(taken: &str, more: u8) -> Vec<u8> {
        // TIFF, little-endian: a pointer to the photo's own data, which holds DateTimeOriginal.
        let mut t = b"II*\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x1a\0\0\0\0\0\0\0".to_vec();
        t.extend(b"\x01\0\x03\x90\x02\0\x14\0\0\0\x2c\0\0\0\0\0\0\0");
        t.extend(taken.as_bytes());
        t.push(0);
        let mut j = b"\xff\xd8\xff\xe1".to_vec();
        j.extend(((t.len() + 8) as u16).to_be_bytes());
        j.extend(b"Exif\0\0");
        j.extend(t);
        j.extend([0xff, 0xfe, 0, 3, more, 0xff, 0xd9]);
        j
    }

    #[test]
    fn a_raw_and_its_jpeg_get_the_same_number() {
        let dir = scratch("pairs");
        let s = rules(Some("{year}/{month}"), "skip", None);
        let save = |file: &str, taken: &str, more: u8| match save_upload(&s, &dir, "P", file, "", None, &jpeg(taken, more), &|_| vec![]).unwrap() {
            Saved::New(p) => p,
            Saved::Already(p) => format!("already {p}"),
            Saved::Skipped => "skipped".into(),
        };
        // (The kind goes by the name; the date is read alike from these.)
        let (one, two) = ("2026:03:04 05:06:07", "2026:03:09 10:11:12");
        assert_eq!(save("IMG_1.JPG", one, 1), "P/2026/03/IMG_1.JPG");
        assert_eq!(save("IMG_1.JPEG", one, 2), "P/2026/03/IMG_1.JPEG", "the same shot");
        // Another shot with that name: both its files get the next number, whichever comes first.
        assert_eq!(save("IMG_1.jpg", two, 3), "P/2026/03/IMG_1 (2).jpg");
        assert_eq!(save("IMG_1.JPEG", two, 4), "P/2026/03/IMG_1 (2).JPEG");
        assert_eq!(save("img_1.jpg", two, 3), "already P/2026/03/IMG_1 (2).jpg");
        // An edit file left behind: the new photo must not get its edits.
        std::fs::write(dir.join("2026/03/IMG_7.JPG.dvlp"), "x").unwrap();
        assert_eq!(save("IMG_7.JPG", one, 5), "P/2026/03/IMG_7 (2).JPG");
        assert_eq!(std::fs::read(dir.join("2026/03/IMG_1.JPG")).unwrap(), jpeg(one, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_photo_already_in_the_library_is_not_saved_again() {
        let dir = scratch("library");
        std::fs::create_dir_all(dir.join("2026/03 Trip")).unwrap();
        let bytes = jpeg("2026:03:04 05:06:07", 1);
        std::fs::write(dir.join("2026/03 Trip/renamed.jpg"), &bytes).unwrap();
        let find = |taken: Option<&str>| {
            let known = [("P/2026/03 Trip/renamed.jpg", "2026:03:04 05:06:07"), ("P/other.jpg", "2026:03:05 05:06:07")];
            let known = known.iter().map(|(path, taken)| Known { path, bytes: bytes.len() as u64, taken });
            alike(known, "IMG_1.JPG", bytes.len() as u64, taken).into_iter().map(|p| (p.clone(), dir.join(&p[2..]))).collect::<Vec<_>>()
        };
        assert_eq!(find(Some("2026-03-04T05:06:07")).len(), 1);
        assert!(find(None).is_empty(), "not the same name either");
        let mut s = rules(Some("{year}/{month}"), "skip", None);
        s.library = true;
        assert!(matches!(save_upload(&s, &dir, "P", "IMG_1.JPG", "", None, &bytes, &find).unwrap(), Saved::Already(p) if p == "P/2026/03 Trip/renamed.jpg"));
        assert!(!dir.join("2026/03").exists());
        // As large and from the same second, but another picture: saved.
        assert!(matches!(save_upload(&s, &dir, "P", "IMG_1.JPG", "", None, &jpeg("2026:03:04 05:06:07", 2), &find).unwrap(), Saved::New(p) if p == "P/2026/03/IMG_1.JPG"));
        // Into a folder for uploads: only that folder is looked at.
        s.library = false;
        assert!(matches!(save_upload(&s, &dir, "P", "IMG_2.JPG", "", None, &bytes, &find).unwrap(), Saved::New(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_device_can_have_rules_of_its_own() {
        let mut s = rules(Some("{year}/{month}"), "skip", None);
        s.own.insert("a".into(), Own { name: "Ana's phone".into(), pattern: Some("{year}/{month} Ana".into()), no_date: NoDate { action: "folder".into(), folder: None } });
        let day = ymd("2026:03:04 05:06:07");
        assert_eq!(target(&s.of("a"), day, "", "x.jpg"), Ok("2026/03 Ana/x.jpg".into()));
        assert_eq!(target(&s.of("b"), day, "", "x.jpg"), Ok("2026/03/x.jpg".into()));
        assert_eq!(target(&s.of("a"), None, "", "x.jpg"), Ok("x.jpg".into()));
        // Settings from before this are read as they were.
        let old: Settings = serde_json::from_str(r#"{"folder":"Up","pattern":"{year}"}"#).unwrap();
        assert!(!old.library && old.own.is_empty() && old.pattern.as_deref() == Some("{year}"));
    }
}
