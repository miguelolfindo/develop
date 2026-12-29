//! The list of a library's photos and what each can be found by: people, keywords, date, camera,
//! lens, stars. The computer, Develop server and the phone apps all keep this one, so a search,
//! its counts and its suggestions are the same everywhere (search.rs has what can be asked).
//!
//! Each app finds the photos its own way (folders on a disk, a phone's photo library) and says
//! what it read; `Library` keeps it, counts it and searches it. Between runs it is in a file (see
//! list_file.rs), which can be searched the same way without having it all in memory.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::search::{natural_cmp, plain, About, Asked};

/// Separates words inside one field of the saved list (they cannot contain it).
pub(crate) const SEP: char = '\u{1f}';

/// (year, month, day) from "2026:07:01 14:03:00" (EXIF) or "2026-07-01T14:03:00" (ISO).
pub fn ymd(date: &str) -> Option<(u32, u32, u32)> {
    let num = |r: std::ops::Range<usize>| date.get(r).and_then(|s| s.parse::<u32>().ok());
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    (y > 1800 && (1..=12).contains(&m) && (1..=31).contains(&d)).then_some((y, m, d))
}

/// A time to the second, however it is written ("2026:07:01 14:03:00", "2026-07-01T14:03:00").
pub fn second(date: &str) -> Option<String> {
    let digits: String = date.chars().filter(char::is_ascii_digit).take(14).collect();
    (digits.len() == 14 && ymd(date).is_some()).then_some(digits)
}

/// How an app points at a photo: a path, or a phone's own name for it.
pub trait Place: Clone + Eq + Ord + Hash {
    fn text(&self) -> String;
    fn from_text(text: &str) -> Self;
    /// The photo's file name.
    fn name(&self) -> std::borrow::Cow<'_, str>;
    /// The folder a photo or folder (as text) is in.
    fn above(text: &str) -> Option<&str>;
}

impl Place for String {
    fn text(&self) -> String {
        self.clone()
    }
    fn from_text(text: &str) -> Self {
        text.to_owned()
    }
    fn name(&self) -> std::borrow::Cow<'_, str> {
        self.rsplit('/').next().unwrap_or("").into()
    }
    fn above(text: &str) -> Option<&str> {
        text.rsplit_once('/').map(|(folder, _)| folder).filter(|f| !f.is_empty())
    }
}

impl Place for std::path::PathBuf {
    fn text(&self) -> String {
        self.display().to_string()
    }
    fn from_text(text: &str) -> Self {
        text.into()
    }
    fn name(&self) -> std::borrow::Cow<'_, str> {
        self.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()
    }
    fn above(text: &str) -> Option<&str> {
        std::path::Path::new(text).parent().and_then(|p| p.to_str()).filter(|f| !f.is_empty())
    }
}

/// What a photo was read from: the size and time of its file, and the time of its edit file (0
/// without one). The times are as the app counts them. All 0: read it again.
pub type Stamp = (u64, u64, u64);

/// A word Develop found by looking at a photo, kept apart from the photo's own keywords: nobody
/// wrote it, and it isn't in the photo's edit file.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Automatic {
    pub word: String,
    /// How sure that is: `LIKELY` or `VERY_LIKELY`.
    pub sure: u8,
}

/// About three in four of these words are right.
pub const LIKELY: u8 = 1;
/// More than nine in ten of these words are right.
pub const VERY_LIKELY: u8 = 2;

impl Automatic {
    /// How sure it is, to show with the word.
    pub fn how_sure(&self) -> &'static str {
        if self.sure >= VERY_LIKELY { "Very likely" } else { "Likely" }
    }

    /// One after the other in one field of the list, each word followed by how sure it is.
    pub(crate) fn join(all: &[Automatic]) -> String {
        all.iter().map(|a| format!("{}{SEP}{}", a.word, a.sure)).collect::<Vec<_>>().join(&SEP.to_string())
    }

    pub(crate) fn split(field: &str) -> Vec<Automatic> {
        let parts: Vec<&str> = field.split(SEP).collect();
        parts.chunks_exact(2).filter(|p| !p[0].is_empty()).map(|p| Automatic { word: p[0].to_owned(), sure: p[1].parse().unwrap_or(LIKELY) }).collect()
    }
}

/// The automatic words that aren't among these keywords: one that was made a keyword is that.
pub fn besides<'a>(automatic: &'a [Automatic], keywords: &'a [String]) -> impl Iterator<Item = &'a Automatic> {
    automatic.iter().filter(|a| !keywords.iter().any(|k| k.to_lowercase() == a.word.to_lowercase()))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Photo {
    pub stamp: Stamp,
    /// When it was taken, as sortable text ("2026:12:24 18:30:00").
    pub taken: String,
    pub rating: u8,
    /// None: not read yet.
    pub edited: Option<bool>,
    /// A camera raw, as opposed to a finished picture (the app says: it knows the formats).
    pub raw: bool,
    pub keywords: Vec<String>,
    pub people: Vec<String>,
    /// Whether camera and lens were read (they may still be empty: not every photo says).
    pub shot_read: bool,
    pub camera: String,
    pub lens: String,
    /// Words found by looking at it, as Develop server says (also those among its keywords).
    pub automatic: Vec<Automatic>,
}

/// What an edit file says that a photo can be found by.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    pub rating: u8,
    pub edited: bool,
    pub keywords: Vec<String>,
    pub people: Vec<String>,
}

