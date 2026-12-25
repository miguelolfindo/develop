//! Pictures of photos this machine can't open, made by the computers that share the library.
//!
//! HEIC is opened by the system's own codec (see the engine's heic.rs), and not every system a
//! server runs on has one. Windows and Macs do: they are asked for a picture of each such photo,
//! which is kept here, and everything the server shows or looks at is made from it. Until there
//! is one, phones are told there is none and make their own (see `develop_core::thumbs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use develop_engine::library::Photo;
use develop_engine::{files, heic};

/// The long side of the pictures asked for: the largest a phone can ask of a thumbnail.
pub const SIDE: u32 = 1024;
/// The most a picture may weigh. (They are around 200 KB.)
pub const MOST_BYTES: usize = 4 << 20;
/// Photos asked for at a time.
const MOST_ASKED: usize = 50;
/// Photos one computer was asked for aren't asked of another for this long.
const LENT: Duration = Duration::from_secs(180);
/// Photos to try before this machine is taken to be unable to open any.
const TRIES: usize = 3;

pub struct FromComputers {
    dir: PathBuf,
    /// Those kept, by `id`.
    kept: Mutex<HashSet<u64>>,
    /// Those a computer couldn't make either (until a restart).
    cannot: Mutex<HashSet<u64>>,
    /// Which computer was asked for a photo last, and when.
    lent: Mutex<HashMap<u64, (String, Instant)>>,
    /// Whether this machine opens HEIC itself, once tried.
    own: Mutex<Option<bool>>,
}

