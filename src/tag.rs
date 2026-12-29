//! The Tag room: who and what is in the photos. People, already named, and the faces not named
//! yet each have a place of their own, so thousands of unnamed groups never crowd the people
//! already sorted; keywords have theirs. A person's page (see `person_view_ui` in main.rs) opens
//! in this room. Here is what the room remembers and does; tag_page.rs draws the faces, and
//! tag_words.rs the keywords.
//!
//! A library can hold tens of thousands of groups of faces. The facts about them are worked out
//! in the background (`Library::groups`), they are put in order once, when something changes, and
//! only the cards on screen are made and drawn.

use super::*;
use library::{Group, GroupFace, Groups};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

/// What the middle of the room shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    People,
    ToCheck,
    Unnamed,
    Aside,
    Words,
    Automatic,
    Without,
}

const PLACES: [Place; 7] = [Place::People, Place::ToCheck, Place::Unnamed, Place::Aside, Place::Words, Place::Automatic, Place::Without];

impl Place {
    /// One of those that show groups of faces, without a name or with.
    pub fn faces(self) -> bool {
        matches!(self, Place::People | Place::Unnamed | Place::Aside)
    }

    pub fn words(self) -> bool {
        matches!(self, Place::Words | Place::Automatic | Place::Without)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    Tiles,
    List,
    One,
}

const VIEWS: [View; 3] = [View::Tiles, View::List, View::One];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    MostDays,
    MostPhotos,
    SeenLast,
    SeenFirst,
    MostYears,
    MostLike,
    Largest,
    FewestPhotos,
    Name,
}

/// Each sorting with its name, and what it is good for.
pub const SORTS: [(Sort, &str, &str); 9] = [
    (Sort::MostDays, "Most days", "Seen on many different days first: family and friends rather than strangers from one event"),
    (Sort::MostPhotos, "Most photos", "In the most photos first"),
    (Sort::SeenLast, "Seen most recently", "By the newest photo they are in"),
    (Sort::SeenFirst, "Seen longest ago", "By the newest photo they are in, the oldest first"),
    (Sort::MostYears, "Most years between first and last", "Those who come back over the years first"),
    (Sort::MostLike, "Most like someone you named", "Those who look most like someone with a name first, to say yes or no to"),
    (Sort::Largest, "Largest in the picture", "Faces that fill the most of a picture first"),
    (Sort::FewestPhotos, "Fewest photos", "In the fewest photos first"),
    (Sort::Name, "Name, A to Z", "By name"),
];

pub const PEOPLE_SORTS: [Sort; 7] = [Sort::MostPhotos, Sort::MostDays, Sort::SeenLast, Sort::SeenFirst, Sort::MostYears, Sort::FewestPhotos, Sort::Name];
pub const UNNAMED_SORTS: [Sort; 7] = [Sort::MostDays, Sort::MostPhotos, Sort::SeenLast, Sort::SeenFirst, Sort::MostYears, Sort::MostLike, Sort::Largest];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Arrange {
    Nothing,
    Alike,
    Folder,
    Year,
    With,
}

pub const ARRANGES: [(Arrange, &str); 5] = [(Arrange::Nothing, "Nothing"), (Arrange::Alike, "Look-alikes"), (Arrange::Folder, "Folder"), (Arrange::Year, "Year last seen"), (Arrange::With, "Often seen with")];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Years {
    LastFrom(u32),
    LastBefore(u32),
    FirstFrom(u32),
}

/// "Show only": 0 and None show everyone.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Only {
    pub days: u32,
    pub photos: u32,
    /// The most of a picture one of the faces fills, in percent.
    pub share: u32,
    pub years: Option<Years>,
    pub folder: Option<PathBuf>,
    pub with: Option<u32>,
}

pub const TILE_MIN: f32 = 72.0;
pub const TILE_MAX: f32 = 260.0;
/// Takes back this many of the last things done.
const UNDOS: usize = 50;
/// How long what was just done is told.
pub const NOTE_STAYS: std::time::Duration = std::time::Duration::from_secs(20);

/// A group that was given a name here: it keeps its place on the page, so nothing moves under the
/// pointer while going through a list.
pub struct Done {
    pub name: String,
    pub photos: u32,
    /// The person they are now.
    pub to: u32,
}

/// Something changed in the background, there once that is done: what takes it back is asked for
/// after it, in the same row, so it is always there by then.
type Later<T> = Arc<std::sync::Mutex<Option<T>>>;

pub enum Undo {
    Names(Later<people::NamedGroups>, Vec<u32>),
    Aside(Later<Vec<((String, u8), PathBuf)>>, Vec<u32>, bool),
    Not { faces: Later<Vec<(String, u8)>>, person: u32, group: u32, how: f32 },
    Words(words::WordsUndo),
}

/// Something to ask before it is done.
pub enum Question {
    /// Set these groups aside; what they are.
    Aside(Vec<u32>, String),
    Rename(String),
    Join(Vec<String>),
    Remove(Vec<String>),
    TakeOff(String),
}

/// Groups shown together, under a heading when they are arranged by something.
pub struct Section {
    pub title: String,
    pub hint: String,
    /// Named people who are there too.
    pub named: Vec<String>,
    /// Groups seen nowhere else (arranged by folder).
    pub only_here: Vec<u32>,
    pub ids: Vec<u32>,
    /// Where they begin among all on the page.
    pub from: usize,
}

/// What the page was put in order for.
#[derive(Clone, PartialEq)]
struct Key {
    place: Place,
    sort: Sort,
    arrange: Arrange,
    only: Only,
    find: String,
    number: u64,
    like: u64,
}

pub struct Tag {
    pub place: Place,
    pub people_view: View,
    pub view: View,
    pub people_size: f32,
    pub size: f32,
    pub people_sort: Sort,
    pub sort: Sort,
    pub arrange: Arrange,
    pub only: Only,
    pub find: String,
    pub menu_find: String,
    pub groups: Option<Arc<Groups>>,
    /// How many are named, to go through, and set aside.
    pub counts: (usize, usize, usize),
    /// Every name given, A to Z.
    pub names: Vec<String>,
    /// The years there are photos of someone from, newest first.
    pub years: Vec<u32>,
    pub sections: Vec<Section>,
    /// Counts up when `sections` changes.
    pub version: u64,
    key: Option<Key>,
    /// The page is kept as it was while newer facts are there.
    pub stale: bool,
    /// The page was scrolled away from its top.
    pub scrolled: bool,
    faces: HashMap<u32, Rc<Vec<GroupFace>>>,
    /// The named person each group is most like, and how much.
    pub like: HashMap<u32, (u32, f32)>,
    like_number: u64,
    like_job: Option<(u64, Receiver<HashMap<u32, (u32, f32)>>)>,
    alike_job: Option<Receiver<Vec<Vec<u32>>>>,
    /// Taken out of a set of look-alikes, and sets put away (by the first group in them).
    pub out: HashSet<u32>,
    pub put_away: HashSet<u32>,
    pub picked: HashSet<u32>,
    pub anchor: Option<usize>,
    /// The group whose name is being typed (and its place on the page), and the text so far.
    pub typing: Option<(u32, usize)>,
    pub text: String,
    pub focus: bool,
    pub all_text: String,
    pub done: HashMap<u32, Done>,
    /// Set aside or brought back here, until the facts say so too.
    moved: HashMap<u32, bool>,
    /// The one shown, when one at a time.
    pub at: usize,
    pub undo: Vec<(String, Undo)>,
    pub note: Option<(String, std::time::Instant)>,
    pub question: Option<Question>,
    pub question_text: String,
    pub check: Option<library::CheckJob>,
    /// People with faces to check, and how many.
    pub to_check: Vec<(u32, usize)>,
    /// Where each row of the page is (see tag_page.rs), and what for.
    pub rows: Vec<(f32, tag_page::Row)>,
    pub rows_key: (u64, u32, u32, bool),
    pub words: tag_words::Words,
    /// Changes being made in the background: each answers whether it is done.
    changes: Vec<Box<dyn FnMut(&mut App) -> bool>>,
}

