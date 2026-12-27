//! Edits waiting for Develop server: made on a phone while the server couldn't be reached, kept on
//! the phone, and put together with the photo's edits there once it can. The app does the talking;
//! what is kept, what is sent and what is said about it is decided here.
//!
//! These are the only copy of someone's work, so each is a file of its own, written whole before
//! the one it replaces goes, and one that can't be read is left where it is.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use crate::phone::{merge_offline_edit, read_edits, write_edits, EditFile, EditsError, OfflineMerge};

/// The edit couldn't be kept on this device. It isn't safe: tell the person, and keep the photo open.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Error))]
pub enum WaitingError {
    NotKept,
}

impl std::fmt::Display for WaitingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Your edit can't be kept on this device. Is its storage full?")
    }
}

impl std::error::Error for WaitingError {}

/// A photo with an edit the server doesn't have yet.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct WaitingEdit {
    /// The photo's path on the server.
    pub path: String,
    /// Why it couldn't be sent, in words for the person; none while it only waits for the server.
    pub trouble: Option<String>,
}

/// What to send to the server for a waiting edit.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Record))]
pub struct EditToSend {
    /// The photo's edit file as it should be on the server now, and here too.
    pub text: String,
    /// False when the server has exactly this already: nothing to send, only call `sent`.
    pub save: bool,
    /// See `OfflineMerge`.
    pub aside: Option<String>,
    /// Which sending this is, for `sent`.
    pub number: u64,
}

/// Why the server didn't take an edit. (That it didn't answer is none of these: just try later.)
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "phones", derive(uniffi::Enum))]
pub enum Refused {
    /// It answered 404: the photo is gone, or in a folder this device may no longer see.
    Gone,
    /// It answered 409, or gave an edit file that can't be read here.
    Unreadable,
    /// Anything else, with what it said.
    Other { said: String },
}

struct Item {
    file: PathBuf,
    path: String,
    /// The photo's edit file as the server had it when the edit was made; none when not known.
    base: Option<String>,
    edits: String,
    /// What `to_send` gave and `sent` hasn't answered yet, oldest first.
    sending: Vec<Sending>,
    trouble: Option<String>,
    /// When the server last refused it.
    refused: Option<SystemTime>,
}

struct Sending {
    number: u64,
    /// The edits as they were then.
    edits: String,
    /// What the server was to be given for them.
    text: String,
}

/// The edits waiting for one server.
#[cfg_attr(feature = "phones", derive(uniffi::Object))]
pub struct WaitingEdits {
    folder: PathBuf,
    items: Mutex<Vec<Item>>,
    /// The edit files of photos as the server last had them, by path.
    there: Mutex<HashMap<String, String>>,
    /// Of the last sending. Never used twice, so a late answer can't be taken for a newer one's.
    last_number: AtomicU64,
}

const KIND: &str = "Develop waiting edit 1";
const ENDING: &str = "waiting";
/// One the server refused is tried again after this long.
const REFUSED_FOR: Duration = Duration::from_secs(600);
/// Sendings kept in mind for a photo: more never got an answer.
const MOST_SENDINGS: usize = 8;

/// `base`, or an edit file with nothing in it, with the settings of `starting`.
fn with_settings_of(base: Option<String>, starting: &str) -> Result<String, EditsError> {
    let base = base.map_or(Ok(EditFile::default()), read_edits)?;
    write_edits(EditFile { settings: read_edits(starting.to_owned())?.settings, ..base })
}

