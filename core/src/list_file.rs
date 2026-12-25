//! The library list on the disk: a small database (SQLite) that is only a summary of the photos
//! and their edit files, and can always be made again from them. One photo is changed without
//! writing the rest, and a phone searches it without holding all of it in memory.
//!
//! Every change has a number, so whoever has a copy says how far it got and is given only what
//! came after: `page` on Develop server, `Page` and `ServerCopy` on the devices. The list only
//! travels from the server to them. A page is text:
//!
//! ```text
//! develop-list <tab> 1 <tab> at=<how far this goes> ...     see `Page`
//! +<a photo, as `Photo::line` writes it>
//! -<the place of a photo that is gone>
//! end
//! ```

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

use crate::library::{Automatic, Library, Photo, Photos, Place, Words, SEP};

pub type Result<T> = rusqlite::Result<T>;

/// The kind of file this version makes. Another kind is made again from the photos, but the one
/// before (up to 0.6.6, without automatic words) is carried on.
const KIND: i64 = 2;
const KIND_BEFORE: i64 = 1;
/// How long to wait for another Develop using the same file.
const WAIT: std::time::Duration = std::time::Duration::from_secs(10);
/// Photos that are gone are remembered, for copies that still have them, up to this many or as
/// many as there are photos. A copy that is further behind gets the whole list.
const GONE_KEPT: i64 = 20_000;

const COLUMNS: &str = "place, size, changed, beside, taken, rating, edited, raw, shot, camera, lens, keywords, people, automatic";

pub struct ListFile {
    db: Connection,
    file: Option<PathBuf>,
}

fn table(name: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {name} (place TEXT PRIMARY KEY, size INTEGER, changed INTEGER, beside INTEGER, taken TEXT, rating INTEGER,
         edited INTEGER, raw INTEGER, shot INTEGER, camera TEXT, lens TEXT, keywords TEXT, people TEXT, n INTEGER, automatic TEXT NOT NULL DEFAULT '') WITHOUT ROWID;"
    )
}

fn join(words: &[String]) -> String {
    words.join(&SEP.to_string())
}