impl Words {
    pub fn of(side: crate::dvlp::Sidecar) -> Words {
        Words { rating: side.rating, edited: side.saved.is_some(), keywords: side.keywords, people: side.people }
    }
}

impl Words {
    /// What a photo will say once an edit made on `phone` is in its edit file (`ours`, empty when
    /// it has none), as the computer takes it in; none when it is in it already.
    pub fn with_phone_edit(ours: &str, theirs: &str, phone: &str, saved_at: u64) -> Option<Words> {
        crate::dvlp::with_phone_edit(ours, theirs, phone, saved_at, "").map(|text| Words::of(crate::dvlp::parse_sidecar(&text)))
    }
}

impl Photo {
    /// The photo as it is now, from what was known of it: only what changed is read again (`words`
    /// reads the edit file, `taken` the date). Opening the photo itself is the slow part, over a
    /// network above all, so when only its edit file changed (a name given to 20,000 photos),
    /// its date, camera and lens stand.
    pub fn renewed(known: Option<&Photo>, stamp: Stamp, words: impl FnOnce() -> Words, taken: impl FnOnce() -> String) -> Photo {
        let same_file = known.filter(|k| (k.stamp.0, k.stamp.1) == (stamp.0, stamp.1) && !k.taken.is_empty());
        if let Some(k) = known.filter(|k| k.stamp == stamp && k.edited.is_some()) {
            return k.clone();
        }
        let w = words();
        let mut photo = match same_file {
            Some(k) => k.clone(),
            None => Photo { taken: taken(), ..Default::default() },
        };
        photo.stamp = stamp;
        photo.set_words(w);
        photo
    }

    /// What a computer goes by after Develop server's list says `theirs` of a photo it knows as
    /// `known` (their stamps counted alike), or none when that changes nothing. A computer reads
    /// the same files, so it may know better: a change just made on it (stamp all 0), a newer edit
    /// file, the photo's date. A photo the server hasn't read is only half known: found at once,
    /// and read on this computer next time it looks.
    pub fn with_server(known: Option<&Photo>, theirs: &Photo) -> Option<Photo> {
        // (The automatic words are the server's alone.)
        let mut new = Self::read_by_either(known, theirs).or_else(|| known.cloned())?;
        new.automatic = theirs.automatic.clone();
        (Some(&new) != known).then_some(new)
    }

    fn read_by_either(known: Option<&Photo>, theirs: &Photo) -> Option<Photo> {
        let half = || {
            let mut p = theirs.clone();
            if !p.shot_read {
                p.stamp = (0, 0, p.stamp.2.max(1));
            }
            p
        };
        let Some(k) = known else { return Some(half()) };
        let (ours, there) = (k.stamp, theirs.stamp);
        let same_file = (ours.0, ours.1) == (there.0, there.1);
        let with_shot = |mut p: Photo, from: &Photo| {
            (p.shot_read, p.camera, p.lens) = (from.shot_read, from.camera.clone(), from.lens.clone());
            p
        };
        let ours_newer = ours == (0, 0, 0) || if same_file { there.2 < ours.2 } else { there.1 < ours.1 };
        let new = if ours_newer {
            if !same_file || k.shot_read {
                return None;
            }
            with_shot(k.clone(), theirs)
        } else if same_file {
            let mut p = if theirs.shot_read { theirs.clone() } else { with_shot(theirs.clone(), k) };
            if !k.taken.is_empty() {
                p.taken = k.taken.clone();
            }
            p
        } else {
            half()
        };
        Some(new)
    }

    pub fn set_words(&mut self, w: Words) {
        (self.rating, self.edited, self.keywords, self.people) = (w.rating, Some(w.edited), w.keywords, w.people);
    }

    /// The photo as a line of text, `place` first. Up to 0.6.5 this was how lists were kept; now
    /// it is how a list travels. The automatic words come last, when there are any: only apps that
    /// know them can read such a line.
    pub fn line(&self, place: &str) -> String {
        let j = |w: &[String]| w.join(&SEP.to_string());
        let more = format!("{}{SEP}{}{SEP}{}{SEP}{}{SEP}{}", self.edited.map_or("", |e| if e { "1" } else { "0" }), self.shot_read as u8, tidy(&self.camera), tidy(&self.lens), self.raw as u8);
        let found = if self.automatic.is_empty() { String::new() } else { format!("\t{}", Automatic::join(&self.automatic)) };
        format!("{place}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{more}{found}", self.stamp.0, self.stamp.1, self.stamp.2, tidy(&self.taken), self.rating, j(&self.keywords), j(&self.people))
    }