impl Item {
    /// A first line with the photo and how long each part is, so half a file is never taken for a
    /// whole one; then what the server had, then the edits.
    fn write(&self) -> std::io::Result<()> {
        let base = self.base.as_deref();
        let has = base.map_or("-".to_owned(), |b| b.len().to_string());
        let text = format!("{KIND}\t{has}\t{}\t{}\n{}{}", self.edits.len(), self.path, base.unwrap_or(""), self.edits);
        let part = self.file.with_extension("part");
        let mut f = std::fs::File::create(&part)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&part, &self.file)
    }

    fn read(file: PathBuf) -> Option<Item> {
        let text = std::fs::read_to_string(&file).ok()?;
        let (first, rest) = text.split_once('\n')?;
        let mut parts = first.splitn(4, '\t');
        let (kind, has, len, path) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        let base = if has == "-" { None } else { Some(has.parse::<usize>().ok()?) };
        let at = base.unwrap_or(0);
        if kind != KIND || rest.len() != at.checked_add(len.parse().ok()?)? {
            return None;
        }
        let edits = rest.get(at..)?.to_owned();
        let base = base.and_then(|n| rest.get(..n)).map(str::to_owned);
        Some(Item { path: path.to_owned(), base, edits, sending: Vec::new(), trouble: None, refused: None, file })
    }
}

impl WaitingEdits {
    fn items(&self) -> MutexGuard<'_, Vec<Item>> {
        self.items.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn there(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.there.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A file name nothing has yet, the unreadable ones included.
    fn free(&self) -> PathBuf {
        (1u64..).map(|n| self.folder.join(format!("{n}.{ENDING}"))).find(|f| !f.exists()).expect("there is always a next number")
    }
}

#[cfg_attr(feature = "phones", uniffi::export)]
impl WaitingEdits {
    /// `folder`: where they are kept, in the app's own storage, only for this and one for each
    /// server. It is made when needed. Don't put it where the system clears files by itself.
    #[cfg_attr(feature = "phones", uniffi::constructor)]
    pub fn new(folder: String) -> Arc<WaitingEdits> {
        let folder = Path::new(&folder).to_owned();
        let files = std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path());
        let mut items: Vec<Item> = files.filter(|f| f.extension().is_some_and(|e| e == ENDING)).filter_map(Item::read).collect();
        items.sort_by(|a, b| a.path.cmp(&b.path));
        Arc::new(WaitingEdits { folder, items: Mutex::new(items), there: Mutex::default(), last_number: AtomicU64::new(0) })
    }

    /// The photo's edit file is this on the server: it just gave it, or just took it. Call it each
    /// time, for every photo that is opened or saved: an edit that has to wait was made on it.
    pub fn server_has(&self, path: String, edits: String) {
        self.there().insert(path, edits);
    }

    /// What `server_has` last said since the app started; none when it said nothing.
    pub fn server_had(&self, path: String) -> Option<String> {
        self.there().get(&path).cloned()
    }

    /// Keep an edit until the server can be reached. `base`: the photo's edit file the edit was
    /// made on, for an app that has it (of a photo kept offline, say); with none, what `server_has`
    /// last said counts. Never a guess: none is better. It counts only for the first edit that
    /// waits. Kept for good when this returns.
    pub fn put(&self, path: String, base: Option<String>, edits: String) -> Result<(), WaitingError> {
        let base = base.or_else(|| self.server_had(path.clone()));
        let mut items = self.items();
        std::fs::create_dir_all(&self.folder).map_err(|_| WaitingError::NotKept)?;
        match items.iter_mut().find(|i| i.path == path) {
            Some(i) => {
                let before = std::mem::replace(&mut i.edits, edits);
                if i.write().is_err() {
                    i.edits = before;
                    return Err(WaitingError::NotKept);
                }
                // Someone just saved it: worth trying at once.
                i.refused = None;
            }
            None => {
                let new = Item { file: self.free(), path, base, edits, sending: Vec::new(), trouble: None, refused: None };
                new.write().map_err(|_| WaitingError::NotKept)?;
                items.push(new);
            }
        }
        Ok(())
    }

    /// The photo's edit file as it waits here, which goes before the server's; none when nothing
    /// waits.
    pub fn edits(&self, path: String) -> Option<String> {
        self.items().iter().find(|i| i.path == path).map(|i| i.edits.clone())
    }

