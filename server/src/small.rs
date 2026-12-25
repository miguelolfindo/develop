//! Small thumbnails for the apps' grids, a screenful in one answer (`POST /v1/thumbs`).
//!
//! Each folder's thumbnails are kept in one file (see `develop_engine::thumbs`) in the data
//! folder: reading a screenful from one file takes a hard disk one move, against one for every
//! photo. They are made from the preview the camera put in the photo, when an app asks for them
//! and along with a photo's working copy. An answer never waits longer than the app says: what
//! isn't made yet comes marked "ask again", so a slow server and a slow link both show what
//! there is at once.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use develop_engine::thumbs::{self, ThumbnailState};

/// Starting values for the long side in pixels and the JPEG quality (`--thumb-size`,
/// `--thumb-quality`).
pub const SIZE: u32 = 200;
pub const QUALITY: u8 = 60;
/// Photos in one request.
pub const MOST_ASKED: usize = 500;
/// Photos of one folder list that can carry a tiny preview.
pub const MOST_TINY: usize = 200;
/// The long side of a tiny preview, in pixels.
const TINY: u32 = 6;
/// The longest an answer waits, whatever the app says.
const LONGEST_WAIT: Duration = Duration::from_secs(20);
/// Thumbnails waiting to be made; the ones asked for longest ago are dropped beyond this.
const MOST_WAITING: usize = 20_000;
/// Folders whose list of thumbnails is kept in memory.
const FOLDERS_OPEN: usize = 32;
/// A file is written anew once this share of it is thumbnails that have been replaced.
const REPLACED_SHARE: f64 = 0.3;

/// One folder's file.
struct Pack {
    file: PathBuf,
    /// By file name: the photo's stamp, where the picture is and its length.
    index: HashMap<String, (u64, u64, u32)>,
    /// Length of the file, and how much of it is in use.
    len: u64,
    used: u64,
}

impl Pack {
    fn open(file: PathBuf) -> Pack {
        let mut pack = Pack { file, index: HashMap::new(), len: 0, used: 0 };
        let Ok(bytes) = std::fs::read(&pack.file) else { return pack };
        // Not readable (damaged from its first bytes, or a newer format): started anew.
        let Some((records, whole)) = thumbs::read(&bytes) else { return pack };
        for r in records {
            pack.index.insert(r.name.to_owned(), (r.stamp, r.at as u64, r.picture.len() as u32));
        }
        pack.len = whole as u64;
        pack.used = pack.index.values().map(|v| v.2 as u64).sum();
        pack
    }

    fn get(&self, wanted: &[(usize, String, u64)]) -> Vec<(usize, Vec<u8>)> {
        let mut found: Vec<(usize, u64, u32)> = wanted.iter().filter_map(|(i, name, stamp)| self.index.get(name).filter(|e| e.0 == *stamp).map(|e| (*i, e.1, e.2))).collect();
        // In the order they lie in the file, so the disk reads forward.
        found.sort_by_key(|f| f.1);
        let Ok(mut file) = std::fs::File::open(&self.file) else { return Vec::new() };
        found
            .into_iter()
            .filter_map(|(i, at, len)| {
                let mut b = vec![0; len as usize];
                file.seek(SeekFrom::Start(at)).ok()?;
                file.read_exact(&mut b).ok()?;
                Some((i, b))
            })
            .collect()
    }

    fn put(&mut self, name: &str, stamp: u64, picture: &[u8], still_there: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
        if self.len > 0 && self.len - self.used.min(self.len) > 64 * 1024 + (self.len as f64 * REPLACED_SHARE) as u64 {
            self.tidy(still_there)?;
        }
        let mut out = if self.len == 0 { thumbs::MAGIC.to_vec() } else { Vec::new() };
        if !thumbs::put(&mut out, ThumbnailState::Ready, stamp, name, picture) {
            return Err(std::io::ErrorKind::InvalidInput.into());
        }
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::File::options().create(true).write(true).truncate(false).open(&self.file)?;
        // Whatever was cut short at the end goes.
        file.set_len(self.len)?;
        file.seek(SeekFrom::End(0))?;
        file.write_all(&out)?;
        self.len += out.len() as u64;
        self.used += picture.len() as u64;
        if let Some(old) = self.index.insert(name.to_owned(), (stamp, self.len - picture.len() as u64, picture.len() as u32)) {
            self.used -= old.2 as u64;
        }
        Ok(())
    }

