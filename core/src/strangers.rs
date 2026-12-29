//! Faces set aside: strangers in the background of photos, whom nobody is going to name. They stay
//! where they were found, and are only kept out of the way.
//!
//! What is set aside are faces, not groups: groups are sorted anew now and then, each computer
//! for itself. Every computer notes what was done on it in a file of its own (a line for each
//! face), and all of them together say what is set aside: the newest line about a face counts.
//! Versions of Develop that don't know of this leave the files alone.

use std::collections::HashMap;

/// A face: its photo's key, and which face in the photo.
pub type FaceId = (String, u8);

/// What is known to be set aside or brought back, and when (milliseconds since 1970).
#[derive(Clone, Debug, Default)]
pub struct Marks(HashMap<FaceId, (u64, bool)>);

impl Marks {
    /// Take in a computer's file.
    pub fn read(&mut self, text: &str) {
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            let [time, on, key, n, ..] = f[..] else { continue };
            let (Ok(time), Ok(n)) = (time.parse(), n.parse()) else { continue };
            let on = match on {
                "aside" => true,
                "back" => false,
                _ => continue,
            };
            self.newest((key.to_owned(), n), time, on);
        }
    }

    fn newest(&mut self, face: FaceId, time: u64, on: bool) {
        let had = self.0.entry(face).or_insert((time, on));
        if time > had.0 {
            *had = (time, on);
        }
    }

    /// Set these faces aside (`on`), or bring them back, now. Returns those this changes: their
    /// lines are to be written.
    pub fn set(&mut self, faces: impl IntoIterator<Item = FaceId>, on: bool, now: u64) -> Vec<FaceId> {
        let mut changed = Vec::new();
        for face in faces {
            let had = self.0.get(&face).copied();
            if had.is_some_and(|h| h.1) == on {
                continue;
            }
            // Later than what was done before in any case, also when a clock was wrong.
            self.0.insert(face.clone(), (now.max(had.map_or(0, |h| h.0 + 1)), on));
            changed.push(face);
        }
        changed
    }

    pub fn is_aside(&self, key: &str, n: u8) -> bool {
        // (Asked for every face: nothing is looked up while nothing is set aside.)
        !self.0.is_empty() && self.0.get(&(key.to_owned(), n)).is_some_and(|m| m.1)
    }

    /// The line to write about a face, if there is one.
    pub fn line(&self, face: &FaceId) -> Option<String> {
        let (time, on) = self.0.get(face)?;
        Some(format!("{time}\t{}\t{}\t{}\n", if *on { "aside" } else { "back" }, face.0, face.1))
    }

    /// The faces whose newest line here is not in `other`.
    pub fn missing_in<'a>(&'a self, other: &'a Marks) -> impl Iterator<Item = &'a FaceId> {
        self.0.iter().filter(|(f, m)| other.0.get(*f).map_or(true, |o| o.0 < m.0)).map(|(f, _)| f)
    }

    pub fn merge(&mut self, other: Marks) {
        for (face, (time, on)) in other.0 {
            self.newest(face, time, on);
        }
    }

    pub fn faces(&self) -> impl Iterator<Item = &FaceId> {
        self.0.keys()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Whether a group is out of the way: at least half of its faces were set aside. So a few of them
/// that end up in the group of someone else don't hide that one, and someone who keeps turning up
/// in new photos is shown again.
pub fn is_aside(faces: usize, set_aside: usize) -> bool {
    set_aside > 0 && set_aside * 2 >= faces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_line_about_a_face_counts() {
        let f = |k: &str| (k.to_owned(), 0u8);
        let (mut here, mut there) = (Marks::default(), Marks::default());
        assert_eq!(here.set([f("a"), f("b")], true, 100), [f("a"), f("b")]);
        assert!(here.set([f("a")], true, 200).is_empty() && here.set([f("c")], false, 200).is_empty(), "as it was");
        let text: String = [f("a"), f("b")].iter().filter_map(|x| here.line(x)).collect();
        there.read(&text);
        there.read("broken\nx\taside\tq\t0\n5\tlater\tq\t0\n");
        assert!(there.is_aside("a", 0) && !there.is_aside("a", 1) && !there.is_aside("q", 0));
        // Brought back there, by a clock that is behind.
        assert_eq!(there.set([f("a")], false, 50), [f("a")]);
        assert_eq!(there.missing_in(&here).collect::<Vec<_>>(), [&f("a")]);
        here.merge(there.clone());
        assert!(!here.is_aside("a", 0) && here.is_aside("b", 0));
        assert_eq!(there.missing_in(&here).count(), 0);
        // An old file read last changes nothing.
        here.read(&text);
        assert!(!here.is_aside("a", 0));
    }

    #[test]
    fn half_a_group_hides_it() {
        assert!(!is_aside(3, 0) && !is_aside(3, 1) && is_aside(4, 2) && is_aside(1, 1));
    }
}
