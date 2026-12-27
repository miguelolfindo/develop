//! Camera, lens and the time a photo was taken, read from the photo itself as Develop on a computer
//! and Develop server read them, so a photo on the phone goes by the same names and the same time
//! as the one on the server.

use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

use develop_core::phone_search::PhoneShot;
use develop_engine::files;

/// A photo's file, for the app to read parts of (raws hold these details in different places).
#[uniffi::export(with_foreign)]
pub trait PhotoFile: Send + Sync {
    /// The `length` bytes from `offset` on; fewer when the file ends before that, none past its end
    /// or when it can't be read. Must not throw.
    fn read(&self, offset: u64, length: u32) -> Vec<u8>;
}

/// See `PhonePhoto`, which takes both as they are.
#[derive(Clone, Debug, uniffi::Record)]
pub struct PhotoDetails {
    /// Empty where the photo doesn't say.
    pub shot: PhoneShot,
    /// None when the photo doesn't say: use what the phone knows.
    pub taken: Option<String>,
}

/// Read them from a photo of any kind Develop opens, by its file `name`. None when nothing of the
/// file could be read: try again another time. Reads some 256 KB of most photos, a few MB of some
/// raws, so call it off the main thread.
#[uniffi::export]
pub fn read_photo_details(file: Arc<dyn PhotoFile>, name: String) -> Option<PhotoDetails> {
    let mut reader = Reader { file, at: 0, start: 0, block: Vec::new() };
    if !reader.fill(BLOCK) {
        return None;
    }
    let ext = files::extension_of(std::path::Path::new(&name));
    // A damaged photo that trips the reader is one without details.
    let info = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| files::shot_of(&mut reader, &ext))).ok().flatten().unwrap_or_default();
    let text = |t: Option<String>| t.unwrap_or_default();
    Some(PhotoDetails { shot: PhoneShot { make: text(info.make), model: text(info.model), lens: text(info.lens_model) }, taken: info.date.and_then(files::real_date) })
}

/// What tells one picture from another, for `GalleryEdits`: the same for the same picture whatever is
/// noted beside it in the file (keywords, the place, a favourite) in a JPEG; of other kinds the whole file
/// counts. A JPEG that was turned by changing only its note about that is another picture. None when the
/// file can't be read whole. It reads all of the file, so call it off the main thread.
#[uniffi::export]
pub fn picture_print(file: Arc<dyn PhotoFile>, bytes: u64) -> Option<String> {
    let mut hash = Hash::default();
    let read = |from: u64| file.read(from, PIECE.min((bytes - from) as usize) as u32);
    let mut piece = read(0);
    if piece.starts_with(&[0xFF, 0xD8]) && bytes <= JPEG_MOST {
        let mut all = piece;
        while (all.len() as u64) < bytes {
            let more = read(all.len() as u64);
            if more.is_empty() {
                return None;
            }
            all.extend(more);
        }
        if picture_of_jpeg(&all, &mut hash) {
            let turned = files::exif_of_jpeg(&all).map(|i| i.orientation).filter(|o| (1..=8).contains(o)).unwrap_or(1);
            return Some(format!("j{turned}{hash}"));
        }
        hash = Hash::default();
        hash.add(&all);
        return Some(format!("w{hash}"));
    }
    let mut at = 0;
    while at < bytes {
        if piece.is_empty() {
            return None;
        }
        hash.add(&piece);
        at += piece.len() as u64;
        if at < bytes {
            piece = read(at);
        }
    }
    (bytes > 0).then(|| format!("w{hash}"))
}

const PIECE: usize = 4 << 20;
/// A JPEG is taken into memory whole; one bigger than this counts as a file of another kind.
const JPEG_MOST: u64 = 256 << 20;

/// Add what makes up the picture, up to its end: a phone may have put a second picture or a film
/// behind it. False when it isn't a whole JPEG.
fn picture_of_jpeg(b: &[u8], hash: &mut Hash) -> bool {
    let mut at = 2;
    loop {
        while b.get(at) == Some(&0xFF) && b.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        let (Some(0xFF), Some(&kind)) = (b.get(at), b.get(at + 1)) else { return false };
        if kind == 0xD9 {
            return true;
        }
        let Some(long) = b.get(at + 2..at + 4).map(|l| u16::from_be_bytes([l[0], l[1]]) as usize) else { return false };
        let mut end = at + 2 + long;
        if long < 2 || end > b.len() {
            return false;
        }
        if kind == 0xDA {
            // The picture's own data, to the next mark that isn't part of it.
            loop {
                let Some(next) = b[end..].iter().position(|&v| v == 0xFF).map(|n| end + n) else { return false };
                match b.get(next + 1) {
                    Some(0x00 | 0xD0..=0xD7) => end = next + 2,
                    Some(0xFF) => end = next + 1,
                    Some(_) => {
                        end = next;
                        break;
                    }
                    None => return false,
                }
            }
        }
        // Notes: what a camera or an app wrote beside the picture (but 0xEE says how its colours are kept).
        if !matches!(kind, 0xE0..=0xED | 0xEF | 0xFE) {
            hash.add(&b[at..end]);
        }
        at = end;
    }
}