fn split(words: &str) -> Vec<String> {
    words.split(SEP).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

fn photo(r: &Row) -> Result<(String, Photo)> {
    let text = |i: usize| r.get::<_, String>(i);
    let number = |i: usize| r.get::<_, i64>(i).map(|n| n as u64);
    let words = |i: usize| text(i).map(|w| split(&w));
    let photo = Photo {
        stamp: (number(1)?, number(2)?, number(3)?),
        taken: text(4)?,
        rating: number(5)? as u8,
        edited: r.get(6)?,
        raw: r.get(7)?,
        shot_read: r.get(8)?,
        camera: text(9)?,
        lens: text(10)?,
        keywords: words(11)?,
        people: words(12)?,
        automatic: Automatic::split(&text(13)?),
    };
    Ok((text(0)?, photo))
}

fn put(db: &Connection, table: &str, place: &str, p: &Photo, n: i64) -> Result<()> {
    db.prepare_cached(&format!("INSERT OR REPLACE INTO {table} ({COLUMNS}, n) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"))?.execute(params![
        place,
        p.stamp.0 as i64,
        p.stamp.1 as i64,
        p.stamp.2 as i64,
        p.taken,
        p.rating,
        p.edited,
        p.raw,
        p.shot_read,
        p.camera,
        p.lens,
        join(&p.keywords),
        join(&p.people),
        Automatic::join(&p.automatic),
        n
    ])?;
    Ok(())
}

fn note(db: &Connection, name: &str) -> Result<Option<String>> {
    db.prepare_cached("SELECT value FROM notes WHERE name = ?")?.query_row([name], |r| r.get(0)).optional()
}

fn set_note(db: &Connection, name: &str, value: &str) -> Result<()> {
    db.prepare_cached("INSERT OR REPLACE INTO notes (name, value) VALUES (?, ?)")?.execute([name, value])?;
    Ok(())
}

fn number(db: &Connection, name: &str) -> Result<i64> {
    Ok(note(db, name)?.and_then(|n| n.parse().ok()).unwrap_or(0))
}

impl ListFile {
    /// Open the list, or begin an empty one: also when the file is damaged or another version's,
    /// since it can be made again. When it can't be kept on the disk at all, it is kept in memory
    /// and is empty next time (`kept` says so).
    pub fn open(file: &Path) -> ListFile {
        let opened = Self::begin(Some(file)).or_else(|e| {
            // (Not when it is only busy or can't be reached just now: it may be in use.)
            let unusable = matches!(e, rusqlite::Error::InvalidQuery) || matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase));
            if !unusable {
                return Err(e);
            }
            Self::delete(file);
            Self::begin(Some(file))
        });
        opened.unwrap_or_else(|_| Self::in_memory())
    }

    pub fn in_memory() -> ListFile {
        Self::begin(None).expect("a list in memory")
    }

    /// Whether the list is on the disk.
    pub fn kept(&self) -> bool {
        self.file.is_some()
    }

    fn delete(file: &Path) {
        let _ = std::fs::remove_file(file);
        let mut journal = file.as_os_str().to_owned();
        journal.push("-journal");
        let _ = std::fs::remove_file(journal);
    }

    fn begin(file: Option<&Path>) -> Result<ListFile> {
        let db = match file {
            Some(f) => Connection::open(f)?,
            None => Connection::open_in_memory()?,
        };
        db.busy_timeout(WAIT)?;
        // (Losing the last moments to a power cut is fine: they are read again.)
        db.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA temp_store = MEMORY;")?;
        let kind: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if kind != KIND {
            if kind != 0 && kind != KIND_BEFORE {
                return Err(rusqlite::Error::InvalidQuery);
            }
            let more = if kind == KIND_BEFORE {
                "ALTER TABLE photos ADD COLUMN automatic TEXT NOT NULL DEFAULT ''; ALTER TABLE incoming ADD COLUMN automatic TEXT NOT NULL DEFAULT '';"
            } else {
                ""
            };
            db.execute_batch(&format!(
                "BEGIN IMMEDIATE; {} {} {more} CREATE INDEX IF NOT EXISTS photos_n ON photos (n);
                 CREATE TABLE IF NOT EXISTS gone (place TEXT PRIMARY KEY, n INTEGER) WITHOUT ROWID; CREATE INDEX IF NOT EXISTS gone_n ON gone (n);
                 CREATE TABLE IF NOT EXISTS mine (place TEXT PRIMARY KEY, rating INTEGER, edited INTEGER, keywords TEXT, people TEXT, sent INTEGER) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS refused (place TEXT, word TEXT, PRIMARY KEY (place, word)) WITHOUT ROWID;
                 CREATE TABLE IF NOT EXISTS notes (name TEXT PRIMARY KEY, value TEXT) WITHOUT ROWID;
                 INSERT OR IGNORE INTO notes VALUES ('id', lower(hex(randomblob(8))));
                 PRAGMA user_version = {KIND}; COMMIT;",
                table("photos"),
                table("incoming")
            ))?;
        }
        // One that is damaged is noticed here where it can be, and else when it is used.
        note(&db, "id")?;
        Ok(ListFile { db, file: file.map(Path::to_owned) })
    }

    /// Do something with the list. When it turns out to be damaged, an empty one takes its place
    /// and the error comes back: everything known is to be written again.
    fn with<T>(&mut self, act: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let done = act(&mut self.db);
        if let Err(e) = &done {
            if matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)) {
                if let Some(file) = self.file.clone() {
                    *self = Self::in_memory();
                    Self::delete(&file);
                    *self = Self::open(&file);
                }
            }
        }
        done
    }

    /// All of it, to have in memory.
    pub fn read<K: Place>(&mut self) -> Result<Library<K>> {
        self.with(|db| {
            let mut all = Vec::new();
            let mut rows = db.prepare(&format!("SELECT {COLUMNS} FROM photos"))?;
            let mut rows = rows.query([])?;
            while let Some(r) = rows.next()? {
                let (place, photo) = photo(r)?;
                all.push((K::from_text(&place), photo));
            }
            Ok(Library::of(all))
        })
    }

    /// Write what changed (`Library::changes`): each photo as it is now, or none when it is gone.
    pub fn write<K: Place>(&mut self, changes: &[(K, Option<Photo>)]) -> Result<()> {
        self.with(|db| {
            let t = db.transaction()?;
            let mut n = number(&t, "n")?;
            for (place, photo) in changes {
                let place = place.text();
                // (A name no line can hold: read again each time instead.)
                if place.contains(char::is_control) {
                    continue;
                }
                n += 1;
                match photo {
                    Some(p) => {
                        put(&t, "photos", &place, p, n)?;
                        t.prepare_cached("DELETE FROM gone WHERE place = ?")?.execute([&place])?;
                    }
                    None => {
                        if t.prepare_cached("DELETE FROM photos WHERE place = ?")?.execute([&place])? > 0 {
                            t.prepare_cached("INSERT OR REPLACE INTO gone VALUES (?, ?)")?.execute(params![place, n])?;
                        }
                    }
                }
            }
            let count = |table: &str| t.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0));
            let gone = count("gone")?;
            if gone > GONE_KEPT.max(count("photos")?) {
                let forgotten: i64 = t.query_row("SELECT n FROM gone ORDER BY n LIMIT 1 OFFSET ?", [gone / 2], |r| r.get(0))?;
                t.execute("DELETE FROM gone WHERE n <= ?", [forgotten])?;
                set_note(&t, "forgotten", &forgotten.to_string())?;
            }
            set_note(&t, "n", &n.to_string())?;
            t.commit()
        })
    }

    /// Something else about these photos changed that `page` says (an edit from a phone, say):
    /// they get a new number.
    pub fn renumber(&mut self, places: &[String]) -> Result<()> {
        if places.is_empty() {
            return Ok(());
        }
        self.with(|db| {
            let t = db.transaction()?;
            let mut n = number(&t, "n")?;
            for place in places {
                n += 1;
                t.prepare_cached("UPDATE photos SET n = ? WHERE place = ?")?.execute(params![n, place])?;
            }
            set_note(&t, "n", &n.to_string())?;
            t.commit()
        })
    }

    /// Something to remember with the list.
    pub fn note(&self, name: &str) -> Option<String> {
        note(&self.db, name).ok().flatten()
    }

    pub fn set_note(&mut self, name: &str, value: &str) -> Result<()> {
        self.with(|db| set_note(db, name, value))
    }

    /// What changed for a copy that got as far as `since` (`Page::at` of the last page it has;
    /// empty at first), `most` photos at a time. `view` stands for which photos are shown: when it
    /// is another than before, the whole list is given again. Nothing is said of photos that
    /// aren't shown, not even that they are gone. `automatic`: whoever asks knows automatic words
    /// (then `view` is another than without them).
    pub fn page(&mut self, since: &str, view: &str, most: usize, shown: &dyn Fn(&str) -> bool, newer: &dyn Fn(&str) -> Option<Words>, automatic: bool, updating: bool) -> Result<String> {
        self.with(|db| {
            // (All of it as it is at one moment.)
            let db = db.transaction()?;
            let id = note(&db, "id")?.unwrap_or_default();
            let (last, forgotten) = (number(&db, "n")?, number(&db, "forgotten")?);
            // How far, and where the list ended when this copy began: what was gone by then was
            // never given to it.
            let far = || -> Option<(i64, i64)> {
                let mut p = since.split('.');
                if (p.next()?, p.next()?) != (id.as_str(), view) {
                    return None;
                }
                let (n, began) = (p.next()?.parse::<i64>().ok()?, p.next()?.parse::<i64>().ok()?);
                (n.max(began) >= forgotten && n <= last && began <= last && n >= 0).then_some((n, began))
            }();
            let (n, began) = far.unwrap_or((0, last));
            let mut lines: Vec<(i64, Option<String>)> = Vec::new();
            let mut rows = db.prepare_cached(&format!("SELECT {COLUMNS}, n FROM photos WHERE n > ? ORDER BY n LIMIT ?"))?;
            let mut rows = rows.query(params![n, most as i64 + 1])?;
            while let Some(r) = rows.next()? {
                let (place, mut photo) = photo(r)?;
                let line = shown(&place).then(|| {
                    if let Some(w) = newer(&place) {
                        photo.set_words(w);
                    }
                    if !automatic {
                        photo.automatic.clear();
                    }
                    format!("+{}", photo.line(&place))
                });
                lines.push((r.get(14)?, line));
            }
            let mut gone = db.prepare_cached("SELECT place, n FROM gone WHERE n > ? ORDER BY n LIMIT ?")?;
            let mut gone = gone.query(params![n.max(began), most as i64 + 1])?;
            while let Some(r) = gone.next()? {
                let place: String = r.get(0)?;
                lines.push((r.get(1)?, shown(&place).then(|| format!("-{place}"))));
            }
            lines.sort_by_key(|l| l.0);
            let more = lines.len() > most;
            lines.truncate(most);
            let to = if more { lines.last().map_or(last, |l| l.0) } else { last };
            let mut out = format!("{PAGE}\tat={id}.{view}.{to}.{began}\tnow={}", crate::dvlp::now_seconds());
            if far.is_none() {
                out += "\tbegin=1";
            }
            if more {
                out += "\tmore=1";
            } else if !updating {
                out += &format!("\tphotos={}", db.query_row("SELECT count(*) FROM photos", [], |r| r.get::<_, i64>(0))?);
            }
            if updating {
                out += "\tupdating=1";
            }
            out.push('\n');
            for l in lines.into_iter().filter_map(|l| l.1) {
                out += &l;
                out.push('\n');
            }
            out += END;
            Ok(out)
        })
    }

    // ---- a device's copy of the server's list ----

    /// Take in a page of the server's list. A whole list is put aside until all of it is there, and
    /// only then takes the place of the one before.
    pub fn take(&mut self, page: &Page) -> Result<()> {
        self.with(|db| {
            let t = db.transaction()?;
            if page.begin {
                t.execute("DELETE FROM incoming", [])?;
                set_note(&t, "whole", "1")?;
            }
            let whole = note(&t, "whole")?.as_deref() == Some("1");
            let table = if whole { "incoming" } else { "photos" };
            let refused = refused(&t)?;
            for change in &page.changes {
                match change {
                    Change::Photo(place, p) => {
                        put(&t, table, place, &without(p, refused.get(place)), 0)?;
                        // The server has this device's edit now.
                        t.prepare_cached("DELETE FROM mine WHERE place = ? AND sent = 1")?.execute([place])?;
                    }
                    Change::Gone(place) => {
                        t.prepare_cached(&format!("DELETE FROM {table} WHERE place = ?"))?.execute([place])?;
                    }
                }
            }
            set_note(&t, "at", &page.at)?;
            if !page.more {
                if whole {
                    t.execute_batch("DELETE FROM photos; INSERT INTO photos SELECT * FROM incoming; DELETE FROM incoming;")?;
                    set_note(&t, "whole", "0")?;
                }
                set_note(&t, "current", &page.now.to_string())?;
                // Something went missing on the way after all: the whole list next time, but not
                // again and again.
                let have: i64 = t.query_row("SELECT count(*) FROM photos", [], |r| r.get(0))?;
                if !whole && page.photos.is_some_and(|n| n as i64 != have) && number(&t, "recounted")? + 24 * 3600 < page.now as i64 {
                    set_note(&t, "recounted", &page.now.to_string())?;
                    set_note(&t, "at", "")?;
                }
            }
            t.commit()
        })
    }

    /// This device's own edit of a photo on the server: what the photo says with it, until the
    /// server's list does.
    pub fn put_mine(&mut self, place: &str, w: &Words) -> Result<()> {
        self.with(|db| {
            db.prepare_cached("INSERT OR REPLACE INTO mine VALUES (?,?,?,?,?,0)")?.execute(params![place, w.rating, w.edited, join(&w.keywords), join(&w.people)])?;
            Ok(())
        })
    }

    /// The server took this device's edit of the photo.
    pub fn mine_sent(&mut self, place: &str) -> Result<()> {
        self.with(|db| db.execute("UPDATE mine SET sent = 1 WHERE place = ?", [place]).map(|_| ()))
    }

    /// The edits the server's list doesn't have yet.
    pub fn mine(&self) -> std::collections::HashMap<String, Words> {
        let read = || -> Result<_> {
            let mut rows = self.db.prepare_cached("SELECT place, rating, edited, keywords, people FROM mine")?;
            let all = rows.query_map([], |r| {
                Ok((r.get(0)?, Words { rating: r.get(1)?, edited: r.get(2)?, keywords: split(&r.get::<_, String>(3)?), people: split(&r.get::<_, String>(4)?) }))
            })?;
            all.collect()
        };
        read().unwrap_or_default()
    }

    /// Someone took an automatic word off a photo: it is gone here, and the server is to be told
    /// (see `refused`), which keeps it away for good.
    pub fn refuse(&mut self, place: &str, word: &str) -> Result<()> {
        self.with(|db| {
            let t = db.transaction()?;
            t.prepare_cached("INSERT OR IGNORE INTO refused VALUES (?, ?)")?.execute([place, word])?;
            let known: Option<String> = t.prepare_cached("SELECT automatic FROM photos WHERE place = ?")?.query_row([place], |r| r.get(0)).optional()?;
            if let Some(known) = known {
                let mut left = Automatic::split(&known);
                left.retain(|a| a.word != word);
                t.prepare_cached("UPDATE photos SET automatic = ? WHERE place = ?")?.execute([&Automatic::join(&left), place])?;
            }
            t.commit()
        })
    }

    /// The words taken off photos here that the server doesn't know of yet.
    pub fn refused(&self) -> std::collections::HashMap<String, Vec<String>> {
        refused(&self.db).unwrap_or_default()
    }

    /// The server knows of these.
    pub fn refused_sent(&mut self, sent: &std::collections::HashMap<String, Vec<String>>) -> Result<()> {
        self.with(|db| {
            let t = db.transaction()?;
            for (place, words) in sent {
                for word in words {
                    t.prepare_cached("DELETE FROM refused WHERE place = ? AND word = ?")?.execute([place, word])?;
                }
            }
            t.commit()
        })
    }

    pub fn get(&self, place: &str) -> Option<Photo> {
        let read = || self.db.prepare_cached(&format!("SELECT {COLUMNS} FROM photos WHERE place = ?"))?.query_row([place], photo);
        read().ok().map(|(_, p)| p)
    }

    /// The places beginning with `start`.
    pub fn beginning(&self, start: &str) -> Vec<String> {
        // (Text sorts by its bytes, so everything beginning with it lies together.)
        let read = || -> Result<Vec<String>> {
            let mut rows = self.db.prepare_cached("SELECT place FROM photos WHERE place >= ?1 AND substr(place, 1, length(?1)) = ?1 AND place < ?1 || char(1114111)")?;
            let all = rows.query_map([start], |r| r.get(0))?;
            all.collect()
        };
        read().unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.db.query_row("SELECT count(*) FROM photos", [], |r| r.get::<_, i64>(0)).unwrap_or(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Everything goes, from the disk too.
    pub fn clear(&mut self) -> Result<()> {
        self.with(|db| db.execute_batch("PRAGMA secure_delete = ON; DELETE FROM photos; DELETE FROM incoming; DELETE FROM gone; DELETE FROM mine; DELETE FROM refused; DELETE FROM notes WHERE name <> 'id'; VACUUM;"))
    }
}

fn refused(db: &Connection) -> Result<std::collections::HashMap<String, Vec<String>>> {
    let mut all: std::collections::HashMap<String, Vec<String>> = Default::default();
    let mut rows = db.prepare_cached("SELECT place, word FROM refused")?;
    let mut rows = rows.query([])?;
    while let Some(r) = rows.next()? {
        all.entry(r.get(0)?).or_default().push(r.get(1)?);
    }
    Ok(all)
}

/// The photo without these automatic words.
pub fn without(photo: &Photo, refused: Option<&Vec<String>>) -> Photo {
    let mut photo = photo.clone();
    if let Some(words) = refused {
        photo.automatic.retain(|a| !words.contains(&a.word));
    }
    photo
}

/// Searching the file itself, one photo in memory at a time.
impl Photos<String> for ListFile {
    fn each(&self, act: &mut dyn FnMut(&String, &Photo)) {
        let mut read = || -> Result<()> {
            let mut rows = self.db.prepare_cached(&format!("SELECT {COLUMNS} FROM photos"))?;
            let mut rows = rows.query([])?;
            while let Some(r) = rows.next()? {
                let (place, photo) = photo(r)?;
                act(&place, &photo);
            }
            Ok(())
        };
        let _ = read();
    }
}

const PAGE: &str = "develop-list\t1";
const END: &str = "end\n";

/// A photo that was added or changed, or is gone.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Photo(String, Photo),
    Gone(String),
}

