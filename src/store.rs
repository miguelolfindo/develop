//! Where the library's data is kept: one small file per photo folder (for each kind of data:
//! faces, content) and one file per person, under `library/` in the settings folder.
//!
//! Small files instead of one big one: a change rewrites only the files it touches, a photo folder
//! that moves or cannot be reached affects only its own file, and (later) a library shared
//! between computers can keep these files beside its photos, where two people changing different
//! folders or different people never write the same file. Each file names its photos by file name
//! only, under a `folder` line, so the files hold no other paths.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long Develop keeps the faces and content of a photo it no longer finds (moved away,
/// deleted, or in a folder taken out of the library) before forgetting them. Photos in folders it
/// cannot reach at all (a sleeping network drive, an unplugged disk) are kept however long.
pub const GRACE_DAYS: u32 = 30;

/// Today, as days since 1970.
pub fn today() -> u32 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| (d.as_secs() / 86_400) as u32)
}

/// Now, as seconds since 1970.
pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// This computer's name, for "renamed on …" notes in a shared library.
pub fn computer() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| std::process::Command::new("hostname").output().ok().and_then(|o| String::from_utf8(o.stdout).ok()).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "this computer".to_owned())
}

/// The library data folder (local libraries: in the settings folder).
pub fn root() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("library"))
}

/// The hidden folder a shared library keeps its data in, at its top.
pub const SHARED_DIR: &str = ".develop";

/// What a copy kept apart says when asked to change files (see core's `apart`).
pub const LEFT_ALONE: &str = "This test version leaves your files as they are. Use your usual Develop for that.";

/// Where a set of library data files lives: Develop's settings folder (a local library), or a
/// shared library's `.develop` folder beside its photos, where every computer using it reads and
/// writes. In a shared place, folders are written relative to its top (`2025/01`), so the same
/// files work whether the share is `\\server\Photos` (Windows) or `/Volumes/Photos` (Mac).
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The shared library's top folder, as this computer sees it; None for the local place.
    pub photos: Option<PathBuf>,
    pub data: PathBuf,
}

impl Place {
    pub fn shared(&self) -> bool {
        self.photos.is_some()
    }

    /// Whether a shared library is no longer here: moved elsewhere, or its data deleted. Nothing
    /// is written then, as that would make its hidden folder again in the old place.
    pub fn left(&self) -> bool {
        self.shared() && !self.data.join("library.tsv").is_file()
    }

    /// Whether this place keeps the data of photos in `folder`.
    pub fn holds(&self, folder: &Path) -> bool {
        match &self.photos {
            Some(top) => crate::mover::relocated(folder, top, Path::new("")).is_some(),
            None => true,
        }
    }

    /// `folder` as written in this place's files.
    pub fn written(&self, folder: &Path) -> String {
        match &self.photos {
            Some(top) => crate::mover::relocated(folder, top, Path::new("")).map(|rel| rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/")).unwrap_or_default(),
            None => folder.display().to_string(),
        }
    }

    /// The folder a `folder` line names.
    pub fn folder(&self, written: &str) -> PathBuf {
        match &self.photos {
            Some(top) => written.split('/').filter(|p| !p.is_empty()).fold(top.clone(), |path, part| path.join(part)),
            None => PathBuf::from(written),
        }
    }

    /// The name of `folder`'s data file here (the same on every computer for a shared place).
    pub fn file_name(&self, folder: &Path) -> String {
        let text = self.written(folder);
        let text = if self.shared() || cfg!(windows) { text.to_lowercase() } else { text };
        format!("{:016x}.tsv", fnv(&text))
    }
}

/// Whether `folder` is the top of a shared library (it has `.develop/library.tsv`).
pub fn is_shared(folder: &Path) -> bool {
    !develop_engine::apart::on() && folder.join(SHARED_DIR).join("library.tsv").is_file()
}

fn not_shared_file() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("not-shared.txt"))
}

/// Shared libraries this computer stopped sharing (Stop sharing, on this computer only): their
/// data is kept here, locally, though the shared folder is still there for the others.
pub fn not_shared_here() -> Vec<PathBuf> {
    not_shared_file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| t.lines().filter(|l| !l.trim().is_empty()).map(PathBuf::from).collect()).unwrap_or_default()
}

pub fn same_folder(a: &Path, b: &Path) -> bool {
    crate::mover::relocated(a, b, b).is_some_and(|p| p == b)
}

/// Note that this computer does (or no longer does) keep `folder`'s shared library locally.
pub fn set_not_shared_here(folder: &Path, not_shared: bool) {
    let mut list: Vec<PathBuf> = not_shared_here().into_iter().filter(|f| !same_folder(f, folder)).collect();
    if not_shared {
        list.push(folder.to_path_buf());
    }
    if let Some(file) = not_shared_file() {
        let text: String = list.iter().map(|f| format!("{}\n", f.display())).collect();
        let _ = std::fs::write(file, text);
    }
}

/// Whether `folder` is a shared library this computer uses (shared, and not stopped here).
pub fn shared_here(folder: &Path) -> bool {
    is_shared(folder) && !not_shared_here().iter().any(|f| same_folder(f, folder))
}