impl Tag {
    pub fn new(kept: &[f32; settings::TAG_KEPT]) -> Self {
        fn one<T: Copy>(all: &[T], v: f32) -> T {
            all[(v.max(0.0) as usize).min(all.len() - 1)]
        }
        let sort = |v: f32, allowed: &[Sort]| Some(one(&SORTS, v).0).filter(|s| allowed.contains(s)).unwrap_or(allowed[0]);
        let people_view = one(&VIEWS, kept[1]);
        Self {
            place: one(&PLACES, kept[0]),
            people_view: if people_view == View::List { View::List } else { View::Tiles },
            view: one(&VIEWS, kept[2]),
            people_size: kept[3].clamp(TILE_MIN, TILE_MAX),
            size: kept[4].clamp(TILE_MIN, TILE_MAX),
            people_sort: sort(kept[5], &PEOPLE_SORTS),
            sort: sort(kept[6], &UNNAMED_SORTS),
            arrange: one(&ARRANGES, kept[7]).0,
            only: Only { days: kept[8] as u32, photos: kept[9] as u32, share: kept[10] as u32, ..Default::default() },
            find: String::new(),
            menu_find: String::new(),
            groups: None,
            counts: (0, 0, 0),
            names: Vec::new(),
            years: Vec::new(),
            sections: Vec::new(),
            version: 0,
            key: None,
            stale: false,
            scrolled: false,
            faces: HashMap::new(),
            like: HashMap::new(),
            like_number: 0,
            like_job: None,
            alike_job: None,
            out: HashSet::new(),
            put_away: HashSet::new(),
            picked: HashSet::new(),
            anchor: None,
            typing: None,
            text: String::new(),
            focus: false,
            all_text: String::new(),
            done: HashMap::new(),
            moved: HashMap::new(),
            at: 0,
            undo: Vec::new(),
            note: None,
            question: None,
            question_text: String::new(),
            check: None,
            to_check: Vec::new(),
            rows: Vec::new(),
            rows_key: Default::default(),
            words: Default::default(),
            changes: Vec::new(),
        }
    }

    /// What to remember for next time (see `Layout::tag`).
    pub fn kept(&self) -> [f32; settings::TAG_KEPT] {
        fn at<T: PartialEq>(all: impl IntoIterator<Item = T>, v: T) -> f32 {
            all.into_iter().position(|x| x == v).unwrap_or(0) as f32
        }
        let sort = |s| at(SORTS.map(|x| x.0), s);
        [
            at(PLACES, self.place),
            at(VIEWS, self.people_view),
            at(VIEWS, self.view),
            self.people_size.round(),
            self.size.round(),
            sort(self.people_sort),
            sort(self.sort),
            at(ARRANGES.map(|x| x.0), self.arrange),
            self.only.days as f32,
            self.only.photos as f32,
            self.only.share as f32,
        ]
    }

    /// People are numbered afresh (the library was read again): nothing kept by number holds.
    pub fn forget(&mut self) {
        let mut new = Tag::new(&self.kept());
        new.words = std::mem::take(&mut self.words);
        new.changes = std::mem::take(&mut self.changes);
        *self = new;
    }

    pub fn go(&mut self, place: Place) {
        if self.place != place {
            self.place = place;
            self.find.clear();
            self.words.leave();
        }
        self.settle();
    }

    /// Put the page in order afresh: those named here leave it.
    pub fn settle(&mut self) {
        self.key = None;
        self.stale = false;
        self.scrolled = false;
        self.done.clear();
        self.picked.clear();
        self.out.clear();
        self.anchor = None;
        self.typing = None;
        self.text.clear();
        self.all_text.clear();
        self.at = 0;
    }

    pub fn view_now(&self) -> View {
        if self.place == Place::People { self.people_view } else { self.view }
    }

    pub fn sort_now(&self) -> Sort {
        if self.place == Place::People { self.people_sort } else { self.sort }
    }

    /// In the middle of something: the page stays as it is.
    fn busy(&self) -> bool {
        !self.done.is_empty() || self.typing.is_some() || !self.picked.is_empty() || !self.out.is_empty() || (self.scrolled && self.place != Place::People)
    }

