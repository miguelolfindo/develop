//! Searching, for the phone apps: the phone's own photos kept in the same list as on a computer
//! (library.rs), the phone's copy of Develop server's list, the suggestions while typing, and how
//! the server is asked.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::library::{self, besides, suggest_in, Automatic, Choices, Photo, Tag, Words};
use crate::list_file::{ListFile, Page};
use crate::search::Asked;

/// A photo in the phone's own photo library, as the app read it.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct PhonePhoto {
    /// The phone's own name for it, always the same.
    pub id: String,
    /// The file name.
    pub name: String,
    /// Changes when the photo does (the time it was last changed, say).
    pub changed: u64,
    /// "2026:12:24 18:30:00": the time as the camera wrote it in the photo, not moved to another
    /// time zone, or the same photo on the server isn't known for the same.
    pub taken: String,
    /// A camera raw (as opposed to a finished picture).
    pub raw: bool,
    /// Camera and lens; none until they are read, which takes opening the photo.
    pub shot: Option<PhoneShot>,
    /// Its Develop edit file, when the phone has one.
    pub edits: Option<String>,
}

/// Camera and lens as the photo says them; empty where it doesn't.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct PhoneShot {
    pub make: String,
    pub model: String,
    pub lens: String,
}

/// Something to choose in a field, and how many photos have it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Choice {
    pub name: String,
    pub photos: u32,
    /// One of the photos, to show: an id from the phone, or a path on the server.
    pub cover: String,
    /// `cover` is one of the phone's own photos.
    pub cover_on_phone: bool,
}

/// What the photos offer to choose from, most photos first.
#[derive(Clone, Debug, Default)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct PhoneChoices {
    pub people: Vec<Choice>,
    pub keywords: Vec<Choice>,
    pub cameras: Vec<Choice>,
    pub lenses: Vec<Choice>,
    /// The days of the oldest and the newest photo ("2026-12-24").
    pub first: Option<String>,
    pub last: Option<String>,
}

/// A photo that was found.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct Found {
    /// The phone's own name for it, or its path on the server, as everywhere the server is asked
    /// about a photo.
    pub place: String,
    /// One of the phone's own photos, as opposed to one on the server.
    pub on_phone: bool,
    /// The same photo is in the other place too, and this is what it goes by there: its path on the
    /// server when `on_phone`, else the phone's own name for it.
    pub also: Option<String>,
    pub taken: String,
    pub rating: u8,
    pub edited: bool,
    pub raw: bool,
}

impl Found {
    fn of(place: &str, on_phone: bool, taken: String, p: &Photo) -> Found {
        Found { place: place.to_owned(), on_phone, also: None, taken, rating: p.rating, edited: p.edited == Some(true), raw: p.raw }
    }
}

/// A month of the phone's own photos, for showing them all.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct PhotoMonth {
    /// "December 2026"; "No date" for photos without one, which come last.
    pub title: String,
    /// The phone's own names for them, newest first.
    pub ids: Vec<String>,
}

const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/// The list of the phone's own photos, kept in a file.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct PhoneLibrary {
    list: Mutex<ListFile>,
}

impl PhoneChoices {
    fn of(c: Choices<String>, on_phone: bool) -> PhoneChoices {
        let list = |t: Vec<Tag<String>>| t.into_iter().map(|t| Choice::of(t, on_phone)).collect();
        PhoneChoices { people: list(c.people), keywords: list(c.keywords), cameras: list(c.cameras), lenses: list(c.lenses), first: c.first, last: c.last }
    }
}

impl Choice {
    fn of(t: Tag<String>, on_phone: bool) -> Choice {
        let cover = t.cover.map(|c| if on_phone { id_of(&c).to_owned() } else { c }).unwrap_or_default();
        Choice { name: t.text, photos: t.photos as u32, cover, cover_on_phone: on_phone }
    }

    /// Two lists of choices as one, the same way written once. `both`: how many photos were counted
    /// in each list, by what they have.
    fn together(phone: Vec<Choice>, server: Vec<Choice>, both: &HashMap<String, u32>) -> Vec<Choice> {
        let mut all: HashMap<String, Choice> = phone.into_iter().map(|c| (c.name.to_lowercase(), c)).collect();
        for mut c in server {
            let name = c.name.to_lowercase();
            c.photos = c.photos.saturating_sub(both.get(&name).copied().unwrap_or(0));
            match all.entry(name) {
                // (The phone's own photo is shown for it: that one is there at once.)
                std::collections::hash_map::Entry::Occupied(mut have) => {
                    let have = have.get_mut();
                    have.photos += c.photos;
                    if c.name < have.name {
                        have.name = c.name;
                    }
                }
                std::collections::hash_map::Entry::Vacant(free) => {
                    free.insert(c);
                }
            }
        }
        let mut all: Vec<Choice> = all.into_values().collect();
        all.sort_by(|a, b| b.photos.cmp(&a.photos).then_with(|| a.name.cmp(&b.name)));
        all
    }
}

/// What tells that a photo on the phone and one on the server are the same: the file name and the
/// second it was taken. None when that isn't known: a name alone comes back on many cameras.
fn same_photo(key: &str, taken: &str) -> Option<(String, String)> {
    let taken = taken.get(..19)?;
    Some((key.rsplit('/').next().unwrap_or(key).to_lowercase(), taken.to_owned()))
}

