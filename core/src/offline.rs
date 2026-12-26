//! Photos from Develop server a person keeps on a phone: which to ask the server for, what went
//! wrong and whether to go on, what to say about it, and when to look again. The app keeps the
//! files and does the talking; nothing here waits or reads a file.
//!
//! One pass over the photos still missing, one pass at a time:
//!
//! 1. `begin` with all of them;
//! 2. for each folder, list it on the server (`folder_failed` when that didn't work), then for each
//!    of its photos: `not_there`, `coming`, or fetch it (`arrived`, or `photo_failed`);
//! 3. when `wants_changes`, get `/v1/changes` (with the highest `since` and no wait: only how things
//!    are now);
//! 4. `end` says what to ask for with `/v1/want`, what to show, and when to begin again.
//!
//! What failed answers whether to go on with the rest. When it says no, go to `end` at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Why something couldn't be had.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum OfflineProblem {
    /// The server didn't answer.
    NoAnswer,
    /// The system stopped the call (the app was put to sleep, say). Says nothing about the server.
    Interrupted,
    /// The phone has too little storage left, or couldn't write the file.
    NoRoom,
    /// The server answered with something else than 200, and what it said (may be empty).
    Refused { code: u16, said: String },
}

/// What is wrong with one photo.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct OfflineTrouble {
    /// In words for the person.
    pub line: String,
    /// The server couldn't make its copy, so it isn't on its way.
    pub failed: bool,
}

/// What to do after a pass.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct OfflineNext {
    /// Photos to ask the server to prepare (`POST /v1/want`); often none. When that doesn't work
    /// there is nothing to tell: they are asked for again later.
    pub ask: Vec<String>,
    /// What holds up the rest, in words for the person; none when nothing does.
    pub line: Option<String>,
    /// The server is stuck and needs a person: offer to restart preparing photos.
    pub stuck: bool,
    /// Begin again after this long; none: not by itself, only with the app's next round while it is
    /// on screen, or when more photos are kept.
    pub again_ms: Option<u32>,
}

/// One missed answer means little on Wi-Fi: only when it goes on is it worth saying.
const TRIES: u32 = 3;
/// Whether the server answers is remembered for 8 seconds (`ServerPlace`), so sooner tells nothing.
const RETRY_MS: u32 = 9000;
const STILL_COMING_MS: u32 = 3000;
/// A photo is asked for again only after this long: an older server doesn't say which it gave up on.
const ASK_AGAIN_MS: u64 = 30_000;

#[derive(Default)]
struct State {
    /// Those on the server whose copies aren't made yet, in this pass.
    coming: Vec<String>,
    stopped: Option<OfflineProblem>,
    /// Something was refused in this pass that says nothing about one photo.
    refused: Option<String>,
    trouble: HashMap<String, OfflineTrouble>,
    asked: HashMap<String, u64>,
    /// How many passes in a row didn't work.
    tries: u32,
    line: Option<String>,
    stuck: bool,
}

/// Getting the photos kept offline from one server. Keep one for each server while the app runs.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
#[derive(Default)]
pub struct OfflineFetch {
    state: Mutex<State>,
}

fn said(code: u16, said: &str) -> String {
    match said.trim().trim_end_matches('.') {
        "" => format!("the server answered {code}"),
        s => s.to_owned(),
    }
}

fn couldnt_send(why: &str) -> String {
    format!("Your server couldn't send the rest: {why}. The app keeps trying.")
}

impl State {
    fn gone(&mut self, path: String) {
        self.trouble.insert(path, OfflineTrouble { line: "It's no longer on your server.".into(), failed: false });
    }

