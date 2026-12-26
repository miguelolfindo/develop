//! An Auto look on several photos: which ones are left alone, what to do next, stopping and going
//! on, and what to say about it. The app opens the photos, works out the look and saves; nothing
//! here waits or reads a file.
//!
//! 1. Count the edited photos (`is_edited`, or `seems_edited` from their files alone). When there are any, ask with `already_edited` whether to skip them
//!    (chosen beforehand) or replace their edits, each time.
//! 2. `LookRun::begin`, then keep `text` in a file. Write the file again after every call that changes
//!    something: it is how a run goes on after the app was closed.
//! 3. For each `next`: read the photo's edit file as it is now, and ask `check` whether to go on. Work
//!    out the look, call `saving` with the edit file's text about to be saved or sent, and write the
//!    run's file before doing so. Then `done`, or `not_done` with the reason.
//! 4. When `next` has none left, show `ending`, and remove the file.
//!
//! When the app opens and the file is there: `saved_look_run`, `came_back`, then do what `go_on` says.
//! One run at a time.

use std::sync::{Arc, Mutex, MutexGuard};

use crate::dvlp;
use crate::phone::{read_edits, saved, starting_edits, EditFile, Settings};

const FORMAT: u64 = 1;
/// A run left alone longer than this asks before it goes on, in seconds: the person may have
/// forgotten about it.
const OLD: i64 = 2 * 24 * 3600;
/// The app was closed by a crash while on the same photo this often: that photo is left out.
const CRASHES: u32 = 2;

/// Whether someone edited the photo: it has settings other than those it opens with (`starting`), or
/// a saved version. Stars, keywords, people and Quick rating's checks don't count.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn is_edited(file: &EditFile, starting: &Settings) -> bool {
    if !file.versions.is_empty() {
        return true;
    }
    let Some(settings) = &file.settings else { return false };
    match (saved(settings), saved(starting)) {
        (Ok(mut a), Ok(b)) => {
            // No temperature: as shot, worked out when the photo opens.
            if a.values[0] == 0.0 {
                a.values[0] = b.values[0];
            }
            a != b || !settings.newer.is_empty()
        }
        // Not known: taken for edited, so that nothing is lost.
        _ => true,
    }
}

/// `is_edited` from the text of the edit file alone, to count photos that haven't been opened: what
/// temperature a raw opens with isn't known then. `picture`: as for `starting_edits`.
///
/// A photo with nothing changed but its temperature can't be told from an untouched one, and is not
/// counted. `LookRun::check` knows, and leaves it alone unless the person chose to replace. A file
/// that can't be read isn't counted either: it is never replaced, whatever the answer.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn seems_edited(edits: Option<String>, picture: bool) -> bool {
    let Some(mut file) = edits.and_then(|t| read_edits(t).ok()) else { return false };
    let Some(starting) = read_edits(starting_edits(0.0, picture)).ok().and_then(|f| f.settings) else { return false };
    if let Some(s) = &mut file.settings {
        match starting.values.get("temp") {
            Some(k) => s.values.insert("temp".into(), k.clone()),
            None => s.values.remove("temp"),
        };
    }
    is_edited(&file, &starting)
}

fn photos(n: u32) -> String {
    if n == 1 { "1 photo".into() } else { format!("{n} photos") }
}

/// What to ask before a look goes on several photos of which some are edited, and the two answers.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct AlreadyEdited {
    pub question: String,
    /// The answer chosen beforehand.
    pub skip: String,
    pub replace: String,
}

/// None when no photo is edited: nothing to ask.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn already_edited(edited: u32, all: u32) -> Option<AlreadyEdited> {
    let (question, skip, replace) = match (edited, all) {
        (0, _) => return None,
        (1, 1) => ("This photo is already edited.".to_owned(), "Leave it as it is", "Replace its edits"),
        (1, _) => (format!("1 of the {all} photos is already edited."), "Skip it", "Replace its edits"),
        (e, a) if e >= a => (format!("All {a} photos are already edited."), "Leave them as they are", "Replace their edits"),
        (e, a) => (format!("{e} of the {a} photos are already edited."), "Skip them", "Replace their edits"),
    };
    Some(AlreadyEdited { question, skip: skip.into(), replace: replace.into() })
}