// In the list a photo is its id, a slash and its file name.
fn id_of(key: &str) -> &str {
    key.rsplit_once('/').map_or(key, |(id, _)| id)
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl PhoneLibrary {
    /// `file`: where the list is kept, in the app's own storage and left out of backups. It is made
    /// the first time. Everything put in is kept at once.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new(file: String) -> Arc<PhoneLibrary> {
        Arc::new(PhoneLibrary { list: Mutex::new(ListFile::open(Path::new(&file))) })
    }

    /// Each photo in the list with its `changed`: the ones the app need not read again.
    pub fn known(&self) -> HashMap<String, u64> {
        let mut known = HashMap::new();
        library::Photos::each(&*self.list.lock().unwrap(), &mut |k, p| {
            known.insert(id_of(k).to_owned(), p.stamp.1);
        });
        known
    }

    /// Photos whose camera and lens are still to be read.
    pub fn without_camera(&self) -> Vec<String> {
        let mut left = Vec::new();
        library::Photos::each(&*self.list.lock().unwrap(), &mut |k, p| {
            if !p.shot_read {
                left.push(id_of(k).to_owned());
            }
        });
        left
    }

    /// Add photos, or put them in place of what was known of them.
    pub fn put(&self, photos: Vec<PhonePhoto>) {
        let mut list = self.list.lock().unwrap();
        let mut changes: Vec<(String, Option<Photo>)> = Vec::new();
        for p in photos {
            let mut photo = Photo { stamp: (0, p.changed, 0), taken: p.taken, raw: p.raw, ..Default::default() };
            photo.set_words(p.edits.map(|text| Words::of(crate::dvlp::parse_sidecar(&text))).unwrap_or_default());
            if let Some(s) = p.shot {
                photo.set_shot(&s.make, &s.model, &s.lens);
            }
            let key = format!("{}/{}", p.id, p.name.replace('/', "_"));
            changes.extend(at_id(&list, &p.id).into_iter().filter(|old| *old != key).map(|old| (old, None)));
            changes.push((key, Some(photo)));
        }
        // (Not kept: they are read again next time.)
        let _ = list.write(&changes);
    }

    /// All the photos in the list by month, the newest first: how the phone's gallery is shown. By
    /// `PhonePhoto::taken`, so it gets better once each photo was opened for its camera and lens; for one
    /// the camera wrote no time in, put the file's.
    pub fn months(&self) -> Vec<PhotoMonth> {
        let mut all: Vec<(String, String)> = Vec::new();
        library::Photos::each(&*self.list.lock().unwrap(), &mut |k, p| all.push((p.taken.clone(), k.to_owned())));
        let mut dated = Vec::with_capacity(all.len());
        for (taken, key) in all {
            let month = || Some((taken.get(..4)?.parse::<u32>().ok().filter(|y| *y > 0)?, taken.get(5..7)?.parse::<usize>().ok().filter(|m| (1..=12).contains(m))?));
            dated.push((month(), taken.clone(), key));
        }
        // (Those of the same second by file name, as in a burst, the last first too.)
        let name = |k: &str| k.rsplit('/').next().unwrap_or(k).to_owned();
        dated.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| crate::search::natural_cmp(&name(&b.2), &name(&a.2))).then_with(|| b.2.cmp(&a.2)));
        let mut out: Vec<PhotoMonth> = Vec::new();
        let mut last = None;
        for (month, _, key) in dated {
            if out.is_empty() || last != Some(month) {
                let title = month.map_or("No date".to_owned(), |(y, m)| format!("{} {y}", MONTHS[m - 1]));
                out.push(PhotoMonth { title, ids: Vec::new() });
                last = Some(month);
            }
            if let Some(m) = out.last_mut() {
                m.ids.push(id_of(&key).to_owned());
            }
        }
        out
    }

    /// Photos no longer on the phone, or that the app may no longer see.
    pub fn remove(&self, ids: Vec<String>) {
        let mut list = self.list.lock().unwrap();
        let gone: Vec<(String, Option<Photo>)> = ids.iter().flat_map(|id| at_id(&list, id)).map(|k| (k, None)).collect();
        let _ = list.write(&gone);
    }
}

impl PhoneLibrary {
    pub fn choices(&self) -> PhoneChoices {
        PhoneChoices::of(library::choices(&*self.list.lock().unwrap(), &HashMap::new(), &|_| true), true)
    }

    /// The phone's photos that fit everything asked, in the order asked. None with a folder: that
    /// is one of the server's.
    pub fn find(&self, asked: &Asked) -> Vec<Found> {
        self.find_named(asked).into_iter().map(|(_, f)| f).collect()
    }

    /// The same, each with its place in the list, which has the file name.
    fn find_named(&self, asked: &Asked) -> Vec<(String, Found)> {
        if !asked.folder.trim_matches('/').is_empty() {
            return Vec::new();
        }
        let list = self.list.lock().unwrap();
        let found = library::find(&*list, asked, &HashMap::new(), &|_| true);
        found
            .into_iter()
            .filter_map(|(k, taken)| {
                let f = Found::of(id_of(&k), true, taken, &list.get(&k)?);
                Some((k, f))
            })
            .collect()
    }
}

fn at_id(list: &ListFile, id: &str) -> Vec<String> {
    list.beginning(&format!("{id}/")).into_iter().filter(|k| id_of(k) == id).collect()
}


/// What an answer from the server did.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct ListTaken {
    /// Ask again now (`request`): there is more.
    pub more: bool,
    /// A search may find something else than before.
    pub changed: bool,
    /// The server is still looking through the library.
    pub updating: bool,
}

