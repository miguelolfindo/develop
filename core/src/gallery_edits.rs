//! Edits of the phone's own photos, kept on the phone: each a `.dvlp` in a folder of the app's, and
//! which photo each belongs to. The photo itself is never changed.
//!
//! A phone's names for its photos change (a new phone, a photo deleted and put back), file names
//! come back on many cameras, and other apps change pictures in place. So an edit is put on a photo by
//! itself only when that is sure; otherwise the person is asked (`GalleryEdit::Ask`), never guessed for.
//!
//! 1. When the gallery is read: `look` with its photos, for the marks on the thumbnails.
//! 2. When a photo is opened: `find`, first without a print, and with one when it asks for it.
//! 3. When its edit changes: `save`. When it is taken off again: `remove`.
//! 4. In the settings: `gone`, and `clear` with what it gave once the person says so.
//!
//! For Auto on several of these photos: `LookRun` with the photos' ids as paths, `find` for each photo's
//! edits, and `why_not_in_a_run` for one that would need a question.
//!
//! In the file, a line of its own (`gallery`) says which photo it is. `find` and `read` leave it out, so
//! it never goes along when a photo is sent or shared; `all` has it, for `restore`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::dvlp;
use crate::look_run::seems_edited;
use crate::phone::merge_offline_edit;

const LINE: &str = "gallery\t";

/// A photo in the phone's gallery, as the phone knows it without opening it.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct GalleryPhoto {
    /// The phone's own name for it.
    pub id: String,
    /// A name that stays the same on the person's next phone, when the system has one.
    #[cfg_attr(feature = "phones", uniffi(default = None))]
    pub lasting: Option<String>,
    /// The file name.
    pub name: String,
    /// "2026:12:24 18:30:00", as the camera wrote it (see `PhonePhoto::taken`). None when that isn't
    /// known without opening the photo: never a time moved to the phone's own time zone. `find`,
    /// `put_on` and `save` want it as the photo has it; `look` does without.
    pub taken: Option<String>,
    /// The file's size.
    pub bytes: u64,
    /// Changes when another picture is written into the file, and not when it is only renamed, moved
    /// or made a favourite: the file's date and size, say.
    pub mark: String,
    /// A camera raw (as opposed to a finished picture).
    #[cfg_attr(feature = "phones", uniffi(default = false))]
    pub raw: bool,
}

/// What there is for a photo.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum GalleryEdit {
    /// No edit.
    Nothing,
    /// The photo's edit file. `key`: what the edit goes by here.
    Its { key: String, edits: String },
    /// Can't be told without the picture itself: ask again with its print.
    NeedsPrint,
    /// It may be one of these. Show `question`, the choices, and `no` beside them. With a single choice
    /// there is a `yes` too: then the two are the answers. After it `put_on` with the one chosen, or
    /// `not_these` with all of them.
    Ask { question: String, choices: Vec<GalleryChoice>, yes: Option<String>, no: String },
    /// It has an edit that can't be read. Say `line`; it is never written over.
    Damaged { line: String },
}

/// An edit to choose, by the photo it was made on.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct GalleryChoice {
    pub key: String,
    pub name: String,
    pub taken: Option<String>,
    /// When the edit was last changed, in seconds since 1970.
    pub saved: i64,
}

/// What a thumbnail shows.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct GalleryMark {
    pub edited: bool,
    /// Stars, 0 to 5.
    pub rating: u8,
}

/// Edits of photos that are no longer on the phone.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct GoneEdits {
    /// For `clear`.
    pub keys: Vec<String>,
    /// Says how many, to the person.
    pub line: String,
}

/// An edit file outside the app: in a folder the person picked, or on their server.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct KeptEdit {
    /// The file name, no two the same whatever their capitals.
    pub file: String,
    pub edits: String,
}

/// What came of putting kept edits back.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct RestoredEdits {
    pub added: u32,
    /// These were here already.
    pub already: u32,
    /// These photos had another edit here, which stays; the one put back is a version beside it.
    pub beside: u32,
    /// Not edits of a phone's photos, or damaged.
    pub not_edits: u32,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Error))]
pub enum GalleryError {
    /// The edit there can't be read (damaged, or from a newer Develop) and is not written over.
    Unreadable,
    /// The phone couldn't write it (no room, say).
    NotWritten { reason: String },
}

impl std::fmt::Display for GalleryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GalleryError::Unreadable => write!(f, "{DAMAGED}"),
            GalleryError::NotWritten { reason } => write!(f, "The edit could not be saved: {reason}"),
        }
    }
}

impl std::error::Error for GalleryError {}

const DAMAGED: &str = "Its edits are damaged, or from a newer version of Develop.";

/// One edit here, and whose it is.
#[derive(Clone, Debug)]
struct One {
    photo: GalleryPhoto,
    print: Option<String>,
    saved: i64,
    /// Photos the person said it isn't of.
    not: Vec<String>,
    mark: GalleryMark,
    damaged: bool,
}

struct State {
    folder: PathBuf,
    all: BTreeMap<String, One>,
    /// The edits whose own photo was seen in the gallery: no other photo can have them.
    home: HashSet<String>,
    /// Those that may be of a photo seen there; none until the whole gallery was looked at.
    seen: Option<HashSet<String>>,
}

/// The edits of the phone's own photos.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct GalleryEdits {
    state: Mutex<State>,
}

enum Found {
    Nothing,
    Its(String),
    NeedsPrint,
    Changed(String),
    Which(Vec<String>),
}

/// The file without the line that says whose it is.
fn without_line(text: &str) -> String {
    let mut out: String = text.lines().filter(|l| !l.starts_with(LINE)).flat_map(|l| [l, "\n"]).collect();
    if out.trim().is_empty() {
        out.clear();
    }
    out
}