/// 128 bits that differ for different pictures. (Not for keeping secrets.)
struct Hash {
    a: u64,
    b: u64,
    long: u64,
    rest: Vec<u8>,
}

impl Default for Hash {
    fn default() -> Self {
        Hash { a: 0xcbf2_9ce4_8422_2325, b: 0x9e37_79b9_7f4a_7c15, long: 0, rest: Vec::new() }
    }
}

impl Hash {
    fn word(&mut self, w: u64) {
        self.a = (self.a ^ w).wrapping_mul(0x9fb2_1c65_1e98_df25).rotate_left(29);
        self.b = (self.b.rotate_left(31) ^ w).wrapping_mul(0xd6e8_feb8_6659_fd93);
        self.b ^= self.b >> 32;
    }

    /// The same whatever pieces it comes in.
    fn add(&mut self, mut bytes: &[u8]) {
        self.long += bytes.len() as u64;
        if !self.rest.is_empty() {
            let n = (8 - self.rest.len()).min(bytes.len());
            self.rest.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.rest.len() < 8 {
                return;
            }
            let w = u64::from_le_bytes(self.rest[..].try_into().unwrap_or_default());
            self.rest.clear();
            self.word(w);
        }
        let words = bytes.chunks_exact(8);
        self.rest.extend_from_slice(words.remainder());
        for w in words {
            self.word(u64::from_le_bytes(w.try_into().unwrap_or_default()));
        }
    }
}

impl std::fmt::Display for Hash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut h = Hash { a: self.a, b: self.b, long: 0, rest: Vec::new() };
        let mut last = [0; 8];
        last[..self.rest.len()].copy_from_slice(&self.rest);
        h.word(u64::from_le_bytes(last));
        h.word(self.long);
        h.word(h.a ^ h.b);
        write!(f, "{:016x}{:016x}", h.a, h.b)
    }
}

/// Asking the app for a few bytes at a time would be slow.
const BLOCK: usize = 256 * 1024;

struct Reader {
    file: Arc<dyn PhotoFile>,
    at: u64,
    /// Where `block` starts in the file.
    start: u64,
    block: Vec<u8>,
}