    pub fn all(&self) -> Vec<WaitingEdit> {
        self.items().iter().map(|i| WaitingEdit { path: i.path.clone(), trouble: i.trouble.clone() }).collect()
    }

    /// How many wait (see `ServerCopy.status`).
    pub fn count(&self) -> u32 {
        self.items().len() as u32
    }

    /// What to say above the waiting edits, as it is; none when none wait. One the server refused
    /// isn't waiting for its answer.
    pub fn line(&self) -> Option<String> {
        let items = self.items();
        let refused = items.iter().filter(|i| i.trouble.is_some()).count();
        let waits = match items.len() - refused {
            0 => None,
            1 => Some("1 edit goes to your server when it answers.".to_owned()),
            n => Some(format!("{n} edits go to your server when it answers.")),
        };
        let refused = match refused {
            0 => None,
            1 => Some("1 edit couldn't be sent. The reason is with its photo.".to_owned()),
            n => Some(format!("{n} edits couldn't be sent. The reasons are with their photos.")),
        };
        let both: Vec<String> = waits.into_iter().chain(refused).collect();
        (!both.is_empty()).then(|| both.join(" "))
    }

    /// The photos whose edits to send now, one after the other: all but those the server refused
    /// in the last ten minutes.
    pub fn due(&self) -> Vec<String> {
        let now = SystemTime::now();
        let waits = |t: SystemTime| now.duration_since(t).is_ok_and(|d| d < REFUSED_FOR);
        self.items().iter().filter(|i| !i.refused.is_some_and(waits)).map(|i| i.path.clone()).collect()
    }

    /// Refused ones are `due` again at once. For when the app comes to the front.
    pub fn try_again(&self) {
        self.items().iter_mut().for_each(|i| i.refused = None);
    }

    /// What to send for this photo, now that the server answers. `there`: the photo's edit file as
    /// the server gives it at this moment; `phone`: this device's name; `starting`: the server said it
    /// is only a starting edit (`X-Develop-From` "start"), so nobody has edited the photo there and this
    /// edit becomes the photo's own, whatever it was made on. None when nothing waits.
    /// Save `text` on the server unless `save` is false, then call `sent`
    /// with its `number`; `refused` when it won't, and nothing when no answer came.
    pub fn to_send(&self, path: String, there: String, phone: String, starting: bool) -> Result<Option<EditToSend>, EditsError> {
        let mut items = self.items();
        let Some(i) = items.iter_mut().find(|i| i.path == path) else { return Ok(None) };
        // Nothing changed there since, or an earlier try did arrive and only its answer was lost.
        let merged = if i.base.as_ref() == Some(&there) || i.edits == there {
            OfflineMerge { text: i.edits.clone(), aside: None }
        } else {
            let base = if starting { Some(with_settings_of(i.base.clone(), &there)?) } else { i.base.clone() };
            merge_offline_edit(base, i.edits.clone(), there.clone(), phone, crate::clock::now() as i64)?
        };
        let number = self.last_number.fetch_add(1, Ordering::Relaxed) + 1;
        if i.sending.len() == MOST_SENDINGS {
            i.sending.remove(0);
        }
        i.sending.push(Sending { number, edits: i.edits.clone(), text: merged.text.clone() });
        Ok(Some(EditToSend { save: merged.text != there, text: merged.text, aside: merged.aside, number }))
    }

    /// The server has what `to_send` gave under this `number`: it no longer waits. An edit made in
    /// the meantime does, and is sent the next time.
    pub fn sent(&self, path: String, number: u64) {
        let mut items = self.items();
        let Some(at) = items.iter().position(|i| i.path == path) else { return };
        let i = &mut items[at];
        // (Answered before, or for one that no longer waits.)
        let Some(n) = i.sending.iter().position(|s| s.number == number) else { return };
        let sent = i.sending.drain(..=n).next_back().expect("it was just found");
        (i.trouble, i.refused) = (None, None);
        self.there().insert(path, sent.text);
        match sent.edits {
            sent if sent == i.edits => {
                // (One that can't be removed is sent again after a restart, which changes nothing.)
                let _ = std::fs::remove_file(&i.file);
                items.remove(at);
            }
            // The newer edit was made on the one just sent.
            sent => {
                i.base = Some(sent);
                let _ = i.write();
            }
        }
    }