/// A photo as it is now: a changed one needs a new picture.
fn id(rel: &str, size: u64, changed: u64) -> u64 {
    format!("{rel}|{size}|{changed}").bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// The numbers of a photo in the list: its size, and when it changed in seconds.
fn numbers(p: &Photo) -> (u64, u64) {
    (p.stamp.0, p.stamp.1 / 1000)
}

impl FromComputers {
    pub fn new(data: &Path) -> FromComputers {
        let dir = data.join("from-computers");
        let inside = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
        let kept = inside(&dir).iter().flat_map(|d| inside(d)).filter_map(|f| u64::from_str_radix(f.file_name()?.to_str()?.strip_suffix(".jpg")?, 16).ok()).collect();
        FromComputers { dir, kept: Mutex::new(kept), cannot: Mutex::default(), lent: Mutex::default(), own: Mutex::default() }
    }

    fn file(&self, id: u64) -> PathBuf {
        let name = format!("{id:016x}.jpg");
        self.dir.join(&name[..2]).join(name)
    }

    /// `files::preview` of the photo at `rel` in the library (`path` here), or from the picture a
    /// computer sent.
    pub fn preview(&self, rel: &str, path: &Path, side: u32) -> Option<image::RgbImage> {
        if heic::is_heic(path) {
            let m = std::fs::metadata(path).ok()?;
            let changed = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let id = id(rel, m.len(), changed);
            if self.kept.lock().unwrap().contains(&id) {
                if let Some(p) = std::fs::read(self.file(id)).ok().and_then(|b| image::load_from_memory_with_format(&b, image::ImageFormat::Jpeg).ok()) {
                    return Some(if p.width().max(p.height()) > side { p.thumbnail(side, side) } else { p }.to_rgb8());
                }
                // Gone or damaged: asked for again.
                self.kept.lock().unwrap().remove(&id);
            }
        }
        files::preview(path, side)
    }

    /// The photos (path, size, when changed) `computer` is asked for, by path after `after`, and
    /// whether there are more (see `own` first).
    pub fn ask(&self, photos: &HashMap<String, Photo>, after: &str, computer: &str) -> (Vec<(String, u64, u64)>, bool) {
        let all: Vec<(&String, &Photo, u64)> = photos.iter().filter(|(k, _)| heic::is_heic(Path::new(k))).map(|(k, p)| (k, p, id(k, numbers(p).0, numbers(p).1))).collect();
        self.tidy(&all);
        let (kept, cannot) = (self.kept.lock().unwrap(), self.cannot.lock().unwrap());
        let mut lent = self.lent.lock().unwrap();
        lent.retain(|_, (_, when)| when.elapsed() < LENT);
        let mut left: Vec<_> = all.into_iter().filter(|(k, _, id)| k.as_str() > after && !kept.contains(id) && !cannot.contains(id) && lent.get(id).is_none_or(|(who, _)| who == computer)).collect();
        left.sort_by(|a, b| a.0.cmp(b.0));
        let more = left.len() > MOST_ASKED;
        left.truncate(MOST_ASKED);
        for (_, _, id) in &left {
            lent.insert(*id, (computer.to_owned(), Instant::now()));
        }
        (left.into_iter().map(|(k, p, _)| (k.clone(), numbers(p).0, numbers(p).1)).collect(), more)
    }

    /// Whether this machine opens HEIC itself: tried once, on the first few (`some`).
    pub fn own(&self, some: impl FnOnce() -> Vec<PathBuf>) -> bool {
        let mut own = self.own.lock().unwrap();
        if own.is_none() {
            let some = some();
            if some.is_empty() {
                return true;
            }
            *own = Some(some.iter().any(|p| std::panic::catch_unwind(|| heic::decode(p).is_ok()).unwrap_or(false)));
        }
        own.unwrap()
    }

    /// The first few HEIC photos in the list, to try.
    pub fn first(photos: &HashMap<String, Photo>) -> Vec<String> {
        photos.keys().filter(|k| heic::is_heic(Path::new(k))).take(TRIES).cloned().collect()
    }

    /// Take in a picture a computer made of the photo; an empty one says it can't be made.
    pub fn take(&self, rel: &str, photo: &Photo, picture: &[u8]) -> Result<(), String> {
        let id = id(rel, numbers(photo).0, numbers(photo).1);
        self.lent.lock().unwrap().remove(&id);
        if picture.is_empty() {
            self.cannot.lock().unwrap().insert(id);
            return Ok(());
        }
        let size = image::ImageReader::with_format(std::io::Cursor::new(picture), image::ImageFormat::Jpeg).into_dimensions().map_err(|_| "not a JPEG")?;
        if picture.len() > MOST_BYTES || size.0.max(size.1) > SIDE {
            return Err("too big".into());
        }
        let file = self.file(id);
        let part = file.with_extension(format!("{:?}.part", std::thread::current().id()).replace(['(', ')'], ""));
        std::fs::create_dir_all(file.parent().unwrap()).and_then(|_| std::fs::write(&part, picture)).and_then(|_| std::fs::rename(&part, &file)).map_err(|e| format!("could not keep the picture: {e}"))?;
        self.kept.lock().unwrap().insert(id);
        Ok(())
    }

    /// Once many are of photos that are gone or changed, those go.
    fn tidy(&self, now: &[(&String, &Photo, u64)]) {
        let mut kept = self.kept.lock().unwrap();
        if kept.len() <= now.len() + now.len() / 3 + 50 {
            return;
        }
        let there: HashSet<u64> = now.iter().map(|p| p.2).collect();
        kept.retain(|id| there.contains(id) || std::fs::remove_file(self.file(*id)).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computers_picture_stands_in_for_the_photo() {
        let d = std::env::temp_dir().join(format!("develop-from-computers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("p")).unwrap();
        // (No system can open this one.)
        let path = d.join("p/a.HEIC");
        std::fs::write(&path, b"not really a heic").unwrap();
        let m = std::fs::metadata(&path).unwrap();
        let ms = m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let photo = Photo { stamp: (m.len(), ms, 0), ..Default::default() };
        let mut photos: HashMap<String, Photo> = ["p/a.HEIC", "p/b.heif", "p/c.jpg"].map(|n| (n.to_owned(), photo.clone())).into();
        let names = |a: (Vec<(String, u64, u64)>, bool)| a.0.into_iter().map(|p| p.0).collect::<Vec<_>>();

        let s = FromComputers::new(&d.join("data"));
        assert!(s.own(Vec::new), "none to try yet");
        assert!(!s.own(|| vec![path.clone()]));
        assert_eq!(names(s.ask(&photos, "", "A")), ["p/a.HEIC", "p/b.heif"]);
        assert!(names(s.ask(&photos, "", "B")).is_empty(), "A is at them");
        assert_eq!(names(s.ask(&photos, "p/a.HEIC", "A")), ["p/b.heif"]);
        assert!(s.preview("p/a.HEIC", &path, 200).is_none());

        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg).encode_image(&image::RgbImage::from_pixel(1024, 768, image::Rgb([200, 20, 20]))).unwrap();
        assert!(s.take("p/a.HEIC", &photo, b"<html>").is_err());
        s.take("p/a.HEIC", &photo, &jpeg).unwrap();
        s.take("p/b.heif", &photo, b"").unwrap();
        assert!(names(s.ask(&photos, "", "A")).is_empty());
        // Kept over a restart, unlike what couldn't be made.
        let s = FromComputers::new(&d.join("data"));
        assert_eq!(s.preview("p/a.HEIC", &path, 200).unwrap().dimensions(), (200, 150));
        assert_eq!(names(s.ask(&photos, "", "A")), ["p/b.heif"]);
        // The photo changed: its old picture isn't used, and a new one is asked for.
        photos.get_mut("p/a.HEIC").unwrap().stamp.0 += 1;
        std::fs::write(&path, b"not really a heic!").unwrap();
        assert!(s.preview("p/a.HEIC", &path, 200).is_none());
        assert_eq!(names(s.ask(&photos, "", "A")), ["p/a.HEIC", "p/b.heif"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