/// Stop sharing `folder` for everyone: its `.develop` folder is renamed (kept, as a backup),
/// so no computer finds a shared library there any more.
pub fn retire_shared(folder: &Path) -> Result<PathBuf, String> {
    if develop_engine::apart::on() {
        return Err(LEFT_ALONE.into());
    }
    let from = folder.join(SHARED_DIR);
    let day = date_label();
    let mut to = folder.join(format!("{SHARED_DIR}-stopped-{day}"));
    let mut n = 2;
    while to.exists() {
        to = folder.join(format!("{SHARED_DIR}-stopped-{day}-{n}"));
        n += 1;
    }
    std::fs::rename(&from, &to).map_err(|e| format!("Could not rename {}: {e}", from.display()))?;
    Ok(to)
}

/// Today as YYYYMMDD.
fn date_label() -> String {
    let days = today() as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}")
}

/// Remove this computer's own (local) data files for folders under `top`: before using a
/// shared library again, whose data is the one to go by.
pub fn drop_local_under(top: &Path) {
    let Some(local) = root() else { return };
    for kind in ["faces", "content"] {
        let Ok(entries) = std::fs::read_dir(local.join(kind)) else { continue };
        for e in entries.flatten() {
            let first = std::fs::read_to_string(e.path()).ok().and_then(|t| t.lines().next().map(str::to_owned)).unwrap_or_default();
            if let Some(folder) = first.strip_prefix("folder\t") {
                if crate::mover::relocated(Path::new(folder), top, top).is_some() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

/// In the `.develop` folder of a folder that holds shared libraries (`Photos`, with a library per
/// year in it): the shared library folders in it, one per line, relative to it. Adding the
/// folder on another computer adds them all.
const GROUP_FILE: &str = "folders.txt";

/// `folder`'s own name, also for the top of a network share (which has no file name).
pub fn folder_name(folder: &Path) -> String {
    let text = folder.display().to_string();
    let name = text.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().unwrap_or("").to_owned();
    if name.is_empty() { text } else { name }
}

/// Whether `folder` is inside `top` (not `top` itself).
pub fn inside(folder: &Path, top: &Path) -> bool {
    crate::mover::relocated(folder, top, Path::new("")).is_some_and(|rest| !rest.as_os_str().is_empty())
}

/// Whether `top` has a list of the shared libraries in it.
pub fn has_group_list(top: &Path) -> bool {
    !develop_engine::apart::on() && top.join(SHARED_DIR).join(GROUP_FILE).is_file()
}

/// The shared libraries in `top`: those listed in it, and any folder directly in it that was
/// shared by itself. Empty when there are none (or `top` can't be reached).
pub fn group_folders(top: &Path) -> Vec<PathBuf> {
    let place = Place { photos: Some(top.to_path_buf()), data: top.join(SHARED_DIR) };
    let listed = std::fs::read_to_string(place.data.join(GROUP_FILE)).unwrap_or_default();
    let mut out: Vec<PathBuf> = listed.lines().map(str::trim).filter(|l| !l.is_empty() && !l.split('/').any(|p| p == "..")).map(|l| place.folder(l)).collect();
    let direct = std::fs::read_dir(top).into_iter().flatten().flatten().filter(|e| !e.file_name().to_string_lossy().starts_with(['.', '#', '@', '$'])).map(|e| e.path());
    for f in direct {
        if !out.iter().any(|o| same_folder(o, &f)) {
            out.push(f);
        }
    }
    out.retain(|f| is_shared(f));
    out.sort();
    out
}

/// Put `add` on `top`'s list of shared libraries and take `remove` off it.
pub fn change_group(top: &Path, add: &[PathBuf], remove: &[PathBuf]) -> Result<(), String> {
    if develop_engine::apart::on() {
        return Err(LEFT_ALONE.into());
    }
    let place = Place { photos: Some(top.to_path_buf()), data: top.join(SHARED_DIR) };
    let file = place.data.join(GROUP_FILE);
    let failed = |e: std::io::Error| format!("Could not write in {}: {e}", place.data.display());
    // (A list that can't be read just now is not an empty one.)
    let listed = match std::fs::read_to_string(&file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed(e)),
        text => text.unwrap_or_default(),
    };
    let mut list: Vec<String> = listed.lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect();
    let gone: Vec<String> = remove.iter().map(|f| place.written(f).to_lowercase()).collect();
    list.retain(|l| !gone.contains(&l.to_lowercase()));
    for f in add {
        let name = place.written(f);
        if !name.is_empty() && !list.iter().any(|l| l.to_lowercase() == name.to_lowercase()) {
            list.push(name);
        }
    }
    if list.is_empty() && !file.exists() {
        return Ok(());
    }
    list.sort();
    std::fs::create_dir_all(&place.data).map_err(failed)?;
    let tmp = place.data.join(format!("{GROUP_FILE}.{}.tmp", instance()));
    std::fs::write(&tmp, list.iter().map(|l| format!("{l}\n")).collect::<String>()).map_err(failed)?;
    std::fs::rename(&tmp, &file).map_err(failed)?;
    hide(&place.data);
    Ok(())
}

/// What this computer follows: folders whose shared libraries it takes in as they come
/// (`Photos`), and the ones in them the user took out of the library here.
#[derive(Default, Clone)]
pub struct Following {
    pub tops: Vec<PathBuf>,
    pub left: Vec<PathBuf>,
}

impl Following {
    fn file() -> Option<PathBuf> {
        crate::settings::settings_dir().map(|d| d.join("shared-groups.txt"))
    }

    pub fn load() -> Self {
        let mut out = Self::default();
        for line in Self::file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default().lines() {
            match line.split_once('\t') {
                Some(("top", p)) => out.tops.push(PathBuf::from(p)),
                Some(("left", p)) => out.left.push(PathBuf::from(p)),
                _ => {}
            }
        }
        out
    }

    pub fn save(&self) {
        let Some(file) = Self::file() else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let lines = self.tops.iter().map(|p| format!("top\t{}\n", p.display())).chain(self.left.iter().map(|p| format!("left\t{}\n", p.display())));
        let _ = std::fs::write(file, lines.collect::<String>());
    }

    pub fn follow(&mut self, top: &Path) {
        if !self.tops.iter().any(|t| same_folder(t, top)) {
            self.tops.push(top.to_path_buf());
        }
    }

    /// The followed folder `folder` is in.
    pub fn top_of(&self, folder: &Path) -> Option<&PathBuf> {
        self.tops.iter().find(|t| inside(folder, t))
    }

    pub fn has_left(&self, folder: &Path) -> bool {
        self.left.iter().any(|f| same_folder(f, folder))
    }
}

/// A copy of this computer's own library data, made before it moves to a shared folder (one a
/// day: a second change the same day keeps the first copy, from before any of them).
pub fn back_up_local() -> Result<PathBuf, String> {
    back_up("library-before-sharing", &["faces", "content", "people"])
}

/// A copy of these `kinds` of this computer's own library data, in `<label>-<date>`.
pub fn back_up(label: &str, kinds: &[&str]) -> Result<PathBuf, String> {
    let from = root().ok_or("There is no settings folder.")?;
    let to = from.with_file_name(format!("{label}-{}", date_label()));
    if to.exists() || !from.exists() {
        return Ok(to);
    }
    let part = to.with_extension("part");
    let _ = std::fs::remove_dir_all(&part);
    let copy = || -> std::io::Result<()> {
        for kind in kinds {
            std::fs::create_dir_all(part.join(kind))?;
            let Ok(files) = std::fs::read_dir(from.join(kind)) else { continue };
            for f in files {
                let f = f?;
                std::fs::copy(f.path(), part.join(kind).join(f.file_name()))?;
            }
        }
        std::fs::rename(&part, &to)
    };
    copy().map_err(|e| format!("Could not make a backup of the library data first: {e}"))?;
    Ok(to)
}

/// Library data files written by this copy of Develop, for showing that sharing gets on.
pub static WRITTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Every place library data lives: the local one first, then each shared library among the
/// library's folders that can be reached now (and that this computer has not stopped sharing).
pub fn places() -> Vec<Place> {
    let mut out: Vec<Place> = root().map(|data| Place { photos: None, data }).into_iter().collect();
    for folder in crate::library::folder_list() {
        if shared_here(&folder) {
            out.push(Place { data: folder.join(SHARED_DIR), photos: Some(folder) });
        }
    }
    out
}

/// The place that keeps `folder`'s data: the shared library it is in (the deepest), else the
/// local place (index 0).
pub fn place_of(places: &[Place], folder: &Path) -> usize {
    places.iter().enumerate().filter(|(_, p)| p.shared() && p.holds(folder)).max_by_key(|(_, p)| p.photos.as_ref().map_or(0, |t| t.components().count())).map_or(0, |(i, _)| i)
}

/// This running copy of Develop, in a shared library's change log (to skip its own changes).
pub fn instance() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(new_id)
}

/// Note in a shared place's `changes.log` that this copy of Develop wrote (or removed) `file`
/// of `kind`, so the other computers read it again.
pub fn note_change(place: &Place, kind: &str, file: &str) {
    if !place.shared() {
        return;
    }
    use std::io::Write;
    let log = place.data.join("changes.log");
    // Kept short: once big, it starts again (readers then reload everything once).
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&log, place.data.join("changes.old"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
        let _ = writeln!(f, "{}\t{kind}/{file}", instance());
    }
}

/// What other computers changed in a shared place, from its `changes.log`: checked every few
/// seconds (one small request), by a background thread per shared place.
pub enum Change {
    /// A file of a kind ("faces", "content", "people") was written or removed.
    File(PathBuf, String, String),
    /// The log started again: read everything in this place again.
    All(PathBuf),
}

pub fn watch_changes(place: &Place, tx: std::sync::mpsc::Sender<Change>, wake: impl Fn() + Send + 'static) {
    let data = place.data.clone();
    std::thread::spawn(move || {
        use std::io::{Read, Seek, SeekFrom};
        let log = data.join("changes.log");
        // None while the place can't be reached (that is not a log that started again).
        let length = || match std::fs::metadata(&log) {
            Ok(m) => Some(m.len()),
            Err(_) => data.join("library.tsv").is_file().then_some(0),
        };
        let mut offset = length();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let Some(len) = length() else { continue };
            let Some(offset) = &mut offset else {
                // Reached for the first time: what changed before now isn't known.
                offset = Some(len);
                if tx.send(Change::All(data.clone())).is_err() {
                    return;
                }
                wake();
                continue;
            };
            if len < *offset {
                *offset = 0;
                if tx.send(Change::All(data.clone())).is_err() {
                    return;
                }
                wake();
            }
            if len <= *offset {
                continue;
            }
            let Ok(mut f) = std::fs::File::open(&log) else { continue };
            let mut text = String::new();
            if f.seek(SeekFrom::Start(*offset)).is_err() || f.read_to_string(&mut text).is_err() {
                continue;
            }
            // Only whole lines; a line still being written is read next time.
            let Some(end) = text.rfind('\n') else { continue };
            *offset += end as u64 + 1;
            let mut any = false;
            for line in text[..end].lines() {
                let Some((who, what)) = line.split_once('\t') else { continue };
                if who == instance() {
                    continue;
                }
                if let Some((kind, file)) = what.split_once('/') {
                    if tx.send(Change::File(data.clone(), kind.to_owned(), file.to_owned())).is_err() {
                        return;
                    }
                    any = true;
                }
            }
            if any {
                wake();
            }
        }
    });
}

/// Make `folder` the top of a shared library: its data will live in `folder/.develop` (hidden),
/// where every computer that adds `folder` to its library reads and writes it.
pub fn make_shared(folder: &Path) -> Result<(), String> {
    if develop_engine::apart::on() {
        return Err(LEFT_ALONE.into());
    }
    let data = folder.join(SHARED_DIR);
    for sub in ["faces", "content", "people", "claims"] {
        std::fs::create_dir_all(data.join(sub)).map_err(|e| format!("Could not create {}: {e}", data.display()))?;
    }
    let text = format!("library\t{}\ncreated\t{}\t{}\n", new_id(), now(), computer());
    std::fs::write(data.join("library.tsv"), text).map_err(|e| format!("Could not write in {}: {e}", data.display()))?;
    hide(&data);
    Ok(())
}

/// Hidden on Windows too (a dot is enough on a Mac).
pub fn hide(data: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("attrib").arg("+h").arg(data).creation_flags(0x0800_0000).status();
    }
    let _ = data;
}

