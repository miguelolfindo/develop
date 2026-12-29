//! People: faces found across the library, grouped into people the user can name.
//!
//! Faces are found and fingerprinted (skin.rs, faces.rs) while the library is indexed. Each
//! face is filed under its photo's content (file name and size), not its path, so a photo moved
//! to another folder keeps its faces. Similar faces are grouped; the user names a group once and
//! the name is written into each of its photos' `.dvlp` files (as a plain word, like a keyword).
//! The fingerprints and groups stay in Develop's own library data (see store.rs: a file per photo
//! folder, a file per person) and never go into the photos' files.

use std::path::{Path, PathBuf};

/// One face in one photo.
#[derive(Clone, Debug)]
pub struct Face {
    /// The photo's content key (see `key`), and which face in it.
    pub key: String,
    pub n: u8,
    /// Where the photo was last seen.
    pub photo: PathBuf,
    /// The face's box as fractions of the picture (x, y, w, h).
    pub area: [f32; 4],
    pub print: Vec<f32>,
    /// The person (group) it belongs to.
    pub person: u32,
    /// People the user said this face is not (taken out of their set, or dragged away from
    /// them): it is never put back with them, nor suggested as theirs.
    pub not: Vec<u32>,
}

#[derive(Clone, Debug)]
pub struct Person {
    pub id: u32,
    pub name: Option<String>,
    /// The average fingerprint of its faces (length 1).
    centre: Vec<f32>,
    /// Its id in the saved files (unique across computers), and when and where it was last
    /// named.
    uid: String,
    named: (u64, String),
}

impl Person {
    fn new(id: u32, centre: Vec<f32>) -> Self {
        Self { id, name: None, centre, uid: crate::store::new_id(), named: (0, String::new()) }
    }
}

/// The faces of the photo with this key, among all in the order of their keys.
fn of_key<'a, 'b>(faces: &'b [&'a Face], key: &str) -> &'b [&'a Face] {
    let start = faces.partition_point(|f| f.key.as_str() < key);
    let end = faces[start..].iter().take_while(|f| f.key == key).count();
    &faces[start..start + end]
}

/// Changes to the people that are being made or wait their turn (see `Library::change_people`).
pub static CHANGES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Groups that were given a name together (see `People::name_groups`), and how to take it back.
#[derive(Default)]
pub struct NamedGroups {
    /// The person they are now.
    pub id: u32,
    /// Every photo that person is in.
    pub touched: Vec<PathBuf>,
    /// The groups as they were.
    people: Vec<Person>,
    /// The faces this changed: key, number, whose they were, and whom they were not.
    faces: Vec<(String, u8, u32, Vec<u32>)>,
}

pub struct People {
    pub faces: Vec<Face>,
    pub people: Vec<Person>,
    next_id: u32,
    /// Photo content keys already looked at (with or without faces): where the photo was last
    /// seen, and on which day.
    pub seen: std::collections::HashMap<String, (PathBuf, u32)>,
    changed: bool,
    /// The faces files and the people files of each place the library keeps data (the local
    /// place first, then each shared library; see store.rs).
    face_files: Vec<crate::store::Files>,
    people_files: Vec<crate::store::Files>,
    /// The People list and each person's best face, worked out once for the state they were
    /// worked out from (see `generation`): with tens of thousands of faces, working them out
    /// takes a while, and the window asks for them on every frame.
    cache: std::cell::RefCell<Option<Summary>>,
    /// Faces set aside because it can't be told which of several photos with one name and size
    /// they were found in (see `rekey`), by the key they were noted under, with the keys of the
    /// photos still to be looked at again. When one of those photos is, its faces take the
    /// person and the "not" of the set-aside face they match. Kept in this computer's
    /// `set-aside.tsv` until done.
    set_aside: std::collections::HashMap<String, (Vec<Face>, Vec<String>)>,
    aside_changed: bool,
    /// Faces the user said are right (checked in "To check"): by key and number, the person
    /// they were confirmed as. Only counts while the face is still with that person. Saved as a
    /// "+" among the face's "not" entries (which older versions skip).
    sure: std::collections::HashMap<(String, u8), u32>,
    /// Saving in the background (in the app): the files are written on their own thread, so the
    /// window never waits on the disk or network. None: saved at once (tools, tests).
    saver: Option<Saver>,
    /// The faces set aside as nobody to name (not to be mixed up with `set_aside`).
    pub strangers: crate::strangers::Strangers,
}

struct Saver {
    jobs: std::sync::mpsc::Sender<SaveJob>,
    /// Saves handed over and not yet taken back in.
    busy: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

/// What a save writes, planned under the lock (no disk) by `plan_save`.
pub struct SaveJob {
    people: Vec<crate::store::Planned>,
    faces: Vec<crate::store::Planned>,
}

/// What a save wrote, for `finish_save`.
pub struct SaveDone {
    people: Vec<(crate::store::Place, crate::store::Written)>,
    faces: Vec<(crate::store::Place, crate::store::Written)>,
}

impl SaveJob {
    /// Write the files (slow: the disk or network), with nothing locked.
    pub fn write(self) -> SaveDone {
        // A person renamed on another computer since this one read the file is newer there: that
        // file is left as it is, and its name taken in (see `finish_save`).
        let newer = |ours: &str, theirs: &str| parse_person(theirs).zip(parse_person(ours)).is_some_and(|(t, o)| t.named.0 > o.named.0);
        let people = self.people.into_iter().map(|p| (p.place.clone(), crate::store::write_planned_with(p, &newer))).collect();
        let faces = self.faces.into_iter().map(|p| (p.place.clone(), crate::store::write_planned(p))).collect();
        SaveDone { people, faces }
    }
}

/// A face found again in a photo whose faces were set aside is the set-aside face at least this
/// alike (the same face found twice in one picture measures 0.99 or more; the set-aside faces
/// come from the few photos sharing a name and size, usually years apart).
const SAME_FACE: f32 = 0.9;

/// One entry of the People list: id, name, photos, the face that stands for them.
pub type ListEntry = (u32, Option<String>, usize, Option<(String, u8)>);

struct Summary {
    generation: u64,
    /// When it was worked out, from how many faces, and the state of those faces and the
    /// names then: while faces are being found, new ones alone don't make it worked out again
    /// more than every ten seconds.
    made: std::time::Instant,
    faces: usize,
    core: u64,
    list: std::sync::Arc<Vec<ListEntry>>,
    best: std::collections::HashMap<u32, usize>,
}

impl Default for People {
    fn default() -> Self {
        Self { faces: Vec::new(), people: Vec::new(), next_id: 0, seen: Default::default(), changed: false, face_files: vec![crate::store::Files::new("faces")], people_files: vec![crate::store::Files::new("people")], cache: Default::default(), set_aside: Default::default(), aside_changed: false, sure: Default::default(), saver: None, strangers: Default::default() }
    }
}

/// A person file's contents.
struct PersonFile {
    uid: String,
    name: Option<String>,
    centre: Vec<f32>,
    named: (u64, String),
}

fn parse_person(text: &str) -> Option<PersonFile> {
    let mut p = PersonFile { uid: String::new(), name: None, centre: Vec::new(), named: (0, String::new()) };
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            ["person", u] => p.uid = (*u).to_owned(),
            ["name", n] => p.name = (!n.is_empty()).then(|| (*n).to_owned()),
            ["centre", c] => p.centre = crate::store::unpack(c),
            ["named", at, by] => p.named = (at.parse().unwrap_or(0), (*by).to_owned()),
            _ => {}
        }
    }
    (!p.uid.is_empty()).then_some(p)
}

/// A photo's content key: its file name, size and modified time, which survive moving it.
///
/// Name and size alone were not enough: cameras number their files again from 1 after 9999,
/// and raw files of one camera come in a few sizes, so in a big library thousands of different
/// photos share a name and a size (one library: 4,164 such pairs in 191,000 photos), and one's
/// faces were shown on the other. A copy keeps its modified time, so copies still share a key.
pub fn key(photo: &Path) -> String {
    let (size, time) = std::fs::metadata(photo).map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()))).unwrap_or((0, 0));
    let name = photo.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    key_of(&name, size, time)
}

/// The key of a file of this name, size and modified time (seconds since 1970).
pub fn key_of(name: &str, size: u64, time: u64) -> String {
    format!("{name}|{size}|t{time}")
}

/// A key without its modified time (all a key held before 0.5.4): the same for every photo of
/// that name and size.
pub fn base(key: &str) -> &str {
    match key.rfind("|t") {
        Some(i) if i > 0 && key[i + 2..].bytes().all(|b| b.is_ascii_digit()) && key[..i].contains('|') => &key[..i],
        _ => key,
    }
}

/// What becomes of the keys noted before, now that photos have keys they did not have (see
/// `rekey`).
#[derive(Default, Debug, PartialEq)]
pub struct Rekey {
    /// Noted under the first key, the same photo now has the second: its data is renamed.
    pub renamed: Vec<(String, String)>,
    /// Noted under the first key, but several different photos have its name and size and it
    /// can't be told which one it was: its data is set aside, and the photos with these keys
    /// looked at again.
    pub unclear: Vec<(String, Vec<String>)>,
}

/// Match keys noted earlier (`noted`: key and where the photo was) to the photos of this
/// library pass (`listed`: path and key) that have no data yet. A noted key whose photo is not
/// in this pass under that key — an old key without the time, or a photo whose modified time
/// changed — goes to the one photo now listed with its name and size. When several different
/// photos are listed with that name and size, it is unclear. Keys noted in folders that could
/// not be read (`readable` false) wait until they can be.
pub fn rekey<'a>(listed: &[(&'a Path, &'a str)], noted: impl Iterator<Item = (&'a str, &'a Path)>, readable: impl Fn(&Path) -> bool) -> Rekey {
    use std::collections::{BTreeSet, HashMap, HashSet};
    let mut out = Rekey::default();
    let listed_keys: HashSet<&str> = listed.iter().map(|l| l.1).collect();
    let noted: Vec<(&str, &Path)> = noted.collect();
    let have: HashSet<&str> = noted.iter().map(|n| n.0).collect();
    // Every key listed, by name and size; only names and sizes with a key that has no data.
    let mut by_base: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for &(_, k) in listed {
        by_base.entry(base(k)).or_default().insert(k);
    }
    by_base.retain(|_, keys| keys.iter().any(|k| !have.contains(k)));
    if by_base.is_empty() {
        return out;
    }
    let mut old: HashMap<&str, Vec<&str>> = HashMap::new();
    for &(k, photo) in &noted {
        if !listed_keys.contains(k) && by_base.contains_key(base(k)) && photo.parent().map_or(true, &readable) {
            old.entry(base(k)).or_default().push(k);
        }
    }
    let mut bases: Vec<&&str> = old.keys().collect();
    bases.sort();
    for b in bases {
        let olds = &old[*b];
        let keys = &by_base[*b];
        let new: Vec<String> = keys.iter().filter(|k| !have.contains(*k)).map(|k| (*k).to_owned()).collect();
        if olds.len() == 1 && keys.len() == 1 {
            out.renamed.push((olds[0].to_owned(), new[0].clone()));
        } else {
            for o in olds {
                out.unclear.push(((*o).to_owned(), new.clone()));
            }
        }
    }
    out
}

fn unhex(s: &str) -> Vec<f32> {
    let bytes: Vec<u8> = (0..s.len() / 2).filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect();
    bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

fn normalised(mut v: Vec<f32>) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= norm);
    v
}

/// What Regroup works from (see `People::regroup_input`): prints laid out one after another,
/// `dim` numbers each.
pub struct RegroupInput {
    dim: usize,
    /// Named people: id, name, their average face, their faces' prints.
    people: Vec<(u32, String, Vec<f32>, Vec<f32>)>,
    /// The faces not named yet, and their prints in the same order.
    loose: Vec<LooseFace>,
    loose_prints: Vec<f32>,
}

struct LooseFace {
    key: String,
    n: u8,
    person: u32,
    not: Vec<u32>,
}

/// The faces Regroup would move, and the people it left out as too varied.
pub struct RegroupPlan {
    moves: Vec<RegroupMove>,
    skipped: Vec<String>,
}

impl RegroupPlan {
    /// Each face it moves: its key, which face in the photo, and the people from and to.
    pub fn moves(&self) -> impl Iterator<Item = (&str, u8, u32, u32)> {
        self.moves.iter().map(|m| (m.key.as_str(), m.n, m.from, m.to))
    }
}

struct RegroupMove {
    key: String,
    n: u8,
    from: u32,
    to: u32,
}

/// The three highest of what is fed in, highest first.
#[derive(Clone, Copy)]
struct Top3([f32; 3]);

impl Top3 {
    fn new() -> Self {
        Top3([f32::MIN; 3])
    }
    #[inline]
    fn add(&mut self, s: f32) {
        let t = &mut self.0;
        if s > t[2] {
            if s > t[1] {
                t[2] = t[1];
                if s > t[0] {
                    t[1] = t[0];
                    t[0] = s;
                } else {
                    t[1] = s;
                }
            } else {
                t[2] = s;
            }
        }
    }
    /// The mean of the (up to three) highest, out of `count` fed in.
    fn mean(&self, count: usize) -> f32 {
        self.mean_of(count.min(3))
    }
    /// The same for finding more of a person with `count` faces: of only a few faces, taken from
    /// different sides, a photo is often like just one. Measured on 30 people: with 4 faces known,
    /// the closest one alone finds 36% of the rest, the mean of three 15%, and neither let in any
    /// of 30,000 strangers' faces.
    fn mean_few(&self, count: usize) -> f32 {
        self.mean_of(match count {
            0..=20 => count.min(1),
            21..=40 => 2,
            _ => 3,
        })
    }
    fn mean_of(&self, k: usize) -> f32 {
        if k == 0 {
            return f32::MIN;
        }
        self.0[..k].iter().sum::<f32>() / k as f32
    }
}

#[inline]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    // Eight running sums, so the compiler can use the processor's wide instructions.
    let mut acc = [0.0f32; 8];
    let (ca, ra) = a.split_at(a.len() / 8 * 8);
    let (cb, rb) = b.split_at(ca.len());
    for (x, y) in ca.chunks_exact(8).zip(cb.chunks_exact(8)) {
        for i in 0..8 {
            acc[i] += x[i] * y[i];
        }
    }
    let mut sum: f32 = acc.iter().sum();
    for (x, y) in ra.iter().zip(rb) {
        sum += x * y;
    }
    sum
}

/// What "Find more" works from (see `People::find_input`).
pub struct FindInput {
    dim: usize,
    /// The faces to match: the person's typical faces, or the ones the user picked.
    refs: Vec<f32>,
    /// The person's average face, when matching all of them: a face found must be typical too.
    centre: Option<Vec<f32>>,
    /// Everyone else named: their typical faces.
    others: Vec<Vec<f32>>,
    /// The faces not named yet, with their prints.
    loose: Vec<Found>,
    loose_prints: Vec<f32>,
}

/// A face "Find more" thinks is the person: which, where it is now, and how sure (0..1).
#[derive(Clone)]
pub struct Found {
    pub key: String,
    pub n: u8,
    pub photo: PathBuf,
    pub area: [f32; 4],
    pub from: u32,
    pub score: f32,
    /// The user once said this face is not them (taken out of their set, or of a group they
    /// later gave this name): never added unasked, but shown when asked for.
    pub rejected: bool,
}

impl People {
    /// What `find_like` needs to look for more of person `id`: like the faces of `picked`
    /// photos in their set, or (none picked) like any of their typical faces.
    pub fn find_input(&self, id: u32, picked: &std::collections::HashSet<PathBuf>) -> Option<FindInput> {
        let me = self.people.iter().find(|p| p.id == id && p.name.is_some())?;
        let dim = me.centre.len();
        let centre_of: std::collections::HashMap<u32, &Vec<f32>> = self.people.iter().filter(|p| p.name.is_some()).map(|p| (p.id, &p.centre)).collect();
        let typical = |f: &Face| centre_of.get(&f.person).is_some_and(|c| dot(&f.print, c) >= TYPICAL);
        let mut refs = Vec::new();
        let mut others: std::collections::HashMap<u32, Vec<f32>> = std::collections::HashMap::new();
        let mut loose = Vec::new();
        let mut loose_prints = Vec::new();
        for f in self.faces.iter().filter(|f| f.print.len() == dim) {
            if f.person == id {
                if if picked.is_empty() { typical(f) } else { picked.contains(&f.photo) } {
                    refs.extend_from_slice(&f.print);
                }
            } else if centre_of.contains_key(&f.person) {
                if typical(f) {
                    others.entry(f.person).or_default().extend_from_slice(&f.print);
                }
            } else {
                loose.push(Found { key: f.key.clone(), n: f.n, photo: f.photo.clone(), area: f.area, from: f.person, score: 0.0, rejected: f.not.contains(&id) });
                loose_prints.extend_from_slice(&f.print);
            }
        }
        (!refs.is_empty()).then(|| FindInput { dim, refs, centre: picked.is_empty().then(|| me.centre.clone()), others: others.into_values().collect(), loose, loose_prints })
    }
}

/// The faces not named yet that are clearly the person (see `People::find_input`): like their
/// faces (the closest, or the mean of the three closest when many are known) at least `NEAR`, by `MARGIN` more than like anyone
/// else named, and (matching all their faces) typical of them. Least sure first, for checking.
/// Faces once said not to be them are among them, marked `rejected`.
/// Every unnamed face against every named one: seconds, on all cores, without the lock.
pub fn find_like(input: FindInput) -> Vec<Found> {
    use rayon::prelude::*;
    const BLOCK: usize = 64;
    let FindInput { dim, refs, centre, others, loose, loose_prints } = input;
    if dim == 0 || refs.is_empty() {
        return Vec::new();
    }
    // Likeness to the closest among `prints` (see `mean_few`), for each face of a block.
    let top3 = |prints: &[f32], block: &[f32]| -> Vec<f32> {
        let mut tops = vec![Top3::new(); block.len() / dim];
        for other in prints.chunks_exact(dim) {
            for (t, face) in tops.iter_mut().zip(block.chunks_exact(dim)) {
                t.add(dot(other, face));
            }
        }
        let count = prints.len() / dim;
        tops.iter().map(|t| t.mean_few(count)).collect()
    };
    let mut found: Vec<Found> = loose
        .par_chunks(BLOCK)
        .zip(loose_prints.par_chunks(BLOCK * dim))
        .flat_map_iter(|(faces, block)| {
            let mine = top3(&refs, block);
            let mut best_other = vec![0.0f32; faces.len()];
            for theirs in &others {
                for (b, s) in best_other.iter_mut().zip(top3(theirs, block)) {
                    *b = b.max(s);
                }
            }
            let centre = centre.as_ref();
            faces
                .iter()
                .enumerate()
                .filter(|&(k, _)| mine[k] >= NEAR && mine[k] - best_other[k] >= MARGIN && centre.map_or(true, |c| dot(&block[k * dim..(k + 1) * dim], c) >= TYPICAL))
                .map(|(k, f)| Found { score: mine[k], ..f.clone() })
                .collect::<Vec<_>>()
        })
        .collect();
    found.sort_by(|a, b| a.score.total_cmp(&b.score));
    found
}

