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