impl Reader {
    /// Get the bytes from `at` on; false when there are none.
    fn fill(&mut self, length: usize) -> bool {
        self.start = self.at;
        self.block = self.file.read(self.at, length as u32);
        self.block.truncate(length);
        !self.block.is_empty()
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let inside = |r: &Reader| r.at.checked_sub(r.start).map(|n| n as usize).filter(|&n| n < r.block.len());
        let from = match inside(self) {
            Some(n) => n,
            None if buf.is_empty() || !self.fill(buf.len().clamp(BLOCK, 4 << 20)) => return Ok(0),
            None => 0,
        };
        let n = buf.len().min(self.block.len() - from);
        buf[..n].copy_from_slice(&self.block[from..from + n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(n) => self.at.checked_add_signed(n).ok_or(std::io::ErrorKind::InvalidInput)?,
            SeekFrom::End(_) => return Err(std::io::ErrorKind::Unsupported.into()),
        };
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Whole {
        bytes: Vec<u8>,
        /// As much as it gives at once.
        most: usize,
        given: AtomicUsize,
    }

    impl PhotoFile for Whole {
        fn read(&self, offset: u64, length: u32) -> Vec<u8> {
            let from = (offset as usize).min(self.bytes.len());
            let to = from.saturating_add((length as usize).min(self.most)).min(self.bytes.len());
            self.given.fetch_add(to - from, Ordering::Relaxed);
            self.bytes[from..to].to_vec()
        }
    }

    fn details(bytes: Vec<u8>, name: &str, most: usize) -> (Option<PhotoDetails>, usize) {
        let file = Arc::new(Whole { bytes, most, given: AtomicUsize::new(0) });
        let found = read_photo_details(file.clone(), name.into());
        let given = file.given.load(Ordering::Relaxed);
        (found, given)
    }

    fn print(bytes: &[u8], most: usize) -> Option<String> {
        picture_print(Arc::new(Whole { bytes: bytes.to_vec(), most, given: AtomicUsize::new(0) }), bytes.len() as u64)
    }

    #[test]
    fn a_print_is_the_pictures_not_the_notes() {
        let part = |kind: u8, data: &[u8]| [&[0xFF, kind][..], &(data.len() as u16 + 2).to_be_bytes(), data].concat();
        let jpeg = |notes: &[u8], picture: &[u8]| [&[0xFF, 0xD8][..], notes, &part(0xDB, &[1, 2, 3]), &part(0xDA, &[1]), picture, &[0xFF, 0xD9], b"a film"].concat();
        let picture = [5, 6, 0xFF, 0, 7, 0xFF, 0xD0, 8, 9, 10, 11, 12];
        let plain = print(&jpeg(&[], &picture), 1 << 20).unwrap();
        assert!(plain.starts_with("j1"));
        assert_eq!(print(&jpeg(&part(0xE1, b"keywords and a place"), &picture), 3).unwrap(), plain);
        assert_ne!(print(&jpeg(&[], &[5, 6, 0xFF, 0, 7, 0xFF, 0xD0, 8, 9, 10, 11, 13]), 1 << 20).unwrap(), plain);
        // Turned by its note.
        let exif = [&b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0"[..]].concat();
        assert_eq!(print(&jpeg(&part(0xE1, &exif), &picture), 1 << 20).unwrap(), plain.replacen("j1", "j6", 1));
        // Cut off, or another kind: the whole file, in any pieces.
        let other = b"not a jpeg, and longer than a word or two".to_vec();
        assert_eq!(print(&other, 5), print(&other, 1 << 20));
        assert!(print(&other, 5).unwrap().starts_with('w'));
        assert!(print(&jpeg(&[], &picture)[..20], 1 << 20).unwrap().starts_with('w'));
        assert!(print(&[], 5).is_none());
    }

    #[test]
    fn nothing_there_is_not_a_photo_without_details() {
        assert!(details(Vec::new(), "a.jpg", BLOCK).0.is_none());
        for name in ["a.jpg", "a.ARW", "a.cr3", "a.raf", "a.rw2", "a.heic", "a.png", "a"] {
            let d = details(b"II*\0 nonsense, and not very long".to_vec(), name, 5).0.unwrap();
            assert!(d.shot.make.is_empty() && d.taken.is_none(), "{name}");
        }
    }

    /// With DEVELOP_DETAILS_PHOTOS set to a folder: each photo in it (and in folders inside it) gives
    /// what it gives on the computer, in pieces too.
    #[test]
    fn real_photos_say_the_same_as_on_the_computer() {
        let Some(folder) = std::env::var_os("DEVELOP_DETAILS_PHOTOS") else { return };
        let (mut folders, mut n) = (vec![std::path::PathBuf::from(folder)], 0);
        while let Some(f) = folders.pop() {
            for path in std::fs::read_dir(f).unwrap().flatten().map(|e| e.path()) {
                if path.is_dir() {
                    folders.push(path);
                } else if files::is_supported(&path) {
                    let there = files::shot_info(&path).unwrap_or_default();
                    let bytes = std::fs::read(&path).unwrap();
                    let size = bytes.len();
                    let (d, given) = details(bytes.clone(), &path.to_string_lossy(), usize::MAX);
                    let d = d.unwrap();
                    println!("{}: {} | {} | {} | {:?}, {} of {} KB", files::extension_of(&path), d.shot.make, d.shot.model, d.shot.lens, d.taken, given / 1024, size / 1024);
                    let text = |t: Option<String>| t.unwrap_or_default();
                    assert_eq!((&d.shot.make, &d.shot.model, &d.shot.lens, &d.taken), (&text(there.make), &text(there.model), &text(there.lens_model), &there.date.and_then(files::real_date)), "{path:?}");
                    let pieces = details(bytes, &path.to_string_lossy(), 100_000).0.unwrap();
                    assert_eq!((pieces.shot.lens, pieces.taken), (d.shot.lens, d.taken), "{path:?}");
                    n += 1;
                }
            }
        }
        println!("{n} photos");
        assert!(n > 0);
    }
}