/// How long a computer's claim on a folder (reading its new photos) holds before others may
/// take over (it renews it while reading).
const CLAIM_SECONDS: u64 = 15 * 60;

/// Claim `folder` of a shared place for reading its new photos' faces and content, so two
/// computers never do the same work. False when another computer is at it (its claim is
/// recent): leave the folder to it; its results arrive through the change log.
pub fn claim(place: &Place, folder: &Path) -> bool {
    if !place.shared() {
        return true;
    }
    if place.left() {
        return false;
    }
    let file = place.data.join("claims").join(place.file_name(folder));
    if let Ok(text) = std::fs::read_to_string(&file) {
        let f: Vec<&str> = text.trim().split('\t').collect();
        if let [who, _, at] = f.as_slice() {
            if *who != instance() && now().saturating_sub(at.parse().unwrap_or(0)) < CLAIM_SECONDS {
                return false;
            }
        }
    }
    let _ = std::fs::create_dir_all(place.data.join("claims"));
    std::fs::write(&file, format!("{}\t{}\t{}\n", instance(), computer(), now())).is_ok()
}

/// Give up this computer's claims in a shared place (its reading is done).
pub fn release_claims(place: &Place) {
    let Ok(entries) = std::fs::read_dir(place.data.join("claims")) else { return };
    for e in entries.flatten() {
        if std::fs::read_to_string(e.path()).is_ok_and(|t| t.starts_with(instance())) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// The record a line of a data file is about, for merging: the folder line, a photo (`P`, `C`)
/// or one face of a photo (`F`).
fn record_id(line: &str) -> String {
    let f: Vec<&str> = line.splitn(4, '\t').collect();
    match f.as_slice() {
        ["folder", ..] => "folder".to_owned(),
        ["F", key, n, ..] => format!("F\t{key}\t{n}"),
        [kind, key, ..] => format!("{kind}\t{key}"),
        _ => line.to_owned(),
    }
}

/// Merge a data file changed by another computer since this one last read it: per record,
/// what only one side changed is taken from that side; where both changed the same record,
/// this computer's (newer: it is being saved now) wins. `base` is the text both started from.
pub fn merge(base: &str, mine: &str, theirs: &str) -> String {
    let index = |text: &str| -> (Vec<String>, HashMap<String, String>) {
        let mut order = Vec::new();
        let mut map = HashMap::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let id = record_id(line);
            if map.insert(id.clone(), line.to_owned()).is_none() {
                order.push(id);
            }
        }
        (order, map)
    };
    let (_, b) = index(base);
    let (mine_order, m) = index(mine);
    let (theirs_order, th) = index(theirs);
    let mut ids = mine_order;
    for id in theirs_order {
        if !m.contains_key(&id) {
            ids.push(id);
        }
    }
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        let (bb, mm, tt) = (b.get(&id), m.get(&id), th.get(&id));
        let pick = if mm == bb { tt } else { mm };
        if let Some(line) = pick {
            out.push(line.clone());
        }
    }
    // The folder line first, then the photos, then their faces: a face is only taken in once its
    // photo is known (sorted by letter alone, F came before P, and every face in a merged file
    // was lost when it was read).
    let rank = |line: &str| match line.split('\t').next() {
        Some("folder") => 0,
        Some("P") => 1,
        _ => 2,
    };
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.cmp(b)));
    let mut text = out.join("\n");
    text.push('\n');
    text
}