    pub fn read_line(line: &str) -> Option<(String, Photo)> {
        let num = |s: &str| s.parse::<u64>().unwrap_or(0);
        let words = |s: &str| s.split(SEP).filter(|w| !w.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 9 && f.len() != 10 {
            return None;
        }
        // The last field was empty up to 0.6.5.
        let more: Vec<&str> = f[8].split(SEP).collect();
        let known = more.len() == 5;
        let photo = Photo {
            stamp: (num(f[1]), num(f[2]), num(f[3])),
            taken: f[4].to_owned(),
            rating: f[5].parse().unwrap_or(0),
            keywords: words(f[6]),
            people: words(f[7]),
            // (Without an edit file it isn't edited, unless it says so.)
            edited: if known && !more[0].is_empty() { Some(more[0] == "1") } else { (num(f[3]) == 0).then_some(false) },
            raw: known && more[4] == "1",
            shot_read: known && more[1] == "1",
            camera: if known { more[2].to_owned() } else { String::new() },
            lens: if known { more[3].to_owned() } else { String::new() },
            automatic: f.get(9).map(|a| Automatic::split(a)).unwrap_or_default(),
        };
        Some((f[0].to_owned(), photo))
    }

    /// Camera and lens, as the photo's file names them.
    pub fn set_shot(&mut self, make: &str, model: &str, lens: &str) {
        (self.shot_read, self.camera, self.lens) = (true, camera_name(make, model), tidy(lens));
    }
}

fn tidy(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// "SONY" and "ILCE-7RM5" as "SONY ILCE-7RM5"; "NIKON CORPORATION" and "NIKON Z 8" as "NIKON Z 8".
pub fn camera_name(make: &str, model: &str) -> String {
    let (make, model) = (tidy(make), tidy(model));
    let maker = make.split(' ').next().unwrap_or("");
    if model.is_empty() {
        make
    } else if maker.is_empty() || model.to_lowercase().starts_with(&maker.to_lowercase()) {
        model
    } else {
        format!("{maker} {model}")
    }
}

/// A name, keyword, camera or lens to choose, with how many photos have it.
#[derive(Clone, Debug, PartialEq)]
pub struct Tag<K> {
    pub text: String,
    pub photos: usize,
    pub person: bool,
    /// The newest photo that has it, to show.
    pub cover: Option<K>,
}

/// What a library offers to choose from, each list most photos first.
#[derive(Clone, Debug)]
pub struct Choices<K> {
    pub people: Vec<Tag<K>>,
    pub keywords: Vec<Tag<K>>,
    pub cameras: Vec<Tag<K>>,
    pub lenses: Vec<Tag<K>>,
    /// The days of the oldest and the newest photo ("2026-12-24").
    pub first: Option<String>,
    pub last: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Library<K: Place> {
    photos: HashMap<K, Photo>,
    /// The photos that were added, changed or taken out since `changes` was last asked.
    touched: HashSet<K>,
}

impl<K: Place> Default for Library<K> {
    fn default() -> Self {
        Library { photos: HashMap::new(), touched: HashSet::new() }
    }
}

/// Photos that can be looked through: a list in memory, or one in its file.
pub trait Photos<K: Place> {
    fn each(&self, act: &mut dyn FnMut(&K, &Photo));
}

impl<K: Place> Photos<K> for Library<K> {
    fn each(&self, act: &mut dyn FnMut(&K, &Photo)) {
        self.photos.iter().for_each(|(k, p)| act(k, p));
    }
}

impl<K: Place> Library<K> {
    /// A list with these photos, as it is in its file already.
    pub fn of(photos: impl IntoIterator<Item = (K, Photo)>) -> Library<K> {
        Library { photos: photos.into_iter().collect(), touched: HashSet::new() }
    }

    pub fn photos(&self) -> &HashMap<K, Photo> {
        &self.photos
    }

    /// Add a photo, or put it in place of what was known of it. Whether that changed anything.
    pub fn put(&mut self, place: K, photo: Photo) -> bool {
        if self.photos.get(&place) == Some(&photo) {
            return false;
        }
        self.touched.insert(place.clone());
        self.photos.insert(place, photo);
        true
    }

    /// Take a photo out.
    pub fn take(&mut self, place: &K) -> Option<Photo> {
        let gone = self.photos.remove(place)?;
        self.touched.insert(place.clone());
        Some(gone)
    }

    /// Change what is known of a photo, if it is in the list.
    pub fn change(&mut self, place: &K, act: impl FnOnce(&mut Photo)) -> bool {
        let Some(mut photo) = self.photos.get(place).cloned() else { return false };
        act(&mut photo);
        self.put(place.clone(), photo)
    }

    /// Take out the photos `keep` says no to.
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        let gone: Vec<K> = self.photos.keys().filter(|k| !keep(k)).cloned().collect();
        gone.iter().for_each(|k| drop(self.take(k)));
    }

    /// Have exactly these photos from now on.
    pub fn replace(&mut self, photos: HashMap<K, Photo>) {
        self.retain(|k| photos.contains_key(k));
        for (k, p) in photos {
            self.put(k, p);
        }
    }

    /// What changed since this was last asked: each photo as it is now, or none when it is gone.
    /// For its file (`ListFile::write`); when that fails, `touch_all`.
    pub fn changes(&mut self) -> Vec<(K, Option<Photo>)> {
        std::mem::take(&mut self.touched).into_iter().map(|k| (k.clone(), self.photos.get(&k).cloned())).collect()
    }

    /// The photos `changes` would give now.
    pub fn changed(&self) -> &HashSet<K> {
        &self.touched
    }

    /// Have `changes` give every photo.
    pub fn touch_all(&mut self) {
        self.touched.extend(self.photos.keys().cloned());
    }

    /// The list as versions up to 0.6.5 kept it. Lines it can't read are left out: those photos
    /// are read again.
    pub fn read(text: &str) -> Library<K> {
        let mut library = Library::of(text.lines().filter_map(Photo::read_line).map(|(place, p)| (K::from_text(&place), p)));
        library.touch_all();
        library
    }

    /// See `choices` below.
    pub fn choices(&self, newer: &HashMap<K, Words>, shown: &dyn Fn(&K) -> bool) -> Choices<K> {
        choices(self, newer, shown)
    }

    /// See `folders` below.
    pub fn folders(&self, shown: &dyn Fn(&K) -> bool) -> Vec<Tag<K>> {
        folders(self, shown)
    }

    /// See `find` below.
    pub fn find(&self, asked: &Asked, newer: &HashMap<K, Words>, shown: &dyn Fn(&K) -> bool) -> Vec<(K, String)> {
        find(self, asked, newer, shown)
    }
}

/// The newest of some photos, as they are looked through one by one.
struct Newest<K> {
    taken: String,
    place: K,
}

impl<K: Place> Newest<K> {
    fn of(place: &K, taken: &str) -> Newest<K> {
        Newest { taken: taken.to_owned(), place: place.clone() }
    }

    fn see(&mut self, place: &K, taken: &str) {
        if (taken, place) > (self.taken.as_str(), &self.place) {
            *self = Newest::of(place, taken);
        }
    }
}

/// What the photos offer to choose from (`shown`: whether a photo counts; `newer`: as in
/// `find`). "beach" and "Beach" are one keyword, as in a search.
pub fn choices<K: Place>(list: &dyn Photos<K>, newer: &HashMap<K, Words>, shown: &dyn Fn(&K) -> bool) -> Choices<K> {
    struct Count<K> {
        text: String,
        photos: usize,
        cover: Newest<K>,
    }
    let mut all: [HashMap<String, Count<K>>; 4] = Default::default();
    let (mut first, mut last): (Option<String>, Option<String>) = (None, None);
    list.each(&mut |k, p| {
        if !shown(k) {
            return;
        }
        let one = std::slice::from_ref::<String>;
        let (people, keywords) = newer.get(k).map_or((&p.people, &p.keywords), |w| (&w.people, &w.keywords));
        // (An automatic word is found like a keyword, so it counts as one.)
        let automatic: Vec<String> = besides(&p.automatic, keywords).map(|a| a.word.clone()).collect();
        for (words, more, all) in [&people[..], keywords, one(&p.camera), one(&p.lens)].into_iter().zip([&[][..], &automatic, &[], &[]]).zip(&mut all).map(|((w, m), a)| (w, m, a)) {
            for w in words.iter().chain(more).filter(|w| !w.is_empty()) {
                let c = all.entry(w.to_lowercase()).or_insert_with(|| Count { text: w.clone(), photos: 0, cover: Newest::of(k, &p.taken) });
                c.photos += 1;
                c.cover.see(k, &p.taken);
                // Whichever way it is written, the same one each time.
                if *w < c.text {
                    c.text = w.clone();
                }
            }
        }
        if !p.taken.is_empty() {
            if first.as_ref().is_none_or(|f| p.taken < *f) {
                first = Some(p.taken.clone());
            }
            if last.as_ref().is_none_or(|l| p.taken > *l) {
                last = Some(p.taken.clone());
            }
        }
    });
    let mut person = true;
    let [people, keywords, cameras, lenses] = all.map(|all| {
        let mut v: Vec<Tag<K>> = all.into_values().map(|c| Tag { text: c.text, photos: c.photos, person, cover: Some(c.cover.place) }).collect();
        person = false;
        most_first(&mut v);
        v
    });
    let day = |d: Option<String>| d.as_deref().and_then(|d| d.get(..10)).map(|d| d.replace(':', "-"));
    Choices { people, keywords, cameras, lenses, first: day(first), last: day(last) }
}

/// The keywords of a library, the photos' own apart from those found automatically.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WordCounts {
    /// Each word and how many photos have it, most first.
    pub own: Vec<(String, usize)>,
    pub automatic: Vec<(String, usize)>,
    /// Photos without a keyword of their own.
    pub without: usize,
}

/// Count the keywords. (An automatic word that is among a photo's own is counted there only.)
pub fn word_counts<K: Place>(list: &dyn Photos<K>) -> WordCounts {
    let (mut own, mut automatic): (HashMap<String, (String, usize)>, HashMap<String, (String, usize)>) = Default::default();
    let mut without = 0;
    let count = |all: &mut HashMap<String, (String, usize)>, word: &String| {
        let one = all.entry(word.to_lowercase()).or_insert_with(|| (word.clone(), 0));
        one.1 += 1;
        // Whichever way it is written, the same one each time.
        if *word < one.0 {
            one.0 = word.clone();
        }
    };
    list.each(&mut |_, p| {
        without += p.keywords.is_empty() as usize;
        p.keywords.iter().for_each(|w| count(&mut own, w));
        besides(&p.automatic, &p.keywords).for_each(|a| count(&mut automatic, &a.word));
    });
    let sorted = |all: HashMap<String, (String, usize)>| {
        let mut all: Vec<(String, usize)> = all.into_values().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| natural_cmp(&a.0, &b.0)));
        all
    };
    WordCounts { own: sorted(own), automatic: sorted(automatic), without }
}