/// A part of the server's list, as sent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// How far the copy is with this page: what to ask the next one with.
    pub at: String,
    /// The whole list begins here: what the copy has is not a part of it.
    pub begin: bool,
    /// There is another page to ask for now.
    pub more: bool,
    /// How many photos the copy has after this page; none when that isn't sure.
    pub photos: Option<u64>,
    /// The server's clock, in seconds since 1970.
    pub now: u64,
    /// The server is still looking through the library.
    pub updating: bool,
    pub changes: Vec<Change>,
}

impl Page {
    /// None when it isn't one, or not all of it arrived.
    pub fn read(text: &str) -> Option<Page> {
        let mut lines = text.strip_suffix(END)?.lines();
        let head = lines.next()?.strip_prefix(PAGE)?.strip_prefix('\t')?;
        let mut page = Page::default();
        for (name, value) in head.split('\t').filter_map(|f| f.split_once('=')) {
            match name {
                "at" => page.at = value.to_owned(),
                "begin" => page.begin = value == "1",
                "more" => page.more = value == "1",
                "photos" => page.photos = value.parse().ok(),
                "now" => page.now = value.parse().ok()?,
                "updating" => page.updating = value == "1",
                _ => {}
            }
        }
        page.changes = lines
            .filter_map(|l| match l.split_at_checked(1)? {
                ("+", l) => Photo::read_line(l).map(|(place, p)| Change::Photo(place, p)),
                ("-", place) => Some(Change::Gone(place.to_owned())),
                _ => None,
            })
            .collect();
        (!page.at.is_empty()).then_some(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Asked;

    fn photo(taken: &str, rating: u8, people: &[&str]) -> Photo {
        Photo { stamp: (5, 6, 7), taken: taken.into(), rating, edited: Some(true), raw: true, keywords: vec!["Café".into(), "red car".into()], people: people.iter().map(|p| p.to_string()).collect(), shot_read: true, camera: "SONY A".into(), lens: "50mm".into(), automatic: Vec::new() }
    }

    fn every(l: &ListFile) -> Vec<(String, u8)> {
        let mut v = Vec::new();
        l.each(&mut |k, p| v.push((k.clone(), p.rating)));
        v
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("develop-list-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn only_what_changed_is_written_and_it_comes_back() {
        let dir = folder("back");
        let file = dir.join("list.db");
        let mut library: Library<String> = Library::default();
        library.put("p/a.ARW".into(), photo("2026:01:01 10:00:00", 3, &["Ana"]));
        library.put("p/b.ARW".into(), Photo { edited: None, ..photo("", 0, &[]) });
        library.put("p/bad\tname.ARW".into(), photo("", 0, &[]));
        let mut l = ListFile::open(&file);
        l.write(&library.changes()).unwrap();
        assert!(library.changes().is_empty());
        library.put("p/b.ARW".into(), Photo { edited: None, ..photo("", 0, &[]) });
        assert!(library.changes().is_empty(), "the same as it was");
        drop(l);
        let mut l = ListFile::open(&file);
        assert!(l.kept());
        let back: Library<String> = l.read().unwrap();
        library.take(&"p/bad\tname.ARW".to_owned());
        assert_eq!(back.photos(), library.photos());
        let asked = Asked { words: "cafe ana".into(), ..Default::default() };
        assert_eq!(crate::library::find(&l, &asked, &Default::default(), &|_| true), library.find(&asked, &Default::default(), &|_| true));
        assert_eq!(l.beginning("p/a"), ["p/a.ARW"]);
        assert_eq!(l.beginning("p%").len(), 0);
        drop(l);

        // Damaged, cut short, or of another kind: an empty one, to be filled again.
        let good = std::fs::read(&file).unwrap();
        for bad in [b"not a list".repeat(1000), good[..good.len() / 2].to_vec(), Vec::new()] {
            std::fs::write(&file, &bad).unwrap();
            let mut l = ListFile::open(&file);
            let read = l.read::<String>();
            assert!(read.is_err() || read.unwrap().photos().is_empty());
            library.touch_all();
            let changes = library.changes();
            if l.write(&changes).is_err() {
                l.write(&changes).unwrap();
            }
            assert_eq!(ListFile::open(&file).len(), 2);
        }
        rusqlite::Connection::open(&file).unwrap().execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(ListFile::open(&file).is_empty());
        // Nowhere to keep it: it works, for as long as it is open.
        let mut l = ListFile::open(&dir.join("no/such/folder/list.db"));
        library.touch_all();
        l.write(&library.changes()).unwrap();
        assert_eq!((l.len(), l.kept()), (2, false));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_list_from_before_automatic_words_is_carried_on() {
        let dir = folder("before");
        let file = dir.join("list.db");
        // As 0.6.6 made it.
        let old = |name: &str| table(name).replace(", automatic TEXT NOT NULL DEFAULT ''", "");
        let db = Connection::open(&file).unwrap();
        db.execute_batch(&format!("{}{} CREATE TABLE gone (place TEXT PRIMARY KEY, n INTEGER) WITHOUT ROWID; CREATE TABLE mine (place TEXT PRIMARY KEY, rating INTEGER, edited INTEGER, keywords TEXT, people TEXT, sent INTEGER) WITHOUT ROWID; CREATE TABLE notes (name TEXT PRIMARY KEY, value TEXT) WITHOUT ROWID; INSERT INTO notes VALUES ('id', 'abc'), ('at', '1.2'); INSERT INTO photos VALUES ('p/a.ARW', 5, 6, 7, '2026:01:01 10:00:00', 3, 1, 1, 1, 'SONY A', '50mm', 'sea', 'Ana', 9); PRAGMA user_version = 1;", old("photos"), old("incoming"))).unwrap();
        drop(db);
        let mut l = ListFile::open(&file);
        let a = l.get("p/a.ARW").unwrap();
        assert_eq!((a.rating, a.keywords, a.automatic.len(), l.note("at").as_deref()), (3, vec!["sea".to_owned()], 0, Some("1.2")));
        // And a whole list still takes the place of the one before, column by column.
        let mut other = ListFile::in_memory();
        let words = vec![Automatic { word: "beach".into(), sure: 2 }];
        other.write(&[("p/b.ARW".to_owned(), Some(Photo { automatic: words.clone(), ..photo("2026:01:01 10:00:00", 1, &[]) }))]).unwrap();
        l.take(&Page::read(&other.page("", "v", 9, &|_| true, &|_| None, true, false).unwrap()).unwrap()).unwrap();
        assert!(l.get("p/a.ARW").is_none());
        assert_eq!((l.get("p/b.ARW").unwrap().automatic, l.get("p/b.ARW").unwrap().lens), (words, "50mm".to_owned()));
        // An app that doesn't know them isn't given them.
        let without = other.page("", "v", 9, &|_| true, &|_| None, false, false).unwrap();
        assert!(!without.contains("beach") && without.lines().nth(1).unwrap().split('\t').count() == 9);
        // One taken off stays off, also when the server's list still says it, until the server was told.
        l.refuse("p/b.ARW", "beach").unwrap();
        l.take(&Page::read(&other.page("", "v", 9, &|_| true, &|_| None, true, false).unwrap()).unwrap()).unwrap();
        assert!(l.get("p/b.ARW").unwrap().automatic.is_empty());
        let told = l.refused();
        assert_eq!(told["p/b.ARW"], ["beach"]);
        l.refused_sent(&told).unwrap();
        assert!(l.refused().is_empty());
        drop(l);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A server and a device, with nothing between them.
    struct Both {
        server: ListFile,
        device: ListFile,
        view: &'static str,
        hidden: &'static str,
        newer: std::collections::HashMap<String, Words>,
        most: usize,
    }

    impl Both {
        fn new() -> Both {
            Both { server: ListFile::in_memory(), device: ListFile::in_memory(), view: "v", hidden: "-", newer: Default::default(), most: 7 }
        }
        fn change(&mut self, photos: &[(String, Option<u8>)]) {
            let changes: Vec<_> = photos.iter().map(|(k, r)| (k.clone(), r.map(|r| photo("2026:01:01 10:00:00", r, &["Ana"])))).collect();
            self.server.write(&changes).unwrap();
        }
        fn next(&mut self) -> Page {
            let since = self.device.note("at").unwrap_or_default();
            let (hidden, newer) = (self.hidden, &self.newer);
            Page::read(&self.server.page(&since, self.view, self.most, &|p| !p.starts_with(hidden), &|p| newer.get(p).cloned(), true, false).unwrap()).unwrap()
        }
        /// Bring the device up to date. Returns how many changes were sent, and whether it was the
        /// whole list.
        fn sync(&mut self) -> (usize, bool) {
            let (mut sent, mut whole) = (0, false);
            loop {
                let page = self.next();
                sent += page.changes.len();
                whole |= page.begin;
                self.device.take(&page).unwrap();
                if !page.more {
                    return (sent, whole);
                }
            }
        }
        fn same(&self) -> bool {
            every(&self.server) == every(&self.device)
        }
    }

    fn name(i: usize) -> String {
        format!("p/{i:03}.ARW")
    }

    #[test]
    fn a_copy_gets_only_what_changed() {
        let mut b = Both::new();
        b.change(&(0..30).map(|i| (name(i), Some(1))).collect::<Vec<_>>());
        assert_eq!(b.sync(), (30, true));
        assert!(b.same());
        assert_eq!(b.sync(), (0, false));
        b.change(&[(name(3), Some(5)), (name(4), None), ("p/new.ARW".into(), Some(2)), ("p/never.ARW".into(), None)]);
        assert_eq!(b.sync(), (3, false));
        assert!(b.same());
        // Gone and back.
        b.change(&[(name(5), None)]);
        b.change(&[(name(5), Some(4))]);
        assert_eq!(b.sync(), (1, false));
        assert!(b.same());
        // An edit of a phone that isn't in the photo's file yet.
        b.newer.insert(name(6), Words { rating: 4, ..Default::default() });
        b.server.renumber(&[name(6)]).unwrap();
        assert_eq!(b.sync(), (1, false));
        assert_eq!(b.device.get(&name(6)).unwrap().rating, 4);
        // Another view: everything again, without what it hides.
        (b.view, b.hidden) = ("w", "p/01");
        assert!(b.sync().1);
        assert_eq!(every(&b.device).iter().filter(|p| p.0.starts_with("p/01")).count(), 0);
        // The server's list was made again.
        (b.view, b.hidden, b.server) = ("v", "-", ListFile::in_memory());
        b.change(&[(name(1), Some(1))]);
        assert_eq!(b.sync(), (1, true));
        assert!(b.same());
    }

    #[test]
    fn a_dropped_connection_never_leaves_half_a_list() {
        let mut b = Both::new();
        b.change(&(0..30).map(|i| (name(i), Some(1))).collect::<Vec<_>>());
        b.sync();
        // All of it is sent again, and stops part-way, twice; photos change meanwhile.
        b.view = "w";
        b.change(&(0..30).map(|i| (name(i), Some(2))).collect::<Vec<_>>());
        for i in 0..2 {
            let page = b.next();
            assert_eq!((page.begin, page.more), (i == 0, true));
            b.device.take(&page).unwrap();
            assert!(every(&b.device).len() == 30 && every(&b.device).iter().all(|p| p.1 == 1), "the one before, until the new one is all there");
        }
        b.change(&[(name(0), None), (name(29), None), (name(8), Some(3))]);
        // An answer that came through but wasn't noted is taken twice.
        let page = b.next();
        b.device.take(&page).unwrap();
        b.device.take(&page).unwrap();
        assert!(!b.sync().1, "it carries on where it was");
        assert!(b.same());
        // A page cut off anywhere is not a page.
        let text = b.server.page("", "v", 5, &|_| true, &|_| None, true, false).unwrap();
        for cut in 0..text.len() {
            assert_eq!(text.get(..cut).and_then(Page::read), None);
        }
    }

    #[test]
    fn a_copy_far_behind_or_incomplete_gets_the_whole_list() {
        let mut b = Both::new();
        b.most = 5000;
        b.change(&(0..30).map(|i| (name(i), Some(1))).collect::<Vec<_>>());
        b.sync();
        let many = |some: bool| (0..25_000).map(|i| (format!("q/{i}.jpg"), some.then_some(1))).collect::<Vec<_>>();
        b.change(&many(true));
        b.change(&many(false));
        let (sent, whole) = b.sync();
        assert!(whole && b.same(), "more is gone than is remembered");
        assert_eq!(sent, 30, "what was never there is not told about");
        assert!(!b.sync().1);
        // A photo got lost here: found out at the next change, and put right once a day at most.
        for whole in [true, false] {
            b.device.db.execute("DELETE FROM photos WHERE place = ?", [name(9)]).unwrap();
            b.change(&[(name(1), Some(3))]);
            b.sync();
            assert_eq!(b.sync().1, whole);
            assert_eq!(b.same(), whole);
        }
    }

    #[test]
    fn this_devices_own_edit_shows_until_the_server_has_it() {
        let mut b = Both::new();
        b.change(&[(name(1), Some(1))]);
        b.sync();
        let mine = Words { rating: 5, edited: true, keywords: vec!["kite".into()], people: vec![] };
        b.device.put_mine(&name(1), &mine).unwrap();
        b.change(&[(name(1), Some(2))]);
        b.sync();
        assert_eq!(b.device.mine()[&name(1)], mine, "not sent yet");
        b.device.mine_sent(&name(1)).unwrap();
        b.sync();
        assert_eq!(b.device.mine().len(), 1, "sent, but the list doesn't have it yet");
        b.change(&[(name(1), Some(5))]);
        b.sync();
        assert!(b.device.mine().is_empty());
        b.device.clear().unwrap();
        assert!(b.device.is_empty() && b.device.note("at").is_none());
        assert!(b.sync().1 && b.same());
    }
}