/// What a finished (or stopped) run says, in one line.
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn look_run_line(look: String, done: u32, skipped: u32, not_done: u32) -> String {
    let mut line = format!("{look} is on {}", photos(done));
    if skipped > 0 {
        line += &format!(", {skipped} skipped");
    }
    if not_done > 0 {
        line += &format!(", {not_done} not done");
    }
    line + "."
}

/// A photo to put the look on.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct RunPhoto {
    pub path: String,
    /// The text of its edit file when the person chose; none when it has no file, or it wasn't read.
    pub edits: Option<String>,
}

/// What to do with the photo now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum RunStep {
    /// Work the look out and save it.
    PutOn,
    /// Leave the photo as it is and go on with `next`; it is counted already.
    Leave,
}

/// Whether to go on with a run found when the app opens.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum RunGoesOn {
    /// By itself.
    Yes,
    /// Only if the person says so; the question in words. `carry_on` or `stop` with their answer.
    Ask { question: String },
    /// It is over: show `ending`.
    No,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct RunCount {
    pub all: u32,
    pub done: u32,
    pub skipped: u32,
    pub not_done: u32,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct RunEnding {
    pub line: String,
    /// Photos left out, and why: a line for each photo that has a reason worth saying.
    pub reasons: Vec<RunReason>,
    /// Whether to offer `try_again` for those not done.
    pub again: bool,
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct RunReason {
    pub path: String,
    pub line: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Waiting,
    Done,
    Skipped,
    NotDone,
}

#[derive(Clone, Debug)]
struct One {
    path: String,
    /// The edit the person agreed to replace (see `mark`).
    was: String,
    /// The edit on its way, by its settings (see `settings_mark`); empty when none is. Kept when it
    /// failed: it may have arrived with only the answer lost.
    sent: String,
    how: How,
    why: String,
    crashes: u32,
}

#[derive(Clone, Debug, Default)]
struct State {
    library: String,
    look: String,
    strength: f32,
    looks_version: u32,
    replace: bool,
    /// When something last happened (seconds since 1970).
    at: i64,
    stopped: bool,
    /// The photo being worked on.
    on: Option<usize>,
    photos: Vec<One>,
}

/// One run.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct LookRun {
    state: Mutex<State>,
}

/// The run kept in a file; none when the text isn't one (nothing to go on with).
#[cfg_attr(feature = "phones", uniffi::export)]
pub fn saved_look_run(text: String) -> Option<Arc<LookRun>> {
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    if v["run"].as_u64() != Some(FORMAT) {
        return None;
    }
    let word = |v: &serde_json::Value| v.as_str().map(str::to_owned);
    let photos = v["photos"]
        .as_array()?
        .iter()
        .map(|p| {
            let how = match p["how"].as_str()? {
                "waiting" => How::Waiting,
                "done" => How::Done,
                "skipped" => How::Skipped,
                "not done" => How::NotDone,
                _ => return None,
            };
            Some(One { path: word(&p["path"])?, was: word(&p["was"])?, sent: word(&p["sent"]).unwrap_or_default(), how, why: word(&p["why"]).unwrap_or_default(), crashes: p["crashes"].as_u64().unwrap_or(0) as u32 })
        })
        .collect::<Option<Vec<_>>>()?;
    let on = v["on"].as_u64().map(|i| i as usize).filter(|i| photos.get(*i).is_some_and(|p| p.how == How::Waiting));
    Some(Arc::new(LookRun {
        state: Mutex::new(State {
            library: word(&v["library"])?,
            look: word(&v["look"])?,
            strength: v["strength"].as_f64()? as f32,
            looks_version: v["looks_version"].as_u64()? as u32,
            replace: v["replace"].as_bool()?,
            at: v["at"].as_i64()?,
            stopped: v["stopped"].as_bool()?,
            on,
            photos,
        }),
    }))
}

/// Tells one edit from another: a number made from its settings and versions, not its stars or words.
fn mark(edits: Option<&str>) -> String {
    let side = dvlp::parse_sidecar(edits.unwrap_or(""));
    let mut text = side.saved.as_ref().map(dvlp::saved_fields).unwrap_or_default();
    for v in &side.versions {
        text += &format!("\n{}\t{}\t{}", v.name, v.time, dvlp::saved_fields(&v.saved));
    }
    hashed(&text)
}

/// Tells one edit from another by the photo's own settings alone. Taking a phone's edit in, a server
/// or computer keeps those as they are, but adds versions. Empty when there are none.
fn settings_mark(edits: Option<&str>) -> String {
    dvlp::parse_sidecar(edits.unwrap_or("")).saved.map(|s| hashed(&dvlp::saved_fields(&s))).unwrap_or_default()
}

fn hashed(text: &str) -> String {
    // FNV-1a: the same everywhere, and in every version of the app.
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

impl State {
    fn count(&self) -> RunCount {
        let of = |how| self.photos.iter().filter(|p| p.how == how).count() as u32;
        RunCount { all: self.photos.len() as u32, done: of(How::Done), skipped: of(How::Skipped), not_done: of(How::NotDone) }
    }

    fn end(&mut self, path: &str, how: How, why: &str) {
        if let Some(i) = self.photos.iter().position(|p| p.path == path && p.how == How::Waiting) {
            (self.photos[i].how, self.photos[i].why) = (how, why.to_owned());
            if self.on == Some(i) {
                self.on = None;
            }
        }
    }
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl LookRun {
    /// `library`: whose photos, in the app's own words (a server, the phone's gallery). `look`: the
    /// look's name, shown to the person. `looks_version`: `auto_looks_version()`. `replace`: the
    /// answer to `already_edited`. `now`: seconds since 1970.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn begin(library: String, look: String, strength: f32, looks_version: u32, replace: bool, photos: Vec<RunPhoto>, now: i64) -> Arc<LookRun> {
        let mut seen = std::collections::HashSet::new();
        let photos = photos
            .into_iter()
            .filter(|p| seen.insert(p.path.clone()))
            .map(|p| One { was: mark(p.edits.as_deref()), path: p.path, sent: String::new(), how: How::Waiting, why: String::new(), crashes: 0 })
            .collect();
        Arc::new(LookRun { state: Mutex::new(State { library, look, strength, looks_version, replace, at: now, photos, ..Default::default() }) })
    }

    /// The run as text, for its file.
    pub fn text(&self) -> String {
        let st = self.lock();
        let photos: Vec<_> = st
            .photos
            .iter()
            .map(|p| {
                let how = match p.how {
                    How::Waiting => "waiting",
                    How::Done => "done",
                    How::Skipped => "skipped",
                    How::NotDone => "not done",
                };
                let mut v = serde_json::json!({ "path": p.path, "was": p.was, "how": how });
                if !p.sent.is_empty() {
                    v["sent"] = p.sent.clone().into();
                }
                if !p.why.is_empty() {
                    v["why"] = p.why.clone().into();
                }
                if p.crashes > 0 {
                    v["crashes"] = p.crashes.into();
                }
                v
            })
            .collect();
        serde_json::json!({
            "run": FORMAT, "library": st.library, "look": st.look, "strength": st.strength, "looks_version": st.looks_version,
            "replace": st.replace, "at": st.at, "stopped": st.stopped, "on": st.on, "photos": photos,
        })
        .to_string()
    }

    pub fn library(&self) -> String {
        self.lock().library.clone()
    }

    pub fn look(&self) -> String {
        self.lock().look.clone()
    }

    pub fn strength(&self) -> f32 {
        self.lock().strength
    }

    pub fn count(&self) -> RunCount {
        self.lock().count()
    }

    /// The photo to do now; none when there are none left or the run was stopped. Write the file
    /// before working on it: a crash is then known to be about this photo.
    pub fn next(&self, now: i64) -> Option<String> {
        let mut st = self.lock();
        st.at = now;
        st.on = if st.stopped { None } else { st.photos.iter().position(|p| p.how == How::Waiting) };
        st.on.map(|i| st.photos[i].path.clone())
    }

    /// Whether to put the look on a photo. `edits`: the text of its edit file, read again just now
    /// (none when it has none). `starting`: the settings it opens with. `unsaved`: it has changes on
    /// this phone that aren't saved.
    pub fn check(&self, path: String, edits: Option<String>, starting: &Settings, unsaved: bool) -> RunStep {
        let mut st = self.lock();
        let text = edits.as_deref().unwrap_or("");
        if unsaved {
            st.end(&path, How::Skipped, "It has changes you haven't saved.");
            return RunStep::Leave;
        }
        if dvlp::unreadable(text) {
            st.end(&path, How::NotDone, "Its edits are damaged, or from a newer version of Develop.");
            return RunStep::Leave;
        }
        // The look this run put on it, saved just before the app was closed or the answer was lost.
        let now = settings_mark(edits.as_deref());
        if !now.is_empty() && st.photos.iter().any(|p| p.path == path && p.sent == now) {
            st.end(&path, How::Done, "");
            return RunStep::Leave;
        }
        let file = if text.trim().is_empty() { Ok(EditFile::default()) } else { crate::phone::read_edits(text.to_owned()) };
        let edited = file.map_or(true, |f| is_edited(&f, starting));
        if edited && !st.replace {
            // No reason: it is what the person chose.
            st.end(&path, How::Skipped, "");
            return RunStep::Leave;
        }
        if edited && st.photos.iter().any(|p| p.path == path && p.was != mark(edits.as_deref())) {
            st.end(&path, How::Skipped, "It was edited after you started this.");
            return RunStep::Leave;
        }
        RunStep::PutOn
    }

    /// The look is worked out, and `edits` is the text of the edit file about to be saved or sent.
    /// Write the run's file before that: should the app be closed before `done`, `check` finds this
    /// edit on the photo and counts it as done.
    pub fn saving(&self, path: String, edits: String) {
        let mut st = self.lock();
        if let Some(p) = st.photos.iter_mut().find(|p| p.path == path && p.how == How::Waiting) {
            p.sent = settings_mark(Some(&edits));
        }
    }

    /// The photo's edit is saved: the server took it, or it waits on the phone to be sent.
    pub fn done(&self, path: String) {
        self.lock().end(&path, How::Done, "");
    }

    /// The look couldn't be put on. `why`: in words for the person ("The server doesn't answer.").
    pub fn not_done(&self, path: String, why: String) {
        self.lock().end(&path, How::NotDone, &why);
    }

    /// The person stopped the run. It stays stopped.
    pub fn stop(&self) {
        let mut st = self.lock();
        (st.stopped, st.on) = (true, None);
    }

    /// The app opened and found this run. `crashed`: the app was on the screen when it ended, or
    /// the system says it crashed (not: the system closed it in the background). A photo it
    /// crashed on twice is left out, and the rest goes on.
    pub fn came_back(&self, crashed: bool) {
        let mut st = self.lock();
        let Some(i) = st.on.take().filter(|_| crashed) else { return };
        st.photos[i].crashes += 1;
        if st.photos[i].crashes >= CRASHES {
            let path = st.photos[i].path.clone();
            st.end(&path, How::NotDone, "The app closed while working on it.");
        }
    }

    /// Whether to go on by itself, after `came_back`.
    pub fn go_on(&self, looks_version: u32, now: i64) -> RunGoesOn {
        let st = self.lock();
        let c = st.count();
        let left = c.all - c.done - c.skipped - c.not_done;
        if st.stopped || left == 0 {
            return RunGoesOn::No;
        }
        let far = format!("{} is on {} of {}.", st.look, c.done, photos(c.all));
        if st.looks_version != looks_version {
            return RunGoesOn::Ask { question: format!("{far} An update changed the Auto looks since then, so the other {left} may look different. Go on?") };
        }
        // (A clock set back says nothing about how long ago.)
        if now - st.at > OLD {
            return RunGoesOn::Ask { question: format!("{far} Go on with the other {left}?") };
        }
        RunGoesOn::Yes
    }

    /// The person said yes to `go_on`'s question.
    pub fn carry_on(&self, looks_version: u32, now: i64) {
        let mut st = self.lock();
        (st.looks_version, st.at) = (looks_version, now);
    }

    /// Do those not done once more: `next` has them again.
    pub fn try_again(&self) {
        let mut st = self.lock();
        st.stopped = false;
        for p in st.photos.iter_mut().filter(|p| p.how == How::NotDone) {
            (p.how, p.crashes) = (How::Waiting, 0);
            p.why.clear();
        }
    }

    /// What to say at the end, or after `stop`.
    pub fn ending(&self) -> RunEnding {
        let st = self.lock();
        let c = st.count();
        // Stopped: those never begun aren't done either.
        let left = c.all - c.done - c.skipped;
        let reasons = st.photos.iter().filter(|p| !p.why.is_empty()).map(|p| RunReason { path: p.path.clone(), line: p.why.clone() }).collect();
        RunEnding { line: look_run_line(st.look.clone(), c.done, c.skipped, left), reasons, again: c.not_done > 0 }
    }
}

impl LookRun {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::{save_on_phone, set_stars, write_edits};

    const K: f32 = 5200.0;

    fn starting() -> Settings {
        read_edits(starting_edits(K, false)).unwrap().settings.unwrap()
    }

    /// An edit file with this exposure.
    fn edit(exposure: &str) -> String {
        let mut file = read_edits(starting_edits(K, false)).unwrap();
        file.settings.as_mut().unwrap().values.insert("exposure".into(), exposure.into());
        write_edits(file).unwrap()
    }

    fn run(replace: bool, photos: &[(&str, Option<String>)]) -> Arc<LookRun> {
        LookRun::begin("server".into(), "Neutral".into(), 100.0, 1, replace, photos.iter().map(|(p, e)| RunPhoto { path: p.to_string(), edits: e.clone() }).collect(), 1000)
    }

    /// As after the app was closed: from its file.
    fn again(run: &LookRun) -> Arc<LookRun> {
        saved_look_run(run.text()).unwrap()
    }

    #[test]
    fn what_edited_means() {
        let file = |text: String| read_edits(text).unwrap();
        assert!(!is_edited(&EditFile::default(), &starting()));
        assert!(!is_edited(&file(starting_edits(K, false)), &starting()));
        assert!(!is_edited(&file(starting_edits(0.0, false)), &starting()), "as shot, whatever that is");
        assert!(!is_edited(&set_stars(file(starting_edits(K, false)), 4), &starting()), "stars are no edit");
        assert!(is_edited(&file(edit("0.5")), &starting()));
        // A version counts, even with the photo itself back at its start.
        assert!(is_edited(&save_on_phone(EditFile::default(), starting(), "Phone".into(), 5), &starting()));
    }

    #[test]
    fn edited_going_by_the_file_alone() {
        let starred = |text: String| write_edits(set_stars(read_edits(text).unwrap(), 4)).unwrap();
        let changed = |name: &str, value: &str, picture: bool| {
            let mut file = read_edits(starting_edits(if picture { 0.0 } else { K }, picture)).unwrap();
            assert!(file.settings.as_mut().unwrap().values.insert(name.into(), value.into()).is_some(), "{name}");
            write_edits(file).unwrap()
        };
        for picture in [false, true] {
            assert!(!seems_edited(None, picture));
            for kelvin in [0.0, K] {
                let untouched = starting_edits(kelvin, picture);
                assert!(!seems_edited(Some(untouched.clone()), picture), "untouched, with the camera's temperature");
                assert!(!seems_edited(Some(starred(untouched)), picture), "stars are no edit");
            }
            assert!(seems_edited(Some(changed("exposure", "0.5", picture)), picture));
            assert!(seems_edited(Some(changed("tint", "4", picture)), picture));
            assert!(seems_edited(Some(write_edits(save_on_phone(EditFile::default(), starting(), "Phone".into(), 5)).unwrap()), picture));
            assert!(!seems_edited(Some("Develop settings 99\nwhat\n".into()), picture));
        }
        // Only the temperature: not counted, and still left alone.
        let warmer = changed("temp", "7000", false);
        assert!(!seems_edited(Some(warmer.clone()), false));
        let r = run(false, &[("a", Some(warmer.clone()))]);
        assert_eq!(r.check("a".into(), Some(warmer), &starting(), false), RunStep::Leave);
    }

    #[test]
    fn edited_photos_are_skipped_or_replaced() {
        let edited = Some(edit("0.5"));
        let photos = [("a", None), ("b", edited.clone()), ("c", edited.clone())];
        let r = run(false, &photos);
        assert_eq!(r.next(1), Some("a".into()));
        assert_eq!(r.check("a".into(), None, &starting(), false), RunStep::PutOn);
        r.done("a".into());
        assert_eq!(r.next(1), Some("b".into()));
        assert_eq!(r.check("b".into(), edited.clone(), &starting(), false), RunStep::Leave);
        assert_eq!(r.next(1), Some("c".into()));
        assert_eq!(r.check("c".into(), edited.clone(), &starting(), false), RunStep::Leave);
        assert_eq!(r.next(1), None);
        assert_eq!(r.ending(), RunEnding { line: "Neutral is on 1 photo, 2 skipped.".into(), reasons: vec![], again: false });

        // Replace: only the edit that was there then.
        let r = run(true, &photos);
        assert_eq!(r.check("b".into(), edited, &starting(), false), RunStep::PutOn);
        assert_eq!(r.check("c".into(), Some(edit("0.7")), &starting(), false), RunStep::Leave);
        assert_eq!(r.check("a".into(), Some(edit("0.7")), &starting(), false), RunStep::Leave, "edited since");
        assert_eq!(r.count(), RunCount { all: 3, done: 0, skipped: 2, not_done: 0 });
        // Stars given since are no new edit.
        let r = run(true, &photos);
        let starred = write_edits(set_stars(read_edits(edit("0.5")).unwrap(), 5)).unwrap();
        assert_eq!(r.check("b".into(), Some(starred), &starting(), false), RunStep::PutOn);
    }

    #[test]
    fn nothing_is_written_over() {
        let r = run(true, &[("a", None), ("b", None)]);
        assert_eq!(r.check("a".into(), Some("Develop settings 99\nwhat\n".into()), &starting(), false), RunStep::Leave);
        assert_eq!(r.check("b".into(), None, &starting(), true), RunStep::Leave);
        assert_eq!(r.count(), RunCount { all: 2, done: 0, skipped: 1, not_done: 1 });
        assert_eq!(r.ending().reasons.len(), 2);
    }

    #[test]
    fn it_goes_on_after_the_app_was_closed() {
        let r = run(false, &[("a", None), ("b", None), ("c", None)]);
        r.next(1000);
        r.done("a".into());
        r.next(1000);
        // Closed by the system: any number of times.
        let mut r = again(&r);
        for _ in 0..4 {
            r.came_back(false);
            assert_eq!(r.go_on(1, 1100), RunGoesOn::Yes);
            assert_eq!(r.next(1100), Some("b".into()));
            r = again(&r);
        }
        // Crashed on it twice: the next one's turn.
        r.came_back(true);
        assert_eq!(r.next(1100), Some("b".into()));
        let r = again(&r);
        r.came_back(true);
        assert_eq!(r.next(1100), Some("c".into()));
        // Crashed between photos: no photo's fault.
        r.done("c".into());
        assert_eq!(r.next(1100), None);
        assert_eq!(r.go_on(1, 1100), RunGoesOn::No);
        let end = r.ending();
        assert_eq!((end.line.as_str(), end.again), ("Neutral is on 2 photos, 1 not done.", true));
        r.try_again();
        assert_eq!(again(&r).next(1200), Some("b".into()));
    }

    #[test]
    fn an_edit_that_arrived_is_done() {
        let old = edit("0.5");
        let look = edit("0.31");
        // As the server keeps it: with versions, and what was there before.
        let on_server = |before: &str| dvlp::with_phone_edit(before, &look, "Phone", 2000, "PC").unwrap();
        for (replace, was) in [(true, Some(old.clone())), (true, None), (false, None)] {
            let arrived = on_server(was.as_deref().unwrap_or(""));
            assert_ne!(mark(Some(&arrived)), mark(Some(&look)), "versions were added");
            let start = || {
                let r = run(replace, &[("a", was.clone()), ("b", None)]);
                r.next(1000);
                assert_eq!(r.check("a".into(), was.clone(), &starting(), false), RunStep::PutOn);
                r.saving("a".into(), look.clone());
                r
            };
            // Closed before `done`.
            let r = again(&start());
            r.came_back(false);
            assert_eq!(r.next(1100), Some("a".into()));
            assert_eq!(r.check("a".into(), Some(arrived.clone()), &starting(), false), RunStep::Leave);
            assert_eq!((r.count().done, r.count().skipped), (1, 0));
            assert_eq!(r.next(1100), Some("b".into()));
            // It arrived, but the answer didn't.
            let r = start();
            r.not_done("a".into(), "The server doesn't answer.".into());
            r.stop();
            let r = again(&r);
            r.try_again();
            assert_eq!(r.check("a".into(), Some(arrived.clone()), &starting(), false), RunStep::Leave);
            assert_eq!(r.count().done, 1);
            // It never arrived: the look goes on now.
            let r = again(&start());
            assert_eq!(r.check("a".into(), was.clone(), &starting(), false), RunStep::PutOn);
            // Someone else's edit in its place is still left alone.
            let r = again(&start());
            assert_eq!(r.check("a".into(), Some(edit("0.9")), &starting(), false), RunStep::Leave);
            assert_eq!((r.count().done, r.count().skipped), (0, 1));
        }
        // One photo's edit says nothing about another, and a file from before this is still read.
        let r = run(false, &[("a", None), ("b", None)]);
        assert!(!r.text().contains("sent"));
        r.saving("a".into(), look.clone());
        assert_eq!(r.check("b".into(), Some(look), &starting(), false), RunStep::Leave);
        assert_eq!((r.count().done, r.count().skipped), (0, 1));
    }

    #[test]
    fn when_it_asks_first() {
        let r = run(false, &[("a", None), ("b", None), ("c", None)]);
        r.next(1000);
        r.done("a".into());
        assert_eq!(r.go_on(1, 1000 + OLD + 1), RunGoesOn::Ask { question: "Neutral is on 1 of 3 photos. Go on with the other 2?".into() });
        assert!(matches!(r.go_on(2, 1000), RunGoesOn::Ask { .. }));
        r.carry_on(2, 5000);
        assert_eq!(r.go_on(2, 5000), RunGoesOn::Yes);
        // Stopped by the person: stays so.
        r.stop();
        let r = again(&r);
        assert_eq!((r.go_on(2, 5000), r.next(5000)), (RunGoesOn::No, None));
        assert_eq!(r.ending().line, "Neutral is on 1 photo, 2 not done.");
    }

    #[test]
    fn damaged_files_and_words() {
        for text in ["", "{}", "[]", "{\"run\":2,\"photos\":[]}", "{\"run\":1,\"photos\":[{\"path\":1}]}"] {
            assert!(saved_look_run(text.into()).is_none(), "{text}");
        }
        assert_eq!(already_edited(0, 5), None);
        assert_eq!(already_edited(1, 5).unwrap().question, "1 of the 5 photos is already edited.");
        assert_eq!(already_edited(3, 5).unwrap().question, "3 of the 5 photos are already edited.");
        assert_eq!(already_edited(5, 5).unwrap().question, "All 5 photos are already edited.");
        // The same photo twice is one photo.
        assert_eq!(run(false, &[("a", None), ("a", None)]).count().all, 1);
    }
}