/// Which photos to list for a keyword.
#[derive(Clone, Debug, PartialEq)]
pub enum WordPhotos {
    /// Those with it among their own.
    Own(String),
    /// Those it was found on automatically, and that don't have it of their own.
    Automatic(String),
    /// Those without a keyword of their own.
    Without,
}

/// These photos, oldest first.
pub fn photos_with<K: Place>(list: &dyn Photos<K>, which: &WordPhotos) -> Vec<K> {
    let word = match which {
        WordPhotos::Own(w) | WordPhotos::Automatic(w) => w.to_lowercase(),
        WordPhotos::Without => String::new(),
    };
    let mut found: Vec<(String, K)> = Vec::new();
    list.each(&mut |k, p| {
        let fits = match which {
            WordPhotos::Own(_) => p.keywords.iter().any(|w| w.to_lowercase() == word),
            WordPhotos::Automatic(_) => besides(&p.automatic, &p.keywords).any(|a| a.word.to_lowercase() == word),
            WordPhotos::Without => p.keywords.is_empty(),
        };
        if fits {
            found.push((p.taken.clone(), k.clone()));
        }
    });
    found.sort();
    found.into_iter().map(|(_, k)| k).collect()
}

/// The folders with photos, by name, each counting those in the folders inside it too.
pub fn folders<K: Place>(list: &dyn Photos<K>, shown: &dyn Fn(&K) -> bool) -> Vec<Tag<K>> {
    let mut own: HashMap<String, (usize, Newest<K>)> = HashMap::new();
    list.each(&mut |k, p| {
        if !shown(k) {
            return;
        }
        let text = k.text();
        let Some(folder) = K::above(&text) else { return };
        match own.get_mut(folder) {
            Some((n, cover)) => {
                *n += 1;
                cover.see(k, &p.taken);
            }
            None => {
                own.insert(folder.to_owned(), (1, Newest::of(k, &p.taken)));
            }
        }
    });
    let mut all: HashMap<&str, (usize, Newest<K>)> = HashMap::new();
    for (folder, (n, cover)) in &own {
        let mut at = Some(folder.as_str());
        while let Some(f) = at {
            let have = all.entry(f).or_insert_with(|| (0, Newest::of(&cover.place, &cover.taken)));
            have.0 += n;
            have.1.see(&cover.place, &cover.taken);
            at = K::above(f);
        }
    }
    let mut v: Vec<Tag<K>> = all.into_iter().map(|(f, (photos, cover))| Tag { text: f.to_owned(), photos, person: false, cover: Some(cover.place) }).collect();
    v.sort_by(|a, b| natural_cmp(&a.text, &b.text));
    v
}