    /// The server answered but didn't take it. The edit stays here, with the reason in `all`.
    pub fn refused(&self, path: String, why: Refused) {
        if let Some(i) = self.items().iter_mut().find(|i| i.path == path) {
            i.refused = Some(SystemTime::now());
            i.trouble = Some(match why {
                Refused::Gone => "This photo is no longer on your server, or in a folder this device may no longer see. Your edit is kept here until you remove it.".to_owned(),
                Refused::Unreadable => "This photo's edit file on your server is damaged or from a newer version of Develop, so it was left as it is. Your edit is kept here.".to_owned(),
                Refused::Other { said } => format!("Your server didn't take this edit ({}). It is kept here and tried again.", said.trim().trim_end_matches('.')),
            });
        }
    }

    /// Throw the waiting edit away. It is the only copy: ask the person first.
    pub fn remove(&self, path: String) {
        self.items().retain(|i| i.path != path || std::fs::remove_file(&i.file).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phone::read_edits;

    fn folder(name: &str) -> String {
        let f = std::env::temp_dir().join(format!("develop-waiting-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&f);
        f.to_string_lossy().into_owned()
    }

    fn file(lines: &str) -> String {
        format!("{}\n{lines}\n", crate::dvlp::SIDECAR_HEADER)
    }

    fn keywords(text: &str) -> Vec<String> {
        read_edits(text.into()).unwrap().keywords
    }

    #[test]
    fn kept_until_sent() {
        let at = folder("kept");
        let w = WaitingEdits::new(at.clone());
        assert_eq!((w.count(), w.edits("p/é.arw".into())), (0, None));
        w.put("p/é.arw".into(), Some(file("keywords\tsea")), file("keywords\tsea\tsun")).unwrap();
        w.put("p/b.arw".into(), None, file("keywords\tcafé")).unwrap();
        // A later edit counts, on the same base.
        w.put("p/é.arw".into(), Some("not this".into()), file("keywords\tsea\tsun\tsand")).unwrap();
        drop(w);
        let w = WaitingEdits::new(at.clone());
        assert_eq!(w.all().iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["p/b.arw", "p/é.arw"]);
        // The server's changed meanwhile: both changes are in what is sent.
        let send = w.to_send("p/é.arw".into(), file("keywords\tsea\tboat"), "Phone".into(), false).unwrap().unwrap();
        assert!(send.save && send.aside.is_none());
        assert_eq!(keywords(&send.text), ["sea", "boat", "sun", "sand"]);
        // The answer got lost: the server has it now, and nothing is sent twice.
        let again = w.to_send("p/é.arw".into(), send.text.clone(), "Phone".into(), false).unwrap().unwrap();
        assert_eq!((again.save, &again.text), (false, &send.text));
        w.sent("p/é.arw".into(), again.number);
        w.sent("p/é.arw".into(), again.number);
        assert_eq!(w.server_had("p/é.arw".into()), Some(send.text));
        assert_eq!(WaitingEdits::new(at.clone()).count(), 1);
        w.remove("p/b.arw".into());
        assert_eq!((w.count(), WaitingEdits::new(at.clone()).count()), (0, 0));
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn an_edit_made_while_sending_is_not_lost_and_undoes_nobodys() {
        let at = folder("meanwhile");
        let w = WaitingEdits::new(at.clone());
        w.put("a".into(), Some(file("keywords\tsea")), file("keywords\tsea\tsun")).unwrap();
        let send = w.to_send("a".into(), file("keywords\tsea\tboat"), "Phone".into(), false).unwrap().unwrap();
        w.put("a".into(), None, file("keywords\tsea\tsun\tsand")).unwrap();
        w.sent("a".into(), send.number);
        let w = WaitingEdits::new(at.clone());
        assert_eq!(w.count(), 1);
        let next = w.to_send("a".into(), send.text, "Phone".into(), false).unwrap().unwrap();
        // The other device's "boat" isn't taken for one removed here.
        assert_eq!(keywords(&next.text), ["sea", "boat", "sun", "sand"]);
        w.sent("a".into(), next.number);
        assert_eq!(w.count(), 0);
        std::fs::remove_dir_all(at).unwrap();
    }

    /// Two sendings of one photo on their way at once: the answer to the first is not one to the
    /// second.
    #[test]
    fn an_answer_counts_for_what_was_sent_then() {
        let at = folder("two");
        let w = WaitingEdits::new(at.clone());
        let there = file("keywords\tsea");
        w.put("a".into(), Some(there.clone()), file("keywords\tsea\tsun")).unwrap();
        let first = w.to_send("a".into(), there.clone(), "Phone".into(), false).unwrap().unwrap();
        w.put("a".into(), None, file("keywords\tsea\tsun\tsand")).unwrap();
        let second = w.to_send("a".into(), there, "Phone".into(), false).unwrap().unwrap();
        assert_ne!(first.number, second.number);
        w.sent("a".into(), first.number);
        assert_eq!(keywords(&WaitingEdits::new(at.clone()).edits("a".into()).unwrap()), ["sea", "sun", "sand"], "still the only copy");
        w.sent("a".into(), second.number);
        assert_eq!((w.count(), w.server_had("a".into())), (0, Some(second.text)));
        // A late answer to an earlier one takes nothing away.
        w.put("a".into(), None, file("keywords\tsea")).unwrap();
        w.to_send("a".into(), file("keywords\tsun"), "Phone".into(), false).unwrap().unwrap();
        for old in [first.number, second.number] {
            w.sent("a".into(), old);
            assert_eq!(w.count(), 1);
        }
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn an_edit_is_put_together_on_what_the_server_last_had() {
        let at = folder("base");
        let w = WaitingEdits::new(at.clone());
        assert_eq!(w.server_had("a".into()), None);
        w.server_has("a".into(), file("keywords\tsea\tboat"));
        // "boat" was taken off here, and "sun" added there.
        w.put("a".into(), None, file("keywords\tsea")).unwrap();
        // What is read later doesn't change what the edit was made on.
        w.server_has("a".into(), file("keywords\tsea\tboat\tsun"));
        let w = WaitingEdits::new(at.clone());
        let send = w.to_send("a".into(), file("keywords\tsea\tboat\tsun"), "Phone".into(), false).unwrap().unwrap();
        assert_eq!(keywords(&send.text), ["sea", "sun"]);
        std::fs::remove_dir_all(at).unwrap();
    }

    /// A photo nobody edited on the server gets the phone's edit as its own, not as a version beside the
    /// starting one: sent with an upload (made on nothing the server knows), or after its edits were removed.
    #[test]
    fn a_starting_edit_is_nobodys() {
        let at = folder("starting");
        let exposure = |text: &str| read_edits(text.into()).unwrap().settings.map(|s| crate::phone::settings_line(s).unwrap());
        let edited = |value: f32| {
            let mut f = read_edits(crate::phone::starting_edits(0.0, true)).unwrap();
            f.settings.as_mut().unwrap().values.insert("exposure".into(), value.to_string());
            f.keywords = vec!["sea".into()];
            write_edits(f).unwrap()
        };
        let start = crate::phone::starting_edits(5200.0, true);
        for base in [None, Some(edited(0.5)), Some(start.clone())] {
            let w = WaitingEdits::new(at.clone());
            w.put("a".into(), base, edited(1.0)).unwrap();
            let send = w.to_send("a".into(), start.clone(), "Phone".into(), true).unwrap().unwrap();
            assert!(send.save && send.aside.is_none());
            assert_eq!(exposure(&send.text), exposure(&edited(1.0)));
            w.remove("a".into());
        }
        // Someone's own edit is never replaced.
        let w = WaitingEdits::new(at.clone());
        w.put("a".into(), None, edited(1.0)).unwrap();
        let send = w.to_send("a".into(), edited(2.0), "Phone".into(), false).unwrap().unwrap();
        assert_eq!((send.aside.as_deref(), exposure(&send.text)), (Some("Phone, offline"), exposure(&edited(2.0))));
        // Stars and keywords given on the phone go along with it.
        let send = w.to_send("a".into(), start, "Phone".into(), true).unwrap().unwrap();
        assert_eq!(keywords(&send.text), ["sea"]);
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn a_refused_edit_isnt_said_to_wait_for_an_answer() {
        let at = folder("line");
        let w = WaitingEdits::new(at.clone());
        assert_eq!(w.line(), None);
        for p in ["a", "b", "c"] {
            w.put(p.into(), None, file("rating\t3")).unwrap();
        }
        assert_eq!(w.line().unwrap(), "3 edits go to your server when it answers.");
        w.refused("a".into(), Refused::Gone);
        w.refused("b".into(), Refused::Gone);
        assert_eq!(w.line().unwrap(), "1 edit goes to your server when it answers. 2 edits couldn't be sent. The reasons are with their photos.");
        w.remove("b".into());
        w.remove("c".into());
        assert_eq!(w.line().unwrap(), "1 edit couldn't be sent. The reason is with its photo.");
        // Being tried again doesn't make it one that only waits.
        w.try_again();
        assert_eq!(w.line().unwrap(), "1 edit couldn't be sent. The reason is with its photo.");
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn a_refused_one_rests_a_while() {
        let at = folder("rests");
        let w = WaitingEdits::new(at.clone());
        for p in ["a", "b"] {
            w.put(p.into(), None, file("rating\t3")).unwrap();
        }
        w.refused("a".into(), Refused::Gone);
        assert_eq!(w.due(), ["b"]);
        w.try_again();
        assert_eq!(w.due(), ["a", "b"]);
        w.refused("a".into(), Refused::Gone);
        w.items()[0].refused = Some(SystemTime::now() - REFUSED_FOR);
        assert_eq!(w.due(), ["a", "b"]);
        // Saved again by hand.
        w.refused("a".into(), Refused::Gone);
        w.put("a".into(), None, file("rating\t4")).unwrap();
        assert_eq!(w.due(), ["a", "b"]);
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn a_refused_or_damaged_one_stays() {
        let at = folder("stays");
        let w = WaitingEdits::new(at.clone());
        w.put("a".into(), None, file("rating\t3")).unwrap();
        assert!(w.to_send("a".into(), "nonsense".into(), "Phone".into(), false).is_err());
        w.refused("a".into(), Refused::Gone);
        assert!(w.all()[0].trouble.as_ref().unwrap().contains("no longer on your server"));
        assert_eq!(w.count(), 1);
        let one = Path::new(&at).join("1.waiting");
        let whole = std::fs::read(&one).unwrap();
        std::fs::write(&one, &whole[..whole.len() - 3]).unwrap();
        let w = WaitingEdits::new(at.clone());
        assert_eq!(w.count(), 0);
        w.put("a".into(), None, file("rating\t4")).unwrap();
        assert_eq!(std::fs::read(&one).unwrap().len(), whole.len() - 3, "left as it is");
        assert_eq!(WaitingEdits::new(at.clone()).edits("a".into()), Some(file("rating\t4")));
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn says_so_when_it_cant_be_kept() {
        let at = folder("full");
        std::fs::write(&at, "a file where the folder should be").unwrap();
        let w = WaitingEdits::new(at.clone());
        assert_eq!(w.put("a".into(), None, file("rating\t3")), Err(WaitingError::NotKept));
        assert_eq!(w.count(), 0);
        std::fs::remove_file(at).unwrap();
    }
}
