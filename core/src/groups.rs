//! What is known about each person, and each group of like faces not named yet: how many photos
//! and days they are in, since when, where, and with whom. For sorting and choosing among many.
//! Worked out for all of them in one go, from plain numbers, so it needs no pictures; it takes a
//! moment in a big library, so it is for a thread of its own.

use std::collections::{HashMap, HashSet};

use crate::library::ymd;

/// A face found in a photo.
#[derive(Clone, Copy, Debug)]
pub struct Seen {
    /// The person or group it belongs to.
    pub group: u32,
    /// The photo, as the number the app gives it.
    pub photo: u64,
    /// How much of the picture it fills (0..1).
    pub share: f32,
    /// How well it stands for its group (more is better).
    pub like: f32,
    /// It was set aside (see strangers.rs).
    pub aside: bool,
}

/// What is known about a photo.
#[derive(Clone, Copy, Debug, Default)]
pub struct Taken {
    /// The day it was taken (see `day`), if known.
    pub day: Option<u32>,
    /// Its folder, as the number the app gives it.
    pub folder: Option<u32>,
}

/// The day of a date as one number that sorts: "2026:12:29 18:30:00" is 20261229.
pub fn day(date: &str) -> Option<u32> {
    ymd(date).map(|(y, m, d)| y * 10_000 + m * 100 + d)
}

/// How many people `Facts::with` and faces `Facts::best` name at most.
pub const MOST: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub id: u32,
    pub photos: u32,
    /// On how many different days they were photographed: photos with no date don't count.
    pub days: u32,
    pub first: Option<u32>,
    pub last: Option<u32>,
    /// The most of a picture that one of the faces fills.
    pub largest: f32,
    /// The named people in the same photos, and in how many: most first.
    pub with: Vec<(u32, u32)>,
    /// The folders their photos are in, and how many: most first.
    pub folders: Vec<(u32, u32)>,
    /// The faces that stand for them best, each from another photo, as places in the list given.
    pub best: Vec<u32>,
    /// The group is out of the way (see strangers.rs). Never one with a name.
    pub aside: bool,
}

/// The facts about every person and group with a face in `faces`, by id. `named`: the people with
/// a name (only those count in `with`).
pub fn facts(faces: &[Seen], named: &HashSet<u32>, photos: &HashMap<u64, Taken>) -> Vec<Facts> {
    // The named people of each photo.
    let mut there: HashMap<u64, Vec<u32>> = HashMap::new();
    for f in faces.iter().filter(|f| named.contains(&f.group)) {
        let all = there.entry(f.photo).or_default();
        if !all.contains(&f.group) {
            all.push(f.group);
        }
    }
    // Each group's faces together, in them each photo's, the best of the photo first.
    let mut order: Vec<u32> = (0..faces.len() as u32).collect();
    let at = |i: &u32| &faces[*i as usize];
    order.sort_unstable_by(|a, b| {
        let (x, y) = (at(a), at(b));
        (x.group, x.photo).cmp(&(y.group, y.photo)).then(y.like.total_cmp(&x.like)).then(a.cmp(b))
    });
    order.chunk_by(|a, b| at(a).group == at(b).group).map(|all| {
        let mut of = of_one(all, faces, &there, photos);
        of.aside &= !named.contains(&of.id);
        of
    }).collect()
}

fn of_one(all: &[u32], faces: &[Seen], there: &HashMap<u64, Vec<u32>>, photos: &HashMap<u64, Taken>) -> Facts {
    let at = |i: &u32| &faces[*i as usize];
    let id = at(&all[0]).group;
    let (mut with, mut folders): (HashMap<u32, u32>, HashMap<u32, u32>) = Default::default();
    let (mut days, mut best) = (Vec::new(), Vec::new());
    for one in all.chunk_by(|a, b| at(a).photo == at(b).photo) {
        let photo = at(&one[0]).photo;
        best.push(one[0]);
        for &other in there.get(&photo).into_iter().flatten().filter(|&&o| o != id) {
            *with.entry(other).or_default() += 1;
        }
        let taken = photos.get(&photo).copied().unwrap_or_default();
        days.extend(taken.day);
        if let Some(folder) = taken.folder {
            *folders.entry(folder).or_default() += 1;
        }
    }
    let count = best.len() as u32;
    days.sort_unstable();
    days.dedup();
    best.sort_by(|a, b| at(b).like.total_cmp(&at(a).like).then(a.cmp(b)));
    best.truncate(MOST);
    let mut with = most_first(with);
    with.truncate(MOST);
    Facts {
        id,
        photos: count,
        days: days.len() as u32,
        first: days.first().copied(),
        last: days.last().copied(),
        largest: all.iter().map(|i| at(i).share).fold(0.0, f32::max),
        with,
        folders: most_first(folders),
        best,
        aside: crate::strangers::is_aside(all.len(), all.iter().filter(|i| at(i).aside).count()),
    }
}

fn most_first(counts: HashMap<u32, u32>) -> Vec<(u32, u32)> {
    let mut all: Vec<(u32, u32)> = counts.into_iter().collect();
    all.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_days_company_and_folders() {
        assert_eq!((day("2026:12:29 18:30:00"), day("2026-01-02T03:04:05"), day("")), (Some(20261229), Some(20260102), None));
        let f = |group, photo, share, like| Seen { group, photo, share, like, aside: photo == 13 || group == 1 };
        // Anna (1) and Ben (2) have names; 3 has none. Photo 13 has no date and no known folder.
        let faces = [f(1, 10, 0.1, 0.9), f(2, 10, 0.2, 0.8), f(3, 10, 0.3, 0.7), f(1, 11, 0.4, 0.95), f(1, 11, 0.5, 0.2), f(1, 12, 0.1, 0.5), f(2, 12, 0.1, 0.5), f(3, 13, 0.6, 0.9)];
        let on = |day, folder| Taken { day: Some(day), folder: Some(folder) };
        let photos = HashMap::from([(10, on(20260105, 0)), (11, on(20260105, 1)), (12, on(20241224, 1))]);
        let all = facts(&faces, &HashSet::from([1, 2]), &photos);
        assert_eq!(all.iter().map(|x| x.id).collect::<Vec<_>>(), [1, 2, 3]);
        let anna = &all[0];
        assert_eq!((anna.photos, anna.days, anna.first, anna.last), (3, 2, Some(20241224), Some(20260105)), "two faces in one photo are one photo");
        assert_eq!((anna.largest, &anna.with[..], &anna.folders[..]), (0.5, &[(2, 2)][..], &[(1, 2), (0, 1)][..]));
        assert_eq!(anna.best, [3, 0, 5], "best first, one from each photo");
        // The one without a name was seen with Anna and Ben, but isn't in their company.
        let other = &all[2];
        assert_eq!((other.photos, other.days, &other.with[..]), (2, 1, &[(1, 1), (2, 1)][..]));
        assert_eq!(all.iter().map(|x| x.aside).collect::<Vec<_>>(), [false, false, true], "never someone with a name");
        assert!(facts(&[], &HashSet::new(), &HashMap::new()).is_empty());
    }
}