/// The photos that fit everything asked, in the order asked, with when each was taken; none
/// when nothing is asked. `shown`: whether a photo may be found (its folder is looked at by
/// whoever searches). `newer`: what an edit says that isn't in the photo's edit file yet.
pub fn find<K: Place>(list: &dyn Photos<K>, asked: &Asked, newer: &HashMap<K, Words>, shown: &dyn Fn(&K) -> bool) -> Vec<(K, String)> {
    let Some(wanted) = asked.wanted() else { return Vec::new() };
    let mut found: Vec<(K, String)> = Vec::new();
    list.each(&mut |k, p| {
        let (people, keywords, rating, edited) = match newer.get(k) {
            Some(w) => (&w.people, &w.keywords, w.rating, w.edited),
            None => (&p.people, &p.keywords, p.rating, p.edited == Some(true)),
        };
        let name = k.name();
        let about = About { name: &name, people, keywords, automatic: &p.automatic, camera: &p.camera, lens: &p.lens, taken: &p.taken, rating, edited, raw: p.raw };
        if wanted.fits(&about) && shown(k) {
            found.push((k.clone(), p.taken.clone()));
        }
    });
    found.sort_by(|a, b| {
        let time = if asked.oldest_first { a.1.cmp(&b.1) } else { b.1.cmp(&a.1) };
        time.then_with(|| natural_cmp(&a.0.text(), &b.0.text())).then_with(|| a.0.cmp(&b.0))
    });
    found
}

impl<K: Clone> Choices<K> {
    /// People and keywords as one list, for a search box that takes both.
    pub fn names(&self) -> Vec<Tag<K>> {
        let mut all: HashMap<String, Tag<K>> = HashMap::new();
        for t in self.people.iter().chain(&self.keywords) {
            match all.get_mut(&t.text.to_lowercase()) {
                Some(have) => have.photos += t.photos,
                None => {
                    all.insert(t.text.to_lowercase(), t.clone());
                }
            }
        }
        let mut v: Vec<Tag<K>> = all.into_values().collect();
        most_first(&mut v);
        v
    }
}

fn most_first<K>(v: &mut [Tag<K>]) {
    v.sort_by(|a, b| b.photos.cmp(&a.photos).then_with(|| a.text.cmp(&b.text)));
}

/// How many suggestions show at once.
const SUGGESTIONS: usize = 8;

/// Whether a word of `text` starts with `phrase` (written `plain`): "ol" fits Talia Oliver.
fn starts_word(text: &str, phrase: &str) -> bool {
    let low = plain(text);
    low.starts_with(phrase) || low.contains(&format!(" {phrase}")) || low.contains(&format!("-{phrase}"))
}

/// The choices of one field (people, say, from `Choices`) fitting what is typed in it, most used
/// first; before anything is typed, the most used. `picked` are not suggested again.
pub fn suggest_in<'a, K>(tags: &'a [Tag<K>], typed: &str, picked: &[String]) -> Vec<&'a Tag<K>> {
    let typed = plain(&typed.split_whitespace().collect::<Vec<_>>().join(" "));
    let picked: Vec<String> = picked.iter().map(|p| p.to_lowercase()).collect();
    tags.iter().filter(|t| (typed.is_empty() || starts_word(&t.text, &typed)) && !picked.contains(&t.text.to_lowercase())).take(SUGGESTIONS).collect()
}

/// A suggestion for what is being typed in a search box that takes everything: picking it puts
/// its name in quotes in place of the last `replaces` words typed.
#[derive(Clone, Debug)]
pub struct Suggestion<K> {
    pub tag: Tag<K>,
    pub replaces: usize,
}