pub fn fnv(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    mix(&mut hash, text);
    hash
}

/// Add `text` to a running hash (for summaries of what a folder's file holds).
pub fn mix(hash: &mut u64, text: &str) {
    for byte in text.bytes().chain(std::iter::once(0xff)) {
        *hash = (*hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
}

pub const HASH_START: u64 = 0xcbf2_9ce4_8422_2325;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Numbers as text, compactly: half precision (plenty for fingerprints and CLIP numbers, which
/// are compared by angle), in base64. A third the size of plain hex floats.
pub fn pack(v: &[f32]) -> String {
    let bytes: Vec<u8> = v.iter().flat_map(|x| half::f16::from_f32(*x).to_le_bytes()).collect();
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The numbers `pack` wrote.
pub fn unpack(s: &str) -> Vec<f32> {
    let mut bytes = Vec::with_capacity(s.len() * 3 / 4);
    let mut n = 0u32;
    let mut have = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        n = n << 6 | v as u32;
        have += 6;
        if have >= 8 {
            have -= 8;
            bytes.push((n >> have & 0xff) as u8);
        }
    }
    bytes.chunks_exact(2).map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32()).collect()
}

/// The file name for a photo folder's data (local place; see `Place::file_name`).
pub fn folder_file(folder: &Path) -> String {
    let text = folder.display().to_string();
    let text = if cfg!(windows) { text.to_lowercase() } else { text };
    format!("{:016x}.tsv", fnv(&text))
}

/// A new unique id (for a person), 32 hex digits.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut out = String::new();
    for part in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(now());
        h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        h.write_u64(n);
        h.write_u64(part);
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// A file to write, planned by `Files::plan_folders` or `Files::plan_all`.
pub struct PlannedFile {
    pub name: String,
    hash: Option<u64>,
    pub body: String,
    /// What this copy last read or wrote of it (a hash, and in a shared place the text itself).
    known: Option<u64>,
    base: Option<String>,
}

/// What to write to one place and what to remove there.
pub struct Planned {
    dir: PathBuf,
    pub place: Place,
    kind: String,
    pub write: Vec<PlannedFile>,
    pub gone: Vec<(Option<u64>, String)>,
}

/// What `write_planned` did: files written (name, summary, the text written, which may hold
/// another computer's changes merged in) and files removed; and the merged texts, to be taken
/// into memory.
#[derive(Default)]
pub struct Written {
    pub wrote: Vec<(String, Option<u64>, String)>,
    pub removed: Vec<String>,
    pub merged: Vec<String>,
    /// Whole files (not per-folder) left as another computer wrote them, being newer there.
    pub kept: Vec<(String, String)>,
}

/// Write planned files: the slow half of saving, which reads and writes the disk (a network
/// share, often), so it needs nothing locked. A file in a shared place that another computer
/// changed since this copy last saw it is merged with it (per-folder files) or left alone.
pub fn write_planned(plan: Planned) -> Written {
    write_planned_with(plan, &|_, _| false)
}

/// `write_planned`, where a whole file another computer changed meanwhile is left as it is when
/// `theirs_newer(ours, theirs)`.
pub fn write_planned_with(plan: Planned, theirs_newer: &dyn Fn(&str, &str) -> bool) -> Written {
    let mut done = Written::default();
    if plan.place.left() {
        done.removed = plan.gone.into_iter().map(|(_, name)| name).collect();
        return done;
    }
    let _ = std::fs::create_dir_all(&plan.dir);
    let changed_on_disk = |name: &str, known: Option<u64>| -> Option<String> {
        let text = std::fs::read_to_string(plan.dir.join(name)).ok()?;
        (known != Some(fnv(&text))).then_some(text)
    };
    for f in plan.write {
        let mut body = f.body;
        if plan.place.shared() {
            if let Some(theirs) = changed_on_disk(&f.name, f.known) {
                if f.hash.is_some() {
                    body = merge(f.base.as_deref().unwrap_or(""), &body, &theirs);
                    done.merged.push(body.clone());
                } else if theirs_newer(&body, &theirs) {
                    done.kept.push((f.name, theirs));
                    continue;
                }
            }
        }
        crate::library::share_wait();
        let tmp = plan.dir.join(format!("{}.{}.tmp", f.name, instance()));
        if std::fs::write(&tmp, &body).is_ok() && std::fs::rename(&tmp, plan.dir.join(&f.name)).is_ok() {
            WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            note_change(&plan.place, &plan.kind, &f.name);
            done.wrote.push((f.name, f.hash, body));
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    for (known, name) in plan.gone {
        if !(plan.place.shared() && changed_on_disk(&name, known).is_some()) {
            let _ = std::fs::remove_file(plan.dir.join(&name));
            note_change(&plan.place, &plan.kind, &name);
        }
        done.removed.push(name);
    }
    done
}

/// One kind of data files (a subfolder of the library data): read them all, and write back only
/// those whose text changed, removing the ones no longer needed.
pub struct Files {
    dir: Option<PathBuf>,
    /// Where these files live, and what kind they are ("faces", "content", "people").
    pub place: Place,
    kind: String,
    /// The text last read or written for each file, by a hash of it.
    known: HashMap<String, u64>,
    /// In a shared place: that text itself, to merge another computer's changes against.
    base: HashMap<String, String>,
    /// For per-folder files: a summary of what each holds (see `save_folders`).
    summaries: HashMap<String, u64>,
}

/// What a copy knew of a place's files at one time.
pub struct Known {
    place: Place,
    dir: Option<PathBuf>,
    files: HashMap<String, u64>,
}

/// A file that is not as this copy knew it: its text now (None: it is gone).
pub struct Found {
    name: String,
    known: Option<u64>,
    text: Option<String>,
}

impl Found {
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// Which files (`only` these, or all) another computer changed since `known`. This reads the
/// disk, a network share often, so it is for a thread of its own with nothing locked.
pub fn changed_since(known: &Known, only: Option<&std::collections::BTreeSet<String>>) -> Vec<Found> {
    use rayon::prelude::*;
    let Some(dir) = &known.dir else { return Vec::new() };
    let names: std::collections::BTreeSet<String> = match only {
        Some(names) => names.clone(),
        None => {
            let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
            let there = entries.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".tsv"));
            there.chain(known.files.keys().cloned()).collect()
        }
    };
    let found: Vec<Found> = names
        .into_par_iter()
        .filter_map(|name| {
            let before = known.files.get(&name).copied();
            let text = match std::fs::read_to_string(dir.join(&name)) {
                Ok(text) if before == Some(fnv(&text)) => return None,
                Ok(text) => Some(text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && before.is_some() => None,
                Err(_) => return None,
            };
            Some(Found { name, known: before, text })
        })
        .collect();
    // (Files gone because the whole place is out of reach are not gone.)
    if known.place.left() {
        return Vec::new();
    }
    found
}

impl Files {
    pub fn new(kind: &str) -> Self {
        let place = Place { photos: None, data: root().unwrap_or_default() };
        Self::at(&place, kind)
    }

    /// The files of `kind` in each of `places`, going on with those of `had` for places kept (what
    /// they last read and wrote stays known: started afresh, each file would look changed by
    /// another computer, and be merged and written again).
    pub fn for_places(had: Vec<Self>, places: &[Place], kind: &str) -> Vec<Self> {
        let mut had: Vec<Option<Self>> = had.into_iter().map(Some).collect();
        places.iter().map(|pl| had.iter_mut().find(|f| f.as_ref().is_some_and(|f| f.place == *pl)).and_then(Option::take).unwrap_or_else(|| Self::at(pl, kind))).collect()
    }

    /// The files of `kind` in `place`.
    pub fn at(place: &Place, kind: &str) -> Self {
        let dir = (!place.data.as_os_str().is_empty()).then(|| place.data.join(kind));
        Self { dir, place: place.clone(), kind: kind.to_owned(), known: HashMap::new(), base: HashMap::new(), summaries: HashMap::new() }
    }

    /// What the per-folder files hold now, as just read (so the first save rewrites nothing).
    pub fn set_summaries(&mut self, summaries: &HashMap<PathBuf, u64>) {
        // Only for files that are really there (read or written by this copy): a folder whose
        // data has no file here yet (a library just shared) must be written.
        self.summaries = summaries.iter().map(|(f, h)| (self.place.file_name(f), *h)).filter(|(name, _)| self.known.contains_key(name)).collect();
    }

    fn remember(&mut self, name: &str, text: &str) {
        self.known.insert(name.to_owned(), fnv(text));
        if self.place.shared() {
            self.base.insert(name.to_owned(), text.to_owned());
        }
    }

    /// Whether `name` on disk is not what this copy last read or wrote (another computer
    /// changed it); then its text.
    pub fn changed_on_disk(&self, name: &str) -> Option<String> {
        let dir = self.dir.as_ref()?;
        let text = std::fs::read_to_string(dir.join(name)).ok()?;
        (self.known.get(name) != Some(&fnv(&text))).then_some(text)
    }

    /// What this copy knows of these files now (see `changed_since`).
    pub fn known(&self) -> Known {
        Known { place: self.place.clone(), dir: self.dir.clone(), files: self.known.clone() }
    }

    /// Take in a file found by `changed_since`: its text, or None for one that is gone. Nothing
    /// when this copy wrote it itself meanwhile.
    pub fn take(&mut self, found: Found) -> Option<Option<String>> {
        let Found { name, known, mut text } = found;
        if self.known.get(&name).copied() != known {
            text = Some(self.changed_on_disk(&name)?);
        }
        match &text {
            Some(t) => self.remember(&name, t),
            None => {
                self.known.remove(&name);
                self.base.remove(&name);
                self.summaries.remove(&name);
            }
        }
        Some(text)
    }

    /// Note what `folder`'s file holds now, if there is one here.
    pub fn set_summary(&mut self, folder: &Path, hash: u64) {
        let name = self.place.file_name(folder);
        if self.known.contains_key(&name) {
            self.summaries.insert(name, hash);
        }
    }

    /// Whether `folder` holds something not written yet.
    pub fn unsaved(&self, folder: &Path, hash: u64) -> bool {
        self.summaries.get(&self.place.file_name(folder)) != Some(&hash)
    }

    /// The first half of `save_folders`, with no reading or writing of files: what to write
    /// (built by `text` for the folders whose summary changed) and what to remove, each with what
    /// this copy last knew of it. `write_planned` does the rest, on any thread, and `take_written`
    /// takes its result in.
    pub fn plan_folders(&self, summaries: &HashMap<PathBuf, u64>, text: impl Fn(&Path) -> String) -> Option<Planned> {
        let dir = self.dir.clone()?;
        let mut wanted = std::collections::HashSet::new();
        let mut write = Vec::new();
        for (folder, hash) in summaries {
            let name = self.place.file_name(folder);
            wanted.insert(name.clone());
            if self.summaries.get(&name) == Some(hash) {
                continue;
            }
            let body = text(folder);
            write.push(PlannedFile { known: self.known.get(&name).copied(), base: self.base.get(&name).cloned(), name, hash: Some(*hash), body });
        }
        let mut gone: Vec<String> = self.summaries.keys().chain(self.known.keys()).filter(|n| !wanted.contains(*n)).cloned().collect();
        gone.sort();
        gone.dedup();
        let gone = gone.into_iter().map(|name| (self.known.get(&name).copied(), name)).collect();
        Some(Planned { dir, place: self.place.clone(), kind: self.kind.clone(), write, gone })
    }

    /// The first half of `write_all`, with no reading or writing of files.
    pub fn plan_all(&self, files: HashMap<String, String>) -> Option<Planned> {
        let dir = self.dir.clone()?;
        let gone = self.known.keys().filter(|n| !files.contains_key(*n)).map(|n| (self.known.get(n).copied(), n.clone())).collect();
        let write = files
            .into_iter()
            .filter(|(name, text)| self.known.get(name) != Some(&fnv(text)))
            .map(|(name, body)| PlannedFile { known: self.known.get(&name).copied(), base: None, name, hash: None, body })
            .collect();
        Some(Planned { dir, place: self.place.clone(), kind: self.kind.clone(), write, gone })
    }

    /// Take in what `write_planned` did with this place's files.
    pub fn take_written(&mut self, done: &Written) {
        for (name, text) in &done.kept {
            self.remember(name, text);
        }
        for (name, hash, body) in &done.wrote {
            if let Some(h) = hash {
                self.summaries.insert(name.clone(), *h);
            }
            self.remember(name, body);
        }
        for name in &done.removed {
            self.summaries.remove(name);
            self.known.remove(name);
            self.base.remove(name);
        }
    }

    /// Save per-folder files efficiently: `summaries` holds a cheap hash of what each folder's
    /// file should hold; only folders whose hash changed are built (by `text`) and written, and
    /// files of folders no longer there are removed. In a shared place, a file another computer
    /// changed meanwhile is merged with it, not overwritten: the merged texts are returned, to be
    /// taken into memory.
    pub fn save_folders(&mut self, summaries: &HashMap<PathBuf, u64>, text: impl Fn(&Path) -> String) -> Vec<String> {
        let mut merged = Vec::new();
        let Some(dir) = self.dir.clone() else { return merged };
        if self.place.left() {
            return merged;
        }
        let _ = std::fs::create_dir_all(&dir);
        let mut wanted = std::collections::HashSet::new();
        for (folder, hash) in summaries {
            crate::library::share_wait();
            let name = self.place.file_name(folder);
            wanted.insert(name.clone());
            if self.summaries.get(&name) == Some(hash) {
                continue;
            }
            let mut body = text(folder);
            if self.place.shared() {
                if let Some(theirs) = self.changed_on_disk(&name) {
                    body = merge(self.base.get(&name).map(String::as_str).unwrap_or(""), &body, &theirs);
                    merged.push(body.clone());
                }
            }
            let tmp = dir.join(format!("{name}.{}.tmp", instance()));
            if std::fs::write(&tmp, &body).is_ok() && std::fs::rename(&tmp, dir.join(&name)).is_ok() {
                self.summaries.insert(name.clone(), *hash);
                self.remember(&name, &body);
                WRITTEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                note_change(&self.place, &self.kind, &name);
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        }
        // Files here for folders whose data now lives elsewhere, or that are gone: removed.
        let mut gone: Vec<String> = self.summaries.keys().chain(self.known.keys()).filter(|n| !wanted.contains(*n)).cloned().collect();
        gone.sort();
        gone.dedup();
        for name in gone {
            // In a shared place, not if another computer has written it since.
            if !(self.place.shared() && self.changed_on_disk(&name).is_some()) {
                let _ = std::fs::remove_file(dir.join(&name));
                note_change(&self.place, &self.kind, &name);
            }
            self.summaries.remove(&name);
            self.known.remove(&name);
            self.base.remove(&name);
        }
        merged
    }

    /// Whether this kind has any files yet.
    pub fn exists(&self) -> bool {
        self.dir.as_ref().is_some_and(|d| d.is_dir())
    }

    /// Every file's text, by file name (read many at a time: over the network, one after
    /// another would be slow).
    pub fn read_all(&mut self) -> Vec<(String, String)> {
        use rayon::prelude::*;
        let Some(dir) = &self.dir else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "tsv")).collect();
        let out: Vec<(String, String)> = paths
            .par_iter()
            .filter_map(|path| Some((path.file_name()?.to_string_lossy().into_owned(), std::fs::read_to_string(path).ok()?)))
            .collect();
        for (name, text) in &out {
            self.remember(name, text);
        }
        out
    }
}


/// Whether `photo` is in one of the folders that could not be read this time.
pub fn unreachable(photo: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().any(|f| photo.starts_with(f))
}

/// Whether to forget a photo not found this time: not if its folder could not be read, and not
/// until it has been missing for `GRACE_DAYS`.
pub fn forget(photo: &Path, last_seen: u32, unreachable_folders: &[PathBuf], today: u32) -> bool {
    !unreachable(photo, unreachable_folders) && today.saturating_sub(last_seen) > GRACE_DAYS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_photos_are_kept_for_a_while_and_unreachable_ones_always() {
        let photo = Path::new("/nas/2025/a.arw");
        assert!(!forget(photo, 100, &[], 100 + GRACE_DAYS), "within the grace period");
        assert!(forget(photo, 100, &[], 101 + GRACE_DAYS), "after it");
        assert!(!forget(photo, 100, &[PathBuf::from("/nas")], 1000), "folder unreachable");
    }

    #[test]
    fn numbers_pack_small_and_come_back_close() {
        let v: Vec<f32> = (0..128).map(|i| ((i as f32) * 0.37).sin() * 0.2).collect();
        let s = pack(&v);
        assert_eq!(s.len(), 344, "256 bytes in base64");
        let back = unpack(&s);
        assert_eq!(back.len(), v.len());
        assert!(v.iter().zip(&back).all(|(a, b)| (a - b).abs() < 2e-4));
    }

    #[test]
    fn merging_keeps_both_computers_changes() {
        let base = "folder\t2025/01\nP\ta|1\ta.ARW\t100\nF\ta|1\t0\tbox\tprint\tP1\t\n";
        // Here: the face was moved to person P2. There: a new photo was read.
        let mine = "folder\t2025/01\nP\ta|1\ta.ARW\t100\nF\ta|1\t0\tbox\tprint\tP2\t\n";
        let theirs = "folder\t2025/01\nP\ta|1\ta.ARW\t100\nF\ta|1\t0\tbox\tprint\tP1\t\nP\tb|2\tb.ARW\t100\n";
        let m = merge(base, mine, theirs);
        assert!(m.contains("F\ta|1\t0\tbox\tprint\tP2"), "my change kept: {m}");
        assert!(m.contains("P\tb|2\tb.ARW"), "their new photo kept: {m}");
        assert!(m.starts_with("folder\t"));
        // They removed a photo I did not touch: it goes.
        let theirs2 = "folder\t2025/01\n";
        let m2 = merge(base, base, theirs2);
        assert!(!m2.contains("P\ta|1"), "{m2}");
    }

    #[test]
    fn shared_places_name_folders_the_same_on_every_computer() {
        let win = Place { photos: Some(PathBuf::from(r"\\server\Photos")), data: PathBuf::new() };
        let mac = Place { photos: Some(PathBuf::from("/Volumes/Photos")), data: PathBuf::new() };
        let a = PathBuf::from(r"\\server\Photos").join("2025").join("01");
        let b = PathBuf::from("/Volumes/Photos").join("2025").join("01");
        assert_eq!(win.written(&a), "2025/01");
        assert_eq!(mac.written(&b), "2025/01");
        assert_eq!(win.file_name(&a), mac.file_name(&b));
        assert_eq!(win.folder("2025/01"), a);
        assert!(win.holds(&a));
        assert!(!win.holds(Path::new(r"O:\Photo WIP")));
    }

    #[test]
    fn a_shared_library_that_moved_leaves_nothing_in_its_old_place() {
        let base = std::env::temp_dir().join(format!("develop-moved-{}", std::process::id()));
        let (old, new) = (base.join("Old"), base.join("New"));
        std::fs::create_dir_all(&old).unwrap();
        make_shared(&old).unwrap();
        let place = Place { data: old.join(SHARED_DIR), photos: Some(old.clone()) };
        let plan = |name: &str| Planned {
            dir: place.data.join("faces"),
            place: place.clone(),
            kind: "faces".into(),
            write: vec![PlannedFile { name: name.into(), body: "x\n".into(), hash: Some(1), known: None, base: None }],
            gone: vec![(None, "gone.tsv".into())],
        };
        // While it is there, it is written.
        assert_eq!(write_planned(plan("a.tsv")).wrote.len(), 1);
        std::fs::rename(&old, &new).unwrap();
        // Once it has moved: nothing is, and the files no longer needed are forgotten.
        let done = write_planned(plan("b.tsv"));
        assert!(done.wrote.is_empty());
        assert_eq!(done.removed, ["gone.tsv"]);
        assert!(!claim(&place, &old.join("City")));
        assert!(!old.exists());
        assert!(new.join(SHARED_DIR).join("faces").join("a.tsv").is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn ids_differ() {
        assert_ne!(new_id(), new_id());
        assert_eq!(new_id().len(), 32);
    }
}
