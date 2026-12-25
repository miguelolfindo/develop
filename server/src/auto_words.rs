//! Automatic keywords: words found by looking at the photos, for those who turned them on.
//!
//! They are kept here, apart from the keywords people give: nothing is written into the photos'
//! edit files. The words and the rules for them are the ones every Develop app has
//! (develop-engine's auto_words.rs). Who looks:
//!
//! - Computers running Develop first: they have looked at the photos of their library already, for
//!   searching by description, so they only have to say which words fit. They ask with
//!   `GET /v1/words?after=<path>`: `{on, list, own, unknown, photos: [{path, size, changed}], more}`: the
//!   photos not looked at yet (from that path on), and `own`, the words looked for when they aren't the built-in ones.
//!   They answer with `POST /v1/words`: `{list, found: [{path, size, changed, words: [[word, sure]]}]}`, and
//!   `{numbers: {word: [512 numbers]}}` for the `unknown` ones of someone's own words, which this
//!   machine can't work out.
//! - This machine itself, when no computer has said anything for a while.
//!
//! `POST /v1/words/refuse`, from phones and computers: `{refuse: {path: [words]}}`, words someone
//! took off a photo. They stay off it for good. Taking a keyword off a photo does the same for
//! the automatic word.
//!
//! What was found belongs to the photo's name, size and date, so it stays with a photo that is
//! moved to another folder. What someone took off is also kept for the photo's place in the
//! library, so it stays off when the file is written anew or copied there without its date.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use develop_engine::auto_words::{self, Word, NUMBERS};
use develop_engine::library::{Automatic, Photo, LIKELY, VERY_LIKELY};
use rusqlite::{params, Connection, OptionalExtension};

/// This machine looks itself when no computer has found words for this long.
const COMPUTERS_FIRST: Duration = Duration::from_secs(600);
/// (Shorter for trying it out.)
fn computers_first() -> Duration {
    static WAIT: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| std::env::var("DEVELOP_WORDS_WAIT").ok().and_then(|s| s.parse().ok()).map_or(COMPUTERS_FIRST, Duration::from_secs))
}
/// Photos named in one answer to a computer.
pub const MOST_ASKED: usize = 2000;
/// Photos that couldn't be opened are tried again after this long.
const TRY_AGAIN: Duration = Duration::from_secs(3600);
/// A list of someone's own holds at most this many words.
const MOST_WORDS: usize = 1000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    /// None: not asked yet.
    pub on: Option<bool>,
    /// Also the words that are only likely right.
    pub likely_too: bool,
    /// Someone's own list of words.
    pub own: Option<Vec<String>>,
}

impl Settings {
    pub fn read(v: &serde_json::Value) -> Settings {
        let own = v["auto_words_list"].as_array().map(|a| a.iter().filter_map(|w| w.as_str().map(str::to_owned)).collect::<Vec<_>>());
        Settings { on: v["auto_words"].as_bool(), likely_too: v["auto_words_likely"].as_bool().unwrap_or(false), own: own.filter(|o| !o.is_empty()) }
    }

    fn words(&self) -> Vec<String> {
        self.own.clone().unwrap_or_else(|| auto_words::BUILT_IN.iter().map(|w| w.to_string()).collect())
    }
}

/// What was found, in a file in the data folder.
struct WordFile {
    db: Connection,
}

const SEP: char = '\u{1f}';

impl WordFile {
    fn open(file: &Path) -> WordFile {
        let begin = |db: Connection| -> rusqlite::Result<WordFile> {
            db.busy_timeout(Duration::from_secs(10))?;
            db.execute_batch(
                "PRAGMA synchronous = NORMAL;
                 CREATE TABLE IF NOT EXISTS seen (id TEXT PRIMARY KEY, list TEXT NOT NULL DEFAULT '', words TEXT NOT NULL DEFAULT '', refused TEXT NOT NULL DEFAULT '') WITHOUT ROWID;",
            )?;
            db.query_row("SELECT count(*) FROM seen", [], |r| r.get::<_, i64>(0))?;
            Ok(WordFile { db })
        };
        let opened = Connection::open(file).and_then(begin).or_else(|e| {
            // Damaged: put aside, not deleted (it has what people took off), and begun again.
            println!("note: the automatic keywords' file can't be read ({e}); a new one is begun, and the old one kept beside it");
            let _ = std::fs::rename(file, file.with_extension("damaged"));
            Connection::open(file).and_then(begin)
        });
        opened.unwrap_or_else(|_| begin(Connection::open_in_memory().expect("a file in memory")).expect("a file in memory"))
    }