    pub fn is_aside(&self, group: &Group) -> bool {
        self.moved.get(&group.id).copied().unwrap_or(group.aside)
    }

    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups.as_ref()?.get(id)
    }

    /// The name of a group: the one just given, or the one it has.
    pub fn name_of(&self, id: u32) -> Option<&str> {
        self.done.get(&id).map(|d| d.name.as_str()).or_else(|| self.group(id)?.name.as_deref())
    }

    /// The person or group to open for a group on the page.
    pub fn opens(&self, id: u32) -> u32 {
        self.done.get(&id).map_or(id, |d| d.to)
    }

    fn take(&mut self, groups: Arc<Groups>) {
        if self.groups.as_ref().is_some_and(|g| Arc::ptr_eq(g, &groups)) {
            return;
        }
        // (What the user just did shows until the facts have it.)
        self.moved.retain(|id, aside| groups.get(*id).is_some_and(|g| g.name.is_none() && g.aside != *aside));
        self.names = groups.list.iter().filter_map(|g| g.name.clone()).collect();
        self.names.sort_by_key(|n| n.to_lowercase());
        let mut years: Vec<u32> = groups.list.iter().flat_map(|g| [g.first, g.last]).flatten().map(|d| d / 10_000).collect();
        years.sort_by(|a, b| b.cmp(a));
        years.dedup();
        self.years = years;
        // Those named here keep the face they had.
        let done = &self.done;
        self.faces.retain(|id, _| done.contains_key(id));
        self.groups = Some(groups);
        self.count();
    }

    fn count(&mut self) {
        let Some(groups) = &self.groups else { return };
        let mut counts = (0, 0, 0);
        for g in &groups.list {
            if g.name.is_some() {
                counts.0 += 1;
            } else if self.done.contains_key(&g.id) {
                // (Counted once the facts have it.)
            } else if self.is_aside(g) {
                counts.2 += 1;
            } else {
                counts.1 += 1;
            }
        }
        self.counts = counts;
    }

    /// How many the place has, before "Show only".
    pub fn in_place(&self) -> usize {
        match self.place {
            Place::People => self.counts.0,
            Place::Aside => self.counts.2,
            _ => self.counts.1,
        }
    }

    /// How many show.
    pub fn shown(&self) -> usize {
        self.sections.last().map_or(0, |s| s.from + s.ids.len())
    }

    /// The group at a place on the page.
    pub fn id_at(&self, index: usize) -> Option<u32> {
        let s = &self.sections[self.sections.partition_point(|s| s.from <= index).checked_sub(1)?];
        s.ids.get(index - s.from).copied()
    }

    fn set_sections(&mut self, mut sections: Vec<Section>) {
        let mut from = 0;
        for s in &mut sections {
            s.from = from;
            from += s.ids.len();
        }
        self.sections = sections;
        self.version += 1;
    }

    fn put_in_order(&mut self, library: &library::Library, ctx: &egui::Context) {
        if !self.place.faces() {
            return;
        }
        let Some(groups) = self.groups.clone() else { return };
        let unnamed = self.place == Place::Unnamed;
        let key = Key {
            place: self.place,
            sort: self.sort_now(),
            arrange: if unnamed && self.view != View::One { self.arrange } else { Arrange::Nothing },
            only: if unnamed { self.only.clone() } else { Only::default() },
            find: if self.place == Place::People { self.find.trim().to_lowercase() } else { String::new() },
            number: groups.number,
            like: if self.sort_now() == Sort::MostLike { self.like_number } else { 0 },
        };
        if let Some(had) = &self.key {
            if *had == key {
                return;
            }
            if self.busy() && *had == (Key { number: had.number, like: had.like, ..key.clone() }) {
                // Only the facts are newer. Groups that are no longer there leave the page.
                let gone = |id: &u32| !self.done.contains_key(id) && groups.get(*id).is_none();
                if self.sections.iter().any(|s| s.ids.iter().any(gone)) {
                    let gone: HashSet<u32> = self.sections.iter().flat_map(|s| s.ids.iter().copied()).filter(|id| gone(id)).collect();
                    self.off_the_page(&gone);
                }
                self.stale = true;
                self.key = Some(key);
                return;
            }
        }
        let order = in_order(&groups.list, &groups.folders, &key.only, &key.find, key.sort, &self.like, |g| match key.place {
            Place::People => g.name.is_some(),
            place => g.name.is_none() && self.is_aside(g) == (place == Place::Aside),
        });
        self.alike_job = None;
        self.stale = false;
        self.done.clear();
        self.out.clear();
        self.put_away.clear();
        self.picked.retain(|id| order.contains(id));
        if key.arrange == Arrange::Alike {
            self.alike_job = (order.len() > 1).then(|| library.look_alikes(order.iter().copied().collect(), ctx));
            self.set_sections(Vec::new());
        } else {
            let all: HashMap<u32, &Group> = groups.list.iter().map(|g| (g.id, g)).collect();
            let sections = arranged(key.arrange, order, &all, &groups.folders);
            self.set_sections(sections);
        }
        self.key = Some(key);
        self.count();
    }

    /// Whether a change to the people is still being made.
    pub fn changing(&self) -> bool {
        !self.changes.is_empty()
    }

    /// Whether look-alikes are being looked for.
    pub fn looking(&self) -> bool {
        self.alike_job.is_some()
    }

    fn off_the_page(&mut self, ids: &HashSet<u32>) {
        let mut sections = std::mem::take(&mut self.sections);
        for s in &mut sections {
            s.ids.retain(|id| !ids.contains(id));
            s.only_here.retain(|id| !ids.contains(id));
        }
        // (One group alone is no set of look-alikes.)
        let least = if self.arrange == Arrange::Alike && self.place == Place::Unnamed && self.view != View::One { 2 } else { 1 };
        sections.retain(|s| s.ids.len() >= least);
        self.set_sections(sections);
        self.picked.retain(|id| !ids.contains(id));
        self.typing = None;
    }

    pub fn pick(&mut self, index: usize, modifiers: egui::Modifiers, add: bool) {
        let Some(one) = self.id_at(index) else { return };
        if modifiers.shift {
            let from = self.anchor.unwrap_or(index).min(self.shown().saturating_sub(1));
            for i in from.min(index)..=from.max(index) {
                if let Some(id) = self.id_at(i).filter(|id| !self.done.contains_key(id)) {
                    self.picked.insert(id);
                }
            }
            return;
        }
        if add || modifiers.command {
            if !self.picked.remove(&one) {
                self.picked.insert(one);
            }
        } else if self.picked.len() == 1 && self.picked.contains(&one) {
            self.picked.clear();
        } else {
            self.picked = std::iter::once(one).collect();
        }
        self.anchor = Some(index);
    }

    pub fn type_name(&mut self, id: u32, slot: usize) {
        self.typing = Some((id, slot));
        self.text.clear();
        self.focus = true;
    }

    /// The next group on the page without a name, after `index`.
    pub fn next_unnamed(&self, index: usize) -> Option<usize> {
        (index + 1..self.shown()).find(|&i| self.id_at(i).is_some_and(|id| self.name_of(id).is_none()))
    }

    fn remember(&mut self, text: String, undo: Undo) {
        self.undo.push((text.clone(), undo));
        if self.undo.len() > UNDOS {
            self.undo.remove(0);
        }
        self.say(text);
    }

    pub fn say(&mut self, text: String) {
        self.note = Some((text, std::time::Instant::now()));
    }

    pub fn undo_words(&mut self, text: String, undo: words::WordsUndo) {
        self.remember(text, Undo::Words(undo));
    }
}

/// A day as a number that grows evenly enough to tell longer times from shorter ones.
fn even(day: u32) -> u32 {
    day / 10_000 * 372 + day / 100 % 100 * 31 + day % 100
}

/// The groups of a place to show, in the order to show them.
fn in_order(list: &[Group], folders: &[PathBuf], only: &Only, find: &str, sort: Sort, like: &HashMap<u32, (u32, f32)>, here: impl Fn(&Group) -> bool) -> Vec<u32> {
    use std::cmp::Reverse;
    let within: Option<HashSet<u32>> = only.folder.as_ref().map(|f| folders.iter().enumerate().filter(|(_, p)| p.starts_with(f)).map(|(i, _)| i as u32).collect());
    let mut order: Vec<&Group> = list
        .iter()
        .filter(|g| here(g))
        .filter(|g| find.is_empty() || g.name.as_ref().is_some_and(|n| n.to_lowercase().contains(find)))
        .filter(|g| g.days >= only.days && g.photos >= only.photos && g.largest * 100.0 >= only.share as f32)
        .filter(|g| match only.years {
            None => true,
            Some(Years::LastFrom(y)) => g.last.is_some_and(|d| d / 10_000 >= y),
            Some(Years::LastBefore(y)) => g.last.is_some_and(|d| d / 10_000 < y),
            Some(Years::FirstFrom(y)) => g.first.is_some_and(|d| d / 10_000 >= y),
        })
        .filter(|g| within.as_ref().map_or(true, |w| g.folders.iter().any(|(f, _)| w.contains(f))))
        .filter(|g| only.with.map_or(true, |p| g.with.iter().any(|(id, _)| *id == p)))
        .collect();
    // (Those alike in what counts: most photos first, then by name, so they don't change places
    // by themselves.)
    let rest = |g: &Group| (Reverse(g.photos), g.name.clone(), g.id);
    match sort {
        Sort::MostDays => order.sort_by_cached_key(|g| (Reverse(g.days), rest(g))),
        Sort::MostPhotos => order.sort_by_cached_key(|g| rest(g)),
        Sort::FewestPhotos => order.sort_by_cached_key(|g| (g.photos, g.name.clone(), g.id)),
        Sort::SeenLast => order.sort_by_cached_key(|g| (Reverse(g.last), rest(g))),
        Sort::SeenFirst => order.sort_by_cached_key(|g| (g.last.unwrap_or(u32::MAX), rest(g))),
        Sort::MostYears => order.sort_by_cached_key(|g| (Reverse(g.first.zip(g.last).map(|(a, b)| even(b).saturating_sub(even(a)))), rest(g))),
        Sort::MostLike => order.sort_by_cached_key(|g| (Reverse(like.get(&g.id).map(|(_, how)| (how * 10_000.0) as u32)), rest(g))),
        Sort::Largest => order.sort_by_cached_key(|g| (Reverse((g.largest * 10_000.0) as u32), rest(g))),
        Sort::Name => order.sort_by_cached_key(|g| (g.name.as_deref().unwrap_or("").to_lowercase(), g.id)),
    }
    order.into_iter().map(|g| g.id).collect()
}