fn line_of(one: &One) -> String {
    let p = &one.photo;
    let v = serde_json::json!({
        "id": p.id, "lasting": p.lasting, "name": p.name, "taken": p.taken, "bytes": p.bytes, "mark": p.mark, "raw": p.raw,
        "print": one.print, "saved": one.saved, "not": one.not,
    });
    // (JSON writes tabs and line breaks as \t and \n, so it stays one line.)
    format!("{LINE}{v}\n")
}

fn one_of(text: &str) -> Option<One> {
    let v: serde_json::Value = serde_json::from_str(text.lines().find_map(|l| l.strip_prefix(LINE))?).ok()?;
    let word = |k: &str| v[k].as_str().map(str::to_owned);
    let raw = v["raw"].as_bool().unwrap_or(false);
    let photo = GalleryPhoto { id: word("id")?, lasting: word("lasting"), name: word("name")?, taken: word("taken"), bytes: v["bytes"].as_u64()?, mark: word("mark")?, raw };
    let not = v["not"].as_array().map(|a| a.iter().filter_map(|n| Some(n.as_str()?.to_owned())).collect()).unwrap_or_default();
    let edits = without_line(text);
    let damaged = dvlp::unreadable(&edits);
    let mark = GalleryMark { edited: !damaged && seems_edited(Some(edits.clone()), !raw), rating: dvlp::parse_sidecar(&edits).rating };
    Some(One { photo, print: word("print"), saved: v["saved"].as_i64().unwrap_or(0), not, mark, damaged })
}

/// A name every phone, computer and server can store: `name` as it is where that is possible.
fn file_for(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let clean: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim_matches(['.', ' ']);
    let (stem, ext) = clean.rsplit_once('.').unwrap_or((clean, ""));
    let mut short = String::new();
    // (A file name may have 255 bytes, on Android too.)
    for c in stem.chars() {
        if short.len() + c.len_utf8() > 180 {
            break;
        }
        short.push(c);
    }
    let stem = if short.is_empty() { "photo" } else { &short };
    let ext: String = ext.chars().take(10).collect();
    let dot = if ext.is_empty() { "" } else { "." };
    let named = |n: u32| if n == 1 { format!("{stem}{dot}{ext}.{}", dvlp::SIDECAR_EXTENSION) } else { format!("{stem} ({n}){dot}{ext}.{}", dvlp::SIDECAR_EXTENSION) };
    (1..).map(named).find(|f| !taken(f)).unwrap_or_default()
}

/// Whole or not at all: closed midway, the file that was there stays.
fn write(path: &Path, text: &str) -> Result<(), GalleryError> {
    use std::io::Write;
    let tmp = path.with_extension("tmp");
    let done = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(text.as_bytes()).and_then(|_| f.sync_all())).and_then(|_| std::fs::rename(&tmp, path));
    done.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        GalleryError::NotWritten { reason: e.to_string() }
    })
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The time a camera wrote, to the second. None when it isn't one.
fn second(taken: &Option<String>) -> Option<&str> {
    taken.as_deref().and_then(|t| t.get(..19))
}

/// The phone's own name for it, and nothing was written in the file: the same photo, whatever is known
/// of the time it was taken.
fn untouched(o: &GalleryPhoto, p: &GalleryPhoto) -> bool {
    !p.id.is_empty() && o.id == p.id && o.mark == p.mark && o.bytes == p.bytes
}

/// The time doesn't tell them apart: it is the same, or not known of one that has the other's name.
fn may_be(o: &GalleryPhoto, p: &GalleryPhoto) -> bool {
    match (second(&o.taken), second(&p.taken)) {
        (Some(a), Some(b)) => a == b,
        _ => same_name(&o.name, &p.name),
    }
}

/// The photo as it is now, with the time it was taken from before when that isn't known now.
fn with_time(p: &GalleryPhoto, before: &GalleryPhoto) -> GalleryPhoto {
    GalleryPhoto { taken: p.taken.clone().or_else(|| before.taken.clone()), ..p.clone() }
}

impl State {
    fn path(&self, key: &str) -> PathBuf {
        self.folder.join(key)
    }

    fn free_key(&self, name: &str) -> String {
        file_for(name, |f| self.all.keys().any(|k| same_name(k, f)) || self.path(f).exists())
    }

    fn put(&mut self, key: &str, mut one: One, edits: &str) -> Result<(), GalleryError> {
        std::fs::create_dir_all(&self.folder).map_err(|e| GalleryError::NotWritten { reason: e.to_string() })?;
        let edits = without_line(edits);
        write(&self.path(key), &format!("{edits}{}", line_of(&one)))?;
        one.damaged = dvlp::unreadable(&edits);
        one.mark = GalleryMark { edited: !one.damaged && seems_edited(Some(edits.clone()), !one.photo.raw), rating: dvlp::parse_sidecar(&edits).rating };
        self.all.insert(key.to_owned(), one);
        Ok(())
    }

    fn text(&self, key: &str) -> Option<String> {
        std::fs::read_to_string(self.path(key)).ok()
    }

    /// The edits made on exactly this photo, by the phone's own name for it. A name given to another
    /// photo later (on a new phone, say) doesn't count: the time it was taken differs.
    fn by_id(&self, p: &GalleryPhoto) -> impl Iterator<Item = (&String, &One)> {
        let p = p.clone();
        self.all.iter().filter(move |(_, o)| !p.id.is_empty() && o.photo.id == p.id && may_be(&o.photo, &p))
    }