    /// Whether to go on, for what isn't about one photo alone.
    fn go_on(&mut self, why: OfflineProblem) -> bool {
        match why {
            // (Not paired any more: every other call ends the same way.)
            OfflineProblem::Refused { code, said: s } if code != 401 && code != 403 => {
                self.refused.get_or_insert(said(code, &s));
                true
            }
            why => {
                self.stopped = Some(why);
                false
            }
        }
    }
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl OfflineFetch {
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new() -> Arc<OfflineFetch> {
        Arc::default()
    }

    /// A pass begins. `missing`: the photos kept offline whose copies aren't here yet, by their
    /// paths on the server.
    pub fn begin(&self, missing: Vec<String>) {
        let mut st = self.lock();
        st.trouble.retain(|p, _| missing.contains(p));
        st.asked.retain(|p, _| missing.contains(p));
        (st.coming, st.stopped, st.refused) = (Vec::new(), None, None);
    }

    /// The photo is on the server and its copy isn't made yet: not `ready` in the folder's list, or
    /// `/v1/copy` answered 202.
    pub fn coming(&self, path: String) {
        self.lock().coming.push(path);
    }

    /// The photo isn't in its folder's list any more.
    pub fn not_there(&self, path: String) {
        self.lock().gone(path);
    }

    /// The photo is on the phone, all of it.
    pub fn arrived(&self, path: String) {
        self.lock().trouble.remove(&path);
    }

    /// A folder couldn't be listed; `photos` are those wanted from it. True: go on with the next
    /// folder. False: end the pass.
    pub fn folder_failed(&self, photos: Vec<String>, why: OfflineProblem) -> bool {
        let mut st = self.lock();
        if matches!(why, OfflineProblem::Refused { code: 404, .. }) {
            photos.into_iter().for_each(|p| st.gone(p));
            return true;
        }
        st.go_on(why)
    }

    /// A photo's copy (or what goes with it) couldn't be had. True: go on with the next photo.
    /// False: end the pass.
    pub fn photo_failed(&self, path: String, why: OfflineProblem) -> bool {
        let mut st = self.lock();
        match why {
            OfflineProblem::Refused { code: 404, .. } => st.gone(path),
            OfflineProblem::Refused { code: 500, said: s } => {
                let line = format!("Couldn't be prepared ({}).", said(500, &s));
                st.trouble.insert(path, OfflineTrouble { line, failed: true });
            }
            why => return st.go_on(why),
        }
        true
    }

    /// Whether `end` needs what `/v1/changes` says.
    pub fn wants_changes(&self) -> bool {
        let st = self.lock();
        st.stopped.is_none() && !st.coming.is_empty()
    }

    /// `/v1/changes` didn't work (other than 404, which an old server answers: give `end` none
    /// then). Go to `end` with none.
    pub fn changes_failed(&self, why: OfflineProblem) {
        self.lock().stopped = Some(why);
    }

    /// The pass is over. `changes`: what `/v1/changes` answered, as it came, or none.
    pub fn end(&self, changes: Option<String>) -> OfflineNext {
        self.end_at(changes, SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64))
    }

    /// What is wrong with photos, by path. Those not in it are fine or on their way.
    pub fn troubles(&self) -> HashMap<String, OfflineTrouble> {
        self.lock().trouble.clone()
    }
}

