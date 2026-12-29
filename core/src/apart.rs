//! A copy of Develop for trying something out, kept apart from the real edits: it opens photos with
//! the edits they have, and everything it saves goes into a folder of its own. Nothing is written
//! beside the photos. Off unless the program turns it on when it starts.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static DIR: OnceLock<PathBuf> = OnceLock::new();

/// Keep everything in `dir` from now on.
pub fn set(dir: PathBuf) {
    let _ = DIR.set(dir);
}

/// The folder of its own, when this copy is kept apart.
pub fn dir() -> Option<&'static Path> {
    DIR.get().map(PathBuf::as_path)
}

pub fn on() -> bool {
    DIR.get().is_some()
}

/// Where the edit files of the photos in `photos` are kept.
pub fn edits_of(dir: &Path, photos: &Path) -> PathBuf {
    let folder = photos.to_string_lossy().replace('\\', "/").to_lowercase();
    let hash = folder.trim_end_matches('/').bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3));
    dir.join("edits").join(format!("{hash:016x}"))
}

/// The edit file kept in `dir` in place of `real` (beside a photo): a copy of that one the first
/// time it is asked for. `real` is only read.
pub fn edit_file(dir: &Path, real: &Path) -> PathBuf {
    let (Some(photos), Some(name)) = (real.parent(), real.file_name()) else { return dir.join("edits").join("unnamed") };
    let folder = edits_of(dir, photos);
    let own = folder.join(name);
    if !own.exists() {
        if let Ok(bytes) = std::fs::read(real) {
            let _ = std::fs::create_dir_all(&folder).and_then(|_| std::fs::write(&own, bytes));
        }
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photos_edit_is_copied_once_and_the_real_one_left_alone() {
        let top = std::env::temp_dir().join(format!("develop-apart-{}", std::process::id()));
        let (photos, own) = (top.join("photos"), top.join("own"));
        std::fs::create_dir_all(&photos).unwrap();
        let real = photos.join("a.ARW.dvlp");
        std::fs::write(&real, "first").unwrap();
        let kept = edit_file(&own, &real);
        assert!(kept.starts_with(&own));
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "first");
        std::fs::write(&kept, "changed").unwrap();
        assert_eq!(std::fs::read_to_string(edit_file(&own, &real)).unwrap(), "changed");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "first");
        // A photo without an edit gets no file.
        assert!(!edit_file(&own, &photos.join("b.ARW.dvlp")).exists());
        std::fs::remove_dir_all(&top).unwrap();
    }
}