/// The groups in `order` under headings.
fn arranged(arrange: Arrange, order: Vec<u32>, all: &HashMap<u32, &Group>, folders: &[PathBuf]) -> Vec<Section> {
    let section = |title: String, hint: String, ids: Vec<u32>| Section { title, hint, named: Vec::new(), only_here: Vec::new(), ids, from: 0 };
    let mut by: HashMap<Option<u32>, Vec<u32>> = HashMap::new();
    for &id in &order {
        let Some(g) = all.get(&id) else { continue };
        match arrange {
            Arrange::Folder => g.folders.iter().for_each(|(f, _)| by.entry(Some(*f)).or_default().push(id)),
            Arrange::Year => by.entry(g.last.map(|d| d / 10_000)).or_default().push(id),
            Arrange::With if g.with.is_empty() => by.entry(None).or_default().push(id),
            Arrange::With => g.with.iter().for_each(|(p, _)| by.entry(Some(*p)).or_default().push(id)),
            Arrange::Nothing | Arrange::Alike => {}
        }
    }
    if matches!(arrange, Arrange::Nothing | Arrange::Alike) {
        return if order.is_empty() { Vec::new() } else { vec![section(String::new(), String::new(), order)] };
    }
    let mut parts: Vec<(Option<u32>, Vec<u32>)> = by.into_iter().collect();
    // Years newest first, the others where the most are first; those without one at the end.
    match arrange {
        Arrange::Year => parts.sort_by_key(|(y, _)| std::cmp::Reverse(*y)),
        _ => parts.sort_by_key(|(k, ids)| (k.is_none(), std::cmp::Reverse(ids.len()), *k)),
    }
    // The named people of each folder, those in most photos there first.
    let mut there: HashMap<u32, Vec<(u32, &str)>> = HashMap::new();
    if arrange == Arrange::Folder {
        for g in all.values() {
            if let Some(name) = &g.name {
                g.folders.iter().for_each(|(f, n)| there.entry(*f).or_default().push((*n, name)));
            }
        }
        there.values_mut().for_each(|v| v.sort_by(|a, b| b.cmp(a)));
    }
    parts
        .into_iter()
        .map(|(k, ids)| match (arrange, k) {
            (Arrange::Folder, Some(f)) => {
                let path = folders.get(f as usize).cloned().unwrap_or_default();
                let title = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
                let only_here = ids.iter().copied().filter(|id| all.get(id).is_some_and(|g| g.folders.len() == 1)).collect();
                let named = there.get(&f).map(|v| v.iter().take(6).map(|(_, n)| n.to_string()).collect()).unwrap_or_default();
                Section { only_here, named, ..section(title, path.display().to_string(), ids) }
            }
            (Arrange::Year, Some(y)) => section(format!("Last seen in {y}"), String::new(), ids),
            (Arrange::Year, None) => section("No date known".to_owned(), "Their photos don't say when they were taken".to_owned(), ids),
            (_, Some(p)) => section(format!("Often seen with {}", all.get(&p).and_then(|g| g.name.as_deref()).unwrap_or("someone")), String::new(), ids),
            (_, None) => section("Not seen with anyone you named".to_owned(), String::new(), ids),
        })
        .collect()
}

/// Names already given that fit what is typed: those starting with it first, then those with a
/// word starting with it, then any containing it.
pub fn fitting(names: &[String], typed: &str, most: usize) -> Vec<String> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        return Vec::new();
    }
    let mut fits: Vec<(u8, &String)> = names
        .iter()
        .filter_map(|n| {
            let low = n.to_lowercase();
            let rank = if low == typed {
                return None;
            } else if low.starts_with(&typed) {
                0
            } else if low.split_whitespace().any(|w| w.starts_with(&typed)) {
                1
            } else if low.contains(&typed) {
                2
            } else {
                return None;
            };
            Some((rank, n))
        })
        .collect();
    fits.sort();
    fits.into_iter().take(most).map(|(_, n)| n.clone()).collect()
}

pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 photo", "1,204 photos".
pub fn many(n: usize, one: &str) -> String {
    format!("{} {one}{}", thousands(n), if n == 1 { "" } else { "s" })
}

/// A box to type a name in, with the names already used that fit. Returns the name once given.
pub fn name_box(ui: &mut egui::Ui, id: egui::Id, text: &mut String, focus: &mut bool, names: &[String], width: f32, hint: &str) -> Option<String> {
    let fits = fitting(names, text, 6);
    let focused = ui.memory(|m| m.has_focus(id));
    if focused && !fits.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
        *text = fits[0].clone();
        if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
            let end = egui::text::CCursor::new(text.chars().count());
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            state.store(ui.ctx(), id);
        }
    }
    let field = ui.add(egui::TextEdit::singleline(text).id(id).hint_text(hint).font(theme::font(12.5)).margin(egui::Margin::symmetric(7.0, 4.0)).min_size(egui::vec2(0.0, 26.0)).vertical_align(egui::Align::Center).desired_width(width - 14.0));
    if std::mem::take(focus) {
        field.request_focus();
    }
    if !field.has_focus() {
        ui.painter().rect_stroke(field.rect, 4.0, egui::Stroke::new(1.0_f32, egui::Color32::from_white_alpha(28)));
    }
    let mut given = None;
    // (Esc drops what was typed, so that it isn't there at the next click.)
    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        text.clear();
    }
    if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !text.trim().is_empty() {
        given = Some(text.trim().to_owned());
    }
    let popup = id.with("names");
    // (A click on a name takes the keyboard from the box before the name sees it: `focused`.)
    if (focused || field.has_focus() || ui.memory(|m| m.is_popup_open(popup))) && !fits.is_empty() {
        let area = egui::Area::new(popup).order(egui::Order::Foreground).fixed_pos(field.rect.left_bottom() + egui::vec2(0.0, 4.0)).constrain(true).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_min_width(width.max(150.0));
                ui.set_max_width(width.max(150.0));
                ui.spacing_mut().item_spacing.y = 2.0;
                for (i, name) in fits.iter().enumerate() {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::click());
                    if response.hovered() {
                        ui.painter().rect_filled(rect, 4.0, theme::SELECTED);
                    }
                    ui.painter().text(rect.left_center() + egui::vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, name, theme::font(12.5), theme::TEXT);
                    if i == 0 {
                        ui.painter().text(rect.right_center() - egui::vec2(6.0, 0.0), egui::Align2::RIGHT_CENTER, "Tab", theme::font(10.5), theme::FADED);
                    }
                    if response.clicked() {
                        given = Some(name.clone());
                    }
                }
            });
        });
        // (Pressing on a name takes the keyboard from the box: the names stay until the click ends.)
        let over = ui.ctx().pointer_latest_pos().is_some_and(|p| area.response.rect.contains(p));
        ui.memory_mut(|m| if over && given.is_none() { m.open_popup(popup) } else if m.is_popup_open(popup) { m.close_popup() });
    }
    given
}

/// Where the typing goes on after a name was given.
#[derive(Clone, Copy)]
pub enum Next {
    Stay,
    /// The group at this place on the page.
    At(usize),
    /// This set of look-alikes.
    Set(usize),
}