/// The answer wasn't a list, or not all of it arrived. Ask again later; what is there stays.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Error))]
pub enum ListError {
    NotAList,
    /// It couldn't be kept (the storage is full, say).
    NotKept,
}

impl std::fmt::Display for ListError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ListError::NotAList => "The server's answer was cut off or can't be read",
            ListError::NotKept => "The list of photos can't be kept on this device. Is its storage full?",
        })
    }
}

impl std::error::Error for ListError {}

/// The phone's copy of Develop server's list, kept in a file: what the server's photos can be found
/// by, also without the server. It is brought up to date by asking the server for `request` and
/// giving the answer to `take`, again while there is `more`.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct ServerCopy {
    list: Mutex<ListFile>,
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl ServerCopy {
    /// `file`: where it is kept, in the app's own storage and left out of backups. One for each
    /// server the phone is paired with.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new(file: String) -> Arc<ServerCopy> {
        let list = ListFile::open(Path::new(&file));
        if let Some(d) = list.note("clock").and_then(|d| d.parse().ok()) {
            crate::clock::set_difference(d);
        }
        Arc::new(ServerCopy { list: Mutex::new(list) })
    }

    /// What to ask the server for (`GET` this, with `Accept-Encoding: gzip`). `searching`: someone
    /// is searching now, so the server looks for photos just added first; not for asking by itself
    /// every so often, which would keep its disks awake.
    pub fn request(&self, searching: bool) -> String {
        let at = self.list.lock().unwrap().note("at").unwrap_or_default();
        format!("/v1/library?words=1&since={at}{}", if searching { "&look=1" } else { "" })
    }

    pub fn take(&self, answer: String) -> Result<ListTaken, ListError> {
        let page = Page::read(&answer).ok_or(ListError::NotAList)?;
        let clock = crate::clock::server_says(page.now);
        let mut list = self.list.lock().unwrap();
        if list.note("clock").is_none_or(|c| c != clock.to_string()) {
            let _ = list.set_note("clock", &clock.to_string());
        }
        list.take(&page).map_err(|_| ListError::NotKept)?;
        Ok(ListTaken { more: page.more, changed: !page.changes.is_empty(), updating: page.updating })
    }

    /// How many photos are in it. 0 until the first whole list has arrived.
    pub fn photos(&self) -> u32 {
        self.list.lock().unwrap().len() as u32
    }

    /// Whether the photo at this path on the server is another than the one taken at `taken` (its time as
    /// the camera wrote it, or as `/v1/uploads/check` gets it): the one this phone knew there was removed
    /// or renamed, and its edit mustn't go to the other. False when it isn't known: the path isn't in the
    /// list, or either has no time. Ask it for a path the phone noted itself; those the check gave are right.
    pub fn is_another(&self, path: String, taken: Option<String>) -> bool {
        let there = self.list.lock().unwrap().get(&path).and_then(|p| library::second(&p.taken));
        matches!((there, taken.as_deref().and_then(library::second)), (Some(a), Some(b)) if a != b)
    }

    /// An edit of one of the server's photos was made here (`edits`: its edit file as it is now),
    /// so searches go by it at once. A keyword that was taken off doesn't come back as an automatic
    /// one: it is refused too (see `refuse`).
    pub fn edited(&self, path: String, edits: String) {
        let now = Words::of(crate::dvlp::parse_sidecar(&edits));
        let mut list = self.list.lock().unwrap();
        if let Some(p) = list.get(&path).filter(|p| !p.automatic.is_empty()) {
            let before = list.mine().remove(&path).map_or(p.keywords, |w| w.keywords);
            let shown = |words: &[String]| besides(&p.automatic, words).map(|a| a.word.clone()).collect::<Vec<_>>();
            let was = shown(&before);
            for word in shown(&now.keywords).into_iter().filter(|w| !was.contains(w)) {
                let _ = list.refuse(&path, &word);
            }
        }
        let _ = list.put_mine(&path, &now);
    }

    /// The server took that edit. (From when its list has it, that is what counts.)
    pub fn sent(&self, path: String) {
        let _ = self.list.lock().unwrap().mine_sent(&path);
    }

    /// The words Develop found by looking at this photo, without those it has as keywords, to show
    /// apart from them. To make one a keyword, add it like any other (`add_keywords`).
    pub fn automatic(&self, path: String) -> Vec<Automatic> {
        let list = self.list.lock().unwrap();
        let Some(p) = list.get(&path) else { return Vec::new() };
        let keywords = list.mine().remove(&path).map_or(p.keywords, |w| w.keywords);
        besides(&p.automatic, &keywords).cloned().collect()
    }

    /// Take an automatic word off a photo for good. The server is told with `refused`. (For a
    /// keyword that is taken off, `edited` does this by itself.)
    pub fn refuse(&self, path: String, word: String) {
        let _ = self.list.lock().unwrap().refuse(&path, &word);
    }

    /// What to tell the server about the words taken off, if anything: `POST /v1/words/refuse`,
    /// then `refused_sent` with the same when it answered 200. (An older server answers 404: it has
    /// no automatic words.)
    pub fn refused(&self) -> Option<String> {
        let all = self.list.lock().unwrap().refused();
        (!all.is_empty()).then(|| refused_text(&all))
    }

    pub fn refused_sent(&self, told: String) {
        let _ = self.list.lock().unwrap().refused_sent(&read_refused(&told));
    }

    /// The folders with photos, by name, each counting those in the folders inside it too.
    pub fn folders(&self) -> Vec<Choice> {
        library::folders(&*self.list.lock().unwrap(), &|_| true).into_iter().map(|t| Choice::of(t, false)).collect()
    }

    /// What to say about the server and the list, if anything (see `server_status`).
    pub fn status(&self, reached: bool, waiting: u32) -> Option<String> {
        let current = self.list.lock().unwrap().note("current").and_then(|t| t.parse().ok());
        server_status(reached, current, crate::clock::now() as i64, waiting)
    }

    /// The phone was disconnected from the server: nothing of its list stays here.
    pub fn forget(&self) {
        let _ = self.list.lock().unwrap().clear();
        crate::clock::set_difference(0);
    }
}