    fn find(&self, p: &GalleryPhoto, print: Option<&str>) -> Found {
        if let Some((key, _)) = self.all.iter().find(|(_, o)| untouched(&o.photo, p)) {
            return Found::Its(key.clone());
        }
        // (One the person said isn't of it comes last: the photo may have another since.)
        if let Some((key, o)) = self.by_id(p).min_by_key(|(_, o)| o.not.contains(&p.id)) {
            return match (print, &o.print) {
                (None, Some(_)) => Found::NeedsPrint,
                (Some(a), Some(b)) if a == b => Found::Its(key.clone()),
                _ if o.not.contains(&p.id) => Found::Nothing,
                _ => Found::Changed(key.clone()),
            };
        }
        let free: Vec<(&String, &One)> = self.all.iter().filter(|(k, o)| !self.home.contains(*k) && !o.not.contains(&p.id)).collect();
        let named = |o: &One| same_name(&o.photo.name, &p.name) && second(&o.photo.taken) == second(&p.taken);
        let dated = second(&p.taken).is_some();
        let only = |some: Vec<&String>| if let [one] = some[..] { Some(one.clone()) } else { None };
        let keys = |fits: &dyn Fn(&One) -> bool| free.iter().filter(|(_, o)| fits(o)).map(|(k, _)| *k).collect::<Vec<_>>();
        if let Some(key) = only(keys(&|o| p.lasting.is_some() && o.photo.lasting == p.lasting && second(&o.photo.taken) == second(&p.taken) && o.photo.bytes == p.bytes)) {
            return Found::Its(key);
        }
        if let Some(key) = only(keys(&|o| dated && named(o) && o.photo.bytes == p.bytes)) {
            return Found::Its(key);
        }
        let near = keys(&|o| named(o) || o.photo.bytes == p.bytes || (dated && second(&o.photo.taken) == second(&p.taken)) || (p.lasting.is_some() && o.photo.lasting == p.lasting));
        let Some(print) = print else {
            return if near.is_empty() { Found::Nothing } else { Found::NeedsPrint };
        };
        let same = keys(&|o| o.print.as_deref() == Some(print));
        if let Some(key) = only(same.clone()).or_else(|| only(keys(&|o| o.print.as_deref() == Some(print) && named(o)))) {
            return Found::Its(key);
        }
        let maybe = if same.is_empty() { keys(&|o| named(o) || (p.lasting.is_some() && o.photo.lasting == p.lasting)) } else { same };
        if maybe.is_empty() { Found::Nothing } else { Found::Which(maybe.into_iter().cloned().collect()) }
    }

    fn choices(&self, keys: &[String]) -> Vec<GalleryChoice> {
        let mut all: Vec<_> = keys.iter().filter_map(|k| self.all.get(k).map(|o| GalleryChoice { key: k.clone(), name: o.photo.name.clone(), taken: o.photo.taken.clone(), saved: o.saved })).collect();
        all.sort_by_key(|c| std::cmp::Reverse(c.saved));
        all
    }

    fn is_here(&mut self, key: &str) {
        self.home.insert(key.to_owned());
        if let Some(seen) = &mut self.seen {
            seen.insert(key.to_owned());
        }
    }

    fn gone(&self) -> Vec<String> {
        self.seen.as_ref().map(|seen| self.all.keys().filter(|k| !seen.contains(*k)).cloned().collect()).unwrap_or_default()
    }

