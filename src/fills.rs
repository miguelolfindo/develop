//! Where the pictures that fill removed places are kept here: in the hidden folder at the top of the
//! library the photo is in, so every computer and the server have them, and in the settings folder
//! for a photo in no library or in one that can't be written. (How one is found and kept in a
//! folder is the engine's, see its `remove`.)

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use develop_engine::apart;
use develop_engine::remove::{self, Fill};

/// The folder for those that are in no library.
fn own() -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join("fills"))
}

/// The hidden folder for this photo's fills in its library: with a library folder inside another,
/// the outer one's.
fn library_folder(photo: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    let holds = |f: &&PathBuf| crate::mover::relocated(photo, f, Path::new("")).is_some();
    folders.iter().filter(holds).min_by_key(|f| f.components().count()).map(|f| f.join(remove::FOLDER))
}

fn keep_in_library(photo: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    if apart::on() {
        return Err(crate::store::LEFT_ALONE.into());
    }
    let folder = library_folder(photo, &crate::library::folder_list()).ok_or("The photo is in no library.")?;
    let new = !folder.exists();
    remove::keep(&folder, name, bytes)?;
    if new {
        crate::store::hide(&folder);
    }
    Ok(())
}

/// Keep a fill of `photo`. Not for the window's thread, as the others here: the library may be on
/// another computer.
pub fn keep(photo: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    keep_in_library(photo, name, bytes).or_else(|_| remove::keep(&own().ok_or("Develop has no folder to keep it in.")?, name, bytes))
}

/// The fill `name` of `photo`: from its library, from this computer, or from the server. One that
/// wasn't in the library is put there. None: it has to be made again.
pub fn find(photo: &Path, name: &str) -> Option<Fill> {
    let read = |file: PathBuf| std::fs::read(file).ok().and_then(|b| Fill::from_bytes(&b));
    if let Some(fill) = remove::in_library(photo, name, None).and_then(read) {
        return Some(fill);
    }
    if !develop_engine::removals::is_name(name) {
        return None;
    }
    let here = own().and_then(|f| std::fs::read(remove::file(&f, name)).ok());
    let (bytes, fill) = here
        .and_then(|b| Fill::from_bytes(&b).map(|f| (b, f)))
        .or_else(|| crate::phone_helper::fill(photo, name).and_then(|b| Fill::from_bytes(&b).map(|f| (b, f))))?;
    let _ = keep(photo, name, &bytes);
    Some(fill)
}

/// The hidden folders of these library folders, each with the folder it is in.
fn hidden_folders(folders: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut out: Vec<(PathBuf, PathBuf)> = folders.iter().filter_map(|f| library_folder(f, folders)).filter_map(|h| Some((h.clone(), h.parent()?.to_path_buf()))).collect();
    out.sort();
    out.dedup();
    out
}

/// Delete the fills nothing uses any more from the libraries' hidden folders, now and then, while
/// Develop is open (see the engine's `leftover`). Those in the settings folder stay: their photos
/// can be anywhere.
pub fn clear_now_and_then() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    if apart::on() {
        return;
    }
    STARTED.call_once(|| {
        let work = || {
            // Not while Develop is starting.
            std::thread::sleep(Duration::from_secs(5 * 60));
            loop {
                for (hidden, top) in hidden_folders(&crate::library::folder_list()) {
                    if !hidden.is_dir() {
                        continue;
                    }
                    let started = Instant::now();
                    if let Ok(gone @ 1..) = develop_engine::leftover::clear(&hidden, &top, crate::store::now()) {
                        crate::timing(&format!("{gone} unused fills deleted from {}", hidden.display()), started);
                    }
                }
                std::thread::sleep(Duration::from_secs(6 * 3600));
            }
        };
        let _ = std::thread::Builder::new().name("unused fills".into()).spawn(work);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fill_goes_to_the_outer_library_folder() {
        let top = std::env::temp_dir().join("Photos");
        let folders = [top.join("2025"), top.clone(), top.with_file_name("Phot")];
        assert_eq!(library_folder(&top.join("2025").join("07").join("a.ARW"), &folders), Some(top.join(remove::FOLDER)));
        assert_eq!(library_folder(&top.join("2025").join("a.ARW"), &folders[..1]), Some(top.join("2025").join(remove::FOLDER)));
        assert_eq!(library_folder(&top.with_file_name("Other").join("a.ARW"), &folders), None);
        assert_eq!(hidden_folders(&folders[..2]), [(top.join(remove::FOLDER), top.clone())], "one folder, looked through whole");
    }
}