/// Words taken off photos, by the photo's path on the server, as the server is told.
pub fn refused_text(all: &HashMap<String, Vec<String>>) -> String {
    serde_json::json!({ "refuse": all }).to_string()
}

pub fn read_refused(text: &str) -> HashMap<String, Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let words = |w: &serde_json::Value| w.as_array().into_iter().flatten().filter_map(|w| w.as_str().map(str::to_owned)).collect();
    v["refuse"].as_object().into_iter().flatten().map(|(place, w)| (place.clone(), words(w))).collect()
}

impl ServerCopy {
    pub fn choices(&self) -> PhoneChoices {
        let list = self.list.lock().unwrap();
        PhoneChoices::of(library::choices(&*list, &list.mine(), &|_| true), false)
    }

    /// The photos that fit everything asked, in the order asked: the same ones the server finds.
    pub fn find(&self, asked: &Asked) -> Vec<Found> {
        let list = self.list.lock().unwrap();
        let mine = list.mine();
        let folder = asked.folder.trim_matches('/').to_owned();
        let here = |k: &String| folder.is_empty() || k.strip_prefix(&folder).is_some_and(|rest| rest.starts_with('/'));
        let found = library::find(&*list, asked, &mine, &here);
        found
            .into_iter()
            .filter_map(|(path, taken)| {
                let mut p = list.get(&path)?;
                if let Some(w) = mine.get(&path) {
                    p.set_words(w.clone());
                }
                Some(Found::of(&path, false, taken, &p))
            })
            .collect()
    }
}

/// The photos that fit everything asked, the phone's own and the server's as one list in the order
/// asked. Leave one out to search only the other, or when there is none.
///
/// A photo found in both (the same file name, taken the same second) comes once: the phone's, which
/// opens without the server, unless only the server's is edited.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn find_photos(asked: Asked, phone: Option<Arc<PhoneLibrary>>, server: Option<Arc<ServerCopy>>) -> Vec<Found> {
    let mut own = phone.map(|p| p.find_named(&asked)).unwrap_or_default();
    let mut theirs = server.map(|s| s.find(&asked)).unwrap_or_default();
    let mut there: HashMap<(String, String), usize> = HashMap::new();
    if !own.is_empty() {
        for (n, f) in theirs.iter().enumerate() {
            if let Some(same) = same_photo(&f.place, &f.taken) {
                there.entry(same).or_insert(n);
            }
        }
    }
    let mut left_out = std::collections::HashSet::new();
    own.retain_mut(|(key, f)| {
        // (Taken out: a second one on the phone stands for itself.)
        let Some(n) = same_photo(key, &f.taken).and_then(|same| there.remove(&same)) else { return true };
        let other = &mut theirs[n];
        if other.edited && !f.edited {
            other.also = Some(f.place.clone());
            return false;
        }
        f.also = Some(other.place.clone());
        left_out.insert(n);
        true
    });
    let own: Vec<Found> = own.into_iter().map(|(_, f)| f).collect();
    let theirs: Vec<Found> = theirs.into_iter().enumerate().filter(|(n, _)| !left_out.contains(n)).map(|(_, f)| f).collect();
    let mut all = Vec::with_capacity(own.len() + theirs.len());
    let (mut own, mut theirs) = (own.into_iter().peekable(), theirs.into_iter().peekable());
    while let (Some(a), Some(b)) = (own.peek(), theirs.peek()) {
        let own_first = if asked.oldest_first { a.taken <= b.taken } else { a.taken >= b.taken };
        all.extend(if own_first { own.next() } else { theirs.next() });
    }
    all.extend(own);
    all.extend(theirs);
    all
}

/// What the photos that are on both the phone and the server have in both places, with how many:
/// people, keywords, cameras and lenses.
fn in_both(phone: &PhoneLibrary, server: &ServerCopy) -> [HashMap<String, u32>; 4] {
    let words = |people: &[String], keywords: &[String], p: &Photo| {
        let mut all = [people, keywords, std::slice::from_ref(&p.camera), std::slice::from_ref(&p.lens)].map(|w| w.iter().filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect::<Vec<_>>());
        all[1].extend(besides(&p.automatic, keywords).map(|a| a.word.to_lowercase()));
        all
    };
    let mut own: HashMap<(String, String), [Vec<String>; 4]> = HashMap::new();
    library::Photos::each(&*phone.list.lock().unwrap(), &mut |k, p| {
        if let Some(same) = same_photo(k, &p.taken) {
            own.entry(same).or_insert_with(|| words(&p.people, &p.keywords, p));
        }
    });
    let mut both: [HashMap<String, u32>; 4] = Default::default();
    if own.is_empty() {
        return both;
    }
    let list = server.list.lock().unwrap();
    let mine = list.mine();
    library::Photos::each(&*list, &mut |k: &String, p| {
        let Some(ours) = same_photo(k, &p.taken).and_then(|same| own.remove(&same)) else { return };
        let theirs = match mine.get(k) {
            Some(w) => words(&w.people, &w.keywords, p),
            None => words(&p.people, &p.keywords, p),
        };
        for ((ours, theirs), both) in ours.into_iter().zip(theirs).zip(&mut both) {
            for w in ours.into_iter().filter(|w| theirs.contains(w)) {
                *both.entry(w).or_insert(0) += 1;
            }
        }
    });
    both
}

