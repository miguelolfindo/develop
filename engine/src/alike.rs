//! Which groups of faces may be one and the same person: to suggest, never to decide.

use std::collections::{HashMap, HashSet};

/// A person, or a group of faces without a name.
pub struct One<'a> {
    pub id: u32,
    pub named: bool,
    /// Their average face.
    pub centre: &'a [f32],
    /// The photos they are in, as numbers.
    pub photos: HashSet<u64>,
    /// Whom the user said they are not.
    pub not: HashSet<u32>,
}

impl One<'_> {
    /// Whether these two may be one person at all: not when both were in one photo, when each has
    /// a name of its own, or when the user said no.
    fn may_be(&self, other: &One) -> bool {
        let (few, many) = if self.photos.len() < other.photos.len() { (self, other) } else { (other, self) };
        !(self.named && other.named) && !self.not.contains(&other.id) && !other.not.contains(&self.id) && !few.photos.iter().any(|p| many.photos.contains(p))
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0.0f32; 8];
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            sums[i] += x[i] * y[i];
        }
    }
    let rest = a.len().min(b.len()) / 8 * 8;
    sums.iter().sum::<f32>() + a[rest..].iter().zip(&b[rest..]).map(|(x, y)| x * y).sum::<f32>()
}

/// Sets of two or more that may each be one person: in a set everyone is at least `least` like
/// every other one. (Joined one by one instead, a row of small likenesses would put strangers
/// together.) The largest sets first, and in a set those in most photos first.
pub fn sets(all: &[One], least: f32) -> Vec<Vec<u32>> {
    use rayon::prelude::*;
    let mut pairs: Vec<(f32, u32, u32)> = (0..all.len())
        .into_par_iter()
        .flat_map_iter(|i| {
            let like = move |j: usize| (dot(all[i].centre, all[j].centre), i as u32, j as u32);
            (i + 1..all.len()).map(like).filter(|p| p.0 >= least && all[p.1 as usize].may_be(&all[p.2 as usize]))
        })
        .collect();
    // The most alike are put together first.
    pairs.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let fits: HashSet<(u32, u32)> = pairs.iter().map(|p| (p.1, p.2)).collect();
    let fit = |a: u32, b: u32| fits.contains(&(a.min(b), a.max(b)));
    let mut set_of: Vec<u32> = (0..all.len() as u32).collect();
    let mut sets: Vec<Vec<u32>> = set_of.iter().map(|&i| vec![i]).collect();
    for (_, a, b) in pairs {
        let (a, b) = (set_of[a as usize] as usize, set_of[b as usize] as usize);
        if a != b && sets[a].iter().all(|&x| sets[b].iter().all(|&y| fit(x, y))) {
            let moved = std::mem::take(&mut sets[b]);
            moved.iter().for_each(|&m| set_of[m as usize] = a as u32);
            sets[a].extend(moved);
        }
    }
    let photos = |set: &Vec<u32>| set.iter().map(|&i| all[i as usize].photos.len()).sum::<usize>();
    sets.retain(|s| s.len() > 1);
    sets.iter_mut().for_each(|s| s.sort_by_key(|&i| (std::cmp::Reverse(all[i as usize].photos.len()), all[i as usize].id)));
    sets.sort_by_key(|s| (std::cmp::Reverse(s.len()), std::cmp::Reverse(photos(s)), all[s[0] as usize].id));
    sets.into_iter().map(|s| s.into_iter().map(|i| all[i as usize].id).collect()).collect()
}

/// For each group without a name, the named person it is most like, and how much (0..1): only
/// where that is at least `least`.
pub fn most_like(all: &[One], least: f32) -> HashMap<u32, (u32, f32)> {
    use rayon::prelude::*;
    let named: Vec<&One> = all.iter().filter(|o| o.named).collect();
    all.par_iter()
        .filter(|o| !o.named)
        .filter_map(|o| {
            let like = named.iter().map(|n| (dot(o.centre, n.centre), *n)).filter(|(s, n)| *s >= least && o.may_be(n));
            like.max_by(|a, b| a.0.total_cmp(&b.0)).map(|(s, n)| (o.id, (n.id, s)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A face at this angle: two are as alike as their angles are close.
    fn face(degrees: f32) -> Vec<f32> {
        let mut v = vec![0.0; 128];
        (v[3], v[127]) = (degrees.to_radians().cos(), degrees.to_radians().sin());
        v
    }

    #[test]
    fn only_those_all_alike_make_a_set() {
        let faces: Vec<Vec<f32>> = [0.0, 20.0, 40.0, 60.0, 200.0, 201.0, 100.0, 101.0].map(face).to_vec();
        let one = |i: usize, named: bool, photos: &[u64], not: &[u32]| One { id: i as u32, named, centre: &faces[i], photos: photos.iter().copied().collect(), not: not.iter().copied().collect() };
        // 0, 20, 40 and 60 degrees are a chain: each is like the next, the ends are not alike.
        let all = [one(0, false, &[1], &[]), one(1, false, &[2, 3], &[]), one(2, false, &[4], &[]), one(3, false, &[5], &[]), one(4, false, &[6], &[]), one(5, false, &[6, 7], &[]), one(6, false, &[8], &[7]), one(7, false, &[9], &[])];
        let found = sets(&all, 0.9);
        assert_eq!(found, [vec![1, 0], vec![2, 3]], "4 and 5 were in one photo, 6 is not 7");
        assert!(sets(&[], 0.9).is_empty());
    }

    #[test]
    fn the_named_person_most_like_a_group() {
        let faces: Vec<Vec<f32>> = [0.0, 30.0, 5.0, 5.0, 5.0, 90.0].map(face).to_vec();
        let one = |i: usize, photos: &[u64], not: &[u32]| One { id: i as u32, named: i < 2, centre: &faces[i], photos: photos.iter().copied().collect(), not: not.iter().copied().collect() };
        let all = [one(0, &[1], &[]), one(1, &[2], &[]), one(2, &[3], &[]), one(3, &[4], &[0]), one(4, &[1, 2], &[]), one(5, &[9], &[])];
        let like = most_like(&all, 0.8);
        assert_eq!((like[&2].0, like[&3].0, like.len()), (0, 1, 2), "said not to be 0: next is 1; in a photo with both: nobody");
        // Never two people with names of their own.
        assert!(sets(&all[..2], 0.5).is_empty());
    }
}