impl OfflineFetch {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn end_at(&self, changes: Option<String>, now: u64) -> OfflineNext {
        let mut guard = self.lock();
        let st = &mut *guard;
        let coming = std::mem::take(&mut st.coming);
        let mut ask = Vec::new();
        let again_ms = match st.stopped.take() {
            Some(OfflineProblem::Interrupted) => Some(STILL_COMING_MS),
            Some(OfflineProblem::NoRoom) => {
                (st.line, st.stuck) = (Some(couldnt_send("this phone is almost full")), false);
                None
            }
            Some(why) => {
                st.stuck = false;
                st.tries = st.tries.saturating_add(1);
                if st.tries < TRIES {
                    Some(RETRY_MS)
                } else {
                    st.line = Some(match why {
                        OfflineProblem::Refused { code, said: s } => couldnt_send(&said(code, &s)),
                        _ => "Your server isn't answering right now. The app keeps trying.".into(),
                    });
                    None
                }
            }
            None => {
                // (An old server without this knows nothing of any photo: all are asked for.)
                let v: serde_json::Value = changes.and_then(|c| serde_json::from_str(&c).ok()).unwrap_or_default();
                let list = |name: &str| v[name].as_array().cloned().unwrap_or_default();
                let failed: HashMap<String, String> = list("failed").iter().filter_map(|f| Some((f["path"].as_str()?.to_owned(), f["reason"].as_str().unwrap_or("").to_owned()))).collect();
                let known: Vec<serde_json::Value> = list("queue").iter().map(|q| q["path"].clone()).chain(list("ready")).collect();
                let mut rest = false;
                for path in coming {
                    if let Some(why) = failed.get(&path) {
                        let why = if why.trim().is_empty() { "no reason given" } else { why.trim().trim_end_matches('.') };
                        st.trouble.insert(path, OfflineTrouble { line: format!("Couldn't be prepared ({why})."), failed: true });
                        continue;
                    }
                    rest = true;
                    st.trouble.remove(&path);
                    let waited = st.asked.get(&path).is_none_or(|&t| now < t || now - t > ASK_AGAIN_MS);
                    if waited && !known.iter().any(|k| k.as_str() == Some(&path)) {
                        st.asked.insert(path.clone(), now);
                        ask.push(path);
                    }
                }
                let refused = st.refused.take();
                st.tries = if refused.is_some() { st.tries.saturating_add(1) } else { 0 };
                let flag = |name: &str| v[name].as_bool() == Some(true);
                st.stuck = rest && flag("stuck");
                let kept_on = st.tries < TRIES;
                st.line = match refused {
                    _ if st.stuck => None,
                    Some(why) if !kept_on => Some(couldnt_send(&why)),
                    _ if rest && flag("paused") => Some("Your server is paused. Resume it on its page.".into()),
                    _ if rest => Some("Your server is preparing the rest.".into()),
                    _ => None,
                };
                if rest { Some(STILL_COMING_MS) } else { (st.tries > 0 && kept_on).then_some(RETRY_MS) }
            }
        };
        OfflineNext { ask, line: st.line.clone(), stuck: st.stuck, again_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use OfflineProblem::*;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn refused(code: u16, said: &str) -> OfflineProblem {
        Refused { code, said: said.into() }
    }

    /// A pass in which all of these are still being made.
    fn pass(f: &OfflineFetch, coming: &[&str], changes: Option<&str>, now: u64) -> OfflineNext {
        f.begin(paths(coming));
        coming.iter().for_each(|p| f.coming(p.to_string()));
        assert_eq!(f.wants_changes(), !coming.is_empty());
        f.end_at(changes.map(str::to_owned), now)
    }

    const NOTHING: &str = r#"{"seq":5,"ready":[],"queue":[],"failed":[],"stuck":false,"paused":false}"#;

    #[test]
    fn asks_for_what_the_server_forgot_and_not_too_often() {
        let f = OfflineFetch::new();
        let queued = r#"{"queue":[{"path":"a/1.arw","ahead":0}],"failed":[{"path":"a/2.arw","reason":"damaged."}],"stuck":false,"paused":false}"#;
        let n = pass(&f, &["a/1.arw", "a/2.arw", "a/3.arw"], Some(queued), 1_000_000);
        assert_eq!(n, OfflineNext { ask: paths(&["a/3.arw"]), line: Some("Your server is preparing the rest.".into()), stuck: false, again_ms: Some(3000) });
        assert_eq!(f.troubles(), HashMap::from([("a/2.arw".into(), OfflineTrouble { line: "Couldn't be prepared (damaged).".into(), failed: true })]));
        // It was restarted: it knows of none. Those just asked for wait a while.
        assert_eq!(pass(&f, &["a/1.arw", "a/3.arw"], Some(NOTHING), 1_020_000).ask, paths(&["a/1.arw"]));
        assert!(f.troubles().is_empty());
        assert_eq!(pass(&f, &["a/1.arw", "a/3.arw"], Some(NOTHING), 1_031_000).ask, paths(&["a/3.arw"]));
        // An old server that can't say; and this device's clock was put back.
        assert_eq!(pass(&f, &["a/1.arw", "a/3.arw"], None, 5).ask, paths(&["a/1.arw", "a/3.arw"]));
        // All here.
        assert_eq!(pass(&f, &[], None, 6), OfflineNext::default());
    }

    #[test]
    fn stuck_paused_and_failed_are_told_apart() {
        let f = OfflineFetch::new();
        let n = pass(&f, &["a"], Some(r#"{"queue":[{"path":"a"}],"stuck":true,"paused":true}"#), 1);
        assert_eq!((n.stuck, n.line, n.again_ms), (true, None, Some(3000)));
        let n = pass(&f, &["a"], Some(r#"{"queue":[{"path":"a"}],"stuck":false,"paused":true}"#), 2);
        assert_eq!((n.stuck, n.line.as_deref()), (false, Some("Your server is paused. Resume it on its page.")));
        // Only failed ones left: nothing is coming, so nothing holds it up, stuck or not.
        let n = pass(&f, &["a"], Some(r#"{"failed":[{"path":"a","reason":""}],"stuck":true,"paused":true}"#), 3);
        assert_eq!(n, OfflineNext::default());
        assert!(f.troubles()["a"].failed);
    }

    #[test]
    fn one_missing_folder_or_bad_photo_doesnt_stop_the_rest() {
        let f = OfflineFetch::new();
        f.begin(paths(&["gone/1", "gone/2", "a/1", "a/2", "a/3", "a/4"]));
        assert!(f.folder_failed(paths(&["gone/1", "gone/2"]), refused(404, "no such folder")));
        assert!(f.photo_failed("a/1".into(), refused(500, "not a raw")));
        assert!(f.photo_failed("a/2".into(), refused(404, "")));
        f.not_there("a/3".into());
        f.arrived("a/4".into());
        assert!(!f.wants_changes());
        assert_eq!(f.end(None), OfflineNext::default());
        let t = f.troubles();
        assert_eq!((t.len(), t["gone/2"].line.as_str(), t["a/1"].line.as_str(), t["a/1"].failed), (5, "It's no longer on your server.", "Couldn't be prepared (not a raw).", true));
        // One that comes back is fine again.
        f.begin(paths(&["a/3"]));
        f.arrived("a/3".into());
        f.end(None);
        assert!(f.troubles().is_empty());
    }

    #[test]
    fn only_a_server_that_stays_away_is_worth_saying() {
        let f = OfflineFetch::new();
        let away = |why: OfflineProblem| {
            f.begin(paths(&["a/1"]));
            assert!(!f.folder_failed(paths(&["a/1"]), why));
            assert!(!f.wants_changes());
            f.end(None)
        };
        for _ in 0..2 {
            assert_eq!(away(NoAnswer), OfflineNext { again_ms: Some(9000), ..Default::default() });
            // The app was asleep: not one of the three.
            assert_eq!(away(Interrupted), OfflineNext { again_ms: Some(3000), ..Default::default() });
        }
        let n = away(NoAnswer);
        assert_eq!((n.line.as_deref(), n.again_ms), (Some("Your server isn't answering right now. The app keeps trying."), None));
        // It stays said until the server answers.
        assert_eq!(away(Interrupted).line, n.line);
        assert_eq!(away(NoAnswer).line, n.line);
        assert_eq!(pass(&f, &["a/1"], Some(NOTHING), 1).line.as_deref(), Some("Your server is preparing the rest."));
        assert_eq!(away(NoAnswer).again_ms, Some(9000), "counted anew");
        // Between listing and asking what changed.
        f.begin(paths(&["a/1"]));
        f.coming("a/1".into());
        f.changes_failed(NoAnswer);
        assert_eq!(f.end(None).ask, paths(&[]));
    }

    #[test]
    fn refusals_and_a_full_phone() {
        let f = OfflineFetch::new();
        // Each time one folder answers something odd, the other goes on.
        let odd = || {
            f.begin(paths(&["a/1", "b/1"]));
            assert!(f.folder_failed(paths(&["a/1"]), refused(503, "busy.")));
            f.arrived("b/1".into());
            f.end(None)
        };
        assert_eq!((odd().again_ms, odd().line), (Some(9000), None));
        assert_eq!(odd(), OfflineNext { line: Some("Your server couldn't send the rest: busy. The app keeps trying.".into()), ..Default::default() });
        // Not paired any more: no use going on.
        f.begin(paths(&["a/1"]));
        assert!(!f.photo_failed("a/1".into(), refused(401, "")));
        assert_eq!(f.end(None).line.as_deref(), Some("Your server couldn't send the rest: the server answered 401. The app keeps trying."));
        // Said at once: waiting doesn't make room.
        let f = OfflineFetch::new();
        f.begin(paths(&["a/1"]));
        assert!(!f.photo_failed("a/1".into(), NoRoom));
        assert_eq!(f.end(None), OfflineNext { line: Some("Your server couldn't send the rest: this phone is almost full. The app keeps trying.".into()), ..Default::default() });
    }
}