    /// Its photo is this one from now on.
    fn move_to(&mut self, key: &str, photo: &GalleryPhoto, print: Option<String>) -> Option<String> {
        let mut one = self.all.get(key)?.clone();
        let text = self.text(key)?;
        let photo = &with_time(photo, &one.photo);
        if one.photo != *photo || (print.is_some() && one.print != print) {
            if one.photo.mark != photo.mark || one.photo.bytes != photo.bytes || print.is_some() {
                one.print = print;
            }
            one.photo = photo.clone();
            // (Not written: it is found again the same way next time.)
            let _ = self.put(key, one, &text);
        }
        self.is_here(key);
        Some(without_line(&text))
    }
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl GalleryEdits {
    /// `folder`: a folder of the app's own that the phone's backup takes along, with nothing else in
    /// it. Made when the first edit is saved.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new(folder: String) -> Arc<GalleryEdits> {
        let folder = PathBuf::from(folder);
        let mut all = BTreeMap::new();
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let key = e.file_name().to_string_lossy().into_owned();
            if e.path().extension().is_some_and(|x| x == dvlp::SIDECAR_EXTENSION) {
                if let Some(one) = std::fs::read_to_string(e.path()).ok().as_deref().and_then(one_of) {
                    all.insert(key, one);
                }
            }
        }
        Arc::new(GalleryEdits { state: Mutex::new(State { folder, all, home: HashSet::new(), seen: None }) })
    }

    /// The marks for the thumbnails, by the phone's names for the photos; photos without an edit are
    /// left out. `whole`: these are all the photos on the phone, and the app may see every one (not
    /// just those the person let it see). Only then can an edit's photo be known to be gone.
    pub fn look(&self, photos: Vec<GalleryPhoto>, whole: bool) -> HashMap<String, GalleryMark> {
        let mut st = self.lock();
        // Whose own photo is here comes first: a copy of a photo doesn't take the first one's edit.
        let mut home: HashMap<&str, String> = HashMap::new();
        let mut ids: HashMap<&str, Vec<(&String, &One)>> = HashMap::new();
        for (k, o) in &st.all {
            ids.entry(&o.photo.id).or_default().push((k, o));
        }
        for p in &photos {
            let own = ids.get(p.id.as_str()).into_iter().flatten().find(|(_, o)| {
                untouched(&o.photo, p) || (!p.id.is_empty() && !o.not.contains(&p.id) && may_be(&o.photo, p))
            });
            if let Some((k, _)) = own {
                home.insert(&p.id, (*k).clone());
            }
        }
        let at_home: HashSet<String> = home.values().cloned().collect();
        drop(ids);
        if whole {
            st.home = at_home.clone();
        } else {
            st.home.extend(at_home.iter().cloned());
        }
        // The others, by what stays the same when a photo comes back.
        let (mut times, mut names, mut sizes, mut there) = (HashSet::<&str>::new(), HashMap::<String, Vec<&GalleryPhoto>>::new(), HashSet::<u64>::new(), HashSet::<&str>::new());
        for p in &photos {
            times.extend(second(&p.taken));
            names.entry(p.name.to_lowercase()).or_default().push(p);
            sizes.insert(p.bytes);
            there.insert(&p.id);
        }
        let mut marks: HashMap<String, GalleryMark> = home.iter().map(|(id, k)| ((*id).to_owned(), st.all[k].mark.clone())).collect();
        let mut seen = at_home;
        let mut came_back: HashMap<String, Vec<String>> = HashMap::new();
        for (k, o) in st.all.iter().filter(|(k, _)| !st.home.contains(*k)) {
            let named = || names.get(&o.photo.name.to_lowercase()).into_iter().flatten().filter(|p| may_be(&o.photo, p));
            // Rather one kept too many: a photo with the phone's name for it is there, whatever else differs.
            let its_name = !o.photo.id.is_empty() && there.contains(o.photo.id.as_str());
            if its_name || second(&o.photo.taken).is_some_and(|t| times.contains(t)) || sizes.contains(&o.photo.bytes) || named().next().is_some() {
                seen.insert(k.clone());
            }
            for p in named().filter(|p| p.bytes == o.photo.bytes && !o.not.contains(&p.id)) {
                came_back.entry(p.id.clone()).or_default().push(k.clone());
            }
        }
        for (id, keys) in came_back {
            if let ([key], false) = (&keys[..], marks.contains_key(&id)) {
                marks.insert(id, st.all[key].mark.clone());
            }
        }
        if whole {
            st.seen = Some(seen);
        } else if let Some(before) = &mut st.seen {
            before.extend(seen);
        }
        marks
    }

    /// The photo's edit. `print`: what `picture_print` gives for its file; none at first, as reading
    /// it takes a moment, and none too when it can't be read (then don't ask again).
    pub fn find(&self, photo: GalleryPhoto, print: Option<String>) -> GalleryEdit {
        let mut st = self.lock();
        match st.find(&photo, print.as_deref()) {
            Found::Nothing => GalleryEdit::Nothing,
            Found::NeedsPrint => GalleryEdit::NeedsPrint,
            Found::Its(key) if st.all[&key].damaged => {
                st.is_here(&key);
                GalleryEdit::Damaged { line: DAMAGED.into() }
            }
            Found::Its(key) => match st.move_to(&key, &photo, print) {
                Some(edits) => GalleryEdit::Its { key, edits },
                None => GalleryEdit::Damaged { line: DAMAGED.into() },
            },
            Found::Changed(key) => {
                let question = "The picture has changed since you edited it. Put your edit on it as it is now?".into();
                GalleryEdit::Ask { question, choices: st.choices(&[key]), yes: Some("Use my edit".into()), no: "Start without it".into() }
            }
            Found::Which(keys) => {
                let one = keys.len() == 1;
                let question = if one { "You edited a photo like this one before. Is this the same photo?" } else { "You edited photos like this one before. Which of them is it?" };
                let no = if one { "No, another photo" } else { "None of these" };
                GalleryEdit::Ask { question: question.into(), choices: st.choices(&keys), yes: one.then(|| "Yes, use my edit".into()), no: no.into() }
            }
        }
    }

    /// The person said that this edit is this photo's. Its edit file; none when it can't be read.
    pub fn put_on(&self, key: String, photo: GalleryPhoto, print: Option<String>) -> Option<String> {
        let mut st = self.lock();
        if st.all.get(&key).is_none_or(|o| o.damaged) {
            return None;
        }
        st.move_to(&key, &photo, print)
    }

    /// The person said that none of these is this photo's: it is not asked again.
    pub fn not_these(&self, keys: Vec<String>, photo: GalleryPhoto) {
        let mut st = self.lock();
        for key in keys {
            let (Some(mut one), Some(text)) = (st.all.get(&key).cloned(), st.text(&key)) else { continue };
            if !one.not.contains(&photo.id) && !photo.id.is_empty() {
                one.not.push(photo.id.clone());
                // (Not written: it is asked once more.)
                let _ = st.put(&key, one, &text);
            }
        }
    }

    /// An edit's file; none when there is no such edit.
    pub fn read(&self, key: String) -> Option<String> {
        let st = self.lock();
        st.all.get(&key).filter(|o| !o.damaged)?;
        st.text(&key).map(|t| without_line(&t))
    }

    /// Keep the photo's edit: `edits` is the whole text of its edit file. `key`: as `find` or an
    /// earlier `save` gave it; none for a photo that had no edit. Gives its key. `now`: seconds since
    /// 1970. `print`: give it with a photo's first save, so that the photo is known again later.
    pub fn save(&self, key: Option<String>, photo: GalleryPhoto, print: Option<String>, edits: String, now: i64) -> Result<String, GalleryError> {
        if edits.trim().is_empty() || dvlp::unreadable(&edits) {
            return Err(GalleryError::NotWritten { reason: "it is not an edit file".into() });
        }
        let mut st = self.lock();
        let had = key.filter(|k| st.all.contains_key(k));
        // (A photo whose edit can't be read has one, whether `key` says so or not.)
        let there = had.clone().or_else(|| st.by_id(&photo).find(|(_, o)| o.damaged).map(|(k, _)| k.clone()));
        if there.is_some_and(|k| st.all[&k].damaged) {
            return Err(GalleryError::Unreadable);
        }
        let old = had.as_ref().map(|k| &st.all[k]);
        // The print goes with the picture it was made of.
        let print = print.or_else(|| old.filter(|o| o.photo.mark == photo.mark && o.photo.bytes == photo.bytes).and_then(|o| o.print.clone()));
        let photo = old.map_or_else(|| photo.clone(), |o| with_time(&photo, &o.photo));
        let one = One { not: old.map(|o| o.not.clone()).unwrap_or_default(), photo, print, saved: now, mark: GalleryMark { edited: false, rating: 0 }, damaged: false };
        let key = had.unwrap_or_else(|| st.free_key(&one.photo.name));
        st.put(&key, one, &edits)?;
        st.is_here(&key);
        Ok(key)
    }

    /// Take an edit away: the photo is as it was before it.
    pub fn remove(&self, key: String) {
        let mut st = self.lock();
        if st.all.contains_key(&key) && std::fs::remove_file(st.path(&key)).is_ok() {
            st.all.remove(&key);
            st.home.remove(&key);
        }
    }

    /// The edits whose photos are gone; none when there are none, or when that isn't known (until a
    /// `look` at the whole gallery).
    pub fn gone(&self) -> Option<GoneEdits> {
        let keys = self.lock().gone();
        let line = match keys.len() {
            0 => return None,
            1 => "1 edit is of a photo that is no longer on this phone.".to_owned(),
            n => format!("{n} edits are of photos that are no longer on this phone."),
        };
        Some(GoneEdits { keys, line })
    }

    /// Delete these edits, as `gone` gave them. One whose photo came back meanwhile stays. How many
    /// were deleted.
    pub fn clear(&self, keys: Vec<String>) -> u32 {
        let mut st = self.lock();
        let gone: HashSet<String> = st.gone().into_iter().collect();
        let mut n = 0;
        for key in keys.into_iter().filter(|k| gone.contains(k)) {
            if std::fs::remove_file(st.path(&key)).is_ok() {
                st.all.remove(&key);
                n += 1;
            }
        }
        n
    }

    /// Every edit, to keep a copy of them outside the app.
    pub fn all(&self) -> Vec<KeptEdit> {
        let st = self.lock();
        st.all.keys().filter_map(|k| Some(KeptEdit { file: k.clone(), edits: st.text(k)? })).collect()
    }

    /// Put edits back that `all` gave, on this phone or another. Nothing that is here is replaced.
    pub fn restore(&self, kept: Vec<KeptEdit>, now: i64) -> Result<RestoredEdits, GalleryError> {
        let mut st = self.lock();
        let mut out = RestoredEdits::default();
        for k in kept {
            let Some(one) = one_of(&k.edits).filter(|o| !o.damaged) else {
                out.not_edits += 1;
                continue;
            };
            let same = |o: &One| (o.print.is_some() && o.print == one.print) || (second(&o.photo.taken).is_some() && second(&o.photo.taken) == second(&one.photo.taken) && same_name(&o.photo.name, &one.photo.name));
            let edits = without_line(&k.edits);
            let Some(key) = st.all.iter().find(|(_, o)| same(o)).map(|(k, _)| k.clone()) else {
                let key = st.free_key(&one.photo.name);
                st.put(&key, one, &edits)?;
                out.added += 1;
                continue;
            };
            let here = st.text(&key).map(|t| without_line(&t)).unwrap_or_default();
            if st.all[&key].damaged || here == edits {
                out.already += 1;
                continue;
            }
            match merge_offline_edit(None, edits, here.clone(), "Backup".into(), now) {
                Ok(m) if m.text == here || m.aside.is_none() => out.already += 1,
                Ok(m) => {
                    let one = st.all[&key].clone();
                    st.put(&key, one, &m.text)?;
                    out.beside += 1;
                }
                Err(_) => out.not_edits += 1,
            }
        }
        // (Whether their photos are here is known after the next look at the gallery.)
        st.seen = None;
        Ok(out)
    }
}