    /// The words found in a photo, and those taken off it.
    fn get(&self, id: &str) -> Option<(Vec<Automatic>, Vec<String>)> {
        let mut rows = self.db.prepare_cached("SELECT words, refused FROM seen WHERE id = ?").ok()?;
        let (words, refused): (String, String) = rows.query_row([id], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok()??;
        let words = words.split(SEP).filter_map(|w| w.rsplit_once('=')).map(|(w, s)| Automatic { word: w.to_owned(), sure: s.parse().unwrap_or(LIKELY) }).collect();
        Some((words, refused.split(SEP).filter(|w| !w.is_empty()).map(str::to_owned).collect()))
    }

    fn put(&mut self, list: &str, found: &[(String, Vec<Automatic>)]) -> rusqlite::Result<()> {
        let t = self.db.transaction()?;
        for (id, words) in found {
            let words = words.iter().map(|a| format!("{}={}", a.word, a.sure)).collect::<Vec<_>>().join(&SEP.to_string());
            t.prepare_cached("INSERT INTO seen (id, list, words) VALUES (?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET list = ?2, words = ?3")?.execute(params![id, list, words])?;
        }
        t.commit()
    }

    fn refuse(&mut self, id: &str, words: &[String]) -> rusqlite::Result<()> {
        let mut all = self.get(id).map(|k| k.1).unwrap_or_default();
        all.extend(words.iter().filter(|w| !w.contains(SEP)).cloned());
        all.sort();
        all.dedup();
        let all = all.join(&SEP.to_string());
        self.db.prepare_cached("INSERT INTO seen (id, refused) VALUES (?1, ?2) ON CONFLICT (id) DO UPDATE SET refused = ?2")?.execute(params![id, all])?;
        Ok(())
    }

    fn seen(&self, list: &str) -> HashSet<u64> {
        let read = || -> rusqlite::Result<HashSet<u64>> {
            let mut rows = self.db.prepare("SELECT id FROM seen WHERE list = ?")?;
            let mut rows = rows.query([list])?;
            let mut out = HashSet::new();
            while let Some(r) = rows.next()? {
                out.insert(short(r.get_ref(0)?.as_str().unwrap_or("")));
            }
            Ok(out)
        };
        read().unwrap_or_default()
    }

    /// Forget photos that are no longer there, once there are many (not what people took off).
    fn tidy(&mut self, there: &HashSet<u64>) {
        let mut act = || -> rusqlite::Result<()> {
            let all: i64 = self.db.query_row("SELECT count(*) FROM seen", [], |r| r.get(0))?;
            if all as usize <= there.len() + there.len() / 4 + 10_000 {
                return Ok(());
            }
            let gone: Vec<String> = {
                let mut rows = self.db.prepare("SELECT id FROM seen WHERE refused = ''")?;
                let ids = rows.query_map([], |r| r.get::<_, String>(0))?;
                ids.filter_map(|id| id.ok()).filter(|id| !there.contains(&short(id))).collect()
            };
            let t = self.db.transaction()?;
            for id in gone {
                t.prepare_cached("DELETE FROM seen WHERE id = ?")?.execute([id])?;
            }
            t.commit()
        };
        let _ = act();
    }
}

fn short(id: &str) -> u64 {
    id.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// What stands for a photo wherever it lies: its name, size and date (in seconds).
fn id_of(path: &str, p: &Photo) -> String {
    format!("{}|{}|t{}", crate::search::name_of(path), p.stamp.0, p.stamp.1 / 1000)
}

/// What stands for a place in the library (no photo's name has a slash).
fn id_of_place(path: &str) -> String {
    format!("/{path}")
}

/// What a computer found in a photo.
pub struct FoundThere {
    pub path: String,
    pub size: u64,
    /// In seconds.
    pub changed: u64,
    pub words: Vec<Automatic>,
}

pub struct AutoWords {
    data: PathBuf,
    settings: Mutex<Settings>,
    file: Mutex<WordFile>,
    /// The photos looked at with the present list.
    seen: Mutex<HashSet<u64>>,
    /// The numbers of someone's own words, as a computer worked them out.
    numbers: Mutex<HashMap<String, Vec<f32>>>,
    /// When a computer last found words, or this began waiting for one.
    helped: Mutex<Instant>,
    /// Whether a computer has since the server started.
    helped_ever: AtomicBool,
    /// Photos this machine couldn't open, and since when.
    skipped: Mutex<(HashSet<u64>, Instant)>,
    /// This machine is looking at a photo.
    pub looking: AtomicBool,
    /// What keeps this machine from looking.
    pub problem: Mutex<Option<String>>,
    /// How many photos wait, and when they were counted.
    counted: Mutex<Option<(usize, Instant)>>,
}

impl AutoWords {
    pub fn new(data: &Path) -> AutoWords {
        let settings = std::fs::read(data.join("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).map(|v| Settings::read(&v)).unwrap_or_default();
        let file = WordFile::open(&data.join("automatic-words.db"));
        let seen = file.seen(&auto_words::list_name(&settings.words()));
        let numbers = std::fs::read(data.join("own-words.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        AutoWords {
            data: data.to_owned(),
            settings: Mutex::new(settings),
            file: Mutex::new(file),
            seen: Mutex::new(seen),
            numbers: Mutex::new(numbers),
            helped: Mutex::new(Instant::now()),
            helped_ever: AtomicBool::new(false),
            skipped: Mutex::new((HashSet::new(), Instant::now())),
            looking: AtomicBool::new(false),
            problem: Mutex::new(None),
            counted: Mutex::new(None),
        }
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn on(&self) -> bool {
        self.settings.lock().unwrap().on == Some(true)
    }

    /// Other settings from now on. The caller has the list gone through again (`Search::apply_words`).
    pub fn set(&self, new: Settings) {
        let list = auto_words::list_name(&new.words());
        *self.settings.lock().unwrap() = new;
        *self.seen.lock().unwrap() = self.file.lock().unwrap().seen(&list);
        *self.helped.lock().unwrap() = Instant::now();
        *self.problem.lock().unwrap() = None;
        *self.counted.lock().unwrap() = None;
    }

    /// The words of a photo, as phones and computers are told.
    pub fn of(&self, path: &str, p: &Photo) -> Vec<Automatic> {
        let (on, likely_too) = { let s = self.settings.lock().unwrap(); (s.on == Some(true), s.likely_too) };
        if !on {
            return Vec::new();
        }
        let file = self.file.lock().unwrap();
        let Some((mut words, mut refused)) = file.get(&id_of(path, p)) else { return Vec::new() };
        if !words.is_empty() {
            refused.extend(file.get(&id_of_place(path)).unwrap_or_default().1);
        }
        words.retain(|a| (likely_too || a.sure >= VERY_LIKELY) && !refused.contains(&a.word));
        words
    }

    /// Take words off a photo for good.
    pub fn refuse(&self, path: &str, p: &Photo, words: &[String]) {
        let mut file = self.file.lock().unwrap();
        for id in [id_of(path, p), id_of_place(path)] {
            let _ = file.refuse(&id, words);
        }
    }

    fn waits(&self, path: &str, p: &Photo) -> bool {
        !self.seen.lock().unwrap().contains(&short(&id_of(path, p)))
    }

    /// The photos not looked at yet after this path, by path, and whether there are more.
    pub fn waiting<'a>(&self, photos: impl Iterator<Item = (&'a String, &'a Photo)>, after: &str) -> (Vec<(String, u64, u64)>, bool) {
        let seen = self.seen.lock().unwrap();
        let mut left: Vec<(&String, &Photo)> = photos.filter(|(k, p)| k.as_str() > after && !seen.contains(&short(&id_of(k, p)))).collect();
        let more = left.len() > MOST_ASKED;
        if more {
            left.select_nth_unstable_by(MOST_ASKED, |a, b| a.0.cmp(b.0));
            left.truncate(MOST_ASKED);
        }
        left.sort_by(|a, b| a.0.cmp(b.0));
        (left.into_iter().map(|(k, p)| (k.clone(), p.stamp.0, p.stamp.1 / 1000)).collect(), more)
    }

    /// The newest photos this machine could look at now.
    pub fn next<'a>(&self, photos: impl Iterator<Item = (&'a String, &'a Photo)>, most: usize) -> Vec<String> {
        let mut skipped = self.skipped.lock().unwrap();
        if skipped.1.elapsed() > TRY_AGAIN {
            *skipped = (HashSet::new(), Instant::now());
        }
        let seen = self.seen.lock().unwrap();
        let mut left: Vec<(&String, &Photo)> = photos.filter(|(k, p)| { let id = short(&id_of(k, p)); !seen.contains(&id) && !skipped.0.contains(&id) }).collect();
        if left.len() > most {
            left.select_nth_unstable_by(most, |a, b| b.1.taken.cmp(&a.1.taken));
            left.truncate(most);
        }
        left.sort_by(|a, b| b.1.taken.cmp(&a.1.taken));
        left.into_iter().map(|(k, _)| k.clone()).collect()
    }

    /// This machine can't open the photo: a computer may, or this machine another time.
    pub fn skip(&self, path: &str, p: &Photo) {
        self.skipped.lock().unwrap().0.insert(short(&id_of(path, p)));
    }

    /// This machine can open it now after all.
    pub fn unskip(&self, path: &str, p: &Photo) {
        self.skipped.lock().unwrap().0.remove(&short(&id_of(path, p)));
    }

    /// Whether it is this machine's turn: no computer has found words for a while.
    pub fn own_turn(&self) -> bool {
        self.on() && self.helped.lock().unwrap().elapsed() > computers_first()
    }

    /// The words this machine looks for; none while a computer still has to give some their numbers.
    pub fn words(&self) -> Option<(String, Vec<Word>)> {
        let settings = self.settings();
        let list = auto_words::list_name(&settings.words());
        let Some(own) = settings.own else { return Some((list, auto_words::built_in().to_vec())) };
        let numbers = self.numbers.lock().unwrap();
        let words = own.iter().map(|w| known_numbers(w, &numbers).map(|n| Word { text: w.clone(), numbers: n })).collect::<Option<_>>()?;
        Some((list, words))
    }

    /// What a computer is told, but for the photos.
    pub fn asked(&self) -> serde_json::Value {
        let settings = self.settings();
        if settings.on != Some(true) {
            return serde_json::json!({ "on": false });
        }
        let numbers = self.numbers.lock().unwrap();
        let unknown: Vec<&String> = settings.own.iter().flatten().filter(|w| known_numbers(w, &numbers).is_none()).collect();
        serde_json::json!({ "on": true, "list": auto_words::list_name(&settings.words()), "own": settings.own, "unknown": unknown })
    }

    /// A computer worked these out.
    pub fn take_numbers(&self, given: &serde_json::Value) {
        let own = self.settings().own.unwrap_or_default();
        let mut numbers = self.numbers.lock().unwrap();
        // (Only of the words looked for now, so the file never grows past them.)
        numbers.retain(|w, _| own.contains(w));
        for (word, n) in given.as_object().into_iter().flatten().filter(|(w, _)| own.contains(w)) {
            let n: Vec<f32> = n.as_array().into_iter().flatten().filter_map(|x| x.as_f64().map(|x| x as f32)).filter(|x| x.is_finite()).collect();
            if n.len() == NUMBERS {
                numbers.insert(word.clone(), auto_words::normalised(n));
            }
        }
        let _ = std::fs::write(self.data.join("own-words.json"), serde_json::to_vec(&*numbers).unwrap_or_default());
    }

    /// Words found with this list in photos that are in the library as they are here. False when
    /// that isn't the list any more.
    pub fn put(&self, list: &str, found: Vec<(&str, &Photo, Vec<Automatic>)>, by_computer: bool) -> bool {
        let settings = self.settings();
        let words: HashSet<String> = settings.words().into_iter().collect();
        if settings.on != Some(true) || list != auto_words::list_name(&settings.words()) {
            return false;
        }
        let rows: Vec<(String, Vec<Automatic>)> = found
            .into_iter()
            .map(|(path, p, mut all)| {
                all.retain(|a| words.contains(&a.word));
                all.truncate(auto_words::MOST);
                (id_of(path, p), all)
            })
            .collect();
        if by_computer && !rows.is_empty() {
            *self.helped.lock().unwrap() = Instant::now();
            self.helped_ever.store(true, Ordering::Relaxed);
        }
        if self.file.lock().unwrap().put(list, &rows).is_ok() {
            self.seen.lock().unwrap().extend(rows.iter().map(|r| short(&r.0)));
        }
        true
    }

    pub fn tidy<'a>(&self, photos: impl Iterator<Item = (&'a String, &'a Photo)>) {
        if self.on() {
            self.file.lock().unwrap().tidy(&photos.map(|(k, p)| short(&id_of(k, p))).collect());
        }
    }

    /// What the server's page shows. `photos`: gives the library's photos, to count.
    pub fn status(&self, count: &dyn Fn(&dyn Fn(&str, &Photo) -> bool) -> usize) -> serde_json::Value {
        let settings = self.settings();
        let mut waiting = None;
        if settings.on == Some(true) {
            let mut counted = self.counted.lock().unwrap();
            if counted.is_none_or(|c| c.1.elapsed() > Duration::from_secs(10)) {
                *counted = Some((count(&|k, p| self.waits(k, p)), Instant::now()));
            }
            waiting = counted.map(|c| c.0);
        }
        let by_computer = self.helped_ever.load(Ordering::Relaxed) && self.helped.lock().unwrap().elapsed() < Duration::from_secs(90);
        serde_json::json!({
            "on": settings.on, "likely_too": settings.likely_too, "own": settings.own, "waiting": waiting, "computer": by_computer,
            "looking": self.looking.load(Ordering::Relaxed), "problem": *self.problem.lock().unwrap(), "cannot": self.skipped.lock().unwrap().0.len(),
            "built_in": auto_words::BUILT_IN,
        })
    }
}

fn known_numbers(word: &str, numbers: &HashMap<String, Vec<f32>>) -> Option<Vec<f32>> {
    numbers.get(word).cloned().or_else(|| auto_words::built_in().iter().find(|w| w.text == word).map(|w| w.numbers.clone()))
}

/// A list as typed on the page; none for the built-in one.
pub fn own_list(text: &str) -> Option<Vec<String>> {
    let mut list = auto_words::read_list(text);
    list.retain(|w| !w.contains('='));
    list.truncate(MOST_WORDS);
    (!list.is_empty() && list != auto_words::BUILT_IN).then_some(list)
}

/// What a computer found, as it says it.
pub fn read_found(v: &serde_json::Value, place: &dyn Fn(&str) -> String) -> Vec<FoundThere> {
    let one = |r: &serde_json::Value| {
        let words = r["words"].as_array()?.iter().filter_map(|w| Some(Automatic { word: w[0].as_str()?.to_owned(), sure: (w[1].as_u64()? as u8).clamp(LIKELY, VERY_LIKELY) }));
        Some(FoundThere { path: place(r["path"].as_str()?), size: r["size"].as_u64()?, changed: r["changed"].as_u64()?, words: words.collect() })
    };
    v["found"].as_array().into_iter().flatten().filter_map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_taken_off_stays_off_a_photo_moved_or_written_anew() {
        let dir = std::env::temp_dir().join(format!("develop-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"auto_words":true}"#).unwrap();
        let photo = |size: u64, ms: u64| { let mut p = Photo::default(); p.stamp.0 = size; p.stamp.1 = ms; p };
        let found = || vec![Automatic { word: "sea".into(), sure: VERY_LIKELY }, Automatic { word: "dog".into(), sure: VERY_LIKELY }];
        let (old, anew) = (photo(5, 1000), photo(6, 9000));
        let list = auto_words::list_name(&Settings::default().words());
        let told = |w: &AutoWords, path: &str, p: &Photo| w.of(path, p).into_iter().map(|a| a.word).collect::<Vec<_>>();
        let w = AutoWords::new(&dir);
        assert!(w.put(&list, vec![("a/1.jpg", &old, found())], true));
        w.refuse("a/1.jpg", &old, &["sea".into()]);
        assert_eq!(told(&w, "a/1.jpg", &old), ["dog"]);
        // Written anew: looked at again, and the word stays off, also after a restart.
        assert!(w.waits("a/1.jpg", &anew));
        assert!(w.put(&list, vec![("a/1.jpg", &anew, found()), ("c/1.jpg", &photo(7, 0), found())], true));
        drop(w);
        let w = AutoWords::new(&dir);
        assert_eq!(told(&w, "a/1.jpg", &anew), ["dog"]);
        // Moved; and another photo of that name keeps its word.
        assert_eq!(told(&w, "b/1.jpg", &old), ["dog"]);
        assert_eq!(told(&w, "c/1.jpg", &photo(7, 0)).len(), 2);
        drop(w);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