impl People {
    /// Add the faces found (and kept) to person `id`, as a Regroup would (so Undo puts them
    /// back), and note that the dropped ones are not them, so they are not found again.
    /// Returns how many faces moved, the photos whose names change, and the moves made.
    pub fn add_found(&mut self, id: u32, keep: &[Found], dropped: &[Found]) -> (usize, Vec<PathBuf>, Vec<(String, u8, String, String)>) {
        let not: std::collections::HashSet<(&str, u8)> = dropped.iter().map(|f| (f.key.as_str(), f.n)).collect();
        if !not.is_empty() {
            for f in self.faces.iter_mut().filter(|f| not.contains(&(f.key.as_str(), f.n)) && !f.not.contains(&id)) {
                f.not.push(id);
            }
            self.changed = true;
        }
        // Kept after all, though once said not to be them: what the user says last counts.
        let again: std::collections::HashSet<(&str, u8)> = keep.iter().filter(|f| f.rejected).map(|f| (f.key.as_str(), f.n)).collect();
        if !again.is_empty() {
            for f in self.faces.iter_mut().filter(|f| again.contains(&(f.key.as_str(), f.n))) {
                f.not.retain(|x| *x != id);
            }
            self.changed = true;
        }
        let plan = RegroupPlan { moves: keep.iter().map(|f| RegroupMove { key: f.key.clone(), n: f.n, from: f.from, to: id }).collect(), skipped: Vec::new() };
        let (moved, touched, _, record) = self.regroup_apply(plan);
        (moved, touched, record)
    }
}

/// When a photo was taken, near enough: its modified time, kept in its key (see `key`).
fn key_time(key: &str) -> Option<u64> {
    let (_, t) = key.rsplit_once("|t")?;
    t.parse().ok()
}

/// What the recheck of one person works from (see `People::recheck_input`).
pub struct RecheckInput {
    dim: usize,
    /// Whom to check, in this order.
    ids: Vec<u32>,
    /// Every named person.
    people: Vec<Named>,
    /// What each of them looks like overall, once asked for (see `strays`).
    centres: std::sync::OnceLock<Vec<Vec<f32>>>,
}

/// A named person's faces, copied out: their times and prints (laid out one after another), and
/// for those to be checked also the photos, and whether the user confirmed them.
#[derive(Default)]
struct Named {
    id: u32,
    name: String,
    times: Vec<Option<u64>>,
    prints: Vec<f32>,
    photos: Vec<PathBuf>,
    sure: Vec<bool>,
}

/// A face in a person's set that may not be them: how like them it is, and the other named
/// person it looks as much like (if one does), with how like.
#[derive(Clone)]
pub struct Doubt {
    pub photo: PathBuf,
    pub own: f32,
    pub like: Option<(String, f32)>,
}

/// How a face the user confirmed is marked among its "not" entries in the faces files.
const SURE: &str = "+";

impl People {
    /// Whether the user confirmed this face as the person it is with now.
    pub fn is_sure(&self, f: &Face) -> bool {
        self.sure.get(&(f.key.clone(), f.n)).is_some_and(|&p| p == f.person)
    }

    /// The user says person `id`'s faces in these photos are right: they are left out of the
    /// recheck from now on. Returns how many faces were confirmed.
    pub fn confirm(&mut self, id: u32, photos: &std::collections::HashSet<PathBuf>) -> usize {
        let mut count = 0;
        for f in self.faces.iter().filter(|f| f.person == id && photos.contains(&f.photo)) {
            if self.sure.insert((f.key.clone(), f.n), id) != Some(id) {
                count += 1;
            }
        }
        if count > 0 {
            self.changed = true;
        }
        count
    }

    /// What `recheck` needs for person `id`, copied out (it runs without the lock).
    pub fn recheck_input(&self, id: u32) -> Option<RecheckInput> {
        self.people.iter().find(|p| p.id == id && p.name.is_some())?;
        Some(self.recheck_copy(Some(id)))
    }

    /// The same for everyone with a name, those with most photos first.
    pub fn recheck_everyone(&self) -> RecheckInput {
        self.recheck_copy(None)
    }

    fn recheck_copy(&self, only: Option<u32>) -> RecheckInput {
        let dim = self.faces.first().map_or(0, |f| f.print.len());
        let mut people: Vec<Named> = self.people.iter().filter_map(|p| Some(Named { id: p.id, name: p.name.clone()?, ..Default::default() })).collect();
        people.sort_by_key(|p| p.id);
        let at: std::collections::HashMap<u32, usize> = people.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        for f in self.faces.iter().filter(|f| f.print.len() == dim) {
            let Some(&i) = at.get(&f.person) else { continue };
            people[i].times.push(key_time(&f.key));
            people[i].prints.extend_from_slice(&f.print);
            if only.map_or(true, |id| id == f.person) {
                people[i].photos.push(f.photo.clone());
                people[i].sure.push(self.is_sure(f));
            }
        }
        let mut ids: Vec<(usize, u32)> = people.iter().filter(|p| !p.photos.is_empty()).map(|p| (p.photos.len(), p.id)).collect();
        ids.sort_by_key(|&(n, id)| (std::cmp::Reverse(n), id));
        RecheckInput { dim, ids: ids.into_iter().map(|p| p.1).collect(), people, centres: Default::default() }
    }
}

impl RecheckInput {
    /// Whom this is about: those `check` can be asked for.
    pub fn ids(&self) -> &[u32] {
        &self.ids
    }

    /// For each named person, which of their faces look more like person `id` than like
    /// themselves: probably `id`'s, filed there by mistake. Those must not make `id`'s own faces
    /// look like the other person's. (By what each looks like overall, which a few wrong faces
    /// hardly change.)
    fn strays(&self, id: u32) -> Vec<Vec<bool>> {
        use rayon::prelude::*;
        let dim = self.dim;
        let centres = self.centres.get_or_init(|| {
            self.people.par_iter().map(|p| {
                let mut sum = vec![0.0f32; dim];
                p.prints.chunks_exact(dim).for_each(|print| sum.iter_mut().zip(print).for_each(|(s, x)| *s += x));
                normalised(sum)
            }).collect()
        });
        let Some(theirs) = self.people.iter().position(|p| p.id == id).map(|i| &centres[i]) else { return Vec::new() };
        self.people.par_iter().zip(centres).map(|(p, own)| p.prints.chunks_exact(dim).map(|print| p.id != id && dot(print, theirs) > dot(print, own)).collect()).collect()
    }
}

/// Check one person's set (see `RecheckInput::check`).
pub fn recheck(input: RecheckInput) -> Vec<Doubt> {
    input.ids.first().map(|&id| input.check(id, &Default::default())).unwrap_or_default()
}

impl RecheckInput {
/// Check each face in a person's set: how like their other faces it is (the three closest,
/// leaving out photos taken within half an hour of it, as bursts of one moment would vouch for
/// each other), and how like anyone else named. Returns the doubtful ones, most doubtful first:
/// those about as like someone else, or not much like the person at all. On all cores, no lock.
pub fn check(&self, id: u32, stop: &std::sync::atomic::AtomicBool) -> Vec<Doubt> {
    use rayon::prelude::*;
    // Measured on a library of 61,000 named faces: a face's own person scores 0.78 (median)
    // against their photos from other times; flagging below 0.5, or within 0.05 of someone
    // else, picks out about one face in forty to look at.
    const LOW: f32 = 0.5;
    const CLOSE: f32 = 0.05;
    const SESSION: u64 = 30 * 60;
    let (dim, people) = (self.dim, &self.people);
    let Some(Named { times, prints: mine, photos: faces, sure, .. }) = people.iter().find(|p| p.id == id) else { return Vec::new() };
    if dim == 0 {
        return Vec::new();
    }
    let strays = self.strays(id);
    // In blocks of faces: everyone's prints are gone through once for a block, not once for each
    // face, so the work stays in the processor's caches.
    const BLOCK: usize = 64;
    let to_check: Vec<usize> = (0..faces.len()).filter(|&i| !sure.get(i).copied().unwrap_or(false)).collect();
    let block = |which: &[usize]| -> Vec<Doubt> {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Vec::new();
        }
        let print = |i: usize| &mine[i * dim..(i + 1) * dim];
        let mut own = vec![(Top3::new(), 0); which.len()];
        for (j, (other, t)) in mine.chunks_exact(dim).zip(times).enumerate() {
            for (&i, (top, count)) in which.iter().zip(&mut own) {
                let same_moment = match (times[i], t) {
                    (Some(a), Some(b)) => a.abs_diff(*b) < SESSION,
                    _ => false,
                };
                if j != i && !same_moment {
                    top.add(dot(print(i), other));
                    *count += 1;
                }
            }
        }
        // (With too few photos from other times there is nothing to judge by.)
        let judged: Vec<(usize, f32)> = which.iter().zip(&own).filter(|(_, (_, count))| *count >= 3).map(|(&i, (top, count))| (i, top.mean(*count))).collect();
        let mut like: Vec<Option<(&str, f32)>> = vec![None; judged.len()];
        for (Named { id: other, name, prints, .. }, strays) in people.iter().zip(&strays) {
            if *other == id {
                continue;
            }
            let mut tops = vec![Top3::new(); judged.len()];
            for (other, _) in prints.chunks_exact(dim).zip(strays).filter(|(_, stray)| !**stray) {
                for ((i, _), top) in judged.iter().zip(&mut tops) {
                    top.add(dot(print(*i), other));
                }
            }
            let count = strays.iter().filter(|stray| !**stray).count();
            for (top, like) in tops.iter().zip(&mut like) {
                let s = top.mean(count);
                if like.map_or(true, |(_, b)| s > b) {
                    *like = Some((name.as_str(), s));
                }
            }
        }
        let doubt = |((i, own), like): ((usize, f32), Option<(&str, f32)>)| {
            let close = like.filter(|(_, s)| *s >= own - CLOSE);
            (own < LOW || close.is_some()).then(|| Doubt { photo: faces[i].clone(), own, like: close.map(|(n, s)| (n.to_owned(), s)) })
        };
        judged.into_iter().zip(like).filter_map(doubt).collect()
    };
    let mut out: Vec<Doubt> = to_check.par_chunks(BLOCK).flat_map_iter(block).collect();
    // Most doubtful first: furthest below whoever else it looks like (or below LOW).
    let rank = |d: &Doubt| d.own - d.like.as_ref().map_or(LOW, |(_, s)| s.max(LOW));
    out.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
    // One per photo (the most doubtful of its faces in the set).
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert(d.photo.clone()));
    out
}

/// `check` face by face, to compare its answers with; without `strays`, as it was before those
/// were left out.
#[cfg(test)]
pub fn check_one_by_one(&self, id: u32, strays: bool, stop: &std::sync::atomic::AtomicBool) -> Vec<Doubt> {
    use rayon::prelude::*;
    // Measured on a library of 61,000 named faces: a face's own person scores 0.78 (median)
    // against their photos from other times; flagging below 0.5, or within 0.05 of someone
    // else, picks out about one face in forty to look at.
    const LOW: f32 = 0.5;
    const CLOSE: f32 = 0.05;
    const SESSION: u64 = 30 * 60;
    let (dim, people) = (self.dim, &self.people);
    let Some(Named { times, prints: mine, photos: faces, sure, .. }) = people.iter().find(|p| p.id == id) else { return Vec::new() };
    if dim == 0 {
        return Vec::new();
    }
    let strays = if strays { self.strays(id) } else { people.iter().map(|p| vec![false; p.prints.len() / dim]).collect() };
    let mut out: Vec<Doubt> = mine
        .par_chunks_exact(dim)
        .zip(times.par_iter())
        .zip(faces.par_iter())
        .enumerate()
        .filter_map(|(i, ((print, time), photo))| {
            if sure.get(i).copied().unwrap_or(false) || stop.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let mut own = Top3::new();
            let mut count = 0;
            for (j, (other, t)) in mine.chunks_exact(dim).zip(times).enumerate() {
                let same_moment = match (time, t) {
                    (Some(a), Some(b)) => a.abs_diff(*b) < SESSION,
                    _ => false,
                };
                if j != i && !same_moment {
                    own.add(dot(print, other));
                    count += 1;
                }
            }
            if count < 3 {
                // Too few photos from other times to judge by.
                return None;
            }
            let own = own.mean(count);
            let mut like: Option<(&str, f32)> = None;
            for (Named { id: other, name, prints, .. }, strays) in people.iter().zip(&strays) {
                if *other == id {
                    continue;
                }
                let mut top = Top3::new();
                for (other, _) in prints.chunks_exact(dim).zip(strays).filter(|(_, stray)| !**stray) {
                    top.add(dot(print, other));
                }
                let s = top.mean(strays.iter().filter(|stray| !**stray).count());
                if like.map_or(true, |(_, b)| s > b) {
                    like = Some((name.as_str(), s));
                }
            }
            let close = like.filter(|(_, s)| *s >= own - CLOSE);
            (own < LOW || close.is_some()).then(|| Doubt { photo: photo.clone(), own, like: close.map(|(n, s)| (n.to_owned(), s)) })
        })
        .collect();
    // Most doubtful first: furthest below whoever else it looks like (or below LOW).
    let rank = |d: &Doubt| d.own - d.like.as_ref().map_or(LOW, |(_, s)| s.max(LOW));
    out.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
    // One per photo (the most doubtful of its faces in the set).
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert(d.photo.clone()));
    out
}
}

/// Moves as kept by `save_regroup_undo` (or `--regroup-moves`): key, face, from, to.
pub fn read_moves(text: &str) -> Vec<(String, u8, String, String)> {
    text.lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (c.len() == 4).then(|| (c[0].to_owned(), c[1].parse().unwrap_or(0), c[2].to_owned(), c[3].to_owned()))
        })
        .collect()
}

/// How alike a face must be to a person's closest faces, and how much more than to anyone
/// else. Measured on a library of 300,000 faces, 61,000 of them named, by treating each
/// named person in turn as a stranger: at 0.55 and 0.08, 6% of a stranger's faces were
/// moved to someone (13% of one sister's to the other), and run again and again Regroup
/// fed on its own mistakes. At 0.65 and 0.15: 0.05%, while 78% of the faces that are
/// theirs (photos from other days than the rest) are still recognised.
const NEAR: f32 = 0.65;
const MARGIN: f32 = 0.15;
/// Only faces typical of a person count: like their average face at least this much. A set
/// holds a few hands, backs of heads and passers-by, and those matched more of the same
/// (15% of what an earlier Regroup moved to one person was such, against 1.6% of the faces
/// the user had put there). Measured: a person's own faces 0.77 (median), 0.49 for the
/// lowest 5%; hands and backs of heads below 0.1.
const TYPICAL: f32 = 0.45;

/// How alike a face must be to the closest faces of an unnamed group to be put with them.
/// Measured on 25,000 faces of a library, 11,000 of them named, grouped afresh: with the average
/// face alone (0.50), 1,491 faces ended up in groups mixing people; with this as well, 220.
const SAME_GROUP: f32 = 0.60;

/// The faces (prints) of one group, parted into those that are alike (see `People::sort_groups`).
fn split_group(prints: &[&[f32]]) -> Vec<Vec<usize>> {
    let near = |i: usize, with: &mut dyn Iterator<Item = usize>| {
        let (mut t, mut n) = (Top3::new(), 0);
        for j in with.filter(|&j| j != i) {
            t.add(dot(prints[i], prints[j]));
            n += 1;
        }
        t.mean(n)
    };
    let mut order: Vec<(f32, usize)> = (0..prints.len()).map(|i| (near(i, &mut (0..prints.len())), i)).collect();
    order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut parts: Vec<(Vec<f32>, Vec<usize>)> = Vec::new();
    for (_, i) in order {
        let best = parts
            .iter()
            .enumerate()
            .filter(|(_, (sum, _))| dot(&normalised(sum.clone()), prints[i]) >= crate::faces::SAME_PERSON_GROUP)
            .map(|(k, (_, members))| (k, near(i, &mut members.iter().copied())))
            .filter(|(_, s)| *s >= SAME_GROUP)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        match best {
            Some((k, _)) => {
                parts[k].0.iter_mut().zip(prints[i]).for_each(|(s, x)| *s += x);
                parts[k].1.push(i);
            }
            None => parts.push((prints[i].to_vec(), vec![i])),
        }
    }
    parts.into_iter().map(|(_, members)| members).collect()
}

/// Work out what Regroup moves (see `People::regroup`). The slow part (every unnamed face
/// against every named face: 15 billion pairs in a library of 300,000 faces) runs on all
/// processor cores and holds no lock.
pub fn regroup_plan(input: RegroupInput) -> RegroupPlan {
    use rayon::prelude::*;
    // Compared with a person's actual faces (the mean of the three closest), not their
    // average face: an average over many varied faces looks a little like everyone.
    // Only people whose own faces are consistent take new ones. A set mixing people, or
    // holding the backs of heads or animals, matches loose faces too easily. Measured on a
    // library of 6,000 photos: real people 0.79-0.92, mixed sets 0.50-0.65.
    const CONSISTENT: f32 = 0.75;
    let RegroupInput { dim, people, loose, loose_prints } = input;
    if dim == 0 || people.is_empty() {
        return RegroupPlan { moves: Vec::new(), skipped: Vec::new() };
    }
    let mut skipped = Vec::new();
    let members: Vec<(u32, Vec<f32>, Vec<f32>)> = people
        .into_iter()
        .filter_map(|(id, name, centre, prints)| {
            let prints: Vec<f32> = if centre.len() == dim { prints.chunks_exact(dim).filter(|p| dot(p, &centre) >= TYPICAL).flatten().copied().collect() } else { prints };
            if consistency_flat(&prints, dim) >= CONSISTENT {
                Some((id, centre, prints))
            } else {
                skipped.push(name);
                None
            }
        })
        .collect();
    skipped.sort();
    // In blocks of faces: each person's prints are read once per block rather than once per
    // face, so the work stays in the processor's caches (about five times faster).
    const BLOCK: usize = 64;
    let moves: Vec<RegroupMove> = loose
        .par_chunks(BLOCK)
        .zip(loose_prints.par_chunks(BLOCK * dim))
        .flat_map_iter(|(faces, prints)| {
            let mut best = vec![(0u32, f32::MIN); faces.len()];
            let mut second = vec![f32::MIN; faces.len()];
            let mut tops = vec![Top3::new(); faces.len()];
            for (id, _, theirs) in &members {
                tops.iter_mut().for_each(|t| *t = Top3::new());
                for other in theirs.chunks_exact(dim) {
                    for (t, print) in tops.iter_mut().zip(prints.chunks_exact(dim)) {
                        t.add(dot(other, print));
                    }
                }
                let count = theirs.len() / dim;
                for (k, f) in faces.iter().enumerate() {
                    if f.not.contains(id) {
                        continue;
                    }
                    let s = tops[k].mean(count);
                    if s > best[k].1 {
                        second[k] = best[k].1;
                        best[k] = (*id, s);
                    } else if s > second[k] {
                        second[k] = s;
                    }
                }
            }
            faces
                .iter()
                .zip(best.into_iter().zip(second))
                .filter_map(|(f, ((to, top), second))| {
                    let second = if second == f32::MIN { 0.0 } else { second };
                    (top >= NEAR && top - second >= MARGIN).then_some(())?;
                    // And the face itself must be typical of them, not a hand or a back of a head.
                    let k = faces.iter().position(|x| std::ptr::eq(x, f))?;
                    let centre = &members.iter().find(|m| m.0 == to)?.1;
                    (centre.len() != dim || dot(&prints[k * dim..(k + 1) * dim], centre) >= TYPICAL).then(|| RegroupMove { key: f.key.clone(), n: f.n, from: f.person, to })
                })
                .collect::<Vec<_>>()
        })
        .collect();
    RegroupPlan { moves, skipped }
}