impl GalleryEdits {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Why Auto on several photos leaves this one out, for `LookRun::not_done`: nobody is there to
/// answer a question. None: go on. (Ask `find` again with the print first when it needs one.)
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn why_not_in_a_run(found: &GalleryEdit) -> Option<String> {
    match found {
        GalleryEdit::Nothing | GalleryEdit::Its { .. } => None,
        GalleryEdit::Damaged { line } => Some(line.clone()),
        GalleryEdit::NeedsPrint => Some("The photo couldn't be read.".into()),
        GalleryEdit::Ask { .. } => Some("It may have an edit from before. Open it to say so, then try again.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::{read_edits, set_stars, starting_edits, write_edits};

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let f = std::env::temp_dir().join(format!("develop-gallery-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&f);
            Folder(f)
        }

        fn open(&self) -> Arc<GalleryEdits> {
            GalleryEdits::new(self.0.to_string_lossy().into_owned())
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn photo(id: &str, name: &str, taken: &str, bytes: u64) -> GalleryPhoto {
        GalleryPhoto { id: id.into(), name: name.into(), taken: (!taken.is_empty()).then(|| taken.into()), bytes, mark: format!("m{bytes}"), ..Default::default() }
    }

    fn edit(exposure: &str) -> String {
        let mut f = read_edits(starting_edits(0.0, true)).unwrap();
        f.settings.as_mut().unwrap().values.insert("exposure".into(), exposure.into());
        write_edits(f).unwrap()
    }

    fn its(e: GalleryEdit) -> String {
        match e {
            GalleryEdit::Its { edits, .. } => edits,
            other => panic!("{other:?}"),
        }
    }

    const T: &str = "2026:12:24 18:30:00";

    #[test]
    fn kept_and_found_again() {
        let f = Folder::new("kept");
        let g = f.open();
        let a = photo("7", "IMG_1.HEIC", T, 100);
        assert_eq!(g.find(a.clone(), None), GalleryEdit::Nothing);
        let key = g.save(None, a.clone(), Some("p1".into()), edit("1"), 5).unwrap();
        assert_eq!(key, "IMG_1.HEIC.dvlp");
        // Another photo of the same name gets a file of its own.
        assert_eq!(g.save(None, photo("8", "img_1.heic", "2026:12:25 10:00:00", 90), None, edit("2"), 5).unwrap(), "img_1 (2).heic.dvlp");
        g.save(Some(key.clone()), a.clone(), None, edit("0.5"), 6).unwrap();
        drop(g);
        let g = f.open();
        // The line about the phone's photo stays here.
        assert_eq!(its(g.find(a.clone(), None)), edit("0.5"));
        assert_eq!(g.read(key.clone()).unwrap(), edit("0.5"));
        assert!(std::fs::read_to_string(f.0.join(&key)).unwrap().contains("\"print\":\"p1\""));
        // Renamed or moved on the phone: the same photo.
        assert_eq!(its(g.find(photo("7", "beach.HEIC", T, 100), None)), edit("0.5"));
        g.remove(key);
        assert_eq!(g.find(a, None), GalleryEdit::Nothing);
        assert_eq!(std::fs::read_dir(&f.0).unwrap().count(), 1);
    }

    #[test]
    fn a_changed_picture_asks() {
        let f = Folder::new("changed");
        let g = f.open();
        let a = photo("7", "IMG_1.HEIC", T, 100);
        let key = g.save(None, a, Some("p1".into()), edit("1"), 5).unwrap();
        let now = photo("7", "IMG_1.HEIC", T, 120);
        assert_eq!(g.find(now.clone(), None), GalleryEdit::NeedsPrint);
        // Only the notes in the file changed.
        assert_eq!(its(g.find(now.clone(), Some("p1".into()))), edit("1"));
        assert_eq!(its(g.find(now, None)), edit("1"));
        let painted = photo("7", "IMG_1.HEIC", T, 130);
        assert_eq!(g.find(painted.clone(), None), GalleryEdit::NeedsPrint);
        let GalleryEdit::Ask { choices, .. } = g.find(painted.clone(), Some("p2".into())) else { panic!() };
        assert_eq!(choices[0].key, key);
        assert_eq!(g.put_on(key.clone(), painted.clone(), Some("p2".into())).unwrap(), edit("1"));
        assert_eq!(its(g.find(painted, None)), edit("1"));
        // No to the next change: not asked again, and its own edit goes in a file of its own.
        let other = photo("7", "IMG_1.HEIC", T, 140);
        g.not_these(vec![key], other.clone());
        assert_eq!(g.find(other.clone(), Some("p3".into())), GalleryEdit::Nothing);
        g.save(None, other.clone(), Some("p3".into()), edit("-1"), 9).unwrap();
        assert_eq!(its(g.find(other, None)), edit("-1"));
    }

    #[test]
    fn another_phone() {
        let f = Folder::new("phone");
        let g = f.open();
        g.save(None, photo("7", "IMG_1.HEIC", T, 100), Some("p1".into()), edit("1"), 5).unwrap();
        g.save(None, photo("9", "IMG_2.HEIC", "", 200), Some("p2".into()), edit("2"), 5).unwrap();
        drop(g);
        let g = f.open();
        // There, 7 is another photo.
        let not_it = photo("7", "IMG_1.HEIC", "2027:01:01 10:00:00", 55);
        assert_eq!(g.find(not_it.clone(), Some("x".into())), GalleryEdit::Nothing);
        let back = photo("70", "IMG_1.HEIC", T, 100);
        let marks = g.look(vec![not_it.clone(), back.clone()], true);
        assert_eq!(marks, HashMap::from([("70".to_owned(), GalleryMark { edited: true, rating: 0 })]));
        // Two edits: one has its photo again, the other's is gone.
        let gone = g.gone().unwrap();
        assert_eq!(gone.keys, ["IMG_2.HEIC.dvlp"]);
        assert_eq!(its(g.find(back.clone(), None)), edit("1"));
        // A copy of the photo is not the photo.
        let copy = photo("71", "IMG_1.HEIC", T, 100);
        assert_eq!(g.find(copy.clone(), Some("p1".into())), GalleryEdit::Nothing);
        assert_eq!(g.look(vec![copy.clone(), back.clone()], true).len(), 1);
        // One without a date: by its picture, else the person says.
        let undated = photo("90", "IMG_2.HEIC", "", 201);
        assert_eq!(g.find(undated.clone(), None), GalleryEdit::NeedsPrint);
        assert!(matches!(g.find(undated.clone(), Some("other".into())), GalleryEdit::Ask { .. }));
        assert_eq!(its(g.find(undated, Some("p2".into()))), edit("2"));
    }

    #[test]
    fn a_recompressed_copy_asks() {
        let f = Folder::new("cloud");
        let g = f.open();
        g.save(None, photo("7", "IMG_1.HEIC", T, 100), Some("p1".into()), edit("1"), 5).unwrap();
        drop(g);
        let g = f.open();
        let small = photo("70", "IMG_1.HEIC", T, 40);
        assert_eq!(g.find(small.clone(), None), GalleryEdit::NeedsPrint);
        let GalleryEdit::Ask { choices, .. } = g.find(small.clone(), Some("q".into())) else { panic!() };
        assert_eq!(choices.len(), 1);
        // It may be this one, so the edit isn't cleared as one whose photo is gone.
        g.look(vec![small.clone()], true);
        assert_eq!(g.gone(), None);
        // Another of the same second in a burst isn't asked about.
        assert_eq!(g.find(photo("71", "IMG_2.HEIC", T, 41), Some("r".into())), GalleryEdit::Nothing);
    }

    #[test]
    fn clearing_only_what_is_gone() {
        let f = Folder::new("gone");
        let g = f.open();
        let (a, b) = (photo("1", "a.jpg", T, 10), photo("2", "b.jpg", "2026:01:01 00:00:00", 20));
        g.save(None, a.clone(), None, edit("1"), 1).unwrap();
        g.save(None, b.clone(), None, edit("1"), 1).unwrap();
        assert_eq!(g.gone(), None);
        // Only some photos can be seen: nothing is known to be gone.
        g.look(vec![a.clone()], false);
        assert_eq!(g.gone(), None);
        g.look(vec![a.clone()], true);
        let gone = g.gone().unwrap();
        assert_eq!((gone.keys.len(), gone.line.as_str()), (1, "1 edit is of a photo that is no longer on this phone."));
        // It came back before the person answered.
        g.look(vec![a.clone(), b.clone()], true);
        assert_eq!(g.clear(gone.keys.clone()), 0);
        g.look(vec![a], true);
        // Edited since, so its photo is there.
        g.save(None, photo("3", "c.jpg", "2026:02:02 00:00:00", 30), None, edit("1"), 1).unwrap();
        assert_eq!(g.gone().unwrap().keys, gone.keys);
        assert_eq!((g.clear(gone.keys), g.gone()), (1, None));
        assert_eq!(std::fs::read_dir(&f.0).unwrap().count(), 2);
    }

    /// As a phone gives them for the whole gallery: without the camera's time, or with one it moved to its
    /// own time zone.
    #[test]
    fn a_gallery_without_the_cameras_times() {
        let f = Folder::new("times");
        let g = f.open();
        let (a, b, c) = (photo("1", "P1.jpg", T, 10), photo("2", "P2.jpg", T, 20), photo("3", "P3.jpg", "2026:01:01 00:00:00", 30));
        let keys: Vec<String> = [&a, &b, &c].map(|p| g.save(None, p.clone(), Some(format!("p{}", p.id)), edit("1"), 1).unwrap()).into();
        let marks = |g: &GalleryEdits, all: &[&GalleryPhoto]| {
            let mut m: Vec<String> = g.look(all.iter().map(|p| (*p).clone()).collect(), true).into_keys().collect();
            m.sort();
            m
        };
        for taken in [None, Some("2026:12:25 01:30:00".to_owned())] {
            let g = f.open();
            let listed = |p: &GalleryPhoto| GalleryPhoto { taken: taken.clone(), ..p.clone() };
            assert_eq!(marks(&g, &[&listed(&a), &listed(&b), &listed(&c)]), ["1", "2", "3"]);
            assert_eq!(g.gone(), None);
            // Another picture written into the second: its edit isn't gone, and asks when it is opened.
            let painted = GalleryPhoto { bytes: 25, mark: "new".into(), ..b.clone() };
            marks(&g, &[&listed(&a), &listed(&painted)]);
            assert_eq!(g.gone().unwrap().keys, [keys[2].clone()]);
            assert_eq!(g.clear(keys[..2].to_vec()), 0);
            let GalleryEdit::Ask { choices, yes, .. } = g.find(painted, Some("other".into())) else { panic!() };
            assert_eq!((choices[0].key.as_str(), yes.is_some()), (keys[1].as_str(), true));
            // Opened by what the list says, the camera's time stays with the edit.
            assert_eq!(its(g.find(listed(&a), None)), edit("1"));
        }
        let kept = |key: &str| std::fs::read_to_string(f.0.join(key)).unwrap();
        g.find(GalleryPhoto { taken: None, name: "beach.jpg".into(), ..c.clone() }, None);
        assert!(kept(&keys[2]).contains("2026:01:01 00:00:00") && kept(&keys[2]).contains("beach.jpg"));
        // Back under other names, without times: by file name and size, or, recompressed, at least not gone.
        let g = f.open();
        let back = |p: &GalleryPhoto, id: &str, bytes: u64| GalleryPhoto { id: id.into(), taken: None, mark: "x".into(), bytes, ..p.clone() };
        assert_eq!(marks(&g, &[&back(&a, "11", 10), &back(&b, "12", 15)]), ["11"]);
        assert_eq!(g.gone().unwrap().keys, [keys[2].clone()]);
    }

    /// The person said no to an edit; the photo got another; then the picture changed once more.
    #[test]
    fn a_no_doesnt_hide_the_newer_edit() {
        let f = Folder::new("no");
        let g = f.open();
        let key = g.save(None, photo("1", "a.jpg", T, 10), Some("p1".into()), edit("1"), 1).unwrap();
        let second = photo("1", "a.jpg", T, 20);
        g.not_these(vec![key.clone()], second.clone());
        let newer = g.save(None, second, Some("p2".into()), edit("2"), 2).unwrap();
        let GalleryEdit::Ask { choices, .. } = g.find(photo("1", "a.jpg", T, 30), Some("p3".into())) else { panic!() };
        assert_eq!(choices[0].key, newer);
        assert_eq!(its(g.find(photo("1", "a.jpg", T, 31), Some("p2".into()))), edit("2"));
    }

    /// A gallery of 20,000 with 2,000 edits.
    #[test]
    fn a_large_gallery_is_quick() {
        let f = Folder::new("large");
        let g = f.open();
        let at = |n: u64| photo(&n.to_string(), &format!("IMG_{:04}.jpg", n % 10_000), "", 1_000_000 + n);
        {
            let mut st = g.lock();
            for n in 0..2_000 {
                let one = One { photo: at(n * 10), print: None, saved: 1, not: Vec::new(), mark: GalleryMark { edited: true, rating: 0 }, damaged: false };
                st.all.insert(format!("{n}.dvlp"), one);
            }
        }
        let photos: Vec<_> = (0..20_000).map(at).collect();
        let since = std::time::Instant::now();
        assert_eq!(g.look(photos, true).len(), 2_000);
        assert!(since.elapsed().as_millis() < 1_000, "{:?}", since.elapsed());
    }

    #[test]
    fn never_over_a_file_it_cannot_read() {
        let f = Folder::new("newer");
        let g = f.open();
        let a = photo("1", "a.jpg", T, 10);
        let key = g.save(None, a.clone(), None, edit("1"), 1).unwrap();
        drop(g);
        let path = f.0.join(&key);
        let newer = std::fs::read_to_string(&path).unwrap().replacen(crate::dvlp::SIDECAR_HEADER, "Develop settings\t99", 1);
        std::fs::write(&path, &newer).unwrap();
        let g = f.open();
        assert!(matches!(g.find(a.clone(), None), GalleryEdit::Damaged { .. }));
        assert_eq!(g.save(Some(key), a.clone(), None, edit("2"), 2), Err(GalleryError::Unreadable));
        assert_eq!(g.save(None, a, None, edit("2"), 2), Err(GalleryError::Unreadable));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn auto_on_several() {
        use crate::look_run::{saved_look_run, LookRun, RunPhoto, RunStep};
        let f = Folder::new("run");
        let g = f.open();
        let photos: Vec<GalleryPhoto> = (1..=4).map(|n| photo(&n.to_string(), &format!("{n}.jpg"), &format!("2026:01:0{n} 00:00:00"), n)).collect();
        g.save(None, photos[1].clone(), Some("p2".into()), edit("1"), 1).unwrap();
        g.save(None, photos[2].clone(), Some("p3".into()), edit("1"), 1).unwrap();
        // The third was painted on in another app.
        let now = |i: usize| if i == 2 { GalleryPhoto { mark: "new".into(), bytes: 99, ..photos[2].clone() } } else { photos[i].clone() };
        let text = |e: &GalleryEdit| if let GalleryEdit::Its { edits, .. } = e { Some(edits.clone()) } else { None };
        let list = (0..4).map(|i| RunPhoto { path: photos[i].id.clone(), edits: text(&g.find(now(i), None)) }).collect();
        let mut run = LookRun::begin("gallery".into(), "Neutral".into(), 100.0, 1, false, list, 10);
        let starting = read_edits(starting_edits(0.0, true)).unwrap().settings.unwrap();
        let mut put_on = Vec::new();
        while let Some(id) = run.next(10) {
            let i = id.parse::<usize>().unwrap() - 1;
            let found = g.find(now(i), Some(format!("now{i}")));
            if let Some(why) = why_not_in_a_run(&found) {
                run.not_done(id, why);
                continue;
            }
            let had = text(&found);
            if run.check(id.clone(), had, &starting, false) == RunStep::Leave {
                continue;
            }
            run.saving(id.clone(), edit("0.3"));
            g.save(None, now(i), Some(format!("now{i}")), edit("0.3"), 11).unwrap();
            // Closed before `done`: it isn't done twice.
            if put_on.is_empty() {
                run = saved_look_run(run.text()).unwrap();
                run.came_back(false);
            } else {
                run.done(id.clone());
            }
            put_on.push(id);
        }
        assert_eq!(put_on, ["1", "4"]);
        let c = run.count();
        assert_eq!((c.done, c.skipped, c.not_done), (2, 1, 1));
        assert_eq!(its(g.find(photos[1].clone(), None)), edit("1"));
    }

    #[test]
    fn copies_put_back() {
        let (f, h) = (Folder::new("from"), Folder::new("to"));
        let g = f.open();
        let stars = write_edits(set_stars(read_edits(edit("1")).unwrap(), 4)).unwrap();
        g.save(None, photo("1", "a.jpg", T, 10), Some("p".into()), stars, 1).unwrap();
        g.save(None, photo("2", "b.jpg", "2026:01:01 00:00:00", 20), None, edit("1"), 1).unwrap();
        let kept = g.all();
        let there = h.open();
        there.save(None, photo("5", "b.jpg", "2026:01:01 00:00:00", 20), None, edit("2"), 3).unwrap();
        let mut some = kept.clone();
        some.push(KeptEdit { file: "x.dvlp".into(), edits: edit("1") });
        assert_eq!(there.restore(some, 9).unwrap(), RestoredEdits { added: 1, already: 0, beside: 1, not_edits: 1 });
        assert_eq!(there.restore(kept, 10).unwrap(), RestoredEdits { already: 2, ..Default::default() });
        // The edit that was there stays, with the other as a version.
        let b = read_edits(its(there.find(photo("5", "b.jpg", "2026:01:01 00:00:00", 20), None))).unwrap();
        assert_eq!((b.settings.unwrap().values["exposure"].as_str(), b.versions.len()), ("2", 1));
        let marks = there.look(vec![photo("11", "a.jpg", T, 10)], true);
        assert_eq!(marks["11"], GalleryMark { edited: true, rating: 4 });
    }
}