/// The names and keywords fitting the end of `query` . The last three
/// words typed are tried first, then two, then one, so "talia ol" suggests Talia Oliver.
/// Names already picked (in quotes) are not suggested again.
pub fn suggestions<K: Clone>(tags: &[Tag<K>], query: &str) -> Vec<Suggestion<K>> {
    if query.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    // What is being typed: after the last quote (inside an open one, everything typed in it).
    let quotes = query.matches('"').count();
    let tail = query.rsplit('"').next().unwrap_or("");
    let words: Vec<String> = tail.split_whitespace().map(plain).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let picked: Vec<String> = query.split('"').skip(1).step_by(2).take(quotes / 2).map(str::to_lowercase).collect();
    let most = if quotes % 2 == 1 { words.len() } else { words.len().min(3) };
    for k in (1..=most).rev() {
        let phrase = words[words.len() - k..].join(" ");
        let fits = |t: &&Tag<K>| starts_word(&t.text, &phrase) && !picked.contains(&t.text.to_lowercase());
        let mut found: Vec<&Tag<K>> = tags.iter().filter(fits).collect();
        if found.is_empty() {
            continue;
        }
        // People first; each list is already most used first.
        found.sort_by_key(|t| !t.person);
        return found.into_iter().take(SUGGESTIONS).map(|t| Suggestion { tag: t.clone(), replaces: if quotes % 2 == 1 { usize::MAX } else { k } }).collect();
    }
    Vec::new()
}