/// What there is to choose from in the search's fields, for the same photos as `find_photos`.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn search_choices(phone: Option<Arc<PhoneLibrary>>, server: Option<Arc<ServerCopy>>) -> PhoneChoices {
    let [people, keywords, cameras, lenses] = match (&phone, &server) {
        (Some(p), Some(s)) => in_both(p, s),
        _ => Default::default(),
    };
    let a = phone.map(|p| p.choices()).unwrap_or_default();
    let b = server.map(|s| s.choices()).unwrap_or_default();
    PhoneChoices {
        people: Choice::together(a.people, b.people, &people),
        keywords: Choice::together(a.keywords, b.keywords, &keywords),
        cameras: Choice::together(a.cameras, b.cameras, &cameras),
        lenses: Choice::together(a.lenses, b.lenses, &lenses),
        first: a.first.into_iter().chain(b.first).min(),
        last: a.last.into_iter().chain(b.last).max(),
    }
}

/// How sure an automatic keyword is, to show with it: "Very likely" or "Likely".
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn how_sure(automatic: Automatic) -> String {
    automatic.how_sure().to_owned()
}

/// The one quiet line about the server, or none when all is well. `reached`: it answered just now;
/// `current`: when the list here was last up to date, in seconds since 1970 like `now`; `waiting`:
/// how many edits made here it doesn't have yet.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn server_status(reached: bool, current: Option<i64>, now: i64, waiting: u32) -> Option<String> {
    let edits = match waiting {
        0 => None,
        1 => Some("1 edit is waiting for your server.".to_owned()),
        n => Some(format!("{n} edits are waiting for your server.")),
    };
    if reached {
        return edits;
    }
    let list = match current {
        None => "Your server can't be reached.".to_owned(),
        Some(t) => format!("Your server can't be reached. Searching the list from {}.", ago(now - t)),
    };
    Some(edits.map_or(list.clone(), |e| format!("{list} {e}")))
}

fn ago(seconds: i64) -> String {
    let many = |n: i64, what: &str| if n == 1 { format!("1 {what} ago") } else { format!("{n} {what}s ago") };
    match seconds {
        ..60 => "just now".to_owned(),
        60..3600 => many(seconds / 60, "minute"),
        3600..86_400 => many(seconds / 3600, "hour"),
        _ => many(seconds / 86_400, "day"),
    }
}

/// The choices of a field fitting what is typed in it, most used first; before anything is
/// typed, the most used. `picked` are not suggested again.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn suggest_choices(choices: Vec<Choice>, typed: String, picked: Vec<String>) -> Vec<Choice> {
    let tags: Vec<Tag<Choice>> = choices.into_iter().map(|c| Tag { text: c.name.clone(), photos: c.photos as usize, person: false, cover: Some(c) }).collect();
    suggest_in(&tags, &typed, &picked).into_iter().filter_map(|t| t.cover.clone()).collect()
}

