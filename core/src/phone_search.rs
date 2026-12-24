//! Searching, for the phone apps: the phone's own photos kept in the same list as on a computer
//! (library.rs), the phone's copy of Develop server's list, the suggestions while typing, and how
//! the server is asked.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::library::{self, suggest_in, Choices, Photo, Tag, Words};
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
    /// "2026:12:24 18:30:00".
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
    pub taken: String,
    pub rating: u8,
    pub edited: bool,
    pub raw: bool,
}

impl Found {
    fn of(place: &str, on_phone: bool, taken: String, p: &Photo) -> Found {
        Found { place: place.to_owned(), on_phone, taken, rating: p.rating, edited: p.edited == Some(true), raw: p.raw }
    }
}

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

    /// Two lists of choices as one, the same way written once.
    fn together(phone: Vec<Choice>, server: Vec<Choice>) -> Vec<Choice> {
        let mut all: HashMap<String, Choice> = phone.into_iter().map(|c| (c.name.to_lowercase(), c)).collect();
        for c in server {
            match all.entry(c.name.to_lowercase()) {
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
        if !asked.folder.trim_matches('/').is_empty() {
            return Vec::new();
        }
        let list = self.list.lock().unwrap();
        let found = library::find(&*list, asked, &HashMap::new(), &|_| true);
        found.into_iter().filter_map(|(k, taken)| Some(Found::of(id_of(&k), true, taken, &list.get(&k)?))).collect()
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
        format!("/v1/library?since={at}{}", if searching { "&look=1" } else { "" })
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

    /// An edit of one of the server's photos was made here (`edits`: its edit file as it is now),
    /// so searches go by it at once.
    pub fn edited(&self, path: String, edits: String) {
        let _ = self.list.lock().unwrap().put_mine(&path, &Words::of(crate::dvlp::parse_sidecar(&edits)));
    }

    /// The server took that edit. (From when its list has it, that is what counts.)
    pub fn sent(&self, path: String) {
        let _ = self.list.lock().unwrap().mine_sent(&path);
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
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn find_photos(asked: Asked, phone: Option<Arc<PhoneLibrary>>, server: Option<Arc<ServerCopy>>) -> Vec<Found> {
    let own = phone.map(|p| p.find(&asked)).unwrap_or_default();
    let theirs = server.map(|s| s.find(&asked)).unwrap_or_default();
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

/// What there is to choose from in the search's fields, for the same photos as `find_photos`.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn search_choices(phone: Option<Arc<PhoneLibrary>>, server: Option<Arc<ServerCopy>>) -> PhoneChoices {
    let a = phone.map(|p| p.choices()).unwrap_or_default();
    let b = server.map(|s| s.choices()).unwrap_or_default();
    PhoneChoices {
        people: Choice::together(a.people, b.people),
        keywords: Choice::together(a.keywords, b.keywords),
        cameras: Choice::together(a.cameras, b.cameras),
        lenses: Choice::together(a.lenses, b.lenses),
        first: a.first.into_iter().chain(b.first).min(),
        last: a.last.into_iter().chain(b.last).max(),
    }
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
    fn the_copy_of_the_servers_list() {
        let mut server = ListFile::in_memory();
        let photo = |rating: u8, person: &str| Some(Photo { stamp: (1, 1, 1), taken: "2026:01:01 10:00:00".into(), rating, edited: Some(false), people: vec![person.into()], ..Default::default() });
        server.write(&[("p/x/a.jpg".to_owned(), photo(1, "Ana")), ("p/xy/b.jpg".into(), photo(2, "Ana"))]).unwrap();
        let c = ServerCopy { list: Mutex::new(ListFile::in_memory()) };
        assert_eq!(c.request(true), "/v1/library?since=&look=1");
        let mut ask = |c: &ServerCopy| server.page(c.request(false).split_once("since=").unwrap().1, "v", 100, &|_| true, &|_| None, false).unwrap();
        let answer = ask(&c);
        assert_eq!(c.take(answer[..answer.len() - 9].into()), Err(ListError::NotAList));
        assert_eq!(c.take(answer), Ok(ListTaken { more: false, changed: true, updating: false }));
        assert_eq!(c.take(ask(&c)), Ok(ListTaken { more: false, changed: false, updating: false }));
        let find = |a: Asked| c.find(&a).into_iter().map(|f| (f.place, f.rating)).collect::<Vec<_>>();
        assert_eq!(find(Asked { words: "ana".into(), ..Default::default() }).len(), 2);
        assert_eq!(find(Asked { words: "ana".into(), folder: "p/x".into(), ..Default::default() }), [("p/x/a.jpg".to_owned(), 1)]);
        // Its own change shows at once.
        c.edited("p/x/a.jpg".into(), format!("{}\nrating\t5\npeople\tBen\n", crate::dvlp::SIDECAR_HEADER));
        assert_eq!(find(Asked { stars: 5, words: "ben".into(), ..Default::default() }), [("p/x/a.jpg".to_owned(), 5)]);
        assert_eq!(c.choices().people.iter().map(|p| (p.name.as_str(), p.photos)).collect::<Vec<_>>(), [("Ana", 1), ("Ben", 1)]);
        assert_eq!(c.folders().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["p", "p/x", "p/xy"]);
        c.forget();
        assert_eq!((c.photos(), find(Asked { stars: 1, ..Default::default() }).len()), (0, 0));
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
