//! Where the faces set aside are noted (see develop-core's strangers.rs): this computer's notes
//! are all in a file of its own settings, and each shared library has a copy of those about its
//! photos, one file for each computer. A copy that couldn't be written is made up for at the
//! next start.

use std::path::{Path, PathBuf};

pub use develop_engine::strangers::{FaceId, Marks};

use crate::store::Place;

/// The kind of these files, as a folder in a place and in its change log.
pub const KIND: &str = "strangers";

/// This computer's file.
fn file_name() -> String {
    format!("{:016x}.tsv", crate::store::fnv(&crate::store::computer()))
}

fn millis() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What the files of a place say.
pub fn read(data: &Path) -> Marks {
    let mut marks = Marks::default();
    for file in std::fs::read_dir(data.join(KIND)).into_iter().flatten().flatten() {
        if let Ok(text) = std::fs::read_to_string(file.path()) {
            marks.read(&text);
        }
    }
    marks
}

fn append(place: &Place, text: &str) -> bool {
    use std::io::Write;
    if text.is_empty() || place.left() || develop_engine::apart::on() && place.shared() {
        return false;
    }
    let folder = place.data.join(KIND);
    let _ = std::fs::create_dir_all(&folder);
    let written = std::fs::OpenOptions::new().create(true).append(true).open(folder.join(file_name())).and_then(|mut f| f.write_all(text.as_bytes()));
    if written.is_ok() {
        crate::store::note_change(place, KIND, &file_name());
    }
    written.is_ok()
}

/// Everything set aside, and the places it is noted in.
#[derive(Default)]
pub struct Strangers {
    marks: Marks,
    places: Vec<Place>,
    /// Goes up with every change.
    pub version: u64,
}

impl Strangers {
    /// Read what every place says. `photo_of`: where a photo with a key is. Lines of this
    /// computer that a shared library lacks are written there (in the background).
    pub fn load(places: Vec<Place>, photo_of: impl Fn(&str) -> Option<PathBuf>) -> Self {
        let read_here: Vec<Marks> = places.iter().map(|p| read(&p.data)).collect();
        let mut marks = Marks::default();
        read_here.iter().for_each(|m| marks.merge(m.clone()));
        if let Some(own) = read_here.first() {
            let mut lacking = vec![String::new(); places.len()];
            for face in own.faces() {
                let Some(i) = photo_of(&face.0).and_then(|p| Some(crate::store::place_of(&places, p.parent()?))).filter(|&i| i > 0) else { continue };
                if marks.line(face) == own.line(face) && read_here[i].line(face) != own.line(face) {
                    lacking[i] += &own.line(face).unwrap_or_default();
                }
            }
            let due: Vec<(Place, String)> = places.iter().cloned().zip(lacking).filter(|(_, t)| !t.is_empty()).collect();
            if !due.is_empty() {
                std::thread::spawn(move || due.iter().for_each(|(place, text)| { append(place, text); }));
            }
        }
        Self { marks, places, version: 0 }
    }

    pub fn is_aside(&self, key: &str, n: u8) -> bool {
        self.marks.is_aside(key, n)
    }

    /// Set faces aside, or bring them back: each with its photo. Returns those that changed.
    pub fn set(&mut self, faces: Vec<(FaceId, PathBuf)>, aside: bool) -> Vec<(FaceId, PathBuf)> {
        let changed: std::collections::HashSet<FaceId> = self.marks.set(faces.iter().map(|f| f.0.clone()), aside, millis()).into_iter().collect();
        let faces: Vec<(FaceId, PathBuf)> = faces.into_iter().filter(|f| changed.contains(&f.0)).collect();
        if faces.is_empty() {
            return faces;
        }
        self.version += 1;
        let mut texts = vec![String::new(); self.places.len()];
        for (face, photo) in &faces {
            let line = self.marks.line(face).unwrap_or_default();
            let i = photo.parent().map_or(0, |folder| crate::store::place_of(&self.places, folder));
            if i > 0 {
                texts[i] += &line;
            }
            if let Some(own) = texts.first_mut() {
                *own += &line;
            }
        }
        let mut writes = self.places.iter().cloned().zip(texts).filter(|(_, t)| !t.is_empty());
        // On this computer at once; a network drive isn't waited for.
        if let Some((own, text)) = writes.next() {
            append(&own, &text);
        }
        let shared: Vec<(Place, String)> = writes.collect();
        if !shared.is_empty() {
            std::thread::spawn(move || shared.iter().for_each(|(place, text)| { append(place, text); }));
        }
        faces
    }

    /// Take in what a place says now.
    pub fn take(&mut self, theirs: Marks) {
        if theirs.missing_in(&self.marks).next().is_some() {
            self.marks.merge(theirs);
            self.version += 1;
        }
    }

    /// The places changed (a library stopped being shared here): this computer keeps all of it.
    pub fn use_places(&mut self, places: &[Place]) {
        if let Some(own) = places.first() {
            let here = read(&own.data);
            let text: String = self.marks.missing_in(&here).filter_map(|f| self.marks.line(f)).collect();
            append(own, &text);
        }
        self.places = places.to_vec();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_aside_on_one_computer_is_seen_on_another() {
        let top = std::env::temp_dir().join(format!("develop-strangers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let photos = top.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        crate::store::make_shared(&photos).unwrap();
        let shared = Place { data: photos.join(crate::store::SHARED_DIR), photos: Some(photos.clone()) };
        let own = |name: &str| Place { data: top.join(name), photos: None };
        let in_photos = photos.join("a.jpg");
        let there = |_: &str| Some(in_photos.clone());
        let face = |k: &str| ((k.to_owned(), 0u8), in_photos.clone());
        let wait_for = |what: &dyn Fn() -> bool| (0..200).any(|_| what() || { std::thread::sleep(std::time::Duration::from_millis(10)); false });

        let mut one = Strangers::load(vec![own("one"), shared.clone()], there);
        assert_eq!(one.set(vec![face("a"), face("b")], true).len(), 2);
        assert!(wait_for(&|| read(&shared.data).is_aside("b", 0)));
        let mut two = Strangers::load(vec![own("two"), shared.clone()], there);
        assert!(two.is_aside("a", 0));
        two.set(vec![face("a")], false);
        assert!(wait_for(&|| !read(&shared.data).is_aside("a", 0)));
        one.take(read(&shared.data));
        assert!(!one.is_aside("a", 0) && one.is_aside("b", 0) && one.version == 2);

        // Out of reach: it is noted here, nothing is made there, and it is made up for later.
        std::fs::rename(&photos, top.join("away")).unwrap();
        one.set(vec![face("c")], true);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(!photos.exists());
        std::fs::rename(top.join("away"), &photos).unwrap();
        assert!(!read(&shared.data).is_aside("c", 0));
        assert!(Strangers::load(vec![own("one"), shared.clone()], there).is_aside("c", 0));
        assert!(wait_for(&|| read(&shared.data).is_aside("c", 0)));

        // No longer shared here: what others set aside is kept.
        two.take(read(&shared.data));
        two.use_places(&[own("two")]);
        assert!(read(&top.join("two")).is_aside("b", 0) && read(&top.join("two")).is_aside("c", 0));
        let _ = std::fs::remove_dir_all(&top);
    }
}