    /// Write the file anew with only the thumbnails in use, of photos still in the folder.
    fn tidy(&mut self, still_there: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
        let bytes = std::fs::read(&self.file)?;
        let mut out = thumbs::MAGIC.to_vec();
        for (name, (stamp, at, len)) in &self.index {
            if let Some(picture) = bytes.get(*at as usize..*at as usize + *len as usize).filter(|_| still_there(name)) {
                thumbs::put(&mut out, ThumbnailState::Ready, *stamp, name, picture);
            }
        }
        let temp = self.file.with_extension("part");
        std::fs::write(&temp, &out)?;
        std::fs::rename(&temp, &self.file)?;
        *self = Pack::open(self.file.clone());
        Ok(())
    }
}

#[derive(Default)]
struct Waiting {
    /// Made from the front: what was asked for last comes first.
    jobs: VecDeque<String>,
    making: HashSet<String>,
    /// Photos no thumbnail could be made of, at the stamp it was tried at (until a restart).
    failed: HashMap<String, u64>,
}

pub struct Small {
    dir: PathBuf,
    size: u32,
    quality: u8,
    packs: Mutex<HashMap<String, (Arc<Mutex<Pack>>, Instant)>>,
    waiting: Mutex<Waiting>,
    /// Woken when there is something to make, and when something was made.
    more: Condvar,
    made: Condvar,
    /// Tiny previews made since the server started, by path, with the photo's stamp.
    tiny: Mutex<HashMap<String, (u64, String)>>,
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// The folder and file name of a path in the library.
fn split(rel: &str) -> (&str, &str) {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

impl Small {
    pub fn new(data: &Path, size: Option<u32>, quality: Option<u8>) -> Small {
        Small {
            dir: data.join("small-thumbs"),
            size: size.unwrap_or(SIZE).clamp(64, 1024),
            quality: quality.unwrap_or(QUALITY).clamp(20, 95),
            packs: Mutex::default(),
            waiting: Mutex::default(),
            more: Condvar::new(),
            made: Condvar::new(),
            tiny: Mutex::default(),
        }
    }

    /// Changes when the photo does (its size or date), or the thumbnails' own settings.
    fn stamp(&self, path: &Path) -> Option<u64> {
        let m = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
        let modified = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis());
        Some(fnv(&format!("{}|{modified}|{}|{}", m.len(), self.size, self.quality)))
    }

    fn pack(&self, folder: &str) -> Arc<Mutex<Pack>> {
        let mut packs = self.packs.lock().unwrap();
        if let Some((p, used)) = packs.get_mut(folder) {
            *used = Instant::now();
            return p.clone();
        }
        // Only folders nobody holds now: a second copy of one in use would write over the first.
        while packs.len() >= FOLDERS_OPEN {
            let Some(oldest) = packs.iter().filter(|(_, (p, _))| Arc::strong_count(p) == 1).min_by_key(|(_, (_, used))| *used).map(|(f, _)| f.clone()) else { break };
            packs.remove(&oldest);
        }
        let hash = format!("{:016x}", fnv(folder));
        let pack = Arc::new(Mutex::new(Pack::open(self.dir.join(&hash[..2]).join(format!("{hash}.dvth")))));
        packs.insert(folder.to_owned(), (pack.clone(), Instant::now()));
        pack
    }

    /// The thumbnails of `asked` (the photo as asked for; its path in the library and where it is
    /// here, or None when there is no such photo), waiting at most `wait` for those not made yet.
    pub fn answer(&self, asked: &[(String, Option<(String, PathBuf)>)], wait: Duration) -> Vec<u8> {
        let until = Instant::now() + wait.min(LONGEST_WAIT);
        let mut pictures: Vec<Option<Vec<u8>>> = vec![None; asked.len()];
        // By folder: what is still to be found (place in the answer, file name, stamp).
        let mut left: HashMap<&str, Vec<(usize, String, u64)>> = HashMap::new();
        let mut none: HashSet<usize> = HashSet::new();
        for (i, (_, photo)) in asked.iter().enumerate() {
            match photo.as_ref().and_then(|(rel, path)| Some((rel, self.stamp(path)?))) {
                Some((rel, stamp)) => {
                    let (folder, name) = split(rel);
                    left.entry(folder).or_default().push((i, name.to_owned(), stamp));
                }
                None => {
                    none.insert(i);
                }
            }
        }
        let mut queued = false;
        loop {
            for (folder, photos) in &mut left {
                let pack = self.pack(folder);
                let found = pack.lock().unwrap().get(photos);
                for (i, b) in found {
                    pictures[i] = Some(b);
                }
                photos.retain(|p| pictures[p.0].is_none());
            }
            let rel = |i: usize| asked[i].1.as_ref().map_or("", |p| p.0.as_str());
            let mut w = self.waiting.lock().unwrap();
            for photos in left.values_mut() {
                photos.retain(|(i, _, stamp)| {
                    let failed = w.failed.get(rel(*i)) == Some(stamp);
                    if failed {
                        none.insert(*i);
                    }
                    !failed
                });
            }
            let mut missing: Vec<usize> = left.values().flatten().map(|p| p.0).collect();
            if missing.is_empty() {
                break;
            }
            missing.sort_unstable();
            if !queued {
                queued = true;
                let these: HashSet<&str> = missing.iter().map(|&i| rel(i)).collect();
                w.jobs.retain(|j| !these.contains(j.as_str()));
                for &i in missing.iter().rev() {
                    if !w.making.contains(rel(i)) {
                        w.jobs.push_front(rel(i).to_owned());
                    }
                }
                w.jobs.truncate(MOST_WAITING);
                self.more.notify_all();
            }
            // Until one of these has been made (or can't be).
            let mut waiting = missing.len();
            while waiting == missing.len() {
                let now = Instant::now();
                if now >= until {
                    break;
                }
                w = self.made.wait_timeout(w, until - now).unwrap().0;
                let pending: HashSet<&str> = w.jobs.iter().map(String::as_str).collect();
                waiting = missing.iter().filter(|&&i| pending.contains(rel(i)) || w.making.contains(rel(i))).count();
            }
            if waiting == missing.len() {
                break;
            }
        }
        let mut out = thumbs::MAGIC.to_vec();
        for (i, (name, _)) in asked.iter().enumerate() {
            match &pictures[i] {
                Some(b) => thumbs::put(&mut out, ThumbnailState::Ready, 0, name, b),
                None if none.contains(&i) => thumbs::put(&mut out, ThumbnailState::Unavailable, 0, name, b""),
                None => thumbs::put(&mut out, ThumbnailState::Later, 0, name, b""),
            };
        }
        out
    }

    /// Tiny previews of these photos of one folder, where a small thumbnail is made: "6x4:" and the
    /// pixels, row by row, as red, green, blue in hexadecimal. None for the others; none is made
    /// for this, so a folder's list isn't kept waiting.
    pub fn tiny(&self, folder: &str, at: &Path, names: &[String]) -> Vec<Option<String>> {
        let rel = |n: &str| if folder.is_empty() { n.to_owned() } else { format!("{folder}/{n}") };
        let mut out = vec![None; names.len()];
        let mut left = Vec::new();
        {
            let kept = self.tiny.lock().unwrap();
            for (i, name) in names.iter().enumerate() {
                let Some(stamp) = self.stamp(&at.join(name)) else { continue };
                match kept.get(&rel(name)).filter(|k| k.0 == stamp) {
                    Some(k) => out[i] = Some(k.1.clone()),
                    None => left.push((i, name.clone(), stamp)),
                }
            }
        }
        if left.is_empty() {
            return out;
        }
        let pack = self.pack(folder);
        let found = pack.lock().unwrap().get(&left);
        let made: Vec<(usize, String)> = found.into_iter().filter_map(|(i, b)| Some((i, tiny_of(&b)?))).collect();
        let mut kept = self.tiny.lock().unwrap();
        if kept.len() > MOST_WAITING {
            kept.clear();
        }
        for (i, text) in made {
            if let Some((_, name, stamp)) = left.iter().find(|l| l.0 == i) {
                kept.insert(rel(name), (*stamp, text.clone()));
            }
            out[i] = Some(text);
        }
        out
    }

    /// A photo whose thumbnail will be wanted (its working copy was just made): made after
    /// everything an app is waiting for.
    pub fn soon(&self, rel: &str) {
        let rel = rel.trim_matches(['/', '\\']).replace('\\', "/");
        let mut w = self.waiting.lock().unwrap();
        if w.jobs.len() < MOST_WAITING && !w.jobs.contains(&rel) {
            w.jobs.push_back(rel);
            self.more.notify_one();
        }
    }

    /// A photo whose thumbnail couldn't be made can be opened now (see from_computers.rs).
    pub fn again(&self, rel: &str) {
        self.waiting.lock().unwrap().failed.remove(rel);
        self.soon(rel);
    }

    /// Make thumbnails for as long as the server runs. `real`: where a photo is on this machine;
    /// `preview`: a picture of it at most so many pixels on its long side.
    pub fn work(&self, real: &dyn Fn(&str) -> Option<PathBuf>, preview: &dyn Fn(&str, &Path, u32) -> Option<image::RgbImage>) {
        loop {
            let rel = {
                let mut w = self.waiting.lock().unwrap();
                loop {
                    if let Some(rel) = w.jobs.pop_front() {
                        w.making.insert(rel.clone());
                        break rel;
                    }
                    w = self.more.wait(w).unwrap();
                }
            };
            // A photo that makes the decoder panic is one no thumbnail can be made of.
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.make(&rel, real, preview))).unwrap_or(real(&rel).and_then(|p| self.stamp(&p)));
            let mut w = self.waiting.lock().unwrap();
            w.making.remove(&rel);
            if let Some(stamp) = failed {
                w.failed.insert(rel, stamp);
            }
            self.made.notify_all();
        }
    }

    /// Make one, unless it is there. The photo's stamp when it can't be made.
    fn make(&self, rel: &str, real: &dyn Fn(&str) -> Option<PathBuf>, preview: &dyn Fn(&str, &Path, u32) -> Option<image::RgbImage>) -> Option<u64> {
        let path = real(rel)?;
        let stamp = self.stamp(&path)?;
        let (folder, name) = split(rel);
        let pack = self.pack(folder);
        if pack.lock().unwrap().index.get(name).is_some_and(|e| e.0 == stamp) {
            return None;
        }
        let Some(picture) = preview(rel, &path, self.size) else { return Some(stamp) };
        let mut jpeg = Vec::new();
        if image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, self.quality).encode_image(&picture).is_err() {
            return Some(stamp);
        }
        let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
        let written = pack.lock().unwrap().put(name, stamp, &jpeg, &|n| dir.join(n).is_file());
        if let Err(e) = written {
            eprintln!("could not keep the thumbnail of {rel}: {e}");
            return Some(stamp);
        }
        None
    }
}