/// How alike a set of faces is (prints laid out one after another, worked out on all cores): the median, over its faces, of how alike each is to its three
/// closest others. 0 for fewer than three faces.
fn consistency_flat(prints: &[f32], dim: usize) -> f32 {
    use rayon::prelude::*;
    let count = prints.len() / dim;
    if count < 3 {
        return 0.0;
    }
    let mut each: Vec<f32> = (0..count)
        .into_par_iter()
        .map(|i| {
            let a = &prints[i * dim..(i + 1) * dim];
            let mut top = Top3::new();
            for (j, b) in prints.chunks_exact(dim).enumerate() {
                if j != i {
                    top.add(dot(a, b));
                }
            }
            top.mean(count - 1)
        })
        .collect();
    each.sort_by(|x, y| x.total_cmp(y));
    each[each.len() / 2]
}

/// How well each face fits a person: likeness to the person's average face, and the average
/// likeness to its three most alike faces among the others (a face that fits nobody in the set
/// scores low on both).
fn fit(faces: &[&Face], centre: &[f32]) -> Vec<(f32, f32)> {
    faces
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let mut best = [f32::MIN; 3];
            for (j, b) in faces.iter().enumerate() {
                if i == j {
                    continue;
                }
                let s = crate::faces::similarity_of(&a.print, &b.print);
                if s > best[2] {
                    best[2] = s;
                    best.sort_by(|x, y| y.total_cmp(x));
                }
            }
            let known: Vec<f32> = best.iter().copied().filter(|s| *s > f32::MIN).collect();
            let near = if known.is_empty() { 0.0 } else { known.iter().sum::<f32>() / known.len() as f32 };
            (crate::faces::similarity_of(&a.print, centre), near)
        })
        .collect()
}

fn file(name: &str) -> Option<PathBuf> {
    crate::settings::settings_dir().map(|d| d.join(name))
}

/// Where a face's small picture is kept (for the People list).
pub fn face_thumb(key: &str, n: u8) -> Option<PathBuf> {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    file("thumbs").map(|d| d.join(format!("face-{hash:016x}-{n}.jpg")))
}

/// Find the faces in a photo's preview and fingerprint them; also saves each face's small
/// picture. Slow (about a tenth of a second): call it without holding the people lock.
///
/// Small faces are fingerprinted from the photo's large preview (`photo`), not from `pic`.
/// Measured on 657 named faces: at 24 to 32 pixels across in `pic`, Find more recognised 39% of
/// them from `pic` and 79% from the large preview; above 90 pixels it makes little difference.
pub fn find_faces_in(pic: &image::RgbImage, k: &str, photo: &Path) -> Vec<(u8, [f32; 4], Vec<f32>)> {
    const SMALL: f32 = 90.0;
    const LARGE: u32 = 6000;
    let (w, h) = (pic.width() as usize, pic.height() as usize);
    let Ok(found) = crate::skin::faces(pic.as_raw(), w, h) else { return Vec::new() };
    let mut out = Vec::new();
    let mut large: Option<Option<image::RgbImage>> = None;
    for (n, f) in found.iter().enumerate().filter(|(_, f)| f.w >= 24.0 && f.h >= 24.0) {
        let mut close = None;
        if f.w < SMALL {
            // Read once, and only for photos with small faces; of use only when really bigger.
            let big = large.get_or_insert_with(|| crate::filmstrip::preview_large(photo, LARGE).filter(|b| b.width() as usize > w * 5 / 4 && (b.width() as f32 / b.height() as f32 - w as f32 / h as f32).abs() < 0.03));
            close = big.as_ref().and_then(|b| fingerprint_close(b, [f.x / w as f32, f.y / h as f32, f.w / w as f32, f.h / h as f32]));
        }
        let Some(print) = close.or_else(|| crate::faces::fingerprint(pic.as_raw(), w, h, &f.landmarks).ok()) else { continue };
        if let Some(thumb) = face_thumb(k, n as u8) {
            let side = f.w.max(f.h) * 1.3;
            let (cx, cy) = (f.x + f.w / 2.0, f.y + f.h / 2.0);
            let (x0, y0) = ((cx - side / 2.0).max(0.0) as u32, (cy - side / 2.0).max(0.0) as u32);
            let s = (side as u32).min(pic.width().saturating_sub(x0)).min(pic.height().saturating_sub(y0)).max(1);
            let crop = image::imageops::crop_imm(pic, x0, y0, s, s).to_image();
            let small = image::imageops::thumbnail(&crop, 64, 64);
            if let Some(dir) = thumb.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = small.save(&thumb);
        }
        out.push((n as u8, [f.x / w as f32, f.y / h as f32, f.w / w as f32, f.h / h as f32], print));
    }
    out
}

/// The fingerprint of the face at `area` (fractions of the picture), taken from a bigger picture
/// of the same photo: the face is found again in a close crop, so its eyes, nose and mouth are
/// placed precisely, and measured from all the detail there is.
pub fn fingerprint_close(big: &image::RgbImage, area: [f32; 4]) -> Option<Vec<f32>> {
    let (bw, bh) = (big.width() as f32, big.height() as f32);
    let (fx, fy, fw, fh) = (area[0] * bw, area[1] * bh, area[2] * bw, area[3] * bh);
    // The face with as much again around it.
    let side = fw.max(fh) * 2.5;
    let (x0, y0) = ((fx + fw / 2.0 - side / 2.0).max(0.0), (fy + fh / 2.0 - side / 2.0).max(0.0));
    let (cw, ch) = (side.min(bw - x0) as u32, side.min(bh - y0) as u32);
    if cw < 16 || ch < 16 {
        return None;
    }
    let crop = image::imageops::crop_imm(big, x0 as u32, y0 as u32, cw, ch).to_image();
    // About 400 pixels across: the face about 160, what the finder and the fingerprint like.
    let k = 400.0 / side;
    let filter = if k < 1.0 { image::imageops::FilterType::Triangle } else { image::imageops::FilterType::CatmullRom };
    let crop = image::imageops::resize(&crop, ((cw as f32 * k) as u32).max(1), ((ch as f32 * k) as u32).max(1), filter);
    let (w, h) = (crop.width() as usize, crop.height() as usize);
    let found = crate::skin::faces(crop.as_raw(), w, h).ok()?;
    // The one where the face was, not a neighbour's.
    let (cx, cy) = ((fx + fw / 2.0 - x0) * k, (fy + fh / 2.0 - y0) * k);
    let face = found.iter().min_by(|a, b| {
        let d = |f: &crate::skin::Face| (f.x + f.w / 2.0 - cx).hypot(f.y + f.h / 2.0 - cy);
        d(a).total_cmp(&d(b))
    })?;
    if (face.x + face.w / 2.0 - cx).hypot(face.y + face.h / 2.0 - cy) > fw.max(fh) * k * 0.35 {
        return None;
    }
    crate::faces::fingerprint(crop.as_raw(), w, h, &face.landmarks).ok()
}

impl People {
    pub fn load() -> Self {
        let mut p = People::default();
        let places = crate::store::places();
        p.face_files = places.iter().map(|pl| crate::store::Files::at(pl, "faces")).collect();
        p.people_files = places.iter().map(|pl| crate::store::Files::at(pl, "people")).collect();
        if p.face_files.iter().any(|f| f.exists()) || p.people_files.iter().any(|f| f.exists()) {
            p.read_files();
        } else if file("faces.tsv").is_some_and(|f| f.is_file()) {
            // A library from before the per-folder files: read it and write it the new way. The
            // old files stay as they are, so an older Develop still finds its library.
            p.read_old();
            p.changed = true;
            p.save();
        }
        p.read_set_aside();
        p.strangers = crate::strangers::Strangers::load(places, |key| p.seen.get(key).map(|s| s.0.clone()));
        p
    }

    fn read_files(&mut self) {
        // People: from every place; where two places differ, the newest naming wins.
        let mut found: std::collections::HashMap<String, PersonFile> = std::collections::HashMap::new();
        for files in &mut self.people_files {
            for (_, text) in files.read_all() {
                if let Some(pf) = parse_person(&text) {
                    if found.get(&pf.uid).map_or(true, |had| pf.named.0 > had.named.0) {
                        found.insert(pf.uid.clone(), pf);
                    }
                }
            }
        }
        let mut ids: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        for (_, pf) in found {
            if pf.centre.is_empty() {
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            ids.insert(pf.uid.clone(), id);
            self.people.push(Person { id, name: pf.name, centre: pf.centre, uid: pf.uid, named: pf.named });
        }
        // Faces: each place's folder files.
        for i in 0..self.face_files.len() {
            let place = self.face_files[i].place.clone();
            for (_, text) in self.face_files[i].read_all() {
                self.take_folder_text(&place, &text, &mut ids);
            }
        }
        // Unnamed groups' average faces, from their faces (all in one pass: group by group
        // took half a minute in a library of 60,000 faces).
        let rebuild: Vec<u32> = self.people.iter().filter(|p| p.centre.is_empty()).map(|p| p.id).collect();
        self.recentre_all(&rebuild);
        self.people.retain(|p| !p.centre.is_empty() && p.centre.iter().any(|v| *v != 0.0) || p.name.is_some());
        self.reset_summaries();
    }

    /// Take in one folder's faces file.
    fn take_folder_text(&mut self, place: &crate::store::Place, text: &str, ids: &mut std::collections::HashMap<String, u32>) {
        let today = crate::store::today();
        let mut folder = PathBuf::new();
        let mut where_: std::collections::HashMap<String, PathBuf> = std::collections::HashMap::new();
        // The photos before the faces, whatever order the file has them in (0.5.0 to 0.5.4 wrote
        // merged files with the faces first).
        let (faces, rest): (Vec<&str>, Vec<&str>) = text.lines().partition(|l| l.starts_with("F\t"));
        for line in rest.into_iter().chain(faces) {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["folder", path] => {
                    folder = place.folder(path);
                }
                ["P", key, name, day] => {
                    let photo = folder.join(name);
                    where_.insert((*key).to_owned(), photo.clone());
                    self.seen.insert((*key).to_owned(), (photo, day.parse().unwrap_or(today)));
                }
                ["F", key, n, area, print, person, not] => {
                    let area: Vec<f32> = area.split(',').filter_map(|v| v.parse().ok()).collect();
                    let Some(photo) = where_.get(*key) else { continue };
                    if area.len() != 4 || person.is_empty() {
                        continue;
                    }
                    // An unnamed group has no file of its own: it is rebuilt from its faces.
                    let person = match ids.get(*person) {
                        Some(&id) => id,
                        None => {
                            let id = self.next_id;
                            self.next_id += 1;
                            ids.insert((*person).to_owned(), id);
                            let mut group = Person::new(id, Vec::new());
                            group.uid = (*person).to_owned();
                            self.people.push(group);
                            id
                        }
                    };
                    let n: u8 = n.parse().unwrap_or(0);
                    if not.split(',').any(|u| u == SURE) {
                        self.sure.insert(((*key).to_owned(), n), person);
                    }
                    // Versions before 0.5.5 could note a face as not the very person it is with.
                    let not = not.split(',').filter_map(|u| ids.get(u).copied()).filter(|u| *u != person).collect();
                    self.faces.push(Face { key: (*key).to_owned(), n, photo: photo.clone(), area: [area[0], area[1], area[2], area[3]], print: crate::store::unpack(print), person, not });
                }
                _ => {}
            }
        }
    }

    /// The ids of the people known now, by their file ids.
    fn ids(&self) -> std::collections::HashMap<String, u32> {
        self.people.iter().map(|p| (p.uid.clone(), p.id)).collect()
    }

    /// Tell each place's files what their folders hold now (after reading).
    fn reset_summaries(&mut self) {
        let all: std::collections::HashMap<PathBuf, u64> = self.summaries(None).into_iter().map(|(f, (h, _))| (f, h)).collect();
        let places: Vec<crate::store::Place> = self.face_files.iter().map(|f| f.place.clone()).collect();
        for (i, files) in self.face_files.iter_mut().enumerate() {
            let mine: std::collections::HashMap<PathBuf, u64> = all.iter().filter(|(f, _)| crate::store::place_of(&places, f) == i).map(|(f, h)| (f.clone(), *h)).collect();
            files.set_summaries(&mine);
        }
    }

    /// What this copy knows of the files of `kind` in a shared place (its `.develop` folder is
    /// `data`), to look for the ones other computers changed (see `store::changed_since`). None
    /// while something here is still to be written: that is merged with theirs first.
    pub fn known_files(&mut self, data: &Path, kind: &str) -> Option<crate::store::Known> {
        self.save();
        if self.saver.as_ref().is_some_and(|s| s.busy.load(std::sync::atomic::Ordering::Acquire) > 0) {
            return None;
        }
        let files = if kind == "people" { &self.people_files } else { &self.face_files };
        files.iter().find(|f| f.place.data == data).map(|f| f.known())
    }

    /// Take in files of `kind` that other computers changed in a shared place, all in one go.
    /// Returns whether anything here changed.
    pub fn take_changes(&mut self, data: &Path, kind: &str, found: Vec<crate::store::Found>) -> bool {
        if kind == "people" {
            let Some(files) = self.people_files.iter_mut().find(|f| f.place.data == data) else { return false };
            let theirs: Vec<PersonFile> = found.into_iter().filter_map(|f| files.take(f).flatten()).filter_map(|t| parse_person(&t)).collect();
            let mut changed = false;
            for pf in theirs {
                match self.people.iter_mut().find(|p| p.uid == pf.uid) {
                    Some(p) if pf.named.0 > p.named.0 => {
                        p.name = pf.name;
                        p.named = pf.named;
                    }
                    Some(_) => continue,
                    None => {
                        let id = self.next_id;
                        self.next_id += 1;
                        self.people.push(Person { id, name: pf.name, centre: pf.centre, uid: pf.uid, named: pf.named });
                    }
                }
                changed = true;
            }
            return changed;
        }
        let Some(files) = self.face_files.iter_mut().find(|f| f.place.data == data) else { return false };
        let place = files.place.clone();
        let (mut texts, mut gone) = (Vec::new(), std::collections::HashSet::new());
        for f in found {
            let name = f.name().to_owned();
            match files.take(f) {
                Some(Some(text)) => texts.push(text),
                Some(None) => drop(gone.insert(name)),
                None => {}
            }
        }
        if texts.is_empty() && gone.is_empty() {
            return false;
        }
        self.replace_folders(&place, &texts, &gone);
        true
    }

    /// Put these folders' faces files in the place of what was known for the folders, and forget
    /// the folders whose files are `gone`. However many there are, each photo and face is gone
    /// through a few times at most.
    fn replace_folders(&mut self, place: &crate::store::Place, texts: &[String], gone: &std::collections::HashSet<String>) {
        use std::collections::{HashMap, HashSet};
        let mut folders: HashSet<PathBuf> = HashSet::new();
        let mut keys: HashSet<&str> = HashSet::new();
        for line in texts.iter().flat_map(|t| t.lines()) {
            if let Some(path) = line.strip_prefix("folder\t") {
                folders.insert(place.folder(path));
            } else if let Some(photo) = line.strip_prefix("P\t") {
                keys.extend(photo.split('\t').next());
            }
        }
        // Folders with something here that is not written yet stay to be written.
        let places: Vec<crate::store::Place> = self.face_files.iter().map(|f| f.place.clone()).collect();
        let unsaved: HashSet<PathBuf> = if self.changed {
            self.summaries(None).into_iter().filter(|(f, (h, _))| self.face_files[crate::store::place_of(&places, f)].unsaved(f, *h)).map(|(f, _)| f).collect()
        } else {
            HashSet::new()
        };
        // Out go those folders' photos, and photos that are in one of them now.
        let mut going: HashMap<PathBuf, bool> = HashMap::new();
        let mut touched = folders.clone();
        let mut out: HashSet<String> = HashSet::new();
        for (key, (photo, _)) in &self.seen {
            let Some(folder) = photo.parent() else { continue };
            let goes = match going.get(folder) {
                Some(&g) => g,
                None => {
                    let g = folders.contains(folder) || !gone.is_empty() && place.holds(folder) && gone.contains(&place.file_name(folder));
                    going.insert(folder.to_path_buf(), g);
                    g
                }
            };
            if goes || keys.contains(key.as_str()) {
                out.insert(key.clone());
                if !touched.contains(folder) {
                    touched.insert(folder.to_path_buf());
                }
            }
        }
        let mut people: HashSet<u32> = HashSet::new();
        self.seen.retain(|k, _| !out.contains(k));
        self.sure.retain(|(k, _), _| !out.contains(k));
        self.faces.retain(|f| {
            let goes = out.contains(&f.key) || keys.contains(f.key.as_str());
            if goes {
                people.insert(f.person);
            }
            !goes
        });
        let before = self.faces.len();
        let mut ids = self.ids();
        for text in texts {
            self.take_folder_text(place, text, &mut ids);
        }
        // Unnamed groups that changed: their average faces again. Those left empty go.
        people.extend(self.faces[before..].iter().map(|f| f.person));
        let again: Vec<u32> = self.people.iter().filter(|p| p.name.is_none() && people.contains(&p.id)).map(|p| p.id).collect();
        self.recentre_all(&again);
        let used: HashSet<u32> = self.faces.iter().map(|f| f.person).collect();
        self.people.retain(|p| used.contains(&p.id) || p.name.is_some());
        let now: Vec<(PathBuf, u64)> = self.summaries(Some(&touched)).into_iter().map(|(f, (h, _))| (f, h)).collect();
        for (folder, hash) in now {
            if folders.contains(&folder) || !unsaved.contains(&folder) {
                self.face_files[crate::store::place_of(&places, &folder)].set_summary(&folder, hash);
            }
        }
        self.cache.replace(None);
    }

    /// Keep the data in these places from now on (a library stopped being shared here), and
    /// write everything there: what was in the shared folder is copied to this computer.
    pub fn use_places(&mut self, places: &[crate::store::Place]) {
        self.strangers.use_places(places);
        self.face_files = crate::store::Files::for_places(std::mem::take(&mut self.face_files), places, "faces");
        self.people_files = crate::store::Files::for_places(std::mem::take(&mut self.people_files), places, "people");
        self.save_all();
    }

    /// Write everything again, each folder to the place that keeps it now (after a library
    /// became shared: its data moves from this computer to the shared folder).
    pub fn save_all(&mut self) {
        self.changed = true;
        self.save();
    }

    /// Write everything again, here and now, saying first how many files that takes (for
    /// sharing's progress bar).
    pub fn save_all_counted(&mut self, planned: &dyn Fn(usize)) {
        self.write_set_aside();
        let job = self.plan_save();
        planned(job.people.iter().chain(&job.faces).map(|p| p.write.len()).sum());
        let done = job.write();
        self.finish_save(done);
    }

    /// Where each named person was last named (computer, seconds since 1970): for "named on …".
    pub fn named_on(&self, id: u32) -> Option<(String, u64)> {
        self.people.iter().find(|p| p.id == id).filter(|p| !p.named.1.is_empty()).map(|p| (p.named.1.clone(), p.named.0))
    }

    /// Per photo folder: a cheap summary of what its file holds (photos, days, faces' people and
    /// boxes; fingerprints never change once found), and its photos' keys. `only` these folders,
    /// or all.
    fn summaries(&self, only: Option<&std::collections::HashSet<PathBuf>>) -> std::collections::HashMap<PathBuf, (u64, Vec<&str>)> {
        self.summaries_with(&self.by_key(), only)
    }

    /// The faces by their photos' keys (`of_key` finds those of one).
    fn by_key(&self) -> Vec<&Face> {
        use rayon::prelude::*;
        let mut faces: Vec<&Face> = self.faces.iter().collect();
        faces.par_sort_by(|a, b| a.key.cmp(&b.key));
        faces
    }

