//! Searching, for the phone apps: the phone's own photos kept in the same list as on a computer
//! (library.rs), the suggestions while typing, and how Develop server is asked.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::library::{suggest_in, Library, Photo, Tag, Words};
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
}

/// What the phone's own photos offer to choose from, most photos first.
#[derive(Clone, Debug)]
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

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct PhoneFound {
    pub id: String,
    pub taken: String,
}

/// The list of the phone's own photos.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct PhoneLibrary {
    list: Mutex<Library<String>>,
}

// In the list a photo is its id, a slash and its file name.
fn id_of(key: &str) -> &str {
    key.rsplit_once('/').map_or(key, |(id, _)| id)
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl PhoneLibrary {
    /// `saved`: what `save` gave last time; empty the first time.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new(saved: String) -> Arc<PhoneLibrary> {
        Arc::new(PhoneLibrary { list: Mutex::new(Library::read(&saved)) })
    }

    /// The text to keep until next time.
    pub fn save(&self) -> String {
        self.list.lock().unwrap().write()
    }

    /// Each photo in the list with its `changed`: the ones the app need not read again.
    pub fn known(&self) -> HashMap<String, u64> {
        self.list.lock().unwrap().photos.iter().map(|(k, p)| (id_of(k).to_owned(), p.stamp.1)).collect()
    }

    /// Photos whose camera and lens are still to be read.
    pub fn without_camera(&self) -> Vec<String> {
        self.list.lock().unwrap().photos.iter().filter(|(_, p)| !p.shot_read).map(|(k, _)| id_of(k).to_owned()).collect()
    }

    /// Add photos, or put them in place of what was known of them.
    pub fn put(&self, photos: Vec<PhonePhoto>) {
        let mut list = self.list.lock().unwrap();
        let mut names: HashMap<String, String> = list.photos.keys().map(|k| (id_of(k).to_owned(), k.clone())).collect();
        for p in photos {
            let mut photo = Photo { stamp: (0, p.changed, 0), taken: p.taken, raw: p.raw, ..Default::default() };
            photo.set_words(p.edits.map(|text| Words::of(crate::dvlp::parse_sidecar(&text))).unwrap_or_default());
            if let Some(s) = p.shot {
                photo.set_shot(&s.make, &s.model, &s.lens);
            }
            let key = format!("{}/{}", p.id, p.name.replace('/', "_"));
            if let Some(old) = names.insert(p.id, key.clone()) {
                list.photos.remove(&old);
            }
            list.photos.insert(key, photo);
        }
    }

    /// Photos no longer on the phone, or that the app may no longer see.
    pub fn remove(&self, ids: Vec<String>) {
        let ids: std::collections::HashSet<String> = ids.into_iter().collect();
        self.list.lock().unwrap().photos.retain(|k, _| !ids.contains(id_of(k)));
    }

    pub fn choices(&self) -> PhoneChoices {
        let c = self.list.lock().unwrap().choices(&HashMap::new(), &|_| true);
        let list = |t: Vec<Tag<String>>| t.into_iter().map(|t| Choice { name: t.text, photos: t.photos as u32, cover: t.cover.map(|c| id_of(&c).to_owned()).unwrap_or_default() }).collect();
        PhoneChoices { people: list(c.people), keywords: list(c.keywords), cameras: list(c.cameras), lenses: list(c.lenses), first: c.first, last: c.last }
    }

    /// The phone's photos that fit everything asked, in the order asked. None with a folder: that
    /// is one of the server's.
    pub fn find(&self, asked: Asked) -> Vec<PhoneFound> {
        if !asked.folder.trim_matches('/').is_empty() {
            return Vec::new();
        }
        self.list.lock().unwrap().find(&asked, &HashMap::new(), &|_| true).into_iter().map(|(k, taken)| PhoneFound { id: id_of(&k).to_owned(), taken }).collect()
    }
}

/// The choices of a field fitting what is typed in it, most used first; before anything is
/// typed, the most used. `picked` are not suggested again.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn suggest_choices(choices: Vec<Choice>, typed: String, picked: Vec<String>) -> Vec<Choice> {
    let tags: Vec<Tag<String>> = choices.into_iter().map(|c| Tag { text: c.name, photos: c.photos as usize, person: false, cover: Some(c.cover) }).collect();
    suggest_in(&tags, &typed, &picked).into_iter().map(|t| Choice { name: t.text.clone(), photos: t.photos as u32, cover: t.cover.clone().unwrap_or_default() }).collect()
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
        let l = PhoneLibrary::new(String::new());
        l.put(vec![photo("A/L0/001", "IMG_1.HEIC", "2026:01:01 10:00:00"), PhonePhoto { raw: true, ..photo("7", "x.dng", "2026:01:02 10:00:00") }]);
        assert_eq!(l.without_camera().len(), 2);
        // Camera and lens come later, and it was given another name.
        l.put(vec![PhonePhoto { shot: Some(PhoneShot { make: "Acme".into(), model: "One".into(), lens: "24mm".into() }), ..photo("A/L0/001", "trip.HEIC", "2026:01:01 10:00:00") }]);
        assert_eq!(l.without_camera(), ["7"]);
        let l = PhoneLibrary::new(l.save());
        assert_eq!(l.known(), HashMap::from([("A/L0/001".to_owned(), 5), ("7".to_owned(), 5)]));
        let find = |a: Asked| l.find(a).into_iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(find(Asked { from: Some("2026-01-01".into()), ..Default::default() }), ["7", "A/L0/001"]);
        assert_eq!(find(Asked { raw: Some(true), ..Default::default() }), ["7"]);
        assert_eq!(find(Asked { words: "trip".into(), ..Default::default() }), ["A/L0/001"]);
        assert_eq!(find(Asked { cameras: vec!["acme one".into()], ..Default::default() }), ["A/L0/001"]);
        assert!(find(Asked { raw: Some(true), folder: "p".into(), ..Default::default() }).is_empty());
        assert_eq!(l.choices().cameras, [Choice { name: "Acme One".into(), photos: 1, cover: "A/L0/001".into() }]);
        l.remove(vec!["7".into()]);
        assert_eq!(l.known().len(), 1);
    }

    #[test]
    fn how_the_server_is_asked() {
        assert_eq!(search_request(Asked { folder: "p".into(), ..Default::default() }, 0, 50), None);
        let a = Asked { words: "\"Ana M\" sea".into(), people: vec!["José & Co".into(), "Ben".into()], stars: 3, raw: Some(false), edited: Some(true), to: Some("2026-12-24".into()), ..Default::default() };
        assert_eq!(search_request(a, 50, 50).unwrap(), "/v1/search?q=%22Ana%20M%22%20sea&person=Jos%C3%A9%20%26%20Co&person=Ben&to=2026-12-24&stars=3&type=picture&edited=yes&order=newest&offset=50&limit=50");
    }
}