fn tiny_of(jpeg: &[u8]) -> Option<String> {
    let picture = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?.to_rgb8();
    let (w, h) = picture.dimensions();
    let side = |a: u32| ((a * TINY + w.max(h) / 2) / w.max(h)).max(1);
    let (tw, th) = (side(w), side(h));
    let small = image::imageops::resize(&picture, tw, th, image::imageops::FilterType::Triangle);
    Some(small.as_raw().iter().fold(format!("{tw}x{th}:"), |s, b| s + &format!("{b:02x}")))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tiny_preview_keeps_shape_and_colour() {
        let mut jpeg = Vec::new();
        let red = image::RgbImage::from_pixel(200, 133, image::Rgb([200, 20, 20]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&red).unwrap();
        let t = tiny_of(&jpeg).unwrap();
        assert!(t.starts_with("6x4:c") && t.len() == 4 + 6 * 4 * 6, "{t}");
        assert_eq!(tiny_of(b"not a picture"), None);
    }

    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("develop-small-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("photos")).unwrap();
        d
    }

    fn photo(path: &Path, shade: u8) {
        image::RgbImage::from_pixel(600, 400, image::Rgb([shade; 3])).save(path).unwrap();
    }

    /// A server's thumbnails with one thread making them.
    fn start(d: &Path) -> Arc<Small> {
        let s = Arc::new(Small::new(&d.join("data"), None, None));
        let (t, root) = (s.clone(), d.join("photos"));
        std::thread::spawn(move || t.work(&|rel| Some(root.join(rel)), &|_, path, side| develop_engine::files::preview(path, side)));
        s
    }

    fn ask(s: &Small, d: &Path, names: &[&str], wait: u64) -> Vec<(ThumbnailState, Vec<u8>)> {
        let asked: Vec<_> = names.iter().map(|n| (n.to_string(), Some((n.to_string(), d.join("photos").join(n))))).collect();
        let answer = s.answer(&asked, Duration::from_millis(wait));
        let (records, _) = thumbs::read(&answer).unwrap();
        assert_eq!(records.iter().map(|r| r.name).collect::<Vec<_>>(), names, "every photo, in the order asked");
        records.iter().map(|r| (r.state, r.picture.to_vec())).collect()
    }

    #[test]
    fn a_screenful_is_made_kept_and_follows_the_photos() {
        let d = folder("follow");
        for (n, shade) in [("a.jpg", 40), ("b.jpg", 200)] {
            photo(&d.join("photos").join(n), shade);
        }
        std::fs::write(d.join("photos/broken.jpg"), b"not a picture").unwrap();
        let s = start(&d);
        let names = ["a.jpg", "broken.jpg", "b.jpg", "gone.jpg"];
        let first = ask(&s, &d, &names, 10_000);
        assert_eq!(first.iter().map(|r| r.0).collect::<Vec<_>>(), [ThumbnailState::Ready, ThumbnailState::Unavailable, ThumbnailState::Ready, ThumbnailState::Unavailable]);
        let small = image::load_from_memory(&first[0].1).unwrap();
        assert_eq!((small.width(), small.height()), (200, 133));
        // Kept: another server on the same data folder has them without making any.
        let again = Small::new(&d.join("data"), None, None);
        assert_eq!(ask(&again, &d, &["a.jpg", "b.jpg"], 0), [first[0].clone(), first[2].clone()]);
        // A changed photo is never answered with its old thumbnail.
        photo(&d.join("photos/a.jpg"), 250);
        std::fs::File::options().write(true).open(d.join("photos/a.jpg")).unwrap().set_modified(std::time::SystemTime::now() + Duration::from_secs(5)).unwrap();
        assert_eq!(ask(&again, &d, &["a.jpg"], 0)[0].0, ThumbnailState::Later);
        let new = ask(&s, &d, &["a.jpg"], 10_000);
        assert!(new[0].0 == ThumbnailState::Ready && new[0].1 != first[0].1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_cut_short_is_mended_and_replaced_ones_are_cleared_out() {
        let d = folder("pack");
        let file = d.join("x.dvth");
        let mut p = Pack::open(file.clone());
        let there = |_: &str| true;
        p.put("a", 1, &[1; 3000], &there).unwrap();
        p.put("b", 1, &[2; 3000], &there).unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_len(p.len - 10).unwrap();
        let mut p = Pack::open(file.clone());
        assert_eq!(p.index.len(), 1);
        p.put("c", 1, &[3; 3000], &there).unwrap();
        for i in 2..200 {
            p.put("a", i, &[i as u8; 3000], &|n| n != "c").unwrap();
        }
        assert!(p.len < 250_000, "{}", p.len);
        let p = Pack::open(file);
        assert_eq!(p.get(&[(0, "a".into(), 199), (1, "a".into(), 198), (2, "c".into(), 1)]), [(0, vec![199; 3000])]);
        let _ = std::fs::remove_dir_all(&d);
    }
}