/// `query` with the words a suggestion replaces taken off and its name put in, in quotes.
pub fn pick<K>(query: &str, s: &Suggestion<K>) -> String {
    let mut out = query.to_owned();
    if s.replaces == usize::MAX {
        // Typed inside an open quote: everything from it.
        out.truncate(out.rfind('"').unwrap_or(0));
    } else {
        for _ in 0..s.replaces {
            let trimmed = out.trim_end().len();
            out.truncate(trimmed);
            let cut = out.rfind(char::is_whitespace).map_or(0, |i| i + 1);
            out.truncate(cut);
        }
    }
    let lead = if out.is_empty() || out.ends_with(char::is_whitespace) { "" } else { " " };
    format!("{out}{lead}\"{}\" ", s.tag.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(taken: &str, camera: &str, lens: &str, rating: u8, edited: bool, people: &[&str]) -> Photo {
        Photo { stamp: (1, 2, 3), taken: taken.into(), camera: camera.into(), lens: lens.into(), rating, edited: Some(edited), raw: false, shot_read: true, people: people.iter().map(|p| p.to_string()).collect(), keywords: vec![], automatic: Vec::new() }
    }

    fn library() -> Library<String> {
        let mut l: Library<String> = Library::default();
        l.photos.insert("p/2025/a.ARW".into(), photo("2025:12:31 23:59:59", "SONY A", "50mm", 3, true, &["Ana", "Ben"]));
        l.photos.insert("p/2026/b.jpg".into(), photo("2026:01:01 00:00:00", "NIKON B", "35mm", 0, false, &["Ana"]));
        l.photos.insert("p/2026/x/c.ARW".into(), photo("2026:02:01 10:00:00", "SONY A", "35mm", 5, false, &[]));
        l.photos.insert("p/2026b/d.jpg".into(), photo("", "", "", 1, false, &["Ben"]));
        l.photos.get_mut("p/2026/b.jpg").unwrap().keywords = vec!["Beach".into(), "red car".into()];
        for (k, p) in &mut l.photos {
            p.raw = k.ends_with("ARW");
        }
        l
    }

    #[test]
    fn own_and_automatic_words_are_counted_apart() {
        let photo = |taken: &str, own: &[&str], found: &[&str]| Photo {
            taken: taken.into(),
            keywords: own.iter().map(|w| w.to_string()).collect(),
            automatic: found.iter().map(|w| Automatic { word: w.to_string(), sure: LIKELY }).collect(),
            ..Default::default()
        };
        let list = Library::of([
            ("c".to_owned(), photo("2024", &["Sea", "dog"], &["sea", "sky"])),
            ("b".to_owned(), photo("2023", &["sea"], &[])),
            ("a".to_owned(), photo("2025", &[], &["Sea"])),
        ]);
        let counts = word_counts(&list);
        assert_eq!(counts.own, [("Sea".to_owned(), 2), ("dog".to_owned(), 1)]);
        assert_eq!(counts.automatic, [("Sea".to_owned(), 1), ("sky".to_owned(), 1)]);
        assert_eq!(counts.without, 1);
        assert_eq!(photos_with(&list, &WordPhotos::Own("SEA".into())), ["b", "c"]);
        assert_eq!(photos_with(&list, &WordPhotos::Automatic("sea".into())), ["a"]);
        assert_eq!(photos_with(&list, &WordPhotos::Without), ["a"]);
    }

    #[test]
    fn every_field_narrows_the_search() {
        let l = library();
        let mut newer = HashMap::new();
        let find = |newer: &HashMap<String, Words>, a: Asked| l.find(&a, newer, &|_| true).into_iter().map(|h| h.0.rsplit('/').next().unwrap().to_owned()).collect::<Vec<_>>();
        let v = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(find(&newer, Asked::default()).is_empty());
        assert_eq!(find(&newer, Asked { people: v(&["ana"]), ..Default::default() }), ["b.jpg", "a.ARW"]);
        assert_eq!(find(&newer, Asked { people: v(&["ana"]), oldest_first: true, ..Default::default() }), ["a.ARW", "b.jpg"]);
        assert_eq!(find(&newer, Asked { people: v(&["Ana", "Ben"]), ..Default::default() }), ["a.ARW"]);
        assert_eq!(find(&newer, Asked { people: v(&["Ana"]), keywords: v(&["beach"]), ..Default::default() }), ["b.jpg"]);
        assert_eq!(find(&newer, Asked { from: Some("2025-12-31".into()), to: Some("2026-01-01".into()), ..Default::default() }), ["b.jpg", "a.ARW"]);
        assert_eq!(find(&newer, Asked { to: Some("2025-12-31".into()), ..Default::default() }), ["a.ARW"]);
        assert_eq!(find(&newer, Asked { cameras: v(&["sony a"]), lenses: v(&["35mm"]), ..Default::default() }), ["c.ARW"]);
        assert_eq!(find(&newer, Asked { cameras: v(&["SONY A", "NIKON B"]), raw: Some(false), ..Default::default() }), ["b.jpg"]);
        assert_eq!(find(&newer, Asked { edited: Some(true), ..Default::default() }), ["a.ARW"]);
        assert_eq!(find(&newer, Asked { words: "ana b".into(), ..Default::default() }), ["b.jpg", "a.ARW"], "Beach, Ben");
        let edit = |rating, keywords: &[&str]| Words { rating, edited: true, keywords: v(keywords), people: v(&["Ana"]) };
        newer.insert("p/2026/b.jpg".into(), edit(4, &["Beach", "kite"]));
        newer.insert("p/2025/a.ARW".into(), edit(0, &[]));
        assert_eq!(find(&newer, Asked { stars: 4, ..Default::default() }), ["c.ARW", "b.jpg"]);
        assert_eq!(find(&newer, Asked { keywords: v(&["kite"]), ..Default::default() }), ["b.jpg"]);
        assert!(l.choices(&newer, &|_| true).keywords.iter().any(|t| t.text == "kite"));
    }

    #[test]
    fn a_phone_edit_counts_until_the_computer_took_it_in() {
        let h = crate::dvlp::SIDECAR_HEADER;
        let (ours, theirs) = (format!("{h}\nrating\t2\nkeywords\tsea\npeople\tAna\n"), format!("{h}\nkeywords\tkite\n"));
        let w = Words::with_phone_edit(&ours, &theirs, "Phone", 100).unwrap();
        assert_eq!((w.rating, w.keywords, w.people), (2, vec!["sea".to_owned(), "kite".into()], vec!["Ana".to_owned()]));
        let taken_in = crate::dvlp::with_phone_edit(&ours, &theirs, "Phone", 100, "Here").unwrap();
        assert_eq!(Words::with_phone_edit(&taken_in, &theirs, "Phone", 100), None);
    }

    #[test]
    fn choices_are_counted_with_their_newest_photo() {
        let c = library().choices(&HashMap::new(), &|_| true);
        let of = |t: &[Tag<String>]| t.iter().map(|t| (t.text.clone(), t.photos, t.cover.clone().unwrap())).collect::<Vec<_>>();
        assert_eq!(of(&c.people), [("Ana".into(), 2, "p/2026/b.jpg".into()), ("Ben".into(), 2, "p/2025/a.ARW".to_owned())]);
        assert_eq!(of(&c.cameras)[0], ("SONY A".into(), 2, "p/2026/x/c.ARW".into()));
        assert_eq!((c.first.as_deref(), c.last.as_deref()), (Some("2025-12-31"), Some("2026-02-01")));
        assert_eq!(c.names().iter().map(|t| (t.text.as_str(), t.person)).collect::<Vec<_>>(), [("Ana", true), ("Ben", true), ("Beach", false), ("red car", false)]);
        let texts = |t: Vec<&Tag<String>>| t.into_iter().map(|t| t.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(suggest_in(&c.keywords, "CA", &[])), ["red car"], "any word of it");
        assert_eq!(texts(suggest_in(&c.people, "", &["ana".into()])), ["Ben"], "the most used before typing, not what is picked");
        assert!(suggest_in(&c.keywords, "each", &[]).is_empty());
    }

    #[test]
    fn photos_come_back_from_their_lines_and_older_lists_are_read() {
        for (k, p) in &library().photos {
            assert_eq!(Photo::read_line(&p.line(k)), Some((k.clone(), p.clone())));
        }
        let old = "O:\\a b\\c.ARW\t5\t6\t7\t2026:01:02 03:04:05\t4\tbeach\u{1f}sea\tAna\t\n";
        let p = &Library::<std::path::PathBuf>::read(old).photos[std::path::Path::new("O:\\a b\\c.ARW")];
        assert_eq!((p.stamp, p.rating, p.keywords.len(), p.people.len(), p.shot_read, p.edited), ((5, 6, 7), 4, 2, 1, false, None));
    }

    #[test]
    fn what_changed_is_known() {
        let mut l = library();
        l.changes();
        let b = l.photos["p/2026/b.jpg"].clone();
        assert!(!l.put("p/2026/b.jpg".into(), b.clone()));
        assert!(!l.change(&"p/2026/b.jpg".to_owned(), |p| p.rating = 0) && !l.change(&"none".to_owned(), |p| p.rating = 1));
        assert!(l.changes().is_empty());
        l.replace(HashMap::from([("p/2026/b.jpg".to_owned(), b), ("p/new.jpg".to_owned(), Photo::default())]));
        let mut changes: Vec<_> = l.changes().into_iter().map(|(k, p)| (k, p.is_some())).collect();
        changes.sort();
        assert_eq!(changes, [("p/2025/a.ARW".to_owned(), false), ("p/2026/x/c.ARW".into(), false), ("p/2026b/d.jpg".into(), false), ("p/new.jpg".into(), true)]);
    }

    #[test]
    fn only_what_changed_is_read_again() {
        let words = || Words { rating: 2, edited: true, keywords: vec!["new".into()], people: vec![] };
        let known = photo("2026:01:01 00:00:00", "SONY A", "50mm", 1, false, &["Ana"]);
        assert_eq!(Photo::renewed(Some(&known), (1, 2, 3), || panic!(), || panic!()), known);
        let p = Photo::renewed(Some(&known), (1, 2, 9), words, || panic!("only the edit file changed"));
        assert_eq!((p.rating, p.edited, p.camera.as_str(), p.people.len(), p.stamp), (2, Some(true), "SONY A", 0, (1, 2, 9)));
        let p = Photo::renewed(Some(&known), (8, 2, 3), words, || "later".into());
        assert_eq!((p.taken.as_str(), p.shot_read, p.camera.as_str()), ("later", false, ""));
    }

    #[test]
    fn a_computer_takes_what_the_server_knows_better() {
        let theirs = Photo { stamp: (5, 100, 200), ..photo("2026:01:01 00:00:00", "SONY A", "50mm", 4, true, &["Ana"]) };
        let ours = |stamp: Stamp| Photo { stamp, ..photo("2026:01:01 00:00:01", "", "", 1, false, &[]) };
        let with = |k: &Photo| Photo::with_server(Some(k), &theirs);
        // Not known yet: as it is there, or only until it is read here.
        assert_eq!(Photo::with_server(None, &theirs), Some(theirs.clone()));
        let unread = Photo { shot_read: false, camera: String::new(), lens: String::new(), ..theirs.clone() };
        let half = Photo::with_server(None, &unread).unwrap();
        assert_eq!((half.stamp, half.rating), ((0, 0, 200), 4));
        assert_eq!(with(&half), Some(theirs.clone()), "read there since");
        // The same photo with a newer edit there, or a newer one here.
        let p = with(&Photo { shot_read: false, ..ours((5, 100, 150)) }).unwrap();
        assert_eq!((p.rating, p.taken.as_str(), p.camera.as_str(), p.stamp), (4, "2026:01:01 00:00:01", "SONY A", (5, 100, 200)));
        let p = with(&Photo { shot_read: false, ..ours((5, 100, 250)) }).unwrap();
        assert_eq!((p.rating, p.camera.as_str(), p.stamp.2), (1, "SONY A", 250));
        // Just changed here, and a photo that is another file now.
        assert_eq!(with(&ours((0, 0, 0))), None);
        assert_eq!(with(&ours((9, 300, 0))), None);
        assert_eq!(with(&ours((9, 50, 900))), Some(theirs.clone()));
        assert_eq!(Photo::with_server(Some(&theirs), &theirs), None);
        // What was read here isn't lost to a server that hasn't read it.
        assert_eq!(Photo::with_server(Some(&theirs), &unread), None);
    }

    #[test]
    fn folders_count_what_is_inside_them() {
        let f = library().folders(&|k| !k.ends_with("d.jpg"));
        assert_eq!(f.iter().map(|t| (t.text.as_str(), t.photos, t.cover.as_deref().unwrap())).collect::<Vec<_>>(), [("p", 3, "p/2026/x/c.ARW"), ("p/2025", 1, "p/2025/a.ARW"), ("p/2026", 2, "p/2026/x/c.ARW"), ("p/2026/x", 1, "p/2026/x/c.ARW")]);
    }

    #[test]
    fn camera_names() {
        assert_eq!(camera_name("SONY", "ILCE-7RM5"), "SONY ILCE-7RM5");
        assert_eq!(camera_name("NIKON CORPORATION", "NIKON Z 8 \0"), "NIKON Z 8");
        assert_eq!(camera_name("", ""), "");
    }

    #[test]
    fn suggestions_for_what_is_typed() {
        let tags: Vec<Tag<String>> = vec![
            Tag { text: "Talia Oliver".into(), photos: 15000, person: true, cover: None },
            Tag { text: "Erin Oliver".into(), photos: 14000, person: true, cover: None },
            Tag { text: "Talia Reyes".into(), photos: 20, person: true, cover: None },
            Tag { text: "Italian".into(), photos: 5000, person: false, cover: None },
            Tag { text: "olive".into(), photos: 9000, person: false, cover: None },
        ];
        let names = |q: &str| suggestions(&tags, q).into_iter().map(|s| s.tag.text).collect::<Vec<_>>();
        assert_eq!(names("tal"), ["Talia Oliver", "Talia Reyes"], "word starts only, not Italian");
        assert_eq!(names("ol"), ["Talia Oliver", "Erin Oliver", "olive"], "people first");
        assert_eq!(names("talia ol"), ["Talia Oliver"], "the last words together");
        assert!(names("tal ").is_empty(), "nothing being typed");
        assert_eq!(names("\"Talia Oliver\" erin"), ["Erin Oliver"]);
        let s = &suggestions(&tags, "beach talia ol")[0];
        assert_eq!(pick("beach talia ol", s), "beach \"Talia Oliver\" ");
        let s = &suggestions(&tags, "\"Talia Oliver\" er")[0];
        assert_eq!(pick("\"Talia Oliver\" er", s), "\"Talia Oliver\" \"Erin Oliver\" ");
        let s = &suggestions(&tags, "\"tal")[0];
        assert_eq!(pick("\"tal", s), "\"Talia Oliver\" ");
    }
}