/// What was asked for on the page, done after it is drawn.
pub enum Ask {
    Open(u32),
    ToCheck(u32),
    Name(Vec<u32>, String, Next),
    Photos(Vec<u32>),
    Aside(Vec<u32>, bool),
    /// Not the named person it looks like.
    Not(u32),
    Remove(u32, String),
    Question(Question),
}

impl App {
    /// Whether the Tag room shows.
    pub fn tagging(&self) -> bool {
        self.remember && self.room == rooms::Room::Tag
    }

    /// Whether a person's page is open and in sight.
    pub fn on_person(&self) -> bool {
        self.tagging() && self.person_view.is_some()
    }

    /// The photos picked in this room: on a person's page, or among those with a keyword.
    pub fn tag_picks(&self) -> Option<&std::collections::BTreeSet<PathBuf>> {
        let picks = if self.on_person() {
            &self.person_selected
        } else if self.tagging() && self.place_of_words() {
            &self.tag.words.picked
        } else {
            return None;
        };
        (!picks.is_empty()).then_some(picks)
    }

    pub fn place_of_words(&self) -> bool {
        self.person_view.is_none() && self.tag.place.words()
    }

    /// What goes on in the background for this room, in any room: a change to keywords on its way.
    pub fn tag_background(&mut self, ctx: &egui::Context) {
        let mut changes = std::mem::take(&mut self.tag.changes);
        changes.retain_mut(|done| !done(self));
        // (Those asked for by what was just done come after.)
        changes.append(&mut self.tag.changes);
        self.tag.changes = changes;
        self.words_background();
        self.tag_question(ctx);
    }