    fn summaries_with(&self, by_key: &[&Face], only: Option<&std::collections::HashSet<PathBuf>>) -> std::collections::HashMap<PathBuf, (u64, Vec<&str>)> {
        use rayon::prelude::*;
        let uid: std::collections::HashMap<u32, &str> = self.people.iter().map(|p| (p.id, p.uid.as_str())).collect();
        let sure = &self.sure;
        let mut folders: std::collections::HashMap<&Path, Vec<(&str, &Path, u32)>> = std::collections::HashMap::new();
        for (k, (photo, day)) in &self.seen {
            let Some(folder) = photo.parent() else { continue };
            if only.map_or(true, |o| o.contains(folder)) {
                folders.entry(folder).or_default().push((k, photo, *day));
            }
        }
        // (All of it for a big library on every save, so on all cores.)
        let done: Vec<(PathBuf, u64, Vec<(&str, &Path, u32)>)> = folders.into_par_iter().map(|(folder, mut photos)| {
            photos.sort_unstable();
            let mut hash = crate::store::HASH_START;
            for (k, photo, day) in &photos {
                crate::store::mix(&mut hash, &format!("{k}|{}|{day}", photo.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
                for f in of_key(by_key, k) {
                    let mut not: Vec<&str> = f.not.iter().filter_map(|n| uid.get(n).copied()).collect();
                    if !sure.is_empty() && sure.get(&(f.key.clone(), f.n)) == Some(&f.person) {
                        not.push(SURE);
                    }
                    crate::store::mix(&mut hash, &format!("{}|{}|{:?}|{}", f.n, uid.get(&f.person).unwrap_or(&""), f.area, not.join(",")));
                }
            }
            (folder.to_path_buf(), hash, photos)
        }).collect();
        done.into_iter().map(|(folder, hash, photos)| (folder, (hash, photos.into_iter().map(|p| p.0).collect()))).collect()
    }

    /// The single-file store of 0.4.x (`people.tsv`, `faces.tsv`).
    fn read_old(&mut self) {
        let today = crate::store::today();
        if let Some(text) = file("people.tsv").and_then(|f| std::fs::read_to_string(f).ok()) {
            for line in text.lines() {
                let f: Vec<&str> = line.split('\t').collect();
                if f.len() == 3 {
                    let id = f[0].parse().unwrap_or(0);
                    self.next_id = self.next_id.max(id + 1);
                    let mut person = Person::new(id, unhex(f[2]));
                    person.name = (!f[1].is_empty()).then(|| f[1].to_owned());
                    self.people.push(person);
                }
            }
        }
        if let Some(text) = file("faces.tsv").and_then(|f| std::fs::read_to_string(f).ok()) {
            let mut no_faces = Vec::new();
            for line in text.lines() {
                let f: Vec<&str> = line.split('\t').collect();
                if f.len() == 1 && !f[0].is_empty() {
                    no_faces.push(f[0].to_owned()); // a photo without faces (no path in this format)
                } else if f.len() == 6 || f.len() == 7 {
                    let area: Vec<f32> = f[3].split(',').filter_map(|v| v.parse().ok()).collect();
                    if area.len() == 4 {
                        let photo = PathBuf::from(f[2]);
                        self.seen.insert(f[0].to_owned(), (photo.clone(), today));
                        self.faces.push(Face { key: f[0].to_owned(), n: f[1].parse().unwrap_or(0), photo, area: [area[0], area[1], area[2], area[3]], print: unhex(f[4]), person: f[5].parse().unwrap_or(0), not: f.get(6).map(|s| s.split(',').filter_map(|v| v.parse().ok()).collect()).unwrap_or_default() });
                    }
                }
            }
            // Photos without faces had no path then; the library's own index has it.
            if !no_faces.is_empty() {
                let places = crate::library::index_paths();
                for k in no_faces {
                    if let Some(photo) = places.get(&k) {
                        self.seen.insert(k, (photo.clone(), today));
                    }
                }
            }
        }
    }

    /// The faces set aside (see `set_aside`), as a file of this computer's.
    fn write_set_aside(&mut self) {
        if !self.aside_changed {
            return;
        }
        self.aside_changed = false;
        let Some(path) = file("set-aside.tsv") else { return };
        if self.set_aside.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        let uid: std::collections::HashMap<u32, &str> = self.people.iter().map(|p| (p.id, p.uid.as_str())).collect();
        let mut text = String::new();
        let mut olds: Vec<&String> = self.set_aside.keys().collect();
        olds.sort();
        for old in olds {
            let (faces, pending) = &self.set_aside[old];
            text.push_str(&format!("S\t{old}\t{}\n", pending.join("\t")));
            for f in faces {
                let not: Vec<&str> = f.not.iter().filter_map(|n| uid.get(n).copied()).collect();
                text.push_str(&format!("F\t{}\t{:.4},{:.4},{:.4},{:.4}\t{}\t{}\t{}\t{}\n", f.n, f.area[0], f.area[1], f.area[2], f.area[3], crate::store::pack(&f.print), uid.get(&f.person).unwrap_or(&""), not.join(","), f.photo.display()));
            }
        }
        let temp = path.with_extension("tmp");
        if std::fs::write(&temp, text).is_ok() {
            let _ = std::fs::rename(&temp, &path);
        }
    }

    /// Read `set-aside.tsv` back (after the people are known).
    fn read_set_aside(&mut self) {
        let Some(text) = file("set-aside.tsv").and_then(|f| std::fs::read_to_string(f).ok()) else { return };
        let ids = self.ids();
        let mut current: Option<String> = None;
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["S", old, pending @ ..] => {
                    let pending: Vec<String> = pending.iter().filter(|p| !p.is_empty()).map(|p| (*p).to_owned()).collect();
                    self.set_aside.insert((*old).to_owned(), (Vec::new(), pending));
                    current = Some((*old).to_owned());
                }
                ["F", n, area, print, person, not, photo] => {
                    let area: Vec<f32> = area.split(',').filter_map(|v| v.parse().ok()).collect();
                    let (Some(old), 4) = (current.as_ref(), area.len()) else { continue };
                    // A group gone meanwhile: the face finds its person afresh when found again.
                    let person = ids.get(*person).copied().unwrap_or(u32::MAX);
                    let not = not.split(',').filter_map(|u| ids.get(u).copied()).collect();
                    let face = Face { key: old.clone(), n: n.parse().unwrap_or(0), photo: PathBuf::from(photo), area: [area[0], area[1], area[2], area[3]], print: crate::store::unpack(print), person, not };
                    if let Some(entry) = self.set_aside.get_mut(old) {
                        entry.0.push(face);
                    }
                }
                _ => {}
            }
        }
        self.set_aside.retain(|_, (faces, pending)| !faces.is_empty() && !pending.is_empty());
    }

    pub fn save(&mut self) {
        // While sharing writes the library in the background, this copy waits (and is read
        // again afterwards).
        if crate::library::saving_held() {
            return;
        }
        self.write_set_aside();
        if !self.changed {
            return;
        }
        let Some(saver) = &self.saver else {
            let done = self.plan_save().write();
            self.finish_save(done);
            return;
        };
        // One save at a time: changes made meanwhile are saved when this one is taken back in.
        if saver.busy.load(std::sync::atomic::Ordering::Acquire) > 0 {
            return;
        }
        let busy = saver.busy.clone();
        let jobs = saver.jobs.clone();
        let job = self.plan_save();
        busy.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        if let Err(back) = jobs.send(job) {
            busy.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
            self.saver = None;
            let done = back.0.write();
            self.finish_save(done);
        }
    }

    /// Save in the background from now on: a thread writes what `save` plans, then takes it back
    /// in under the lock (briefly).
    pub fn start_saver(people: &std::sync::Arc<std::sync::Mutex<People>>) {
        let Ok(mut p) = people.lock() else { return };
        if p.saver.is_some() {
            return;
        }
        let (jobs, rx) = std::sync::mpsc::channel::<SaveJob>();
        let busy = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let weak = std::sync::Arc::downgrade(people);
        let left = busy.clone();
        std::thread::spawn(move || {
            for job in rx {
                let done = job.write();
                let Some(people) = weak.upgrade() else { return };
                let mut p = people.lock().unwrap_or_else(|e| e.into_inner());
                left.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                p.finish_save(done);
                // Changes made while this was being written.
                p.save();
            }
        });
        p.saver = Some(Saver { jobs, busy });
    }

    /// Wait until saves handed to the background are written (for quitting), at most `limit`.
    /// Call without holding the lock.
    pub fn wait_saved(people: &std::sync::Arc<std::sync::Mutex<People>>, limit: std::time::Duration) {
        let busy = match people.lock() {
            Ok(p) => p.saver.as_ref().map(|s| s.busy.clone()),
            Err(_) => None,
        };
        let Some(busy) = busy else { return };
        let start = std::time::Instant::now();
        while busy.load(std::sync::atomic::Ordering::Acquire) > 0 && start.elapsed() < limit {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// Quitting: wait for the background save, then save what is left here, at once.
    pub fn save_before_quitting(people: &std::sync::Arc<std::sync::Mutex<People>>) {
        let start = std::time::Instant::now();
        while CHANGES.load(std::sync::atomic::Ordering::Acquire) > 0 && start.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Self::wait_saved(people, std::time::Duration::from_secs(20));
        if let Ok(mut p) = people.lock() {
            p.saver = None;
            p.save();
        }
    }

    /// The first half of a save, with no disk work: every file's text.
    fn plan_save(&mut self) -> SaveJob {
        self.changed = false;
        // One file per named person, in every place (the shared library, and this computer's
        // copy for when it can't be reached); unnamed groups are rebuilt from their faces.
        let mut texts = std::collections::HashMap::new();
        for p in self.people.iter().filter(|p| p.name.is_some()) {
            let text = format!("person\t{}\nname\t{}\ncentre\t{}\nnamed\t{}\t{}\n", p.uid, p.name.as_deref().unwrap_or(""), crate::store::pack(&p.centre), p.named.0, p.named.1);
            texts.insert(format!("{}.tsv", p.uid), text);
        }
        let people = self.people_files.iter().filter_map(|f| f.plan_all(texts.clone())).collect();
        // One file per photo folder, in the place that keeps it: each photo looked at, then its
        // faces. Only folders whose summary changed are written; a shared file another computer
        // changed meanwhile is merged with it. This computer's own files last: what moves to a
        // shared folder is written there before it is removed here.
        let places: Vec<crate::store::Place> = self.face_files.iter().map(|f| f.place.clone()).collect();
        let by_key = self.by_key();
        let summaries = self.summaries_with(&by_key, None);
        let uid: std::collections::HashMap<u32, &str> = self.people.iter().map(|p| (p.id, p.uid.as_str())).collect();
        let mut faces = Vec::new();
        for (i, files) in self.face_files.iter().enumerate().rev() {
            let place = files.place.clone();
            let hashes: std::collections::HashMap<PathBuf, u64> = summaries.iter().filter(|(f, _)| crate::store::place_of(&places, f) == i).map(|(f, (h, _))| (f.clone(), *h)).collect();
            let text = |folder: &Path| -> String {
                let mut text = format!("folder\t{}\n", place.written(folder));
                for k in summaries.get(folder).map(|(_, keys)| keys.as_slice()).unwrap_or(&[]) {
                    let (photo, day) = &self.seen[*k];
                    text.push_str(&format!("P\t{k}\t{}\t{day}\n", photo.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
                    for f in of_key(&by_key, k) {
                        let Some(person) = uid.get(&f.person) else { continue };
                        let mut not: Vec<&str> = f.not.iter().filter_map(|n| uid.get(n).copied()).collect();
                        if self.is_sure(f) {
                            not.push(SURE);
                        }
                        text.push_str(&format!("F\t{}\t{}\t{:.4},{:.4},{:.4},{:.4}\t{}\t{person}\t{}\n", f.key, f.n, f.area[0], f.area[1], f.area[2], f.area[3], crate::store::pack(&f.print), not.join(",")));
                    }
                }
                text
            };
            if let Some(plan) = files.plan_folders(&hashes, text) {
                faces.push(plan);
            }
        }
        SaveJob { people, faces }
    }

    /// The last half of a save: take in what was written, the names given on another computer
    /// meanwhile, and what another computer changed in a shared faces file (merged).
    fn finish_save(&mut self, done: SaveDone) {
        for (place, written) in &done.people {
            if let Some(files) = self.people_files.iter_mut().find(|f| f.place == *place) {
                files.take_written(written);
            }
            for theirs in written.kept.iter().filter_map(|(_, text)| parse_person(text)) {
                if let Some(p) = self.people.iter_mut().find(|p| p.uid == theirs.uid) {
                    if theirs.named.0 > p.named.0 {
                        p.name = theirs.name;
                        p.named = theirs.named;
                        self.cache.replace(None);
                    }
                }
            }
        }
        for (place, written) in done.faces {
            if let Some(files) = self.face_files.iter_mut().find(|f| f.place == place) {
                files.take_written(&written);
            }
            if !written.merged.is_empty() {
                self.replace_folders(&place, &written.merged, &Default::default());
            }
        }
    }

    /// Whether each photo's faces were looked for already, for many photos at once (a library
    /// pass). Notes where each photo is now, if it moved, and moves its faces with it: the faces
    /// are filed by photo once, rather than gone through for every photo (200,000 photos and
    /// 100,000 faces kept a processor core busy through each pass). The day a photo was last
    /// seen is refreshed weekly (it only matters after 30 days missing), so a pass does not
    /// rewrite every folder's file every day. Also counts the photos found at a place other
    /// than the one noted, for measuring. Keys noted before that no photo has now are matched
    /// to the photos first (see `rekey`); `readable` says whether a folder could be read.
    pub fn known_all<'a>(&mut self, photos: impl Iterator<Item = (&'a Path, &'a str)>, readable: impl Fn(&Path) -> bool) -> (Vec<bool>, usize) {
        let today = crate::store::today();
        let photos: Vec<(&Path, &str)> = photos.collect();
        let plan = rekey(&photos, self.seen.iter().map(|(k, (p, _))| (k.as_str(), p.as_path())), readable);
        self.apply_rekey(plan);
        let mut by_key: std::collections::HashMap<String, Vec<usize>> = std::collections::HashMap::new();
        for (i, f) in self.faces.iter().enumerate() {
            by_key.entry(f.key.clone()).or_default().push(i);
        }
        // A copy of a photo in another folder has the same key. When the place noted is in this
        // pass too, the photo did not move: there are two copies, and the faces stay where they
        // were found (rather than going back and forth between the copies every pass).
        let listed: std::collections::HashSet<&Path> = photos.iter().map(|p| p.0).collect();
        let mut moved_count = 0;
        let out = photos
            .into_iter()
            .map(|(photo, k)| {
                let Some((was, day)) = self.seen.get_mut(k) else { return false };
                let moved = was.as_path() != photo && !listed.contains(was.as_path());
                if moved || *day + 7 <= today {
                    *day = today;
                    self.changed = true;
                }
                if moved {
                    *was = photo.to_path_buf();
                    moved_count += 1;
                    for &i in by_key.get(k).map(Vec::as_slice).unwrap_or(&[]) {
                        self.faces[i].photo = photo.to_path_buf();
                    }
                }
                true
            })
            .collect();
        (out, moved_count)
    }

    /// Rename and set aside as `rekey` worked out.
    fn apply_rekey(&mut self, plan: Rekey) {
        if plan == Rekey::default() {
            return;
        }
        crate::timing(&format!("rekey: {} keys renamed, {} unclear", plan.renamed.len(), plan.unclear.len()), std::time::Instant::now());
        self.changed = true;
        let renamed: std::collections::HashMap<String, String> = plan.renamed.into_iter().collect();
        for (old, new) in &renamed {
            if let Some(entry) = self.seen.remove(old) {
                self.seen.insert(new.clone(), entry);
            }
        }
        let unclear: std::collections::HashMap<String, Vec<String>> = plan.unclear.into_iter().collect();
        for old in unclear.keys() {
            self.seen.remove(old);
        }
        let mut kept = Vec::with_capacity(self.faces.len());
        for mut f in std::mem::take(&mut self.faces) {
            if let Some(new) = renamed.get(&f.key) {
                f.key = new.clone();
                kept.push(f);
            } else if let Some(pending) = unclear.get(&f.key) {
                let entry = self.set_aside.entry(f.key.clone()).or_insert_with(|| (Vec::new(), pending.clone()));
                entry.0.push(f);
            } else {
                kept.push(f);
            }
        }
        self.faces = kept;
        // Photos with no faces set aside need nothing carried over.
        self.set_aside.retain(|_, (faces, pending)| !faces.is_empty() && !pending.is_empty());
        self.aside_changed = true;
    }

    /// File faces found by `find_faces`.
    pub fn add_faces(&mut self, photo: &Path, k: &str, found: Vec<(u8, [f32; 4], Vec<f32>)>) {
        self.seen.insert(k.to_owned(), (photo.to_path_buf(), crate::store::today()));
        self.changed = true;
        // Faces set aside for this photo (see `apply_rekey`): a face found again is the same
        // face (its fingerprint all but identical), and keeps who it was and who it isn't.
        let mut aside: Vec<Face> = Vec::new();
        let waiting: Vec<String> = self.set_aside.iter().filter(|(_, (_, pending))| pending.iter().any(|p| p == k)).map(|(o, _)| o.clone()).collect();
        for o in &waiting {
            if let Some((faces, pending)) = self.set_aside.get_mut(o) {
                aside.extend(faces.iter().cloned());
                pending.retain(|p| p != k);
            }
        }
        for (n, area, print) in found {
            let same = aside
                .iter()
                .enumerate()
                .map(|(i, f)| (i, crate::faces::similarity_of(&f.print, &print)))
                .filter(|(_, s)| *s >= SAME_FACE)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| aside.swap_remove(i));
            let (person, not) = match same {
                Some(f) if self.people.iter().any(|p| p.id == f.person) => {
                    // Taken from where it was set aside: it is here now.
                    for o in &waiting {
                        if let Some((faces, _)) = self.set_aside.get_mut(o) {
                            faces.retain(|x| x.print != f.print);
                        }
                    }
                    (f.person, f.not)
                }
                _ => (self.assign(&print), Vec::new()),
            };
            self.faces.push(Face { key: k.to_owned(), n, photo: photo.to_path_buf(), area, print, person, not });
        }
        if !waiting.is_empty() {
            self.set_aside.retain(|_, (faces, pending)| !faces.is_empty() && !pending.is_empty());
            self.aside_changed = true;
        }
    }

    /// The person a new face belongs to. Being like a group's average face is not enough: the
    /// average of many different faces is a little like everyone, and such a group took in more
    /// and more strangers. It must also be like the group's own faces (the three closest), and
    /// to join someone named without being asked, as clearly theirs as Find more wants. Else it
    /// starts a group of its own.
    fn assign(&mut self, print: &[f32]) -> u32 {
        let near_centre: std::collections::HashSet<u32> = self.people.iter().filter(|p| p.centre.len() == print.len() && dot(&p.centre, print) >= crate::faces::SAME_PERSON_GROUP).map(|p| p.id).collect();
        let named: std::collections::HashSet<u32> = self.people.iter().filter(|p| p.name.is_some()).map(|p| p.id).collect();
        let mut near: std::collections::HashMap<u32, (Top3, usize)> = std::collections::HashMap::new();
        if !near_centre.is_empty() {
            for f in self.faces.iter().filter(|f| f.print.len() == print.len() && (near_centre.contains(&f.person) || named.contains(&f.person))) {
                let e = near.entry(f.person).or_insert((Top3::new(), 0));
                e.0.add(dot(&f.print, print));
                e.1 += 1;
            }
        }
        let mut known: Vec<(u32, f32)> = near.iter().filter(|(id, _)| named.contains(id)).map(|(id, (t, n))| (*id, t.mean(*n))).collect();
        known.sort_by(|a, b| b.1.total_cmp(&a.1));
        let theirs = known.first().filter(|(id, s)| near_centre.contains(id) && *s >= NEAR && known.get(1).map_or(true, |(_, o)| s - o >= MARGIN)).map(|(id, _)| *id);
        let group = || near.iter().filter(|(id, _)| !named.contains(id)).map(|(id, (t, n))| (*id, t.mean(*n))).filter(|(_, s)| *s >= SAME_GROUP).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(id, _)| id);
        if let Some(id) = theirs.or_else(group) {
            // Move the centre a little toward the new face.
            let members = near.get(&id).map_or(0, |(_, n)| *n) as f32;
            if let Some(p) = self.people.iter_mut().find(|p| p.id == id) {
                let mixed: Vec<f32> = p.centre.iter().zip(print).map(|(c, x)| c * members + x).collect();
                p.centre = normalised(mixed);
            }
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.people.push(Person::new(id, print.to_vec()));
        id
    }

    /// Whether there are unnamed groups big enough to be mixed.
    pub fn has_groups(&self) -> bool {
        self.list_shared().iter().any(|(_, name, photos, _)| name.is_none() && *photos >= 3)
    }

    /// Split the unnamed groups that hold different people: within each, faces stay together
    /// only as `assign` would put them together now, starting from the clearest. The biggest part
    /// stays the group it was. Named people are not touched. Returns how many groups were split.
    /// (A new part's id comes from the group's and its first face, so two computers sharing a
    /// library make the same parts.)
    pub fn sort_groups(&mut self) -> usize {
        use rayon::prelude::*;
        let uid: std::collections::HashMap<u32, String> = self.people.iter().filter(|p| p.name.is_none()).map(|p| (p.id, p.uid.clone())).collect();
        let mut groups: std::collections::HashMap<u32, Vec<usize>> = std::collections::HashMap::new();
        for (i, f) in self.faces.iter().enumerate().filter(|(_, f)| uid.contains_key(&f.person) && f.print.len() == 128) {
            groups.entry(f.person).or_default().push(i);
        }
        let faces = &self.faces;
        let split: Vec<(u32, Vec<Vec<usize>>)> = groups
            .into_par_iter()
            .filter(|(_, v)| v.len() >= 3)
            .filter_map(|(id, mut v)| {
                v.sort_by(|&a, &b| (&faces[a].key, faces[a].n).cmp(&(&faces[b].key, faces[b].n)));
                let parts = split_group(&v.iter().map(|&i| faces[i].print.as_slice()).collect::<Vec<_>>());
                (parts.len() > 1).then(|| (id, parts.into_iter().map(|p| p.into_iter().map(|k| v[k]).collect()).collect()))
            })
            .collect();
        let count = split.len();
        let mut again = Vec::new();
        for (id, mut parts) in split {
            parts.sort_by_key(|p| std::cmp::Reverse(p.len()));
            again.push(id);
            for part in parts.into_iter().skip(1) {
                let nid = self.next_id;
                self.next_id += 1;
                let mut p = Person::new(nid, vec![0.0; 128]);
                let first = part.iter().map(|&i| format!("{}#{}", self.faces[i].key, self.faces[i].n)).min().unwrap_or_default();
                p.uid = format!("{:016x}{:016x}", crate::store::fnv(&format!("{}/{first}", uid[&id])), crate::store::fnv(&first));
                self.people.push(p);
                for i in part {
                    self.faces[i].person = nid;
                }
                again.push(nid);
            }
        }
        if count > 0 {
            self.recentre_all(&again);
            self.changed = true;
        }
        count
    }

    /// Forget photos no longer in the library (`keep` holds the content keys found this time):
    /// only once missing for a while, and never those in folders that could not be read.
    pub fn prune(&mut self, keep: &std::collections::HashSet<String>, unreachable: &[PathBuf]) {
        let before = self.faces.len() + self.seen.len();
        let today = crate::store::today();
        self.seen.retain(|k, (photo, day)| keep.contains(k) || !crate::store::forget(photo, *day, unreachable, today));
        let seen = &self.seen;
        self.faces.retain(|f| seen.contains_key(&f.key));
        let used: std::collections::HashSet<u32> = self.faces.iter().map(|f| f.person).collect();
        self.people.retain(|p| used.contains(&p.id) || p.name.is_some());
        if self.faces.len() + self.seen.len() != before {
            self.changed = true;
        }
    }

    /// People to show: named ones first, then groups of at least two faces, largest first.
    /// Each with its number of photos and a face to show.
    /// For measuring: each named person's faces with their likeness scores (see `fit`).
    pub fn outliers_report(&self) -> String {
        let mut out = String::new();
        for p in self.people.iter().filter(|p| p.name.is_some()) {
            let faces: Vec<&Face> = self.faces.iter().filter(|f| f.person == p.id).collect();
            for (f, (centre, near)) in faces.iter().zip(fit(&faces, &p.centre)) {
                let thumb = face_thumb(&f.key, f.n).map(|t| t.display().to_string()).unwrap_or_default();
                out.push_str(&format!("{}	{:.3}	{:.3}	{}	{}
", p.name.as_deref().unwrap_or(""), centre, near, f.photo.display(), thumb));
            }
        }
        out
    }

    /// For measuring: the person's own faces, and the unnamed faces most like them with what
    /// "Find more" weighs (mean of the three closest, the closest other named person, likeness
    /// to the average face), the size of the group each is in and how alike that group is.
    pub fn match_report(&self, name: &str) -> String {
        let mut out = String::new();
        for p in self.people.iter().filter(|p| p.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))) {
            let mine: Vec<&Face> = self.faces.iter().filter(|f| f.person == p.id).collect();
            out += &format!("{:?} id {} uid {}: {} faces\n", p.name, p.id, p.uid, mine.len());
            for (f, (c, near)) in mine.iter().zip(fit(&mine, &p.centre)) {
                out += &format!("  own  centre {c:.2} near {near:.2}  {}\n", f.photo.display());
            }
            let Some(input) = self.find_input(p.id, &Default::default()) else {
                out += "  nothing to compare with\n";
                continue;
            };
            let names: Vec<(u32, &str, Vec<&Face>)> = self.people.iter().filter(|q| q.id != p.id).filter_map(|q| q.name.as_deref().map(|n| (q.id, n, self.faces.iter().filter(|f| f.person == q.id && dot(&f.print, &q.centre) >= TYPICAL).collect()))).collect();
            let top = |prints: &mut dyn Iterator<Item = &[f32]>, print: &[f32]| {
                let (mut t, mut n) = (Top3::new(), 0);
                for x in prints {
                    t.add(dot(x, print));
                    n += 1;
                }
                t.mean_few(n)
            };
            let mut rows: Vec<(f32, usize)> = (0..input.loose.len()).map(|i| (top(&mut input.refs.chunks_exact(input.dim), &input.loose_prints[i * input.dim..(i + 1) * input.dim]), i)).collect();
            rows.sort_by(|a, b| b.0.total_cmp(&a.0));
            out += &format!("  {} unnamed faces; at least 0.65: {}, 0.55: {}, 0.45: {}, 0.35: {}\n", rows.len(), rows.iter().filter(|r| r.0 >= 0.65).count(), rows.iter().filter(|r| r.0 >= 0.55).count(), rows.iter().filter(|r| r.0 >= 0.45).count(), rows.iter().filter(|r| r.0 >= 0.35).count());
            for (s, i) in rows.iter().take(80) {
                let print = &input.loose_prints[i * input.dim..(i + 1) * input.dim];
                let other = names.iter().map(|(_, n, fs)| (top(&mut fs.iter().map(|f| f.print.as_slice()), print), *n)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((0.0, ""));
                let f = &input.loose[*i];
                let group = self.faces.iter().filter(|x| x.person == f.from).count();
                out += &format!("  near {s:.2} other {:.2} ({}) centre {:.2} group {} of {group}  {} #{}\n", other.0, other.1, dot(print, &p.centre), f.from, f.photo.display(), f.n);
            }
        }
        out
    }

    /// Faces and person groups, for measuring.
    pub fn sizes(&self) -> String {
        format!("{} faces, {} person groups", self.faces.len(), self.people.len())
    }

    /// A number that changes whenever the faces, who they belong to, or the people do: cheap
    /// (no face comparisons), so it can be checked on every frame.
    pub fn generation(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(0x0100_0000_01b3);
        };
        mix(self.faces.len() as u64);
        for f in &self.faces {
            mix(f.person as u64 | (f.not.len() as u64) << 32);
        }
        mix(self.people.len() as u64);
        for p in &self.people {
            mix(p.id as u64);
            mix(p.centre.first().map_or(0, |c| c.to_bits() as u64));
            for b in p.name.as_deref().unwrap_or("").bytes() {
                mix(b as u64);
            }
        }
        h
    }

    /// Who the first `n` faces belong to, and the names: what the user changes.
    fn core(&self, n: usize) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |x: u64| {
            h ^= x;
            h = h.wrapping_mul(0x0100_0000_01b3);
        };
        for f in self.faces.iter().take(n) {
            mix(f.person as u64 | (f.not.len() as u64) << 32);
        }
        for p in self.people.iter().filter(|p| p.name.is_some()) {
            mix(p.id as u64);
            for b in p.name.as_deref().unwrap_or("").bytes() {
                mix(b as u64);
            }
        }
        h
    }

    fn summary(&self) -> std::cell::Ref<'_, Summary> {
        let generation = self.generation();
        let fresh = match self.cache.borrow().as_ref() {
            None => false,
            Some(s) if s.generation == generation => true,
            // Only new faces since (being found now): good enough for ten seconds.
            // (Working the list out takes a tenth of a second or more with 100,000 faces; every
            // couple of seconds made the window stutter all through a library pass.)
            Some(s) => self.faces.len() > s.faces && s.made.elapsed() < std::time::Duration::from_secs(10) && self.core(s.faces) == s.core,
        };
        if !fresh {
            *self.cache.borrow_mut() = Some(self.summarise(generation));
        }
        std::cell::Ref::map(self.cache.borrow(), |s| s.as_ref().expect("just made"))
    }