/// What to ask Develop server for (`GET` this), or none when nothing is asked: a part of the
/// photos found, `limit` of them after the first `offset`.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn search_request(asked: Asked, offset: u32, limit: u32) -> Option<String> {
    asked.wanted()?;
    let mut out = String::from("/v1/search?");
    let mut add = |name: &str, value: &str| {
        let value = value.trim();
        if !value.is_empty() {
            out += name;
            out.push('=');
            for b in value.bytes() {
                match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
                    _ => out += &format!("%{b:02X}"),
                }
            }
            out.push('&');
        }
    };
    add("q", &asked.words);
    for (name, values) in [("person", &asked.people), ("keyword", &asked.keywords), ("camera", &asked.cameras), ("lens", &asked.lenses)] {
        for v in values {
            add(name, v);
        }
    }
    add("from", asked.from.as_deref().unwrap_or(""));
    add("to", asked.to.as_deref().unwrap_or(""));
    if asked.stars > 0 {
        add("stars", &asked.stars.to_string());
    }
    add("type", asked.raw.map_or("", |raw| if raw { "raw" } else { "picture" }));
    add("edited", asked.edited.map_or("", |e| if e { "yes" } else { "no" }));
    add("folder", &asked.folder);
    add("order", if asked.oldest_first { "oldest" } else { "newest" });
    add("offset", &offset.to_string());
    add("limit", &limit.to_string());
    out.pop();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phones_own_photos() {
        let photo = |id: &str, name: &str, taken: &str| PhonePhoto { id: id.into(), name: name.into(), changed: 5, taken: taken.into(), ..Default::default() };
        let file = std::env::temp_dir().join(format!("develop-phone-list-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let l = PhoneLibrary::new(file.to_string_lossy().into_owned());
        l.put(vec![photo("A/L0/001", "IMG_1.HEIC", "2026:01:01 10:00:00"), PhonePhoto { raw: true, ..photo("7", "x.dng", "2026:01:02 10:00:00") }]);
        assert_eq!(l.without_camera().len(), 2);
        // Camera and lens come later, and it was given another name.
        l.put(vec![PhonePhoto { shot: Some(PhoneShot { make: "Acme".into(), model: "One".into(), lens: "24mm".into() }), ..photo("A/L0/001", "trip.HEIC", "2026:01:01 10:00:00") }]);
        assert_eq!(l.without_camera(), ["7"]);
        drop(l);
        let l = PhoneLibrary::new(file.to_string_lossy().into_owned());
        assert_eq!(l.known(), HashMap::from([("A/L0/001".to_owned(), 5), ("7".to_owned(), 5)]));
        let find = |a: Asked| l.find(&a).into_iter().map(|f| f.place).collect::<Vec<_>>();
        assert_eq!(find(Asked { from: Some("2026-01-01".into()), ..Default::default() }), ["7", "A/L0/001"]);
        assert_eq!(find(Asked { raw: Some(true), ..Default::default() }), ["7"]);
        assert_eq!(find(Asked { words: "trip".into(), ..Default::default() }), ["A/L0/001"]);
        assert_eq!(find(Asked { cameras: vec!["acme one".into()], ..Default::default() }), ["A/L0/001"]);
        assert!(find(Asked { raw: Some(true), folder: "p".into(), ..Default::default() }).is_empty());
        assert_eq!(l.choices().cameras, [Choice { name: "Acme One".into(), photos: 1, cover: "A/L0/001".into(), cover_on_phone: true }]);
        l.remove(vec!["7".into(), "A/L0".into()]);
        assert_eq!(l.known().len(), 1);
        drop(l);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn the_gallery_by_month() {
        let l = PhoneLibrary { list: Mutex::new(ListFile::in_memory()) };
        let photo = |id: &str, name: &str, taken: &str| PhonePhoto { id: id.into(), name: name.into(), taken: taken.into(), ..Default::default() };
        l.put(vec![
            photo("1", "IMG_9.jpg", "2026:12:24 18:30:00"), photo("2", "IMG_10.jpg", "2026:12:24 18:30:00"), photo("3", "a.jpg", ""),
            photo("4", "b.jpg", "2025:12:31 23:59:59"), photo("5", "c.jpg", "2026:01:01 00:00:00"), photo("6", "d.jpg", "0000:00:00 00:00:00"),
        ]);
        let got: Vec<(String, Vec<String>)> = l.months().into_iter().map(|m| (m.title, m.ids)).collect();
        let want = [("December 2026", vec!["2", "1"]), ("January 2026", vec!["5"]), ("December 2025", vec!["4"]), ("No date", vec!["6", "3"])];
        assert_eq!(got, want.map(|(t, i)| (t.to_owned(), i.into_iter().map(str::to_owned).collect::<Vec<_>>())));
        // Its own time read from the photo moves it.
        l.put(vec![photo("3", "a.jpg", "2026:01:05 10:00:00")]);
        assert_eq!(l.months()[1].ids, ["3", "5"]);
    }

    #[test]
    fn the_copy_of_the_servers_list() {
        let mut server = ListFile::in_memory();
        let photo = |rating: u8, person: &str| Some(Photo { stamp: (1, 1, 1), taken: "2026:01:01 10:00:00".into(), rating, edited: Some(false), people: vec![person.into()], ..Default::default() });
        server.write(&[("p/x/a.jpg".to_owned(), photo(1, "Ana")), ("p/xy/b.jpg".into(), photo(2, "Ana"))]).unwrap();
        let c = ServerCopy { list: Mutex::new(ListFile::in_memory()) };
        assert_eq!(c.request(true), "/v1/library?words=1&since=&look=1");
        let mut ask = |c: &ServerCopy| server.page(c.request(false).split_once("since=").unwrap().1, "v", 100, &|_| true, &|_| None, true, false).unwrap();
        let answer = ask(&c);
        assert_eq!(c.take(answer[..answer.len() - 9].into()), Err(ListError::NotAList));
        assert_eq!(c.take(answer), Ok(ListTaken { more: false, changed: true, updating: false }));
        assert_eq!(c.take(ask(&c)), Ok(ListTaken { more: false, changed: false, updating: false }));
        let find = |a: Asked| c.find(&a).into_iter().map(|f| (f.place, f.rating)).collect::<Vec<_>>();
        assert_eq!(find(Asked { words: "ana".into(), ..Default::default() }).len(), 2);
        assert_eq!(find(Asked { words: "ana".into(), folder: "p/x".into(), ..Default::default() }), [("p/x/a.jpg".to_owned(), 1)]);
        // The photo it knew at a place, or another that has its name now.
        let another = |path: &str, taken: Option<&str>| c.is_another(path.into(), taken.map(str::to_owned));
        assert!(another("p/x/a.jpg", Some("2026-01-01T10:00:01")) && another("p/x/a.jpg", Some("2025:01:01 10:00:00")));
        for (path, taken) in [("p/x/a.jpg", Some("2026-01-01T10:00:00")), ("p/x/a.jpg", Some("2026:01:01 10:00:00.250")), ("p/x/a.jpg", None), ("p/x/a.jpg", Some("0000:00:00 00:00:00")), ("p/x/gone.jpg", Some("2025:01:01 10:00:00"))] {
            assert!(!another(path, taken), "{path} {taken:?}");
        }
        // Its own change shows at once.
        c.edited("p/x/a.jpg".into(), format!("{}\nrating\t5\npeople\tBen\n", crate::dvlp::SIDECAR_HEADER));
        assert_eq!(find(Asked { stars: 5, words: "ben".into(), ..Default::default() }), [("p/x/a.jpg".to_owned(), 5)]);
        assert_eq!(c.choices().people.iter().map(|p| (p.name.as_str(), p.photos)).collect::<Vec<_>>(), [("Ana", 1), ("Ben", 1)]);
        assert_eq!(c.folders().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["p", "p/x", "p/xy"]);
        c.forget();
        assert_eq!((c.photos(), find(Asked { stars: 1, ..Default::default() }).len()), (0, 0));
    }

    #[test]
    fn automatic_words_are_found_and_taken_off() {
        let word = |w: &str, sure| Automatic { word: w.into(), sure };
        let mut server = ListFile::in_memory();
        let photo = Photo { keywords: vec!["Sea".into()], automatic: vec![word("sea", 2), word("beach", 2), word("dog", 1)], ..Default::default() };
        server.write(&[("p/a.jpg".to_owned(), Some(photo.clone())), ("p/b.jpg".into(), Some(Photo { keywords: vec!["Beach".into()], ..Default::default() }))]).unwrap();
        let c = ServerCopy { list: Mutex::new(ListFile::in_memory()) };
        c.take(server.page("", "v", 100, &|_| true, &|_| None, true, false).unwrap()).unwrap();
        let words = |c: &ServerCopy| c.automatic("p/a.jpg".into()).into_iter().map(|a| a.word).collect::<Vec<_>>();
        assert_eq!(words(&c), ["beach", "dog"], "not the one it has as a keyword");
        // They count like keywords, each photo once.
        assert_eq!(c.choices().keywords.iter().map(|t| (t.name.as_str(), t.photos)).collect::<Vec<_>>(), [("Beach", 2), ("Sea", 1), ("dog", 1)]);
        let find = |a: Asked| c.find(&a).len();
        assert_eq!(find(Asked { keywords: vec!["beach".into()], ..Default::default() }), 2);
        assert_eq!(find(Asked { words: "dog sea".into(), ..Default::default() }), 1);
        // Made a keyword: no longer apart.
        c.edited("p/a.jpg".into(), format!("{}\nkeywords\tSea\tbeach\n", crate::dvlp::SIDECAR_HEADER));
        assert_eq!(words(&c), ["dog"]);
        assert_eq!(c.refused(), None);
        c.refuse("p/a.jpg".into(), "dog".into());
        assert!(words(&c).is_empty());
        let told = c.refused().unwrap();
        assert_eq!(read_refused(&told), HashMap::from([("p/a.jpg".to_owned(), vec!["dog".to_owned()])]));
        c.refused_sent(told);
        assert_eq!(c.refused(), None);
        // Kept as a keyword, then taken off again: gone from both, and the server is told.
        let file = crate::keywords::add_keywords(crate::phone::read_edits(crate::dvlp::starting_file(0.0, false)).unwrap(), "Sea, beach".into());
        c.edited("p/a.jpg".into(), crate::phone::write_edits(file.clone()).unwrap());
        assert_eq!(c.refused(), None);
        c.edited("p/a.jpg".into(), crate::phone::write_edits(crate::keywords::take_off_keyword(file, "beach".into())).unwrap());
        assert!(!words(&c).contains(&"beach".to_owned()));
        assert!(c.refused().unwrap().contains("beach"));
        // As a line of text and back.
        assert_eq!(Photo::read_line(&photo.line("p/a.jpg")).unwrap().1.automatic, photo.automatic);
    }

    #[test]
    fn the_phones_and_the_servers_as_one() {
        let edits = |words: &str| Some(format!("{}\nrating\t4\nkeywords\t{words}\n", crate::dvlp::SIDECAR_HEADER));
        let own = |id: &str, taken: &str, words: &str| PhonePhoto { id: id.into(), name: "x.jpg".into(), taken: taken.into(), edits: edits(words), ..Default::default() };
        let phone = Arc::new(PhoneLibrary { list: Mutex::new(ListFile::in_memory()) });
        phone.put(vec![own("1", "2026:01:01 10:00:00", "Sea"), own("2", "2026:01:03 10:00:00", "sea"), own("3", "", "sea")]);
        let server = Arc::new(ServerCopy { list: Mutex::new(ListFile::in_memory()) });
        let theirs = |taken: &str, word: &str| Some(Photo { taken: taken.into(), keywords: vec![word.into()], ..Default::default() });
        server.list.lock().unwrap().write(&[("p/a.jpg".to_owned(), theirs("2026:01:02 10:00:00", "SEA")), ("p/b.jpg".into(), theirs("2026:01:04 10:00:00", "boat")), ("p/c.jpg".into(), theirs("2026:01:05 10:00:00", "sea"))]).unwrap();
        let sea = |oldest_first| Asked { keywords: vec!["sea".into()], oldest_first, ..Default::default() };
        let both = || (Some(phone.clone()), Some(server.clone()));
        let places = |f: Vec<Found>| f.into_iter().map(|f| (f.place, f.on_phone)).collect::<Vec<_>>();
        let order = |o: &[(&str, bool)]| o.iter().map(|(p, on)| (p.to_string(), *on)).collect::<Vec<_>>();
        let (p, s) = both();
        assert_eq!(places(find_photos(sea(false), p, s)), order(&[("p/c.jpg", false), ("2", true), ("p/a.jpg", false), ("1", true), ("3", true)]));
        let (p, s) = both();
        assert_eq!(places(find_photos(sea(true), p, s)), order(&[("3", true), ("1", true), ("p/a.jpg", false), ("2", true), ("p/c.jpg", false)]));
        assert_eq!(places(find_photos(sea(false), None, both().1)), order(&[("p/c.jpg", false), ("p/a.jpg", false)]));
        assert_eq!(find_photos(sea(false), both().0, None)[0].rating, 4);
        let (p, s) = both();
        assert_eq!(places(find_photos(Asked { folder: "p".into(), ..sea(false) }, p, s)).len(), 2);
        let (p, s) = both();
        let c = search_choices(p, s);
        assert_eq!(c.keywords.iter().map(|c| (c.name.as_str(), c.photos, c.cover_on_phone)).collect::<Vec<_>>(), [("SEA", 5, true), ("boat", 1, false)]);
        assert_eq!((c.first.as_deref(), c.last.as_deref()), (Some("2026-01-01"), Some("2026-01-05")));
        assert_eq!(suggest_choices(c.keywords, "bo".into(), vec![])[0].cover, "p/b.jpg");
    }

    #[test]
    fn a_photo_in_both_places_comes_once() {
        let edits = |words: &str, edited: bool| {
            let text = if edited { crate::dvlp::starting_file(5000.0, true) } else { format!("{}\n", crate::dvlp::SIDECAR_HEADER) };
            Some(format!("{text}keywords\t{words}\n"))
        };
        let own = |id: &str, name: &str, taken: &str, edits| PhonePhoto { id: id.into(), name: name.into(), taken: taken.into(), edits, ..Default::default() };
        let phone = Arc::new(PhoneLibrary { list: Mutex::new(ListFile::in_memory()) });
        let day = "2026:01:01 10:00:00";
        // 1: in both. 2: edited only on the server. 3: another second. 4: when isn't known. 5: a second copy of 1.
        phone.put(vec![own("1", "IMG_1.jpg", day, edits("sea", false)), own("2", "b.jpg", day, edits("sea", false)), own("3", "c.jpg", "2026:01:01 10:00:01", edits("sea", false)), own("4", "d.jpg", "", edits("sea", false)), own("5", "IMG_1.jpg", day, edits("sea", false))]);
        let theirs = |taken: &str, edited: bool| Some(Photo { taken: taken.into(), keywords: vec!["Sea".into(), "boat".into()], edited: Some(edited), ..Default::default() });
        let server = Arc::new(ServerCopy { list: Mutex::new(ListFile::in_memory()) });
        server.list.lock().unwrap().write(&[("p/img_1.JPG".to_owned(), theirs(day, false)), ("p/b.jpg".into(), theirs(day, true)), ("p/c.jpg".into(), theirs(day, false)), ("p/d.jpg".into(), theirs("", false))]).unwrap();
        let find = |word: &str, phone: &Option<Arc<PhoneLibrary>>| {
            let mut f: Vec<_> = find_photos(Asked { keywords: vec![word.into()], ..Default::default() }, phone.clone(), Some(server.clone())).into_iter().map(|f| (f.place, f.also)).collect();
            f.sort();
            f.into_iter().map(|(p, a)| format!("{p}={}", a.unwrap_or_default())).collect::<Vec<_>>()
        };
        let found = find("sea", &Some(phone.clone()));
        assert_eq!(found.len(), 7);
        assert!(found.contains(&"p/b.jpg=2".to_owned()) && found.contains(&"3=".to_owned()) && found.contains(&"4=".to_owned()));
        assert_eq!(found.iter().filter(|f| f.ends_with("=p/img_1.JPG")).count(), 1);
        // Found by what only the server's says: that one.
        assert_eq!(find("boat", &Some(phone.clone())).len(), 4);
        assert_eq!(find("sea", &None).len(), 4);
        // The counts are of the same photos.
        let c = search_choices(Some(phone), Some(server.clone()));
        assert_eq!(c.keywords.iter().map(|c| (c.name.as_str(), c.photos)).collect::<Vec<_>>(), [("Sea", 7), ("boat", 4)]);
    }

    #[test]
    fn what_is_said_about_the_server() {
        let s = |reached, current, waiting| server_status(reached, current, 100_000, waiting);
        assert_eq!(s(true, Some(1), 0), None);
        assert_eq!(s(true, None, 3).unwrap(), "3 edits are waiting for your server.");
        assert_eq!(s(false, Some(100_000 - 7300), 0).unwrap(), "Your server can't be reached. Searching the list from 2 hours ago.");
        assert_eq!(s(false, Some(100_000 - 60), 1).unwrap(), "Your server can't be reached. Searching the list from 1 minute ago. 1 edit is waiting for your server.");
        assert_eq!(s(false, None, 0).unwrap(), "Your server can't be reached.");
    }

    #[test]
    fn how_the_server_is_asked() {
        assert_eq!(search_request(Asked { folder: "p".into(), ..Default::default() }, 0, 50), None);
        let a = Asked { words: "\"Ana M\" sea".into(), people: vec!["José & Co".into(), "Ben".into()], stars: 3, raw: Some(false), edited: Some(true), to: Some("2026-12-24".into()), ..Default::default() };
        assert_eq!(search_request(a, 50, 50).unwrap(), "/v1/search?q=%22Ana%20M%22%20sea&person=Jos%C3%A9%20%26%20Co&person=Ben&to=2026-12-24&stars=3&type=picture&edited=yes&order=newest&offset=50&limit=50");
    }
}