    /// Change something about the people in the background (see `Library::change_people`), and
    /// then do `then` with what came of it.
    pub fn change_people<T: Send + 'static>(&mut self, ctx: &egui::Context, act: impl FnOnce(&mut people::People) -> (T, Vec<PathBuf>) + Send + 'static, then: impl FnOnce(&mut App, T) + 'static) {
        let rx = self.library.change_people(act, ctx);
        let mut then = Some(then);
        self.tag.changes.push(Box::new(move |app| match rx.try_recv() {
            Ok((done, names)) => {
                app.apply_names_many(names);
                if let Some(then) = then.take() {
                    then(app, done);
                }
                true
            }
            Err(e) => e == TryRecvError::Disconnected,
        }));
    }

    /// Bring the room up to date with the library. (Nothing here is worked out on this thread.)
    pub fn tag_update(&mut self, ctx: &egui::Context) {
        if let Some(groups) = self.library.groups(ctx) {
            self.tag.take(groups);
        }
        self.words_update(ctx);
        let tag = &mut self.tag;
        // Whom the unnamed look like.
        match tag.like_job.as_ref().map(|(n, rx)| (*n, rx.try_recv())) {
            Some((number, Ok(like))) => {
                tag.like = like;
                tag.like_number = number;
                tag.like_job = None;
            }
            Some((number, Err(TryRecvError::Disconnected))) => {
                tag.like_number = number;
                tag.like_job = None;
            }
            _ => {}
        }
        let wanted = matches!(tag.place, Place::Unnamed | Place::Aside) && (tag.view != View::Tiles || tag.sort == Sort::MostLike);
        if let Some(groups) = tag.groups.as_ref().filter(|g| wanted && tag.like_job.is_none() && tag.like_number != g.number) {
            let ids = groups.list.iter().filter(|g| g.name.is_none()).map(|g| g.id).collect();
            tag.like_job = Some((groups.number, self.library.most_like(ids, ctx)));
        }
        // Look-alikes among those shown.
        match tag.alike_job.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(sets)) => {
                let sections = sets.into_iter().map(|ids| Section { title: String::new(), hint: String::new(), named: Vec::new(), only_here: Vec::new(), ids, from: 0 }).collect();
                tag.set_sections(sections);
                tag.alike_job = None;
            }
            Some(Err(TryRecvError::Disconnected)) => tag.alike_job = None,
            _ => {}
        }
        tag.put_in_order(&self.library, ctx);
        // The sets being checked, and the one that was gone through on its person's page.
        if let Some(job) = &mut tag.check {
            for checked in job.poll() {
                tag.to_check.retain(|(id, _)| *id != checked.id);
                if !checked.doubts.is_empty() {
                    tag.to_check.push((checked.id, checked.doubts.len()));
                }
            }
        }
        if let Some(c) = self.person_check.as_ref().filter(|c| c.job.is_none()) {
            if let Some(entry) = tag.to_check.iter_mut().find(|(id, _)| *id == c.id) {
                entry.1 = c.doubts.len();
            }
        }
        if self.person_view.is_none() {
            tag.to_check.retain(|(_, n)| *n > 0);
        }
        if !ctx.wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z)) {
            self.tag_take_back(ctx);
        }
    }

    /// The best faces of a group, the best first (asked for once, when it comes into view).
    pub fn faces_of_group(&mut self, id: u32, ctx: &egui::Context) -> Rc<Vec<GroupFace>> {
        if let Some(faces) = self.tag.faces.get(&id) {
            return faces.clone();
        }
        let Some(faces) = self.tag.groups.as_ref().and_then(|g| self.library.group_faces(g, id)) else {
            // (The people are being changed: in a moment.)
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
            return Default::default();
        };
        let faces = Rc::new(faces);
        self.tag.faces.insert(id, faces.clone());
        faces
    }

    /// Tag, left: its places. While faces are dragged, the people to drop them on.
    pub fn tag_list(&mut self, ui: &mut egui::Ui) {
        freeze::step("tag list");
        if self.sharing.is_some() {
            ui.add_space(6.0);
            ui.label(egui::RichText::new("People and keywords come back here when sharing the library is done.").font(theme::font(12.0)).color(theme::TEXT));
            return;
        }
        if egui::DragAndDrop::has_payload_of_type::<DragFace>(ui.ctx()) {
            self.drop_list(ui);
            return;
        }
        let (named, unnamed, aside) = self.tag.counts;
        let to_check: usize = self.tag.to_check.iter().map(|c| c.1).sum();
        let (own, automatic, without) = self.tag.words.counts.as_ref().map_or((0, 0, 0), |(_, c)| (c.own.len(), c.automatic.len(), c.without));
        let now = self.person_view.is_none().then_some(self.tag.place);
        let mut go = None;
        let mut row = |ui: &mut egui::Ui, place: Place, text: &str, count: usize, hint: &str| {
            let count = if count == 0 && place == Place::ToCheck { String::new() } else { thousands(count) };
            if rooms::list_row(ui, text, &count, now == Some(place)).on_hover_text(hint).clicked() {
                go = Some(place);
            }
        };
        ui::section(ui, "People", true, "The people you have named", |ui| {
            row(ui, Place::People, "Everyone named", named, "The people you have named");
            row(ui, Place::ToCheck, "To check", to_check, "Faces that may be someone else's, in the sets of the people you named");
        });
        ui::section(ui, "Unnamed faces", true, "Faces found in the library's photos that have no name yet, the same person's together", |ui| {
            row(ui, Place::Unnamed, "To go through", unnamed, "Faces without a name");
            row(ui, Place::Aside, "Set aside", aside, "Strangers and others you don't want to name");
        });
        ui::section(ui, "Keywords ", true, "The words in the library", |ui| {
            row(ui, Place::Words, "Your words", own, "Keywords you gave: rename, join or remove them everywhere");
            row(ui, Place::Automatic, "Found automatically", automatic, "Words found by looking at the photos, apart from yours");
            row(ui, Place::Without, "Photos without any", without, "Photos you gave no keyword to");
        });
        if let Some(place) = go {
            // (Clicked while it is open: put in order afresh.)
            self.tag.go(place);
            self.person_view = None;
            if place == Place::ToCheck && self.tag.check.is_none() {
                self.tag.check = Some(self.library.check_everyone(ui.ctx()));
            }
        }
        self.found_undo(ui);
    }

    /// Undo for the faces last added with Find more.
    fn found_undo(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        if let Some((note, at)) = &self.regroup_note {
            if at.elapsed() < std::time::Duration::from_secs(30) {
                ui.label(egui::RichText::new(note).font(theme::font(11.5)).color(theme::TEAL));
            }
        }
        if self.regroup_undo && ui::button(ui, "Undo Find more", egui::vec2(0.0, 24.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text("Put the faces last added with Find more back where they were").clicked() {
            self.regroup_undo = false;
            self.change_people(ui.ctx(), people::People::undo_last_regroup, |app, back| {
                app.regroup_note = Some((format!("Put {} back where they were.", many(back, "face")), std::time::Instant::now()));
            });
        }
    }

    /// The named people, to drop faces on: those who look like the person on the page first.
    fn drop_list(&mut self, ui: &mut egui::Ui) {
        let Some(groups) = self.tag.groups.clone() else { return };
        let alike: Vec<String> = match (self.person_view, &self.person_view_data) {
            (Some(id), Some((_, i, data))) if *i == id => data.3.clone(),
            _ => Vec::new(),
        };
        let mut named: Vec<&Group> = groups.list.iter().filter(|g| g.name.is_some() && Some(g.id) != self.person_view).collect();
        named.sort_by_key(|g| (alike.iter().position(|n| Some(n) == g.name.as_ref()).unwrap_or(usize::MAX), std::cmp::Reverse(g.photos)));
        ui.label(egui::RichText::new("Drop on a person").font(theme::bold(12.5)).color(theme::TEXT_BRIGHT));
        ui.add_space(4.0);
        const ROW: f32 = 46.0;
        let pointer = ui.ctx().pointer_latest_pos();
        let released = ui.input(|i| i.pointer.any_released());
        let mut dropped = None;
        self.drop_hint = None;
        self.face_loads_left = 24;
        egui::ScrollArea::vertical().id_source("drop_people").auto_shrink([false, false]).show(ui, |ui| {
            let area = ui.clip_rect();
            if let Some(p) = pointer.filter(|p| area.contains(*p)) {
                let step = if p.y < area.top() + 36.0 { 9.0 } else if p.y > area.bottom() - 36.0 { -9.0 } else { 0.0 };
                if step != 0.0 {
                    ui.scroll_with_delta(egui::vec2(0.0, step));
                    ui.ctx().request_repaint();
                }
            }
            let (all, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW * named.len() as f32), egui::Sense::hover());
            for (i, g) in named.into_iter().enumerate() {
                let rect = egui::Rect::from_min_size(all.min + egui::vec2(0.0, i as f32 * ROW), egui::vec2(all.width(), ROW - 2.0));
                if !rect.intersects(area) {
                    continue;
                }
                let name = g.name.as_deref().unwrap_or_default();
                if pointer.is_some_and(|p| rect.contains(p) && area.contains(p)) {
                    self.drop_hint = Some(name.to_owned());
                    ui.painter().rect(rect, 5.0, theme::SELECTED, egui::Stroke::new(1.5_f32, theme::TEAL));
                    if released {
                        if let Some(drag) = egui::DragAndDrop::take_payload::<DragFace>(ui.ctx()) {
                            dropped = Some((drag.items.clone(), g.id));
                        }
                    }
                }
                let face = egui::Rect::from_center_size(egui::pos2(rect.left() + 24.0, rect.center().y), egui::Vec2::splat(36.0));
                let best = self.faces_of_group(g.id, ui.ctx());
                self.paint_face(ui, face, best.first(), false);
                let clip = ui.painter().with_clip_rect(rect.intersect(area));
                clip.text(egui::pos2(rect.left() + 50.0, rect.center().y), egui::Align2::LEFT_CENTER, name, theme::font(12.5), theme::TEXT);
                clip.text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, thousands(g.photos as usize), theme::font(11.0), theme::FADED);
            }
        });
        if let Some((items, to)) = dropped {
            self.change_people(ui.ctx(), move |p| ((), p.move_photos(&items, to)), |_, ()| {});
            self.person_selected.clear();
            self.maybe_selected.clear();
        }
    }

    pub fn tag_do(&mut self, ask: Ask, ctx: &egui::Context) {
        match ask {
            Ask::Open(id) => self.open_person(self.tag.opens(id)),
            Ask::ToCheck(id) => {
                self.open_person(id);
                self.person_show = PersonShow::Check;
            }
            Ask::Name(ids, name, next) => self.name_groups(ids, &name, next, ctx),
            Ask::Photos(ids) => {
                let mut photos: Vec<PathBuf> = ids.iter().flat_map(|id| self.library.photos_of(self.tag.opens(*id))).collect();
                if ids.len() > 1 {
                    let mut seen = HashSet::new();
                    photos.retain(|p| seen.insert(p.clone()));
                }
                let name = match ids.as_slice() {
                    [id] => self.tag.name_of(*id).unwrap_or("Unnamed").to_owned(),
                    _ => format!("{} picked in Tag", ids.len()),
                };
                self.filmstrip.show_results(photos, format!("People: {name}"));
                self.go_to(rooms::Room::Choose);
            }
            Ask::Aside(ids, aside) => self.set_aside_groups(ids, aside, ctx),
            Ask::Not(id) => {
                let Some(&(person, how)) = self.tag.like.get(&id) else { return };
                let faces: Later<Vec<(String, u8)>> = Default::default();
                let into = faces.clone();
                self.change_people(ctx, move |p| (*into.lock().unwrap() = Some(p.not_them(id, person)), Vec::new()), |_, ()| {});
                self.tag.like.remove(&id);
                let name = self.tag.group(person).and_then(|g| g.name.clone()).unwrap_or_default();
                self.tag.remember(format!("Not {name}: this group isn't suggested as {name} again."), Undo::Not { faces, person, group: id, how });
            }
            Ask::Remove(id, name) => {
                self.change_people(ctx, move |p| (p.remove_empty(id), Vec::new()), move |app, gone| {
                    if gone {
                        app.tag.off_the_page(&HashSet::from([id]));
                        app.tag.say(format!("Removed {name} from People."));
                    }
                });
            }
            Ask::Question(q) => {
                self.tag.question_text = match &q {
                    Question::Rename(word) => word.clone(),
                    Question::Join(words) => words.first().cloned().unwrap_or_default(),
                    _ => String::new(),
                };
                self.tag.question = Some(q);
                self.tag.focus = true;
            }
        }
    }

    /// Give these groups one name (a name somebody has already puts them with that person).
    fn name_groups(&mut self, ids: Vec<u32>, name: &str, next: Next, ctx: &egui::Context) {
        let name = settings::clean_name(name);
        if name.is_empty() || ids.is_empty() {
            return;
        }
        // (A name there already, typed in other capitals: as it is written there.)
        let name = self.tag.names.iter().find(|n| n.to_lowercase() == name.to_lowercase()).cloned().unwrap_or(name);
        let undo: Later<people::NamedGroups> = Default::default();
        let (into, all, called) = (undo.clone(), ids.clone(), name.clone());
        let named = ids.clone();
        self.change_people(
            ctx,
            move |p| {
                let done = p.name_groups(&all, &called);
                let (id, touched) = (done.id, done.touched.clone());
                *into.lock().unwrap() = Some(done);
                (id, touched)
            },
            move |app, to| named.iter().filter_map(|id| app.tag.done.get_mut(id).map(|d| d.to = to)).for_each(drop),
        );
        for id in &ids {
            let photos = self.tag.group(*id).map_or(0, |g| g.photos);
            self.tag.done.insert(*id, Done { name: name.clone(), photos, to: *id });
            self.tag.picked.remove(id);
        }
        let text = if ids.len() == 1 { format!("Named {name}.") } else { format!("{} groups named {name}.", ids.len()) };
        if !self.tag.names.contains(&name) {
            let at = self.tag.names.partition_point(|n| n.to_lowercase() < name.to_lowercase());
            self.tag.names.insert(at, name);
        }
        self.tag.remember(text, Undo::Names(undo, ids));
        self.tag.typing = None;
        self.tag.text.clear();
        self.tag.all_text.clear();
        self.tag.count();
        match next {
            Next::Stay => {}
            Next::At(i) => {
                if let Some(id) = self.tag.id_at(i) {
                    self.tag.type_name(id, i);
                }
            }
            Next::Set(s) => {
                if let Some(id) = self.tag.sections.get(s).and_then(|s| s.ids.first().copied()) {
                    self.tag.type_name(id, usize::MAX);
                }
            }
        }
    }

    fn set_aside_groups(&mut self, ids: Vec<u32>, aside: bool, ctx: &egui::Context) {
        let set: HashSet<u32> = ids.iter().copied().collect();
        let undo: Later<Vec<((String, u8), PathBuf)>> = Default::default();
        let (into, all) = (undo.clone(), set.clone());
        self.change_people(ctx, move |p| (*into.lock().unwrap() = Some(p.set_strangers(&all, aside)), Vec::new()), |_, ()| {});
        self.tag.moved.extend(ids.iter().map(|id| (*id, aside)));
        self.tag.off_the_page(&set);
        self.tag.count();
        let groups = many(ids.len(), "group");
        self.tag.remember(if aside { format!("Set aside {groups}.") } else { format!("Brought back {groups}.") }, Undo::Aside(undo, ids, aside));
    }

    /// Undo the last thing done in this room.
    pub fn tag_take_back(&mut self, ctx: &egui::Context) {
        if self.tag.words.job.is_some() && matches!(self.tag.undo.last(), Some((_, Undo::Words(_)))) {
            return;
        }
        let Some((text, undo)) = self.tag.undo.pop() else { return };
        match undo {
            Undo::Names(done, ids) => {
                self.change_people(ctx, move |p| ((), done.lock().unwrap().take().map(|d| p.undo_name_groups(d)).unwrap_or_default()), |_, ()| {});
                ids.iter().for_each(|id| drop(self.tag.done.remove(id)));
            }
            Undo::Aside(undo, ids, aside) => {
                self.change_people(ctx, move |p| (undo.lock().unwrap().take().map(|faces| p.strangers.set(faces, !aside)).map(drop), Vec::new()), |_, _| {});
                self.tag.moved.extend(ids.iter().map(|id| (*id, !aside)));
                self.tag.settle();
            }
            Undo::Not { faces, person, group, how } => {
                self.change_people(ctx, move |p| (faces.lock().unwrap().take().map(|f| p.undo_not_them(&f, person)), Vec::new()), |_, _| {});
                self.tag.like.insert(group, (person, how));
            }
            Undo::Words(undo) => {
                let job = self.library.undo_words(undo, &self.store, ctx);
                self.start_words(job, "Putting the words back".to_owned(), tag_words::After::Undo);
            }
        }
        self.tag.count();
        self.tag.say(format!("Undone: {text}"));
    }

    /// What was just done, with Undo, at the right end of a bar.
    pub fn tag_note(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some((text, _)) = self.tag.undo.last() {
                if ui::button(ui, "Undo", egui::vec2(0.0, 26.0), ui::Look::bordered(), theme::font(12.0), None).on_hover_text(format!("Take back: {text}\n{}", if cfg!(target_os = "macos") { "Cmd+Z" } else { "Ctrl+Z" })).clicked() {
                    self.tag_take_back(ui.ctx());
                }
            }
            if let Some((text, _)) = self.tag.note.as_ref().filter(|n| n.1.elapsed() < NOTE_STAYS) {
                ui.add(egui::Label::new(egui::RichText::new(text).font(theme::font(12.0)).color(theme::TEAL)).truncate(true)).on_hover_text(text);
            }
        });
    }

    /// A question before something that reaches further than what is on screen.
    fn tag_question(&mut self, ctx: &egui::Context) {
        let Some(question) = self.tag.question.take() else { return };
        let photos = |app: &App, words: &[String]| -> usize {
            let counts = app.tag.words.counts.as_ref().map(|c| &c.1);
            words.iter().map(|w| counts.and_then(|c| c.own.iter().chain(&c.automatic).find(|(x, _)| x == w)).map_or(0, |x| x.1)).sum()
        };
        let quoted = |words: &[String]| words.iter().map(|w| format!("\u{201c}{w}\u{201d}")).collect::<Vec<_>>().join(", ");
        let (title, text, yes, types) = match &question {
            Question::Aside(ids, which) => ("Set aside".to_owned(), format!("Set aside {} {which}? Nothing is deleted: they wait under Set aside, and you can bring them back.", many(ids.len(), "group")), format!("Set aside {}", thousands(ids.len())), false),
            Question::Rename(word) => (format!("Rename \u{201c}{word}\u{201d}"), format!("The word changes on {}. If you already use the new word, the two become one.", many(photos(self, std::slice::from_ref(word)), "photo")), "Rename".to_owned(), true),
            Question::Join(words) => ("Join words".to_owned(), format!("{} become one word on all their photos. Which word?", quoted(words)), "Join".to_owned(), true),
            Question::Remove(words) => ("Remove everywhere".to_owned(), format!("Take {} off every photo in the library? The photos themselves stay as they are.", quoted(words)), "Remove everywhere".to_owned(), false),
            Question::TakeOff(word) => ("Take off everywhere".to_owned(), format!("Take \u{201c}{word}\u{201d} off {}, for good? It isn't found on them again. This can't be undone.", many(photos(self, std::slice::from_ref(word)), "photo")), "Take off everywhere".to_owned(), false),
        };
        let (mut go, mut stop) = (false, ctx.input(|i| i.key_pressed(egui::Key::Escape)));
        egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.set_max_width(400.0);
            ui.add(egui::Label::new(egui::RichText::new(text).font(theme::font(13.0))).wrap(true));
            ui.add_space(8.0);
            if types {
                let field = ui.add(egui::TextEdit::singleline(&mut self.tag.question_text).desired_width(380.0));
                if std::mem::take(&mut self.tag.focus) {
                    field.request_focus();
                    // (All of it is selected, so that typing replaces it.)
                    let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
                    let end = egui::text::CCursor::new(self.tag.question_text.chars().count());
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
                    state.store(ui.ctx(), field.id);
                }
                go |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(8.0);
            }
            ui.horizontal(|ui| {
                go |= ui::button(ui, &yes, egui::vec2(0.0, 28.0), ui::Look::primary(), theme::bold(13.0), None).clicked();
                stop |= ui::button(ui, "Cancel", egui::vec2(0.0, 28.0), ui::Look::bordered(), theme::font(13.0), None).clicked();
            });
        });
        if go {
            let typed = std::mem::take(&mut self.tag.question_text);
            match question {
                Question::Aside(ids, _) => self.set_aside_groups(ids, true, ctx),
                Question::Rename(word) => self.change_words(vec![word], Some(typed), ctx),
                Question::Join(words) => self.change_words(words, Some(typed), ctx),
                Question::Remove(words) => self.change_words(words, None, ctx),
                Question::TakeOff(word) => self.take_off_everywhere(&word, ctx),
            }
        } else if !stop {
            self.tag.question = Some(question);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: u32, name: &str, photos: u32, days: u32, first: u32, last: u32) -> Group {
        let mut g = Group::default();
        (g.id, g.photos, g.days, g.first, g.last) = (id, photos, days, Some(first), Some(last));
        g.name = (!name.is_empty()).then(|| name.to_owned());
        g
    }

    fn list() -> Vec<Group> {
        let mut list = vec![
            group(1, "Ben", 5, 5, 20200101, 20260601),
            group(3, "anna", 7, 3, 20210101, 20250601),
            group(6, "Joanna", 1, 1, 20260101, 20260101),
            group(2, "", 9, 1, 20250601, 20250601),
            group(4, "", 2, 2, 20100101, 20260101),
            group(5, "", 30, 2, 20240105, 20240107),
        ];
        list[3].folders = vec![(0, 9)];
        list[4].folders = vec![(0, 1), (1, 1)];
        list[5].folders = vec![(1, 30)];
        list[0].folders = vec![(0, 2), (1, 3)];
        list[1].folders = vec![(0, 7)];
        list[4].with = vec![(3, 1)];
        (list[3].largest, list[4].largest, list[5].largest) = (0.3, 0.05, 0.01);
        list
    }

    fn order(sort: Sort, only: Only, find: &str, named: bool) -> Vec<u32> {
        let folders = [PathBuf::from("trips/coast"), PathBuf::from("home")];
        in_order(&list(), &folders, &only, find, sort, &HashMap::from([(4, (1, 0.7)), (2, (3, 0.5))]), |g| g.name.is_some() == named)
    }

    #[test]
    fn sorted_by_what_was_asked() {
        let all = Only::default;
        assert_eq!(order(Sort::MostPhotos, all(), "", true), [3, 1, 6], "only people with a name");
        assert_eq!(order(Sort::Name, all(), "", true), [3, 1, 6]);
        assert_eq!(order(Sort::MostPhotos, all(), "ann", true), [3, 6]);
        assert_eq!(order(Sort::MostDays, all(), "", false), [5, 4, 2], "as many days: most photos first");
        assert_eq!(order(Sort::SeenLast, all(), "", false), [4, 2, 5]);
        assert_eq!(order(Sort::SeenFirst, all(), "", false), [5, 2, 4]);
        assert_eq!(order(Sort::MostYears, all(), "", false), [4, 5, 2]);
        assert_eq!(order(Sort::MostLike, all(), "", false), [4, 2, 5]);
        assert_eq!(order(Sort::Largest, all(), "", false), [2, 4, 5]);
    }

    #[test]
    fn show_only_leaves_out_the_rest() {
        let some = |only: Only| order(Sort::MostPhotos, only, "", false);
        assert_eq!(some(Only { days: 2, ..Default::default() }), [5, 4]);
        assert_eq!(some(Only { photos: 5, ..Default::default() }), [5, 2]);
        assert_eq!(some(Only { share: 5, ..Default::default() }), [2, 4]);
        assert_eq!(some(Only { years: Some(Years::LastFrom(2025)), ..Default::default() }), [2, 4]);
        assert_eq!(some(Only { years: Some(Years::LastBefore(2025)), ..Default::default() }), [5]);
        assert_eq!(some(Only { years: Some(Years::FirstFrom(2025)), ..Default::default() }), [2]);
        assert_eq!(some(Only { folder: Some("trips".into()), ..Default::default() }), [2, 4], "folders inside it too");
        assert_eq!(some(Only { with: Some(3), ..Default::default() }), [4]);
    }

    #[test]
    fn arranged_under_headings() {
        let list = list();
        let all: HashMap<u32, &Group> = list.iter().map(|g| (g.id, g)).collect();
        let folders = [PathBuf::from("trips/coast"), PathBuf::from("home")];
        let parts = |a| arranged(a, vec![5, 2, 4], &all, &folders).into_iter().map(|s| (s.title, s.ids)).collect::<Vec<_>>();
        assert_eq!(parts(Arrange::Year), [("Last seen in 2026".into(), vec![4]), ("Last seen in 2025".into(), vec![2]), ("Last seen in 2024".into(), vec![5])]);
        assert_eq!(parts(Arrange::With), [("Often seen with anna".into(), vec![4]), ("Not seen with anyone you named".to_owned(), vec![5, 2])]);
        let by_folder = arranged(Arrange::Folder, vec![5, 2, 4], &all, &folders);
        assert_eq!((by_folder[0].title.as_str(), &by_folder[0].ids[..], &by_folder[0].only_here[..]), ("coast", &[2, 4][..], &[2][..]));
        assert_eq!(by_folder[0].named, ["anna", "Ben"], "those in most photos there first");
    }

    #[test]
    fn those_just_named_keep_their_place() {
        let mut tag = Tag::new(&settings::TAG_FIRST);
        tag.set_sections(vec![Section { title: String::new(), hint: String::new(), named: vec![], only_here: vec![], ids: vec![5, 2], from: 0 }, Section { title: String::new(), hint: String::new(), named: vec![], only_here: vec![], ids: vec![4, 7], from: 0 }]);
        assert_eq!((0..5).map(|i| tag.id_at(i)).collect::<Vec<_>>(), [Some(5), Some(2), Some(4), Some(7), None]);
        tag.done.insert(2, Done { name: "Ben".into(), photos: 9, to: 1 });
        assert_eq!((tag.next_unnamed(0), tag.opens(2), tag.opens(5), tag.name_of(2)), (Some(2), 1, 5, Some("Ben")));
        tag.off_the_page(&HashSet::from([5, 4]));
        assert_eq!((tag.id_at(0), tag.id_at(1), tag.shown()), (Some(2), Some(7), 2));
        tag.anchor = Some(0);
        tag.pick(1, egui::Modifiers::SHIFT, false);
        assert_eq!(tag.picked, HashSet::from([7]), "one with a name already isn't picked");
    }

    #[test]
    fn what_is_kept_comes_back() {
        let mut tag = Tag::new(&settings::TAG_FIRST);
        assert_eq!((tag.place, tag.sort, tag.people_sort, tag.view), (Place::People, Sort::MostDays, Sort::MostPhotos, View::Tiles));
        (tag.place, tag.sort, tag.view, tag.arrange, tag.only.days) = (Place::Without, Sort::Largest, View::One, Arrange::With, 3);
        let again = Tag::new(&tag.kept());
        assert_eq!((again.place, again.sort, again.view, again.arrange, again.only.days), (Place::Without, Sort::Largest, View::One, Arrange::With, 3));
        assert_eq!(Tag::new(&[1000.0; settings::TAG_KEPT]).size, TILE_MAX, "a damaged file does no harm");
    }

    #[test]
    fn names_that_fit_come_best_first() {
        let names: Vec<String> = ["Joanna", "Mary Ann", "Anna", "Ben"].map(String::from).to_vec();
        assert_eq!(fitting(&names, "ann", 6), ["Anna", "Mary Ann", "Joanna"]);
        assert!(fitting(&names, "ben", 6).is_empty(), "typed in full already");
        assert!(fitting(&names, "  ", 6).is_empty());
        assert_eq!((many(1_234_567, "photo"), many(1, "group")), ("1,234,567 photos".to_owned(), "1 group".to_owned()));
    }
}