    /// The list and best faces, in one pass over the faces.
    fn summarise(&self, generation: u64) -> Summary {
        let centre: std::collections::HashMap<u32, &[f32]> = self.people.iter().map(|p| (p.id, p.centre.as_slice())).collect();
        let mut photos: std::collections::HashMap<u32, Vec<&Path>> = std::collections::HashMap::new();
        let mut best: std::collections::HashMap<u32, (usize, f32)> = std::collections::HashMap::new();
        for (i, f) in self.faces.iter().enumerate() {
            photos.entry(f.person).or_default().push(f.photo.as_path());
            if let Some(c) = centre.get(&f.person) {
                let s = crate::faces::similarity_of(&f.print, c);
                let e = best.entry(f.person).or_insert((i, s));
                if s > e.1 {
                    *e = (i, s);
                }
            }
        }
        let mut list: Vec<ListEntry> = self
            .people
            .iter()
            .map(|p| {
                let count = photos.get_mut(&p.id).map_or(0, |v| {
                    v.sort();
                    v.dedup();
                    v.len()
                });
                let face = best.get(&p.id).map(|&(i, _)| (self.faces[i].key.clone(), self.faces[i].n));
                (p.id, p.name.clone(), count, face)
            })
            .filter(|(_, name, count, _)| name.is_some() || *count >= 2)
            .collect();
        list.sort_by(|a, b| b.1.is_some().cmp(&a.1.is_some()).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
        Summary { generation, made: std::time::Instant::now(), faces: self.faces.len(), core: self.core(self.faces.len()), list: std::sync::Arc::new(list), best: best.into_iter().map(|(id, (i, _))| (id, i)).collect() }
    }

    /// The People list: named people first, then groups by how many photos they are in.
    pub fn list(&self) -> Vec<ListEntry> {
        self.summary().list.as_ref().clone()
    }

    /// The People list without copying it (the window shows it on every frame, and it can
    /// hold thousands of groups).
    pub fn list_shared(&self) -> std::sync::Arc<Vec<ListEntry>> {
        self.summary().list.clone()
    }

    /// Do something with these groups (all named people too, with `named`) as `alike` wants them.
    pub fn with_groups<T>(&self, ids: &std::collections::HashSet<u32>, named: bool, act: impl FnOnce(Vec<develop_engine::alike::One>) -> T, photo_number: impl Fn(&Path) -> u64) -> T {
        let wanted = self.people.iter().filter(|p| ids.contains(&p.id) || named && p.name.is_some()).filter(|p| !p.centre.is_empty());
        let mut all: Vec<develop_engine::alike::One> = wanted.map(|p| develop_engine::alike::One { id: p.id, named: p.name.is_some(), centre: &p.centre, photos: Default::default(), not: Default::default() }).collect();
        let at: std::collections::HashMap<u32, usize> = all.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        for f in &self.faces {
            if let Some(&i) = at.get(&f.person) {
                all[i].photos.insert(photo_number(&f.photo));
                all[i].not.extend(&f.not);
            }
        }
        act(all)
    }

    /// The user says group `id` is not `person`: it isn't suggested as them again. Returns the
    /// faces this was new for, for taking it back.
    pub fn not_them(&mut self, id: u32, person: u32) -> Vec<(String, u8)> {
        let faces = self.faces.iter_mut().filter(|f| f.person == id && id != person && !f.not.contains(&person));
        let said: Vec<(String, u8)> = faces.map(|f| { f.not.push(person); (f.key.clone(), f.n) }).collect();
        self.changed |= !said.is_empty();
        said
    }

    pub fn undo_not_them(&mut self, faces: &[(String, u8)], person: u32) {
        let faces: std::collections::HashSet<(&str, u8)> = faces.iter().map(|(k, n)| (k.as_str(), *n)).collect();
        for f in self.faces.iter_mut().filter(|f| faces.contains(&(f.key.as_str(), f.n))) {
            f.not.retain(|n| *n != person);
            self.changed = true;
        }
    }

    /// Set these groups aside (`aside`), or bring them back. People with a name are left out.
    /// Returns the faces that changed, for taking it back.
    pub fn set_strangers(&mut self, groups: &std::collections::HashSet<u32>, aside: bool) -> Vec<(crate::strangers::FaceId, PathBuf)> {
        let named: std::collections::HashSet<u32> = self.people.iter().filter(|p| p.name.is_some()).map(|p| p.id).collect();
        let faces = self.faces.iter().filter(|f| groups.contains(&f.person) && !named.contains(&f.person));
        let faces = faces.map(|f| ((f.key.clone(), f.n), f.photo.clone())).collect();
        self.strangers.set(faces, aside)
    }

    /// What was read of `place`, as at start.
    #[cfg(test)]
    pub fn read_from(place: &crate::store::Place) -> People {
        // (No place of this computer's own: a test must not read or write the real one.)
        let nowhere = crate::store::Place { photos: None, data: PathBuf::new() };
        let files = |kind: &str| vec![crate::store::Files::at(&nowhere, kind), crate::store::Files::at(place, kind)];
        let mut p = People { face_files: files("faces"), people_files: files("people"), ..People::default() };
        p.read_files();
        p
    }

    /// File `count` faces of one person, spread over their photos, under another (to try the
    /// recheck). Returns their photos.
    #[cfg(test)]
    pub fn misfile(&mut self, from: u32, to: u32, count: usize) -> std::collections::HashSet<PathBuf> {
        let theirs: Vec<usize> = (0..self.faces.len()).filter(|&i| self.faces[i].person == from).collect();
        let step = (theirs.len() / count).max(1);
        theirs.into_iter().step_by(step).take(count).map(|i| { self.faces[i].person = to; self.faces[i].photo.clone() }).collect()
    }

    #[cfg(test)]
    pub fn changed_for_test(&mut self) {
        self.changed = true;
        self.plan_save();
    }

    /// Every face in short, in the order they are kept, for working out the facts about each group
    /// (see develop-core's groups.rs) with the people unlocked again; and the people's names.
    /// `photo_number`: the number to give a photo.
    pub fn in_short(&self, photo_number: impl Fn(&Path) -> u64 + Sync) -> (Vec<develop_engine::groups::Seen>, std::collections::HashMap<u32, String>) {
        use rayon::prelude::*;
        let centre: std::collections::HashMap<u32, &[f32]> = self.people.iter().map(|p| (p.id, p.centre.as_slice())).collect();
        let strangers = &self.strangers;
        let seen = |f: &Face| develop_engine::groups::Seen {
            group: f.person,
            photo: photo_number(&f.photo),
            share: (f.area[2] * f.area[3]).clamp(0.0, 1.0),
            aside: strangers.is_aside(&f.key, f.n),
            like: centre.get(&f.person).map_or(0.0, |c| crate::faces::similarity_of(&f.print, c)),
        };
        let faces = self.faces.par_iter().map(seen).collect();
        (faces, self.people.iter().filter_map(|p| Some((p.id, p.name.clone()?))).collect())
    }

    /// The generation the People list shown now was worked out for (it may lag new faces by
    /// up to ten seconds while faces are being found): for keeping other views in step.
    pub fn shown_generation(&self) -> u64 {
        self.summary().generation
    }

    /// The photos a person is in, by capture order of their paths.
    pub fn photos_of(&self, id: u32) -> Vec<PathBuf> {
        let mut photos: Vec<PathBuf> = self.faces.iter().filter(|f| f.person == id).map(|f| f.photo.clone()).collect();
        photos.sort();
        photos.dedup();
        photos
    }

    /// Name a person. A name another person already has merges the two. Returns the photos
    /// whose people names change (their `.dvlp` files must be updated).
    pub fn rename(&mut self, id: u32, name: &str) -> Vec<PathBuf> {
        let name = crate::settings::clean_name(name);
        let mut touched = self.photos_of(id);
        if let Some(other) = self.people.iter().find(|p| p.id != id && p.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&name))).map(|p| p.id) {
            // Merge `id` into the existing person.
            for f in self.faces.iter_mut() {
                if f.person == id {
                    f.person = other;
                }
                for n in f.not.iter_mut().filter(|n| **n == id) {
                    *n = other;
                }
            }
            // Taken out of one of the two and now in both as one: it is with them after all.
            for f in self.faces.iter_mut().filter(|f| f.person == other) {
                f.not.retain(|n| *n != other);
            }
            self.people.retain(|p| p.id != id);
            self.recentre(other);
            touched.extend(self.photos_of(other));
        } else if let Some(p) = self.people.iter_mut().find(|p| p.id == id) {
            p.name = (!name.is_empty()).then_some(name);
            p.named = (crate::store::now(), crate::store::computer());
        }
        self.changed = true;
        touched.sort();
        touched.dedup();
        touched
    }

    /// Give groups one name, all at once: they become one person, the one who has that name
    /// already if there is one. The answer takes it back.
    pub fn name_groups(&mut self, ids: &[u32], name: &str) -> NamedGroups {
        let name = crate::settings::clean_name(name);
        let theirs = self.people.iter().find(|p| p.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&name))).map(|p| p.id);
        let first = ids.iter().copied().find(|id| self.people.iter().any(|p| p.id == *id));
        let Some(to) = theirs.or(first).filter(|_| !name.is_empty()) else { return NamedGroups::default() };
        let going: std::collections::HashSet<u32> = ids.iter().copied().filter(|&id| id != to).collect();
        let one = |id: &u32| *id == to || going.contains(id);
        let mut done = NamedGroups { id: to, ..Default::default() };
        done.people = self.people.iter().filter(|p| going.contains(&p.id) || p.id == to && theirs.is_none()).cloned().collect();
        for f in self.faces.iter_mut() {
            // (Said not to be one of those who are one person now: not this one, unless it is with
            // them.)
            let not: Vec<u32> = f.not.iter().map(|n| if going.contains(n) { to } else { *n }).filter(|n| !(one(&f.person) && *n == to)).collect();
            if going.contains(&f.person) || not != f.not {
                done.faces.push((f.key.clone(), f.n, f.person, std::mem::replace(&mut f.not, not)));
            }
            if one(&f.person) {
                f.person = to;
                done.touched.push(f.photo.clone());
            }
        }
        self.people.retain(|p| !going.contains(&p.id));
        if let Some(p) = self.people.iter_mut().find(|p| p.id == to && theirs.is_none()) {
            p.name = Some(name);
            p.named = (crate::store::now(), crate::store::computer());
        }
        self.recentre_all(&[to]);
        self.changed = true;
        done.touched.sort();
        done.touched.dedup();
        done
    }

    /// Take a naming back. Faces that were moved to someone else since stay there. Returns the
    /// photos whose names change.
    pub fn undo_name_groups(&mut self, done: NamedGroups) -> Vec<PathBuf> {
        let mut again = vec![done.id];
        for was in done.people {
            again.push(was.id);
            match self.people.iter_mut().find(|p| p.id == was.id) {
                // (Newer than the naming, for the other computers.)
                Some(p) => (p.name, p.named) = (was.name, (crate::store::now().max(p.named.0 + 1), crate::store::computer())),
                None => self.people.push(was),
            }
        }
        let faces: std::collections::HashMap<(&str, u8), (u32, &Vec<u32>)> = done.faces.iter().map(|(k, n, person, not)| ((k.as_str(), *n), (*person, not))).collect();
        for f in self.faces.iter_mut() {
            let Some(&(person, not)) = faces.get(&(f.key.as_str(), f.n)) else { continue };
            if f.person == done.id || f.person == person {
                f.person = person;
                f.not = not.clone();
            }
        }
        self.recentre_all(&again);
        // (All its faces were moved on since.)
        let used: std::collections::HashSet<u32> = self.faces.iter().map(|f| f.person).collect();
        self.people.retain(|p| p.name.is_some() || used.contains(&p.id));
        self.changed = true;
        done.touched
    }

    /// The faces found in the photo with content key `k`: which face, its box (fractions of the
    /// upright picture), its person and that person's name.
    pub fn faces_in(&self, k: &str) -> Vec<(u8, [f32; 4], u32, Option<String>)> {
        let mut out: Vec<_> = self
            .faces
            .iter()
            .filter(|f| f.key == k)
            .map(|f| (f.n, f.area, f.person, self.people.iter().find(|p| p.id == f.person).and_then(|p| p.name.clone())))
            .collect();
        out.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]));
        out
    }

    /// How many faces person `id` has.
    pub fn face_count(&self, id: u32) -> usize {
        self.faces.iter().filter(|f| f.person == id).count()
    }

    /// Every name in use, in order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.people.iter().filter_map(|p| p.name.clone()).collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.dedup();
        names
    }

    /// Name face `n` of the photo with content key `k`, from the photo itself: only this face is
    /// named (the others grouped with it have not been seen: one click once named a mixed group
    /// of 490 faces). It moves to the person with that name (a new person if nobody has it); if
    /// it had another name, it is remembered as not being who it was. Returns the photos whose
    /// names change.
    pub fn name_face(&mut self, k: &str, n: u8, name: &str) -> Vec<PathBuf> {
        let name = crate::settings::clean_name(name);
        let Some(i) = self.faces.iter().position(|f| f.key == k && f.n == n) else { return Vec::new() };
        if name.is_empty() {
            return Vec::new();
        }
        let from = self.faces[i].person;
        let current = self.name_of(from);
        if current.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(&name)) {
            return Vec::new();
        }
        if current.is_none() && self.face_count(from) == 1 {
            return self.rename(from, &name);
        }
        let to = match self.people.iter().find(|p| p.name.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&name))) {
            Some(p) => p.id,
            None => {
                let id = self.next_id;
                self.next_id += 1;
                let mut p = Person::new(id, self.faces[i].print.clone());
                p.name = Some(name);
                p.named = (crate::store::now(), crate::store::computer());
                self.people.push(p);
                id
            }
        };
        self.move_face(i, from, to)
    }

    /// Face `n` of the photo with content key `k` is not who it was named as: it becomes a
    /// person of its own, never put back with them.
    pub fn unname_face(&mut self, k: &str, n: u8) -> Vec<PathBuf> {
        let Some(i) = self.faces.iter().position(|f| f.key == k && f.n == n) else { return Vec::new() };
        let from = self.faces[i].person;
        let id = self.next_id;
        self.next_id += 1;
        self.people.push(Person::new(id, self.faces[i].print.clone()));
        self.move_face(i, from, id)
    }

    fn move_face(&mut self, i: usize, from: u32, to: u32) -> Vec<PathBuf> {
        let named = self.name_of(from).is_some();
        let f = &mut self.faces[i];
        f.person = to;
        f.not.retain(|x| *x != to);
        // Taken from an unnamed group: that says nothing about the group, which may get the
        // same name later.
        if named && !f.not.contains(&from) {
            f.not.push(from);
        }
        let photo = f.photo.clone();
        self.recentre(from);
        self.recentre(to);
        self.changed = true;
        self.remove_emptied(from);
        vec![photo]
    }

    /// Remove person `id`, who has no faces (left): their name goes, and the notes that other
    /// faces are not them. Nobody with faces is removed. Returns whether they went.
    pub fn remove_empty(&mut self, id: u32) -> bool {
        if self.faces.iter().any(|f| f.person == id) || !self.people.iter().any(|p| p.id == id) {
            return false;
        }
        self.people.retain(|p| p.id != id);
        for f in self.faces.iter_mut().filter(|f| !f.not.is_empty()) {
            f.not.retain(|x| *x != id);
        }
        self.changed = true;
        true
    }

    /// The user took the last face from person `id`: they go too. Not while a shared library
    /// can't be reached: they may have faces there.
    fn remove_emptied(&mut self, id: u32) {
        if self.face_files.iter().all(|f| !f.place.shared() || f.place.data.is_dir()) {
            self.remove_empty(id);
        }
    }

    /// Take `photo`'s faces out of person `id` (a wrong match); they become people of their own.
    pub fn not_this_person(&mut self, id: u32, photo: &Path) -> Vec<PathBuf> {
        let moved: Vec<usize> = self.faces.iter().enumerate().filter(|(_, f)| f.person == id && f.photo == photo).map(|(i, _)| i).collect();
        for i in moved {
            let nid = self.next_id;
            self.next_id += 1;
            self.people.push(Person::new(nid, self.faces[i].print.clone()));
            self.faces[i].person = nid;
            if !self.faces[i].not.contains(&id) {
                self.faces[i].not.push(id);
            }
        }
        self.recentre(id);
        self.changed = true;
        self.remove_emptied(id);
        vec![photo.to_path_buf()]
    }

    /// `not_this_person` for many photos at once, in one pass over the faces (taking hundreds
    /// out of a set one by one went through every face in the library for each).
    pub fn not_this_person_many(&mut self, id: u32, photos: &std::collections::HashSet<PathBuf>) -> Vec<PathBuf> {
        let mut touched = Vec::new();
        for i in 0..self.faces.len() {
            if self.faces[i].person != id || !photos.contains(&self.faces[i].photo) {
                continue;
            }
            let nid = self.next_id;
            self.next_id += 1;
            self.people.push(Person::new(nid, self.faces[i].print.clone()));
            self.faces[i].person = nid;
            if !self.faces[i].not.contains(&id) {
                self.faces[i].not.push(id);
            }
            touched.push(self.faces[i].photo.clone());
        }
        if touched.is_empty() {
            return touched;
        }
        self.recentre(id);
        self.changed = true;
        self.remove_emptied(id);
        touched.sort();
        touched.dedup();
        touched
    }

    /// `move_photo` for many (from person, photo) at once, in one pass over the faces.
    pub fn move_photos(&mut self, items: &[(u32, PathBuf)], to: u32) -> Vec<PathBuf> {
        if !self.people.iter().any(|p| p.id == to) {
            return Vec::new();
        }
        let wanted: std::collections::HashSet<(u32, &Path)> = items.iter().filter(|(from, _)| *from != to).map(|(from, p)| (*from, p.as_path())).collect();
        let mut touched = Vec::new();
        let mut from_people = std::collections::HashSet::new();
        for f in self.faces.iter_mut() {
            if !wanted.contains(&(f.person, f.photo.as_path())) {
                continue;
            }
            let from = f.person;
            f.person = to;
            f.not.retain(|n| *n != to);
            if !f.not.contains(&from) {
                f.not.push(from);
            }
            from_people.insert(from);
            touched.push(f.photo.clone());
        }
        if touched.is_empty() {
            return touched;
        }
        // Hundreds of photos dragged onto a face come from hundreds of groups: every group is
        // worked out in one pass over the faces, not one pass (and one network check) per group.
        let mut ids: Vec<u32> = from_people.iter().copied().collect();
        ids.push(to);
        self.recentre_all(&ids);
        let used: std::collections::HashSet<u32> = self.faces.iter().map(|f| f.person).collect();
        self.people.retain(|p| used.contains(&p.id) || p.name.is_some());
        self.changed = true;
        let emptied: std::collections::HashSet<u32> = from_people.into_iter().filter(|id| !used.contains(id) && self.people.iter().any(|p| p.id == *id)).collect();
        if !emptied.is_empty() && self.face_files.iter().all(|f| !f.place.shared() || f.place.data.is_dir()) {
            self.people.retain(|p| !emptied.contains(&p.id));
            for f in self.faces.iter_mut().filter(|f| !f.not.is_empty()) {
                f.not.retain(|x| !emptied.contains(x));
            }
        }
        touched.sort();
        touched.dedup();
        touched
    }

    /// Move `photo`'s faces from person `from` to person `to` (dragged onto the right person).
    /// An unnamed group left empty goes away. Returns the photos whose names change.
    #[cfg(test)]
    pub fn move_photo(&mut self, from: u32, photo: &Path, to: u32) -> Vec<PathBuf> {
        self.move_photos(&[(from, photo.to_path_buf())], to)
    }

    /// Check the unnamed faces against the named people again (each named person gains faces as
    /// the user names and corrects), and move the clear matches to them: a face must closely match
    /// that person's own faces and clearly better than anyone else's; never to someone the face
    /// was said not to be.
    /// Borderline faces stay where they are (they show as possible matches). Returns how many
    /// faces moved, the photos whose names change, and the people skipped as too varied.
    /// The window does this in three steps (`regroup_input` under the lock, `regroup_plan`
    /// without it, `regroup_apply` under it again), so the long middle step never holds it.
    pub fn regroup(&mut self) -> (usize, Vec<PathBuf>, Vec<String>) {
        let plan = regroup_plan(self.regroup_input());
        let (moved, touched, skipped, _) = self.regroup_apply(plan);
        (moved, touched, skipped)
    }

    /// What Regroup works from, copied out: each named person's faces and every unnamed face.
    pub fn regroup_input(&self) -> RegroupInput {
        let dim = self.faces.first().map_or(0, |f| f.print.len());
        let unnamed_ids: std::collections::HashSet<u32> = self.people.iter().filter(|p| p.name.is_none()).map(|p| p.id).collect();
        let mut named: std::collections::HashMap<u32, Vec<f32>> = self.people.iter().filter(|p| p.name.is_some()).map(|p| (p.id, Vec::new())).collect();
        let mut loose = Vec::new();
        let mut loose_prints = Vec::new();
        for f in self.faces.iter().filter(|f| f.print.len() == dim) {
            if let Some(prints) = named.get_mut(&f.person) {
                prints.extend_from_slice(&f.print);
            } else if unnamed_ids.contains(&f.person) {
                loose.push(LooseFace { key: f.key.clone(), n: f.n, person: f.person, not: f.not.clone() });
                loose_prints.extend_from_slice(&f.print);
            }
        }
        let centre = |id: u32| self.people.iter().find(|p| p.id == id).map(|p| p.centre.clone()).unwrap_or_default();
        let mut people: Vec<(u32, String, Vec<f32>, Vec<f32>)> = named.into_iter().map(|(id, prints)| (id, self.name_of(id).unwrap_or_default(), centre(id), prints)).collect();
        people.sort_by_key(|p| p.0);
        RegroupInput { dim, people, loose, loose_prints }
    }

    /// A person's id in the saved files.
    pub fn uid_of(&self, id: u32) -> Option<&str> {
        self.people.iter().find(|p| p.id == id).map(|p| p.uid.as_str())
    }

    /// Put faces back in the groups they were in before a Regroup: each `(key, n, from, to)`
    /// (people by their file ids) still with `to` goes back to `from`, recreated as an unnamed
    /// group if it went away. Returns how many faces went back, and the photos whose names change.
    pub fn undo_moves(&mut self, moves: &[(String, u8, String, String)]) -> (usize, Vec<PathBuf>) {
        let wanted: std::collections::HashMap<(&str, u8), (&str, &str)> = moves.iter().map(|(k, n, from, to)| ((k.as_str(), *n), (from.as_str(), to.as_str()))).collect();
        let mut ids = self.ids();
        let mut back = 0;
        let mut touched = Vec::new();
        let mut changed_people = std::collections::HashSet::new();
        for i in 0..self.faces.len() {
            let Some(&(from, to)) = wanted.get(&(self.faces[i].key.as_str(), self.faces[i].n)) else { continue };
            if ids.get(to) != Some(&self.faces[i].person) {
                continue;
            }
            let from_id = match ids.get(from) {
                Some(&id) => id,
                None => {
                    let id = self.next_id;
                    self.next_id += 1;
                    let mut group = Person::new(id, self.faces[i].print.clone());
                    group.uid = from.to_owned();
                    self.people.push(group);
                    ids.insert(from.to_owned(), id);
                    id
                }
            };
            changed_people.insert(self.faces[i].person);
            changed_people.insert(from_id);
            self.faces[i].person = from_id;
            touched.push(self.faces[i].photo.clone());
            back += 1;
        }
        for id in changed_people {
            self.recentre(id);
        }
        if back > 0 {
            self.changed = true;
        }
        touched.sort();
        touched.dedup();
        (back, touched)
    }

    /// Make the moves worked out by `regroup_plan`, for the faces still where they were (the
    /// user may have named or moved some meanwhile).
    /// Also returns the moves made, for `undo_moves` (people by their file ids).
    pub fn regroup_apply(&mut self, plan: RegroupPlan) -> (usize, Vec<PathBuf>, Vec<String>, Vec<(String, u8, String, String)>) {
        let RegroupPlan { moves, skipped } = plan;
        if moves.is_empty() {
            return (0, Vec::new(), skipped, Vec::new());
        }
        let uid: std::collections::HashMap<u32, String> = self.people.iter().map(|p| (p.id, p.uid.clone())).collect();
        let mut record = Vec::new();
        let wanted: std::collections::HashMap<(&str, u8), (u32, u32)> = moves.iter().map(|m| ((m.key.as_str(), m.n), (m.from, m.to))).collect();
        let present: std::collections::HashSet<u32> = self.people.iter().map(|p| p.id).collect();
        let mut touched: Vec<PathBuf> = Vec::new();
        let mut changed_people = std::collections::HashSet::new();
        let mut moved = 0;
        for f in &mut self.faces {
            let Some(&(from, to)) = wanted.get(&(f.key.as_str(), f.n)) else { continue };
            if f.person != from || f.not.contains(&to) || !present.contains(&to) {
                continue;
            }
            changed_people.insert(from);
            changed_people.insert(to);
            f.person = to;
            touched.push(f.photo.clone());
            moved += 1;
            if let (Some(a), Some(b)) = (uid.get(&from), uid.get(&to)) {
                record.push((f.key.clone(), f.n, a.clone(), b.clone()));
            }
        }
        for id in changed_people {
            self.recentre(id);
        }
        let used: std::collections::HashSet<u32> = self.faces.iter().map(|f| f.person).collect();
        self.people.retain(|p| used.contains(&p.id) || p.name.is_some());
        if moved > 0 {
            self.changed = true;
        }
        touched.sort();
        touched.dedup();
        (moved, touched, skipped, record)
    }

    /// Keep the moves of a Regroup on this computer, so it can be undone (even after a restart).
    pub fn save_regroup_undo(moves: &[(String, u8, String, String)]) {
        let Some(path) = file("regroup-undo.tsv") else { return };
        if moves.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let text: String = moves.iter().map(|(k, n, from, to)| format!("{k}\t{n}\t{from}\t{to}\n")).collect();
        let _ = std::fs::write(&path, text);
    }

    /// Whether the last Regroup can be undone.
    pub fn regroup_undo_kept() -> bool {
        file("regroup-undo.tsv").is_some_and(|p| p.exists())
    }

    /// Undo the last Regroup: its faces still with the people it moved them to go back.
    pub fn undo_last_regroup(&mut self) -> (usize, Vec<PathBuf>) {
        let Some(path) = file("regroup-undo.tsv") else { return (0, Vec::new()) };
        let moves = read_moves(&std::fs::read_to_string(&path).unwrap_or_default());
        let done = self.undo_moves(&moves);
        let _ = std::fs::remove_file(path);
        done
    }

    /// A folder was moved from `from` to `to`: its photos are there now.
    pub fn relocate(&mut self, from: &Path, to: &Path) {
        for (photo, _) in self.seen.values_mut() {
            if let Some(p) = crate::mover::relocated(photo, from, to) {
                *photo = p;
                self.changed = true;
            }
        }
        for f in &mut self.faces {
            if let Some(p) = crate::mover::relocated(&f.photo, from, to) {
                f.photo = p;
            }
        }
    }

    /// A person's faces, one per photo (the first if a photo has two), in path order.
    pub fn faces_of(&self, id: u32) -> Vec<Face> {
        let mut faces: Vec<Face> = self.faces.iter().filter(|f| f.person == id).cloned().collect();
        faces.sort_by(|a, b| a.photo.cmp(&b.photo).then(a.n.cmp(&b.n)));
        faces.dedup_by(|a, b| a.photo == b.photo);
        faces
    }

    /// How like person `id`'s average face each of these faces is (0..1).
    pub fn likeness(&self, id: u32, faces: &[Face]) -> Vec<f32> {
        let Some(p) = self.people.iter().find(|p| p.id == id) else { return vec![1.0; faces.len()] };
        faces.iter().map(|f| crate::faces::similarity_of(&f.print, &p.centre)).collect()
    }

    /// The face that stands for a person: the one most like their average.
    pub fn best_face(&self, id: u32) -> Option<Face> {
        let i = *self.summary().best.get(&id)?;
        self.faces.get(i).cloned()
    }

    /// Faces elsewhere that look somewhat like person `id` but not enough to have joined them:
    /// from unnamed groups, one per photo, most alike first, with how alike (0..1).
    pub fn maybe(&self, id: u32) -> Vec<(Face, f32)> {
        let Some(me) = self.people.iter().find(|p| p.id == id) else { return Vec::new() };
        let named: std::collections::HashSet<u32> = self.people.iter().filter(|p| p.name.is_some()).map(|p| p.id).collect();
        let mine: std::collections::HashSet<&Path> = self.faces.iter().filter(|f| f.person == id).map(|f| f.photo.as_path()).collect();
        let mut out: Vec<(Face, f32)> = self
            .faces
            .iter()
            .filter(|f| f.person != id && !named.contains(&f.person) && !mine.contains(f.photo.as_path()) && !f.not.contains(&id))
            .map(|f| (f, crate::faces::similarity_of(&f.print, &me.centre)))
            .filter(|(_, s)| *s >= crate::faces::MAYBE_SAME_PERSON)
            .map(|(f, s)| (f.clone(), s))
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut seen = std::collections::HashSet::new();
        out.retain(|(f, _)| seen.insert(f.photo.clone()));
        out.truncate(60);
        out
    }

    /// Named people who look somewhat like person `id` (possible matches), most alike first.
    pub fn similar_named(&self, id: u32) -> Vec<String> {
        let Some(me) = self.people.iter().find(|p| p.id == id) else { return Vec::new() };
        let mut out: Vec<(String, f32)> = self
            .people
            .iter()
            .filter(|p| p.id != id)
            .filter_map(|p| p.name.clone().map(|n| (n, crate::faces::similarity_of(&p.centre, &me.centre))))
            .filter(|(_, s)| *s >= crate::faces::MAYBE_SAME_PERSON)
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out.into_iter().map(|(n, _)| n).collect()
    }

    pub fn name_of(&self, id: u32) -> Option<String> {
        self.people.iter().find(|p| p.id == id).and_then(|p| p.name.clone())
    }

    /// `recentre` for many people at once, in one pass over the faces.
    fn recentre_all(&mut self, ids: &[u32]) {
        let mut sums: std::collections::HashMap<u32, Vec<f32>> = ids.iter().map(|&id| (id, vec![0f32; 128])).collect();
        for f in &self.faces {
            if let Some(sum) = sums.get_mut(&f.person) {
                for (s, x) in sum.iter_mut().zip(&f.print) {
                    *s += x;
                }
            }
        }
        for p in self.people.iter_mut() {
            if let Some(sum) = sums.remove(&p.id) {
                p.centre = normalised(sum);
            }
        }
    }

    fn recentre(&mut self, id: u32) {
        let mut sum = vec![0f32; 128];
        for f in self.faces.iter().filter(|f| f.person == id) {
            for (s, x) in sum.iter_mut().zip(&f.print) {
                *s += x;
            }
        }
        if let Some(p) = self.people.iter_mut().find(|p| p.id == id) {
            p.centre = normalised(sum);
        }
    }

    /// The names of the people in each of these photos, in one pass over the faces.
    pub fn names_for(&self, photos: &[PathBuf]) -> Vec<(PathBuf, Vec<String>)> {
        Self::names_from(self.named_faces(), photos)
    }

    /// Each face of a named person: its photo and the name. Quick, so the store is held only
    /// briefly; `names_for` then works out each photo's names without it.
    pub fn named_faces(&self) -> Vec<(PathBuf, String)> {
        let name: std::collections::HashMap<u32, &str> = self.people.iter().filter_map(|p| Some((p.id, p.name.as_deref()?))).collect();
        self.faces.iter().filter_map(|f| Some((f.photo.clone(), (*name.get(&f.person)?).to_owned()))).collect()
    }

    /// The names of the people in each of these photos, from `named_faces`.
    pub fn names_from(named: Vec<(PathBuf, String)>, photos: &[PathBuf]) -> Vec<(PathBuf, Vec<String>)> {
        let mut found: std::collections::HashMap<&Path, Vec<String>> = photos.iter().map(|p| (p.as_path(), Vec::new())).collect();
        for (photo, n) in named {
            if let Some(v) = found.get_mut(photo.as_path()) {
                v.push(n);
            }
        }
        photos
            .iter()
            .map(|p| {
                let mut names = found.remove(p.as_path()).unwrap_or_default();
                names.sort();
                names.dedup();
                (p.clone(), names)
            })
            .collect()
    }

    /// Names of the named people in `photo`.
    #[cfg(test)]
    pub fn names_in(&self, photo: &Path) -> Vec<String> {
        let ids: Vec<u32> = self.faces.iter().filter(|f| f.photo == photo).map(|f| f.person).collect();
        let mut names: Vec<String> = self.people.iter().filter(|p| ids.contains(&p.id)).filter_map(|p| p.name.clone()).collect();
        names.sort();
        names.dedup();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(seed: f32) -> Vec<f32> {
        normalised((0..128).map(|i| ((i as f32 + 1.0) * seed).sin()).collect())
    }

    #[test]
    fn keys_hold_the_modified_time() {
        assert_eq!(key_of("_DSC5287.ARW", 43220992, 1458000000), "_DSC5287.ARW|43220992|t1458000000");
        assert_eq!(base("_DSC5287.ARW|43220992|t1458000000"), "_DSC5287.ARW|43220992");
        assert_eq!(base("_DSC5287.ARW|43220992"), "_DSC5287.ARW|43220992");
        // A file name with "|t" in it is not cut.
        assert_eq!(base("a|tb.jpg|12"), "a|tb.jpg|12");
    }

    #[test]
    fn rekeying_old_keys() {
        let p = |s: &'static str| Path::new(s);
        let all_readable = |_: &Path| true;
        // One photo of that name and size: its old key goes to it, whether or not it moved.
        let listed = [(p("/a/x.ARW"), "x.ARW|10|t5")];
        let plan = rekey(&listed, [("x.ARW|10", p("/old/x.ARW"))].into_iter(), all_readable);
        assert_eq!(plan.renamed, vec![("x.ARW|10".to_owned(), "x.ARW|10|t5".to_owned())]);
        // Two copies (same time, so one key) are one photo.
        let listed = [(p("/a/x.ARW"), "x.ARW|10|t5"), (p("/b/x.ARW"), "x.ARW|10|t5")];
        let plan = rekey(&listed, [("x.ARW|10", p("/a/x.ARW"))].into_iter(), all_readable);
        assert_eq!(plan.renamed.len(), 1);
        // Two different photos of that name and size: which one is unclear; both are read again.
        let listed = [(p("/2016/x.ARW"), "x.ARW|10|t5"), (p("/2017/x.ARW"), "x.ARW|10|t9")];
        let plan = rekey(&listed, [("x.ARW|10", p("/2017/x.ARW"))].into_iter(), all_readable);
        assert!(plan.renamed.is_empty());
        assert_eq!(plan.unclear, vec![("x.ARW|10".to_owned(), vec!["x.ARW|10|t5".to_owned(), "x.ARW|10|t9".to_owned()])]);
        // A photo whose modified time changed (copied without it) keeps its data.
        let listed = [(p("/b/x.ARW"), "x.ARW|10|t7")];
        let plan = rekey(&listed, [("x.ARW|10|t5", p("/a/x.ARW"))].into_iter(), all_readable);
        assert_eq!(plan.renamed, vec![("x.ARW|10|t5".to_owned(), "x.ARW|10|t7".to_owned())]);
        // Up to date, or noted in a folder that could not be read: nothing to do.
        let listed = [(p("/a/x.ARW"), "x.ARW|10|t5")];
        assert_eq!(rekey(&listed, [("x.ARW|10|t5", p("/a/x.ARW"))].into_iter(), all_readable), Rekey::default());
        let plan = rekey(&listed, [("x.ARW|10", p("/nas/x.ARW"))].into_iter(), |f: &Path| !f.starts_with("/nas"));
        assert_eq!(plan, Rekey::default());
    }

    #[test]
    fn faces_set_aside_keep_their_person() {
        let mut p = People::default();
        let (talia, kaye) = (print(1.0), print(2.0));
        // Found under an old key (name and size only), named by the user.
        p.add_faces(Path::new("/2017/x.ARW"), "x.ARW|10", vec![(0, [0.1, 0.1, 0.1, 0.1], talia.clone())]);
        p.name_face("x.ARW|10", 0, "Talia");
        p.add_faces(Path::new("/k.ARW"), "k.ARW|1|t1", vec![(0, [0.1, 0.1, 0.1, 0.1], kaye.clone())]);
        p.name_face("k.ARW|1|t1", 0, "Jane");
        // Two different photos have that name and size now: the face is set aside.
        let listed = [(Path::new("/2016/x.ARW"), "x.ARW|10|t5"), (Path::new("/2017/x.ARW"), "x.ARW|10|t9"), (Path::new("/k.ARW"), "k.ARW|1|t1")];
        let (known, _) = p.known_all(listed.iter().copied(), |_| true);
        assert_eq!(known, vec![false, false, true]);
        assert!(p.faces_in("x.ARW|10").is_empty());
        // The 2017 photo has no people; the 2016 one has Talia's face, found again.
        p.add_faces(Path::new("/2017/x.ARW"), "x.ARW|10|t9", vec![]);
        let mut again = talia.clone();
        again[3] += 0.01;
        p.add_faces(Path::new("/2016/x.ARW"), "x.ARW|10|t5", vec![(0, [0.1, 0.1, 0.1, 0.1], normalised(again))]);
        assert_eq!(p.faces_in("x.ARW|10|t5")[0].3.as_deref(), Some("Talia"));
        assert!(p.set_aside.is_empty(), "done once both photos were read");
    }

    #[test]
    fn naming_a_face_on_the_photo() {
        let mut p = People::default();
        let (a, b) = (print(1.0), print(2.0));
        let mut a2 = a.clone();
        a2[0] += 0.05;
        p.add_faces(Path::new("one.ARW"), "one|1", vec![(0, [0.1, 0.1, 0.1, 0.1], a.clone())]);
        p.add_faces(Path::new("two.ARW"), "two|1", vec![(0, [0.1, 0.1, 0.1, 0.1], normalised(a2)), (1, [0.5, 0.1, 0.1, 0.1], b)]);
        // A face in an unnamed group: only it takes the name; another can join by its name.
        assert_eq!(p.face_count(p.faces[0].person), 2);
        p.name_face("one|1", 0, "Talia");
        assert_eq!(p.faces_in("one|1")[0].3.as_deref(), Some("Talia"));
        assert_eq!(p.faces_in("two|1")[0].3, None);
        p.name_face("two|1", 0, "Talia");
        assert_eq!(p.faces_in("two|1")[0].3.as_deref(), Some("Talia"));
        assert!(p.faces.iter().all(|f| f.not.is_empty()));
        // A named face corrected: only that face moves, to a new person.
        p.name_face("two|1", 0, "Jane");
        assert_eq!(p.faces_in("two|1")[0].3.as_deref(), Some("Jane"));
        assert_eq!(p.faces_in("one|1")[0].3.as_deref(), Some("Talia"));
        // A name in use: the face joins that person.
        p.name_face("two|1", 1, "Talia");
        assert_eq!(p.faces_in("two|1")[1].3.as_deref(), Some("Talia"));
        // Not this person: the face loses the name, and remembers it.
        p.unname_face("two|1", 1);
        assert_eq!(p.faces_in("two|1")[1].3, None);
        assert!(p.faces.iter().any(|f| f.key == "two|1" && f.n == 1 && !f.not.is_empty()));
    }

    #[test]
    fn similar_faces_group_and_names_merge() {
        let mut p = People::default();
        let a = print(1.0);
        let mut a2 = a.clone();
        a2[0] += 0.05;
        let a2 = normalised(a2);
        let b = print(7.3);
        let ia = p.assign(&a);
        p.faces.push(Face { key: "x|1".into(), n: 0, photo: "x".into(), area: [0.0; 4], print: a.clone(), person: ia, not: Vec::new() });
        let ia2 = p.assign(&a2);
        p.faces.push(Face { key: "y|1".into(), n: 0, photo: "y".into(), area: [0.0; 4], print: a2, person: ia2, not: Vec::new() });
        let ib = p.assign(&b);
        p.faces.push(Face { key: "z|1".into(), n: 0, photo: "z".into(), area: [0.0; 4], print: b, person: ib, not: Vec::new() });
        assert_eq!(ia, ia2, "the same face groups");
        assert_ne!(ia, ib, "a different face does not");
        p.rename(ia, "Talia");
        assert_eq!(p.names_in(Path::new("y")), vec!["Talia".to_owned()]);
        // Naming the other group the same merges them.
        let touched = p.rename(ib, "talia");
        assert!(touched.contains(&PathBuf::from("z")));
        assert_eq!(p.names_in(Path::new("z")), vec!["Talia".to_owned()]);
        assert_eq!(p.list().len(), 1);
    }

    #[test]
    fn a_photo_moves_to_the_right_person() {
        let mut p = People::default();
        let (a, b) = (print(1.0), print(7.3));
        let ia = p.assign(&a);
        p.faces.push(Face { key: "x|1".into(), n: 0, photo: "x".into(), area: [0.0; 4], print: a, person: ia, not: Vec::new() });
        let ib = p.assign(&b);
        p.faces.push(Face { key: "y|1".into(), n: 0, photo: "y".into(), area: [0.0; 4], print: b, person: ib, not: Vec::new() });
        p.rename(ia, "Talia");
        let touched = p.move_photo(ib, Path::new("y"), ia);
        assert_eq!(touched, vec![PathBuf::from("y")]);
        assert_eq!(p.names_in(Path::new("y")), vec!["Talia".to_owned()]);
        assert!(!p.people.iter().any(|x| x.id == ib), "the emptied unnamed group goes");
        assert_eq!(p.faces_of(ia).len(), 2);
    }

    #[test]
    fn many_photos_move_at_once_quickly() {
        let mut p = People::default();
        let target = p.assign(&print(1.0));
        p.rename(target, "Talia");
        // 100,000 faces in 20,000 groups; 500 of them, each its own group, dragged onto Talia.
        let mut items = Vec::new();
        for i in 0..100_000u32 {
            let group = if i < 500 { p.assign(&print(2.0 + i as f32 * 0.37)) } else { 1_000_000 + i / 5 };
            let photo = PathBuf::from(format!("p{i}"));
            p.faces.push(Face { key: format!("p{i}|1"), n: 0, photo: photo.clone(), area: [0.0; 4], print: print(3.0 + i as f32 * 0.11), person: group, not: Vec::new() });
            if i < 500 {
                items.push((group, photo));
            }
        }
        let t = std::time::Instant::now();
        let touched = p.move_photos(&items, target);
        let took = t.elapsed();
        assert_eq!(touched.len(), 500);
        assert_eq!(p.faces_of(target).len(), 500);
        assert!(items.iter().all(|(g, _)| !p.people.iter().any(|x| x.id == *g)), "the emptied groups go");
        assert!(took.as_secs_f32() < 1.0, "moving 500 photos took {took:?}");
        println!("moved 500 photos among 100,000 faces in {took:?}");
    }

    #[test]
    fn saving_in_the_background_keeps_every_change() {
        let dir = std::env::temp_dir().join(format!("develop-saver-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let place = crate::store::Place { photos: None, data: dir.clone() };
        let mut p = People::default();
        p.people_files = vec![crate::store::Files::at(&place, "people")];
        p.face_files = vec![crate::store::Files::at(&place, "faces")];
        let a = p.assign(&print(1.0));
        p.faces.push(Face { key: "x|1".into(), n: 0, photo: "x".into(), area: [0.0; 4], print: print(1.0), person: a, not: Vec::new() });
        let people = std::sync::Arc::new(std::sync::Mutex::new(p));
        People::start_saver(&people);
        let uid = {
            let mut p = people.lock().unwrap();
            p.rename(a, "Talia");
            p.save();
            // Renamed again while the first save may still be on its way: saved after it.
            p.rename(a, "Talia Grace");
            p.save();
            p.uid_of(a).unwrap().to_owned()
        };
        People::save_before_quitting(&people);
        let text = std::fs::read_to_string(dir.join("people").join(format!("{uid}.tsv"))).unwrap();
        assert!(text.contains("name\tTalia Grace\n"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn faces_in_a_merged_folder_file_are_kept() {
        let place = crate::store::Place { photos: None, data: PathBuf::new() };
        let print = crate::store::pack(&vec![0.1f32; 128]);
        let file = |name: &str, n: u8| format!("folder\t\nP\t{name}|1|t1\t{name}\t1\nF\t{name}|1|t1\t{n}\t0.1,0.1,0.1,0.1\t{print}\tsomeone\t\n");
        // Two computers each read another photo of the same folder.
        let merged = crate::store::merge("", &file("a", 0), &file("b", 0));
        // As written now, and with the faces first (as 0.5.0 to 0.5.4 wrote it).
        let mut lines: Vec<&str> = merged.lines().skip(1).collect();
        assert!(lines[0].starts_with("P\t") && lines[3].starts_with("F\t"));
        lines.reverse();
        for text in [merged.clone(), format!("folder\t\n{}\n", lines.join("\n"))] {
            let mut p = People::default();
            p.replace_folders(&place, &[text], &Default::default());
            assert_eq!(p.faces.len(), 2);
            assert_eq!(p.seen.len(), 2);
        }
    }

    /// A shared place in a folder of its own, with these faces files in it.
    fn shared_place(name: &str, files: &[(&str, &str)]) -> crate::store::Place {
        let top = std::env::temp_dir().join(format!("develop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(&top).unwrap();
        crate::store::make_shared(&top).unwrap();
        let place = crate::store::Place { data: top.join(crate::store::SHARED_DIR), photos: Some(top) };
        for (folder, text) in files {
            std::fs::write(place.data.join("faces").join(place.file_name(&place.folder(folder))), text).unwrap();
        }
        place
    }

    /// Looks for what others changed and takes it in, as `Library::tick` has it done.
    fn take_all(p: &mut People, place: &crate::store::Place) -> usize {
        let known = p.known_files(&place.data, "faces").unwrap();
        let found = crate::store::changed_since(&known, None);
        let n = found.len();
        p.take_changes(&place.data, "faces", found);
        n
    }

    #[test]
    fn only_files_others_changed_are_taken_in() {
        let print = |v: f32| crate::store::pack(&vec![v; 128]);
        let file = |folder: &str, photos: &[(&str, &str)]| {
            let mut t = format!("folder\t{folder}\n");
            for (name, who) in photos {
                t += &format!("P\t{name}|1|t1\t{name}\t1\nF\t{name}|1|t1\t0\t0.1,0.1,0.1,0.1\t{}\t{who}\t\n", print(0.1));
            }
            t
        };
        let (a, b, c) = (file("A", &[("a1", "x"), ("a2", "y")]), file("B", &[("b1", "x")]), file("C", &[("c1", "z")]));
        let place = shared_place("others", &[("A", &a), ("B", &b), ("C", &c)]);
        let mut p = People::read_from(&place);
        assert_eq!((p.faces.len(), p.people.len()), (4, 3));
        // The log started again, and nothing is new.
        assert_eq!(take_all(&mut p, &place), 0);
        assert_eq!(p.faces.len(), 4);
        // Another computer moved a photo from A to B, and C is gone.
        let at = |f: &str| place.data.join("faces").join(place.file_name(&place.folder(f)));
        std::fs::write(at("A"), file("A", &[("a1", "x")])).unwrap();
        std::fs::write(at("B"), file("B", &[("b1", "x"), ("a2", "y")])).unwrap();
        std::fs::remove_file(at("C")).unwrap();
        assert_eq!(take_all(&mut p, &place), 3);
        let mut where_: Vec<(String, String)> = p.faces.iter().map(|f| (f.key.clone(), f.photo.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned())).collect();
        where_.sort();
        assert_eq!(where_, [("a1|1|t1", "A"), ("a2|1|t1", "B"), ("b1|1|t1", "B")].map(|(k, f)| (k.to_owned(), f.to_owned())));
        // The group that was only in C went with it, and nothing is left to be written.
        assert_eq!(p.people.len(), 2);
        p.changed = true;
        assert!(p.plan_save().faces.iter().all(|f| f.write.is_empty() && f.gone.is_empty()));
        assert_eq!(take_all(&mut p, &place), 0);
        // The place out of reach: nothing is forgotten.
        let away = place.photos.clone().unwrap().with_extension("away");
        let known = p.known_files(&place.data, "faces").unwrap();
        std::fs::rename(place.photos.as_ref().unwrap(), &away).unwrap();
        assert!(crate::store::changed_since(&known, None).is_empty());
        let _ = std::fs::remove_dir_all(&away);
    }

    /// How long the window waits for people in a big library: DEVELOP_BIG names a copy of a
    /// shared library's folder. (It is changed.)
    #[test]
    #[ignore]
    fn time_a_big_library() {
        let top = PathBuf::from(std::env::var_os("DEVELOP_BIG").unwrap());
        let place = crate::store::Place { data: top.join(crate::store::SHARED_DIR), photos: Some(top) };
        let time = |what: &str, t: std::time::Instant| println!("{:>8.0} ms  {what}", t.elapsed().as_secs_f64() * 1000.0);
        let now = std::time::Instant::now;
        let t = now();
        let mut p = People::read_from(&place);
        time(&format!("read: {} faces, {} photos, {} people", p.faces.len(), p.seen.len(), p.people.len()), t);
        let t = now();
        let known = p.known_files(&place.data, "faces").unwrap();
        time("what is known (locked)", t);
        let t = now();
        let found = crate::store::changed_since(&known, None);
        time(&format!("all files compared (not locked), {} changed", found.len()), t);
        for n in [1usize, 50, 400] {
            let mut files: Vec<PathBuf> = std::fs::read_dir(place.data.join("faces")).unwrap().flatten().map(|e| e.path()).collect();
            files.sort();
            for f in files.iter().rev().take(n) {
                let text = std::fs::read_to_string(f).unwrap();
                let mut lines: Vec<&str> = text.lines().collect();
                if lines.last().is_some_and(|l| l.starts_with("F\t")) {
                    lines.pop();
                }
                std::fs::write(f, lines.join("\n") + "\n").unwrap();
            }
            let known = p.known_files(&place.data, "faces").unwrap();
            let found = crate::store::changed_since(&known, None);
            let (changed, before) = (found.len(), p.faces.len());
            let t = now();
            p.take_changes(&place.data, "faces", found);
            time(&format!("{changed} changed files taken in (locked), {} faces fewer", before - p.faces.len()), t);
        }
        for what in ["the People list, new", "the People list, again"] {
            let t = now();
            let n = p.list_shared().len();
            time(&format!("{what}: {n}"), t);
        }
        let list = p.list_shared();
        let id = list[0].0;
        let t = now();
        let faces = p.faces_of(id);
        time(&format!("the biggest person's faces: {}", faces.len()), t);
        let t = now();
        p.likeness(id, &faces);
        time("how alike", t);
        let t = now();
        let n = p.maybe(id).len();
        time(&format!("who else may be them: {n}"), t);
        p.changed = true;
        let t = now();
        p.plan_save();
        time("planning a save (locked)", t);
    }

    #[test]
    fn naming_groups_together_is_taken_back() {
        let mut p = People::default();
        let ids: Vec<u32> = [1.0, 7.3, 3.1, 5.9].map(|v| p.assign(&print(v))).to_vec();
        for (i, &person) in ids.iter().enumerate() {
            for n in 0..2 {
                p.faces.push(Face { key: format!("{i}{n}|1|t1"), n: 0, photo: format!("{i}{n}").into(), area: [0.0; 4], print: print([1.0, 7.3, 3.1, 5.9][i]), person, not: Vec::new() });
            }
        }
        p.rename(ids[0], "Anna");
        // Said not to be Anna, and then named Anna after all; and a face of 3 that is not 2.
        p.faces[2].not = vec![ids[0]];
        p.faces[6].not = vec![ids[2]];
        let state = |p: &People| {
            let mut people: Vec<_> = p.people.iter().map(|x| (x.id, x.name.clone(), x.uid.clone(), x.centre.iter().map(|c| (c * 1e2).round() as i32).collect::<Vec<_>>())).collect();
            people.sort();
            (people, p.faces.iter().map(|f| (f.person, f.not.clone())).collect::<Vec<_>>())
        };
        let before = state(&p);
        let done = p.name_groups(&[ids[1], ids[2]], " anna ");
        assert_eq!((done.id, done.touched.len(), p.people.len()), (ids[0], 6, 2));
        assert!(p.faces[..6].iter().all(|f| f.person == ids[0] && f.not.is_empty()));
        assert_eq!(p.faces[6].not, [ids[0]], "not one of them: not Anna");
        assert_eq!(p.undo_name_groups(done).len(), 6);
        assert_eq!(state(&p), before);
        // A new name; and one face moved on before it is taken back.
        let done = p.name_groups(&[ids[1], ids[2]], "Ben");
        assert_eq!(p.name_of(done.id).as_deref(), Some("Ben"));
        p.move_photo(done.id, Path::new("20"), ids[3]);
        p.undo_name_groups(done);
        assert_eq!((p.name_of(ids[1]), p.faces[4].person, p.faces[5].person), (None, ids[3], ids[2]));
        assert!(p.name_groups(&[ids[1]], "  ").touched.is_empty());
    }

    #[test]
    fn faces_filed_wrong_do_not_make_the_right_ones_doubtful() {
        let mut p = People::default();
        let (a, b) = (print(1.0), print(7.3));
        let (ia, ib) = (p.assign(&a), p.assign(&b));
        // Anna and Tessa with twenty photos each, a day apart, and four of Anna's under Tessa.
        for (person, pr, name, count) in [(ia, &a, "a", 20), (ib, &b, "t", 20), (ib, &a, "wrong", 4)] {
            for day in 0..count as u64 {
                p.faces.push(Face { key: format!("{name}{day}|1|t{}", day * 86_400), n: 0, photo: format!("{name}{day}").into(), area: [0.0; 4], print: pr.clone(), person, not: Vec::new() });
            }
        }
        p.rename(ia, "Anna");
        p.rename(ib, "Tessa");
        assert!(recheck(p.recheck_input(ia).unwrap()).is_empty(), "Anna's own are fine");
        let doubts = recheck(p.recheck_input(ib).unwrap());
        assert_eq!(doubts.len(), 4);
        assert!(doubts.iter().all(|d| d.photo.to_string_lossy().starts_with("wrong") && d.like.as_ref().is_some_and(|l| l.0 == "Anna")));
    }

    #[test]
    fn the_recheck_finds_a_sisters_face() {
        let mut p = People::default();
        let (a, b) = (print(1.0), print(7.3));
        let ia = p.assign(&a);
        let ib = p.assign(&b);
        // Erin and Talia, four photos each, a day apart; one of Talia's faces filed as Erin's.
        for (person, pr, name) in [(ia, &a, "e"), (ib, &b, "t")] {
            for day in 0..4u64 {
                let key = format!("{name}{day}|1|t{}", day * 86_400);
                p.faces.push(Face { key, n: 0, photo: format!("{name}{day}").into(), area: [0.0; 4], print: pr.clone(), person, not: Vec::new() });
            }
        }
        p.faces.push(Face { key: "w|1|t999999".into(), n: 0, photo: "w".into(), area: [0.0; 4], print: b.clone(), person: ia, not: Vec::new() });
        p.rename(ia, "Erin");
        p.rename(ib, "Talia");
        let doubts = recheck(p.recheck_input(ia).unwrap());
        assert_eq!(doubts.len(), 1, "only the misfiled face");
        assert_eq!(doubts[0].photo, PathBuf::from("w"));
        assert_eq!(doubts[0].like.as_ref().map(|l| l.0.as_str()), Some("Talia"));
        assert!(recheck(p.recheck_input(ib).unwrap()).is_empty());
        // Said to be right after all: it isn't checked again, and that is kept in the files.
        assert_eq!(p.confirm(ia, &[PathBuf::from("w")].into_iter().collect()), 1);
        assert!(recheck(p.recheck_input(ia).unwrap()).is_empty());
        let place = crate::store::Place { photos: None, data: PathBuf::new() };
        let mut ids: std::collections::HashMap<String, u32> = p.people.iter().map(|x| (x.uid.clone(), x.id)).collect();
        let erin = p.people.iter().find(|x| x.id == ia).unwrap().uid.clone();
        let mut q = People::default();
        q.people = p.people.clone();
        q.take_folder_text(&place, &format!("folder\t\nP\tw|1|t999999\tw\t1\nF\tw|1|t999999\t0\t0,0,0,0\t{}\t{erin}\t+\n", crate::store::pack(&b)), &mut ids);
        assert_eq!(q.faces.len(), 1);
        assert!(q.is_sure(&q.faces[0]));
        assert!(q.faces[0].not.is_empty(), "the mark isn't a person");
        // Moved to someone else, it is no longer confirmed as anyone.
        let mut moved = q.faces[0].clone();
        moved.person = ib;
        assert!(!q.is_sure(&moved));
        // Taking it out (with others at once) leaves Erin's own.
        let out = p.not_this_person_many(ia, &[PathBuf::from("w"), PathBuf::from("e0")].into_iter().collect());
        assert_eq!(out.len(), 2);
        assert_eq!(p.faces.iter().filter(|f| f.person == ia).count(), 3);
    }

    #[test]
    fn find_more_then_drop_and_add() {
        let mut p = People::default();
        let a = print(1.0);
        let ia = p.assign(&a);
        for k in ["x|1", "x|2", "x|3"] {
            p.faces.push(Face { key: k.into(), n: 0, photo: "x".into(), area: [0.0; 4], print: a.clone(), person: ia, not: Vec::new() });
        }
        p.rename(ia, "Talia");
        let mut near = a.clone();
        near[3] += 0.05;
        let near = normalised(near);
        for k in ["y|1", "z|1"] {
            let nid = p.next_id;
            p.next_id += 1;
            p.people.push(Person::new(nid, near.clone()));
            p.faces.push(Face { key: k.into(), n: 0, photo: k[..1].into(), area: [0.0; 4], print: near.clone(), person: nid, not: Vec::new() });
        }
        let found = find_like(p.find_input(ia, &Default::default()).unwrap());
        assert_eq!(found.len(), 2);
        // The user says z isn't her: y is added, z is never found for her again.
        let (keep, dropped): (Vec<Found>, Vec<Found>) = found.into_iter().partition(|f| f.key == "y|1");
        let (moved, touched, record) = p.add_found(ia, &keep, &dropped);
        assert_eq!((moved, touched), (1, vec![PathBuf::from("y")]));
        assert_eq!(record.len(), 1);
        assert_eq!(p.names_in(Path::new("y")), vec!["Talia".to_owned()]);
        assert!(p.names_in(Path::new("z")).is_empty());
        assert!(find_like(p.find_input(ia, &Default::default()).unwrap()).iter().all(|f| f.rejected), "z only shows among those taken out");
        // Undo puts y back in a group of its own.
        assert_eq!(p.undo_moves(&record).0, 1);
        assert!(p.names_in(Path::new("y")).is_empty());
    }

    #[test]
    fn faces_taken_out_before_are_found_but_marked() {
        let mut p = People::default();
        let set: Vec<PathBuf> = (0..6).map(|i| PathBuf::from(format!("{i}.jpg"))).collect();
        for (i, photo) in set.iter().enumerate() {
            p.add_faces(photo, &format!("{i}|1|t{i}"), vec![(0, [0.1; 4], print(1.0))]);
        }
        let id = p.faces[0].person;
        p.rename(id, "Talia");
        // Three are taken out (by mistake): not found as new ones, but found, and marked.
        p.not_this_person_many(id, &set[3..].iter().cloned().collect());
        assert_eq!(p.face_count(id), 3);
        let found = find_like(p.find_input(id, &Default::default()).unwrap());
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|f| f.rejected));
        // Added after all: they are Talia's again, and no longer noted as not her.
        let (moved, ..) = p.add_found(id, &found, &[]);
        assert_eq!((moved, p.face_count(id)), (3, 6));
        assert!(p.faces.iter().all(|f| !f.not.contains(&id)));
    }

    #[test]
    fn a_person_whose_last_face_is_taken_out_goes() {
        let mut p = People::default();
        p.add_faces(Path::new("a.jpg"), "a|1|t1", vec![(0, [0.1; 4], print(1.0))]);
        p.add_faces(Path::new("b.jpg"), "b|1|t2", vec![(0, [0.1; 4], print(1.0))]);
        let id = p.faces[0].person;
        p.rename(id, "Talia");
        assert!(!p.remove_empty(id));
        p.not_this_person(id, Path::new("a.jpg"));
        assert_eq!(p.name_of(id).as_deref(), Some("Talia"));
        p.not_this_person(id, Path::new("b.jpg"));
        assert!(p.names().is_empty() && p.list().iter().all(|e| e.1.is_none()));
        // Emptying a name says nothing about who the faces are: the name can be given again.
        assert!(p.faces.iter().all(|f| !f.not.contains(&id)));
    }

    /// A face like `base`, off by `by` in a direction of its own (`seed`).
    fn like(base: &[f32], seed: f32, by: f32) -> Vec<f32> {
        normalised(base.iter().zip(print(seed)).map(|(a, b)| a + b * by).collect())
    }

    #[test]
    fn a_mixed_group_is_split_and_a_real_one_is_not() {
        let mut p = People::default();
        let (a, b) = (print(1.0), print(2.3));
        assert!(dot(&a, &b).abs() < 0.3);
        // As an older version made it: two people in one unnamed group; and a named person
        // just as mixed, which is the user's to sort out.
        for (group, name) in [(0u32, None), (1, Some("Talia"))] {
            let mut g = Person::new(group, a.clone());
            g.name = name.map(str::to_owned);
            p.people.push(g);
            for i in 0..9 {
                let print = like(if i < 5 { &a } else { &b }, 3.0 + i as f32, 0.4);
                p.faces.push(Face { key: format!("{group}-{i}"), n: 0, photo: format!("{group}-{i}.jpg").into(), area: [0.1; 4], print, person: group, not: Vec::new() });
            }
        }
        p.next_id = 2;
        assert_eq!(p.sort_groups(), 1);
        assert_eq!((p.face_count(0), p.face_count(1)), (5, 9));
        let rest: std::collections::HashSet<u32> = p.faces.iter().filter(|f| f.person > 1).map(|f| f.person).collect();
        assert_eq!(rest.len(), 1);
        assert_eq!(p.sort_groups(), 0, "once is enough");
    }

    #[test]
    fn new_faces_join_only_those_they_are_like() {
        let mut p = People::default();
        let a = print(1.0);
        for i in 0..4 {
            p.add_faces(Path::new("x.jpg"), &format!("{i}|1|t1"), vec![(0, [0.1; 4], like(&a, 3.0 + i as f32, 0.3))]);
        }
        let id = p.faces[0].person;
        assert_eq!(p.face_count(id), 4);
        p.rename(id, "Talia");
        // Somewhat like her (above the grouping line for the average face), not clearly.
        let mut by = 0.9;
        let vague = loop {
            let v = like(&a, 9.0, by);
            if dot(&v, &p.people[0].centre) < 0.6 {
                break v;
            }
            by += 0.02;
        };
        assert!(dot(&vague, &p.people[0].centre) >= crate::faces::SAME_PERSON_GROUP);
        p.add_faces(Path::new("y.jpg"), "y|1|t1", vec![(0, [0.1; 4], vague)]);
        p.add_faces(Path::new("z.jpg"), "z|1|t1", vec![(0, [0.1; 4], like(&a, 8.0, 0.3))]);
        assert!(p.names_in(Path::new("y.jpg")).is_empty(), "not named unasked");
        assert_eq!(p.names_in(Path::new("z.jpg")), vec!["Talia".to_owned()]);
    }

    #[test]
    fn a_regroup_can_be_undone() {
        let mut p = People::default();
        let a = print(1.0);
        let ia = p.assign(&a);
        for k in ["x|1", "x|2", "x|3"] {
            p.faces.push(Face { key: k.into(), n: 0, photo: "x".into(), area: [0.0; 4], print: a.clone(), person: ia, not: Vec::new() });
        }
        p.rename(ia, "Talia");
        let mut near = a.clone();
        near[3] += 0.05;
        let near = normalised(near);
        let nid = p.next_id;
        p.next_id += 1;
        p.people.push(Person::new(nid, near.clone()));
        p.faces.push(Face { key: "y|1".into(), n: 0, photo: "y".into(), area: [0.0; 4], print: near, person: nid, not: Vec::new() });
        let before: Vec<Option<String>> = p.faces.iter().map(|f| p.uid_of(f.person).map(str::to_owned)).collect();
        let plan = regroup_plan(p.regroup_input());
        let moves: Vec<(String, u8, String, String)> = plan.moves().map(|(k, n, from, to)| (k.to_owned(), n, p.uid_of(from).unwrap().to_owned(), p.uid_of(to).unwrap().to_owned())).collect();
        let (moved, ..) = p.regroup_apply(plan);
        assert_eq!(moved, 1);
        assert!(!p.people.iter().any(|x| x.id == nid), "the emptied group went");
        let (back, touched) = p.undo_moves(&moves);
        assert_eq!((back, touched), (1, vec![PathBuf::from("y")]));
        let after: Vec<Option<String>> = p.faces.iter().map(|f| p.uid_of(f.person).map(str::to_owned)).collect();
        assert_eq!(before, after, "every face is back with the group it was in");
        assert!(p.names_in(Path::new("y")).is_empty());
        assert_eq!(p.undo_moves(&moves).0, 0, "undoing twice changes nothing");
    }

    #[test]
    fn regroup_moves_clear_matches_but_not_rejected_faces() {
        let mut p = People::default();
        let (a, b) = (print(1.0), print(7.3));
        // Talia: three faces.
        let ia = p.assign(&a);
        for k in ["x|1", "x|2", "x|3"] {
            p.faces.push(Face { key: k.into(), n: 0, photo: "x".into(), area: [0.0; 4], print: a.clone(), person: ia, not: Vec::new() });
        }
        p.rename(ia, "Talia");
        // Two faces like hers that ended up in groups of their own, and one unlike her.
        let mut near = a.clone();
        near[3] += 0.05;
        let near = normalised(near);
        for (k, pr) in [("y|1", near.clone()), ("z|1", near.clone()), ("w|1", b.clone())] {
            let nid = p.next_id;
            p.next_id += 1;
            p.people.push(Person::new(nid, pr.clone()));
            p.faces.push(Face { key: k.into(), n: 0, photo: k[..1].into(), area: [0.0; 4], print: pr, person: nid, not: Vec::new() });
        }
        // The user said z is not Talia.
        let zi = p.faces.iter().position(|f| f.key == "z|1").unwrap();
        p.faces[zi].not.push(ia);
        let (moved, touched, skipped) = p.regroup();
        assert!(skipped.is_empty());
        assert_eq!(moved, 1, "only y joins Talia");
        assert_eq!(touched, vec![PathBuf::from("y")]);
        assert_eq!(p.names_in(Path::new("y")), vec!["Talia".to_owned()]);
        assert!(p.names_in(Path::new("z")).is_empty(), "a face said not to be her stays out");
        assert!(p.names_in(Path::new("w")).is_empty(), "an unlike face stays out");
        // Many photos at once give the same answers.
        let photos: Vec<PathBuf> = ["y", "z", "w", "nowhere"].iter().map(PathBuf::from).collect();
        for (photo, names) in p.names_for(&photos) {
            assert_eq!(names, p.names_in(&photo), "{}", photo.display());
        }
        // And "not her" survives saving as text: the 7th column.
        assert!(p.maybe(ia).iter().all(|(f, _)| f.key != "z|1"));
    }

    #[test]
    fn fingerprints_survive_saving_as_text() {
        let v = print(3.0);
        let back = crate::store::unpack(&crate::store::pack(&v));
        assert!(crate::faces::similarity_of(&v, &back) > 0.9999);
    }
}
